//! Vertical dB channel faders, horizontal track sliders, stereo peak meters, and LUFS loudness bar.

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, ControlCraft, Palette, TextAlign};

use crate::sheet::{draw_well, draw_well_crafted};
use crate::{
    emit_e1_box, emit_e1_drop_shadows, emit_e1_pressed_inners, emit_focus_ring, glaze_cap_colors,
    press_rect, PaintCtx, WidgetState,
};

/// Scale ticks matching the Figma Night mixer (`+6 / 0 / -12 / -24 / -48`).
const FADER_TICKS: &[(f32, &str)] = &[
    (6.0, "+6"),
    (0.0, "0"),
    (-12.0, "-12"),
    (-24.0, "-24"),
    (-48.0, "-48"),
];

/// Piecewise-linear musical DAW taper: `(dB, norm)` control points.
const DB_KNOTS: &[(f32, f32)] = &[
    (-60.0, 0.0),
    (-48.0, 0.14),
    (-24.0, 0.38),
    (-12.0, 0.60),
    (0.0, 0.82),
    (6.0, 1.0),
];

/// Maps gain in dB (`-60..=+6`, `<= -60` treated as `-inf`) into normalized fader height `0..=1`.
pub fn db_to_fader_norm(db: f32) -> f32 {
    if !db.is_finite() || db <= DB_KNOTS[0].0 {
        return 0.0;
    }
    let last = DB_KNOTS[DB_KNOTS.len() - 1];
    if db >= last.0 {
        return 1.0;
    }
    for win in DB_KNOTS.windows(2) {
        let (d0, n0) = win[0];
        let (d1, n1) = win[1];
        if db >= d0 && db <= d1 {
            let t = (db - d0) / (d1 - d0);
            return n0 + (n1 - n0) * t;
        }
    }
    0.0
}

/// Exact inverse of [`db_to_fader_norm`]: normalized `0..=1` back to dB (`-60..=+6`).
pub fn fader_norm_to_db(norm: f32) -> f32 {
    let n = norm.clamp(0.0, 1.0);
    for win in DB_KNOTS.windows(2) {
        let (d0, n0) = win[0];
        let (d1, n1) = win[1];
        if n >= n0 && n <= n1 {
            let t = (n - n0) / (n1 - n0);
            return d0 + (d1 - d0) * t;
        }
    }
    DB_KNOTS[0].0
}

/// Computes normalized fader value during a vertical drag, preserving `grab_offset_y` on the cap
/// so dragging never snaps the cap center to the pointer (Apple §2).
pub fn fader_drag_value(slot: Rect, pointer_y: f32, grab_offset_y: f32, cap_height: f32) -> f32 {
    let usable = (slot.height - cap_height).max(1.0);
    let cap_top = pointer_y - grab_offset_y;
    let center_y = cap_top + cap_height * 0.5;
    let top_center = slot.y + cap_height * 0.5;
    let norm = 1.0 - (center_y - top_center) / usable;
    norm.clamp(0.0, 1.0)
}

/// Visual specification for [`draw_vertical_fader`].
#[derive(Clone, Copy, Debug)]
pub struct FaderSpec<'a> {
    pub db: f32,
    pub accent: Color,
    pub show_ticks: bool,
    pub readout: Option<&'a str>,
}

/// Interactive rects returned by [`draw_vertical_fader`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaderGeometry {
    pub slot: Rect,
    pub cap: Rect,
}

