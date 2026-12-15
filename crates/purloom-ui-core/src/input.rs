//! Pointer / keyboard state over the current frame's [`HitStack`]: capture with grab offset,
//! velocity history, click counting, drag threshold, hover and Tab focus traversal.

use purloom_gfx::{Point, Rect};

use crate::hit::{dist2, CursorIcon, HitStack, Sense, WidgetId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Escape,
    Tab,
    Enter,
    Space,
    Left,
    Right,
    Up,
    Down,
    Delete,
    F1,
    Char(char),
}

/// Raw platform input; `time` is seconds on a monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    PointerMove {
        pos: Point,
        time: f64,
    },
    PointerDown {
        pos: Point,
        button: PointerButton,
        mods: Modifiers,
        time: f64,
    },
    PointerUp {
        pos: Point,
        button: PointerButton,
        time: f64,
    },
    PointerLeave,
    PointerCancel,
    Wheel {
        pos: Point,
        delta: Point,
        mods: Modifiers,
    },
    Key {
        key: Key,
        mods: Modifiers,
    },
    /// Modifier keys pressed or released (including mid-drag) without pointer motion.
    ModifiersChanged(Modifiers),
}

/// Resolved, widget-addressed events.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiEvent {
    HoverEnter(WidgetId),
    HoverLeave(WidgetId),
    /// Fires on pointer-down: highlight immediately, commit later.
    Press {
        id: WidgetId,
        pos: Point,
        button: PointerButton,
        mods: Modifiers,
        click_count: u8,
    },
    DragStart {
        id: WidgetId,
        origin: Point,
        grab_offset: Point,
    },
    /// `grab_offset` is pointer − region origin at press: keep it to avoid the snap-to-centre jump.
    DragMove {
        id: WidgetId,
        pos: Point,
        delta: Point,
        total: Point,
        grab_offset: Point,
    },
    /// Hand `velocity` (px/s) to a spring for a seamless release.
    DragEnd {
        id: WidgetId,
        pos: Point,
        velocity: Point,
    },
    Click {
        id: WidgetId,
        button: PointerButton,
        click_count: u8,
    },
    /// Released away from the pressed widget: no commit.
    Cancel(WidgetId),
    Scroll {
        id: WidgetId,
        delta: Point,
        mods: Modifiers,
    },
    FocusChanged(Option<WidgetId>),
    Key {
        focus: Option<WidgetId>,
        key: Key,
        mods: Modifiers,
    },
    /// Esc nobody consumed: forward to `OverlayStack::escape`.
    Escape,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Capture {
    id: WidgetId,
    button: PointerButton,
    origin: Point,
    grab_offset: Point,
    last: Point,
    dragging: bool,
    click_count: u8,
    hit_rect: Rect,
}

/// Pointer velocity from the last ~100 ms of samples.
#[derive(Clone, Debug, Default)]
pub struct VelocityTracker {
    samples: Vec<(f64, Point)>,
}

impl VelocityTracker {
    const WINDOW: f64 = 0.1;

    pub fn reset(&mut self) {
        self.samples.clear();
    }

    pub fn push(&mut self, time: f64, pos: Point) {
        self.samples.push((time, pos));
        self.samples.retain(|(t, _)| time - t <= Self::WINDOW);
    }

    /// px/s; zero when the pointer rested ≥ 50 ms before `now`.
    pub fn velocity(&self, now: f64) -> Point {
        let (Some(&(t0, p0)), Some(&(t1, p1))) = (self.samples.first(), self.samples.last()) else {
            return Point::new(0.0, 0.0);
        };
        let dt = t1 - t0;
        if dt < 1e-4 || now - t1 > 0.05 {
            return Point::new(0.0, 0.0);
        }
        Point::new(
            ((p1.x - p0.x) as f64 / dt) as f32,
            ((p1.y - p0.y) as f64 / dt) as f32,
        )
    }
}

