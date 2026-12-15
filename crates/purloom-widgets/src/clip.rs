//! D31 tinted clip renderer: 18% body fill, 55% stroke, 85% top-rounded header `[r, r, 0, 0]`,
//! 70% waveform ribbon OR 85% mini MIDI note bars, Lake selection outline, and fade handles.

use std::sync::Arc;

use purloom_gfx::{Color, Command, LineCapStyle, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{
    clip_tint, radius, type_scale, ClipBodyMaterial, ClipHeaderMaterial, TextAlign,
};

use crate::PaintCtx;

/// One normalized mini MIDI note inside an Arranger clip preview.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MiniMidiNote {
    /// Horizontal start inside the clip (`0.0..=1.0`).
    pub start_norm: f32,
    /// Horizontal duration inside the clip (`0.0..=1.0`).
    pub len_norm: f32,
    /// Vertical pitch position (`0.0` = lowest note in clip, `1.0` = highest note in clip).
    pub pitch_norm: f32,
}

/// Content rendered inside a clip body beneath its header bar.
#[derive(Clone, Copy, Debug)]
pub enum ClipContent<'a> {
    /// `(min, max)` normalized amplitude peaks in `-1.0..=1.0`.
    AudioWaveform(&'a [(f32, f32)]),
    /// Normalized mini MIDI note bars.
    MidiNotes(&'a [MiniMidiNote]),
    Empty,
}

/// Pure visual specification for [`draw_clip`].
#[derive(Clone, Copy, Debug)]
pub struct ClipSpec<'a> {
    pub title: &'a str,
    /// User-owned clip / track base colour (D31: never replaced by theme accent).
    pub color: Color,
    pub selected: bool,
    pub muted: bool,
    pub hovered: bool,
    pub fade_in_px: f32,
    pub fade_out_px: f32,
    /// Optional x-offsets (relative to `rect.x`) where loop iterations repeat.
    pub loop_dividers_x: &'a [f32],
    pub content: ClipContent<'a>,
}

impl<'a> ClipSpec<'a> {
    pub fn new(title: &'a str, color: Color, content: ClipContent<'a>) -> Self {
        Self {
            title,
            color,
            selected: false,
            muted: false,
            hovered: false,
            fade_in_px: 0.0,
            fade_out_px: 0.0,
            loop_dividers_x: &[],
            content,
        }
    }
}

