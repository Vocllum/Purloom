use crate::e2e_r2_support::{
    read_wav_f32, walk_files, without_next_id, SimPlaybackPort, TempDir, MS, WATCHDOG,
};

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::legacy_domain::timeline::{GridMode, Viewport};
use purloom_app::studio::{
    InputChannels, InputFactory, InputRoute, RecordedClip, RecordingActivity, RecordingError,
    Request, Services, Studio, StudioEvent,
};
use purloom_app::{
    AppAction, BackendError, DeviceListing, DeviceReport, EventSink, InputBackend, PlaybackState,
    RunningStream, ViewContext,
};
use purloom_core::{save_to_string, Command, LoopRange, Tick, TrackId, MAX_TAKE_LANES};
use purloom_engine::{BufferCaps, CapRange, CaptureInput, Choice, Clock, DeviceCaps, DeviceFormat};

const INPUT_ID: &str = "sim:a3-ramp";
const BLOCK_NS: u64 = 10 * MS;
const BLOCK_PACE: Duration = Duration::from_micros(400);
const RAMP_SCALE: f32 = 16_777_216.0;

fn ramp_frame(index: u64) -> [f32; 2] {
    let value = index as f32 / RAMP_SCALE;
    [value, -value]
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct RampStream;

impl RunningStream for RampStream {
    fn released(&self) -> bool {
        false
    }
}

#[derive(Clone)]
struct RampRig {
    rate: u32,
    capture: Arc<Mutex<Option<CaptureInput>>>,
}

impl RampRig {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            capture: Arc::new(Mutex::new(None)),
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
            description: "Ramp input".to_owned(),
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
        Ok(Box::new(RampStream))
    }
}

struct Rig {
    studio: Studio,
    temp: TempDir,
    playback: Rc<RefCell<Option<SimPlaybackPort>>>,
    input: RampRig,
    rate: u32,
    now: f64,
    next_frame: u64,
    track: TrackId,
}

