#![allow(dead_code)]

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::{
    tick_position, Backend, BackendError, BackendEvent, CompileFn, DeviceSelector, EventSink,
    MidiBackend, MidiConnection, MidiError, PortInfo, RunningStream, Session, SessionInputs,
    SessionState, SessionStatus,
};
use purloom_audio_io::Pcm;
use purloom_core::TempoMap;
use purloom_devices::StereoEffect;
use purloom_engine::{
    BufferCaps, CapRange, Choice, Clock, DeviceCaps, DeviceFormat, ManualClock, MidiSender,
    PlanBus, PlanClip, Preference, Pump, RenderPlan, Telemetry,
};

pub type Log = Arc<Mutex<Vec<String>>>;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn caps_at(rate: u32) -> DeviceCaps {
    DeviceCaps {
        default_rate: Some(rate),
        ranges: vec![CapRange {
            channels: 2,
            rate_min: rate,
            rate_max: rate,
            format: Some(DeviceFormat::F32),
            buffer: BufferCaps::Range { min: 64, max: 4096 },
        }],
    }
}

struct SimState {
    caps: DeviceCaps,
    probe_error: Option<BackendError>,
    open_errors: VecDeque<BackendError>,
    probes: Vec<(u64, DeviceSelector)>,
    opens: Vec<(u64, DeviceSelector, Choice)>,
    sink: Option<EventSink>,
    pump: Option<Pump>,
    telemetries: Vec<Arc<Telemetry>>,
    live: usize,
    dropped: usize,
    on_drop: Option<Box<dyn Fn() -> String + Send>>,
}

#[derive(Clone)]
pub struct Sim {
    state: Arc<Mutex<SimState>>,
    released: Arc<AtomicBool>,
    clock: Arc<ManualClock>,
    log: Log,
}

impl Sim {
    pub fn new(clock: Arc<ManualClock>, log: Log, rate: u32) -> Self {
        Self {
            state: Arc::new(Mutex::new(SimState {
                caps: caps_at(rate),
                probe_error: None,
                open_errors: VecDeque::new(),
                probes: Vec::new(),
                opens: Vec::new(),
                sink: None,
                pump: None,
                telemetries: Vec::new(),
                live: 0,
                dropped: 0,
                on_drop: None,
            })),
            released: Arc::new(AtomicBool::new(false)),
            clock,
            log,
        }
    }

    pub fn backend(&self) -> Box<dyn Backend> {
        Box::new(SimBackend { sim: self.clone() })
    }

    pub fn set_rate(&self, rate: u32) {
        lock(&self.state).caps = caps_at(rate);
    }

    pub fn fail_probe(&self, error: Option<BackendError>) {
        lock(&self.state).probe_error = error;
    }

    pub fn fail_opens(&self, errors: Vec<BackendError>) {
        lock(&self.state).open_errors = errors.into();
    }

    pub fn on_drop(&self, note: impl Fn() -> String + Send + 'static) {
        lock(&self.state).on_drop = Some(Box::new(note));
    }

    pub fn probes(&self) -> Vec<(u64, DeviceSelector)> {
        lock(&self.state).probes.clone()
    }

    pub fn probe_times(&self) -> Vec<u64> {
        self.probes().into_iter().map(|(time, _)| time).collect()
    }

    pub fn opens(&self) -> Vec<(u64, DeviceSelector, Choice)> {
        lock(&self.state).opens.clone()
    }

    pub fn live_streams(&self) -> usize {
        lock(&self.state).live
    }

    pub fn dropped_streams(&self) -> usize {
        lock(&self.state).dropped
    }

    pub fn telemetries(&self) -> Vec<Arc<Telemetry>> {
        lock(&self.state).telemetries.clone()
    }

    pub fn telemetry(&self) -> Arc<Telemetry> {
        self.telemetries().pop().expect("a stream was opened")
    }

    pub fn render(&self, frames: usize) -> Option<Vec<f32>> {
        let mut state = lock(&self.state);
        let pump = state.pump.as_mut()?;
        let mut out = vec![0.3333_f32; frames * 2];
        pump.render(&mut out);
        Some(out)
    }

