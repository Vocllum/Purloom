use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use purloom_audio_io::{atomic_write_bytes, import_wav_into, ContentDigest, ImportedWav};
use purloom_core::{
    validate_track_name, Addr, AssetId, AssetStatus, ClipId, ClipMixProps, ClipWarpSpec, Command,
    Device, DeviceId, History, LanePoint, LauncherClip, LauncherSlot, LoopRange as CoreLoopRange,
    Meter as CoreMeter, MeterMap, ModuleKind, NewNote, Panel, PanelId, ParamKey, Project, SendSpec,
    SendTap as CoreSendTap, Shape, Suite, SuiteInit, Target, Tempo, TempoMap, Tick as CoreTick,
    TrackId, TrackKind as CoreTrackKind, TrackMix, WarpPin, WarpStretchMode, CLIP_GAIN_MAX_DB,
    CLIP_GAIN_MIN_DB, MAX_GAIN, MAX_TEMPO_CHANGES, SUITE_KIND,
};
use purloom_devices::ModuleRegistry;
use purloom_interchange::ump::{scale_16_to_7_velocity, scale_7_to_16};
use purloom_interchange::{
    export_dawproject_bytes, export_smf, export_ump_midi1, export_ump_midi2,
    import_dawproject_file_with_resolver, import_smf, import_ump_bytes, import_ump_events,
    AllPluginsUnavailable, ApplicationInfo, AssetIr, AudioClipIr, AutomationCurveShape,
    AutomationLaneIr, AutomationPointIr, AutomationTargetIr, AutomationTargetKind, BuiltinDeviceIr,
    ChannelIr, ClipContent, ClipIr, ClipLinkId, DeviceIr, InterchangeError, InterchangeProject,
    LauncherSlotIr, LoopRange as IrLoopRange, LossDomain, LossReport, LossSeverity,
    Meter as IrMeter, MilliBpm, MissingPluginPlaceholder, NoteIr, PluginFormat, PluginParamBinding,
    PluginResolver, ProjectMetadata, SceneIr, SendIr, SendTap as IrSendTap, SmfExportOptions,
    SmfImportOptions, TempoPoint, Tick as IrTick, TimeSigPoint, TimeUnit, TrackIr,
    TrackKind as IrTrackKind, TransportIr, UmpEvent, WarpMarkerIr,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{NoticeKind, RecordingError, Studio, StudioEvent, NO_PROJECT};
use crate::editor::{Applied, Editor};
use crate::lifecycle::MEDIA_DIR;
use crate::VERSION;

pub const MISSING_PLUGIN_PANEL_NAME: &str = "purloom.missing_plugin_placeholder";
const MISSING_PLUGIN_SCHEMA: u32 = 1;
const MAX_INLINE_STATE_BYTES: usize = 96 * 1024;
const UMP_DELTA_MAX: i64 = 0x000F_FFFF;

#[derive(Debug)]
pub enum InterchangeStudioError {
    NoProject,
    Interchange(InterchangeError),
    Core(purloom_core::Error),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Mapping(String),
}

impl fmt::Display for InterchangeStudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProject => f.write_str(NO_PROJECT),
            Self::Interchange(err) => write!(f, "interchange error: {err}"),
            Self::Core(err) => write!(f, "project model error: {err}"),
            Self::Io { path, source } => {
                write!(f, "I/O error at {}: {source}", path.display())
            }
            Self::Mapping(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for InterchangeStudioError {}

impl From<InterchangeError> for InterchangeStudioError {
    fn from(value: InterchangeError) -> Self {
        Self::Interchange(value)
    }
}

impl From<purloom_core::Error> for InterchangeStudioError {
    fn from(value: purloom_core::Error) -> Self {
        Self::Core(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteTimingMode {
    /// Notes carry clip-relative ticks (used for DAWproject XML clips).
    ClipRelative,
    /// Notes carry song-absolute ticks on a clip starting at tick 0 (used for SMF / UMP streams).
    SongAbsolute,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceholderRecord {
    pub track_id: u64,
    pub device_id: u64,
    pub id: String,
    pub format: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub enabled: bool,
    pub state_bytes: usize,
    pub state_blake3: String,
    pub state_entry_path: Option<String>,
    pub param_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PlaceholderBlob {
    id: String,
    format: PluginFormat,
    plugin_id: String,
    plugin_name: String,
    vendor: Option<String>,
    version: Option<String>,
    enabled: bool,
    opaque_state_hex: String,
    state_blake3_hex: String,
    state_entry_path: Option<String>,
    param_bindings: Vec<PluginParamBinding>,
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = nibble(pair[0])?;
        let lo = nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn format_label(format: &PluginFormat) -> String {
    match format {
        PluginFormat::Clap => "clap".to_owned(),
        PluginFormat::Vst3 => "vst3".to_owned(),
        PluginFormat::Au => "au".to_owned(),
        PluginFormat::Unknown(other) => format!("unknown:{other}"),
    }
}

fn sanitize_suite_name(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{FEFF}'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return fallback.to_owned();
    }
    let mut out = String::new();
    for ch in trimmed.chars() {
        if out.len() + ch.len_utf8() > purloom_core::MAX_NAME_BYTES {
            break;
        }
        out.push(ch);
    }
    if out.is_empty() {
        fallback.to_owned()
    } else {
        out
    }
}

fn sanitize_track_name(raw: &str, index: usize, report: &mut LossReport) -> String {
    if validate_track_name(raw).is_ok() {
        return raw.to_owned();
    }
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{FEFF}'))
        .take(purloom_core::MAX_NAME_BYTES)
        .collect();
    let fallback = if validate_track_name(&cleaned).is_ok() {
        cleaned
    } else {
        format!("Track {}", index + 1)
    };
    report.push(
        LossSeverity::Degraded,
        LossDomain::Metadata,
        format!("Track[{index}].name"),
        format!("track name '{raw}' violated Purloom naming rules"),
        format!("sanitized track name to '{fallback}'"),
    );
    fallback
}

/// Inserts an inactive D07 `MissingPluginPlaceholder` into `project` on `track` using a
/// disabled `Suite` device carrying the serialized placeholder & opaque state in a `Panel` blob.
pub fn insert_missing_plugin_placeholder(
    project: &mut Project,
    track: TrackId,
    placeholder: &MissingPluginPlaceholder,
) -> Result<DeviceId, InterchangeStudioError> {
    let mut report = LossReport::new();
    insert_missing_plugin_placeholder_with_report(project, track, placeholder, &mut report)
}

fn insert_missing_plugin_placeholder_with_report(
    project: &mut Project,
    track: TrackId,
    placeholder: &MissingPluginPlaceholder,
    report: &mut LossReport,
) -> Result<DeviceId, InterchangeStudioError> {
    let inline_state = if placeholder.opaque_state.len() <= MAX_INLINE_STATE_BYTES {
        placeholder.opaque_state.as_slice()
    } else {
        report.push(
            LossSeverity::Degraded,
            LossDomain::PluginState,
            format!("Device[{}]", placeholder.id),
            format!(
                "opaque plugin state ({} bytes) exceeded inline panel blob budget ({MAX_INLINE_STATE_BYTES} bytes)",
                placeholder.opaque_state.len()
            ),
            "preserved plugin identity, BLAKE3 digest, and bindings without inline blob bytes",
        );
        &[]
    };

    let blob_struct = PlaceholderBlob {
        id: placeholder.id.clone(),
        format: placeholder.format.clone(),
        plugin_id: placeholder.plugin_id.clone(),
        plugin_name: placeholder.plugin_name.clone(),
        vendor: placeholder.vendor.clone(),
        version: placeholder.version.clone(),
        enabled: placeholder.enabled,
        opaque_state_hex: encode_hex(inline_state),
        state_blake3_hex: encode_hex(&placeholder.state_blake3),
        state_entry_path: placeholder.state_entry_path.clone(),
        param_bindings: placeholder.param_bindings.clone(),
    };
    let blob = serde_json::to_value(&blob_struct)
        .map_err(|err| InterchangeStudioError::Mapping(err.to_string()))?;

    let suite_name = sanitize_suite_name(
        &format!("Missing: {}", placeholder.plugin_name),
        "Missing Plugin",
    );
    let suite = Suite {
        name: suite_name,
        nodes: Vec::new(),
        node_positions: BTreeMap::new(),
        wires: Vec::new(),
        ports: Vec::new(),
        exposed: Vec::new(),
        panels: vec![Panel {
            id: PanelId(1),
            name: MISSING_PLUGIN_PANEL_NAME.to_owned(),
            schema: MISSING_PLUGIN_SCHEMA,
            bindings: Vec::new(),
            blob,
        }],
        presets: Vec::new(),
        origin: None,
    };

    let position = project
        .track(track)
        .map(|t| t.devices.len())
        .ok_or(purloom_core::Error::MissingTrack(track))?;
    let device_id = DeviceId(project.next_id());
    let suite_kind = ModuleKind::new(SUITE_KIND)?;
    project.apply(Command::AddSuiteDevice {
        track,
        position,
        kind: suite_kind,
        module_version: 1,
        params: BTreeMap::new(),
        inner: SuiteInit(suite),
    })?;
    project.apply(Command::SetDeviceEnabled {
        id: device_id,
        enabled: false,
    })?;
    Ok(device_id)
}

/// Decodes a `MissingPluginPlaceholder` from a `purloom_core::Device` if it is a D07 placeholder.
pub fn decode_missing_plugin_placeholder(device: &Device) -> Option<MissingPluginPlaceholder> {
    if device.kind.as_str() != SUITE_KIND {
        return None;
    }
    let suite = device.inner.as_deref()?;
    let panel = suite
        .panels
        .iter()
        .find(|p| p.name == MISSING_PLUGIN_PANEL_NAME)?;
    let decoded: PlaceholderBlob = serde_json::from_value(panel.blob.clone()).ok()?;
    let opaque_state = decode_hex(&decoded.opaque_state_hex)?;
    let blake3_vec = decode_hex(&decoded.state_blake3_hex)?;
    let state_blake3: [u8; 32] = if blake3_vec.len() == 32 {
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&blake3_vec);
        arr
    } else {
        *ContentDigest::from_bytes(&opaque_state).as_bytes()
    };
    Some(MissingPluginPlaceholder {
        id: decoded.id,
        format: decoded.format,
        plugin_id: decoded.plugin_id,
        plugin_name: decoded.plugin_name,
        vendor: decoded.vendor,
        version: decoded.version,
        enabled: decoded.enabled,
        opaque_state,
        state_blake3,
        state_entry_path: decoded.state_entry_path,
        param_bindings: decoded.param_bindings,
    })
}

/// Lists every D07 `MissingPluginPlaceholder` preserved inside `project`.
pub fn extract_missing_plugin_placeholders(
    project: &Project,
) -> Vec<(TrackId, DeviceId, MissingPluginPlaceholder)> {
    let mut out = Vec::new();
    for track in project.tracks() {
        for device in &track.devices {
            if let Some(mp) = decode_missing_plugin_placeholder(device) {
                out.push((track.id, device.id, mp));
            }
        }
    }
    out
}

/// Summarizes D07 `MissingPluginPlaceholder` entries for structured CLI / UI reporting.
pub fn missing_plugin_placeholder_records(project: &Project) -> Vec<PlaceholderRecord> {
    extract_missing_plugin_placeholders(project)
        .into_iter()
        .map(|(track_id, device_id, mp)| PlaceholderRecord {
            track_id: track_id.0,
            device_id: device_id.0,
            id: mp.id,
            format: format_label(&mp.format),
            plugin_id: mp.plugin_id,
            plugin_name: mp.plugin_name,
            vendor: mp.vendor,
            version: mp.version,
            enabled: mp.enabled,
            state_bytes: mp.opaque_state.len(),
            state_blake3: encode_hex(&mp.state_blake3),
            state_entry_path: mp.state_entry_path,
            param_count: mp.param_bindings.len(),
        })
        .collect()
}

fn dawproject_role_for_kind(kind: &str) -> &'static str {
    match kind {
        "purloom.peq" => "Equalizer",
        "purloom.gain" => "Gain",
        "purloom.compressor" => "Compressor",
        "purloom.limiter" => "Limiter",
        "purloom.noisegate" => "NoiseGate",
        _ => "Utility",
    }
}

fn track_ir_id(id: TrackId) -> String {
    format!("trk_{}", id.0)
}

fn channel_ir_id(id: TrackId) -> String {
    format!("ch_{}", id.0)
}

/// Converts a `purloom_core::Project` into a `purloom_interchange::InterchangeProject`.
pub fn project_to_interchange(
    project: &Project,
    media_root: Option<&Path>,
    note_timing: NoteTimingMode,
) -> (InterchangeProject, LossReport) {
    let mut report = LossReport::new();

    let tempo_points: Vec<TempoPoint> = project
        .tempo_map()
        .changes()
        .map(|(tick, tempo)| TempoPoint {
            tick: IrTick(tick.0),
            tempo: MilliBpm(tempo.milli_bpm()),
        })
        .collect();
    let time_signatures: Vec<TimeSigPoint> = project
        .meter_map()
        .entries()
        .iter()
        .map(|(tick, meter)| TimeSigPoint {
            tick: IrTick(tick.0),
            meter: IrMeter {
                numerator: meter.numerator(),
                denominator: meter.denominator(),
            },
        })
        .collect();
    let loop_range = project.loop_range().map(|range| IrLoopRange {
        start: IrTick(range.start.0),
        end: IrTick(range.end.0),
        enabled: true,
    });

    let mut assets_out = Vec::new();
    let mut asset_id_by_core: HashMap<purloom_core::AssetId, String> = HashMap::new();
    for (asset_id, asset) in project.assets() {
        let ir_id = format!("asset_{}", asset_id.0);
        let archive_path = format!("audio/{}", asset.rel_path.trim_start_matches('/'));
        let original_name = Path::new(&asset.rel_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&asset.rel_path)
            .to_owned();
        if let Some(root) = media_root {
            let disk_path = root.join(&asset.rel_path);
            if let Ok(bytes) = fs::read(&disk_path) {
                assets_out.push(AssetIr::new(
                    ir_id.clone(),
                    archive_path,
                    original_name,
                    Some("audio/wav".to_owned()),
                    bytes,
                ));
            } else {
                report.push(
                    LossSeverity::Warning,
                    LossDomain::Asset,
                    format!("Asset[{}]({})", asset_id.0, asset.rel_path),
                    "audio asset file not readable on disk during export",
                    "exported clip metadata without embedded audio bytes",
                );
            }
        }
        asset_id_by_core.insert(*asset_id, ir_id);
    }

    let mut device_track: HashMap<DeviceId, TrackId> = HashMap::new();
    let mut tracks_out = Vec::with_capacity(project.tracks().len());

    for track in project.tracks() {
        let trk_id = track_ir_id(track.id);
        let ch_id = channel_ir_id(track.id);
        let kind = match track.kind {
            CoreTrackKind::AudioOrInstrument => {
                let has_audio = project.clips_on_track(track.id).next().is_some();
                let has_notes = project.track_note_clips(track.id).next().is_some();
                match (has_audio, has_notes) {
                    (true, false) => IrTrackKind::Audio,
                    (false, true) => IrTrackKind::Notes,
                    _ => IrTrackKind::Hybrid,
                }
            }
            CoreTrackKind::Group => IrTrackKind::Group,
            CoreTrackKind::Return => IrTrackKind::Return,
            CoreTrackKind::Master => IrTrackKind::Master,
        };

        let sends: Vec<SendIr> = track
            .sends
            .iter()
            .enumerate()
            .map(|(idx, send)| {
                if !send.enabled {
                    report.push(
                        LossSeverity::Info,
                        LossDomain::Routing,
                        format!("Track[{}].Send[{idx}]", track.id.0),
                        "disabled send state exported as SendIr",
                        "preserved send route in interchange IR",
                    );
                }
                SendIr {
                    id: format!("send_{}_{idx}", track.id.0),
                    destination_id: channel_ir_id(send.target),
                    gain: f64::from(send.gain),
                    pan: None,
                    tap: match send.tap {
                        CoreSendTap::PreFader => IrSendTap::PreFader,
                        CoreSendTap::PostFader => IrSendTap::PostFader,
                    },
                    enabled: send.enabled,
                }
            })
            .collect();

        let channel = ChannelIr {
            id: ch_id,
            role: match track.kind {
                CoreTrackKind::Master => Some("master".to_owned()),
                CoreTrackKind::Return => Some("return".to_owned()),
                CoreTrackKind::Group => Some("group".to_owned()),
                CoreTrackKind::AudioOrInstrument => Some("regular".to_owned()),
            },
            volume: f64::from(track.mix.gain),
            pan: f64::from(track.mix.pan),
            mute: track.mix.mute,
            solo: track.mix.solo,
            destination_id: track.parent_group.map(channel_ir_id),
            sends,
        };

        let mut devices = Vec::with_capacity(track.devices.len());
        for device in &track.devices {
            device_track.insert(device.id, track.id);
            if let Some(mp) = decode_missing_plugin_placeholder(device) {
                devices.push(DeviceIr::MissingPlugin(mp));
            } else if let Some(suite) = device.inner.as_deref() {
                report.push(
                    LossSeverity::Approximated,
                    LossDomain::Device,
                    format!("Track[{}].Device[{}]", track.id.0, device.id.0),
                    format!(
                        "nested Purloom Suite '{}' exported as Utility stub",
                        suite.name
                    ),
                    "preserved Suite name and enabled flag",
                );
                devices.push(DeviceIr::Builtin(BuiltinDeviceIr {
                    id: format!("dev_{}", device.id.0),
                    kind: SUITE_KIND.to_owned(),
                    dawproject_role: "Utility".to_owned(),
                    name: suite.name.clone(),
                    enabled: device.enabled,
                    params: Vec::new(),
                }));
            } else {
                let params: Vec<PluginParamBinding> = device
                    .params
                    .iter()
                    .map(|(k, v)| PluginParamBinding {
                        id: format!("p_{}_{}", device.id.0, k.as_str()),
                        name: k.as_str().to_owned(),
                        value: Some(*v),
                        min: Some(0.0),
                        max: Some(1.0),
                        unit: None,
                    })
                    .collect();
                devices.push(DeviceIr::Builtin(BuiltinDeviceIr {
                    id: format!("dev_{}", device.id.0),
                    kind: device.kind.as_str().to_owned(),
                    dawproject_role: dawproject_role_for_kind(device.kind.as_str()).to_owned(),
                    name: device.kind.as_str().to_owned(),
                    enabled: device.enabled,
                    params,
                }));
            }
        }

        let mut clips = Vec::new();
        for clip in project.clips_on_track(track.id) {
            let link_id = project
                .clip_links()
                .get(&clip.id)
                .map(|pool| ClipLinkId(pool.0));
            let end = project.clip_end(clip.id).unwrap_or(clip.start);
            let length = IrTick((end.0 - clip.start.0).max(1));
            let (sample_rate, channels, src_off_sec, dur_sec, asset_ref) =
                if let Some(asset) = project.assets().get(&clip.asset) {
                    let sr = f64::from(asset.sample_rate.max(1));
                    (
                        Some(asset.sample_rate),
                        Some(asset.channels),
                        clip.source_offset as f64 / sr,
                        clip.source_frames as f64 / sr,
                        asset_id_by_core
                            .get(&clip.asset)
                            .cloned()
                            .unwrap_or_else(|| asset.rel_path.clone()),
                    )
                } else {
                    (None, None, 0.0, 0.0, format!("asset_{}", clip.asset.0))
                };
            let mix = project.clip_mix_props(clip.id).copied().unwrap_or_default();
            let sr = f64::from(sample_rate.unwrap_or(48_000).max(1));
            let warp_markers: Vec<WarpMarkerIr> = project
                .clip_warp_spec(clip.id)
                .filter(|w| !w.is_default())
                .map(|w| {
                    w.pins
                        .iter()
                        .map(|pin| WarpMarkerIr {
                            source_time: pin.source_frame as f64 / sr,
                            beat_time: pin.song_tick.0 as f64 / purloom_core::PPQ as f64,
                            time_unit: TimeUnit::Beats,
                        })
                        .collect()
                })
                .unwrap_or_default();
            clips.push(ClipIr {
                id: format!("aclip_{}", clip.id.0),
                name: None,
                track_id: trk_id.clone(),
                link_id,
                reference_clip_id: None,
                muted: mix.muted,
                start: IrTick(clip.start.0),
                length,
                loop_start: None,
                loop_end: None,
                content: ClipContent::Audio(AudioClipIr {
                    asset_id: asset_ref,
                    sample_rate,
                    channels,
                    source_offset_seconds: src_off_sec,
                    duration_seconds: dur_sec,
                    gain_db: f64::from(mix.gain_db),
                    time_unit: TimeUnit::Seconds,
                }),
                warp_markers,
            });
        }

        for nclip in project.track_note_clips(track.id) {
            let link_id = project
                .clip_links()
                .get(&nclip.id)
                .map(|pool| ClipLinkId(pool.0));
            let (clip_start, note_offset) = match note_timing {
                NoteTimingMode::ClipRelative => (IrTick(nclip.start.0), 0i64),
                NoteTimingMode::SongAbsolute => (IrTick::ZERO, nclip.start.0),
            };
            let notes: Vec<NoteIr> = nclip
                .notes()
                .iter()
                .map(|note| {
                    NoteIr::new(
                        format!("note_{}", note.id.0),
                        IrTick(note.start.0.saturating_add(note_offset)),
                        IrTick(note.length.0),
                        note.key,
                        scale_7_to_16(note.velocity),
                    )
                })
                .collect();
            let clip_len = match note_timing {
                NoteTimingMode::ClipRelative => IrTick(nclip.length.0),
                NoteTimingMode::SongAbsolute => {
                    IrTick(nclip.start.0.saturating_add(nclip.length.0))
                }
            };
            clips.push(ClipIr {
                id: format!("nclip_{}", nclip.id.0),
                name: None,
                track_id: trk_id.clone(),
                link_id,
                reference_clip_id: None,
                muted: false,
                start: clip_start,
                length: clip_len,
                loop_start: None,
                loop_end: None,
                content: ClipContent::Notes {
                    notes,
                    automation: Vec::new(),
                },
                warp_markers: Vec::new(),
            });
        }

        tracks_out.push(TrackIr {
            id: trk_id,
            name: track.name.clone(),
            kind,
            parent_id: track.parent_group.map(track_ir_id),
            color: None,
            channel,
            devices,
            clips,
            automation_lanes: Vec::new(),
        });
    }

    // Export project automation lanes onto their owning tracks
    let track_index: HashMap<TrackId, usize> = project
        .tracks()
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id, i))
        .collect();
    for lane in project.lanes().values() {
        let (owner_track, target_ir) = match &lane.target {
            Target::Gain(tid) => (
                Some(*tid),
                AutomationTargetIr {
                    target_id: Some(format!("gain_{}", tid.0)),
                    track_id: Some(track_ir_id(*tid)),
                    device_id: None,
                    param_id: Some(format!("gain_{}", tid.0)),
                    channel: None,
                    group: None,
                    cc: None,
                    rpn: None,
                    nrpn: None,
                    kind: AutomationTargetKind::Volume,
                },
            ),
            Target::Pan(tid) => (
                Some(*tid),
                AutomationTargetIr {
                    target_id: Some(format!("pan_{}", tid.0)),
                    track_id: Some(track_ir_id(*tid)),
                    device_id: None,
                    param_id: Some(format!("pan_{}", tid.0)),
                    channel: None,
                    group: None,
                    cc: None,
                    rpn: None,
                    nrpn: None,
                    kind: AutomationTargetKind::Pan,
                },
            ),
            Target::Param(addr) => {
                let tid = device_track.get(&addr.device).copied();
                let pid = format!("p_{}_{}", addr.device.0, addr.key.as_str());
                (
                    tid,
                    AutomationTargetIr {
                        target_id: Some(pid.clone()),
                        track_id: tid.map(track_ir_id),
                        device_id: Some(format!("dev_{}", addr.device.0)),
                        param_id: Some(pid),
                        channel: None,
                        group: None,
                        cc: None,
                        rpn: None,
                        nrpn: None,
                        kind: AutomationTargetKind::Parameter,
                    },
                )
            }
        };
        if let Some(tid) = owner_track {
            if let Some(&idx) = track_index.get(&tid) {
                let points = lane
                    .points()
                    .iter()
                    .map(|pt| AutomationPointIr {
                        time: IrTick(pt.tick.0),
                        value: pt.value,
                        raw_u32: None,
                        shape: match pt.shape {
                            Shape::Hold => AutomationCurveShape::Hold,
                            Shape::Linear => AutomationCurveShape::Linear,
                        },
                    })
                    .collect();
                tracks_out[idx].automation_lanes.push(AutomationLaneIr {
                    id: format!("lane_{}", lane.id.0),
                    target: target_ir,
                    unit: None,
                    points,
                });
            }
        }
    }

    // Export launcher slots & scenes
    let mut scene_indices: Vec<u32> = project
        .launcher_slots()
        .keys()
        .map(|slot| slot.scene)
        .collect();
    scene_indices.sort_unstable();
    scene_indices.dedup();
    let scenes: Vec<SceneIr> = scene_indices
        .iter()
        .map(|&idx| SceneIr {
            id: format!("scene_{idx}"),
            name: format!("Scene {}", idx + 1),
            index: idx,
        })
        .collect();

    let mut launcher_slots = Vec::new();
    for (slot, lclip) in project.launcher_slots() {
        let trk_id = track_ir_id(slot.track);
        let scene_id = format!("scene_{}", slot.scene);
        let link_id = project
            .clip_links()
            .get(&lclip.id())
            .map(|pool| ClipLinkId(pool.0));
        let clip_ir = match lclip {
            LauncherClip::Notes(nclip) => {
                let notes = nclip
                    .notes()
                    .iter()
                    .map(|note| {
                        NoteIr::new(
                            format!("lnote_{}", note.id.0),
                            IrTick(note.start.0),
                            IrTick(note.length.0),
                            note.key,
                            scale_7_to_16(note.velocity),
                        )
                    })
                    .collect();
                ClipIr {
                    id: format!("lclip_{}", nclip.id.0),
                    name: None,
                    track_id: trk_id.clone(),
                    link_id,
                    reference_clip_id: None,
                    muted: false,
                    start: IrTick::ZERO,
                    length: IrTick(nclip.length.0),
                    loop_start: None,
                    loop_end: None,
                    content: ClipContent::Notes {
                        notes,
                        automation: Vec::new(),
                    },
                    warp_markers: Vec::new(),
                }
            }
            LauncherClip::Audio(aclip) => {
                let (sample_rate, channels, src_off_sec, dur_sec, asset_ref) =
                    if let Some(asset) = project.assets().get(&aclip.asset) {
                        let sr = f64::from(asset.sample_rate.max(1));
                        (
                            Some(asset.sample_rate),
                            Some(asset.channels),
                            aclip.source_offset as f64 / sr,
                            aclip.source_frames as f64 / sr,
                            asset_id_by_core
                                .get(&aclip.asset)
                                .cloned()
                                .unwrap_or_else(|| asset.rel_path.clone()),
                        )
                    } else {
                        (None, None, 0.0, 0.0, format!("asset_{}", aclip.asset.0))
                    };
                let mix = project
                    .clip_mix_props(aclip.id)
                    .copied()
                    .unwrap_or_default();
                let sr = f64::from(sample_rate.unwrap_or(48_000).max(1));
                let warp_markers: Vec<WarpMarkerIr> = project
                    .clip_warp_spec(aclip.id)
                    .filter(|w| !w.is_default())
                    .map(|w| {
                        w.pins
                            .iter()
                            .map(|pin| WarpMarkerIr {
                                source_time: pin.source_frame as f64 / sr,
                                beat_time: pin.song_tick.0 as f64 / purloom_core::PPQ as f64,
                                time_unit: TimeUnit::Beats,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ClipIr {
                    id: format!("lclip_{}", aclip.id.0),
                    name: None,
                    track_id: trk_id.clone(),
                    link_id,
                    reference_clip_id: None,
                    muted: mix.muted,
                    start: IrTick::ZERO,
                    length: IrTick(
                        project
                            .launcher_length(*slot)
                            .map_or(purloom_core::PPQ * 4, |t| t.0.max(1)),
                    ),
                    loop_start: None,
                    loop_end: None,
                    content: ClipContent::Audio(AudioClipIr {
                        asset_id: asset_ref,
                        sample_rate,
                        channels,
                        source_offset_seconds: src_off_sec,
                        duration_seconds: dur_sec,
                        gain_db: f64::from(mix.gain_db),
                        time_unit: TimeUnit::Seconds,
                    }),
                    warp_markers,
                }
            }
        };
        launcher_slots.push(LauncherSlotIr {
            id: format!("slot_{}_{}", slot.track.0, slot.scene),
            track_id: trk_id,
            scene_id,
            clip: clip_ir,
        });
    }

    let ir = InterchangeProject {
        schema_version: "1.0".to_owned(),
        application: ApplicationInfo {
            name: "Purloom Studio".to_owned(),
            version: VERSION.to_owned(),
        },
        metadata: ProjectMetadata::default(),
        transport: TransportIr {
            tempo_points,
            time_signatures,
            key_signatures: Vec::new(),
            markers: Vec::new(),
            loop_range,
        },
        tracks: tracks_out,
        scenes,
        launcher_slots,
        assets: assets_out,
        raw_midi_sidecar: Vec::new(),
        device_profiles: Vec::new(),
    };

    (ir, report)
}

fn clamp_tempo(milli_bpm: u32) -> (Tempo, bool) {
    let clamped = milli_bpm.clamp(Tempo::MIN_MILLI_BPM, Tempo::MAX_MILLI_BPM);
    (
        Tempo::from_milli_bpm(clamped).unwrap_or(Tempo::DEFAULT),
        clamped != milli_bpm,
    )
}

fn map_ir_track_kind(
    kind: IrTrackKind,
    has_master: &mut bool,
    report: &mut LossReport,
    id: &str,
) -> CoreTrackKind {
    match kind {
        IrTrackKind::Group => CoreTrackKind::Group,
        IrTrackKind::Return | IrTrackKind::Effect => CoreTrackKind::Return,
        IrTrackKind::Master => {
            if *has_master {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Routing,
                    format!("Track[{id}]"),
                    "multiple Master tracks in interchange input",
                    "mapped extra Master track to Group",
                );
                CoreTrackKind::Group
            } else {
                *has_master = true;
                CoreTrackKind::Master
            }
        }
        IrTrackKind::Audio | IrTrackKind::Notes | IrTrackKind::Hybrid | IrTrackKind::Vca => {
            if matches!(kind, IrTrackKind::Vca) {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Routing,
                    format!("Track[{id}]"),
                    "VCA track kind not directly modeled in Purloom",
                    "imported as AudioOrInstrument track",
                );
            }
            CoreTrackKind::AudioOrInstrument
        }
    }
}

/// Converts a `purloom_interchange::InterchangeProject` into a validated `purloom_core::Project`.
pub fn interchange_to_project(
    ir: &InterchangeProject,
) -> Result<(Project, LossReport), InterchangeStudioError> {
    let (project, _, report) = interchange_to_project_inner(ir, None)?;
    Ok((project, report))
}

/// Converts a `purloom_interchange::InterchangeProject` into a validated `purloom_core::Project`,
/// materializing embedded WAV assets into `folder/media/`.
pub fn interchange_to_project_in_folder(
    ir: &InterchangeProject,
    folder: &Path,
) -> Result<(Project, BTreeMap<AssetId, AssetStatus>, LossReport), InterchangeStudioError> {
    interchange_to_project_inner(ir, Some(folder))
}

fn sanitize_asset_filename(asset: &AssetIr, index: usize) -> String {
    let raw = Path::new(&asset.original_name)
        .file_name()
        .or_else(|| Path::new(&asset.archive_path).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        format!("asset_{index}.wav")
    } else {
        cleaned
    }
}

fn import_archived_wav(
    folder: &Path,
    project: &Project,
    asset: &AssetIr,
    index: usize,
) -> purloom_audio_io::Result<ImportedWav> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let staging = loop {
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!(".dawproject-{}-{serial}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => break path,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    };
    let source = staging.join(sanitize_asset_filename(asset, index));
    let result = atomic_write_bytes(&source, &asset.bytes)
        .map_err(purloom_audio_io::Error::from)
        .and_then(|_| import_wav_into(folder, &source, project));
    let _ = fs::remove_file(source);
    let _ = fs::remove_dir(staging);
    result
}

fn interchange_to_project_inner(
    ir: &InterchangeProject,
    media_folder: Option<&Path>,
) -> Result<(Project, BTreeMap<AssetId, AssetStatus>, LossReport), InterchangeStudioError> {
    let mut project = Project::new();
    let mut report = LossReport::new();
    let mut statuses = BTreeMap::new();
    let mut audio_assets: HashMap<String, (AssetId, i64)> = HashMap::new();

    if let Some(folder) = media_folder.filter(|_| !ir.assets.is_empty()) {
        let media_dir = folder.join(MEDIA_DIR);
        fs::create_dir_all(&media_dir).map_err(|source| InterchangeStudioError::Io {
            path: media_dir.clone(),
            source,
        })?;
        let metadata =
            fs::symlink_metadata(&media_dir).map_err(|source| InterchangeStudioError::Io {
                path: media_dir.clone(),
                source,
            })?;
        if !metadata.is_dir() {
            return Err(InterchangeStudioError::Io {
                path: media_dir,
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "media must be a local directory, not a link",
                ),
            });
        }
        for (idx, asset_ir) in ir.assets.iter().enumerate() {
            match import_archived_wav(folder, &project, asset_ir, idx) {
                Ok(wav) => {
                    let aid = match wav.existing {
                        Some(id) => id,
                        None => project.add_asset(
                            &wav.rel_path,
                            wav.content_hash,
                            wav.channels,
                            wav.sample_rate,
                            wav.frames,
                        )?,
                    };
                    statuses.insert(aid, AssetStatus::Ok);
                    audio_assets.insert(asset_ir.id.clone(), (aid, wav.frames));
                }
                Err(err) => {
                    report.push(
                        LossSeverity::Dropped,
                        LossDomain::Asset,
                        format!("Asset[{}]({})", asset_ir.id, asset_ir.original_name),
                        format!("failed to import audio asset: {err}"),
                        "skipped audio asset materialization",
                    );
                }
            }
        }
    }

    // 1. Transport: tempo map
    if !ir.transport.tempo_points.is_empty() {
        let mut by_tick: BTreeMap<i64, Tempo> = BTreeMap::new();
        for pt in &ir.transport.tempo_points {
            let tick = pt.tick.0.clamp(0, purloom_core::MAX_TIME);
            if tick != pt.tick.0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Timebase,
                    format!("Transport.Tempo@{}", pt.tick.0),
                    format!("tempo point tick {} out of range", pt.tick.0),
                    format!("clamped tick to {tick}"),
                );
            }
            let (tempo, tempo_clamped) = clamp_tempo(pt.tempo.0);
            if tempo_clamped {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Timebase,
                    format!("Transport.Tempo@{tick}"),
                    format!("tempo {} milli-BPM out of range", pt.tempo.0),
                    format!("clamped tempo to {} milli-BPM", tempo.milli_bpm()),
                );
            }
            by_tick.insert(tick, tempo);
        }
        let initial = by_tick.remove(&0).unwrap_or(Tempo::DEFAULT);
        let mut changes: Vec<(CoreTick, Tempo)> = by_tick
            .into_iter()
            .map(|(t, tempo)| (CoreTick(t), tempo))
            .collect();
        if changes.len() > MAX_TEMPO_CHANGES {
            changes.truncate(MAX_TEMPO_CHANGES);
            report.push(
                LossSeverity::Degraded,
                LossDomain::Timebase,
                "Transport.TempoAutomation",
                "tempo change count exceeded Purloom cap",
                format!("truncated to {MAX_TEMPO_CHANGES} changes"),
            );
        }
        let tempo_map = TempoMap::new(initial, &changes)?;
        project.apply(Command::SetTempoMap { tempo_map })?;
    }

    // 2. Transport: meter map
    if !ir.transport.time_signatures.is_empty() {
        let mut by_tick: BTreeMap<i64, CoreMeter> = BTreeMap::new();
        for ts in &ir.transport.time_signatures {
            let tick = ts.tick.0.clamp(0, purloom_core::MAX_TIME);
            if tick != ts.tick.0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Timebase,
                    format!("Transport.TimeSignature@{}", ts.tick.0),
                    format!("time signature tick {} out of range", ts.tick.0),
                    format!("clamped tick to {tick}"),
                );
            }
            let den_valid = matches!(ts.meter.denominator, 1 | 2 | 4 | 8 | 16 | 32);
            let den = if den_valid {
                ts.meter.denominator
            } else {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Timebase,
                    format!("Transport.TimeSignature@{tick}"),
                    format!(
                        "non-power-of-two meter denominator {}",
                        ts.meter.denominator
                    ),
                    "approximated denominator to 4",
                );
                4
            };
            let meter = if ts.meter.numerator == 0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Timebase,
                    format!("Transport.TimeSignature@{tick}"),
                    format!(
                        "invalid time signature {}/{}",
                        ts.meter.numerator, ts.meter.denominator
                    ),
                    "fell back to 4/4",
                );
                CoreMeter::COMMON
            } else {
                match CoreMeter::new(ts.meter.numerator, den) {
                    Ok(m) => m,
                    Err(_) => {
                        report.push(
                            LossSeverity::Degraded,
                            LossDomain::Timebase,
                            format!("Transport.TimeSignature@{tick}"),
                            format!(
                                "invalid time signature {}/{}",
                                ts.meter.numerator, ts.meter.denominator
                            ),
                            "fell back to 4/4",
                        );
                        CoreMeter::COMMON
                    }
                }
            };
            by_tick.insert(tick, meter);
        }
        by_tick.entry(0).or_insert(CoreMeter::COMMON);
        let entries: Vec<(CoreTick, CoreMeter)> =
            by_tick.into_iter().map(|(t, m)| (CoreTick(t), m)).collect();
        let meter_map = MeterMap::new(&entries)?;
        project.apply(Command::SetMeterMap { meter_map })?;
    }

    // 3. Transport: loop range
    if let Some(lr) = ir.transport.loop_range {
        if lr.start.0 >= 0 && lr.end.0 > lr.start.0 && lr.end.0 <= purloom_core::MAX_TIME {
            project.apply(Command::SetLoopRange(Some(CoreLoopRange {
                start: CoreTick(lr.start.0),
                end: CoreTick(lr.end.0),
            })))?;
        } else {
            report.push(
                LossSeverity::Dropped,
                LossDomain::Timebase,
                "Transport.LoopRange",
                format!("invalid loop range {}..{}", lr.start.0, lr.end.0),
                "ignored invalid loop range",
            );
        }
    }

    // 4. Tracks pass 1: create tracks without parents/sends so arbitrary ordering resolves cleanly.
    let mut track_id_by_ref: HashMap<String, TrackId> = HashMap::new();
    let mut core_tracks: Vec<(usize, TrackId)> = Vec::with_capacity(ir.tracks.len());
    let mut has_master = false;

    for (idx, trk) in ir.tracks.iter().enumerate() {
        let name = sanitize_track_name(&trk.name, idx, &mut report);
        let kind = map_ir_track_kind(trk.kind, &mut has_master, &mut report, &trk.id);
        let tid = project.add_track_with_kind(name, kind, None)?;
        track_id_by_ref.insert(trk.id.clone(), tid);
        if !trk.channel.id.is_empty() {
            track_id_by_ref.insert(trk.channel.id.clone(), tid);
        }
        let raw_gain = trk.channel.volume as f32;
        let gain = if raw_gain.is_finite() {
            let clamped = raw_gain.clamp(0.0, MAX_GAIN);
            if clamped != raw_gain {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Routing,
                    format!("Track[{}].volume", trk.id),
                    format!(
                        "track gain {} out of range 0.0..={MAX_GAIN}",
                        trk.channel.volume
                    ),
                    format!("clamped gain to {clamped}"),
                );
            }
            clamped
        } else {
            report.push(
                LossSeverity::Degraded,
                LossDomain::Routing,
                format!("Track[{}].volume", trk.id),
                "non-finite track gain value",
                "defaulted gain to 1.0",
            );
            1.0
        };
        let raw_pan = trk.channel.pan as f32;
        let pan = if raw_pan.is_finite() {
            let clamped = raw_pan.clamp(-1.0, 1.0);
            if clamped != raw_pan {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Routing,
                    format!("Track[{}].pan", trk.id),
                    format!("track pan {} out of range -1.0..=1.0", trk.channel.pan),
                    format!("clamped pan to {clamped}"),
                );
            }
            clamped
        } else {
            report.push(
                LossSeverity::Degraded,
                LossDomain::Routing,
                format!("Track[{}].pan", trk.id),
                "non-finite track pan value",
                "defaulted pan to 0.0",
            );
            0.0
        };
        project.apply(Command::SetTrackMix {
            id: tid,
            mix: TrackMix {
                gain,
                pan,
                mute: trk.channel.mute,
                solo: trk.channel.solo,
            },
        })?;
        core_tracks.push((idx, tid));
    }

    // 5. Tracks pass 2: parent groups (from explicit parent_id or channel destination pointing to a Group)
    for &(idx, tid) in &core_tracks {
        let trk = &ir.tracks[idx];
        let track_kind = project
            .track(tid)
            .map_or(CoreTrackKind::AudioOrInstrument, |t| t.kind);
        if matches!(track_kind, CoreTrackKind::Return | CoreTrackKind::Master) {
            continue;
        }
        let parent_ref = trk
            .parent_id
            .as_deref()
            .or(trk.channel.destination_id.as_deref());
        if let Some(pref) = parent_ref {
            if let Some(&pid) = track_id_by_ref.get(pref) {
                if pid != tid
                    && project
                        .track(pid)
                        .is_some_and(|p| p.kind == CoreTrackKind::Group)
                {
                    if let Err(err) = project.apply(Command::SetTrackParent {
                        id: tid,
                        parent: Some(pid),
                    }) {
                        report.push(
                            LossSeverity::Degraded,
                            LossDomain::Routing,
                            format!("Track[{}].parent={pref}", trk.id),
                            format!("could not assign parent group: {err}"),
                            "kept track at root level",
                        );
                    }
                } else if pid == tid {
                    report.push(
                        LossSeverity::Degraded,
                        LossDomain::Routing,
                        format!("Track[{}].parent={pref}", trk.id),
                        "track referenced itself as parent group",
                        "kept track at root level",
                    );
                } else if project
                    .track(pid)
                    .is_some_and(|p| p.kind != CoreTrackKind::Master)
                {
                    report.push(
                        LossSeverity::Degraded,
                        LossDomain::Routing,
                        format!("Track[{}].parent={pref}", trk.id),
                        format!("parent target '{pref}' is not a Group track"),
                        "kept track at root level",
                    );
                }
            } else {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Routing,
                    format!("Track[{}].parent={pref}", trk.id),
                    format!("missing parent group '{pref}'"),
                    "kept track at root level",
                );
            }
        }
    }

    // 6. Tracks pass 3: sends
    for &(idx, tid) in &core_tracks {
        let trk = &ir.tracks[idx];
        if trk.channel.sends.is_empty() {
            continue;
        }
        let mut sends = Vec::new();
        for s in &trk.channel.sends {
            if let Some(&target) = track_id_by_ref.get(&s.destination_id) {
                if target == tid {
                    report.push(
                        LossSeverity::Dropped,
                        LossDomain::Routing,
                        format!("Track[{}].Send[{}]", trk.id, s.id),
                        "self-send routing is not allowed",
                        "omitted self-send",
                    );
                    continue;
                }
                let raw_send_gain = s.gain as f32;
                let gain = if raw_send_gain.is_finite() {
                    let clamped = raw_send_gain.clamp(0.0, MAX_GAIN);
                    if clamped != raw_send_gain {
                        report.push(
                            LossSeverity::Degraded,
                            LossDomain::Routing,
                            format!("Track[{}].Send[{}].gain", trk.id, s.id),
                            format!("send gain {} out of range 0.0..={MAX_GAIN}", s.gain),
                            format!("clamped send gain to {clamped}"),
                        );
                    }
                    clamped
                } else {
                    report.push(
                        LossSeverity::Degraded,
                        LossDomain::Routing,
                        format!("Track[{}].Send[{}].gain", trk.id, s.id),
                        "non-finite send gain value",
                        "defaulted send gain to 1.0",
                    );
                    1.0
                };
                sends.push(SendSpec {
                    target,
                    gain,
                    tap: match s.tap {
                        IrSendTap::PreFader => CoreSendTap::PreFader,
                        IrSendTap::PostFader => CoreSendTap::PostFader,
                    },
                    enabled: s.enabled,
                });
            } else {
                report.push(
                    LossSeverity::Dropped,
                    LossDomain::Routing,
                    format!("Track[{}].Send[{}]", trk.id, s.id),
                    format!("unresolved send destination '{}'", s.destination_id),
                    "omitted unresolved send",
                );
            }
        }
        if !sends.is_empty() {
            if let Err(err) = project.apply(Command::SetTrackSends { id: tid, sends }) {
                report.push(
                    LossSeverity::Dropped,
                    LossDomain::Routing,
                    format!("Track[{}].Sends", trk.id),
                    format!("routing invariant rejected sends: {err}"),
                    "omitted cycle/invalid sends",
                );
            }
        }
    }

    // 7. Devices, clips, and automation lanes per track
    let registry = ModuleRegistry::builtin();
    let mut param_target_by_id: HashMap<String, Addr> = HashMap::new();
    let mut linked_clip_head: HashMap<ClipLinkId, ClipId> = HashMap::new();

    for &(idx, tid) in &core_tracks {
        let trk = &ir.tracks[idx];

        // Devices
        for dev in &trk.devices {
            match dev {
                DeviceIr::MissingPlugin(mp) => {
                    insert_missing_plugin_placeholder_with_report(
                        &mut project,
                        tid,
                        mp,
                        &mut report,
                    )?;
                }
                DeviceIr::Builtin(b) => {
                    let is_registered =
                        registry.module(&b.kind, 1).is_some() || registry.get(&b.kind, 1).is_some();
                    if let Ok(kind) = ModuleKind::new(b.kind.clone()) {
                        if kind.as_str() == SUITE_KIND {
                            report.push(
                                LossSeverity::Dropped,
                                LossDomain::Device,
                                format!("Track[{}].Device[{}]", trk.id, b.id),
                                "generic Suite stub without graph nodes skipped",
                                "omitted empty Suite stub",
                            );
                            continue;
                        }
                        let mut params = BTreeMap::new();
                        let position = project.track(tid).map_or(0, |t| t.devices.len());
                        let device_id = DeviceId(project.next_id());
                        for p in &b.params {
                            let key = match ParamKey::new(p.name.clone()) {
                                Ok(key) => key,
                                Err(_) => {
                                    report.push(
                                        LossSeverity::Dropped,
                                        LossDomain::Device,
                                        format!(
                                            "Track[{}].Device[{}].Param[{}]",
                                            trk.id, b.id, p.name
                                        ),
                                        format!("invalid device parameter name '{}'", p.name),
                                        "omitted device parameter",
                                    );
                                    continue;
                                }
                            };
                            let Some(val) = p.value else {
                                report.push(
                                    LossSeverity::Dropped,
                                    LossDomain::Device,
                                    format!("Track[{}].Device[{}].Param[{}]", trk.id, b.id, p.name),
                                    "device parameter value missing",
                                    "omitted device parameter",
                                );
                                continue;
                            };
                            if !val.is_finite() {
                                report.push(
                                    LossSeverity::Dropped,
                                    LossDomain::Device,
                                    format!("Track[{}].Device[{}].Param[{}]", trk.id, b.id, p.name),
                                    "device parameter value is non-finite",
                                    "omitted device parameter",
                                );
                                continue;
                            }
                            let clamped = val.clamp(0.0, 1.0);
                            if clamped != val {
                                report.push(
                                    LossSeverity::Degraded,
                                    LossDomain::Device,
                                    format!("Track[{}].Device[{}].Param[{}]", trk.id, b.id, p.name),
                                    format!("device parameter value {val} out of range 0.0..=1.0"),
                                    format!("clamped parameter value to {clamped}"),
                                );
                            }
                            params.insert(key.clone(), clamped);
                            param_target_by_id.insert(
                                p.id.clone(),
                                Addr {
                                    device: device_id,
                                    key,
                                },
                            );
                        }
                        if !is_registered {
                            report.push(
                                LossSeverity::Degraded,
                                LossDomain::Device,
                                format!("Track[{}].Device[{}]", trk.id, b.id),
                                format!(
                                    "builtin device '{}' unavailable in current registry",
                                    b.kind
                                ),
                                "inserted disabled device preserving parameters",
                            );
                        }
                        project.apply(Command::AddDevice {
                            track: tid,
                            position,
                            kind,
                            module_version: 1,
                            enabled: b.enabled && is_registered,
                            params,
                        })?;
                    } else {
                        report.push(
                            LossSeverity::Degraded,
                            LossDomain::Device,
                            format!("Track[{}].Device[{}]", trk.id, b.id),
                            format!("invalid module kind '{}'", b.kind),
                            "preserved as MissingPluginPlaceholder",
                        );
                        let fallback = MissingPluginPlaceholder::new(
                            b.id.clone(),
                            PluginFormat::Unknown(b.kind.clone()),
                            b.kind.clone(),
                            b.name.clone(),
                            None,
                            None,
                            b.enabled,
                            Vec::new(),
                            None,
                            b.params.clone(),
                        );
                        insert_missing_plugin_placeholder_with_report(
                            &mut project,
                            tid,
                            &fallback,
                            &mut report,
                        )?;
                    }
                }
            }
        }

        // Clips
        for clip in &trk.clips {
            import_clip_into_track(
                &mut project,
                tid,
                clip,
                &audio_assets,
                &mut linked_clip_head,
                &mut report,
            )?;
        }

        // Automation lanes
        for lane in &trk.automation_lanes {
            let locator = format!("Track[{}].Lane[{}]", trk.id, lane.id);
            let target = match lane.target.kind {
                AutomationTargetKind::Volume => Some(Target::Gain(tid)),
                AutomationTargetKind::Pan => Some(Target::Pan(tid)),
                AutomationTargetKind::Parameter => lane
                    .target
                    .param_id
                    .as_deref()
                    .and_then(|pid| param_target_by_id.get(pid).cloned())
                    .map(Target::Param),
                _ => None,
            };
            let Some(target) = target else {
                if !lane.points.is_empty() {
                    report.push(
                        LossSeverity::Dropped,
                        LossDomain::Automation,
                        locator,
                        unmapped_lane_reason(&lane.target),
                        "lane not imported",
                    );
                }
                continue;
            };
            let mut by_tick: BTreeMap<i64, LanePoint> = BTreeMap::new();
            let mut non_finite = 0usize;
            let mut duplicate_ticks = 0usize;
            let mut clamped_times = 0usize;
            let mut clamped_values = 0usize;
            for pt in &lane.points {
                if !pt.value.is_finite() {
                    non_finite += 1;
                    continue;
                }
                let tick = pt.time.0.clamp(0, purloom_core::MAX_TIME);
                if tick != pt.time.0 {
                    clamped_times += 1;
                }
                let value = match target {
                    Target::Gain(_) => pt.value.clamp(0.0, f64::from(MAX_GAIN)),
                    Target::Pan(_) => pt.value.clamp(-1.0, 1.0),
                    Target::Param(_) => pt.value.clamp(0.0, 1.0),
                };
                if value != pt.value {
                    clamped_values += 1;
                }
                if by_tick
                    .insert(
                        tick,
                        LanePoint {
                            tick: CoreTick(tick),
                            value,
                            shape: match pt.shape {
                                AutomationCurveShape::Hold => Shape::Hold,
                                AutomationCurveShape::Linear => Shape::Linear,
                            },
                        },
                    )
                    .is_some()
                {
                    duplicate_ticks += 1;
                }
            }
            let points: Vec<LanePoint> = by_tick.into_values().collect();
            if non_finite > 0 {
                report.push(
                    LossSeverity::Dropped,
                    LossDomain::Automation,
                    locator.clone(),
                    format!("{non_finite} point(s) with a non-finite value"),
                    if points.is_empty() {
                        "lane not imported, no usable point"
                    } else {
                        "points skipped, the rest of the lane kept"
                    },
                );
            }
            if duplicate_ticks > 0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Automation,
                    locator.clone(),
                    format!("{duplicate_ticks} automation point(s) shared a duplicate timestamp"),
                    "later point overwrote earlier point at the same tick",
                );
            }
            if clamped_times > 0 || clamped_values > 0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Automation,
                    locator.clone(),
                    format!(
                        "{} point(s) had out-of-range time/value",
                        clamped_times + clamped_values
                    ),
                    "clamped to valid range",
                );
            }
            if !points.is_empty() {
                if let Err(err) = project.apply(Command::AddLane { target, points }) {
                    report.push(
                        LossSeverity::Dropped,
                        LossDomain::Automation,
                        locator,
                        format!("the project refused the lane: {err}"),
                        "lane not imported",
                    );
                }
            }
        }
    }

    // 8. Launcher slots
    let scene_index_by_id: HashMap<&str, u32> =
        ir.scenes.iter().map(|s| (s.id.as_str(), s.index)).collect();
    for slot_ir in &ir.launcher_slots {
        let Some(&tid) = track_id_by_ref.get(&slot_ir.track_id) else {
            report.push(
                LossSeverity::Dropped,
                LossDomain::Routing,
                format!("LauncherSlot[{}]", slot_ir.id),
                format!(
                    "launcher slot references missing track '{}'",
                    slot_ir.track_id
                ),
                "omitted launcher slot",
            );
            continue;
        };
        let scene = match scene_index_by_id.get(slot_ir.scene_id.as_str()).copied() {
            Some(idx) => idx,
            None => {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Routing,
                    format!("LauncherSlot[{}]", slot_ir.id),
                    format!(
                        "launcher slot references unknown scene '{}'",
                        slot_ir.scene_id
                    ),
                    "placed launcher clip into scene 0",
                );
                0
            }
        };
        let slot = LauncherSlot { track: tid, scene };
        report_clip_common_metadata(&slot_ir.clip, &mut report);
        match &slot_ir.clip.content {
            ClipContent::Notes { notes, automation } => {
                if !automation.is_empty() {
                    report.push(
                        LossSeverity::Dropped,
                        LossDomain::Automation,
                        format!("Clip[{}].Automation", slot_ir.clip.id),
                        format!(
                            "{} clip-local automation curve(s) are not supported",
                            automation.len()
                        ),
                        "omitted clip-local automation curves",
                    );
                }
                let raw_len = slot_ir.clip.length.0;
                let length = CoreTick(raw_len.clamp(1, purloom_core::MAX_TIME));
                if length.0 != raw_len {
                    report.push(
                        LossSeverity::Degraded,
                        LossDomain::Note,
                        format!("Clip[{}].length", slot_ir.clip.id),
                        format!("launcher clip length {raw_len} out of range"),
                        format!("clamped length to {}", length.0),
                    );
                }
                let temp_id = ClipId(project.next_id());
                project.apply(Command::AddNoteClip {
                    track: tid,
                    start: CoreTick::ZERO,
                    length,
                })?;
                let new_notes = convert_notes(notes, &slot_ir.clip.id, &mut report);
                if !new_notes.is_empty() {
                    project.apply(Command::AddNotes {
                        clip: temp_id,
                        notes: new_notes,
                    })?;
                }
                project.apply(Command::CopyToLauncher {
                    clip: temp_id,
                    slot,
                })?;
                project.apply(Command::RemoveNoteClip { id: temp_id })?;
                let launcher_id = project.launcher_slots()[&slot].id();
                restore_clip_link(
                    &mut project,
                    &slot_ir.clip,
                    launcher_id,
                    &mut linked_clip_head,
                    &mut report,
                );
            }
            ClipContent::Audio(aud) => {
                if let Some(temp_id) = materialize_audio_clip(
                    &mut project,
                    tid,
                    CoreTick::ZERO,
                    &slot_ir.clip,
                    aud,
                    &audio_assets,
                    &mut report,
                )? {
                    let temp_warp = project.clip_warp_spec(temp_id).cloned();
                    match project.apply(Command::CopyToLauncher {
                        clip: temp_id,
                        slot,
                    }) {
                        Ok(_) => {
                            let launcher_id = project.launcher_slots()[&slot].id();
                            if let Some(warp) = temp_warp {
                                project.apply(Command::SetClipWarpSpec {
                                    clip: launcher_id,
                                    warp: Some(warp),
                                })?;
                            }
                            restore_clip_link(
                                &mut project,
                                &slot_ir.clip,
                                launcher_id,
                                &mut linked_clip_head,
                                &mut report,
                            );
                        }
                        Err(err) => {
                            report.push(
                                LossSeverity::Dropped,
                                LossDomain::Asset,
                                format!("LauncherSlot[{}]", slot_ir.id),
                                format!("could not place audio clip into launcher slot: {err}"),
                                "omitted audio launcher clip",
                            );
                        }
                    }
                    project.apply(Command::RemoveClip { id: temp_id })?;
                }
            }
            ClipContent::Container(_) => {
                report.push(
                    LossSeverity::Dropped,
                    LossDomain::Metadata,
                    format!("LauncherSlot[{}]", slot_ir.id),
                    "container clip in launcher slot is not supported",
                    "omitted container launcher clip",
                );
            }
            ClipContent::Empty => {}
        }
    }

    Ok((project, statuses, report))
}

