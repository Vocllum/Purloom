use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use purloom_audio_io::{
    atomic_write_stream_with, AssetStore, Dither, ImportedWav, NoopWriteHook, OutputFormat,
    PyramidBuilder, WavWriter, WaveformPyramid, DEFAULT_BUDGET_BYTES, MAX_SAMPLE_RATE,
    MIN_SAMPLE_RATE,
};
use purloom_core::{
    path_key, validate_track_name, AssetId, ChangeSet, Clip, ClipId, ClipMixProps, ClipWarpSpec,
    Command, CueRouting, Device, DeviceId, ExprBreakpoint, LauncherClip, ModuleKind, NewNote,
    NoteClip, NoteExpression, NoteId, Panel, PanelId, Project, SegmentCurve, Suite, SuiteInit,
    Target, Tick, TrackId, TrackKind, TrackMix, WarpPin, WarpStretchMode, MAX_NAME_BYTES, MAX_TIME,
    SUITE_KIND,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile_with_project_fades, prepare_assets, render_blocks, EngineConfig, RenderError,
};
use serde::{Deserialize, Serialize};

use super::{refused, Studio, NO_PROJECT};
use crate::editor::Applied;

pub const FREEZE_SNAPSHOT_PANEL_NAME: &str = "purloom.track_freeze_snapshot";
const FREEZE_SNAPSHOT_SCHEMA: u32 = 1;
const FREEZE_SNAPSHOT_SUITE_NAME: &str = "Frozen Track State";
const MEDIA_DIR: &str = "media";
const RENDER_BLOCK_FRAMES: usize = 4_096;
const STEREO_CHANNELS: u16 = 2;
const DEFAULT_TAIL_SECONDS: f64 = 2.0;
const MAX_TAIL_SECONDS: f64 = 300.0;
const MAX_RENDER_FRAMES: u64 = 1 << 40;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FreezeOptions {
    pub tail_seconds: f64,
    pub sample_rate: Option<u32>,
    pub asset_budget_bytes: u64,
}

impl Default for FreezeOptions {
    fn default() -> Self {
        Self {
            tail_seconds: DEFAULT_TAIL_SECONDS,
            sample_rate: None,
            asset_budget_bytes: DEFAULT_BUDGET_BYTES,
        }
    }
}

impl FreezeOptions {
    pub fn with_tail_seconds(mut self, tail_seconds: f64) -> Self {
        self.tail_seconds = tail_seconds;
        self
    }

    pub fn with_sample_rate(mut self, sample_rate: u32) -> Self {
        self.sample_rate = Some(sample_rate);
        self
    }

    fn validate(&self, preferred_rate: u32) -> Result<(u32, u64), FreezeError> {
        if !self.tail_seconds.is_finite()
            || self.tail_seconds < 0.0
            || self.tail_seconds > MAX_TAIL_SECONDS
        {
            return Err(FreezeError::InvalidOptions(format!(
                "tail_seconds must be finite and within 0..={MAX_TAIL_SECONDS}"
            )));
        }
        let rate = self.sample_rate.unwrap_or(preferred_rate);
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&rate) {
            return Err(FreezeError::InvalidOptions(format!(
                "sample rate {rate} Hz is outside {MIN_SAMPLE_RATE}..={MAX_SAMPLE_RATE} Hz"
            )));
        }
        let tail_frames = (self.tail_seconds * f64::from(rate)).round() as u64;
        Ok((rate, tail_frames))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BounceTarget {
    NewAudioTrack { name: Option<String> },
    ReplaceOnTrack,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreezeError {
    NoProject,
    MissingProjectFolder,
    MissingTrack(TrackId),
    UnsupportedTrackKind(TrackKind),
    AlreadyFrozen(TrackId),
    NotFrozen(TrackId),
    EmptyTrack(TrackId),
    InvalidRange { start: Tick, end: Tick },
    InvalidOptions(String),
    Render(String),
    Io(String),
    Edit(String),
}

impl fmt::Display for FreezeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProject => f.write_str(NO_PROJECT),
            Self::MissingProjectFolder => {
                f.write_str("project has no backing folder for media files")
            }
            Self::MissingTrack(id) => write!(f, "track {} does not exist", id.0),
            Self::UnsupportedTrackKind(kind) => {
                write!(f, "track kind {kind:?} cannot be frozen or bounced")
            }
            Self::AlreadyFrozen(id) => write!(f, "track {} is already frozen", id.0),
            Self::NotFrozen(id) => write!(f, "track {} is not frozen", id.0),
            Self::EmptyTrack(id) => write!(f, "track {} has no audible clips or notes", id.0),
            Self::InvalidRange { start, end } => {
                write!(f, "invalid tick range [{}, {})", start.0, end.0)
            }
            Self::InvalidOptions(msg) => write!(f, "invalid freeze/bounce options: {msg}"),
            Self::Render(msg) => write!(f, "offline render failed: {msg}"),
            Self::Io(msg) => write!(f, "media I/O failed: {msg}"),
            Self::Edit(msg) => write!(f, "project edit rejected: {msg}"),
        }
    }
}

