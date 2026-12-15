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
        Self::open_at_rates(tag, rate, rate)
    }

    fn open_at_rates(tag: &str, rate: u32, playback_rate: u32) -> Self {
        let temp = TempDir::new(tag);
        let playback = Rc::new(RefCell::new(None));
        let input = RampRig::new(rate);
        let mut services = Services::headless();
        services.playback = Some(SimPlaybackPort::factory(
            playback_rate,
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

#[test]
fn count_in_output_loss_before_the_first_ui_poll_keeps_the_downbeat_block() {
    use purloom_app::BackendEvent;

    for (event, lead) in [(BackendEvent::Lost, 0_u64), (BackendEvent::Rebuild, 48)] {
        let mut rig = Rig::open("count-in-salvage", 48_000);
        let marker = Tick(3_840);
        rig.studio.set_play_start(marker.0 as f64);
        let port = rig.port();
        port.allow_count_in.set(true);
        let generation = rig.studio.generation();
        let route = InputRoute {
            device_id: INPUT_ID.to_owned(),
            channels: InputChannels::Stereo([0, 1]),
        };
        rig.studio
            .start_count_in_recording(generation, rig.track, route, 1)
            .unwrap();
        let block = rig.block_frames();
        let n = 200 * block;
        for i in 0..200 {
            port.render(block as usize);
            let frames = if i == 199 { block - lead } else { block };
            rig.input.deliver(port.clock.now_ns(), i * block, frames);
            port.advance(BLOCK_NS);
        }
        port.render(block as usize);
        assert!(port.out.telemetry().is_playing());
        rig.input.deliver(
            port.clock.now_ns() - lead * 1_000_000_000 / 48_000,
            n - lead,
            block,
        );
        port.advance(BLOCK_NS);
        port.out.emit(event);
        rig.until("first counted block salvaged", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let take = rig
            .finished()
            .expect("the input contains real post-count PCM");
        assert!(take.salvaged_on_fault);
        assert_eq!((take.start, take.frames), (marker, block - lead));
        let pcm = rig.recorded_samples(&take);
        assert_eq!(pcm.len(), take.frames as usize * 2);
        assert_eq!(max_abs_diff_from_ramp(&pcm, n), 0.0);
    }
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

fn enable_loop_take_lanes(rig: &mut Rig) -> ViewContext {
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
    context
}

fn check_loop_capture(next_bpm: u32, expected_frames: u64, expected_lanes: &[(i64, i64)]) -> Rig {
    use purloom_app::lifecycle::project_file;
    use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
    use purloom_core::{open_project, AssetStatus, Tempo, TempoMap};
    use purloom_engine::{compile, prepare_assets, render_offline, EngineConfig, ModuleRegistry};

    let mut rig = Rig::open("a3-loop-tempo", 48_000);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(1_920), Tempo::from_bpm(next_bpm).unwrap())],
    )
    .unwrap();
    assert!(
        rig.studio
            .commit(Command::SetTempoMap { tempo_map })
            .changed
    );
    enable_loop_take_lanes(&mut rig);
    rig.settle_audio();
    rig.begin_take().unwrap();
    let block = rig.block_frames();
    rig.deliver_blocks(expected_frames / block);
    rig.align();
    let port = rig.port();
    let final_block_ns = port.clock.now_ns();
    port.advance((expected_frames % block) * 1_000_000_000 / u64::from(rig.rate));
    rig.studio.stop_recording().unwrap();
    rig.input.deliver(final_block_ns, rig.next_frame, block);
    rig.until("loop take committed", |s| {
        s.recording_activity() == RecordingActivity::Idle
    });
    let recorded = rig
        .finished()
        .expect("a tempo change outside the loop must not reject a take");
    assert_eq!(recorded.frames, expected_frames);

    rig.studio.request(Request::Save);
    rig.until("loop take saved", |s| !s.jobs().saving);
    let folder = rig.temp.join("song");
    let reopened = open_project(&project_file(&folder)).unwrap();
    assert_eq!(reopened.asset_statuses[&recorded.asset], AssetStatus::Ok);
    let project = reopened.project;
    let asset = &project.assets()[&recorded.asset];
    let (_, samples) = read_wav_f32(&folder.join(&asset.rel_path));
    assert_eq!(samples.len() as u64, 2 * expected_frames);
    assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);
    let spans: Vec<_> = project
        .take_lanes()
        .values()
        .map(|lane| {
            let clip = &project.clips()[&lane.source_clip.unwrap()];
            assert_eq!((clip.asset, clip.start), (recorded.asset, Tick(0)));
            (clip.source_offset, clip.source_frames)
        })
        .collect();
    assert_eq!(spans, expected_lanes);

    let mut store = AssetStore::new(folder, DEFAULT_BUDGET_BYTES);
    prepare_assets(&project, &mut store, rig.rate).unwrap();
    let compiled = compile(&project, &store, &ModuleRegistry::builtin(), rig.rate).unwrap();
    let out = render_offline(EngineConfig::new(rig.rate), compiled.plan, 48_000).unwrap();
    for frame in [12_000, 36_000] {
        let offset = expected_lanes
            .iter()
            .rev()
            .find(|(_, n)| *n > frame)
            .unwrap()
            .0;
        let want = ramp_frame((offset + frame) as u64);
        for (ch, sample) in want.iter().enumerate() {
            let got = out[2 * frame as usize + ch];
            assert!(
                (got - sample).abs() < 1e-8,
                "frame {frame}, ch {ch}: {got} vs {sample}"
            );
        }
    }
    rig
}

#[test]
fn loop_capture_ignores_a_faster_section_beyond_the_loop() {
    check_loop_capture(
        240,
        120_000,
        &[(0, 48_000), (48_000, 48_000), (96_000, 24_000)],
    );
}

#[test]
fn loop_capture_ignores_a_slower_section_beyond_the_loop() {
    check_loop_capture(
        60,
        120_000,
        &[(0, 48_000), (48_000, 48_000), (96_000, 24_000)],
    );
}

#[test]
fn loop_capture_preserves_the_frames_on_either_side_of_the_wrap() {
    check_loop_capture(240, 48_000, &[(0, 48_000)]);
    check_loop_capture(240, 47_999, &[(0, 47_999)]);
    check_loop_capture(240, 48_001, &[(0, 48_000), (48_000, 1)]);
}

#[test]
fn loop_capture_flatten_ends_at_the_last_native_frame_with_and_without_crossfade() {
    let mut rig = check_loop_capture(240, 95_999, &[(0, 48_000), (48_000, 47_999)]);
    rig.studio
        .swipe_comp_range(rig.track, 0, Tick(0), Tick(960))
        .unwrap();
    rig.studio
        .swipe_comp_range(rig.track, 1, Tick(960), Tick(1_920))
        .unwrap();
    for fade in [0, 32] {
        let report = rig.studio.flatten_comp_to_clips(rig.track, fade).unwrap();
        let [first, last] = report.clips.as_slice() else {
            panic!("expected two comp slices")
        };
        let handle = fade * 25 / 2;
        assert_eq!(
            (first.source_offset, first.source_frames),
            (0, 24_000 + handle)
        );
        assert_eq!(
            (last.source_offset, last.source_frames),
            (72_000 - handle, 23_999 + handle)
        );
        let clip = &rig.studio.project().clips()[&last.clip_id];
        assert_eq!(clip.source_offset + clip.source_frames, 95_999);
        assert_eq!(
            rig.studio.project().clip_end(last.clip_id),
            Some(Tick(1_920))
        );
        assert!(rig.studio.undo().changed);
    }
}

#[test]
fn loop_capture_keeps_the_first_input_time_and_the_true_wrap_frame() {
    use purloom_app::lifecycle::project_file;
    use purloom_core::open_project;

    let mut rig = Rig::open("a3-late-input", 48_000);
    enable_loop_take_lanes(&mut rig);
    rig.settle_audio();
    rig.begin_take().unwrap();
    let port = rig.port();
    port.advance(BLOCK_NS);
    port.render(rig.block_frames() as usize);
    rig.deliver_blocks(100);
    rig.align();
    let aligned = rig.studio.recording_status().unwrap().start.unwrap();
    assert_eq!(aligned, Tick(19));
    rig.end_take();
    let recorded = rig.finished().unwrap();
    assert_eq!((recorded.start, recorded.frames), (aligned, 48_000));
    assert_eq!(
        max_abs_diff_from_ramp(&rig.recorded_samples(&recorded), 0),
        0.0
    );
    rig.studio.request(Request::Save);
    rig.until("late take saved", |s| !s.jobs().saving);
    let song = open_project(&project_file(&rig.temp.join("song")))
        .unwrap()
        .project;
    let lanes: Vec<_> = song
        .take_lanes()
        .values()
        .map(|lane| {
            let clip = &song.clips()[&lane.source_clip.unwrap()];
            (clip.start, clip.source_offset, clip.source_frames)
        })
        .collect();
    assert_eq!(lanes, [(aligned, 0, 47_520), (Tick(0), 47_520, 480)]);
    let comp: Vec<_> = rig
        .studio
        .active_comp_segments(rig.track)
        .iter()
        .map(|s| (s.lane_index, s.start, s.end))
        .collect();
    assert_eq!(comp, [(1, Tick(0), aligned), (0, aligned, Tick(1_920))]);
}

#[test]
fn loop_capture_handles_one_frame_late_even_when_the_clock_counts_whole_nanoseconds() {
    let mut rig = Rig::open("a3-one-frame-late", 48_000);
    enable_loop_take_lanes(&mut rig);
    rig.settle_audio();
    rig.begin_take().unwrap();
    rig.port().advance(1_000_000_000 / u64::from(rig.rate));
    rig.deliver_blocks(100);
    rig.align();
    rig.end_take();
    let take = rig.finished().unwrap();
    assert_eq!(take.frames, 48_000);
    let song = rig.studio.project();
    let spans: Vec<_> = song
        .take_lanes()
        .values()
        .map(|lane| {
            let clip = &song.clips()[&lane.source_clip.unwrap()];
            (clip.source_offset, clip.source_frames)
        })
        .collect();
    assert_eq!(spans, [(0, 47_999), (47_999, 1)]);
}

#[test]
fn loop_capture_preserves_an_existing_comp_before_and_after_a_late_short_take() {
    let mut rig = Rig::open("a3-late-comp", 48_000);
    let context = enable_loop_take_lanes(&mut rig);
    rig.settle_audio();
    rig.begin_take().unwrap();
    rig.deliver_blocks(100);
    rig.align();
    rig.end_take();
    let original = rig.finished().unwrap();
    rig.studio.perform(AppAction::StopOrHome, context);
    rig.settle_audio();

    rig.begin_take().unwrap();
    let port = rig.port();
    port.advance(BLOCK_NS);
    port.render(rig.block_frames() as usize);
    rig.deliver_blocks(50);
    rig.align();
    rig.end_take();
    let overdub = rig.finished().unwrap();
    let segments = rig.studio.active_comp_segments(rig.track);
    let spans: Vec<_> = segments
        .iter()
        .map(|s| (s.clip_id, s.start, s.end))
        .collect();
    assert_eq!(
        spans,
        [
            (original.clip, Tick(0), Tick(19)),
            (overdub.clip, Tick(19), Tick(979)),
            (original.clip, Tick(979), Tick(1_920)),
        ]
    );
    assert!(rig.studio.undo().changed);
    assert_eq!(rig.studio.active_comp_segments(rig.track).len(), 1);
}

#[test]
fn loop_capture_direct_studio_rejects_mid_loop_punch_before_input_opens() {
    let mut rig = Rig::open("a3-direct-loop-punch", 48_000);
    let context = enable_loop_take_lanes(&mut rig);
    rig.settle_audio();
    rig.studio.perform(AppAction::PlayStop, context);
    let port = rig.port();
    port.advance(BLOCK_NS);
    port.render(rig.block_frames() as usize);
    rig.poll();
    assert_eq!(rig.begin_take(), Err(RecordingError::LoopEnabled));
    assert!(locked(&rig.input.capture).is_none());
}

fn loop_take_with_unrelated_clip() -> (Rig, purloom_core::ClipId) {
    let mut rig = check_loop_capture(120, 48_000, &[(0, 48_000)]);
    let asset = *rig.studio.project().assets().keys().next().unwrap();
    let ordinary = purloom_core::ClipId(rig.studio.project().next_id());
    assert!(
        rig.studio
            .commit(Command::Batch(vec![
                Command::AddClip {
                    track: rig.track,
                    asset,
                    start: Tick(3_840),
                    source_offset: 0,
                    source_frames: 480
                },
                Command::AddTakeLane {
                    track: rig.track,
                    name: "Empty".into()
                },
            ]))
            .changed
    );
    (rig, ordinary)
}

#[test]
fn loop_capture_swipe_never_claims_an_ordinary_clip_for_an_empty_lane() {
    let (mut rig, ordinary) = loop_take_with_unrelated_clip();
    let before = save_to_string(rig.studio.project());
    assert!(rig
        .studio
        .swipe_comp_range(rig.track, 1, Tick(3_840), Tick(3_850))
        .is_err());
    assert_eq!(save_to_string(rig.studio.project()), before);
    rig.studio.flatten_comp_to_clips(rig.track, 0).unwrap();
    assert_eq!(rig.studio.project().clips()[&ordinary].source_frames, 480);
}

#[test]
fn loop_capture_swipe_respects_a_legacy_lane_source_identified_by_a_comp_range() {
    let (mut rig, ordinary) = loop_take_with_unrelated_clip();
    let lane = rig.studio.take_lanes(rig.track)[0].clone();
    let original = lane.source_clip.unwrap();
    assert!(
        rig.studio
            .commit(Command::SetTakeLaneSourceClip {
                id: lane.id,
                source_clip: None,
            })
            .changed
    );
    assert!(
        rig.studio
            .trim_comp_range(lane.id, Tick(960), Tick(1_920))
            .changed
    );
    let swipe = rig
        .studio
        .swipe_comp_range(rig.track, 0, Tick(960), Tick(1_920))
        .unwrap();
    assert_eq!(swipe.clip_id, original);
    let report = rig.studio.flatten_comp_to_clips(rig.track, 0).unwrap();
    assert_eq!(report.removed_take_clips, [original]);
    assert_eq!(rig.studio.project().clips()[&ordinary].source_frames, 480);
}

#[test]
fn loop_capture_prune_never_deletes_an_ordinary_clip_beside_an_empty_lane() {
    let (mut rig, ordinary) = loop_take_with_unrelated_clip();
    let original = rig.studio.project().clips()[&ordinary];
    let before = without_next_id(&save_to_string(rig.studio.project()));
    assert!(rig.studio.prune_unused_take_lanes(rig.track).changed);
    assert_eq!(rig.studio.project().clips().get(&ordinary), Some(&original));
    assert_eq!(rig.studio.take_lanes(rig.track).len(), 1);
    assert!(rig.studio.undo().changed);
    assert_eq!(
        without_next_id(&save_to_string(rig.studio.project())),
        before
    );
}

#[test]
fn loop_capture_flatten_never_deletes_an_ordinary_clip_beside_an_empty_lane() {
    let (mut rig, ordinary) = loop_take_with_unrelated_clip();
    let original = rig.studio.project().clips()[&ordinary];
    let before = without_next_id(&save_to_string(rig.studio.project()));
    let report = rig.studio.flatten_comp_to_clips(rig.track, 0).unwrap();
    assert_eq!(rig.studio.project().clips().get(&ordinary), Some(&original));
    assert!(!report.removed_take_clips.contains(&ordinary));
    assert!(rig.studio.undo().changed);
    assert_eq!(
        without_next_id(&save_to_string(rig.studio.project())),
        before
    );
}

#[test]
fn workbench_count_in_never_opens_input_or_changes_the_song_when_unavailable() {
    use purloom_app::{lifecycle::NativeV2Dialogs, V2Controller};
    use purloom_features::V2Action;
    let rig = Rig::open("a3-no-false-count-in", 48_000);
    let port = rig.port();
    let mut app = V2Controller::new(rig.studio, None, true, Box::new(NativeV2Dialogs));
    app.dispatch_actions(&[V2Action::SelectTrack(rig.track.0)]);
    for enabled in [false, true] {
        app.studio_mut().set_metronome_enabled(enabled);
        let song = app.studio().project().snapshot();
        let revision = app.studio().revision();
        for bars in [1, 4] {
            app.dispatch_actions(&[V2Action::TriggerCountInRecord { bars }]);
            assert_eq!(app.studio().recording_activity(), RecordingActivity::Idle);
            assert!(locked(&rig.input.capture).is_none());
            assert_eq!(app.studio().metronome_enabled(), enabled);
            assert_eq!(app.studio().project(), &song);
            assert_eq!(app.studio().revision(), revision);
            assert!(app
                .last_error()
                .is_some_and(|s| s.contains("预备拍") && s.contains("不可用")));
            port.advance(BLOCK_NS);
            port.render(480);
            assert!(!port.out.telemetry().is_playing());
        }
    }
}

#[test]
fn workbench_count_in_zero_starts_an_immediate_take_without_enabling_the_click() {
    use purloom_app::{lifecycle::NativeV2Dialogs, V2Controller};
    use purloom_features::V2Action;
    let rig = Rig::open("a3-zero-count-in", 48_000);
    let port = rig.port();
    let mut app = V2Controller::new(rig.studio, None, true, Box::new(NativeV2Dialogs));
    app.dispatch_actions(&[
        V2Action::SelectTrack(rig.track.0),
        V2Action::TriggerCountInRecord { bars: 0 },
    ]);
    assert_eq!(app.studio().recording_status().unwrap().track, rig.track);
    assert!(locked(&rig.input.capture).is_some());
    port.advance(BLOCK_NS);
    port.render(480);
    assert!(port.out.telemetry().is_playing());
    assert!(!app.studio().metronome_enabled());
    assert!(app.studio_mut().cancel_recording());
}

#[test]
fn workbench_record_blocks_mid_loop_punch_in_without_opening_input() {
    use purloom_app::{lifecycle::NativeV2Dialogs, V2Controller};
    use purloom_features::V2Action;

    let rig = Rig::open("a3-loop-punch", 48_000);
    let port = rig.port();
    let mut app = V2Controller::new(rig.studio, None, true, Box::new(NativeV2Dialogs));
    app.dispatch_actions(&[
        V2Action::SelectTrack(rig.track.0),
        V2Action::ToggleLoop,
        V2Action::TogglePlay,
    ]);
    port.advance(BLOCK_NS);
    port.render(480);
    app.dispatch_actions(&[V2Action::ToggleRecord]);
    assert_eq!(app.studio().recording_activity(), RecordingActivity::Idle);
    assert!(locked(&rig.input.capture).is_none());
    assert!(!app.studio().take_lane_loop_recording());
    assert!(app.last_error().is_some_and(|s| s.contains("循环起点")));
}

#[test]
fn workbench_record_never_redirects_a_group_take_to_the_first_audio_track() {
    use purloom_app::{lifecycle::NativeV2Dialogs, V2Controller};
    use purloom_core::TrackKind;
    use purloom_features::V2Action;

    let mut rig = Rig::open("a3-workbench-group", 48_000);
    let group = rig
        .studio
        .commit(Command::AddTrackWithKind {
            name: "Bus".to_owned(),
            kind: TrackKind::Group,
            parent_group: None,
        })
        .changes
        .created[0];
    let mut app = V2Controller::new(rig.studio, None, true, Box::new(NativeV2Dialogs));
    app.dispatch_actions(&[V2Action::SelectTrack(group), V2Action::ToggleRecord]);
    assert_eq!(app.vm().selected_track_id, group);
    assert_eq!(app.studio().recording_activity(), RecordingActivity::Idle);
    assert!(locked(&rig.input.capture).is_none());
    assert!(app.last_error().is_some());
}

#[test]
fn workbench_record_keeps_the_selected_loop_through_stop_without_changing_preferences() {
    use purloom_app::{lifecycle::NativeV2Dialogs, V2Controller};
    use purloom_features::V2Action;

    let mut rig = Rig::open("a3-workbench-loop", 48_000);
    let range = LoopRange {
        start: Tick(960),
        end: Tick(2_880),
    };
    assert!(
        rig.studio
            .commit(Command::SetLoopRange(Some(range)))
            .changed
    );
    let studio = std::mem::replace(&mut rig.studio, Studio::empty(Services::headless()));
    let mut app = V2Controller::new(studio, None, true, Box::new(NativeV2Dialogs));
    app.dispatch_actions(&[V2Action::SelectTrack(rig.track.0), V2Action::ToggleLoop]);
    assert!(app.studio().editor().loop_enabled());
    assert!(!app.studio().take_lane_loop_recording());
    let generation = app.studio().generation();
    let route = InputRoute {
        device_id: INPUT_ID.to_owned(),
        channels: InputChannels::Stereo([0, 1]),
    };
    assert_eq!(
        app.studio_mut()
            .start_recording(generation, rig.track, route),
        Err(RecordingError::LoopEnabled)
    );
    app.dispatch_actions(&[V2Action::ToggleRecord]);
    assert!(
        app.studio().recording_status().is_some(),
        "{:?}",
        app.last_error()
    );
    let port = rig.port();
    port.advance(BLOCK_NS);
    port.render(rig.block_frames() as usize);
    rig.deliver_blocks(150);
    app.poll_and_sync(rig.now + 0.125);
    let active = app.studio().recording_status().unwrap();
    assert_eq!((active.track, active.start), (rig.track, Some(range.start)));
    app.dispatch_actions(&[V2Action::Stop, V2Action::ToggleLoop]);
    assert!(!app.studio().editor().loop_enabled());
    assert!(!app.studio().take_lane_loop_recording());
    rig.input
        .deliver(port.clock.now_ns(), rig.next_frame, rig.block_frames());
    std::mem::swap(app.studio_mut(), &mut rig.studio);
    rig.until("workbench loop take committed", |s| {
        s.recording_activity() == RecordingActivity::Idle
    });
    let take = rig
        .finished()
        .expect("the workbench preserves the recorded loop");
    assert_eq!((take.frames, take.start), (72_000, range.start));
    assert_eq!(max_abs_diff_from_ramp(&rig.recorded_samples(&take), 0), 0.0);
    let segments = rig.studio.active_comp_segments(rig.track);
    assert_eq!(
        segments
            .iter()
            .map(|s| (s.lane_index, s.start, s.end))
            .collect::<Vec<_>>(),
        [(1, range.start, Tick(1_920)), (0, Tick(1_920), range.end)]
    );
    assert!(rig.studio.undo().changed);
    assert!(rig.studio.project().assets().is_empty());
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

mod save_as_media {
    use super::{Command, Request, Rig, Services, Studio, TempDir};
    use crate::e2e_r2_support::encode_tone_wav;
    use purloom_app::lifecycle::project_file;
    use purloom_audio_io::OutputFormat;
    use purloom_core::{hash_file, open_project, AssetStatus, Project};
    use std::fs;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command as Process, Stdio};

    fn tone(hz: f32) -> Vec<u8> {
        encode_tone_wav(4_800, 1, 48_000, OutputFormat::Pcm16, hz, 0.3)
    }

    #[test]
    fn save_as_waits_for_a_pending_suite_insert() {
        let mut rig = Rig::open("save-as-suite", 48_000);
        let new = rig.temp.join("copy");
        let suite = rig.temp.join("synth.purloom-suite");
        let def = purloom_engine::factory_def("purloom.basic-synth", 1)
            .unwrap()
            .unwrap();
        purloom_core::save_suite(&def, &suite).unwrap();
        let target = purloom_app::studio::SuiteInsertTarget::Track {
            track: rig.track,
            position: 0,
        };
        assert!(rig.studio.insert_suite(target, suite).message.is_none());
        assert_eq!(rig.studio.jobs().suite_files, 1);
        assert!(rig.studio.save_as(new.clone()).is_err());
        assert!(!new.exists());
        rig.until("suite inserted", |s| s.jobs().suite_files == 0);
        rig.studio.save_as(new.clone()).unwrap();
        let reopened = open_project(&project_file(&new)).unwrap();
        assert_eq!(reopened.project.tracks()[0].devices.len(), 1);
    }

    fn with_held_import(tag: &str) -> Rig {
        use purloom_app::legacy_domain::views::{ArrangementAction, ControlPhase};

        let mut rig = Rig::open(tag, 48_000);
        let input = rig.temp.join("input.wav");
        fs::write(&input, tone(330.0)).unwrap();
        rig.studio.apply(
            ArrangementAction::SetGain {
                track: 0,
                gain: 0.8,
                phase: ControlPhase::Begin,
            },
            crate::studio_exec_support::ctx(),
        );
        assert!(rig.studio.editor().busy());
        rig.studio.request(Request::Import { files: vec![input] });
        rig.studio.request(Request::Save);
        assert!(rig.studio.jobs().saving);
        rig.until("save queued behind import", |s| !s.jobs().saving);
        assert_eq!(rig.studio.jobs().importing, 1);
        assert!(rig.studio.project().assets().is_empty());
        rig.studio.finish_held_control();
        assert!(!rig.studio.editor().busy());
        rig
    }

    #[test]
    fn save_flood_only_emits_its_own_notices_before_polling_a_held_import() {
        use purloom_app::studio::{StudioEvent, EVENT_LIMIT};

        let mut rig = with_held_import("save-burst-held");
        let studio = &mut rig.studio;
        studio.take_events();
        let dropped = studio.dropped_events();
        let notices = (0..300)
            .filter(|_| studio.request(Request::Save).message.is_some())
            .count();
        assert_eq!(notices, 299);
        let events = studio.take_events();
        assert_eq!(events.len(), EVENT_LIMIT);
        assert!(events
            .iter()
            .all(|e| matches!(e, StudioEvent::Notice { .. })));
        assert_eq!(
            studio.dropped_events() - dropped,
            (notices - EVENT_LIMIT) as u64
        );
        assert_eq!(studio.jobs().importing, 1);
        assert!(studio.project().assets().is_empty());

        rig.until("import published after save burst", |s| {
            !s.jobs().saving && s.jobs().importing == 0
        });
        assert_eq!(rig.studio.project().assets().len(), 1);
        assert!(rig.studio.is_dirty());
        assert!(rig.studio.request(Request::Save).message.is_none());
        rig.until("save the published import", |s| !s.jobs().saving);
        let reopened = open_project(&project_file(&rig.temp.join("song"))).unwrap();
        assert_eq!(rig.studio.project(), &reopened.project);
        assert_eq!(reopened.project.assets().len(), 1);
        assert!(!rig.studio.is_dirty());
    }

    #[test]
    fn save_as_includes_an_import_held_until_a_control_drag_ends() {
        let mut rig = with_held_import("save-as-held");
        let new = rig.temp.join("copy");
        rig.studio.save_as(new.clone()).unwrap();
        let reopened = open_project(&project_file(&new)).unwrap();
        assert_eq!(reopened.project.assets().len(), 1);
        assert_eq!(reopened.project.tracks().len(), 2);
        assert_eq!(
            reopened.asset_statuses.values().next(),
            Some(&AssetStatus::Ok)
        );
        assert_eq!(rig.studio.project(), &reopened.project);
        assert!(!rig.studio.is_dirty());
    }

    #[test]
    fn redo_recording_and_import_after_moving_the_old_folder() {
        let mut rig = Rig::open("save-as-redo", 48_000);
        rig.begin_take().unwrap();
        rig.deliver_blocks(2);
        rig.align();
        rig.deliver_seconds_polling(1);
        rig.end_take();
        rig.finished().unwrap();
        let input = rig.temp.join("import.wav");
        fs::write(&input, tone(440.0)).unwrap();
        rig.studio.request(Request::Import {
            files: vec![input.clone()],
        });
        rig.until("import finished", |s| s.jobs().importing == 0);
        fs::remove_file(input).unwrap();
        let before = rig.studio.project().snapshot();
        assert_eq!(before.assets().len(), 2);
        let old = rig.temp.join("song");
        let new = rig.temp.join("copy");
        let media: Vec<_> = before
            .assets()
            .values()
            .map(|a| (&a.rel_path, fs::read(old.join(&a.rel_path)).unwrap()))
            .collect();
        fs::write(old.join("media/unused.wav"), b"unreferenced").unwrap();
        assert!(rig.studio.undo().changed);
        assert!(rig.studio.undo().changed);
        assert!(rig.studio.project().assets().is_empty());
        rig.studio.save_as(new.clone()).unwrap();
        assert!(!new.join("media/unused.wav").exists());
        fs::rename(&old, rig.temp.join("moved")).unwrap();
        assert!(rig.studio.redo().changed);
        assert!(rig.studio.redo().changed);
        assert_eq!(rig.studio.project(), &before);
        rig.studio.request(Request::Save);
        rig.until("saved redo", |s| !s.jobs().saving);
        let reopened = open_project(&project_file(&new)).unwrap();
        assert_eq!(reopened.project, before);
        for (name, bytes) in media {
            assert!(fs::read(new.join(name)).unwrap() == bytes, "changed {name}");
        }
        assert!(reopened
            .asset_statuses
            .values()
            .all(|s| *s == AssetStatus::Ok));
    }

    fn source(folder: &Path, hz: f32) {
        write_project(
            folder,
            &[("media/one.wav", hz), ("media/two.wav", hz * 2.0)],
        );
    }

    fn write_project(folder: &Path, files: &[(&str, f32)]) {
        let mut project = Project::new();
        for &(name, frequency) in files {
            let path = folder.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, tone(frequency)).unwrap();
            project
                .add_asset(name, hash_file(&path).unwrap(), 1, 48_000, 4_800)
                .unwrap();
        }
        fs::write(project_file(folder), purloom_core::save_to_string(&project)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn accepts_the_longest_portable_wave_name() {
        let temp = TempDir::new("save-as-long-name");
        let old = temp.join("source");
        let new = temp.join("copy");
        let name = format!(
            "media/takes/{}.wav",
            "a".repeat(purloom_core::MAX_COMPONENT_BYTES - 4)
        );
        write_project(&old, &[(&name, 220.0)]);
        let mut studio = Studio::open_folder(&old, Services::headless()).unwrap();
        studio.save_as(new.clone()).unwrap();
        assert!(fs::read(new.join(name)).unwrap() == tone(220.0));
    }

    #[test]
    fn refuses_media_in_paths_reserved_for_saves_and_recovery() {
        for name in [
            ".purloom-recovery/one.wav",
            "project.purloom.bak",
            "project.purloom.bak.1",
            "project.purloom.bak.2",
            "project.purloom.lock",
        ] {
            let temp = TempDir::new("save-as-reserved");
            let old = temp.join("source");
            let new = temp.join("copy");
            write_project(&old, &[(name, 440.0)]);
            let mut studio = Studio::open_folder(&old, Services::headless()).unwrap();
            let result = studio.save_as(new.clone());
            assert!(old.join(name).is_file());
            assert!(result.is_err(), "accepted {name}");
            assert_eq!(studio.folder(), Some(old.as_path()));
            assert!(!new.exists());
        }
    }

    #[test]
    fn undo_remove_keeps_media_alongside_the_current_project() {
        let temp = TempDir::new("save-as-undo");
        let old = temp.join("source");
        let new = temp.join("copy");
        source(&old, 220.0);
        let mut studio = Studio::open_folder(&old, Services::headless()).unwrap();
        let id = *studio.project().assets().keys().next().unwrap();
        assert!(studio.commit(Command::RemoveAsset { id }).changed);
        studio.save_as(new.clone()).unwrap();
        fs::rename(&old, temp.join("moved")).unwrap();
        assert!(studio.undo().changed);
        assert_eq!(studio.project().assets().len(), 2);
        for asset in studio.project().assets().values() {
            assert_eq!(
                hash_file(&new.join(&asset.rel_path)).unwrap(),
                asset.content_hash
            );
        }
    }

    #[test]
    fn a_failed_copy_preserves_the_session_and_the_empty_target_for_retry() {
        let temp = TempDir::new("save-as-retry");
        let old = temp.join("source");
        let new = temp.join("copy");
        source(&old, 220.0);
        let mut studio = Studio::open_folder(&old, Services::headless()).unwrap();
        assert!(
            studio
                .commit(Command::AddTrack { name: "Pad".into() })
                .changed
        );
        fs::create_dir(&new).unwrap();
        let missing = old.join("media/two.wav");
        let bytes = fs::read(&missing).unwrap();
        for replacement in [None, Some(b"changed")] {
            match replacement {
                None => fs::remove_file(&missing).unwrap(),
                Some(bytes) => fs::write(&missing, bytes).unwrap(),
            }
            assert!(studio.save_as(new.clone()).is_err());
            assert!(studio.is_dirty());
            assert_eq!(studio.folder(), Some(old.as_path()));
            assert!(fs::read_dir(&new).unwrap().next().is_none());
        }
        fs::write(&missing, bytes).unwrap();
        studio.save_as(new.clone()).unwrap();
        assert_eq!(studio.folder(), Some(new.as_path()));
        assert!(!studio.is_dirty());
    }

    #[test]
    fn an_existing_media_file_is_never_replaced() {
        let temp = TempDir::new("save-as-occupied");
        let old = temp.join("source");
        let new = temp.join("copy");
        source(&old, 220.0);
        fs::create_dir_all(new.join("media")).unwrap();
        fs::write(new.join("media/two.wav"), b"keep").unwrap();
        let mut studio = Studio::open_folder(&old, Services::headless()).unwrap();
        let result = studio.save_as(new.clone());
        assert!(fs::read(new.join("media/two.wav")).unwrap() == b"keep");
        assert!(result.is_err());
        assert!(!new.join("media/one.wav").exists());
        assert!(!project_file(&new).exists());
    }

    #[test]
    fn two_processes_publish_one_complete_project() {
        const CHILD: &str = "PURLOOM_TEST_SAVE_AS_SOURCE";
        if let Some(folder) = std::env::var_os(CHILD) {
            let old = PathBuf::from(folder);
            let new = old.parent().unwrap().join("copy");
            let mut studio = Studio::open_folder(&old, Services::headless()).unwrap();
            std::io::stderr().write_all(b"ready").unwrap();
            std::io::stdin().read_exact(&mut [0]).unwrap();
            let saved = studio.save_as(new.clone()).is_ok();
            assert_eq!(
                studio.folder(),
                Some(if saved { new.as_path() } else { old.as_path() })
            );
            fs::write(old.join("outcome"), if saved { "saved" } else { "refused" }).unwrap();
            return;
        }
        let temp = TempDir::new("save-as-race");
        let new = temp.join("copy");
        fs::create_dir(&new).unwrap();
        let contenders = [temp.join("a"), temp.join("b")];
        source(&contenders[0], 220.0);
        source(&contenders[1], 330.0);
        let mut children = contenders.each_ref().map(|old| {
            Process::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "a3_recording_take::save_as_media::two_processes_publish_one_complete_project",
                ])
                .env(CHILD, old)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        });
        for child in &mut children {
            let mut ready = [0; 5];
            child
                .stderr
                .as_mut()
                .unwrap()
                .read_exact(&mut ready)
                .unwrap();
            assert_eq!(&ready, b"ready");
        }
        for child in &mut children {
            child.stdin.take().unwrap().write_all(&[1]).unwrap();
        }
        for child in children {
            let result = child.wait_with_output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
        }
        let winners: Vec<_> = contenders
            .iter()
            .filter(|old| fs::read_to_string(old.join("outcome")).unwrap() == "saved")
            .collect();
        assert_eq!(winners.len(), 1);
        let reopened = open_project(&project_file(&new)).unwrap();
        assert_eq!(
            reopened.project,
            open_project(&project_file(winners[0])).unwrap().project
        );
        assert!(reopened
            .asset_statuses
            .values()
            .all(|s| *s == AssetStatus::Ok));
    }
}

