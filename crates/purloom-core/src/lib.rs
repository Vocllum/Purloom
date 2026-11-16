mod asset_path;
mod command;
mod diagnostics;
mod dto;
mod error;
mod history;
mod index;
mod migrate;
mod model;
mod names;
mod project_file;
mod project_open;
mod time;
mod validate;

pub use asset_path::{
    is_forbidden_character, is_reserved_device_name, path_key, MAX_COMPONENT_BYTES,
};
pub use command::{Applied, Command};
#[doc(hidden)]
pub use diagnostics::IndexStats;
pub use error::{Error, InvariantViolation, Result};
pub use history::History;
pub use model::{
    Asset, AssetId, Clip, ClipId, Device, DeviceId, LoopRange, Project, Track, TrackId, TrackMix,
    DEFAULT_PREFERRED_SAMPLE_RATE, MAX_ASSETS, MAX_ASSET_RATES, MAX_CHANNELS, MAX_CLIPS,
    MAX_DEVICES_PER_TRACK, MAX_GAIN, MAX_PARAMS_PER_DEVICE, MAX_SAMPLE_RATE, MAX_TRACKS,
    MIN_SAMPLE_RATE,
};
pub use names::{validate_track_name, ModuleKind, ParamKey};
pub(crate) use project_file::{load_from_str, read_project_source};
pub use project_file::{
    save_atomic, save_atomic_overwriting_newer, save_to_string, MAX_PROJECT_FILE_BYTES,
};
pub use project_open::{hash_file, open_project, AssetStatus, OpenedProject};
pub use time::{Meter, MeterMap, RateMap, Tempo, TempoMap, Tick, MAX_TEMPO_CHANGES, MAX_TIME, PPQ};
pub use validate::validate_project;
