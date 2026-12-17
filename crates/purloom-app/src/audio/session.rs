mod midi_arm;
mod tables;
mod worker;

use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::TryRecvError;
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_core::TempoMap;
use purloom_engine::{
    host_with_midi, BufferChoice, BusMix, Choice, ClickMix, Clock, DeviceCaps, DriverEvent,
    DspProbeConsumer, EngineConfig, EngineError, FaultCause, HostControl, HostedPluginSlot,
    LaunchTiming, LauncherAction, LauncherState, PanicLocation, Preference, PreviewError,
    PreviewPhase, PreviewStream, PumpConfig, Telemetry, MAX_DAG_WORKERS, MAX_PLAN_FRAMES,
};

use super::backend::{driver_bits, Backend, BackendError, EventSink, RunningStream};
use super::banks::{Accepted, Banks, Built, MixUpdates};
use super::negotiate::{caps_equal, negotiate_with_fallback};
use super::panic_text::{rebuild_notice, stderr_line, swallowed_notice};
use super::recovery::{AttemptOutcome, PanicOutcome, RecoveryMachine, RecoveryPolicy};
use super::selector::DeviceSelector;
use super::telemetry::CallbackTelemetry;
use crate::midi_inputs::{MidiBackend, MidiInputs};
pub use midi_arm::MidiRouting;
use tables::Tables;
pub(crate) use tables::{TableConfig, TableFn, TableJob, TableKey, TableSwap};
use worker::{spawn_worker, Done, Job, Outcome, Request, Worker};

pub const REOPEN_INTERVAL_NS: u64 = 1_000_000_000;
pub const MAX_RENEGOTIATIONS: u32 = 3;
pub const MAX_REOPENS: u32 = 3;
const MAX_NOTICES: usize = 32;
const READER_RETRY: &str = "The preview could not start. Try again.";
const PREVIEW_RATE_CHANGED: &str =
    "The audio output changed while the file was loading. Press Preview to try again.";

fn preview_unavailable(state: SessionState) -> String {
    match state {
        SessionState::Starting | SessionState::Running => {
            "The audio output is starting. Try again in a moment."
        }
        SessionState::Rebuilding => "The audio output is reopening. Try again in a moment.",
        SessionState::Silent => "No audio output is available. Check your audio device.",
        SessionState::Faulted => {
            "The audio output stopped working and stays silent. Choose View > Restart Audio Output to hear previews."
        }
        SessionState::Failed => "The audio output could not be opened. Check your audio device.",
    }
    .to_owned()
}

/// Compiles the project for an engine rate; runs on the session's worker thread.
pub type CompileFn = Box<dyn FnMut(u32) -> Result<Built, String> + Send>;

/// Maps a playhead frame at one engine rate to the frame of the same musical position at another.
pub type PositionFn = Box<dyn Fn(u32, u32, i64) -> i64>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Starting,
    Running,
    Rebuilding,
    Silent,
    Faulted,
    Failed,
}

impl fmt::Display for SessionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Rebuilding => "rebuilding",
            Self::Silent => "silent",
            Self::Faulted => "faulted",
            Self::Failed => "failed",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionCounters {
    pub stale_dropped: u64,
    pub swaps: u64,
    pub refused_swaps: u64,
    pub rebuilds: u64,
    pub pump_panics: u64,
    pub reopen_attempts: u64,
    pub open_failures: u64,
    pub compile_errors: u64,
    pub driver_xruns: u64,
    pub driver_other: u64,
    pub table_requests: u64,
    pub table_dropped: u64,
    pub event_swaps: u64,
    pub lane_swaps: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub position: i64,
    pub playing: bool,
    pub callbacks: u64,
    pub frames: u64,
    pub clipped: u64,
    pub deadline_misses: u64,
    pub late_callbacks: u64,
    /// Longest callback since the previous status call.
    pub max_callback_ns: u64,
    pub midi_accepted: u64,
    pub midi_dropped: u64,
    pub seek_unapplied: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionStatus {
    pub state: SessionState,
    pub rate: Option<u32>,
    pub buffer_frames: Option<u32>,
    pub pdc_latency_frames: u32,
    pub device: String,
    pub muted: bool,
    pub plan_version: u64,
    pub compiling: bool,
    pub snapshot: Snapshot,
    pub counters: SessionCounters,
    pub midi_ports: Vec<String>,
    pub notices: Vec<String>,
    pub notices_total: u64,
}

/// The open output a preview was decoded for: its rate and a counter that moves with every reopen and reroute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewOutput {
    pub rate: u32,
    pub epoch: u64,
}

pub struct SessionInputs {
    pub backend: Box<dyn Backend>,
    pub clock: Arc<dyn Clock>,
    pub selector: DeviceSelector,
    pub preference: Preference,
    pub midi: Option<Box<dyn MidiBackend>>,
    pub compile: CompileFn,
    pub position: PositionFn,
    pub muted: bool,
}

/// Playhead conversion through the tempo map: the old rate's `tick_at`, then the new rate's `frame_at`.
pub fn tick_position(tempo: TempoMap) -> PositionFn {
    Box::new(
        move |from, to, frame| match (tempo.at_rate(from), tempo.at_rate(to)) {
            (Ok(old), Ok(new)) => new.frame_at(old.tick_at(frame)),
            _ => frame,
        },
    )
}