mod take_crash {
    use super::{
        max_abs_diff_from_ramp, read_wav_f32, walk_files, Request, Rig, Services, Studio,
        StudioEvent, TempDir, Tick, WATCHDOG,
    };
    use crate::export_job_common;
    use purloom_app::{studio::RecoveryProbe, QueuedV2Dialogs, V2Controller};
    use purloom_audio_io::{encode_wav, Dither, OutputFormat};
    use purloom_core::{hash_file, AssetStatus};
    use purloom_engine::{ExportRange, ExportRate};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    const CHILD: &str = "PURLOOM_TEST_LONG_TAKE_CHILD";
    const RATE: u32 = 48_000;
    const FRAMES: u64 = 60 * RATE as u64;

    fn staged(song: &Path) -> PathBuf {
        let mut files = walk_files(&song.join("media")).into_iter().filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(".recording-") && s.ends_with(".partial"))
        });
        let one = files.next().expect("recording in progress");
        assert!(files.next().is_none());
        one
    }

    fn record_in_child(root: &Path) {
        assert_eq!(std::env::temp_dir(), root);
        let song = root.join("song");
        let mut rig = Rig::open("long-take", RATE);
        rig.studio.save_as(song.clone()).unwrap();
        rig.settle_audio();
        rig.begin_take().unwrap();
        rig.deliver_blocks(2);
        rig.align();
        for block in 2..6_000 {
            rig.deliver_block();
            if block % 5 == 4 {
                rig.poll();
            }
        }
        rig.end_take();
        let take = rig.finished().unwrap();
        assert_eq!(take.frames, FRAMES);
        let revision = rig.studio.revision();
        assert!(rig.studio.checkpoint_if_due(rig.now, 60.0));
        rig.until("first take journal", |_| {
            matches!(Studio::probe_recovery(&song),
            RecoveryProbe::Available(info) if info.revision == revision)
        });
        let asset = &rig.studio.project().assets()[&take.asset];
        let hash = hash_file(&song.join(&asset.rel_path)).unwrap();
        assert_eq!(hash, asset.content_hash);
        rig.settle_audio();
        rig.begin_take().unwrap();
        rig.deliver_blocks(2);
        rig.align();
        rig.deliver_seconds_polling(1);
        rig.until("second take on disk", |s| {
            s.recording_status()
                .is_some_and(|s| s.frames >= u64::from(RATE))
        });
        assert!(fs::metadata(staged(&song)).unwrap().len() > 64 * 1024);
        assert_eq!(rig.studio.revision(), revision);
        fs::write(
            root.join("signal"),
            format!("{revision}\n{}\n{hash}", take.start.0),
        )
        .unwrap();
        fs::rename(root.join("signal"), root.join("ready")).unwrap();
        thread::sleep(Duration::from_secs(30));
        panic!("parent did not stop the capture");
    }

    fn interrupt_second_take(root: &Path) {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a3_recording_take::take_crash::long_take_crash_delivery",
                "--nocapture",
            ])
            .env(CHILD, root)
            .env("TMPDIR", root)
            .env("TEMP", root)
            .env("TMP", root)
            .env("PURLOOM_AUDIO", "null")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let ready = root.join("ready");
        let deadline = Instant::now() + WATCHDOG;
        while !ready.is_file() && Instant::now() < deadline {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("recording process exited before ready: {status}");
            }
            thread::sleep(Duration::from_millis(10));
        }
        child.kill().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "recording process did not exit");
            thread::sleep(Duration::from_millis(5));
        };
        assert!(ready.is_file(), "recording process timed out");
        assert!(!status.success());
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9)
        );
    }

    fn settle(studio: &mut Studio) -> Vec<StudioEvent> {
        let started = Instant::now();
        loop {
            studio.poll(started.elapsed().as_secs_f64());
            let jobs = studio.jobs();
            if jobs.export.is_none() && jobs.importing == 0 {
                return studio.take_events();
            }
            assert!(started.elapsed() < WATCHDOG, "delivery stalled: {jobs:?}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn deliver(studio: &mut Studio, path: PathBuf) -> String {
        let project = studio.project();
        let clip = project.clips().values().next().unwrap();
        let mut request = export_job_common::request(path.clone());
        request.rate = ExportRate::Hz(RATE);
        request.format = OutputFormat::Float32;
        request.range = ExportRange::Ticks(clip.start..project.clip_end(clip.id).unwrap());
        let applied = studio.start_export(request);
        assert!(applied.message.is_none(), "{applied:?}");
        let events = settle(studio);
        assert!(events.iter().any(|e| matches!(e, StudioEvent::ExportFinished(s) if s.rate == RATE && s.frames == FRAMES)), "{events:?}");
        let (spec, samples) = read_wav_f32(&path);
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.frames),
            (2, RATE, FRAMES)
        );
        assert_eq!(samples.len(), FRAMES as usize * 2);
        assert!(samples.iter().all(|x| x.is_finite()));
        for second in samples.chunks_exact(2 * RATE as usize) {
            assert!(second.iter().any(|s| s.abs() > 1e-4), "silent second");
        }
        hash_file(&path).unwrap()
    }

    fn recover_first_take(root: &Path, song: &Path) -> Studio {
        let signal = fs::read_to_string(root.join("ready")).unwrap();
        let mut lines = signal.lines();
        let revision: u64 = lines.next().unwrap().parse().unwrap();
        let start = Tick(lines.next().unwrap().parse().unwrap());
        let hash = lines.next().unwrap();
        let studio = Studio::open_folder(song, Services::headless()).unwrap();
        assert!(studio.project().clips().is_empty() && studio.project().assets().is_empty());
        let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
        let info = ctrl.recover_session_from_journal(song).unwrap();
        assert_eq!(info.revision, revision);
        let studio = ctrl.studio_mut();
        assert!(studio.is_dirty());
        let project = studio.project().snapshot();
        assert_eq!((project.clips().len(), project.assets().len()), (1, 1));
        let clip = project.clips().values().next().unwrap();
        assert_eq!(
            (clip.start, clip.source_offset, clip.source_frames),
            (start, 0, FRAMES as i64)
        );
        let asset = &project.assets()[&clip.asset];
        assert_eq!(asset.content_hash, hash);
        let mix = deliver(studio, root.join("recovered.wav"));
        let copy = root.join("delivery");
        studio.save_as(copy.clone()).unwrap();
        drop(ctrl);
        let mut reopened = Studio::open_folder(&copy, Services::headless()).unwrap();
        assert_eq!(reopened.project().clips(), project.clips());
        assert_eq!(reopened.project().assets(), project.assets());
        assert_eq!(reopened.statuses().get(&asset.id), Some(&AssetStatus::Ok));
        let path = copy.join(&asset.rel_path);
        assert_eq!(hash_file(&path).unwrap(), hash);
        let (spec, samples) = read_wav_f32(&path);
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.frames),
            (2, RATE, FRAMES)
        );
        assert_eq!(samples.len(), FRAMES as usize * 2);
        assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);
        drop(samples);
        assert_eq!(deliver(&mut reopened, root.join("delivery.wav")), mix);
        reopened
    }

    fn import_interrupted_take(studio: &mut Studio, partial: &Path, original: &[u8]) {
        let header = encode_wav(&[], 2, RATE, OutputFormat::Float32, Dither::None).unwrap();
        let body = original
            .strip_prefix(header.as_slice())
            .expect("zero-length capture header");
        let frames = body.len() / 8;
        assert!(frames > 8_000);
        let first = studio.project().snapshot();
        let applied = studio.request(Request::Import {
            files: vec![partial.to_owned()],
        });
        assert!(applied.message.is_none(), "{applied:?}");
        let events = settle(studio);
        assert!(
            fs::read(partial).unwrap() == original,
            "original capture changed"
        );
        assert!(
            events.contains(&StudioEvent::ImportFinished {
                added: 1,
                skipped: 0
            }),
            "no recovered take: {events:?}"
        );
        assert!(events.iter().any(|e| matches!(e, StudioEvent::Notice { kind: purloom_app::studio::NoticeKind::Info, text } if text.contains("副本") && text.contains("结尾"))));
        let project = studio.project();
        assert_eq!((project.clips().len(), project.assets().len()), (2, 2));
        let clip = project
            .clips()
            .values()
            .find(|c| !first.clips().contains_key(&c.id))
            .unwrap();
        assert_eq!((clip.source_offset, clip.source_frames), (0, frames as i64));
        let asset = &project.assets()[&clip.asset];
        let path = studio.folder().unwrap().join(&asset.rel_path);
        assert_eq!(path.extension().unwrap(), "wav");
        assert_eq!(hash_file(&path).unwrap(), asset.content_hash);
        assert_eq!(studio.statuses().get(&asset.id), Some(&AssetStatus::Ok));
        let (spec, samples) = read_wav_f32(&path);
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.frames),
            (2, RATE, frames as u64)
        );
        assert_eq!(samples.len(), frames * 2);
        for (sample, bytes) in samples.iter().zip(body.chunks_exact(4)) {
            assert_eq!(sample.to_le_bytes().as_slice(), bytes);
        }
        assert_eq!(max_abs_diff_from_ramp(&samples, FRAMES), 0.0);
        assert!(studio.undo().changed);
        assert_eq!(studio.project().clips(), first.clips());
        assert_eq!(studio.project().assets(), first.assets());
        assert!(fs::read(partial).unwrap() == original);
    }

    #[test]
    fn long_take_crash_delivery() {
        if let Some(root) = std::env::var_os(CHILD) {
            return record_in_child(Path::new(&root));
        }
        let temp = TempDir::new("capture-crash");
        interrupt_second_take(temp.path());
        let song = temp.join("song");
        let partial = staged(&song);
        let original = fs::read(&partial).unwrap();
        let mut reopened = recover_first_take(temp.path(), &song);
        assert!(fs::read(&partial).unwrap() == original);
        import_interrupted_take(&mut reopened, &partial, &original);
    }
}

