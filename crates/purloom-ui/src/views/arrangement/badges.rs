#![allow(dead_code)]

use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};

use crate::paint::dashed_rect;
use crate::theme::{
    best_text_on, composite_over, CLIP_NAME_HEIGHT, MIN_HIT_SLOP, RADIUS_CONTROL, RADIUS_PANEL,
    RADIUS_PILL, SPACE_1, SPACE_2, TEXT_10, TEXT_11,
};
use crate::{Align, ButtonKind, Response, Ui, WidgetId};

use super::frame::fill;
use super::model::WaveLook;
use super::zones::{gain_line_y, FADE_HANDLE_PX};

pub const OVERRIDE_SCRIM_ALPHA: f32 = 0.35;
const LINK_STRIPE_PX: f32 = 2.0;
const CONTAINER_OUTER_STROKE: f32 = 1.5;
const CONTAINER_INNER_INSET: f32 = 3.0;
const FADE_CURVE_SEGMENTS: usize = 12;

/// Clip sharing provenance (`COPY` default, explicit `UNIQUE`, or pooled `LINK`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShareView {
    /// Independent clip (`COPY` default semantics; no header badge unless requested).
    #[default]
    Independent,
    /// Explicitly detached from a shared pool via `Make unique`.
    Unique,
    /// Shared pool instance `index` of `count` (1-based display).
    Linked { pool: u64, index: u16, count: u16 },
}

impl ShareView {
    pub const fn pool_id(self) -> Option<u64> {
        match self {
            Self::Linked { pool, .. } => Some(pool),
            Self::Independent | Self::Unique => None,
        }
    }

    pub const fn is_linked(self) -> bool {
        matches!(self, Self::Linked { .. })
    }
}

/// Visual badge & alias-highlight model for `LINK` / `COPY` / `UNIQUE` clips.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClipLinkBadge {
    pub share: ShareView,
    pub pool_color: Option<Color>,
    pub alias_highlighted: bool,
}

impl ClipLinkBadge {
    pub const fn independent() -> Self {
        Self {
            share: ShareView::Independent,
            pool_color: None,
            alias_highlighted: false,
        }
    }

    pub const fn unique() -> Self {
        Self {
            share: ShareView::Unique,
            pool_color: None,
            alias_highlighted: false,
        }
    }

    pub const fn linked(pool: u64, index: u16, count: u16, pool_color: Option<Color>) -> Self {
        Self {
            share: ShareView::Linked { pool, index, count },
            pool_color,
            alias_highlighted: false,
        }
    }

    pub const fn with_alias_highlight(mut self, highlighted: bool) -> Self {
        self.alias_highlighted = highlighted;
        self
    }

    pub const fn copy_label() -> &'static str {
        "COPY"
    }

    /// Full text badge label (D31: never rely on color alone).
    pub fn badge_text(&self) -> Option<String> {
        match self.share {
            ShareView::Linked { index, count, .. } => Some(format!("LINK {index}/{count}")),
            ShareView::Unique => Some("UNIQUE".to_owned()),
            ShareView::Independent => None,
        }
    }

    /// Compact fallback for narrow clips or 62px launcher slots.
    pub fn compact_badge_text(&self) -> Option<String> {
        match self.share {
            ShareView::Linked { index, count, .. } => Some(format!("Lnk {index}/{count}")),
            ShareView::Unique => Some("UNQ".to_owned()),
            ShareView::Independent => None,
        }
    }

    /// Banner copy for the editor / arranger `"Make unique"` affordance when editing a linked clip.
    pub fn make_unique_banner(&self) -> Option<String> {
        match self.share {
            ShareView::Linked { count, .. } if count > 1 => {
                Some(format!("Editing {count} linked clips \u{00B7} Make unique"))
            }
            _ => None,
        }
    }
}

/// Normalized child clip span for a `ContainerClip`'s mini-lane overview.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContainerChildPreview {
    pub start_frac: f32,
    pub end_frac: f32,
    pub lane: u8,
    pub color: Color,
}

/// Visual representation of a nested `ContainerClip` (`R2-C01`).
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerLook {
    pub container_id: u64,
    pub child_count: u16,
    pub color: Color,
    pub children: Vec<ContainerChildPreview>,
    pub overview: WaveLook,
}

