use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use purloom_audio_io::{
    atomic_write_stream_with, AssetIntegrity, AssetStore, Dither, ImportedWav, NoopWriteHook,
    OutputFormat, PyramidBuilder, WavWriter, WaveformPyramid, DEFAULT_BUDGET_BYTES,
    MAX_SAMPLE_RATE, MIN_SAMPLE_RATE,
};
use purloom_core::{
    path_key, validate_track_name, AssetId, ChangeSet, Clip, ClipId, ClipMixProps, ClipWarpSpec,
    Command, CueRouting, Device, DeviceId, ExprBreakpoint, LaneId, LauncherClip, ModuleKind,
    NewNote, NoteClip, NoteExpression, NoteId, Panel, Project, SegmentCurve, Suite, SuiteInit,
    Target, Tick, TrackId, TrackKind, TrackMix, WarpPin, WarpStretchMode, MAX_NAME_BYTES, MAX_TIME,
    SUITE_KIND,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile_offline_mix_with_stops, prepare_assets, render_blocks, EngineConfig, HostedPluginSlot,
    OfflineInputStops, OfflineLoopEnd, OfflineTakeEnd, RenderError,
};
use serde::{Deserialize, Serialize};

use super::{refused, Studio, NO_PROJECT};
use crate::editor::{Applied, RangeEdit, RangePlan};

pub const FREEZE_SNAPSHOT_PANEL_NAME: &str = Panel::FREEZE_SNAPSHOT_NAME;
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrozenTakeBinding {
    pub lane: LaneId,
    pub source_clip: Option<ClipId>,
    pub active_ranges: Vec<(Tick, Tick, ClipId)>,
}

pub type FrozenSampleBindings = BTreeMap<(DeviceId, String), AssetId>;

fn active_samples(device: &Device, samples: &mut FrozenSampleBindings) {
    for (slot, asset) in &device.assets {
        samples.insert((device.id, slot.as_str().to_owned()), *asset);
    }
    if let Some(inner) = &device.inner {
        for child in inner.nodes.iter().filter(|child| child.enabled) {
            active_samples(child, samples);
        }
    }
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
    pub original_takes: Vec<FrozenTakeBinding>,
    pub original_samples: FrozenSampleBindings,
}

impl FrozenTrackRecord {
    fn needs_asset(&self, asset: AssetId) -> bool {
        self.original_audio_clips
            .iter()
            .any(|clip| clip.asset == asset)
            || self.original_samples.values().any(|&id| id == asset)
    }

    fn check_frozen_clip(&self, project: &Project) -> Result<(), FreezeError> {
        let Some(clip) = project.clips().get(&self.frozen_clip_id) else {
            return Ok(());
        };
        if clip.track != self.track_id
            || clip.asset != self.frozen_asset_id
            || clip.start != self.start_tick
            || clip.source_offset != 0
            || clip.source_frames != self.frames
            || clip.stretch_length.is_some()
            || project
                .clip_mix_props(clip.id)
                .is_some_and(|props| *props != ClipMixProps::default())
            || project.clip_warp_spec(clip.id).is_some()
            || project.container_of_clip(clip.id).is_some()
            || project.clip_links().contains_key(&clip.id)
        {
            return Err(FreezeError::InvalidOptions(
                "冻结片段已移动或编辑。请先撤销改动，或另存已编辑的片段并移除冻结片段后再解冻。"
                    .into(),
            ));
        }
        Ok(())
    }

    fn check_original_media(
        &self,
        project: &Project,
        folder: Option<&Path>,
    ) -> Result<(), FreezeError> {
        let mut current = FrozenSampleBindings::new();
        let mut sources: BTreeSet<_> = self
            .original_audio_clips
            .iter()
            .map(|clip| clip.asset)
            .collect();
        let track = project
            .track(self.track_id)
            .ok_or(FreezeError::MissingTrack(self.track_id))?;
        let devices: BTreeMap<_, _> = track
            .devices
            .iter()
            .map(|device| (device.id, device))
            .collect();
        for state in self.device_states.iter().filter(|state| state.was_enabled) {
            let device = devices.get(&state.device_id).ok_or_else(|| {
                FreezeError::InvalidOptions(format!(
                    "原设备 #{} 已移除或移到别轨。请先还原设备，冻结音频已保留。",
                    state.device_id.0
                ))
            })?;
            active_samples(device, &mut current);
        }
        if self
            .original_samples
            .iter()
            .any(|(slot, id)| current.get(slot) != Some(id))
        {
            return Err(FreezeError::InvalidOptions(
                "冻结后音源的采样分配已更改。请先还原原采样，冻结音频已保留。".into(),
            ));
        }
        sources.extend(current.into_values());
        if sources.is_empty() {
            return Ok(());
        }
        let root = folder.ok_or(FreezeError::MissingProjectFolder)?;
        let store = AssetStore::new(root.to_path_buf(), DEFAULT_BUDGET_BYTES);
        for id in sources {
            let asset = project.assets().get(&id).ok_or_else(|| {
                FreezeError::InvalidOptions(format!(
                    "原素材 #{} 已移除。请先恢复素材，冻结音频已保留。",
                    id.0
                ))
            })?;
            if !matches!(store.probe_asset(asset), AssetIntegrity::Ok { .. }) {
                return Err(FreezeError::InvalidOptions(format!(
                    "原素材 #{} 缺失或已改变。请恢复原文件后再解冻，冻结音频已保留。",
                    id.0
                )));
            }
        }
        Ok(())
    }

