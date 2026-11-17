#![allow(dead_code)]

pub mod device;
pub mod gestures;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::studio::{Polled, Services, Studio, StudioEvent};
use purloom_app::{Applied, PlaybackState, PlaybackStatus};
use purloom_audio_io::OutputFormat::{Pcm16, Pcm24};
use purloom_core::Project;

use crate::lifecycle_support::{wav, Temp};
use device::{factory, Device, Devices, MS};

pub const WATCHDOG: Duration = Duration::from_secs(120);
pub const RATES: [u32; 3] = [44_100, 48_000, 96_000];
pub const NO_PROJECT: &str = "no project is open";

pub struct Session {
    pub studio: Studio,
    pub devices: Devices,
    pub wakes: Arc<AtomicUsize>,
    pub temp: Temp,
    pub now: f64,
    pub trail: Vec<Project>,
}

pub fn stalled(what: &str) -> ! {
    let _ = writeln!(std::io::stderr(), "the studio stalled: {what}");
    std::process::exit(101);
}

pub type Wake = Arc<dyn Fn() + Send + Sync>;

impl Session {
    pub fn new(name: &str, device_rate: u32) -> Self {
        Self::build(name, device_rate, None, None)
    }

    pub fn open(folder: &Path, name: &str, device_rate: u32, wake: Option<Wake>) -> Self {
        Self::build(name, device_rate, wake, Some(folder))
    }

    fn build(name: &str, device_rate: u32, wake: Option<Wake>, folder: Option<&Path>) -> Self {
        let temp = Temp::new(name);
        let devices = Devices::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let mut services = Services::headless();
        services.wake = Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            if let Some(wake) = wake.as_ref() {
                wake();
            }
        });
        services.playback = Some(factory(device_rate, &devices));
        let studio = match folder {
            Some(folder) => Studio::open_folder(folder, services).unwrap(),
            None => Studio::empty(services),
        };
        Self {
            studio,
            devices,
            wakes,
            temp,
            now: 0.0,
            trail: Vec::new(),
        }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.temp.join(name)
    }

    pub fn device(&self) -> Device {
        self.devices.last().expect("a device")
    }

    pub fn poll(&mut self) -> Polled {
        self.now += 0.125;
        self.studio.poll(self.now)
    }

    pub fn until(&mut self, what: &str, done: impl Fn(&Studio) -> bool) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.poll();
            if done(&self.studio) {
                return;
            }
            if Instant::now() > deadline {
                stalled(what);
            }
            thread::yield_now();
        }
    }

    pub fn idle(&mut self) {
        self.until("the workers are idle", |studio| {
            let jobs = studio.jobs();
            !jobs.saving && !jobs.opening && jobs.importing == 0 && studio.pending_waveforms() == 0
        });
    }

    pub fn until_audio(&mut self, what: &str, done: impl Fn(&PlaybackStatus) -> bool) {
        self.until(what, |studio| studio.audio().is_some_and(&done));
    }

    pub fn status(&self) -> PlaybackStatus {
        self.studio.audio().cloned().expect("a polled status")
    }

    pub fn settle(&mut self) {
        let device = self.device();
        device.advance(60 * MS);
        self.until_audio("the plan is compiled", |status| {
            status.state == PlaybackState::Running && !status.compiling
        });
        device.render(512);
        self.until_audio("the plan is swapped", |status| !status.compiling);
    }

    pub fn until_exit(&mut self) {
        let deadline = Instant::now() + WATCHDOG;
        while !self.poll().exit {
            if Instant::now() > deadline {
                stalled("the studio exits");
            }
            thread::yield_now();
        }
    }

    pub fn events(&mut self) -> Vec<StudioEvent> {
        self.studio.take_events()
    }

    pub fn undone_and_redone(&mut self, what: &str, gesture: impl FnOnce(&mut Self) -> Applied) {
        let before = self.studio.project().snapshot();
        let depth = self.studio.history().undo_len();
        let applied = gesture(self);
        assert!(
            applied.changed && applied.message.is_none(),
            "{what}: {applied:?}"
        );
        assert_eq!(
            self.studio.history().undo_len(),
            depth + 1,
            "{what}: one step"
        );
        let after = self.studio.project().snapshot();
        assert!(self.studio.undo().changed, "{what}: undo");
        assert!(
            same_modulo_ids(&before, self.studio.project()),
            "{what}: undo"
        );
        assert_eq!(
            self.studio.project().next_id(),
            after.next_id(),
            "{what}: ids"
        );
        assert!(self.studio.redo().changed, "{what}: redo");
        assert_eq!(&after, self.studio.project(), "{what}: redo");
        self.trail.push(after);
    }
}

pub fn same_modulo_ids(left: &Project, right: &Project) -> bool {
    left.preferred_sample_rate() == right.preferred_sample_rate()
        && left.tempo_map() == right.tempo_map()
        && left.meter_map() == right.meter_map()
        && left.loop_range() == right.loop_range()
        && left.assets() == right.assets()
        && left.tracks() == right.tracks()
        && left.clips() == right.clips()
}

pub fn without_audio(events: Vec<StudioEvent>) -> Vec<StudioEvent> {
    let audio = |event: &StudioEvent| matches!(event, StudioEvent::AudioState(_));
    events.into_iter().filter(|event| !audio(event)).collect()
}

pub fn notices(events: &[StudioEvent]) -> Vec<&str> {
    let mut found = Vec::new();
    for event in events {
        if let StudioEvent::Notice { text, .. } = event {
            found.push(text.as_str());
        }
    }
    found
}

pub fn tone(path: &Path, frames: usize, rate: u32, seed: u64) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, wav(frames, 1, rate, Pcm16, seed)).unwrap();
    path.to_path_buf()
}

pub fn sources(dir: &Path) -> Vec<PathBuf> {
    fs::create_dir_all(dir).unwrap();
    let names = ["a.wav", "b.wav", "c.wav"];
    let formats = [Pcm16, Pcm24, Pcm16];
    let mut paths = Vec::new();
    for (seed, ((name, rate), format)) in names.into_iter().zip(RATES).zip(formats).enumerate() {
        let path = dir.join(name);
        fs::write(&path, wav(8 * rate as usize, 1, rate, format, seed as u64)).unwrap();
        paths.push(path);
    }
    paths
}

pub fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
