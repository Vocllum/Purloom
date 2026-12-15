use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{InterchangeError, Result};

/// Canonical musical timebase matching `purloom-core::time::PPQ`.
pub const PPQ: i64 = 960;
pub const MIN_MILLI_BPM: u32 = 10_000;
pub const MAX_MILLI_BPM: u32 = 999_000;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct Tick(pub i64);

impl Tick {
    pub const ZERO: Self = Self(0);

    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        self.0.checked_add(rhs.0).map(Self)
    }

    pub fn checked_sub(self, rhs: Self) -> Option<Self> {
        self.0.checked_sub(rhs.0).map(Self)
    }

    pub fn to_beats_f64(self) -> f64 {
        self.0 as f64 / PPQ as f64
    }

    pub fn from_beats_f64(beats: f64) -> Self {
        Self((beats * PPQ as f64).round() as i64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MilliBpm(pub u32);

impl MilliBpm {
    pub fn new(value: u32) -> Result<Self> {
        if !(MIN_MILLI_BPM..=MAX_MILLI_BPM).contains(&value) {
            return Err(InterchangeError::SmfFormat(format!(
                "tempo {value} milli-BPM outside valid range {MIN_MILLI_BPM}..={MAX_MILLI_BPM}"
            )));
        }
        Ok(Self(value))
    }

    pub fn clamped(value: u32) -> (Self, bool) {
        let clamped = value.clamp(MIN_MILLI_BPM, MAX_MILLI_BPM);
        (Self(clamped), clamped != value)
    }

    pub fn as_bpm_f64(self) -> f64 {
        f64::from(self.0) / 1000.0
    }
}

impl Default for MilliBpm {
    fn default() -> Self {
        Self(120_000)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Meter {
    pub numerator: u8,
    pub denominator: u8,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            numerator: 4,
            denominator: 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ClipLinkId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TrackKind {
    Audio,
    Notes,
    #[default]
    Hybrid,
    Group,
    Return,
    Effect,
    Master,
    Vca,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SendTap {
    PreFader,
    #[default]
    PostFader,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PluginFormat {
    Clap,
    Vst3,
    Au,
    Unknown(String),
}

impl PluginFormat {
    pub fn as_tag(&self) -> &str {
        match self {
            Self::Clap => "ClapPlugin",
            Self::Vst3 => "Vst3Plugin",
            Self::Au => "AuPlugin",
            Self::Unknown(_) => "Plugin",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub copyright: Option<String>,
    pub comment: Option<String>,
    pub website: Option<String>,
    pub extra: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TempoPoint {
    pub tick: Tick,
    pub tempo: MilliBpm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSigPoint {
    pub tick: Tick,
    pub meter: Meter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySigPoint {
    pub tick: Tick,
    /// -7..=7 sharps/flats
    pub fifths: i8,
    /// 0 = major, 1 = minor
    pub mode: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerIr {
    pub tick: Tick,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopRange {
    pub start: Tick,
    pub end: Tick,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportIr {
    pub tempo_points: Vec<TempoPoint>,
    pub time_signatures: Vec<TimeSigPoint>,
    pub key_signatures: Vec<KeySigPoint>,
    pub markers: Vec<MarkerIr>,
    pub loop_range: Option<LoopRange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendIr {
    pub id: String,
    pub destination_id: String,
    pub gain: f64,
    pub pan: Option<f64>,
    pub tap: SendTap,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelIr {
    pub id: String,
    pub role: Option<String>,
    pub volume: f64,
    pub pan: f64,
    pub mute: bool,
    pub solo: bool,
    pub destination_id: Option<String>,
    pub sends: Vec<SendIr>,
}

impl Default for ChannelIr {
    fn default() -> Self {
        Self {
            id: String::new(),
            role: None,
            volume: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            destination_id: None,
            sends: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Pitch7_9(pub u16);

impl Pitch7_9 {
    pub fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    pub fn from_semitone_and_cents(semitone: u8, cents: f64) -> Self {
        let clamped_semi = f64::from(semitone.min(127));
        let total_semis = (clamped_semi + cents / 100.0).clamp(0.0, 127.998);
        let raw = (total_semis * 512.0)
            .round()
            .clamp(0.0, f64::from(u16::MAX)) as u16;
        Self(raw)
    }

    pub fn semitone(self) -> u8 {
        (self.0 >> 9) as u8
    }

    pub fn fraction_512(self) -> u16 {
        self.0 & 0x01FF
    }

    pub fn as_semitones_f64(self) -> f64 {
        f64::from(self.0) / 512.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NoteExpressionKind {
    PerNotePitchBend,
    RegisteredPerNoteController(u8),
    AssignablePerNoteController(u8),
    PolyPressure,
    Timbre,
    Gain,
    Pan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteExpressionPoint {
    pub offset: Tick,
    pub value_u32: u32,
    pub normalized: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteExpressionLane {
    pub kind: NoteExpressionKind,
    pub points: Vec<NoteExpressionPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteIr {
    pub id: String,
    pub start: Tick,
    pub length: Tick,
    pub key: u8,
    pub velocity_u16: u16,
    pub release_velocity_u16: u16,
    pub attr_type: u8,
    pub attr_data: u16,
    pub pitch_7_9: Option<Pitch7_9>,
    pub channel: u8,
    pub group: u8,
    pub expression_lanes: Vec<NoteExpressionLane>,
}

impl NoteIr {
    pub fn new(
        id: impl Into<String>,
        start: Tick,
        length: Tick,
        key: u8,
        velocity_u16: u16,
    ) -> Self {
        Self {
            id: id.into(),
            start,
            length,
            key: key & 0x7F,
            velocity_u16,
            release_velocity_u16: 0,
            attr_type: 0,
            attr_data: 0,
            pitch_7_9: None,
            channel: 0,
            group: 0,
            expression_lanes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TimeUnit {
    #[default]
    Beats,
    Seconds,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarpMarkerIr {
    pub source_time: f64,
    pub beat_time: f64,
    pub time_unit: TimeUnit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioClipIr {
    pub asset_id: String,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub source_offset_seconds: f64,
    pub duration_seconds: f64,
    pub gain_db: f64,
    pub time_unit: TimeUnit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClipContent {
    Audio(AudioClipIr),
    Notes {
        notes: Vec<NoteIr>,
        automation: Vec<AutomationLaneIr>,
    },
    Container(Vec<ClipIr>),
    Empty,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipIr {
    pub id: String,
    pub name: Option<String>,
    pub track_id: String,
    pub link_id: Option<ClipLinkId>,
    pub reference_clip_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    pub start: Tick,
    pub length: Tick,
    pub loop_start: Option<Tick>,
    pub loop_end: Option<Tick>,
    pub content: ClipContent,
    pub warp_markers: Vec<WarpMarkerIr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AutomationTargetKind {
    Parameter,
    Volume,
    Pan,
    Mute,
    Solo,
    ChannelPitchBend,
    ChannelPressure,
    ControlChange,
    ProgramChange,
    Rpn,
    Nrpn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationTargetIr {
    pub target_id: Option<String>,
    pub track_id: Option<String>,
    pub device_id: Option<String>,
    pub param_id: Option<String>,
    pub channel: Option<u8>,
    pub group: Option<u8>,
    pub cc: Option<u8>,
    pub rpn: Option<u16>,
    pub nrpn: Option<u16>,
    pub kind: AutomationTargetKind,
}

impl AutomationTargetIr {
    pub fn parameter(param_id: impl Into<String>) -> Self {
        let id = param_id.into();
        Self {
            target_id: Some(id.clone()),
            track_id: None,
            device_id: None,
            param_id: Some(id),
            channel: None,
            group: None,
            cc: None,
            rpn: None,
            nrpn: None,
            kind: AutomationTargetKind::Parameter,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AutomationCurveShape {
    Hold,
    #[default]
    Linear,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationPointIr {
    pub time: Tick,
    pub value: f64,
    pub raw_u32: Option<u32>,
    pub shape: AutomationCurveShape,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationLaneIr {
    pub id: String,
    pub target: AutomationTargetIr,
    pub unit: Option<String>,
    pub points: Vec<AutomationPointIr>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginParamBinding {
    pub id: String,
    pub name: String,
    pub value: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltinDeviceIr {
    pub id: String,
    pub kind: String,
    pub dawproject_role: String,
    pub name: String,
    pub enabled: bool,
    pub params: Vec<PluginParamBinding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MissingPluginPlaceholder {
    pub id: String,
    pub format: PluginFormat,
    pub plugin_id: String,
    pub plugin_name: String,
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub enabled: bool,
    pub opaque_state: Vec<u8>,
    pub state_blake3: [u8; 32],
    pub state_entry_path: Option<String>,
    pub param_bindings: Vec<PluginParamBinding>,
}

impl MissingPluginPlaceholder {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<String>,
        format: PluginFormat,
        plugin_id: impl Into<String>,
        plugin_name: impl Into<String>,
        vendor: Option<String>,
        version: Option<String>,
        enabled: bool,
        opaque_state: Vec<u8>,
        state_entry_path: Option<String>,
        param_bindings: Vec<PluginParamBinding>,
    ) -> Self {
        let state_blake3 = *blake3::hash(&opaque_state).as_bytes();
        Self {
            id: id.into(),
            format,
            plugin_id: plugin_id.into(),
            plugin_name: plugin_name.into(),
            vendor,
            version,
            enabled,
            opaque_state,
            state_blake3,
            state_entry_path,
            param_bindings,
        }
    }

    pub fn verify_state_integrity(&self) -> bool {
        *blake3::hash(&self.opaque_state).as_bytes() == self.state_blake3
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DeviceIr {
    Builtin(BuiltinDeviceIr),
    MissingPlugin(MissingPluginPlaceholder),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackIr {
    pub id: String,
    pub name: String,
    pub kind: TrackKind,
    pub parent_id: Option<String>,
    pub color: Option<String>,
    pub channel: ChannelIr,
    pub devices: Vec<DeviceIr>,
    pub clips: Vec<ClipIr>,
    pub automation_lanes: Vec<AutomationLaneIr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneIr {
    pub id: String,
    pub name: String,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LauncherSlotIr {
    pub id: String,
    pub track_id: String,
    pub scene_id: String,
    pub clip: ClipIr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetIr {
    pub id: String,
    pub archive_path: String,
    pub original_name: String,
    pub mime_type: Option<String>,
    pub blake3_hash: [u8; 32],
    pub bytes: Vec<u8>,
}

impl AssetIr {
    pub fn new(
        id: impl Into<String>,
        archive_path: impl Into<String>,
        original_name: impl Into<String>,
        mime_type: Option<String>,
        bytes: Vec<u8>,
    ) -> Self {
        let blake3_hash = *blake3::hash(&bytes).as_bytes();
        Self {
            id: id.into(),
            archive_path: archive_path.into(),
            original_name: original_name.into(),
            mime_type,
            blake3_hash,
            bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RawMidiKind {
    Meta(u8),
    SysEx7,
    SysEx8,
    UnmappedUmp(u8),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawMidiSidecar {
    pub source_locator: String,
    pub tick: Tick,
    pub channel: Option<u8>,
    pub group: Option<u8>,
    pub kind: RawMidiKind,
    pub raw_bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceProfileParam {
    pub name: String,
    pub path: Option<String>,
    pub default_value: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceProfilePreset {
    pub name: String,
    pub bank: Option<u16>,
    pub program: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub group: u8,
    pub channel: Option<u8>,
    pub muid: Option<u32>,
    pub resource: String,
    pub name: Option<String>,
    pub manufacturer: Option<String>,
    pub version: Option<String>,
    pub raw_json: serde_json::Value,
    pub parameters: Vec<DeviceProfileParam>,
    pub presets: Vec<DeviceProfilePreset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimebasePolicy {
    RejectSmpte,
    FixedBpm(u32),
    ProjectTempoMap(Vec<TempoPoint>),
}

impl Default for TimebasePolicy {
    fn default() -> Self {
        Self::RejectSmpte
    }
}

pub fn canonical_timebase_policy_hash(policy: &TimebasePolicy) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    match policy {
        TimebasePolicy::RejectSmpte => {
            hasher.update(b"RejectSmpte");
        }
        TimebasePolicy::FixedBpm(milli_bpm) => {
            hasher.update(b"FixedBpm:");
            hasher.update(&milli_bpm.to_le_bytes());
        }
        TimebasePolicy::ProjectTempoMap(points) => {
            hasher.update(b"ProjectTempoMap:");
            hasher.update(&(points.len() as u64).to_le_bytes());
            for pt in points {
                hasher.update(&pt.tick.0.to_le_bytes());
                hasher.update(&pt.tempo.0.to_le_bytes());
            }
        }
    }
    *hasher.finalize().as_bytes()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AmbientTempoCacheKey {
    pub file_blake3: [u8; 32],
    pub timebase_policy_hash: [u8; 32],
    pub ambient_tempo_milli_bpm: u32,
}

impl AmbientTempoCacheKey {
    pub fn compute(file_bytes: &[u8], policy: &TimebasePolicy, ambient_tempo: MilliBpm) -> Self {
        Self {
            file_blake3: *blake3::hash(file_bytes).as_bytes(),
            timebase_policy_hash: canonical_timebase_policy_hash(policy),
            ambient_tempo_milli_bpm: ambient_tempo.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterchangeProject {
    pub schema_version: String,
    pub application: ApplicationInfo,
    pub metadata: ProjectMetadata,
    pub transport: TransportIr,
    pub tracks: Vec<TrackIr>,
    pub scenes: Vec<SceneIr>,
    pub launcher_slots: Vec<LauncherSlotIr>,
    pub assets: Vec<AssetIr>,
    pub raw_midi_sidecar: Vec<RawMidiSidecar>,
    pub device_profiles: Vec<DeviceProfile>,
}

pub type InterchangeIr = InterchangeProject;

impl Default for InterchangeProject {
    fn default() -> Self {
        Self {
            schema_version: "1.0".to_owned(),
            application: ApplicationInfo {
                name: "Purloom Studio".to_owned(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
            },
            metadata: ProjectMetadata::default(),
            transport: TransportIr::default(),
            tracks: Vec::new(),
            scenes: Vec::new(),
            launcher_slots: Vec::new(),
            assets: Vec::new(),
            raw_midi_sidecar: Vec::new(),
            device_profiles: Vec::new(),
        }
    }
}