/// Draws a tactile vertical dB channel fader (`I1 Well` slot + scale ticks + `E1 Raised` cap).
pub fn draw_vertical_fader(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    spec: &FaderSpec<'_>,
    state: WidgetState,
) -> FaderGeometry {
    if rect.is_empty() {
        return FaderGeometry::default();
    }
    let pal = ctx.palette;
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let pressed = state.pressed && !state.disabled;
    let hovered = state.hovered && !state.disabled;
    let readout_h = if spec.readout.is_some() { 16.0 } else { 0.0 };
    let body = Rect::new(
        rect.x,
        rect.y,
        rect.width,
        (rect.height - readout_h).max(24.0),
    );
    let cap_h = 10.0;
    let cap_w = 28.0_f32.min(body.width - 4.0).max(12.0);
    let slot_w = 6.0;
    let tick_w = if spec.show_ticks { 22.0 } else { 0.0 };

    let slot_x = if spec.show_ticks && body.width > tick_w + cap_w {
        body.x + tick_w + (body.width - tick_w - slot_w) * 0.5
    } else {
        body.center().x - slot_w * 0.5
    };
    let slot = Rect::new(slot_x, body.y + 4.0, slot_w, (body.height - 8.0).max(16.0));
    let usable_h = (slot.height - cap_h).max(1.0);
    let y_for_norm = |n: f32| slot.y + cap_h * 0.5 + (1.0 - n.clamp(0.0, 1.0)) * usable_h;

    if spec.show_ticks && body.width > tick_w + cap_w {
        let unity = y_for_norm(db_to_fader_norm(0.0));
        let mut last = f32::NEG_INFINITY;
        for &(db, label) in FADER_TICKS {
            let y = y_for_norm(db_to_fader_norm(db));
            let at_unity = db == 0.0;
            let available = (y - unity).abs();
            let major = at_unity || (available >= 12.0 && y - last >= 12.0);
            if !major && (usable_h < 18.0 || available < 3.0) {
                continue;
            }
            let mark = if at_unity { pal.sub } else { pal.line_strong };
            ctx.cmds.push(Command::Line {
                from: Point::new(slot.x - if major { 10.0 } else { 7.0 }, y),
                to: Point::new(slot.x - 3.0, y),
                width: if at_unity { 1.25 } else { 0.75 },
                color: mark.with_alpha(mark.a * alpha_mul),
            });
            if major {
                let ink = if at_unity { pal.ink } else { pal.sub };
                let style = type_scale::CAPTION_10
                    .with_size(11.)
                    .with_weight(if at_unity { 600 } else { 500 });
                ctx.text.draw_label(
                    label,
                    &style,
                    Rect::new(body.x, y - 6.0, (slot.x - body.x - 12.0).max(0.0), 12.0),
                    TextAlign::End,
                    ink.with_alpha(ink.a * alpha_mul),
                    ctx.cmds,
                );
                last = y;
            }
        }
    }

    // 2. Recessed I1 Well slot + subtle track-tinted active fill below cap
    let slot_r = slot_w * 0.5;
    if state.disabled {
        ctx.cmds.push(Command::RoundedRect {
            rect: slot,
            radii: [slot_r; 4],
            fill: pal.well.with_alpha(pal.well.a * alpha_mul),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
    } else {
        draw_well_crafted(slot, slot_r, None, pal, ctx.craft, ctx.cmds);
    }
    let norm = db_to_fader_norm(spec.db);
    let cap_cy = y_for_norm(norm);
    let fill_h = (slot.bottom() - cap_cy).max(0.0);
    if fill_h > 1.0 {
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(slot.x + 0.5, cap_cy, slot.width - 1.0, fill_h),
            radius: 1.5,
            color: spec.accent.with_alpha(spec.accent.a * 0.55 * alpha_mul),
        });
    }

    // 3. Sculpted fader cap routed by ControlCraft + tactile concave center groove
    let cap = press_rect(
        Rect::new(
            slot.center().x - cap_w * 0.5,
            cap_cy - cap_h * 0.5,
            cap_w,
            cap_h,
        ),
        pressed,
    );
    let cap_fill = if pressed {
        pal.sheet_2
    } else if hovered {
        pal.raised.mix(pal.sheet_2, 0.22)
    } else {
        pal.raised.mix(pal.sheet_3, 0.28)
    };
    let focused = state.focused && !state.disabled;
    let border_w = if pressed || focused { 1.25 } else { 0.85 };
    let border_c = if pressed || focused {
        pal.select
    } else {
        pal.line_strong
    };
    match ctx.craft.control_craft {
        ControlCraft::Glaze => {
            if !pressed && !state.disabled {
                emit_e1_drop_shadows(cap, 3.5, pal, ctx.craft.craft_params, ctx.cmds);
            }
            let g = glaze_cap_colors(cap_fill, pal, ctx.craft.craft_params, pressed, alpha_mul);
            ctx.cmds.push(Command::CeramicCap {
                rect: cap,
                radii: [3.5; 4],
                base: cap_fill.with_alpha(cap_fill.a * alpha_mul),
                highlight: g.highlight,
                rim_light: g.rim_light,
                rim_shade: g.rim_shade,
                gloss: g.gloss,
                warmth: g.warmth,
            });
            if pressed {
                emit_e1_pressed_inners(cap, 3.5, pal, ctx.is_dark(), alpha_mul, ctx.cmds);
            }
            let groove_c = if pressed {
                pal.select.with_alpha(pal.select.a * alpha_mul)
            } else {
                pal.ink.with_alpha(0.45 * alpha_mul)
            };
            ctx.cmds.push(Command::Line {
                from: Point::new(cap.x + 2.5, cap.center().y - 0.5),
                to: Point::new(cap.right() - 2.5, cap.center().y - 0.5),
                width: 1.0,
                color: groove_c,
            });
            let groove_hi_a = if ctx.is_dark() { 0.24 } else { 0.72 };
            ctx.cmds.push(Command::Line {
                from: Point::new(cap.x + 2.5, cap.center().y + 0.65),
                to: Point::new(cap.right() - 2.5, cap.center().y + 0.65),
                width: 0.9,
                color: pal.light.with_alpha(groove_hi_a * alpha_mul),
            });
        }
        ControlCraft::Letterpress | ControlCraft::Frost | ControlCraft::Anodized => {
            let craft_fill = if ctx.craft.control_craft == ControlCraft::Anodized && !pressed {
                pal.raised
            } else {
                cap_fill
            };
            emit_e1_box(
                ctx,
                cap,
                3.0,
                craft_fill.with_alpha(craft_fill.a * alpha_mul),
                border_c.with_alpha(border_c.a * alpha_mul),
                border_w,
                pressed,
                !pressed && !state.disabled,
            );
            let center_c = if pressed {
                pal.select.with_alpha(pal.select.a * alpha_mul)
            } else {
                pal.ink.with_alpha(0.75 * alpha_mul)
            };
            ctx.cmds.push(Command::Line {
                from: Point::new(cap.x + 3.0, cap.center().y),
                to: Point::new(cap.right() - 3.0, cap.center().y),
                width: 1.25,
                color: center_c,
            });
        }
    }

    if let Some(readout) = spec.readout {
        let rr = Rect::new(rect.x, rect.bottom() - readout_h, rect.width, readout_h);
        let readout_c = if pressed { pal.ink } else { pal.sub };
        ctx.text.draw_label(
            readout,
            &type_scale::READOUT_11,
            rr,
            TextAlign::Center,
            readout_c.with_alpha(readout_c.a * alpha_mul),
            ctx.cmds,
        );
    }

    emit_focus_ring(cap, 3.0, state.focused && !state.disabled, pal, ctx.cmds);
    FaderGeometry { slot, cap }
}

