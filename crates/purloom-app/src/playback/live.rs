use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use purloom_audio_io::Pcm;
use purloom_core::{ChangeSet, LauncherSlot, LoopRange, Project, Tick, TrackId};
use purloom_engine::{
    ClickMix, Clock, EngineError, HostedPluginMonitor, HostedPluginSlot, Preference, PreviewStream,
    MAX_DAG_WORKERS, MAX_PLAN_FRAMES,
};

use super::route::{apply_pending_live, route, route_params, settle, PendingLive, Routed};
use super::source::{
    live_compile_with_insert_layout, live_position, publish, take_refusal, AuditionGuard,
    InsertLayout, Preview, Published,
};
use super::tables::{table_builder, EVENT_LIMIT};
use super::time_map::TimeMap;
use super::transport::{clamp_tick, Step, Wanted};
use super::{
    banner, LaunchTiming, LauncherAction, LauncherSource, LauncherState, PlaybackPort,
    PlaybackState, PlaybackStatus, PreviewPhase,
};
use crate::audio::{
    lock, Backend, CompileFn, DeviceSelector, MidiRouting, PreviewOutput, Reported, Session,
    SessionCounters, SessionInputs, SessionState, SessionStatus, TableConfig,
};
use crate::midi_inputs::MidiBackend;

