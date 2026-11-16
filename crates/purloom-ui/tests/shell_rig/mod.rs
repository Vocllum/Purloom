#![allow(dead_code)]

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::theme::{RADIUS_PANEL, SURFACE_RAISED};
use purloom_ui::{Button, Event, Key, MenuItem, Modifiers, TextSystem, Ui};

use crate::common::SplitMix64;

pub struct Rig {
    pub ui: Ui,
    pub now: f64,
    pub size: (u32, u32),
    pub commands: Vec<Command>,
}

impl Rig {
    pub fn new(size: (u32, u32)) -> Self {
        let ui = Ui::new(TextSystem::bundled());
        Self {
            ui,
            now: 0.0,
            size,
            commands: Vec::new(),
        }
    }

    pub fn frame<T>(&mut self, events: &[Event], draw: impl FnOnce(&mut Ui) -> T) -> T {
        self.frame_at(self.now + 1.0, events, draw)
    }

    pub fn frame_at<T>(
        &mut self,
        now: f64,
        events: &[Event],
        draw: impl FnOnce(&mut Ui) -> T,
    ) -> T {
        self.now = now;
        self.ui.begin_frame(self.size.0, self.size.1, now, events);
        let result = draw(&mut self.ui);
        self.commands = self.ui.end_frame().commands().to_vec();
        result
    }

    pub fn popups(&self) -> Vec<Rect> {
        let panel = |command: &Command| match command {
            Command::Rect {
                rect,
                radius,
                color,
            } if *color == SURFACE_RAISED && *radius == RADIUS_PANEL => Some(*rect),
            _ => None,
        };
        self.commands.iter().filter_map(panel).collect()
    }
}

pub fn p(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

pub fn r(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::new(x, y, width, height)
}

pub fn fill(rect: Rect, radius: f32, color: Color) -> Command {
    Command::Rect {
        rect,
        radius,
        color,
    }
}

pub fn paints(commands: &[Command], want: Color) -> bool {
    let tint = |c: &Command| match c {
        Command::Rect { color, .. } | Command::Mask { color, .. } => *color == want,
        _ => false,
    };
    commands.iter().any(tint)
}

pub fn numbers(text: &str) -> Vec<f32> {
    text.split_whitespace()
        .map(|word| word.parse().unwrap())
        .collect()
}

pub fn finite(command: &Command) -> bool {
    let text = match command {
        Command::Mask { color, .. } => format!("{color:?}"),
        other => format!("{other:?}"),
    };
    !text.contains("NaN") && !text.contains("inf")
}

pub fn menu_items(spec: &[&str]) -> Vec<MenuItem> {
    spec.iter()
        .map(|text| {
            let separator_after = text.ends_with('|');
            let text = text.trim_end_matches('|');
            let (text, shortcut) = match text.split_once('@') {
                Some((label, keys)) => (label, Some(keys.to_owned())),
                None => (text, None),
            };
            let checked = match text.chars().next() {
                Some('*') => Some(true),
                Some('~') => Some(false),
                _ => None,
            };
            let label = text.trim_start_matches(['-', '*', '~']).to_owned();
            let enabled = !text.starts_with('-');
            MenuItem {
                label,
                shortcut,
                enabled,
                checked,
                separator_after,
            }
        })
        .collect()
}

fn named_key(word: &str) -> Event {
    let key = match word.trim_end_matches(['~', '^']) {
        "Down" => Key::Down,
        "Up" => Key::Up,
        "Home" => Key::Home,
        "End" => Key::End,
        "Enter" => Key::Enter,
        "Space" => Key::Space,
        "Escape" => Key::Escape,
        "Tab" => Key::Tab,
        "Left" => Key::Left,
        "A" => Key::A,
        other => panic!("unknown word {other}"),
    };
    let (pressed, repeat, modifiers) = (
        !word.ends_with('^'),
        word.ends_with('~'),
        Modifiers::default(),
    );
    Event::Key {
        key,
        pressed,
        repeat,
        modifiers,
    }
}

pub fn script(text: &str, place: &dyn Fn(&str) -> Point) -> Vec<Vec<Event>> {
    let button = |button, at| Event::ButtonPressed {
        button,
        at,
        modifiers: Modifiers::default(),
    };
    let words = |frame: &str| -> Vec<Event> {
        let mut events = Vec::new();
        for word in frame.split_whitespace() {
            let (name, spot) = word.split_once('@').unwrap_or((word, ""));
            let at = match spot.split_once(',') {
                Some((x, y)) => p(x.parse().unwrap(), y.parse().unwrap()),
                None if spot.is_empty() => p(0., 0.),
                None => place(spot),
            };
            events.extend(match name {
                "move" => vec![Event::PointerMoved(at)],
                "down" => vec![button(Button::Primary, at)],
                "up" => vec![Event::PointerReleased { at }],
                "click" => vec![button(Button::Primary, at), Event::PointerReleased { at }],
                "rdown" => vec![button(Button::Secondary, at)],
                "mdown" => vec![button(Button::Middle, at)],
                "wheel" => vec![Event::Wheel {
                    at,
                    dx: 0.,
                    dy: 1.,
                    modifiers: Modifiers::default(),
                }],
                "blur" => vec![Event::Focus(false)],
                other => vec![named_key(other)],
            });
        }
        events
    };
    text.split('|').map(words).collect()
}

fn coordinate(random: &mut SplitMix64, extent: u32) -> String {
    match random.below(12) {
        0 => "NaN".to_owned(),
        1 => "inf".to_owned(),
        2 => "-inf".to_owned(),
        3 => "1e12".to_owned(),
        4 => "-400".to_owned(),
        _ => (random.below(extent.min(4000) as usize + 60) as i64 - 30).to_string(),
    }
}

pub fn random_events(random: &mut SplitMix64, size: (u32, u32)) -> Vec<Event> {
    let words = [
        "move", "move", "move", "down", "up", "rdown", "wheel", "Down", "Up", "Home", "End",
        "Enter", "Space", "Escape", "Escape~", "Down~", "Enter^", "A", "blur",
    ];
    let mut text = String::new();
    for _ in 0..random.below(6) {
        let word = words[random.below(words.len())];
        let (x, y) = (coordinate(random, size.0), coordinate(random, size.1));
        text += &format!("{word}@{x},{y} ");
    }
    script(&text, &|_| p(0., 0.)).remove(0)
}

pub fn random_size(random: &mut SplitMix64, round: usize) -> (u32, u32) {
    match round % 10 {
        9 => (u32::MAX, u32::MAX),
        _ => (random.below(2001) as u32, random.below(2001) as u32),
    }
}