/// Draws a compact horizontal volume/parameter slider (used inside Arranger track headers).
/// Returns the thumb hit rect.
pub fn draw_horizontal_slider(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    value: f32,
    accent: Color,
    state: WidgetState,
) -> Rect {
    if rect.is_empty() {
        return Rect::ZERO;
    }
    let pal = ctx.palette;
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let pressed = state.pressed && !state.disabled;
    let hovered = state.hovered && !state.disabled;
    let v = value.clamp(0.0, 1.0);
    let track_h = 3.5;
    let cy = rect.center().y;
    let track = Rect::new(rect.x, cy - track_h * 0.5, rect.width, track_h);
    if state.disabled {
        ctx.cmds.push(Command::Rect {
            rect: track,
            radius: track_h * 0.5,
            color: pal.control_track.with_alpha(0.65 * alpha_mul),
        });
    } else {
        draw_well_crafted(
            track,
            track_h * 0.5,
            Some(pal.control_track.with_alpha(0.65)),
            pal,
            ctx.craft,
            ctx.cmds,
        );
    }
    let fill_w = (track.width * v).max(0.0);
    if fill_w > 0.5 {
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(track.x, track.y, fill_w, track.height),
            radius: track_h * 0.5,
            color: accent.with_alpha(accent.a * 0.85 * alpha_mul),
        });
    }
    let thumb_d = if hovered || pressed { 10.0 } else { 8.0 };
    let thumb_x = track.x + v * (track.width - thumb_d).max(0.0);
    let thumb = press_rect(
        Rect::new(thumb_x, cy - thumb_d * 0.5, thumb_d, thumb_d),
        pressed,
    );
    let thumb_fill = if pressed { pal.sheet_2 } else { pal.raised };
    let thumb_r = thumb.height * 0.5;
    if ctx.craft.control_craft == ControlCraft::Glaze {
        if !pressed && !state.disabled {
            emit_e1_drop_shadows(thumb, thumb_r, pal, ctx.craft.craft_params, ctx.cmds);
        }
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
        let thumb_border = if pressed || (state.focused && !state.disabled) {
            pal.select
        } else {
            pal.line_strong
        };
        emit_e1_box(
            ctx,
            thumb,
            thumb_r,
            thumb_fill.with_alpha(thumb_fill.a * alpha_mul),
            thumb_border.with_alpha(thumb_border.a * alpha_mul),
            1.0,
            pressed,
            !pressed && !state.disabled,
        );
    }
    emit_focus_ring(
        thumb,
        thumb_r,
        state.focused && !state.disabled,
        pal,
        ctx.cmds,
    );
    thumb
}