mod take_import_scope {
    use super::{
        max_abs_diff_from_ramp, read_wav_f32, Instant, RecordingActivity, Request, Rig, Services,
        TempDir, Tick, WATCHDOG,
    };
    use crate::e2e_r2_support::encode_tone_wav;
    use purloom_app::{lifecycle::create_project, V2HeadlessApp};
    use purloom_audio_io::OutputFormat;
    use purloom_features::V2Action;
    use std::{fs, path::PathBuf, thread};

    fn finalized_take(temp: &TempDir, serial: u32) -> (PathBuf, Vec<u8>) {
        let source = temp.join(format!(".recording-987654-{serial}.partial"));
        let bytes = encode_tone_wav(
            4800,
            2,
            48_000,
            OutputFormat::Float32,
            220.0 * serial as f32,
            0.25,
        );
        assert!(bytes
            .windows(12)
            .any(|chunk| &chunk[..4] == b"fact" && chunk[8..] == 4800_u32.to_le_bytes()));
        fs::write(&source, &bytes).unwrap();
        (source, bytes)
    }

    #[test]
    fn project_asset_import_cannot_publish_an_unclaimed_recording() {
        let mut rig = Rig::open("partial-assets", 48_000);
        let (source, bytes) = finalized_take(&rig.temp, 1);
        let before = rig.studio.project().snapshot();
        let files = rig.files();
        let generation = rig.studio.generation();
        rig.studio
            .import_project_audio(generation, vec![source.clone()]);
        rig.until("asset import settled", |s| s.jobs().importing == 0);
        assert_eq!(rig.studio.project(), &before);
        assert_eq!(rig.files(), files);
        assert_eq!(fs::read(source).unwrap(), bytes);
    }

