mod arm;
mod bus;
mod bus_peaks;
mod compile;
mod count_in;
mod cue;
mod engine;
mod export;
mod graph;
mod hosted_notes;
mod launcher;
mod live;
mod midi;
mod mix;
mod monitor_click;
mod offline;
mod pdc;
mod pdc_delay;
mod plan;
mod plugin_node;
mod processor;
mod scheduler;
mod voice;
mod warp_key;
mod warp_player;

pub use arm::LIVE_NOTE_BIT;
#[doc(hidden)]
pub use bus::fill_feed;
pub use bus::ClipMap;
#[doc(hidden)]
pub use compile::compile as compile_with_project_fades;
pub use compile::{
    check_connection, compile, compile_events, compile_events_within, compile_lanes, compile_live,
    compile_live_with_insert_layout, compile_live_with_plugin_latencies, compile_sidechain_plan,
    compile_sidechain_plan_with_taps, compile_track, compile_with_edge_fade,
    compile_with_event_limit, compile_with_plugin_latencies, compile_with_policy, compute_flat_pdc,
    flatten, flatten_with_cross_mod, keeps_arrangement_edges, note_take_spans, place_clip,
    playback_clip_end, prepare_assets, Budget, CompileError, Compiled, CompiledMixerMod,
    CompiledSidechainPlan, CompiledSidechainRoute, CrossDeviceModRoute, CrossModFlattenResult,
    Diagnostic, DiagnosticKind, FlatPdcPlan, LanePlan, MixerModTarget, OfflineLoopEnd,
    OfflineTakeEnd, Placement, Severity, SidechainTap, SidechainTapOverride, SidechainTargetKind,
    Subject, TrackBuild, TrackPdcBreakdown, EDGE_FADE_MS,
};
pub(crate) use compile::{compile_with_insert_layout, routed_audible};
pub use compile::{
    drum_kit, factory_def, factory_definitions, plan_expand, plan_expand_report, plan_upgrade,
    plan_upgrade_report, plan_upgrade_to, plan_upgrade_with, template_def, Dropped, Planned,
    UpgradeError,
};
pub use count_in::{CountInProgress, CountInSpec};
pub use cue::{ClickMix, ClickRoute, CueMix};
pub use engine::{Engine, EngineConfig, EngineError, MAX_SCRATCH_FRAMES};
pub use export::{
    audible_errors, compile_offline_mix, compile_offline_mix_with_loop_end,
    compile_offline_mix_with_stops, compile_offline_mix_with_take_context, export_project,
    export_project_with_dag_workers, export_project_with_edge_fade, export_project_with_inserts,
    export_project_with_render_inserts, local_insert_hash, ExportError, ExportRange, ExportRate,
    ExportReport, ExportSettings, OfflineInputStops, OfflineInsertGuard, RenderInsert, Tail,
    EXPORT_RATES,
};
pub use graph::{
    BeatMap, BeatSegment, Built, FlatEnd, FlatGraph, FlatKey, FlatNode, FlatWire, GraphDiag,
    GraphPlan, GraphStats, LaneTable, LiveHandle, ParamBank, ParamMap, PlanCurve, PlanPoint, RunAt,
    EVENT_CAP_GLOBAL, EVENT_CAP_VOICE, MAX_FAN_IN, MAX_PLAN_BYTES, MAX_PLAN_COST, MAX_PLAN_NODES,
    MAX_PLAN_WIRES, MAX_VOICES, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES, STEAL_FADE_FRAMES,
};
pub use launcher::{
    evaluate_cycle_operators, repeat_sub_step, ArbitrationOwner, CycleEvalContext, CycleOperators,
    CyclePrng, EvaluatedNoteAction, FollowAction, FollowActionKind, LaunchTiming, LauncherAction,
    LauncherReport, LauncherSource, LauncherState, OccurrenceCondition, RecurrenceRule,
    RepeatsSpec, TrackArbitrationOwner,
};
pub use live::{LiveConfig, LiveEvent};
pub use midi::retrospective::{ArmedMidiCapture, MidiCaptureError, RecentMidi};
pub use midi::{
    offset_in_block, parse_midi, MidiConsumers, MidiEvent, MidiParse, MidiPorts, MidiSender,
    CONTROL_ALL_NOTES_OFF, CONTROL_ALL_SOUND_OFF, CONTROL_MOD_WHEEL, CONTROL_SLIDE,
    CONTROL_SUSTAIN, MAX_MIDI_EVENTS_PER_CALLBACK, MAX_MIDI_PORTS, MIDI_QUEUE_EVENTS,
};
pub use mix::{audible, bus_target, pan_gains, BusMix};
pub use offline::{render_blocks, render_offline, RenderError, MAX_RENDER_BLOCK};
pub use pdc::{
    BusCompileSummary, BusDelayEntry, BypassPolicy, DelayPlan, EdgeDelaySummary,
    GraphCompileSummary, NodeCompileSummary, SendDelayEntry, MAX_PDC_FRAMES,
};
pub use plan::{
    BusLanes, EventTable, Instrument, LaneSlot, PlanBus, PlanClip, PlanError, PlanNote,
    PlanNoteEvent, PlanTrack, RenderPlan, MAX_ENGINE_RATE, MAX_OVERLAP, MAX_PLAN_FRAMES,
    MIN_ENGINE_RATE,
};
pub use plugin_node::{
    make_mock_descriptor, resolve_worker_binary, AudioProcessBuffers, HostedPluginMonitor,
    HostedPluginSlot, MockPluginBackend, MockPluginControl, PluginBackend, PluginBusSpec,
    PluginEngineBridge, PluginFault, PluginFaultEvent, SupervisorConfig, WorkerBridgeInstance,
    WorkerPluginSpec, WorkerSupervisorBackend,
};
pub use processor::{ProcessStats, Processor};
pub use purloom_devices::ModuleRegistry;
pub use purloom_plugin_host::{
    BypassOnFaultPolicy, ControlResponse, Event as PluginEvent, EventKind as PluginEventKind,
    FaultReason, ParamModEvent, PluginDescriptor, PluginError, PluginFormat, PluginHostBackend,
    PluginHostControl, PluginId, PluginInstance, PluginOpaqueState, PluginProcessorNode,
    PluginStatus, RestoreDisposition, WorkerFence, WorkerGeneration,
};
pub use scheduler::{
    DagError, DagLevels, DagNodeId, DagThreadPool, StereoSlotBuffers, DEFAULT_WAVE_SLOT_CAPACITY,
    MAX_DAG_WORKERS,
};
pub use warp_player::{
    WarpAlgorithm, WarpAnchor, WarpBoundary, WarpConfig, WarpError, WarpLoop, WarpMap, WarpMode,
    WarpSource, WarpStreamer, WarpedAudioPlayer, WarpedPlayerConfig, DEFAULT_WARP_CROSSFADE_FRAMES,
    MAX_WARP_CROSSFADE_FRAMES,
};