    pub fn render_wrong_sample_type(&self) {
        let mut state = lock(&self.state);
        let pump = state.pump.as_mut().expect("a stream is open");
        pump.render(&mut [0_i16; 8]);
    }

    pub fn emit(&self, event: BackendEvent) {
        let sink = lock(&self.state).sink.clone().expect("a stream is open");
        sink(event);
    }

    pub fn release_callback(&self) {
        self.released.store(true, Ordering::SeqCst);
    }
}

struct SimBackend {
    sim: Sim,
}

impl Backend for SimBackend {
    fn probe(&mut self, selector: &DeviceSelector) -> Result<DeviceCaps, BackendError> {
        let mut state = lock(&self.sim.state);
        state
            .probes
            .push((self.sim.clock.now_ns(), selector.clone()));
        match &state.probe_error {
            Some(error) => Err(error.clone()),
            None => Ok(state.caps.clone()),
        }
    }

    fn open(
        &mut self,
        selector: &DeviceSelector,
        choice: &Choice,
        pump: Pump,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        let mut state = lock(&self.sim.state);
        state
            .opens
            .push((self.sim.clock.now_ns(), selector.clone(), *choice));
        if let Some(error) = state.open_errors.pop_front() {
            return Err(error);
        }
        assert_eq!((choice.channels, choice.format), (2, DeviceFormat::F32));
        state.telemetries.push(pump.telemetry());
        state.pump = Some(pump);
        state.sink = Some(events);
        state.live += 1;
        self.sim.released.store(false, Ordering::SeqCst);
        Ok(Box::new(SimStream {
            sim: self.sim.clone(),
        }))
    }
}

struct SimStream {
    sim: Sim,
}

impl RunningStream for SimStream {
    fn released(&self) -> bool {
        self.sim.released.load(Ordering::SeqCst)
    }
}

impl Drop for SimStream {
    fn drop(&mut self) {
        let mut state = lock(&self.sim.state);
        let note = state.on_drop.as_ref().map(|note| note());
        state.pump = None;
        state.sink = None;
        state.live -= 1;
        state.dropped += 1;
        let entry = match note {
            Some(note) => format!("stream dropped; {note}"),
            None => "stream dropped".to_owned(),
        };
        lock(&self.sim.log).push(entry);
    }
}

struct MidiState {
    ports: Vec<PortInfo>,
    list_error: Option<MidiError>,
    connect_errors: BTreeMap<String, MidiError>,
    senders: BTreeMap<String, MidiSender>,
    connects: Vec<String>,
    closes: Vec<String>,
    lists: usize,
}

#[derive(Clone)]
pub struct SimMidi {
    state: Arc<Mutex<MidiState>>,
    log: Log,
}

impl SimMidi {
    pub fn new(log: Log) -> Self {
        Self {
            state: Arc::new(Mutex::new(MidiState {
                ports: Vec::new(),
                list_error: None,
                connect_errors: BTreeMap::new(),
                senders: BTreeMap::new(),
                connects: Vec::new(),
                closes: Vec::new(),
                lists: 0,
            })),
            log,
        }
    }

    pub fn backend(&self) -> Box<dyn MidiBackend> {
        Box::new(SimMidiBackend { midi: self.clone() })
    }

    pub fn add_port(&self, id: &str, name: &str) {
        lock(&self.state).ports.push(PortInfo {
            id: id.to_owned(),
            name: name.to_owned(),
        });
    }

    pub fn remove_port(&self, id: &str) {
        lock(&self.state).ports.retain(|port| port.id != id);
    }

    pub fn fail_listing(&self, error: Option<MidiError>) {
        lock(&self.state).list_error = error;
    }

    pub fn fail_connect(&self, id: &str, message: &str) {
        lock(&self.state)
            .connect_errors
            .insert(id.to_owned(), MidiError(message.to_owned()));
    }

