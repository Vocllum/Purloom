use crate::e2e_r2_support::{read_wav_f32, walk_files, without_next_id, TempDir, MS, WATCHDOG};
use crate::sim;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::studio::{
    InputChannels, InputFactory, InputRoute, NoticeKind, PlaybackFactory, RecordedClip,
    RecordingActivity, RecordingError, Request, Services, Studio, StudioEvent,
};
use purloom_app::{
    BackendError, DeviceListing, DeviceReport, EventSink, InputBackend, LiveConfig, LivePlayback,
    PlaybackPort, PlaybackState, PlaybackStatus, QueuedV2Dialogs, RunningStream, V2Controller,
};
use purloom_audio_io::Pcm;
use purloom_core::{save_to_string, Command, Project, Tick, TrackId};
use purloom_devices::StereoEffect;
use purloom_engine::{
    BufferCaps, CapRange, CaptureInput, Choice, Clock, DeviceCaps, DeviceFormat, ManualClock,
    PlanBus, PlanClip, RenderPlan,
};

const INPUT_ID: &str = "sim:q6-ramp";
const BLOCK_NS: u64 = 10 * MS;
const BLOCK_PACE: Duration = Duration::from_micros(400);
const RAMP_SCALE: f32 = 16_777_216.0;
const SALVAGE_NOTICE: &str = "录音在故障处中断，已保留前半段录音";

fn ramp_frame(index: u64) -> [f32; 2] {
    let value = index as f32 / RAMP_SCALE;
    [value, -value]
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type InFlight = Arc<Mutex<Option<(std::sync::mpsc::Sender<()>, thread::JoinHandle<()>)>>>;

struct RampStream(InFlight);

impl Drop for RampStream {
    fn drop(&mut self) {
        if let Some((resume, worker)) = locked(&self.0).take() {
            resume.send(()).unwrap();
            worker.join().unwrap();
        }
    }
}

impl RunningStream for RampStream {
    fn released(&self) -> bool {
        false
    }
}

#[derive(Clone)]
struct RampRig {
    rate: u32,
    capture: Arc<Mutex<Option<CaptureInput>>>,
    in_flight: InFlight,
}

impl RampRig {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            capture: Arc::new(Mutex::new(None)),
            in_flight: Arc::default(),
        }
    }

    fn caps(&self) -> DeviceCaps {
        DeviceCaps {
            default_rate: Some(self.rate),
            ranges: vec![CapRange {
                channels: 2,
                rate_min: self.rate,
                rate_max: self.rate,
                format: Some(DeviceFormat::F32),
                buffer: BufferCaps::Range { min: 64, max: 4096 },
            }],
        }
    }

    fn factory(&self) -> InputFactory {
        let rig = self.clone();
        Box::new(move || Ok(Box::new(rig.clone())))
    }

    fn deliver(&self, time_ns: u64, first: u64, frames: u64) {
        let mut samples = Vec::with_capacity(frames as usize * 2);
        for index in first..first + frames {
            samples.extend(ramp_frame(index));
        }
        let mut guard = locked(&self.capture);
        let input = guard.as_mut().expect("the take opened the input");
        input.push(time_ns, &samples, |sample| sample);
    }
}

impl InputBackend for RampRig {
    fn devices(&mut self) -> DeviceListing {
        DeviceListing::Devices(vec![DeviceReport {
            id: INPUT_ID.to_owned(),
            description: "Q6 ramp input".to_owned(),
            is_default: true,
            default_config: None,
            caps: Ok(self.caps()),
        }])
    }

    fn probe_input(&mut self, device_id: &str) -> Result<DeviceCaps, BackendError> {
        if device_id != INPUT_ID {
            return Err(BackendError::DeviceMissing);
        }
        Ok(self.caps())
    }

    fn open_input(
        &mut self,
        device_id: &str,
        _choice: &Choice,
        input: CaptureInput,
        _events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        if device_id != INPUT_ID {
            return Err(BackendError::DeviceMissing);
        }
        *locked(&self.capture) = Some(input);
        Ok(Box::new(RampStream(Arc::clone(&self.in_flight))))
    }
}

/// An effect that panics on the next audio callback once `armed` is set to true.
struct TriggeredBomb {
    armed: Arc<AtomicBool>,
    fires_left: Arc<AtomicUsize>,
}

impl StereoEffect for TriggeredBomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        if self.armed.load(Ordering::Acquire) {
            let left = self.fires_left.load(Ordering::Acquire);
            if left > 0
                && self
                    .fires_left
                    .compare_exchange(left, left - 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                self.armed.store(false, Ordering::Release);
                panic!("q6 mid-recording audio callback bomb");
            }
        }
    }
}