fn wcag_contrast(a: Color, b: Color) -> f32 {
    let la = crate::relative_luminance(a);
    let lb = crate::relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Guarantees WCAG-legible dark or ivory ink (>= 4.5:1 AA) against the actual rendered clip header surface.
pub fn best_header_text_color(effective_bg: Color, backdrop_surface: Color, alpha: f32) -> Color {
    let a = alpha.clamp(0.0, 1.0);
    let composited = backdrop_surface.mix(effective_bg, a);
    let dark_ink = Color::rgb(0x14, 0x18, 0x1E);
    let light_ink = Color::rgb(0xFB, 0xFA, 0xF7);
    let dark_cr = wcag_contrast(dark_ink, composited);
    let light_cr = wcag_contrast(light_ink, composited);
    if dark_cr >= light_cr {
        if dark_cr >= 4.5 {
            dark_ink
        } else {
            let black = Color::rgb(0x00, 0x00, 0x00);
            let white = Color::rgb(0xFF, 0xFF, 0xFF);
            if wcag_contrast(black, composited) >= wcag_contrast(white, composited) {
                black
            } else {
                white
            }
        }
    } else if light_cr >= 4.5 {
        light_ink
    } else {
        let black = Color::rgb(0x00, 0x00, 0x00);
        let white = Color::rgb(0xFF, 0xFF, 0xFF);
        if wcag_contrast(white, composited) >= wcag_contrast(black, composited) {
            white
        } else {
            black
        }
    }
}

/// Computes SeaGlass waveform and mini-MIDI foreground colours that preserve the track hue
/// and ocean-glass aesthetic while guaranteeing >= 3.0:1 contrast against the rendered body.
pub fn sea_glass_content_colors(
    track_color: Color,
    canvas: Color,
    body_opacity: f32,
) -> (Color, Color) {
    let op = body_opacity.clamp(0.04, 0.75);
    let glass_tint = Color::rgb(0x7A, 0xD2, 0xD6);
    let glass_rgb = track_color.mix(glass_tint, 0.42);
    let body_top = canvas.mix(glass_rgb.mix(Color::rgb(0xE8, 0xFA, 0xFC), 0.24), op);
    let body_bot = canvas.mix(glass_rgb, (op * 0.88).clamp(0.04, 0.75));

    let deep_ocean = Color::rgb(0x09, 0x22, 0x2E);
    let sea_foam = Color::rgb(0xF6, 0xFE, 0xFF);
    let deep_min = wcag_contrast(deep_ocean, body_top).min(wcag_contrast(deep_ocean, body_bot));
    let foam_min = wcag_contrast(sea_foam, body_top).min(wcag_contrast(sea_foam, body_bot));
    let anchor = if deep_min >= foam_min {
        deep_ocean
    } else {
        sea_foam
    };

    let tune = |target_cr: f32| -> Color {
        for step in 2..=20 {
            let t = step as f32 * 0.05;
            let cand = track_color.mix(anchor, t);
            let cr = wcag_contrast(cand, body_top).min(wcag_contrast(cand, body_bot));
            if cr >= target_cr {
                return cand;
            }
        }
        anchor
    };
    (tune(3.2), tune(3.6))
}

pub const MIN_CLIP_TITLE_WIDTH: f32 = 36.;

pub fn clip_header_height(rect: Rect) -> f32 {
    if rect.width < MIN_CLIP_TITLE_WIDTH || rect.height < 18.0 {
        (rect.height * 0.14).clamp(2.0, 7.0)
    } else if rect.height >= 34.0 {
        17.0
    } else {
        (rect.height * 0.42).clamp(11.0, 16.0)
    }
}

fn content_ink(track: Color, body: Color, ink: Color) -> Color {
    for mix in [0.16, 0.32, 0.5, 0.7] {
        let candidate = track.mix(ink, mix);
        if wcag_contrast(candidate, body) >= 3.15 {
            return candidate;
        }
    }
    best_header_text_color(body, body, 1.0)
}

pub fn draw_clip(ctx: &mut PaintCtx<'_>, rect: Rect, spec: &ClipSpec<'_>) {
    draw_clip_in_view(ctx, rect, rect, ctx.palette.canvas, spec);
}

/// The caller clips to the viewport; waveform samples still map to the full clip.
pub fn draw_clip_in_view(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    viewport: Rect,
    surface: Color,
    spec: &ClipSpec<'_>,
) {
    draw_clip_in_title_slot(ctx, rect, viewport, viewport, surface, spec);
}

/// The title slot limits lettering, not the waveform, note coordinates or hit area.
pub fn draw_clip_in_title_slot(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    viewport: Rect,
    title_slot: Rect,
    surface: Color,
    spec: &ClipSpec<'_>,
) {
    let visible = rect.intersect(viewport);
    if visible.is_empty() || rect.width < 2.0 || rect.height < 6.0 {
        return;
    }
    let pal = ctx.palette;
    let r = radius::CONTROL
        .min(rect.height * 0.25)
        .min(rect.width * 0.25);
    let mute_mul = if spec.muted { 0.42 } else { 1.0 };
    let tint = clip_tint(spec.color);
    let clip_mat = ctx.craft.clip_material;

    ctx.cmds.push(Command::PushRoundedClip { rect, radius: r });

    // 1. Clip body surface
    match clip_mat.body_style {
        ClipBodyMaterial::TintedFlat => {
            ctx.cmds.push(Command::Rect {
                rect,
                radius: r,
                color: spec.color.with_alpha(clip_mat.body_opacity * mute_mul),
            });
        }
        ClipBodyMaterial::SeaGlass => {
            ctx.cmds.push(Command::ClipSeaGlassBody {
                rect,
                radii: [r; 4],
                track_color: spec.color.with_alpha(mute_mul),
                glass_tint: Color::rgb(0x7A, 0xD2, 0xD6),
                body_opacity: clip_mat.body_opacity,
                rim_alpha: clip_mat.glass_rim_alpha,
            });
        }
        ClipBodyMaterial::FrostedGlass => {
            ctx.cmds.push(Command::ClipSeaGlassBody {
                rect,
                radii: [r; 4],
                track_color: spec.color.with_alpha(mute_mul),
                glass_tint: Color::rgb(0xDC, 0xEC, 0xFA),
                body_opacity: clip_mat.body_opacity,
                rim_alpha: clip_mat.glass_rim_alpha,
            });
        }
        ClipBodyMaterial::InkWash => {
            let wash = spec.color.mix(pal.sheet, 0.24);
            ctx.cmds.push(Command::Rect {
                rect,
                radius: r,
                color: wash.with_alpha(clip_mat.body_opacity * mute_mul),
            });
        }
    }

    // 2. Top-rounded header `[r, r, 0, 0]`
    let header_h = clip_header_height(rect);
    let header_rect = Rect::new(rect.x, rect.y, rect.width, header_h);
    let header_alpha = clip_mat.header_opacity * mute_mul;
    let effective_header_bg = match clip_mat.header_style {
        ClipHeaderMaterial::TintedFlat => {
            ctx.cmds.push(Command::RoundedRect {
                rect: header_rect,
                radii: [r, r, 0.0, 0.0],
                fill: spec.color.with_alpha(header_alpha),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
            ctx.cmds.push(Command::InnerShadow {
                rect: header_rect,
                radius: r,
                blur: 0.0,
                spread: 0.0,
                offset: Point::new(0.0, 1.0),
                color: Color::rgb(0xFF, 0xFF, 0xFF)
                    .with_alpha((if ctx.is_dark() { 0.14 } else { 0.28 }) * mute_mul),
            });
            spec.color
        }
        ClipHeaderMaterial::SandGrain => {
            let base_sand = clip_mat
                .sand_tint
                .unwrap_or_else(|| Color::rgb(0xEA, 0xD7, 0xB0));
            ctx.cmds.push(Command::ClipSandHeader {
                rect: header_rect,
                radii: [r, r, 0.0, 0.0],
                base_sand: base_sand.with_alpha(header_alpha),
                track_color: spec.color,
                grain_strength: clip_mat.sand_grain,
                shoreline_foam: clip_mat.shoreline_foam,
            });
            base_sand.mix(spec.color, 0.17)
        }
        ClipHeaderMaterial::PaperWash => {
            let wash = pal.sheet_2.mix(spec.color, 0.38);
            ctx.cmds.push(Command::RoundedRect {
                rect: header_rect,
                radii: [r, r, 0.0, 0.0],
                fill: wash.with_alpha(header_alpha),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
            ctx.cmds.push(Command::Line {
                from: Point::new(header_rect.x, header_rect.bottom() - 0.5),
                to: Point::new(header_rect.right(), header_rect.bottom() - 0.5),
                width: 1.0,
                color: pal.line_strong.with_alpha(0.65 * mute_mul),
            });
            wash
        }
        ClipHeaderMaterial::CeramicGlaze => {
            let glaze_col = spec.color.with_alpha(header_alpha);
            ctx.cmds.push(Command::CeramicCap {
                rect: header_rect,
                radii: [r, r, 0.0, 0.0],
                base: glaze_col,
                highlight: spec
                    .color
                    .mix(Color::rgb(0xFF, 0xFD, 0xF8), 0.28)
                    .with_alpha(0.24 * mute_mul),
                rim_light: Color::rgb(0xFF, 0xFD, 0xF8).with_alpha(0.35 * mute_mul),
                rim_shade: pal.shade.with_alpha(pal.shade.a * mute_mul),
                gloss: 14.0,
                warmth: 0.15,
            });
            spec.color
        }
        ClipHeaderMaterial::BrushedMetal => {
            let metal_base = pal.raised.mix(spec.color, 0.35);
            ctx.cmds.push(Command::BrushedMetal {
                rect: header_rect,
                radius: [r, r, 0.0, 0.0],
                base: metal_base.with_alpha(header_alpha),
                tint: spec.color.with_alpha(0.42),
                chamfer_light: pal.light.with_alpha(0.55 * mute_mul),
                chamfer_shade: pal.shade.with_alpha(0.35 * mute_mul),
                grain_strength: 0.55,
            });
            metal_base
        }
    };

    let title_band = header_rect.intersect(visible).intersect(title_slot);
    let sand_pill = clip_mat.header_style == ClipHeaderMaterial::SandGrain
        && title_band.width >= MIN_CLIP_TITLE_WIDTH
        && title_band.height >= 12.0;
    if sand_pill {
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(title_band.x + 5.0, title_band.center().y - 3.5, 3.0, 7.0),
            radius: 1.5,
            color: spec.color.with_alpha(if spec.muted { 0.55 } else { 0.95 }),
        });
    }

    if title_band.width >= MIN_CLIP_TITLE_WIDTH
        && title_band.height >= 12.0
        && !spec.title.is_empty()
    {
        let pad = if sand_pill { 11.0 } else { 5.0 };
        let text_rect = Rect::new(
            title_band.x + pad,
            title_band.y,
            title_band.width - pad - 5.0,
            title_band.height,
        );
        let style = type_scale::SMALL_10_5.with_weight(600);
        let label = ctx
            .text
            .shape_line(spec.title, &style, Some(text_rect.width));
        if !label.truncated || label.glyphs.len() >= 4 {
            let title_fg = best_header_text_color(effective_header_bg, surface, header_alpha)
                .with_alpha(if spec.muted { 0.65 } else { 1.0 });
            ctx.text.draw_label(
                spec.title,
                &style,
                text_rect,
                TextAlign::Start,
                title_fg,
                ctx.cmds,
            );
        }
    }

    let body = Rect::new(
        rect.x + 1.0,
        header_rect.bottom() + 1.0,
        (rect.width - 2.0).max(0.0),
        (rect.bottom() - header_rect.bottom() - 2.0).max(0.0),
    );
    if !body.is_empty() {
        let (wave_col, notes_col) = match clip_mat.body_style {
            ClipBodyMaterial::SeaGlass => {
                let (w, n) = sea_glass_content_colors(spec.color, surface, clip_mat.body_opacity);
                (w.with_alpha(0.95 * mute_mul), n.with_alpha(0.98 * mute_mul))
            }
            ClipBodyMaterial::FrostedGlass => {
                let dark_desk = 0.2126 * surface.r + 0.7152 * surface.g + 0.0722 * surface.b < 0.35;
                if dark_desk {
                    (
                        spec.color
                            .mix(Color::rgb(0xF0, 0xF8, 0xFF), 0.42)
                            .with_alpha(0.92 * mute_mul),
                        spec.color
                            .mix(Color::rgb(0xF6, 0xFB, 0xFF), 0.48)
                            .with_alpha(0.95 * mute_mul),
                    )
                } else {
                    (
                        spec.color.mix(pal.ink, 0.24).with_alpha(0.84 * mute_mul),
                        spec.color.mix(pal.ink, 0.16).with_alpha(0.92 * mute_mul),
                    )
                }
            }
            ClipBodyMaterial::TintedFlat | ClipBodyMaterial::InkWash => {
                let base = if clip_mat.body_style == ClipBodyMaterial::InkWash {
                    spec.color.mix(pal.sheet, 0.24)
                } else {
                    spec.color
                };
                let bg = surface.mix(base, clip_mat.body_opacity);
                let ink = content_ink(spec.color, bg, pal.ink).with_alpha(mute_mul);
                (ink, ink)
            }
        };
        match spec.content {
            ClipContent::AudioWaveform(peaks) => {
                draw_waveform_window(body, visible, peaks, wave_col, ctx.cmds);
            }
            ClipContent::MidiNotes(notes) => {
                draw_mini_midi(body, visible, notes, notes_col, ctx.cmds);
            }
            ClipContent::Empty => {}
        }
    }

    // 4. Optional loop-repeat vertical seams
    for &dx in spec.loop_dividers_x {
        if dx > 2.0 && dx < rect.width - 2.0 {
            let x = rect.x + dx;
            let mut p = PathData::new();
            p.move_to(Point::new(x, header_rect.bottom()));
            p.line_to(Point::new(x, rect.bottom()));
            let mut st = StrokeStyle::new(1.0, tint.border.with_alpha(0.55));
            st.dash = Some(Arc::from([3.0_f32, 3.0_f32]));
            ctx.cmds.push(Command::Path {
                path: Arc::new(p),
                fill: None,
                stroke: Some(st),
            });
        }
    }

    // 5. Fade-in / fade-out envelopes & interactive corner handles
    if matches!(spec.content, ClipContent::AudioWaveform(_)) {
        draw_fades(
            rect,
            header_rect.bottom(),
            spec.fade_in_px,
            spec.fade_out_px,
            spec.selected || spec.hovered,
            spec.color,
            pal.raised,
            ctx.cmds,
        );
    }

    ctx.cmds.push(Command::PopClip);

    let border_color = if clip_mat.body_style == ClipBodyMaterial::SeaGlass {
        if spec.selected {
            Color::rgb(0x66, 0xE3, 0xF5)
        } else if spec.hovered {
            spec.color
                .mix(Color::rgb(0xC8, 0xF6, 0xFA), 0.50)
                .with_alpha(0.85 * mute_mul)
        } else {
            spec.color
                .mix(Color::rgb(0xB8, 0xF2, 0xF6), 0.42)
                .with_alpha(0.68 * mute_mul)
        }
    } else if spec.selected {
        pal.select
    } else if spec.hovered {
        tint.border.with_alpha((tint.border.a + 0.20).min(1.0))
    } else {
        tint.border.with_alpha(tint.border.a * mute_mul)
    };
    ctx.cmds.push(Command::Outline {
        rect,
        radius: r,
        width: if spec.selected { 1.75 } else { 1.0 },
        color: border_color,
    });
}

pub fn draw_waveform_columns(
    body: Rect,
    peaks: &[(f32, f32)],
    color: Color,
    cmds: &mut Vec<Command>,
) {
    draw_waveform_window(body, body, peaks, color, cmds);
}

fn draw_waveform_window(
    body: Rect,
    viewport: Rect,
    peaks: &[(f32, f32)],
    color: Color,
    cmds: &mut Vec<Command>,
) {
    let visible = body.intersect(viewport);
    if peaks.is_empty() || visible.is_empty() || body.height < 4.0 || body.width < 1.0 {
        return;
    }
    let mid_y = body.center().y;
    let half_h = (body.height * 0.46).max(1.0);
    // Subtle zero-crossing baseline
    cmds.push(Command::Line {
        from: Point::new(visible.x, mid_y),
        to: Point::new(visible.right(), mid_y),
        width: 0.75,
        color: color.with_alpha(color.a * 0.22),
    });

    // One contiguous 1px column per pixel with no gaps: bucket min..max when downsampling,
    // linear envelope interpolation when zoomed in (`peaks.len() < cols`).
    let start_x = body.x.floor();
    let end_x = body.right().ceil();
    let cols = ((end_x - start_x) as usize).max(1);
    let n = peaks.len();

    let first = (visible.x.floor() - start_x) as usize;
    let last = ((visible.right().ceil() - start_x) as usize).min(cols);
    for c in first..last {
        let x = start_x + c as f32;
        let col_w = (body.right() - x).min(1.0);
        if col_w <= 0.0 {
            break;
        }
        let (lo, hi) = if n >= cols {
            let s0 = (c * n) / cols;
            let s1 = (((c + 1) * n) / cols).max(s0 + 1).min(n);
            let mut min_lo = peaks[s0].0;
            let mut max_hi = peaks[s0].1;
            for &(a, b) in &peaks[s0..s1] {
                min_lo = min_lo.min(a);
                max_hi = max_hi.max(b);
            }
            (min_lo, max_hi)
        } else if n == 1 {
            peaks[0]
        } else {
            let f = if cols > 1 {
                (c as f32 / (cols - 1) as f32) * (n - 1) as f32
            } else {
                0.0
            };
            let i0 = (f.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            let t = f - i0 as f32;
            let lo = peaks[i0].0 + (peaks[i1].0 - peaks[i0].0) * t;
            let hi = peaks[i0].1 + (peaks[i1].1 - peaks[i0].1) * t;
            (lo, hi)
        };

        let y_top = mid_y - hi.clamp(-1.0, 1.0) * half_h;
        let y_bot = mid_y - lo.clamp(-1.0, 1.0) * half_h;
        let top = y_top.min(y_bot).clamp(body.y, body.bottom());
        let bot = y_top.max(y_bot).clamp(body.y, body.bottom());
        let h = (bot - top).max(1.0);
        cmds.push(Command::Rect {
            rect: Rect::new(x, top, col_w, h),
            radius: 0.0,
            color,
        });
    }
}

fn draw_mini_midi(
    body: Rect,
    visible: Rect,
    notes: &[MiniMidiNote],
    color: Color,
    cmds: &mut Vec<Command>,
) {
    if notes.is_empty() || body.height < 6.0 {
        return;
    }
    let pad_y = 3.0_f32.min(body.height * 0.15);
    let usable_h = (body.height - pad_y * 2.0).max(2.0);
    let note_h = (usable_h * 0.14).clamp(2.2, 4.5);

    for note in notes {
        let s = note.start_norm.clamp(0.0, 1.0);
        let l = note.len_norm.clamp(0.0, 1.0 - s);
        let w = (l * body.width).max(2.0);
        let x = body.x + s * body.width;
        if x + w <= visible.x || x >= visible.right() {
            continue;
        }
        let p = note.pitch_norm.clamp(0.0, 1.0);
        let y = body.y + pad_y + (1.0 - p) * (usable_h - note_h).max(0.0);
        cmds.push(Command::Rect {
            rect: Rect::new(x, y, w.min(body.right() - x).max(1.0), note_h),
            radius: (note_h * 0.4).min(1.5),
            color,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_fades(
    rect: Rect,
    top_y: f32,
    fade_in_px: f32,
    fade_out_px: f32,
    show_handles: bool,
    base: Color,
    handle_fill: Color,
    cmds: &mut Vec<Command>,
) {
    let max_fade = rect.width * 0.45;
    let fi = fade_in_px.clamp(0.0, max_fade);
    let fo = fade_out_px.clamp(0.0, max_fade);

    if fi > 1.0 {
        let mut p = PathData::new();
        p.move_to(Point::new(rect.x, top_y));
        p.line_to(Point::new(rect.x + fi, top_y));
        p.quad_to(
            Point::new(rect.x + fi * 0.35, top_y + (rect.bottom() - top_y) * 0.25),
            Point::new(rect.x, rect.bottom()),
        );
        p.close();
        let mut st = StrokeStyle::new(1.25, base.with_alpha(0.75));
        st.cap = LineCapStyle::Round;
        cmds.push(Command::Path {
            path: Arc::new(p),
            fill: Some(base.with_alpha(0.14)),
            stroke: Some(st),
        });
    }

    if fo > 1.0 {
        let mut p = PathData::new();
        p.move_to(Point::new(rect.right(), top_y));
        p.line_to(Point::new(rect.right() - fo, top_y));
        p.quad_to(
            Point::new(
                rect.right() - fo * 0.35,
                top_y + (rect.bottom() - top_y) * 0.25,
            ),
            Point::new(rect.right(), rect.bottom()),
        );
        p.close();
        let mut st = StrokeStyle::new(1.25, base.with_alpha(0.75));
        st.cap = LineCapStyle::Round;
        cmds.push(Command::Path {
            path: Arc::new(p),
            fill: Some(base.with_alpha(0.14)),
            stroke: Some(st),
        });
    }

    if show_handles && rect.width > 28.0 {
        let hr = 3.0;
        let lx = rect.x + fi.max(5.0);
        let rx = rect.right() - fo.max(5.0);
        for hx in [lx, rx] {
            let c = Point::new(hx, top_y + 4.0);
            cmds.push(Command::Circle {
                center: c,
                radius: hr,
                color: handle_fill,
            });
            cmds.push(Command::Arc {
                center: c,
                radius: hr,
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: 1.0,
                color: base.with_alpha(0.85),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_ui_core::{ClipHue, ThemeCraft, ThemeId};

    #[test]
    fn tide_sea_glass_waveform_and_midi_contrast_meets_3_to_1() {
        let pal = ThemeId::Tide.palette();
        let craft = ThemeCraft::for_theme(ThemeId::Tide);
        let op = craft.clip_material.body_opacity.clamp(0.04, 0.75);
        let glass_tint = Color::rgb(0x7A, 0xD2, 0xD6);

        for hue in ClipHue::ALL {
            let track_color = hue.color(ThemeId::Tide);
            let (wave, notes) = sea_glass_content_colors(track_color, pal.canvas, op);
            let glass_rgb = track_color.mix(glass_tint, 0.42);
            let body_top = pal
                .canvas
                .mix(glass_rgb.mix(Color::rgb(0xE8, 0xFA, 0xFC), 0.24), op);
            let body_bot = pal.canvas.mix(glass_rgb, (op * 0.88).clamp(0.04, 0.75));

            let wave_cr = wcag_contrast(wave, body_top).min(wcag_contrast(wave, body_bot));
            let notes_cr = wcag_contrast(notes, body_top).min(wcag_contrast(notes, body_bot));
            assert!(
                wave_cr >= 3.0,
                "Tide SeaGlass waveform contrast for {hue:?}: {wave_cr:.2}:1 < 3.0:1"
            );
            assert!(
                notes_cr >= 3.0,
                "Tide SeaGlass MIDI note contrast for {hue:?}: {notes_cr:.2}:1 < 3.0:1"
            );
        }
    }

    #[test]
    fn day_clip_header_title_contrast_meets_aa_all_hues() {
        let pal = ThemeId::Day.palette();
        let craft = ThemeCraft::for_theme(ThemeId::Day);
        let header_a = craft.clip_material.header_opacity;
        for hue in ClipHue::ALL {
            let track_color = hue.color(ThemeId::Day);
            let fg = best_header_text_color(track_color, pal.canvas, header_a);
            let composited = pal.canvas.mix(track_color, header_a);
            let cr = wcag_contrast(fg, composited);
            assert!(
                cr >= 4.5,
                "Day clip header title contrast for {hue:?}: {cr:.2}:1 < 4.5:1"
            );
        }
    }

    fn clip_paint_commands(theme: ThemeId, width: f32, title: &str) -> Vec<Command> {
        let peaks = [(-1.0, 1.0), (-0.75, 0.75)];
        let craft = ThemeCraft::for_theme(theme);
        let mut text = purloom_ui_core::TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        let spec = ClipSpec::new(
            title,
            ClipHue::Blue.color(theme),
            ClipContent::AudioWaveform(&peaks),
        );
        draw_clip(&mut ctx, Rect::new(0.0, 0.0, width, 50.0), &spec);
        cmds
    }

    #[test]
    fn compact_clip_spends_tiny_width_on_transients_not_fragmented_labels() {
        for theme in ThemeId::ALL {
            let cmds = clip_paint_commands(theme, 24.0, "bass-take-04.wav");
            assert!(
                !cmds.iter().any(|c| matches!(c, Command::Mask { .. })),
                "{theme}: lone ellipsis"
            );
            let max_wave = cmds
                .iter()
                .filter_map(|c| match c {
                    Command::Rect { rect, .. } if rect.width <= 1.0 => Some(rect.height),
                    _ => None,
                })
                .fold(0.0, f32::max);
            assert!(max_wave >= 35.0, "{theme}: only {max_wave:.1} high");
            let normal = clip_paint_commands(theme, 148.0, "bass-take-04.wav");
            assert!(
                normal
                    .iter()
                    .filter(|c| matches!(c, Command::Mask { .. }))
                    .count()
                    >= 8
            );
        }
    }

    #[test]
    fn flat_clip_normal_waveform_keeps_three_to_one_on_all_track_colors() {
        for theme in [ThemeId::Day, ThemeId::Night, ThemeId::Meadow] {
            let craft = ThemeCraft::for_theme(theme);
            let peaks = [(-1.0, 1.0)];
            let mut text = purloom_ui_core::TextEngine::bundled_only();
            for hue in ClipHue::ALL {
                let track = hue.color(theme);
                let mut cmds = Vec::new();
                let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
                let spec = ClipSpec::new("", track, ClipContent::AudioWaveform(&peaks));
                draw_clip(&mut ctx, Rect::new(0.0, 0.0, 80.0, 52.0), &spec);
                let wave = cmds
                    .iter()
                    .find_map(|c| match c {
                        Command::Rect { rect, color, .. }
                            if rect.width <= 1.0 && rect.height > 12.0 =>
                        {
                            Some(*color)
                        }
                        _ => None,
                    })
                    .unwrap();
                let bg = theme
                    .palette()
                    .canvas
                    .mix(track, craft.clip_material.body_opacity);
                let contrast = wcag_contrast(bg, bg.mix(wave, wave.a));
                assert!(contrast >= 3.0, "{theme} {hue:?}: {contrast}");
            }
        }
    }

    #[test]
    fn a_constrained_name_does_not_crop_or_rescale_the_waveform() {
        let theme = ThemeId::Day;
        let craft = ThemeCraft::for_theme(theme);
        let peaks = [(-1., 1.), (-0.1, 0.1)];
        let mut text = purloom_ui_core::TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        let spec = ClipSpec::new(
            "Room microphones",
            ClipHue::Blue.color(theme),
            ClipContent::AudioWaveform(&peaks),
        );
        let rect = Rect::new(0., 0., 240., 52.);
        let slot = Rect::new(72., 0., 84., 52.);
        draw_clip_in_title_slot(&mut ctx, rect, rect, slot, theme.palette().canvas, &spec);
        let mut ink = 0;
        let mut left = false;
        let mut right = false;
        for cmd in cmds {
            match cmd {
                Command::Rect { rect, .. } if rect.width <= 1. => {
                    left |= rect.x < 4. && rect.height > 22.;
                    right |= rect.x > 232. && rect.height < 5.;
                }
                Command::Mask { x, .. } => {
                    assert!((72..156).contains(&x), "{x}");
                    ink += 1;
                }
                _ => {}
            }
        }
        assert!(
            left && right && ink > 4,
            "left {left} right {right} glyphs {ink}"
        );
    }

    #[test]
    fn horizontal_pan_pins_the_title_and_rasterizes_only_the_visible_span() {
        let theme = ThemeId::Day;
        let craft = ThemeCraft::for_theme(theme);
        let peaks = [(-1.0, 1.0), (-0.1, 0.1)];
        let mut text = purloom_ui_core::TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        let spec = ClipSpec::new(
            "Stereo",
            ClipHue::Blue.color(theme),
            ClipContent::AudioWaveform(&peaks),
        );
        let rect = Rect::new(-9900.0, 0.0, 10000.0, 52.0);
        let viewport = Rect::new(0.0, 0.0, 80.0, 52.0);
        draw_clip_in_view(&mut ctx, rect, viewport, theme.palette().canvas, &spec);
        let mut columns = 0;
        let mut glyphs = 0;
        for cmd in cmds {
            match cmd {
                Command::Rect { rect, .. } if rect.width <= 1.0 => {
                    assert!(rect.x >= 0.0 && rect.right() <= 80.0 && rect.height < 4.0);
                    columns += 1;
                }
                Command::Mask { x, .. } => {
                    assert!((0..80).contains(&x));
                    glyphs += 1;
                }
                _ => {}
            }
        }
        assert_eq!(columns, 80);
        assert!(glyphs >= 5);
    }
}
