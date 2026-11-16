#![allow(dead_code, unused_macros)]

use purloom_ui::views::ArrangementAction::{
    self as A, ClickClip, ClickEmpty, ClipDrag, Marquee, Trim,
};
use purloom_ui::views::{ClipEdge, DragPhase};
use purloom_ui::{Button, Event, Modifiers};

use crate::arrangement_rig::*;

pub const START: ClipEdge = ClipEdge::Start;
pub const FINISH: ClipEdge = ClipEdge::End;

macro_rules! play {
    ($harness:expr; $([$($event:expr),*] => [$($action:expr),*];)*) => {
        $(
            let events: &[purloom_ui::Event] = &[$($event),*];
            let wanted: &[purloom_ui::views::ArrangementAction] = &[$($action),*];
            let found = $harness.frame(events).actions;
            assert_eq!(&found[..], wanted, "{events:?}");
        )*
    };
}

macro_rules! action {
    ($name:ident($($field:ident: $ty:ty),*) => $variant:ident) => {
        pub fn $name($($field: $ty),*) -> A {
            $variant { $($field,)* modifiers: plain() }
        }
    };
}

action!(dr(clip: u64, phase: DragPhase, delta_ticks: f64, delta_rows: i32) => ClipDrag);
action!(tr(clip: u64, edge: ClipEdge, phase: DragPhase, tick: f64) => Trim);
action!(click(clip: u64) => ClickClip);
action!(empty_click(track: Option<usize>, tick: f64) => ClickEmpty);
action!(marquee(tick_from: f64, tick_to: f64, row_from: usize, row_to: usize) => Marquee);

pub fn plain() -> Modifiers {
    mods(0)
}

pub fn mods(bits: u8) -> Modifiers {
    Modifiers {
        shift: bits & 1 != 0,
        control: bits & 2 != 0,
        alt: bits & 4 != 0,
        meta: bits & 8 != 0,
    }
}

pub fn held(mut action: A, set: Modifiers) -> A {
    if let ClickClip { modifiers, .. }
    | ClickEmpty { modifiers, .. }
    | ClipDrag { modifiers, .. }
    | Trim { modifiers, .. }
    | Marquee { modifiers, .. } = &mut action
    {
        *modifiers = set;
    }
    action
}

pub fn press_with(x: f32, y: f32, modifiers: Modifiers) -> Event {
    Event::PointerPressed {
        at: at(x, y),
        modifiers,
    }
}

pub fn secondary(x: f32, y: f32) -> Event {
    Event::ButtonPressed {
        button: Button::Secondary,
        at: at(x, y),
        modifiers: plain(),
    }
}

pub fn board() -> Harness {
    Harness::new(view(4, vec![clip(1, 0, 100, 500), clip(2, 1, 100, 500)]))
}

pub fn dragging() -> Harness {
    let mut harness = board();
    play! { harness;
        [press(500.0, 70.0)] => [];
        [moved(530.0, 70.0)] => [dr(1, DragPhase::Begin, 30.0, 0)];
    }
    harness
}

pub fn settled(mut harness: Harness) {
    play! { harness;
        [] => [];
        [moved(560.0, 90.0), release(560.0, 90.0)] => [];
        [press(500.0, 70.0)] => [];
        [release(500.0, 70.0)] => [click(1)];
    }
}