struct Host {
    control: HostControl,
    stream: Box<dyn RunningStream>,
    telemetry: Arc<Telemetry>,
    choice: Choice,
    pdc_latency_frames: u32,
    realtime_denied: Arc<AtomicBool>,
    banks: Banks,
    swap_limit: usize,
    armed: Option<u64>,
    arm_refused_at: Option<u64>,
    history: Option<purloom_engine::ArmedMidiCapture>,
    prev_deadline_misses: u64,
    prev_late_callbacks: u64,
    prev_panics: u64,
}

/// What `poll_host` learned about panics in the callback guard of the current pump.
struct PanicSeen {
    cause: Option<FaultCause>,
    fresh: bool,
    location: Option<PanicLocation>,
    message: String,
}

const SWALLOWED_NOTICE_NS: u64 = 10_000_000_000;

enum ProbeOrNegotiateError {
    Fatal(BackendError),
    Retryable(String),
}

struct Intent {
    rate: u32,
    position: i64,
    playing: bool,
    looping: Option<Range<i64>>,
    muted: bool,
    metronome_enabled: bool,
    click_mix: ClickMix,
}

/// Drives a backend, the engine and a compile closure from one control thread; the owner calls `tick` about every 100 ms.
pub struct Session {
    backend: Box<dyn Backend>,
    clock: Arc<dyn Clock>,
    selector: DeviceSelector,
    preference: Preference,
    position: PositionFn,
    midi: Option<MidiInputs>,
    midi_fallback: bool,
    midi_arm: Option<u64>,
    worker: Option<Worker>,
    host: Option<Host>,
    recovery: RecoveryMachine,
    building: Option<Choice>,
    last_attempted_choice: Option<Choice>,
    rejected_configs: Vec<Choice>,
    rejected_caps: Option<DeviceCaps>,
    opened_before: bool,
    version: u64,
    answered: u64,
    plan_version: u64,
    refused_swap: Option<u64>,
    cache_retried: bool,
    output_epoch: u64,
    tables: Tables,
    intent: Intent,
    counters: SessionCounters,
    callback_telemetry: Arc<CallbackTelemetry>,
    notices: Vec<String>,
    notices_total: u64,
    swallowed_notice: Option<(String, u32, u64)>,
    dag_workers: usize,
}

impl Session {
    pub fn start(inputs: SessionInputs) -> Self {
        Self::launch(inputs, None, true)
    }

    pub(crate) fn start_workbench(inputs: SessionInputs, tables: TableConfig) -> Self {
        Self::launch(inputs, Some(tables), false)
    }

    fn launch(inputs: SessionInputs, tables: Option<TableConfig>, midi_fallback: bool) -> Self {
        let SessionInputs {
            backend,
            clock,
            selector,
            preference,
            midi,
            compile,
            position,
            muted,
        } = inputs;
        let midi = midi.map(|backend| MidiInputs::new(backend, Arc::clone(&clock)));
        let mut session = Self {
            backend,
            clock,
            selector,
            preference,
            position,
            midi,
            midi_fallback,
            midi_arm: None,
            worker: None,
            host: None,
            recovery: RecoveryMachine::new(RecoveryPolicy::default()),
            building: None,
            last_attempted_choice: None,
            rejected_configs: Vec::new(),
            rejected_caps: None,
            opened_before: false,
            version: 0,
            answered: 0,
            plan_version: 0,
            refused_swap: None,
            cache_retried: false,
            output_epoch: 0,
            tables: Tables::new(tables.as_ref()),
            intent: Intent {
                rate: 0,
                position: 0,
                playing: false,
                looping: None,
                muted,
                metronome_enabled: false,
                click_mix: ClickMix::default(),
            },
            counters: SessionCounters::default(),
            callback_telemetry: Arc::new(CallbackTelemetry::new()),
            notices: Vec::new(),
            notices_total: 0,
            swallowed_notice: None,
            dag_workers: 1,
        };
        match spawn_worker(compile, tables.map(|config| config.build)) {
            Ok(worker) => {
                session.worker = Some(worker);
                session.begin_attempt();
            }
            Err(error) => session.fail(format!("cannot start the compile thread: {error}")),
        }
        session
    }

    pub fn with_dag_workers(mut self, workers: usize) -> Self {
        self.set_dag_workers(workers);
        self
    }

    pub fn dag_workers(&self) -> usize {
        self.dag_workers
    }

    pub fn set_dag_workers(&mut self, workers: usize) {
        let clamped = workers.clamp(1, MAX_DAG_WORKERS);
        if self.dag_workers == clamped || self.state() == SessionState::Rebuilding {
            return;
        }
        self.dag_workers = clamped;
        if self.host.is_some() && self.state() != SessionState::Faulted {
            self.close_host();
            self.recovery.on_configuration_rebuild();
            self.begin_attempt();
        }
    }

    pub fn set_bus_plugins(
        &mut self,
        bus: u64,
        slots: Vec<HostedPluginSlot>,
    ) -> Result<(), EngineError> {
        match self
            .host
            .as_mut()
            .filter(|host| host.telemetry.fault_cause().is_none())
        {
            Some(host) if host.banks.has_bus(bus) => host.control.set_bus_plugins(bus, slots),
            _ if slots.is_empty() => Ok(()),
            Some(_) => Err(EngineError::BusInvalid),
            None => Err(EngineError::QueueFull),
        }
    }

