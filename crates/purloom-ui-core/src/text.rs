//! Text shaping and glyph rasterisation over `cosmic-text` + `swash`.
//!
//! Bundled Geist / Geist Mono / Instrument Serif cover Latin; OS fonts loaded through
//! `fontdb::Database::load_system_fonts` cover CJK so Chinese UI strings never tofu.
//! Rasterised glyphs are cached as `Arc<Mask>` and emitted as device-pixel `Command::Mask`.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};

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
const RASTER_CACHE_LIMIT: usize = 8192;
const LABEL_RUN_LIMIT: usize = 512;
const LABEL_GLYPH_LIMIT: usize = 64;
const LABEL_MASK_BYTES: usize = 16 * 1024;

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

trait ShapeLookup {
    fn as_tuple(&self) -> (&str, [u32; 5], Option<u32>, bool);
}

#[derive(Clone)]
struct ShapeKey {
    text: Arc<str>,
    style: [u32; 5],
    max_width: Option<u32>,
    wrap: bool,
}

impl ShapeLookup for ShapeKey {
    fn as_tuple(&self) -> (&str, [u32; 5], Option<u32>, bool) {
        (&self.text, self.style, self.max_width, self.wrap)
    }
}

impl PartialEq for ShapeKey {
    fn eq(&self, other: &Self) -> bool {
        self.as_tuple() == other.as_tuple()
    }
}

impl Eq for ShapeKey {}

impl Hash for ShapeKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_tuple().hash(state);
    }
}

struct ShapeKeyRef<'a> {
    text: &'a str,
    style: [u32; 5],
    max_width: Option<u32>,
    wrap: bool,
}

impl ShapeLookup for ShapeKeyRef<'_> {
    fn as_tuple(&self) -> (&str, [u32; 5], Option<u32>, bool) {
        (self.text, self.style, self.max_width, self.wrap)
    }
}

impl PartialEq for dyn ShapeLookup + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.as_tuple() == other.as_tuple()
    }
}

impl Eq for dyn ShapeLookup + '_ {}

impl Hash for dyn ShapeLookup + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_tuple().hash(state);
    }
}

impl<'a> Borrow<dyn ShapeLookup + 'a> for ShapeKey {
    fn borrow(&self) -> &(dyn ShapeLookup + 'a) {
        self
    }
}

fn canonical_width(max_width: Option<f32>) -> Option<u32> {
    max_width.filter(|w| w.is_finite()).map(|w| {
        if w == 0.0 {
            0.0_f32.to_bits()
        } else {
            w.to_bits()
        }
    })
}

struct LruSlot<K, V> {
    key: K,
    val: V,
    prev: Option<usize>,
    next: Option<usize>,
}

struct LruCache<K, V> {
    index: HashMap<K, usize>,
    slots: Vec<LruSlot<K, V>>,
    head: Option<usize>,
    tail: Option<usize>,
    cap: usize,
}