fn unmapped_lane_reason(target: &AutomationTargetIr) -> String {
    match (target.kind, target.param_id.as_deref()) {
        (AutomationTargetKind::Parameter, Some(pid)) => {
            format!("no imported device parameter has id '{pid}'")
        }
        (AutomationTargetKind::Parameter, None) => {
            "the automation lane names no target parameter".to_owned()
        }
        (kind, _) => format!("automation target {kind:?} has no counterpart in the project"),
    }
}

fn report_clip_common_metadata(clip: &ClipIr, report: &mut LossReport) {
    let domain = match clip.content {
        ClipContent::Audio(_) => LossDomain::Asset,
        ClipContent::Notes { .. } => LossDomain::Note,
        ClipContent::Container(_) | ClipContent::Empty => LossDomain::Metadata,
    };
    if clip.muted && !matches!(clip.content, ClipContent::Audio(_)) {
        report.push(
            LossSeverity::Dropped,
            domain,
            format!("Clip[{}].Mute", clip.id),
            "clip mute is not supported for non-audio clips",
            "did not apply clip mute",
        );
    }
    if clip.loop_start.is_some() || clip.loop_end.is_some() {
        report.push(
            LossSeverity::Degraded,
            domain,
            format!("Clip[{}].Loop", clip.id),
            "clip loop start/end markers are not mapped",
            "imported clip without loop markers",
        );
    }
    if clip.reference_clip_id.is_some() && clip.link_id.is_none() {
        report.push(
            LossSeverity::Degraded,
            LossDomain::Metadata,
            format!("Clip[{}].Reference", clip.id),
            "clip reference_clip_id was not resolved to a clip link",
            "imported clip as independent",
        );
    }
    if !clip.warp_markers.is_empty() && !matches!(clip.content, ClipContent::Audio(_)) {
        report.push(
            LossSeverity::Degraded,
            domain,
            format!("Clip[{}].Warp", clip.id),
            "warp markers on non-audio clip are not supported",
            "imported clip without warp markers",
        );
    }
}