    pub fn with_reopen_backoff(
        mut self,
        initial_delay_ns: u64,
        max_delay_ns: u64,
        max_reopens: u32,
    ) -> Self {
        self.recovery.set_policy(RecoveryPolicy::exponential(
            initial_delay_ns,
            max_delay_ns,
            max_reopens,
        ));
        self
    }

    pub fn backoff_delay_ns(&self) -> u64 {
        self.recovery.current_delay_ns()
    }

    pub fn xrun_events_total(&self) -> u64 {
        self.callback_telemetry.driver_xrun_events()
    }

    pub fn underrun_count(&self) -> u64 {
        self.callback_telemetry.underruns()
    }

    pub fn overrun_count(&self) -> u64 {
        self.callback_telemetry.overruns()
    }

    pub fn max_callback_ns_peak(&self) -> u64 {
        self.callback_telemetry.max_callback_ns_lifetime()
    }

    pub fn play(&mut self) -> Result<(), EngineError> {
        if let Some(host) = self.host.as_mut() {
            host.control.play()?;
        }
        self.intent.playing = true;
        Ok(())
    }

    pub(crate) fn applied_dsp_probe_graph(&self) -> Option<(u64, u64)> {
        let host = self.host.as_ref()?;
        (self.state() == SessionState::Running
            && self.version == self.plan_version
            && self.pending_retry().is_none()
            && host.control.plans_in_flight() == 0
            && host.telemetry.fault_time_ns().is_none())
        .then_some((self.output_epoch, self.plan_version))
    }

    pub(crate) fn can_count_in(&self) -> bool {
        !self.intent.playing
            && self.intent.looping.is_none()
            && !self.intent.muted
            && !self.launcher_pending()
            && self.version == self.plan_version
            && !self.tables.busy()
            && self.host.as_ref().is_some_and(|host| {
                host.control.plans_in_flight() == 0
                    && host.telemetry.fault_time_ns().is_none()
                    && !host.telemetry.is_playing()
                    && host.control.can_count_in()
            })
    }

    pub(crate) fn play_after_count_in(
        &mut self,
        frame: i64,
        spec: purloom_engine::CountInSpec,
    ) -> Result<(), EngineError> {
        if !self.can_count_in() {
            return Err(EngineError::CountInUnavailable);
        }
        self.host
            .as_mut()
            .ok_or(EngineError::CountInUnavailable)?
            .control
            .play_after_count_in(frame, spec)?;
        self.intent.position = frame;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), EngineError> {
        if let Some(host) = self.host.as_mut() {
            host.control.stop()?;
        }
        self.intent.playing = false;
        Ok(())
    }

    pub fn seek(&mut self, frame: i64) -> Result<(), EngineError> {
        if !(0..=MAX_PLAN_FRAMES).contains(&frame) {
            return Err(EngineError::Seek);
        }
        if let Some(host) = self.host.as_mut() {
            host.control.seek(frame)?;
        }
        self.intent.position = frame;
        Ok(())
    }

    pub fn set_loop(&mut self, range: Option<Range<i64>>) -> Result<(), EngineError> {
        if range
            .as_ref()
            .is_some_and(|r| r.start < 0 || r.end <= r.start || r.end > MAX_PLAN_FRAMES)
        {
            return Err(EngineError::LoopRange);
        }
        if let Some(host) = self.host.as_mut() {
            host.control.set_loop(range.clone())?;
        }
        self.intent.looping = range;
        Ok(())
    }

    pub(crate) fn launcher_pending(&self) -> bool {
        self.recovery.state() != SessionState::Running
            || self.version > self.answered
            || self.pending_retry().is_some()
            || self
                .host
                .as_ref()
                .is_some_and(|host| host.control.seek_unapplied())
    }

    pub(crate) fn launcher(
        &mut self,
        action: LauncherAction,
        timing: LaunchTiming,
    ) -> Result<(), EngineError> {
        self.host
            .as_mut()
            .ok_or(EngineError::QueueFull)?
            .control
            .launcher(action, timing)
    }

    pub(crate) fn launch_from(
        &mut self,
        action: LauncherAction,
        frame: i64,
    ) -> Result<(), EngineError> {
        self.host
            .as_mut()
            .ok_or(EngineError::QueueFull)?
            .control
            .launch_from(frame, action)?;
        self.intent.position = frame;
        self.intent.playing = true;
        Ok(())
    }

    pub(crate) fn launcher_state(&self, track: u64) -> LauncherState {
        self.host
            .as_ref()
            .map_or_else(LauncherState::default, |host| {
                host.banks.launcher_state(track)
            })
    }

    pub(crate) fn take_dsp_probe_consumer(&mut self) -> Option<DspProbeConsumer> {
        self.host
            .as_mut()
            .and_then(|host| host.control.take_dsp_probe_consumer())
    }

    pub fn set_muted(&mut self, muted: bool) {
        if let Some(host) = self.host.as_ref() {
            host.control.set_muted(muted);
        }
        self.intent.muted = muted;
    }