impl ContainerLook {
    pub fn badge_text(&self) -> String {
        format!("CONTAINER ({})", self.child_count)
    }
}

/// Non-destructive clip fade handle & curvature parameters.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FadeView {
    pub ticks: i64,
    /// Curvature in `-1.0..=1.0` (`0.0` = linear, `< 0` = concave/fast, `> 0` = convex/slow).
    pub curve: f32,
}

impl FadeView {
    pub fn new(ticks: i64, curve: f32) -> Self {
        Self {
            ticks: ticks.max(0),
            curve: if curve.is_finite() {
                curve.clamp(-1.0, 1.0)
            } else {
                0.0
            },
        }
    }

    pub fn is_active(&self) -> bool {
        self.ticks > 0
    }

    /// Evaluates fade envelope gain in `[0.0, 1.0]` at normalized progress `t` in `[0.0, 1.0]`.
    pub fn eval(&self, t: f32) -> f32 {
        if !t.is_finite() {
            return 0.0;
        }
        let t = t.clamp(0.0, 1.0);
        let c = if self.curve.is_finite() {
            self.curve.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let exponent = 2.0_f32.powf(c * 1.5);
        t.powf(exponent).clamp(0.0, 1.0)
    }
}

/// Track / device PDC latency readout badge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LatencyBadgeView {
    pub samples: u32,
    pub ms: f32,
    pub compensated: bool,
    pub constrained: bool,
    pub worst_contributor: Option<String>,
}

impl LatencyBadgeView {
    pub fn is_visible(&self) -> bool {
        self.samples > 0 || (self.ms.is_finite() && self.ms > 0.05)
    }

    pub fn label(&self) -> String {
        let ms = if self.ms.is_finite() {
            self.ms.max(0.0)
        } else {
            0.0
        };
        format!("PDC {ms:.1} ms")
    }
}

/// Paints LINK top stripe, `LINK ⛓ i/n` / `UNIQUE` badge pill, and dashed alias highlight.
/// Returns the horizontal width consumed on the right side of the clip header strip.
pub fn draw_link_decorations(
    ui: &mut Ui,
    clip_rect: Rect,
    visible: Rect,
    badge: &ClipLinkBadge,
    fallback_color: Color,
) -> f32 {
    if visible.width <= 0.0 || visible.height <= 0.0 {
        return 0.0;
    }
    let palette = ui.theme().palette;
    let pool_color = badge.pool_color.unwrap_or(fallback_color);

    if badge.share.is_linked() {
        let inset_x = 4.0_f32.min(clip_rect.width * 0.2);
        let stripe = Rect::new(
            clip_rect.x + inset_x,
            clip_rect.y + 0.5,
            (clip_rect.width - 2.0 * inset_x).max(0.0),
            LINK_STRIPE_PX,
        )
        .intersect(visible);
        if stripe.width > 0.0 && stripe.height > 0.0 {
            ui.scene().push(Command::Rect {
                rect: stripe,
                radius: 1.0,
                color: pool_color,
            });
        }
    }

    if badge.alias_highlighted {
        let outer = Rect::new(
            visible.x - 1.0,
            visible.y - 1.0,
            visible.width + 2.0,
            visible.height + 2.0,
        );
        dashed_rect(ui.scene(), outer, 4.0, 3.0, 1.5, palette.alias_highlight);
    }

    let text = if visible.width >= 104.0 {
        badge.badge_text()
    } else if visible.width >= 56.0 {
        badge.compact_badge_text()
    } else {
        None
    };

    let Some(text) = text else {
        return 0.0;
    };

    let badge_w = (text.chars().count() as f32 * 5.8 + 12.0).min((visible.width - 12.0).max(0.0));
    if badge_w < 20.0 {
        return 0.0;
    }
    let pill = Rect::new(
        (visible.right() - badge_w - SPACE_1).round(),
        (clip_rect.y + LINK_STRIPE_PX + 1.0).round(),
        badge_w.round(),
        (CLIP_NAME_HEIGHT - 3.0).max(12.0),
    )
    .intersect(visible);
    if pill.width < 16.0 || pill.height < 10.0 {
        return 0.0;
    }

    let fill_color = match badge.share {
        ShareView::Linked { .. } => pool_color.with_alpha(0.90),
        ShareView::Unique => palette.surface_raised.with_alpha(0.92),
        ShareView::Independent => return 0.0,
    };
    let composited = composite_over(fill_color, palette.surface_canvas);
    let ink = best_text_on(
        composited,
        Color::rgb(0xFF, 0xFF, 0xFF),
        Color::rgb(0x11, 0x14, 0x18),
    );
    ui.scene().push(Command::Rect {
        rect: pill,
        radius: RADIUS_PILL,
        color: fill_color,
    });
    if matches!(badge.share, ShareView::Unique) {
        ui.scene().push(Command::Outline {
            rect: pill,
            radius: RADIUS_PILL,
            width: 1.0,
            color: palette.border_strong.with_alpha(0.75),
        });
    }
    ui.label(pill, &text, TEXT_10.medium(), ink, Align::Center);
    badge_w + SPACE_2
}

