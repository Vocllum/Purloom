//! Text shaping and glyph rasterisation over `cosmic-text` + `swash`.
//!
//! Bundled Geist / Geist Mono / Instrument Serif cover Latin; OS fonts loaded through
//! `fontdb::Database::load_system_fonts` cover CJK so Chinese UI strings never tofu.
//! Rasterised glyphs are cached as `Arc<Mask>` and emitted as device-pixel `Command::Mask`.

use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::fontdb;
use cosmic_text::{
    Attrs, Buffer, CacheKey, Family, FeatureTag, FontFeatures, FontSystem, LetterSpacing, Metrics,
    Shaping, Style, SwashCache, SwashContent, Weight,
};
use purloom_gfx::{Color, Command, Mask, Point, Rect};
use unicode_segmentation::UnicodeSegmentation;

use crate::tokens::{FontRole, TypeStyle};

const GEIST_REGULAR: &[u8] = include_bytes!("../fonts/Geist-Regular.ttf");
const GEIST_MEDIUM: &[u8] = include_bytes!("../fonts/Geist-Medium.ttf");
const GEIST_MONO_REGULAR: &[u8] = include_bytes!("../fonts/GeistMono-Regular.ttf");
const GEIST_MONO_MEDIUM: &[u8] = include_bytes!("../fonts/GeistMono-Medium.ttf");
const SERIF_REGULAR: &[u8] = include_bytes!("../fonts/InstrumentSerif-Regular.ttf");
const SERIF_ITALIC: &[u8] = include_bytes!("../fonts/InstrumentSerif-Italic.ttf");

pub const ELLIPSIS: &str = "…";
const SHAPE_CACHE_LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

/// One positioned glyph in logical px relative to the text origin (top-left of line box).
#[derive(Clone, Debug)]
pub struct ShapedGlyph {
    glyph: cosmic_text::LayoutGlyph,
    line_y: f32,
}

impl ShapedGlyph {
    pub fn x(&self) -> f32 {
        self.glyph.x
    }

    pub fn advance(&self) -> f32 {
        self.glyph.w
    }

    pub fn baseline_y(&self) -> f32 {
        self.line_y
    }

    /// Byte range of the source text this glyph covers.
    pub fn byte_range(&self) -> std::ops::Range<usize> {
        self.glyph.start..self.glyph.end
    }

    pub fn is_missing(&self) -> bool {
        self.glyph.glyph_id == 0
    }
}

/// Immutable shaping result; cheap to clone (shared) and reuse every frame.
#[derive(Clone, Debug)]
pub struct ShapedText {
    pub text: Arc<str>,
    pub glyphs: Vec<ShapedGlyph>,
    pub width: f32,
    pub height: f32,
    pub line_count: usize,
    /// Glyphs that no loaded font could provide (rendered as tofu).
    pub missing_glyphs: usize,
    pub truncated: bool,
}

impl ShapedText {
    /// Offset that aligns this text inside a box of `box_width`.
    pub fn align_offset(&self, align: TextAlign, box_width: f32) -> f32 {
        match align {
            TextAlign::Start => 0.0,
            TextAlign::Center => ((box_width - self.width) * 0.5).max(0.0),
            TextAlign::End => (box_width - self.width).max(0.0),
        }
    }
}

#[derive(Clone, Debug)]
struct RasterGlyph {
    mask: Arc<Mask>,
    left: i32,
    top: i32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ShapeKey {
    text: Arc<str>,
    style: [u32; 5],
    max_width: Option<u32>,
    wrap: bool,
}

fn style_bits(style: &TypeStyle) -> [u32; 5] {
    [
        style.role as u32 | (u32::from(style.italic) << 4) | (u32::from(style.tabular) << 5),
        style.size.to_bits(),
        u32::from(style.weight),
        style.line_height.to_bits(),
        style.tracking.to_bits(),
    ]
}

/// Shared text service; build once at startup (system font scan takes ~100 ms in release).
pub struct TextEngine {
    fonts: FontSystem,
    swash: SwashCache,
    raster: HashMap<CacheKey, Option<RasterGlyph>>,
    shaped: HashMap<ShapeKey, Arc<ShapedText>>,
    scale: f32,
}

impl std::fmt::Debug for TextEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextEngine")
            .field("faces", &self.fonts.db().len())
            .field("raster_cache", &self.raster.len())
            .field("shape_cache", &self.shaped.len())
            .finish()
    }
}