    pub fn allow_connect(&self, id: &str) {
        lock(&self.state).connect_errors.remove(id);
    }

    pub fn connects(&self) -> Vec<String> {
        lock(&self.state).connects.clone()
    }

    pub fn closes(&self) -> Vec<String> {
        lock(&self.state).closes.clone()
    }

    pub fn lists(&self) -> usize {
        lock(&self.state).lists
    }

    pub fn open_ids(&self) -> Vec<String> {
        lock(&self.state).senders.keys().cloned().collect()
    }

    pub fn slot_of(&self, id: &str) -> Option<usize> {
        lock(&self.state).senders.get(id).map(MidiSender::slot)
    }

    pub fn send(&self, id: &str, bytes: &[u8]) {
        lock(&self.state)
            .senders
            .get_mut(id)
            .expect("the port is connected")
            .push_raw(bytes);
    }
}

struct SimMidiBackend {
    midi: SimMidi,
}

impl MidiBackend for SimMidiBackend {
    fn ports(&mut self) -> Result<Vec<PortInfo>, MidiError> {
        let mut state = lock(&self.midi.state);
        state.lists += 1;
        match &state.list_error {
            Some(error) => Err(error.clone()),
            None => Ok(state.ports.clone()),
        }
    }

    fn connect(
        &mut self,
        id: &str,
        sender: MidiSender,
    ) -> Result<Box<dyn MidiConnection>, (MidiError, MidiSender)> {
        let mut state = lock(&self.midi.state);
        if let Some(error) = state.connect_errors.get(id) {
            return Err((error.clone(), sender));
        }
        state.senders.insert(id.to_owned(), sender);
        state.connects.push(id.to_owned());
        Ok(Box::new(SimConnection {
            midi: self.midi.clone(),
            id: id.to_owned(),
        }))
    }
}

struct SimConnection {
    midi: SimMidi,
    id: String,
}

impl MidiConnection for SimConnection {
    fn close(self: Box<Self>) -> MidiSender {
        let mut state = lock(&self.midi.state);
        let sender = state
            .senders
            .remove(&self.id)
            .expect("a connection is closed once");
        state.closes.push(self.id.clone());
        lock(&self.midi.log).push(format!("midi closed {}", self.id));
        sender
    }
}

pub fn pcm() -> Arc<Pcm> {
    let samples: Vec<f32> = (0..96_000_u32 * 2)
        .map(|index| ((index % 199) as f32 - 99.0) / 200.0)
        .collect();
    Arc::new(Pcm::new(2, samples.into_boxed_slice()).expect("stereo frames"))
}

pub fn audible_plan(rate: u32, pcm: &Arc<Pcm>) -> RenderPlan {
    let clip = PlanClip {
        pcm: Arc::clone(pcm),
        start: 0,
        pcm_start: 0,
        frames: pcm.frames,
        fade_in: 0,
        fade_out: 0,
        gain: 1.0,
        fade_in_curve: 0.0,
        fade_out_curve: 0.0,
        reverse: false,
        loop_frames: None,
        pitch_semitones: 0.0,
    };
    let bus = PlanBus::new(1, vec![clip], Vec::new(), [0.5, 0.5]).expect("a valid bus");
    RenderPlan::empty()
        .with_buses(rate, vec![bus])
        .expect("a valid plan")
}

pub struct CompileProbe {
    calls: Arc<Mutex<Vec<u32>>>,
    gates: Arc<Mutex<VecDeque<mpsc::Receiver<()>>>>,
    failures: Arc<Mutex<VecDeque<String>>>,
    panics: Arc<Mutex<usize>>,
    pub started: mpsc::Receiver<usize>,
}

impl CompileProbe {
    pub fn calls(&self) -> Vec<u32> {
        lock(&self.calls).clone()
    }

    pub fn gate(&self) -> mpsc::Sender<()> {
        let (open, gate) = mpsc::channel();
        lock(&self.gates).push_back(gate);
        open
    }

    pub fn fail_next(&self, message: &str) {
        lock(&self.failures).push_back(message.to_owned());
    }

