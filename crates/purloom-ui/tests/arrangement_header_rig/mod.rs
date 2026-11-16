#![allow(dead_code, unused_macros)]

use purloom_ui::timeline::Viewport;
use purloom_ui::views::ArrangementAction::{self as A, ClickTrack};
use purloom_ui::views::ControlPhase as C;
use purloom_ui::views::DragPhase as D;
use purloom_ui::views::LoopGrab as G;
use purloom_ui::{Button, Event, Modifiers};

use crate::arrangement_rig::*;

pub type Spot = (f32, f32);

pub fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.0e-9 * a.abs().max(b.abs()).max(1.0)
}

pub const RULER: f32 = 10.0;
pub const BAR: f32 = 33.0;
pub const BACK: Spot = (6.0, 57.0);
pub const NAME: Spot = (60.0, 57.0);
pub const MUTE: Spot = (148.0, 57.0);
pub const SOLO: Spot = (192.0, 57.0);
pub const GAIN: Spot = (40.0, 89.0);
pub const PAN: Spot = (140.0, 89.0);

#[rustfmt::skip]
pub fn close(note: &dyn std::fmt::Debug, found: &[A], wanted: &[A]) {
    let text = |action: &A| match *action {
        A::SetGain { track, gain, phase } => format!("gain {track} {phase:?} {gain:.4}"),
        A::SetPan { track, pan, phase } => format!("pan {track} {phase:?} {pan:.4}"),
        other => format!("{other:?}"),
    };
    let (found, wanted): (Vec<_>, Vec<_>) = (found.iter().map(text).collect(), wanted.iter().map(text).collect());
    assert_eq!(found, wanted, "{note:?}");
}

#[rustfmt::skip]
pub fn feed(harness: &mut Harness, found: &[A]) {
    for action in found {
        match *action {
            A::SetGain { track, gain, .. } => if let Some(t) = harness.view.tracks.get_mut(track) { t.gain = gain },
            A::SetPan { track, pan, .. } => if let Some(t) = harness.view.tracks.get_mut(track) { t.pan = pan },
            _ => {}
        }
    }
}

#[rustfmt::skip]
pub fn frame_at(harness: &mut Harness, now: f64, events: &[Event]) -> Vec<A> {
    let (width, height) = harness.size;
    harness.ui.begin_frame(width, height, now, events);
    let output = harness.ui.arrangement(harness.area, &harness.view, &mut harness.state);
    harness.ui.end_frame();
    feed(harness, &output.actions);
    output.actions
}

macro_rules! play {
    ($harness:expr; $([$($event:expr),*] => [$($action:expr),*];)*) => {
        $(
            let events: &[Event] = &[$($event),*];
            let found = $harness.frame(events).actions;
            close(&events, &found, &[$($action),*]);
            feed(&mut $harness, &found);
        )*
    };
}

macro_rules! at {
    ($harness:expr, $now:expr; [$($event:expr),*] => [$($action:expr),*]) => {{
        let events: &[Event] = &[$($event),*];
        close(&events, &frame_at(&mut $harness, $now, events), &[$($action),*]);
    }};
}

#[rustfmt::skip] pub fn down(spot: Spot) -> Event { press(spot.0, spot.1) }
#[rustfmt::skip] pub fn up(spot: Spot) -> Event { release(spot.0, spot.1) }
#[rustfmt::skip] pub fn go(spot: Spot) -> Event { moved(spot.0, spot.1) }
#[rustfmt::skip] pub fn row(spot: Spot, row: usize) -> Spot { (spot.0, spot.1 + 72.0 * row as f32) }
#[rustfmt::skip] pub fn side(spot: Spot, dx: f32) -> Spot { (spot.0 + dx, spot.1) }
#[rustfmt::skip] pub fn press_with(spot: Spot, modifiers: Modifiers) -> Event { Event::PointerPressed { at: at(spot.0, spot.1), modifiers } }
#[rustfmt::skip] pub fn menu_down(spot: Spot) -> Event { Event::ButtonPressed { button: Button::Secondary, at: at(spot.0, spot.1), modifiers: PLAIN } }
#[rustfmt::skip] pub fn menu_up(spot: Spot) -> Event { Event::ButtonReleased { button: Button::Secondary, at: at(spot.0, spot.1) } }
#[rustfmt::skip] pub fn lp(grab: G, phase: D, from_tick: f64, to_tick: f64) -> A { A::Loop { grab, phase, from_tick, to_tick, modifiers: PLAIN } }
#[rustfmt::skip] pub fn gain(track: usize, gain: f32, phase: C) -> A { A::SetGain { track, gain, phase } }
#[rustfmt::skip] pub fn pan(track: usize, pan: f32, phase: C) -> A { A::SetPan { track, pan, phase } }
#[rustfmt::skip] pub fn click_track(track: usize) -> A { ClickTrack { track, modifiers: PLAIN } }

#[rustfmt::skip]
pub fn unseen(harness: &mut Harness, now: f64, events: &[Event]) {
    let (width, height) = harness.size;
    harness.ui.begin_frame(width, height, now, events);
    harness.ui.end_frame();
}

#[rustfmt::skip]
pub fn ruled(scale: f64, left: f64) -> Harness {
    let mut data = view(2, Vec::new());
    data.viewport = Viewport { left, scale };
    Harness::new(data)
}

#[rustfmt::skip]
pub fn play_start(found: &[A]) -> f64 {
    let [A::SetPlayStart { tick }] = found[..] else { panic!("{found:?}") };
    tick
}

#[rustfmt::skip]
pub fn looped(range: Option<(i64, i64)>, scale: f64) -> Harness {
    let mut data = view(2, Vec::new());
    data.loop_range = range;
    data.viewport.scale = scale;
    Harness::new(data)
}

#[rustfmt::skip]
pub fn the_loop(found: &[A]) -> (G, D, f64, f64) {
    let [A::Loop { grab, phase, from_tick, to_tick, .. }] = found[..] else { panic!("{found:?}") };
    (grab, phase, from_tick, to_tick)
}

#[rustfmt::skip]
pub fn headed(tracks: usize) -> Harness {
    Harness::new(view(tracks, Vec::new()))
}

#[rustfmt::skip]
pub const KEYS: [Modifiers; 4] = [
    Modifiers { control: true, ..PLAIN },
    Modifiers { alt: true, ..PLAIN },
    Modifiers { meta: true, ..PLAIN },
    Modifiers { shift: true, control: true, alt: true, meta: true },
];
