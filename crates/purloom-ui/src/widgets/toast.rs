use purloom_gfx::{Color, Command, Point, Rect};

use super::{one_line, reach, window_rect};
use crate::theme::{
    ACCENT_RECORD, BORDER_STRONG, RADIUS_CONTROL, SPACE_2, SPACE_3, SPACE_4, SURFACE_RAISED,
    TEXT_13, TEXT_PRIMARY, TOAST_BOTTOM_CLEARANCE, TOAST_EDGE, TOAST_HEIGHT, TOAST_MAX_WIDTH,
    TOAST_MIN_WIDTH,
};
use crate::{Ui, WidgetId};

const TOAST: WidgetId = WidgetId::new("purloom.toast");
const MAX_TOASTS: usize = 3;
const INFO_SECONDS: f64 = 4.0;
const ERROR_SECONDS: f64 = 8.0;
const FADE_SECONDS: f64 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Error,
}

#[derive(Debug)]
struct Toast {
    serial: u64,
    text: String,
    kind: ToastKind,
    born: f64,
}

/// Keep one per window across frames and call `Ui::toasts` every frame while it is not empty.
#[derive(Debug, Default)]
pub struct Toasts {
    next: u64,
    items: Vec<Toast>,
}

impl Toasts {
    /// `now` is on the clock of `Ui::begin_frame`; a `now` that is not finite or ahead of it starts the toast at the first frame with a finite clock that draws it.
    pub fn push(&mut self, text: &str, kind: ToastKind, now: f64) {
        while self.items.len() >= MAX_TOASTS {
            self.items.remove(0);
        }
        self.items.push(Toast {
            serial: self.next,
            text: one_line(text).into_owned(),
            kind,
            born: now,
        });
        self.next = self.next.wrapping_add(1);
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }
}

fn lifetime(kind: ToastKind) -> f64 {
    match kind {
        ToastKind::Info => INFO_SECONDS,
        ToastKind::Error => ERROR_SECONDS,
    }
}

impl Ui {
    /// Draws the toasts at the bottom right in an overlay above what was drawn before it and drops the expired and the clicked ones.
    pub fn toasts(&mut self, toasts: &mut Toasts) {
        let right = window_rect(self).right();
        self.toasts_to(toasts, right);
    }

    /// Like `toasts`, with the stack's right edge at `right`, cut to the window.
    pub fn toasts_to(&mut self, toasts: &mut Toasts, right: f32) {
        let now = self.now();
        let ticking = now.is_finite();
        if ticking {
            for toast in &mut toasts.items {
                if !(toast.born.is_finite() && toast.born <= now) {
                    toast.born = now;
                }
            }
        }
        let age = |toast: &Toast| if ticking { now - toast.born } else { 0.0 };
        toasts
            .items
            .retain(|toast| age(toast) < lifetime(toast.kind));
        if toasts.items.is_empty() {
            return;
        }
        let window = window_rect(self);
        let right = if right.is_finite() {
            right.clamp(window.x, window.right())
        } else {
            window.right()
        };
        let layouts: Vec<_> = toasts
            .items
            .iter()
            .map(|toast| {
                self.text()
                    .truncated(&toast.text, TEXT_13, TOAST_MAX_WIDTH - 2.0 * SPACE_3)
            })
            .collect();
        self.begin_overlay();
        let mut clicked = Vec::new();
        let mut bottom = window.bottom() - TOAST_BOTTOM_CLEARANCE;
        for (toast, layout) in toasts.items.iter().zip(&layouts).rev() {
            let width = (layout.width() + 2.0 * SPACE_3).clamp(TOAST_MIN_WIDTH, TOAST_MAX_WIDTH);
            let rect = Rect::new(
                right - SPACE_4 - width,
                bottom - TOAST_HEIGHT,
                width,
                TOAST_HEIGHT,
            );
            bottom = rect.y - SPACE_2;
            if self.interact(TOAST.child(toast.serial), rect).clicked {
                clicked.push(toast.serial);
            }
            let remaining = lifetime(toast.kind) - age(toast);
            let alpha = (remaining / FADE_SECONDS).clamp(0.0, 1.0) as f32;
            let fade = |color: Color| color.with_alpha(color.a * alpha);
            let (scene, system) = self.parts();
            scene.push(Command::Rect {
                rect,
                radius: RADIUS_CONTROL,
                color: fade(SURFACE_RAISED),
            });
            scene.push(Command::Outline {
                rect,
                radius: RADIUS_CONTROL,
                width: 1.0,
                color: fade(BORDER_STRONG),
            });
            if toast.kind == ToastKind::Error {
                scene.push(Command::Rect {
                    rect: Rect::new(rect.x, rect.y, TOAST_EDGE, rect.height),
                    radius: 0.0,
                    color: fade(ACCENT_RECORD),
                });
            }
            let y = rect.y + (TOAST_HEIGHT - TEXT_13.line_height) / 2.0;
            let origin = Point::new(reach(rect.x + SPACE_3), reach(y));
            system.draw(scene, layout, origin, fade(TEXT_PRIMARY));
        }
        self.end_overlay();
        toasts
            .items
            .retain(|toast| !clicked.contains(&toast.serial));
    }
}