fn convert_notes(notes: &[NoteIr], clip_id: &str, report: &mut LossReport) -> Vec<NewNote> {
    let mut clamped_count = 0usize;
    let converted = notes
        .iter()
        .map(|n| {
            let start = n.start.0.clamp(0, purloom_core::MAX_TIME - 1);
            let length = n.length.0.max(1);
            let key = n.key.min(purloom_core::MAX_NOTE_KEY);
            let velocity =
                scale_16_to_7_velocity(n.velocity_u16).min(purloom_core::MAX_NOTE_VELOCITY);
            if start != n.start.0 || length != n.length.0 || key != n.key {
                clamped_count += 1;
            }
            NewNote {
                start: CoreTick(start),
                length: CoreTick(length),
                key,
                velocity,
            }
        })
        .collect();
    if clamped_count > 0 {
        report.push(
            LossSeverity::Degraded,
            LossDomain::Note,
            format!("Clip[{clip_id}].Notes"),
            format!("{clamped_count} note(s) had out-of-range start/length/key"),
            "clamped note fields to valid range",
        );
    }
    converted
}

fn materialize_audio_clip(
    project: &mut Project,
    track: TrackId,
    start: CoreTick,
    clip: &ClipIr,
    aud: &AudioClipIr,
    audio_assets: &HashMap<String, (AssetId, i64)>,
    report: &mut LossReport,
) -> Result<Option<ClipId>, InterchangeStudioError> {
    if let Some(&(asset_id, total_frames)) = audio_assets.get(&aud.asset_id) {
        if total_frames > 0 {
            let rate = project
                .assets()
                .get(&asset_id)
                .map_or(48_000, |a| a.sample_rate);
            let raw_offset =
                if aud.source_offset_seconds.is_finite() && aud.source_offset_seconds >= 0.0 {
                    (aud.source_offset_seconds * f64::from(rate)).round() as i64
                } else {
                    report.push(
                        LossSeverity::Degraded,
                        LossDomain::Asset,
                        format!("Clip[{}].source_offset", clip.id),
                        format!(
                            "audio clip source offset {} is negative or non-finite",
                            aud.source_offset_seconds
                        ),
                        "defaulted source offset to 0",
                    );
                    0
                };
            let source_offset = if raw_offset >= 0 && raw_offset < total_frames {
                raw_offset
            } else {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Asset,
                    format!("Clip[{}].source_offset", clip.id),
                    format!("audio clip source offset {raw_offset} frames exceeds asset length {total_frames}"),
                    "defaulted source offset to 0",
                );
                0
            };
            let available = total_frames - source_offset;
            let raw_frames = if !aud.duration_seconds.is_finite() || aud.duration_seconds < 0.0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Asset,
                    format!("Clip[{}].duration", clip.id),
                    format!(
                        "audio clip duration {} is negative or non-finite",
                        aud.duration_seconds
                    ),
                    "defaulted duration to available asset frames",
                );
                available
            } else if aud.duration_seconds > 0.0 {
                (aud.duration_seconds * f64::from(rate)).round() as i64
            } else {
                available
            };
            let source_frames = raw_frames.clamp(1, available);
            if source_frames != raw_frames {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Asset,
                    format!("Clip[{}].duration", clip.id),
                    format!("audio clip duration {raw_frames} frames out of range 1..={available}"),
                    format!("clamped duration to {source_frames} frames"),
                );
            }
            let clip_id = ClipId(project.next_id());
            project.apply(Command::AddClip {
                track,
                asset: asset_id,
                start,
                source_offset,
                source_frames,
            })?;

            // Preserve audio clip gain (clamped/defaulted with loss reporting when invalid)
            let gain_db = if aud.gain_db.is_finite() {
                let raw = aud.gain_db as f32;
                let clamped = raw.clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB);
                if clamped != raw {
                    report.push(
                        LossSeverity::Degraded,
                        LossDomain::Asset,
                        format!("Clip[{}].gain_db", clip.id),
                        format!(
                            "audio clip gain {} dB out of range {CLIP_GAIN_MIN_DB}..={CLIP_GAIN_MAX_DB}",
                            aud.gain_db
                        ),
                        format!("clamped clip gain to {clamped} dB"),
                    );
                }
                clamped
            } else {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Asset,
                    format!("Clip[{}].gain_db", clip.id),
                    "audio clip gain is non-finite",
                    "defaulted clip gain to 0.0 dB",
                );
                0.0
            };
            if clip.muted || gain_db != 0.0 {
                project.apply(Command::SetClipMixProps {
                    clip: clip_id,
                    props: Some(ClipMixProps {
                        gain_db,
                        muted: clip.muted,
                        ..ClipMixProps::default()
                    }),
                })?;
            }

            // Preserve audio clip stretch / warp markers
            if !clip.warp_markers.is_empty() {
                let mut pins: Vec<WarpPin> = Vec::with_capacity(clip.warp_markers.len());
                let mut skipped_warps = 0usize;
                for w in &clip.warp_markers {
                    if !w.source_time.is_finite()
                        || !w.beat_time.is_finite()
                        || w.source_time < 0.0
                        || w.beat_time < 0.0
                    {
                        skipped_warps += 1;
                        continue;
                    }
                    let source_frame = (w.source_time * f64::from(rate)).round() as u64;
                    let song_tick =
                        CoreTick((w.beat_time * purloom_core::PPQ as f64).round() as i64);
                    if song_tick.0 < 0
                        || song_tick.0 > purloom_core::MAX_TIME
                        || source_frame > purloom_core::MAX_TIME as u64
                    {
                        skipped_warps += 1;
                        continue;
                    }
                    if let Some(last) = pins.last() {
                        if source_frame <= last.source_frame || song_tick <= last.song_tick {
                            skipped_warps += 1;
                            continue;
                        }
                    }
                    pins.push(WarpPin {
                        source_frame,
                        song_tick,
                        locked: true,
                    });
                }
                if skipped_warps > 0 {
                    report.push(
                        LossSeverity::Degraded,
                        LossDomain::Asset,
                        format!("Clip[{}].Warp", clip.id),
                        format!(
                            "{skipped_warps} warp marker(s) were non-finite, out-of-range, or non-monotonic"
                        ),
                        "omitted invalid warp markers and kept valid pins",
                    );
                }
                if !pins.is_empty() {
                    let warp = ClipWarpSpec {
                        mode: WarpStretchMode::Beats,
                        pins,
                    };
                    if let Err(err) = project.apply(Command::SetClipWarpSpec {
                        clip: clip_id,
                        warp: Some(warp),
                    }) {
                        report.push(
                            LossSeverity::Degraded,
                            LossDomain::Asset,
                            format!("Clip[{}].Warp", clip.id),
                            format!("project rejected warp specification: {err}"),
                            "imported audio clip without warp markers",
                        );
                    }
                }
            }

            return Ok(Some(clip_id));
        }
    }
    report.push(
        LossSeverity::Dropped,
        LossDomain::Asset,
        format!("Clip[{}]({})", clip.id, aud.asset_id),
        "audio clip could not be imported without materialized project media",
        "omitted audio clip",
    );
    Ok(None)
}