mod control;
mod transport;

pub use control::{host_pair, host_with_midi, HostControl, PollReport};
pub use telemetry::DriverEvent;
pub use transport::{
    transport_queue, Transport, TransportReceiver, TransportSender, MAX_TRANSPORT_PER_CALLBACK,
    TRANSPORT_QUEUE_CAPACITY,
};

mod capture;
mod clock;
mod dsp_probe;
mod host;
mod negotiate;
mod panic_hook;
mod preview;
mod telemetry;

pub use capture::{
    capture_queue, midi_capture_channel, CaptureInput, CaptureReader, CaptureSpec, CaptureStatus,
    CapturedMidiEvent, MetronomeConfig, MetronomeSynth, MidiCaptureReceiver, MidiCaptureRing,
    MidiCaptureSender, DEFAULT_MIDI_CAPTURE_CAPACITY,
};
pub use clock::{Clock, ManualClock, MonotonicClock};
pub use dsp_probe::{
    DspProbeConsumer, DspProbePacket, DspProbeProducer, DspProbeRing, DEFAULT_DSP_PROBE_CAPACITY,
    DSP_PROBE_PCM_FRAMES, DSP_PROBE_SPECTRUM_BANDS,
};
pub use host::{
    DeviceFormat, DeviceSample, HostError, Pump, PumpConfig, DEFAULT_STAGE_FRAMES, MAX_STAGE_FRAMES,
};
pub use negotiate::{
    negotiate, open_with_default_fallback, BufferCaps, BufferChoice, CapRange, Choice, DeviceCaps,
    NegotiateError, Preference, DEFAULT_BUFFER_TARGET,
};
pub use panic_hook::{install_audio_panic_hook, PanicLocation};
pub use preview::{
    preview_channel, preview_stream, PreviewError, PreviewPhase, PreviewReceiver, PreviewSender,
    PreviewStream, PreviewStreamWriter, PREVIEW_IN_FLIGHT,
};
pub use telemetry::{FaultCause, HostState, OutputAnchor, Telemetry};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(env!("CARGO_PKG_NAME"), "purloom-engine");
    }
}
