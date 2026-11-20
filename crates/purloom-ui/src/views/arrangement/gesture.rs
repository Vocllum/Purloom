use purloom_gfx::{Point, Rect};

use crate::theme::{DRAG_THRESHOLD_PX, EDGE_HANDLE_PX, TRACK_ROW_HEIGHT};
use crate::{Button, CursorIcon, Event, Modifiers, Ui};

use super::frame::Frame;
use super::model::{ArrangementAction, ArrangementState, ClipEdge, ContextTarget, DragPhase};
use super::overlap::is_drawn;
use super::ROWS;

const MIN_HANDLED_PX: f32 = 12.0;
const HANDLE_GAP_PX: f32 = 2.0;
const POINT_LIMIT: f64 = 1.0e12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shown {
    pub id: u64,
    pub track: usize,
    pub rect: Rect,
    pub visible: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Body { clip: u64, track: usize },
    Edge { clip: u64, edge: ClipEdge },
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Press {
    grab: Grab,
    at: Point,
    seen: Point,
    tick: f64,
    y: f64,
    began: bool,
    last: Option<ArrangementAction>,
}

#[derive(Clone, Copy)]
enum Edge {
    Down(Point),
    Up(Point),
}

#[derive(Default)]
struct Marks {
    edges: Vec<Edge>,
    menu: Option<Point>,
}

pub(super) fn finite(point: Point) -> Option<Point> {
    (point.x.is_finite() && point.y.is_finite()).then_some(point)
}

pub(super) fn travel(from: Point, to: Point) -> f64 {
    (f64::from(to.x) - f64::from(from.x)).hypot(f64::from(to.y) - f64::from(from.y))
}

pub(super) fn handle(width: f32) -> f32 {
    if width < MIN_HANDLED_PX {
        0.0
    } else {
        EDGE_HANDLE_PX.min(((width - HANDLE_GAP_PX) / 2.0).floor())
    }
}

pub(super) fn tick(f: &Frame, x: f32) -> f64 {
    f.view
        .viewport
        .px_to_tick(f64::from(x) - f64::from(f.layout.rows.x))
}

fn content_y(f: &Frame, y: f32) -> f64 {
    f64::from(y) - f64::from(f.area.y) + f64::from(f.top)
}

fn row(content_y: f64) -> f64 {
    (content_y / f64::from(TRACK_ROW_HEIGHT)).floor()
}

fn track_at(f: &Frame, content_y: f64) -> Option<usize> {
    let row = row(content_y);
    (row >= 0.0 && row < f.view.tracks.len() as f64).then_some(row as usize)
}

fn clamped_row(f: &Frame, content_y: f64) -> usize {
    let last = f.view.tracks.len().saturating_sub(1);
    row(content_y).clamp(0.0, last as f64) as usize
}

fn pick(shown: &[Shown], at: Point) -> Grab {
    let Some(clip) = shown.iter().rev().find(|clip| clip.visible.contains(at)) else {
        return Grab::Empty;
    };
    let edge = handle(clip.rect.width);
    if at.x < clip.rect.x + edge {
        Grab::Edge {
            clip: clip.id,
            edge: ClipEdge::Start,
        }
    } else if at.x >= clip.rect.right() - edge {
        Grab::Edge {
            clip: clip.id,
            edge: ClipEdge::End,
        }
    } else {
        Grab::Body {
            clip: clip.id,
            track: clip.track,
        }
    }
}

fn with_phase(mut action: ArrangementAction, next: DragPhase) -> ArrangementAction {
    if let ArrangementAction::ClipDrag { phase, .. } | ArrangementAction::Trim { phase, .. } =
        &mut action
    {
        *phase = next;
    }
    action
}

impl Marks {
    fn scan(events: &[Event], rows: Rect) -> Self {
        let mut marks = Self::default();
        for event in events {
            match event {
                Event::PointerPressed { at, .. }
                | Event::ButtonPressed {
                    button: Button::Primary,
                    at,
                    ..
                } => marks.edges.push(Edge::Down(*at)),
                Event::PointerReleased { at }
                | Event::ButtonReleased {
                    button: Button::Primary,
                    at,
                } => marks.edges.push(Edge::Up(*at)),
                Event::ButtonPressed {
                    button: Button::Secondary,
                    at,
                    ..
                } => marks.menu = finite(*at).filter(|at| rows.contains(*at)).or(marks.menu),
                _ => {}
            }
        }
        marks
    }
}

impl Grab {
    fn clip(self) -> Option<u64> {
        match self {
            Self::Body { clip, .. } | Self::Edge { clip, .. } => Some(clip),
            Self::Empty => None,
        }
    }

    fn cursor(self, held: bool) -> Option<CursorIcon> {
        match self {
            Self::Body { .. } if held => Some(CursorIcon::Grabbing),
            Self::Body { .. } => Some(CursorIcon::Grab),
            Self::Edge { .. } => Some(CursorIcon::ResizeHorizontal),
            Self::Empty => None,
        }
    }
}

impl Press {
    fn opens(&self, double: bool) -> Option<u64> {
        match self.grab {
            Grab::Body { clip, .. } if double => Some(clip),
            _ => None,
        }
    }

    fn start(f: &Frame, shown: &[Shown], at: Point) -> Self {
        Self {
            grab: pick(shown, at),
            at,
            seen: at,
            tick: tick(f, at.x),
            y: content_y(f, at.y),
            began: false,
            last: None,
        }
    }

    fn report(&self, f: &Frame, at: Point, modifiers: Modifiers) -> Option<ArrangementAction> {
        let phase = DragPhase::Update;
        match self.grab {
            Grab::Body { clip, track } => {
                let target = clamped_row(f, content_y(f, at.y)) as i64;
                let delta_rows = (target - track as i64) as i32;
                Some(ArrangementAction::ClipDrag {
                    clip,
                    phase,
                    delta_ticks: tick(f, at.x) - self.tick,
                    delta_rows,
                    modifiers,
                })
            }
            Grab::Edge { clip, edge } => Some(ArrangementAction::Trim {
                clip,
                edge,
                phase,
                tick: tick(f, at.x),
                modifiers,
            }),
            Grab::Empty => None,
        }
    }

    fn crossed(&self, at: Point) -> bool {
        travel(self.at, at) >= f64::from(DRAG_THRESHOLD_PX)
    }

    fn hold(
        mut self,
        f: &Frame,
        pointer: Option<Point>,
        modifiers: Modifiers,
        out: &mut Vec<ArrangementAction>,
    ) -> Self {
        let at = pointer.unwrap_or(self.seen);
        self.seen = at;
        if self.began || self.crossed(at) {
            let report = self.report(f, at, modifiers);
            if !self.began {
                out.extend(report.map(|action| with_phase(action, DragPhase::Begin)));
            } else if report != self.last {
                out.extend(report);
            }
            self.began = true;
            self.last = report;
        }
        self
    }

    fn release(
        self,
        f: &Frame,
        at: Option<Point>,
        modifiers: Modifiers,
        out: &mut Vec<ArrangementAction>,
    ) {
        let at = at.unwrap_or(self.seen);
        let dragged = self.began || self.crossed(at);
        match (self.grab, dragged) {
            (Grab::Body { clip, .. }, false) => {
                out.push(ArrangementAction::ClickClip { clip, modifiers });
            }
            (Grab::Empty, false) => out.push(ArrangementAction::ClickEmpty {
                track: track_at(f, self.y),
                tick: self.tick,
                modifiers,
            }),
            (Grab::Edge { .. }, false) => {}
            (Grab::Empty, true) => out.extend(self.marquee_action(f, at, modifiers)),
            (_, true) => {
                let report = self.report(f, at, modifiers);
                if !self.began {
                    out.extend(report.map(|action| with_phase(action, DragPhase::Begin)));
                }
                out.extend(report.map(|action| with_phase(action, DragPhase::End)));
            }
        }
    }

    fn cancel(self, out: &mut Vec<ArrangementAction>) {
        out.extend(
            self.last
                .map(|action| with_phase(action, DragPhase::Cancel)),
        );
    }

    fn marquee_action(
        &self,
        f: &Frame,
        at: Point,
        modifiers: Modifiers,
    ) -> Option<ArrangementAction> {
        let y = content_y(f, at.y);
        let tracks = f.view.tracks.len();
        if tracks == 0 || row(self.y.min(y)) >= tracks as f64 {
            return None;
        }
        let here = tick(f, at.x);
        Some(ArrangementAction::Marquee {
            tick_from: self.tick.min(here),
            tick_to: self.tick.max(here),
            row_from: clamped_row(f, self.y.min(y)),
            row_to: clamped_row(f, self.y.max(y)),
            modifiers,
        })
    }

    pub(super) fn marquee(&self, f: &Frame) -> Option<Rect> {
        if self.grab != Grab::Empty || !self.began {
            return None;
        }
        let limit = |value: f64| value.clamp(-POINT_LIMIT, POINT_LIMIT) as f32;
        let x = f.layout.rows.x + f.view.viewport.tick_to_px(self.tick);
        let y = limit(f64::from(f.area.y) + self.y - f64::from(f.top));
        let (to_x, to_y) = (limit(f64::from(self.seen.x)), limit(f64::from(self.seen.y)));
        let (left, top) = (x.min(to_x), y.min(to_y));
        Some(Rect::new(left, top, x.max(to_x) - left, y.max(to_y) - top))
    }
}

fn context(f: &Frame, shown: &[Shown], at: Point) -> ArrangementAction {
    let target = match pick(shown, at).clip() {
        Some(clip) => ContextTarget::Clip(clip),
        None => ContextTarget::Empty {
            track: track_at(f, content_y(f, at.y)),
            tick: tick(f, at.x),
        },
    };
    ArrangementAction::ContextMenu { target, at }
}

pub(super) fn run(
    ui: &mut Ui,
    f: &Frame,
    state: &mut ArrangementState,
    shown: Vec<Shown>,
) -> (Vec<ArrangementAction>, Vec<u64>) {
    let rows = f.layout.rows;
    let touch = ui.interact(ROWS, rows);
    let menu = ui.interact_button(ROWS, rows, Button::Secondary);
    let pointer = ui.pointer().and_then(finite);
    let marks = Marks::scan(ui.events(), rows);
    let modifiers = touch.modifiers;
    let mut out = Vec::new();
    let mut opened = Vec::new();
    if menu.pressed {
        let at = marks.menu.or(pointer).unwrap_or_default();
        out.push(context(f, &state.shown, at));
    }
    let present = |grab: Grab| {
        grab.clip().is_none_or(|id| {
            let tracks = f.view.tracks.len();
            f.view
                .clips
                .iter()
                .any(|c| c.id == id && is_drawn(c, tracks))
        })
    };
    let begin = |at: Point| Some(Press::start(f, &state.shown, at)).filter(|p| present(p.grab));
    let mut edges = marks.edges.into_iter().peekable();
    let mut press = None;
    if let Some(old) = state.press.take() {
        if touch.active && !touch.pressed && present(old.grab) {
            press = Some(old.hold(f, pointer, modifiers, &mut out));
        } else if touch.released && present(old.grab) {
            let up = match edges.next_if(|edge| matches!(edge, Edge::Up(_))) {
                Some(Edge::Up(at)) => finite(at),
                _ => None,
            };
            old.release(f, up.or(pointer), modifiers, &mut out);
        } else {
            old.cancel(&mut out);
        }
    }
    if touch.pressed {
        let mut open = None;
        for edge in edges {
            match edge {
                Edge::Down(at) => open = finite(at).filter(|at| rows.contains(*at)),
                Edge::Up(at) => {
                    if let Some(tap) = open.take().filter(|_| touch.released).and_then(begin) {
                        opened.extend(tap.opens(touch.double_clicked));
                        tap.release(f, finite(at).or(pointer), modifiers, &mut out);
                    }
                }
            }
        }
        if let Some(start) = open.filter(|_| touch.active) {
            press = begin(start).map(|new| {
                opened.extend(new.opens(touch.double_clicked));
                new.hold(f, pointer, modifiers, &mut out)
            });
        }
    }
    let icon = match (&press, pointer) {
        (Some(held), _) => held.grab.cursor(true),
        (None, Some(at)) if touch.hovered && !ui.is_dragging() => {
            pick(&state.shown, at).cursor(false)
        }
        _ => None,
    };
    if let Some(icon) = icon {
        ui.request_cursor(icon);
    }
    state.press = press;
    state.shown = shown;
    (out, opened)
}
