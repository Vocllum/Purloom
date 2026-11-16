use purloom_gfx::{Point, Rect};

use crate::{CursorIcon, Modifiers, Ui};

use super::frame::Frame;
use super::gesture::{finite, handle, tick};
use super::hold::{drive, Held, Step, Taps};
use super::model::{ArrangementAction, ArrangementState, DragPhase, LoopGrab};
use super::LOOP_BAR;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Band {
    area: Rect,
    left: f32,
    right: f32,
    handle: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BarPress {
    held: Held,
    grab: LoopGrab,
    tick: f64,
    last: Option<(f64, Modifiers)>,
}

impl Band {
    fn of(f: &Frame) -> Option<Self> {
        let (a, b) = f.view.loop_range?;
        let (start, end) = (a.min(b), a.max(b));
        let strip = f.layout.loop_bar;
        let width = (end as f64 - start as f64) * f.scale;
        (start != end).then(|| Self {
            area: Rect::new(f.area.x, strip.y, f.area.width, strip.height),
            left: f.x(start).round(),
            right: f.x(end).round(),
            handle: handle(width as f32),
        })
    }

    fn grab(self, at: Point) -> LoopGrab {
        if !self.area.contains(at) || at.x < self.left || at.x >= self.right {
            LoopGrab::New
        } else if at.x < self.left + self.handle {
            LoopGrab::Start
        } else if at.x >= self.right - self.handle {
            LoopGrab::End
        } else {
            LoopGrab::Move
        }
    }
}

fn grab(band: Option<Band>, at: Point) -> LoopGrab {
    band.map_or(LoopGrab::New, |band| band.grab(at))
}

fn cursor(grab: LoopGrab, held: bool) -> Option<CursorIcon> {
    match grab {
        LoopGrab::Move if held => Some(CursorIcon::Grabbing),
        LoopGrab::Move => Some(CursorIcon::Grab),
        LoopGrab::Start | LoopGrab::End => Some(CursorIcon::ResizeHorizontal),
        LoopGrab::New => None,
    }
}

impl BarPress {
    fn action(
        &self,
        phase: DragPhase,
        (to_tick, modifiers): (f64, Modifiers),
    ) -> ArrangementAction {
        ArrangementAction::Loop {
            grab: self.grab,
            phase,
            from_tick: self.tick,
            to_tick,
            modifiers,
        }
    }

    fn hold(
        &mut self,
        f: &Frame,
        to: Option<Point>,
        modifiers: Modifiers,
        out: &mut Vec<ArrangementAction>,
    ) {
        let at = self.held.follow(to);
        if !self.held.began {
            return;
        }
        let now = (tick(f, at.x), modifiers);
        match self.last {
            None => out.push(self.action(DragPhase::Begin, now)),
            Some(last) if last != now => out.push(self.action(DragPhase::Update, now)),
            Some(_) => {}
        }
        self.last = Some(now);
    }

    fn release(
        mut self,
        f: &Frame,
        to: Option<Point>,
        modifiers: Modifiers,
        out: &mut Vec<ArrangementAction>,
    ) {
        let at = self.held.follow(to);
        if !self.held.began {
            return;
        }
        let now = (tick(f, at.x), modifiers);
        if self.last.is_none() {
            out.push(self.action(DragPhase::Begin, now));
        }
        out.push(self.action(DragPhase::End, now));
    }
}

pub(super) fn run(ui: &mut Ui, f: &Frame, state: &mut ArrangementState) -> Vec<ArrangementAction> {
    let touch = ui.interact(LOOP_BAR, f.layout.loop_bar);
    let pointer = ui.pointer().and_then(finite);
    let taps = Taps::scan(ui.events(), f.layout.loop_bar);
    let (seen, modifiers) = (state.band, touch.modifiers);
    let mut out = Vec::new();
    drive(
        &mut state.bar,
        &touch,
        pointer,
        &taps,
        |held, step| match (held, step) {
            (None, Step::Press(at)) => Some(BarPress {
                held: Held::new(at),
                grab: grab(seen, at),
                tick: tick(f, at.x),
                last: None,
            }),
            (Some(mut press), Step::Hold(to)) => {
                press.hold(f, to, modifiers, &mut out);
                Some(press)
            }
            (Some(press), Step::Release(to)) => {
                press.release(f, to, modifiers, &mut out);
                None
            }
            (Some(press), Step::Cancel) => {
                out.extend(press.last.map(|last| press.action(DragPhase::Cancel, last)));
                None
            }
            _ => None,
        },
    );
    let icon = match (&state.bar, pointer) {
        (Some(press), _) => cursor(press.grab, true),
        (None, Some(at)) if touch.hovered && !ui.is_dragging() => cursor(grab(seen, at), false),
        _ => None,
    };
    if let Some(icon) = icon {
        ui.request_cursor(icon);
    }
    state.band = Band::of(f);
    out
}
