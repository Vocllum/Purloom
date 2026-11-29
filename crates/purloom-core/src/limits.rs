pub use crate::asset_path::MAX_COMPONENT_BYTES;
pub use crate::model::{
    MAX_ASSETS, MAX_ASSET_RATES, MAX_CHANNELS, MAX_CLIPS, MAX_DEVICES_PER_TRACK, MAX_GAIN,
    MAX_PARAMS_PER_DEVICE, MAX_SAMPLE_RATE, MAX_TRACKS, MIN_SAMPLE_RATE,
};
pub use crate::names::MAX_NAME_BYTES;
pub use crate::project_file::MAX_PROJECT_FILE_BYTES;
pub use crate::time::{MAX_TEMPO_CHANGES, MAX_TIME};

pub const MAX_SUITE_NODES: usize = 128;
pub const MAX_SUITE_WIRES: usize = 512;
pub const MAX_SUITE_EXPOSED: usize = 256;
pub const MAX_SUITE_PORTS: usize = 64;
pub const MAX_SUITE_PANELS: usize = 8;
pub const MAX_SUITE_PRESETS: usize = 64;
pub const MAX_SUITE_RENAMES: usize = 1_024;
pub const MAX_SUITE_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_TREE_ESTIMATE_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_PANEL_BLOB_BYTES: usize = 256 * 1024;
pub const MAX_PANEL_BLOB_DEPTH: usize = 32;
pub const MAX_PANEL_BINDINGS: usize = 1_024;
pub const MAX_NESTING: usize = 4;
pub const MAX_LEAF_NODES_PER_DEVICE: usize = 256;
pub const MAX_NODES_PER_PROJECT: usize = 8_192;
pub const MAX_NOTE_CLIPS: usize = 65_536;
pub const MAX_NOTES_PER_CLIP: usize = 200_000;
pub const MAX_NOTES_PER_PROJECT: usize = 4_000_000;
pub const MAX_LANES: usize = 16_384;
pub const MAX_POINTS_PER_LANE: usize = 65_536;
pub const MAX_POINTS_PER_PROJECT: usize = 4_000_000;
pub const MAX_NOTE_KEY: u8 = 127;
pub const MAX_NOTE_VELOCITY: u8 = 127;
pub const DEFAULT_HISTORY_ENTRIES: usize = 1_000;
pub const DEFAULT_HISTORY_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CLIP_POOLS: usize = 65_536;
pub const MAX_CONTAINERS: usize = 65_536;
pub const MAX_CONTAINER_CHILDREN: usize = 4_096;
pub const MAX_CONTAINER_NESTING: usize = 16;
pub const MAX_TAKE_LANES: usize = 16_384;
pub const MAX_COMP_REGIONS: usize = 4_096;
pub const MAX_SENDS_PER_TRACK: usize = 32;
pub const MAX_GROUP_DEPTH: usize = 32;
