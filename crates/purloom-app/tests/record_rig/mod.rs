#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::lifecycle::project_file;
use purloom_app::studio::{RecordingActivity, RecordingPhase, Services, Studio};
use purloom_app::{
    BackendError, Content, DeviceListing, DeviceReport, EventSink, InputBackend, PlaybackState,
    RunningStream, Workbench,
};
use purloom_core::{save_atomic, TrackId};
use purloom_engine::{CaptureInput, Choice, DeviceCaps, ManualClock};
use purloom_gfx::Point;
use purloom_ui::{TextSystem, Ui};

use crate::lifecycle_support::Temp;
use crate::playback_sim::sim::{caps_at, lock, Sim};
use crate::playback_sim::{Scene, SimPlayback, MS};
use crate::studio_e2e_support::device::Devices;
use crate::window_rig::Window;

pub const INPUT: &str = "sim:capture";
pub const SECOND: &str = "sim:second";
pub const BROKEN: &str = "sim:broken";
pub const NATIVE_RATE: u32 = 44_100;
pub const OUTPUT_RATE: u32 = 48_000;
pub const FIRST: u64 = 200 * MS;
pub const MARKER: f64 = 960.0;
pub const RECORD_X: f32 = 188.0;
pub const DISCARD_X: f32 = 396.0;
pub const STOP_X: f32 = 148.0;
const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct InputState {
    pub running: Option<(CaptureInput, EventSink)>,
    pub starts: usize,
    pub releases: usize,
    pub lists: usize,
    pub fail: Option<BackendError>,
    pub listing: Option<DeviceListing>,
    pub opened: Vec<(String, u32, u16)>,
}

pub type Input = Arc<Mutex<InputState>>;

struct SimInput(Input);

pub fn input_caps() -> DeviceCaps {
    let mut caps = caps_at(NATIVE_RATE);
    caps.ranges[0].channels = 4;
    caps
}

fn device(
    id: &str,
    description: &str,
    is_default: bool,
    caps: Result<DeviceCaps, String>,
) -> DeviceReport {
    DeviceReport {
        id: id.to_owned(),
        description: description.to_owned(),
        is_default,
        default_config: None,
        caps,
    }
}

pub fn broken_device() -> DeviceReport {
    device(
        BROKEN,
        "Broken Interface",
        false,
        Err("no usable stream format".to_owned()),
    )
}

pub fn default_listing() -> DeviceListing {
    DeviceListing::Devices(vec![
        device(INPUT, "Sim Interface", true, Ok(input_caps())),
        broken_device(),
    ])
}

pub fn three_devices() -> DeviceListing {
    DeviceListing::Devices(vec![
        device(INPUT, "Sim Interface", true, Ok(input_caps())),
        device(SECOND, "Second Interface", false, Ok(input_caps())),
        broken_device(),
    ])
}

impl InputBackend for SimInput {
    fn devices(&mut self) -> DeviceListing {
        let mut state = lock(&self.0);
        state.lists += 1;
        state.listing.clone().unwrap_or_else(default_listing)
    }

    fn probe_input(&mut self, id: &str) -> Result<DeviceCaps, BackendError> {
        if id == INPUT || id == SECOND {
            Ok(input_caps())
        } else {
            Err(BackendError::DeviceMissing)
        }
    }

    fn open_input(
        &mut self,
        id: &str,
        choice: &Choice,
        input: CaptureInput,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        let mut state = lock(&self.0);
        if let Some(error) = state.fail.take() {
            return Err(error);
        }
        state
            .opened
            .push((id.to_owned(), choice.rate, choice.channels));
        assert!(state.running.replace((input, events)).is_none());
        state.starts += 1;
        Ok(Box::new(InputStream(Arc::clone(&self.0))))
    }
}

struct InputStream(Input);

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

pub fn frames_of_four(frames: usize) -> Vec<f32> {
    (0..frames)
        .flat_map(|frame| [0.5, -(frame as f32) / 4096.0, 0.25, frame as f32 / 4096.0])
        .collect()
}

pub struct Rig {
    pub window: Window,
    pub input: Input,
    pub output: Sim,
    pub clock: Arc<ManualClock>,
    pub scene: Scene,
    pub tracks: Vec<TrackId>,
}

impl Rig {
    pub fn new() -> Self {
        Self::with(|_| {})
    }

    pub fn without_input() -> Self {
        Self::with(|services| services.input = None)
    }