fn restore_clip_link(
    project: &mut Project,
    clip: &ClipIr,
    target: ClipId,
    linked_clip_head: &mut HashMap<ClipLinkId, ClipId>,
    report: &mut LossReport,
) {
    let Some(link) = clip.link_id else { return };
    let Some(&source) = linked_clip_head.get(&link) else {
        linked_clip_head.insert(link, target);
        return;
    };
    if let Err(err) = project.apply(Command::LinkClips { source, target }) {
        let (domain, reason, fallback) = if matches!(clip.content, ClipContent::Audio(_)) {
            (
                LossDomain::Asset,
                "the project refused the audio clip link",
                "clip kept as an independent copy",
            )
        } else {
            (
                LossDomain::Note,
                "the project refused the clip link",
                "clip kept, link not restored",
            )
        };
        report.push(
            LossSeverity::Degraded,
            domain,
            format!("Clip[{}].Link", clip.id),
            format!("{reason}: {err}"),
            fallback,
        );
    }
}

fn import_clip_into_track(
    project: &mut Project,
    track: TrackId,
    clip: &ClipIr,
    audio_assets: &HashMap<String, (AssetId, i64)>,
    linked_clip_head: &mut HashMap<ClipLinkId, ClipId>,
    report: &mut LossReport,
) -> Result<(), InterchangeStudioError> {
    report_clip_common_metadata(clip, report);
    match &clip.content {
        ClipContent::Notes { notes, automation } => {
            if !automation.is_empty() {
                report.push(
                    LossSeverity::Dropped,
                    LossDomain::Automation,
                    format!("Clip[{}].Automation", clip.id),
                    format!(
                        "{} clip-local automation curve(s) are not supported",
                        automation.len()
                    ),
                    "omitted clip-local automation curves",
                );
            }
            let start = CoreTick(clip.start.0.clamp(0, purloom_core::MAX_TIME - 1));
            if start.0 != clip.start.0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Note,
                    format!("Clip[{}].start", clip.id),
                    format!("note clip start {} out of range", clip.start.0),
                    format!("clamped start to {}", start.0),
                );
            }
            let length = CoreTick(clip.length.0.max(1));
            if length.0 != clip.length.0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Note,
                    format!("Clip[{}].length", clip.id),
                    format!("note clip length {} out of range", clip.length.0),
                    format!("clamped length to {}", length.0),
                );
            }
            let clip_id = ClipId(project.next_id());
            project.apply(Command::AddNoteClip {
                track,
                start,
                length,
            })?;
            let new_notes = convert_notes(notes, &clip.id, report);
            if !new_notes.is_empty() {
                project.apply(Command::AddNotes {
                    clip: clip_id,
                    notes: new_notes,
                })?;
            }
            restore_clip_link(project, clip, clip_id, linked_clip_head, report);
        }
        ClipContent::Audio(aud) => {
            let start = CoreTick(clip.start.0.clamp(0, purloom_core::MAX_TIME - 1));
            if start.0 != clip.start.0 {
                report.push(
                    LossSeverity::Degraded,
                    LossDomain::Asset,
                    format!("Clip[{}].start", clip.id),
                    format!("audio clip start {} out of range", clip.start.0),
                    format!("clamped start to {}", start.0),
                );
            }
            if let Some(clip_id) =
                materialize_audio_clip(project, track, start, clip, aud, audio_assets, report)?
            {
                restore_clip_link(project, clip, clip_id, linked_clip_head, report);
            }
        }
        ClipContent::Container(children) => {
            report.push(
                LossSeverity::Degraded,
                LossDomain::Metadata,
                format!("Clip[{}].Container", clip.id),
                "nested clip container was flattened onto the track",
                "discarded container start/length bounds and imported child clips",
            );
            for child in children {
                import_clip_into_track(
                    project,
                    track,
                    child,
                    audio_assets,
                    linked_clip_head,
                    report,
                )?;
            }
        }
        ClipContent::Empty => {}
    }
    Ok(())
}

