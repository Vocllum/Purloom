#![allow(dead_code)]

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::{Event, Modifiers, Scroll, TextSystem, Ui};

pub struct Rig {
    pub ui: Ui,
    pub commands: Vec<Command>,
    pub drawn: Vec<(Rect, Color)>,
    now: f64,
    place: fn(f32) -> Point,
}

impl Rig {
    pub fn new(place: fn(f32) -> Point) -> Self {
        Self {
            ui: Ui::new(TextSystem::bundled()),
            commands: Vec::new(),
            drawn: Vec::new(),
            now: 0.0,
            place,
        }
    }

    pub fn play<R>(&mut self, script: &str, widget: impl FnOnce(&mut Ui) -> R) -> R {
        if script.split_whitespace().any(|word| word == "capture") {
            self.ui.capture_lost();
        }
        let input = events(script, self.place);
        self.play_events(&input, widget)
    }

    pub fn play_events<R>(&mut self, input: &[Event], widget: impl FnOnce(&mut Ui) -> R) -> R {
        self.now += 0.1;
        self.ui.begin_frame(400, 400, self.now, input);
        let response = widget(&mut self.ui);
        let painted = |command: &Command| match command {
            Command::Rect { rect, color, .. } => Some((*rect, *color)),
            Command::Gradient { rect, top, .. } => Some((*rect, *top)),
            _ => None,
        };
        self.commands = self.ui.end_frame().commands().to_vec();
        self.drawn = self.commands.iter().filter_map(painted).collect();
        response
    }
}

fn events(script: &str, place: fn(f32) -> Point) -> Vec<Event> {
    let word = |word: &str| {
        let split = word
            .find(|c: char| c.is_ascii_digit() || c == '-' || c == '+')
            .unwrap_or(word.len());
        let (name, args) = word.split_at(split);
        let n: Vec<f32> = args
            .split('/')
            .filter_map(|part| part.parse().ok())
            .collect();
        let at = place(n.first().copied().unwrap_or(f32::NAN));
        let modifiers = Modifiers {
            shift: name.starts_with("shift"),
            ..Modifiers::default()
        };
        match name.trim_start_matches("shift") {
            "down" => Event::PointerPressed { at, modifiers },
            "move" | "nan" => Event::PointerMoved(at),
            "up" => Event::PointerReleased { at },
            "wheel" => Event::Wheel {
                at,
                dx: n[1],
                dy: n[2],
                modifiers,
            },
            "lose" => Event::Focus(false),
            other => panic!("unknown action {other}"),
        }
    };
    script
        .split_whitespace()
        .filter(|word| *word != "capture")
        .map(word)
        .collect()
}

pub fn scroll_at(offset: f32) -> Scroll {
    let mut scroll = Scroll::default();
    scroll.offset = offset;
    scroll
}
