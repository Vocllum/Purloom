//! Tactile Figma rotary DAW knob: `E1 Raised` cap + shadow + `Arc` track & active sweep
//! + optional modulation halo arc + SDF pointer line + tabular mono readout + 1:1 vertical drag.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{type_scale, ControlCraft, TextAlign, TextEngine, TypeStyle};

use crate::{
    emit_e1_box, emit_e1_drop_shadows, emit_e1_pressed_inners, emit_focus_ring, glaze_cap_colors,
    PaintCtx, WidgetState,
};

/// 7:30 o'clock start angle in screen-space radians (`+x = 0`, clockwise `+y`).
pub const KNOB_START_ANGLE: f32 = 3.0 * FRAC_PI_4;
/// 270° clockwise sweep through 12:00 (`3π/2`) to 4:30 (`π/4`).
pub const KNOB_SWEEP_ANGLE: f32 = 3.0 * FRAC_PI_2;
/// Full-range vertical drag distance in logical px (1:1 tracking per `opus-v2-design-vision`).
pub const KNOB_DRAG_PX: f32 = 200.0;
/// Shift fine-drag precision multiplier.
pub const KNOB_FINE_MULTIPLIER: f32 = 0.1;

/// Visual sizing preset for [`draw_knob`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KnobStyle {
    /// Full device-chain / Peek rotary with optional label above and tabular readout below.
    #[default]
    Standard,
    /// Compact rotary for Inspector sends and Mixer FX / Room / Pan rows.
    Mini,
}

/// Pure visual specification for [`draw_knob`].
#[derive(Clone, Copy, Debug)]
pub struct KnobSpec<'a> {
    /// Normalized parameter value in `0.0..=1.0`.
    pub value: f32,
    /// Default value (used for double-click reset & subtle detent tick).
    pub default_value: f32,
    /// When `true`, the active sweep originates from 12 o'clock (`0.5`) instead of 7:30.
    pub bipolar: bool,
    /// Optional signed modulation depth (`-1.0..=1.0`) rendered as an outer halo arc.
    pub mod_range: Option<f32>,
    /// Track or parameter accent colour (D31: track colour owns device controls).
    pub accent: Color,
    pub label: Option<&'a str>,
    pub readout: Option<&'a str>,
    pub style: KnobStyle,
}

impl<'a> KnobSpec<'a> {
    pub fn new(value: f32, accent: Color) -> Self {
        Self {
            value,
            default_value: 0.5,
            bipolar: false,
            mod_range: None,
            accent,
            label: None,
            readout: None,
            style: KnobStyle::Standard,
        }
    }

    pub fn bipolar(mut self, bipolar: bool) -> Self {
        self.bipolar = bipolar;
        self
    }

    pub fn default_value(mut self, default: f32) -> Self {
        self.default_value = default.clamp(0.0, 1.0);
        self
    }

    pub fn mod_range(mut self, range: Option<f32>) -> Self {
        self.mod_range = range;
        self
    }

    pub fn label(mut self, label: &'a str) -> Self {
        self.label = Some(label);
        self
    }

    pub fn readout(mut self, readout: &'a str) -> Self {
        self.readout = Some(readout);
        self
    }

    pub fn style(mut self, style: KnobStyle) -> Self {
        self.style = style;
        self
    }
}

/// Converts normalized `0..=1` into screen-space pointer angle (radians).
pub fn knob_angle(value: f32) -> f32 {
    KNOB_START_ANGLE + value.clamp(0.0, 1.0) * KNOB_SWEEP_ANGLE
}

/// Converts vertical drag delta (`dy_px`, dragging up is negative -> increases value).
pub fn knob_drag_delta(dy_px: f32, fine: bool) -> f32 {
    let scale = if fine { KNOB_FINE_MULTIPLIER } else { 1.0 };
    (-dy_px / KNOB_DRAG_PX) * scale
}

/// Computes the new normalized knob value from a drag's starting value and total vertical travel.
pub fn knob_apply_drag(start_value: f32, total_dy_px: f32, fine: bool) -> f32 {
    (start_value + knob_drag_delta(total_dy_px, fine)).clamp(0.0, 1.0)
}