#[derive(Clone)]
struct BombPortHandle {
    live: Rc<RefCell<LivePlayback>>,
    sim: sim::Sim,
    clock: Arc<ManualClock>,
    bomb_armed: Arc<AtomicBool>,
}

impl BombPortHandle {
    fn factory(
        rate: u32,
        fires: usize,
        holder: Rc<RefCell<Option<BombPortHandle>>>,
    ) -> PlaybackFactory {
        let bomb_armed = Arc::new(AtomicBool::new(false));
        let fires_left = Arc::new(AtomicUsize::new(fires));
        Box::new(move |folder: &Path, project: &Project| {
            let clock = Arc::new(ManualClock::new(0));
            let log = Arc::new(Mutex::new(Vec::new()));
            let sim_out = sim::Sim::new(Arc::clone(&clock), log, rate);
            let backend_sim = sim_out.clone();
            let clock_trait: Arc<dyn Clock> = Arc::clone(&clock) as Arc<dyn Clock>;
            let mut config = LiveConfig::new(
                Box::new(move || Ok(backend_sim.backend())),
                clock_trait,
                folder.to_path_buf(),
            );
            let armed = Arc::clone(&bomb_armed);
            let left = Arc::clone(&fires_left);
            config.source = Some(Box::new(move |published, reported| {
                let armed = Arc::clone(&armed);
                let left = Arc::clone(&left);
                purloom_app::compile_published(published, reported, move |_project, sample_rate| {
                    let frames = u64::from(sample_rate) * 10;
                    let pcm = Arc::new(Pcm {
                        channels: 1,
                        frames,
                        samples: vec![0.25_f32; frames as usize].into(),
                    });
                    let clip = PlanClip {
                        pcm,
                        start: 0,
                        pcm_start: 0,
                        frames,
                        fade_in: 0,
                        fade_out: 0,
                        gain: 1.0,
                        fade_in_curve: 0.0,
                        fade_out_curve: 0.0,
                        reverse: false,
                        loop_frames: None,
                        pitch_semitones: 0.0,
                    };
                    let effects: Vec<Box<dyn StereoEffect>> = vec![Box::new(TriggeredBomb {
                        armed: Arc::clone(&armed),
                        fires_left: Arc::clone(&left),
                    })];
                    let bus = PlanBus::new(1, vec![clip], effects, [0.5, 0.5]).unwrap();
                    let plan = RenderPlan::empty()
                        .with_buses(sample_rate, vec![bus])
                        .unwrap();
                    Ok((plan, Vec::new()))
                })
            }));
            let live = Rc::new(RefCell::new(LivePlayback::start(config, project)));
            let handle = BombPortHandle {
                live,
                sim: sim_out,
                clock,
                bomb_armed: Arc::clone(&bomb_armed),
            };
            *holder.borrow_mut() = Some(handle.clone());
            Box::new(BombPortAdapter(handle))
        })
    }

    fn advance(&self, ns: u64) {
        self.clock.advance(ns);
    }

    fn render(&self, frames: usize) -> Vec<f32> {
        self.sim.render(frames).unwrap_or_default()
    }

    fn trigger_panic(&self, frames: usize) {
        self.bomb_armed.store(true, Ordering::Release);
        let _ = self.sim.render(frames);
    }
}

struct BombPortAdapter(BombPortHandle);

impl PlaybackPort for BombPortAdapter {
    fn play_from(&mut self, tick: Tick) {
        self.0.live.borrow_mut().play_from(tick);
    }
    fn stop(&mut self) -> Tick {
        self.0.live.borrow_mut().stop()
    }
    fn seek(&mut self, tick: Tick) {
        self.0.live.borrow_mut().seek(tick);
    }
    fn set_loop(&mut self, range: Option<purloom_core::LoopRange>) {
        self.0.live.borrow_mut().set_loop(range);
    }
    fn project_changed(&mut self, project: &Project, changes: &purloom_core::ChangeSet) {
        self.0.live.borrow_mut().project_changed(project, changes);
    }
    fn poll(&mut self) {
        self.0.live.borrow_mut().poll();
    }
    fn status(&mut self) -> PlaybackStatus {
        self.0.live.borrow_mut().status()
    }
    fn take_peaks(&mut self) -> [f32; 2] {
        self.0.live.borrow_mut().take_peaks()
    }
    fn recording_clock(&self) -> Option<purloom_app::PlaybackClock> {
        self.0.live.borrow().recording_clock()
    }
    fn recording_telemetry(&self) -> Option<Arc<purloom_engine::Telemetry>> {
        self.0.live.borrow().recording_telemetry()
    }
    fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
        self.0.live.borrow().track_peaks()
    }
    fn set_bus_plugins(
        &mut self,
        bus: u64,
        slots: Vec<purloom_engine::HostedPluginSlot>,
    ) -> Result<(), String> {
        self.0.live.borrow_mut().set_bus_plugins(bus, slots)
    }
    fn restart(&mut self) {
        self.0.live.borrow_mut().restart();
    }
    fn restart_pending(&self) -> bool {
        self.0.live.borrow().restart_pending()
    }
}