/// Paints the `"Editing N linked clips · Make unique"` affordance banner and returns its button response.
pub fn draw_make_unique_banner(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    linked_count: u16,
) -> Response {
    if linked_count <= 1 || rect.width <= 0.0 || rect.height <= 0.0 {
        return Response::default();
    }
    let palette = ui.theme().palette;
    let dark = ui.theme().is_dark();
    let r = ui.theme().radius(RADIUS_PANEL);
    let bar = Rect::new(
        rect.x.round(),
        rect.y.round(),
        rect.width.round(),
        rect.height.max(MIN_HIT_SLOP).round(),
    );
    ui.scene().push(Command::Shadow {
        rect: bar,
        radius: r,
        blur: if dark { 12.0 } else { 8.0 },
        spread: 0.0,
        offset: Point::new(0.0, 2.0),
        color: palette.shadow.with_alpha(if dark { 0.44 } else { 0.10 }),
    });
    ui.scene().push(Command::Rect {
        rect: bar,
        radius: r,
        color: palette.surface_floating,
    });
    if bar.width > r * 2.0 + 4.0 {
        ui.scene().push(Command::Rect {
            rect: Rect::new(bar.x + r, bar.y + 0.5, bar.width - r * 2.0, 1.0),
            radius: 0.0,
            color: palette.highlight.with_alpha(if dark { 0.12 } else { 0.72 }),
        });
    }
    ui.scene().push(Command::Outline {
        rect: bar,
        radius: r,
        width: 1.0,
        color: palette.alias_highlight.with_alpha(0.70),
    });

    let btn_w = 96.0_f32.min((bar.width * 0.45).max(60.0));
    let label_rect = Rect::new(
        bar.x + SPACE_2,
        bar.y,
        (bar.width - btn_w - 3.0 * SPACE_2).max(0.0),
        bar.height,
    );
    let btn_rect = Rect::new(
        bar.right() - btn_w - SPACE_1,
        bar.y + 2.0,
        btn_w,
        (bar.height - 4.0).max(20.0),
    );
    let caption = format!("Editing {linked_count} linked clips");
    ui.label(
        label_rect,
        &caption,
        TEXT_11.medium(),
        palette.text_primary,
        Align::Start,
    );
    ui.action_button(id, btn_rect, "Make unique", ButtonKind::Selected, true)
}

