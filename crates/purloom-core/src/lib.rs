mod asset_path;
mod budget;
mod changes;
mod clip_pool;
mod command;
mod diagnostics;
mod dto;
mod duplicate;
mod error;
mod freeze;
mod history;
mod ids;
mod index;
mod lanes;
mod lanes_dto;
mod lanes_ops;
mod launcher;
mod launcher_dto;
mod limits;
mod migrate;
mod model;
mod names;
mod notes;
mod notes_dto;
mod notes_ops;
mod production;
mod production_dto;
mod project_file;
mod project_open;
mod replace;
mod saved_insert;
mod saved_insert_dto;
mod stretch;
mod suite;
mod suite_check;
mod suite_dto;
mod suite_file;
mod suite_index;
mod suite_ops;
mod suite_swap;
mod time;
mod tree_cost;
mod validate;

pub use asset_path::{is_forbidden_character, is_reserved_device_name, path_key};
pub use changes::ChangeSet;
pub use clip_pool::{
    ClipCopyMode, ClipPool, ClipPoolId, ClipPoolKind, ContainerChild, ContainerClip, ContainerId,
    ShareMode, TakeLane,
};
pub use command::{Applied, Command};
#[doc(hidden)]
pub use diagnostics::IndexStats;
pub use error::{Error, InvariantViolation, Result};
pub use history::History;
pub use ids::{Addr, LaneId, NoteId, PanelId, PresetId, Target, WireId};
pub use lanes::{DanglingLane, Lane, LanePoint, Shape};
pub use launcher::{
    ArbitrationOwner, ClipEnvelope, ClipEnvelopeLinkMode, CycleOperators, FollowAction,
    FollowActionDuration, FollowActionKind, LaunchQuantize, LauncherArbitration, LauncherClip,
    LauncherSlot, OccurrenceCondition, RecurrenceRule, RepeatsSpec, TrackArbitration,
    TrackArbitrationOwner, MAX_LAUNCHER_SLOTS,
};
pub use limits::{
    DEFAULT_HISTORY_BYTES, DEFAULT_HISTORY_ENTRIES, MAX_ASSETS, MAX_ASSET_RATES, MAX_CHANNELS,
    MAX_CLIPS, MAX_CLIP_POOLS, MAX_COMPONENT_BYTES, MAX_COMP_REGIONS, MAX_CONTAINERS,
    MAX_CONTAINER_CHILDREN, MAX_CONTAINER_NESTING, MAX_DEVICES_PER_TRACK, MAX_GAIN,
    MAX_GROUP_DEPTH, MAX_LANES, MAX_LEAF_NODES_PER_DEVICE, MAX_NAME_BYTES, MAX_NESTING,
    MAX_NODES_PER_PROJECT, MAX_NOTES_PER_CLIP, MAX_NOTES_PER_PROJECT, MAX_NOTE_CLIPS, MAX_NOTE_KEY,
    MAX_NOTE_VELOCITY, MAX_PANEL_BINDINGS, MAX_PANEL_BLOB_BYTES, MAX_PANEL_BLOB_DEPTH,
    MAX_PARAMS_PER_DEVICE, MAX_POINTS_PER_LANE, MAX_POINTS_PER_PROJECT, MAX_PROJECT_FILE_BYTES,
    MAX_SAMPLE_RATE, MAX_SENDS_PER_TRACK, MAX_SUITE_EXPOSED, MAX_SUITE_FILE_BYTES, MAX_SUITE_NODES,
    MAX_SUITE_PANELS, MAX_SUITE_PORTS, MAX_SUITE_PRESETS, MAX_SUITE_RENAMES, MAX_SUITE_WIRES,
    MAX_TAKE_LANES, MAX_TEMPO_CHANGES, MAX_TIME, MAX_TRACKS, MAX_TREE_ESTIMATE_BYTES,
    MIN_SAMPLE_RATE,
};
pub use model::{
    Asset, AssetId, Clip, ClipId, CueRouting, Device, DeviceId, EdgeFadeMode, EdgeFades, LoopRange,
    Project, SendSpec, SendTap, Track, TrackId, TrackKind, TrackMix, DEFAULT_PREFERRED_SAMPLE_RATE,
};
pub use names::{validate_track_name, ModuleKind, ParamKey};
pub use notes::{NewNote, Note, NoteClip};
pub use production::{
    clamp_curve_tension, clamp_fade_curve, eval_curve_progress, eval_curve_segment, eval_fade_gain,
    ClipMixProps, ClipWarpSpec, CompSettings, CurveLaneExt, ExprBreakpoint, KeySignatureSpec,
    NoteExpression, ProductionMeta, ProjectStudioFlags, SegmentCurve, SurfaceControlDef,
    SurfaceDef, SurfaceWidgetKind, TrackInputSource, TrackIoRoute, TrackOutputDest, TrackUiMeta,
    WarpPin, WarpStretchMode, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, CLIP_PITCH_MAX_SEMITONES,
    CLIP_PITCH_MIN_SEMITONES, MAX_CURVE_SEGMENTS_PER_LANE, MAX_EXPR_BREAKPOINTS,
    MAX_PRODUCTION_SURFACES, MAX_SURFACE_COLUMNS, MAX_SURFACE_CONTROLS, MAX_SURFACE_LABEL_BYTES,
    MAX_SURFACE_ROWS, MAX_WARP_PINS_PER_CLIP, NOTE_GAIN_MAX_DB, NOTE_GAIN_MIN_DB,
    NOTE_PITCH_BEND_MAX_CENTS, NOTE_PITCH_BEND_MIN_CENTS,
};
pub(crate) use project_file::{load_from_str, read_project_source};
pub use project_file::{
    required_reader, save_atomic, save_atomic_overwriting_newer, save_new_atomic, save_to_string,
    CLIP_MUTE_READER_VERSION, PRODUCTION_EXTENSIONS_READER_VERSION, SAVED_INSERT_READER_VERSION,
    STUDIO_STATE_READER_VERSION,
};
pub use project_open::{hash_file, open_project, AssetStatus, OpenedProject};
pub use saved_insert::{
    SavedInsert, SavedInsertFormat, MAX_PROJECT_INSERT_BYTES, MAX_SAVED_INSERT_BYTES,
};
pub use suite::{
    Binding, Dangling, DanglingItem, End, Exposed, IdMap, IdMode, NodePosition, Panel, PortDir,
    PortDomain, Preset, Suite, SuiteInit, SuitePort, SuiteRef, Wire, SUITE_KIND,
};
pub use suite_file::{load_suite, load_suite_from_str, save_suite, Rename, SuiteDef};
pub use time::{Meter, MeterMap, RateMap, Tempo, TempoMap, Tick, PPQ};
pub use validate::validate_project;
