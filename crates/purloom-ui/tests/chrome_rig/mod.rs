#![allow(dead_code)]

use purloom_gfx::{Point, Scene};
use purloom_ui::timeline::Viewport;
use purloom_ui::views::{AudioView, WaveLook};
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui};

static ABSENT: WaveLook = WaveLook::Absent;

pub const SIZE: (u32, u32) = (1280, 720);

pub struct Rig {
    pub ui: Ui,
    pub size: (u32, u32),
    now: f64,
}

impl Rig {
    pub fn new() -> Self {
        Self::sized(SIZE)
    }

    pub fn sized(size: (u32, u32)) -> Self {
        Self {
            ui: Ui::new(TextSystem::bundled()),
            size,
            now: 0.0,
        }
    }

    pub fn frame<R>(&mut self, events: &[Event], draw: impl FnOnce(&mut Ui) -> R) -> (R, Scene) {
        self.now += 0.016;
        self.ui
            .begin_frame(self.size.0, self.size.1, self.now, events);
        let result = draw(&mut self.ui);
        (result, self.ui.end_frame())
    }

    pub fn hover<R>(&mut self, at: Point, mut draw: impl FnMut(&mut Ui) -> R) -> R {
        self.frame(&[Event::PointerMoved(at)], &mut draw).0
    }

    pub fn click<R>(&mut self, at: Point, mut draw: impl FnMut(&mut Ui) -> R) -> R {
        self.hover(at, &mut draw);
        let modifiers = Modifiers::default();
        let events = [
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ];
        self.frame(&events, &mut draw).0
    }

    pub fn double_click<R>(&mut self, at: Point, mut draw: impl FnMut(&mut Ui) -> R) -> Vec<R> {
        self.hover(at, &mut draw);
        let modifiers = Modifiers::default();
        let tap = [
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ];
        let first = self.frame(&tap, &mut draw).0;
        let second = self.frame(&tap, &mut draw).0;
        vec![first, second]
    }

    pub fn key<R>(&mut self, key: Key, mut draw: impl FnMut(&mut Ui) -> R) -> R {
        self.frame(&[press(key)], &mut draw).0
    }

    pub fn text<R>(&mut self, text: &str, mut draw: impl FnMut(&mut Ui) -> R) -> R {
        self.frame(&[Event::Text(text.to_owned())], &mut draw).0
    }

    pub fn idle<R>(&mut self, mut draw: impl FnMut(&mut Ui) -> R) -> R {
        self.frame(&[], &mut draw).0
    }
}

pub fn press(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

pub fn at(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

pub fn audio_view<'a>(
    facts: &'a [(String, String)],
    wave: &'a WaveLook,
    missing: bool,
) -> AudioView<'a> {
    AudioView {
        facts,
        wave,
        lead: &ABSENT,
        tail: &ABSENT,
        missing,
        clip: (0, 3_840),
        preview: None,
        guide: None,
        viewport: Viewport {
            left: 0.0,
            scale: 0.2,
        },
        content_ticks: 7_680.0,
        meters: &[],
        grid_step: 480,
        play_start: 0,
        playhead: None,
        color: purloom_ui::theme::TRACK_DRUMS,
        can_split: false,
    }
}
