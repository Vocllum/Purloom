//! Pure, business-logic-free tactile widget library for Purloom Studio v2.
//!
//! Every widget paints directly into `purloom_gfx::Command`s using the Figma tokens,
//! elevation stacks, materials and CJK-capable `TextEngine` from `purloom-ui-core`.

pub mod button;
pub mod clip;
pub mod curve;
pub mod fader;
pub mod field;
pub mod icons;
pub mod knob;
pub mod sheet;

#[cfg(test)]
mod tests;

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    ControlCraft, ControlCraftParams, Elevation, InputState, Palette, ShadowKind, TextEngine,
    ThemeCraft, ThemeId, WidgetId,
};

pub use button::{
    draw_checkbox, draw_pill_button, draw_segmented_control, draw_toggle_switch, draw_track_msr,
    draw_transport_button, pill_ideal_width, MsrRects, MsrSlot, PillVariant, SegmentItem,
    TrackMsrState, TransportKind,
};
pub use clip::{
    best_header_text_color, draw_clip, draw_waveform_columns, ClipContent, ClipSpec, MiniMidiNote,
};
pub use curve::{
    draw_eq_curve, draw_osc_display, EqCurveSpec, FilterMode, OscDisplaySpec, OscWave,
};
pub use fader::{
    db_to_fader_norm, draw_horizontal_slider, draw_lufs_meter, draw_stereo_meter,
    draw_vertical_fader, fader_drag_value, fader_norm_to_db, FaderGeometry, FaderSpec,
    LufsMeterSpec, StereoMeterSpec,
};
pub use field::{
    clip_picker_palette, draw_color_picker_popover, draw_color_swatch, draw_scrub_field,
    draw_search_field, draw_select_chip, scrub_delta, ColorPickerHit, SearchFieldHit,
};
pub use icons::{draw_icon, Icon};
pub use knob::{
    draw_knob, knob_apply_drag, knob_apply_wheel, knob_double_click_reset, knob_drag_delta,
    KnobSpec, KnobStyle, KNOB_DRAG_PX, KNOB_FINE_MULTIPLIER, KNOB_START_ANGLE, KNOB_SWEEP_ANGLE,
};
pub use sheet::{
    draw_desk_backdrop, draw_desk_backdrop_with_palette, draw_float_glass,
    draw_layout_edit_outline, draw_seam, draw_sheet, draw_splitter, draw_well, draw_well_crafted,
    FloatGlassOptions, Orientation,
};

/// Interactive presentation state for a single widget, resolved from `InputState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WidgetState {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    pub active: bool,
    pub disabled: bool,
}

impl WidgetState {
    pub const NORMAL: Self = Self {
        hovered: false,
        pressed: false,
        focused: false,
        active: false,
        disabled: false,
    };

    pub fn from_input(id: WidgetId, input: &InputState) -> Self {
        Self {
            hovered: input.hovered() == Some(id),
            pressed: input.is_pressed(id),
            focused: input.focus() == Some(id),
            active: false,
            disabled: false,
        }
    }

    pub const fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub const fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub const fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = pressed;
        self
    }

    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

/// Shared paint context passed into composite widgets.
pub struct PaintCtx<'a> {
    pub theme: ThemeId,
    pub palette: &'a Palette,
    pub craft: &'a ThemeCraft,
    pub text: &'a mut TextEngine,
    pub cmds: &'a mut Vec<Command>,
    pub reduce_transparency: bool,
}

impl<'a> PaintCtx<'a> {
    pub fn new(
        theme: ThemeId,
        craft: &'a ThemeCraft,
        text: &'a mut TextEngine,
        cmds: &'a mut Vec<Command>,
    ) -> Self {
        Self {
            theme,
            palette: theme.palette(),
            craft,
            text,
            cmds,
            reduce_transparency: false,
        }
    }

    /// Creates a paint context with a custom (e.g. cross-fading) palette.
    pub fn with_palette(
        theme: ThemeId,
        palette: &'a Palette,
        craft: &'a ThemeCraft,
        text: &'a mut TextEngine,
        cmds: &'a mut Vec<Command>,
    ) -> Self {
        Self {
            theme,
            palette,
            craft,
            text,
            cmds,
            reduce_transparency: false,
        }
    }

