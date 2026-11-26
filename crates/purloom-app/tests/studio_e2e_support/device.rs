use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use purloom_app::studio::PlaybackFactory;
use purloom_app::{
    LaunchTiming, LauncherAction, LauncherState, LiveConfig, LivePlayback, MidiRouting,
    PlaybackPort, PlaybackStatus, PreviewOutput, PreviewPhase,
};
use purloom_audio_io::Pcm;
use purloom_core::{ChangeSet, LoopRange, Project, Tick, TrackId};
use purloom_engine::ManualClock;

use crate::playback_sim::sim::{Log, Sim, SimMidi};

pub const MS: u64 = 1_000_000;

#[derive(Clone)]
pub struct Device {
    pub live: Rc<RefCell<LivePlayback>>,
    pub sim: Sim,
    pub midi: SimMidi,
    pub clock: Arc<ManualClock>,
    pub changes: Rc<Cell<usize>>,
}

#[derive(Default)]
pub struct Made {
    count: Cell<usize>,
    last: RefCell<Option<Device>>,
}

impl Made {
    pub fn count(&self) -> usize {
        self.count.get()
    }

    pub fn last(&self) -> Option<Device> {
        self.last.borrow().clone()
    }

    fn record(&self, device: &Device) {
        self.count.set(self.count.get() + 1);
        *self.last.borrow_mut() = Some(device.clone());
    }
}

pub type Devices = Rc<Made>;

struct Port(Device);

impl PlaybackPort for Port {
    fn play_from(&mut self, tick: Tick) {
        self.0.live.borrow_mut().play_from(tick);
    }

    fn stop(&mut self) -> Tick {
        self.0.live.borrow_mut().stop()
    }

    fn seek(&mut self, tick: Tick) {
        self.0.live.borrow_mut().seek(tick);
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.0.live.borrow_mut().set_loop(range);
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        self.0.changes.set(self.0.changes.get() + 1);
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

    fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
        self.0.live.borrow().track_peaks()
    }

    fn launcher(&mut self, action: LauncherAction, timing: LaunchTiming) -> Result<(), String> {
        self.0.live.borrow_mut().launcher(action, timing)
    }

    fn launch_from(&mut self, action: LauncherAction, tick: Tick) -> Result<(), String> {
        self.0.live.borrow_mut().launch_from(action, tick)
    }

    fn launcher_state(&self, track: TrackId) -> LauncherState {
        self.0.live.borrow().launcher_state(track)
    }

    fn restart(&mut self) {
        self.0.live.borrow_mut().restart();
    }

    fn restart_pending(&self) -> bool {
        self.0.live.borrow().restart_pending()
    }

    fn arm_midi(&mut self, track: Option<TrackId>) {
        self.0.live.borrow_mut().arm_midi(track);
    }

    fn midi_routing(&self) -> MidiRouting {
        self.0.live.borrow().midi_routing()
    }

    fn preview_output(&mut self) -> Result<PreviewOutput, String> {
        self.0.live.borrow_mut().preview_output()
    }

    fn preview_start(
        &mut self,
        request: u64,
        output: PreviewOutput,
        pcm: Arc<Pcm>,
    ) -> Result<(), String> {
        self.0.live.borrow_mut().preview_start(request, output, pcm)
    }

    fn preview_stop(&mut self, request: u64) {
        self.0.live.borrow_mut().preview_stop(request);
    }

    fn preview_phase(&mut self, request: u64) -> PreviewPhase {
        self.0.live.borrow_mut().preview_phase(request)
    }

    fn set_preview_gain(&mut self, linear: f32) {
        self.0.live.borrow_mut().set_preview_gain(linear);
    }

    fn preview_played_frames(&self, request: u64, output: PreviewOutput) -> Option<u64> {
        self.0.live.borrow().preview_played_frames(request, output)
    }
}

pub fn factory(rate: u32, made: &Devices) -> PlaybackFactory {
    let made = Rc::clone(made);
    Box::new(
        move |folder: &Path, project: &Project| -> Box<dyn PlaybackPort> {
            let clock = Arc::new(ManualClock::new(0));
            let sim = Sim::new(Arc::clone(&clock), Log::default(), rate);
            let backend_sim = sim.clone();
            let backend = Box::new(move || Ok(backend_sim.backend()));
            let mut config = LiveConfig::new(backend, clock.clone(), folder.to_path_buf());
            let midi = SimMidi::new(Log::default());
            let midi_backend = midi.clone();
            config.midi = Box::new(move || Some(midi_backend.backend()));
            let live = Rc::new(RefCell::new(LivePlayback::start(config, project)));
            let changes = Rc::new(Cell::new(0));
            let device = Device {
                live,
                sim,
                midi,
                clock,
                changes,
            };
            made.record(&device);
            Box::new(Port(device))
        },
    )
}

impl Device {
    pub fn advance(&self, ns: u64) {
        self.clock.advance(ns);
    }

    pub fn render(&self, frames: usize) -> Vec<f32> {
        self.sim.render(frames).expect("a stream is open")
    }

    pub fn requests(&self) -> u64 {
        self.live.borrow().stats().requests
    }

    pub fn swaps(&self) -> u64 {
        self.live.borrow().stats().counters.swaps
    }

    pub fn rebuilds(&self) -> u64 {
        self.live.borrow().stats().counters.rebuilds
    }
}
