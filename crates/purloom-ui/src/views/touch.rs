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

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hold {
    from: Point,
    seen: Point,
    began: bool,
    double: bool,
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
        }
    }

    fn crossed(&self, at: Point) -> bool {
        travel(self.from, at) >= f64::from(DRAG_THRESHOLD_PX)
    }

    fn follow(
        mut self,
        pointer: Option<Point>,
        modifiers: Modifiers,
        out: &mut Vec<Stroke>,
    ) -> Self {
        let at = pointer.unwrap_or(self.seen);
        self.seen = at;
        if self.began || self.crossed(at) {
            let from = self.from;
            if self.began {
                out.push(Stroke::Update {
                    from,
                    at,
                    modifiers,
                });
            } else {
                out.push(Stroke::Begin {
                    from,
                    at,
                    modifiers,
                });
                out.push(Stroke::Update {
                    from,
                    at,
                    modifiers,
                });
            }
            self.began = true;
        }
        self
    }

    fn finish(self, at: Option<Point>, modifiers: Modifiers, out: &mut Vec<Stroke>) {
        let at = at.unwrap_or(self.seen);
        let from = self.from;
        if self.began || self.crossed(at) {
            if !self.began {
                out.push(Stroke::Begin {
                    from,
                    at,
                    modifiers,
                });
            }
            out.push(Stroke::End {
                from,
                at,
                modifiers,
            });
        } else {
            out.push(Stroke::Tap {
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
        self.run_inner(ui, id, rect, false)
    }

    pub(crate) fn run_ordered(&mut self, ui: &mut Ui, id: WidgetId, rect: Rect) -> Vec<Stroke> {
        self.run_inner(ui, id, rect, true)
    }

    fn run_inner(&mut self, ui: &mut Ui, id: WidgetId, rect: Rect, ordered: bool) -> Vec<Stroke> {
        let touch = ui.interact(id, rect);
        let menu = ui.interact_button(id, rect, Button::Secondary);
        let pointer = ui.pointer().and_then(finite);
        let (edges, menu_at) = scan(ui.events(), rect);
        let modifiers = touch.modifiers;
        self.modifiers = modifiers;
        self.hovered = touch.hovered;
        let lines = |value: f32| if value.is_finite() { value } else { 0.0 };
        self.wheel = Point::new(lines(touch.wheel_x), lines(touch.wheel));
        let mut out = Vec::new();
        if menu.pressed {
            out.push(Stroke::Menu {
                at: menu_at.or(pointer).unwrap_or_default(),
            });
        }
        if ordered {
            let region = ui.region(id).unwrap_or(rect);
            self.follow_events(ui, region, touch, &mut out);
            return out;
        }
        let mut edges = edges.into_iter().peekable();
        let mut next = None;
        if let Some(old) = self.hold.take() {
            if touch.active && !touch.pressed {
                next = Some(old.follow(pointer, modifiers, &mut out));
            } else if touch.released {
                let up = match edges.next_if(|edge| matches!(edge, Edge::Up(_))) {
                    Some(Edge::Up(at)) => finite(at),
                    _ => None,
                };
                old.finish(up.or(pointer), modifiers, &mut out);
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
                            tap.finish(finite(at).or(pointer), modifiers, &mut out);
                        }
                    }
                }
            }
            if let Some(from) = down.filter(|_| touch.active) {
                let hold = Hold::start(from, touch.double_clicked);
                next = Some(hold.follow(pointer, modifiers, &mut out));
            }
        }
        self.hold = next;
        out
    }

    fn follow_events(&mut self, ui: &Ui, region: Rect, touch: Interaction, out: &mut Vec<Stroke>) {
        let mut hold = self.hold.take();
        if touch.cancelled || !(touch.active || touch.released) {
            if let Some(old) = hold {
                old.cancel(out);
            }
            return;
        }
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
                        hold = finite(*at)
                            .filter(|at| region.contains(*at))
                            .map(|at| Hold::start(at, touch.double_clicked));
                    }
                }
                Event::PointerMoved(at) => {
                    if let (Some(old), Some(at)) = (hold, finite(*at)) {
                        hold = Some(old.follow(Some(at), modifiers, out));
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
                            old.finish(finite(*at), modifiers, out);
                        }
                    }
                }
                Event::ModifiersChanged(next)
                | Event::Key {
                    modifiers: next, ..
                }
                | Event::Wheel {
                    modifiers: next, ..
                }
                | Event::ButtonPressed {
                    modifiers: next, ..
                } => modifiers = *next,
                _ => {}
            }
        }
        if let Some(old) = hold.filter(|_| touch.active) {
            let at = ui.pointer().and_then(finite).unwrap_or(old.seen);
            self.hold = Some(if last_move == Some((at, modifiers)) {
                old
            } else {
                old.follow(Some(at), modifiers, out)
            });
        }
    }
}