struct SalvageRig {
    studio: Studio,
    temp: TempDir,
    playback: Rc<RefCell<Option<BombPortHandle>>>,
    input: RampRig,
    rate: u32,
    now: f64,
    next_frame: u64,
    track: TrackId,
    events: Vec<StudioEvent>,
}

impl SalvageRig {
    fn open(tag: &str, rate: u32, bomb_fires: usize) -> Self {
        Self::open_at_rates(tag, rate, rate, bomb_fires)
    }

    fn open_at_rates(tag: &str, rate: u32, input_rate: u32, bomb_fires: usize) -> Self {
        let temp = TempDir::new(tag);
        let playback = Rc::new(RefCell::new(None));
        let input = RampRig::new(input_rate);
        let mut services = Services::headless();
        services.playback = Some(BombPortHandle::factory(
            rate,
            bomb_fires,
            Rc::clone(&playback),
        ));
        services.input = Some(input.factory());
        let mut rig = Self {
            studio: Studio::empty(services),
            temp,
            playback,
            input,
            rate,
            now: 0.0,
            next_frame: 0,
            track: TrackId(0),
            events: Vec::new(),
        };
        let folder = rig.temp.join("song");
        rig.studio.request(Request::New { folder });
        rig.until("project open", |studio| {
            let jobs = studio.jobs();
            studio.is_open() && !jobs.saving && !jobs.opening && jobs.importing == 0
        });
        let applied = rig.studio.commit(Command::AddTrack {
            name: "Vox".to_owned(),
        });
        assert!(applied.changed, "{applied:?}");
        rig.track = TrackId(applied.changes.created[0]);
        rig.settle_audio();
        rig.events.clear();
        rig
    }

    fn poll(&mut self) {
        self.now += 0.125;
        self.studio.poll(self.now);
        self.events.extend(self.studio.take_events());
    }

    fn until(&mut self, what: &str, done: impl Fn(&Studio) -> bool) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.poll();
            if done(&self.studio) {
                return;
            }
            assert!(Instant::now() < deadline, "stalled: {what}");
            thread::yield_now();
        }
    }

    fn port(&self) -> BombPortHandle {
        self.playback
            .borrow()
            .clone()
            .expect("playback port initialized")
    }

    fn settle_audio(&mut self) {
        let port = self.port();
        port.advance(60 * MS);
        self.until("audio running", |studio| {
            studio
                .audio()
                .is_some_and(|audio| audio.state == PlaybackState::Running && !audio.compiling)
        });
        port.render(512);
        self.until("audio settled", |studio| {
            studio.audio().is_some_and(|audio| !audio.compiling)
        });
    }

    fn block_frames(&self) -> u64 {
        u64::from(self.rate / 100)
    }

    fn begin_take(&mut self) {
        let route = InputRoute {
            device_id: INPUT_ID.to_owned(),
            channels: InputChannels::Stereo([0, 1]),
        };
        let generation = self.studio.generation();
        self.studio
            .start_recording(generation, self.track, route)
            .expect("start_recording");
        let port = self.port();
        port.advance(BLOCK_NS);
        port.render(self.block_frames() as usize);
    }

    fn deliver_blocks(&mut self, blocks: u64) {
        let port = self.port();
        let frames = u64::from(self.input.rate / 100);
        for _ in 0..blocks {
            self.input
                .deliver(port.clock.now_ns(), self.next_frame, frames);
            self.next_frame += frames;
            port.advance(BLOCK_NS);
            port.render(self.block_frames() as usize);
            thread::sleep(BLOCK_PACE);
        }
    }

    fn align(&mut self) {
        self.until("take aligned", |studio| {
            studio.recording_activity() == RecordingActivity::Idle
                || studio
                    .recording_status()
                    .is_some_and(|status| status.start.is_some())
        });
        assert_ne!(
            self.studio.recording_activity(),
            RecordingActivity::Idle,
            "take ended before aligning: {:?}",
            self.events
        );
    }

    fn assert_salvaged_prefix(&mut self, frames: u64) {
        self.until("salvage finished", |studio| {
            studio.recording_activity() == RecordingActivity::Idle
        });
        let results = self.finished_results();
        assert_eq!(results.len(), 1);
        let clip = results[0].as_ref().expect("pre-fault audio must survive");
        assert_eq!(clip.frames, frames);
        let asset = &self.studio.project().assets()[&clip.asset];
        let bytes = std::fs::read(self.temp.join("song").join(&asset.rel_path)).unwrap();
        let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        assert_eq!(bytes.len(), riff_size as usize + 8);
        let samples = self.recorded_samples(clip);
        assert_eq!(samples.len() as u64, frames * 2);
        assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);
        assert!(self
            .notices()
            .iter()
            .any(|(kind, text)| { *kind == NoticeKind::Warning && text == SALVAGE_NOTICE }));
        assert!(self.studio.undo().changed);
        assert!(self.studio.project().clips().is_empty());
        assert!(self.studio.project().assets().is_empty());
    }

    fn finished_results(&self) -> Vec<Result<RecordedClip, RecordingError>> {
        self.events
            .iter()
            .filter_map(|event| match event {
                StudioEvent::RecordingFinished { result, .. } => Some(result.clone()),
                _ => None,
            })
            .collect()
    }

    fn notices(&self) -> Vec<(NoticeKind, String)> {
        self.events
            .iter()
            .filter_map(|event| match event {
                StudioEvent::Notice { kind, text } => Some((*kind, text.clone())),
                _ => None,
            })
            .collect()
    }

    fn recorded_samples(&self, clip: &RecordedClip) -> Vec<f32> {
        let asset = &self.studio.project().assets()[&clip.asset];
        let (spec, samples) = read_wav_f32(&self.temp.join("song").join(&asset.rel_path));
        assert_eq!((spec.channels, spec.sample_rate), (2, self.input.rate));
        samples
    }
}