    pub(crate) fn set_click_mix(&mut self, mix: ClickMix) {
        self.intent.click_mix = mix;
        if let Some(host) = self.host.as_ref() {
            host.control.set_click_mix(mix);
        }
    }

    pub(crate) fn set_metronome_enabled(&mut self, enabled: bool) {
        self.intent.metronome_enabled = enabled;
        if let Some(host) = self.host.as_ref() {
            host.control.set_metronome_enabled(enabled);
        }
    }

    pub fn preview_output(&self) -> Result<PreviewOutput, String> {
        match (self.recovery.state(), self.host.as_ref()) {
            (SessionState::Running, Some(host)) => Ok(PreviewOutput {
                rate: host.choice.rate,
                epoch: self.output_epoch,
            }),
            (state, _) => Err(preview_unavailable(state)),
        }
    }

    /// Plays `pcm` next to the project on the open device; `output` must still be the device's output.
    pub fn preview_start(
        &mut self,
        request: u64,
        output: PreviewOutput,
        pcm: Arc<Pcm>,
    ) -> Result<(), String> {
        self.start_preview(output, |control| control.preview_start(request, pcm))
    }

    pub(crate) fn preview_start_stream(
        &mut self,
        request: u64,
        output: PreviewOutput,
        stream: PreviewStream,
    ) -> Result<(), String> {
        self.start_preview(output, |control| {
            control.preview_start_stream(request, stream)
        })
    }

    fn start_preview(
        &mut self,
        output: PreviewOutput,
        start: impl FnOnce(&mut HostControl) -> Result<(), PreviewError>,
    ) -> Result<(), String> {
        let state = self.state();
        let current = self.output_epoch == output.epoch;
        match self.host.as_mut() {
            Some(host)
                if state == SessionState::Running && current && host.choice.rate == output.rate =>
            {
                start(&mut host.control).map_err(|error| {
                    match error {
                        PreviewError::Busy => {
                            "The audio output is still finishing an earlier preview. Try again."
                        }
                        PreviewError::Request => READER_RETRY,
                    }
                    .to_owned()
                })
            }
            Some(_) if state == SessionState::Running => Err(PREVIEW_RATE_CHANGED.to_owned()),
            _ => Err(preview_unavailable(state)),
        }
    }

    pub fn preview_stop(&mut self, request: u64) {
        if let Some(host) = self.host.as_mut() {
            host.control.preview_stop(request);
        }
    }

    /// `Gone` for a request the open device never saw, and for any request once the stream is lost or faulted.
    pub fn preview_phase(&self, request: u64) -> PreviewPhase {
        match (self.state(), self.host.as_ref()) {
            (SessionState::Running, Some(host)) => host.control.preview_phase(request),
            _ => PreviewPhase::Gone,
        }
    }

    pub(crate) fn preview_ran_dry(&self, request: u64) -> bool {
        match (self.state(), self.host.as_ref()) {
            (SessionState::Running, Some(host)) => host.control.preview_ran_dry(request),
            _ => false,
        }
    }

    pub(crate) fn set_preview_gain(&self, linear: f32) {
        if let Some(host) = self.host.as_ref() {
            host.control.set_preview_gain(linear);
        }
    }

    pub(crate) fn preview_played_frames(&self, request: u64, output: PreviewOutput) -> Option<u64> {
        let host = self.host.as_ref()?;
        if self.preview_output().ok()? != output {
            return None;
        }
        host.control.preview_played_frames(request)
    }

    /// The project changed: compile it again at the current rate and swap the result in.
    pub fn edited(&mut self) {
        self.cache_retried = false;
        if let Some(rate) = self.target_rate() {
            self.request(rate);
        }
    }

    pub(crate) fn set_param(&mut self, bus: u64, leaf: (u64, &str), value: f32) -> bool {
        self.host
            .as_ref()
            .is_some_and(|host| host.banks.set(bus, leaf, value))
    }

    pub(crate) fn set_bus_mix(&mut self, bus: u64, mix: BusMix) -> bool {
        self.host.as_mut().is_some_and(|host| {
            host.banks.has_bus(bus) && host.control.set_bus_mix(bus, mix).is_ok()
        })
    }

    /// Largest absolute sample per side since the previous call; zero without a stream.
    pub fn take_peaks(&self) -> [f32; 2] {
        self.host
            .as_ref()
            .map_or([0.0; 2], |host| host.telemetry.take_peaks())
    }

    pub(crate) fn bus_peaks(&self) -> Vec<(u64, [f32; 2])> {
        if self.state() != SessionState::Running {
            return Vec::new();
        }
        self.host
            .as_ref()
            .map_or_else(Vec::new, |host| host.control.bus_peaks())
    }

    pub(crate) fn recording_telemetry(&self) -> Option<Arc<Telemetry>> {
        self.host.as_ref().map(|host| Arc::clone(&host.telemetry))
    }

    pub(crate) fn recording_clock(&self) -> Option<crate::playback::PlaybackClock> {
        let host = self.host.as_ref().filter(|host| {
            self.state() == SessionState::Running && host.telemetry.recording_cutoff_ns().is_none()
        })?;
        let anchors = host
            .telemetry
            .recording_anchors()
            .filter(|_| !host.control.seek_unapplied());
        Some(crate::playback::PlaybackClock {
            now_ns: self.clock.now_ns(),
            sample_rate: host.choice.rate,
            rebuilds: self.counters.rebuilds,
            xruns: self.counters.driver_xruns,
            start_anchor: anchors.map(|(start, _)| start),
            anchor: anchors.map(|(_, latest)| latest),
        })
    }