    pub fn with(configure: impl FnOnce(&mut Services)) -> Self {
        let mut scene = Scene::new("window-capture");
        let tracks: Vec<TrackId> = ["Guide", "Record here"]
            .into_iter()
            .map(|name| scene.project.add_track(name).unwrap())
            .collect();
        save_atomic(&scene.project, project_file(&scene.dir)).unwrap();
        let input: Input = Arc::new(Mutex::new(InputState::default()));
        let mut services = Services::headless();
        let device = Arc::clone(&input);
        services.input = Some(Box::new(move || {
            Ok(Box::new(SimInput(Arc::clone(&device))))
        }));
        configure(&mut services);
        let SimPlayback {
            live,
            clock,
            sim: output,
            ..
        } = SimPlayback::new(OUTPUT_RATE, &scene);
        let mut studio = Studio::open_folder(&scene.dir, services).unwrap();
        studio.attach_playback(Box::new(live));
        let window = Window {
            content: Content::Workbench(Box::new(Workbench::from_studio(studio))),
            ui: Ui::new(TextSystem::bundled()),
            devices: Devices::default(),
            now: 0.0,
            temp: Temp::new("window-capture"),
            scale: 1.0,
        };
        let mut rig = Self {
            window,
            input,
            output,
            clock,
            scene,
            tracks,
        };
        rig.clock.set(FIRST);
        rig.window.wb().set_play_start(MARKER);
        rig.until(|window| {
            window
                .wb()
                .studio()
                .audio()
                .is_some_and(|status| status.state == PlaybackState::Running)
        });
        rig
    }

    pub fn wb(&mut self) -> &mut Workbench {
        self.window.wb()
    }

    pub fn pump(&mut self) {
        for _ in 0..3 {
            self.window.poll();
        }
        self.window.frame(&[]);
    }

    pub fn until(&mut self, done: impl Fn(&mut Window) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(&mut self.window) {
            assert!(Instant::now() < deadline, "the window never got there");
            self.pump();
            thread::yield_now();
        }
    }

    pub fn poll_until_phase(&mut self, phase: RecordingPhase) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            self.window.poll();
            let activity = self.activity();
            if matches!(activity, RecordingActivity::Active(status) if status.phase == phase) {
                return;
            }
            assert!(
                Instant::now() < deadline && activity != RecordingActivity::Idle,
                "{activity:?}"
            );
            thread::yield_now();
        }
    }

    pub fn activity(&mut self) -> RecordingActivity {
        self.wb().studio().recording_activity()
    }

    pub fn idle(&mut self) -> bool {
        self.activity() == RecordingActivity::Idle
    }

    pub fn select(&mut self, row: usize) {
        self.window.select_track_row(row);
        self.window.frame(&[]);
    }

    fn transport_y(&mut self) -> f32 {
        let transport = self.window.layout().transport;
        transport.y + (transport.height - 1.0) / 2.0
    }

    pub fn transport_point(&mut self, x: f32) -> Point {
        let (left, y) = (self.window.layout().transport.x, self.transport_y());
        Point::new(left + x, y)
    }

    pub fn click_record(&mut self) {
        let at = self.transport_point(RECORD_X);
        self.window.click(at);
    }

    pub fn click_discard(&mut self) {
        let at = self.transport_point(DISCARD_X);
        self.window.click(at);
    }

    pub fn click_stop(&mut self) {
        let at = self.transport_point(STOP_X);
        self.window.click(at);
    }

    fn inspector_top(&mut self) -> f32 {
        self.window.layout().inspector.y + 36.0 + 12.0
    }

    fn inspector_field_x(&mut self) -> f32 {
        let layout = self.window.layout();
        layout.inspector.x + 12.0 + 68.0 + 40.0
    }

    pub fn inspector_device_field(&mut self) -> Point {
        let (x, top) = (self.inspector_field_x(), self.inspector_top());
        Point::new(x, top + 56.0 + 16.0 + 24.0 + 8.0 + 14.0)
    }

    pub fn inspector_channels_field(&mut self) -> Point {
        let (x, top) = (self.inspector_field_x(), self.inspector_top());
        Point::new(x, top + 56.0 + 16.0 + 24.0 + 8.0 + 28.0 + 8.0 + 14.0)
    }

    pub fn inspector_refresh_button(&mut self) -> Point {
        let layout = self.window.layout();
        let top = self.inspector_top();
        Point::new(
            layout.inspector.right() - 12.0 - 34.0,
            top + 56.0 + 16.0 + 12.0,
        )
    }

    pub fn popup_row(&mut self, field: Point, index: usize) -> Point {
        Point::new(field.x, field.y + 14.0 + 12.0 + 24.0 * index as f32)
    }

    pub fn open_start(&mut self, frames: usize) {
        self.output.render(480).unwrap();
        self.clock.set(FIRST + 10 * MS);
        self.feed(FIRST - 10 * MS, &frames_of_four(frames));
        self.pump();
    }

    pub fn feed(&self, at_ns: u64, samples: &[f32]) {
        let mut state = lock(&self.input);
        state
            .running
            .as_mut()
            .expect("an open input stream")
            .0
            .push(at_ns, samples, |value| value);
    }

    pub fn finish_capture(&mut self) {
        self.clock.set(FIRST + 20 * MS);
        self.output.render(960).unwrap();
        self.feed(FIRST + 10 * MS, &frames_of_four(882));
    }

    pub fn media(&self) -> Vec<String> {
        std::fs::read_dir(self.scene.dir.join("media"))
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn assert_nothing_kept(&mut self) {
        assert!(self.wb().project().assets().is_empty());
        assert!(self.wb().project().clips().is_empty());
        assert!(self.media().is_empty());
        let state = lock(&self.input);
        assert_eq!(state.starts, state.releases);
        assert!(state.running.is_none());
    }
}