const DEFAULT_THROTTLE_NS: u64 = 50_000_000;
const RESTART_INTERVAL_NS: u64 = 1_000_000_000;
const LAUNCH_QUEUE_LIMIT: usize = 64;
const NO_OUTPUT: &str = "No audio output is available. Check your audio device.";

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
    pub dag_workers: usize,
    pub muted: bool,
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
            dag_workers: 1,
            muted: false,
        }
    }

    pub fn with_dag_workers(mut self, workers: usize) -> Self {
        self.dag_workers = workers.clamp(1, MAX_DAG_WORKERS);
        self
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

#[derive(Clone, Copy)]
enum LaunchWhen {
    Timed(LaunchTiming),
    Start(Tick),
}

struct BusInserts {
    monitors: Vec<Arc<HostedPluginMonitor>>,
    accepts_notes: bool,
}

pub struct LivePlayback {
    backend: BackendFactory,
    clock: Arc<dyn Clock>,
    selector: DeviceSelector,
    preference: Preference,
    midi: MidiFactory,
    media_root: Arc<Mutex<PathBuf>>,
    source: Option<SourceFactory>,
    throttle_ns: u64,
    event_limit: usize,
    published: Published,
    auditions: AuditionGuard,
    unsupported_audition: Option<(u64, String)>,
    published_dirty: bool,
    pending_live: Arc<Mutex<PendingLive>>,
    publish_count: u64,
    gr_slots: super::gr_slots::GrSlots,
    reported: Reported,
    session: Option<Session>,
    midi_arm: Option<TrackId>,
    time: TimeMap,
    wanted: Wanted,
    launch_requests: VecDeque<(LauncherAction, LaunchWhen)>,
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
    peak_callback_pct: f32,
    stats: LiveStats,
    dag_workers: usize,
    muted: bool,
    metronome_enabled: bool,
    click_mix: ClickMix,
    insert_layout: Arc<Mutex<InsertLayout>>,
    bus_inserts: BTreeMap<u64, BusInserts>,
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
            dag_workers,
            muted,
        } = config;
        let mut live = Self {
            backend,
            clock,
            selector,
            preference,
            midi,
            media_root: Arc::new(Mutex::new(media_root)),
            source,
            throttle_ns,
            event_limit,
            published: Arc::new(Mutex::new(Arc::new(project.snapshot()))),
            auditions: Arc::default(),
            unsupported_audition: None,
            published_dirty: false,
            pending_live: Arc::default(),
            publish_count: 0,
            gr_slots: Default::default(),
            reported: Reported::default(),
            session: None,
            midi_arm: None,
            time: TimeMap::new(project.tempo_map().clone()),
            wanted: Wanted::default(),
            launch_requests: VecDeque::new(),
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
            peak_callback_pct: 0.0,
            stats: LiveStats::default(),
            dag_workers: dag_workers.clamp(1, MAX_DAG_WORKERS),
            muted,
            metronome_enabled: project.studio_flags().metronome_enabled,
            click_mix: ClickMix::default(),
            insert_layout: Arc::default(),
            bus_inserts: BTreeMap::new(),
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

    pub fn publish_count(&self) -> u64 {
        self.publish_count
    }

    pub fn published_dirty(&self) -> bool {
        self.published_dirty
    }

    fn publish_snapshot(
        &mut self,
        project: &Project,
        changes: &ChangeSet,
        preview: Option<Preview<'_>>,
    ) -> Arc<Project> {
        self.publish_count += 1;
        self.published_dirty = false;
        let pending = std::mem::take(&mut *lock(&self.pending_live));
        let previous = publish(&self.published, &self.auditions, project, preview);
        self.gr_slots
            .publish(&previous, project, changes, self.publish_count, &pending);
        previous
    }

    fn begin(&mut self) {
        drop(self.session.take());
        self.peak_callback_pct = 0.0;
        self.bus_inserts.clear();
        self.sync_insert_layout();
        self.last_start = Some(self.clock.now_ns());
        self.seen_notices = 0;
        self.newest_notice = None;
        match (self.backend)() {
            Ok(backend) => {
                let (published, reported) =
                    (Arc::clone(&self.published), Arc::clone(&self.reported));
                let mut compile = match self.source.as_mut() {
                    Some(source) => source(published, reported),
                    None => {
                        let media_root = Arc::clone(&self.media_root);
                        let layout = Arc::clone(&self.insert_layout);
                        let auditions = Arc::clone(&self.auditions);
                        let build = move |folder| {
                            live_compile_with_insert_layout(
                                Arc::clone(&published),
                                Arc::clone(&reported),
                                folder,
                                Arc::clone(&layout),
                                Arc::clone(&auditions),
                            )
                        };
                        let mut root = lock(&media_root).clone();
                        let mut compile = build(root.clone());
                        Box::new(move |rate| {
                            let latest = lock(&media_root).clone();
                            if latest != root {
                                root = latest;
                                compile = build(root.clone());
                            }
                            compile(rate)
                        })
                    }
                };
                let pending = Arc::clone(&self.pending_live);
                let compile: CompileFn = Box::new(move |rate| {
                    let mut built = compile(rate)?;
                    let existing_sync = built.sync.take();
                    let pending = Arc::clone(&pending);
                    built.sync = Some(Box::new(move |plan| {
                        let mut fixes = existing_sync.map_or_else(Vec::new, |sync| sync(plan));
                        apply_pending_live(plan, &lock(&pending), &mut fixes);
                        fixes
                    }));
                    Ok(built)
                });
                let tables = TableConfig {
                    build: table_builder(Arc::clone(&self.published), self.event_limit),
                    reported: Arc::clone(&self.reported),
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
                    muted: self.muted,
                };
                let mut session =
                    Session::start_workbench(inputs, tables).with_dag_workers(self.dag_workers);
                session.set_click_mix(self.click_mix);
                session.set_metronome_enabled(self.metronome_enabled);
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
        let (status, load) = session.status_with_callback_load();
        self.state = status.state.into();
        self.max_callback_ns = self.max_callback_ns.max(status.snapshot.max_callback_ns);
        self.stats.plan_version = status.plan_version;
        if self.stats.counters.rebuilds != status.counters.rebuilds {
            self.peak_callback_pct = 0.0;
            self.bus_inserts.clear();
            self.edit_pending |= self.sync_insert_layout();
        }
        self.peak_callback_pct = self.peak_callback_pct.max(load);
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

    fn flush_launcher(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if self.edit_pending || self.wanted.next(&self.time).is_some() || session.launcher_pending()
        {
            return;
        }
        while let Some(&(action, when)) = self.launch_requests.front() {
            let sent = match when {
                LaunchWhen::Timed(timing) => session.launcher(action, timing),
                LaunchWhen::Start(tick) => {
                    let Some(frame) = self.time.frame_at(tick) else {
                        return;
                    };
                    session.launch_from(action, frame.clamp(0, MAX_PLAN_FRAMES))
                }
            };
            match sent {
                Err(EngineError::QueueFull) => return,
                Err(error) => self
                    .fresh
                    .push(format!("launcher request refused: {error}")),
                Ok(()) => {}
            }
            self.launch_requests.pop_front();
            if let (LaunchWhen::Start(tick), Ok(())) = (when, sent) {
                self.wanted.started();
                self.position = tick;
                return;
            }
        }
    }

    fn queue_launcher(&mut self, action: LauncherAction, when: LaunchWhen) -> Result<(), String> {
        self.refresh();
        if !matches!(
            self.state,
            PlaybackState::Running | PlaybackState::Starting | PlaybackState::Rebuilding
        ) {
            return Err("launcher audio is unavailable".to_owned());
        }
        if self.launch_requests.len() >= LAUNCH_QUEUE_LIMIT {
            return Err("the pending launcher request queue is full".to_owned());
        }
        self.launch_requests.push_back((action, when));
        self.flush_launcher();
        Ok(())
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

    fn sync_insert_layout(&self) -> bool {
        let mut next = InsertLayout::default();
        for (&bus, inserts) in &self.bus_inserts {
            let total = inserts
                .monitors
                .iter()
                .fold(0_u32, |acc, m| acc.saturating_add(m.latency_frames()));
            if total > 0 {
                next.latencies.insert(bus, total);
            }
            if inserts.accepts_notes {
                next.note_inputs.insert(bus);
            }
        }
        let mut current = lock(&self.insert_layout);
        if *current != next {
            *current = next;
            true
        } else {
            false
        }
    }
}

impl LivePlayback {
    fn update_project(
        &mut self,
        project: &Project,
        changes: &ChangeSet,
        preview: Option<Preview<'_>>,
    ) {
        let metronome_enabled = project.studio_flags().metronome_enabled;
        if metronome_enabled != self.metronome_enabled {
            self.metronome_enabled = metronome_enabled;
            if let Some(session) = self.session.as_mut() {
                session.set_metronome_enabled(metronome_enabled);
            }
        }
        if changes.presentation
            && !changes.global
            && !changes.transport
            && changes.params.is_empty()
            && changes.lanes.is_empty()
            && changes.notes.is_empty()
            && changes.tracks.is_empty()
        {
            return;
        }
        let status = self.refresh();
        let compiling = status.as_ref().is_some_and(|status| status.compiling);
        let audition_changed =
            lock(&self.auditions).as_ref().map(|a| a.token) != preview.map(|(_, token)| token);
        let refresh_preview = audition_changed || (preview.is_some() && compiling);
        if audition_changed {
            self.last_request = None;
        }
        let pure_param_drag = !audition_changed
            && !changes.global
            && !changes.transport
            && changes.tracks.is_empty()
            && changes.notes.is_empty()
            && changes.lanes.is_empty()
            && !changes.params.is_empty()
            && !self.edit_pending
            && !compiling
            && !self.restart_wanted
            && self.state == PlaybackState::Running;
        let routed = if pure_param_drag {
            if let Some(session) = self.session.as_mut() {
                let mut pending = lock(&self.pending_live);
                let routed = route_params(project, changes, session, Some(&mut *pending));
                drop(pending);
                if routed.escalated > 0 {
                    session.discard_tables();
                    let _ = self.publish_snapshot(project, changes, preview);
                } else {
                    self.published_dirty = true;
                }
                routed
            } else {
                let _ = self.publish_snapshot(project, changes, preview);
                Routed::unrouted(changes)
            }
        } else {
            let previous = self.publish_snapshot(project, changes, preview);
            let before = self.time.frame_at(self.position);
            if self.time.set_tempo(project.tempo_map()) {
                self.wanted.resend_loop();
                if before.is_none() || self.time.frame_at(self.position) != before {
                    self.wanted.seek(self.position);
                }
            }
            self.restart_wanted |= self.state == PlaybackState::Failed;
            self.start_wanted_session();
            match self.session.as_mut() {
                Some(session) => route((project, &previous), changes, session, self.edit_pending),
                None => Routed::unrouted(changes),
            }
        };
        self.stats.bank_writes += routed.bank_writes;
        self.stats.bus_targets += routed.bus_targets;
        self.stats.escalated += routed.escalated;
        self.stats.table_edits += routed.table_edits;
        self.stats.table_fallbacks += routed.table_fallbacks;
        self.edit_pending |= routed.compile || refresh_preview;
        self.send_pending_request();
        self.flush();
    }
}

impl PlaybackPort for LivePlayback {
    fn play_from(&mut self, tick: Tick) {
        self.wanted.play_from(tick);
        self.position = clamp_tick(tick);
        self.flush();
    }

    fn can_count_in(&self) -> bool {
        !self.edit_pending
            && !self.restart_wanted
            && self.state == PlaybackState::Running
            && self.launch_requests.is_empty()
            && self.wanted.looping.is_none()
            && self.wanted.next(&self.time).is_none()
            && self.time.rate().is_some()
            && self.session.as_ref().is_some_and(Session::can_count_in)
    }

    fn play_after_count_in(
        &mut self,
        marker: Tick,
        spec: purloom_engine::CountInSpec,
    ) -> Result<(), String> {
        self.refresh();
        if !self.can_count_in() {
            return Err("count-in requires an idle, audible output".to_owned());
        }
        let frame = self
            .time
            .frame_at(marker)
            .filter(|frame| (0..=MAX_PLAN_FRAMES).contains(frame))
            .ok_or_else(|| "count-in marker is outside the playback range".to_owned())?;
        self.session
            .as_mut()
            .ok_or_else(|| NO_OUTPUT.to_owned())?
            .play_after_count_in(frame, spec)
            .map_err(|error| error.to_string())?;
        self.position = marker;
        Ok(())
    }

    fn stop(&mut self) -> Tick {
        self.refresh();
        let at = self.position;
        self.wanted.stop();
        self.launch_requests.clear();
        self.flush();
        at
    }

    fn seek(&mut self, tick: Tick) {
        if self
            .launch_requests
            .iter()
            .any(|(_, when)| matches!(when, LaunchWhen::Start(_)))
        {
            self.wanted.play_from(tick);
        } else {
            self.wanted.seek(tick);
        }
        self.launch_requests.clear();
        self.position = clamp_tick(tick);
        self.flush();
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.wanted.set_loop(range);
        self.flush();
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        self.unsupported_audition = None;
        self.update_project(project, changes, None);
    }

    fn preview_project_changed(
        &mut self,
        preview: &Project,
        committed: &Project,
        changes: &ChangeSet,
        token: u64,
    ) {
        if self.source.is_some() {
            self.update_project(committed, changes, None);
            self.unsupported_audition =
                Some((token, "当前音频输出不支持安全的 take 试听。".to_owned()));
            return;
        }
        self.update_project(preview, changes, Some((committed, token)));
    }

    fn try_take_rejection(&mut self, status: &PlaybackStatus) -> Option<(u64, String)> {
        self.unsupported_audition.take().or_else(|| {
            let (token, reason, retry) = take_refusal(
                &self.published,
                &self.auditions,
                status.rate,
                status.compiling,
            )?;
            if retry {
                if let Some(session) = self.session.as_mut() {
                    session.retry_after_plan_retirement();
                }
            }
            Some((token, reason))
        })
    }

    fn poll(&mut self) {
        if self.sync_insert_layout() {
            self.edit_pending = true;
        }
        if let Some(session) = self.session.as_mut() {
            session.tick();
            self.edit_pending |= settle(&self.published, session);
        }
        self.refresh();
        if matches!(
            self.state,
            PlaybackState::Failed | PlaybackState::Faulted | PlaybackState::Silent
        ) && !self.launch_requests.is_empty()
        {
            self.launch_requests.clear();
            self.fresh
                .push("launcher requests were cleared because audio stopped".to_owned());
        }
        self.start_wanted_session();
        self.flush();
        self.send_pending_request();
        self.flush_launcher();
    }

    fn status(&mut self) -> PlaybackStatus {
        let session = self.refresh();
        let snapshot = session
            .as_ref()
            .map(|status| status.snapshot)
            .unwrap_or_default();
        let rate = session.as_ref().and_then(|status| status.rate);
        let buffer_frames = session.as_ref().and_then(|status| status.buffer_frames);
        let pdc_latency_frames = session
            .as_ref()
            .map_or(0, |status| status.pdc_latency_frames);
        let max_callback_ns = std::mem::take(&mut self.max_callback_ns);
        let peak = std::mem::take(&mut self.peak_callback_pct);
        let cpu_pct = if rate.is_some_and(|r| r > 0) {
            peak
        } else {
            0.
        };
        let latency_ms = match rate {
            Some(r) if r > 0 => {
                let total_frames = buffer_frames
                    .unwrap_or(0)
                    .saturating_add(pdc_latency_frames);
                (f64::from(total_frames) / f64::from(r) * 1000.0) as f32
            }
            _ => 0.0,
        };
        PlaybackStatus {
            state: self.state,
            rate,
            buffer_frames,
            muted: session.as_ref().map_or(self.muted, |status| status.muted),
            cpu_pct,
            latency_ms,
            playing: snapshot.playing,
            position: self.position,
            compiling: self.edit_pending
                || !self.launch_requests.is_empty()
                || session.is_some_and(|status| status.compiling),
            deadline_misses: snapshot.deadline_misses,
            late_callbacks: snapshot.late_callbacks,
            max_callback_ns,
            notices: std::mem::take(&mut self.fresh),
            banner: banner(self.state, self.newest_notice.as_deref()),
        }
    }

    fn recording_clock(&self) -> Option<super::PlaybackClock> {
        if self.restart_wanted {
            return None;
        }
        self.session.as_ref()?.recording_clock()
    }

    fn recording_telemetry(&self) -> Option<Arc<purloom_engine::Telemetry>> {
        self.session.as_ref()?.recording_telemetry()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        self.session
            .as_ref()
            .map_or([0.0; 2], |session| session.take_peaks())
    }

    fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
        let Some(session) = &self.session else {
            return Vec::new();
        };
        session
            .bus_peaks()
            .into_iter()
            .map(|(bus, peaks)| (TrackId(bus), peaks))
            .collect()
    }

    fn dsp_probe_graph(&self) -> super::DspProbeGraph {
        use super::DspProbeGraph;
        if self.edit_pending || self.restart_pending() {
            return DspProbeGraph::Pending;
        }
        match self
            .session
            .as_ref()
            .and_then(Session::applied_dsp_probe_graph)
        {
            Some((stream, plan)) => DspProbeGraph::Applied {
                session: self.stats.restarts,
                stream,
                plan,
            },
            None => DspProbeGraph::Pending,
        }
    }

    fn dsp_probe_slot_revision(&self, track: u64, slot: u16) -> u64 {
        self.gr_slots.revision(track, slot)
    }

    fn take_dsp_probe_consumer(&mut self) -> Option<purloom_engine::DspProbeConsumer> {
        self.session
            .as_mut()
            .and_then(Session::take_dsp_probe_consumer)
    }

    fn launcher(&mut self, action: LauncherAction, timing: LaunchTiming) -> Result<(), String> {
        self.queue_launcher(action, LaunchWhen::Timed(timing))
    }

    fn launch_from(&mut self, action: LauncherAction, tick: Tick) -> Result<(), String> {
        self.queue_launcher(action, LaunchWhen::Start(clamp_tick(tick)))
    }

    fn launcher_state(&self, track: TrackId) -> LauncherState {
        let mut state = self
            .session
            .as_ref()
            .map_or_else(LauncherState::default, |session| {
                session.launcher_state(track.0)
            });
        let pending = self
            .launch_requests
            .iter()
            .rev()
            .find_map(|(action, _)| match *action {
                LauncherAction::Clip { slot, .. } if slot.track == track => {
                    Some(LauncherSource::Clip(slot.scene))
                }
                LauncherAction::Scene(scene) => {
                    let slot = LauncherSlot { track, scene };
                    Some(
                        if lock(&self.published).launcher_slots().contains_key(&slot) {
                            LauncherSource::Clip(scene)
                        } else {
                            LauncherSource::Stopped
                        },
                    )
                }
                LauncherAction::Stop(id) if id == track => Some(LauncherSource::Stopped),
                LauncherAction::ReturnToArranger(id) if id == track => {
                    Some(LauncherSource::Arranger)
                }
                _ => None,
            });
        state.queued = pending.or(state.queued);
        state
    }

    fn restart(&mut self) {
        self.restart_wanted = true;
        self.start_wanted_session();
    }

    fn restart_pending(&self) -> bool {
        self.restart_wanted
            || self
                .session
                .as_ref()
                .is_some_and(|session| session.state() == SessionState::Rebuilding)
    }

    fn arm_midi(&mut self, track: Option<TrackId>) {
        self.midi_arm = track;
        if let Some(session) = self.session.as_mut() {
            session.arm_midi(track.map(|track| track.0));
        }
    }

    fn set_dag_workers(&mut self, workers: usize) {
        if self.restart_pending() {
            return;
        }
        let clamped = workers.clamp(1, MAX_DAG_WORKERS);
        self.dag_workers = clamped;
        if let Some(session) = self.session.as_mut() {
            session.set_dag_workers(clamped);
        }
    }

    fn rebase_media_root(&mut self, folder: &std::path::Path) {
        *lock(&self.media_root) = folder.to_path_buf();
        self.edit_pending = true;
        self.send_pending_request();
    }

    fn set_bus_plugins(&mut self, bus: u64, slots: Vec<HostedPluginSlot>) -> Result<(), String> {
        let Some(session) = self.session.as_mut() else {
            return Err(NO_OUTPUT.to_owned());
        };
        let inserts = BusInserts {
            monitors: slots.iter().map(HostedPluginSlot::monitor).collect(),
            accepts_notes: slots
                .iter()
                .any(|slot| slot.descriptor().supports_note_input),
        };
        session
            .set_bus_plugins(bus, slots)
            .map_err(|err| match err {
                EngineError::BusInvalid => "轨道尚未就绪，请稍后重试".to_owned(),
                EngineError::QueueFull | EngineError::PlanBacklog => {
                    "音频输出繁忙，请稍后重试".to_owned()
                }
                other => other.to_string(),
            })?;
        if inserts.monitors.is_empty() {
            self.bus_inserts.remove(&bus);
        } else {
            self.bus_inserts.insert(bus, inserts);
        }
        if self.sync_insert_layout() {
            self.edit_pending = true;
            self.send_pending_request();
        }
        Ok(())
    }

    fn drain_midi_capture(&mut self) -> bool {
        !self.restart_pending()
            && self
                .session
                .as_mut()
                .is_some_and(|s| s.drain_midi_capture())
    }

    fn recent_midi(
        &mut self,
        track: TrackId,
    ) -> Result<Option<purloom_engine::RecentMidi>, purloom_engine::MidiCaptureError> {
        if self.restart_pending() {
            return Err(purloom_engine::MidiCaptureError::Unavailable);
        }
        self.session
            .as_mut()
            .ok_or(purloom_engine::MidiCaptureError::Unavailable)?
            .recent_midi(track.0)
    }

    fn consume_midi(&mut self, recent: &purloom_engine::RecentMidi) {
        if let Some(session) = self.session.as_mut() {
            session.consume_midi(recent);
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

    fn preview_output(&mut self) -> Result<PreviewOutput, String> {
        match self.session.as_ref() {
            Some(session) => session.preview_output(),
            None => Err(NO_OUTPUT.to_owned()),
        }
    }

    fn preview_start(
        &mut self,
        request: u64,
        output: PreviewOutput,
        pcm: Arc<Pcm>,
    ) -> Result<(), String> {
        match self.session.as_mut() {
            Some(session) => session.preview_start(request, output, pcm),
            None => Err(NO_OUTPUT.to_owned()),
        }
    }

    fn preview_start_stream(
        &mut self,
        request: u64,
        output: PreviewOutput,
        stream: PreviewStream,
    ) -> Result<(), String> {
        match self.session.as_mut() {
            Some(session) => session.preview_start_stream(request, output, stream),
            None => Err(NO_OUTPUT.to_owned()),
        }
    }

    fn preview_stop(&mut self, request: u64) {
        if let Some(session) = self.session.as_mut() {
            session.preview_stop(request);
        }
    }

    fn preview_phase(&mut self, request: u64) -> PreviewPhase {
        self.session
            .as_ref()
            .map_or(PreviewPhase::Gone, |session| session.preview_phase(request))
    }

    fn preview_ran_dry(&self, request: u64) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.preview_ran_dry(request))
    }

    fn set_click_mix(&mut self, mix: ClickMix) {
        if self.click_mix != mix {
            self.click_mix = mix;
            if let Some(session) = self.session.as_mut() {
                session.set_click_mix(mix);
            }
        }
    }

    fn set_preview_gain(&mut self, linear: f32) {
        if let Some(session) = self.session.as_ref() {
            session.set_preview_gain(linear);
        }
    }

    fn preview_played_frames(&self, request: u64, output: PreviewOutput) -> Option<u64> {
        self.session
            .as_ref()?
            .preview_played_frames(request, output)
    }
}