    pub fn panic_next(&self) {
        *lock(&self.panics) += 1;
    }

    pub fn wait_started(&self, index: usize) {
        while self.started.recv().expect("the compile closure lives") != index {}
    }
}

pub fn fake_compile(pcm: Arc<Pcm>, audible: bool) -> (CompileFn, CompileProbe) {
    let calls: Arc<Mutex<Vec<u32>>> = Arc::default();
    let gates: Arc<Mutex<VecDeque<mpsc::Receiver<()>>>> = Arc::default();
    let failures: Arc<Mutex<VecDeque<String>>> = Arc::default();
    let panics: Arc<Mutex<usize>> = Arc::default();
    let (started_sender, started) = mpsc::channel();
    let probe = CompileProbe {
        calls: Arc::clone(&calls),
        gates: Arc::clone(&gates),
        failures: Arc::clone(&failures),
        panics: Arc::clone(&panics),
        started,
    };
    let compile: CompileFn = Box::new(move |rate| {
        let index = {
            let mut calls = lock(&calls);
            calls.push(rate);
            calls.len()
        };
        let _ = started_sender.send(index);
        let gate = lock(&gates).pop_front();
        if let Some(gate) = gate {
            let _ = gate.recv_timeout(GATE_WATCHDOG);
        }
        if let Some(message) = lock(&failures).pop_front() {
            return Err(message);
        }
        let panic_now = {
            let mut pending = lock(&panics);
            let now = *pending > 0;
            *pending = pending.saturating_sub(1);
            now
        };
        if panic_now {
            panic!("the fake compile was told to panic");
        }
        if audible {
            Ok(audible_plan(rate, &pcm).into())
        } else {
            Ok(RenderPlan::empty().into())
        }
    });
    (compile, probe)
}

const WAIT_LIMIT: Duration = Duration::from_secs(30);
const GATE_WATCHDOG: Duration = Duration::from_secs(40);
pub const SECOND: u64 = 1_000_000_000;

pub struct Parts {
    pub clock: Arc<ManualClock>,
    pub log: Log,
    pub sim: Sim,
    pub midi: SimMidi,
    pub probe: CompileProbe,
    pub pcm: Arc<Pcm>,
    pub compile: purloom_app::CompileFn,
}

pub fn parts(rate: u32, audible: bool) -> Parts {
    let clock = Arc::new(ManualClock::new(0));
    let log = Log::default();
    let sim = Sim::new(Arc::clone(&clock), Log::clone(&log), rate);
    let midi = SimMidi::new(Log::clone(&log));
    let pcm = pcm();
    let (compile, probe) = fake_compile(Arc::clone(&pcm), audible);
    Parts {
        clock,
        log,
        sim,
        midi,
        probe,
        pcm,
        compile,
    }
}

pub struct Rig {
    pub clock: Arc<ManualClock>,
    pub log: Log,
    pub sim: Sim,
    pub midi: SimMidi,
    pub probe: CompileProbe,
    pub pcm: Arc<Pcm>,
    pub session: Session,
}

impl Parts {
    pub fn start(self, selector: DeviceSelector) -> Rig {
        self.start_with(selector, TempoMap::default(), false)
    }

    pub fn start_with(self, selector: DeviceSelector, tempo: TempoMap, muted: bool) -> Rig {
        let clock = self.clock.clone();
        self.start_on(clock, selector, tempo, muted)
    }

    pub fn start_on(
        self,
        clock: Arc<dyn Clock>,
        selector: DeviceSelector,
        tempo: TempoMap,
        muted: bool,
    ) -> Rig {
        let session = Session::start(SessionInputs {
            backend: self.sim.backend(),
            clock,
            selector,
            preference: Preference::default(),
            midi: Some(self.midi.backend()),
            compile: self.compile,
            position: tick_position(tempo),
            muted,
        });
        Rig {
            clock: self.clock,
            log: self.log,
            sim: self.sim,
            midi: self.midi,
            probe: self.probe,
            pcm: self.pcm,
            session,
        }
    }
}