impl std::error::Error for FreezeError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrozenDeviceState {
    pub device_id: DeviceId,
    pub was_enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrozenAudioClip {
    pub original_clip_id: ClipId,
    pub asset: AssetId,
    pub start: Tick,
    pub source_offset: i64,
    pub source_frames: i64,
    pub stretch_length: Option<Tick>,
    pub mix_props: Option<ClipMixProps>,
    pub warp_spec: Option<ClipWarpSpec>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrozenNote {
    pub start: Tick,
    pub length: Tick,
    pub key: u8,
    pub velocity: u8,
    pub expression: Option<NoteExpression>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrozenNoteClip {
    pub original_clip_id: ClipId,
    pub start: Tick,
    pub length: Tick,
    pub notes: Vec<FrozenNote>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrozenTrackRecord {
    pub track_id: TrackId,
    pub frozen_asset_id: AssetId,
    pub frozen_clip_id: ClipId,
    pub snapshot_device_id: DeviceId,
    pub rel_path: String,
    pub start_tick: Tick,
    pub content_end_tick: Tick,
    pub tail_ticks: Tick,
    pub sample_rate: u32,
    pub frames: i64,
    pub device_states: Vec<FrozenDeviceState>,
    pub original_audio_clips: Vec<FrozenAudioClip>,
    pub original_note_clips: Vec<FrozenNoteClip>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FreezeReport {
    pub track_id: TrackId,
    pub asset_id: AssetId,
    pub clip_id: ClipId,
    pub snapshot_device_id: DeviceId,
    pub rel_path: String,
    pub start_tick: Tick,
    pub content_end_tick: Tick,
    pub tail_ticks: Tick,
    pub sample_rate: u32,
    pub frames: i64,
    pub peak: f32,
    pub bypassed_devices: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnfreezeReport {
    pub track_id: TrackId,
    pub removed_clip_id: Option<ClipId>,
    pub removed_asset_id: Option<AssetId>,
    pub restored_audio_clips: Vec<ClipId>,
    pub restored_note_clips: Vec<ClipId>,
    pub restored_devices: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BounceReport {
    pub source_track_id: TrackId,
    pub target_track_id: TrackId,
    pub asset_id: AssetId,
    pub clip_id: ClipId,
    pub rel_path: String,
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub tail_ticks: Tick,
    pub sample_rate: u32,
    pub frames: i64,
    pub peak: f32,
    pub replaced_clips: usize,
}

// --- Serialized snapshot payload persisted in a disabled Suite Panel blob ---

#[derive(Clone, Debug, Serialize, Deserialize)]
struct FreezeSnapshotBlob {
    frozen_asset_id: u64,
    frozen_clip_id: u64,
    rel_path: String,
    start_tick: i64,
    content_end_tick: i64,
    tail_ticks: i64,
    sample_rate: u32,
    frames: i64,
    device_states: Vec<DeviceStateBlob>,
    original_audio_clips: Vec<AudioClipBlob>,
    original_note_clips: Vec<NoteClipBlob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DeviceStateBlob {
    device_id: u64,
    was_enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ClipMixPropsBlob {
    fade_in_ticks: i64,
    fade_out_ticks: i64,
    fade_in_curve: f32,
    fade_out_curve: f32,
    gain_db: f32,
    loop_enabled: bool,
    loop_length_ticks: Option<i64>,
    reverse: bool,
    pitch_semitones: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WarpPinBlob {
    source_frame: u64,
    song_tick: i64,
    locked: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ClipWarpSpecBlob {
    mode: String,
    pins: Vec<WarpPinBlob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct AudioClipBlob {
    original_clip_id: u64,
    asset: u64,
    start: i64,
    source_offset: i64,
    source_frames: i64,
    stretch_length: Option<i64>,
    mix_props: Option<ClipMixPropsBlob>,
    warp_spec: Option<ClipWarpSpecBlob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SegmentCurveBlob {
    kind: String,
    tension: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ExprBreakpointBlob {
    offset_ticks: i64,
    value: f32,
    curve: SegmentCurveBlob,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct NoteExpressionBlob {
    release_velocity: u8,
    pitch_bend_cents: f32,
    timbre: f32,
    pressure: f32,
    pan: f32,
    gain_db: f32,
    chance: f32,
    pitch_envelope: Vec<ExprBreakpointBlob>,
    pressure_envelope: Vec<ExprBreakpointBlob>,
    timbre_envelope: Vec<ExprBreakpointBlob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct NoteBlob {
    start: i64,
    length: i64,
    key: u8,
    velocity: u8,
    expression: Option<NoteExpressionBlob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct NoteClipBlob {
    original_clip_id: u64,
    start: i64,
    length: i64,
    notes: Vec<NoteBlob>,
}

fn encode_warp_mode(mode: WarpStretchMode) -> String {
    match mode {
        WarpStretchMode::Off => "off",
        WarpStretchMode::Uniform => "uniform",
        WarpStretchMode::RePitch => "repitch",
        WarpStretchMode::Beats => "beats",
        WarpStretchMode::Monophonic => "monophonic",
        WarpStretchMode::Polyphonic => "polyphonic",
        WarpStretchMode::Texture => "texture",
    }
    .to_owned()
}

fn decode_warp_mode(raw: &str) -> WarpStretchMode {
    match raw {
        "uniform" => WarpStretchMode::Uniform,
        "repitch" => WarpStretchMode::RePitch,
        "beats" => WarpStretchMode::Beats,
        "monophonic" => WarpStretchMode::Monophonic,
        "polyphonic" => WarpStretchMode::Polyphonic,
        "texture" => WarpStretchMode::Texture,
        _ => WarpStretchMode::Off,
    }
}

fn encode_curve(curve: SegmentCurve) -> SegmentCurveBlob {
    match curve {
        SegmentCurve::Linear => SegmentCurveBlob {
            kind: "linear".to_owned(),
            tension: 0.0,
        },
        SegmentCurve::Hold => SegmentCurveBlob {
            kind: "hold".to_owned(),
            tension: 0.0,
        },
        SegmentCurve::Curve { tension } => SegmentCurveBlob {
            kind: "curve".to_owned(),
            tension,
        },
        SegmentCurve::SCurve { tension } => SegmentCurveBlob {
            kind: "scurve".to_owned(),
            tension,
        },
    }
}

fn decode_curve(blob: &SegmentCurveBlob) -> SegmentCurve {
    match blob.kind.as_str() {
        "hold" => SegmentCurve::Hold,
        "curve" => SegmentCurve::Curve {
            tension: blob.tension,
        }
        .sanitized(),
        "scurve" => SegmentCurve::SCurve {
            tension: blob.tension,
        }
        .sanitized(),
        _ => SegmentCurve::Linear,
    }
}

fn encode_mix_props(props: ClipMixProps) -> ClipMixPropsBlob {
    ClipMixPropsBlob {
        fade_in_ticks: props.fade_in_ticks.0,
        fade_out_ticks: props.fade_out_ticks.0,
        fade_in_curve: props.fade_in_curve,
        fade_out_curve: props.fade_out_curve,
        gain_db: props.gain_db,
        loop_enabled: props.loop_enabled,
        loop_length_ticks: props.loop_length_ticks.map(|t| t.0),
        reverse: props.reverse,
        pitch_semitones: props.pitch_semitones,
    }
}

fn decode_mix_props(blob: &ClipMixPropsBlob) -> ClipMixProps {
    ClipMixProps {
        fade_in_ticks: Tick(blob.fade_in_ticks),
        fade_out_ticks: Tick(blob.fade_out_ticks),
        fade_in_curve: blob.fade_in_curve,
        fade_out_curve: blob.fade_out_curve,
        gain_db: blob.gain_db,
        loop_enabled: blob.loop_enabled,
        loop_length_ticks: blob.loop_length_ticks.map(Tick),
        reverse: blob.reverse,
        pitch_semitones: blob.pitch_semitones,
    }
    .sanitized()
}

fn encode_warp_spec(spec: &ClipWarpSpec) -> ClipWarpSpecBlob {
    ClipWarpSpecBlob {
        mode: encode_warp_mode(spec.mode),
        pins: spec
            .pins
            .iter()
            .map(|pin| WarpPinBlob {
                source_frame: pin.source_frame,
                song_tick: pin.song_tick.0,
                locked: pin.locked,
            })
            .collect(),
    }
}

fn decode_warp_spec(blob: &ClipWarpSpecBlob) -> ClipWarpSpec {
    ClipWarpSpec {
        mode: decode_warp_mode(&blob.mode),
        pins: blob
            .pins
            .iter()
            .map(|pin| WarpPin {
                source_frame: pin.source_frame,
                song_tick: Tick(pin.song_tick),
                locked: pin.locked,
            })
            .collect(),
    }
}

fn encode_expr(expr: &NoteExpression) -> NoteExpressionBlob {
    let enc_env = |env: &[ExprBreakpoint]| -> Vec<ExprBreakpointBlob> {
        env.iter()
            .map(|bp| ExprBreakpointBlob {
                offset_ticks: bp.offset_ticks.0,
                value: bp.value,
                curve: encode_curve(bp.curve),
            })
            .collect()
    };
    NoteExpressionBlob {
        release_velocity: expr.release_velocity,
        pitch_bend_cents: expr.pitch_bend_cents,
        timbre: expr.timbre,
        pressure: expr.pressure,
        pan: expr.pan,
        gain_db: expr.gain_db,
        chance: expr.chance,
        pitch_envelope: enc_env(&expr.pitch_envelope),
        pressure_envelope: enc_env(&expr.pressure_envelope),
        timbre_envelope: enc_env(&expr.timbre_envelope),
    }
}

fn decode_expr(blob: &NoteExpressionBlob) -> NoteExpression {
    let dec_env = |env: &[ExprBreakpointBlob]| -> Vec<ExprBreakpoint> {
        env.iter()
            .map(|bp| ExprBreakpoint {
                offset_ticks: Tick(bp.offset_ticks),
                value: bp.value,
                curve: decode_curve(&bp.curve),
            })
            .collect()
    };
    NoteExpression {
        release_velocity: blob.release_velocity,
        pitch_bend_cents: blob.pitch_bend_cents,
        timbre: blob.timbre,
        pressure: blob.pressure,
        pan: blob.pan,
        gain_db: blob.gain_db,
        chance: blob.chance,
        pitch_envelope: dec_env(&blob.pitch_envelope),
        pressure_envelope: dec_env(&blob.pressure_envelope),
        timbre_envelope: dec_env(&blob.timbre_envelope),
    }
    .sanitized()
}

fn record_to_blob(record: &FrozenTrackRecord) -> FreezeSnapshotBlob {
    FreezeSnapshotBlob {
        frozen_asset_id: record.frozen_asset_id.0,
        frozen_clip_id: record.frozen_clip_id.0,
        rel_path: record.rel_path.clone(),
        start_tick: record.start_tick.0,
        content_end_tick: record.content_end_tick.0,
        tail_ticks: record.tail_ticks.0,
        sample_rate: record.sample_rate,
        frames: record.frames,
        device_states: record
            .device_states
            .iter()
            .map(|s| DeviceStateBlob {
                device_id: s.device_id.0,
                was_enabled: s.was_enabled,
            })
            .collect(),
        original_audio_clips: record
            .original_audio_clips
            .iter()
            .map(|c| AudioClipBlob {
                original_clip_id: c.original_clip_id.0,
                asset: c.asset.0,
                start: c.start.0,
                source_offset: c.source_offset,
                source_frames: c.source_frames,
                stretch_length: c.stretch_length.map(|t| t.0),
                mix_props: c.mix_props.map(encode_mix_props),
                warp_spec: c.warp_spec.as_ref().map(encode_warp_spec),
            })
            .collect(),
        original_note_clips: record
            .original_note_clips
            .iter()
            .map(|nc| NoteClipBlob {
                original_clip_id: nc.original_clip_id.0,
                start: nc.start.0,
                length: nc.length.0,
                notes: nc
                    .notes
                    .iter()
                    .map(|n| NoteBlob {
                        start: n.start.0,
                        length: n.length.0,
                        key: n.key,
                        velocity: n.velocity,
                        expression: n.expression.as_ref().map(encode_expr),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn is_freeze_snapshot_device(device: &Device) -> bool {
    device.kind.as_str() == SUITE_KIND
        && device.inner.as_deref().is_some_and(|suite| {
            suite
                .panels
                .iter()
                .any(|panel| panel.name == FREEZE_SNAPSHOT_PANEL_NAME)
        })
}

fn decode_frozen_track_record(track_id: TrackId, device: &Device) -> Option<FrozenTrackRecord> {
    if device.kind.as_str() != SUITE_KIND {
        return None;
    }
    let suite = device.inner.as_deref()?;
    let panel = suite
        .panels
        .iter()
        .find(|p| p.name == FREEZE_SNAPSHOT_PANEL_NAME)?;
    let blob: FreezeSnapshotBlob = serde_json::from_value(panel.blob.clone()).ok()?;
    Some(FrozenTrackRecord {
        track_id,
        frozen_asset_id: AssetId(blob.frozen_asset_id),
        frozen_clip_id: ClipId(blob.frozen_clip_id),
        snapshot_device_id: device.id,
        rel_path: blob.rel_path,
        start_tick: Tick(blob.start_tick),
        content_end_tick: Tick(blob.content_end_tick),
        tail_ticks: Tick(blob.tail_ticks),
        sample_rate: blob.sample_rate,
        frames: blob.frames,
        device_states: blob
            .device_states
            .iter()
            .map(|s| FrozenDeviceState {
                device_id: DeviceId(s.device_id),
                was_enabled: s.was_enabled,
            })
            .collect(),
        original_audio_clips: blob
            .original_audio_clips
            .iter()
            .map(|c| FrozenAudioClip {
                original_clip_id: ClipId(c.original_clip_id),
                asset: AssetId(c.asset),
                start: Tick(c.start),
                source_offset: c.source_offset,
                source_frames: c.source_frames,
                stretch_length: c.stretch_length.map(Tick),
                mix_props: c.mix_props.as_ref().map(decode_mix_props),
                warp_spec: c.warp_spec.as_ref().map(decode_warp_spec),
            })
            .collect(),
        original_note_clips: blob
            .original_note_clips
            .iter()
            .map(|nc| FrozenNoteClip {
                original_clip_id: ClipId(nc.original_clip_id),
                start: Tick(nc.start),
                length: Tick(nc.length),
                notes: nc
                    .notes
                    .iter()
                    .map(|n| FrozenNote {
                        start: Tick(n.start),
                        length: Tick(n.length),
                        key: n.key,
                        velocity: n.velocity,
                        expression: n.expression.as_ref().map(decode_expr),
                    })
                    .collect(),
            })
            .collect(),
    })
}

pub(super) fn collect_frozen_tracks(project: &Project) -> BTreeMap<TrackId, FrozenTrackRecord> {
    let mut records = BTreeMap::new();
    for track in project.tracks() {
        for device in &track.devices {
            if let Some(record) = decode_frozen_track_record(track.id, device) {
                records.insert(track.id, record);
                break;
            }
        }
    }
    records
}

fn build_snapshot_suite(record: &FrozenTrackRecord) -> Result<Suite, FreezeError> {
    let blob = serde_json::to_value(record_to_blob(record))
        .map_err(|err| FreezeError::Edit(format!("failed to serialize freeze snapshot: {err}")))?;
    Ok(Suite {
        name: FREEZE_SNAPSHOT_SUITE_NAME.to_owned(),
        nodes: Vec::new(),
        node_positions: BTreeMap::new(),
        wires: Vec::new(),
        ports: Vec::new(),
        exposed: Vec::new(),
        panels: vec![Panel {
            id: PanelId(1),
            name: FREEZE_SNAPSHOT_PANEL_NAME.to_owned(),
            schema: FREEZE_SNAPSHOT_SCHEMA,
            bindings: Vec::new(),
            blob,
        }],
        presets: Vec::new(),
        origin: None,
    })
}

// --- Offline render helpers ---

struct BounceRequest {
    track_id: TrackId,
    start_tick: Tick,
    end_tick: Tick,
    target: BounceTarget,
    selected: BTreeSet<ClipId>,
}

struct RenderedWav {
    rel_path: String,
    abs_path: PathBuf,
    content_hash: String,
    sample_rate: u32,
    frames: i64,
    peak: f32,
    pyramid: WaveformPyramid,
}

fn next_media_rel_path(
    folder: &Path,
    project: &Project,
    prefix: &str,
    track_id: TrackId,
    start_rev: u64,
) -> (String, PathBuf) {
    for step in 0u64.. {
        let rev = start_rev.saturating_add(step);
        let rel = format!("{MEDIA_DIR}/{prefix}-{}-{rev}.wav", track_id.0);
        let key = path_key(&rel);
        let in_project = project
            .assets()
            .values()
            .any(|asset| path_key(&asset.rel_path) == key);
        let abs = folder.join(&rel);
        if !in_project && !abs.exists() {
            return (rel, abs);
        }
    }
    unreachable!("u64 revision counter exhausted")
}

fn track_audible_span(project: &Project, track_id: TrackId) -> Option<(Tick, Tick)> {
    let mut min_start: Option<Tick> = None;
    let mut max_end: Option<Tick> = None;
    let mut bump = |start: Tick, end: Tick| {
        if end > start {
            min_start = Some(min_start.map_or(start, |cur| cur.min(start)));
            max_end = Some(max_end.map_or(end, |cur| cur.max(end)));
        }
    };

    for clip in project.clips_on_track(track_id) {
        if let Some(end) = project.clip_end(clip.id) {
            bump(clip.start, end);
        }
    }

    for nc in project.track_note_clips(track_id) {
        let clip_end = nc.start.0.saturating_add(nc.length.0);
        let mut clip_has_audible_note = false;
        let mut clip_note_end = nc.start.0;
        for note in nc.notes() {
            if note.start.0 < nc.length.0 && note.length.0 > 0 {
                let n_start = nc.start.0.saturating_add(note.start.0);
                let n_end = n_start.saturating_add(note.length.0).min(clip_end);
                if n_end > n_start {
                    clip_has_audible_note = true;
                    clip_note_end = clip_note_end.max(n_end);
                }
            }
        }
        if clip_has_audible_note {
            bump(nc.start, Tick(clip_note_end.max(clip_end)));
        }
    }

    match (min_start, max_end) {
        (Some(start), Some(end)) if end > start => Some((start, end)),
        _ => None,
    }
}

fn isolated_track_project(project: &Project, track_id: TrackId) -> Result<Project, FreezeError> {
    let mut isolated = project.snapshot();

    isolated
        .apply(Command::SetCueRouting {
            cue: CueRouting::default(),
        })
        .map_err(|err| FreezeError::Render(err.to_string()))?;

    let all_track_ids: Vec<TrackId> = isolated.tracks().iter().map(|t| t.id).collect();
    for id in &all_track_ids {
        let _ = isolated.apply(Command::SetTrackSends {
            id: *id,
            sends: Vec::new(),
        });
        let _ = isolated.apply(Command::SetTrackParent {
            id: *id,
            parent: None,
        });
    }

    let other_tracks: Vec<TrackId> = all_track_ids
        .into_iter()
        .filter(|&id| id != track_id)
        .collect();

    for other in &other_tracks {
        let take_lanes: Vec<_> = isolated
            .take_lanes()
            .values()
            .filter(|lane| lane.track == *other)
            .map(|lane| lane.id)
            .collect();
        for lane_id in take_lanes {
            let _ = isolated.apply(Command::RemoveTakeLane { id: lane_id });
        }

        let containers: Vec<_> = isolated
            .containers()
            .values()
            .filter(|c| c.track == *other)
            .map(|c| c.id)
            .collect();
        for container_id in containers {
            let _ = isolated.apply(Command::UnpackContainer { id: container_id });
        }

        let audio_clips: Vec<ClipId> = isolated.clips_on_track(*other).map(|c| c.id).collect();
        for clip_id in audio_clips {
            let _ = isolated.apply(Command::RemoveClip { id: clip_id });
        }

        let note_clips: Vec<ClipId> = isolated.track_note_clips(*other).map(|c| c.id).collect();
        for clip_id in note_clips {
            let _ = isolated.apply(Command::RemoveNoteClip { id: clip_id });
        }

        let launcher_slots: Vec<_> = isolated
            .launcher_on_track(*other)
            .map(|(slot, _)| slot)
            .collect();
        for slot in launcher_slots {
            let _ = isolated.apply(Command::ClearLauncherSlot { slot });
        }

        let _ = isolated.apply(Command::RemoveTrack { id: *other });
    }

    // Remove track-fader/pan lanes so freeze/bounce captures clean pre-fader device-chain audio.
    let lanes_to_remove: Vec<_> = isolated
        .lanes()
        .values()
        .filter(|lane| match lane.target {
            Target::Gain(_) | Target::Pan(_) => true,
            Target::Param(ref addr) => isolated.device(addr.device).is_none(),
        })
        .map(|lane| lane.id)
        .collect();
    for lane_id in lanes_to_remove {
        let _ = isolated.apply(Command::RemoveLane { id: lane_id });
    }

    let _ = isolated.apply(Command::SetTrackKind {
        id: track_id,
        kind: TrackKind::AudioOrInstrument,
    });
    isolated
        .apply(Command::SetTrackMix {
            id: track_id,
            mix: TrackMix::default(),
        })
        .map_err(|err| FreezeError::Render(err.to_string()))?;

    Ok(isolated)
}

fn keep_selected_clips(
    project: &mut Project,
    selected: &BTreeSet<ClipId>,
) -> Result<(), FreezeError> {
    let removals: Vec<_> = project
        .clips()
        .keys()
        .filter(|id| !selected.contains(id))
        .map(|&id| Command::RemoveClip { id })
        .chain(
            project
                .note_clips()
                .keys()
                .filter(|id| !selected.contains(id))
                .map(|&id| Command::RemoveNoteClip { id }),
        )
        .collect();
    for command in removals {
        project
            .apply(command)
            .map_err(|err| FreezeError::Edit(err.to_string()))?;
    }
    Ok(())
}

fn mask_isolated_track_to_range(
    isolated: &mut Project,
    track_id: TrackId,
    start_tick: Tick,
    end_tick: Tick,
) -> Result<bool, FreezeError> {
    let mut has_audible = false;

    let audio_clips: Vec<Clip> = isolated.clips_on_track(track_id).copied().collect();
    for clip in audio_clips {
        let Some(clip_end) = isolated.clip_end(clip.id) else {
            continue;
        };
        if clip_end <= start_tick || clip.start >= end_tick {
            let _ = isolated.apply(Command::RemoveClip { id: clip.id });
            continue;
        }
        let keep_start = clip.start.max(start_tick);
        let keep_end = clip_end.min(end_tick);
        if keep_start == clip.start && keep_end == clip_end {
            has_audible = true;
            continue;
        }
        if clip.stretch_length.is_some() {
            isolated
                .apply(Command::CropStretchedClip {
                    id: clip.id,
                    start: keep_start,
                    end: keep_end,
                })
                .map_err(|err| FreezeError::Render(err.to_string()))?;
            has_audible = true;
        } else if let Some(asset) = isolated.assets().get(&clip.asset) {
            let view = isolated
                .tempo_map()
                .at_rate(asset.sample_rate)
                .map_err(|err| FreezeError::Render(err.to_string()))?;
            let orig_start_f = view.frame_at(clip.start);
            let new_start_f = view.frame_at(keep_start);
            let new_end_f = view.frame_at(keep_end);
            let offset_delta = (new_start_f - orig_start_f).clamp(0, clip.source_frames);
            let new_frames = (new_end_f - new_start_f).clamp(0, clip.source_frames - offset_delta);
            if new_frames > 0 {
                isolated
                    .apply(Command::TrimClip {
                        id: clip.id,
                        start: keep_start,
                        source_offset: clip.source_offset + offset_delta,
                        source_frames: new_frames,
                    })
                    .map_err(|err| FreezeError::Render(err.to_string()))?;
                has_audible = true;
            } else {
                let _ = isolated.apply(Command::RemoveClip { id: clip.id });
            }
        }
    }

    let note_clips: Vec<NoteClip> = isolated.track_note_clips(track_id).cloned().collect();
    for nc in note_clips {
        let nc_end = Tick(nc.start.0.saturating_add(nc.length.0));
        if nc_end <= start_tick || nc.start >= end_tick {
            let _ = isolated.apply(Command::RemoveNoteClip { id: nc.id });
            continue;
        }
        let keep_start = nc.start.max(start_tick);
        let keep_end = nc_end.min(end_tick);
        let keep_len = Tick(keep_end.0 - keep_start.0);
        let mut kept_notes = Vec::new();
        for note in nc.notes() {
            if note.start.0 >= nc.length.0 || note.length.0 <= 0 {
                continue;
            }
            let abs_start = nc.start.0.saturating_add(note.start.0);
            let abs_end = abs_start.saturating_add(note.length.0).min(nc_end.0);
            let clipped_start = abs_start.max(keep_start.0);
            let clipped_end = abs_end.min(keep_end.0);
            if clipped_end > clipped_start {
                kept_notes.push(NewNote {
                    start: Tick(clipped_start - keep_start.0),
                    length: Tick(clipped_end - clipped_start),
                    key: note.key,
                    velocity: note.velocity,
                });
            }
        }
        if keep_start == nc.start && keep_end == nc_end {
            if kept_notes.is_empty() {
                let _ = isolated.apply(Command::RemoveNoteClip { id: nc.id });
            } else {
                has_audible = true;
            }
            continue;
        }
        if kept_notes.is_empty() {
            let _ = isolated.apply(Command::RemoveNoteClip { id: nc.id });
        } else {
            has_audible = true;
            if keep_start != nc.start {
                isolated
                    .apply(Command::MoveNoteClip {
                        id: nc.id,
                        start: keep_start,
                    })
                    .map_err(|err| FreezeError::Render(err.to_string()))?;
            }
            if keep_len != nc.length {
                isolated
                    .apply(Command::ResizeNoteClip {
                        id: nc.id,
                        length: keep_len,
                    })
                    .map_err(|err| FreezeError::Render(err.to_string()))?;
            }
            isolated
                .apply(Command::SetNotes {
                    clip: nc.id,
                    notes: kept_notes,
                })
                .map_err(|err| FreezeError::Render(err.to_string()))?;
        }
    }

    Ok(has_audible)
}

#[allow(clippy::too_many_arguments)]
fn render_isolated_to_wav(
    isolated: &Project,
    folder: &Path,
    rel_path: String,
    abs_path: PathBuf,
    rate: u32,
    start_frame: i64,
    total_frames: u64,
    budget_bytes: u64,
) -> Result<RenderedWav, FreezeError> {
    if total_frames == 0 || total_frames > MAX_RENDER_FRAMES {
        return Err(FreezeError::Render(format!(
            "render length {total_frames} frames is outside valid bounds"
        )));
    }
    let media_dir = folder.join(MEDIA_DIR);
    fs::create_dir_all(&media_dir).map_err(|err| FreezeError::Io(err.to_string()))?;

    let mut store = AssetStore::new(folder.to_path_buf(), budget_bytes);
    let registry = ModuleRegistry::builtin();
    prepare_assets(isolated, &mut store, rate)
        .map_err(|err| FreezeError::Render(err.to_string()))?;
    let compiled = compile_with_project_fades(isolated, &store, &registry, rate)
        .map_err(|err| FreezeError::Render(err.to_string()))?;

    let config = EngineConfig {
        voices: 1,
        ..EngineConfig::new(rate)
    };
    let mut pyramid_builder = PyramidBuilder::new(STEREO_CHANNELS);
    let mut peak = 0.0_f32;
    let mut plan_opt = Some(compiled.plan);

    let digest = atomic_write_stream_with(
        &abs_path,
        |out| {
            let plan = plan_opt
                .take()
                .ok_or_else(|| io::Error::other("render plan already consumed"))?;
            let mut wav = WavWriter::new(
                BufWriter::new(out),
                rate,
                STEREO_CHANNELS,
                OutputFormat::Float32,
                Dither::None,
                total_frames,
            )
            .map_err(|err| io::Error::other(err.to_string()))?
            .with_dither_origin(start_frame.max(0) as u64);

            render_blocks(
                config,
                plan,
                start_frame,
                total_frames,
                RENDER_BLOCK_FRAMES,
                |block| {
                    pyramid_builder.push(block);
                    wav.write_frames(block)
                },
            )
            .map_err(|err| match err {
                RenderError::Sink(e) => io::Error::other(e.to_string()),
                RenderError::Engine(e) => io::Error::other(e.to_string()),
            })?;

            let report = wav
                .finish()
                .map_err(|err| io::Error::other(err.to_string()))?;
            peak = report.peak;
            Ok(())
        },
        &mut NoopWriteHook,
    )
    .map_err(|err| FreezeError::Io(err.to_string()))?;

    let frames = i64::try_from(total_frames)
        .map_err(|_| FreezeError::Render("rendered frame count exceeds i64".to_owned()))?;

    Ok(RenderedWav {
        rel_path,
        abs_path,
        content_hash: digest,
        sample_rate: rate,
        frames,
        peak,
        pyramid: pyramid_builder.finish(),
    })
}

fn device_uses_asset(device: &Device, asset: AssetId) -> bool {
    device.assets.values().any(|&id| id == asset)
        || device
            .inner
            .as_deref()
            .is_some_and(|suite| suite.nodes.iter().any(|n| device_uses_asset(n, asset)))
}

fn asset_used_outside_clip(project: &Project, asset: AssetId, ignored_clip: ClipId) -> bool {
    project
        .clips()
        .values()
        .any(|c| c.id != ignored_clip && c.asset == asset)
        || project
            .launcher_slots()
            .values()
            .any(|slot| matches!(slot, LauncherClip::Audio(c) if c.asset == asset))
        || project
            .tracks()
            .iter()
            .flat_map(|t| &t.devices)
            .any(|d| device_uses_asset(d, asset))
}

fn sanitize_bounce_track_name(
    source_name: &str,
    custom: Option<String>,
) -> Result<String, FreezeError> {
    if let Some(name) = custom {
        validate_track_name(&name).map_err(|err| {
            FreezeError::InvalidOptions(format!("invalid target track name: {err}"))
        })?;
        return Ok(name);
    }
    let suffix = " (Bounced)";
    let max_prefix = MAX_NAME_BYTES.saturating_sub(suffix.len());
    let mut prefix = String::new();
    for ch in source_name.chars() {
        if prefix.len() + ch.len_utf8() > max_prefix {
            break;
        }
        prefix.push(ch);
    }
    let candidate = format!("{}{suffix}", prefix.trim_end());
    if validate_track_name(&candidate).is_ok() {
        Ok(candidate)
    } else {
        Ok("Bounced Track".to_owned())
    }
}

fn build_replace_range_commands(
    project: &Project,
    track_id: TrackId,
    start_tick: Tick,
    end_tick: Tick,
    sim: &mut Project,
) -> Result<(Vec<Command>, usize), FreezeError> {
    let mut commands = Vec::new();
    let mut replaced = 0usize;

    let audio_clips: Vec<Clip> = project.clips_on_track(track_id).copied().collect();
    for clip in audio_clips {
        let Some(clip_end) = project.clip_end(clip.id) else {
            continue;
        };
        if clip_end <= start_tick || clip.start >= end_tick {
            continue;
        }
        replaced += 1;

        if clip.start >= start_tick && clip_end <= end_tick {
            let cmd = Command::RemoveClip { id: clip.id };
            sim.apply(cmd.clone())
                .map_err(|err| FreezeError::Edit(err.to_string()))?;
            commands.push(cmd);
            continue;
        }

        if clip.stretch_length.is_some() {
            if clip.start < start_tick && clip_end > end_tick {
                let split = Command::SplitStretchedClip {
                    id: clip.id,
                    at: end_tick,
                };
                sim.apply(split.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(split);

                let crop = Command::CropStretchedClip {
                    id: clip.id,
                    start: clip.start,
                    end: start_tick,
                };
                sim.apply(crop.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(crop);
            } else if clip.start < start_tick {
                let crop = Command::CropStretchedClip {
                    id: clip.id,
                    start: clip.start,
                    end: start_tick,
                };
                sim.apply(crop.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(crop);
            } else {
                let crop = Command::CropStretchedClip {
                    id: clip.id,
                    start: end_tick,
                    end: clip_end,
                };
                sim.apply(crop.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(crop);
            }
            continue;
        }

        let Some(asset) = project.assets().get(&clip.asset) else {
            let cmd = Command::RemoveClip { id: clip.id };
            sim.apply(cmd.clone())
                .map_err(|err| FreezeError::Edit(err.to_string()))?;
            commands.push(cmd);
            continue;
        };
        let view = project
            .tempo_map()
            .at_rate(asset.sample_rate)
            .map_err(|err| FreezeError::Edit(err.to_string()))?;
        let orig_start_f = view.frame_at(clip.start);
        let left_frames = if clip.start < start_tick {
            (view.frame_at(start_tick) - orig_start_f).clamp(0, clip.source_frames)
        } else {
            0
        };
        let right_delta = if clip_end > end_tick {
            (view.frame_at(end_tick) - orig_start_f).clamp(0, clip.source_frames)
        } else {
            clip.source_frames
        };
        let right_frames = (clip.source_frames - right_delta).max(0);

        match (left_frames > 0, right_frames > 0) {
            (true, true) => {
                let trim_left = Command::TrimClip {
                    id: clip.id,
                    start: clip.start,
                    source_offset: clip.source_offset,
                    source_frames: left_frames,
                };
                sim.apply(trim_left.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(trim_left);

                let add_right = Command::AddClip {
                    track: track_id,
                    asset: clip.asset,
                    start: end_tick,
                    source_offset: clip.source_offset + right_delta,
                    source_frames: right_frames,
                };
                sim.apply(add_right.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(add_right);
            }
            (true, false) => {
                let trim_left = Command::TrimClip {
                    id: clip.id,
                    start: clip.start,
                    source_offset: clip.source_offset,
                    source_frames: left_frames,
                };
                sim.apply(trim_left.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(trim_left);
            }
            (false, true) => {
                let trim_right = Command::TrimClip {
                    id: clip.id,
                    start: end_tick,
                    source_offset: clip.source_offset + right_delta,
                    source_frames: right_frames,
                };
                sim.apply(trim_right.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(trim_right);
            }
            (false, false) => {
                let cmd = Command::RemoveClip { id: clip.id };
                sim.apply(cmd.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(cmd);
            }
        }
    }

    let note_clips: Vec<NoteClip> = project.track_note_clips(track_id).cloned().collect();
    for nc in note_clips {
        let nc_end = Tick(nc.start.0.saturating_add(nc.length.0));
        if nc_end <= start_tick || nc.start >= end_tick {
            continue;
        }
        replaced += 1;

        if nc.start >= start_tick && nc_end <= end_tick {
            let cmd = Command::RemoveNoteClip { id: nc.id };
            sim.apply(cmd.clone())
                .map_err(|err| FreezeError::Edit(err.to_string()))?;
            commands.push(cmd);
            continue;
        }

        let slice_notes = |win_start: Tick, win_end: Tick| -> Vec<NewNote> {
            let mut out = Vec::new();
            for note in nc.notes() {
                if note.start.0 >= nc.length.0 || note.length.0 <= 0 {
                    continue;
                }
                let abs_start = nc.start.0.saturating_add(note.start.0);
                let abs_end = abs_start.saturating_add(note.length.0).min(nc_end.0);
                let s = abs_start.max(win_start.0);
                let e = abs_end.min(win_end.0);
                if e > s {
                    out.push(NewNote {
                        start: Tick(s - win_start.0),
                        length: Tick(e - s),
                        key: note.key,
                        velocity: note.velocity,
                    });
                }
            }
            out
        };

        if nc.start < start_tick && nc_end > end_tick {
            let left_len = Tick(start_tick.0 - nc.start.0);
            let left_notes = slice_notes(nc.start, start_tick);
            for cmd in [
                Command::ResizeNoteClip {
                    id: nc.id,
                    length: left_len,
                },
                Command::SetNotes {
                    clip: nc.id,
                    notes: left_notes,
                },
            ] {
                sim.apply(cmd.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(cmd);
            }

            let right_len = Tick(nc_end.0 - end_tick.0);
            let right_notes = slice_notes(end_tick, nc_end);
            let right_clip_id = ClipId(sim.next_id());
            let add_right = Command::AddNoteClip {
                track: track_id,
                start: end_tick,
                length: right_len,
            };
            sim.apply(add_right.clone())
                .map_err(|err| FreezeError::Edit(err.to_string()))?;
            commands.push(add_right);

            if !right_notes.is_empty() {
                let add_notes = Command::AddNotes {
                    clip: right_clip_id,
                    notes: right_notes,
                };
                sim.apply(add_notes.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(add_notes);
            }
        } else if nc.start < start_tick {
            let left_len = Tick(start_tick.0 - nc.start.0);
            let left_notes = slice_notes(nc.start, start_tick);
            for cmd in [
                Command::ResizeNoteClip {
                    id: nc.id,
                    length: left_len,
                },
                Command::SetNotes {
                    clip: nc.id,
                    notes: left_notes,
                },
            ] {
                sim.apply(cmd.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(cmd);
            }
        } else {
            let right_len = Tick(nc_end.0 - end_tick.0);
            let right_notes = slice_notes(end_tick, nc_end);
            for cmd in [
                Command::MoveNoteClip {
                    id: nc.id,
                    start: end_tick,
                },
                Command::ResizeNoteClip {
                    id: nc.id,
                    length: right_len,
                },
                Command::SetNotes {
                    clip: nc.id,
                    notes: right_notes,
                },
            ] {
                sim.apply(cmd.clone())
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
                commands.push(cmd);
            }
        }
    }

    Ok((commands, replaced))
}

impl Studio {
    pub(super) fn refresh_frozen_tracks(&mut self) {
        self.frozen_tracks = collect_frozen_tracks(&self.project);
    }

    pub fn is_track_frozen(&self, track_id: TrackId) -> bool {
        self.is_open() && self.frozen_tracks.contains_key(&track_id)
    }

    pub fn frozen_track_record(&self, track_id: TrackId) -> Option<&FrozenTrackRecord> {
        if !self.is_open() {
            return None;
        }
        self.frozen_tracks.get(&track_id)
    }

    pub fn freeze_track(
        &mut self,
        track_id: TrackId,
        options: FreezeOptions,
    ) -> Result<FreezeReport, FreezeError> {
        if !self.is_open() {
            return Err(FreezeError::NoProject);
        }
        let folder = self
            .folder
            .clone()
            .ok_or(FreezeError::MissingProjectFolder)?;
        let track = self
            .project
            .track(track_id)
            .ok_or(FreezeError::MissingTrack(track_id))?
            .clone();
        if track.kind != TrackKind::AudioOrInstrument {
            return Err(FreezeError::UnsupportedTrackKind(track.kind));
        }
        if self.is_track_frozen(track_id) {
            return Err(FreezeError::AlreadyFrozen(track_id));
        }

        let (rate, tail_frames) = options.validate(self.project.preferred_sample_rate())?;
        let (start_tick, content_end_tick) =
            track_audible_span(&self.project, track_id).ok_or(FreezeError::EmptyTrack(track_id))?;

        let view = self
            .project
            .tempo_map()
            .at_rate(rate)
            .map_err(|err| FreezeError::Render(err.to_string()))?;
        let start_frame = view.frame_at(start_tick).max(0);
        let content_end_frame = view.frame_at(content_end_tick);
        if content_end_frame <= start_frame {
            return Err(FreezeError::EmptyTrack(track_id));
        }
        let content_frames = (content_end_frame - start_frame) as u64;
        let total_frames = content_frames.saturating_add(tail_frames);
        let end_with_tail_tick = view.ceil_tick_at(start_frame + total_frames as i64);
        let tail_ticks = Tick(end_with_tail_tick.0.saturating_sub(content_end_tick.0));

        let isolated = isolated_track_project(&self.project, track_id)?;
        let (rel_path, abs_path) = next_media_rel_path(
            &folder,
            &self.project,
            "freeze-track",
            track_id,
            self.revision.saturating_add(1),
        );
        let rendered = render_isolated_to_wav(
            &isolated,
            &folder,
            rel_path,
            abs_path,
            rate,
            start_frame,
            total_frames,
            options.asset_budget_bytes,
        )?;

        let original_audio_clips: Vec<FrozenAudioClip> = self
            .project
            .clips_on_track(track_id)
            .map(|clip| FrozenAudioClip {
                original_clip_id: clip.id,
                asset: clip.asset,
                start: clip.start,
                source_offset: clip.source_offset,
                source_frames: clip.source_frames,
                stretch_length: clip.stretch_length,
                mix_props: self.project.clip_mix_props(clip.id).copied(),
                warp_spec: self.project.clip_warp_spec(clip.id).cloned(),
            })
            .collect();

        let original_note_clips: Vec<FrozenNoteClip> = self
            .project
            .track_note_clips(track_id)
            .map(|nc| FrozenNoteClip {
                original_clip_id: nc.id,
                start: nc.start,
                length: nc.length,
                notes: nc
                    .notes()
                    .iter()
                    .map(|n| FrozenNote {
                        start: n.start,
                        length: n.length,
                        key: n.key,
                        velocity: n.velocity,
                        expression: self.project.note_expression(n.id).cloned(),
                    })
                    .collect(),
            })
            .collect();

        let device_states: Vec<FrozenDeviceState> = track
            .devices
            .iter()
            .filter(|dev| !is_freeze_snapshot_device(dev))
            .map(|dev| FrozenDeviceState {
                device_id: dev.id,
                was_enabled: dev.enabled,
            })
            .collect();

        let base_next_id = self.project.next_id();
        let frozen_asset_id = AssetId(base_next_id);
        let frozen_clip_id = ClipId(base_next_id.saturating_add(1));
        let snapshot_device_id = DeviceId(base_next_id.saturating_add(2));

        let record = FrozenTrackRecord {
            track_id,
            frozen_asset_id,
            frozen_clip_id,
            snapshot_device_id,
            rel_path: rendered.rel_path.clone(),
            start_tick,
            content_end_tick,
            tail_ticks,
            sample_rate: rendered.sample_rate,
            frames: rendered.frames,
            device_states,
            original_audio_clips,
            original_note_clips,
        };

        let suite = match build_snapshot_suite(&record) {
            Ok(suite) => suite,
            Err(err) => {
                let _ = fs::remove_file(&rendered.abs_path);
                return Err(err);
            }
        };
        let suite_kind =
            ModuleKind::new(SUITE_KIND).map_err(|err| FreezeError::Edit(err.to_string()))?;

        let mut commands = Vec::new();
        for clip in &record.original_audio_clips {
            commands.push(Command::RemoveClip {
                id: clip.original_clip_id,
            });
        }
        for nc in &record.original_note_clips {
            commands.push(Command::RemoveNoteClip {
                id: nc.original_clip_id,
            });
        }
        let mut bypassed_devices = 0usize;
        for state in &record.device_states {
            if state.was_enabled {
                commands.push(Command::SetDeviceEnabled {
                    id: state.device_id,
                    enabled: false,
                });
                bypassed_devices += 1;
            }
        }
        commands.push(Command::AddAsset {
            rel_path: rendered.rel_path.clone(),
            content_hash: rendered.content_hash.clone(),
            channels: STEREO_CHANNELS,
            sample_rate: rendered.sample_rate,
            frames: rendered.frames,
        });
        commands.push(Command::AddClip {
            track: track_id,
            asset: frozen_asset_id,
            start: start_tick,
            source_offset: 0,
            source_frames: rendered.frames,
        });
        commands.push(Command::AddSuiteDevice {
            track: track_id,
            position: track.devices.len(),
            kind: suite_kind,
            module_version: 1,
            params: BTreeMap::new(),
            inner: SuiteInit(suite),
        });
        commands.push(Command::SetDeviceEnabled {
            id: snapshot_device_id,
            enabled: false,
        });

        let applied = self.commit(Command::Batch(commands));
        if !applied.changed {
            let _ = fs::remove_file(&rendered.abs_path);
            return Err(FreezeError::Edit(applied.message.unwrap_or_else(|| {
                "project rejected track freeze batch".to_owned()
            })));
        }

        self.adopt(vec![ImportedWav {
            rel_path: rendered.rel_path.clone(),
            content_hash: rendered.content_hash,
            channels: STEREO_CHANNELS,
            sample_rate: rendered.sample_rate,
            frames: rendered.frames,
            pyramid: rendered.pyramid,
            existing: None,
        }]);

        Ok(FreezeReport {
            track_id,
            asset_id: frozen_asset_id,
            clip_id: frozen_clip_id,
            snapshot_device_id,
            rel_path: rendered.rel_path,
            start_tick,
            content_end_tick,
            tail_ticks,
            sample_rate: rendered.sample_rate,
            frames: rendered.frames,
            peak: rendered.peak,
            bypassed_devices,
        })
    }

    pub fn unfreeze_track(&mut self, track_id: TrackId) -> Result<UnfreezeReport, FreezeError> {
        if !self.is_open() {
            return Err(FreezeError::NoProject);
        }
        if self.project.track(track_id).is_none() {
            return Err(FreezeError::MissingTrack(track_id));
        }
        let record = self
            .frozen_tracks
            .get(&track_id)
            .cloned()
            .ok_or(FreezeError::NotFrozen(track_id))?;

        let mut commands = Vec::new();
        let removed_clip_id = if self.project.clips().contains_key(&record.frozen_clip_id) {
            commands.push(Command::RemoveClip {
                id: record.frozen_clip_id,
            });
            Some(record.frozen_clip_id)
        } else {
            None
        };

        let removed_asset_id = if self.project.assets().contains_key(&record.frozen_asset_id)
            && !asset_used_outside_clip(
                &self.project,
                record.frozen_asset_id,
                record.frozen_clip_id,
            ) {
            commands.push(Command::RemoveAsset {
                id: record.frozen_asset_id,
            });
            Some(record.frozen_asset_id)
        } else {
            None
        };

        if self.project.device(record.snapshot_device_id).is_some() {
            commands.push(Command::RemoveDevice {
                id: record.snapshot_device_id,
            });
        }

        let mut restored_devices = 0usize;
        for state in &record.device_states {
            if let Some(dev) = self.project.device(state.device_id) {
                if dev.enabled != state.was_enabled {
                    commands.push(Command::SetDeviceEnabled {
                        id: state.device_id,
                        enabled: state.was_enabled,
                    });
                    restored_devices += 1;
                }
            }
        }

        let mut next_id = self.project.next_id();
        let mut restored_audio_clips = Vec::with_capacity(record.original_audio_clips.len());
        for orig in &record.original_audio_clips {
            if !self.project.assets().contains_key(&orig.asset) {
                continue;
            }
            let clip_id = ClipId(next_id);
            next_id = next_id.saturating_add(1);
            commands.push(Command::AddClip {
                track: track_id,
                asset: orig.asset,
                start: orig.start,
                source_offset: orig.source_offset,
                source_frames: orig.source_frames,
            });
            if let Some(stretch) = orig.stretch_length {
                commands.push(Command::SetClipStretch {
                    id: clip_id,
                    length: Some(stretch),
                });
            }
            if let Some(props) = orig.mix_props {
                commands.push(Command::SetClipMixProps {
                    clip: clip_id,
                    props: Some(props),
                });
            }
            if let Some(warp) = &orig.warp_spec {
                commands.push(Command::SetClipWarpSpec {
                    clip: clip_id,
                    warp: Some(warp.clone()),
                });
            }
            restored_audio_clips.push(clip_id);
        }

        let mut restored_note_clips = Vec::with_capacity(record.original_note_clips.len());
        for orig in &record.original_note_clips {
            let clip_id = ClipId(next_id);
            next_id = next_id.saturating_add(1);
            commands.push(Command::AddNoteClip {
                track: track_id,
                start: orig.start,
                length: orig.length,
            });
            if !orig.notes.is_empty() {
                let first_note_id = next_id;
                next_id = next_id.saturating_add(orig.notes.len() as u64);
                let new_notes: Vec<NewNote> = orig
                    .notes
                    .iter()
                    .map(|n| NewNote {
                        start: n.start,
                        length: n.length,
                        key: n.key,
                        velocity: n.velocity,
                    })
                    .collect();
                commands.push(Command::AddNotes {
                    clip: clip_id,
                    notes: new_notes,
                });
                for (idx, note) in orig.notes.iter().enumerate() {
                    if let Some(expr) = &note.expression {
                        commands.push(Command::SetNoteExpression {
                            note: NoteId(first_note_id.saturating_add(idx as u64)),
                            expression: Some(expr.clone()),
                        });
                    }
                }
            }
            restored_note_clips.push(clip_id);
        }

        let applied = self.commit(Command::Batch(commands));
        if !applied.changed {
            return Err(FreezeError::Edit(applied.message.unwrap_or_else(|| {
                "project rejected track unfreeze batch".to_owned()
            })));
        }

        Ok(UnfreezeReport {
            track_id,
            removed_clip_id,
            removed_asset_id,
            restored_audio_clips,
            restored_note_clips,
            restored_devices,
        })
    }

    pub fn bounce_range_in_place(
        &mut self,
        track_id: TrackId,
        start_tick: Tick,
        end_tick: Tick,
        target: BounceTarget,
        options: FreezeOptions,
    ) -> Result<BounceReport, FreezeError> {
        let request = BounceRequest {
            track_id,
            start_tick,
            end_tick,
            target,
            selected: BTreeSet::new(),
        };
        let mut reports = self.bounce_batch([request], options)?;
        Ok(reports.remove(0))
    }

    pub(crate) fn bounce_selected_clips(
        &mut self,
        ids: &[ClipId],
        range: Option<(Tick, Tick)>,
    ) -> Result<Vec<BounceReport>, FreezeError> {
        let mut tracks = BTreeMap::new();
        for &id in ids {
            let (track_id, start_tick, end_tick) = if let Some(clip) = self.project.audio_clip(id) {
                (
                    clip.track,
                    clip.start,
                    self.project
                        .clip_end(id)
                        .ok_or(FreezeError::EmptyTrack(clip.track))?,
                )
            } else if let Some(clip) = self.project.note_clip(id) {
                (clip.track, clip.start, Tick(clip.start.0 + clip.length.0))
            } else {
                return Err(FreezeError::Edit("选中的片段已不存在".into()));
            };
            let request = tracks.entry(track_id).or_insert_with(|| BounceRequest {
                track_id,
                start_tick,
                end_tick,
                target: BounceTarget::NewAudioTrack { name: None },
                selected: BTreeSet::new(),
            });
            request.selected.insert(id);
            request.start_tick = request.start_tick.min(start_tick);
            request.end_tick = request.end_tick.max(end_tick);
        }
        if let Some((lo, hi)) = range {
            for r in tracks.values_mut() {
                r.start_tick = lo;
                r.end_tick = hi;
            }
        }
        self.bounce_batch(tracks.into_values(), FreezeOptions::default())
    }

    fn bounce_batch(
        &mut self,
        requests: impl IntoIterator<Item = BounceRequest>,
        options: FreezeOptions,
    ) -> Result<Vec<BounceReport>, FreezeError> {
        let mut sim = self.project.snapshot();
        let mut reports = Vec::new();
        let mut commands = Vec::new();
        let mut waves: Vec<RenderedWav> = Vec::new();
        let result = (|| {
            for request in requests {
                let (report, edits, wav) = self.prepare_bounce(request, options, &mut sim)?;
                reports.push(report);
                commands.extend(edits);
                waves.push(wav);
            }
            if commands.is_empty() {
                return Err(FreezeError::Edit("请先选择要并轨的片段".into()));
            }
            let applied = self.commit(Command::Batch(commands));
            if !applied.changed {
                return Err(FreezeError::Edit(
                    applied
                        .message
                        .unwrap_or_else(|| "工程无法提交并轨结果".into()),
                ));
            }
            Ok(())
        })();
        if let Err(err) = result {
            for wav in waves {
                let _ = fs::remove_file(wav.abs_path);
            }
            return Err(err);
        }
        self.adopt(
            waves
                .into_iter()
                .map(|wav| ImportedWav {
                    rel_path: wav.rel_path,
                    content_hash: wav.content_hash,
                    channels: STEREO_CHANNELS,
                    sample_rate: wav.sample_rate,
                    frames: wav.frames,
                    pyramid: wav.pyramid,
                    existing: None,
                })
                .collect(),
        );
        Ok(reports)
    }

    fn prepare_bounce(
        &self,
        request: BounceRequest,
        options: FreezeOptions,
        sim: &mut Project,
    ) -> Result<(BounceReport, Vec<Command>, RenderedWav), FreezeError> {
        let BounceRequest {
            track_id,
            start_tick,
            end_tick,
            target,
            selected,
        } = request;
        if !self.is_open() {
            return Err(FreezeError::NoProject);
        }
        let folder = self
            .folder
            .clone()
            .ok_or(FreezeError::MissingProjectFolder)?;
        let source_track = self
            .project
            .track(track_id)
            .ok_or(FreezeError::MissingTrack(track_id))?
            .clone();
        if source_track.kind != TrackKind::AudioOrInstrument {
            return Err(FreezeError::UnsupportedTrackKind(source_track.kind));
        }
        if start_tick.0 < 0 || end_tick <= start_tick || end_tick.0 > MAX_TIME {
            return Err(FreezeError::InvalidRange {
                start: start_tick,
                end: end_tick,
            });
        }
        if matches!(target, BounceTarget::ReplaceOnTrack) && self.is_track_frozen(track_id) {
            return Err(FreezeError::AlreadyFrozen(track_id));
        }

        let new_track_name = match &target {
            BounceTarget::NewAudioTrack { name } => Some(sanitize_bounce_track_name(
                &source_track.name,
                name.clone(),
            )?),
            BounceTarget::ReplaceOnTrack => None,
        };

        let (rate, tail_frames) = options.validate(self.project.preferred_sample_rate())?;
        let view = self
            .project
            .tempo_map()
            .at_rate(rate)
            .map_err(|err| FreezeError::Render(err.to_string()))?;
        let start_frame = view.frame_at(start_tick).max(0);
        let end_frame = view.frame_at(end_tick);
        if end_frame <= start_frame {
            return Err(FreezeError::InvalidRange {
                start: start_tick,
                end: end_tick,
            });
        }

        let mut isolated = isolated_track_project(&self.project, track_id)?;
        if !selected.is_empty() {
            keep_selected_clips(&mut isolated, &selected)?;
        }
        let has_audible =
            mask_isolated_track_to_range(&mut isolated, track_id, start_tick, end_tick)?;
        if !has_audible {
            return Err(FreezeError::EmptyTrack(track_id));
        }

        let content_frames = (end_frame - start_frame) as u64;
        let total_frames = content_frames.saturating_add(tail_frames);
        let end_with_tail_tick = view.ceil_tick_at(start_frame + total_frames as i64);
        let tail_ticks = Tick(end_with_tail_tick.0.saturating_sub(end_tick.0));

        let (rel_path, abs_path) = next_media_rel_path(
            &folder,
            &self.project,
            "bounce-track",
            track_id,
            self.revision.saturating_add(1),
        );
        let rendered = render_isolated_to_wav(
            &isolated,
            &folder,
            rel_path,
            abs_path,
            rate,
            start_frame,
            total_frames,
            options.asset_budget_bytes,
        )?;

        let mut commands = Vec::new();
        let (target_track_id, asset_id, clip_id, replaced_clips) = match target {
            BounceTarget::NewAudioTrack { .. } => {
                let name = new_track_name.expect("validated track name");
                let dest_track_id = TrackId(sim.next_id());
                let add_track = Command::AddTrackWithKind {
                    name,
                    kind: TrackKind::AudioOrInstrument,
                    parent_group: source_track.parent_group,
                };
                if let Err(err) = sim.apply(add_track.clone()) {
                    let _ = fs::remove_file(&rendered.abs_path);
                    return Err(FreezeError::Edit(err.to_string()));
                }
                commands.push(add_track);

                let asset_id = AssetId(sim.next_id());
                let add_asset = Command::AddAsset {
                    rel_path: rendered.rel_path.clone(),
                    content_hash: rendered.content_hash.clone(),
                    channels: STEREO_CHANNELS,
                    sample_rate: rendered.sample_rate,
                    frames: rendered.frames,
                };
                if let Err(err) = sim.apply(add_asset.clone()) {
                    let _ = fs::remove_file(&rendered.abs_path);
                    return Err(FreezeError::Edit(err.to_string()));
                }
                commands.push(add_asset);

                let clip_id = ClipId(sim.next_id());
                let add_clip = Command::AddClip {
                    track: dest_track_id,
                    asset: asset_id,
                    start: start_tick,
                    source_offset: 0,
                    source_frames: rendered.frames,
                };
                if let Err(err) = sim.apply(add_clip.clone()) {
                    let _ = fs::remove_file(&rendered.abs_path);
                    return Err(FreezeError::Edit(err.to_string()));
                }
                commands.push(add_clip);

                (dest_track_id, asset_id, clip_id, 0)
            }
            BounceTarget::ReplaceOnTrack => {
                let asset_id = AssetId(sim.next_id());
                let add_asset = Command::AddAsset {
                    rel_path: rendered.rel_path.clone(),
                    content_hash: rendered.content_hash.clone(),
                    channels: STEREO_CHANNELS,
                    sample_rate: rendered.sample_rate,
                    frames: rendered.frames,
                };
                if let Err(err) = sim.apply(add_asset.clone()) {
                    let _ = fs::remove_file(&rendered.abs_path);
                    return Err(FreezeError::Edit(err.to_string()));
                }
                commands.push(add_asset);

                let clip_id = ClipId(sim.next_id());
                let add_clip = Command::AddClip {
                    track: track_id,
                    asset: asset_id,
                    start: start_tick,
                    source_offset: 0,
                    source_frames: rendered.frames,
                };
                if let Err(err) = sim.apply(add_clip.clone()) {
                    let _ = fs::remove_file(&rendered.abs_path);
                    return Err(FreezeError::Edit(err.to_string()));
                }
                commands.push(add_clip);

                let (replace_cmds, replaced) = match build_replace_range_commands(
                    &self.project,
                    track_id,
                    start_tick,
                    end_tick,
                    sim,
                ) {
                    Ok(res) => res,
                    Err(err) => {
                        let _ = fs::remove_file(&rendered.abs_path);
                        return Err(err);
                    }
                };
                commands.extend(replace_cmds);

                (track_id, asset_id, clip_id, replaced)
            }
        };

        let report = BounceReport {
            source_track_id: track_id,
            target_track_id,
            asset_id,
            clip_id,
            rel_path: rendered.rel_path.clone(),
            start_tick,
            end_tick,
            tail_ticks,
            sample_rate: rendered.sample_rate,
            frames: rendered.frames,
            peak: rendered.peak,
            replaced_clips,
        };
        Ok((report, commands, rendered))
    }

    pub fn consolidate_clips(&mut self, clips: &[ClipId], asset_dir: Option<&Path>) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if clips.is_empty() {
            return Applied::default();
        }
        let mut unique_ids = Vec::new();
        let mut seen = BTreeSet::new();
        for &cid in clips {
            if seen.insert(cid) {
                unique_ids.push(cid);
            }
        }

        let all_notes = unique_ids
            .iter()
            .all(|id| self.project.note_clip(*id).is_some());
        if all_notes {
            let Some(first) = self.project.note_clip(unique_ids[0]) else {
                return Applied::default();
            };
            let track = first.track;
            let mut min_start = i64::MAX;
            let mut max_end = 0_i64;
            for &id in &unique_ids {
                let nc = self.project.note_clip(id).expect("checked");
                if nc.track != track {
                    return Applied::failed(&"cannot consolidate clips across different tracks");
                }
                min_start = min_start.min(nc.start.0);
                max_end = max_end.max(nc.start.0.saturating_add(nc.length.0));
            }
            let start_tick = Tick(min_start.max(0));
            let length = Tick((max_end - start_tick.0).clamp(1, MAX_TIME - start_tick.0));

            let mut merged_notes: Vec<(NewNote, Option<NoteExpression>)> = Vec::new();
            for &id in &unique_ids {
                let nc = self.project.note_clip(id).expect("checked");
                let offset = nc.start.0 - start_tick.0;
                for note in nc.notes() {
                    let rel_start = note.start.0.saturating_add(offset).clamp(0, length.0 - 1);
                    let max_len = (length.0 - rel_start).max(1);
                    let expr = self
                        .project
                        .note_expression(note.id)
                        .filter(|e| !e.is_default())
                        .cloned();
                    merged_notes.push((
                        NewNote {
                            start: Tick(rel_start),
                            length: Tick(note.length.0.clamp(1, max_len)),
                            key: note.key,
                            velocity: note.velocity,
                        },
                        expr,
                    ));
                }
            }
            merged_notes.sort_by_key(|(n, _)| (n.start, n.key));

            let mut sim = self.project.snapshot();
            let new_clip_id = ClipId(sim.next_id());
            let mut commands = Vec::new();
            let add_clip = Command::AddNoteClip {
                track,
                start: start_tick,
                length,
            };
            if let Err(err) = sim.apply(add_clip.clone()) {
                return Applied::failed(&err);
            }
            commands.push(add_clip);

            if !merged_notes.is_empty() {
                let new_notes: Vec<NewNote> = merged_notes.iter().map(|(n, _)| *n).collect();
                let first_new_note_id = sim.next_id();
                let add_notes = Command::AddNotes {
                    clip: new_clip_id,
                    notes: new_notes,
                };
                if let Err(err) = sim.apply(add_notes.clone()) {
                    return Applied::failed(&err);
                }
                commands.push(add_notes);
                for (idx, (_, expr_opt)) in merged_notes.into_iter().enumerate() {
                    if let Some(expr) = expr_opt {
                        let nid = NoteId(first_new_note_id + idx as u64);
                        commands.push(Command::SetNoteExpression {
                            note: nid,
                            expression: Some(expr),
                        });
                    }
                }
            }
            if let Some(color) = self.project.clip_color(unique_ids[0]) {
                commands.push(Command::SetClipColor {
                    clip: new_clip_id,
                    color: Some(color),
                });
            }
            for &old_id in &unique_ids {
                commands.push(Command::RemoveNoteClip { id: old_id });
            }
            return self.commit(Command::Batch(commands));
        }

        // Audio / mixed clip consolidation via offline render to WAV
        let folder = match self
            .folder
            .clone()
            .or_else(|| asset_dir.map(Path::to_path_buf))
        {
            Some(f) => f,
            None => return Applied::failed(&FreezeError::MissingProjectFolder),
        };
        let mut target_track: Option<TrackId> = None;
        let mut min_start = i64::MAX;
        let mut max_end = 0_i64;
        for &id in &unique_ids {
            if let Some(ac) = self.project.audio_clip(id) {
                if let Some(t) = target_track {
                    if t != ac.track {
                        return Applied::failed(
                            &"cannot consolidate clips across different tracks",
                        );
                    }
                } else {
                    target_track = Some(ac.track);
                }
                let end = self.project.clip_end(id).unwrap_or(ac.start);
                min_start = min_start.min(ac.start.0);
                max_end = max_end.max(end.0);
            } else if let Some(nc) = self.project.note_clip(id) {
                if let Some(t) = target_track {
                    if t != nc.track {
                        return Applied::failed(
                            &"cannot consolidate clips across different tracks",
                        );
                    }
                } else {
                    target_track = Some(nc.track);
                }
                min_start = min_start.min(nc.start.0);
                max_end = max_end.max(nc.start.0.saturating_add(nc.length.0));
            } else {
                return Applied::failed(&purloom_core::Error::MissingClip(id));
            }
        }
        let Some(track_id) = target_track else {
            return Applied::default();
        };
        if self.is_track_frozen(track_id) {
            return Applied::failed(&FreezeError::AlreadyFrozen(track_id));
        }
        if max_end <= min_start {
            return Applied::default();
        }
        let start_tick = Tick(min_start.max(0));
        let end_tick = Tick(max_end.min(MAX_TIME));

        let mut isolated = match isolated_track_project(&self.project, track_id) {
            Ok(p) => p,
            Err(err) => return Applied::failed(&err),
        };
        let selected_set: BTreeSet<ClipId> = unique_ids.iter().copied().collect();
        if let Err(err) = keep_selected_clips(&mut isolated, &selected_set) {
            return Applied::failed(&err);
        }
        if let Err(err) =
            mask_isolated_track_to_range(&mut isolated, track_id, start_tick, end_tick)
        {
            return Applied::failed(&err);
        }

        let rate = self.project.preferred_sample_rate();
        let Ok(view) = self.project.tempo_map().at_rate(rate) else {
            return Applied::failed(&"invalid project sample rate");
        };
        let start_frame = view.frame_at(start_tick).max(0);
        let end_frame = view.frame_at(end_tick);
        if end_frame <= start_frame {
            return Applied::default();
        }
        let total_frames = (end_frame - start_frame) as u64;
        let (rel_path, abs_path) = next_media_rel_path(
            &folder,
            &self.project,
            "consolidate",
            track_id,
            self.revision.saturating_add(1),
        );
        let rendered = match render_isolated_to_wav(
            &isolated,
            &folder,
            rel_path,
            abs_path,
            rate,
            start_frame,
            total_frames,
            DEFAULT_BUDGET_BYTES,
        ) {
            Ok(r) => r,
            Err(err) => return Applied::failed(&err),
        };

        let mut sim = self.project.snapshot();
        let mut commands = Vec::new();
        let asset_id = AssetId(sim.next_id());
        let add_asset = Command::AddAsset {
            rel_path: rendered.rel_path.clone(),
            content_hash: rendered.content_hash.clone(),
            channels: STEREO_CHANNELS,
            sample_rate: rendered.sample_rate,
            frames: rendered.frames,
        };
        if let Err(err) = sim.apply(add_asset.clone()) {
            let _ = fs::remove_file(&rendered.abs_path);
            return Applied::failed(&err);
        }
        commands.push(add_asset);

        let new_clip_id = ClipId(sim.next_id());
        let add_clip = Command::AddClip {
            track: track_id,
            asset: asset_id,
            start: start_tick,
            source_offset: 0,
            source_frames: rendered.frames,
        };
        if let Err(err) = sim.apply(add_clip.clone()) {
            let _ = fs::remove_file(&rendered.abs_path);
            return Applied::failed(&err);
        }
        commands.push(add_clip);

        if let Some(color) = self.project.clip_color(unique_ids[0]) {
            commands.push(Command::SetClipColor {
                clip: new_clip_id,
                color: Some(color),
            });
        }

        for &id in &unique_ids {
            if self.project.audio_clip(id).is_some() {
                commands.push(Command::RemoveClip { id });
            } else if self.project.note_clip(id).is_some() {
                commands.push(Command::RemoveNoteClip { id });
            }
        }

        let applied = self.commit(Command::Batch(commands));
        if !applied.changed {
            let _ = fs::remove_file(&rendered.abs_path);
            return applied;
        }
        self.adopt(vec![ImportedWav {
            rel_path: rendered.rel_path,
            content_hash: rendered.content_hash,
            channels: STEREO_CHANNELS,
            sample_rate: rendered.sample_rate,
            frames: rendered.frames,
            pyramid: rendered.pyramid,
            existing: None,
        }]);
        applied
    }

    pub fn bounce_selection_or_track(
        &mut self,
        track: TrackId,
        clips: &[ClipId],
        out_dir: Option<&Path>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if self.project.track(track).is_none() {
            return Applied::failed(&FreezeError::MissingTrack(track));
        }
        let mut min_start = i64::MAX;
        let mut max_end = 0_i64;
        if clips.is_empty() {
            for clip in self.project.clips_on_track(track) {
                let end = self.project.clip_end(clip.id).unwrap_or(clip.start);
                min_start = min_start.min(clip.start.0);
                max_end = max_end.max(end.0);
            }
            for nc in self
                .project
                .note_clips()
                .values()
                .filter(|nc| nc.track == track)
            {
                min_start = min_start.min(nc.start.0);
                max_end = max_end.max(nc.start.0.saturating_add(nc.length.0));
            }
        } else {
            for &id in clips {
                if let Some(ac) = self.project.audio_clip(id) {
                    if ac.track != track {
                        return Applied::failed(&"clip does not belong to target track");
                    }
                    let end = self.project.clip_end(id).unwrap_or(ac.start);
                    min_start = min_start.min(ac.start.0);
                    max_end = max_end.max(end.0);
                } else if let Some(nc) = self.project.note_clip(id) {
                    if nc.track != track {
                        return Applied::failed(&"clip does not belong to target track");
                    }
                    min_start = min_start.min(nc.start.0);
                    max_end = max_end.max(nc.start.0.saturating_add(nc.length.0));
                } else {
                    return Applied::failed(&purloom_core::Error::MissingClip(id));
                }
            }
        }
        if max_end <= min_start {
            return Applied::failed(&FreezeError::EmptyTrack(track));
        }
        let start_tick = Tick(min_start.max(0));
        let end_tick = Tick(max_end.min(MAX_TIME));
        let restore_folder = if self.folder.is_none() {
            if let Some(dir) = out_dir {
                self.folder = Some(dir.to_path_buf());
                true
            } else {
                false
            }
        } else {
            false
        };
        let result = self.bounce_range_in_place(
            track,
            start_tick,
            end_tick,
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default(),
        );
        if restore_folder {
            self.folder = None;
        }
        match result {
            Ok(report) => Applied {
                changed: true,
                changes: ChangeSet {
                    global: true,
                    tracks: BTreeSet::from([report.target_track_id]),
                    created: vec![
                        report.target_track_id.0,
                        report.asset_id.0,
                        report.clip_id.0,
                    ],
                    ..ChangeSet::default()
                },
                ..Applied::default()
            },
            Err(err) => Applied::failed(&err),
        }
    }
}
