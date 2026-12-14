//! Toggle switches, checkboxes, and compact track M / S / Arm strips (re-exported by `button`).

use purloom_gfx::{Color, Command, Rect};
use purloom_ui_core::{radius, type_scale, ControlCraft, TextAlign};

use crate::icons::{draw_icon, Icon};
use crate::sheet::draw_well_crafted;
use crate::{
    emit_e1_box, emit_e1_drop_shadows, emit_e1_pressed_inners, emit_focus_ring, glaze_cap_colors,
    press_rect, PaintCtx, WidgetState,
};

/// Draws the Figma toggle switch (`Control / toggle`). `anim_t` is `0.0` (off) to `1.0` (on).
pub fn draw_toggle_switch(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    anim_t: f32,
    tint: Option<Color>,
    state: WidgetState,
) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let t = anim_t.clamp(0.0, 1.0);
    let r = rect.height * 0.5;
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let on_color = tint.unwrap_or(pal.ink);
    let track_fill = pal.control_track.mix(on_color, t);
    if state.disabled {
        ctx.cmds.push(Command::RoundedRect {
            rect,
            radii: [r; 4],
            fill: track_fill.with_alpha(track_fill.a * alpha_mul),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
    } else {
        draw_well_crafted(rect, r, Some(track_fill), pal, ctx.craft, ctx.cmds);
    }

    let pad = 2.0;
    let thumb_d = (rect.height - pad * 2.0).max(4.0);
    let travel = (rect.width - thumb_d - pad * 2.0).max(0.0);
    let thumb = Rect::new(rect.x + pad + travel * t, rect.y + pad, thumb_d, thumb_d);
    let pressed = state.pressed && !state.disabled;
    let thumb = press_rect(thumb, pressed);
    let thumb_r = thumb.height * 0.5;
    if ctx.craft.control_craft == ControlCraft::Glaze {
        if !pressed && !state.disabled {
            emit_e1_drop_shadows(thumb, thumb_r, pal, ctx.craft.craft_params, ctx.cmds);
        }
        let thumb_fill = if pressed { pal.sheet_2 } else { pal.raised };
        let g = glaze_cap_colors(thumb_fill, pal, ctx.craft.craft_params, pressed, alpha_mul);
        ctx.cmds.push(Command::CeramicCap {
            rect: thumb,
            radii: [thumb_r; 4],
            base: thumb_fill.with_alpha(thumb_fill.a * alpha_mul),
            highlight: g.highlight,
            rim_light: g.rim_light,
            rim_shade: g.rim_shade,
            gloss: g.gloss,
            warmth: g.warmth,
        });
        if pressed {
            emit_e1_pressed_inners(thumb, thumb_r, pal, ctx.is_dark(), alpha_mul, ctx.cmds);
        }
    } else {
        emit_e1_box(
            ctx,
            thumb,
            thumb_r,
            pal.raised.with_alpha(pal.raised.a * alpha_mul),
            pal.line_strong.with_alpha(0.65 * alpha_mul),
            0.75,
            pressed,
            !pressed && !state.disabled,
        );
    }
    emit_focus_ring(rect, r, state.focused && !state.disabled, pal, ctx.cmds);
}

/// Draws a Figma checkbox (`FORM / CHECKBOX` in `00_components_motion.png`).
pub fn draw_checkbox(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    checked: bool,
    label: Option<&str>,
    state: WidgetState,
) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let pressed = state.pressed && !state.disabled;
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let box_s = rect.height.min(15.0);
    let box_r = press_rect(
        Rect::new(rect.x, rect.center().y - box_s * 0.5, box_s, box_s),
        pressed,
    );
    if checked {
        let fill = if pressed {
            pal.ink.mix(pal.sub, 0.18)
        } else {
            pal.ink
        };
        emit_e1_box(
            ctx,
            box_r,
            radius::CHIP,
            fill.with_alpha(fill.a * alpha_mul),
            Color::TRANSPARENT,
            0.0,
            pressed,
            false,
        );
        draw_icon(
            Icon::Check,
            box_r.inflate(-2.0),
            pal.play_on.with_alpha(pal.play_on.a * alpha_mul),
            ctx.cmds,
        );
    } else {
        let border = if (state.hovered && !state.disabled) || pressed {
            pal.line_strong
        } else {
            pal.line
        };
        let fill = if pressed { pal.sheet_3 } else { pal.raised };
        emit_e1_box(
            ctx,
            box_r,
            radius::CHIP,
            fill.with_alpha(fill.a * alpha_mul),
            border.with_alpha(border.a * alpha_mul),
            1.0,
            pressed,
            false,
        );
    }
    if let Some(text) = label {
        let tr = Rect::new(
            box_r.right() + 6.0,
            rect.y,
            (rect.right() - (box_r.right() + 6.0)).max(0.0),
            rect.height,
        );
        if tr.width >= 10.0 && tr.right() <= rect.right() + 0.01 {
            ctx.text.draw_label(
                text,
                &type_scale::BODY_12,
                tr,
                TextAlign::Start,
                pal.ink.with_alpha(pal.ink.a * alpha_mul),
                ctx.cmds,
            );
        }
    }
    emit_focus_ring(
        box_r,
        radius::CHIP,
        state.focused && !state.disabled,
        pal,
        ctx.cmds,
    );
}

/// Slot identifier for [`draw_track_msr`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MsrSlot {
    Auto,
    Mute,
    Solo,
    Arm,
}