impl Rig {
    fn open(tag: &str, rate: u32) -> Self {
        let temp = TempDir::new(tag);
        let playback = Rc::new(RefCell::new(None));
        let input = RampRig::new(rate);
        let mut services = Services::headless();
        services.playback = Some(SimPlaybackPort::factory(rate, Rc::clone(&playback)));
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
        };
        let folder = rig.temp.join("song");
        rig.studio.request(Request::New { folder });
        rig.until("the project is open", |studio| {
            let jobs = studio.jobs();
            studio.is_open() && !jobs.saving && !jobs.opening && jobs.importing == 0
        });
        let applied = rig.studio.commit(Command::AddTrack {
            name: "Take".to_owned(),
        });
        assert!(applied.changed, "{applied:?}");
        rig.track = TrackId(applied.changes.created[0]);
        rig.settle_audio();
        rig
    }

    fn poll(&mut self) {
        self.now += 0.125;
        self.studio.poll(self.now);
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

    fn port(&self) -> SimPlaybackPort {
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
        self.until("audio compiled", |studio| {
            studio.audio().is_some_and(|audio| !audio.compiling)
        });
    }

    fn block_frames(&self) -> u64 {
        u64::from(self.rate / 100)
    }

    fn begin_take(&mut self) -> Result<(), RecordingError> {
        let route = InputRoute {
            device_id: INPUT_ID.to_owned(),
            channels: InputChannels::Stereo([0, 1]),
        };
        let generation = self.studio.generation();
        self.studio.start_recording(generation, self.track, route)?;
        let port = self.port();
        port.advance(BLOCK_NS);
        port.render(self.block_frames() as usize);
        Ok(())
    }

    fn deliver_block(&mut self) {
        let port = self.port();
        let frames = self.block_frames();
        self.input
            .deliver(port.clock.now_ns(), self.next_frame, frames);
        self.next_frame += frames;
        port.advance(BLOCK_NS);
        port.render(frames as usize);
        thread::sleep(BLOCK_PACE);
    }

    fn deliver_blocks(&mut self, blocks: u64) {
        for _ in 0..blocks {
            self.deliver_block();
        }
    }

    fn deliver_seconds(&mut self, seconds: u64) {
        self.deliver_blocks(seconds * 100);
    }

    fn deliver_seconds_polling(&mut self, seconds: u64) {
        for _ in 0..seconds * 20 {
            self.deliver_blocks(5);
            self.poll();
        }
    }

    fn align(&mut self) {
        self.until("the take is aligned or over", |studio| {
            studio.recording_activity() == RecordingActivity::Idle
                || studio
                    .recording_status()
                    .is_some_and(|status| status.start.is_some())
        });
        if self.studio.recording_activity() == RecordingActivity::Idle {
            panic!(
                "the take ended before it was aligned: {:?}",
                self.finished()
            );
        }
    }

    fn end_take(&mut self) {
        self.studio.stop_recording().expect("stop the take");
        let port = self.port();
        let frames = self.block_frames();
        self.input
            .deliver(port.clock.now_ns(), self.next_frame, frames);
        self.until("the take ended", |studio| {
            studio.recording_activity() == RecordingActivity::Idle
        });
    }

    fn finished(&mut self) -> Result<RecordedClip, RecordingError> {
        let mut results = self
            .studio
            .take_events()
            .into_iter()
            .filter_map(|event| match event {
                StudioEvent::RecordingFinished { result, .. } => Some(result),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(results.len(), 1, "one finish event per take: {results:?}");
        results.remove(0)
    }

    fn files(&self) -> Vec<std::path::PathBuf> {
        let mut files = walk_files(&self.temp.join("song"));
        files.sort();
        files
    }

    fn recorded_samples(&self, clip: &RecordedClip) -> Vec<f32> {
        let asset = &self.studio.project().assets()[&clip.asset];
        let (spec, samples) = read_wav_f32(&self.temp.join("song").join(&asset.rel_path));
        assert_eq!((spec.channels, spec.sample_rate), (2, self.rate));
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

fn stalled_ui_keeps_the_take(tag: &str, rate: u32, stalled_seconds: u64) {
    let mut rig = Rig::open(tag, rate);
    rig.begin_take().expect("start the take");
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_seconds(stalled_seconds);
    rig.end_take();
    let clip = rig.finished().expect("the take survives the stall");
    let produced = rig.next_frame;
    assert_eq!(clip.frames, produced);
    let samples = rig.recorded_samples(&clip);
    assert_eq!(samples.len() as u64, produced * 2);
    assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);
}

#[test]
fn a_stalled_ui_thread_does_not_lose_the_take() {
    stalled_ui_keeps_the_take("a3-stall-48k", 48_000, 30);
}

#[test]
fn a_stalled_ui_thread_does_not_lose_the_take_at_192_khz() {
    stalled_ui_keeps_the_take("a3-stall-192k", 192_000, 30);
}

#[test]
fn active_take_survives_desktop_project_commands_and_close_while_finalizing() {
    use purloom_app::{lifecycle::NativeV2Dialogs, V2Controller};
    use purloom_features::V2Action;
    let mut rig = Rig::open("a3-desktop-close", 48_000);
    rig.begin_take().expect("start take");
    rig.deliver_seconds(1);
    rig.align();
    let original = rig.studio.generation();
    let next = rig.temp.join("different");
    let studio = std::mem::replace(&mut rig.studio, Studio::empty(Services::headless()));
    let mut controller = V2Controller::new(studio, None, true, Box::new(NativeV2Dialogs));
    for action in [
        V2Action::CloseWindow,
        V2Action::NewProject {
            folder: Some(next.clone()),
        },
        V2Action::OpenProject {
            folder: Some(next.clone()),
        },
        V2Action::SaveAs {
            folder: Some(next.clone()),
        },
        V2Action::Save,
    ] {
        controller.dispatch_actions(&[action]);
        assert!(
            matches!(
                controller.studio().recording_activity(),
                RecordingActivity::Active(_)
            ),
            "the request discarded a live take"
        );
        assert!(controller.studio().question().is_none());
        assert_eq!(controller.studio().generation(), original);
        assert!(!controller.should_close() && !next.exists());
    }
    controller.studio_mut().stop_recording().expect("stop take");
    controller.dispatch_actions(&[V2Action::CloseWindow]);
    assert!(!controller.should_close() && controller.studio().question().is_none());
    std::mem::swap(controller.studio_mut(), &mut rig.studio);
    let port = rig.port();
    rig.input
        .deliver(port.clock.now_ns(), rig.next_frame, rig.block_frames());
    rig.until("finalized", |studio| {
        studio.recording_activity() == RecordingActivity::Idle
    });
    let clip = rig.finished().expect("one completed take");
    let samples = rig.recorded_samples(&clip);
    assert!(clip.frames > 0 && samples.len() == clip.frames as usize * 2);
    assert_eq!(clip.frames, rig.next_frame);
    assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);
    assert_eq!(rig.studio.project().clips().len(), 1);
    assert!(rig.studio.undo().changed && rig.studio.project().clips().is_empty());
}

#[test]
fn a_take_is_undone_in_one_step() {
    let mut rig = Rig::open("a3-undo", 48_000);
    let before = without_next_id(&save_to_string(rig.studio.project()));
    rig.begin_take().expect("start the take");
    rig.deliver_seconds(1);
    rig.align();
    rig.deliver_seconds(1);
    rig.end_take();
    rig.finished().expect("the take");
    assert!(!rig.studio.project().clips().is_empty());
    assert!(rig.studio.undo().changed);
    assert!(
        rig.studio.project().assets().is_empty(),
        "one undo left the take's asset in the project"
    );
    let after = without_next_id(&save_to_string(rig.studio.project()));
    assert_eq!(after, before);
}

fn enable_loop_take_lanes(rig: &mut Rig) {
    let applied = rig.studio.commit(Command::SetLoopRange(Some(LoopRange {
        start: Tick(0),
        end: Tick(1_920),
    })));
    assert!(applied.changed, "{applied:?}");
    let context = ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 0.05,
        },
        width_px: 1_200.0,
        grid: GridMode {
            adaptive: true,
            step: 960,
        },
        mac: false,
    };
    rig.studio.perform(AppAction::ToggleLoop, context);
    rig.studio.set_take_lane_loop_recording(true);
}

