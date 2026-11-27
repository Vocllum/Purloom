#![allow(dead_code)]

use purloom_gfx::{Color, Command, Point, Rect, Scene};
use purloom_ui::theme::{
    TRACK_DRUMS, TRACK_GREEN, TRACK_GUITAR, TRACK_INSTRUMENTS, TRACK_RED, TRACK_TEAL,
    TRACK_TEXTURE, TRACK_VOCAL,
};
use purloom_ui::timeline::{MeterEntry, Viewport};
use purloom_ui::views::{
    ArrangementLayout, ArrangementOutput, ArrangementState, ArrangementView, ClipLook, ClipView,
    TrackView, WaveLook,
};
use purloom_ui::{Button, Event, Modifiers, TextSystem, Ui};

pub const AREA: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
pub const ROWS_X: f32 = 220.0;
pub const ROWS_Y: f32 = 38.0;
pub const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];
pub const WINDOWS: [(u32, u32); 4] = [(640, 400), (1280, 720), (1920, 1080), (3840, 2160)];
pub const PALETTE: [Color; 8] = [
    TRACK_DRUMS,
    TRACK_INSTRUMENTS,
    TRACK_GUITAR,
    TRACK_VOCAL,
    TRACK_TEXTURE,
    TRACK_TEAL,
    TRACK_GREEN,
    TRACK_RED,
];

pub fn track(index: usize) -> TrackView {
    TrackView {
        id: 100 + index as u64,
        name: format!("Track {}", index + 1),
        color: PALETTE[index % PALETTE.len()],
        selected: false,
        mute: false,
        solo: false,
        gain: 1.0,
        pan: 0.0,
    }
}

pub fn clip(id: u64, track: usize, start: i64, end: i64) -> ClipView {
    ClipView {
        id,
        track,
        start,
        end,
        name: format!("Clip {id}"),
        selected: false,
        look: ClipLook::Normal,
        wave: WaveLook::Absent,
        dimmed: false,
    }
}

pub fn view(tracks: usize, clips: Vec<ClipView>) -> ArrangementView {
    let meter = MeterEntry {
        start: 0,
        beats_per_bar: 4,
        beat_ticks: 960,
    };
    ArrangementView {
        tracks: (0..tracks).map(track).collect(),
        clips,
        viewport: Viewport {
            left: 0.0,
            scale: 1.0,
        },
        meters: vec![meter],
        grid_step: 0,
        playhead: None,
        play_start: 0,
        loop_range: None,
        loop_enabled: true,
        content_ticks: 1.0e6,
        ghosts: Vec::new(),
        guide: None,
        loop_preview: None,
    }
}

pub fn spread_clips(tracks: usize) -> Vec<ClipView> {
    let at = |id: i64| (40 + 300 * (id % 2), 300 + 350 * (id % 2));
    (0..tracks as i64 * 2)
        .map(|id| clip(id as u64, (id / 2) as usize, at(id).0, at(id).1))
        .collect()
}

pub struct Harness {
    pub ui: Ui,
    pub view: ArrangementView,
    pub state: ArrangementState,
    pub area: Rect,
    pub size: (u32, u32),
    now: f64,
}

impl Harness {
    pub fn new(view: ArrangementView) -> Self {
        Self::sized(view, 1280, 720, 1.0)
    }

    pub fn sized(view: ArrangementView, width: u32, height: u32, scale: f32) -> Self {
        let logical = |device: u32| (f64::from(device) / f64::from(scale) + 1.0e-6).floor() as u32;
        let size = (logical(width), logical(height));
        let mut ui = Ui::new(TextSystem::bundled());
        ui.set_scale(scale);
        let area = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
        let state = ArrangementState::default();
        let mut harness = Self {
            ui,
            view,
            state,
            area,
            size,
            now: 0.0,
        };
        harness.frame(&[]);
        harness
    }

    pub fn draw(&mut self, events: &[Event]) -> (ArrangementOutput, Scene) {
        self.now += 0.5;
        self.ui
            .begin_frame(self.size.0, self.size.1, self.now, events);
        let output = self.ui.arrangement(self.area, &self.view, &mut self.state);
        (output, self.ui.end_frame())
    }

    pub fn frame(&mut self, events: &[Event]) -> ArrangementOutput {
        self.draw(events).0
    }
}

pub fn at(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

pub fn moved(x: f32, y: f32) -> Event {
    Event::PointerMoved(at(x, y))
}

pub fn wheel(x: f32, y: f32, dx: f32, dy: f32, modifiers: Modifiers) -> Event {
    Event::Wheel {
        at: at(x, y),
        dx,
        dy,
        modifiers,
    }
}

pub fn scroll(rows: Rect, lines: f32) -> Event {
    wheel(rows.x + 5.0, rows.y + 5.0, 0.0, lines, Modifiers::default())
}

pub fn press(x: f32, y: f32) -> Event {
    Event::PointerPressed {
        at: at(x, y),
        modifiers: Modifiers::default(),
    }
}

pub fn release(x: f32, y: f32) -> Event {
    Event::PointerReleased { at: at(x, y) }
}

pub fn middle_press(x: f32, y: f32) -> Event {
    Event::ButtonPressed {
        button: Button::Middle,
        at: at(x, y),
        modifiers: Modifiers::default(),
    }
}

pub fn middle_release(x: f32, y: f32) -> Event {
    Event::ButtonReleased {
        button: Button::Middle,
        at: at(x, y),
    }
}

pub const fn keys(shift: bool, control: bool, alt: bool) -> Modifiers {
    Modifiers {
        shift,
        control,
        alt,
        meta: false,
    }
}

pub const PLAIN: Modifiers = keys(false, false, false);
pub const SHIFT: Modifiers = keys(true, false, false);
pub const ZOOM: Modifiers = keys(false, true, true);

pub fn rects(scene: &Scene, color: Color) -> Vec<Rect> {
    let rect = |command: &Command| match command {
        Command::Rect { rect, color: c, .. } if *c == color => Some(*rect),
        _ => None,
    };
    scene.commands().iter().filter_map(rect).collect()
}

pub fn glyphs_in(scene: &Scene, area: Rect) -> Vec<(i32, i32, i32, Color)> {
    let glyph = |command: &Command| match command {
        Command::Mask { x, y, mask, color } if area.contains(at(*x as f32, *y as f32)) => {
            Some((*x, *y, mask.width() as i32, *color))
        }
        _ => None,
    };
    scene.commands().iter().filter_map(glyph).collect()
}

pub fn finite(rect: Rect) -> bool {
    let sides = [rect.x, rect.y, rect.width, rect.height];
    sides.iter().all(|side| side.is_finite()) && rect.width >= 0.0 && rect.height >= 0.0
}

pub fn pieces(layout: &ArrangementLayout) -> [Rect; 7] {
    [
        layout.headers,
        layout.ruler,
        layout.loop_bar,
        layout.rows,
        layout.hbar,
        layout.vbar,
        layout.corner,
    ]
}
