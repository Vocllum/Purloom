use purloom_gfx::Point;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
}

/// Primary-button pointer input and modifier changes in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    PointerMoved(Point),
    PointerPressed {
        at: Point,
        modifiers: Modifiers,
    },
    PointerReleased {
        at: Point,
    },
    /// Positive lines scroll up, away from the user.
    Wheel {
        at: Point,
        lines: f32,
        modifiers: Modifiers,
    },
    ModifiersChanged(Modifiers),
    PointerLeft,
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