fn max_abs_diff_from_ramp(samples: &[f32], first_index: u64) -> f32 {
    samples
        .chunks_exact(2)
        .enumerate()
        .map(|(offset, frame)| {
            let want = ramp_frame(first_index + offset as u64);
            (frame[0] - want[0]).abs().max((frame[1] - want[1]).abs())
        })
        .fold(0.0, f32::max)
}

#[test]
fn q6_panic_before_first_poll_uses_the_original_output_anchor() {
    let mut rig = SalvageRig::open("q6-unpolled", 48_000, 1);
    rig.begin_take();
    let frames = rig.block_frames();
    rig.input
        .deliver(rig.port().clock.now_ns() - BLOCK_NS, 100_000, frames);
    rig.deliver_blocks(3);
    rig.port().trigger_panic(frames as usize);
    rig.assert_salvaged_prefix(rig.next_frame);
}

#[test]
fn q6_fault_waits_for_the_first_in_flight_input_block() {
    let mut rig = SalvageRig::open("q6-in-flight", 48_000, 1);
    rig.begin_take();
    let port = rig.port();
    let frames = rig.block_frames();
    let first = port.clock.now_ns();
    let samples: Vec<_> = (0..frames).flat_map(ramp_frame).collect();
    let last = *samples.last().unwrap();
    let input = Arc::clone(&rig.input.capture);
    let (paused, ready) = std::sync::mpsc::channel();
    let (resume, resume_rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        locked(&input)
            .as_mut()
            .unwrap()
            .push(first, &samples, |sample| {
                if sample == last {
                    paused.send(()).unwrap();
                    resume_rx.recv_timeout(WATCHDOG).unwrap();
                }
                sample
            });
    });
    *locked(&rig.input.in_flight) = Some((resume, worker));
    ready.recv_timeout(WATCHDOG).unwrap();
    port.advance(BLOCK_NS);
    port.trigger_panic(frames as usize);
    rig.assert_salvaged_prefix(frames);
}

#[test]
fn q6_panic_before_first_poll_when_punching_into_running_playback() {
    let mut rig = SalvageRig::open("q6-punch-in", 48_000, 1);
    rig.studio.perform(
        purloom_app::AppAction::PlayStop,
        crate::studio_exec_support::ctx(),
    );
    rig.port().render(rig.block_frames() as usize);
    rig.poll();
    assert!(rig.studio.audio().is_some_and(|audio| audio.playing));
    rig.begin_take();
    rig.deliver_blocks(3);
    rig.port().trigger_panic(rig.block_frames() as usize);
    rig.assert_salvaged_prefix(rig.next_frame);
}