/// Pointer capture, hover, focus, click counting and drag detection.
#[derive(Clone, Debug)]
pub struct InputState {
    pub pointer: Option<Point>,
    pub mods: Modifiers,
    hovered: Option<WidgetId>,
    capture: Option<Capture>,
    focus: Option<WidgetId>,
    velocity: VelocityTracker,
    last_click: Option<(WidgetId, PointerButton, Point, f64, u8)>,
    /// Mouse precision: DAW drags commit after 3 px (Apple's 10 px is for touch).
    pub drag_threshold: f32,
    pub double_click_time: f64,
    pub double_click_distance: f32,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            pointer: None,
            mods: Modifiers::default(),
            hovered: None,
            capture: None,
            focus: None,
            velocity: VelocityTracker::default(),
            last_click: None,
            drag_threshold: 3.0,
            double_click_time: 0.4,
            double_click_distance: 4.0,
        }
    }
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hovered(&self) -> Option<WidgetId> {
        self.hovered
    }

    pub fn focus(&self) -> Option<WidgetId> {
        self.focus
    }

    pub fn captured(&self) -> Option<WidgetId> {
        self.capture.map(|c| c.id)
    }

    /// Drop a capture already resolved by the host without synthesizing a second edit on release.
    pub fn release_capture(&mut self) {
        self.capture = None;
        self.last_click = None;
    }

    pub fn is_pressed(&self, id: WidgetId) -> bool {
        self.capture.is_some_and(|c| c.id == id)
    }

    pub fn is_dragging(&self, id: WidgetId) -> bool {
        self.capture.is_some_and(|c| c.id == id && c.dragging)
    }

    pub fn modifiers(&self) -> Modifiers {
        self.mods
    }

    /// Updates active keyboard modifiers continuously (e.g. Shift pressed/released mid-drag).
    pub fn set_modifiers(&mut self, mods: Modifiers) {
        self.mods = mods;
    }

    pub fn set_focus(&mut self, id: Option<WidgetId>, out: &mut Vec<UiEvent>) {
        if self.focus != id {
            self.focus = id;
            out.push(UiEvent::FocusChanged(id));
        }
    }

    /// Cursor for the current frame: grabbing while dragging, else the hovered region's.
    pub fn cursor(&self, hits: &HitStack) -> CursorIcon {
        match self.capture {
            Some(c) if c.dragging => {
                let icon = hits.get(c.id).map_or(CursorIcon::Grabbing, |r| r.cursor);
                if icon == CursorIcon::Grab {
                    CursorIcon::Grabbing
                } else {
                    icon
                }
            }
            _ => self
                .hovered
                .and_then(|id| hits.get(id))
                .map_or(CursorIcon::Default, |r| r.cursor),
        }
    }

    /// Re-resolves hover against a freshly built stack (call once per frame after layout).
    pub fn refresh_hover(&mut self, hits: &HitStack, out: &mut Vec<UiEvent>) {
        let next = match (self.capture, self.pointer) {
            (Some(c), _) => Some(c.id),
            (None, Some(p)) => hits.hit(p, Sense::HOVER).map(|r| r.id),
            (None, None) => None,
        };
        if next != self.hovered {
            if let Some(old) = self.hovered {
                out.push(UiEvent::HoverLeave(old));
            }
            if let Some(new) = next {
                out.push(UiEvent::HoverEnter(new));
            }
            self.hovered = next;
        }
    }

    pub fn handle(&mut self, event: InputEvent, hits: &HitStack) -> Vec<UiEvent> {
        let mut out = Vec::new();
        match event {
            InputEvent::PointerMove { pos, time } => self.on_move(pos, time, hits, &mut out),
            InputEvent::PointerDown {
                pos,
                button,
                mods,
                time,
            } => self.on_down(pos, button, mods, time, hits, &mut out),
            InputEvent::PointerUp { pos, button, time } => {
                self.on_up(pos, button, time, hits, &mut out)
            }
            InputEvent::PointerCancel => {
                if let Some(c) = self.capture.take() {
                    out.push(UiEvent::Cancel(c.id));
                }
                self.pointer = None;
                self.last_click = None;
                self.velocity.reset();
                self.mods = Modifiers::default();
                self.refresh_hover(hits, &mut out);
            }
            InputEvent::PointerLeave => {
                self.pointer = None;
                if self.capture.is_none() {
                    self.refresh_hover(hits, &mut out);
                }
            }
            InputEvent::Wheel { pos, delta, mods } => {
                self.pointer = Some(pos);
                self.mods = mods;
                if let Some(r) = hits.hit(pos, Sense::SCROLL) {
                    out.push(UiEvent::Scroll {
                        id: r.id,
                        delta,
                        mods,
                    });
                }
            }
            InputEvent::Key { key, mods } => self.on_key(key, mods, hits, &mut out),
            InputEvent::ModifiersChanged(mods) => {
                self.mods = mods;
            }
        }
        out
    }

    fn on_move(&mut self, pos: Point, time: f64, hits: &HitStack, out: &mut Vec<UiEvent>) {
        self.pointer = Some(pos);
        self.velocity.push(time, pos);
        let threshold = self.drag_threshold;
        if let Some(c) = self.capture.as_mut() {
            let total = Point::new(pos.x - c.origin.x, pos.y - c.origin.y);
            let sense_drag = hits.get(c.id).is_none_or(|r| r.sense.contains(Sense::DRAG));
            if !c.dragging && sense_drag && total.x.hypot(total.y) >= threshold {
                c.dragging = true;
                out.push(UiEvent::DragStart {
                    id: c.id,
                    origin: c.origin,
                    grab_offset: c.grab_offset,
                });
            }
            if c.dragging {
                let delta = Point::new(pos.x - c.last.x, pos.y - c.last.y);
                out.push(UiEvent::DragMove {
                    id: c.id,
                    pos,
                    delta,
                    total,
                    grab_offset: c.grab_offset,
                });
                c.last = pos;
            }
            return;
        }
        self.refresh_hover(hits, out);
    }

    fn on_down(
        &mut self,
        pos: Point,
        button: PointerButton,
        mods: Modifiers,
        time: f64,
        hits: &HitStack,
        out: &mut Vec<UiEvent>,
    ) {
        if let Some(c) = self.capture {
            if c.button != button {
                return;
            }
            self.release_capture();
            out.push(UiEvent::Cancel(c.id));
        }
        self.pointer = Some(pos);
        self.mods = mods;
        self.velocity.reset();
        self.velocity.push(time, pos);
        let Some(region) = hits
            .hit(pos, Sense::CLICK)
            .or_else(|| hits.hit(pos, Sense::DRAG))
            .copied()
        else {
            self.set_focus(None, out);
            return;
        };
        let click_count = match self.last_click {
            Some((id, last_button, p, t, n))
                if id == region.id
                    && last_button == button
                    && time - t <= self.double_click_time
                    && dist2(p, pos).sqrt() <= self.double_click_distance =>
            {
                n.saturating_add(1)
            }
            _ => 1,
        };
        self.last_click = Some((region.id, button, pos, time, click_count));
        self.capture = Some(Capture {
            id: region.id,
            button,
            origin: pos,
            grab_offset: Point::new(pos.x - region.rect.x, pos.y - region.rect.y),
            last: pos,
            dragging: false,
            click_count,
            hit_rect: region.rect.inflate(region.slop.max(4.0)),
        });
        if region.sense.contains(Sense::FOCUS) {
            self.set_focus(Some(region.id), out);
        }
        out.push(UiEvent::Press {
            id: region.id,
            pos,
            button,
            mods,
            click_count,
        });
    }

    fn on_up(
        &mut self,
        pos: Point,
        button: PointerButton,
        time: f64,
        hits: &HitStack,
        out: &mut Vec<UiEvent>,
    ) {
        self.pointer = Some(pos);
        let Some(c) = self.capture.filter(|c| c.button == button) else {
            return;
        };
        self.capture = None;
        if c.dragging {
            out.push(UiEvent::DragEnd {
                id: c.id,
                pos,
                velocity: self.velocity.velocity(time),
            });
        } else if c.hit_rect.contains(pos) {
            out.push(UiEvent::Click {
                id: c.id,
                button,
                click_count: c.click_count,
            });
        } else {
            out.push(UiEvent::Cancel(c.id));
        }
        self.refresh_hover(hits, out);
    }

    fn on_key(&mut self, key: Key, mods: Modifiers, hits: &HitStack, out: &mut Vec<UiEvent>) {
        self.mods = mods;
        match key {
            Key::Escape => {
                if let Some(c) = self.capture.take() {
                    out.push(UiEvent::Cancel(c.id));
                    self.refresh_hover(hits, out);
                } else {
                    out.push(UiEvent::Escape);
                }
            }
            Key::Tab => {
                let order: Vec<WidgetId> = hits.focus_order().collect();
                let next = next_focus(&order, self.focus, mods.shift);
                self.set_focus(next, out);
            }
            _ => out.push(UiEvent::Key {
                focus: self.focus,
                key,
                mods,
            }),
        }
    }
}

