//! Pill buttons (`E1 Raised` + ink active, Clay primary CTA), segmented controls,
//! transport controls, toggles, checkboxes, and compact track M / S / Arm strips.

#[path = "button_toggles.rs"]
mod toggles;

pub use toggles::{
    draw_checkbox, draw_toggle_switch, draw_track_msr, layout_track_msr, MsrRects, MsrSlot,
    TrackMsrState,
};

use purloom_gfx::{Color, Command, Rect};
use purloom_ui_core::{radius, type_scale, ClayBudget, TextAlign, TextEngine};

use crate::icons::{draw_icon, Icon};
use crate::sheet::draw_well_crafted;
use crate::{emit_e1_box, emit_focus_ring, press_rect, PaintCtx, WidgetState};

/// Visual tone for [`draw_pill_button`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PillVariant {
    /// Standard control pill: subtle border at rest; active = `E1Raised` + `ink` (never blue).
    #[default]
    Neutral,
    /// Borderless toolbar button until hovered or active.
    Ghost,
    /// Clay primary CTA (limit 1 per region via [`PillVariant::primary_in`]).
    Primary,
    /// Status-tinted pill (e.g. brass Loop range, moss Run status).
    Tinted(Color),
}

impl PillVariant {
    /// Claims the area's Clay budget; degrades to `Neutral` if another CTA already won.
    pub fn primary_in(budget: &mut ClayBudget, area: u64) -> Self {
        if budget.claim(area) {
            Self::Primary
        } else {
            Self::Neutral
        }
    }
}

/// Returns the natural horizontal width (px) for a pill button with optional icon and label.
pub fn pill_ideal_width(
    text: &mut TextEngine,
    label: Option<&str>,
    has_icon: bool,
    height: f32,
) -> f32 {
    let icon_size = (height * 0.56).clamp(11.0, 15.0);
    let tw = label.map_or(0.0, |s| text.measure(s, &type_scale::LABEL_12).0);
    match (has_icon, label.is_some()) {
        (true, true) => 16.0 + icon_size + 5.0 + tw,
        (true, false) => 12.0 + icon_size,
        (false, true) => 14.0 + tw,
        (false, false) => height,
    }
}