#[test]
fn q6_delayed_poll_excludes_input_after_the_fault() {
    let mut rig = SalvageRig::open("q6-delayed", 44_100, 1);
    rig.begin_take();
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_blocks(3);
    let before_fault = rig.next_frame;
    rig.port().trigger_panic(rig.block_frames() as usize);
    rig.deliver_blocks(8);
    rig.assert_salvaged_prefix(before_fault);
}

#[test]
fn recording_only_stop_keeps_the_same_native_prefix_before_or_after_the_input_callback() {
    for already_written in [false, true] {
        let mut rig = SalvageRig::open_at_rates("q6-stop-clock", 48_000, 44_100, 0);
        let history = rig.studio.history().undo_len();
        rig.begin_take();
        rig.deliver_blocks(2);
        rig.align();
        let port = rig.port();
        let stamp = port.clock.now_ns();
        let first = rig.next_frame;
        if already_written {
            rig.input.deliver(stamp, first, 441);
            rig.until("full period written before Stop", |s| {
                s.recording_status()
                    .is_some_and(|t| t.frames == first + 441)
            });
        }
        port.advance(BLOCK_NS / 2);
        rig.studio.stop_recording().unwrap();
        if !already_written {
            rig.input.deliver(stamp, first, 441);
        }
        port.advance(BLOCK_NS / 2);
        port.render(480);
        rig.input.deliver(stamp + BLOCK_NS, first + 441, 441);
        rig.until("ordinary recording stopped", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let results = rig.finished_results();
        assert_eq!(results.len(), 1);
        let take = results[0].as_ref().unwrap();
        assert_eq!(
            take.frames,
            first + 221,
            "already written: {already_written}"
        );
        assert!(!take.salvaged_on_fault);
        let pcm = rig.recorded_samples(take);
        assert_eq!(pcm.len() as u64, 2 * take.frames);
        assert_eq!(max_abs_diff_from_ramp(&pcm, 0), 0.0);
        assert!(port.sim.telemetry().is_playing());
        assert_eq!(rig.studio.history().undo_len(), history + 1);
    }
}

#[test]
fn q6_fault_trims_a_straddling_block_already_written_to_disk() {
    let mut rig = SalvageRig::open("q6-straddling", 48_000, 1);
    rig.begin_take();
    rig.deliver_blocks(2);
    rig.align();
    let port = rig.port();
    let frames = rig.block_frames();
    rig.input
        .deliver(port.clock.now_ns(), rig.next_frame, frames);
    let written = rig.next_frame + frames;
    rig.until("straddling block written", |studio| {
        studio
            .recording_status()
            .is_some_and(|s| s.frames == written)
    });
    port.advance(BLOCK_NS / 2);
    port.trigger_panic(frames as usize);
    rig.assert_salvaged_prefix(rig.next_frame + frames / 2);
}

#[test]
fn q6_late_input_straddling_the_fault_keeps_only_earlier_samples() {
    let mut rig = SalvageRig::open_at_rates("q6-late-input", 48_000, 44_100, 1);
    rig.begin_take();
    rig.deliver_blocks(2);
    let port = rig.port();
    let first = port.clock.now_ns();
    port.advance(BLOCK_NS / 2);
    port.trigger_panic(rig.block_frames() as usize);
    rig.input.deliver(first, rig.next_frame, 441);
    rig.assert_salvaged_prefix(rig.next_frame + 221);
}

#[test]
fn q6_controller_keeps_the_salvage_warning_visible_once() {
    let mut rig = SalvageRig::open("q6-warning", 48_000, 1);
    rig.begin_take();
    rig.deliver_blocks(2);
    rig.align();
    rig.port().trigger_panic(rig.block_frames() as usize);
    let controller = finish_in_controller(rig.studio, rig.now);
    let toast = controller
        .workbench()
        .active_toast()
        .expect("completion toast");
    assert_eq!(toast.message, SALVAGE_NOTICE);
    assert!(toast.is_error);
    assert_eq!(
        controller
            .notices()
            .iter()
            .filter(|text| text.as_str() == SALVAGE_NOTICE)
            .count(),
        1
    );
    assert!(!controller
        .notices()
        .iter()
        .any(|text| text == "Recording saved"));
}

#[test]
fn q6_controller_still_confirms_a_normal_stop() {
    let mut rig = SalvageRig::open("q6-normal", 48_000, 0);
    rig.begin_take();
    rig.deliver_blocks(2);
    rig.align();
    rig.studio.stop_recording().unwrap();
    rig.deliver_blocks(1);
    let controller = finish_in_controller(rig.studio, rig.now);
    let toast = controller
        .workbench()
        .active_toast()
        .expect("completion toast");
    assert_eq!(toast.message, "Recording saved");
    assert!(!toast.is_error);
}

fn finish_in_controller(studio: Studio, mut now: f64) -> V2Controller {
    let mut controller =
        V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    let deadline = Instant::now() + WATCHDOG;
    while controller.studio().recording_activity() != RecordingActivity::Idle {
        now += 0.125;
        controller.poll_and_sync(now);
        assert!(Instant::now() < deadline, "recording completion stalled");
        thread::yield_now();
    }
    controller
}

#[test]
fn q6_mid_recording_audio_panic_salvages_captured_take_and_is_single_step_undoable() {
    let mut rig = SalvageRig::open("q6-salvage", 48_000, 1);
    let before_project = without_next_id(&save_to_string(rig.studio.project()));

    rig.begin_take();
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_blocks(20);
    let captured_frames = rig.next_frame;
    assert!(captured_frames > 0);

    // Wait until the capture drain thread has written pre-fault frames.
    rig.until("pre-fault frames written", |studio| {
        studio
            .recording_status()
            .is_some_and(|status| status.frames == captured_frames)
    });

    // Trigger an audio-thread callback panic mid-recording.
    let port = rig.port();
    port.trigger_panic(rig.block_frames() as usize);

    // Poll until recording finishes salvaging and audio finishes rebuilding.
    rig.until("salvaged take committed", |studio| {
        studio.recording_activity() == RecordingActivity::Idle
    });
    rig.until("audio rebuilt after panic", |studio| {
        studio
            .audio()
            .is_some_and(|audio| audio.state == PlaybackState::Running)
    });

    let results = rig.finished_results();
    assert_eq!(
        results.len(),
        1,
        "expected one RecordingFinished event: {results:?}"
    );
    let clip = results[0]
        .as_ref()
        .expect("pre-fault captured frames must be salvaged into a valid clip");
    assert_eq!(clip.frames, captured_frames);
    assert_eq!(rig.studio.project().clips().len(), 1);
    let placed = &rig.studio.project().clips()[&clip.clip];
    assert_eq!(placed.track, rig.track);
    assert_eq!(placed.source_frames, captured_frames as i64);

    // Verify finalized WAV file on disk is intact and matches pre-fault ramp samples.
    let samples = rig.recorded_samples(clip);
    assert_eq!(samples.len() as u64, captured_frames * 2);
    assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);

    // Verify required Chinese notice was emitted.
    let notices = rig.notices();
    assert!(
        notices.iter().any(|(_, text)| text == SALVAGE_NOTICE),
        "expected Chinese salvage notice {SALVAGE_NOTICE:?}, got: {notices:?}"
    );

    // Verify single-step undo removes both clip and asset cleanly.
    assert!(rig.studio.undo().changed);
    assert!(rig.studio.project().clips().is_empty());
    assert!(rig.studio.project().assets().is_empty());
    assert_eq!(
        without_next_id(&save_to_string(rig.studio.project())),
        before_project
    );
}