    pub fn status(&self) -> SessionStatus {
        self.status_with_callback_load().0
    }

    pub(crate) fn status_with_callback_load(&self) -> (SessionStatus, f32) {
        let state = self.state();
        let (rate, buffer_frames, pdc_latency_frames, snapshot) = match self.host.as_ref() {
            Some(host) => {
                let raw_buf = host.telemetry.buffer_frames();
                let buf = if raw_buf > 0 {
                    Some(raw_buf)
                } else {
                    match host.choice.buffer {
                        BufferChoice::Fixed(n) => Some(n),
                        BufferChoice::Default => None,
                    }
                };
                (
                    Some(host.choice.rate),
                    buf,
                    host.pdc_latency_frames,
                    snapshot_of(host, &self.callback_telemetry),
                )
            }
            None => (
                None,
                None,
                0,
                Snapshot {
                    position: self.intent.position,
                    playing: self.intent.playing,
                    ..Snapshot::default()
                },
            ),
        };
        let load = self
            .host
            .as_ref()
            .map_or(0.0, |host| host.telemetry.take_peak_callback_pct());
        let status = SessionStatus {
            state,
            rate,
            buffer_frames,
            pdc_latency_frames,
            device: self.selector.to_string(),
            muted: self.intent.muted,
            plan_version: self.plan_version,
            compiling: self.version > self.answered
                || self.pending_retry().is_some()
                || (state != SessionState::Faulted && self.tables.busy()),
            snapshot,
            counters: self.counters,
            midi_ports: self
                .midi
                .as_ref()
                .map_or_else(Vec::new, MidiInputs::connected_names),
            notices: self.notices.clone(),
            notices_total: self.notices_total,
        };
        (status, load)
    }

    /// Collects driver events and compile results, retries a failed open when it is due and scans for MIDI ports.
    pub fn tick(&mut self) {
        self.poll_host();
        self.flush_midi_arm();
        if let Some(host) = self.host.as_mut() {
            host.banks.reap(host.control.plans_in_flight());
        }
        self.drain_results();
        self.retry_refused_swap();
        self.send_tables();
        if self.recovery.due(self.clock.now_ns()) {
            self.begin_attempt();
        }
        if self.host.is_some() {
            self.poll_midi_inputs();
            if let Some(history) = self.midi_history() {
                history.poll();
            }
            self.collect_midi_notices();
        }
    }

    /// Closes the MIDI inputs, stops the stream, frees the retired plans and the engine, then joins the compile thread.
    pub fn shutdown(mut self) {
        self.close();
    }

    pub(crate) fn state(&self) -> SessionState {
        self.recovery.state()
    }

    fn close(&mut self) {
        self.close_host();
        self.rejected_configs.clear();
        self.rejected_caps = None;
        if let Some(mut worker) = self.worker.take() {
            drop(worker.requests.take());
            if let Some(handle) = worker.handle.take() {
                drop(handle.join());
            }
        }
    }

    fn target_rate(&self) -> Option<u32> {
        self.building
            .map(|choice| choice.rate)
            .or_else(|| self.host.as_ref().map(|host| host.choice.rate))
    }

    fn note(&mut self, message: String) {
        if self.notices.len() == MAX_NOTICES {
            self.notices.remove(0);
        }
        self.notices.push(message);
        self.notices_total += 1;
    }

    fn collect_midi_notices(&mut self) {
        let notices = self.midi.as_mut().map(MidiInputs::take_notices);
        for notice in notices.into_iter().flatten() {
            self.note(notice);
        }
    }

    fn fail(&mut self, message: String) {
        self.building = None;
        self.last_attempted_choice = None;
        if self.recovery.on_fatal_error() {
            self.note(message);
        }
    }

    fn request(&mut self, rate: u32) {
        self.version += 1;
        self.invalidate_tables();
        let sent = self
            .worker
            .as_ref()
            .and_then(|worker| worker.requests.as_ref())
            .is_some_and(|requests| {
                let version = self.version;
                requests.send(Job::Plan(Request { version, rate })).is_ok()
            });
        if !sent {
            self.fail("the compile thread has stopped".to_owned());
        }
    }

    fn negotiated(&mut self) -> Result<Choice, ProbeOrNegotiateError> {
        let caps = match self.backend.probe(&self.selector) {
            Ok(caps) => caps,
            Err(error @ (BackendError::HostUnavailable | BackendError::Permission)) => {
                return Err(ProbeOrNegotiateError::Fatal(error));
            }
            Err(error) => return Err(ProbeOrNegotiateError::Retryable(error.to_string())),
        };
        if self
            .rejected_caps
            .as_ref()
            .is_some_and(|prev| !caps_equal(prev, &caps))
        {
            self.rejected_configs.clear();
        }
        self.rejected_caps = Some(caps.clone());
        negotiate_with_fallback(&caps, &self.preference, &self.rejected_configs)
            .map_err(|error| ProbeOrNegotiateError::Retryable(error.to_string()))
    }

