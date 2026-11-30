//! Toggle switches, checkboxes, and compact track M / S / Arm strips (re-exported by `button`).

use purloom_gfx::{Color, Command, Rect};
use purloom_ui_core::{radius, type_scale, Elevation, TextAlign};

use crate::icons::{draw_icon, Icon};
use crate::{emit_focus_ring, press_rect, PaintCtx, WidgetState};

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
    let on_color = tint.unwrap_or(pal.ink);
    let track_fill = pal.control_track.mix(on_color, t);
    ctx.cmds.push(Command::Rect {
        rect,
        radius: r,
        color: track_fill,
    });

    let pad = 2.0;
    let thumb_d = (rect.height - pad * 2.0).max(4.0);
    let travel = (rect.width - thumb_d - pad * 2.0).max(0.0);
    let thumb = Rect::new(rect.x + pad + travel * t, rect.y + pad, thumb_d, thumb_d);
    let thumb = press_rect(thumb, state.pressed);
    Elevation::E1Raised.emit(thumb, thumb.height * 0.5, pal.raised, pal, ctx.cmds);
    emit_focus_ring(rect, r, state.focused, pal, ctx.cmds);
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
    let box_s = rect.height.min(15.0);
    let box_r = Rect::new(rect.x, rect.center().y - box_s * 0.5, box_s, box_s);
    if checked {
        ctx.cmds.push(Command::Rect {
            rect: box_r,
            radius: radius::CHIP,
            color: pal.select,
        });
        draw_icon(Icon::Check, box_r.inflate(-2.0), pal.on_primary, ctx.cmds);
    } else {
        ctx.cmds.push(Command::RoundedRect {
            rect: box_r,
            radii: [radius::CHIP; 4],
            fill: pal.raised,
            border_width: 1.0,
            border_color: if state.hovered {
                pal.line_strong
            } else {
                pal.line
            },
        });
    }
    if let Some(text) = label {
        let tr = Rect::new(
            box_r.right() + 6.0,
            rect.y,
            (rect.right() - (box_r.right() + 6.0)).max(0.0),
            rect.height,
        );
        ctx.text.draw_label(
            text,
            &type_scale::BODY_12,
            tr,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }
    emit_focus_ring(box_r, radius::CHIP, state.focused, pal, ctx.cmds);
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

/// Draws compact circular/squircle `[Auto] M / S / Arm` toggles matching Figma Day & Night frames.
pub fn draw_track_msr(ctx: &mut PaintCtx<'_>, rect: Rect, state: TrackMsrState) -> MsrRects {
    if rect.is_empty() {
        return MsrRects::default();
    }
    let pal = ctx.palette;
    let count = if state.auto_open.is_some() { 4 } else { 3 };
    let gap = 3.0;
    let size = rect
        .height
        .min((rect.width - gap * (count - 1) as f32) / count as f32)
        .max(12.0);
    let total_w = size * count as f32 + gap * (count - 1) as f32;
    let mut x = rect.right() - total_w;
    let y = rect.center().y - size * 0.5;
    let mut out = MsrRects::default();

    if let Some(open) = state.auto_open {
        let r = Rect::new(x, y, size, size);
        out.auto = Some(r);
        let dr = press_rect(r, state.pressed == Some(MsrSlot::Auto));
        let (bg, fg) = if open {
            (pal.raised, pal.ink)
        } else if state.hovered == Some(MsrSlot::Auto) {
            (pal.sheet_3, pal.sub)
        } else {
            (pal.sheet_2, pal.muted)
        };
        ctx.cmds.push(Command::RoundedRect {
            rect: dr,
            radii: [size * 0.5; 4],
            fill: bg,
            border_width: 1.0,
            border_color: if open { pal.line_strong } else { pal.line },
        });
        draw_icon(Icon::Automation, dr.inflate(-3.0), fg, ctx.cmds);
        x += size + gap;
    }

    let mr = Rect::new(x, y, size, size);
    out.mute = mr;
    draw_msr_letter(
        ctx,
        mr,
        "M",
        state.mute,
        pal.ink,
        pal.raised,
        state.hovered == Some(MsrSlot::Mute),
        state.pressed == Some(MsrSlot::Mute),
    );
    x += size + gap;

    let sr = Rect::new(x, y, size, size);
    out.solo = sr;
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
    x += size + gap;

    let ar = Rect::new(x, y, size, size);
    out.arm = ar;
    let dr = press_rect(ar, state.pressed == Some(MsrSlot::Arm));
    let bg = if state.arm {
        pal.record.with_alpha(0.22)
    } else if state.hovered == Some(MsrSlot::Arm) {
        pal.sheet_3
    } else {
        pal.sheet_2
    };
    ctx.cmds.push(Command::RoundedRect {
        rect: dr,
        radii: [radius::CHIP; 4],
        fill: bg,
        border_width: 1.0,
        border_color: if state.arm { pal.record } else { pal.line },
    });
    ctx.cmds.push(Command::Circle {
        center: dr.center(),
        radius: (size * 0.19).clamp(2.2, 3.8),
        color: if state.arm {
            pal.record
        } else {
            pal.record.with_alpha(0.65)
        },
    });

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
    } else if hovered {
        (pal.sheet_3, pal.line_strong, pal.ink)
    } else {
        (pal.sheet_2, pal.line, pal.muted)
    };
    ctx.cmds.push(Command::RoundedRect {
        rect: dr,
        radii: [radius::CHIP; 4],
        fill: bg,
        border_width: 1.0,
        border_color: bd,
    });
    ctx.text.draw_label(
        letter,
        &type_scale::CAPTION_10,
        dr,
        TextAlign::Center,
        fg,
        ctx.cmds,
    );
}