#[test]
fn q6_mid_recording_audio_panic_discards_when_zero_frames_captured() {
    let mut rig = SalvageRig::open("q6-zero-frames", 48_000, 1);
    let files_before = walk_files(&rig.temp.join("song"));

    rig.begin_take();
    // Deliver 0 input frames before the audio callback panics.
    let port = rig.port();
    port.trigger_panic(rig.block_frames() as usize);

    rig.until("empty take discarded", |studio| {
        studio.recording_activity() == RecordingActivity::Idle
    });

    let results = rig.finished_results();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0], Err(RecordingError::TransportChanged));
    assert!(rig.studio.project().clips().is_empty());
    assert!(rig.studio.project().assets().is_empty());
    assert!(
        !rig.notices().iter().any(|(_, text)| text == SALVAGE_NOTICE),
        "0-frame fault must not emit salvage notice"
    );
    assert_eq!(walk_files(&rig.temp.join("song")), files_before);
}

#[test]
fn q6_fast_rebuild_before_recording_poll_still_salvages_captured_take() {
    let mut rig = SalvageRig::open("q6-fast-rebuild", 48_000, 1);

    rig.begin_take();
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_blocks(15);
    let captured_frames = rig.next_frame;

    rig.until("pre-fault frames written", |studio| {
        studio
            .recording_status()
            .is_some_and(|status| status.frames == captured_frames)
    });

    // Trigger panic AND let LivePlayback finish its 0ms auto-rebuild BEFORE Studio::poll runs poll_recording.
    let port = rig.port();
    port.trigger_panic(rig.block_frames() as usize);
    let deadline = Instant::now() + WATCHDOG;
    loop {
        port.live.borrow_mut().poll();
        let status = port.live.borrow_mut().status();
        let stats = port.live.borrow().stats();
        if status.state == PlaybackState::Running && stats.counters.rebuilds >= 1 {
            break;
        }
        assert!(Instant::now() < deadline, "rebuild stalled");
        thread::yield_now();
    }

    // Now poll Studio: recording_clock() is Some(..) with rebuilds incremented.
    rig.until("salvaged after fast rebuild", |studio| {
        studio.recording_activity() == RecordingActivity::Idle
    });

    let results = rig.finished_results();
    assert_eq!(results.len(), 1);
    let clip = results[0]
        .as_ref()
        .expect("captured frames must be salvaged even when rebuild completes before poll");
    assert_eq!(clip.frames, captured_frames);
    let samples = rig.recorded_samples(clip);
    assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);
    assert!(
        rig.notices().iter().any(|(_, text)| text == SALVAGE_NOTICE),
        "expected salvage notice, got {:?}",
        rig.notices()
    );
    assert!(rig.studio.undo().changed);
    assert!(rig.studio.project().clips().is_empty());
    assert!(rig.studio.project().assets().is_empty());
}