#[test]
fn a_loop_take_is_undone_in_one_step() {
    let mut rig = Rig::open("a3-undo-loop", 48_000);
    enable_loop_take_lanes(&mut rig);
    let before = without_next_id(&save_to_string(rig.studio.project()));
    rig.begin_take().expect("start the take");
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_seconds_polling(5);
    rig.end_take();
    rig.finished().expect("the loop take");
    assert!(rig.studio.project().take_lanes().len() >= 2);
    assert!(rig.studio.undo().changed);
    assert!(
        rig.studio.project().assets().is_empty(),
        "one undo left the take's asset in the project"
    );
    assert!(
        rig.studio.project().take_lanes().is_empty(),
        "one undo left take lanes in the project"
    );
    let after = without_next_id(&save_to_string(rig.studio.project()));
    assert_eq!(after, before);
}

#[test]
fn a_loop_take_that_cannot_be_placed_leaves_nothing_behind() {
    let mut rig = Rig::open("a3-loop-rejected", 48_000);
    enable_loop_take_lanes(&mut rig);
    let lanes = (0..MAX_TAKE_LANES)
        .map(|_| Command::AddTakeLane {
            track: rig.track,
            name: "Full".to_owned(),
        })
        .collect();
    let applied = rig.studio.commit(Command::Batch(lanes));
    assert!(applied.changed, "{applied:?}");
    let project_before = without_next_id(&save_to_string(rig.studio.project()));
    let files_before = rig.files();
    rig.begin_take().expect("start the take");
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_seconds_polling(2);
    rig.end_take();
    assert!(matches!(rig.finished(), Err(RecordingError::Edit(_))));
    assert!(
        rig.studio.project().assets().is_empty(),
        "the rejected take left its asset in the project"
    );
    assert_eq!(
        without_next_id(&save_to_string(rig.studio.project())),
        project_before
    );
    assert_eq!(rig.files(), files_before);
    assert!(rig.studio.undo().changed);
    assert!(
        rig.studio.project().take_lanes().is_empty(),
        "the next undo did not reach the edit made before the take"
    );
}

#[test]
fn an_overflow_still_fails_the_whole_take() {
    let mut rig = Rig::open("a3-overflow", 48_000);
    rig.begin_take().expect("start the take");
    let port = rig.port();
    rig.input
        .deliver(port.clock.now_ns(), 0, 60 * u64::from(rig.rate));
    rig.until("the take ended", |studio| {
        studio.recording_activity() == RecordingActivity::Idle
    });
    match rig.finished() {
        Err(RecordingError::DroppedFrames(frames)) => assert!(frames > 0),
        other => panic!("expected the take to fail on dropped frames: {other:?}"),
    }
    assert!(rig.studio.project().clips().is_empty());
}

