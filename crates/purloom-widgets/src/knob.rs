//! Tactile Figma rotary DAW knob: `E1 Raised` cap + shadow + `Arc` track & active sweep
//! + optional modulation halo arc + SDF pointer line + tabular mono readout + 1:1 vertical drag.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{type_scale, Elevation, TextAlign};

use crate::{emit_focus_ring, PaintCtx, WidgetState};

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
    if rect.is_empty() {
        return Rect::ZERO;
    }
    let pal = ctx.palette;
    let val = spec.value.clamp(0.0, 1.0);
    let v_pad = if rect.height >= 48.0 { 2.0 } else { 0.0 };
    let gap = if rect.height >= 54.0 { 3.0 } else { 1.5 };
    let label_h = if spec.label.is_some() { 13.0 } else { 0.0 };
    let readout_h = if spec.readout.is_some() { 13.0 } else { 0.0 };
    let knob_top = rect.y
        + v_pad
        + if spec.label.is_some() {
            label_h + gap
        } else {
            0.0
        };
    let knob_bot = rect.bottom()
        - v_pad
        - if spec.readout.is_some() {
            readout_h + gap
        } else {
            0.0
        };
    let knob_area_h = (knob_bot - knob_top).max(12.0);

    let max_d = match spec.style {
        KnobStyle::Standard => 34.0,
        KnobStyle::Mini => 20.0,
    };
    let outer_d = rect.width.min(knob_area_h).min(max_d);
    let center = Point::new(rect.center().x, knob_top + knob_area_h * 0.5);
    let arc_w = match spec.style {
        KnobStyle::Standard => 2.25,
        KnobStyle::Mini => 1.75,
    };
    let arc_r = (outer_d * 0.5 - arc_w * 0.5).max(4.0);
    let cap_r = (arc_r - arc_w - 2.0).max(3.5);

    // 1. Track background arc
    ctx.cmds.push(Command::Arc {
        center,
        radius: arc_r,
        start: KNOB_START_ANGLE,
        sweep: KNOB_SWEEP_ANGLE,
        width: arc_w,
        color: pal.control_track,
    });

    // 2. Active value sweep arc
    let (sweep_start, sweep_len) = if spec.bipolar {
        let mid = knob_angle(0.5);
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
            color: spec.accent,
        });
    }

    // 3. Optional Bitwig-style modulation range halo arc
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
                color: spec.accent.with_alpha(0.65),
            });
        }
    }

    // 4. Tactile E1 Raised circular cap
    let cap_scale = if state.pressed { 0.96 } else { 1.0 };
    let r = cap_r * cap_scale;
    let cap_rect = Rect::new(center.x - r, center.y - r, r * 2.0, r * 2.0);
    let cap_fill = if state.pressed {
        pal.sheet_2
    } else if state.hovered {
        pal.raised
    } else {
        pal.raised.mix(pal.sheet, 0.12)
    };
    Elevation::E1Raised.emit(cap_rect, r, cap_fill, pal, ctx.cmds);
    ctx.cmds.push(Command::Outline {
        rect: cap_rect,
        radius: r,
        width: if state.focused || state.pressed {
            1.25
        } else {
            0.9
        },
        color: if state.focused || state.pressed {
            pal.select
        } else if state.hovered {
            pal.line_strong
        } else {
            pal.line
        },
    });

    // 5. Crisp SDF pointer indicator line
    let angle = knob_angle(val);
    let (dx, dy) = (angle.cos(), angle.sin());
    let inner = r * 0.24;
    let outer = r * 0.82;
    ctx.cmds.push(Command::Line {
        from: Point::new(center.x + dx * inner, center.y + dy * inner),
        to: Point::new(center.x + dx * outer, center.y + dy * outer),
        width: match spec.style {
            KnobStyle::Standard => 1.75,
            KnobStyle::Mini => 1.4,
        },
        color: if state.disabled { pal.muted } else { pal.ink },
    });

    // 6. Optional label (above) & tabular mono readout (below) with clean vertical rhythm
    if let Some(label) = spec.label {
        let lr = Rect::new(rect.x, rect.y + v_pad, rect.width, label_h);
        ctx.text.draw_label(
            label,
            &type_scale::SMALL_10_5,
            lr,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
    }
    if let Some(readout) = spec.readout {
        let rr = Rect::new(
            rect.x,
            rect.bottom() - v_pad - readout_h,
            rect.width,
            readout_h,
        );
        ctx.text.draw_label(
            readout,
            &type_scale::READOUT_11,
            rr,
            TextAlign::Center,
            if state.pressed || state.hovered {
                pal.ink
            } else {
                pal.sub
            },
            ctx.cmds,
        );
    }

    let hit_rect = Rect::new(
        center.x - outer_d * 0.5,
        center.y - outer_d * 0.5,
        outer_d,
        outer_d,
    );
    emit_focus_ring(cap_rect, r, state.focused, pal, ctx.cmds);
    hit_rect
}
