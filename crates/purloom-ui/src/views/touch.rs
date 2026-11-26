use purloom_gfx::{Point, Rect};

use crate::theme::DRAG_THRESHOLD_PX;
use crate::{Button, Event, Interaction, Modifiers, Ui, WidgetId};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stroke {
    Tap {
        at: Point,
        double: bool,
        modifiers: Modifiers,
    },
    Begin {
        from: Point,
        at: Point,
        modifiers: Modifiers,
    },
    Update {
        from: Point,
        at: Point,
        modifiers: Modifiers,
    },
    End {
        from: Point,
        at: Point,
        modifiers: Modifiers,
    },
    Cancel {
        from: Point,
    },
    Menu {
        at: Point,
    },
}

pub(crate) enum OrderedStroke {
    Stroke(Stroke),
    Tap {
        at: Point,
        press: TapPress,
        modifiers: Modifiers,
    },
    ResetTapSequence,
    BeforeDrag {
        from: Point,
        at: Point,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TapPress {
    pub(crate) at: Point,
    pub(crate) time: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hold {
    from: Point,
    seen: Point,
    began: bool,
    double: bool,
    pressed_at: f64,
}

#[derive(Clone, Copy)]
enum Edge {
    Down(Point),
    Up(Point),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pad {
    hold: Option<Hold>,
    wheel: Point,
    modifiers: Modifiers,
    hovered: bool,
}

pub(crate) fn finite(point: Point) -> Option<Point> {
    (point.x.is_finite() && point.y.is_finite()).then_some(point)
}

fn travel(from: Point, to: Point) -> f64 {
    (f64::from(to.x) - f64::from(from.x)).hypot(f64::from(to.y) - f64::from(from.y))
}

fn interrupts_taps(event: &Event) -> bool {
    matches!(
        event,
        Event::PointerPressed { .. } | Event::ButtonPressed { .. } | Event::Focus(false)
    )
}

fn scan(events: &[Event], rect: Rect) -> (Vec<Edge>, Option<Point>) {
    let mut edges = Vec::new();
    let mut menu = None;
    for event in events {
        match event {
            Event::PointerPressed { at, .. }
            | Event::ButtonPressed {
                button: Button::Primary,
                at,
                ..
            } => edges.push(Edge::Down(*at)),
            Event::PointerReleased { at }
            | Event::ButtonReleased {
                button: Button::Primary,
                at,
            } => edges.push(Edge::Up(*at)),
            Event::ButtonPressed {
                button: Button::Secondary,
                at,
                ..
            } => menu = finite(*at).filter(|at| rect.contains(*at)).or(menu),
            _ => {}
        }
    }
    (edges, menu)
}

impl Hold {
    fn start(from: Point, double: bool) -> Self {
        Self {
            from,
            seen: from,
            began: false,
            double,
            pressed_at: 0.0,
        }
    }

    fn crossed(&self, at: Point) -> bool {
        travel(self.from, at) >= f64::from(DRAG_THRESHOLD_PX)
    }

    fn follow(
        mut self,
        pointer: Option<Point>,
        modifiers: Modifiers,
        mut emit: impl FnMut(Stroke),
    ) -> Self {
        let at = pointer.unwrap_or(self.seen);
        self.seen = at;
        if self.began || self.crossed(at) {
            let from = self.from;
            if self.began {
                emit(Stroke::Update {
                    from,
                    at,
                    modifiers,
                });
            } else {
                emit(Stroke::Begin {
                    from,
                    at,
                    modifiers,
                });
                emit(Stroke::Update {
                    from,
                    at,
                    modifiers,
                });
            }
            self.began = true;
        }
        self
    }

    fn finish(self, at: Option<Point>, modifiers: Modifiers, mut emit: impl FnMut(Stroke)) {
        let at = at.unwrap_or(self.seen);
        let from = self.from;
        if self.began || self.crossed(at) {
            if !self.began {
                emit(Stroke::Begin {
                    from,
                    at,
                    modifiers,
                });
            }
            emit(Stroke::End {
                from,
                at,
                modifiers,
            });
        } else {
            emit(Stroke::Tap {
                at,
                double: self.double,
                modifiers,
            });
        }
    }

    fn cancel(self, out: &mut Vec<Stroke>) {
        if self.began {
            out.push(Stroke::Cancel { from: self.from });
        }
    }

    fn follow_ordered(self, at: Point, modifiers: Modifiers, out: &mut Vec<OrderedStroke>) -> Self {
        let next = self.follow(Some(at), modifiers, |stroke| {
            out.push(OrderedStroke::Stroke(stroke))
        });
        if !next.began && self.seen != at {
            out.push(OrderedStroke::BeforeDrag {
                from: self.seen,
                at,
            });
        }
        next
    }
}

impl Pad {
    pub fn origin(&self) -> Option<Point> {
        self.hold.map(|hold| hold.from)
    }

    pub fn dragging(&self) -> bool {
        self.hold.is_some_and(|hold| hold.began)
    }

    pub fn wheel(&self) -> Point {
        self.wheel
    }

    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    pub(crate) fn hovered(&self) -> bool {
        self.hovered
    }

    pub fn run(&mut self, ui: &mut Ui, id: WidgetId, rect: Rect) -> Vec<Stroke> {
        let (touch, edges, menu) = self.observe(ui, id, rect);
        let pointer = ui.pointer().and_then(finite);
        let modifiers = touch.modifiers;
        let mut out: Vec<_> = menu.into_iter().collect();
        let mut edges = edges.into_iter().peekable();
        let mut next = None;
        if let Some(old) = self.hold.take() {
            if touch.active && !touch.pressed {
                next = Some(old.follow(pointer, modifiers, |stroke| out.push(stroke)));
            } else if touch.released {
                let up = match edges.next_if(|edge| matches!(edge, Edge::Up(_))) {
                    Some(Edge::Up(at)) => finite(at),
                    _ => None,
                };
                old.finish(up.or(pointer), modifiers, |stroke| out.push(stroke));
            } else {
                old.cancel(&mut out);
            }
        }
        if touch.pressed {
            let mut down: Option<Point> = None;
            for edge in edges {
                match edge {
                    Edge::Down(at) => down = finite(at).filter(|at| rect.contains(*at)),
                    Edge::Up(at) => {
                        if let Some(from) = down.take().filter(|_| touch.released) {
                            let tap = Hold::start(from, touch.double_clicked);
                            tap.finish(finite(at).or(pointer), modifiers, |stroke| {
                                out.push(stroke)
                            });
                        }
                    }
                }
            }
            if let Some(from) = down.filter(|_| touch.active) {
                let hold = Hold::start(from, touch.double_clicked);
                next = Some(hold.follow(pointer, modifiers, |stroke| out.push(stroke)));
            }
        }
        self.hold = next;
        out
    }

    pub(crate) fn run_ordered(
        &mut self,
        ui: &mut Ui,
        id: WidgetId,
        rect: Rect,
    ) -> Vec<OrderedStroke> {
        let (touch, _, menu) = self.observe(ui, id, rect);
        let mut out = Vec::new();
        if ui.capture_dropped_at_frame_start(id, Button::Primary) {
            self.cancel_ordered(&mut out);
            out.push(OrderedStroke::ResetTapSequence);
        }
        out.extend(menu.map(OrderedStroke::Stroke));
        let region = ui.region(id).unwrap_or(rect);
        self.follow_events(ui, region, touch, &mut out);
        out
    }

    fn observe(
        &mut self,
        ui: &mut Ui,
        id: WidgetId,
        rect: Rect,
    ) -> (Interaction, Vec<Edge>, Option<Stroke>) {
        let touch = ui.interact(id, rect);
        let menu = ui.interact_button(id, rect, Button::Secondary);
        let (edges, menu_at) = scan(ui.events(), rect);
        self.modifiers = touch.modifiers;
        self.hovered = touch.hovered;
        let lines = |value: f32| if value.is_finite() { value } else { 0.0 };
        self.wheel = Point::new(lines(touch.wheel_x), lines(touch.wheel));
        let menu = menu.pressed.then(|| Stroke::Menu {
            at: menu_at
                .or_else(|| ui.pointer().and_then(finite))
                .unwrap_or_default(),
        });
        (touch, edges, menu)
    }

    fn follow_events(
        &mut self,
        ui: &Ui,
        region: Rect,
        touch: Interaction,
        out: &mut Vec<OrderedStroke>,
    ) {
        if touch.cancelled || !(touch.active || touch.released) {
            self.cancel_ordered(out);
            if touch.cancelled || ui.events().iter().any(interrupts_taps) {
                out.push(OrderedStroke::ResetTapSequence);
            }
            return;
        }
        let mut hold = self.hold.take();
        let mut modifiers = ui.modifiers_at_frame_start();
        let mut last_move = None;
        for event in ui.events() {
            match event {
                Event::PointerPressed {
                    at,
                    modifiers: next,
                }
                | Event::ButtonPressed {
                    button: Button::Primary,
                    at,
                    modifiers: next,
                } => {
                    modifiers = *next;
                    if touch.pressed && hold.is_none() {
                        last_move = None;
                        hold = finite(*at)
                            .filter(|at| region.contains(*at))
                            .map(|at| Hold {
                                pressed_at: ui.now(),
                                ..Hold::start(at, false)
                            });
                    }
                    if hold.is_none() {
                        out.push(OrderedStroke::ResetTapSequence);
                    }
                }
                Event::PointerMoved(at) => {
                    if let (Some(old), Some(at)) = (hold, finite(*at)) {
                        hold = Some(old.follow_ordered(at, modifiers, out));
                        last_move = Some((at, modifiers));
                    }
                }
                Event::PointerReleased { at }
                | Event::ButtonReleased {
                    button: Button::Primary,
                    at,
                } => {
                    if touch.released {
                        if let Some(old) = hold.take() {
                            let press = TapPress {
                                at: old.from,
                                time: old.pressed_at,
                            };
                            old.finish(finite(*at), modifiers, |stroke| {
                                out.push(match stroke {
                                    Stroke::Tap { at, modifiers, .. } => OrderedStroke::Tap {
                                        at,
                                        press,
                                        modifiers,
                                    },
                                    _ => OrderedStroke::Stroke(stroke),
                                })
                            });
                        }
                    }
                }
                Event::ModifiersChanged(next)
                | Event::Key {
                    modifiers: next, ..
                }
                | Event::Wheel {
                    modifiers: next, ..
                } => modifiers = *next,
                Event::ButtonPressed {
                    modifiers: next, ..
                } => {
                    modifiers = *next;
                    out.push(OrderedStroke::ResetTapSequence);
                }
                Event::Focus(false) => out.push(OrderedStroke::ResetTapSequence),
                _ => {}
            }
        }
        if let Some(old) = hold.filter(|_| touch.active) {
            let at = ui.pointer().and_then(finite).unwrap_or(old.seen);
            self.hold = Some(if last_move == Some((at, modifiers)) {
                old
            } else {
                old.follow_ordered(at, modifiers, out)
            });
        }
    }

    fn cancel_ordered(&mut self, out: &mut Vec<OrderedStroke>) {
        if let Some(old) = self.hold.take() {
            out.push(OrderedStroke::Stroke(Stroke::Cancel { from: old.from }));
        }
    }
}
