use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use purloom_core::{ChangeSet, LoopRange, Project, Tick, TrackId};
use purloom_engine::{Clock, EngineError, Preference};

use super::route::{route, settle, Routed};
use super::source::{live_compile, live_position, lock, publish, Published, Reported};
use super::tables::{table_builder, EVENT_LIMIT};
use super::time_map::TimeMap;
use super::transport::{clamp_tick, Step, Wanted};
use super::{banner, PlaybackPort, PlaybackState, PlaybackStatus};
use crate::audio::{
    Backend, CompileFn, DeviceSelector, MidiRouting, Session, SessionCounters, SessionInputs,
    SessionStatus, TableConfig,
};
use crate::midi_inputs::MidiBackend;

const DEFAULT_THROTTLE_NS: u64 = 50_000_000;
const RESTART_INTERVAL_NS: u64 = 1_000_000_000;

pub type BackendFactory = Box<dyn FnMut() -> Result<Box<dyn Backend>, String>>;
pub type SourceFactory = Box<dyn FnMut(Published, Reported) -> CompileFn>;
pub type MidiFactory = Box<dyn FnMut() -> Option<Box<dyn MidiBackend>>>;

pub struct LiveConfig {
    pub backend: BackendFactory,
    pub clock: Arc<dyn Clock>,
    pub selector: DeviceSelector,
    pub preference: Preference,
    pub midi: MidiFactory,
    pub media_root: PathBuf,
    pub source: Option<SourceFactory>,
    pub throttle_ns: u64,
    pub event_limit: usize,
}

