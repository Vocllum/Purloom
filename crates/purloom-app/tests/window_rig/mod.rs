#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use crate::lifecycle_support::{wav, Temp};
use crate::studio_e2e_support::device::{factory, Devices, MS};
use purloom_app::studio::{PlaybackFactory, Services};
use purloom_app::{Content, Dialog, Workbench};
use purloom_audio_io::OutputFormat;
use purloom_core::ClipId;
use purloom_gfx::{rasterize, Point};
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui};

pub const SIZE: (u32, u32) = (1_280, 720);
pub const WATCHDOG: Duration = Duration::from_secs(90);

pub fn primary() -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        meta: cfg!(target_os = "macos"),
        ..Modifiers::default()
    }
}

pub fn shifted() -> Modifiers {
    Modifiers {
        shift: true,
        ..primary()
    }
}

pub struct Window {
    pub content: Content,
    pub ui: Ui,
    pub devices: Devices,
    pub now: f64,
    pub temp: Temp,
}

impl Window {
    pub fn new(tag: &str) -> Self {
        let devices = Devices::default();
        let playback = factory(48_000, &devices);
        Self::with_playback(tag, devices, playback)
    }

    pub fn with_playback(tag: &str, devices: Devices, playback: PlaybackFactory) -> Self {
        let mut services = Services::headless();
        services.playback = Some(playback);
        let mut window = Self {
            content: Content::Workbench(Box::new(Workbench::blank(services))),
            ui: Ui::new(TextSystem::bundled()),
            devices,
            now: 0.0,
            temp: Temp::new(tag),
        };
        let start = window.temp.path().to_path_buf();
        window.wb().set_start_directory(start);
        window.frame(&[]);
        window
    }

    pub fn picture(&mut self, size: (u32, u32), scale: f32) -> Vec<u8> {
        self.now += 1.0 / 60.0;
        let scene = self.content.frame(&mut self.ui, size, scale, self.now, &[]);
        rasterize(&scene).unwrap().encode_png().unwrap()
    }

    pub fn wb(&mut self) -> &mut Workbench {
        match &mut self.content {
            Content::Workbench(workbench) => workbench,
            Content::DeviceChain(_) => panic!("expected the workbench"),
        }
    }

    pub fn frame(&mut self, events: &[Event]) {
        self.now += 1.0 / 60.0;
        let _ = self
            .content
            .frame(&mut self.ui, SIZE, 1.0, self.now, events);
    }

    pub fn poll(&mut self) -> bool {
        self.now += 0.05;
        self.content.poll(self.now).exit
    }

    pub fn tick(&mut self) {
        for _ in 0..3 {
            self.poll();
        }
    }

    pub fn settle(&mut self) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.poll();
            self.frame(&[]);
            let wb = self.wb();
            let jobs = wb.studio().jobs();
            let idle = !jobs.saving
                && !jobs.opening
                && jobs.importing == 0
                && jobs.export.is_none()
                && wb.pending_waveforms() == 0;
            if idle {
                return;
            }
            assert!(Instant::now() < deadline, "the window never went idle");
            thread::yield_now();
        }
    }

    pub fn key(&mut self, key: Key, modifiers: Modifiers) {
        let press = Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
        };
        self.frame(&[press]);
        if modifiers != Modifiers::default() {
            self.frame(&[Event::ModifiersChanged(Modifiers::default())]);
        }
    }

    pub fn plain(&mut self, key: Key) {
        self.key(key, Modifiers::default());
    }

    pub fn text(&mut self, text: &str) {
        self.frame(&[Event::Text(text.to_owned())]);
    }

    pub fn click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        let modifiers = Modifiers::default();
        self.frame(&[
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    pub fn double_click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        let modifiers = Modifiers::default();
        self.frame(&[
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    pub fn arrangement(&mut self) -> purloom_ui::views::ArrangementOutput {
        let frame = self.wb().last_frame().cloned().expect("a drawn frame");
        frame.arrangement.expect("the arrangement page")
    }

    pub fn clip_center(&mut self, id: ClipId) -> Point {
        let found = self.arrangement().clips;
        let (_, rect) = found
            .iter()
            .find(|(clip, _)| *clip == id.0)
            .expect("a visible clip");
        rect.center()
    }

    pub fn clip_ids(&mut self) -> Vec<ClipId> {
        let mut ids: Vec<ClipId> = self.wb().project().clips().keys().copied().collect();
        ids.sort();
        ids
    }

    pub fn menu_item(&mut self, title_x: f32, row_y: f32) {
        self.click(Point::new(title_x, 15.0));
        self.click(Point::new(48.0, row_y));
    }

    pub fn audio_ready(&mut self) {
        let device = self.devices.last().expect("a simulated device");
        device.advance(60 * MS);
        for _ in 0..400 {
            self.poll();
            self.frame(&[]);
            let status = self.wb().studio().audio().cloned();
            if status.is_some_and(|s| !s.compiling && s.rate.is_some()) {
                break;
            }
            thread::yield_now();
        }
        device.render(512);
        self.poll();
    }

    pub fn write_wavs(&self) -> Vec<PathBuf> {
        let rates = [44_100_u32, 48_000, 96_000];
        let mut files = Vec::new();
        for (index, rate) in rates.into_iter().enumerate() {
            let path = self.temp.join(format!("tone-{rate}.wav"));
            let frames = (rate as usize) * 2;
            fs::write(
                &path,
                wav(frames, 1, rate, OutputFormat::Pcm16, index as u64 + 1),
            )
            .unwrap();
            files.push(path);
        }
        files
    }

    pub fn create_project(&mut self, name: &str) {
        self.key(Key::N, primary());
        assert_eq!(self.wb().dialog(), Dialog::Chooser);
        self.text(name);
        self.plain(Key::Enter);
        self.settle();
        assert!(self.wb().studio().is_open());
    }

    pub fn import_three(&mut self) -> Vec<PathBuf> {
        let files = self.write_wavs();
        self.frame(&[Event::FilesDropped(files.clone())]);
        self.settle();
        files
    }
}

pub fn path_in(window: &Window, name: &str) -> PathBuf {
    window.temp.join(name)
}