    pub fn with_reduce_transparency(mut self, reduce: bool) -> Self {
        self.reduce_transparency = reduce;
        self
    }

    pub fn is_dark(&self) -> bool {
        self.palette.is_dark()
    }
}

/// Subtle tactile press compression (0.97 scale feel) around the rect center.
pub(crate) fn press_rect(rect: Rect, pressed: bool) -> Rect {
    if !pressed || rect.is_empty() {
        return rect;
    }
    let dx = (rect.width * 0.015).clamp(0.4, 1.5);
    let dy = (rect.height * 0.015).clamp(0.4, 1.0);
    rect.inflate_xy(-dx, -dy).translate(0.0, 0.5)
}

/// Draws a Lake focus ring outside `rect` when `focused` is true.
pub(crate) fn emit_focus_ring(
    rect: Rect,
    radius: f32,
    focused: bool,
    palette: &Palette,
    cmds: &mut Vec<Command>,
) {
    if !focused || rect.is_empty() {
        return;
    }
    cmds.push(Command::Outline {
        rect: rect.inflate(1.5),
        radius: radius + 1.5,
        width: 1.5,
        color: palette.select,
    });
}

pub(crate) struct GlazeCapColors {
    pub highlight: Color,
    pub rim_light: Color,
    pub rim_shade: Color,
    pub gloss: f32,
    pub warmth: f32,
}

fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn relative_luminance(c: Color) -> f32 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

pub(crate) fn glaze_cap_colors(
    fill: Color,
    pal: &Palette,
    params: ControlCraftParams,
    pressed: bool,
    alpha_mul: f32,
) -> GlazeCapColors {
    let a = alpha_mul.clamp(0.0, 1.0);
    let hi_s = params.highlight_strength.clamp(0.0, 1.5);
    let sh_s = params.shadow_strength.clamp(0.0, 1.5);
    let gloss = params.gloss_exponent.clamp(4.0, 64.0);
    let luma = relative_luminance(fill);
    let max_c = fill.r.max(fill.g).max(fill.b).clamp(0.0, 1.0);
    let min_c = fill.r.min(fill.g).min(fill.b).clamp(0.0, 1.0);
    let chroma = max_c - min_c;

    if luma >= 0.55 && chroma < 0.25 {
        if pal.is_dark() {
            let hi_rgb = fill.mix(Color::rgb(0xF5, 0xF8, 0xFF), 0.35);
            return GlazeCapColors {
                highlight: hi_rgb.with_alpha((0.55 * hi_s).clamp(0.0, 1.0) * a),
                rim_light: Color::rgb(0xFF, 0xFF, 0xFF)
                    .with_alpha((if pressed { 0.28 } else { 0.65 } * hi_s).clamp(0.0, 1.0) * a),
                rim_shade: Color::rgb(0x03, 0x06, 0x0C)
                    .with_alpha((if pressed { 0.42 } else { 0.28 } * sh_s).clamp(0.0, 0.55) * a),
                gloss,
                warmth: params.warmth.min(-0.15),
            };
        }
        return GlazeCapColors {
            highlight: Color::rgb(0xFF, 0xFD, 0xF8)
                .with_alpha((0.92 * hi_s).clamp(0.0, 1.0) * a),
            rim_light: Color::rgb(0xFF, 0xFF, 0xFE)
                .with_alpha((if pressed { 0.35 } else { 0.90 } * hi_s).clamp(0.0, 1.0) * a),
            rim_shade: pal
                .shade
                .with_alpha((pal.shade.a * if pressed { 0.95 } else { 0.72 } * sh_s).clamp(0.0, 0.35) * a),
            gloss,
            warmth: params.warmth.max(0.18),
        };
    }

    if pal.is_dark() && luma < 0.12 && chroma < 0.20 {
        let hi_rgb = fill.mix(Color::rgb(0x5A, 0x6A, 0x86), 0.45);
        return GlazeCapColors {
            highlight: hi_rgb.with_alpha((0.88 * hi_s).clamp(0.0, 1.0) * a),
            rim_light: Color::rgb(0xDF, 0xE8, 0xFF)
                .with_alpha((if pressed { 0.14 } else { 0.28 } * hi_s).clamp(0.0, 1.0) * a),
            rim_shade: Color::rgb(0x03, 0x06, 0x0C)
                .with_alpha((0.58 * sh_s).clamp(0.0, 0.85) * a),
            gloss,
            warmth: params.warmth.min(-0.15),
        };
    }

    if pal.is_dark() {
        let hi_rgb = fill.mix(Color::rgb(0xFF, 0xFD, 0xFA), 0.16);
        GlazeCapColors {
            highlight: hi_rgb.with_alpha((0.38 * hi_s).clamp(0.0, 1.0) * a),
            rim_light: Color::rgb(0xFF, 0xFF, 0xFF)
                .with_alpha((if pressed { 0.18 } else { 0.38 } * hi_s).clamp(0.0, 1.0) * a),
            rim_shade: Color::rgb(0x03, 0x06, 0x0C)
                .with_alpha((if pressed { 0.55 } else { 0.42 } * sh_s).clamp(0.0, 0.70) * a),
            gloss,
            warmth: params.warmth.min(-0.15),
        }
    } else {
        let t = ((luma - 0.02) / 0.14).clamp(0.0, 1.0);
        let lift = 0.15 - 0.10 * t;
        let hi_alpha = 0.50 - 0.42 * t;
        let hi_rgb = fill.mix(Color::rgb(0xFF, 0xFD, 0xF8), lift);
        GlazeCapColors {
            highlight: hi_rgb.with_alpha((hi_alpha * hi_s).clamp(0.0, 1.0) * a),
            rim_light: Color::rgb(0xFF, 0xFD, 0xF8)
                .with_alpha((if pressed { 0.16 } else { 0.34 } * hi_s).clamp(0.0, 1.0) * a),
            rim_shade: fill
                .mix(Color::rgb(0x06, 0x08, 0x0D), 0.72)
                .with_alpha((if pressed { 0.62 } else { 0.48 } * sh_s).clamp(0.0, 0.72) * a),
            gloss,
            warmth: params.warmth.max(0.12),
        }
    }
}