impl TextEngine {
    /// Bundled faces + OS system fonts (CJK fallback). Locale biases Han fallback to zh-CN.
    pub fn new() -> Self {
        Self::build(true, "zh-CN")
    }

    /// Bundled faces only: deterministic across machines, but no CJK coverage.
    pub fn bundled_only() -> Self {
        Self::build(false, "en-US")
    }

    fn build(system: bool, locale: &str) -> Self {
        let mut db = fontdb::Database::new();
        if system {
            db.load_system_fonts();
        }
        for data in [
            GEIST_REGULAR,
            GEIST_MEDIUM,
            GEIST_MONO_REGULAR,
            GEIST_MONO_MEDIUM,
            SERIF_REGULAR,
            SERIF_ITALIC,
        ] {
            db.load_font_data(data.to_vec());
        }
        db.set_sans_serif_family(FontRole::Ui.family());
        db.set_monospace_family(FontRole::Mono.family());
        db.set_serif_family(FontRole::DisplaySerif.family());
        Self {
            fonts: FontSystem::new_with_locale_and_db(locale.to_owned(), db),
            swash: SwashCache::new(),
            raster: HashMap::new(),
            shaped: HashMap::new(),
            scale: 1.0,
        }
    }

    /// Device pixel ratio of the target Scene; changing it drops rasterised glyphs.
    pub fn set_scale(&mut self, scale: f32) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        if scale != self.scale {
            self.scale = scale;
            self.raster.clear();
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn face_count(&self) -> usize {
        self.fonts.db().len()
    }

    /// Shapes a single line (no wrapping). With `max_width`, truncates with an ellipsis on a
    /// grapheme boundary so CJK and combining marks are never split.
    pub fn shape_line(
        &mut self,
        text: &str,
        style: &TypeStyle,
        max_width: Option<f32>,
    ) -> Arc<ShapedText> {
        self.shape_cached(text, style, max_width, false)
    }

    /// Shapes a paragraph wrapped to `width`.
    pub fn shape_wrapped(&mut self, text: &str, style: &TypeStyle, width: f32) -> Arc<ShapedText> {
        self.shape_cached(text, style, Some(width), true)
    }

    /// Logical size of a single unconstrained line.
    pub fn measure(&mut self, text: &str, style: &TypeStyle) -> (f32, f32) {
        let shaped = self.shape_line(text, style, None);
        (shaped.width, shaped.height)
    }

    fn shape_cached(
        &mut self,
        text: &str,
        style: &TypeStyle,
        max_width: Option<f32>,
        wrap: bool,
    ) -> Arc<ShapedText> {
        let key = ShapeKey {
            text: Arc::from(text),
            style: style_bits(style),
            max_width: max_width.map(f32::to_bits),
            wrap,
        };
        if let Some(hit) = self.shaped.get(&key) {
            return Arc::clone(hit);
        }
        let shaped = if wrap {
            self.shape_raw(text, style, max_width)
        } else {
            self.shape_truncated(text, style, max_width)
        };
        if self.shaped.len() >= SHAPE_CACHE_LIMIT {
            self.shaped.clear();
        }
        let shaped = Arc::new(shaped);
        self.shaped.insert(key, Arc::clone(&shaped));
        shaped
    }

    fn shape_truncated(
        &mut self,
        text: &str,
        style: &TypeStyle,
        max_width: Option<f32>,
    ) -> ShapedText {
        let full = self.shape_raw(text, style, None);
        let Some(limit) = max_width.filter(|w| w.is_finite()) else {
            return full;
        };
        if full.width <= limit + 0.01 {
            return full;
        }
        let bounds: Vec<usize> = text.grapheme_indices(true).map(|(i, _)| i).collect();
        // Binary search the largest grapheme count k (< all) whose "prefix(k)…" fits.
        let (mut lo, mut hi) = (0usize, bounds.len().saturating_sub(1));
        let mut best = self.shape_raw(ELLIPSIS, style, None);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let candidate = format!("{}{ELLIPSIS}", text[..bounds[mid]].trim_end());
            let shaped = self.shape_raw(&candidate, style, None);
            if shaped.width <= limit + 0.01 {
                best = shaped;
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        best.truncated = true;
        best
    }

    fn attrs<'a>(style: &TypeStyle) -> Attrs<'a> {
        let mut attrs = Attrs::new()
            .family(Family::Name(style.role.family()))
            .weight(Weight(style.weight))
            .style(if style.italic {
                Style::Italic
            } else {
                Style::Normal
            });
        if style.tracking != 0.0 {
            attrs.letter_spacing_opt = Some(LetterSpacing(style.tracking));
        }
        if style.tabular {
            let mut features = FontFeatures::new();
            features.enable(FeatureTag::new(b"tnum"));
            attrs = attrs.font_features(features);
        }
        attrs
    }

    fn shape_raw(&mut self, text: &str, style: &TypeStyle, width: Option<f32>) -> ShapedText {
        let size = if style.size.is_finite() && style.size > 0.0 {
            style.size
        } else {
            12.0
        };
        let line_h = style.line_height.max(size);
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, line_h));
        buffer.set_size(&mut self.fonts, width, None);
        buffer.set_text(
            &mut self.fonts,
            text,
            &Self::attrs(style),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut self.fonts, false);
        let mut glyphs = Vec::new();
        let (mut w, mut lines, mut bottom) = (0.0f32, 0usize, 0.0f32);
        for run in buffer.layout_runs() {
            lines += 1;
            w = w.max(run.line_w);
            bottom = bottom.max(run.line_top + run.line_height);
            glyphs.extend(run.glyphs.iter().map(|g| ShapedGlyph {
                glyph: g.clone(),
                line_y: run.line_y,
            }));
        }
        let missing_glyphs = glyphs.iter().filter(|g| g.is_missing()).count();
        ShapedText {
            text: Arc::from(text),
            glyphs,
            width: w,
            height: bottom.max(line_h),
            line_count: lines.max(1),
            missing_glyphs,
            truncated: false,
        }
    }