/// State of a track's compact `[Auto] M S Arm` strip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrackMsrState {
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    /// When `Some(open)`, renders the automation-lane toggle button to the left of `M`.
    pub auto_open: Option<bool>,
    pub hovered: Option<MsrSlot>,
    pub pressed: Option<MsrSlot>,
}

/// Individual hit rects returned by [`draw_track_msr`] (pair with `HitRegion::slop(6.0)`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MsrRects {
    pub auto: Option<Rect>,
    pub mute: Rect,
    pub solo: Rect,
    pub arm: Rect,
}

pub fn layout_track_msr(rect: Rect, with_auto: bool) -> MsrRects {
    if rect.is_empty() {
        return MsrRects::default();
    }
    let count = if with_auto { 4 } else { 3 };
    let gap = 3.0;
    let size = rect
        .height
        .min((rect.width - gap * (count - 1) as f32) / count as f32)
        .max(12.0);
    let from_right = |i: f32| {
        Rect::new(
            rect.right() - size - (size + gap) * i,
            rect.center().y - size * 0.5,
            size,
            size,
        )
    };
    MsrRects {
        arm: from_right(0.0),
        solo: from_right(1.0),
        mute: from_right(2.0),
        auto: with_auto.then(|| from_right(3.0)),
    }
}

pub fn draw_track_msr(ctx: &mut PaintCtx<'_>, rect: Rect, state: TrackMsrState) -> MsrRects {
    let out = layout_track_msr(rect, state.auto_open.is_some());
    if rect.is_empty() {
        return out;
    }
    let pal = ctx.palette;
    let size = out.mute.width;
    if let (Some(open), Some(r)) = (state.auto_open, out.auto) {
        let pressed = state.pressed == Some(MsrSlot::Auto);
        let dr = press_rect(r, pressed);
        let (bg, fg) = if open {
            (pal.raised, pal.ink)
        } else if state.hovered == Some(MsrSlot::Auto) || pressed {
            (pal.sheet_3, pal.sub)
        } else {
            (pal.sheet_2, pal.muted)
        };
        emit_e1_box(
            ctx,
            dr,
            size * 0.5,
            bg,
            if open { pal.line_strong } else { pal.line },
            1.0,
            pressed,
            open && !pressed,
        );
        let inset = -(size * 0.22).clamp(2.2, 3.5);
        draw_icon(Icon::Automation, dr.inflate(inset), fg, ctx.cmds);
    }
    let mr = out.mute;
    let mute_active_bg = Color::rgb(0xD8, 0x90, 0x20);
    let mute_active_fg = Color::rgb(0x14, 0x16, 0x1A);
    draw_msr_letter(
        ctx,
        mr,
        "M",
        state.mute,
        mute_active_bg,
        mute_active_fg,
        state.hovered == Some(MsrSlot::Mute),
        state.pressed == Some(MsrSlot::Mute),
    );
    let sr = out.solo;
    draw_msr_letter(
        ctx,
        sr,
        "S",
        state.solo,
        pal.playhead,
        pal.on_primary,
        state.hovered == Some(MsrSlot::Solo),
        state.pressed == Some(MsrSlot::Solo),
    );
    let ar = out.arm;
    let arm_pressed = state.pressed == Some(MsrSlot::Arm);
    let arm_hovered = state.hovered == Some(MsrSlot::Arm);
    let dr = press_rect(ar, arm_pressed);
    let bg = if state.arm {
        pal.record
    } else if arm_hovered || arm_pressed {
        pal.raised
    } else {
        pal.sheet_2.with_alpha(0.58)
    };
    emit_e1_box(
        ctx,
        dr,
        radius::CONTROL,
        bg,
        if state.arm {
            pal.record
        } else if arm_hovered || arm_pressed {
            pal.line_strong
        } else {
            pal.line.with_alpha(0.32)
        },
        0.65,
        arm_pressed,
        (state.arm || arm_hovered) && !arm_pressed,
    );
    let center = dr.center();
    let radius = (size * 0.21).clamp(2.3, 3.8);
    if state.arm {
        ctx.cmds.push(Command::Circle {
            center,
            radius,
            color: Color::rgb(0xFF, 0xFA, 0xFA),
        });
    } else {
        ctx.cmds.push(Command::Outline {
            rect: Rect::new(
                center.x - radius,
                center.y - radius,
                2.0 * radius,
                2.0 * radius,
            ),
            radius,
            width: 1.25,
            color: if arm_hovered || arm_pressed {
                pal.record
            } else {
                pal.muted.mix(pal.record, 0.35)
            },
        });
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn draw_msr_letter(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    letter: &str,
    active: bool,
    active_bg: Color,
    active_fg: Color,
    hovered: bool,
    pressed: bool,
) {
    let pal = ctx.palette;
    let dr = press_rect(rect, pressed);
    let (bg, bd, fg) = if active {
        (active_bg, active_bg, active_fg)
    } else if hovered || pressed {
        (pal.raised, pal.line_strong, pal.ink)
    } else {
        (
            pal.sheet_2.with_alpha(0.58),
            pal.line.with_alpha(0.32),
            pal.muted,
        )
    };
    emit_e1_box(
        ctx,
        dr,
        radius::CONTROL,
        bg,
        bd,
        0.65,
        pressed,
        (active || hovered) && !pressed,
    );
    ctx.text.draw_label(
        letter,
        &type_scale::CAPTION_10,
        dr,
        TextAlign::Center,
        fg,
        ctx.cmds,
    );
}
