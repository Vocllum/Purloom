mod editor_common;
mod export_job_common;
mod playback_sim;
mod studio_port;
mod workbench_common;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use playback_sim::sim::{caps_at, lock, Sim};
use playback_sim::{Scene, SimPlayback, MS};
use purloom_app::lifecycle::{project_file, Generation};
use purloom_app::studio::{
    InputChannels, InputRoute, RecordedClip, RecordingActivity, RecordingError,
    RecordingInputChoice, RecordingInputChoices, RecordingPhase, Request, Services, Studio,
    StudioEvent,
};
use purloom_app::{
    AppAction, BackendError, BackendEvent, DeviceListing, DeviceReport, EventSink, ExportRequest,
    InputBackend, PlaybackState, RunningStream, Workbench,
};
use purloom_audio_io::{SampleFormat, WavReader, WavSpec};
use purloom_core::{save_atomic, AssetStatus, Command, Tick, TrackId};
use purloom_engine::{CapRange, CaptureInput, Choice, DeviceCaps, ExportRate, ManualClock};
use purloom_ui::views::{ClipEdge, DragPhase};

const INPUT: &str = "sim:capture";
const NATIVE_RATE: u32 = 44_100;
const OUTPUT_RATE: u32 = 48_000;
const MARKER: Tick = Tick(960);
const FIRST: u64 = 200 * MS;

#[derive(Default)]
struct Input {
    running: Option<(CaptureInput, EventSink)>,
    starts: usize,
    releases: usize,
    fail: Option<BackendError>,
    caps: Option<DeviceCaps>,
    listing: Option<DeviceListing>,
}

type Device = Arc<Mutex<Input>>;

struct SimInput(Device);

fn input_caps() -> DeviceCaps {
    let mut caps = caps_at(NATIVE_RATE);
    caps.ranges[0].channels = 4;
    caps
}

impl InputBackend for SimInput {
    fn devices(&mut self) -> DeviceListing {
        lock(&self.0)
            .listing
            .clone()
            .unwrap_or_else(|| DeviceListing::Devices(Vec::new()))
    }

    fn probe_input(&mut self, id: &str) -> Result<DeviceCaps, BackendError> {
        if id != INPUT {
            return Err(BackendError::DeviceMissing);
        }
        Ok(lock(&self.0).caps.clone().unwrap_or_else(input_caps))
    }

    fn open_input(
        &mut self,
        id: &str,
        choice: &Choice,
        input: CaptureInput,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        assert_eq!((id, choice.rate, choice.channels), (INPUT, NATIVE_RATE, 4));
        let mut state = lock(&self.0);
        if let Some(error) = state.fail.take() {
            return Err(error);
        }
        assert!(state.running.replace((input, events)).is_none());
        state.starts += 1;
        Ok(Box::new(InputStream(Arc::clone(&self.0))))
    }
}

struct InputStream(Device);

impl RunningStream for InputStream {
    fn released(&self) -> bool {
        lock(&self.0).running.is_none()
    }
}

impl Drop for InputStream {
    fn drop(&mut self) {
        let mut state = lock(&self.0);
        state.running = None;
        state.releases += 1;
    }
}

struct Rig {
    studio: Studio,
    input: Device,
    output: Sim,
    clock: Arc<ManualClock>,
    scene: Scene,
    track: TrackId,
    poll_time: f64,
}

impl Rig {
    fn new() -> Self {
        let mut scene = Scene::new("capture");
        scene.project.add_track("Guide").unwrap();
        let track = scene.project.add_track("Record here").unwrap();
        save_atomic(&scene.project, project_file(&scene.dir)).unwrap();
        let input = Arc::new(Mutex::new(Input::default()));
        let mut services = Services::headless();
        let device = Arc::clone(&input);
        services.input = Some(Box::new(move || {
            Ok(Box::new(SimInput(Arc::clone(&device))))
        }));
        let SimPlayback {
            live,
            clock,
            sim: output,
            ..
        } = SimPlayback::new(OUTPUT_RATE, &scene);
        let mut studio = Studio::open_folder(&scene.dir, services).unwrap();
        studio.attach_playback(Box::new(live));
        let mut rig = Self {
            studio,
            input,
            output,
            clock,
            scene,
            track,
            poll_time: 0.0,
        };
        rig.clock.set(FIRST);
        rig.until(|studio| {
            studio
                .audio()
                .is_some_and(|status| status.state == PlaybackState::Running)
        });
        rig
    }

