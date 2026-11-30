//! Recessed `I1 Well` scrub numeric fields, select chips, search inputs, clip colour swatches,
//! and the 16-colour user-owned clip colour picker popover.

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, ClipHue, Palette, TextAlign, ThemeId};

use crate::button::draw_checkbox;
use crate::icons::{draw_icon, Icon};
use crate::sheet::{draw_float_glass, draw_well, FloatGlassOptions};
use crate::{emit_focus_ring, press_rect, split_inline_pair, PaintCtx, WidgetState};

/// Converts vertical pointer scrub distance (`dy_px`, dragging up is negative -> increases)
/// into a stepped delta, with 0.1× precision when Shift is held.
pub fn scrub_delta(dy_px: f32, step: f32, fine: bool) -> f32 {
    let mul = if fine { 0.1 } else { 1.0 };
    (-dy_px / 6.0) * step * mul
}

/// Draws a recessed `I1 Well` numeric scrub field (`25.1.1`, `8.0.0`, `120.00 BPM`).
/// When `subtitle` is `Some` and the field is tall enough (e.g. Top Bar transport readout),
/// stacks the tabular primary readout above the muted caption.
pub fn draw_scrub_field(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    value: &str,
    subtitle: Option<&str>,
    align: TextAlign,
    state: WidgetState,
) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let r = radius::CONTROL;
    draw_well(rect, r, None, pal, ctx.cmds);

    if state.pressed || state.focused {
        ctx.cmds.push(Command::Outline {
            rect,
            radius: r,
            width: 1.5,
            color: pal.select,
        });
    } else if state.hovered {
        ctx.cmds.push(Command::Outline {
            rect,
            radius: r,
            width: 1.0,
            color: pal.line_strong,
        });
    }

    let inner = rect.inflate_xy(-7.0, -2.0);
    let fg = if state.disabled { pal.muted } else { pal.ink };

    if let Some(sub) = subtitle.filter(|_| rect.height >= 28.0) {
        let top_h = (inner.height * 0.58).max(12.0);
        let top = Rect::new(inner.x, inner.y, inner.width, top_h);
        let bot = Rect::new(
            inner.x,
            top.bottom(),
            inner.width,
            (inner.height - top_h).max(10.0),
        );
        ctx.text
            .draw_label(value, &type_scale::READOUT_11, top, align, fg, ctx.cmds);
        ctx.text.draw_label(
            sub,
            &type_scale::CAPTION_10,
            bot,
            align,
            pal.muted,
            ctx.cmds,
        );
    } else {
        ctx.text
            .draw_label(value, &type_scale::READOUT_11, inner, align, fg, ctx.cmds);
    }
}

