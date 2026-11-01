//! Sample-frame timeline model and deterministic project files.

mod error;
mod index;
mod model;
mod project_file;

pub use error::{Error, InvariantViolation, Result};
pub use model::{Asset, AssetId, Clip, ClipId, Project, Track, TrackId, SAMPLE_RATE};
pub use project_file::{load_from_str, save_atomic, save_to_string};