/// Paints a `ContainerClip` with double-stroke frame, header band, and mini-lane child overview.
pub fn draw_container_frame(
    ui: &mut Ui,
    clip_rect: Rect,
    visible: Rect,
    container: &ContainerLook,
    selected: bool,
) {
    if visible.width <= 0.0 || visible.height <= 0.0 {
        return;
    }
    let palette = ui.theme().palette;
    let r = ui
        .theme()
        .radius(RADIUS_CONTROL)
        .min(clip_rect.width * 0.5)
        .min(clip_rect.height * 0.5);
    let accent = if selected {
        palette.accent_selection
    } else {
        container.color
    };

    // Double-stroke rounded container frame: outer stroke + inner nested stroke.
    ui.scene().push(Command::Outline {
        rect: clip_rect,
        radius: r,
        width: if selected {
            2.0
        } else {
            CONTAINER_OUTER_STROKE
        },
        color: accent,
    });
    let inner = Rect::new(
        clip_rect.x + CONTAINER_INNER_INSET,
        clip_rect.y + CONTAINER_INNER_INSET,
        (clip_rect.width - 2.0 * CONTAINER_INNER_INSET).max(0.0),
        (clip_rect.height - 2.0 * CONTAINER_INNER_INSET).max(0.0),
    );
    if inner.width > 4.0 && inner.height > 4.0 {
        ui.scene().push(Command::Outline {
            rect: inner,
            radius: (r - CONTAINER_INNER_INSET).max(2.0),
            width: 1.0,
            color: accent.with_alpha(0.55),
        });
    }

    // Header band tinted with container color.
    let head = Rect::new(
        clip_rect.x + 1.0,
        clip_rect.y + 1.0,
        (clip_rect.width - 2.0).max(0.0),
        CLIP_NAME_HEIGHT.min((clip_rect.height - 2.0).max(0.0)),
    );
    fill(
        ui,
        head.intersect(visible),
        container.color.with_alpha(0.32),
    );

    // Mini-lane overview of nested child clips inside body.
    let body = Rect::new(
        inner.x + 2.0,
        clip_rect.y + CLIP_NAME_HEIGHT + 2.0,
        (inner.width - 4.0).max(0.0),
        (inner.bottom() - (clip_rect.y + CLIP_NAME_HEIGHT) - 4.0).max(0.0),
    )
    .intersect(visible);

    if body.width > 4.0 && body.height > 4.0 && !container.children.is_empty() {
        let max_lane = container
            .children
            .iter()
            .map(|c| c.lane)
            .max()
            .unwrap_or(0)
            .max(1);
        let lane_count = f32::from(max_lane) + 1.0;
        let lane_h = (body.height / lane_count).max(2.0);
        for child in &container.children {
            let s = child.start_frac.clamp(0.0, 1.0);
            let e = child.end_frac.clamp(s, 1.0);
            if e <= s {
                continue;
            }
            let x0 = clip_rect.x + s * clip_rect.width;
            let x1 = clip_rect.x + e * clip_rect.width;
            let y0 = body.y + f32::from(child.lane) * lane_h;
            let bar = Rect::new(
                x0.round(),
                y0.round(),
                (x1 - x0).max(2.0).round(),
                (lane_h - 1.5).max(2.0).round(),
            )
            .intersect(body);
            if bar.width > 0.0 && bar.height > 0.0 {
                ui.scene().push(Command::Rect {
                    rect: bar,
                    radius: 2.5_f32.min(bar.height * 0.5),
                    color: child.color.with_alpha(0.78),
                });
            }
        }
    }
}