    fn poll(&mut self) {
        self.poll_time += 0.125;
        self.studio.poll(self.poll_time);
    }

    fn until(&mut self, done: impl Fn(&Studio) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(&self.studio) {
            assert!(
                Instant::now() < deadline,
                "{:?}",
                self.studio.recording_status()
            );
            self.poll();
            thread::yield_now();
        }
    }

    fn route(channels: InputChannels) -> InputRoute {
        InputRoute {
            device_id: INPUT.to_owned(),
            channels,
        }
    }

    fn start(&mut self, channels: InputChannels) {
        self.studio.set_play_start(MARKER.0 as f64);
        self.studio
            .start_recording(self.studio.generation(), self.track, Self::route(channels))
            .unwrap();
        self.output.render(480).unwrap();
    }

    fn input(&self, at: u64, samples: &[f32]) {
        let mut state = lock(&self.input);
        state
            .running
            .as_mut()
            .unwrap()
            .0
            .push(at, samples, |value| value);
    }

    fn result(&mut self) -> Result<RecordedClip, RecordingError> {
        self.until(|studio| studio.recording_status().is_none());
        let results: Vec<_> = self
            .studio
            .take_events()
            .into_iter()
            .filter_map(|event| match event {
                StudioEvent::RecordingFinished {
                    generation,
                    track,
                    result,
                } => {
                    assert_eq!((generation, track), (Generation(0), self.track));
                    Some(result)
                }
                _ => None,
            })
            .collect();
        assert_eq!(results.len(), 1, "{results:?}");
        results.into_iter().next().unwrap()
    }

    fn export_events(&mut self) -> Vec<StudioEvent> {
        self.until(|studio| studio.jobs().export.is_none());
        self.studio.take_events()
    }

