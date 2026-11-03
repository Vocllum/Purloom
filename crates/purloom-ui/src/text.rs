use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::{
    fontdb, Attrs, Buffer, CacheKey, Family, FeatureTag, FontFeatures, FontSystem, LayoutGlyph,
    Metrics, Shaping, SwashCache, SwashContent, Wrap,
};
use purloom_gfx::{Color, Command, Mask, Point, Scene};

const UI_FAMILY: &str = "Geist";
const MONO_FAMILY: &str = "Geist Mono";
const ELLIPSIS: char = '\u{2026}';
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
    glyphs: Vec<(LayoutGlyph, f32)>,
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

    /// Glyphs that no loaded font could supply.
    pub fn missing_glyphs(&self) -> usize {
        self.missing
    }

    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }
}

struct GlyphImage {
    left: i32,
    top: i32,
    mask: Arc<Mask>,
}

pub struct TextSystem {
    fonts: FontSystem,
    rasterizer: SwashCache,
    glyphs: HashMap<CacheKey, Option<GlyphImage>>,
}

impl TextSystem {
    /// Only the bundled Geist faces, so layout and pixels are identical on every machine.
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
        }
    }

    pub fn layout(&mut self, text: &str, style: TextStyle, max_width: Option<f32>) -> TextLayout {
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
            glyphs: Vec::new(),
        };
        for run in buffer.layout_runs() {
            layout.width = layout.width.max(run.line_w);
            layout.height = layout.height.max(run.line_top + run.line_height);
            layout.lines += 1;
            for glyph in run.glyphs {
                if glyph.glyph_id == 0 {
                    layout.missing += 1;
                }
                layout.glyphs.push((glyph.clone(), run.line_y));
            }
        }
        layout
    }

    /// Single line that fits `max_width`, cut at a character boundary and ended with an ellipsis.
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

    /// Rasterizes glyphs at the scene's scale so text stays sharp on high-DPI displays.
    pub fn draw(&mut self, scene: &mut Scene, layout: &TextLayout, origin: Point, color: Color) {
        let scale = scene.scale();
        for (glyph, baseline) in &layout.glyphs {
            let physical = glyph.physical((origin.x * scale, (origin.y + baseline) * scale), scale);
            let image = self.glyphs.entry(physical.cache_key).or_insert_with(|| {
                rasterize_glyph(&mut self.rasterizer, &mut self.fonts, physical.cache_key)
            });
            if let Some(image) = image {
                scene.push(Command::Mask {
                    x: physical.x + image.left,
                    y: physical.y - image.top,
                    mask: image.mask.clone(),
                    color,
                });
            }
        }
    }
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