/// Draws fade-in / fade-out curved envelopes and corner handles (visible on hover/selection).
pub fn draw_fade_overlays(
    ui: &mut Ui,
    clip_rect: Rect,
    visible: Rect,
    fade_in: FadeView,
    fade_out: FadeView,
    scale: f64,
    show_handles: bool,
) {
    if visible.width <= 12.0 || visible.height <= CLIP_NAME_HEIGHT + 4.0 || !scale.is_finite() {
        return;
    }
    let palette = ui.theme().palette;
    let dark = ui.theme().is_dark();
    let body_top = clip_rect.y + CLIP_NAME_HEIGHT;
    let body_h = (clip_rect.bottom() - body_top).max(1.0);
    let max_fade_px = (clip_rect.width * 0.5).max(0.0);
    let curtain = palette.shadow.with_alpha(if dark { 0.30 } else { 0.10 });

    let draw_curve = |ui: &mut Ui, is_in: bool, fade: FadeView| {
        let len_px = ((fade.ticks as f64) * scale).clamp(0.0, f64::from(max_fade_px)) as f32;
        if len_px >= 2.0 {
            let mut curve_pts = Vec::with_capacity(FADE_CURVE_SEGMENTS + 1);
            for step in 0..=FADE_CURVE_SEGMENTS {
                let frac = step as f32 / FADE_CURVE_SEGMENTS as f32;
                let gain = if is_in {
                    fade.eval(frac)
                } else {
                    fade.eval(1.0 - frac)
                };
                let x = if is_in {
                    clip_rect.x + frac * len_px
                } else {
                    clip_rect.right() - len_px + frac * len_px
                };
                let y = clip_rect.bottom() - gain * body_h;
                curve_pts.push(Point::new(x, y));
            }
            if curve_pts.iter().any(|pt| visible.contains(*pt)) {
                let mut curtain_path = PathData::new();
                if is_in {
                    curtain_path.move_to(Point::new(clip_rect.x, body_top));
                    curtain_path.line_to(Point::new(clip_rect.x + len_px, body_top));
                } else {
                    curtain_path.move_to(Point::new(clip_rect.right() - len_px, body_top));
                    curtain_path.line_to(Point::new(clip_rect.right(), body_top));
                }
                for &pt in curve_pts.iter().rev() {
                    curtain_path.line_to(pt);
                }
                curtain_path.close();
                ui.scene().push(Command::Path {
                    path: Arc::new(curtain_path),
                    fill: Some(curtain),
                    stroke: None,
                });

                let mut stroke_path = PathData::new();
                if let Some(&first) = curve_pts.first() {
                    stroke_path.move_to(first);
                    for &pt in &curve_pts[1..] {
                        stroke_path.line_to(pt);
                    }
                    ui.scene().push(Command::Path {
                        path: Arc::new(stroke_path),
                        fill: None,
                        stroke: Some(StrokeStyle {
                            width: 1.5,
                            cap: LineCapStyle::Round,
                            join: LineJoinStyle::Round,
                            dash: None,
                            color: palette.text_primary.with_alpha(0.80),
                        }),
                    });
                }
            }
        }
        if show_handles {
            let hx = if is_in {
                clip_rect.x + len_px.min((clip_rect.width - FADE_HANDLE_PX).max(0.0))
            } else {
                (clip_rect.right() - len_px - FADE_HANDLE_PX).max(clip_rect.x)
            };
            let handle = Rect::new(
                hx.round(),
                (clip_rect.y + 1.0).round(),
                FADE_HANDLE_PX,
                FADE_HANDLE_PX,
            )
            .intersect(visible);
            if handle.width >= 3.0 && handle.height >= 3.0 {
                let r = (handle.width.min(handle.height) * 0.5).min(4.0);
                ui.scene().push(Command::Rect {
                    rect: handle,
                    radius: r,
                    color: palette.surface_raised,
                });
                ui.scene().push(Command::Outline {
                    rect: handle,
                    radius: r,
                    width: 1.25,
                    color: palette.accent_selection,
                });
            }
        }
    };

    draw_curve(ui, true, fade_in);
    draw_curve(ui, false, fade_out);
}

/// Draws loop repeat seam notches at `clip_start + k * loop_len` inside the clip.
pub fn draw_loop_seams(
    ui: &mut Ui,
    clip_rect: Rect,
    visible: Rect,
    clip_start: i64,
    clip_end: i64,
    loop_len: i64,
    scale: f64,
) {
    if loop_len <= 0 || clip_end <= clip_start || !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let step_px = loop_len as f64 * scale;
    if step_px < 6.0 {
        return;
    }
    let palette = ui.theme().palette;
    let seam_color = palette.text_primary.with_alpha(0.28);
    let notch_color = palette.text_primary.with_alpha(0.65);

    let mut seam_tick = clip_start.saturating_add(loop_len);
    let mut drawn = 0_usize;
    while seam_tick < clip_end && drawn < 512 {
        let x = clip_rect.x + ((seam_tick - clip_start) as f64 * scale) as f32;
        if x >= visible.x && x <= visible.right() {
            let rx = x.round();
            fill(
                ui,
                Rect::new(
                    rx,
                    clip_rect.y + 4.0,
                    1.0,
                    (clip_rect.height - 8.0).max(0.0),
                )
                .intersect(visible),
                seam_color,
            );
            // Top and bottom repeat notches.
            let top_notch = vec![
                Point::new(rx - 3.0, clip_rect.y),
                Point::new(rx + 3.0, clip_rect.y),
                Point::new(rx, clip_rect.y + 4.0),
            ];
            let bot_notch = vec![
                Point::new(rx - 3.0, clip_rect.bottom()),
                Point::new(rx + 3.0, clip_rect.bottom()),
                Point::new(rx, clip_rect.bottom() - 4.0),
            ];
            ui.scene().push(Command::Polygon {
                points: top_notch,
                color: notch_color,
            });
            ui.scene().push(Command::Polygon {
                points: bot_notch,
                color: notch_color,
            });
            drawn += 1;
        }
        let next = seam_tick.saturating_add(loop_len);
        if next <= seam_tick {
            break;
        }
        seam_tick = next;
    }
}

