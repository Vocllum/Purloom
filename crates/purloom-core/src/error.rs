use std::fmt;

use crate::{AssetId, ClipId, TrackId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvariantViolation {
    SampleRate,
    AssetChannels,
    AssetFrames,
    AssetPath,
    ContentHash,
    ClipStart,
    ClipLength,
    SourceOffset,
    SourceRange,
    TrackOrder,
}

#[derive(Debug)]
pub enum Error {
    InvalidFormat { found: String },
    UnsupportedVersion { version: u64 },
    DuplicateId { id: u64 },
    IdNotBelowNextId { id: u64, next_id: u64 },
    InvariantViolation(InvariantViolation),
    MissingTrack(TrackId),
    MissingAsset(AssetId),
    MissingClip(ClipId),
    TrackInUse(TrackId),
    AssetInUse(AssetId),
    GroupAlreadyOpen,
    NoOpenGroup,
    GroupOpen,
    ZeroHistoryLimit,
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
            Self::DuplicateId { id } => write!(f, "duplicate project id: {id}"),
            Self::IdNotBelowNextId { id, next_id } => {
                write!(f, "project id {id} is not below next_id {next_id}")
            }
            Self::InvariantViolation(invariant) => {
                write!(f, "project invariant violated: {invariant:?}")
            }
            Self::MissingTrack(id) => write!(f, "missing track: {}", id.0),
            Self::MissingAsset(id) => write!(f, "missing asset: {}", id.0),
            Self::MissingClip(id) => write!(f, "missing clip: {}", id.0),
            Self::TrackInUse(id) => write!(f, "track is referenced by a clip: {}", id.0),
            Self::AssetInUse(id) => write!(f, "asset is referenced by a clip: {}", id.0),
            Self::GroupAlreadyOpen => f.write_str("history group is already open"),
            Self::NoOpenGroup => f.write_str("no history group is open"),
            Self::GroupOpen => f.write_str("close the history group before undo or redo"),
            Self::ZeroHistoryLimit => f.write_str("history limit must be at least 1"),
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