/// Draws a tactile Figma pill button with instant press-down feedback.
pub fn draw_pill_button(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    label: Option<&str>,
    icon: Option<Icon>,
    variant: PillVariant,
    state: WidgetState,
) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let r = (radius::CONTROL + 1.5).min(rect.height * 0.5);
    let pressed = state.pressed && !state.disabled;
    let hovered = state.hovered && !state.disabled;
    let draw_r = press_rect(rect, pressed);

    let (fill, border, border_w, fg, elevated) = match variant {
        PillVariant::Primary => {
            let base = if pressed {
                pal.primary.mix(pal.ink, 0.14)
            } else if hovered {
                pal.primary.mix(pal.raised, 0.08)
            } else {
                pal.primary
            };
            (base, Color::TRANSPARENT, 0.0, pal.on_primary, !pressed)
        }
        PillVariant::Tinted(tint) => {
            let alpha = if state.active {
                0.24
            } else if hovered {
                0.15
            } else {
                0.10
            };
            let bg = pal.sheet.mix(tint, alpha);
            let bd = tint.with_alpha(if state.active { 0.58 } else { 0.30 });
            let fg = if state.active { pal.ink } else { pal.sub };
            (bg, bd, 0.85, fg, state.active && !pressed)
        }
        PillVariant::Ghost => {
            if state.active {
                (
                    pal.raised,
                    pal.line.with_alpha(0.75),
                    0.75,
                    pal.ink,
                    !pressed,
                )
            } else if pressed {
                (pal.sheet_3, pal.line.with_alpha(0.75), 0.75, pal.ink, false)
            } else if hovered {
                (
                    pal.sheet_2.mix(pal.raised, 0.45),
                    pal.line.with_alpha(0.55),
                    0.75,
                    pal.ink,
                    false,
                )
            } else {
                (
                    Color::TRANSPARENT,
                    Color::TRANSPARENT,
                    0.0,
                    pal.muted,
                    false,
                )
            }
        }
        PillVariant::Neutral => {
            if state.active {
                (
                    pal.raised,
                    pal.line_strong.with_alpha(0.85),
                    0.85,
                    pal.ink,
                    !pressed,
                )
            } else if pressed {
                (
                    pal.sheet_3,
                    pal.line_strong.with_alpha(0.85),
                    0.85,
                    pal.ink,
                    false,
                )
            } else if hovered {
                (
                    pal.raised,
                    pal.line_strong.with_alpha(0.80),
                    0.75,
                    pal.ink,
                    true,
                )
            } else {
                (
                    pal.sheet_2.with_alpha(0.68),
                    pal.line.with_alpha(0.38),
                    0.65,
                    pal.sub,
                    false,
                )
            }
        }
    };

    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let raised = elevated && !state.disabled;
    if fill.a > 0.001 {
        emit_e1_box(
            ctx,
            draw_r,
            r,
            fill.with_alpha(fill.a * alpha_mul),
            border.with_alpha(border.a * alpha_mul),
            if border.a > 0.001 { border_w } else { 0.0 },
            pressed,
            raised,
        );
    } else if border.a > 0.001 {
        ctx.cmds.push(Command::Outline {
            rect: draw_r,
            radius: r,
            width: border_w.max(0.75),
            color: border.with_alpha(border.a * alpha_mul),
        });
    }

    let fg = fg.with_alpha(fg.a * alpha_mul);
    let icon_size = (draw_r.height * 0.56).clamp(11.0, 15.0);
    match (icon, label) {
        (Some(ic), Some(text)) => {
            let pad_x = 8.0_f32.min(draw_r.width * 0.12);
            let gap = 5.0;
            let avail_for_label = draw_r.width - pad_x * 2.0 - icon_size - gap;
            if avail_for_label < 14.0 {
                let icon_rect = Rect::new(
                    draw_r.center().x - icon_size * 0.5,
                    draw_r.center().y - icon_size * 0.5,
                    icon_size,
                    icon_size,
                );
                draw_icon(ic, icon_rect, fg, ctx.cmds);
            } else {
                let (tw, _) = ctx.text.measure(text, &type_scale::LABEL_12);
                let total = (icon_size + gap + tw).min((draw_r.width - pad_x * 2.0).max(0.0));
                let start_x = draw_r.x + ((draw_r.width - total) * 0.5).max(pad_x);
                let icon_rect = Rect::new(
                    start_x,
                    draw_r.y + (draw_r.height - icon_size) * 0.5,
                    icon_size,
                    icon_size,
                );
                draw_icon(ic, icon_rect, fg, ctx.cmds);
                let text_x = icon_rect.right() + gap;
                let text_rect = Rect::new(
                    text_x,
                    draw_r.y,
                    (draw_r.right() - pad_x - text_x).max(0.0),
                    draw_r.height,
                );
                ctx.text.draw_label(
                    text,
                    &type_scale::LABEL_12,
                    text_rect,
                    TextAlign::Start,
                    fg,
                    ctx.cmds,
                );
            }
        }
        (Some(ic), None) => {
            let icon_rect = Rect::new(
                draw_r.center().x - icon_size * 0.5,
                draw_r.center().y - icon_size * 0.5,
                icon_size,
                icon_size,
            );
            draw_icon(ic, icon_rect, fg, ctx.cmds);
        }
        (None, Some(text)) => {
            let pad_x = 6.0_f32.min(draw_r.width * 0.15);
            let inner = draw_r.inflate_xy(-pad_x, 0.0);
            ctx.text.draw_label(
                text,
                &type_scale::LABEL_12,
                inner,
                TextAlign::Center,
                fg,
                ctx.cmds,
            );
        }
        (None, None) => {}
    }

    emit_focus_ring(rect, r, state.focused && !state.disabled, pal, ctx.cmds);
}

/// One segment in [`draw_segmented_control`].
#[derive(Clone, Copy, Debug)]
pub struct SegmentItem<'a> {
    pub label: &'a str,
    pub icon: Option<Icon>,
}

