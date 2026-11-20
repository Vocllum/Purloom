use std::path::PathBuf;

use purloom_gfx::Point;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    /// Control on Windows and Linux, Meta (Cmd) on macOS.
    pub fn primary(self) -> bool {
        self.primary_for(cfg!(target_os = "macos"))
    }

    pub fn primary_for(self, mac: bool) -> bool {
        if mac {
            self.meta
        } else {
            self.control
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Primary,
    Secondary,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Space,
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Comma,
    Period,
    Slash,
    Plus,
    Minus,
    /// Platform key code of a key without a variant.
    Other(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeEvent {
    Enabled,
    /// `cursor` is the byte range of the caret or selection inside `text`.
    Preedit {
        text: String,
        cursor: Option<(usize, usize)>,
    },
    Commit(String),
    Disabled,
}

/// Positions are in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    PointerMoved(Point),
    PointerPressed {
        at: Point,
        modifiers: Modifiers,
    },
    PointerReleased {
        at: Point,
    },
    ButtonPressed {
        button: Button,
        at: Point,
        modifiers: Modifiers,
    },
    ButtonReleased {
        button: Button,
        at: Point,
    },
    /// In lines; positive `dx` moves the content right and positive `dy` moves it down.
    Wheel {
        at: Point,
        dx: f32,
        dy: f32,
        modifiers: Modifiers,
    },
    ModifiersChanged(Modifiers),
    PointerLeft,
    Key {
        key: Key,
        pressed: bool,
        repeat: bool,
        modifiers: Modifiers,
    },
    /// Committed text, not preedit.
    Text(String),
    Ime(ImeEvent),
    Focus(bool),
    FilesHovered(Vec<PathBuf>),
    FilesDropped(Vec<PathBuf>),
    FilesCancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WidgetId(u64);

impl WidgetId {
    pub const fn new(name: &str) -> Self {
        Self(fnv1a(0xcbf2_9ce4_8422_2325, name.as_bytes()))
    }

    pub const fn child(self, index: u64) -> Self {
        Self(fnv1a(self.0, &index.to_le_bytes()))
    }
}

const fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    let mut index = 0;
    while index < bytes.len() {
        hash ^= bytes[index] as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        index += 1;
    }
    hash
}

pub fn frame_chunks(events: &[Event], limit: usize) -> (Vec<&[Event]>, &[Event]) {
    let limit = limit.max(1);
    let mut chunks = Vec::new();
    let mut start = 0;
    for (index, event) in events.iter().enumerate() {
        let closes = matches!(
            event,
            Event::Key { pressed: true, .. }
                | Event::PointerReleased { .. }
                | Event::ButtonReleased { .. }
        );
        if closes {
            chunks.push(&events[start..=index]);
            start = index + 1;
            if chunks.len() == limit {
                return (chunks, &events[start..]);
            }
        }
    }
    if start < events.len() || chunks.is_empty() {
        chunks.push(&events[start..]);
    }
    (chunks, &[])
}
