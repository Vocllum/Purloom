use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::{
    fontdb, Attrs, Buffer, CacheKey, Family, FeatureTag, FontFeatures, FontSystem, LayoutGlyph,
    Metrics, Shaping, SwashCache, SwashContent, Wrap,
};
use purloom_gfx::{Color, Command, Mask, Point, Scene};
use unicode_segmentation::UnicodeSegmentation;

const UI_FAMILY: &str = "Geist";
const MONO_FAMILY: &str = "Geist Mono";
const ELLIPSIS: char = '\u{2026}';
const MAX_LAYOUTS: usize = 4096;
const LAYOUT_FRAMES: u64 = 3;
const MAX_GLYPH_IMAGES: usize = 4096;
const MIN_METRIC: f32 = 1.0;
const MAX_METRIC: f32 = 1000.0;
const MAX_WIDTH: f32 = 1.0e6;
const BUNDLED_FONTS: [&[u8]; 4] = [
    include_bytes!("../fonts/Geist-Regular.ttf"),
    include_bytes!("../fonts/Geist-Medium.ttf"),
    include_bytes!("../fonts/GeistMono-Regular.ttf"),
    include_bytes!("../fonts/GeistMono-Medium.ttf"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontRole {
    Ui,
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Medium,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub line_height: f32,
    pub role: FontRole,
    pub weight: Weight,
    pub tabular: bool,
}

impl TextStyle {
    pub const fn mono(self) -> Self {
        Self {
            role: FontRole::Mono,
            ..self
        }
    }

    pub const fn medium(self) -> Self {
        Self {
            weight: Weight::Medium,
            ..self
        }
    }

    pub const fn tabular(self) -> Self {
        Self {
            tabular: true,
            ..self
        }
    }
}

/// Shaped text in logical pixels; the origin is the top-left corner of the first line box.
#[derive(Clone, Debug)]
pub struct TextLayout {
    width: f32,
    height: f32,
    lines: usize,
    missing: usize,
    first_line: Arc<str>,
    first_glyphs: usize,
    glyphs: Arc<[(LayoutGlyph, f32)]>,
}

impl TextLayout {
    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    pub fn line_count(&self) -> usize {
        self.lines
    }

    pub fn missing_glyphs(&self) -> usize {
        self.missing
    }

    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }

    /// Caret x before `byte` in the first line; an index inside a grapheme counts as its start.
    pub fn caret_x(&self, byte: usize) -> f32 {
        let stops = self.stops();
        let at_or_before = stops.partition_point(|&(at, _)| at <= byte);
        at_or_before
            .checked_sub(1)
            .map_or(0.0, |last| stops[last].1)
    }

    /// Nearest grapheme boundary of the first line to `x`; NaN gives 0.
    pub fn index_at(&self, x: f32) -> usize {
        if x.is_nan() {
            return 0;
        }
        let stops = self.stops();
        let (low, high) = stops.iter().fold(
            (f32::INFINITY, f32::NEG_INFINITY),
            |(low, high), &(_, at)| (low.min(at), high.max(at)),
        );
        let x = x.max(low).min(high);
        stops
            .iter()
            .min_by(|a, b| (x - a.1).abs().total_cmp(&(x - b.1).abs()))
            .map_or(0, |&(at, _)| at)
    }

    fn stops(&self) -> Vec<(usize, f32)> {
        let line = self.first_line.grapheme_indices(true);
        let starts: Vec<usize> = line.map(|(at, _)| at).collect();
        let mut stops = Vec::with_capacity(starts.len() + 1);
        let mut trailing = (0, 0.0);
        let same_span = |a: &(LayoutGlyph, f32), b: &(LayoutGlyph, f32)| {
            (a.0.start, a.0.end) == (b.0.start, b.0.end)
        };
        for cluster in self.glyphs[..self.first_glyphs].chunk_by(same_span) {
            let (start, end) = (cluster[0].0.start, cluster[0].0.end);
            let rtl = cluster[0].0.level.is_rtl();
            let edges = cluster
                .iter()
                .flat_map(|(glyph, _)| [glyph.x, glyph.x + glyph.w]);
            let left = edges.clone().fold(f32::INFINITY, f32::min);
            let right = edges.fold(f32::NEG_INFINITY, f32::max);
            let first = starts.partition_point(|&at| at < start);
            let last = starts.partition_point(|&at| at < end);
            for (nth, &at) in starts[first..last].iter().enumerate() {
                let share = (right - left) * nth as f32 / (last - first) as f32;
                stops.push((at, if rtl { right - share } else { left + share }));
            }
            if end >= trailing.0 {
                trailing = (end, if rtl { left } else { right });
            }
        }
        stops.push(trailing);
        stops.sort_by_key(|&(at, _)| at);
        stops.dedup_by_key(|stop| stop.0);
        stops
    }
}

struct GlyphSlot {
    used: u64,
    image: Option<GlyphImage>,
}

struct GlyphImage {
    left: i32,
    top: i32,
    mask: Arc<Mask>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextStats {
    pub shaped: u64,
    pub layout_hits: u64,
    pub glyph_images: usize,
    pub glyph_evictions: u64,
}

type LayoutKey = (String, u32, u32, FontRole, Weight, bool, Option<u32>);

struct CachedLayout {
    used: u64,
    layout: TextLayout,
}

pub struct TextSystem {
    fonts: FontSystem,
    rasterizer: SwashCache,
    glyphs: HashMap<CacheKey, GlyphSlot>,
    layouts: HashMap<LayoutKey, CachedLayout>,
    frame: u64,
    glyph_clock: u64,
    stats: TextStats,
}

impl TextSystem {
    /// Loads only the bundled Geist faces.
    pub fn bundled() -> Self {
        let mut database = fontdb::Database::new();
        for font in BUNDLED_FONTS {
            database.load_font_data(font.to_vec());
        }
        Self::from_fonts(FontSystem::new_with_locale_and_db(
            "en-US".to_owned(),
            database,
        ))
    }

    /// Bundled faces plus the operating system's fonts, which supply fallback such as CJK.
    pub fn with_system_fonts() -> Self {
        let mut fonts = FontSystem::new();
        for font in BUNDLED_FONTS {
            fonts.db_mut().load_font_data(font.to_vec());
        }
        Self::from_fonts(fonts)
    }

    fn from_fonts(fonts: FontSystem) -> Self {
        Self {
            fonts,
            rasterizer: SwashCache::new(),
            glyphs: HashMap::new(),
            layouts: HashMap::new(),
            frame: 0,
            glyph_clock: 0,
            stats: TextStats::default(),
        }
    }

    /// Starts a frame and drops the layouts that were not used in the last three.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.layouts
            .retain(|_, cached| cached.used + LAYOUT_FRAMES >= frame);
    }

    pub fn stats(&self) -> TextStats {
        TextStats {
            glyph_images: self.glyphs.len(),
            ..self.stats
        }
    }

    pub fn layout(&mut self, text: &str, style: TextStyle, max_width: Option<f32>) -> TextLayout {
        let (style, max_width) = normalised(style, max_width);
        let key = (
            text.chars().map(blanked).collect::<String>(),
            style.size.to_bits(),
            style.line_height.to_bits(),
            style.role,
            style.weight,
            style.tabular,
            max_width.map(f32::to_bits),
        );
        if let Some(cached) = self.layouts.get_mut(&key) {
            cached.used = self.frame;
            self.stats.layout_hits += 1;
            return cached.layout.clone();
        }
        let layout = self.shape(&key.0, style, max_width);
        self.stats.shaped += 1;
        if self.layouts.len() >= MAX_LAYOUTS {
            let frame = self.frame;
            self.layouts.retain(|_, cached| cached.used == frame);
        }
        if self.layouts.len() < MAX_LAYOUTS {
            let cached = CachedLayout {
                used: self.frame,
                layout: layout.clone(),
            };
            self.layouts.insert(key, cached);
        }
        layout
    }

    fn shape(&mut self, text: &str, style: TextStyle, max_width: Option<f32>) -> TextLayout {
        let mut features = FontFeatures::new();
        if style.tabular {
            features.enable(FeatureTag::new(b"tnum"));
        }
        let attrs = Attrs::new()
            .family(Family::Name(match style.role {
                FontRole::Ui => UI_FAMILY,
                FontRole::Mono => MONO_FAMILY,
            }))
            .weight(match style.weight {
                Weight::Regular => fontdb::Weight::NORMAL,
                Weight::Medium => fontdb::Weight::MEDIUM,
            })
            .font_features(features);
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(style.size, style.line_height));
        buffer.set_wrap(&mut self.fonts, Wrap::WordOrGlyph);
        buffer.set_size(&mut self.fonts, max_width, None);
        buffer.set_text(&mut self.fonts, text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        let mut layout = TextLayout {
            width: 0.0,
            height: 0.0,
            lines: 0,
            missing: 0,
            first_line: Arc::from(""),
            first_glyphs: 0,
            glyphs: Vec::new().into(),
        };
        let mut glyphs = Vec::new();
        for run in buffer.layout_runs() {
            if layout.lines == 0 {
                layout.first_line = Arc::from(run.text);
                layout.first_glyphs = run.glyphs.len();
            }
            layout.width = layout.width.max(run.line_w);
            layout.height = layout.height.max(run.line_top + run.line_height);
            layout.lines += 1;
            layout.missing += run
                .glyphs
                .iter()
                .filter(|glyph| glyph.glyph_id == 0)
                .count();
            glyphs.extend(run.glyphs.iter().map(|glyph| (glyph.clone(), run.line_y)));
        }
        layout.glyphs = glyphs.into();
        layout
    }

    /// Truncates at a character boundary with an ellipsis when text exceeds `max_width`.
    pub fn truncated(&mut self, text: &str, style: TextStyle, max_width: f32) -> TextLayout {
        let full = self.layout(text, style, None);
        if full.width <= max_width {
            return full;
        }
        let boundaries: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
        let (mut fits, mut too_long) = (0, boundaries.len());
        while too_long - fits > 1 {
            let middle = (fits + too_long) / 2;
            let candidate = format!("{}{ELLIPSIS}", text[..boundaries[middle]].trim_end());
            if self.layout(&candidate, style, None).width <= max_width {
                fits = middle;
            } else {
                too_long = middle;
            }
        }
        let prefix = boundaries.get(fits).map_or(text, |&end| &text[..end]);
        self.layout(&format!("{}{ELLIPSIS}", prefix.trim_end()), style, None)
    }

    /// Wraps within `max_width` and ends the last allowed line with an ellipsis when the text needs more than `max_lines` lines.
    pub fn clamped(
        &mut self,
        text: &str,
        style: TextStyle,
        max_width: f32,
        max_lines: usize,
    ) -> TextLayout {
        let max_lines = max_lines.max(1);
        let full = self.layout(text, style, Some(max_width));
        if full.line_count() <= max_lines {
            return full;
        }
        let boundaries: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
        let (mut fits, mut too_long) = (0, boundaries.len());
        while too_long - fits > 1 {
            let middle = (fits + too_long) / 2;
            let candidate = format!("{}{ELLIPSIS}", text[..boundaries[middle]].trim_end());
            if self.layout(&candidate, style, Some(max_width)).line_count() <= max_lines {
                fits = middle;
            } else {
                too_long = middle;
            }
        }
        let prefix = &text[..boundaries[fits]];
        let cut = format!("{}{ELLIPSIS}", prefix.trim_end());
        self.layout(&cut, style, Some(max_width))
    }

    /// Draws glyphs using the scene's scale; `origin` is in logical pixels.
    pub fn draw(&mut self, scene: &mut Scene, layout: &TextLayout, origin: Point, color: Color) {
        let scale = scene.scale();
        for (glyph, baseline) in layout.glyphs.iter() {
            let physical = glyph.physical((origin.x * scale, (origin.y + baseline) * scale), scale);
            if let Some(image) = self.glyph(physical.cache_key) {
                scene.push(Command::Mask {
                    x: physical.x + image.left,
                    y: physical.y - image.top,
                    mask: image.mask.clone(),
                    color,
                });
            }
        }
    }

    fn glyph(&mut self, key: CacheKey) -> Option<&GlyphImage> {
        self.glyph_clock += 1;
        let used = self.glyph_clock;
        if self.glyphs.len() >= MAX_GLYPH_IMAGES && !self.glyphs.contains_key(&key) {
            let mut uses: Vec<u64> = self.glyphs.values().map(|slot| slot.used).collect();
            let quarter = uses.len() / 4;
            let oldest = *uses.select_nth_unstable(quarter - 1).1;
            let before = self.glyphs.len();
            self.glyphs.retain(|_, slot| slot.used > oldest);
            self.stats.glyph_evictions += (before - self.glyphs.len()) as u64;
        }
        let slot = self.glyphs.entry(key).or_insert_with(|| GlyphSlot {
            used,
            image: rasterize_glyph(&mut self.rasterizer, &mut self.fonts, key),
        });
        slot.used = used;
        slot.image.as_ref()
    }
}

fn blanked(c: char) -> char {
    match c {
        '\u{1c}'..='\u{1e}' => ' ',
        '\u{85}' => '\u{a0}',
        '\u{2029}' => '\u{2003}',
        _ => c,
    }
}

fn normalised(style: TextStyle, max_width: Option<f32>) -> (TextStyle, Option<f32>) {
    let metric = |value: f32| match value.is_nan() {
        true => MIN_METRIC,
        false => value.clamp(MIN_METRIC, MAX_METRIC),
    };
    let style = TextStyle {
        size: metric(style.size),
        line_height: metric(style.line_height),
        ..style
    };
    let width = max_width.filter(|width| *width < MAX_WIDTH);
    (
        style,
        width.map(|width| if width > 0.0 { width } else { 0.0 }),
    )
}

fn rasterize_glyph(
    rasterizer: &mut SwashCache,
    fonts: &mut FontSystem,
    key: CacheKey,
) -> Option<GlyphImage> {
    let image = rasterizer.get_image_uncached(fonts, key)?;
    let (width, height) = (image.placement.width, image.placement.height);
    let coverage = match image.content {
        SwashContent::Mask => image.data,
        SwashContent::SubpixelMask => image
            .data
            .chunks_exact(4)
            .map(|rgba| ((u16::from(rgba[0]) + u16::from(rgba[1]) + u16::from(rgba[2])) / 3) as u8)
            .collect(),
        SwashContent::Color => image.data.chunks_exact(4).map(|rgba| rgba[3]).collect(),
    };
    Some(GlyphImage {
        left: image.placement.left,
        top: image.placement.top,
        mask: Arc::new(Mask::new(width, height, coverage)?),
    })
}