/// Encodes timestamped UMP events with Delta Clockstamp utility words into big-endian bytes.
pub fn encode_ump_events_bytes(events: &[UmpEvent]) -> Vec<u8> {
    let mut words = Vec::with_capacity(events.len() * 3);
    let mut prev_tick = 0i64;
    for ev in events {
        let target = ev.tick.0.max(prev_tick);
        let mut remaining = target - prev_tick;
        while remaining > 0 {
            let step = remaining.min(UMP_DELTA_MAX);
            words.push((0x4u32 << 20) | (step as u32));
            remaining -= step;
        }
        prev_tick = target;
        words.extend_from_slice(&ev.words);
    }
    let mut out = Vec::with_capacity(words.len() * 4);
    for w in words {
        out.extend_from_slice(&w.to_be_bytes());
    }
    out
}

fn prepare_interchange_output(path: &Path) -> Result<(), InterchangeStudioError> {
    use std::io::{Error, ErrorKind};

    let conflict = match fs::symlink_metadata(path) {
        Ok(_) => Some(Error::new(
            ErrorKind::AlreadyExists,
            "output exists; choose a new name",
        )),
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => Some(err),
    };
    if let Some(source) = conflict {
        return Err(InterchangeStudioError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|source| InterchangeStudioError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

fn publish_interchange_output(path: &Path, bytes: &[u8]) -> Result<(), InterchangeStudioError> {
    crate::export::PendingFile::write_new(path, bytes).map_err(|source| {
        InterchangeStudioError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

pub fn export_project_dawproject(
    project: &Project,
    media_root: Option<&Path>,
    path: &Path,
) -> Result<LossReport, InterchangeStudioError> {
    prepare_interchange_output(path)?;
    let (ir, mut report) =
        project_to_interchange(project, media_root, NoteTimingMode::ClipRelative);
    let (bytes, export_report) = export_dawproject_bytes(&ir)?;
    publish_interchange_output(path, &bytes)?;
    report.merge(export_report);
    Ok(report)
}

pub fn import_project_dawproject(
    path: &Path,
    resolver: &dyn PluginResolver,
) -> Result<(Project, LossReport), InterchangeStudioError> {
    let (ir, mut report) = import_dawproject_file_with_resolver(path, resolver)?;
    let (project, map_report) = interchange_to_project(&ir)?;
    report.merge(map_report);
    Ok((project, report))
}

pub fn import_project_dawproject_in_folder(
    path: &Path,
    folder: &Path,
    resolver: &dyn PluginResolver,
) -> Result<(Project, BTreeMap<AssetId, AssetStatus>, LossReport), InterchangeStudioError> {
    let (ir, mut report) = import_dawproject_file_with_resolver(path, resolver)?;
    let (project, statuses, map_report) = interchange_to_project_in_folder(&ir, folder)?;
    report.merge(map_report);
    Ok((project, statuses, report))
}

pub fn export_project_smf(
    project: &Project,
    path: &Path,
    options: &SmfExportOptions,
) -> Result<LossReport, InterchangeStudioError> {
    prepare_interchange_output(path)?;
    let (ir, mut report) = project_to_interchange(project, None, NoteTimingMode::SongAbsolute);
    let (bytes, smf_report) = export_smf(&ir, options)?;
    report.merge(smf_report);
    publish_interchange_output(path, &bytes)?;
    Ok(report)
}

enum SmfDestination {
    NewProject,
    ExistingProject,
}

pub fn import_project_smf(
    path: &Path,
    options: &SmfImportOptions,
) -> Result<(Project, LossReport), InterchangeStudioError> {
    read_smf_project(path, options, SmfDestination::NewProject)
}

pub(crate) fn import_smf_for_insert(
    path: &Path,
) -> Result<(Project, LossReport), InterchangeStudioError> {
    read_smf_project(
        path,
        &SmfImportOptions::default(),
        SmfDestination::ExistingProject,
    )
}

fn read_smf_project(
    path: &Path,
    options: &SmfImportOptions,
    destination: SmfDestination,
) -> Result<(Project, LossReport), InterchangeStudioError> {
    let bytes = fs::read(path).map_err(|source| InterchangeStudioError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let (mut ir, mut report) = import_smf(&bytes, options)?;
    if matches!(destination, SmfDestination::ExistingProject) {
        for (present, locator) in [
            (!ir.transport.tempo_points.is_empty(), "Transport.Tempo"),
            (!ir.transport.time_signatures.is_empty(), "Transport.Meter"),
        ] {
            if present {
                report.push(
                    LossSeverity::Dropped,
                    LossDomain::Timebase,
                    locator,
                    "MIDI track insertion preserves the current project timing",
                    "kept the existing project map",
                );
            }
        }
        ir.transport.tempo_points.clear();
        ir.transport.time_signatures.clear();
    }
    let (project, map_report) = interchange_to_project(&ir)?;
    report.merge(map_report);
    Ok((project, report))
}

pub fn export_project_ump(
    project: &Project,
    path: &Path,
    midi2: bool,
) -> Result<LossReport, InterchangeStudioError> {
    prepare_interchange_output(path)?;
    let (bytes, report) = project_ump_bytes(project, midi2)?;
    publish_interchange_output(path, &bytes)?;
    Ok(report)
}

/// Publishes a packet file only if the selected UMP encoder actually emitted data.
pub fn export_nonempty_project_ump(
    project: &Project,
    path: &Path,
    midi2: bool,
) -> Result<LossReport, InterchangeStudioError> {
    let (bytes, report) = project_ump_bytes(project, midi2)?;
    if bytes.is_empty() {
        return Err(InterchangeStudioError::Mapping(
            "no MIDI events to export; refusing to write an empty UMP stream".to_owned(),
        ));
    }
    prepare_interchange_output(path)?;
    publish_interchange_output(path, &bytes)?;
    Ok(report)
}

fn project_ump_bytes(
    project: &Project,
    midi2: bool,
) -> Result<(Vec<u8>, LossReport), InterchangeStudioError> {
    let (ir, mut report) = project_to_interchange(project, None, NoteTimingMode::SongAbsolute);
    let (events, ump_report) = if midi2 {
        export_ump_midi2(&ir)?
    } else {
        export_ump_midi1(&ir)?
    };
    report.merge(ump_report);
    Ok((encode_ump_events_bytes(&events), report))
}

pub fn import_project_ump(path: &Path) -> Result<(Project, LossReport), InterchangeStudioError> {
    read_ump_project(path, false)
}

/// Rejects a zero-byte stream, not control-only packets.
pub fn import_nonempty_project_ump(
    path: &Path,
) -> Result<(Project, LossReport), InterchangeStudioError> {
    read_ump_project(path, true)
}

fn read_ump_project(
    path: &Path,
    require_packets: bool,
) -> Result<(Project, LossReport), InterchangeStudioError> {
    let bytes = fs::read(path).map_err(|source| InterchangeStudioError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if require_packets && bytes.is_empty() {
        return Err(InterchangeStudioError::Mapping(
            "cannot import an empty UMP stream".to_owned(),
        ));
    }
    let (ir, mut report) = import_ump_bytes(&bytes)?;
    let (project, map_report) = interchange_to_project(&ir)?;
    report.merge(map_report);
    Ok((project, report))
}

pub fn loss_report_to_json(report: &LossReport) -> Value {
    let items: Vec<Value> = report
        .items
        .iter()
        .map(|item| {
            json!({
                "severity": format!("{:?}", item.severity),
                "domain": format!("{:?}", item.domain),
                "source_locator": item.source_locator,
                "reason": item.reason,
                "fallback_applied": item.fallback_applied,
            })
        })
        .collect();
    json!({
        "is_lossless": report.is_lossless(),
        "total": report.items.len(),
        "counts": {
            "info": report.count_by_severity(LossSeverity::Info),
            "warning": report.count_by_severity(LossSeverity::Warning),
            "approximated": report.count_by_severity(LossSeverity::Approximated),
            "degraded": report.count_by_severity(LossSeverity::Degraded),
            "dropped": report.count_by_severity(LossSeverity::Dropped),
        },
        "items": items,
    })
}

pub fn format_loss_report_text_lines(report: &LossReport, max_items: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for item in report.items.iter().take(max_items) {
        lines.push(format!(
            "  - [{} / {:?}] {}: {} ({})",
            item.severity.zh_label(),
            item.severity,
            item.source_locator,
            item.reason,
            item.fallback_applied
        ));
    }
    if report.items.len() > max_items {
        lines.push(format!(
            "  ... and {} more item(s)",
            report.items.len() - max_items
        ));
    }
    lines
}

pub fn format_loss_report_notice_zh(kind: &str, report: &LossReport) -> Option<String> {
    loss_summary_zh(report).map(|summary| format!("已导入 {kind}：{summary}"))
}

pub(crate) fn loss_summary_zh(report: &LossReport) -> Option<String> {
    if report.is_lossless() {
        return None;
    }
    let dropped = report.count_by_severity(LossSeverity::Dropped);
    let degraded = report.count_by_severity(LossSeverity::Degraded)
        + report.count_by_severity(LossSeverity::Approximated);
    let warnings = report.count_by_severity(LossSeverity::Warning);
    let mut summary = format!("已丢弃 {dropped}，降级 {degraded}");
    if warnings > 0 {
        summary.push_str(&format!("，警告 {warnings}"));
    }
    let ignored: Vec<_> = report
        .items
        .iter()
        .filter(|item| {
            item.domain == LossDomain::Timebase && item.severity == LossSeverity::Dropped
        })
        .filter_map(|item| match item.source_locator.as_str() {
            "Transport.Tempo" => Some("速度"),
            "Transport.Meter" => Some("拍号"),
            _ => None,
        })
        .collect();
    if !ignored.is_empty() {
        summary.push_str(&format!("，沿用工程{}", ignored.join("和")));
    }
    if report.items.iter().any(|item| {
        item.domain == LossDomain::PluginState && item.severity == LossSeverity::Dropped
    }) {
        summary.insert_str(0, "未保留外部插件。");
    }
    Some(summary)
}

pub fn project_summary_counts(project: &Project) -> (usize, usize, usize) {
    let tracks = project.tracks().len();
    let note_clips = project.note_clips().len();
    let notes: usize = project.note_clips().values().map(|c| c.notes().len()).sum();
    (tracks, note_clips, notes)
}

impl Studio {
    pub(super) fn with_hosted_plugin_losses(&self, mut report: LossReport) -> LossReport {
        for (slot, record) in &self.plugin_records {
            if self.project.track(record.track_id).is_none() {
                continue;
            }
            report.push(
                LossSeverity::Dropped,
                LossDomain::PluginState,
                format!("Track[{}].HostedPlugin[{slot}]", record.track_id.0),
                "Live external plug-in instances and their settings are not included",
                "Bounce to a new audio track or export WAV to keep the sound",
            );
        }
        for (track, slot) in self.disconnected_plugin_slots() {
            report.push(
                LossSeverity::Dropped,
                LossDomain::PluginState,
                format!("Track[{}].HostedPlugin[{slot}]", track.0),
                "The external plug-in was disconnected and its settings are not included",
                "Reinsert the plug-in before printing audio, or explicitly accept its absence",
            );
        }
        report
    }

    pub fn export_dawproject(&self, path: &Path) -> Result<LossReport, InterchangeStudioError> {
        if !self.is_open() {
            return Err(InterchangeStudioError::NoProject);
        }
        export_project_dawproject(&self.project, self.folder.as_deref(), path)
            .map(|report| self.with_hosted_plugin_losses(report))
    }

    pub fn import_dawproject(path: &Path) -> Result<(Project, LossReport), InterchangeStudioError> {
        Self::import_dawproject_with_resolver(path, &AllPluginsUnavailable)
    }

    pub fn import_dawproject_with_resolver(
        path: &Path,
        resolver: &dyn PluginResolver,
    ) -> Result<(Project, LossReport), InterchangeStudioError> {
        import_project_dawproject(path, resolver)
    }

    pub fn import_dawproject_in_folder(
        path: &Path,
        folder: &Path,
    ) -> Result<(Project, BTreeMap<AssetId, AssetStatus>, LossReport), InterchangeStudioError> {
        import_project_dawproject_in_folder(path, folder, &AllPluginsUnavailable)
    }

    pub fn load_imported_project(
        &mut self,
        project: Project,
        statuses: BTreeMap<AssetId, AssetStatus>,
        folder: PathBuf,
        label: &str,
    ) {
        self.stop_export();
        self.stop_preview();
        self.clear_suggestion_audition();
        self.end_recording(RecordingError::TargetChanged);
        self.set_midi_arm(None);
        self.file_ahead = None;
        self.project = project;
        self.disconnected_plugins.clear();
        self.revision = self.revision.saturating_add(1);
        self.asset_imports.clear();
        self.history = History::new();
        self.editor = Editor::default();
        self.statuses = statuses;
        self.folder = Some(folder.clone());
        self.lifecycle.replace_open();
        self.start_waveforms();
        self.bind_audio();
        self.events.push(StudioEvent::Opened { folder });
        if !label.is_empty() {
            self.events.push(StudioEvent::Notice {
                kind: NoticeKind::Info,
                text: format!("Loaded {label}"),
            });
        }
    }

    pub fn import_midi_tracks(&mut self, imported: &Project, start: CoreTick) -> Applied {
        if !self.is_open() {
            return super::refused();
        }
        let mut next_id = self.project.next_id();
        let mut commands = Vec::new();
        for track in imported.tracks() {
            let clips: Vec<_> = imported.track_note_clips(track.id).collect();
            if clips.is_empty() {
                continue;
            }
            let track_id = TrackId(next_id);
            next_id += 1;
            commands.push(Command::AddTrack {
                name: track.name.clone(),
            });
            commands.push(Command::SetTrackMix {
                id: track_id,
                mix: track.mix,
            });
            for nc in clips {
                let clip_id = ClipId(next_id);
                next_id += 1;
                let clip_start = CoreTick(
                    start
                        .0
                        .saturating_add(nc.start.0)
                        .clamp(0, purloom_core::MAX_TIME - 1),
                );
                commands.push(Command::AddNoteClip {
                    track: track_id,
                    start: clip_start,
                    length: nc.length,
                });
                let notes: Vec<NewNote> = nc
                    .notes()
                    .iter()
                    .map(|n| NewNote {
                        start: n.start,
                        length: n.length,
                        key: n.key,
                        velocity: n.velocity,
                    })
                    .collect();
                if !notes.is_empty() {
                    next_id += notes.len() as u64;
                    commands.push(Command::AddNotes {
                        clip: clip_id,
                        notes,
                    });
                }
            }
        }
        if commands.is_empty() {
            return Applied::default();
        }
        self.commit(Command::Batch(commands))
    }

    pub fn export_smf(
        &self,
        path: &Path,
        options: &SmfExportOptions,
    ) -> Result<LossReport, InterchangeStudioError> {
        if !self.is_open() {
            return Err(InterchangeStudioError::NoProject);
        }
        export_project_smf(&self.project, path, options)
            .map(|report| self.with_hosted_plugin_losses(report))
    }

    pub fn import_smf(
        path: &Path,
        options: &SmfImportOptions,
    ) -> Result<(Project, LossReport), InterchangeStudioError> {
        import_project_smf(path, options)
    }

    pub fn export_ump(
        &self,
        path: &Path,
        midi2: bool,
    ) -> Result<LossReport, InterchangeStudioError> {
        if !self.is_open() {
            return Err(InterchangeStudioError::NoProject);
        }
        export_project_ump(&self.project, path, midi2)
            .map(|report| self.with_hosted_plugin_losses(report))
    }

    pub fn export_ump_events(
        &self,
        midi2: bool,
    ) -> Result<(Vec<UmpEvent>, LossReport), InterchangeStudioError> {
        if !self.is_open() {
            return Err(InterchangeStudioError::NoProject);
        }
        let (ir, mut report) =
            project_to_interchange(&self.project, None, NoteTimingMode::SongAbsolute);
        let (events, ump_report) = if midi2 {
            export_ump_midi2(&ir)?
        } else {
            export_ump_midi1(&ir)?
        };
        report.merge(ump_report);
        Ok((events, self.with_hosted_plugin_losses(report)))
    }

    pub fn import_ump(path: &Path) -> Result<(Project, LossReport), InterchangeStudioError> {
        import_project_ump(path)
    }

    pub fn import_ump_events(
        events: &[UmpEvent],
    ) -> Result<(Project, LossReport), InterchangeStudioError> {
        let (ir, mut report) = import_ump_events(events)?;
        let (project, map_report) = interchange_to_project(&ir)?;
        report.merge(map_report);
        Ok((project, report))
    }

    pub fn missing_plugin_placeholders(&self) -> Vec<PlaceholderRecord> {
        if !self.is_open() {
            return Vec::new();
        }
        missing_plugin_placeholder_records(&self.project)
    }
}
