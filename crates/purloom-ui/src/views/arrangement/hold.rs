use purloom_gfx::{Point, Rect};

use crate::theme::DRAG_THRESHOLD_PX;
use crate::{Button, Event, Interaction};

use super::gesture::{finite, travel};

pub(super) enum Step {
    Press(Point),
    Hold(Option<Point>),
    Release(Option<Point>),
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Held {
    pub at: Point,
    pub seen: Point,
    pub began: bool,
}

impl Held {
    pub fn new(at: Point) -> Self {
        Self {
            at,
            seen: at,
            began: false,
        }
    }

    pub fn follow(&mut self, to: Option<Point>) -> Point {
        let at = to.unwrap_or(self.seen);
        self.seen = at;
        self.began = self.began || travel(self.at, at) >= f64::from(DRAG_THRESHOLD_PX);
        at
    }
}

#[derive(Default)]
pub(super) struct Taps {
    first: Option<Point>,
    press: Option<Point>,
    release: Option<Point>,
    pub menu: Option<Point>,
}

impl Taps {
    pub fn scan(events: &[Event], area: Rect) -> Self {
        let mut taps = Self::default();
        let inside = |at: &Point| finite(*at).filter(|at| area.contains(*at));
        for event in events {
            match event {
                Event::PointerPressed { at, .. }
                | Event::ButtonPressed {
                    button: Button::Primary,
                    at,
                    ..
                } => {
                    if let Some(at) = inside(at) {
                        taps.press = Some(at);
                        taps.release = None;
                    }
                }
                Event::PointerReleased { at }
                | Event::ButtonReleased {
                    button: Button::Primary,
                    at,
                } => {
                    if let Some(at) = finite(*at) {
                        taps.first = taps.first.or(Some(at));
                        if taps.press.is_some() {
                            taps.release = taps.release.or(Some(at));
                        }
                    }
                }
                Event::ButtonPressed {
                    button: Button::Secondary,
                    at,
                    ..
                } => taps.menu = inside(at).or(taps.menu),
                _ => {}
            }
        }
        taps
    }
}

pub(super) fn drive<P>(
    slot: &mut Option<P>,
    touch: &Interaction,
    pointer: Option<Point>,
    taps: &Taps,
    mut apply: impl FnMut(Option<P>, Step) -> Option<P>,
) {
    let mut held = slot.take();
    if held.is_some() {
        let step = if touch.active && !touch.pressed {
            Step::Hold(pointer)
        } else if touch.released {
            Step::Release(taps.first.or(pointer))
        } else {
            Step::Cancel
        };
        held = apply(held, step);
    }
    if touch.pressed {
        let at = taps.press.or(pointer).unwrap_or_default();
        held = apply(None, Step::Press(at));
        if held.is_some() {
            held = if touch.active {
                apply(held, Step::Hold(pointer))
            } else if touch.released {
                apply(held, Step::Release(taps.release.or(pointer)))
            } else {
                None
            };
        }
    }
    *slot = held;
}
