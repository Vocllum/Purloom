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

use purloom_gfx::{Command, Rect};
use purloom_ui_core::{InputState, Palette, TextEngine, ThemeCraft, ThemeId, WidgetId};

pub use button::{
    draw_checkbox, draw_pill_button, draw_segmented_control, draw_toggle_switch, draw_track_msr,
    draw_transport_button, MsrRects, MsrSlot, PillVariant, SegmentItem, TrackMsrState,
    TransportKind,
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
    draw_desk_backdrop, draw_float_glass, draw_layout_edit_outline, draw_sheet, draw_splitter,
    draw_well, FloatGlassOptions, Orientation,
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