    /// Rasterises `shaped` at `origin` (logical px, top-left of the line box) into device-pixel
    /// `Command::Mask`es at the engine scale (see [`TextEngine::set_scale`]).
    pub fn draw(
        &mut self,
        shaped: &ShapedText,
        origin: Point,
        color: Color,
        out: &mut Vec<Command>,
    ) {
        let scale = self.scale;
        for g in &shaped.glyphs {
            let phys = g
                .glyph
                .physical((origin.x * scale, (origin.y + g.line_y) * scale), scale);
            let Some(raster) = self.raster_glyph(phys.cache_key) else {
                continue;
            };
            out.push(Command::Mask {
                x: phys.x + raster.left,
                y: phys.y - raster.top,
                mask: raster.mask,
                color,
            });
        }
    }

    /// Convenience: shape one line truncated to `rect.width`, align, centre vertically, draw.
    pub fn draw_label(
        &mut self,
        text: &str,
        style: &TypeStyle,
        rect: Rect,
        align: TextAlign,
        color: Color,
        out: &mut Vec<Command>,
    ) -> Arc<ShapedText> {
        let scale = self.scale;
        let shaped = self.shape_line(text, style, Some(rect.width.max(0.0)));
        let x = rect.x + shaped.align_offset(align, rect.width);
        let y = rect.y + ((rect.height - shaped.height) * 0.5).max(0.0);
        // Snap the line box to the device grid so baselines stay crisp.
        let y = (y * scale).round() / scale.max(f32::EPSILON);
        self.draw(&shaped, Point::new(x, y), color, out);
        shaped
    }

    fn raster_glyph(&mut self, key: CacheKey) -> Option<RasterGlyph> {
        if let Some(hit) = self.raster.get(&key) {
            return hit.clone();
        }
        let raster = self
            .swash
            .get_image_uncached(&mut self.fonts, key)
            .and_then(|image| {
                let (w, h) = (image.placement.width, image.placement.height);
                let coverage = match image.content {
                    SwashContent::Mask => image.data,
                    SwashContent::SubpixelMask | SwashContent::Color => {
                        image.data.chunks_exact(4).map(|px| px[3]).collect()
                    }
                };
                Mask::new(w, h, coverage).map(|mask| RasterGlyph {
                    mask: Arc::new(mask),
                    left: image.placement.left,
                    top: image.placement.top,
                })
            });
        self.raster.insert(key, raster.clone());
        raster
    }

    /// Drops rasterised glyphs (e.g. after a DPI change).
    pub fn clear_raster_cache(&mut self) {
        self.raster.clear();
    }
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