    fn restore_takes(
        &self,
        project: &Project,
        audio: &[ClipId],
        notes: &[ClipId],
        commands: &mut Vec<Command>,
    ) -> Result<(), FreezeError> {
        let conflict = || {
            FreezeError::InvalidOptions(
                "冻结后录音分轨已改动。请先还原分轨，冻结音频已保留。".into(),
            )
        };
        if project.take_lanes().values().any(|lane| {
            lane.source_clip == Some(self.frozen_clip_id)
                || lane
                    .active_ranges
                    .iter()
                    .any(|&(_, _, id)| id == self.frozen_clip_id)
        }) {
            return Err(conflict());
        }
        if self.original_takes.is_empty() {
            return Ok(());
        }
        let ids: BTreeMap<_, _> = self
            .original_audio_clips
            .iter()
            .map(|clip| clip.original_clip_id)
            .chain(
                self.original_note_clips
                    .iter()
                    .map(|clip| clip.original_clip_id),
            )
            .zip(audio.iter().chain(notes).copied())
            .collect();
        let remap = |id: ClipId| {
            ids.get(&id).copied().ok_or_else(|| {
                FreezeError::InvalidOptions("录音分轨找不到对应的原片段，冻结音频已保留。".into())
            })
        };
        let mut seen = BTreeSet::new();
        for binding in &self.original_takes {
            let unchanged = project.take_lanes().get(&binding.lane).is_some_and(|lane| {
                lane.track == self.track_id
                    && lane.source_clip.is_none()
                    && lane.active_ranges.is_empty()
            });
            if !unchanged || !seen.insert(binding.lane) {
                return Err(conflict());
            }
            if let Some(clip) = binding.source_clip {
                commands.push(Command::SetTakeLaneSourceClip {
                    id: binding.lane,
                    source_clip: Some(remap(clip)?),
                });
            }
            if !binding.active_ranges.is_empty() {
                let active_ranges = binding
                    .active_ranges
                    .iter()
                    .map(|&(a, b, c)| Ok((a, b, remap(c)?)))
                    .collect::<Result<Vec<_>, FreezeError>>()?;
                commands.push(Command::SetCompRegion {
                    take_lane: binding.lane,
                    active_ranges,
                });
            }
        }
        Ok(())
    }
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    original_takes: Vec<TakeBindingBlob>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    original_samples: Vec<(u64, String, u64)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TakeBindingBlob {
    lane: u64,
    source_clip: Option<u64>,
    active_ranges: Vec<(i64, i64, u64)>,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    muted: bool,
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
        muted: props.muted,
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
        muted: blob.muted,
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
        original_samples: record
            .original_samples
            .iter()
            .map(|((device, slot), asset)| (device.0, slot.clone(), asset.0))
            .collect(),
        original_takes: record
            .original_takes
            .iter()
            .map(|binding| TakeBindingBlob {
                lane: binding.lane.0,
                source_clip: binding.source_clip.map(|clip| clip.0),
                active_ranges: binding
                    .active_ranges
                    .iter()
                    .map(|&(a, b, c)| (a.0, b.0, c.0))
                    .collect(),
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
        && device
            .inner
            .as_deref()
            .is_some_and(|suite| suite.panels.iter().any(Panel::is_freeze_snapshot))
}

fn decode_frozen_track_record(track_id: TrackId, device: &Device) -> Option<FrozenTrackRecord> {
    if device.kind.as_str() != SUITE_KIND {
        return None;
    }
    let suite = device.inner.as_deref()?;
    let panel = suite.panels.iter().find(|p| p.is_freeze_snapshot())?;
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
        original_samples: blob
            .original_samples
            .into_iter()
            .map(|(device, slot, asset)| ((DeviceId(device), slot), AssetId(asset)))
            .collect(),
        original_takes: blob
            .original_takes
            .into_iter()
            .map(|binding| FrozenTakeBinding {
                lane: LaneId(binding.lane),
                source_clip: binding.source_clip.map(ClipId),
                active_ranges: binding
                    .active_ranges
                    .into_iter()
                    .map(|(a, b, c)| (Tick(a), Tick(b), ClipId(c)))
                    .collect(),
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

fn build_snapshot_suite(
    record: &FrozenTrackRecord,
    content_hash: &str,
) -> Result<Suite, FreezeError> {
    let muted = record
        .original_audio_clips
        .iter()
        .any(|clip| clip.mix_props.is_some_and(|props| props.muted));
    let panel = Panel::freeze_snapshot(
        record_to_blob(record),
        muted,
        record.track_id,
        record.snapshot_device_id,
        content_hash,
    )
    .map_err(|err| FreezeError::Edit(format!("failed to serialize freeze snapshot: {err}")))?;
    Ok(Suite {
        name: FREEZE_SNAPSHOT_SUITE_NAME.to_owned(),
        nodes: Vec::new(),
        node_positions: BTreeMap::new(),
        wires: Vec::new(),
        ports: Vec::new(),
        exposed: Vec::new(),
        panels: vec![panel],
        presets: Vec::new(),
        origin: None,
    })
}

// --- Offline render helpers ---

struct BounceRequest {
    track_id: TrackId,
    explicit_range: bool,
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

struct TrackSpan {
    start: Tick,
    end: Tick,
    warmup: Tick,
}

fn track_audible_span(
    project: &Project,
    track_id: TrackId,
    view: &purloom_core::RateMap,
    tail_frames: u64,
) -> Option<TrackSpan> {
    let mut min_start: Option<Tick> = None;
    let mut max_end: Option<Tick> = None;
    let mut first_attack = Tick(i64::MAX);
    let mut bump = |start: Tick, end: Tick, attack: Tick| {
        if end > start {
            first_attack = first_attack.min(attack);
            min_start = Some(min_start.map_or(start, |cur| cur.min(start)));
            max_end = Some(max_end.map_or(end, |cur| cur.max(end)));
        }
    };

    let muted = |id| project.clip_mix_props(id).is_some_and(|mix| mix.muted);
    let mut take_sources = BTreeSet::new();
    let mut take_ends = BTreeMap::new();
    for lane in project
        .take_lanes()
        .values()
        .filter(|lane| lane.track == track_id)
    {
        take_sources.extend(lane.source_clip);
        for &(start, end, id) in &lane.active_ranges {
            take_sources.insert(id);
            if muted(id) {
                continue;
            }
            if let Some(clip) = project
                .clips()
                .get(&id)
                .filter(|clip| clip.track == track_id)
            {
                if let Some(stop) = *take_ends
                    .entry(id)
                    .or_insert_with(|| purloom_engine::playback_clip_end(project, id, Some(view)))
                {
                    let onset = start.max(clip.start);
                    bump(onset, end.min(stop), onset);
                }
            }
        }
    }
    for clip in project.clips_on_track(track_id) {
        if !take_sources.contains(&clip.id) && !muted(clip.id) {
            if let Some(end) = purloom_engine::playback_clip_end(project, clip.id, Some(view)) {
                bump(clip.start, end, clip.start);
            }
        }
    }

    let note_takes = purloom_engine::note_take_spans(project, view, track_id);
    let mut warmup = None;
    let mut earliest_unused = Tick(i64::MAX);
    for clip in project.track_note_clips(track_id) {
        match note_takes.get(&clip.id).copied() {
            Some(Some((start, end))) => {
                bump(start, end, start);

                warmup = Some(warmup.map_or(clip.start, |old: Tick| old.min(clip.start)));
            }
            Some(None) => earliest_unused = earliest_unused.min(clip.start),
            None => {
                if let Some(note) = clip.notes().first().filter(|note| note.start < clip.length) {
                    bump(
                        clip.start,
                        clip.start + clip.length,
                        clip.start + note.start,
                    );
                }
            }
        }
    }

    match (min_start, max_end) {
        (Some(mut start), Some(end)) if end > start => {
            if start > Tick(0) && (warmup.is_some() || earliest_unused < start) {
                let guard = (i64::from(view.rate()) * i64::from(project.edge_fades().length_us)
                    + 500_000)
                    / 1_000_000;
                if guard > 0 && (tail_frames > 0 || view.frame_at(end) - view.frame_at(start) > 1) {
                    start = view
                        .tick_at(view.frame_at(first_attack) - guard)
                        .clamp(Tick(0), start);
                }
            }
            Some(TrackSpan {
                start,
                end,
                warmup: warmup.unwrap_or(start).min(start),
            })
        }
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

fn print_inputs_to_stop(
    isolated: &Project,
    track: TrackId,
    start: Tick,
    end: Tick,
    explicit_range: bool,
    view: &purloom_core::RateMap,
) -> (BTreeSet<ClipId>, BTreeSet<ClipId>) {
    let mut ids: BTreeSet<_> = isolated
        .clips_on_track(track)
        .filter(|clip| {
            clip.start < end
                && isolated
                    .clip_end(clip.id)
                    .is_some_and(|at| at > start && (at > end || (explicit_range && at == end)))
                && crate::editor::is_plain_loop(isolated, clip)
                && !isolated
                    .clip_mix_props(clip.id)
                    .is_some_and(|mix| mix.muted)
        })
        .map(|clip| clip.id)
        .collect();
    let mut takes = BTreeSet::new();
    let take_ids: BTreeSet<_> = isolated
        .take_lanes()
        .values()
        .filter(|l| l.track == track)
        .flat_map(|lane| {
            lane.source_clip
                .into_iter()
                .chain(lane.active_ranges.iter().map(|&(_, _, id)| id))
        })
        .collect();
    for id in take_ids {
        ids.remove(&id);
        if isolated.audio_clip(id).is_some_and(|c| {
            if isolated
                .clip_warp_spec(id)
                .is_some_and(|w| w.mode != WarpStretchMode::Off)
            {
                return c.start < end
                    && purloom_engine::playback_clip_end(isolated, id, Some(view))
                        .is_some_and(|at| at > start);
            }
            c.stretch_length.is_none()
                && c.start < end
                && (isolated.clip_end(id).is_some_and(|at| at > start) || {
                    let Some(asset) = isolated.assets().get(&c.asset) else {
                        return false;
                    };
                    let available = purloom_audio_io::resampled_frames(
                        asset.frames as u64,
                        asset.sample_rate,
                        view.rate(),
                    );
                    purloom_engine::place_clip(view, c, asset.sample_rate, available)
                        .is_ok_and(|span| span.start + span.frames as i64 > view.frame_at(start))
                })
        }) {
            takes.insert(id);
        }
    }
    (ids, takes)
}

fn mask_isolated_track_to_range(
    isolated: &mut Project,
    track_id: TrackId,
    start_tick: Tick,
    end_tick: Tick,
    loop_inputs: &BTreeSet<ClipId>,
    take_inputs: &BTreeSet<ClipId>,
    view: &purloom_core::RateMap,
) -> Result<Option<Tick>, FreezeError> {
    let mut earliest = None;
    let mut include =
        |tick: Tick| earliest = Some(earliest.map_or(tick, |old: Tick| old.min(tick)));

    let audio_clips: Vec<Clip> = isolated.clips_on_track(track_id).copied().collect();
    for clip in audio_clips {
        let warp = isolated
            .clip_warp_spec(clip.id)
            .is_some_and(|w| w.mode != WarpStretchMode::Off);
        let clip_end = if clip.start >= end_tick {
            None
        } else {
            Some(
                purloom_engine::playback_clip_end(isolated, clip.id, Some(view))
                    .ok_or_else(|| FreezeError::Render("无法确定并轨片段的播放范围。".into()))?,
            )
        };
        let Some(clip_end) =
            clip_end.filter(|&at| at > start_tick || take_inputs.contains(&clip.id))
        else {
            isolated
                .apply(Command::RemoveClip { id: clip.id })
                .map_err(|e| FreezeError::Edit(e.to_string()))?;
            continue;
        };
        if !warp
            && clip_end > end_tick
            && !loop_inputs.contains(&clip.id)
            && !take_inputs.contains(&clip.id)
        {
            if isolated.clip_links().contains_key(&clip.id) {
                isolated
                    .apply(Command::MakeClipUnique { id: clip.id })
                    .map_err(|err| FreezeError::Edit(err.to_string()))?;
            }
            let commands =
                crate::editor::trim_warped_clip_commands(isolated, &clip, clip.start, end_tick)
                    .ok_or_else(|| FreezeError::Render("无法裁剪并轨区间".into()))?;
            isolated
                .apply(Command::Batch(commands))
                .map_err(|e| FreezeError::Render(e.to_string()))?;
        }
        include(clip.start);
    }

    let note_takes = purloom_engine::note_take_spans(isolated, view, track_id);
    let note_clips: Vec<NoteClip> = isolated.track_note_clips(track_id).cloned().collect();
    for nc in note_clips {
        match note_takes.get(&nc.id).copied() {
            Some(None) => continue,
            Some(Some((start, end))) if start >= start_tick && end <= end_tick => {
                include(nc.start);
                continue;
            }
            _ => {}
        }
        let mut removed = Vec::new();
        let mut shortened = Vec::new();
        let limit = nc.length.0.min(end_tick.0 - nc.start.0);
        for &note in nc.notes() {
            let end = (note.start.0 + note.length.0).min(limit);
            if note.start.0 >= end || nc.start.0 + end <= start_tick.0 {
                removed.push(note.id);
                continue;
            }
            include(nc.start + note.start);
            if end < note.start.0 + note.length.0 {
                shortened.push(purloom_core::Note {
                    length: Tick(end - note.start.0),
                    ..note
                });
            }
        }
        if !removed.is_empty() {
            isolated
                .apply(Command::RemoveNotes {
                    clip: nc.id,
                    ids: removed,
                })
                .map_err(|err| FreezeError::Render(err.to_string()))?;
        }
        if !shortened.is_empty() {
            isolated
                .apply(Command::EditNotes {
                    clip: nc.id,
                    notes: shortened,
                })
                .map_err(|err| FreezeError::Render(err.to_string()))?;
        }
    }

    Ok(earliest)
}

fn replay_fx(studio: &Studio, track: &purloom_core::Track) -> Result<Vec<DeviceId>, FreezeError> {
    use purloom_core::{PortDir, PortDomain};
    use purloom_devices::{Dir, Domain};

    let ambiguous = || {
        FreezeError::InvalidOptions("无法将 MIDI 音源与原轨效果安全分开，请并轨到新音轨。".into())
    };
    if studio
        .project()
        .track_io_route(track.id)
        .is_some_and(|io| io.sidechain_source.is_some())
    {
        return Err(ambiguous());
    }
    let mut replay = Vec::new();
    let mut after_effect = false;
    for device in &track.devices {
        if !device.enabled {
            replay.push(device.id);
            continue;
        }
        let (audio_in, audio_out, events_in) = if let Some(suite) = &device.inner {
            if suite
                .ports
                .iter()
                .any(|p| p.key.as_str().starts_with("mod."))
                || suite.wires.iter().any(|wire| {
                    wire.to
                        .node
                        .is_some_and(|dest| track.devices.iter().any(|other| other.id == dest))
                })
            {
                return Err(ambiguous());
            }
            let has = |domain, dir| {
                suite
                    .ports
                    .iter()
                    .any(|p| p.domain == domain && p.dir == dir)
            };
            (
                has(PortDomain::Audio, PortDir::In),
                has(PortDomain::Audio, PortDir::Out),
                has(PortDomain::Event, PortDir::In),
            )
        } else {
            let module = studio
                .graph_module(device.kind.as_str(), device.module_version)
                .ok_or_else(ambiguous)?;
            let has = |domain, dir| {
                module
                    .ports
                    .iter()
                    .any(|p| p.domain == domain && p.dir == dir)
            };
            (
                has(Domain::Audio, Dir::In),
                has(Domain::Audio, Dir::Out),
                has(Domain::Event, Dir::In),
            )
        };
        match (audio_in, audio_out, events_in) {
            (true, true, false) => {
                after_effect = true;
                replay.push(device.id);
            }
            (false, true, true) if !after_effect => {}
            (false, false, _) => {}
            _ => return Err(ambiguous()),
        }
    }
    Ok(replay)
}

fn require_muted_originals(
    project: &Project,
    track_id: TrackId,
    folder: &Path,
) -> Result<(), FreezeError> {
    let sources: BTreeSet<_> = project
        .clips_on_track(track_id)
        .filter(|clip| project.clip_mix_props(clip.id).is_some_and(|mix| mix.muted))
        .map(|clip| clip.asset)
        .collect();
    if sources.is_empty() {
        return Ok(());
    }
    let store = AssetStore::new(folder.to_path_buf(), DEFAULT_BUDGET_BYTES);
    for id in sources {
        if !project
            .assets()
            .get(&id)
            .is_some_and(|asset| matches!(store.probe_asset(asset), AssetIntegrity::Ok { .. }))
        {
            return Err(FreezeError::Render(format!(
                "静音素材 #{} 缺失或已更改，请先恢复原文件。",
                id.0
            )));
        }
    }
    Ok(())
}

fn isolate_pre_fx_audio(
    studio: &Studio,
    isolated: &mut Project,
    track_id: TrackId,
) -> Result<Option<TrackId>, FreezeError> {
    require_muted_originals(
        isolated,
        track_id,
        studio
            .folder
            .as_deref()
            .ok_or(FreezeError::MissingProjectFolder)?,
    )?;
    let has_notes = isolated
        .track_note_clips(track_id)
        .any(|clip| !clip.notes().is_empty());
    let track = isolated
        .track(track_id)
        .ok_or(FreezeError::MissingTrack(track_id))?;
    let removals = if has_notes {
        studio
            .require_connected_plugins(Some(track_id))
            .map_err(FreezeError::Render)?;
        if studio
            .plugin_records
            .values()
            .any(|record| record.track_id == track_id && record.descriptor.supports_note_input)
        {
            return Err(FreezeError::InvalidOptions(
                "同轨渲染不会包含外部乐器的声音，请并轨到新音轨。".into(),
            ));
        }
        replay_fx(studio, track)?
    } else if isolated.clips_on_track(track_id).next().is_some() {
        track.devices.iter().map(|device| device.id).collect()
    } else {
        return Ok(None);
    };
    for id in removals.into_iter().rev() {
        isolated
            .apply(Command::RemoveDevice { id })
            .map_err(|err| FreezeError::Render(err.to_string()))?;
    }
    let dangling: Vec<_> = isolated.lanes().values()
        .filter(|lane| matches!(&lane.target, Target::Param(addr) if isolated.device(addr.device).is_none()))
        .map(|lane| Command::RemoveLane { id: lane.id })
        .collect();
    for command in dangling {
        isolated
            .apply(command)
            .map_err(|err| FreezeError::Render(err.to_string()))?;
    }
    Ok(has_notes.then_some(track_id))
}

fn sampler_key_window(
    node: &purloom_engine::FlatNode,
    registry: &ModuleRegistry,
) -> Option<std::ops::RangeInclusive<u8>> {
    let module = &registry.module(&node.kind, node.version)?.description;
    let [low, high] = module.note_range?;
    let key = |name: &str| {
        let mut param = purloom_devices::Param::new(module.params.get(name)?.spec());
        if let Some((_, value)) = node.params.iter().find(|(key, _)| key == name) {
            param.try_set_normalized(*value as f32).ok()?;
        }
        Some(param.value().round().clamp(0.0, 127.0) as u8)
    };
    Some(key(low)?..=key(high)?)
}

fn reaches_output(
    outputs: &BTreeMap<u64, Vec<Option<u64>>>,
    mut pending: Vec<Option<u64>>,
    mut visited: BTreeSet<u64>,
) -> bool {
    while let Some(next) = pending.pop() {
        let Some(id) = next else {
            return true;
        };
        if !visited.insert(id) {
            continue;
        }
        if let Some(edges) = outputs.get(&id) {
            pending.extend_from_slice(edges);
        }
    }
    false
}

fn notes_reach_audio(
    isolated: &Project,
    track_id: TrackId,
    compiled: &purloom_engine::Compiled,
    registry: &ModuleRegistry,
) -> bool {
    let Some(bus) = compiled
        .plan
        .buses()
        .iter()
        .find(|bus| bus.id == track_id.0 && bus.accepts_notes())
    else {
        return false;
    };
    let Some(track) = isolated.track(track_id) else {
        return false;
    };
    let flat = purloom_engine::flatten(track, registry, &mut Vec::new());
    let mut outputs: BTreeMap<u64, Vec<Option<u64>>> = BTreeMap::new();
    let mut pending = Vec::new();
    let mut direct = BTreeSet::new();
    for wire in flat.wires {
        if wire.to.node.is_none() && wire.to.key != purloom_engine::ROOT_AUDIO_OUT {
            continue;
        }
        if let Some(id) = wire.from.node {
            outputs.entry(id).or_default().push(wire.to.node);
        } else if wire.from.key == purloom_engine::ROOT_NOTES {
            pending.push(wire.to.node);
            if wire.to.key == purloom_engine::ROOT_NOTES {
                direct.extend(wire.to.node);
            }
        }
    }
    let mut empty = BTreeSet::new();
    let mut missing_hits = Vec::new();
    let mut played = None;
    for node in &flat.nodes {
        if node.kind != purloom_devices::SAMPLER_KIND
            || isolated.device(DeviceId(node.id)).is_some_and(|device| {
                device
                    .assets
                    .keys()
                    .any(|key| key.as_str() == purloom_devices::SAMPLE_SLOT)
            })
        {
            continue;
        }
        empty.insert(node.id);
        if !direct.contains(&node.id) {
            continue;
        }
        let keys = played.get_or_insert_with(|| {
            let mut keys = [false; 128];
            for event in bus.events.events.iter() {
                if event.kind == purloom_devices::EventKind::NoteOn && event.key < 128 {
                    keys[event.key as usize] = true;
                }
            }
            keys
        });
        if sampler_key_window(node, registry)
            .is_some_and(|mut range| range.any(|key| keys[key as usize]))
        {
            missing_hits.push(Some(node.id));
        }
    }
    !reaches_output(&outputs, missing_hits, BTreeSet::new())
        && reaches_output(&outputs, pending, empty)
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
    preroll: u64,
    inserts: Vec<HostedPluginSlot>,
    replacing_notes: Option<TrackId>,
    stops: OfflineInputStops<'_>,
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
    let (compiled, guard) =
        compile_offline_mix_with_stops(isolated, &store, &registry, rate, inserts, stops)
            .map_err(|err| FreezeError::Render(err.to_string()))?;
    if let Some(track_id) = replacing_notes {
        if !notes_reach_audio(isolated, track_id, &compiled, &registry) {
            return Err(FreezeError::InvalidOptions(
                "MIDI 音符没有接到可用的乐器输出，请先连接乐器或载入采样。".into(),
            ));
        }
    }
    if !purloom_engine::audible_errors(isolated, &compiled.diagnostics).is_empty() {
        return Err(FreezeError::Render(
            "轨道有无法渲染的素材或设备，已保留原始片段。".into(),
        ));
    }
    let discard = preroll
        .checked_add(guard.priming_frames())
        .ok_or_else(|| FreezeError::Render("并轨预滚超出范围".into()))?;
    let render_frames = total_frames
        .checked_add(discard)
        .filter(|n| *n <= MAX_RENDER_FRAMES)
        .ok_or_else(|| FreezeError::Render("并轨时长超出范围".into()))?;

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

            let mut remaining = discard;
            render_blocks(
                config,
                plan,
                start_frame - preroll as i64,
                render_frames,
                RENDER_BLOCK_FRAMES,
                |block| {
                    guard.validate()?;
                    let skip = remaining.min((block.len() / 2) as u64);
                    remaining -= skip;
                    let block = &block[skip as usize * 2..];
                    if block.is_empty() {
                        return Ok(());
                    }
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

const TAKE_PRINT_HINT: &str = "所选区域含录音分轨，请先合成分轨或并轨到新音轨。";

fn touches_take(
    project: &Project,
    selected: Option<&[ClipId]>,
    range: Option<(TrackId, Tick, Tick)>,
) -> bool {
    if project.take_lanes().is_empty() {
        return false;
    }
    let selected = selected.map(|ids| ids.iter().copied().collect::<BTreeSet<_>>());
    let hit = |id| {
        if selected.as_ref().is_some_and(|ids| !ids.contains(&id)) {
            return false;
        }
        let Some((_, lo, hi)) = range else {
            return true;
        };
        if let Some(clip) = project.audio_clip(id) {
            return clip.start < hi
                && (project.clip_end(id).is_none_or(|end| end > lo)
                    || purloom_engine::playback_clip_end(project, id, None)
                        .is_none_or(|end| end > lo));
        }
        project
            .note_clip(id)
            .is_some_and(|clip| clip.start < hi && clip.start.0 + clip.length.0 > lo.0)
    };
    project
        .take_lanes()
        .values()
        .filter(|lane| range.is_none_or(|(track, _, _)| lane.track == track))
        .any(|lane| {
            lane.source_clip.is_some_and(hit)
                || lane.active_ranges.iter().any(|&(_, _, id)| hit(id))
        })
}

#[derive(Default)]
struct PrintSelection {
    ordinary: Vec<ClipId>,
    whole_warps: Vec<ClipId>,
}

impl PrintSelection {
    fn within(
        project: &Project,
        candidates: impl Iterator<Item = ClipId>,
        track: TrackId,
        lo: Tick,
        hi: Tick,
        view: &purloom_core::RateMap,
    ) -> Result<Self, FreezeError> {
        let mut selection = Self::default();
        for id in candidates {
            let Some(clip) = project.audio_clip(id) else {
                let Some(note) = project.note_clip(id) else {
                    return Err(FreezeError::Edit("片段已不存在".into()));
                };
                if note.track == track && note.start < hi && note.start.0 + note.length.0 > lo.0 {
                    selection.ordinary.push(id);
                }
                continue;
            };
            if clip.track != track || clip.start >= hi {
                continue;
            }
            let Some(spec) = project
                .clip_warp_spec(id)
                .filter(|w| w.mode != WarpStretchMode::Off)
            else {
                if project.clip_end(id).is_some_and(|end| end > lo) {
                    selection.ordinary.push(id);
                }
                continue;
            };
            let playback_end = |clock| {
                purloom_engine::playback_clip_end(project, id, clock)
                    .ok_or_else(|| FreezeError::Edit("无法确定变速片段的播放范围。".into()))
            };
            let mut end = playback_end(Some(view))?;
            if view.rate() != project.preferred_sample_rate() {
                end = end.max(playback_end(None)?);
            }
            if end <= lo {
                continue;
            }
            if clip.start >= lo && end <= hi {
                selection.whole_warps.push(id);
                continue;
            }
            let mix = project.clip_mix_props(id).copied().unwrap_or_default();
            let plain = spec.mode == WarpStretchMode::RePitch
                && spec.pins.is_empty()
                && clip.stretch_length.is_none()
                && !mix.reverse
                && !mix.loop_enabled
                && mix.pitch_semitones == 0.
                && mix.fade_in_ticks.0 == 0
                && mix.fade_out_ticks.0 == 0
                && project.clip_end(id) == Some(end);
            if !plain {
                return Err(FreezeError::InvalidOptions(
                    "只替换变速片段的一部分会改变选区外的声音。请选中完整片段或并轨到新音轨。"
                        .into(),
                ));
            }
            selection.ordinary.push(id);
        }
        Ok(selection)
    }

    fn delete(
        self,
        track_id: TrackId,
        start_tick: Tick,
        end_tick: Tick,
        sim: &mut Project,
        split_rate: Option<u32>,
    ) -> Result<(Vec<Command>, usize), FreezeError> {
        let replaced = self.ordinary.len() + self.whole_warps.len();
        let mut plan = RangePlan::build(
            self.ordinary,
            sim,
            track_id,
            start_tick,
            end_tick,
            RangeEdit::Delete,
            split_rate,
        )
        .map_err(FreezeError::Edit)?;
        for id in self.whole_warps {
            let remove = Command::RemoveClip { id };
            plan.preview
                .apply(remove.clone())
                .map_err(|e| FreezeError::Edit(e.to_string()))?;
            plan.commands.push(remove);
        }
        *sim = plan.preview;
        Ok((plan.commands, replaced))
    }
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

        self.require_connected_plugins(Some(track_id))
            .map_err(FreezeError::Render)?;
        if self.plugin_records.values().any(|r| r.track_id == track_id) {
            return Err(FreezeError::InvalidOptions(
                "外部插件无法在解冻时安全还原，请并轨到新音轨。".into(),
            ));
        }
        let (rate, tail_frames) = options.validate(self.project.preferred_sample_rate())?;
        let view = self
            .project
            .tempo_map()
            .at_rate(rate)
            .map_err(|err| FreezeError::Render(err.to_string()))?;
        let TrackSpan {
            start: start_tick,
            end: content_end_tick,
            warmup,
        } = track_audible_span(&self.project, track_id, &view, tail_frames)
            .ok_or(FreezeError::EmptyTrack(track_id))?;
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
        require_muted_originals(&isolated, track_id, &folder)?;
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
            (start_frame - view.frame_at(warmup).max(0)) as u64,
            Vec::new(),
            None,
            OfflineInputStops::default(),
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
            original_samples: {
                let mut samples = FrozenSampleBindings::new();
                for device in track.devices.iter().filter(|device| device.enabled) {
                    active_samples(device, &mut samples);
                }
                samples
            },
            original_takes: self
                .project
                .take_lanes()
                .values()
                .filter(|lane| {
                    lane.track == track_id
                        && (lane.source_clip.is_some() || !lane.active_ranges.is_empty())
                })
                .map(|lane| FrozenTakeBinding {
                    lane: lane.id,
                    source_clip: lane.source_clip,
                    active_ranges: lane.active_ranges.clone(),
                })
                .collect(),
        };

        let suite = match build_snapshot_suite(&record, &rendered.content_hash) {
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
        let track = self
            .project
            .track(track_id)
            .ok_or(FreezeError::MissingTrack(track_id))?;
        let record = self
            .frozen_tracks
            .get(&track_id)
            .cloned()
            .ok_or(FreezeError::NotFrozen(track_id))?;

        record.check_frozen_clip(&self.project)?;
        record.check_original_media(&self.project, self.folder.as_deref())?;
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
            )
            && !self.frozen_tracks.values().any(|other| {
                other.track_id != track_id && other.needs_asset(record.frozen_asset_id)
            }) {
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

        let restore: BTreeMap<_, _> = record
            .device_states
            .iter()
            .map(|state| (state.device_id, state.was_enabled))
            .collect();
        let mut restored_devices = 0usize;
        for device in &track.devices {
            if let Some(&enabled) = restore.get(&device.id) {
                if device.enabled != enabled {
                    commands.push(Command::SetDeviceEnabled {
                        id: device.id,
                        enabled,
                    });
                    restored_devices += 1;
                }
            }
        }

        let mut next_id = self.project.next_id();
        let mut restored_audio_clips = Vec::with_capacity(record.original_audio_clips.len());
        for orig in &record.original_audio_clips {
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
        record.restore_takes(
            &self.project,
            &restored_audio_clips,
            &restored_note_clips,
            &mut commands,
        )?;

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
        self.bounce_span(track_id, start_tick, end_tick, target, options, true)
    }

    pub(crate) fn bounce_span(
        &mut self,
        track_id: TrackId,
        start_tick: Tick,
        end_tick: Tick,
        target: BounceTarget,
        options: FreezeOptions,
        explicit_range: bool,
    ) -> Result<BounceReport, FreezeError> {
        let request = BounceRequest {
            track_id,
            explicit_range,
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
                    purloom_engine::playback_clip_end(&self.project, clip.id, None)
                        .ok_or(FreezeError::EmptyTrack(clip.track))?,
                )
            } else if let Some(clip) = self.project.note_clip(id) {
                (clip.track, clip.start, Tick(clip.start.0 + clip.length.0))
            } else {
                return Err(FreezeError::Edit("选中的片段已不存在".into()));
            };
            let request = tracks.entry(track_id).or_insert_with(|| BounceRequest {
                track_id,
                explicit_range: range.is_some(),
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
            explicit_range,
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
        if matches!(target, BounceTarget::ReplaceOnTrack) {
            if self.is_track_frozen(track_id) {
                return Err(FreezeError::AlreadyFrozen(track_id));
            }
            if touches_take(&self.project, None, Some((track_id, start_tick, end_tick))) {
                return Err(FreezeError::InvalidOptions(TAKE_PRINT_HINT.into()));
            }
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

        let replace = if matches!(target, BounceTarget::ReplaceOnTrack) {
            let ids = self
                .project
                .clips_on_track(track_id)
                .map(|clip| clip.id)
                .chain(self.project.track_note_clips(track_id).map(|clip| clip.id));
            Some(PrintSelection::within(
                &self.project,
                ids,
                track_id,
                start_tick,
                end_tick,
                &view,
            )?)
        } else {
            None
        };
        let mut isolated = isolated_track_project(&self.project, track_id)?;
        if !selected.is_empty() {
            keep_selected_clips(&mut isolated, &selected)?;
        }
        let (loop_inputs, take_inputs) = print_inputs_to_stop(
            &isolated,
            track_id,
            start_tick,
            end_tick,
            explicit_range,
            &view,
        );
        let selection =
            (!selected.is_empty() && !take_inputs.is_empty()).then(|| isolated.snapshot());
        let earliest = mask_isolated_track_to_range(
            &mut isolated,
            track_id,
            start_tick,
            end_tick,
            &loop_inputs,
            &take_inputs,
            &view,
        )?
        .ok_or(FreezeError::EmptyTrack(track_id))?
        .min(start_tick);
        let replacing_notes = if matches!(&target, BounceTarget::ReplaceOnTrack) {
            isolate_pre_fx_audio(self, &mut isolated, track_id)?
        } else {
            None
        };

        let preroll = (start_frame - view.frame_at(earliest).max(0)) as u64;
        let content_frames = (end_frame - start_frame) as u64;
        let total_frames = content_frames.saturating_add(tail_frames);
        let end_with_tail_tick = view.ceil_tick_at(start_frame + total_frames as i64);
        let tail_ticks = Tick(end_with_tail_tick.0.saturating_sub(end_tick.0));

        let mut inserts = Vec::new();
        if matches!(&target, BounceTarget::NewAudioTrack { .. }) {
            let mix = self
                .offline_mix(Some(track_id))
                .map_err(FreezeError::Render)?;
            for insert in mix.inserts {
                inserts.push(
                    insert
                        .instantiate(rate)
                        .map_err(|e| FreezeError::Render(e.into_lines().join("；")))?,
                );
            }
        }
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
            preroll,
            inserts,
            replacing_notes,
            OfflineInputStops {
                loops: (!loop_inputs.is_empty()).then_some(OfflineLoopEnd {
                    frame: end_frame,
                    clips: loop_inputs,
                }),
                takes: (!take_inputs.is_empty()).then_some(OfflineTakeEnd {
                    timing: selection.as_ref().unwrap_or(&self.project),
                    frame: end_frame,
                }),
                warp: Some((track_id, end_frame)),
            },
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

                let (replace_cmds, replaced) =
                    match replace.expect("validated replace range").delete(
                        track_id,
                        start_tick,
                        end_tick,
                        sim,
                        self.audio().and_then(|status| status.rate),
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
        self.consolidate_span(clips, asset_dir, None)
    }

    pub(crate) fn consolidate_span(
        &mut self,
        clips: &[ClipId],
        asset_dir: Option<&Path>,
        range: Option<(TrackId, Tick, Tick)>,
    ) -> Applied {
        if touches_take(&self.project, Some(clips), range) {
            return Applied::failed(&TAKE_PRINT_HINT);
        }
        let plan;
        let (project, clips, mut commands) = if let Some((track, lo, hi)) = range {
            let Ok(view) = self
                .project
                .tempo_map()
                .at_rate(self.project.preferred_sample_rate())
            else {
                return Applied::failed(&"invalid project sample rate");
            };
            let selected = match PrintSelection::within(
                &self.project,
                clips.iter().copied(),
                track,
                lo,
                hi,
                &view,
            ) {
                Ok(selection) => selection,
                Err(err) => return Applied::failed(&err),
            };
            plan = match RangePlan::build(
                selected.ordinary,
                &self.project,
                track,
                lo,
                hi,
                RangeEdit::Split,
                self.audio().and_then(|status| status.rate),
            ) {
                Ok(mut plan) => {
                    plan.selected.extend(selected.whole_warps);
                    plan
                }
                Err(err) => return Applied::failed(&err),
            };
            (&plan.preview, plan.selected.as_slice(), plan.commands)
        } else {
            (&self.project, clips, Vec::new())
        };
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

        let all_notes = unique_ids.iter().all(|id| project.note_clip(*id).is_some());
        if all_notes {
            let Some(first) = project.note_clip(unique_ids[0]) else {
                return Applied::default();
            };
            let track = first.track;
            let mut min_start = i64::MAX;
            let mut max_end = 0_i64;
            for &id in &unique_ids {
                let nc = project.note_clip(id).expect("checked");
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
                let nc = project.note_clip(id).expect("checked");
                let offset = nc.start.0 - start_tick.0;
                for note in nc.notes() {
                    let rel_start = note.start.0.saturating_add(offset).clamp(0, length.0 - 1);
                    let max_len = (length.0 - rel_start).max(1);
                    let expr = project.note_expression(note.id).cloned();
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

            let mut sim = project.snapshot();
            let new_clip_id = ClipId(sim.next_id());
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
            if let Some(color) = project.clip_color(unique_ids[0]) {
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
        let rate = project.preferred_sample_rate();
        let Ok(view) = project.tempo_map().at_rate(rate) else {
            return Applied::failed(&"invalid project sample rate");
        };
        let mut target_track: Option<TrackId> = None;
        let mut min_start = i64::MAX;
        let mut max_end = 0_i64;
        for &id in &unique_ids {
            if let Some(ac) = project.audio_clip(id) {
                if let Some(t) = target_track {
                    if t != ac.track {
                        return Applied::failed(
                            &"cannot consolidate clips across different tracks",
                        );
                    }
                } else {
                    target_track = Some(ac.track);
                }
                let Some(end) = purloom_engine::playback_clip_end(project, id, Some(&view)) else {
                    return Applied::failed(&"无法确定合并片段的播放范围。");
                };
                min_start = min_start.min(ac.start.0);
                max_end = max_end.max(end.0);
            } else if let Some(nc) = project.note_clip(id) {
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

        let mut isolated = match isolated_track_project(project, track_id) {
            Ok(p) => p,
            Err(err) => return Applied::failed(&err),
        };
        let selected_set: BTreeSet<ClipId> = unique_ids.iter().copied().collect();
        if let Err(err) = keep_selected_clips(&mut isolated, &selected_set) {
            return Applied::failed(&err);
        }
        if let Err(err) = mask_isolated_track_to_range(
            &mut isolated,
            track_id,
            start_tick,
            end_tick,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &view,
        ) {
            return Applied::failed(&err);
        }
        let replacing_notes = match isolate_pre_fx_audio(self, &mut isolated, track_id) {
            Ok(track) => track,
            Err(err) => return Applied::failed(&err),
        };

        let start_frame = view.frame_at(start_tick).max(0);
        let end_frame = view.frame_at(end_tick);
        if end_frame <= start_frame {
            return Applied::default();
        }
        let total_frames = (end_frame - start_frame) as u64;
        let (rel_path, abs_path) = next_media_rel_path(
            &folder,
            project,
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
            0,
            Vec::new(),
            replacing_notes,
            OfflineInputStops::default(),
        ) {
            Ok(r) => r,
            Err(err) => return Applied::failed(&err),
        };

        let mut sim = project.snapshot();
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

        if let Some(color) = project.clip_color(unique_ids[0]) {
            commands.push(Command::SetClipColor {
                clip: new_clip_id,
                color: Some(color),
            });
        }

        for &id in &unique_ids {
            if project.audio_clip(id).is_some() {
                commands.push(Command::RemoveClip { id });
            } else if project.note_clip(id).is_some() {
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

    pub(crate) fn whole_track_bounce_span(
        &self,
        track: TrackId,
    ) -> Result<(Tick, Tick), FreezeError> {
        let view = self
            .project
            .tempo_map()
            .at_rate(self.project.preferred_sample_rate())
            .map_err(|err| FreezeError::Render(err.to_string()))?;
        let (_, tail_frames) = FreezeOptions::default().validate(view.rate())?;
        let span = track_audible_span(&self.project, track, &view, tail_frames)
            .ok_or(FreezeError::EmptyTrack(track))?;
        Ok((span.start, span.end))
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
            let (start, end) = match self.whole_track_bounce_span(track) {
                Ok(span) => span,
                Err(err) => return Applied::failed(&err),
            };
            min_start = start.0;
            max_end = end.0;
        } else {
            for &id in clips {
                if let Some(ac) = self.project.audio_clip(id) {
                    if ac.track != track {
                        return Applied::failed(&"clip does not belong to target track");
                    }
                    let end = purloom_engine::playback_clip_end(&self.project, id, None)
                        .unwrap_or(ac.start);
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
        let result = self.bounce_span(
            track,
            start_tick,
            end_tick,
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default(),
            false,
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