    #[test]
    fn active_recording_rejects_a_mixed_recovery_request_before_queueing() {
        let mut rig = Rig::open("partial-active", 48_000);
        let (source, bytes) = finalized_take(&rig.temp, 1);
        let ordinary = rig.temp.join("ordinary.wav");
        fs::write(&ordinary, &bytes).unwrap();
        rig.begin_take().unwrap();
        rig.deliver_blocks(3);
        rig.align();
        let rejected = rig.studio.request(Request::Import {
            files: vec![ordinary, source.clone()],
        });
        assert_eq!(rig.studio.jobs().importing, 0);
        assert!(
            !rejected.changed && rejected.message.is_some(),
            "{rejected:?}"
        );
        assert!(matches!(
            rig.studio.recording_activity(),
            RecordingActivity::Active(_)
        ));
        rig.deliver_blocks(5);
        rig.end_take();
        let recording = rig.finished().unwrap();
        assert_eq!(recording.frames, rig.next_frame);
        let samples = rig.recorded_samples(&recording);
        assert_eq!(samples.len() as u64, 2 * rig.next_frame);
        assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);
        assert_eq!(rig.studio.project().assets().len(), 1);
        assert_eq!(rig.studio.project().clips().len(), 1);
        assert_eq!(fs::read(source).unwrap(), bytes);
    }

    fn import(app: &mut V2HeadlessApp, files: Vec<PathBuf>) -> Vec<String> {
        app.workbench_mut().clear_notice();
        let _ = app.take_notices();
        app.dispatch_actions(&[V2Action::ImportAudio { files }]);
        let deadline = Instant::now() + WATCHDOG;
        while app.studio().jobs().importing != 0 {
            assert!(Instant::now() < deadline, "V2 import stalled");
            app.poll_and_sync(0.01);
            thread::yield_now();
        }
        app.take_notices()
    }

    #[test]
    fn v2_recovery_copies_at_the_cursor_and_reports_incomplete_batches() {
        let temp = TempDir::new("partial-v2");
        let folder = temp.join("song");
        create_project(&folder).unwrap();
        let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
        let (source, bytes) = finalized_take(&temp, 1);
        let expected = read_wav_f32(&source).1;
        assert_eq!(expected.len(), 9600);
        app.dispatch_actions(&[V2Action::SetPlayheadTick(1920.0)]);
        let rescued = import(&mut app, vec![source.clone()]);
        let song = app.studio().project();
        assert_eq!(song.assets().len(), 1, "{rescued:?}");
        assert_eq!(song.clips().len(), 1);
        let clip = song.clips().values().next().unwrap();
        assert_eq!((clip.start, clip.source_frames), (Tick(1920), 4800));
        let copy = folder.join(&song.assets()[&clip.asset].rel_path);
        assert!(
            copy.starts_with(folder.join("media"))
                && copy.extension().is_some_and(|ext| ext == "wav")
        );
        assert_eq!(read_wav_f32(&copy).1, expected);
        assert_eq!(fs::read(source).unwrap(), bytes);
        let reminder = |text: &str| text.contains("副本") && text.contains("结尾");
        let toast = app.workbench().active_toast().unwrap();
        assert!(reminder(&toast.message), "{toast:?}");

        let (other, original) = finalized_take(&temp, 2);
        let broken = temp.join(".recording-987654-3.partial");
        fs::write(&broken, b"not a take").unwrap();
        let mixed = import(&mut app, vec![other.clone(), broken.clone()]);
        assert_eq!(app.studio().project().clips().len(), 2, "{mixed:?}");
        assert!(mixed.iter().any(|s| reminder(s)), "{mixed:?}");
        assert!(
            mixed
                .iter()
                .any(|s| s.contains("Imported 1 file(s), skipped 1")
                    || s.contains(".recording-987654-3.partial")),
            "{mixed:?}"
        );
        assert!(!mixed.iter().any(|s| s.contains("skipped 0")), "{mixed:?}");
        let toast = app.workbench().active_toast().unwrap();
        assert!(toast.is_error, "{toast:?}");
        assert_eq!(fs::read(other).unwrap(), original);
        assert_eq!(fs::read(broken).unwrap(), b"not a take");

        let wav = temp.join("normal.wav");
        fs::write(
            &wav,
            encode_tone_wav(2400, 1, 48_000, OutputFormat::Pcm16, 880.0, 0.25),
        )
        .unwrap();
        let normal = import(&mut app, vec![wav]);
        assert_eq!(app.studio().project().clips().len(), 3, "{normal:?}");
        assert!(!normal.iter().any(|s| reminder(s)), "{normal:?}");
        assert!(!app.workbench().active_toast().unwrap().is_error);
    }
}

