use purloom_ui::{Event, Key, Modifiers};

use super::AppAction as A;

#[derive(Clone, Copy, Debug)]
pub struct Binding {
    pub key: Key,
    pub primary: bool,
    pub shift: Option<bool>,
    pub alt: bool,
    pub off_mac: bool,
    pub action: A,
}

const P: u8 = 1;
const S: u8 = 2;
const ALT: u8 = 4;
const ANY_SHIFT: u8 = 8;
const OFF_MAC: u8 = 16;

const fn row(key: Key, held: u8, action: A) -> Binding {
    Binding {
        key,
        primary: held & P != 0,
        shift: if held & ANY_SHIFT != 0 {
            None
        } else {
            Some(held & S != 0)
        },
        alt: held & ALT != 0,
        off_mac: held & OFF_MAC != 0,
        action,
    }
}

pub const BINDINGS: [Binding; 30] = [
    row(Key::Z, P, A::Undo),
    row(Key::Z, P | S, A::Redo),
    row(Key::Y, P | OFF_MAC, A::Redo),
    row(Key::A, P, A::SelectAll),
    row(Key::Escape, 0, A::Escape),
    row(Key::Delete, 0, A::DeleteSelection),
    row(Key::Backspace, 0, A::DeleteSelection),
    row(Key::D, P, A::DuplicateSelection),
    row(Key::E, P, A::SplitAtPlayStart),
    row(Key::Left, 0, A::SelectClipPrev { extend: false }),
    row(Key::Left, S, A::SelectClipPrev { extend: true }),
    row(Key::Right, 0, A::SelectClipNext { extend: false }),
    row(Key::Right, S, A::SelectClipNext { extend: true }),
    row(Key::Up, 0, A::SelectTrackAbove),
    row(Key::Down, 0, A::SelectTrackBelow),
    row(Key::Left, ALT, A::NudgeLeft { fine: false }),
    row(Key::Left, ALT | S, A::NudgeLeft { fine: true }),
    row(Key::Right, ALT, A::NudgeRight { fine: false }),
    row(Key::Right, ALT | S, A::NudgeRight { fine: true }),
    row(Key::Space, 0, A::PlayStop),
    row(Key::P, 0, A::PlayStop),
    row(Key::Home, 0, A::StopOrHome),
    row(Key::Plus, ANY_SHIFT, A::ZoomIn),
    row(Key::Minus, ANY_SHIFT, A::ZoomOut),
    row(Key::Comma, ANY_SHIFT, A::GridFiner),
    row(Key::Period, ANY_SHIFT, A::GridCoarser),
    row(Key::Slash, ANY_SHIFT, A::ToggleAdaptiveGrid),
    row(Key::N, P, A::NewProject),
    row(Key::O, P, A::OpenProject),
    row(Key::S, P, A::SaveProject),
];

impl Binding {
    fn matches(&self, key: Key, mac: bool, modifiers: Modifiers) -> bool {
        self.key == key
            && !(self.off_mac && mac)
            && !modifiers.primary_for(!mac)
            && modifiers.primary_for(mac) == self.primary
            && modifiers.alt == self.alt
            && self.shift.is_none_or(|shift| shift == modifiers.shift)
    }
}

pub fn resolve_for(mac: bool, key: Key, modifiers: Modifiers, text_focus: bool) -> Option<A> {
    if text_focus {
        return None;
    }
    let found = BINDINGS
        .iter()
        .find(|binding| binding.matches(key, mac, modifiers));
    found.map(|binding| binding.action)
}

pub fn resolve(key: Key, modifiers: Modifiers, text_focus: bool) -> Option<A> {
    resolve_for(cfg!(target_os = "macos"), key, modifiers, text_focus)
}

pub fn key_actions(events: &[Event], text_focus: bool) -> impl Iterator<Item = A> + '_ {
    events.iter().filter_map(move |event| match event {
        Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
        } => resolve(*key, *modifiers, text_focus).filter(|action| !*repeat || action.repeats()),
        _ => None,
    })
}