pub(crate) fn emit_e1_drop_shadows(
    rect: Rect,
    radius: f32,
    pal: &Palette,
    params: ControlCraftParams,
    cmds: &mut Vec<Command>,
) {
    let sh_s = params.shadow_strength.clamp(0.0, 1.5);
    for l in Elevation::E1Raised
        .layers(pal)
        .into_iter()
        .filter(|l| l.kind == ShadowKind::Drop)
    {
        cmds.push(Command::Shadow {
            rect,
            radius,
            blur: l.blur,
            spread: l.spread,
            offset: l.offset,
            color: l.color.with_alpha((l.color.a * sh_s).clamp(0.0, 1.0)),
        });
    }
}

pub(crate) fn emit_e1_pressed_inners(
    rect: Rect,
    radius: f32,
    pal: &Palette,
    is_dark: bool,
    alpha_mul: f32,
    cmds: &mut Vec<Command>,
) {
    let a = alpha_mul.clamp(0.0, 1.0);
    cmds.push(Command::InnerShadow {
        rect,
        radius,
        blur: 2.5,
        spread: 0.0,
        offset: Point::new(0.0, 1.0),
        color: pal.shade.with_alpha(pal.shade.a * a),
    });
    let light_a = if is_dark {
        pal.light.a
    } else {
        (pal.light.a * 0.7).min(0.85)
    };
    cmds.push(Command::InnerShadow {
        rect,
        radius,
        blur: 0.0,
        spread: 0.0,
        offset: Point::new(0.0, -1.0),
        color: pal.light.with_alpha(light_a * a),
    });
}