/// Live normalized stereo meter levels (`0.0..=1.0`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StereoMeterSpec {
    pub left: f32,
    pub right: f32,
    pub peak_left: f32,
    pub peak_right: f32,
    pub clip_left: bool,
    pub clip_right: bool,
}

/// Draws a dual-bar vertical stereo peak meter with Moss / Brass / Red zones and peak hold ticks.
pub fn draw_stereo_meter(
    rect: Rect,
    spec: StereoMeterSpec,
    palette: &Palette,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() {
        return;
    }
    let gap = 1.5;
    let bar_w = ((rect.width - gap) * 0.5).max(2.0);
    let left_bar = Rect::new(rect.x, rect.y, bar_w, rect.height);
    let right_bar = Rect::new(rect.x + bar_w + gap, rect.y, bar_w, rect.height);
    draw_meter_channel(
        left_bar,
        spec.left,
        spec.peak_left,
        spec.clip_left,
        palette,
        cmds,
    );
    draw_meter_channel(
        right_bar,
        spec.right,
        spec.peak_right,
        spec.clip_right,
        palette,
        cmds,
    );
}

fn draw_meter_channel(
    bar: Rect,
    level: f32,
    peak: f32,
    clip: bool,
    pal: &Palette,
    cmds: &mut Vec<Command>,
) {
    cmds.push(Command::Rect {
        rect: bar,
        radius: 1.5,
        color: pal.well,
    });
    let lvl = level.clamp(0.0, 1.0);
    if lvl > 0.005 {
        // Low (Moss 0..0.75), Hot (Brass 0.75..0.92), Clip (Red 0.92..1.0)
        draw_meter_band(bar, 0.0, lvl.min(0.75), pal.run, cmds);
        if lvl > 0.75 {
            draw_meter_band(bar, 0.75, lvl.min(0.92), pal.playhead, cmds);
        }
        if lvl > 0.92 {
            draw_meter_band(bar, 0.92, lvl, pal.record, cmds);
        }
    }
    let pk = peak.clamp(0.0, 1.0);
    if pk > 0.02 {
        let py = bar.bottom() - pk * bar.height;
        let pk_color = if pk > 0.92 {
            pal.record
        } else if pk > 0.75 {
            pal.playhead
        } else {
            pal.run
        };
        cmds.push(Command::Rect {
            rect: Rect::new(bar.x, (py - 1.0).max(bar.y), bar.width, 1.5),
            radius: 0.5,
            color: pk_color,
        });
    }
    if clip {
        cmds.push(Command::Rect {
            rect: Rect::new(bar.x, bar.y, bar.width, 3.0),
            radius: 1.0,
            color: pal.record,
        });
    }
}