impl<K, V> LruCache<K, V>
where
    K: Eq + Hash + Clone,
{
    fn with_capacity(cap: usize) -> Self {
        Self {
            index: HashMap::with_capacity(cap.min(256)),
            slots: Vec::with_capacity(cap.min(256)),
            head: None,
            tail: None,
            cap,
        }
    }

    fn len(&self) -> usize {
        self.slots.len()
    }

    fn clear(&mut self) {
        self.index.clear();
        self.slots.clear();
        self.head = None;
        self.tail = None;
    }

    fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        let &idx = self.index.get(key)?;
        self.touch(idx);
        Some(&self.slots[idx].val)
    }

    fn insert(&mut self, key: K, val: V) {
        if self.cap == 0 {
            return;
        }
        if let Some(&idx) = self.index.get(&key) {
            self.slots[idx].val = val;
            self.touch(idx);
            return;
        }
        if self.slots.len() < self.cap {
            let idx = self.slots.len();
            self.index.insert(key.clone(), idx);
            self.slots.push(LruSlot {
                key,
                val,
                prev: None,
                next: None,
            });
            self.push_head(idx);
        } else if let Some(evict_idx) = self.tail {
            self.unlink(evict_idx);
            self.index.remove(&self.slots[evict_idx].key);
            self.index.insert(key.clone(), evict_idx);
            self.slots[evict_idx].key = key;
            self.slots[evict_idx].val = val;
            self.push_head(evict_idx);
        }
    }

    fn touch(&mut self, idx: usize) {
        if self.head != Some(idx) {
            self.unlink(idx);
            self.push_head(idx);
        }
    }

    fn unlink(&mut self, idx: usize) {
        let prev = self.slots[idx].prev;
        let next = self.slots[idx].next;
        match prev {
            Some(p) => self.slots[p].next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.slots[n].prev = prev,
            None => self.tail = prev,
        }
        self.slots[idx].prev = None;
        self.slots[idx].next = None;
    }

    fn push_head(&mut self, idx: usize) {
        self.slots[idx].prev = None;
        self.slots[idx].next = self.head;
        if let Some(old_head) = self.head {
            self.slots[old_head].prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
    }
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

// shape_line interns the text, style, width and truncation. Keep the allocation identity
// alive without retaining an evicted layout, and key the snapped origin by its exact bits.
type LabelKey = (usize, u32, u32);
type PlacedMask = (i32, i32, Arc<Mask>);

struct LabelRun {
    shape: Weak<ShapedText>,
    masks: Vec<PlacedMask>,
}

struct OverlayGlyphs {
    alphabet: &'static str,
    style: [u32; 5],
    pinned: HashMap<CacheKey, RasterGlyph>,
    masks: Arc<[Arc<Mask>]>,
}

/// Shared text service; build once at startup (system font scan takes ~100 ms in release).
pub struct TextEngine {
    fonts: FontSystem,
    swash: SwashCache,
    raster: LruCache<CacheKey, Option<RasterGlyph>>,
    overlay_glyphs: Option<OverlayGlyphs>,
    labels: LruCache<LabelKey, LabelRun>,
    #[cfg(debug_assertions)]
    label_hits: (u64, u64),
    shaped: LruCache<ShapeKey, Arc<ShapedText>>,
    scratch_buffer: Buffer,
    scratch_trunc: String,
    scratch_bounds: Vec<usize>,
    scale: f32,
}

impl std::fmt::Debug for TextEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut info = f.debug_struct("TextEngine");
        #[cfg(debug_assertions)]
        info.field("label_hits_and_lookups", &self.label_hits);
        info.field("faces", &self.fonts.db().len())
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
            raster: LruCache::with_capacity(RASTER_CACHE_LIMIT),
            overlay_glyphs: None,
            labels: LruCache::with_capacity(LABEL_RUN_LIMIT),
            #[cfg(debug_assertions)]
            label_hits: (0, 0),
            shaped: LruCache::with_capacity(SHAPE_CACHE_LIMIT),
            scratch_buffer: Buffer::new_empty(Metrics::new(12.0, 12.0)),
            scratch_trunc: String::with_capacity(64),
            scratch_bounds: Vec::with_capacity(64),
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
            self.clear_raster_cache();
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
        let canonical_max = canonical_width(max_width);
        let key_ref = ShapeKeyRef {
            text,
            style: style_bits(style),
            max_width: canonical_max,
            wrap,
        };
        if let Some(hit) = self.shaped.get(&key_ref as &dyn ShapeLookup) {
            return Arc::clone(hit);
        }
        let text_arc: Arc<str> = Arc::from(text);
        let shaped = if wrap {
            self.shape_raw(Some(Arc::clone(&text_arc)), text, style, max_width)
        } else {
            self.shape_truncated(Some(Arc::clone(&text_arc)), text, style, max_width)
        };
        let key = ShapeKey {
            text: text_arc,
            style: key_ref.style,
            max_width: canonical_max,
            wrap,
        };
        let shaped = Arc::new(shaped);
        self.shaped.insert(key, Arc::clone(&shaped));
        shaped
    }

    fn shape_truncated(
        &mut self,
        text_arc: Option<Arc<str>>,
        text: &str,
        style: &TypeStyle,
        max_width: Option<f32>,
    ) -> ShapedText {
        let full = self.shape_raw(text_arc, text, style, None);
        if text.is_empty() {
            return full;
        }
        let Some(limit) = max_width.filter(|w| w.is_finite()) else {
            return full;
        };
        if full.width <= limit + 0.01 {
            return full;
        }
        let mut bounds = std::mem::take(&mut self.scratch_bounds);
        bounds.clear();
        bounds.extend(text.grapheme_indices(true).map(|(i, _)| i));
        let mut trunc = std::mem::take(&mut self.scratch_trunc);

        // Binary search the largest grapheme count k (< all) whose "prefix(k)…" fits.
        let (mut lo, mut hi) = (0usize, bounds.len().saturating_sub(1));
        let mut best = self.shape_raw(None, ELLIPSIS, style, None);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            trunc.clear();
            trunc.push_str(text[..bounds[mid]].trim_end());
            trunc.push_str(ELLIPSIS);
            let shaped = self.shape_raw(None, &trunc, style, None);
            if shaped.width <= limit + 0.01 {
                best = shaped;
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        self.scratch_bounds = bounds;
        self.scratch_trunc = trunc;
        best.truncated = true;
        best
    }

    fn contains_cjk(text: &str) -> bool {
        text.chars().any(|ch| {
            matches!(
                ch as u32,
                0x3000..=0x303F | 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xFF00..=0xFFEF
            )
        })
    }

    fn effective_style(text: &str, style: &TypeStyle) -> TypeStyle {
        // Instrument Serif only covers Latin; never synthesize slanted CJK glyphs.
        if style.role == FontRole::DisplaySerif && Self::contains_cjk(text) {
            TypeStyle {
                role: FontRole::Ui,
                italic: false,
                ..*style
            }
        } else {
            *style
        }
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

    fn shape_raw(
        &mut self,
        text_arc: Option<Arc<str>>,
        text: &str,
        style: &TypeStyle,
        width: Option<f32>,
    ) -> ShapedText {
        let resolved = Self::effective_style(text, style);
        let size = if resolved.size.is_finite() && resolved.size > 0.0 {
            resolved.size
        } else {
            12.0
        };
        let line_h = resolved.line_height.max(size);
        let width = width.filter(|w| w.is_finite());
        self.scratch_buffer.lines.clear();
        self.scratch_buffer.set_metrics_and_size(
            &mut self.fonts,
            Metrics::new(size, line_h),
            width,
            None,
        );
        self.scratch_buffer.set_text(
            &mut self.fonts,
            text,
            &Self::attrs(&resolved),
            Shaping::Advanced,
            None,
        );
        self.scratch_buffer
            .shape_until_scroll(&mut self.fonts, false);
        let mut glyphs = Vec::new();
        let (mut w, mut lines, mut bottom) = (0.0f32, 0usize, 0.0f32);
        for run in self.scratch_buffer.layout_runs() {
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
            text: text_arc.unwrap_or_else(|| Arc::from(text)),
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
        let scale = self.scale.max(f32::EPSILON);
        let ox = (origin.x * scale).round();
        for g in &shaped.glyphs {
            let oy = ((origin.y + g.line_y) * scale).round();
            let phys = g.glyph.physical((ox, oy), scale);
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

    /// Convenience: shape one line truncated to `rect.width`, align, optically centre vertically, draw.
    pub fn draw_label(
        &mut self,
        text: &str,
        style: &TypeStyle,
        rect: Rect,
        align: TextAlign,
        color: Color,
        out: &mut Vec<Command>,
    ) -> Arc<ShapedText> {
        let scale = self.scale.max(f32::EPSILON);
        let shaped = self.shape_line(text, style, Some(rect.width.max(0.0)));
        let x = rect.x + shaped.align_offset(align, rect.width);
        let cap_height = style.size * 0.72;
        let descent = style.size * 0.22;
        let optical_h = cap_height - descent * 0.25;
        let baseline_offset = shaped
            .glyphs
            .first()
            .map_or(style.size * 0.80, |g| g.line_y);
        let optical_top = rect.y + (rect.height - optical_h) * 0.5;
        let y = (optical_top + cap_height - baseline_offset).max(rect.y);
        // Snap both horizontal and vertical origins to physical device pixels.
        let x = (x * scale).round() / scale;
        let y = (y * scale).round() / scale;
        if !(2..=LABEL_GLYPH_LIMIT).contains(&shaped.glyphs.len()) {
            self.draw(&shaped, Point::new(x, y), color, out);
            return shaped;
        }
        let key = (Arc::as_ptr(&shaped) as usize, x.to_bits(), y.to_bits());
        #[cfg(debug_assertions)]
        {
            self.label_hits.1 += 1;
        }
        if let Some(run) = self.labels.get(&key) {
            debug_assert_eq!(run.shape.as_ptr(), Arc::as_ptr(&shaped));
            #[cfg(debug_assertions)]
            {
                self.label_hits.0 += 1;
            }
            out.extend(run.masks.iter().map(|(x, y, mask)| Command::Mask {
                x: *x,
                y: *y,
                mask: Arc::clone(mask),
                color,
            }));
            return shaped;
        }
        let start = out.len();
        self.draw(&shaped, Point::new(x, y), color, out);
        let mut remaining = LABEL_MASK_BYTES;
        let mut masks = Vec::with_capacity(out.len() - start);
        for cmd in &out[start..] {
            let Command::Mask { x, y, mask, .. } = cmd else {
                return shaped;
            };
            let Some(rest) = remaining.checked_sub(mask.coverage().len()) else {
                return shaped;
            };
            remaining = rest;
            masks.push((*x, *y, Arc::clone(mask)));
        }
        self.labels.insert(
            key,
            LabelRun {
                shape: Arc::downgrade(&shaped),
                masks,
            },
        );
        shaped
    }

    /// Keeps one small readout alphabet resident at all horizontal subpixel positions.
    pub fn overlay_masks(&mut self, alphabet: &'static str, style: &TypeStyle) -> Arc<[Arc<Mask>]> {
        use cosmic_text::SubpixelBin::{One, Three, Two, Zero};
        let bits = style_bits(style);
        if let Some(set) = &self.overlay_glyphs {
            if set.style == bits && set.alphabet == alphabet {
                return Arc::clone(&set.masks);
            }
        }
        let shaped = self.shape_line(alphabet, style, None);
        let mut pinned = HashMap::new();
        let mut masks = Vec::new();
        for glyph in &shaped.glyphs {
            let mut key = glyph.glyph.physical((0.0, 0.0), self.scale).cache_key;
            for x_bin in [Zero, One, Two, Three] {
                key.x_bin = x_bin;
                if let Some(raster) = self.raster_glyph(key) {
                    masks.push(Arc::clone(&raster.mask));
                    pinned.insert(key, raster);
                }
            }
        }
        let masks = Arc::from(masks);
        self.overlay_glyphs = Some(OverlayGlyphs {
            alphabet,
            style: bits,
            pinned,
            masks: Arc::clone(&masks),
        });
        masks
    }

    fn raster_glyph(&mut self, key: CacheKey) -> Option<RasterGlyph> {
        if let Some(hit) = self.raster.get(&key) {
            return hit.clone();
        }
        if let Some(hit) = self
            .overlay_glyphs
            .as_ref()
            .and_then(|set| set.pinned.get(&key))
        {
            return Some(hit.clone());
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
        self.overlay_glyphs = None;
        self.raster.clear();
        self.labels.clear();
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