/// Applies mouse-wheel delta (`wheel_y > 0` increases value).
pub fn knob_apply_wheel(value: f32, wheel_y: f32, fine: bool) -> f32 {
    let step = if fine { 0.005 } else { 0.03 };
    (value + wheel_y * step).clamp(0.0, 1.0)
}

/// Returns `Some(default_value)` on a double-click (`click_count >= 2`).
pub fn knob_double_click_reset(click_count: u8, default_value: f32) -> Option<f32> {
    (click_count >= 2).then_some(default_value.clamp(0.0, 1.0))
}

/// Draws a tactile Figma DAW knob and returns the interactive cap bounding rect.
pub fn draw_knob(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    spec: &KnobSpec<'_>,
    state: WidgetState,
) -> Rect {
    draw_knob_with_zero(ctx, rect, spec, state, 0.5)
}

/// Draws a bipolar range whose zero and reset detent are not necessarily the same.
pub fn draw_knob_with_zero(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    spec: &KnobSpec<'_>,
    state: WidgetState,
    zero_norm: f32,
) -> Rect {
    let zero = if zero_norm.is_finite() {
        zero_norm.clamp(0.0, 1.0)
    } else {
        0.5
    };
    if rect.is_empty() {
        return Rect::ZERO;
    }
    let pal = ctx.palette;
    let val = spec.value.clamp(0.0, 1.0);
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let v_pad = if rect.height >= 48.0 { 2.0 } else { 0.0 };
    let gap = if rect.height >= 54.0 { 3.0 } else { 1.5 };
    let label_h = if spec.label.is_some() { 13.0 } else { 0.0 };
    let readout_h = if spec.readout.is_some() {
        if spec.style == KnobStyle::Mini && rect.height < 42.0 {
            12.0
        } else {
            13.0
        }
    } else {
        0.0
    };

    // Prevent label/readout bands from colliding with the knob cap on short rects.
    let mut show_label = spec.label;
    let mut show_readout = spec.readout;
    let avail_h = (rect.height - v_pad * 2.0).max(0.0);
    let mut need_h =
        show_label.map_or(0.0, |_| label_h + gap) + show_readout.map_or(0.0, |_| readout_h + gap);
    if avail_h - need_h < 12.0 && show_label.is_some() && show_readout.is_some() {
        show_label = None;
        need_h = readout_h + gap;
    }
    if avail_h - need_h < 12.0 {
        show_label = None;
        show_readout = None;
    }

    let knob_top = rect.y
        + v_pad
        + if show_label.is_some() {
            label_h + gap
        } else {
            0.0
        };
    let knob_bot = rect.bottom()
        - v_pad
        - if show_readout.is_some() {
            readout_h + gap
        } else {
            0.0
        };
    let knob_area_h = (knob_bot - knob_top).max(12.0);

    let max_d = match spec.style {
        KnobStyle::Standard => 38.0,
        KnobStyle::Mini => 22.0,
    };
    let outer_d = rect.width.min(knob_area_h).min(max_d);
    let center = Point::new(rect.center().x, knob_top + knob_area_h * 0.5);
    let arc_w = match spec.style {
        KnobStyle::Standard => 2.6,
        KnobStyle::Mini => 2.0,
    };
    let (arc_r, cap_r, tick_r0, tick_minor_r1, tick_major_r1) = match spec.style {
        KnobStyle::Standard if outer_d >= 24.0 => {
            let ar = (outer_d * 0.5 - arc_w * 0.5 - 2.0).max(4.5);
            let cr = (ar - arc_w * 0.85 - 1.1).max(ar * 0.66).max(4.0);
            (
                ar,
                cr,
                ar + arc_w * 0.55,
                ar + arc_w * 0.55 + 1.2,
                ar + arc_w * 0.55 + 2.1,
            )
        }
        _ => {
            let ar = (outer_d * 0.5 - arc_w * 0.5 - 1.1).max(4.0);
            let cr = (ar - arc_w * 0.80 - 0.9).max(ar * 0.62).max(3.5);
            (
                ar,
                cr,
                ar + arc_w * 0.45,
                ar + arc_w * 0.45 + 0.9,
                ar + arc_w * 0.45 + 1.6,
            )
        }
    };

    // 1. Recessed knob-track groove + track background arc + crisp hardware scale ticks & default detent
    let groove_s = ctx.craft.craft_params.groove_depth.clamp(0.0, 1.5);
    if groove_s > 0.01 && ctx.craft.control_craft == ControlCraft::Glaze {
        ctx.cmds.push(Command::Arc {
            center,
            radius: arc_r,
            start: KNOB_START_ANGLE,
            sweep: KNOB_SWEEP_ANGLE,
            width: arc_w + 1.4,
            color: pal
                .shade
                .with_alpha((pal.shade.a * 0.85 * groove_s).clamp(0.0, 0.55) * alpha_mul),
        });
        ctx.cmds.push(Command::Arc {
            center: Point::new(center.x, center.y + 0.55),
            radius: arc_r + arc_w * 0.32,
            start: 0.14,
            sweep: PI - 0.28,
            width: 0.75,
            color: pal
                .light
                .with_alpha((pal.light.a * 0.45 * groove_s).clamp(0.0, 0.50) * alpha_mul),
        });
    }
    ctx.cmds.push(Command::Arc {
        center,
        radius: arc_r,
        start: KNOB_START_ANGLE,
        sweep: KNOB_SWEEP_ANGLE,
        width: arc_w,
        color: pal
            .control_track
            .with_alpha(pal.control_track.a * alpha_mul),
    });
    match spec.style {
        KnobStyle::Standard if outer_d >= 22.0 => {
            for step in 0..=10u8 {
                let norm = f32::from(step) * 0.1;
                let a = knob_angle(norm);
                let (dx, dy) = (a.cos(), a.sin());
                let is_major =
                    step == 0 || step == 10 || (spec.bipolar && (norm - zero).abs() < 0.02);
                let (r1, w, col) = if is_major {
                    (tick_major_r1, 1.15, pal.muted.with_alpha(0.85 * alpha_mul))
                } else {
                    (
                        tick_minor_r1,
                        0.85,
                        pal.line_strong.with_alpha(0.72 * alpha_mul),
                    )
                };
                ctx.cmds.push(Command::Line {
                    from: Point::new(center.x + dx * tick_r0, center.y + dy * tick_r0),
                    to: Point::new(center.x + dx * r1, center.y + dy * r1),
                    width: w,
                    color: col,
                });
            }
            if spec.default_value > 0.01
                && spec.default_value < 0.99
                && !(spec.bipolar && (spec.default_value - zero).abs() < 0.02)
            {
                let da = knob_angle(spec.default_value);
                let (ddx, ddy) = (da.cos(), da.sin());
                ctx.cmds.push(Command::Line {
                    from: Point::new(center.x + ddx * tick_r0, center.y + ddy * tick_r0),
                    to: Point::new(
                        center.x + ddx * (tick_major_r1 + 0.4),
                        center.y + ddy * (tick_major_r1 + 0.4),
                    ),
                    width: 1.25,
                    color: pal.sub.with_alpha(0.85 * alpha_mul),
                });
            }
        }
        KnobStyle::Mini if outer_d >= 14.0 => {
            for norm in [0.0_f32, if spec.bipolar { zero } else { 0.5 }, 1.0] {
                let a = knob_angle(norm);
                let (dx, dy) = (a.cos(), a.sin());
                let is_center_bipolar = spec.bipolar && (norm - zero).abs() < 0.01;
                let base_c = if is_center_bipolar {
                    pal.muted
                } else {
                    pal.line_strong
                };
                ctx.cmds.push(Command::Line {
                    from: Point::new(center.x + dx * tick_r0, center.y + dy * tick_r0),
                    to: Point::new(center.x + dx * tick_major_r1, center.y + dy * tick_major_r1),
                    width: 0.95,
                    color: base_c.with_alpha(0.78 * alpha_mul),
                });
            }
            if spec.default_value > 0.01
                && spec.default_value < 0.99
                && (spec.default_value - if spec.bipolar { zero } else { 0.5 }).abs() >= 0.02
            {
                let da = knob_angle(spec.default_value);
                let (ddx, ddy) = (da.cos(), da.sin());
                ctx.cmds.push(Command::Line {
                    from: Point::new(center.x + ddx * tick_r0, center.y + ddy * tick_r0),
                    to: Point::new(
                        center.x + ddx * (tick_major_r1 + 0.3),
                        center.y + ddy * (tick_major_r1 + 0.3),
                    ),
                    width: 1.1,
                    color: pal.muted.with_alpha(0.85 * alpha_mul),
                });
            }
        }
        _ => {
            if spec.bipolar || (spec.default_value > 0.01 && spec.default_value < 0.99) {
                let da = knob_angle(spec.default_value);
                let (ddx, ddy) = (da.cos(), da.sin());
                ctx.cmds.push(Command::Line {
                    from: Point::new(center.x + ddx * tick_r0, center.y + ddy * tick_r0),
                    to: Point::new(
                        center.x + ddx * tick_major_r1,
                        center.y + ddy * tick_major_r1,
                    ),
                    width: 1.25,
                    color: pal.muted.with_alpha(0.75 * alpha_mul),
                });
            }
        }
    }

    if spec.bipolar
        && spec.style == KnobStyle::Standard
        && outer_d >= 22.0
        && ((zero * 10.0).round() * 0.1 - zero).abs() >= 0.02
    {
        let a = knob_angle(zero);
        let tick = |r: f32| Point::new(center.x + a.cos() * r, center.y + a.sin() * r);
        ctx.cmds.push(Command::Line {
            from: tick(tick_r0),
            to: tick(tick_major_r1 + 0.4),
            width: 1.35,
            color: pal.ink.with_alpha(0.9 * alpha_mul),
        });
    }

    // 2. Active value sweep arc
    let (sweep_start, sweep_len) = if spec.bipolar {
        let mid = knob_angle(zero);
        let target = knob_angle(val);
        if target >= mid {
            (mid, target - mid)
        } else {
            (target, mid - target)
        }
    } else {
        (KNOB_START_ANGLE, val * KNOB_SWEEP_ANGLE)
    };
    if sweep_len > 0.01 {
        ctx.cmds.push(Command::Arc {
            center,
            radius: arc_r,
            start: sweep_start,
            sweep: sweep_len,
            width: arc_w + 0.25,
            color: spec.accent.with_alpha(spec.accent.a * alpha_mul),
        });
    }

    // 3. Optional modulation range halo arc
    if let Some(depth) = spec.mod_range.filter(|d| d.abs() > 0.005) {
        let mod_target = (val + depth).clamp(0.0, 1.0);
        let a0 = knob_angle(val.min(mod_target));
        let a1 = knob_angle(val.max(mod_target));
        if a1 - a0 > 0.01 {
            ctx.cmds.push(Command::Arc {
                center,
                radius: arc_r + arc_w * 0.85,
                start: a0,
                sweep: a1 - a0,
                width: 1.5,
                color: spec.accent.with_alpha(0.65 * alpha_mul),
            });
        }
    }

    let pressed = state.pressed && !state.disabled;
    let cap_scale = if pressed { 0.96 } else { 1.0 };
    let r = cap_r * cap_scale;
    let collar_r = (r + 1.35).min(arc_r - arc_w * 0.45);
    if collar_r > r + 0.3 {
        let collar_col = if ctx.is_dark() {
            pal.well.with_alpha(0.92 * alpha_mul)
        } else {
            pal.shade
                .with_alpha((pal.shade.a * 1.45).clamp(0.14, 0.36) * alpha_mul)
        };
        ctx.cmds.push(Command::Circle {
            center: Point::new(center.x, center.y + 0.5),
            radius: collar_r,
            color: collar_col,
        });
    }
    let cap_rect = Rect::new(center.x - r, center.y - r, r * 2.0, r * 2.0);
    let cap_fill = if pressed {
        pal.sheet_2
    } else if state.hovered && !state.disabled {
        pal.raised
    } else if ctx.is_dark() {
        pal.raised.mix(pal.sheet_3, 0.15)
    } else {
        pal.raised.mix(pal.sheet_2, 0.10)
    };
    let focused = state.focused && !state.disabled;
    let border_w = if focused || pressed { 1.25 } else { 0.9 };
    let border_c = if focused || pressed {
        pal.select
    } else if state.hovered && !state.disabled {
        pal.line_strong
    } else {
        pal.line
    };
    match ctx.craft.control_craft {
        ControlCraft::Glaze => {
            if !pressed && !state.disabled {
                emit_e1_drop_shadows(cap_rect, r, pal, ctx.craft.craft_params, ctx.cmds);
            }
            let g = glaze_cap_colors(cap_fill, pal, ctx.craft.craft_params, pressed, alpha_mul);
            ctx.cmds.push(Command::CeramicCap {
                rect: cap_rect,
                radii: [r; 4],
                base: cap_fill.with_alpha(cap_fill.a * alpha_mul),
                highlight: g.highlight,
                rim_light: g.rim_light,
                rim_shade: g.rim_shade,
                gloss: g.gloss,
                warmth: g.warmth,
            });
            if pressed {
                emit_e1_pressed_inners(cap_rect, r, pal, ctx.is_dark(), alpha_mul, ctx.cmds);
            }
        }
        ControlCraft::Letterpress => {
            emit_e1_box(
                ctx,
                cap_rect,
                r,
                cap_fill.with_alpha(cap_fill.a * alpha_mul),
                border_c.with_alpha(border_c.a * alpha_mul),
                1.0,
                pressed,
                false,
            );
        }
        ControlCraft::Frost => {
            emit_e1_box(
                ctx,
                cap_rect,
                r,
                cap_fill.with_alpha(0.78 * alpha_mul),
                pal.light.with_alpha(0.60 * alpha_mul),
                1.0,
                pressed,
                !pressed && !state.disabled,
            );
        }
        ControlCraft::Anodized => {
            let metal_base = if pressed { pal.sheet_2 } else { pal.raised };
            emit_e1_box(
                ctx,
                cap_rect,
                r,
                metal_base.with_alpha(metal_base.a * alpha_mul),
                border_c.with_alpha(border_c.a * alpha_mul),
                border_w,
                pressed,
                !pressed && !state.disabled,
            );
        }
    }

    let angle = knob_angle(val);
    let (dx, dy) = (angle.cos(), angle.sin());
    let inner = r * 0.22;
    let outer = r * 0.84;
    let pointer_c = if state.disabled {
        pal.muted.with_alpha(pal.muted.a * alpha_mul)
    } else {
        pal.ink
    };
    let pointer_w = match spec.style {
        KnobStyle::Standard => 2.0,
        KnobStyle::Mini => 1.5,
    };
    if ctx.craft.control_craft == ControlCraft::Glaze && !state.disabled {
        ctx.cmds.push(Command::Line {
            from: Point::new(center.x + dx * inner + 0.55, center.y + dy * inner + 0.55),
            to: Point::new(center.x + dx * outer + 0.55, center.y + dy * outer + 0.55),
            width: pointer_w * 0.6,
            color: pal
                .light
                .with_alpha((pal.light.a * 0.45).clamp(0.0, 0.45) * alpha_mul),
        });
    }
    ctx.cmds.push(Command::Line {
        from: Point::new(center.x + dx * inner, center.y + dy * inner),
        to: Point::new(center.x + dx * outer, center.y + dy * outer),
        width: pointer_w,
        color: pointer_c,
    });

    // 6. Optional label (above) & tabular mono readout (below) with adaptive step-down on tight widths
    let text_avail_w = (rect.width - 1.0).max(0.0);
    if let Some(label) = show_label.filter(|_| rect.width >= 12.0) {
        let lr = Rect::new(rect.x, rect.y + v_pad, rect.width, label_h);
        let lbl_style = fit_knob_type_style(
            ctx.text,
            label,
            type_scale::SMALL_10_5,
            text_avail_w,
            &[9.5, 9.0, 8.5],
        );
        ctx.text.draw_label(
            label,
            &lbl_style,
            lr,
            TextAlign::Center,
            pal.muted.with_alpha(pal.muted.a * alpha_mul),
            ctx.cmds,
        );
    }
    if let Some(readout) = show_readout.filter(|_| rect.width >= 12.0) {
        let rr = Rect::new(
            rect.x,
            rect.bottom() - v_pad - readout_h,
            rect.width,
            readout_h,
        );
        let readout_c =
            if spec.style == KnobStyle::Standard || pressed || (state.hovered && !state.disabled) {
                pal.ink
            } else {
                pal.sub
            };
        let (base_ro, steps): (TypeStyle, &[f32]) = match spec.style {
            KnobStyle::Standard => (
                type_scale::READOUT_11.with_size(13.).with_weight(600),
                &[12., 11., 10.5, 10.0, 9.5, 9.0, 8.5],
            ),
            KnobStyle::Mini => (
                TypeStyle {
                    size: 10.0,
                    line_height: 12.5,
                    ..type_scale::READOUT_11
                },
                &[9.5, 9.0, 8.5],
            ),
        };
        let ro_style = fit_knob_type_style(ctx.text, readout, base_ro, text_avail_w, steps);
        ctx.text.draw_label(
            readout,
            &ro_style,
            rr,
            TextAlign::Center,
            readout_c.with_alpha(readout_c.a * alpha_mul),
            ctx.cmds,
        );
    }

    let hit_rect = Rect::new(
        center.x - outer_d * 0.5,
        center.y - outer_d * 0.5,
        outer_d,
        outer_d,
    );
    if !state.disabled {
        emit_focus_ring(cap_rect, r, state.focused, pal, ctx.cmds);
    }
    hit_rect
}