/// Draws a dropdown select chip (`1/16 · 80%`, `自适应`, `全部 MIDI · 通道 1`, `Master`).
pub fn draw_select_chip(ctx: &mut PaintCtx<'_>, rect: Rect, value: &str, state: WidgetState) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let r = radius::CONTROL;
    let pressed = state.pressed && !state.disabled;
    let draw_r = press_rect(rect, pressed);
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let fill = if (state.hovered || pressed) && !state.disabled {
        pal.sheet_3
    } else {
        pal.well
    };
    if state.disabled {
        ctx.cmds.push(Command::RoundedRect {
            rect: draw_r,
            radii: [r; 4],
            fill: fill.with_alpha(fill.a * alpha_mul),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        ctx.cmds.push(Command::Outline {
            rect: draw_r,
            radius: r,
            width: 1.0,
            color: pal.line.with_alpha(0.65 * alpha_mul),
        });
    } else {
        draw_well(draw_r, r, Some(fill), pal, ctx.cmds);
    }
    if pressed {
        ctx.cmds.push(Command::InnerShadow {
            rect: draw_r,
            radius: r,
            blur: 2.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: pal.shade,
        });
    }
    if state.focused || state.active {
        ctx.cmds.push(Command::Outline {
            rect: draw_r,
            radius: r,
            width: 1.25,
            color: pal.select.with_alpha(pal.select.a * alpha_mul),
        });
    }

    let pad_x = if draw_r.width < 52.0 { 4.0 } else { 7.0 };
    let chevron_s = if draw_r.width < 52.0 { 8.0 } else { 10.0 };
    let text_w = (draw_r.width - pad_x * 2.0 - chevron_s - 3.0).max(0.0);
    if text_w >= 10.0 {
        let tr = Rect::new(draw_r.x + pad_x, draw_r.y, text_w, draw_r.height);
        let fg = if state.disabled {
            pal.muted.with_alpha(pal.muted.a * alpha_mul)
        } else {
            pal.ink
        };
        ctx.text.draw_label(
            value,
            &type_scale::SMALL_10_5,
            tr,
            TextAlign::Start,
            fg,
            ctx.cmds,
        );
    }

    let cx = if draw_r.width >= pad_x * 2.0 + chevron_s {
        draw_r.right() - pad_x - chevron_s
    } else {
        draw_r.center().x - chevron_s * 0.5
    };
    let cr = Rect::new(cx, draw_r.center().y - chevron_s * 0.5, chevron_s, chevron_s);
    draw_icon(
        Icon::Collapse,
        cr,
        pal.muted.with_alpha(pal.muted.a * alpha_mul),
        ctx.cmds,
    );
}

/// Hit rects returned by [`draw_search_field`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SearchFieldHit {
    pub field: Rect,
    pub clear: Option<Rect>,
}

/// Draws a recessed `I1 Well` search input (`搜索设备、预设、采样`).
pub fn draw_search_field(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    query: &str,
    placeholder: &str,
    state: WidgetState,
) -> SearchFieldHit {
    if rect.is_empty() {
        return SearchFieldHit::default();
    }
    let pal = ctx.palette;
    let r = radius::CONTROL;
    draw_well(rect, r, None, pal, ctx.cmds);
    if state.focused {
        ctx.cmds.push(Command::Outline {
            rect,
            radius: r,
            width: 1.5,
            color: pal.select,
        });
    } else if state.hovered {
        ctx.cmds.push(Command::Outline {
            rect,
            radius: r,
            width: 1.0,
            color: pal.line_strong,
        });
    }

    let pad = 8.0;
    let icon_s = 13.0;
    let icon_r = Rect::new(rect.x + pad, rect.center().y - icon_s * 0.5, icon_s, icon_s);
    draw_icon(Icon::Search, icon_r, pal.muted, ctx.cmds);

    let clear = if !query.is_empty() {
        let cs = 14.0;
        let cr = Rect::new(rect.right() - pad - cs, rect.center().y - cs * 0.5, cs, cs);
        draw_icon(Icon::Close, cr.inflate(-2.0), pal.muted, ctx.cmds);
        Some(cr)
    } else {
        None
    };

    let text_x = icon_r.right() + 6.0;
    let right_limit = clear.map_or(rect.right() - pad, |c| c.x - 4.0);
    let tr = Rect::new(text_x, rect.y, (right_limit - text_x).max(0.0), rect.height);
    let (display, fg) = if query.is_empty() {
        (placeholder, pal.muted)
    } else {
        (query, pal.ink)
    };
    ctx.text.draw_label(
        display,
        &type_scale::BODY_12,
        tr,
        TextAlign::Start,
        fg,
        ctx.cmds,
    );

    SearchFieldHit { field: rect, clear }
}

/// Draws a rounded clip / track colour swatch (Inspector header swatch or picker cell).
pub fn draw_color_swatch(
    rect: Rect,
    color: Color,
    selected: bool,
    hovered: bool,
    palette: &Palette,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() {
        return;
    }
    let r = radius::CHIP.min(rect.width * 0.35).min(rect.height * 0.35);
    cmds.push(Command::RoundedRect {
        rect,
        radii: [r; 4],
        fill: color,
        border_width: 1.0,
        border_color: if selected {
            palette.ink
        } else if hovered {
            palette.line_strong
        } else {
            palette.shade
        },
    });
    if selected {
        cmds.push(Command::Outline {
            rect: rect.inflate(1.75),
            radius: r + 1.5,
            width: 1.5,
            color: palette.select,
        });
    }
}

/// Returns the 16 user-owned clip picker colours (8 primary `ClipHue`s + 8 softer companion tones),
/// automatically adapted for light vs dark themes (D31, matching `00_components_motion.png`).
pub fn clip_picker_palette(theme: ThemeId) -> [Color; 16] {
    let mut out = [Color::TRANSPARENT; 16];
    let target = if theme.is_dark() {
        Color::rgb(0x18, 0x1E, 0x28)
    } else {
        Color::rgb(0xFB, 0xFA, 0xF6)
    };
    for (i, hue) in ClipHue::ALL.iter().enumerate() {
        let base = hue.color(theme);
        out[i] = base;
        out[i + 8] = base.mix(target, 0.42);
    }
    out
}

/// Interactive hit regions returned by [`draw_color_picker_popover`].
#[derive(Clone, Copy, Debug)]
pub struct ColorPickerHit {
    pub swatches: [(Rect, Color); 16],
    pub apply_to_track: Rect,
    pub default_btn: Rect,
}

/// Formats an RGB color as `#RRGGBB` for the picker readout badge.
fn format_hex(c: Color) -> String {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn color_close(a: Color, b: Color) -> bool {
    (a.r - b.r).abs() < 0.02 && (a.g - b.g).abs() < 0.02 && (a.b - b.b).abs() < 0.02
}

/// Draws the Figma 16-colour clip picker popover (`00_components_motion.png`).
pub fn draw_color_picker_popover(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    current: Color,
    apply_to_track: bool,
    hovered_swatch: Option<usize>,
    opaque_over_glass: bool,
) -> ColorPickerHit {
    let colors = clip_picker_palette(ctx.theme);
    let mut swatches = [(Rect::ZERO, Color::TRANSPARENT); 16];
    if rect.is_empty() {
        return ColorPickerHit {
            swatches,
            apply_to_track: Rect::ZERO,
            default_btn: Rect::ZERO,
        };
    }

    let opts = FloatGlassOptions {
        opaque_over_glass,
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(rect, opts, ctx.palette, ctx.craft, ctx.cmds);

    let pal = ctx.palette;
    let pad = 12.0;
    let header_r = Rect::new(
        rect.x + pad,
        rect.y + pad,
        (rect.width - pad * 2.0).max(0.0),
        18.0,
    );
    let (title_r, default_btn) = split_inline_pair(header_r, 0.0, 4.0, 52.0, 44.0);
    if title_r.width >= 10.0 {
        ctx.text.draw_label(
            "Clip colour",
            &type_scale::LABEL_12,
            title_r,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }
    if default_btn.width >= 10.0 {
        ctx.text.draw_label(
            "Default",
            &type_scale::SMALL_10_5,
            default_btn,
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }

    // 2 × 8 swatch grid
    let grid_y = header_r.bottom() + 8.0;
    let gap = 5.0;
    let max_cell = ((rect.width - pad * 2.0 - gap * 7.0) / 8.0).max(0.0);
    let cell = max_cell.min(26.0);
    if cell >= 4.0 {
        for (idx, &col) in colors.iter().enumerate() {
            let row = idx / 8;
            let c = idx % 8;
            let sr = Rect::new(
                rect.x + pad + c as f32 * (cell + gap),
                grid_y + row as f32 * (cell + gap),
                cell,
                cell,
            );
            swatches[idx] = (sr, col);
            draw_color_swatch(
                sr,
                col,
                color_close(col, current),
                hovered_swatch == Some(idx),
                pal,
                ctx.cmds,
            );
        }
    }

    // Custom hex readout row
    let custom_y = grid_y + cell * 2.0 + gap + 10.0;
    let chip_w = (rect.width - pad * 2.0).max(0.0);
    let chip_r = Rect::new(rect.x + pad, custom_y, chip_w, 24.0);
    draw_well(chip_r, radius::CONTROL, None, pal, ctx.cmds);
    if chip_w >= 20.0 {
        let dot_r = Rect::new(chip_r.x + 6.0, chip_r.center().y - 6.0, 12.0, 12.0);
        draw_color_swatch(dot_r, current, false, false, pal, ctx.cmds);
        let hex_label = format!("Custom  {}", format_hex(current));
        let hex_r = Rect::new(
            dot_r.right() + 7.0,
            chip_r.y,
            (chip_r.right() - dot_r.right() - 12.0).max(0.0),
            chip_r.height,
        );
        if hex_r.width >= 10.0 {
            ctx.text.draw_label(
                &hex_label,
                &type_scale::MONO_10_5,
                hex_r,
                TextAlign::Start,
                pal.sub,
                ctx.cmds,
            );
        }
    }

    // Apply-to-track checkbox
    let check_r = Rect::new(
        rect.x + pad,
        chip_r.bottom() + 8.0,
        chip_w,
        18.0,
    );
    draw_checkbox(
        ctx,
        check_r,
        apply_to_track,
        Some("Apply to track & new clips"),
        WidgetState::NORMAL,
    );

    // Subtle D31 caption
    let note_y = check_r.bottom() + 6.0;
    if note_y + 12.0 <= rect.bottom() - 6.0 {
        let note_r = Rect::new(
            rect.x + pad,
            note_y,
            (rect.width - pad * 2.0).max(0.0),
            14.0,
        );
        if note_r.width >= 10.0 {
            ctx.text.draw_label(
                "Same hue in every theme; tone adapts.",
                &type_scale::CAPTION_10,
                note_r,
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
    }

    emit_focus_ring(rect, radius::FLOAT, false, pal, ctx.cmds);
    ColorPickerHit {
        swatches,
        apply_to_track: check_r,
        default_btn,
    }
}