/// Draws the horizontal clip gain line and optional readout pill when non-zero or dragging.
pub fn draw_gain_strip(ui: &mut Ui, clip_rect: Rect, visible: Rect, gain_db: f32, dragging: bool) {
    if visible.width < 12.0 || visible.height < CLIP_NAME_HEIGHT + 8.0 {
        return;
    }
    let gain_db = if gain_db.is_finite() { gain_db } else { 0.0 };
    if !dragging && gain_db.abs() < 0.05 {
        return;
    }
    let palette = ui.theme().palette;
    let y = gain_line_y(clip_rect, gain_db).round();
    if y < visible.y || y > visible.bottom() {
        return;
    }
    let line_color = if dragging {
        palette.accent_selection
    } else {
        palette.text_secondary.with_alpha(0.65)
    };
    fill(
        ui,
        Rect::new(visible.x + 1.0, y, (visible.width - 2.0).max(0.0), 1.5).intersect(visible),
        line_color,
    );
    if dragging && visible.width >= 56.0 {
        let pill = Rect::new(
            (visible.x + SPACE_1).round(),
            (y - 17.0).max(visible.y + 2.0).round(),
            54.0,
            15.0,
        )
        .intersect(visible);
        ui.scene().push(Command::Shadow {
            rect: pill,
            radius: RADIUS_PILL,
            blur: 4.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: palette.shadow.with_alpha(0.24),
        });
        ui.scene().push(Command::Rect {
            rect: pill,
            radius: RADIUS_PILL,
            color: palette.surface_floating,
        });
        ui.scene().push(Command::Outline {
            rect: pill,
            radius: RADIUS_PILL,
            width: 1.0,
            color: palette.accent_selection.with_alpha(0.70),
        });
        let label = format!("{gain_db:+.1} dB");
        ui.label(
            pill,
            &label,
            TEXT_10.mono(),
            palette.text_primary,
            Align::Center,
        );
    }
}

/// Paints the 35% dim scrim across an arranger lane overridden by the Clip Launcher.
pub fn draw_override_scrim(ui: &mut Ui, lane_rect: Rect) {
    if lane_rect.width <= 0.0 || lane_rect.height <= 0.0 {
        return;
    }
    let scrim = ui.theme().palette.scrim_override;
    fill(ui, lane_rect, scrim);
}

/// Paints a smooth quantize-countdown ring (`0.0..=1.0` clockwise from 12 o'clock).
pub fn draw_quantize_ring(ui: &mut Ui, center: Point, radius: f32, progress: f32, color: Color) {
    if !radius.is_finite() || radius <= 1.0 {
        return;
    }
    let progress = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let track = color.with_alpha(0.24);
    ui.scene().push(Command::Arc {
        center,
        radius,
        start: -FRAC_PI_2,
        sweep: TAU,
        width: 2.0,
        color: track,
    });
    let sweep = (progress * TAU).max(0.18);
    ui.scene().push(Command::Arc {
        center,
        radius,
        start: -FRAC_PI_2,
        sweep,
        width: 2.0,
        color,
    });
}