impl<'a> SegmentItem<'a> {
    pub const fn text(label: &'a str) -> Self {
        Self { label, icon: None }
    }

    pub const fn with_icon(label: &'a str, icon: Icon) -> Self {
        Self {
            label,
            icon: Some(icon),
        }
    }
}

/// Draws a Figma segmented control (`Arrange | Mix | Edit`, `设备 | 片段 | 混音台`,
/// `检查器 | 轨道`, `助手 | 浏览器 | 项目`). Active segment is raised surface + ink (never blue).
/// Returns each segment's rect for same-frame hit registration.
pub fn draw_segmented_control(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    items: &[SegmentItem<'_>],
    active_index: usize,
    hovered_index: Option<usize>,
    pressed_index: Option<usize>,
    focused: bool,
) -> Vec<Rect> {
    if rect.is_empty() || items.is_empty() {
        return Vec::new();
    }
    let pal = ctx.palette;
    let outer_r = (radius::CONTROL + 2.0).min(rect.height * 0.5);
    draw_well_crafted(rect, outer_r, Some(pal.well), pal, ctx.craft, ctx.cmds);

    let pad = 2.0;
    let inner = rect.inflate(-pad);
    let inner_r = (outer_r - pad).max(2.0);
    let icon_s = (inner.height * 0.56).clamp(10.0, 14.0);
    let icon_gap = 4.0;
    let h_pad = 10.0;

    // Measure natural width of each segment (content + 2×10px padding) so longer labels like
    // "Equal power" never truncate unnecessarily while short labels stay balanced.
    let mut natural = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let style = if i == active_index {
            &type_scale::LABEL_12
        } else {
            &type_scale::BODY_12
        };
        let (tw, _) = ctx.text.measure(item.label, style);
        let iw = if item.icon.is_some() {
            icon_s + icon_gap
        } else {
            0.0
        };
        natural.push((iw + tw + h_pad * 2.0).max(24.0));
    }
    let total_nat: f32 = natural.iter().sum();
    let mut widths = Vec::with_capacity(items.len());
    if total_nat <= inner.width {
        let extra = (inner.width - total_nat) / items.len() as f32;
        for w in natural {
            widths.push(w + extra);
        }
    } else if total_nat > 0.0 {
        let scale = inner.width / total_nat;
        for w in natural {
            widths.push(w * scale);
        }
    }

    let mut rects = Vec::with_capacity(items.len());
    let mut cur_x = inner.x;

    for (i, item) in items.iter().enumerate() {
        let seg_w = widths[i];
        let seg = Rect::new(cur_x, inner.y, seg_w, inner.height);
        cur_x += seg_w;
        rects.push(seg);
        let is_active = i == active_index;
        let is_hovered = hovered_index == Some(i);
        let is_pressed = pressed_index == Some(i);

        let draw_seg = press_rect(seg, is_pressed);
        if is_active {
            emit_e1_box(
                ctx,
                draw_seg,
                inner_r,
                if is_pressed { pal.sheet_2 } else { pal.raised },
                pal.line,
                0.75,
                is_pressed,
                !is_pressed,
            );
        } else if is_pressed {
            emit_e1_box(
                ctx,
                draw_seg,
                inner_r,
                pal.sheet_3,
                pal.line_strong,
                1.0,
                true,
                false,
            );
        } else if is_hovered {
            ctx.cmds.push(Command::Rect {
                rect: draw_seg,
                radius: inner_r,
                color: pal.sheet_3.with_alpha(0.75),
            });
        }

        let fg = if is_active {
            pal.ink
        } else if is_hovered {
            pal.sub
        } else {
            pal.muted
        };
        let style = if is_active {
            &type_scale::LABEL_12
        } else {
            &type_scale::BODY_12
        };

        if let Some(ic) = item.icon {
            let icon_s = (draw_seg.height * 0.56).clamp(10.0, 14.0);
            let (tw, _) = ctx.text.measure(item.label, style);
            let gap = 4.0;
            let total = (icon_s + gap + tw).min((draw_seg.width - 8.0).max(0.0));
            let sx = draw_seg.x + ((draw_seg.width - total) * 0.5).max(4.0);
            let ir = Rect::new(sx, draw_seg.center().y - icon_s * 0.5, icon_s, icon_s);
            draw_icon(ic, ir, fg, ctx.cmds);
            let tr = Rect::new(
                ir.right() + gap,
                draw_seg.y,
                (draw_seg.right() - 4.0 - (ir.right() + gap)).max(0.0),
                draw_seg.height,
            );
            ctx.text
                .draw_label(item.label, style, tr, TextAlign::Start, fg, ctx.cmds);
        } else {
            ctx.text.draw_label(
                item.label,
                style,
                draw_seg.inflate_xy(-4.0, 0.0),
                TextAlign::Center,
                fg,
                ctx.cmds,
            );
        }
    }

    emit_focus_ring(rect, outer_r, focused, pal, ctx.cmds);
    rects
}