    fn media(&self) -> Vec<String> {
        fs::read_dir(self.scene.dir.join("media"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    fn assert_discarded(&self) {
        assert!(self.studio.project().assets().is_empty());
        assert!(self.studio.project().clips().is_empty());
        assert!(self.media().is_empty());
        let input = lock(&self.input);
        assert_eq!(input.starts, input.releases);
        assert!(input.running.is_none());
    }
}

#[test]
fn input_choices_report_availability_and_only_usable_channels() {
    let mut headless = Studio::empty(Services::headless());
    assert_eq!(
        headless.recording_input_choices(),
        RecordingInputChoices::NotBuilt
    );

    let mut rig = Rig::new();
    assert_eq!(
        rig.studio.recording_input_choices(),
        RecordingInputChoices::Devices(Vec::new())
    );
    let unavailable = "the input host is unavailable".to_owned();
    lock(&rig.input).listing = Some(DeviceListing::Unavailable(unavailable.clone()));
    assert_eq!(
        rig.studio.recording_input_choices(),
        RecordingInputChoices::Unavailable(unavailable)
    );

    let mut caps = input_caps();
    let usable = caps.ranges[0];
    let too_fast = CapRange {
        channels: 12,
        rate_min: 384_000,
        rate_max: 384_000,
        ..usable
    };
    caps.ranges.extend([
        too_fast,
        CapRange {
            channels: 8,
            format: None,
            ..usable
        },
    ]);
    let unwritable_caps = DeviceCaps {
        default_rate: Some(384_000),
        ranges: vec![too_fast],
    };
    let report = |id: &str, description: &str, is_default, caps| DeviceReport {
        id: id.to_owned(),
        description: description.to_owned(),
        is_default,
        default_config: None,
        caps,
    };
    let removed = "the input device disappeared".to_owned();
    {
        let mut input = lock(&rig.input);
        input.caps = Some(caps.clone());
        input.listing = Some(DeviceListing::Devices(vec![
            report(INPUT, "Capture", true, Ok(caps)),
            report("sim:removed", "Removed", false, Err(removed.clone())),
            report("sim:too-fast", "Too fast", false, Ok(unwritable_caps)),
        ]));
    }
    let RecordingInputChoices::Devices(choices) = rig.studio.recording_input_choices() else {
        panic!("expected the refreshed input devices");
    };
    let [usable, missing, out_of_range] = choices.as_slice() else {
        panic!("{choices:?}");
    };
    assert_eq!(
        *usable,
        RecordingInputChoice {
            id: INPUT.to_owned(),
            description: "Capture".to_owned(),
            is_default: true,
            channels: Ok(4),
        }
    );
    assert_eq!(missing.channels, Err(removed));
    assert!(out_of_range.channels.is_err());
    assert_eq!(
        rig.studio.start_recording(
            rig.studio.generation(),
            rig.track,
            Rig::route(InputChannels::Mono(4)),
        ),
        Err(RecordingError::InvalidInput)
    );
    rig.start(InputChannels::Stereo([3, 1]));
    assert!(rig.studio.cancel_recording());
}

#[test]
fn workbench_recording_controls_forward_the_result() {
    let rig = Rig::new();
    let generation = rig.studio.generation();
    let mut workbench = Workbench::from_studio(rig.studio);
    assert_eq!(
        workbench.recording_input_choices(),
        RecordingInputChoices::Devices(Vec::new())
    );
    workbench.set_play_start(MARKER.0 as f64);
    workbench
        .start_recording(generation, rig.track, Rig::route(InputChannels::Mono(0)))
        .unwrap();
    rig.output.render(480).unwrap();
    workbench.stop_recording().unwrap();
    assert_eq!(
        workbench.studio().recording_status().unwrap().phase,
        RecordingPhase::Stopping
    );
    assert!(workbench.cancel_recording());
    assert_eq!(
        workbench.studio().recording_activity(),
        RecordingActivity::Idle
    );
    workbench.poll(rig.poll_time + 0.125);
    let results: Vec<_> = workbench
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            StudioEvent::RecordingFinished {
                generation,
                track,
                result,
            } => Some((generation, track, result)),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        [(generation, rig.track, Err(RecordingError::Cancelled))]
    );
}

#[test]
fn recording_falls_back_from_an_unwritable_device_default_rate() {
    let mut rig = Rig::new();
    let mut caps = input_caps();
    caps.default_rate = Some(384_000);
    caps.ranges.push(CapRange {
        rate_min: 384_000,
        rate_max: 384_000,
        ..caps.ranges[0]
    });
    lock(&rig.input).caps = Some(caps);

    rig.start(InputChannels::Stereo([3, 1]));
    assert_eq!(
        rig.studio.recording_status().unwrap().sample_rate,
        NATIVE_RATE
    );
    assert!(rig.studio.cancel_recording());
}

#[test]
fn keeps_selected_channels_native_frames_and_output_clock_placement_through_save_undo_and_redo() {
    let mut rig = Rig::new();
    rig.start(InputChannels::Stereo([3, 1]));
    let samples: Vec<f32> = (0..882)
        .flat_map(|frame| [0.99, -(frame as f32) / 1023.0, 0.98, frame as f32 / 1023.0])
        .collect();
    rig.clock.set(FIRST + 10 * MS);
    rig.input(FIRST - 10 * MS, &samples);
    rig.poll();
    let status = rig.studio.recording_status().unwrap();
    assert_eq!(
        (
            status.phase,
            status.start,
            status.sample_rate,
            status.frames
        ),
        (RecordingPhase::Recording, Some(MARKER), NATIVE_RATE, 441)
    );
    rig.clock.set(FIRST + 20 * MS);
    assert!(rig
        .studio
        .perform(AppAction::PlayStop, studio_port::ctx())
        .message
        .is_none());
    assert_eq!(
        rig.studio.recording_status().unwrap().phase,
        RecordingPhase::Stopping
    );
    rig.output.render(960).unwrap();
    rig.input(FIRST + 10 * MS, &samples);
    let take = rig.result().unwrap();
    assert_eq!(
        (take.start, take.sample_rate, take.frames),
        (MARKER, NATIVE_RATE, 882)
    );
    let clip = rig.studio.project().clips()[&take.clip];
    assert_eq!(
        (
            clip.track,
            clip.asset,
            clip.source_offset,
            clip.source_frames
        ),
        (rig.track, take.asset, 0, 882)
    );
    let asset = rig.studio.project().assets()[&take.asset].clone();
    assert_eq!(
        (asset.channels, asset.sample_rate, asset.frames),
        (2, NATIVE_RATE, 882)
    );
    let mut reader =
        WavReader::new(File::open(rig.scene.dir.join(&asset.rel_path)).unwrap()).unwrap();
    assert_eq!(
        reader.spec(),
        WavSpec {
            channels: 2,
            sample_rate: NATIVE_RATE,
            format: SampleFormat::Float32,
            frames: 882,
        }
    );
    let mut actual = vec![0.0; 882 * 2];
    assert_eq!(reader.read_frames(&mut actual).unwrap(), 882);
    let expected: Vec<f32> = samples
        .chunks_exact(4)
        .skip(441)
        .chain(samples.chunks_exact(4).take(441))
        .flat_map(|frame| [frame[3], frame[1]])
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(reader.read_frames(&mut actual).unwrap(), 0);
    assert_eq!(rig.media(), ["Recording.wav"]);
    assert_eq!(lock(&rig.input).releases, 1);
    assert!(rig.studio.is_dirty());
    assert!(rig.studio.request(Request::Save).message.is_none());
    rig.until(|studio| !studio.jobs().saving);
    assert!(!rig.studio.is_dirty());
    let reopened = Studio::open_folder(&rig.scene.dir, Services::headless()).unwrap();
    assert_eq!(reopened.project(), rig.studio.project());
    assert_eq!(
        reopened.statuses(),
        &BTreeMap::from([(take.asset, AssetStatus::Ok)])
    );
    assert!(rig.studio.undo().changed);
    assert!(rig.studio.project().assets().is_empty());
    assert!(rig.studio.project().clips().is_empty());
    assert_eq!(rig.media(), ["Recording.wav"]);
    assert!(rig.studio.redo().changed);
    assert_eq!(rig.studio.project().clips()[&take.clip], clip);
}

#[test]
fn a_trimmed_recording_reopens_and_exports_pcm24_and_a_failed_export_keeps_it() {
    let mut rig = Rig::new();
    let kept_frames = 2_205;
    let input: Vec<_> = (0..2 * kept_frames)
        .flat_map(|frame| {
            let sample = if frame < kept_frames { 0.25 } else { -0.5 };
            [0.75, -sample, 0.75, sample]
        })
        .collect();
    rig.start(InputChannels::Stereo([3, 1]));
    let end = FIRST + 100 * MS;
    rig.clock.set(end);
    rig.input(FIRST, &input);
    rig.poll();
    rig.studio.stop_recording().unwrap();
    rig.input(end, &[0.0; 4]);
    let take = rig.result().unwrap();
    assert_eq!(
        (take.start, take.sample_rate, take.frames),
        (MARKER, NATIVE_RATE, 4_410)
    );

    let original = rig.studio.project().clips()[&take.clip];
    let mut ctx = studio_port::ctx();
    ctx.grid.adaptive = false;
    ctx.grid.step = 96;
    for (phase, tick, changed) in [
        (DragPhase::Begin, MARKER.0 + 192, false),
        (DragPhase::End, MARKER.0 + 96, true),
    ] {
        let action = editor_common::trim(
            take.clip,
            ClipEdge::End,
            phase,
            tick as f64,
            editor_common::NONE,
        );
        let applied = rig.studio.apply(action, ctx);
        assert_eq!((applied.changed, applied.message), (changed, None));
    }
    let edited = rig.studio.project().clips()[&take.clip];
    assert_eq!(
        (edited.start, edited.source_offset, edited.source_frames),
        (MARKER, 0, kept_frames)
    );
    assert!(rig.studio.perform(AppAction::Undo, ctx).changed);
    assert_eq!(rig.studio.project().clips()[&take.clip], original);
    assert!(rig.studio.perform(AppAction::Redo, ctx).changed);
    assert_eq!(rig.studio.project().clips()[&take.clip], edited);

    assert!(rig.studio.request(Request::Save).message.is_none());
    rig.until(|studio| !studio.jobs().saving);
    assert!(rig.studio.take_events().contains(&StudioEvent::Saved));
    assert!(!rig.studio.is_dirty());
    assert!(rig.studio.request(Request::Close).message.is_none());
    assert!(!rig.studio.is_open() && rig.studio.poll(rig.poll_time).exit);
    rig.studio = Studio::open_folder(&rig.scene.dir, Services::headless()).unwrap();
    assert_eq!(rig.studio.project().clips()[&take.clip], edited);
    assert_eq!(
        rig.studio.statuses().get(&take.asset),
        Some(&AssetStatus::Ok)
    );

    let output = rig.scene.dir.join("mix.wav");
    let request = ExportRequest {
        engine_rate: OUTPUT_RATE,
        rate: ExportRate::Current,
        ..export_job_common::request(output.clone())
    };
    let applied = rig.studio.start_export(request.clone());
    assert!(applied.message.is_none(), "{applied:?}");
    let events = rig.export_events();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    let (leading_frames, frames) = (24_000, 26_400);
    assert_eq!(
        (&summary.path, summary.rate, summary.frames),
        (&output, OUTPUT_RATE, frames as u64)
    );

    let bytes = fs::read(&output).unwrap();
    let mut reader = WavReader::new(Cursor::new(&bytes)).unwrap();
    assert_eq!(
        reader.spec(),
        WavSpec {
            channels: 2,
            sample_rate: OUTPUT_RATE,
            format: SampleFormat::Int24,
            frames: frames as u64,
        }
    );
    let mut decoded = vec![0.0; frames * 2];
    let mut read = 0;
    while read < frames {
        let count = reader.read_frames(&mut decoded[read * 2..]).unwrap();
        assert!(count > 0);
        read += count;
    }
    assert_eq!(reader.read_frames(&mut [0.0; 2]).unwrap(), 0);
    assert!(decoded[..leading_frames * 2]
        .iter()
        .all(|&sample| sample == 0.0));
    let middle = (leading_frames + 1_200) * 2;
    let (left, right) = (decoded[middle], decoded[middle + 1]);
    assert!(
        (0.1..0.4).contains(&left) && (-0.4..-0.1).contains(&right),
        "{left}, {right}"
    );

    let applied = rig.studio.start_export_with_asset_budget(request, 0);
    assert!(applied.message.is_none(), "{applied:?}");
    let events = rig.export_events();
    let [StudioEvent::ExportFailed(lines)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(
        lines.iter().any(|line| line.contains("0-byte asset cache")),
        "{lines:?}"
    );
    assert!(fs::read(&output).unwrap() == bytes);
    assert!(export_job_common::partials(&rig.scene.dir).is_empty());
}

#[test]
fn a_late_poll_and_output_callback_preserve_recording_placement_from_stop() {
    let mut rig = Rig::new();
    rig.start(InputChannels::Mono(0));
    rig.clock.set(FIRST + 30 * MS);
    rig.output.render(480).unwrap();
    rig.input(FIRST + 5 * MS, &[0.25; 441 * 4]);
    rig.poll();
    let status = rig.studio.recording_status().unwrap();
    assert_eq!(
        (status.start, status.frames),
        (Some(Tick(MARKER.0 + 9)), 441)
    );

    rig.studio.stop_recording().unwrap();
    rig.input(FIRST + 30 * MS, &[0.75; 4]);
    let take = rig.result().unwrap();
    assert_eq!((take.start, take.frames), (Tick(MARKER.0 + 9), 441));
}

#[test]
fn starts_while_playing_at_first_input_and_keeps_the_track_id_through_edits() {
    let mut rig = Rig::new();
    rig.studio.set_play_start(MARKER.0 as f64);
    rig.studio.perform(AppAction::PlayStop, studio_port::ctx());
    rig.output.render(480).unwrap();
    rig.clock.set(FIRST + 10 * MS);
    rig.studio
        .start_recording(
            rig.studio.generation(),
            rig.track,
            Rig::route(InputChannels::Mono(2)),
        )
        .unwrap();
    rig.output.render(480).unwrap();
    rig.clock.set(FIRST + 20 * MS);
    rig.input(FIRST + 20 * MS, &[0.1, 0.2, 0.3, 0.4]);
    assert!(
        rig.studio
            .commit(Command::RenameTrack {
                id: rig.track,
                name: "Renamed".to_owned()
            })
            .changed
    );
    rig.poll();
    rig.clock.set(FIRST + 21 * MS);
    rig.studio.stop_recording().unwrap();
    rig.input(FIRST + 21 * MS, &[0.1, 0.2, 0.3, 0.4]);
    let take = rig.result().unwrap();
    assert_eq!((take.start, take.frames), (Tick(MARKER.0 + 38), 1));
    assert_eq!(rig.studio.project().clips()[&take.clip].track, rig.track);
    assert_eq!(rig.studio.project().assets()[&take.asset].channels, 1);
    assert!(rig.studio.audio().unwrap().playing);
}

#[test]
fn aborts_invalid_selection_cancel_overflow_loss_and_stall_without_leaving_files() {
    let mut rig = Rig::new();
    let generation = rig.studio.generation();
    assert_eq!(
        rig.studio
            .start_recording(Generation(7), rig.track, Rig::route(InputChannels::Mono(0))),
        Err(RecordingError::TargetChanged)
    );
    assert_eq!(
        rig.studio.start_recording(
            generation,
            rig.track,
            Rig::route(InputChannels::Stereo([2, 2]))
        ),
        Err(RecordingError::InvalidInput)
    );
    lock(&rig.input).fail = Some(BackendError::Permission);
    assert!(matches!(
        rig.studio
            .start_recording(generation, rig.track, Rig::route(InputChannels::Mono(0))),
        Err(RecordingError::InputUnavailable(_))
    ));
    rig.assert_discarded();
    rig.start(InputChannels::Mono(1));
    assert!(rig.studio.cancel_recording());
    assert!(!rig.studio.cancel_recording());
    assert_eq!(rig.result(), Err(RecordingError::Cancelled));
    rig.assert_discarded();
    rig.start(InputChannels::Mono(1));
    rig.input(FIRST, &vec![0.5; (131_072 + 7) * 4]);
    assert_eq!(rig.result(), Err(RecordingError::DroppedFrames(7)));
    rig.assert_discarded();
    rig.start(InputChannels::Mono(1));
    rig.input(FIRST, &[0.4; 64]);
    rig.poll();
    assert!(
        matches!(rig.studio.recording_activity(), RecordingActivity::Active(status)
        if status.phase == RecordingPhase::Recording && status.frames > 0)
    );
    lock(&rig.input).running.as_ref().unwrap().1(BackendEvent::Lost);
    assert_eq!(
        rig.result(),
        Err(RecordingError::InputInterrupted(BackendEvent::Lost))
    );
    rig.assert_discarded();
    rig.start(InputChannels::Mono(1));
    rig.clock.advance(2_100 * MS);
    assert_eq!(rig.result(), Err(RecordingError::InputStalled));
    rig.assert_discarded();
}

#[test]
fn cancelling_finalization_keeps_polling_until_the_recording_is_discarded() {
    let mut rig = Rig::new();
    assert_eq!(rig.studio.recording_activity(), RecordingActivity::Idle);
    rig.start(InputChannels::Mono(0));
    assert!(
        matches!(rig.studio.recording_activity(), RecordingActivity::Active(status)
        if status.phase == RecordingPhase::Starting && status.track == rig.track)
    );
    rig.input(FIRST, &[0.2; 64]);
    rig.clock.set(FIRST + 10 * MS);
    assert!(rig
        .studio
        .perform(AppAction::PlayStop, studio_port::ctx())
        .message
        .is_none());
    rig.output.render(960).unwrap();
    rig.input(FIRST + 10 * MS, &[0.0; 64]);
    rig.poll();
    assert!(!rig.studio.audio().unwrap().playing);
    assert!(
        matches!(rig.studio.recording_activity(), RecordingActivity::Active(status)
        if status.phase == RecordingPhase::Finalizing)
    );

    assert!(rig.studio.cancel_recording());
    assert_eq!(
        rig.studio.recording_activity(),
        RecordingActivity::Discarding
    );
    assert!(rig.studio.wants_frame());
    rig.until(|studio| studio.recording_activity() == RecordingActivity::Idle);
    assert_eq!(rig.result(), Err(RecordingError::Cancelled));
    rig.assert_discarded();
}

fn phase_of(rig: &Rig) -> Option<RecordingPhase> {
    rig.studio.recording_status().map(|status| status.phase)
}

fn refused_during_the_take(rig: &mut Rig, phase: RecordingPhase) {
    assert_eq!(phase_of(rig), Some(phase));
    assert!(!rig.studio.can_restart_audio(), "{phase:?}");
    let answer = rig.studio.restart_audio();
    assert!(!answer.changed, "{phase:?}");
    let said = answer.message.expect("the refusal names the take");
    assert!(said.contains("not restarted"), "{said}");
    assert_eq!(phase_of(rig), Some(phase));
}

#[test]
fn restarting_the_audio_is_refused_at_every_stage_of_a_take_and_leaves_the_take_alone() {
    let mut rig = Rig::new();
    assert!(rig.studio.can_restart_audio());
    rig.start(InputChannels::Mono(0));
    let opened = rig.output.opens().len();
    refused_during_the_take(&mut rig, RecordingPhase::Starting);
    rig.input(FIRST, &[0.2; 64]);
    rig.clock.set(FIRST + 10 * MS);
    rig.studio.stop_recording().unwrap();
    refused_during_the_take(&mut rig, RecordingPhase::Stopping);
    rig.input(FIRST + 10 * MS, &[0.0; 64]);
    rig.poll();
    refused_during_the_take(&mut rig, RecordingPhase::Finalizing);
    assert!(rig.studio.cancel_recording());
    assert_eq!(
        rig.studio.recording_activity(),
        RecordingActivity::Discarding
    );
    assert!(!rig.studio.can_restart_audio());
    assert!(rig.studio.restart_audio().message.is_some());
    rig.until(|studio| studio.recording_activity() == RecordingActivity::Idle);
    assert!(rig.studio.can_restart_audio());
    assert_eq!(rig.result(), Err(RecordingError::Cancelled));
    rig.assert_discarded();
    assert_eq!(rig.output.opens().len(), opened);
}

#[test]
fn closing_waits_for_finalizing_recording_to_discard_its_media() {
    let mut rig = Rig::new();
    rig.start(InputChannels::Mono(0));
    rig.input(FIRST, &[0.2; 64]);
    rig.clock.set(FIRST + 10 * MS);
    rig.studio.stop_recording().unwrap();
    rig.input(FIRST + 10 * MS, &[0.0; 64]);
    rig.poll();
    assert_eq!(
        rig.studio.recording_status().unwrap().phase,
        RecordingPhase::Finalizing
    );

    assert!(rig.studio.request(Request::Close).message.is_none());
    let closing = rig.studio.poll(rig.poll_time);
    assert_eq!(
        rig.studio.recording_activity(),
        RecordingActivity::Discarding
    );
    assert!(closing.wants_frame && closing.wake_at.is_some());
    assert!(
        !closing.exit,
        "window can exit before its recording is discarded"
    );

    rig.until(|studio| studio.recording_activity() == RecordingActivity::Idle);
    assert!(rig.studio.poll(rig.poll_time).exit);
    assert_eq!(rig.result(), Err(RecordingError::TargetChanged));
    rig.assert_discarded();
}

#[test]
fn removed_track_or_replaced_project_cannot_receive_an_in_flight_take() {
    let mut rig = Rig::new();
    rig.start(InputChannels::Mono(0));
    rig.input(FIRST, &[0.1; 64]);
    assert!(rig.studio.remove_tracks(&[rig.track]).changed);
    assert!(rig.studio.undo().changed);
    assert_eq!(rig.result(), Err(RecordingError::TargetChanged));
    rig.assert_discarded();

    rig.start(InputChannels::Mono(0));
    rig.input(FIRST, &[0.1; 64]);
    rig.clock.set(FIRST + 10 * MS);
    rig.studio.stop_recording().unwrap();
    rig.input(FIRST + 10 * MS, &[0.0; 64]);
    rig.poll();
    assert_eq!(
        rig.studio.recording_status().unwrap().phase,
        RecordingPhase::Finalizing
    );
    let old_generation = rig.studio.generation();
    let other = Scene::new("capture-replacement");
    save_atomic(&rig.scene.project, project_file(&other.dir)).unwrap();
    assert!(rig
        .studio
        .request(Request::Open {
            folder: other.dir.clone()
        })
        .message
        .is_none());
    assert_eq!(
        rig.studio.recording_activity(),
        RecordingActivity::Discarding
    );
    rig.until(|studio| {
        studio.folder() == Some(other.dir.as_path())
            && studio.recording_activity() == RecordingActivity::Idle
    });
    assert_ne!(rig.studio.generation(), old_generation);
    assert_eq!(rig.result(), Err(RecordingError::TargetChanged));
    rig.assert_discarded();
}

#[test]
fn transport_loss_driver_release_empty_take_and_loop_drag_leave_no_recording() {
    let mut rig = Rig::new();
    rig.start(InputChannels::Mono(0));
    rig.input(FIRST, &[0.2; 64]);
    rig.output.emit(BackendEvent::Xrun);
    assert_eq!(rig.result(), Err(RecordingError::TransportChanged));
    rig.assert_discarded();

    rig.start(InputChannels::Mono(0));
    lock(&rig.input).running = None;
    assert_eq!(
        rig.result(),
        Err(RecordingError::InputInterrupted(BackendEvent::Lost))
    );
    rig.assert_discarded();

    rig.start(InputChannels::Mono(0));
    rig.clock.set(FIRST + 10 * MS);
    rig.studio.stop_recording().unwrap();
    rig.input(FIRST + 10 * MS, &[0.4; 4]);
    assert_eq!(rig.result(), Err(RecordingError::NoAudio));
    rig.assert_discarded();

    rig.studio
        .commit(Command::SetLoopRange(Some(playback_sim::range(0, 960))));
    rig.start(InputChannels::Mono(0));
    let toggled = rig
        .studio
        .perform(AppAction::ToggleLoop, studio_port::ctx());
    assert!(toggled.message.is_none());
    assert_eq!(rig.result(), Err(RecordingError::TransportChanged));
    rig.assert_discarded();
    assert_eq!(
        rig.studio.start_recording(
            rig.studio.generation(),
            rig.track,
            Rig::route(InputChannels::Mono(0))
        ),
        Err(RecordingError::LoopEnabled)
    );
}

#[test]
fn input_delivered_after_transport_stop_keeps_samples_captured_before_stop() {
    let mut rig = Rig::new();
    rig.start(InputChannels::Mono(0));
    rig.clock.set(FIRST + 10 * MS);
    rig.studio.perform(AppAction::PlayStop, studio_port::ctx());
    rig.output.render(960).unwrap();
    rig.input(FIRST - 10 * MS, &[0.25; 882 * 4]);
    let take = rig.result().unwrap();
    assert_eq!((take.start, take.frames), (MARKER, 441));
    assert!(!rig.studio.audio().unwrap().playing);
}