#[test]
fn q6_mid_recording_audio_panic_discards_when_only_lead_in_frames_arrived() {
    let mut rig = SalvageRig::open("q6-lead-in-only", 48_000, 1);
    let files_before = walk_files(&rig.temp.join("song"));

    rig.begin_take();
    // Deliver one block strictly inside the lead-in (timestamp 0), so after `skip` 0 frames remain.
    let frames = rig.block_frames();
    rig.input.deliver(0, 0, frames);
    rig.align();

    let port = rig.port();
    port.trigger_panic(frames as usize);

    rig.until("lead-in-only take discarded on fault", |studio| {
        studio.recording_activity() == RecordingActivity::Idle
    });

    let results = rig.finished_results();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0], Err(RecordingError::TransportChanged));
    assert!(rig.studio.project().clips().is_empty());
    assert!(rig.studio.project().assets().is_empty());
    assert!(
        !rig.notices().iter().any(|(_, text)| text == SALVAGE_NOTICE),
        "0 post-skip frames must not emit salvage notice"
    );
    assert_eq!(walk_files(&rig.temp.join("song")), files_before);
}

#[test]
fn a6_rebuilt_output_runs_the_worker_gain_again() {
    use purloom_engine::{make_mock_descriptor, PluginFormat, WorkerPluginSpec};

    let mut rig = SalvageRig::open("a6-worker-rebuild", 48_000, 1);
    let port = rig.port();
    rig.studio.perform(
        purloom_app::AppAction::PlayStop,
        crate::studio_exec_support::ctx(),
    );
    let dry = *port.render(1024).last().unwrap();
    assert!(dry.abs() > 0.01);
    let stable_id = "purloom.test.rebuild.gain";
    rig.studio
        .set_plugin_worker_spec(stable_id, WorkerPluginSpec::Gain(0.5));
    let desc = make_mock_descriptor(91, stable_id, PluginFormat::Clap, 0);
    let fence = rig
        .studio
        .insert_external_plugin(91, rig.track, desc)
        .unwrap();
    let check_gain = |rig: &mut SalvageRig| {
        for _ in 0..64 {
            port.advance(BLOCK_NS);
            let block = port.render(480);
            rig.poll();
            if block.len() == 960 && block.iter().all(|s| (*s - dry * 0.5).abs() < 1e-5) {
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        panic!("the worker no longer halves the signal");
    };
    check_gain(&mut rig);
    port.trigger_panic(480);
    rig.until("replacement output", |studio| {
        studio
            .audio()
            .is_some_and(|s| s.state == PlaybackState::Running)
            && port.live.borrow().stats().counters.rebuilds == 1
    });
    check_gain(&mut rig);
    assert_eq!(
        rig.studio.external_plugin_generation(91),
        Some(fence.worker_generation.next())
    );
}

mod q6_driver_recovery {
    use super::*;
    use purloom_app::{BackendEvent, REOPEN_INTERVAL_NS};

    fn reopen_before_studio_poll(port: &BombPortHandle, event: BackendEvent) {
        let old = port.sim.telemetry();
        port.sim.set_rate(44_100);
        port.sim.emit(event);
        port.live.borrow_mut().poll();
        port.advance(REOPEN_INTERVAL_NS);
        let deadline = Instant::now() + WATCHDOG;
        loop {
            port.live.borrow_mut().poll();
            let status = port.live.borrow_mut().status();
            if status.state == PlaybackState::Running
                && port.live.borrow().stats().counters.rebuilds >= 1
            {
                assert_eq!(status.rate, Some(44_100));
                break;
            }
            assert!(Instant::now() < deadline, "output did not reopen");
            thread::yield_now();
        }
        let new = port.sim.telemetry();
        assert!(!Arc::ptr_eq(&old, &new));
        assert_eq!(old.fault_time_ns(), None);
        // If this new anchor leaks into salvage, the old input will appear to be well after zero.
        port.live.borrow_mut().play_from(Tick(3_840));
        for _ in 0..8 {
            port.advance(BLOCK_NS);
            port.render(441);
            if new.output_anchor().is_some() {
                break;
            }
        }
        assert!(new.output_anchor().is_some_and(|a| a.frame >= 88_200));
    }

    fn prefix(event: BackendEvent, reopen: bool) {
        let mut rig = SalvageRig::open_at_rates("q6-driver-prefix", 48_000, 44_100, 0);
        rig.begin_take();
        let port = rig.port();
        rig.input
            .deliver(port.clock.now_ns() - BLOCK_NS, 100_000, 441);
        rig.deliver_blocks(3);
        let old = port.sim.telemetry();
        assert!(old.output_anchor().is_some());
        assert!(rig.studio.recording_status().unwrap().start.is_none());
        if reopen {
            reopen_before_studio_poll(&port, event);
        } else {
            port.sim.emit(event);
        }
        rig.assert_salvaged_prefix(rig.next_frame);
        assert_eq!(rig.finished_results()[0].as_ref().unwrap().start, Tick(0));
        assert!(old.fault_time_ns().is_none());
    }

    #[test]
    fn late_native_input_never_extends_a_take_past_driver_loss() {
        for (event, arrived) in [(BackendEvent::Lost, true), (BackendEvent::Rebuild, false)] {
            let mut rig = SalvageRig::open_at_rates("q6-output-cutoff", 48_000, 44_100, 0);
            rig.begin_take();
            rig.deliver_blocks(3);
            rig.align();
            let port = rig.port();
            let stamp = port.clock.now_ns();
            let total = rig.next_frame + 441;
            if arrived {
                rig.input.deliver(stamp, rig.next_frame, 441);
                rig.until("straddling block written before output loss", |s| {
                    s.recording_status().is_some_and(|t| t.frames == total)
                });
            }
            port.advance(BLOCK_NS / 2);
            port.sim.emit(event);
            if !arrived {
                rig.input.deliver(stamp, rig.next_frame, 441);
            }
            for i in 0..5 {
                rig.input
                    .deliver(stamp + (i + 1) * BLOCK_NS, total + i * 441, 441);
            }
            rig.assert_salvaged_prefix(rig.next_frame + 221);
        }
    }

    #[test]
    fn output_rebuild_before_first_poll_keeps_the_original_input() {
        prefix(BackendEvent::Rebuild, false);
    }

    #[test]
    fn lost_output_before_first_poll_keeps_the_original_input() {
        prefix(BackendEvent::Lost, false);
    }

    #[test]
    fn rebuilt_output_cannot_move_the_original_take_to_its_new_position() {
        prefix(BackendEvent::Rebuild, true);
    }

    #[test]
    fn a_replacement_output_is_not_evidence_that_the_original_stream_started() {
        let mut rig = SalvageRig::open("q6-driver-no-anchor", 48_000, 0);
        let generation = rig.studio.generation();
        let port = rig.port();
        let route = InputRoute {
            device_id: INPUT_ID.to_owned(),
            channels: InputChannels::Stereo([0, 1]),
        };
        rig.studio
            .start_recording(generation, rig.track, route)
            .unwrap();
        rig.input.deliver(port.clock.now_ns(), 0, 480);
        assert!(port.sim.telemetry().output_anchor().is_none());
        reopen_before_studio_poll(&port, BackendEvent::Lost);
        rig.until("unanchored take rejected", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        assert_eq!(
            rig.finished_results(),
            [Err(RecordingError::TransportChanged)]
        );
        assert!(rig.studio.project().clips().is_empty());
        assert!(rig.studio.project().assets().is_empty());
        assert!(!rig.notices().iter().any(|(_, text)| text == SALVAGE_NOTICE));
    }
}