#[test]
fn the_queue_holds_ten_seconds_whatever_the_rate() {
    for rate in [48_000_u32, 96_000, 192_000] {
        let mut rig = Rig::open(&format!("a3-queue-{rate}"), rate);
        rig.begin_take().expect("start the take");
        rig.deliver_seconds(10);
        rig.align();
        rig.end_take();
        let clip = rig.finished().expect("ten seconds fit the queue");
        let samples = rig.recorded_samples(&clip);
        assert_eq!(clip.frames, rig.next_frame, "{rate} Hz");
        assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0, "{rate} Hz");
    }
}

fn first_poll_after_stall(rate: u32, stalled_blocks: u64) -> Duration {
    let mut rig = Rig::open("a3-poll-cost", rate);
    rig.begin_take().expect("start the take");
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_blocks(stalled_blocks);
    rig.now += 0.125;
    let started = Instant::now();
    rig.studio.poll(rig.now);
    let cost = started.elapsed();
    rig.end_take();
    rig.finished().expect("the take after the stall");
    cost
}

#[test]
fn the_first_poll_after_a_stall_stays_cheap() {
    for (rate, stalled_blocks) in [(48_000_u32, 250_u64), (96_000, 125), (192_000, 60)] {
        let fastest = (0..7)
            .map(|_| first_poll_after_stall(rate, stalled_blocks))
            .min()
            .expect("trials");
        assert!(
            fastest < Duration::from_micros(500),
            "{rate} Hz: the first poll after a stall took {fastest:?}"
        );
    }
}

#[test]
fn the_status_follows_what_the_recording_thread_has_written() {
    let mut rig = Rig::open("a3-status", 48_000);
    rig.begin_take().expect("start the take");
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_seconds_polling(1);
    let produced = rig.next_frame;
    rig.until("every delivered frame is written", |studio| {
        studio
            .recording_status()
            .is_some_and(|status| status.frames == produced)
    });
    rig.end_take();
    let clip = rig.finished().expect("the take");
    assert_eq!(clip.frames, produced);
}

#[test]
fn a_take_drops_the_input_that_arrived_before_the_transport_started() {
    let mut rig = Rig::open("a3-preroll", 48_000);
    rig.begin_take().expect("start the take");
    let frames = rig.block_frames();
    let early = rig.port().clock.now_ns() - 5 * MS;
    rig.input.deliver(early, 0, frames);
    rig.next_frame = frames;
    let preroll = 240;
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_seconds_polling(1);
    rig.end_take();
    let clip = rig.finished().expect("the take");
    assert_eq!(clip.frames, rig.next_frame - preroll);
    let samples = rig.recorded_samples(&clip);
    assert_eq!(samples.len() as u64, clip.frames * 2);
    assert_eq!(max_abs_diff_from_ramp(&samples, preroll), 0.0);
}

#[test]
fn a_take_that_ends_inside_its_lead_in_has_no_audio() {
    let mut rig = Rig::open("a3-lead-in", 48_000);
    rig.begin_take().expect("start the take");
    let frames = rig.block_frames();
    rig.input.deliver(0, 0, frames);
    rig.align();
    rig.end_take();
    assert_eq!(rig.finished(), Err(RecordingError::NoAudio));
    assert!(rig.studio.project().clips().is_empty());
}

#[test]
fn cancelling_a_take_removes_its_recording_file() {
    let mut rig = Rig::open("a3-cancel", 48_000);
    let before = rig.files();
    rig.begin_take().expect("start the take");
    rig.deliver_blocks(2);
    rig.align();
    rig.deliver_seconds_polling(1);
    assert!(
        rig.files().len() > before.len(),
        "the take is being written"
    );
    assert!(rig.studio.cancel_recording());
    assert_eq!(rig.studio.recording_activity(), RecordingActivity::Idle);
    assert_eq!(rig.finished(), Err(RecordingError::Cancelled));
    assert_eq!(rig.files(), before);
}