/// Next id in `order` after `current` (wrapping); `reverse` walks backwards.
pub fn next_focus(
    order: &[WidgetId],
    current: Option<WidgetId>,
    reverse: bool,
) -> Option<WidgetId> {
    if order.is_empty() {
        return None;
    }
    let n = order.len();
    let idx = current.and_then(|c| order.iter().position(|&o| o == c));
    let next = match (idx, reverse) {
        (None, false) => 0,
        (None, true) => n - 1,
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
    };
    Some(order[next])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hit::HitRegion;

    #[test]
    fn losing_pointer_capture_cancels_the_gesture_without_firing_a_click_or_escape() {
        let mut hits = HitStack::new();
        let id = WidgetId::named("lost");
        hits.add(HitRegion::new(
            id,
            Rect::new(0., 0., 60., 60.),
            Sense::CLICK | Sense::DRAG,
        ));
        let mut input = InputState::new();
        let pos = Point::new(20., 20.);
        let down = InputEvent::PointerDown {
            pos,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.1,
        };
        input.handle(down, &hits);
        input.handle(
            InputEvent::PointerMove {
                pos: Point::new(40., 20.),
                time: 0.2,
            },
            &hits,
        );
        assert!(input.is_dragging(id));
        let cancel = input.handle(InputEvent::PointerCancel, &hits);
        assert!(cancel.contains(&UiEvent::Cancel(id)));
        assert!(!cancel.contains(&UiEvent::Escape));
        assert!(input.handle(InputEvent::PointerCancel, &hits).is_empty());
        assert!(!input
            .handle(
                InputEvent::PointerUp {
                    pos,
                    button: PointerButton::Primary,
                    time: 0.3
                },
                &hits
            )
            .iter()
            .any(|event| matches!(event, UiEvent::Click { .. } | UiEvent::DragEnd { .. })));
        input.handle(down, &hits);
        let again = input.handle(down, &hits);
        assert!(matches!(again.first(),Some(UiEvent::Cancel(old)) if *old==id));
        assert!(matches!(
            again.last(),
            Some(UiEvent::Press { click_count: 1, .. })
        ));
    }

    #[test]
    fn a_second_button_cannot_take_a_drag_away_from_its_owner() {
        let mut hits = HitStack::new();
        let a = WidgetId::named("held");
        let b = WidgetId::named("other");
        for (id, x) in [(a, 0.), (b, 50.)] {
            hits.add(HitRegion::new(
                id,
                Rect::new(x, 0., 40., 40.),
                Sense::CLICK | Sense::DRAG,
            ));
        }
        let mut input = InputState::new();
        let held = Point::new(10., 20.);
        let other = Point::new(60., 20.);
        let down = |pos, button, time| InputEvent::PointerDown {
            pos,
            button,
            mods: Modifiers::default(),
            time,
        };
        input.handle(down(held, PointerButton::Primary, 0.1), &hits);
        input.handle(
            InputEvent::PointerMove {
                pos: other,
                time: 0.2,
            },
            &hits,
        );
        assert!(input.is_dragging(a));
        let events = input.handle(down(other, PointerButton::Secondary, 0.3), &hits);
        assert!(!events.iter().any(|e| matches!(e, UiEvent::Press { .. })));
        input.handle(
            InputEvent::PointerUp {
                pos: other,
                button: PointerButton::Secondary,
                time: 0.4,
            },
            &hits,
        );
        input.handle(InputEvent::PointerLeave, &hits);
        assert!(input.is_dragging(a));
        let end = input.handle(
            InputEvent::PointerUp {
                pos: other,
                button: PointerButton::Primary,
                time: 0.5,
            },
            &hits,
        );
        assert!(end
            .iter()
            .any(|e| matches!(e, UiEvent::DragEnd { id, .. } if *id == a)));
        assert!(input.captured().is_none());
    }

    #[test]
    fn delayed_drag_activation_preserves_the_full_path_and_click_slop() {
        let mut hits = HitStack::new();
        let knob = WidgetId::named("test.scrub");
        hits.add(HitRegion::new(
            knob,
            Rect::new(0., 0., 60., 60.),
            Sense::CLICK | Sense::DRAG,
        ));
        let origin = Point::new(30., 30.);
        for (path, want) in [
            (&[2.][..], false),
            (&[12.][..], true),
            (&[2., 4., 6., 8., 10., 12.][..], true),
            (&[-2., 1., -2., 5., 3., 12.][..], true),
        ] {
            let mut input = InputState::new();
            input.handle(
                InputEvent::PointerDown {
                    pos: origin,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time: 0.,
                },
                &hits,
            );
            let mut sum = 0.;
            let mut started = 0;
            let mut pos = origin;
            for (idx, dy) in path.iter().enumerate() {
                pos = Point::new(origin.x, origin.y + dy);
                let events = input.handle(
                    InputEvent::PointerMove {
                        pos,
                        time: (idx + 1) as f64 * 0.01,
                    },
                    &hits,
                );
                for event in events {
                    match event {
                        UiEvent::DragStart { .. } => started += 1,
                        UiEvent::DragMove { delta, total, .. } => {
                            sum += delta.y;
                            assert_eq!(sum, total.y, "path={path:?}");
                        }
                        _ => {}
                    }
                }
            }
            let end = input.handle(
                InputEvent::PointerUp {
                    pos,
                    button: PointerButton::Primary,
                    time: 0.2,
                },
                &hits,
            );
            assert_eq!(started, usize::from(want));
            assert_eq!(sum, if want { 12. } else { 0. });
            assert_eq!(
                end.iter().any(|e| matches!(e, UiEvent::Click { .. })),
                !want
            );
            assert_eq!(
                end.iter().any(|e| matches!(e, UiEvent::DragEnd { .. })),
                want
            );
        }
    }

    #[test]
    fn modifiers_changed_updates_mid_drag_without_breaking_capture() {
        let mut hits = HitStack::new();
        let knob = WidgetId::named("test.knob");
        hits.add(HitRegion::new(
            knob,
            Rect::new(10.0, 10.0, 40.0, 40.0),
            Sense::CLICK | Sense::DRAG,
        ));

        let mut input = InputState::new();
        let _ = input.handle(
            InputEvent::PointerDown {
                pos: Point::new(20.0, 30.0),
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.1,
            },
            &hits,
        );
        assert!(!input.modifiers().shift);
        let ev1 = input.handle(
            InputEvent::PointerMove {
                pos: Point::new(20.0, 20.0),
                time: 0.12,
            },
            &hits,
        );
        assert!(ev1.iter().any(|e| matches!(e, UiEvent::DragStart { .. })));

        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let ev_mod = input.handle(InputEvent::ModifiersChanged(shift), &hits);
        assert!(ev_mod.is_empty());
        assert!(input.modifiers().shift);
        assert!(input.is_dragging(knob));

        let ev2 = input.handle(
            InputEvent::PointerMove {
                pos: Point::new(20.0, 10.0),
                time: 0.14,
            },
            &hits,
        );
        assert!(ev2.iter().any(|e| matches!(e, UiEvent::DragMove { .. })));

        input.set_modifiers(Modifiers::default());
        assert!(!input.modifiers().shift);
        assert!(input.is_dragging(knob));
    }

    #[test]
    fn escape_cancels_active_drag_and_hover_enter_leave_stay_balanced() {
        let mut hits = HitStack::new();
        let a = WidgetId::named("test.a");
        let b = WidgetId::named("test.b");
        hits.add(HitRegion::new(
            a,
            Rect::new(0.0, 0.0, 40.0, 40.0),
            Sense::CLICK | Sense::DRAG,
        ));
        hits.add(HitRegion::new(
            b,
            Rect::new(60.0, 0.0, 40.0, 40.0),
            Sense::CLICK,
        ));

        let mut input = InputState::new();
        let ev_in = input.handle(
            InputEvent::PointerMove {
                pos: Point::new(10.0, 10.0),
                time: 0.01,
            },
            &hits,
        );
        assert_eq!(ev_in, vec![UiEvent::HoverEnter(a)]);

        let _ = input.handle(
            InputEvent::PointerDown {
                pos: Point::new(10.0, 10.0),
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.02,
            },
            &hits,
        );
        let _ = input.handle(
            InputEvent::PointerMove {
                pos: Point::new(70.0, 10.0),
                time: 0.04,
            },
            &hits,
        );
        assert!(input.is_dragging(a));

        let ev_esc = input.handle(
            InputEvent::Key {
                key: Key::Escape,
                mods: Modifiers::default(),
            },
            &hits,
        );
        assert_eq!(
            ev_esc,
            vec![
                UiEvent::Cancel(a),
                UiEvent::HoverLeave(a),
                UiEvent::HoverEnter(b),
            ]
        );
        assert!(input.captured().is_none());

        let ev_leave = input.handle(InputEvent::PointerLeave, &hits);
        assert_eq!(ev_leave, vec![UiEvent::HoverLeave(b)]);
    }
}