/// Shared tactile `E1` box surface routed strictly by `ctx.craft.control_craft`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_e1_box(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    radius: f32,
    fill: Color,
    border: Color,
    border_width: f32,
    pressed: bool,
    raised: bool,
) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let bw = if border.a > 0.001 && border_width > 0.0 {
        border_width
    } else {
        0.0
    };
    let eff_alpha = fill.a.clamp(0.0, 1.0);

    match ctx.craft.control_craft {
        ControlCraft::Glaze => {
            let soft_border = if border == pal.select {
                border
            } else {
                border.with_alpha(border.a * 0.40)
            };
            if pressed {
                ctx.cmds.push(Command::RoundedRect {
                    rect,
                    radii: [radius; 4],
                    fill,
                    border_width: bw,
                    border_color: soft_border,
                });
                emit_e1_pressed_inners(rect, radius, pal, ctx.is_dark(), eff_alpha, ctx.cmds);
                return;
            }
            if raised {
                emit_e1_drop_shadows(rect, radius, pal, ctx.craft.craft_params, ctx.cmds);
                let g = glaze_cap_colors(fill, pal, ctx.craft.craft_params, false, eff_alpha);
                ctx.cmds.push(Command::CeramicCap {
                    rect,
                    radii: [radius; 4],
                    base: fill,
                    highlight: g.highlight,
                    rim_light: g.rim_light,
                    rim_shade: g.rim_shade,
                    gloss: (g.gloss * 0.72).clamp(4.0, 64.0),
                    warmth: g.warmth,
                });
                if bw > 0.0 && border == pal.select {
                    ctx.cmds.push(Command::Outline {
                        rect,
                        radius,
                        width: bw,
                        color: border,
                    });
                }
            } else {
                ctx.cmds.push(Command::RoundedRect {
                    rect,
                    radii: [radius; 4],
                    fill,
                    border_width: bw,
                    border_color: soft_border,
                });
            }
        }
        ControlCraft::Letterpress => {
            let crisp_border = if bw > 0.0 {
                border
            } else {
                pal.line_strong.with_alpha(pal.line_strong.a * eff_alpha)
            };
            let crisp_bw = if bw > 0.0 { bw } else { 1.0 };
            ctx.cmds.push(Command::RoundedRect {
                rect,
                radii: [radius; 4],
                fill,
                border_width: crisp_bw,
                border_color: crisp_border,
            });
            if pressed {
                emit_e1_pressed_inners(rect, radius, pal, ctx.is_dark(), eff_alpha, ctx.cmds);
            } else if raised {
                ctx.cmds.push(Command::InnerShadow {
                    rect,
                    radius,
                    blur: 1.5,
                    spread: 0.0,
                    offset: Point::new(0.0, 1.0),
                    color: pal.shade_2.with_alpha(pal.shade_2.a * eff_alpha),
                });
            }
        }
        ControlCraft::Frost => {
            let frosted_fill = fill.with_alpha((fill.a * 0.80).clamp(0.0, 0.92));
            let frost_border = if border == pal.select {
                border
            } else {
                pal.light.with_alpha(0.55 * eff_alpha)
            };
            let frost_bw = if bw > 0.0 { bw } else { 1.0 };
            if pressed {
                ctx.cmds.push(Command::RoundedRect {
                    rect,
                    radii: [radius; 4],
                    fill: frosted_fill,
                    border_width: frost_bw,
                    border_color: frost_border,
                });
                emit_e1_pressed_inners(rect, radius, pal, ctx.is_dark(), eff_alpha, ctx.cmds);
                return;
            }
            if raised {
                emit_e1_drop_shadows(rect, radius, pal, ctx.craft.craft_params, ctx.cmds);
                ctx.cmds.push(Command::RoundedRect {
                    rect,
                    radii: [radius; 4],
                    fill: frosted_fill,
                    border_width: frost_bw,
                    border_color: frost_border,
                });
                ctx.cmds.push(Command::InnerShadow {
                    rect,
                    radius,
                    blur: 0.0,
                    spread: 0.0,
                    offset: Point::new(0.0, 1.0),
                    color: pal.light.with_alpha(pal.light.a * eff_alpha),
                });
            } else {
                ctx.cmds.push(Command::RoundedRect {
                    rect,
                    radii: [radius; 4],
                    fill: frosted_fill,
                    border_width: frost_bw,
                    border_color: frost_border,
                });
            }
        }
        ControlCraft::Anodized => {
            let metal_dye = ctx
                .craft
                .brushed
                .map_or(Color::TRANSPARENT, |m| m.dye);
            let metal_streak = ctx.craft.brushed.map_or(0.45, |m| m.streak);
            let metal_chamfer = ctx.craft.brushed.map_or(0.50, |m| m.chamfer);
            let is_neutral = fill == pal.raised
                || fill == pal.sheet
                || fill == pal.sheet_2
                || fill == pal.sheet_3
                || (ctx.craft.brushed.is_some()
                    && (fill.r - pal.raised.r).abs() < 0.02
                    && (fill.g - pal.raised.g).abs() < 0.02);
            if pressed {
                if is_neutral && eff_alpha >= 0.95 {
                    ctx.cmds.push(Command::BrushedMetal {
                        rect,
                        radius: [radius; 4],
                        base: fill,
                        tint: metal_dye,
                        chamfer_light: Color::TRANSPARENT,
                        chamfer_shade: Color::TRANSPARENT,
                        grain_strength: metal_streak * 0.75,
                    });
                    if bw > 0.0 {
                        ctx.cmds.push(Command::Outline {
                            rect,
                            radius,
                            width: bw,
                            color: border,
                        });
                    }
                } else {
                    ctx.cmds.push(Command::RoundedRect {
                        rect,
                        radii: [radius; 4],
                        fill,
                        border_width: bw,
                        border_color: border,
                    });
                }
                emit_e1_pressed_inners(rect, radius, pal, ctx.is_dark(), eff_alpha, ctx.cmds);
                return;
            }
            if raised {
                emit_e1_drop_shadows(rect, radius, pal, ctx.craft.craft_params, ctx.cmds);
                if is_neutral {
                    ctx.cmds.push(Command::BrushedMetal {
                        rect,
                        radius: [radius; 4],
                        base: fill,
                        tint: metal_dye,
                        chamfer_light: Color::rgb(0xFF, 0xFF, 0xFF)
                            .with_alpha(metal_chamfer * eff_alpha),
                        chamfer_shade: Color::rgb(0x00, 0x00, 0x00)
                            .with_alpha(metal_chamfer * 0.35 * eff_alpha),
                        grain_strength: metal_streak,
                    });
                    if bw > 0.0 {
                        ctx.cmds.push(Command::Outline {
                            rect,
                            radius,
                            width: bw,
                            color: border.with_alpha(border.a * 0.55),
                        });
                    }
                } else {
                    ctx.cmds.push(Command::RoundedRect {
                        rect,
                        radii: [radius; 4],
                        fill,
                        border_width: bw,
                        border_color: border,
                    });
                }
                ctx.cmds.push(Command::InnerShadow {
                    rect,
                    radius,
                    blur: 0.0,
                    spread: 0.0,
                    offset: Point::new(0.0, 1.0),
                    color: pal.light.with_alpha(pal.light.a * eff_alpha),
                });
            } else {
                ctx.cmds.push(Command::RoundedRect {
                    rect,
                    radii: [radius; 4],
                    fill,
                    border_width: bw,
                    border_color: border,
                });
            }
        }
    }
}

/// Splits `rect` horizontally into a truncated left label region and a fixed/measured right region
/// separated by `gap` so inline titles and trailing badges/readouts never overlap.
pub fn split_inline_pair(
    rect: Rect,
    pad_x: f32,
    gap: f32,
    right_measured_w: f32,
    min_right_w: f32,
) -> (Rect, Rect) {
    let inner_x = rect.x + pad_x;
    let inner_w = (rect.width - pad_x * 2.0).max(0.0);
    if inner_w <= 0.0 {
        return (Rect::ZERO, Rect::ZERO);
    }
    let right_w = right_measured_w.max(min_right_w).min(inner_w);
    let left_w = (inner_w - right_w - gap).max(0.0);
    let left = Rect::new(inner_x, rect.y, left_w, rect.height);
    let right = Rect::new(inner_x + inner_w - right_w, rect.y, right_w, rect.height);
    (left, right)
}