#[path = "a3_recording_guard.rs"]
mod recording_guard;

#[test]
fn count_in_workbench_shift_record_starts_once_and_regular_record_cancels_the_armed_take() {
    use purloom_app::{lifecycle::NativeV2Dialogs, V2Controller};
    use purloom_features::V2Action;
    let rig = Rig::open("count-in-wb-enable", 48_000);
    let port = rig.port();
    port.allow_count_in.set(true);
    let mut app = V2Controller::new(rig.studio, None, true, Box::new(NativeV2Dialogs));
    app.dispatch_actions(&[V2Action::SelectTrack(rig.track.0)]);
    let before = app.studio().project().snapshot();
    let revision = app.studio().revision();
    app.dispatch_actions(&[V2Action::TriggerCountInRecord { bars: 2 }]);
    assert_eq!(
        app.studio().recording_status().map(|r| r.track),
        Some(rig.track),
        "{:?}",
        app.last_error()
    );
    assert!(locked(&rig.input.capture).is_some());
    let mut heard = Vec::new();
    for i in 0..201 {
        let block = port.render(480);
        if block.iter().any(|v| v.abs() > 0.01) && i % 50 == 0 {
            heard.push(i);
        }
        rig.input.deliver(port.clock.now_ns(), i * 480, 480);
        port.advance(BLOCK_NS);
        if i % 10 == 0 {
            app.poll_and_sync(i as f64 * 0.01);
        }
    }
    assert_eq!(heard, [0, 50, 100, 150, 200]);
    assert!(!port.out.telemetry().is_playing());
    assert!(app.vm().recording);
    let _ = app.take_notices();
    app.dispatch_actions(&[V2Action::ToggleRecord]);
    app.poll_and_sync(2.01);
    assert_eq!(app.last_error(), None);
    assert_eq!(
        app.take_notices()
            .iter()
            .filter(|s| s.contains("已取消录音"))
            .count(),
        1
    );
    port.render(480);
    assert_eq!(app.studio().recording_activity(), RecordingActivity::Idle);
    assert!(!port.out.telemetry().is_playing());
    assert_eq!(app.studio().project(), &before);
    assert_eq!(app.studio().revision(), revision);
}