fn fit_knob_type_style(
    text_engine: &mut TextEngine,
    text: &str,
    base: TypeStyle,
    avail_w: f32,
    sizes: &[f32],
) -> TypeStyle {
    if text_engine.measure(text, &base).0 <= avail_w + 0.01 {
        return base;
    }
    for &sz in sizes {
        let candidate = TypeStyle {
            size: sz,
            line_height: (sz + 2.5).max(sz),
            ..base
        };
        if text_engine.measure(text, &candidate).0 <= avail_w + 0.01 {
            return candidate;
        }
    }
    let last = *sizes.last().unwrap_or(&base.size);
    TypeStyle {
        size: last,
        line_height: (last + 2.5).max(last),
        ..base
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_ui_core::{ClipHue, ThemeCraft, ThemeId};

    #[test]
    fn tight_width_readouts_step_down_without_truncating_and_keep_tabular() {
        let mut text = TextEngine::bundled_only();
        for (ro, w) in [
            ("-9.0 dB", 44.0_f32),
            ("2.40 kHz", 46.0),
            ("+2.0 dB", 44.0),
            ("-1.2 dB", 44.0),
            ("5.2 kHz", 44.0),
        ] {
            let styled = fit_knob_type_style(
                &mut text,
                ro,
                type_scale::READOUT_11,
                w - 1.0,
                &[10.5, 10.0, 9.5, 9.0, 8.5],
            );
            assert!(styled.tabular, "knob readout must stay tabular");
            let shaped = text.shape_line(ro, &styled, Some(w));
            assert!(
                !shaped.truncated,
                "readout '{ro}' at width {w} truncated to '{}' (style size {})",
                shaped.text, styled.size
            );
        }

        for (lbl, w) in [
            ("FX", 34.0_f32),
            ("Room", 34.0),
            ("Plate", 34.0),
            ("Pan", 34.0),
        ] {
            let base = TypeStyle {
                size: 10.0,
                line_height: 12.5,
                ..type_scale::READOUT_11
            };
            let styled = fit_knob_type_style(&mut text, lbl, base, w - 1.0, &[9.5, 9.0, 8.5]);
            let shaped = text.shape_line(lbl, &styled, Some(w));
            assert!(
                !shaped.truncated,
                "mini knob label '{lbl}' at width {w} truncated to '{}'",
                shaped.text
            );
        }
    }

    #[test]
    fn hardware_tick_scale_renders_across_all_five_themes() {
        let mut text = TextEngine::bundled_only();
        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            let spec = KnobSpec::new(0.45, ClipHue::Ochre.color(theme))
                .default_value(0.25)
                .label("Cutoff")
                .readout("2.40 kHz");
            let hit = draw_knob(
                &mut ctx,
                Rect::new(0.0, 0.0, 48.0, 68.0),
                &spec,
                WidgetState::NORMAL,
            );
            assert!(!hit.is_empty());
            let tick_count = cmds
                .iter()
                .filter(|c| matches!(c, Command::Line { .. }))
                .count();
            // 11 hardware scale ticks + 1 default detent + 1 pointer line = 13 lines
            assert!(
                tick_count >= 12,
                "{theme:?}: expected hardware tick scale + pointer, got {tick_count} lines"
            );
        }
    }
}
