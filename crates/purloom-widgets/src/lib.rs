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
    Elevation, InputState, Palette, ShadowKind, TextEngine, ThemeCraft, ThemeId, WidgetId,
};

pub use button::{
    draw_checkbox, draw_pill_button, draw_segmented_control, draw_toggle_switch, draw_track_msr,
    draw_transport_button, pill_ideal_width, MsrRects, MsrSlot, PillVariant, SegmentItem,
    TrackMsrState, TransportKind,
};
pub use clip::{draw_clip, draw_waveform_columns, ClipContent, ClipSpec, MiniMidiNote};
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
    draw_layout_edit_outline, draw_seam, draw_sheet, draw_splitter, draw_well, FloatGlassOptions,
    Orientation,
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

/// Shared tactile `E1` box surface:
/// - `pressed`: collapses outer drop shadow, draws recessed fill + top `pal.shade` inner shadow
///   + inverted `(0, -1)` bottom `pal.light` rim catchlight.
/// - `!pressed && raised`: emits `E1Raised` drop shadows, surface fill (routing neutral Aluminum
///   surfaces through `BrushedMetal`), optional border BEFORE the 1px top `pal.light` chamfer so
///   the border never overwrites the specular highlight.
/// - `!pressed && !raised`: flat surface + optional border.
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

    if pressed {
        let is_neutral_metal = fill.a >= 0.99
            && ctx.craft.brushed.is_some()
            && (fill == pal.raised
                || fill == pal.sheet
                || fill == pal.sheet_2
                || fill == pal.sheet_3);
        if let (true, Some(metal)) = (is_neutral_metal, ctx.craft.brushed) {
            ctx.cmds.push(Command::BrushedMetal {
                rect,
                radius: [radius; 4],
                base: fill,
                tint: metal.dye,
                chamfer_light: Color::TRANSPARENT,
                chamfer_shade: Color::TRANSPARENT,
                grain_strength: metal.streak * 0.75,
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
        ctx.cmds.push(Command::InnerShadow {
            rect,
            radius,
            blur: 2.5,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: pal.shade,
        });
        let light_a = if ctx.theme.is_dark() {
            pal.light.a
        } else {
            (pal.light.a * 0.7).min(0.85)
        };
        ctx.cmds.push(Command::InnerShadow {
            rect,
            radius,
            blur: 0.0,
            spread: 0.0,
            offset: Point::new(0.0, -1.0),
            color: pal.light.with_alpha(light_a),
        });
        return;
    }

    if raised {
        let layers = Elevation::E1Raised.layers(pal);
        for l in layers.iter().filter(|l| l.kind == ShadowKind::Drop) {
            ctx.cmds.push(Command::Shadow {
                rect,
                radius,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
            });
        }
        let is_neutral_metal = ctx.craft.brushed.is_some()
            && (fill == pal.raised || fill == pal.sheet || fill == pal.sheet_2);
        if is_neutral_metal {
            ctx.cmds
                .extend(ctx.craft.surface_commands(rect, radius, fill));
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
        for l in layers.iter().filter(|l| l.kind == ShadowKind::Inner) {
            ctx.cmds.push(Command::InnerShadow {
                rect,
                radius,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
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