/// Paints the per-track `"↵ Arranger"` override pill in the track header in `palette.state_run`.
/// When `pending_progress` is `Some(p)`, overlays a quantize countdown ring.
pub fn draw_back_to_arranger_pill(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    pending_progress: Option<f32>,
) -> Response {
    let hit_rect = Rect::new(
        rect.x,
        rect.center().y - (rect.height.max(MIN_HIT_SLOP) * 0.5),
        rect.width.max(MIN_HIT_SLOP),
        rect.height.max(MIN_HIT_SLOP),
    );
    let interaction = ui.interact(id, hit_rect);
    let palette = ui.theme().palette;
    let fill_color = if interaction.hovered {
        palette.state_run.mix(palette.highlight, 0.14)
    } else {
        palette.state_run
    };
    let ink = best_text_on(
        fill_color,
        Color::rgb(0xFF, 0xFF, 0xFF),
        Color::rgb(0x11, 0x14, 0x18),
    );
    let pill = Rect::new(
        rect.x.round(),
        rect.y.round(),
        rect.width.round(),
        rect.height.round(),
    );
    ui.scene().push(Command::Rect {
        rect: pill,
        radius: RADIUS_PILL,
        color: fill_color,
    });
    if let Some(progress) = pending_progress {
        let ring_center = Point::new(pill.x + 10.0, pill.center().y);
        draw_quantize_ring(ui, ring_center, 5.5, progress, ink);
        let text_rect = Rect::new(
            pill.x + 18.0,
            pill.y,
            (pill.width - 22.0).max(0.0),
            pill.height,
        );
        ui.label(text_rect, "Arranger", TEXT_10.medium(), ink, Align::Start);
    } else {
        ui.label(
            pill,
            "\u{21B5} Arranger",
            TEXT_10.medium(),
            ink,
            Align::Center,
        );
    }
    Response {
        hovered: interaction.hovered,
        active: interaction.active,
        clicked: interaction.clicked,
        drag_started: interaction.pressed,
        drag_ended: interaction.released,
        drag_cancelled: interaction.cancelled,
        double_clicked: interaction.double_clicked,
        changed: None,
    }
}

/// Paints the global `"↵ Restore arrangement (n)"` cue (visible ONLY when `overridden_count > 0`).
pub fn draw_global_restore_cue(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    overridden_count: usize,
) -> Option<Response> {
    if overridden_count == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let hit_rect = Rect::new(
        rect.x,
        rect.center().y - (rect.height.max(MIN_HIT_SLOP) * 0.5),
        rect.width.max(MIN_HIT_SLOP),
        rect.height.max(MIN_HIT_SLOP),
    );
    let interaction = ui.interact(id, hit_rect);
    let palette = ui.theme().palette;
    let fill_color = if interaction.hovered {
        palette.state_run.mix(palette.highlight, 0.14)
    } else {
        palette.state_run
    };
    let ink = best_text_on(
        fill_color,
        Color::rgb(0xFF, 0xFF, 0xFF),
        Color::rgb(0x11, 0x14, 0x18),
    );
    ui.scene().push(Command::Rect {
        rect,
        radius: RADIUS_PILL,
        color: fill_color,
    });
    let label = if rect.width >= 145.0 {
        format!("\u{21B5} Restore arrangement ({overridden_count})")
    } else if rect.width >= 74.0 {
        format!("\u{21B5} Restore ({overridden_count})")
    } else {
        format!("\u{21B5} ({overridden_count})")
    };
    ui.label(rect, &label, TEXT_10.medium(), ink, Align::Center);
    Some(Response {
        hovered: interaction.hovered,
        active: interaction.active,
        clicked: interaction.clicked,
        drag_started: interaction.pressed,
        drag_ended: interaction.released,
        drag_cancelled: interaction.cancelled,
        double_clicked: interaction.double_clicked,
        changed: None,
    })
}

/// Paints a track/device PDC latency chip (`⧗ 5.3 ms`) when latency > 0.
pub fn draw_latency_chip(ui: &mut Ui, rect: Rect, latency: &LatencyBadgeView) {
    if !latency.is_visible() || rect.width < 24.0 || rect.height < 12.0 {
        return;
    }
    let palette = ui.theme().palette;
    let color = if latency.constrained {
        palette.latency_warn
    } else {
        palette.latency_ok
    };
    ui.scene().push(Command::Rect {
        rect,
        radius: RADIUS_PILL,
        color: color.with_alpha(0.14),
    });
    ui.scene().push(Command::Outline {
        rect,
        radius: RADIUS_PILL,
        width: 1.0,
        color: color.with_alpha(0.40),
    });
    let text = latency.label();
    ui.label(rect, &text, TEXT_10.mono(), color, Align::Center);
}