    fn begin_attempt(&mut self) {
        if self.recovery.begin_attempt() {
            self.counters.reopen_attempts += 1;
        }
        match self.negotiated() {
            Ok(choice) => self.build(choice),
            Err(ProbeOrNegotiateError::Fatal(error)) => self.fail(error.to_string()),
            Err(ProbeOrNegotiateError::Retryable(error)) => self.attempt_failed(error),
        }
    }

    fn build(&mut self, choice: Choice) {
        self.building = Some(choice);
        self.last_attempted_choice = Some(choice);
        self.request(choice.rate);
    }

    fn attempt_failed(&mut self, error: String) {
        self.building = None;
        match self.recovery.on_attempt_failed(self.clock.now_ns()) {
            AttemptOutcome::GiveUp { allowed, .. } => {
                self.note(format!("giving up after {allowed} attempts: {error}"));
            }
            AttemptOutcome::Retry { attempt } => {
                self.note(format!("attempt {attempt} failed: {error}"));
            }
        }
    }

    fn drain_results(&mut self) {
        loop {
            let received = match self.worker.as_ref() {
                Some(worker) => worker.results.try_recv(),
                None => return,
            };
            match received {
                Ok(Done::Plan(outcome)) => self.accept(outcome),
                Ok(Done::Tables(done)) => self.tables_done(done),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.fail("the compile thread has stopped".to_owned());
                    return;
                }
            }
        }
    }

    fn accept(&mut self, outcome: Outcome) {
        self.answered = self.answered.max(outcome.version);
        if outcome.version < self.version || self.target_rate() != Some(outcome.rate) {
            self.counters.stale_dropped += 1;
            return;
        }
        match outcome.built {
            Err(message) => self.compile_failed(message),
            Ok(built) => {
                let accepted = Accepted::of(built);
                match self.building {
                    Some(choice) => self.open_host(accepted, choice, outcome.version),
                    None => self.install(accepted, outcome.version),
                }
            }
        }
    }

    fn compile_failed(&mut self, message: String) {
        self.counters.compile_errors += 1;
        if self.building.is_some() {
            self.fail(message);
        } else {
            self.note(format!("compile failed: {message}"));
        }
    }

    fn install(&mut self, accepted: Accepted, version: u64) {
        let Some(host) = self.host.as_mut() else {
            return;
        };
        let Accepted {
            plan,
            pdc_latency_frames,
            banks,
            fixes,
            diagnostics,
        } = accepted;
        match host.control.swap_plan(plan) {
            Ok(()) => {
                host.banks.replace(banks, host.control.plans_in_flight());
                host.pdc_latency_frames = pdc_latency_frames;
                self.counters.swaps += 1;
                self.plan_version = version;
                self.flush_midi_arm();
                self.send_fixes(fixes);
                if let Some(diagnostics) =
                    diagnostics.filter(|_| self.state() == SessionState::Running)
                {
                    if diagnostics.retry_after_retirement {
                        self.retry_after_plan_retirement();
                    }
                    diagnostics.publish();
                }
            }
            Err(EngineError::PlanBacklog | EngineError::QueueFull) => {
                self.counters.refused_swaps += 1;
                self.refused_swap = Some(host.telemetry.callbacks());
            }
            Err(error) => self.note(format!("cannot swap the plan: {error}")),
        }
    }

    fn send_fixes(&mut self, fixes: MixUpdates) {
        let Some(host) = self.host.as_mut() else {
            return;
        };
        let refused = fixes
            .into_iter()
            .filter(|&(bus, mix)| host.control.set_bus_mix(bus, mix).is_err())
            .count();
        if refused > 0 {
            self.refused_swap = Some(host.telemetry.callbacks());
        }
    }

    /// Let the audio thread retire a previous plan before retrying a cache-bound restore.
    pub(crate) fn retry_after_plan_retirement(&mut self) {
        if self.cache_retried {
            return;
        }
        if let Some(host) = self.host.as_ref() {
            self.cache_retried = true;
            self.refused_swap
                .get_or_insert_with(|| host.telemetry.callbacks());
        }
    }

    fn pending_retry(&self) -> Option<u64> {
        self.refused_swap
            .filter(|_| self.state() != SessionState::Faulted)
    }

    fn retry_refused_swap(&mut self) {
        let Some(refused_at) = self.pending_retry() else {
            return;
        };
        let caught_up = self.host.as_ref().is_some_and(|host| {
            host.control.plans_in_flight() == 0
                && host.telemetry.callbacks() > refused_at
                && (!self.cache_retried || !host.control.audio_releases_pending())
        });
        if caught_up {
            self.refused_swap = None;
            if let Some(rate) = self.target_rate() {
                self.request(rate);
            }
        }
    }

    fn open_host(&mut self, accepted: Accepted, choice: Choice, version: u64) {
        let Accepted {
            plan,
            pdc_latency_frames,
            banks,
            fixes,
            diagnostics,
        } = accepted;
        self.building = None;
        let engine = EngineConfig::new(choice.rate).with_dag_workers(self.dag_workers);
        let swap_limit = engine.plans_in_flight;
        let pump_config = PumpConfig::new(choice.format, choice.channels);
        let (mut control, pump, mut ports) =
            match host_with_midi(engine, pump_config, plan, Arc::clone(&self.clock)) {
                Ok(parts) => parts,
                Err(error) => return self.fail(error.to_string()),
            };
        let mut pump = if self.midi_fallback {
            pump
        } else {
            pump.without_midi_fallback()
        };
        let history = self
            .midi
            .as_ref()
            .and_then(|_| pump.capture_midi(&mut ports));
        let telemetry = control.telemetry();
        self.restore_intent(&mut control, choice.rate);
        let reported = Arc::clone(&telemetry);
        let realtime_denied = Arc::new(AtomicBool::new(false));
        let denied = Arc::clone(&realtime_denied);
        let cb_tel = Arc::clone(&self.callback_telemetry);
        let cb_clock = Arc::clone(&self.clock);
        let sink: EventSink = Arc::new(move |event| {
            let at_ns = cb_clock.now_ns();
            cb_tel.record_backend_event(event, at_ns);
            match driver_bits(event) {
                Some(bits) => reported.report_at(bits, at_ns),
                None => denied.store(true, Ordering::Relaxed),
            }
        });
        match self.backend.open(&self.selector, &choice, pump, sink) {
            Ok(stream) => {
                self.counters.rebuilds += u64::from(self.opened_before);
                self.opened_before = true;
                self.last_attempted_choice = None;
                self.recovery.on_open_ok();
                self.plan_version = version;
                self.output_epoch += 1;
                self.host = Some(Host {
                    control,
                    stream,
                    telemetry,
                    choice,
                    pdc_latency_frames,
                    realtime_denied,
                    banks,
                    swap_limit,
                    armed: None,
                    arm_refused_at: None,
                    history,
                    prev_deadline_misses: 0,
                    prev_late_callbacks: 0,
                    prev_panics: 0,
                });
                self.flush_midi_arm();
                self.send_fixes(fixes);
                if let Some(midi) = self.midi.as_mut() {
                    midi.bind(ports);
                }
                self.collect_midi_notices();
                if let Some(diagnostics) = diagnostics {
                    diagnostics.publish();
                }
            }
            Err(error) => self.open_failed(&error),
        }
    }

    fn open_failed(&mut self, error: &BackendError) {
        self.counters.open_failures += 1;
        if *error == BackendError::UnsupportedConfig {
            if let Some(choice) = self.last_attempted_choice.take() {
                if !self.rejected_configs.contains(&choice) {
                    self.rejected_configs.push(choice);
                }
            }
        }
        if matches!(
            error,
            BackendError::HostUnavailable | BackendError::Permission
        ) {
            self.fail(error.to_string());
        } else {
            self.attempt_failed(error.to_string());
        }
    }

    fn restore_intent(&mut self, control: &mut HostControl, rate: u32) {
        if self.intent.rate != 0 && self.intent.rate != rate {
            let (from, to) = (self.intent.rate, rate);
            self.intent.position = (self.position)(from, to, self.intent.position);
            self.intent.looping = self.intent.looping.take().and_then(|range| {
                let start = (self.position)(from, to, range.start);
                let end = (self.position)(from, to, range.end);
                (start < end).then_some(start..end)
            });
        }
        self.intent.rate = rate;
        control.set_muted(self.intent.muted);
        control.set_click_mix(self.intent.click_mix);
        control.set_metronome_enabled(self.intent.metronome_enabled);
        let mut refused = Vec::new();
        if self.intent.position != 0 {
            refused.extend(control.seek(self.intent.position).err());
        }
        if let Some(range) = self.intent.looping.clone() {
            refused.extend(control.set_loop(Some(range)).err());
        }
        if self.intent.playing {
            refused.extend(control.play().err());
        }
        for error in refused {
            self.note(format!("cannot restore the transport: {error}"));
        }
    }

    fn close_host(&mut self) {
        self.refused_swap = None;
        self.cache_retried = false;
        self.tables.reset();
        if let Some(midi) = self.midi.as_mut() {
            midi.close_all();
        }
        if let Some(Host {
            control,
            stream,
            telemetry,
            ..
        }) = self.host.take()
        {
            drop(stream);
            if telemetry.callbacks() > 0 && !control.seek_unapplied() {
                self.intent.position = telemetry.position();
            }
            control.shutdown();
        }
    }

    fn poll_host(&mut self) {
        if self.state() == SessionState::Faulted {
            return;
        }
        let (report, released, denied, max_cb, dl, late, panics) = match self.host.as_mut() {
            Some(host) => {
                let report = host.control.poll();
                let released = host.stream.released();
                let denied = host.realtime_denied.swap(false, Ordering::Relaxed);
                let max_cb = host.telemetry.max_callback_ns();
                let dl = host.telemetry.deadline_misses();
                let late = host.telemetry.late_callbacks();
                let dl_delta = dl.saturating_sub(host.prev_deadline_misses);
                let late_delta = late.saturating_sub(host.prev_late_callbacks);
                host.prev_deadline_misses = dl;
                host.prev_late_callbacks = late;
                let count = host.telemetry.panic_count();
                let fresh = count > host.prev_panics;
                host.prev_panics = count;
                let panics = PanicSeen {
                    cause: host.telemetry.fault_cause(),
                    fresh,
                    location: if report.faulted || fresh {
                        host.telemetry.panic_location()
                    } else {
                        None
                    },
                    message: if fresh {
                        host.telemetry.panic_message()
                    } else {
                        String::new()
                    },
                };
                (
                    report, released, denied, max_cb, dl_delta, late_delta, panics,
                )
            }
            None => return,
        };
        self.callback_telemetry
            .fold_engine_metrics(max_cb, dl, late, self.clock.now_ns());
        if denied {
            self.note("the driver refused real-time priority to the audio thread".to_owned());
        }
        if panics.fresh {
            eprintln!("{}", stderr_line(panics.location.as_ref(), &panics.message));
        }
        if report.faulted {
            if panics.cause == Some(FaultCause::Panic) {
                self.pump_panicked(&panics.location);
            } else {
                self.recovery.on_faulted();
                self.note("the audio callback failed and stays silent".to_owned());
            }
            return;
        }
        if panics.fresh {
            self.panic_swallowed(&panics.location);
        }
        let events = report.events | if released { DriverEvent::LOST } else { 0 };
        if events & DriverEvent::XRUN != 0 {
            self.counters.driver_xruns += 1;
        }
        if events & DriverEvent::OTHER != 0 {
            self.counters.driver_other += 1;
            self.note("the driver reported an error".to_owned());
        }
        if events & DriverEvent::LOST != 0 {
            self.lost();
        } else if events & DriverEvent::REBUILD != 0 {
            self.recover("the stream was invalidated", None);
        } else if events & DriverEvent::REROUTED != 0 {
            self.rerouted();
        }
    }

    /// A panic faulted the pump: rebuild within the budget, or end in `Faulted`.
    fn pump_panicked(&mut self, location: &Option<PanicLocation>) {
        self.counters.pump_panics += 1;
        match self.recovery.on_pump_panic(self.clock.now_ns()) {
            PanicOutcome::Rebuild { used, budget } => {
                self.close_host();
                self.building = None;
                self.rejected_configs.clear();
                self.rejected_caps = None;
                self.last_attempted_choice = None;
                let seconds = self.recovery.pump_panic_window_ns() / 1_000_000_000;
                self.note(rebuild_notice(location.as_ref(), used, budget, seconds));
            }
            PanicOutcome::Exhausted { .. } | PanicOutcome::NoReopens => {
                self.note("the audio callback failed and stays silent".to_owned());
            }
        }
    }

    /// The DAG scheduler caught a panic of a node on the audio thread: the pump lives on, say so once per place and 10 seconds.
    fn panic_swallowed(&mut self, location: &Option<PanicLocation>) {
        let now = self.clock.now_ns();
        let key = location
            .as_ref()
            .map_or((String::new(), 0), |at| (at.file.clone(), at.line));
        if let Some((file, line, at)) = &self.swallowed_notice {
            if (file.as_str(), *line) == (key.0.as_str(), key.1)
                && now.saturating_sub(*at) < SWALLOWED_NOTICE_NS
            {
                return;
            }
        }
        self.swallowed_notice = Some((key.0, key.1, now));
        self.note(swallowed_notice(location.as_ref()));
    }

    fn lost(&mut self) {
        if matches!(self.selector, DeviceSelector::Id(_)) {
            self.close_host();
            self.recovery.on_lost(false, self.clock.now_ns());
            let message = format!(
                "the output device {} was lost; staying silent",
                self.selector
            );
            self.note(message);
        } else {
            self.recover("the default output device was lost", None);
        }
    }

    fn rerouted(&mut self) {
        self.output_epoch += 1;
        let Some(current) = self.host.as_ref().map(|host| host.choice) else {
            return;
        };
        match self.negotiated() {
            Ok(choice) if choice.rate != current.rate => {
                self.recover("the device sample rate changed", Some(0));
            }
            Ok(choice)
                if choice.channels != current.channels || choice.format != current.format =>
            {
                self.recover("the device configuration changed", Some(0));
            }
            Ok(_) => {}
            Err(ProbeOrNegotiateError::Fatal(error)) => {
                self.close_host();
                self.fail(error.to_string());
            }
            Err(ProbeOrNegotiateError::Retryable(_)) => self.lost(),
        }
    }

    fn recover(&mut self, reason: &str, wait_ns: Option<u64>) {
        self.close_host();
        self.building = None;
        self.rejected_configs.clear();
        self.rejected_caps = None;
        self.last_attempted_choice = None;
        if self.recovery.on_recover(self.clock.now_ns(), wait_ns) {
            self.note(format!("{reason}; reopening"));
        } else {
            self.note(format!("{reason}; staying silent"));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

fn snapshot_of(host: &Host, callback_telemetry: &CallbackTelemetry) -> Snapshot {
    let telemetry = &host.telemetry;
    let seek_unapplied = host.control.seek_unapplied();
    let max_callback_ns = telemetry.take_max_callback_ns();
    callback_telemetry.observe_max_callback_ns(max_callback_ns);
    Snapshot {
        position: telemetry.position(),
        playing: telemetry.is_playing(),
        callbacks: telemetry.callbacks(),
        frames: telemetry.frames(),
        clipped: telemetry.clipped(),
        deadline_misses: telemetry.deadline_misses(),
        late_callbacks: telemetry.late_callbacks(),
        max_callback_ns,
        midi_accepted: telemetry.midi_accepted(),
        midi_dropped: telemetry.midi_dropped(),
        seek_unapplied,
    }
}
