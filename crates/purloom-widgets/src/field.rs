//! Recessed `I1 Well` scrub numeric fields, select chips, search inputs, clip colour swatches,
//! and the 16-colour user-owned clip colour picker popover.

use purloom_gfx::{Color, Command, Rect};
use purloom_ui_core::{radius, type_scale, ClipHue, Palette, TextAlign, ThemeId};

use crate::button::draw_checkbox;
use crate::icons::{draw_icon, Icon};
use crate::sheet::{draw_float_glass, draw_well, draw_well_crafted, FloatGlassOptions};
use crate::{emit_e1_box, emit_focus_ring, press_rect, split_inline_pair, PaintCtx, WidgetState};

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
    let active_focus = (state.pressed || state.focused) && !state.disabled;
    let active_hover = state.hovered && !state.disabled;
    if subtitle.is_some() || active_focus {
        draw_well_crafted(rect, r, None, pal, ctx.craft, ctx.cmds);
    } else {
        let fill = if active_hover {
            pal.well.with_alpha(0.62)
        } else {
            pal.sheet_2.with_alpha(0.55)
        };
        ctx.cmds.push(Command::RoundedRect {
            rect,
            radii: [r; 4],
            fill,
            border_width: if active_hover { 0.75 } else { 0.0 },
            border_color: if active_hover {
                pal.line.with_alpha(0.65)
            } else {
                Color::TRANSPARENT
            },
        });
    }

    if active_focus {
        ctx.cmds.push(Command::Outline {
            rect,
            radius: r,
            width: 1.5,
            color: pal.select,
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

pub fn draw_select_chip(ctx: &mut PaintCtx<'_>, rect: Rect, value: &str, state: WidgetState) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let r = (radius::CONTROL + 1.0).min(rect.height * 0.5);
    let pressed = state.pressed && !state.disabled;
    let hovered = state.hovered && !state.disabled;
    let draw_r = press_rect(rect, pressed);
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let fill = if state.disabled {
        pal.sheet_2.with_alpha(0.45)
    } else if pressed {
        pal.sheet_3
    } else if hovered || state.active {
        pal.raised
    } else {
        pal.sheet_2.with_alpha(0.66)
    };
    if state.disabled {
        ctx.cmds.push(Command::RoundedRect {
            rect: draw_r,
            radii: [r; 4],
            fill: fill.with_alpha(fill.a * alpha_mul),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
    } else {
        let bd = if state.active || hovered {
            pal.line_strong.with_alpha(0.80)
        } else {
            pal.line.with_alpha(0.36)
        };
        emit_e1_box(
            ctx,
            draw_r,
            r,
            fill,
            bd,
            0.65,
            pressed,
            (state.active || hovered) && !pressed,
        );
    }
    if state.focused && !state.disabled {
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
    let cr = Rect::new(
        cx,
        draw_r.center().y - chevron_s * 0.5,
        chevron_s,
        chevron_s,
    );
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
    draw_well_crafted(rect, r, None, pal, ctx.craft, ctx.cmds);
    if state.focused && !state.disabled {
        ctx.cmds.push(Command::Outline {
            rect,
            radius: r,
            width: 1.5,
            color: pal.select,
        });
    } else if state.hovered && !state.disabled {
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
/// automatically adapted for light vs dark themes (D31).
pub fn clip_picker_palette(theme: ThemeId) -> [Color; 16] {
    let mut out = [Color::TRANSPARENT; 16];
    for (i, hue) in ClipHue::ALL.iter().enumerate() {
        out[i] = hue.color(theme);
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
    let active_hue = hovered_swatch
        .and_then(|idx| ClipHue::ALL.get(idx).copied())
        .or_else(|| {
            colors
                .iter()
                .position(|&c| color_close(c, current))
                .and_then(|idx| ClipHue::ALL.get(idx).copied())
        });
    let title_text = match active_hue {
        Some(h) => format!("片段颜色 · {}", h.label_zh()),
        None => "片段颜色".to_string(),
    };
    if title_r.width >= 10.0 {
        ctx.text.draw_label(
            &title_text,
            &type_scale::LABEL_12,
            title_r,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }
    if default_btn.width >= 10.0 {
        ctx.text.draw_label(
            "默认",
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
    draw_well_crafted(chip_r, radius::CONTROL, None, pal, ctx.craft, ctx.cmds);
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
    let check_r = Rect::new(rect.x + pad, chip_r.bottom() + 8.0, chip_w, 18.0);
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

/// Target semantic domain for direct keyboard numeric entry (`[B4]`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumericDomain {
    /// Generic scalar supporting unit and metric suffixes.
    Scalar { min: f32, max: f32 },
    /// Plain number without a unit or metric suffix (e.g. filter Q).
    Unitless { min: f32, max: f32 },
    /// Normalized `[0.0, 1.0]` parameter (`"75%"` -> `0.75`).
    Normalized,
    /// Percentage value (`"75%"` -> `75.0`, `"75"` -> `75.0`) clamped to `[min, max]`.
    Percent { min: f32, max: f32 },
    /// Frequency in Hertz (`"1.2k"` / `"1.2 kHz"` -> `1200.0`, `"A4"` -> `440.0`).
    FrequencyHz { min: f32, max: f32 },
    /// Level in decibels (`"-6"` / `"-6 dB"` -> `-6.0`, `"-inf"` -> `min`).
    Decibels { min: f32, max: f32 },
    /// Duration in milliseconds (`"120 ms"` -> `120.0`, `"1.5 s"` -> `1500.0`, `"450m"` -> `0.45`).
    Milliseconds { min: f32, max: f32 },
    /// Duration in seconds (`"1.5 s"` -> `1.5`, `"450 ms"` -> `0.45`, `"450m"` -> `0.45`).
    Seconds { min: f32, max: f32 },
    /// MIDI note number `0.0..=127.0` (`"A4"` -> `69.0`, `"C#3"` -> `49.0`, `"Bb2"` -> `46.0`).
    MidiNote,
    /// Project tempo in BPM (`"120"`, `"128.5 bpm"`).
    Bpm { min: f32, max: f32 },
    /// Pitch offset in semitones (`"+12 st"`, `"-7"`).
    Semitones { min: f32, max: f32 },
    /// Pitch detune in cents (`"-25 ct"`, `"+10"`).
    Cents { min: f32, max: f32 },
    /// Compressor ratio (`"4:1"` -> `4.0`, `"4.0"` -> `4.0`).
    Ratio { min: f32, max: f32 },
}

impl NumericDomain {
    pub const DEFAULT_PERCENT: Self = Self::Percent {
        min: 0.0,
        max: 100.0,
    };
    pub const DEFAULT_FREQ: Self = Self::FrequencyHz {
        min: 20.0,
        max: 20_000.0,
    };
    pub const DEFAULT_DB: Self = Self::Decibels {
        min: -60.0,
        max: 12.0,
    };
    pub const DEFAULT_BPM: Self = Self::Bpm {
        min: 20.0,
        max: 300.0,
    };

    pub fn clamp(self, value: f32) -> f32 {
        match self {
            Self::Normalized => value.clamp(0.0, 1.0),
            Self::MidiNote => value.clamp(0.0, 127.0),
            Self::Scalar { min, max }
            | Self::Unitless { min, max }
            | Self::Percent { min, max }
            | Self::FrequencyHz { min, max }
            | Self::Decibels { min, max }
            | Self::Milliseconds { min, max }
            | Self::Seconds { min, max }
            | Self::Bpm { min, max }
            | Self::Semitones { min, max }
            | Self::Cents { min, max }
            | Self::Ratio { min, max } => {
                if min.is_finite() && max.is_finite() && min <= max {
                    value.clamp(min, max)
                } else if min.is_finite() && value < min {
                    min
                } else if max.is_finite() && value > max {
                    max
                } else {
                    value
                }
            }
        }
    }
}

/// Parses a musical MIDI note name (`"A4"` -> `69`, `"C#3"` -> `49`, `"Bb2"` -> `46`, `"C-1"` -> `0`).
fn parse_midi_note_name(raw: &str) -> Option<u8> {
    let s = raw.trim();
    let mut chars = s.chars();
    let letter = chars.next()?;
    let base_semi: i32 = match letter.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let mut rest = chars.as_str();
    let accidental: i32 =
        if let Some(after) = rest.strip_prefix('#').or_else(|| rest.strip_prefix('♯')) {
            rest = after;
            1
        } else if let Some(after) = rest
            .strip_prefix('b')
            .or_else(|| rest.strip_prefix('B'))
            .or_else(|| rest.strip_prefix('♭'))
        {
            rest = after;
            -1
        } else {
            0
        };
    if rest.is_empty() {
        return None;
    }
    let octave: i32 = rest.parse().ok()?;
    if !(-1..=9).contains(&octave) {
        return None;
    }
    let midi = (octave + 1) * 12 + base_semi + accidental;
    Some(midi.clamp(0, 127) as u8)
}

/// Splits a trimmed string into a leading numeric token and a trimmed trailing suffix.
fn split_number_and_suffix(s: &str) -> Option<(f32, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut digits = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        digits += 1;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            digits += 1;
            i += 1;
        }
        if i == frac_start {
            return None;
        }
    }
    if digits == 0 {
        return None;
    }
    // Only consume scientific exponent if followed by optional sign + digit (so "1.2e" or "1.2E"
    // doesn't swallow unit prefixes).
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut exp_i = i + 1;
        if exp_i < bytes.len() && (bytes[exp_i] == b'+' || bytes[exp_i] == b'-') {
            exp_i += 1;
        }
        let exp_start = exp_i;
        while exp_i < bytes.len() && bytes[exp_i].is_ascii_digit() {
            exp_i += 1;
        }
        if exp_i > exp_start {
            i = exp_i;
        }
    }
    let num: f32 = s[..i].parse().ok()?;
    if !num.is_finite() {
        return None;
    }
    Some((num, s[i..].trim()))
}

/// Parses direct keyboard numeric entry in musical/audio units:
/// - SI suffixes (`"1.2k"` -> `1200.0`, `"450m"` -> `0.45`, `"2.5M"` -> `2_500_000.0`, `"500u"` -> `0.0005`)
/// - Decibels (`"-6"`, `"-6 dB"`, `"-inf"`, `"-inf dB"`)
/// - MIDI note names (`"A4"` -> `69.0`, `"C#3"` -> `49.0`, `"Bb2"` -> `46.0`; in `FrequencyHz` -> concert pitch Hz)
/// - Percentages (`"75%"` -> `75.0` in `Percent`, `0.75` in `Normalized`)
/// - Time/freq/BPM/pitch/ratio units (`ms`, `s`, `Hz`, `kHz`, `BPM`, `st`, `ct`, `:1`)
pub fn parse_numeric_entry(input: &str, domain: NumericDomain) -> Option<f32> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if matches!(domain, NumericDomain::Unitless { .. }) {
        let value = trimmed.parse::<f32>().ok()?;
        return value.is_finite().then(|| domain.clamp(value));
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(domain, NumericDomain::Decibels { .. })
        && matches!(lower.as_str(), "-inf" | "-inf db" | "-∞" | "-∞ db" | "-oo")
    {
        let NumericDomain::Decibels { min, .. } = domain else {
            unreachable!();
        };
        return Some(if min.is_finite() {
            min
        } else {
            f32::NEG_INFINITY
        });
    }

    if let Some(midi) = parse_midi_note_name(trimmed) {
        match domain {
            NumericDomain::MidiNote => return Some(f32::from(midi)),
            NumericDomain::FrequencyHz { .. } => {
                let hz = 440.0 * 2.0_f32.powf((f32::from(midi) - 69.0) / 12.0);
                return Some(domain.clamp(hz));
            }
            _ => return None,
        }
    }

    let (base, suffix) = split_number_and_suffix(trimmed)?;
    let suffix_lower = suffix.to_ascii_lowercase();

    let scaled = if suffix.is_empty() {
        base
    } else if suffix == "%" {
        match domain {
            NumericDomain::Percent { .. } => base,
            NumericDomain::Normalized | NumericDomain::Scalar { .. } => {
                (f64::from(base) * 0.01) as f32
            }
            _ => return None,
        }
    } else if suffix == "k" || suffix == "K" {
        match domain {
            NumericDomain::Decibels { .. }
            | NumericDomain::MidiNote
            | NumericDomain::Ratio { .. } => return None,
            _ => base * 1_000.0,
        }
    } else if suffix == "m" {
        match domain {
            NumericDomain::Decibels { .. }
            | NumericDomain::MidiNote
            | NumericDomain::Bpm { .. }
            | NumericDomain::Ratio { .. } => return None,
            _ => (f64::from(base) * 0.001) as f32,
        }
    } else if suffix == "M" {
        match domain {
            NumericDomain::Scalar { .. } | NumericDomain::FrequencyHz { .. } => base * 1_000_000.0,
            _ => return None,
        }
    } else if matches!(suffix, "u" | "µ" | "μ") {
        match domain {
            NumericDomain::Scalar { .. }
            | NumericDomain::Seconds { .. }
            | NumericDomain::Milliseconds { .. } => (f64::from(base) * 1e-6) as f32,
            _ => return None,
        }
    } else if suffix_lower == "hz" {
        match domain {
            NumericDomain::FrequencyHz { .. } | NumericDomain::Scalar { .. } => base,
            _ => return None,
        }
    } else if suffix_lower == "khz" {
        match domain {
            NumericDomain::FrequencyHz { .. } | NumericDomain::Scalar { .. } => base * 1_000.0,
            _ => return None,
        }
    } else if suffix == "MHz" {
        match domain {
            NumericDomain::FrequencyHz { .. } | NumericDomain::Scalar { .. } => base * 1_000_000.0,
            _ => return None,
        }
    } else if suffix_lower == "db" {
        match domain {
            NumericDomain::Decibels { .. } | NumericDomain::Scalar { .. } => base,
            _ => return None,
        }
    } else if suffix_lower == "ms" {
        match domain {
            NumericDomain::Milliseconds { .. } | NumericDomain::Scalar { .. } => base,
            NumericDomain::Seconds { .. } => (f64::from(base) * 0.001) as f32,
            _ => return None,
        }
    } else if suffix_lower == "s" || suffix_lower == "sec" {
        match domain {
            NumericDomain::Milliseconds { .. } => base * 1_000.0,
            NumericDomain::Seconds { .. } | NumericDomain::Scalar { .. } => base,
            _ => return None,
        }
    } else if suffix_lower == "bpm" {
        match domain {
            NumericDomain::Bpm { .. } | NumericDomain::Scalar { .. } => base,
            _ => return None,
        }
    } else if matches!(suffix_lower.as_str(), "st" | "semi" | "semitones") || suffix == "半音" {
        match domain {
            NumericDomain::Semitones { .. } | NumericDomain::Scalar { .. } => base,
            _ => return None,
        }
    } else if matches!(suffix_lower.as_str(), "ct" | "cents") {
        match domain {
            NumericDomain::Cents { .. } | NumericDomain::Scalar { .. } => base,
            _ => return None,
        }
    } else if suffix.replace(' ', "") == ":1" {
        match domain {
            NumericDomain::Ratio { .. } | NumericDomain::Scalar { .. } => base,
            _ => return None,
        }
    } else {
        return None;
    };

    if !scaled.is_finite() {
        return None;
    }
    Some(domain.clamp(scaled))
}

/// Pure inline keyboard edit buffer for numeric parameter fields (`[B4]`).
///
/// Opens with `select_all = true` so immediate typing replaces the pre-populated readout,
/// while cursor keys or backspace allow fine editing.
#[derive(Clone, Debug, PartialEq)]
pub struct InlineNumericEdit {
    pub buffer: String,
    pub cursor: usize,
    pub select_all: bool,
    pub domain: NumericDomain,
    pub original_value: f32,
}

impl InlineNumericEdit {
    pub fn new(
        initial_text: impl Into<String>,
        original_value: f32,
        domain: NumericDomain,
    ) -> Self {
        let buffer = initial_text.into();
        let cursor = buffer.len();
        Self {
            buffer,
            cursor,
            select_all: true,
            domain,
            original_value,
        }
    }

    pub fn push_char(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        if self.select_all {
            self.buffer.clear();
            self.cursor = 0;
            self.select_all = false;
        }
        let idx = self.cursor.min(self.buffer.len());
        self.buffer.insert(idx, ch);
        self.cursor = idx + ch.len_utf8();
    }

    pub fn backspace(&mut self) {
        if self.select_all {
            self.buffer.clear();
            self.cursor = 0;
            self.select_all = false;
            return;
        }
        if self.cursor == 0 || self.buffer.is_empty() {
            return;
        }
        let mut prev = self.cursor.min(self.buffer.len()) - 1;
        while prev > 0 && !self.buffer.is_char_boundary(prev) {
            prev -= 1;
        }
        self.buffer.drain(prev..self.cursor.min(self.buffer.len()));
        self.cursor = prev;
    }

    pub fn delete_forward(&mut self) {
        if self.select_all {
            self.buffer.clear();
            self.cursor = 0;
            self.select_all = false;
            return;
        }
        let idx = self.cursor.min(self.buffer.len());
        if idx >= self.buffer.len() {
            return;
        }
        let mut next = idx + 1;
        while next < self.buffer.len() && !self.buffer.is_char_boundary(next) {
            next += 1;
        }
        self.buffer.drain(idx..next);
    }

    pub fn move_left(&mut self) {
        if self.select_all {
            self.select_all = false;
            self.cursor = 0;
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let mut prev = self.cursor.min(self.buffer.len()) - 1;
        while prev > 0 && !self.buffer.is_char_boundary(prev) {
            prev -= 1;
        }
        self.cursor = prev;
    }

    pub fn move_right(&mut self) {
        if self.select_all {
            self.select_all = false;
            self.cursor = self.buffer.len();
            return;
        }
        let len = self.buffer.len();
        if self.cursor >= len {
            self.cursor = len;
            return;
        }
        let mut next = self.cursor + 1;
        while next < len && !self.buffer.is_char_boundary(next) {
            next += 1;
        }
        self.cursor = next;
    }

    pub fn move_home(&mut self) {
        self.select_all = false;
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.select_all = false;
        self.cursor = self.buffer.len();
    }

    pub fn select_all_text(&mut self) {
        self.select_all = true;
        self.cursor = self.buffer.len();
    }

    pub fn parsed(&self) -> Option<f32> {
        parse_numeric_entry(&self.buffer, self.domain)
    }

    pub fn is_valid(&self) -> bool {
        self.parsed().is_some()
    }

    /// Commits the current buffer if valid, returning the parsed domain value.
    pub fn commit(&self) -> Option<f32> {
        self.parsed()
    }

    /// Cancels editing and returns the original value untouched.
    pub fn cancel(&self) -> f32 {
        self.original_value
    }
}

/// Paints an inline keyboard numeric entry box in a recessed `I1 Well` with Lake focus ring
/// (or red `record` outline if non-empty input is currently invalid), selection highlight, and caret.
pub fn draw_inline_numeric_edit(ctx: &mut PaintCtx<'_>, rect: Rect, edit: &InlineNumericEdit) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let r = radius::CONTROL;
    draw_well(rect, r, Some(pal.well), pal, ctx.cmds);

    let outline_col = if !edit.buffer.trim().is_empty() && !edit.is_valid() {
        pal.record
    } else {
        pal.select
    };
    ctx.cmds.push(Command::Outline {
        rect,
        radius: r,
        width: 1.5,
        color: outline_col,
    });

    let inner = rect.inflate_xy(-6.0, -2.0);
    if inner.width < 4.0 || inner.height < 4.0 {
        return;
    }
    let style = &type_scale::READOUT_11;
    let text_w = ctx.text.measure(&edit.buffer, style).0;
    if edit.select_all && !edit.buffer.is_empty() {
        let sel_w = text_w.min(inner.width);
        let sel_r = Rect::new(inner.x, inner.y + 1.0, sel_w, (inner.height - 2.0).max(2.0));
        ctx.cmds.push(Command::Rect {
            rect: sel_r,
            radius: 2.0,
            color: pal.select.with_alpha(0.24),
        });
    }

    if !edit.buffer.is_empty() {
        ctx.text.draw_label(
            &edit.buffer,
            style,
            inner,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }

    if !edit.select_all {
        let cidx = edit.cursor.min(edit.buffer.len());
        let caret_offset = if cidx == 0 {
            0.0
        } else {
            ctx.text.measure(&edit.buffer[..cidx], style).0
        };
        let cx = (inner.x + caret_offset).min(inner.right() - 1.0);
        let ch = (inner.height - 4.0).max(8.0);
        let cy = inner.center().y - ch * 0.5;
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(cx, cy, 1.5, ch),
            radius: 0.75,
            color: pal.select,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_ui_core::{TextEngine, ThemeCraft};

    #[test]
    fn unitless_fields_only_accept_finite_plain_numbers() {
        let q = NumericDomain::Unitless {
            min: 0.1,
            max: 40.0,
        };
        assert_eq!(parse_numeric_entry(" 0.707 ", q), Some(0.707));
        assert_eq!(parse_numeric_entry("41", q), Some(40.0));
        for input in ["2 kHz", "2k", "2 dB", "NaN", "1e999", "2%"] {
            assert_eq!(parse_numeric_entry(input, q), None, "{input}");
        }
    }

    #[test]
    fn parse_si_suffixes_and_frequencies() {
        let hz = NumericDomain::DEFAULT_FREQ;
        assert_eq!(parse_numeric_entry("1.2k", hz), Some(1200.0));
        assert_eq!(parse_numeric_entry("1.2 kHz", hz), Some(1200.0));
        assert_eq!(parse_numeric_entry("440 Hz", hz), Some(440.0));
        assert_eq!(
            parse_numeric_entry(
                "450m",
                NumericDomain::Scalar {
                    min: 0.0,
                    max: 10.0
                }
            ),
            Some(0.45)
        );
        assert_eq!(
            parse_numeric_entry(
                "2.4K",
                NumericDomain::Scalar {
                    min: 0.0,
                    max: 10_000.0
                }
            ),
            Some(2400.0)
        );
        // Clamped to audio band in DEFAULT_FREQ
        assert_eq!(parse_numeric_entry("450m", hz), Some(20.0));
        assert_eq!(parse_numeric_entry("40k", hz), Some(20_000.0));
    }

    #[test]
    fn parse_decibels_and_neg_inf() {
        let db = NumericDomain::DEFAULT_DB;
        assert_eq!(parse_numeric_entry("-6", db), Some(-6.0));
        assert_eq!(parse_numeric_entry("-6 dB", db), Some(-6.0));
        assert_eq!(parse_numeric_entry("+3.5dB", db), Some(3.5));
        assert_eq!(parse_numeric_entry("-inf", db), Some(-60.0));
        assert_eq!(parse_numeric_entry("-INF dB", db), Some(-60.0));
        assert_eq!(parse_numeric_entry("-∞", db), Some(-60.0));
        assert_eq!(parse_numeric_entry("0", db), Some(0.0));
    }

    #[test]
    fn parse_midi_note_names_and_pitch_to_hz() {
        assert_eq!(
            parse_numeric_entry("A4", NumericDomain::MidiNote),
            Some(69.0)
        );
        assert_eq!(
            parse_numeric_entry("C#3", NumericDomain::MidiNote),
            Some(49.0)
        );
        assert_eq!(
            parse_numeric_entry("Bb2", NumericDomain::MidiNote),
            Some(46.0)
        );
        assert_eq!(
            parse_numeric_entry("C4", NumericDomain::MidiNote),
            Some(60.0)
        );
        assert_eq!(
            parse_numeric_entry("C-1", NumericDomain::MidiNote),
            Some(0.0)
        );
        assert_eq!(
            parse_numeric_entry("G9", NumericDomain::MidiNote),
            Some(127.0)
        );
        assert_eq!(
            parse_numeric_entry("69", NumericDomain::MidiNote),
            Some(69.0)
        );

        let a4_hz = parse_numeric_entry("A4", NumericDomain::DEFAULT_FREQ).unwrap();
        assert!((a4_hz - 440.0).abs() < 1e-3);
    }

    #[test]
    fn parse_percentages_ms_bpm_ratio_and_reject_invalid() {
        assert_eq!(
            parse_numeric_entry("75%", NumericDomain::DEFAULT_PERCENT),
            Some(75.0)
        );
        assert_eq!(
            parse_numeric_entry("75%", NumericDomain::Normalized),
            Some(0.75)
        );
        assert_eq!(
            parse_numeric_entry(
                "120 ms",
                NumericDomain::Milliseconds {
                    min: 0.0,
                    max: 2000.0
                }
            ),
            Some(120.0)
        );
        assert_eq!(
            parse_numeric_entry(
                "1.5 s",
                NumericDomain::Milliseconds {
                    min: 0.0,
                    max: 2000.0
                }
            ),
            Some(1500.0)
        );
        assert_eq!(
            parse_numeric_entry(
                "450 ms",
                NumericDomain::Seconds {
                    min: 0.0,
                    max: 10.0
                }
            ),
            Some(0.45)
        );
        assert_eq!(
            parse_numeric_entry("128.5 bpm", NumericDomain::DEFAULT_BPM),
            Some(128.5)
        );
        assert_eq!(
            parse_numeric_entry(
                "4:1",
                NumericDomain::Ratio {
                    min: 1.0,
                    max: 20.0
                }
            ),
            Some(4.0)
        );
        assert_eq!(
            parse_numeric_entry(
                "+12 st",
                NumericDomain::Semitones {
                    min: -24.0,
                    max: 24.0
                }
            ),
            Some(12.0)
        );
        assert_eq!(
            parse_numeric_entry(
                "-25 ct",
                NumericDomain::Cents {
                    min: -50.0,
                    max: 50.0
                }
            ),
            Some(-25.0)
        );

        assert_eq!(parse_numeric_entry("", NumericDomain::DEFAULT_FREQ), None);
        assert_eq!(parse_numeric_entry("   ", NumericDomain::DEFAULT_DB), None);
        assert_eq!(parse_numeric_entry("abc", NumericDomain::DEFAULT_BPM), None);
        assert_eq!(
            parse_numeric_entry("120 bpm", NumericDomain::DEFAULT_FREQ),
            None
        );
        assert_eq!(
            parse_numeric_entry("1.2.3", NumericDomain::Normalized),
            None
        );
        assert_eq!(parse_numeric_entry("Z4", NumericDomain::MidiNote), None);
    }

    #[test]
    fn inline_numeric_edit_buffer_and_paint() {
        let mut edit = InlineNumericEdit::new("2.40 kHz", 2400.0, NumericDomain::DEFAULT_FREQ);
        assert!(edit.select_all);
        assert_eq!(edit.commit(), Some(2400.0));

        // First typed char replaces selected initial readout
        edit.push_char('1');
        assert!(!edit.select_all);
        assert_eq!(edit.buffer, "1");
        edit.push_char('.');
        edit.push_char('2');
        edit.push_char('k');
        assert_eq!(edit.commit(), Some(1200.0));

        edit.move_left();
        edit.backspace();
        assert_eq!(edit.buffer, "1.k");
        assert!(!edit.is_valid());
        edit.push_char('5');
        assert_eq!(edit.buffer, "1.5k");
        assert_eq!(edit.commit(), Some(1500.0));
        assert_eq!(edit.cancel(), 2400.0);

        let theme = ThemeId::Tide;
        let craft = ThemeCraft::for_theme(theme);
        let mut text = TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        draw_inline_numeric_edit(&mut ctx, Rect::new(10.0, 10.0, 96.0, 22.0), &edit);
        assert!(cmds.iter().any(|c| matches!(c, Command::Outline { .. })));
        assert!(cmds.iter().any(|c| matches!(c, Command::Mask { .. })));
    }
}