impl LiveConfig {
    pub fn new(backend: BackendFactory, clock: Arc<dyn Clock>, media_root: PathBuf) -> Self {
        Self {
            backend,
            clock,
            selector: DeviceSelector::Default,
            preference: Preference::default(),
            midi: Box::new(|| None),
            media_root,
            source: None,
            throttle_ns: DEFAULT_THROTTLE_NS,
            event_limit: EVENT_LIMIT,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveStats {
    pub requests: u64,
    pub bank_writes: u64,
    pub bus_targets: u64,
    pub escalated: u64,
    pub table_edits: u64,
    pub table_fallbacks: u64,
    pub restarts: u64,
    pub map_rebuilds: u64,
    pub plan_version: u64,
    pub counters: SessionCounters,
}

pub struct LivePlayback {
    backend: BackendFactory,
    clock: Arc<dyn Clock>,
    selector: DeviceSelector,
    preference: Preference,
    midi: MidiFactory,
    media_root: PathBuf,
    source: Option<SourceFactory>,
    throttle_ns: u64,
    event_limit: usize,
    published: Published,
    reported: Reported,
    session: Option<Session>,
    midi_arm: Option<TrackId>,
    time: TimeMap,
    wanted: Wanted,
    position: Tick,
    state: PlaybackState,
    last_request: Option<u64>,
    edit_pending: bool,
    last_start: Option<u64>,
    restart_wanted: bool,
    seen_notices: u64,
    newest_notice: Option<String>,
    announced: Vec<String>,
    fresh: Vec<String>,
    max_callback_ns: u64,
    stats: LiveStats,
}

impl LivePlayback {
    pub fn start(config: LiveConfig, project: &Project) -> Self {
        let LiveConfig {
            backend,
            clock,
            selector,
            preference,
            midi,
            media_root,
            source,
            throttle_ns,
            event_limit,
        } = config;
        let mut live = Self {
            backend,
            clock,
            selector,
            preference,
            midi,
            media_root,
            source,
            throttle_ns,
            event_limit,
            published: Arc::new(Mutex::new(Arc::new(project.snapshot()))),
            reported: Reported::default(),
            session: None,
            midi_arm: None,
            time: TimeMap::new(project.tempo_map().clone()),
            wanted: Wanted::default(),
            position: Tick(0),
            state: PlaybackState::Starting,
            last_request: None,
            edit_pending: false,
            last_start: None,
            restart_wanted: false,
            seen_notices: 0,
            newest_notice: None,
            announced: Vec::new(),
            fresh: Vec::new(),
            max_callback_ns: 0,
            stats: LiveStats::default(),
        };
        live.begin();
        live
    }

    pub fn stats(&self) -> LiveStats {
        LiveStats {
            map_rebuilds: self.time.rebuilds(),
            ..self.stats
        }
    }

    fn begin(&mut self) {
        drop(self.session.take());
        self.last_start = Some(self.clock.now_ns());
        self.seen_notices = 0;
        self.newest_notice = None;
        match (self.backend)() {
            Ok(backend) => {
                let (published, reported) =
                    (Arc::clone(&self.published), Arc::clone(&self.reported));
                let compile = match self.source.as_mut() {
                    Some(source) => source(published, reported),
                    None => live_compile(published, reported, self.media_root.clone()),
                };
                let tables = TableConfig {
                    build: table_builder(
                        Arc::clone(&self.published),
                        Arc::clone(&self.reported),
                        self.event_limit,
                    ),
                    throttle_ns: self.throttle_ns,
                };
                let inputs = SessionInputs {
                    backend,
                    clock: Arc::clone(&self.clock),
                    selector: self.selector.clone(),
                    preference: self.preference,
                    midi: (self.midi)(),
                    compile,
                    position: live_position(Arc::clone(&self.published)),
                    muted: false,
                };
                let mut session = Session::start_workbench(inputs, tables);
                session.arm_midi(self.midi_arm.map(|track| track.0));
                self.session = Some(session);
            }
            Err(message) => {
                self.fresh.push(message.clone());
                self.newest_notice = Some(message);
            }
        }
        self.wanted.restore(self.position);
        self.refresh();
    }

    fn refresh(&mut self) -> Option<SessionStatus> {
        let Some(session) = self.session.as_ref() else {
            self.state = PlaybackState::Unavailable;
            self.time.set_rate(None);
            return None;
        };
        let status = session.status();
        self.state = status.state.into();
        self.max_callback_ns = self.max_callback_ns.max(status.snapshot.max_callback_ns);
        self.stats.plan_version = status.plan_version;
        self.stats.counters = status.counters;
        self.take_notices(&status);
        self.take_diagnostics();
        if self.time.set_rate(status.rate) {
            self.wanted.resend_loop();
        }
        let held = self.wanted.seeking() || status.snapshot.seek_unapplied;
        if status.snapshot.callbacks > 0 && !held {
            self.position = self
                .time
                .tick_at(status.snapshot.position)
                .unwrap_or(self.position);
        }
        Some(status)
    }

    fn take_notices(&mut self, status: &SessionStatus) {
        let count = usize::try_from(status.notices_total - self.seen_notices)
            .unwrap_or(usize::MAX)
            .min(status.notices.len());
        let fresh = &status.notices[status.notices.len() - count..];
        self.fresh.extend(fresh.iter().cloned());
        if let Some(newest) = fresh.last() {
            self.newest_notice = Some(newest.clone());
        }
        self.seen_notices = status.notices_total;
    }

    fn take_diagnostics(&mut self) {
        let current = lock(&self.reported);
        if *current != self.announced {
            let new = current.iter().filter(|line| !self.announced.contains(line));
            self.fresh.extend(new.cloned());
            self.announced.clone_from(&current);
        }
    }

    fn flush(&mut self) {
        while let Some(step) = self.wanted.next(&self.time) {
            let Some(session) = self.session.as_mut() else {
                return;
            };
            let sent = match &step {
                Step::Seek(frame) => session.seek(*frame),
                Step::Loop(range) => session.set_loop(range.clone()),
                Step::Play => session.play(),
                Step::Stop => session.stop(),
            };
            match sent {
                Err(EngineError::QueueFull) => return,
                Err(error) => self
                    .fresh
                    .push(format!("transport request refused: {error}")),
                Ok(()) => {}
            }
            if step == Step::Loop(None) && self.wanted.looping.is_some() {
                self.fresh
                    .push("the loop range is empty at this sample rate; looping is off".to_owned());
            }
            self.wanted.done(&step);
        }
    }

    fn request_due(&self, now: u64) -> bool {
        self.last_request
            .is_none_or(|at| now.saturating_sub(at) >= self.throttle_ns)
    }

    fn send_pending_request(&mut self) {
        let now = self.clock.now_ns();
        if self.edit_pending && self.request_due(now) {
            self.edit_pending = false;
            self.last_request = Some(now);
            self.stats.requests += 1;
            if let Some(session) = self.session.as_mut() {
                session.edited();
            }
        }
    }

    fn start_wanted_session(&mut self) {
        let now = self.clock.now_ns();
        let due = self
            .last_start
            .is_none_or(|at| now.saturating_sub(at) >= RESTART_INTERVAL_NS);
        if self.restart_wanted && due {
            self.restart_wanted = false;
            self.stats.restarts += 1;
            self.begin();
        }
    }
}

impl PlaybackPort for LivePlayback {
    fn play_from(&mut self, tick: Tick) {
        self.wanted.play_from(tick);
        self.position = clamp_tick(tick);
        self.flush();
    }

    fn stop(&mut self) -> Tick {
        self.refresh();
        let at = self.position;
        self.wanted.stop();
        self.flush();
        at
    }

    fn seek(&mut self, tick: Tick) {
        self.wanted.seek(tick);
        self.position = clamp_tick(tick);
        self.flush();
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.wanted.set_loop(range);
        self.flush();
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        self.refresh();
        let previous = publish(&self.published, project);
        let before = self.time.frame_at(self.position);
        if self.time.set_tempo(project.tempo_map()) {
            self.wanted.resend_loop();
            if before.is_none() || self.time.frame_at(self.position) != before {
                self.wanted.seek(self.position);
            }
        }
        self.restart_wanted |= self.state == PlaybackState::Failed;
        self.start_wanted_session();
        let routed = match self.session.as_mut() {
            Some(session) => route((project, &previous), changes, session, self.edit_pending),
            None => Routed::unrouted(changes),
        };
        self.stats.bank_writes += routed.bank_writes;
        self.stats.bus_targets += routed.bus_targets;
        self.stats.escalated += routed.escalated;
        self.stats.table_edits += routed.table_edits;
        self.stats.table_fallbacks += routed.table_fallbacks;
        self.edit_pending |= routed.compile;
        self.send_pending_request();
        self.flush();
    }

    fn poll(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.tick();
            self.edit_pending |= settle(&lock(&self.published), session);
        }
        self.refresh();
        self.start_wanted_session();
        self.flush();
        self.send_pending_request();
    }

    fn status(&mut self) -> PlaybackStatus {
        let session = self.refresh();
        let snapshot = session
            .as_ref()
            .map(|status| status.snapshot)
            .unwrap_or_default();
        PlaybackStatus {
            state: self.state,
            rate: session.as_ref().and_then(|status| status.rate),
            playing: snapshot.playing,
            position: self.position,
            compiling: self.edit_pending || session.is_some_and(|status| status.compiling),
            deadline_misses: snapshot.deadline_misses,
            late_callbacks: snapshot.late_callbacks,
            max_callback_ns: std::mem::take(&mut self.max_callback_ns),
            notices: std::mem::take(&mut self.fresh),
            banner: banner(self.state, self.newest_notice.as_deref()),
        }
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        self.session
            .as_ref()
            .map_or([0.0; 2], |session| session.take_peaks())
    }

    fn restart(&mut self) {
        self.restart_wanted = true;
        self.start_wanted_session();
    }

    fn arm_midi(&mut self, track: Option<TrackId>) {
        self.midi_arm = track;
        if let Some(session) = self.session.as_mut() {
            session.arm_midi(track.map(|track| track.0));
        }
    }

    fn midi_routing(&self) -> MidiRouting {
        let routing = match self.session.as_ref() {
            Some(session) => session.midi_routing(),
            None if self.midi_arm.is_some() => MidiRouting::Unavailable,
            None => MidiRouting::Unarmed,
        };
        if routing == MidiRouting::NoInstrument && self.edit_pending {
            MidiRouting::Pending
        } else {
            routing
        }
    }
}