impl Rig {
    pub fn until(&mut self, what: &str, done: impl Fn(&SessionStatus) -> bool) -> SessionStatus {
        let deadline = Instant::now() + WAIT_LIMIT;
        while Instant::now() < deadline {
            self.session.tick();
            let status = self.session.status();
            if done(&status) {
                return status;
            }
            thread::yield_now();
        }
        panic!("gave up waiting until {what}: {:?}", self.session.status());
    }

    pub fn running(&mut self) -> SessionStatus {
        self.until("the session runs", |status| {
            status.state == SessionState::Running && !status.compiling
        })
    }

    pub fn idle(&mut self) -> SessionStatus {
        self.until("no compile is in flight", |status| !status.compiling)
    }

    pub fn advance(&self, ns: u64) {
        self.clock.advance(ns);
    }
}

/// Panics in its fourth call: three callbacks run, the fourth one goes off.
pub struct Bomb {
    calls: usize,
}

impl StereoEffect for Bomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        self.calls += 1;
        if self.calls == 4 {
            panic!("the bomb in the plan went off");
        }
    }
}

/// Panics in every call.
pub struct AlwaysBomb;

impl StereoEffect for AlwaysBomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        panic!("a node of the plan failed");
    }
}

fn clip_of(pcm: &Arc<Pcm>) -> PlanClip {
    PlanClip {
        pcm: Arc::clone(pcm),
        start: 0,
        pcm_start: 0,
        frames: pcm.frames,
        fade_in: 0,
        fade_out: 0,
        gain: 1.0,
        fade_in_curve: 0.0,
        fade_out_curve: 0.0,
        reverse: false,
        loop_frames: None,
        pitch_semitones: 0.0,
    }
}

/// One bus with a device that panics in its fourth call.
pub fn bomb_plan(rate: u32, pcm: &Arc<Pcm>) -> RenderPlan {
    let effects: Vec<Box<dyn StereoEffect>> = vec![Box::new(Bomb { calls: 0 })];
    let bus = PlanBus::new(1, vec![clip_of(pcm)], effects, [0.5, 0.5]).expect("a valid bus");
    RenderPlan::empty()
        .with_buses(rate, vec![bus])
        .expect("a valid plan")
}

/// Two buses that both panic in every call: with two DAG workers the scheduler catches these on whichever thread runs them.
pub fn two_bomb_plan(rate: u32, pcm: &Arc<Pcm>) -> RenderPlan {
    let bus = |id: u64| {
        let effects: Vec<Box<dyn StereoEffect>> = vec![Box::new(AlwaysBomb)];
        PlanBus::new(id, vec![clip_of(pcm)], effects, [0.5, 0.5]).expect("a valid bus")
    };
    RenderPlan::empty()
        .with_buses(rate, vec![bus(1), bus(2)])
        .expect("a valid plan")
}

/// Like `fake_compile`, but the first `bombs` plans carry a bomb (the plan after that is the audible one).
pub fn fake_compile_bomb(pcm: Arc<Pcm>, bombs: usize) -> (CompileFn, CompileProbe) {
    let (mut inner, probe) = fake_compile(Arc::clone(&pcm), true);
    let remaining = Arc::new(AtomicUsize::new(bombs));
    let compile: CompileFn = Box::new(move |rate| {
        let plan = inner(rate)?;
        let armed = remaining
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if armed {
            Ok(bomb_plan(rate, &pcm).into())
        } else {
            Ok(plan)
        }
    });
    (compile, probe)
}

/// Like `fake_compile`, but every plan has two buses that panic in every call.
pub fn fake_compile_two_bombs(pcm: Arc<Pcm>) -> (CompileFn, CompileProbe) {
    let (mut inner, probe) = fake_compile(Arc::clone(&pcm), true);
    let compile: CompileFn = Box::new(move |rate| {
        inner(rate)?;
        Ok(two_bomb_plan(rate, &pcm).into())
    });
    (compile, probe)
}
