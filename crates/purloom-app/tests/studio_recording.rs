mod editor_common;
mod playback_sim;
mod studio_port;
mod workbench_common;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use playback_sim::sim::{caps_at, lock, Sim};
use playback_sim::{Scene, SimPlayback, MS};
use purloom_app::lifecycle::{project_file, Generation};
use purloom_app::studio::{
    InputChannels, InputRoute, RecordedClip, RecordingError, RecordingPhase, Request, Services,
    Studio, StudioEvent,
};
use purloom_app::{
    AppAction, BackendError, BackendEvent, DeviceListing, EventSink, InputBackend, PlaybackState,
    RunningStream,
};
use purloom_audio_io::{SampleFormat, WavReader, WavSpec};
use purloom_core::{save_atomic, AssetStatus, Command, Tick, TrackId};
use purloom_engine::{CaptureInput, Choice, DeviceCaps, ManualClock};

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
        DeviceListing::Devices(Vec::new())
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
fn recording_falls_back_from_an_unwritable_device_default_rate() {
    let mut rig = Rig::new();
    let mut caps = input_caps();
    caps.default_rate = Some(384_000);
    caps.ranges.push(purloom_engine::CapRange {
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
    let other = Scene::new("capture-replacement");
    save_atomic(&rig.scene.project, project_file(&other.dir)).unwrap();
    assert!(rig
        .studio
        .request(Request::Open {
            folder: other.dir.clone()
        })
        .message
        .is_none());
    assert_eq!(rig.result(), Err(RecordingError::TargetChanged));
    rig.until(|studio| studio.folder() == Some(other.dir.as_path()));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !rig.media().is_empty() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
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
