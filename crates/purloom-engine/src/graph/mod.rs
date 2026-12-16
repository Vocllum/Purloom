mod beats;
mod build;
mod flat;
mod params;
mod regions;
mod run;
mod scc;
mod voices;

pub use beats::{BeatMap, BeatSegment};
pub(crate) use build::{reaches, AssetBindings, PreparedGraph};
pub use build::{Built, GraphDiag, GraphPlan, GraphStats};
pub use flat::{
    FlatEnd, FlatGraph, FlatKey, FlatNode, FlatWire, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES,
};
pub use params::{LaneTable, LiveHandle, ParamBank, ParamMap, PlanCurve, PlanPoint};
pub(crate) use run::RestartKind;
pub use run::RunAt;

pub const MAX_PLAN_NODES: usize = 256;
pub const MAX_PLAN_WIRES: usize = 1024;
pub const MAX_FAN_IN: usize = 32;
pub const MAX_VOICES: usize = 64;
pub const MAX_PLAN_COST: usize = 2048;
pub const MAX_PLAN_BYTES: u64 = 256 << 20;
pub const EVENT_CAP_GLOBAL: usize = 512;
pub const EVENT_CAP_VOICE: usize = 8;
pub const STEAL_FADE_FRAMES: u32 = 64;