fn draw_meter_band(bar: Rect, from: f32, to: f32, color: Color, cmds: &mut Vec<Command>) {
    if to <= from {
        return;
    }
    let y1 = bar.bottom() - from * bar.height;
    let y0 = bar.bottom() - to * bar.height;
    cmds.push(Command::Rect {
        rect: Rect::new(bar.x, y0, bar.width, (y1 - y0).max(1.0)),
        radius: 1.0,
        color,
    });
}

/// Specification for the Night Mixer right-hand Loudness (`响度`) LUFS bar.
#[derive(Clone, Copy, Debug)]
pub struct LufsMeterSpec<'a> {
    /// Integrated LUFS (typically `-40.0..=0.0`, e.g. `-14.2`).
    pub integrated_lufs: f32,
    /// Target reference loudness (e.g. `-14.0`).
    pub target_lufs: f32,
    /// Optional target label drawn beside the target marker (e.g. `"目标 -14"`).
    pub target_label: &'a str,
}

/// Draws the vertical LUFS loudness meter bar with target reference tick (`04_mix_night.png`).
pub fn draw_lufs_meter(ctx: &mut PaintCtx<'_>, rect: Rect, spec: &LufsMeterSpec<'_>) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let bar_w = 5.0_f32.min(rect.width * 0.25).max(3.5);
    let bar = Rect::new(rect.x + 2.0, rect.y, bar_w, rect.height);
    draw_well(bar, radius::CHIP * 0.5, None, pal, ctx.cmds);

    let lufs_to_norm = |lufs: f32| ((lufs + 42.0) / 42.0).clamp(0.0, 1.0);
    let lvl = lufs_to_norm(spec.integrated_lufs);
    let target_n = lufs_to_norm(spec.target_lufs);

    if lvl > 0.01 {
        let fill_color = if spec.integrated_lufs > spec.target_lufs + 1.5 {
            pal.playhead
        } else {
            pal.run
        };
        let fill_h = bar.height * lvl;
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(bar.x, bar.bottom() - fill_h, bar.width, fill_h),
            radius: 1.5,
            color: fill_color,
        });
    }

    let ty = bar.bottom() - target_n * bar.height;
    ctx.cmds.push(Command::Line {
        from: Point::new(bar.x - 2.0, ty),
        to: Point::new(bar.right() + 4.0, ty),
        width: 1.5,
        color: pal.ink,
    });
    if !spec.target_label.is_empty() && rect.width > bar_w + 14.0 {
        let lr = Rect::new(
            bar.right() + 6.0,
            (ty - 7.0).clamp(rect.y, (rect.bottom() - 14.0).max(rect.y)),
            (rect.right() - (bar.right() + 6.0) - 2.0).max(0.0),
            14.0,
        );
        ctx.text.draw_label(
            spec.target_label,
            &type_scale::CAPTION_10,
            lr,
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }
}
