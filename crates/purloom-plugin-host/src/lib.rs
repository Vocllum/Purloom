/// Cleanroom Clap and VST3 plugin host with worker generation fencing and Crashed recovery.
pub mod clap;
pub mod editor;
pub mod ipc;
pub mod lifecycle;
pub mod mock;
pub mod scanner;
pub mod supervisor;
pub mod types;
pub mod vst3;
pub mod worker;

pub use clap::{ClapHostBackend, ClapLibrary, ClapPluginInstance};
pub use editor::{
    CoordinateSpace, EditorLifecycle, EditorPlan, EditorSurface, EmbeddingMode, PlatformKind,
    ResizeRecursionGuard,
};
pub use ipc::{
    AudioExchangeHeader, IpcError, ParamChange, WorkerCommand, WorkerFaultCode, WorkerHandshake,
    WorkerPluginSpec, WorkerResponse, IPC_MAGIC, IPC_VERSION,
};
pub use lifecycle::{FlushOutcome, LatencyNotifyOutcome, LifecycleMachine, PluginLifecycleState};
pub use mock::{
    make_mock_descriptor, EditorCall, MockPluginBackend, MockPluginControl, MockPluginInstance,
    SimulatedPlatform,
};
pub use scanner::{
    default_clap_search_paths, default_clap_search_paths_for_target, default_vst3_search_paths,
    default_vst3_search_paths_for_target, discover_clap_candidates, discover_vst3_candidates,
    fingerprint_clap_candidate, fingerprint_vst3_candidate, plugin_format_status, CacheEntry,
    FileFingerprint, OutOfProcessWorkerProbe, PluginFormatStatus, PluginProbeBackend,
    PluginScanCache, PluginScanRecord, PluginScanner, ProbeOutcome, QuarantineReason,
    QuarantinedPlugin, ScanError, ScanReport, ScannerConfig, DEFAULT_PROBE_TIMEOUT,
};
pub use supervisor::{
    resolve_worker_binary, PluginWorkerSupervisor, ProcessOutcome, SupervisorConfig,
    SupervisorFault, WorkerBridgeInstance, WorkerStateReader, WorkerSupervisorBackend,
    WORKER_BINARY_NAME,
};
pub use types::{
    sort_combined_events, sort_descriptors, sort_events_in_place, EditorSize, Event, EventKind,
    HiDpiScale, ParamModEvent, PluginDescriptor, PluginError, PluginFormat, PluginHostBackend,
    PluginId, PluginInstance, PluginParamInfo, PluginStatus, RawWindowHandle, SortedPluginEvent,
    WorkerGeneration,
};
pub use vst3::{
    merge_vst3_param_points, resolve_vst3_binary_path, restore_vst3_state, Vst3EditDisposition,
    Vst3EditEvent, Vst3EditGuard, Vst3Endpoint, Vst3HostBackend, Vst3HostCallback, Vst3Library,
    Vst3ParamPoint, Vst3PluginInstance, Vst3StateEnvelope, Vst3StateTarget,
};
pub use worker::{
    BypassOnFaultPolicy, ControlCommand, ControlResponse, FaultReason, HostedPluginSlot,
    PluginHostControl, PluginOpaqueState, PluginProcessorNode, RestoreDisposition, RtProcessHeader,
    StateRestoreCoalescer, WorkerFence,
};