/// Transport control kinds for [`draw_transport_button`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransportKind {
    Stop,
    Play,
    Record,
    Loop,
}

/// Draws a transport button: dark raised Play squircle, Stop, Record red dot, or Loop pill.
pub fn draw_transport_button(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    kind: TransportKind,
    active: bool,
    state: WidgetState,
) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let pressed = state.pressed && !state.disabled;
    let hovered = state.hovered && !state.disabled;
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let draw_r = press_rect(rect, pressed);
    let r = radius::CONTROL.min(draw_r.height * 0.5);

    match kind {
        TransportKind::Play => {
            let base_fill = if active {
                pal.run
            } else if hovered {
                pal.play.mix(pal.raised, 0.1)
            } else {
                pal.play
            };
            let fill = if pressed {
                base_fill.mix(pal.ink, 0.12)
            } else {
                base_fill
            };
            let fg = if active { pal.on_primary } else { pal.play_on };
            emit_e1_box(
                ctx,
                draw_r,
                r,
                fill.with_alpha(fill.a * alpha_mul),
                Color::TRANSPARENT,
                0.0,
                pressed,
                !pressed && !state.disabled,
            );
            let s = (draw_r.height * 0.48).clamp(10.0, 14.0);
            let ir = Rect::new(
                draw_r.center().x - s * 0.46,
                draw_r.center().y - s * 0.5,
                s,
                s,
            );
            draw_icon(Icon::Play, ir, fg.with_alpha(fg.a * alpha_mul), ctx.cmds);
        }
        TransportKind::Stop => {
            let st = state.active(active);
            draw_pill_button(ctx, rect, None, Some(Icon::Stop), PillVariant::Ghost, st);
        }
        TransportKind::Record => {
            if active || hovered || pressed {
                let bg = pal
                    .record
                    .with_alpha((if active || pressed { 0.18 } else { 0.10 }) * alpha_mul);
                ctx.cmds.push(Command::Circle {
                    center: draw_r.center(),
                    radius: draw_r.width.min(draw_r.height) * 0.46,
                    color: bg,
                });
            }
            let dot_r = (draw_r.width.min(draw_r.height) * 0.22).clamp(3.5, 6.0);
            let dot_c = if pressed {
                pal.record.mix(pal.ink, 0.15)
            } else {
                pal.record
            };
            ctx.cmds.push(Command::Circle {
                center: draw_r.center(),
                radius: dot_r,
                color: dot_c.with_alpha(dot_c.a * alpha_mul),
            });
            if active {
                ctx.cmds.push(Command::Outline {
                    rect: Rect::new(
                        draw_r.center().x - dot_r - 3.0,
                        draw_r.center().y - dot_r - 3.0,
                        (dot_r + 3.0) * 2.0,
                        (dot_r + 3.0) * 2.0,
                    ),
                    radius: dot_r + 3.0,
                    width: 1.25,
                    color: pal.record.with_alpha(0.65 * alpha_mul),
                });
            }
        }
        TransportKind::Loop => {
            let st = state.active(active);
            draw_pill_button(
                ctx,
                rect,
                None,
                Some(Icon::Loop),
                PillVariant::Tinted(pal.playhead),
                st,
            );
        }
    }
    emit_focus_ring(rect, r, state.focused && !state.disabled, pal, ctx.cmds);
}
