use purloom_gfx::{Backdrop as GfxBackdrop, Color, Command, Point, Rect};

use super::{one_line, reach, window_rect};
use crate::theme::{
    SPACE_2, SPACE_3, SPACE_4, TEXT_13, TOAST_BOTTOM_CLEARANCE, TOAST_EDGE, TOAST_HEIGHT,
    TOAST_MAX_LINES, TOAST_MAX_TOTAL_LINES, TOAST_MAX_WIDTH, TOAST_MIN_WIDTH,
};
use crate::{TextLayout, Ui, WidgetId};

const TOAST: WidgetId = WidgetId::new("purloom.toast");
const MAX_TOASTS: usize = 3;
const INFO_SECONDS: f64 = 4.0;
const ERROR_SECONDS: f64 = 8.0;
const LINE_SECONDS: f64 = 2.0;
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

fn lifetime(kind: ToastKind, lines: usize) -> f64 {
    let base = match kind {
        ToastKind::Info => INFO_SECONDS,
        ToastKind::Error => ERROR_SECONDS,
    };
    base + LINE_SECONDS * lines.saturating_sub(1) as f64
}

fn rows(layout: &TextLayout) -> usize {
    layout.line_count().max(1)
}

fn lines_in(shown: &[(Toast, TextLayout)]) -> usize {
    shown.iter().map(|(_, layout)| rows(layout)).sum()
}

impl Ui {
    /// Draws the toasts at the bottom right in an overlay above what was drawn before it and drops the expired, the clicked and the over-budget ones.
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
        if toasts.items.is_empty() {
            return;
        }
        let window = window_rect(self);
        let right = if right.is_finite() {
            right.clamp(window.x, window.right())
        } else {
            window.right()
        };
        let max_width = (right - SPACE_4 - window.x).clamp(TOAST_MIN_WIDTH, TOAST_MAX_WIDTH);
        let wrap = (max_width - 2.0 * SPACE_3).max(1.0);
        let age = |toast: &Toast| if ticking { now - toast.born } else { 0.0 };
        let mut shown: Vec<(Toast, TextLayout)> = Vec::new();
        for toast in std::mem::take(&mut toasts.items) {
            let layout = self
                .text()
                .clamped(&toast.text, TEXT_13, wrap, TOAST_MAX_LINES);
            if age(&toast) < lifetime(toast.kind, rows(&layout)) {
                shown.push((toast, layout));
            }
        }
        while shown.len() > 1 && lines_in(&shown) > TOAST_MAX_TOTAL_LINES {
            let oldest_info = shown
                .iter()
                .position(|(toast, _)| toast.kind == ToastKind::Info);
            shown.remove(oldest_info.unwrap_or(0));
        }
        if shown.is_empty() {
            return;
        }
        self.begin_overlay();
        let mut clicked = Vec::new();
        let mut bottom = window.bottom() - TOAST_BOTTOM_CLEARANCE;
        for (toast, layout) in shown.iter().rev() {
            let lines = rows(layout);
            let height = TOAST_HEIGHT + TEXT_13.line_height * (lines - 1) as f32;
            let width = (layout.width() + 2.0 * SPACE_3).clamp(TOAST_MIN_WIDTH, max_width);
            let rect = Rect::new(right - SPACE_4 - width, bottom - height, width, height);
            bottom = rect.y - SPACE_2;
            if self.interact(TOAST.child(toast.serial), rect).clicked {
                clicked.push(toast.serial);
            }
            let remaining = lifetime(toast.kind, lines) - age(toast);
            let alpha = (remaining / FADE_SECONDS).clamp(0.0, 1.0) as f32;
            let fade = |color: Color| color.with_alpha(color.a * alpha);
            let theme = self.theme().clone();
            let p = theme.palette;
            let dark = theme.is_dark();
            let r_ctrl = theme.radius(theme.radii.control);
            let r_panel = theme.radius(theme.radii.panel);
            let blur_radius = theme.material.effective_blur_radius();
            let (scene, system) = self.parts();
            if theme.material.allow_glass_blur && blur_radius > 0.5 {
                scene.push(Command::Shadow {
                    rect,
                    radius: r_panel,
                    blur: if dark { 20.0 } else { 16.0 },
                    spread: 0.0,
                    offset: Point::new(0.0, 5.0),
                    color: fade(p.shadow.with_alpha(if dark { 0.52 } else { 0.14 })),
                });
                scene.push(Command::PushRoundedClip {
                    rect,
                    radius: r_panel,
                });
                scene.push(Command::PushLayer {
                    bounds: rect,
                    opacity: 1.0,
                    backdrop: Some(GfxBackdrop::Blur {
                        radius: blur_radius.min(14.0),
                    }),
                });
                scene.push(Command::Rect {
                    rect,
                    radius: r_panel,
                    color: fade(
                        p.surface_floating
                            .with_alpha(if dark { 0.82 } else { 0.86 }),
                    ),
                });
                scene.push(Command::PopLayer);
                scene.push(Command::PopClip);
                scene.push(Command::Outline {
                    rect,
                    radius: r_panel,
                    width: 1.0,
                    color: fade(p.border_strong.with_alpha(0.60)),
                });
                if toast.kind == ToastKind::Error {
                    scene.push(Command::Rect {
                        rect: Rect::new(
                            rect.x,
                            rect.y + 4.0,
                            TOAST_EDGE,
                            (rect.height - 8.0).max(2.0),
                        ),
                        radius: 1.0,
                        color: fade(p.accent_record),
                    });
                }
            } else {
                // Opaque mode preserves exact command order ([Rect, Outline, ErrorEdge]) for modal_toast tests.
                scene.push(Command::Rect {
                    rect,
                    radius: r_ctrl,
                    color: fade(p.surface_floating),
                });
                scene.push(Command::Outline {
                    rect,
                    radius: r_ctrl,
                    width: 1.0,
                    color: fade(p.border_strong),
                });
                if toast.kind == ToastKind::Error {
                    scene.push(Command::Rect {
                        rect: Rect::new(rect.x, rect.y, TOAST_EDGE, rect.height),
                        radius: 0.0,
                        color: fade(p.accent_record),
                    });
                }
                if rect.width > r_ctrl * 2.0 + 4.0 {
                    scene.push(Command::Line {
                        from: Point::new(rect.x + r_ctrl, rect.y + 0.5),
                        to: Point::new(rect.right() - r_ctrl, rect.y + 0.5),
                        width: 1.0,
                        color: fade(p.highlight.with_alpha(if dark { 0.14 } else { 0.72 })),
                    });
                }
            }
            let y = rect.y + (TOAST_HEIGHT - TEXT_13.line_height) / 2.0;
            let origin = Point::new(reach(rect.x + SPACE_3), reach(y));
            system.draw(scene, layout, origin, fade(p.text_primary));
        }
        self.end_overlay();
        toasts.items = shown
            .into_iter()
            .map(|(toast, _)| toast)
            .filter(|toast| !clicked.contains(&toast.serial))
            .collect();
    }
}
