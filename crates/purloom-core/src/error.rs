use std::fmt;

use crate::{
    AssetId, ClipId, ClipPoolId, ContainerId, DeviceId, LaneId, LauncherSlot, NoteId, PanelId,
    PresetId, TrackId, WireId, MAX_ASSETS, MAX_ASSET_RATES, MAX_CLIPS, MAX_PROJECT_FILE_BYTES,
    MAX_TEMPO_CHANGES, MAX_TRACKS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvariantViolation {
    SampleRate,
    AssetChannels,
    AssetFrames,
    AssetPath,
    AssetPathDuplicate,
    ContentHash,
    ClipStart,
    ClipLength,
    SourceOffset,
    SourceRange,
    ClipEnd,
    TrackOrder,
    Tempo,
    TempoMap,
    TempoChangeCount,
    AssetRateCount,
    Meter,
    MeterMap,
    LoopRange,
    EdgeFadeLength,
    MixGain,
    MixPan,
    ModuleKind,
    ParamKey,
    ParamValue,
    ParamMissing,
    DeviceCount,
    DevicePosition,
    NodePosition,
    ParamCount,
    EmptyBatch,
    MinReader,
    TrackCount,
    ClipCount,
    AssetCount,
    FileSize,
    TrackName,
    IndexMismatch,
    NotASuite,
    SuiteDevice,
    WireEnd,
    WireAmount,
    DefDuplicate,
    SuiteKey,
    PortChannels,
    SuiteName,
    NoteOrder,
    LaneTick,
    LaneOrder,
    LaneShape,
    LauncherSlot,
    ClipPoolKind,
    ClipPoolMismatch,
    ContainerBounds,
    ContainerCycle,
    ContainerNesting,
    TakeLaneRange,
    TrackKind,
    TrackGroupCycle,
    TrackSend,
    TrackRoutingCycle,
    MasterTrackCount,
    CueRouting,
    ClipMixProps,
    NoteExpression,
    SegmentCurve,
    WarpPinOrder,
    SurfaceDef,
    SurfaceOverlap,
    StudioState,
    TrackIo,
    SavedInsert,
}

#[derive(Debug)]
pub enum Error {
    InvalidFormat { found: String },
    UnsupportedVersion { version: u64 },
    FileIsNewer { version: u64 },
    Migration { from: u64, reason: &'static str },
    DuplicateId { id: u64 },
    IdNotBelowNextId { id: u64, next_id: u64 },
    IdNotFresh { id: u64, next_id: u64 },
    InvariantViolation(InvariantViolation),
    MissingTrack(TrackId),
    MissingAsset(AssetId),
    MissingClip(ClipId),
    StretchedClipTrim(ClipId),
    MissingDevice(DeviceId),
    MissingWire(WireId),
    MissingPanel(PanelId),
    MissingPreset(PresetId),
    MissingNoteClip(ClipId),
    MissingLauncherSlot(LauncherSlot),
    MissingNote(NoteId),
    MissingLane(LaneId),
    MissingClipPool(ClipPoolId),
    MissingContainer(ContainerId),
    MissingTakeLane(LaneId),
    ClipInContainer(ClipId),
    ContainerInContainer(ContainerId),
    LimitExceeded(&'static str),
    TrackInUse(TrackId),
    AssetInUse(AssetId),
    GroupAlreadyOpen,
    NoOpenGroup,
    GroupOpen,
    IdExhausted,
    InvalidJson(serde_json::Error),
    Io(std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFormat { found } => write!(f, "invalid project format: {found}"),
            Self::UnsupportedVersion { version } => {
                write!(f, "unsupported project version: {version}")
            }
            Self::FileIsNewer { version } => write!(
                f,
                "the existing project file has newer version {version}; saving would discard data"
            ),
            Self::Migration { from, reason } => {
                write!(f, "cannot migrate project from version {from}: {reason}")
            }
            Self::DuplicateId { id } => write!(f, "duplicate project id: {id}"),
            Self::IdNotBelowNextId { id, next_id } => {
                write!(f, "project id {id} is not below next_id {next_id}")
            }
            Self::IdNotFresh { id, next_id } => write!(
                f,
                "project id {id} is neither owned by the replaced instance nor at or above next_id {next_id}"
            ),
            Self::InvariantViolation(InvariantViolation::TempoChangeCount) => write!(
                f,
                "project invariant violated: TempoChangeCount (a tempo map holds at most {MAX_TEMPO_CHANGES} changes)"
            ),
            Self::InvariantViolation(InvariantViolation::AssetRateCount) => write!(
                f,
                "project invariant violated: AssetRateCount (the assets of a project use at most {MAX_ASSET_RATES} distinct sample rates)"
            ),
            Self::InvariantViolation(InvariantViolation::TrackCount) => write!(
                f,
                "project invariant violated: TrackCount (a project holds at most {MAX_TRACKS} tracks)"
            ),
            Self::InvariantViolation(InvariantViolation::ClipCount) => write!(
                f,
                "project invariant violated: ClipCount (a project holds at most {MAX_CLIPS} clips)"
            ),
            Self::InvariantViolation(InvariantViolation::AssetCount) => write!(
                f,
                "project invariant violated: AssetCount (a project holds at most {MAX_ASSETS} assets)"
            ),
            Self::InvariantViolation(InvariantViolation::FileSize) => write!(
                f,
                "project invariant violated: FileSize (a project file holds at most {MAX_PROJECT_FILE_BYTES} bytes)"
            ),
            Self::InvariantViolation(InvariantViolation::TrackName) => write!(
                f,
                "project invariant violated: TrackName (1 to 128 characters, no control, direction or zero-width characters, not blank)"
            ),
            Self::InvariantViolation(invariant) => {
                write!(f, "project invariant violated: {invariant:?}")
            }
            Self::MissingTrack(id) => write!(f, "missing track: {}", id.0),
            Self::MissingAsset(id) => write!(f, "missing asset: {}", id.0),
            Self::MissingClip(id) => write!(f, "missing clip: {}", id.0),
            Self::StretchedClipTrim(id) => write!(f, "clip {} is stretched; crop it in musical ticks", id.0),
            Self::MissingDevice(id) => write!(f, "missing device: {}", id.0),
            Self::MissingWire(id) => write!(f, "missing wire: {}", id.0),
            Self::MissingPanel(id) => write!(f, "missing panel: {}", id.0),
            Self::MissingPreset(id) => write!(f, "missing preset: {}", id.0),
            Self::MissingLauncherSlot(slot) => write!(f, "empty launcher slot on track {} in scene {}", slot.track.0, slot.scene),
            Self::MissingNoteClip(id) => write!(f, "missing note clip: {}", id.0),
            Self::MissingNote(id) => write!(f, "missing note: {}", id.0),
            Self::MissingLane(id) => write!(f, "missing lane: {}", id.0),
            Self::MissingClipPool(id) => write!(f, "missing clip pool: {}", id.0),
            Self::MissingContainer(id) => write!(f, "missing container clip: {}", id.0),
            Self::MissingTakeLane(id) => write!(f, "missing take lane: {}", id.0),
            Self::ClipInContainer(id) => write!(f, "clip belongs to a container: {}", id.0),
            Self::ContainerInContainer(id) => {
                write!(f, "container belongs to a parent container: {}", id.0)
            }
            Self::LimitExceeded(what) => write!(f, "limit exceeded: {what}"),
            Self::TrackInUse(id) => write!(f, "track is referenced by a clip: {}", id.0),
            Self::AssetInUse(id) => write!(f, "asset is referenced by a clip or device: {}", id.0),
            Self::GroupAlreadyOpen => f.write_str("history group is already open"),
            Self::NoOpenGroup => f.write_str("no history group is open"),
            Self::GroupOpen => f.write_str("close the history group before undo or redo"),
            Self::IdExhausted => f.write_str("project id allocator exhausted"),
            Self::InvalidJson(error) => write!(f, "invalid project JSON: {error}"),
            Self::Io(error) => write!(f, "project file I/O failed: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidJson(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidJson(error)
    }
}
