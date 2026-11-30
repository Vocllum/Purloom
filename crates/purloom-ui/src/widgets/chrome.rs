use std::f32::consts::{FRAC_PI_2, PI};

use purloom_gfx::{Color, Command, Point, Rect};

use super::modal::Dismissal;
use super::{
    place_popup, snapped, window_rect, Align, Axis, Icon, MenuItem, MenuResponse, MenuState,
    Response, Scroll, FINE_WHEEL_STEP, WHEEL_STEP,
};
use crate::layout::{extent, inset, split_left, split_right, tidy};
use crate::paint::{dashed_rect, frosted_surface, tactile_pill};
use crate::theme::{
    best_text_on, ClipPaletteBank, UserClipPalette, MIN_HIT_SLOP, SPACE_1, SPACE_2, TEXT_10,
    TEXT_11, TEXT_12,
};
use crate::{Button, CursorIcon, Event, Key, Ui, WidgetId};

const POPOVER_SCRIM: u64 = u64::MAX - 30;
const POPOVER_PANEL: u64 = u64::MAX - 31;
const HEADER_PIN: u64 = u64::MAX - 40;
const HEADER_CLOSE: u64 = u64::MAX - 41;
const TAB_CLOSE_OFFSET: u64 = 10_000;
const LIST_SCROLLBAR: u64 = u64::MAX - 50;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelHeader<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub color_tag: Option<Color>,
    /// `Some(true)` = pinned, `Some(false)` = unpinned, `None` = hide pin button.
    pub pinned: Option<bool>,
    pub closable: bool,
    /// Addendum §2: drag handles remain hidden unless `edit_layout` is active.
    pub edit_layout: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelHeaderResponse {
    pub header_clicked: bool,
    pub drag_started: bool,
    pub pin_clicked: bool,
    pub close_clicked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabItem<'a> {
    pub label: &'a str,
    pub badge: Option<&'a str>,
    pub closable: bool,
    pub dirty: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabStripResponse {
    pub selected: Option<usize>,
    pub closed: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitterState {
    pub px: f32,
    pub min_a: f32,
    pub min_b: f32,
    pub default_px: f32,
}

impl SplitterState {
    pub fn clamp_to(&mut self, total: f32) {
        let total = extent(total);
        let min_a = extent(self.min_a).min(total);
        let max_a = (total - extent(self.min_b)).max(min_a);
        if !self.px.is_finite() {
            self.px = self.default_px;
        }
        self.px = self.px.clamp(min_a, max_a);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SplitterResponse {
    pub delta: f32,
    pub dragging: bool,
    pub double_clicked: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToggleKeyKind {
    #[default]
    Neutral,
    Mute,
    Solo,
    Record,
    Active,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrubSpec<'a> {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub step_per_px: f32,
    pub wheel_step: f32,
    pub display: &'a str,
    pub label: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrubResponse {
    pub base: Response,
    pub changed: Option<f32>,
    pub edit_requested: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BadgeKind {
    #[default]
    Neutral,
    Selection,
    Primary,
    Run,
    Queued,
    Warning,
    Danger,
    Info,
    Play,
    AudioRate,
    SampleHold,
    CycleCut,
    Latency {
        warn: bool,
    },
    Diag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Badge<'a> {
    pub label: &'a str,
    pub kind: BadgeKind,
}

/// Explicit text-backed clip sharing / container badges (R2-C01, D31: never color alone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipShareBadge {
    Link { index: u16, count: u16 },
    Copy,
    Unique,
    Container { children: u16 },
}

impl Ui {
    /// Theme-aware panel header bar with hidden-by-default drag grip, optional pin & close actions.
    pub fn panel_header(
        &mut self,
        id: WidgetId,
        rect: Rect,
        header: &PanelHeader,
    ) -> PanelHeaderResponse {
        let rect = snapped(tidy(rect));
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return PanelHeaderResponse::default();
        }
        let p = self.theme().palette;
        self.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle.with_alpha(0.65),
        });

        let mut rest = inset(rect, SPACE_2, 0.0);
        let mut out = PanelHeaderResponse::default();
        let close_box = if header.closable && rest.width >= 20.0 {
            let (btn, left) = split_right(rest, 20.0);
            rest = Rect::new(left.x, left.y, (left.width - SPACE_1).max(0.0), left.height);
            Some(centered_square(btn, 18.0))
        } else {
            None
        };
        let pin_box = if let Some(pinned) = header.pinned {
            if rest.width >= 20.0 {
                let (btn, left) = split_right(rest, 20.0);
                rest = Rect::new(left.x, left.y, (left.width - SPACE_1).max(0.0), left.height);
                Some((centered_square(btn, 18.0), pinned))
            } else {
                None
            }
        } else {
            None
        };

        let header_hit = self.interact(id, rest);
        out.header_clicked = header_hit.clicked;
        out.drag_started = header_hit.pressed;

        if let Some(icon_box) = close_box {
            let hit = self.interact_with_slop(id.child(HEADER_CLOSE), icon_box, MIN_HIT_SLOP);
            if hit.hovered {
                let r_ctrl = self.theme().radius(self.theme().radii.control);
                self.scene().push(Command::Rect {
                    rect: snapped(icon_box),
                    radius: r_ctrl,
                    color: p.surface_hover,
                });
            }
            self.draw_icon(
                Icon::Close,
                centered_square(icon_box, 10.0),
                p.text_secondary,
            );
            out.close_clicked = hit.clicked;
        }

        if let Some((icon_box, pinned)) = pin_box {
            let hit = self.interact_with_slop(id.child(HEADER_PIN), icon_box, MIN_HIT_SLOP);
            if pinned || hit.hovered {
                let r_ctrl = self.theme().radius(self.theme().radii.control);
                self.scene().push(Command::Rect {
                    rect: snapped(icon_box),
                    radius: r_ctrl,
                    color: if pinned {
                        p.surface_active
                    } else {
                        p.surface_hover
                    },
                });
            }
            let icon = if pinned { Icon::PinFilled } else { Icon::Pin };
            let ink = if pinned {
                p.accent_selection
            } else {
                p.text_secondary
            };
            self.draw_icon(icon, centered_square(icon_box, 11.0), ink);
            out.pin_clicked = hit.clicked;
        }

        if header.edit_layout && rest.width >= 14.0 {
            let (grip, right) = split_left(rest, 10.0);
            rest = Rect::new(
                right.x + SPACE_1,
                right.y,
                (right.width - SPACE_1).max(0.0),
                right.height,
            );
            let cx = grip.center().x;
            let cy = grip.center().y;
            for dx in [-2.0_f32, 2.0] {
                for dy in [-4.0_f32, 0.0, 4.0] {
                    self.scene().push(Command::Circle {
                        center: Point::new(cx + dx, cy + dy),
                        radius: 1.0,
                        color: p.text_muted,
                    });
                }
            }
        }

        if let Some(color) = header.color_tag {
            let (tag, right) = split_left(rest, 4.0);
            rest = Rect::new(
                right.x + SPACE_1,
                right.y,
                (right.width - SPACE_1).max(0.0),
                right.height,
            );
            self.scene().push(Command::Rect {
                rect: Rect::new(tag.x, tag.y + 5.0, 3.0, (tag.height - 10.0).max(2.0)),
                radius: 1.5,
                color,
            });
        }

        if let Some(sub) = header.subtitle {
            let title_w = self
                .text()
                .layout(header.title, TEXT_12.medium(), None)
                .width()
                .min(rest.width);
            let (title_r, sub_r) = split_left(rest, title_w + SPACE_2);
            self.label(
                title_r,
                header.title,
                TEXT_12.medium(),
                p.text_primary,
                Align::Start,
            );
            if sub_r.width >= 16.0 {
                self.label(sub_r, sub, TEXT_11, p.text_muted, Align::Start);
            }
        } else {
            self.label(
                rest,
                header.title,
                TEXT_12.medium(),
                p.text_primary,
                Align::Start,
            );
        }

        out
    }

    /// Reusable horizontal tab strip with active selection bar, dirty dot, badge, and optional close button.
    pub fn tab_strip(
        &mut self,
        id: WidgetId,
        rect: Rect,
        tabs: &[TabItem],
        active: usize,
    ) -> TabStripResponse {
        let rect = snapped(tidy(rect));
        if rect.width <= 0.0 || rect.height <= 0.0 || tabs.is_empty() {
            return TabStripResponse::default();
        }
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r_ctrl = theme.radius(theme.radii.control);
        self.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle.with_alpha(0.65),
        });

        let mut out = TabStripResponse::default();
        let tab_w = (rect.width / tabs.len() as f32).clamp(64.0, 180.0);
        self.push_clip(rect);
        for (index, tab) in tabs.iter().enumerate() {
            let cell = snapped(Rect::new(
                rect.x + index as f32 * tab_w,
                rect.y,
                tab_w.min((rect.right() - (rect.x + index as f32 * tab_w)).max(0.0)),
                rect.height,
            ));
            if cell.width <= 1.0 {
                break;
            }
            let is_active = index == active;
            let hit = self.interact(id.child(index as u64), cell);
            let mut label_rect = inset(cell, SPACE_2, 0.0);
            let close_slot = if tab.closable && label_rect.width >= 28.0 {
                let (slot, left) = split_right(label_rect, 16.0);
                label_rect = left;
                Some(slot)
            } else {
                None
            };
            let close_hit = close_slot.map(|slot| {
                self.interact_with_slop(
                    id.child(TAB_CLOSE_OFFSET + index as u64),
                    slot,
                    MIN_HIT_SLOP,
                )
            });
            if close_hit.is_some_and(|h| h.clicked) {
                out.closed = Some(index);
            } else if hit.clicked && !is_active {
                out.selected = Some(index);
            }

            let pill = Rect::new(
                cell.x + 2.0,
                cell.y + 3.0,
                (cell.width - 4.0).max(0.0),
                (cell.height - 5.0).max(0.0),
            );
            if is_active {
                if !dark {
                    self.scene().push(Command::Shadow {
                        rect: pill,
                        radius: r_ctrl,
                        blur: 4.0,
                        spread: 0.0,
                        offset: Point::new(0.0, 1.0),
                        color: p.shadow.with_alpha(0.08),
                    });
                }
                self.scene().push(Command::Rect {
                    rect: pill,
                    radius: r_ctrl,
                    color: p.surface_raised,
                });
                self.scene().push(Command::Outline {
                    rect: pill,
                    radius: r_ctrl,
                    width: 1.0,
                    color: p.border_subtle.with_alpha(0.65),
                });
                self.scene().push(Command::Rect {
                    rect: Rect::new(
                        cell.x + 6.0,
                        cell.bottom() - 2.0,
                        (cell.width - 12.0).max(0.0),
                        2.0,
                    ),
                    radius: 1.0,
                    color: p.accent_selection,
                });
            } else if hit.hovered || close_hit.is_some_and(|h| h.hovered) {
                self.scene().push(Command::Rect {
                    rect: pill,
                    radius: r_ctrl,
                    color: p.surface_hover.with_alpha(0.75),
                });
            }
            if let (Some(slot), Some(ch)) = (close_slot, close_hit) {
                let close_ink = if ch.hovered {
                    p.text_primary
                } else {
                    p.text_muted
                };
                self.draw_icon(Icon::Close, centered_square(slot, 8.0), close_ink);
            }

            if tab.dirty && label_rect.width >= 10.0 {
                let (dot, right) = split_left(label_rect, 8.0);
                label_rect = right;
                self.scene().push(Command::Circle {
                    center: dot.center(),
                    radius: 2.5,
                    color: p.accent_primary,
                });
            }

            if let Some(badge) = tab.badge {
                if label_rect.width >= 44.0 {
                    let bw = (self.text().layout(badge, TEXT_10, None).width() + 8.0).min(36.0);
                    let (b_rect, left) = split_right(label_rect, bw);
                    label_rect = left;
                    let pill = Rect::new(b_rect.x, b_rect.center().y - 7.0, b_rect.width, 14.0);
                    let r_mark = self.theme().radius(self.theme().radii.mark);
                    self.scene().push(Command::Rect {
                        rect: snapped(pill),
                        radius: r_mark,
                        color: p.surface_active,
                    });
                    self.label(pill, badge, TEXT_10.mono(), p.text_secondary, Align::Center);
                }
            }

            let (style, ink) = if is_active {
                (TEXT_12.medium(), p.text_primary)
            } else {
                (TEXT_12, p.text_secondary)
            };
            self.label(label_rect, tab.label, style, ink, Align::Start);
        }
        self.pop_clip();
        out
    }

    /// Reusable drag-resize splitter. Grip dots stay hidden unless `visible_handle` (e.g. `edit_layout`) or active/hovered.
    pub fn splitter(
        &mut self,
        id: WidgetId,
        rect: Rect,
        axis: Axis,
        state: &mut SplitterState,
        total_span: f32,
        visible_handle: bool,
    ) -> SplitterResponse {
        let rect = tidy(rect);
        let hit_rect = match axis {
            Axis::Horizontal => Rect::new(
                rect.center().x - (rect.width.max(8.0) * 0.5),
                rect.y,
                rect.width.max(8.0),
                rect.height,
            ),
            Axis::Vertical => Rect::new(
                rect.x,
                rect.center().y - (rect.height.max(8.0) * 0.5),
                rect.width,
                rect.height.max(8.0),
            ),
        };
        let hit = self.interact(id, hit_rect);
        if hit.hovered || hit.active {
            self.request_cursor(match axis {
                Axis::Horizontal => CursorIcon::ResizeHorizontal,
                Axis::Vertical => {
                    if hit.active {
                        CursorIcon::Grabbing
                    } else {
                        CursorIcon::Grab
                    }
                }
            });
        }
        let delta = match axis {
            Axis::Horizontal => hit.drag.x,
            Axis::Vertical => hit.drag.y,
        };
        let delta = if delta.is_finite() { delta } else { 0.0 };
        if hit.double_clicked {
            state.px = state.default_px;
        } else if hit.active && delta != 0.0 {
            state.px += delta;
        }
        state.clamp_to(total_span);

        let p = self.theme().palette;
        let scene = self.scene();
        let line = match axis {
            Axis::Horizontal => Rect::new(rect.center().x.round(), rect.y, 1.0, rect.height),
            Axis::Vertical => Rect::new(rect.x, rect.center().y.round(), rect.width, 1.0),
        };
        scene.push(Command::Rect {
            rect: line,
            radius: 0.0,
            color: if hit.active {
                p.accent_selection
            } else if hit.hovered {
                p.border_strong
            } else {
                p.border_subtle
            },
        });

        if visible_handle || hit.hovered || hit.active {
            let center = rect.center();
            let grip_color = if hit.active {
                p.accent_selection
            } else {
                p.text_muted
            };
            for offset in [-6.0_f32, 0.0, 6.0] {
                let pt = match axis {
                    Axis::Horizontal => Point::new(center.x, center.y + offset),
                    Axis::Vertical => Point::new(center.x + offset, center.y),
                };
                scene.push(Command::Circle {
                    center: pt,
                    radius: 1.2,
                    color: grip_color,
                });
            }
        }

        SplitterResponse {
            delta,
            dragging: hit.active,
            double_clicked: hit.double_clicked,
        }
    }

    /// Compact DAW toggle key (`M`, `S`, `R`, `A`, `I`) with >= 24 px invisible hit slop (Addendum §3 / M3d §5.1).
    pub fn toggle_key(
        &mut self,
        id: WidgetId,
        rect: Rect,
        label: &str,
        kind: ToggleKeyKind,
        on: bool,
    ) -> Response {
        let rect = tidy(rect);
        let min_slop = self.theme().layout.min_hit_slop;
        let hit = self.interact_with_slop(id, rect, min_slop);
        let (hover, press) = self.feedback(id, &hit);
        let shape = snapped(rect);
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r = theme.radius(theme.radii.control);

        let active_bg = match kind {
            ToggleKeyKind::Neutral => p.surface_active,
            ToggleKeyKind::Mute => p.state_warn,
            ToggleKeyKind::Solo => p.accent_selection,
            ToggleKeyKind::Record => p.state_rec,
            ToggleKeyKind::Active => p.state_run,
        };

        let ink = if on {
            let bg = active_bg
                .mix(p.highlight, 0.12 * hover)
                .mix(p.shadow, 0.16 * press);
            let ink = match kind {
                ToggleKeyKind::Neutral => p.text_primary,
                _ => best_text_on(
                    bg,
                    Color::rgb(0xFF, 0xFF, 0xFF),
                    Color::rgb(0x0E, 0x12, 0x18),
                ),
            };
            let scene = self.scene();
            if kind != ToggleKeyKind::Neutral {
                scene.push(Command::Shadow {
                    rect: shape,
                    radius: r,
                    blur: if dark { 6.0 } else { 4.0 },
                    spread: 0.0,
                    offset: Point::new(0.0, 0.0),
                    color: active_bg.with_alpha(if dark { 0.36 } else { 0.20 }),
                });
            }
            scene.push(Command::Gradient {
                rect: shape,
                radius: r,
                top: bg.mix(p.highlight, 0.14),
                bottom: bg.mix(p.shadow, 0.08),
            });
            if shape.width > r * 2.0 + 2.0 {
                scene.push(Command::Rect {
                    rect: Rect::new(shape.x + r, shape.y + 0.5, shape.width - r * 2.0, 1.0),
                    radius: 0.0,
                    color: p.highlight.with_alpha(if dark { 0.24 } else { 0.32 }),
                });
            }
            scene.push(Command::Outline {
                rect: shape,
                radius: r,
                width: 1.0,
                color: bg.mix(p.shadow, if dark { 0.22 } else { 0.16 }),
            });
            ink
        } else {
            tactile_pill(
                self.scene(),
                shape,
                r,
                false,
                (hover + press * 0.4).min(1.0),
                &theme,
            );
            p.text_secondary
        };

        self.label(shape, label, TEXT_10.medium(), ink, Align::Center);
        Response::from(hit)
    }

    /// Inline vertical-drag numeric scrubber (tempo, send level, loop length, LCH value).
    pub fn value_scrubber(&mut self, id: WidgetId, rect: Rect, spec: &ScrubSpec) -> ScrubResponse {
        let rect = tidy(rect);
        let hit = self.interact(id, rect);
        if hit.hovered || hit.active {
            self.request_cursor(if hit.active {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
        let (hover, _) = self.feedback(id, &hit);
        let (lo, hi) = if spec.min <= spec.max {
            (spec.min, spec.max)
        } else {
            (spec.max, spec.min)
        };
        let cur = if spec.value.is_finite() {
            spec.value.clamp(lo, hi)
        } else {
            lo
        };
        let def = if spec.default.is_finite() {
            spec.default.clamp(lo, hi)
        } else {
            cur
        };
        let mut next = if hit.double_clicked {
            def
        } else {
            let dy = if hit.drag.y.is_finite() {
                hit.drag.y
            } else {
                0.0
            };
            let step = if spec.step_per_px.is_finite() {
                spec.step_per_px
            } else {
                0.0
            };
            cur + (-dy) * step
        };
        if hit.wheel.is_finite() && hit.wheel != 0.0 && spec.wheel_step.is_finite() {
            let scale = if hit.modifiers.shift {
                FINE_WHEEL_STEP / WHEEL_STEP
            } else {
                1.0
            };
            next += hit.wheel * spec.wheel_step * scale;
        }
        let next = next.clamp(lo, hi);
        let changed = ((next - cur).abs() > 1.0e-6).then_some(next);
        let edit_requested = hit.clicked && hit.modifiers.primary();

        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let shape = snapped(rect);
        let r = theme.radius(theme.radii.control);
        let scene = self.scene();
        if hit.active {
            scene.push(Command::Shadow {
                rect: shape,
                radius: r,
                blur: 4.0,
                spread: 1.0,
                offset: Point::new(0.0, 0.0),
                color: p
                    .accent_selection
                    .with_alpha(if dark { 0.34 } else { 0.22 }),
            });
        }
        let base_well = p.shell_inset.mix(p.surface_hover, 0.45 * hover);
        scene.push(Command::Gradient {
            rect: shape,
            radius: r,
            top: base_well.mix(p.shadow, if dark { 0.16 } else { 0.04 }),
            bottom: base_well,
        });
        scene.push(Command::Outline {
            rect: shape,
            radius: r,
            width: 1.0,
            color: if hit.active {
                p.accent_selection
            } else if hit.hovered {
                p.border_strong.with_alpha(0.80)
            } else {
                p.border_subtle.with_alpha(0.70)
            },
        });
        let inner = inset(shape, SPACE_2, 0.0);
        if let Some(label) = spec.label {
            let lw = self
                .text()
                .layout(label, TEXT_10, None)
                .width()
                .min(inner.width * 0.5);
            let (l_rect, v_rect) = split_left(inner, lw + SPACE_1);
            self.label(l_rect, label, TEXT_10, p.text_muted, Align::Start);
            self.label(
                v_rect,
                spec.display,
                TEXT_11.mono().tabular(),
                p.text_primary,
                Align::End,
            );
        } else {
            self.label(
                inner,
                spec.display,
                TEXT_11.mono().tabular(),
                p.text_primary,
                Align::Center,
            );
        }

        let mut base = Response::from(hit);
        base.changed = changed;
        ScrubResponse {
            base,
            changed,
            edit_requested,
        }
    }

    /// Semantic DAW badge / chip with guaranteed text contrast.
    pub fn badge(&mut self, id: Option<WidgetId>, rect: Rect, badge: &Badge) -> Response {
        let rect = snapped(tidy(rect));
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return Response::default();
        }
        let response = id
            .map(|widget_id| Response::from(self.interact_with_slop(widget_id, rect, MIN_HIT_SLOP)))
            .unwrap_or_default();
        let p = self.theme().palette;
        let r = self.theme().radius(self.theme().radii.control);
        let (bg, border, ink) = match badge.kind {
            BadgeKind::Neutral => (
                p.surface_active,
                p.border_subtle.with_alpha(0.60),
                p.text_secondary,
            ),
            BadgeKind::Selection => (p.accent_selection, p.accent_selection, p.text_on_selection),
            BadgeKind::Primary => (p.accent_primary, p.accent_primary, p.text_on_primary),
            BadgeKind::Run => (
                p.state_run,
                p.state_run,
                best_text_on(
                    p.state_run,
                    Color::rgb(0xFF, 0xFF, 0xFF),
                    Color::rgb(0x0E, 0x12, 0x18),
                ),
            ),
            BadgeKind::Queued => (
                p.state_queued,
                p.state_queued,
                best_text_on(
                    p.state_queued,
                    Color::rgb(0xFF, 0xFF, 0xFF),
                    Color::rgb(0x0E, 0x12, 0x18),
                ),
            ),
            BadgeKind::Warning | BadgeKind::Play | BadgeKind::Diag => (
                p.state_warn,
                p.state_warn,
                best_text_on(
                    p.state_warn,
                    Color::rgb(0xFF, 0xFF, 0xFF),
                    Color::rgb(0x0E, 0x12, 0x18),
                ),
            ),
            BadgeKind::Danger => (
                p.state_rec,
                p.state_rec,
                best_text_on(
                    p.state_rec,
                    Color::rgb(0xFF, 0xFF, 0xFF),
                    Color::rgb(0x0E, 0x12, 0x18),
                ),
            ),
            BadgeKind::Info => (
                p.accent_info,
                p.accent_info,
                best_text_on(
                    p.accent_info,
                    Color::rgb(0xFF, 0xFF, 0xFF),
                    Color::rgb(0x0E, 0x12, 0x18),
                ),
            ),
            BadgeKind::AudioRate => (
                p.signal_audio_rate_mod,
                p.signal_audio_rate_mod,
                best_text_on(
                    p.signal_audio_rate_mod,
                    Color::rgb(0xFF, 0xFF, 0xFF),
                    Color::rgb(0x0E, 0x12, 0x18),
                ),
            ),
            BadgeKind::SampleHold => (p.surface_active, p.signal_control, p.text_primary),
            BadgeKind::CycleCut => (p.surface_active, p.accent_info, p.text_primary),
            BadgeKind::Latency { warn } => {
                if warn {
                    (
                        p.latency_warn,
                        p.latency_warn,
                        best_text_on(
                            p.latency_warn,
                            Color::rgb(0xFF, 0xFF, 0xFF),
                            Color::rgb(0x0E, 0x12, 0x18),
                        ),
                    )
                } else {
                    (
                        p.surface_active,
                        p.border_subtle.with_alpha(0.60),
                        p.latency_ok,
                    )
                }
            }
        };
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: r,
            color: bg,
        });
        scene.push(Command::Outline {
            rect,
            radius: r,
            width: 1.0,
            color: border,
        });
        self.label(
            inset(rect, SPACE_1, 0.0),
            badge.label,
            TEXT_10.medium().tabular(),
            ink,
            Align::Center,
        );
        response
    }

    /// Renders an explicit text-labeled `LINK`, `COPY`, `UNIQUE`, or `GROUP` clip badge (R2-C01, D31).
    pub fn clip_share_badge(&mut self, rect: Rect, share: ClipShareBadge) {
        let text;
        let (label, kind) = match share {
            ClipShareBadge::Link { index, count } => {
                text = if count > 1 && index > 0 {
                    format!("LINK {index}/{count}")
                } else if count > 1 {
                    format!("LINK \u{00D7}{count}")
                } else {
                    "LINK".to_owned()
                };
                (text.as_str(), BadgeKind::Selection)
            }
            ClipShareBadge::Copy => ("COPY", BadgeKind::Neutral),
            ClipShareBadge::Unique => ("UNIQUE", BadgeKind::Info),
            ClipShareBadge::Container { children } => {
                text = format!("GROUP ({children})");
                (text.as_str(), BadgeKind::Play)
            }
        };
        self.badge(None, rect, &Badge { label, kind });
    }

    /// Renders the `↵ Arranger` track arbitration chip (R2-F03 / WL-1).
    pub fn back_to_arranger_chip(&mut self, id: WidgetId, rect: Rect, active: bool) -> Response {
        let kind = if active {
            BadgeKind::Run
        } else {
            BadgeKind::Neutral
        };
        self.badge(
            Some(id),
            rect,
            &Badge {
                label: "\u{21B5} Arranger",
                kind,
            },
        )
    }

    /// Circular progress ring for quantized launch countdowns (`Some(0..=1)`) or indeterminate loading (`None`).
    pub fn progress_ring(&mut self, rect: Rect, fraction: Option<f32>, color: Color) {
        let rect = tidy(rect);
        let diameter = rect.width.min(rect.height);
        if diameter < 4.0 {
            return;
        }
        let radius = (diameter * 0.5 - 1.5).max(1.0);
        let center = rect.center();
        let track_color = self.theme().palette.border_strong.with_alpha(0.5);
        let (start, sweep) = match fraction {
            Some(frac) => {
                let f = if frac.is_finite() {
                    frac.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (-FRAC_PI_2, f * 2.0 * PI)
            }
            None => {
                let phase = (self.now() * 1.4).rem_euclid(1.0) as f32;
                (-FRAC_PI_2 + phase * 2.0 * PI, 0.75 * PI)
            }
        };
        let scene = self.scene();
        scene.push(Command::Arc {
            center,
            radius,
            start: 0.0,
            sweep: 2.0 * PI,
            width: 1.5,
            color: track_color,
        });
        if sweep.abs() > 1.0e-3 {
            scene.push(Command::Arc {
                center,
                radius,
                start,
                sweep,
                width: 2.0,
                color,
            });
        }
    }

    /// Draws a crisp dashed outline (used for linked clip alias highlights and empty launcher slots).
    pub fn dashed_outline(
        &mut self,
        rect: Rect,
        dash_len: f32,
        gap_len: f32,
        width: f32,
        color: Color,
    ) {
        dashed_rect(self.scene(), tidy(rect), dash_len, gap_len, width, color);
    }

    /// Renders a 1×8 user clip color picker with mandatory short text labels (never color alone, D31).
    pub fn swatch_picker(
        &mut self,
        id: WidgetId,
        rect: Rect,
        palette: &UserClipPalette,
        bank: ClipPaletteBank,
        selected: Option<usize>,
    ) -> Option<usize> {
        let rect = tidy(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        let swatches = palette.bank(bank);
        let gap = SPACE_1;
        let cell_w = ((rect.width - gap * 7.0) / 8.0).max(1.0);
        let p = self.theme().palette;
        let r = self.theme().radius(self.theme().radii.control);
        let mut chosen = None;
        for (index, swatch) in swatches.iter().enumerate() {
            let cell = snapped(Rect::new(
                rect.x + index as f32 * (cell_w + gap),
                rect.y,
                cell_w,
                rect.height,
            ));
            let hit = self.interact(id.child(index as u64), cell);
            if hit.clicked {
                chosen = Some(index);
            }
            let is_selected = selected == Some(index);
            let scene = self.scene();
            scene.push(Command::Rect {
                rect: cell,
                radius: r,
                color: swatch.color,
            });
            scene.push(Command::Outline {
                rect: cell,
                radius: r,
                width: if is_selected { 2.0 } else { 1.0 },
                color: if is_selected {
                    p.text_primary
                } else {
                    p.border_subtle
                },
            });
            let ink = best_text_on(
                swatch.color,
                Color::rgb(0xFF, 0xFF, 0xFF),
                Color::rgb(0x0E, 0x12, 0x18),
            );
            self.label(
                cell,
                swatch.short_label,
                TEXT_10.medium(),
                ink,
                Align::Center,
            );
        }
        chosen
    }

    /// Theme-aware checkbox control with >= 24 px vertical hit height.
    pub fn checkbox(&mut self, id: WidgetId, rect: Rect, label: &str, checked: bool) -> Response {
        let rect = tidy(rect);
        let hit = self.interact_with_slop(id, rect, MIN_HIT_SLOP);
        let (hover, _) = self.feedback(id, &hit);
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r_mark = theme.radius(theme.radii.mark).max(3.5);
        let box_size = 16.0_f32.min(rect.height).min(rect.width);
        let box_rect = snapped(Rect::new(
            rect.x,
            rect.y + (rect.height - box_size) * 0.5,
            box_size,
            box_size,
        ));
        {
            let scene = self.scene();
            if checked {
                scene.push(Command::Shadow {
                    rect: box_rect,
                    radius: r_mark,
                    blur: 4.0,
                    spread: 0.0,
                    offset: Point::new(0.0, 1.0),
                    color: p
                        .accent_selection
                        .with_alpha(if dark { 0.30 } else { 0.16 }),
                });
                scene.push(Command::Gradient {
                    rect: box_rect,
                    radius: r_mark,
                    top: p.accent_selection.mix(p.highlight, 0.14 + 0.08 * hover),
                    bottom: p.accent_selection,
                });
                let c = box_rect.center();
                let u = box_size / 16.0;
                scene.push(Command::Line {
                    from: Point::new(c.x - 4.0 * u, c.y + 0.2 * u),
                    to: Point::new(c.x - 1.0 * u, c.y + 3.2 * u),
                    width: 1.8,
                    color: p.text_on_selection,
                });
                scene.push(Command::Line {
                    from: Point::new(c.x - 1.0 * u, c.y + 3.2 * u),
                    to: Point::new(c.x + 4.5 * u, c.y - 3.2 * u),
                    width: 1.8,
                    color: p.text_on_selection,
                });
            } else {
                tactile_pill(scene, box_rect, r_mark, false, hover, &theme);
            }
        }
        let text_rect = Rect::new(
            box_rect.right() + SPACE_2,
            rect.y,
            (rect.right() - (box_rect.right() + SPACE_2)).max(0.0),
            rect.height,
        );
        self.label(text_rect, label, TEXT_12, p.text_primary, Align::Start);
        Response::from(hit)
    }

    /// Virtualized vertical list: only invokes `draw_row` for visible indices, with wheel + scrollbar.
    pub fn virtual_list(
        &mut self,
        id: WidgetId,
        rect: Rect,
        row_height: f32,
        count: usize,
        scroll: &mut Scroll,
        mut draw_row: impl FnMut(&mut Ui, usize, Rect),
    ) {
        let rect = tidy(rect);
        let row_height = row_height.max(1.0);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let bar_w = 10.0_f32.min(rect.width * 0.25);
        let (bar, list_area) = split_right(rect, bar_w);
        let content_h = count as f32 * row_height;
        let wheel = self.wheel_over(list_area);
        if wheel != 0.0 {
            scroll.offset = crate::wheel_offset(content_h, list_area.height, scroll.offset, wheel);
        }
        scroll.offset = scroll
            .offset
            .clamp(0.0, (content_h - list_area.height).max(0.0));
        let first = (scroll.offset / row_height).floor().max(0.0) as usize;
        let visible = (list_area.height / row_height).ceil() as usize + 1;
        self.push_clip(list_area);
        for index in (first..count).take(visible) {
            let y = list_area.y + index as f32 * row_height - scroll.offset;
            let row_rect = Rect::new(list_area.x, y, list_area.width, row_height);
            draw_row(self, index, row_rect);
        }
        self.pop_clip();
        self.scrollbar(
            id.child(LIST_SCROLLBAR),
            bar,
            Axis::Vertical,
            content_h,
            list_area.height,
            scroll,
        );
    }

    /// Convenience wrapper for a right-click / anchored context menu.
    pub fn context_menu(
        &mut self,
        id: WidgetId,
        items: &[MenuItem],
        state: &mut MenuState,
    ) -> MenuResponse {
        self.menu(id, items, state)
    }

    /// Opens an anchored floating popover on the overlay layer without a dark modal scrim.
    /// Pair with `end_popover()`; returns the placed inner content rect.
    pub fn begin_popover(&mut self, id: WidgetId, anchor: Rect, size: (f32, f32)) -> Rect {
        let window = window_rect(self);
        let placed = snapped(place_popup(anchor, size, window));
        self.begin_overlay();
        let outside = [Button::Primary, Button::Secondary, Button::Middle]
            .into_iter()
            .any(|btn| {
                self.interact_button(id.child(POPOVER_SCRIM), window, btn)
                    .pressed
            });
        self.interact(id.child(POPOVER_PANEL), placed);
        let escapes = self
            .events()
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            })
            .count();
        self.popovers.push(Dismissal { outside, escapes });
        let theme = self.theme().clone();
        let r_panel = theme.radius(theme.radii.panel);
        if placed.width <= 0.0 || placed.height <= 0.0 {
            self.scene().push(Command::Rect {
                rect: placed,
                radius: r_panel,
                color: theme.palette.surface_floating,
            });
        } else {
            frosted_surface(self.scene(), placed, r_panel, &theme, false);
        }
        inset(placed, SPACE_2, SPACE_2)
    }

    /// Closes the innermost `begin_popover`; returns true when dismissed by outside press or Escape.
    pub fn end_popover(&mut self) -> bool {
        let Some(dismissal) = self.popovers.pop() else {
            return false;
        };
        self.end_overlay();
        dismissal.outside || dismissal.escapes > 0
    }

    /// Draws a lightweight floating tooltip anchored near `anchor` on the overlay layer.
    pub fn tooltip(&mut self, anchor: Rect, text: &str) {
        if text.is_empty() {
            return;
        }
        let layout = self.text().layout(text, TEXT_11, Some(280.0));
        let size = (
            layout.width() + 2.0 * SPACE_2,
            layout.height() + 2.0 * SPACE_1,
        );
        let placed = snapped(place_popup(anchor, size, window_rect(self)));
        let theme = self.theme().clone();
        let p = theme.palette;
        let r = theme.radius(theme.radii.control).max(8.0);
        self.begin_overlay();
        frosted_surface(self.scene(), placed, r, &theme, false);
        self.paragraph(
            inset(placed, SPACE_2, SPACE_1),
            text,
            TEXT_11,
            p.text_primary,
        );
        self.end_overlay();
    }
}

fn centered_square(rect: Rect, side: f32) -> Rect {
    let side = side.min(rect.width).min(rect.height).max(0.0);
    Rect::new(
        rect.x + (rect.width - side) * 0.5,
        rect.y + (rect.height - side) * 0.5,
        side,
        side,
    )
}