#[test]
fn count_in_workbench_rejects_muted_click_before_opening_a_device() {
    use purloom_app::{lifecycle::NativeV2Dialogs, V2Controller};
    use purloom_features::V2Action;
    let rig = Rig::open("count-in-wb-muted", 48_000);
    let port = rig.port();
    port.allow_count_in.set(true);
    let mut app = V2Controller::new(rig.studio, None, true, Box::new(NativeV2Dialogs));
    app.dispatch_actions(&[
        V2Action::SelectTrack(rig.track.0),
        V2Action::ToggleMetronomeMute,
        V2Action::TriggerCountInRecord { bars: 1 },
    ]);
    assert!(app
        .last_error()
        .is_some_and(|e| e.contains("预备拍") && e.contains("不可用")));
    assert!(locked(&rig.input.capture).is_none());
    assert_eq!(app.studio().recording_activity(), RecordingActivity::Idle);
    assert!(port.render(480).iter().all(|v| *v == 0.0));
    app.dispatch_actions(&[
        V2Action::ToggleMetronomeMute,
        V2Action::TriggerCountInRecord { bars: 1 },
    ]);
    assert!(app.studio().recording_status().is_some());
    assert!(app.studio_mut().cancel_recording());
    assert!(port.render(480).iter().all(|v| *v == 0.0));
}
