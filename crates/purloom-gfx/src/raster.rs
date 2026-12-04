use std::fmt;

use tiny_skia::{
    FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Mask as ClipMask,
    Paint, Path, PathBuilder, Pattern, Pixmap, PixmapPaint, PixmapRef, PremultipliedColorU8,
    RadialGradient, SpreadMode, Stroke, StrokeDash, Transform,
};

use crate::{
    Backdrop, Bitmap, Color, Command, DeviceDamage, IRect, ImageFilter, ImageFit, LineCapStyle,
    LineJoinStyle, Mask, PathData, PathVerb, Point, Rect, RibbonPoint, Scene, StrokeStyle,
};

const QUARTER_CIRCLE_HANDLE: f32 = 0.552_284_8;
const MAX_DECODED_PIXELS: u64 = 1 << 24;
const MAX_DECODED_DIM: u32 = 4096;
const MAX_BLUR_RADIUS_PX: f32 = 96.0;

fn claimed_pixels(png: &[u8]) -> Option<u64> {
    let be = |at: usize| -> Option<u32> {
        let field: [u8; 4] = png.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(field))
    };
    Some(u64::from(be(16)?) * u64::from(be(20)?))
}

#[derive(Debug)]
pub enum RasterError {
    Size,
    Encode(String),
    Decode(String),
    Backend(String),
}

impl fmt::Display for RasterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size => f.write_str("image width and height must be positive"),
            Self::Encode(reason) => write!(f, "PNG encoding failed: {reason}"),
            Self::Decode(reason) => write!(f, "PNG decoding failed: {reason}"),
            Self::Backend(reason) => write!(f, "graphics backend failed: {reason}"),
        }
    }
}

impl std::error::Error for RasterError {}

#[derive(Clone)]
pub struct Image {
    pixmap: Pixmap,
}

impl Image {
    pub(crate) fn from_pixmap(pixmap: Pixmap) -> Self {
        Self { pixmap }
    }

    pub(crate) fn into_pixmap(self) -> Pixmap {
        self.pixmap
    }

    pub(crate) fn pixmap(&self) -> &Pixmap {
        &self.pixmap
    }

    pub(crate) fn pixmap_mut(&mut self) -> &mut Pixmap {
        &mut self.pixmap
    }

    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }

    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }

    /// Raw premultiplied RGBA8 pixel bytes, row-major.
    pub fn as_raw_premul(&self) -> &[u8] {
        self.pixmap.data()
    }

    /// True when both images have identical dimensions and identical premultiplied RGBA bytes.
    pub fn pixels_equal(&self, other: &Self) -> bool {
        self.width() == other.width()
            && self.height() == other.height()
            && self.pixmap.data() == other.pixmap.data()
    }

    /// Straight-alpha RGBA, or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        let color = self.pixmap.pixel(x, y)?.demultiply();
        Some([color.red(), color.green(), color.blue(), color.alpha()])
    }

    /// Writes `0x00RRGGBB` words row by row, the layout window surfaces such as softbuffer expect.
    pub fn write_xrgb(&self, out: &mut [u32]) {
        for (word, pixel) in out.iter_mut().zip(self.pixmap.pixels()) {
            let color = pixel.demultiply();
            *word = (u32::from(color.red()) << 16)
                | (u32::from(color.green()) << 8)
                | u32::from(color.blue());
        }
    }

    /// Writes `0x00RRGGBB` words only for pixels inside `damage` into a destination buffer whose
    /// row pitch is `stride` words.
    pub fn write_xrgb_dirty(&self, damage: &DeviceDamage, out: &mut [u32], stride: usize) {
        if stride == 0 || damage.is_empty() {
            return;
        }
        let width = self.width();
        let height = self.height();
        let src_stride = width as usize;
        let pixels = self.pixmap.pixels();
        for rect in damage.rects() {
            let clipped = rect.clamp_to_size(width, height);
            if clipped.is_empty() {
                continue;
            }
            let x0 = clipped.x as usize;
            let x1 = (x0 + clipped.width as usize).min(stride);
            if x0 >= x1 {
                continue;
            }
            let y0 = clipped.y as usize;
            let y1 = y0 + clipped.height as usize;
            for y in y0..y1 {
                let Some(row_base) = y.checked_mul(stride) else {
                    break;
                };
                let Some(dst_start) = row_base.checked_add(x0) else {
                    break;
                };
                if dst_start >= out.len() {
                    break;
                }
                let dst_end = row_base.saturating_add(x1).min(out.len());
                let count = dst_end.saturating_sub(dst_start);
                if count == 0 {
                    continue;
                }
                let src_start = y * src_stride + x0;
                let src_slice = &pixels[src_start..src_start + count];
                let dst_slice = &mut out[dst_start..dst_start + count];
                for (word, pixel) in dst_slice.iter_mut().zip(src_slice) {
                    let color = pixel.demultiply();
                    *word = (u32::from(color.red()) << 16)
                        | (u32::from(color.green()) << 8)
                        | u32::from(color.blue());
                }
            }
        }
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, RasterError> {
        self.pixmap
            .encode_png()
            .map_err(|error| RasterError::Encode(error.to_string()))
    }

    /// 8-bit PNG of at most 2^24 pixels; opaque pixels round-trip exactly, translucent ones within premultiplication rounding.
    pub fn decode_png(bytes: &[u8]) -> Result<Self, RasterError> {
        if let Some(pixels) = claimed_pixels(bytes) {
            if pixels > MAX_DECODED_PIXELS {
                return Err(RasterError::Decode(
                    "the header claims more than 16777216 pixels".to_owned(),
                ));
            }
        }
        let pixmap =
            Pixmap::decode_png(bytes).map_err(|error| RasterError::Decode(error.to_string()))?;
        if pixmap.width() > MAX_DECODED_DIM || pixmap.height() > MAX_DECODED_DIM {
            return Err(RasterError::Decode(format!(
                "PNG dimensions {}x{} exceed {}x{} limit",
                pixmap.width(),
                pixmap.height(),
                MAX_DECODED_DIM,
                MAX_DECODED_DIM
            )));
        }
        Ok(Self { pixmap })
    }

    /// Decodes a PNG or WebP image (<= 4096x4096, <= 16,777,216 pixels) into premultiplied RGBA8.
    pub fn decode_png_or_webp(bytes: &[u8]) -> Result<Self, RasterError> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Self::decode_png(bytes);
        }
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes))
                .map_err(|e| RasterError::Decode(format!("WebP decode failed: {e}")))?;
            let (w, h) = decoder.dimensions();
            if w == 0 || h == 0 || w > MAX_DECODED_DIM || h > MAX_DECODED_DIM {
                return Err(RasterError::Decode(format!(
                    "WebP dimensions {w}x{h} exceed 1..={MAX_DECODED_DIM} limit"
                )));
            }
            let total_px = u64::from(w) * u64::from(h);
            if total_px > MAX_DECODED_PIXELS {
                return Err(RasterError::Decode(
                    "WebP claims more than 16777216 pixels".to_owned(),
                ));
            }
            let has_alpha = decoder.has_alpha();
            let channels = if has_alpha { 4usize } else { 3usize };
            let buf_len = usize::try_from(total_px * channels as u64)
                .map_err(|_| RasterError::Decode("WebP buffer overflow".to_owned()))?;
            let mut raw = vec![0u8; buf_len];
            decoder
                .read_image(&mut raw)
                .map_err(|e| RasterError::Decode(format!("WebP decode failed: {e}")))?;
            let mut premul = Vec::with_capacity(raw.len() / channels * 4);
            if has_alpha {
                for px in raw.chunks_exact(4) {
                    let a = u16::from(px[3]);
                    let r = ((u16::from(px[0]) * a + 127) / 255) as u8;
                    let g = ((u16::from(px[1]) * a + 127) / 255) as u8;
                    let b = ((u16::from(px[2]) * a + 127) / 255) as u8;
                    premul.extend_from_slice(&[r, g, b, px[3]]);
                }
            } else {
                for px in raw.chunks_exact(3) {
                    premul.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            let size = tiny_skia::IntSize::from_wh(w, h).ok_or(RasterError::Size)?;
            let pixmap = Pixmap::from_vec(premul, size).ok_or(RasterError::Size)?;
            return Ok(Self { pixmap });
        }
        Err(RasterError::Decode(
            "unsupported image format (expected PNG or WebP)".to_owned(),
        ))
    }

    pub fn into_bitmap(self) -> Option<Bitmap> {
        let w = self.pixmap.width();
        let h = self.pixmap.height();
        Bitmap::new(w, h, self.pixmap.take())
    }
}

pub fn rasterize(scene: &Scene) -> Result<Image, RasterError> {
    let mut pixmap = Pixmap::new(scene.width(), scene.height()).ok_or(RasterError::Size)?;
    pixmap.fill(skia_color(scene.background()));
    let mut painter = Painter::new(pixmap, scene.scale(), (0, 0), None, None, true);
    painter.draw_commands(scene.commands());
    Ok(Image {
        pixmap: painter.finish(),
    })
}

/// Paints `commands` onto a reusable `Pixmap` starting from its current contents, optionally
/// restricted to `root_device_clip`.
pub(crate) fn paint_commands_into_pixmap(
    pixmap: Pixmap,
    scale: f32,
    commands: &[Command],
    root_device_clip: Option<IRect>,
    backdrop_blur_enabled: bool,
) -> Pixmap {
    let mut painter = Painter::new(
        pixmap,
        scale,
        (0, 0),
        None,
        root_device_clip,
        backdrop_blur_enabled,
    );
    painter.draw_commands(commands);
    painter.finish()
}

/// Rasterizes a retained layer into a transparent-backed surface aligned to `dev_rect`, preserving
/// exact logical-to-device pixel alignment with the full viewport.
pub(crate) fn rasterize_layer_commands(
    bounds: Rect,
    dev_rect: IRect,
    scale: f32,
    commands: &[Command],
    backdrop_blur_enabled: bool,
    recycled: Option<Image>,
) -> Result<Image, RasterError> {
    let mut pixmap = match recycled {
        Some(image) if image.width() == dev_rect.width && image.height() == dev_rect.height => {
            let mut pixmap = image.into_pixmap();
            pixmap.data_mut().fill(0);
            pixmap
        }
        _ => Pixmap::new(dev_rect.width, dev_rect.height).ok_or(RasterError::Size)?,
    };
    let scale = sanitize_scale(scale);
    let base_logical_clip = Some(bounds);
    let mut painter = Painter::new(
        pixmap,
        scale,
        (dev_rect.x, dev_rect.y),
        base_logical_clip,
        None,
        backdrop_blur_enabled,
    );
    painter.draw_commands(commands);
    pixmap = painter.finish();
    Ok(Image::from_pixmap(pixmap))
}

/// Clones `static_image` and paints `commands` on top at `scale`.
pub(crate) fn composite_commands_onto(
    static_image: &Image,
    scale: f32,
    commands: &[Command],
) -> Result<Image, RasterError> {
    if static_image.width() == 0 || static_image.height() == 0 {
        return Err(RasterError::Size);
    }
    let pixmap = paint_commands_into_pixmap(
        static_image.pixmap().clone(),
        sanitize_scale(scale),
        commands,
        None,
        true,
    );
    Ok(Image::from_pixmap(pixmap))
}

/// Fills an integer device rectangle in `pixmap` with `color`.
pub(crate) fn fill_device_rect(pixmap: &mut Pixmap, rect: IRect, color: Color) {
    let clipped = rect.clamp_to_size(pixmap.width(), pixmap.height());
    if clipped.is_empty() {
        return;
    }
    let premul = skia_color(color).premultiply().to_color_u8();
    let stride = pixmap.width() as usize;
    let pixels = pixmap.pixels_mut();
    let x0 = clipped.x as usize;
    let x1 = x0 + clipped.width as usize;
    let y0 = clipped.y as usize;
    let y1 = y0 + clipped.height as usize;
    for y in y0..y1 {
        let row = &mut pixels[y * stride + x0..y * stride + x1];
        row.fill(premul);
    }
}

/// Copies pixels inside `rect` from `src` into `dst` (both must have identical dimensions).
pub(crate) fn copy_device_rect(src: &Pixmap, dst: &mut Pixmap, rect: IRect) {
    debug_assert_eq!(src.width(), dst.width());
    debug_assert_eq!(src.height(), dst.height());
    let clipped = rect.clamp_to_size(dst.width(), dst.height());
    if clipped.is_empty() {
        return;
    }
    let stride = dst.width() as usize;
    let src_pixels = src.pixels();
    let dst_pixels = dst.pixels_mut();
    let x0 = clipped.x as usize;
    let x1 = x0 + clipped.width as usize;
    let y0 = clipped.y as usize;
    let y1 = y0 + clipped.height as usize;
    for y in y0..y1 {
        let start = y * stride + x0;
        let end = y * stride + x1;
        dst_pixels[start..end].copy_from_slice(&src_pixels[start..end]);
    }
}

/// Alpha-composites a device-aligned layer `Pixmap` (`layer_rect`) onto `dst`, restricted to
/// `clip_rect` (`SourceOver` in premultiplied RGBA8).
pub(crate) fn composite_layer_pixmap_clipped(
    layer: &Pixmap,
    layer_rect: IRect,
    dst: &mut Pixmap,
    clip_rect: IRect,
) {
    let overlap = layer_rect
        .intersect(clip_rect)
        .clamp_to_size(dst.width(), dst.height());
    if overlap.is_empty() {
        return;
    }
    let dst_stride = dst.width() as usize;
    let src_stride = layer.width() as usize;
    let src_pixels = layer.pixels();
    let dst_pixels = dst.pixels_mut();
    let x0 = overlap.x as usize;
    let x1 = x0 + overlap.width as usize;
    let y0 = overlap.y as usize;
    let y1 = y0 + overlap.height as usize;
    let src_ox = (i64::from(overlap.x) - i64::from(layer_rect.x)) as usize;
    let src_oy = (i64::from(overlap.y) - i64::from(layer_rect.y)) as usize;
    if src_ox + (x1 - x0) > src_stride || src_oy + (y1 - y0) > layer.height() as usize {
        return;
    }

    for (row_offset, dy) in (y0..y1).enumerate() {
        let sy = src_oy + row_offset;
        let src_row = &src_pixels[sy * src_stride + src_ox..sy * src_stride + src_ox + (x1 - x0)];
        let dst_row = &mut dst_pixels[dy * dst_stride + x0..dy * dst_stride + x1];
        for (dst_px, &src_px) in dst_row.iter_mut().zip(src_row) {
            let sa = src_px.alpha();
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                *dst_px = src_px;
            } else {
                *dst_px = blend_source_over(src_px, *dst_px);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ClipEntry {
    rect: Rect,
    radius: f32,
}

enum SavedLayer {
    Passthrough,
    Discard,
    Isolated {
        parent_pixmap: Pixmap,
        parent_origin: (i32, i32),
        parent_clips: Vec<ClipEntry>,
        parent_base_clip: Option<Rect>,
        parent_root_clip: Option<IRect>,
        parent_clip_mask: Option<ClipMask>,
        parent_clip_active: bool,
        opacity: f32,
        dev_origin: (i32, i32),
    },
}

struct Painter {
    pixmap: Pixmap,
    scale: f32,
    origin: (i32, i32),
    transform: Transform,
    clips: Vec<ClipEntry>,
    base_logical_clip: Option<Rect>,
    root_device_clip: Option<IRect>,
    clip_mask_buf: Option<ClipMask>,
    clip_active: bool,
    backdrop_blur_enabled: bool,
    layers: Vec<SavedLayer>,
    discard_depth: usize,
}

impl Painter {
    fn new(
        pixmap: Pixmap,
        scale: f32,
        origin: (i32, i32),
        base_logical_clip: Option<Rect>,
        root_device_clip: Option<IRect>,
        backdrop_blur_enabled: bool,
    ) -> Self {
        let scale = sanitize_scale(scale);
        let transform = Self::build_transform(scale, origin);
        let mut painter = Self {
            pixmap,
            scale,
            origin,
            transform,
            clips: Vec::new(),
            base_logical_clip,
            root_device_clip,
            clip_mask_buf: None,
            clip_active: false,
            backdrop_blur_enabled,
            layers: Vec::new(),
            discard_depth: 0,
        };
        painter.update_clip_mask();
        painter
    }

    fn build_transform(scale: f32, origin: (i32, i32)) -> Transform {
        if origin == (0, 0) {
            Transform::from_scale(scale, scale)
        } else {
            Transform::from_scale(scale, scale)
                .post_translate(-(origin.0 as f32), -(origin.1 as f32))
        }
    }

    fn draw_commands(&mut self, commands: &[Command]) {
        for command in commands {
            self.draw(command);
        }
    }

    fn finish(mut self) -> Pixmap {
        while !self.layers.is_empty() {
            self.pop_layer();
        }
        self.pixmap
    }

    fn active_clip_mask(&self) -> Option<&ClipMask> {
        self.clip_active
            .then_some(self.clip_mask_buf.as_ref())
            .flatten()
    }

    fn active_cull_rect(&self) -> Rect {
        let mut rect = Rect::new(
            self.origin.0 as f32 / self.scale,
            self.origin.1 as f32 / self.scale,
            self.pixmap.width() as f32 / self.scale,
            self.pixmap.height() as f32 / self.scale,
        );
        if let Some(root) = self.root_device_clip {
            let root_logical = Rect::new(
                (i64::from(root.x) + i64::from(self.origin.0)) as f32 / self.scale,
                (i64::from(root.y) + i64::from(self.origin.1)) as f32 / self.scale,
                root.width as f32 / self.scale,
                root.height as f32 / self.scale,
            );
            rect = rect.clamp_to(root_logical);
        }
        if let Some(base) = self.base_logical_clip {
            rect = rect.clamp_to(base);
        }
        for entry in &self.clips {
            rect = rect.clamp_to(entry.rect);
        }
        if rect.is_empty() {
            Rect::ZERO
        } else {
            rect.inflate(2.0 / self.scale.max(1e-6))
        }
    }

    fn should_cull(&self, command: &Command) -> bool {
        let Some(bounds) = command.bounds(self.scale) else {
            return false;
        };
        let cull = self.active_cull_rect();
        if cull.is_empty() {
            return true;
        }
        !bounds.overlaps_or_touches(cull)
    }

    fn draw(&mut self, command: &Command) {
        match command {
            Command::PushLayer {
                bounds,
                opacity,
                backdrop,
            } => {
                self.push_layer(*bounds, *opacity, *backdrop);
                return;
            }
            Command::PopLayer => {
                self.pop_layer();
                return;
            }
            _ => {}
        }

        if self.discard_depth > 0 {
            return;
        }

        match command {
            Command::PushClip(rect) => {
                let clip = match self.clips.last() {
                    Some(outer) => outer.rect.intersect(*rect),
                    None => *rect,
                };
                self.clips.push(ClipEntry {
                    rect: clip,
                    radius: 0.0,
                });
                self.update_clip_mask();
                return;
            }
            Command::PushRoundedClip { rect, radius } => {
                let clip = match self.clips.last() {
                    Some(outer) => outer.rect.intersect(*rect),
                    None => *rect,
                };
                self.clips.push(ClipEntry {
                    rect: clip,
                    radius: if radius.is_finite() {
                        radius.max(0.0)
                    } else {
                        0.0
                    },
                });
                self.update_clip_mask();
                return;
            }
            Command::PopClip => {
                if self.clips.pop().is_some() {
                    self.update_clip_mask();
                }
                return;
            }
            _ => {}
        }

        if self.should_cull(command) {
            return;
        }

        match command {
            Command::Rect {
                rect,
                radius,
                color,
            } => self.fill(rounded_rect(*rect, *radius), &paint(*color)),
            Command::Outline {
                rect,
                radius,
                width,
                color,
            } => self.outline(*rect, *radius, *width, *color),
            Command::Gradient {
                rect,
                radius,
                top,
                bottom,
            } => self.gradient(*rect, *radius, *top, *bottom),
            Command::Line {
                from,
                to,
                width,
                color,
            } => {
                let mut builder = PathBuilder::new();
                builder.move_to(from.x, from.y);
                builder.line_to(to.x, to.y);
                self.stroke(builder.finish(), *width, LineCap::Round, *color);
            }
            Command::Circle {
                center,
                radius,
                color,
            } => {
                let mut builder = PathBuilder::new();
                push_circle(&mut builder, *center, *radius);
                self.fill(builder.finish(), &paint(*color));
            }
            Command::Arc {
                center,
                radius,
                start,
                sweep,
                width,
                color,
            } => self.stroke(
                arc(*center, *radius, *start, *sweep),
                *width,
                LineCap::Butt,
                *color,
            ),
            Command::Ribbon { points, color } => self.fill(ribbon(points), &paint(*color)),
            Command::Polygon { points, color } => self.fill(polygon(points), &paint(*color)),
            Command::Mask { x, y, mask, color } => self.mask(*x, *y, mask, *color),
            Command::Tile { rect, mask, color } => self.tile(*rect, mask, *color),
            Command::Shadow {
                rect,
                radius,
                blur,
                spread,
                offset,
                color,
            } => self.shadow(*rect, *radius, *blur, *spread, *offset, *color),
            Command::LinearGradient {
                rect,
                radius,
                from,
                to,
                stops,
            } => self.linear_gradient(*rect, *radius, *from, *to, stops),
            Command::Path { path, fill, stroke } => {
                self.draw_path(path, *fill, stroke.as_ref());
            }
            Command::Image {
                rect,
                image,
                filter,
            } => self.draw_image(*rect, image, *filter),
            Command::ImageStyled {
                rect,
                image,
                fit,
                radii,
                tint,
            } => self.draw_image_styled(*rect, image, *fit, *radii, *tint),
            Command::InnerShadow {
                rect,
                radius,
                blur,
                spread,
                offset,
                color,
            } => self.inner_shadow(*rect, *radius, *blur, *spread, *offset, *color),
            Command::RoundedRect {
                rect,
                radii,
                fill,
                border_width,
                border_color,
            } => {
                if fill.a > 0.0 {
                    self.fill(rounded_rect_per_corner(*rect, *radii), &paint(*fill));
                }
                if *border_width > 0.0 && border_color.a > 0.0 {
                    self.outline_per_corner(*rect, *radii, *border_width, *border_color);
                }
            }
            Command::BackdropShader {
                rect,
                radius,
                variant,
                time_sec,
                primary,
                secondary,
            } => self.backdrop_shader(*rect, *radius, *variant, *time_sec, *primary, *secondary),
            Command::BrushedMetal {
                rect,
                radius,
                base,
                tint,
                chamfer_light,
                chamfer_shade,
                grain_strength,
            } => self.brushed_metal(
                *rect,
                *radius,
                *base,
                *tint,
                *chamfer_light,
                *chamfer_shade,
                *grain_strength,
            ),
            Command::CeramicCap {
                rect,
                radii,
                base,
                highlight,
                rim_light,
                rim_shade,
                gloss,
                warmth,
            } => self.ceramic_cap(
                *rect, *radii, *base, *highlight, *rim_light, *rim_shade, *gloss, *warmth,
            ),
            Command::ClipSandHeader {
                rect,
                radii,
                base_sand,
                track_color,
                grain_strength,
                shoreline_foam,
            } => self.clip_sand_header(
                *rect,
                *radii,
                *base_sand,
                *track_color,
                *grain_strength,
                *shoreline_foam,
            ),
            Command::ClipSeaGlassBody {
                rect,
                radii,
                track_color,
                glass_tint,
                body_opacity,
                rim_alpha,
            } => self.clip_seaglass_body(
                *rect,
                *radii,
                *track_color,
                *glass_tint,
                *body_opacity,
                *rim_alpha,
            ),
            Command::PushClip(_)
            | Command::PushRoundedClip { .. }
            | Command::PopClip
            | Command::PushLayer { .. }
            | Command::PopLayer => {}
        }
    }

    fn update_clip_mask(&mut self) {
        let has_logical_clip = !self.clips.is_empty() || self.base_logical_clip.is_some();
        let has_root_clip = self.root_device_clip.is_some();
        if !has_logical_clip && !has_root_clip {
            self.clip_active = false;
            return;
        }

        let pw = self.pixmap.width();
        let ph = self.pixmap.height();
        let mask = match self.clip_mask_buf.as_mut() {
            Some(buf) if buf.width() == pw && buf.height() == ph => {
                buf.data_mut().fill(0);
                buf
            }
            _ => {
                self.clip_mask_buf = ClipMask::new(pw, ph);
                let Some(buf) = self.clip_mask_buf.as_mut() else {
                    self.clip_active = false;
                    return;
                };
                buf
            }
        };

        if !has_logical_clip {
            if let Some(root) = self.root_device_clip {
                fill_mask_device_rect(mask, root);
            }
            self.clip_active = true;
            return;
        }

        let any_rounded = self.clips.iter().any(|entry| entry.radius > 0.0);
        if !any_rounded {
            let mut rect = self.base_logical_clip;
            if let Some(last) = self.clips.last() {
                rect = Some(match rect {
                    Some(base) => base.intersect(last.rect),
                    None => last.rect,
                });
            }
            if let Some(rect) = rect {
                if !rect.is_empty() {
                    if let Some(exact_dev) = exact_local_device_rect(rect, self.scale, self.origin)
                    {
                        fill_mask_device_rect(mask, exact_dev);
                    } else if let Some(path) = rounded_rect(rect, 0.0) {
                        mask.fill_path(&path, FillRule::Winding, true, self.transform);
                    }
                }
            }
        } else {
            let mut initialized = false;
            if let Some(base) = self.base_logical_clip {
                if let Some(path) = rounded_rect(base, 0.0) {
                    mask.fill_path(&path, FillRule::Winding, true, self.transform);
                    initialized = true;
                }
            }
            for entry in &self.clips {
                let Some(path) = rounded_rect(entry.rect, entry.radius) else {
                    mask.data_mut().fill(0);
                    break;
                };
                if !initialized {
                    mask.fill_path(&path, FillRule::Winding, true, self.transform);
                    initialized = true;
                } else {
                    mask.intersect_path(&path, FillRule::Winding, true, self.transform);
                }
            }
        }

        if let Some(root) = self.root_device_clip {
            restrict_mask_to_device_rect(mask, root);
        }
        self.clip_active = true;
    }

    fn fill(&mut self, path: Option<Path>, paint: &Paint) {
        if let Some(path) = path {
            let clip_mask = self
                .clip_active
                .then_some(self.clip_mask_buf.as_ref())
                .flatten();
            self.pixmap
                .fill_path(&path, paint, FillRule::Winding, self.transform, clip_mask);
        }
    }

    fn stroke(&mut self, path: Option<Path>, width: f32, line_cap: LineCap, color: Color) {
        if let (Some(path), true) = (path, positive(width)) {
            let stroke = Stroke {
                width,
                line_cap,
                ..Stroke::default()
            };
            let clip_mask = self
                .clip_active
                .then_some(self.clip_mask_buf.as_ref())
                .flatten();
            self.pixmap
                .stroke_path(&path, &paint(color), &stroke, self.transform, clip_mask);
        }
    }

    fn outline(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        self.outline_per_corner(rect, [radius; 4], width, color);
    }

    fn outline_per_corner(&mut self, rect: Rect, radii: [f32; 4], width: f32, color: Color) {
        if !positive(width) {
            return;
        }
        let width = width.min(rect.width / 2.0).min(rect.height / 2.0);
        let half = width / 2.0;
        let inner = Rect::new(
            rect.x + half,
            rect.y + half,
            rect.width - width,
            rect.height - width,
        );
        let path = if positive(inner.width) && positive(inner.height) {
            rounded_rect_per_corner(inner, radii.map(|r| (r - half).max(0.0)))
        } else {
            None
        };
        match path {
            Some(path) => self.stroke(Some(path), width, LineCap::Butt, color),
            None => self.fill(rounded_rect_per_corner(rect, radii), &paint(color)),
        }
    }

    fn inner_shadow(
        &mut self,
        rect: Rect,
        radius: f32,
        blur: f32,
        spread: f32,
        offset: Point,
        color: Color,
    ) {
        if rect.is_empty() || !color.a.is_finite() || color.a <= 0.001 {
            return;
        }
        let Some(path) = rounded_rect(rect, radius) else {
            return;
        };
        let blur = if blur.is_finite() { blur.max(0.0) } else { 0.0 };
        let spread = if spread.is_finite() {
            spread.max(0.0)
        } else {
            0.0
        };
        let oy = if offset.y.is_finite() { offset.y } else { 0.0 };
        if oy < -0.1 {
            let band_h = if blur <= 0.5 {
                1.5_f32.min(rect.height * 0.45)
            } else {
                (blur + spread + (-oy)).min(rect.height * 0.45).max(1.5)
            };
            let y0 = rect.bottom() - band_h;
            let y1 = rect.bottom();
            if let Some(shader) = LinearGradient::new(
                tiny_skia::Point::from_xy(rect.x, y0),
                tiny_skia::Point::from_xy(rect.x, y1),
                vec![
                    GradientStop::new(0.0, skia_color(color.with_alpha(0.0))),
                    GradientStop::new(1.0, skia_color(color)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let p = Paint {
                    shader,
                    anti_alias: true,
                    ..Paint::default()
                };
                self.fill(Some(path), &p);
            }
        } else {
            let (band_h, top_c) = if oy.abs() <= 0.1 {
                (
                    blur.max(2.0).min(rect.height * 0.35),
                    color.with_alpha(color.a * 0.5),
                )
            } else if blur <= 0.5 {
                (1.5_f32.min(rect.height * 0.45), color)
            } else {
                ((blur + spread + oy).min(rect.height * 0.45).max(1.5), color)
            };
            if let Some(shader) = LinearGradient::new(
                tiny_skia::Point::from_xy(rect.x, rect.y),
                tiny_skia::Point::from_xy(rect.x, rect.y + band_h),
                vec![
                    GradientStop::new(0.0, skia_color(top_c)),
                    GradientStop::new(1.0, skia_color(top_c.with_alpha(0.0))),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let p = Paint {
                    shader,
                    anti_alias: true,
                    ..Paint::default()
                };
                self.fill(Some(path), &p);
            }
        }
    }

    fn gradient(&mut self, rect: Rect, radius: f32, top: Color, bottom: Color) {
        let shader = LinearGradient::new(
            tiny_skia::Point::from_xy(rect.x, rect.y),
            tiny_skia::Point::from_xy(rect.x, rect.y + rect.height),
            vec![
                GradientStop::new(0.0, skia_color(top)),
                GradientStop::new(1.0, skia_color(bottom)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        );
        let Some(shader) = shader else {
            return self.fill(rounded_rect(rect, radius), &paint(top));
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        self.fill(rounded_rect(rect, radius), &paint);
    }

    #[allow(clippy::too_many_arguments)]
    fn brushed_metal(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        base: Color,
        tint: Color,
        chamfer_light: Color,
        chamfer_shade: Color,
        grain_strength: f32,
    ) {
        if !positive(rect.width) || !positive(rect.height) || !base.a.is_finite() {
            return;
        }
        let base_a = base.a.clamp(0.0, 1.0);
        if base_a <= 0.001 {
            return;
        }
        if base_a < 0.999 {
            let dev_bounds = rect.inflate(1.0).to_device(self.scale);
            let local_dev = local_device_rect(
                dev_bounds,
                self.origin,
                (self.pixmap.width(), self.pixmap.height()),
            );
            if local_dev.is_empty() {
                return;
            }
            let Some(child_pixmap) = Pixmap::new(local_dev.width, local_dev.height) else {
                return;
            };
            let child_origin = (
                self.origin.0.saturating_add(local_dev.x),
                self.origin.1.saturating_add(local_dev.y),
            );
            let mut sub = Painter::new(
                child_pixmap,
                self.scale,
                child_origin,
                None,
                None,
                self.backdrop_blur_enabled,
            );
            sub.brushed_metal(
                rect,
                radii,
                base.with_alpha(1.0),
                tint,
                chamfer_light,
                chamfer_shade,
                grain_strength,
            );
            let child_pixmap = sub.finish();
            let clip_mask = self
                .clip_active
                .then_some(self.clip_mask_buf.as_ref())
                .flatten();
            let paint = PixmapPaint {
                opacity: base_a,
                ..PixmapPaint::default()
            };
            self.pixmap.draw_pixmap(
                local_dev.x,
                local_dev.y,
                child_pixmap.as_ref(),
                &paint,
                Transform::identity(),
                clip_mask,
            );
            return;
        }
        let metal_base = base
            .mix(tint, 0.22 * tint.a.clamp(0.0, 1.0))
            .with_alpha(1.0);
        let streak = if grain_strength.is_finite() {
            grain_strength.clamp(0.0, 2.0)
        } else {
            0.0
        };
        let hi = metal_base
            .mix(
                Color::rgb(0xFF, 0xFF, 0xFF),
                (0.032 + 0.015 * streak).min(0.15),
            )
            .with_alpha(1.0);
        let lo = metal_base
            .mix(
                Color::rgb(0x00, 0x00, 0x00),
                (0.012 + 0.010 * streak).min(0.12),
            )
            .with_alpha(1.0);
        let path = rounded_rect_per_corner(rect, radii);
        if let Some(shader) = LinearGradient::new(
            tiny_skia::Point::from_xy(rect.x, rect.y),
            tiny_skia::Point::from_xy(rect.x, rect.y + rect.height),
            vec![
                GradientStop::new(0.0, skia_color(hi)),
                GradientStop::new(1.0, skia_color(lo)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let grad_paint = Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            };
            self.fill(path, &grad_paint);
        } else {
            self.fill(path, &paint(metal_base));
        }
        let edge_h = 1.0_f32.min(rect.height);
        if chamfer_light.a > 0.001 && rect.height >= 1.0 {
            let tl_inset = (radii[0].max(0.0) * 0.5).min(rect.width * 0.25);
            let tr_inset = (radii[1].max(0.0) * 0.5).min(rect.width * 0.25);
            let top_strip = Rect::new(
                rect.x + tl_inset,
                rect.y,
                (rect.width - tl_inset - tr_inset).max(0.0),
                edge_h,
            );
            if !top_strip.is_empty() {
                self.fill(rounded_rect(top_strip, 0.0), &paint(chamfer_light));
            }
        }
        if chamfer_shade.a > 0.001 && rect.height >= 2.0 {
            let bl_inset = (radii[3].max(0.0) * 0.5).min(rect.width * 0.25);
            let br_inset = (radii[2].max(0.0) * 0.5).min(rect.width * 0.25);
            let bot_strip = Rect::new(
                rect.x + bl_inset,
                rect.bottom() - edge_h,
                (rect.width - bl_inset - br_inset).max(0.0),
                edge_h,
            );
            if !bot_strip.is_empty() {
                self.fill(rounded_rect(bot_strip, 0.0), &paint(chamfer_shade));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ceramic_cap(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        base: Color,
        highlight: Color,
        rim_light: Color,
        rim_shade: Color,
        gloss: f32,
        warmth: f32,
    ) {
        if !positive(rect.width) || !positive(rect.height) || !base.a.is_finite() {
            return;
        }
        let base_a = base.a.clamp(0.0, 1.0);
        if base_a <= 0.001 {
            return;
        }
        if base_a < 0.999 {
            let dev_bounds = rect.inflate(1.0).to_device(self.scale);
            let local_dev = local_device_rect(
                dev_bounds,
                self.origin,
                (self.pixmap.width(), self.pixmap.height()),
            );
            if local_dev.is_empty() {
                return;
            }
            let Some(child_pixmap) = Pixmap::new(local_dev.width, local_dev.height) else {
                return;
            };
            let child_origin = (
                self.origin.0.saturating_add(local_dev.x),
                self.origin.1.saturating_add(local_dev.y),
            );
            let mut sub = Painter::new(
                child_pixmap,
                self.scale,
                child_origin,
                None,
                None,
                self.backdrop_blur_enabled,
            );
            sub.ceramic_cap(
                rect,
                radii,
                base.with_alpha(1.0),
                highlight,
                rim_light,
                rim_shade,
                gloss,
                warmth,
            );
            let child_pixmap = sub.finish();
            let clip_mask = self
                .clip_active
                .then_some(self.clip_mask_buf.as_ref())
                .flatten();
            let paint = PixmapPaint {
                opacity: base_a,
                ..PixmapPaint::default()
            };
            self.pixmap.draw_pixmap(
                local_dev.x,
                local_dev.y,
                child_pixmap.as_ref(),
                &paint,
                Transform::identity(),
                clip_mask,
            );
            return;
        }

        let warm_hi = crate::scene::apply_ceramic_warmth(highlight, warmth);
        let hi_a = if warm_hi.a.is_finite() {
            warm_hi.a.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let base_opaque = base.with_alpha(1.0);
        let gloss_boost = if gloss.is_finite() {
            (gloss.clamp(1.0, 64.0) / 36.0).clamp(0.0, 0.25)
        } else {
            0.12
        };
        let center_col = base_opaque
            .mix(warm_hi, ((0.60 + gloss_boost * 0.4) * hi_a).clamp(0.0, 1.0))
            .with_alpha(1.0);
        let mid_col = base_opaque
            .mix(warm_hi, (0.34 * hi_a).clamp(0.0, 1.0))
            .with_alpha(1.0);
        let path = rounded_rect_per_corner(rect, radii);
        let focal =
            tiny_skia::Point::from_xy(rect.x + rect.width * 0.36, rect.y + rect.height * 0.28);
        let grad_r = (rect.width.max(rect.height) * 0.78).max(1.0);
        let body_paint = if let Some(shader) = RadialGradient::new(
            focal,
            focal,
            grad_r,
            vec![
                GradientStop::new(0.0, skia_color(center_col)),
                GradientStop::new(0.48, skia_color(mid_col)),
                GradientStop::new(1.0, skia_color(base_opaque)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            }
        } else {
            paint(base_opaque)
        };

        if rect.height < 2.0 {
            if rim_light.a > 0.001 && rect.height >= 1.0 {
                let dev_bounds = rect.inflate(1.0).to_device(self.scale);
                let local_dev = local_device_rect(
                    dev_bounds,
                    self.origin,
                    (self.pixmap.width(), self.pixmap.height()),
                );
                if local_dev.is_empty() {
                    return;
                }
                let Some(child_pixmap) = Pixmap::new(local_dev.width, local_dev.height) else {
                    self.fill(path, &body_paint);
                    return;
                };
                let child_origin = (
                    self.origin.0.saturating_add(local_dev.x),
                    self.origin.1.saturating_add(local_dev.y),
                );
                let mut sub = Painter::new(
                    child_pixmap,
                    self.scale,
                    child_origin,
                    None,
                    None,
                    self.backdrop_blur_enabled,
                );
                sub.fill(path, &body_paint);
                if let Some(mut rim_pixmap) = Pixmap::new(local_dev.width, local_dev.height) {
                    let sub_transform = Self::build_transform(self.scale, child_origin);
                    if let Some(full_rect) = rounded_rect(rect.inflate(1.0), 0.0) {
                        rim_pixmap.fill_path(
                            &full_rect,
                            &paint(rim_light),
                            FillRule::Winding,
                            sub_transform,
                            None,
                        );
                    }
                    let shifted_rect = Rect::new(rect.x, rect.y + 1.0, rect.width, rect.height);
                    if let Some(hole_path) = rounded_rect_per_corner(shifted_rect, radii) {
                        let mut cut_paint = paint(Color::rgb(0xFF, 0xFF, 0xFF));
                        cut_paint.blend_mode = tiny_skia::BlendMode::DestinationOut;
                        rim_pixmap.fill_path(
                            &hole_path,
                            &cut_paint,
                            FillRule::Winding,
                            sub_transform,
                            None,
                        );
                    }
                    sub.pixmap.draw_pixmap(
                        0,
                        0,
                        rim_pixmap.as_ref(),
                        &PixmapPaint {
                            blend_mode: tiny_skia::BlendMode::SourceAtop,
                            ..PixmapPaint::default()
                        },
                        Transform::identity(),
                        None,
                    );
                }
                let child_pixmap = sub.finish();
                let clip_mask = self
                    .clip_active
                    .then_some(self.clip_mask_buf.as_ref())
                    .flatten();
                self.pixmap.draw_pixmap(
                    local_dev.x,
                    local_dev.y,
                    child_pixmap.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    clip_mask,
                );
            } else {
                self.fill(path, &body_paint);
            }
            return;
        }

        self.fill(path, &body_paint);

        if rim_light.a > 0.001 || rim_shade.a > 0.001 {
            let inner = rect.inflate(-0.5);
            let inner_radii = radii.map(|r| (r - 0.5).max(0.0));
            if let (Some(rim_path), Some(shader)) = (
                rounded_rect_per_corner(inner, inner_radii),
                LinearGradient::new(
                    tiny_skia::Point::from_xy(rect.x, rect.y),
                    tiny_skia::Point::from_xy(rect.x, rect.bottom()),
                    vec![
                        GradientStop::new(0.0, skia_color(rim_light)),
                        GradientStop::new(0.32, skia_color(rim_light.with_alpha(0.0))),
                        GradientStop::new(0.68, skia_color(rim_shade.with_alpha(0.0))),
                        GradientStop::new(1.0, skia_color(rim_shade)),
                    ],
                    SpreadMode::Pad,
                    Transform::identity(),
                ),
            ) {
                let stroke = Stroke {
                    width: 1.0,
                    line_cap: LineCap::Butt,
                    ..Stroke::default()
                };
                let rim_paint = Paint {
                    shader,
                    anti_alias: true,
                    ..Paint::default()
                };
                let clip_mask = self
                    .clip_active
                    .then_some(self.clip_mask_buf.as_ref())
                    .flatten();
                self.pixmap
                    .stroke_path(&rim_path, &rim_paint, &stroke, self.transform, clip_mask);
            }
        }
    }

    fn linear_gradient(
        &mut self,
        rect: Rect,
        radius: f32,
        from: Point,
        to: Point,
        stops: &[(f32, Color)],
    ) {
        if stops.is_empty() {
            return;
        }
        if stops.len() == 1 {
            return self.fill(rounded_rect(rect, radius), &paint(stops[0].1));
        }
        let skia_stops: Vec<GradientStop> = stops
            .iter()
            .map(|&(pos, color)| {
                let pos = if pos.is_finite() {
                    pos.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                GradientStop::new(pos, skia_color(color))
            })
            .collect();
        let shader = LinearGradient::new(
            tiny_skia::Point::from_xy(from.x, from.y),
            tiny_skia::Point::from_xy(to.x, to.y),
            skia_stops,
            SpreadMode::Pad,
            Transform::identity(),
        );
        let Some(shader) = shader else {
            return self.fill(rounded_rect(rect, radius), &paint(stops[0].1));
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        self.fill(rounded_rect(rect, radius), &paint);
    }

    fn draw_path(&mut self, data: &PathData, fill: Option<Color>, stroke: Option<&StrokeStyle>) {
        let Some(path) = build_skia_path(data) else {
            return;
        };
        if let Some(color) = fill {
            self.fill(Some(path.clone()), &paint(color));
        }
        if let Some(style) = stroke {
            if positive(style.width) {
                let dash = style.dash.as_ref().and_then(|intervals| {
                    let clean: Vec<f32> = intervals
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite() && *v >= 0.0)
                        .collect();
                    if clean.len() >= 2 && clean.iter().any(|&v| v > 0.0) {
                        StrokeDash::new(clean, 0.0)
                    } else {
                        None
                    }
                });
                let skia_stroke = Stroke {
                    width: style.width,
                    miter_limit: crate::scene::DEFAULT_MITER_LIMIT,
                    line_cap: match style.cap {
                        LineCapStyle::Butt => LineCap::Butt,
                        LineCapStyle::Round => LineCap::Round,
                        LineCapStyle::Square => LineCap::Square,
                    },
                    line_join: match style.join {
                        LineJoinStyle::Miter => LineJoin::Miter,
                        LineJoinStyle::Round => LineJoin::Round,
                        LineJoinStyle::Bevel => LineJoin::Bevel,
                    },
                    dash,
                };
                let clip_mask = self
                    .clip_active
                    .then_some(self.clip_mask_buf.as_ref())
                    .flatten();
                self.pixmap.stroke_path(
                    &path,
                    &paint(style.color),
                    &skia_stroke,
                    self.transform,
                    clip_mask,
                );
            }
        }
    }

    fn draw_image(&mut self, rect: Rect, bitmap: &Bitmap, filter: ImageFilter) {
        if rect.is_empty() {
            return;
        }
        let Some(src) =
            PixmapRef::from_bytes(bitmap.rgba_premul(), bitmap.width(), bitmap.height())
        else {
            return;
        };
        let Some(path) = rounded_rect(rect, 0.0) else {
            return;
        };
        let sx = rect.width / bitmap.width() as f32;
        let sy = rect.height / bitmap.height() as f32;
        let quality = match filter {
            ImageFilter::Nearest => FilterQuality::Nearest,
            ImageFilter::Bilinear => FilterQuality::Bilinear,
        };
        let pattern = Pattern::new(
            src,
            SpreadMode::Pad,
            quality,
            1.0,
            Transform::from_row(sx, 0.0, 0.0, sy, rect.x, rect.y),
        );
        let paint = Paint {
            shader: pattern,
            anti_alias: true,
            ..Paint::default()
        };
        self.fill(Some(path), &paint);
    }

    fn draw_image_styled(
        &mut self,
        rect: Rect,
        bitmap: &Bitmap,
        fit: ImageFit,
        radii: [f32; 4],
        tint: Color,
    ) {
        if rect.is_empty() || tint.a <= 0.001 {
            return;
        }
        let Some(outer_path) = rounded_rect_per_corner(rect, radii) else {
            return;
        };
        let img_w = bitmap.width() as f32;
        let img_h = bitmap.height() as f32;
        if img_w <= 0.0 || img_h <= 0.0 {
            return;
        }

        let tinted_storage: Option<Vec<u8>> = if (tint.r - 1.0).abs() > 1e-4
            || (tint.g - 1.0).abs() > 1e-4
            || (tint.b - 1.0).abs() > 1e-4
            || (tint.a - 1.0).abs() > 1e-4
        {
            let tr = tint.r.clamp(0.0, 1.0);
            let tg = tint.g.clamp(0.0, 1.0);
            let tb = tint.b.clamp(0.0, 1.0);
            let ta = tint.a.clamp(0.0, 1.0);
            let mut out = Vec::with_capacity(bitmap.rgba_premul().len());
            for px in bitmap.rgba_premul().chunks_exact(4) {
                let a = (f32::from(px[3]) * ta).round().clamp(0.0, 255.0) as u8;
                let r = (f32::from(px[0]) * tr * ta)
                    .round()
                    .clamp(0.0, f32::from(a)) as u8;
                let g = (f32::from(px[1]) * tg * ta)
                    .round()
                    .clamp(0.0, f32::from(a)) as u8;
                let b = (f32::from(px[2]) * tb * ta)
                    .round()
                    .clamp(0.0, f32::from(a)) as u8;
                out.extend_from_slice(&[r, g, b, a]);
            }
            Some(out)
        } else {
            None
        };
        let bytes = tinted_storage.as_deref().unwrap_or(bitmap.rgba_premul());
        let Some(src) = PixmapRef::from_bytes(bytes, bitmap.width(), bitmap.height()) else {
            return;
        };

        let (spread, transform, clip_path) = match fit {
            ImageFit::Stretch => (
                SpreadMode::Pad,
                Transform::from_row(
                    rect.width / img_w,
                    0.0,
                    0.0,
                    rect.height / img_h,
                    rect.x,
                    rect.y,
                ),
                outer_path,
            ),
            ImageFit::Contain => {
                let s = (rect.width / img_w).min(rect.height / img_h);
                let dw = img_w * s;
                let dh = img_h * s;
                let dx = rect.x + (rect.width - dw) * 0.5;
                let dy = rect.y + (rect.height - dh) * 0.5;
                let dst = Rect::new(dx, dy, dw, dh);
                let Some(dst_path) = rounded_rect_per_corner(dst, radii) else {
                    return;
                };
                let max_r = radii
                    .iter()
                    .copied()
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .fold(0.0_f32, f32::max);
                if max_r > 0.0 {
                    self.draw(&Command::PushRoundedClip {
                        rect,
                        radius: max_r,
                    });
                }
                let pattern = Pattern::new(
                    src,
                    SpreadMode::Pad,
                    FilterQuality::Bilinear,
                    1.0,
                    Transform::from_row(s, 0.0, 0.0, s, dx, dy),
                );
                let paint = Paint {
                    shader: pattern,
                    anti_alias: true,
                    ..Paint::default()
                };
                self.fill(Some(dst_path), &paint);
                if max_r > 0.0 {
                    self.draw(&Command::PopClip);
                }
                return;
            }
            ImageFit::Cover => {
                let s = (rect.width / img_w).max(rect.height / img_h);
                let dw = img_w * s;
                let dh = img_h * s;
                let dx = rect.x + (rect.width - dw) * 0.5;
                let dy = rect.y + (rect.height - dh) * 0.5;
                (
                    SpreadMode::Pad,
                    Transform::from_row(s, 0.0, 0.0, s, dx, dy),
                    outer_path,
                )
            }
            ImageFit::Tile { tile_w, tile_h } => {
                let tw = if tile_w.is_finite() && tile_w > 0.0 {
                    tile_w
                } else {
                    img_w
                };
                let th = if tile_h.is_finite() && tile_h > 0.0 {
                    tile_h
                } else {
                    img_h
                };
                (
                    SpreadMode::Repeat,
                    Transform::from_row(tw / img_w, 0.0, 0.0, th / img_h, rect.x, rect.y),
                    outer_path,
                )
            }
        };

        let pattern = Pattern::new(src, spread, FilterQuality::Bilinear, 1.0, transform);
        let paint = Paint {
            shader: pattern,
            anti_alias: true,
            ..Paint::default()
        };
        self.fill(Some(clip_path), &paint);
    }

    fn backdrop_shader(
        &mut self,
        rect: Rect,
        radius: f32,
        variant: u32,
        time_sec: f32,
        primary: Color,
        secondary: Color,
    ) {
        if variant != 3 {
            self.gradient(rect, radius, primary, secondary);
            return;
        }
        if rect.is_empty() {
            return;
        }
        let dev = rect.to_device(self.scale);
        let local = local_device_rect(
            dev,
            self.origin,
            (self.pixmap.width(), self.pixmap.height()),
        );
        if local.is_empty() {
            return;
        }
        let rw = dev.width.max(1) as f32;
        let rh = dev.height.max(1) as f32;
        let aspect = rw / rh;
        let phase = if time_sec.is_finite() {
            time_sec * std::f32::consts::FRAC_PI_8
        } else {
            0.0
        };
        let pw = self.pixmap.width() as usize;
        let pixels = self.pixmap.pixels_mut();
        let x0 = local.x as usize;
        let y0 = local.y as usize;
        let x1 = x0 + local.width as usize;
        let y1 = y0 + local.height as usize;
        let ox = i64::from(self.origin.0) - i64::from(dev.x);
        let oy = i64::from(self.origin.1) - i64::from(dev.y);

        for py in y0..y1 {
            let v = ((py as i64 + oy) as f32 / rh).clamp(0.0, 1.0);
            let row = py * pw;
            for px in x0..x1 {
                let u = ((px as i64 + ox) as f32 / rw).clamp(0.0, 1.0);
                let sun_dx = u - 0.18;
                let sun_dy = (v - 0.08) * 1.35;
                let sun_cone = (-(sun_dx * sun_dx + sun_dy * sun_dy) * 2.8).exp();
                let vx = u - 0.5;
                let vy = v - 0.45;
                let edge_v = ((vx * vx + vy * vy) * 1.4).clamp(0.0, 1.0);
                let depth_t = ((v * 0.82 + edge_v * 0.35 - 0.18) / (0.96 - 0.18)).clamp(0.0, 1.0);
                let depth_smooth = depth_t * depth_t * (3.0 - 2.0 * depth_t);

                let mut r = 0.051 + (0.020 - 0.051) * depth_smooth;
                let mut g = 0.314 + (0.106 - 0.314) * depth_smooth;
                let mut b = 0.384 + (0.157 - 0.384) * depth_smooth;
                let l_mix = sun_cone * 0.85;
                r += (0.118 - r) * l_mix;
                g += (0.573 - g) * l_mix;
                b += (0.612 - b) * l_mix;

                let ray_coord =
                    (u * aspect * 1.15 - v * 0.48) * 9.5 + (v * 3.2 - phase * 0.3).sin() * 0.6;
                let ray_band = (0.5 + 0.5 * ray_coord.sin()).powi(3)
                    * (-v * 1.55).exp()
                    * (0.35 + 0.65 * sun_cone);
                r += 0.10 * ray_band * 0.24;
                g += 0.34 * ray_band * 0.24;
                b += 0.36 * ray_band * 0.24;

                let wx = u * aspect * 5.8;
                let wy = v * 5.8;
                let w1 =
                    (wx * 0.85 - wy * 0.42 + phase + (wy * 0.7 - phase * 0.4).sin() * 0.55).sin();
                let w2 = (wx * 1.45 + wy * 0.68 - phase * 0.85 + 1.2).sin();
                let swell = ((w1 * 0.62 + w2 * 0.38) * 0.5 + 0.5).clamp(0.0, 1.0);
                let scatter = swell.powf(1.8) * (0.45 + 0.55 * (1.0 - v)) * 0.32;
                r += (0.173 - r) * scatter;
                g += (0.725 - g) * scatter;
                b += (0.722 - b) * scatter;

                let p1x = wx * 1.15 + phase * 0.35;
                let p1y = wy * 1.15 - phase * 0.22;
                let c1 = (p1x * 1.32 + (p1y * 1.68 + phase * 0.7).sin()).sin()
                    + (p1y * 1.44 - (p1x * 1.18 - phase * 0.55).sin()).cos();
                let f1 = (1.0 - (c1.abs() * 0.55).clamp(0.0, 1.0)).powi(6);
                let caustic_raw = f1 * (-v * 1.25).exp() * (0.38 + 0.62 * sun_cone);
                let caustic = (caustic_raw / (1.0 + caustic_raw * 0.9)) * 0.44;
                r = (r + 0.910 * caustic * (0.94 - r * 0.45)).clamp(0.0, 0.95);
                g = (g + 0.988 * caustic * (0.94 - g * 0.45)).clamp(0.0, 0.95);
                b = (b + 0.984 * caustic * (0.94 - b * 0.45)).clamp(0.0, 0.95);

                if let Some(c) = PremultipliedColorU8::from_rgba(
                    (r * 255.0).round() as u8,
                    (g * 255.0).round() as u8,
                    (b * 255.0).round() as u8,
                    255,
                ) {
                    pixels[row + px] = c;
                }
            }
        }
    }

    fn clip_sand_header(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        base_sand: Color,
        track_color: Color,
        grain_strength: f32,
        shoreline_foam: f32,
    ) {
        if !positive(rect.width) || !positive(rect.height) || base_sand.a <= 0.001 {
            return;
        }
        let blended = base_sand.mix(track_color, 0.17).with_alpha(base_sand.a);
        let top_col = blended.mix(Color::rgb(0xFF, 0xFB, 0xEE), 0.14);
        let bot_col = blended.mix(Color::rgb(0xB8, 0x9F, 0x72), 0.08);
        let path = rounded_rect_per_corner(rect, radii);
        let grad_paint = if let Some(shader) = LinearGradient::new(
            tiny_skia::Point::from_xy(rect.x, rect.y),
            tiny_skia::Point::from_xy(rect.x, rect.bottom()),
            vec![
                GradientStop::new(0.0, skia_color(top_col)),
                GradientStop::new(1.0, skia_color(bot_col)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            }
        } else {
            paint(blended)
        };
        self.fill(path, &grad_paint);

        if grain_strength > 0.01 && rect.width >= 4.0 && rect.height >= 4.0 {
            let step = 3.0;
            let mut y = rect.y + 1.0;
            while y < rect.bottom() - 2.0 {
                let mut x = rect.x + 1.0;
                while x < rect.right() - 1.0 {
                    let h = (((x as u32).wrapping_mul(374_761_393))
                        ^ ((y as u32).wrapping_mul(668_265_263)))
                        & 0xFF;
                    if h > 215 {
                        let dot_col = Color::rgb(0xFF, 0xFA, 0xEC)
                            .with_alpha(0.14 * grain_strength.clamp(0.0, 1.0) * base_sand.a);
                        self.fill(
                            rounded_rect(Rect::new(x, y, 1.0, 1.0), 0.0),
                            &paint(dot_col),
                        );
                    } else if h < 35 {
                        let dot_col = Color::rgb(0x52, 0x42, 0x26)
                            .with_alpha(0.08 * grain_strength.clamp(0.0, 1.0) * base_sand.a);
                        self.fill(
                            rounded_rect(Rect::new(x, y, 1.0, 1.0), 0.0),
                            &paint(dot_col),
                        );
                    }
                    x += step;
                }
                y += step;
            }
        }

        if shoreline_foam > 0.001 && rect.height >= 2.0 {
            let foam = Color::rgb(0xF6, 0xFC, 0xFD)
                .with_alpha((0.52 * shoreline_foam * base_sand.a).clamp(0.0, 1.0));
            let foam_r = Rect::new(rect.x, rect.bottom() - 1.5, rect.width, 1.0);
            self.fill(rounded_rect(foam_r, 0.0), &paint(foam));
        }
    }

    fn clip_seaglass_body(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        track_color: Color,
        glass_tint: Color,
        body_opacity: f32,
        rim_alpha: f32,
    ) {
        if !positive(rect.width) || !positive(rect.height) || track_color.a <= 0.001 {
            return;
        }
        let op = body_opacity.clamp(0.04, 0.75) * track_color.a;
        let glass_rgb = track_color.mix(glass_tint, 0.42);
        let top_col = glass_rgb
            .mix(Color::rgb(0xE8, 0xFA, 0xFC), 0.24)
            .with_alpha(op);
        let bot_col = glass_rgb.with_alpha((op * 0.88).clamp(0.04, 0.75));
        let path = rounded_rect_per_corner(rect, radii);
        let grad_paint = if let Some(shader) = LinearGradient::new(
            tiny_skia::Point::from_xy(rect.x, rect.y),
            tiny_skia::Point::from_xy(rect.right(), rect.bottom()),
            vec![
                GradientStop::new(0.0, skia_color(top_col)),
                GradientStop::new(1.0, skia_color(bot_col)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            }
        } else {
            paint(glass_rgb.with_alpha(op))
        };
        self.fill(path, &grad_paint);

        if rim_alpha > 0.001 {
            let rim = Color::rgb(0xFF, 0xFF, 0xFF)
                .with_alpha((0.46 * rim_alpha * track_color.a).clamp(0.0, 1.0));
            self.outline_per_corner(rect, radii, 1.0, rim);
        }
    }

    fn shadow(
        &mut self,
        rect: Rect,
        radius: f32,
        blur: f32,
        spread: f32,
        offset: Point,
        color: Color,
    ) {
        if rect.is_empty()
            || !offset.x.is_finite()
            || !offset.y.is_finite()
            || !blur.is_finite()
            || !spread.is_finite()
        {
            return;
        }
        let shifted = rect.translate(offset.x, offset.y).inflate(spread);
        if shifted.is_empty() {
            return;
        }
        let blur_px = (blur.max(0.0) * self.scale).min(MAX_BLUR_RADIUS_PX);
        let shadow_radius = if radius.is_finite() {
            (radius + spread).max(0.0)
        } else {
            spread.max(0.0)
        };
        if blur_px < 0.5 {
            self.fill(rounded_rect(shifted, shadow_radius), &paint(color));
            return;
        }
        let pad_px = (blur_px * 3.0).ceil() as i64;
        let base_dev = shifted.to_device(self.scale);
        if base_dev.is_empty() {
            return;
        }
        let shadow_x0 = i64::from(base_dev.x) - pad_px;
        let shadow_y0 = i64::from(base_dev.y) - pad_px;
        let shadow_x1 = base_dev.right() + pad_px;
        let shadow_y1 = base_dev.bottom() + pad_px;

        let origin_x = i64::from(self.origin.0);
        let origin_y = i64::from(self.origin.1);
        let mut vis_x0 = origin_x;
        let mut vis_y0 = origin_y;
        let mut vis_x1 = origin_x + i64::from(self.pixmap.width());
        let mut vis_y1 = origin_y + i64::from(self.pixmap.height());
        if let Some(root) = self.root_device_clip {
            vis_x0 = vis_x0.max(origin_x + i64::from(root.x));
            vis_y0 = vis_y0.max(origin_y + i64::from(root.y));
            vis_x1 = vis_x1.min(origin_x + root.right());
            vis_y1 = vis_y1.min(origin_y + root.bottom());
        }
        if vis_x1 <= vis_x0
            || vis_y1 <= vis_y0
            || shadow_x1 <= vis_x0
            || shadow_x0 >= vis_x1
            || shadow_y1 <= vis_y0
            || shadow_y0 >= vis_y1
        {
            return;
        }

        let mask_x0 = shadow_x0.max(vis_x0 - pad_px);
        let mask_y0 = shadow_y0.max(vis_y0 - pad_px);
        let mask_x1 = shadow_x1.min(vis_x1 + pad_px);
        let mask_y1 = shadow_y1.min(vis_y1 + pad_px);
        if mask_x1 <= mask_x0 || mask_y1 <= mask_y0 {
            return;
        }
        let (Ok(mask_w), Ok(mask_h)) = (
            u32::try_from(mask_x1 - mask_x0),
            u32::try_from(mask_y1 - mask_y0),
        ) else {
            return;
        };
        let Some(mut alpha_mask) = ClipMask::new(mask_w, mask_h) else {
            return;
        };
        let clamped_shifted = clamp_shadow_shape_to_mask(
            shifted,
            shadow_radius,
            (mask_x0, mask_y0, mask_x1, mask_y1),
            self.scale,
        );
        let Some(path) = rounded_rect(clamped_shifted, shadow_radius) else {
            return;
        };
        let local_transform = Transform::from_scale(self.scale, self.scale)
            .post_translate(-(mask_x0 as f32), -(mask_y0 as f32));
        alpha_mask.fill_path(&path, FillRule::Winding, true, local_transform);
        box_blur_alpha_3pass(
            alpha_mask.data_mut(),
            mask_w as usize,
            mask_h as usize,
            blur_px,
        );
        self.blend_coverage_direct(
            mask_x0 - origin_x,
            mask_y0 - origin_y,
            mask_w,
            mask_h,
            alpha_mask.data(),
            color,
        );
    }

    fn push_layer(&mut self, bounds: Rect, opacity: f32, backdrop: Option<Backdrop>) {
        if self.discard_depth > 0 {
            self.discard_depth += 1;
            self.layers.push(SavedLayer::Discard);
            return;
        }
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if opacity <= 0.0 {
            self.discard_depth += 1;
            self.layers.push(SavedLayer::Discard);
            return;
        }
        let dev_bounds = bounds.to_device(self.scale);
        let local_dev = local_device_rect(
            dev_bounds,
            self.origin,
            (self.pixmap.width(), self.pixmap.height()),
        );
        if let Some(Backdrop::Blur { radius }) = backdrop {
            if self.backdrop_blur_enabled && positive(radius) && !local_dev.is_empty() {
                self.apply_backdrop_blur(bounds, radius);
            }
        }
        if opacity >= 1.0 {
            self.layers.push(SavedLayer::Passthrough);
            return;
        }
        if local_dev.is_empty() {
            self.discard_depth += 1;
            self.layers.push(SavedLayer::Discard);
            return;
        }
        let Some(child_pixmap) = Pixmap::new(local_dev.width, local_dev.height) else {
            self.discard_depth += 1;
            self.layers.push(SavedLayer::Discard);
            return;
        };
        let child_origin = (
            self.origin.0.saturating_add(local_dev.x),
            self.origin.1.saturating_add(local_dev.y),
        );
        let parent_pixmap = std::mem::replace(&mut self.pixmap, child_pixmap);
        let parent_origin = std::mem::replace(&mut self.origin, child_origin);
        let parent_clips = std::mem::take(&mut self.clips);
        let parent_base_clip = self.base_logical_clip.take();
        let parent_root_clip = self.root_device_clip.take();
        let parent_clip_mask = self.clip_mask_buf.take();
        let parent_clip_active = std::mem::replace(&mut self.clip_active, false);
        self.transform = Self::build_transform(self.scale, self.origin);
        self.layers.push(SavedLayer::Isolated {
            parent_pixmap,
            parent_origin,
            parent_clips,
            parent_base_clip,
            parent_root_clip,
            parent_clip_mask,
            parent_clip_active,
            opacity,
            dev_origin: (local_dev.x, local_dev.y),
        });
    }

    fn pop_layer(&mut self) {
        let Some(saved) = self.layers.pop() else {
            return;
        };
        match saved {
            SavedLayer::Passthrough => {}
            SavedLayer::Discard => {
                self.discard_depth = self.discard_depth.saturating_sub(1);
            }
            SavedLayer::Isolated {
                parent_pixmap,
                parent_origin,
                parent_clips,
                parent_base_clip,
                parent_root_clip,
                parent_clip_mask,
                parent_clip_active,
                opacity,
                dev_origin,
            } => {
                let child_pixmap = std::mem::replace(&mut self.pixmap, parent_pixmap);
                self.origin = parent_origin;
                self.clips = parent_clips;
                self.base_logical_clip = parent_base_clip;
                self.root_device_clip = parent_root_clip;
                self.clip_mask_buf = parent_clip_mask;
                self.clip_active = parent_clip_active;
                self.transform = Self::build_transform(self.scale, self.origin);
                if opacity > 0.0 {
                    let clip_mask = self
                        .clip_active
                        .then_some(self.clip_mask_buf.as_ref())
                        .flatten();
                    let paint = PixmapPaint {
                        opacity,
                        ..PixmapPaint::default()
                    };
                    self.pixmap.draw_pixmap(
                        dev_origin.0,
                        dev_origin.1,
                        child_pixmap.as_ref(),
                        &paint,
                        Transform::identity(),
                        clip_mask,
                    );
                }
            }
        }
    }

    fn apply_backdrop_blur(&mut self, bounds: Rect, radius: f32) {
        let blur_px = (radius * self.scale).min(MAX_BLUR_RADIUS_PX);
        if blur_px < 0.5 {
            return;
        }
        let dev_bounds = bounds.to_device(self.scale);
        let local = local_device_rect(
            dev_bounds,
            self.origin,
            (self.pixmap.width(), self.pixmap.height()),
        );
        if local.is_empty() {
            return;
        }
        if let Some(root) = self.root_device_clip {
            if local.intersect(root).is_empty() {
                return;
            }
        }
        let rw = local.width as usize;
        let rh = local.height as usize;
        let pw = self.pixmap.width() as usize;
        let mut region = vec![0_u8; rw * rh * 4];
        {
            let data = self.pixmap.data();
            let x0 = local.x as usize;
            let y0 = local.y as usize;
            for row in 0..rh {
                let src_start = ((y0 + row) * pw + x0) * 4;
                let dst_start = row * rw * 4;
                region[dst_start..dst_start + rw * 4]
                    .copy_from_slice(&data[src_start..src_start + rw * 4]);
            }
        }
        box_blur_rgba_3pass(&mut region, rw, rh, blur_px);
        let clip_data = self.active_clip_mask().map(|m| m.data().to_vec());
        let data = self.pixmap.data_mut();
        let x0 = local.x as usize;
        let y0 = local.y as usize;
        for row in 0..rh {
            let py = y0 + row;
            for col in 0..rw {
                let px = x0 + col;
                let cov = clip_data.as_ref().map_or(255_u8, |mask| mask[py * pw + px]);
                if cov == 0 {
                    continue;
                }
                let src_i = (row * rw + col) * 4;
                let dst_i = (py * pw + px) * 4;
                if cov == 255 {
                    data[dst_i..dst_i + 4].copy_from_slice(&region[src_i..src_i + 4]);
                } else {
                    let c = u16::from(cov);
                    let inv = 255 - c;
                    for ch in 0..4 {
                        data[dst_i + ch] = ((u16::from(region[src_i + ch]) * c
                            + u16::from(data[dst_i + ch]) * inv
                            + 127)
                            / 255) as u8;
                    }
                }
            }
        }
    }

    fn tinted(mask: &Mask, color: Color) -> Option<Pixmap> {
        let mut tinted = Pixmap::new(mask.width(), mask.height())?;
        let color = skia_color(color);
        for (pixel, &coverage) in tinted.pixels_mut().iter_mut().zip(mask.coverage()) {
            let alpha = color.alpha() * f32::from(coverage) / 255.0;
            let channel = |value: f32| (value * alpha * 255.0).round() as u8;
            if let Some(premultiplied) = PremultipliedColorU8::from_rgba(
                channel(color.red()),
                channel(color.green()),
                channel(color.blue()),
                (alpha * 255.0).round() as u8,
            ) {
                *pixel = premultiplied;
            }
        }
        Some(tinted)
    }

    fn tile(&mut self, rect: Rect, mask: &Mask, color: Color) {
        let scale = self.scale;
        let ox = self.origin.0 as f32;
        let oy = self.origin.1 as f32;
        let (left, top) = ((rect.x * scale).round() - ox, (rect.y * scale).round() - oy);
        let (right, bottom) = (
            ((rect.x + rect.width) * scale).round() - ox,
            ((rect.y + rect.height) * scale).round() - oy,
        );
        if right <= left || bottom <= top {
            return;
        }
        let Some(area) = tiny_skia::Rect::from_ltrb(left, top, right, bottom) else {
            return;
        };
        let Some(tinted) = Self::tinted(mask, color) else {
            return;
        };
        let paint = Paint {
            shader: Pattern::new(
                tinted.as_ref(),
                SpreadMode::Repeat,
                FilterQuality::Nearest,
                1.0,
                Transform::from_translate(left, top),
            ),
            anti_alias: false,
            ..Paint::default()
        };
        let clip_mask = self
            .clip_active
            .then_some(self.clip_mask_buf.as_ref())
            .flatten();
        self.pixmap
            .fill_rect(area, &paint, Transform::identity(), clip_mask);
    }

    /// Blends glyph coverage directly into `self.pixmap` with zero per-glyph heap allocation.
    fn mask(&mut self, x: i32, y: i32, mask: &Mask, color: Color) {
        self.blend_coverage_direct(
            i64::from(x) - i64::from(self.origin.0),
            i64::from(y) - i64::from(self.origin.1),
            mask.width(),
            mask.height(),
            mask.coverage(),
            color,
        );
    }

    fn blend_coverage_direct(
        &mut self,
        dst_x: i64,
        dst_y: i64,
        mask_w: u32,
        mask_h: u32,
        coverage: &[u8],
        color: Color,
    ) {
        let pw = i64::from(self.pixmap.width());
        let ph = i64::from(self.pixmap.height());
        let mut x0 = dst_x.max(0);
        let mut y0 = dst_y.max(0);
        let mut x1 = dst_x.saturating_add(i64::from(mask_w)).min(pw);
        let mut y1 = dst_y.saturating_add(i64::from(mask_h)).min(ph);
        if let Some(root) = self.root_device_clip {
            x0 = x0.max(i64::from(root.x));
            y0 = y0.max(i64::from(root.y));
            x1 = x1.min(root.right().min(pw));
            y1 = y1.min(root.bottom().min(ph));
        }
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let expected_len = (mask_w as usize).saturating_mul(mask_h as usize);
        if coverage.len() < expected_len {
            return;
        }
        let color = skia_color(color);
        if color.alpha() <= 0.0 {
            return;
        }
        // Luminance-adaptive stem darkening matching `shaders.wgsl` (`mode == 0u`).
        let luma =
            (0.2126 * color.red() + 0.7152 * color.green() + 0.0722 * color.blue()).clamp(0.0, 1.0);
        let gamma = 0.78 + (0.92 - 0.78) * luma;
        let mut cov_lut = [0.0_f32; 256];
        for (i, slot) in cov_lut.iter_mut().enumerate().skip(1) {
            *slot = (i as f32 / 255.0).powf(gamma);
        }
        let pw_usize = self.pixmap.width() as usize;
        let mw_usize = mask_w as usize;
        let clip_data = self
            .clip_active
            .then(|| self.clip_mask_buf.as_ref().map(|mask| mask.data()))
            .flatten();
        let pixels = self.pixmap.pixels_mut();

        for py in y0..y1 {
            let my = (py - dst_y) as usize;
            let py_row = py as usize * pw_usize;
            let my_row = my * mw_usize;
            for px in x0..x1 {
                let mx = (px - dst_x) as usize;
                let cov = coverage[my_row + mx];
                if cov == 0 {
                    continue;
                }
                let clip_cov = clip_data.map_or(255_u8, |data| data[py_row + px as usize]);
                if clip_cov == 0 {
                    continue;
                }
                let darkened = cov_lut[usize::from(cov)];
                let eff_cov = if clip_cov == 255 {
                    darkened
                } else {
                    darkened * (f32::from(clip_cov) / 255.0)
                };
                let alpha = color.alpha() * eff_cov;
                let sa = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                if sa == 0 {
                    continue;
                }
                let sr = ((color.red() * alpha * 255.0).round().clamp(0.0, 255.0) as u8).min(sa);
                let sg = ((color.green() * alpha * 255.0).round().clamp(0.0, 255.0) as u8).min(sa);
                let sb = ((color.blue() * alpha * 255.0).round().clamp(0.0, 255.0) as u8).min(sa);
                let Some(src_px) = PremultipliedColorU8::from_rgba(sr, sg, sb, sa) else {
                    continue;
                };
                let dst_px = &mut pixels[py_row + px as usize];
                if sa == 255 {
                    *dst_px = src_px;
                } else {
                    *dst_px = blend_source_over(src_px, *dst_px);
                }
            }
        }
    }
}

#[inline]
fn blend_source_over(src: PremultipliedColorU8, dst: PremultipliedColorU8) -> PremultipliedColorU8 {
    let sa = src.alpha();
    let inv_sa = 255 - u16::from(sa);
    let mix = |s: u8, d: u8| -> u8 {
        (u16::from(s) + (u16::from(d) * inv_sa + 127) / 255).min(255) as u8
    };
    let out_a = mix(sa, dst.alpha());
    let out_r = mix(src.red(), dst.red()).min(out_a);
    let out_g = mix(src.green(), dst.green()).min(out_a);
    let out_b = mix(src.blue(), dst.blue()).min(out_a);
    PremultipliedColorU8::from_rgba(out_r, out_g, out_b, out_a).unwrap_or(dst)
}

fn fill_mask_device_rect(mask: &mut ClipMask, rect: IRect) {
    let clipped = rect.clamp_to_size(mask.width(), mask.height());
    if clipped.is_empty() {
        return;
    }
    let stride = mask.width() as usize;
    let data = mask.data_mut();
    let x0 = clipped.x as usize;
    let x1 = x0 + clipped.width as usize;
    let y0 = clipped.y as usize;
    let y1 = y0 + clipped.height as usize;
    for y in y0..y1 {
        data[y * stride + x0..y * stride + x1].fill(255);
    }
}

fn restrict_mask_to_device_rect(mask: &mut ClipMask, rect: IRect) {
    let width = mask.width();
    let height = mask.height();
    let clipped = rect.clamp_to_size(width, height);
    let stride = width as usize;
    let data = mask.data_mut();
    if clipped.is_empty() {
        data.fill(0);
        return;
    }
    let x0 = clipped.x as usize;
    let x1 = x0 + clipped.width as usize;
    let y0 = clipped.y as usize;
    let y1 = y0 + clipped.height as usize;
    if y0 > 0 {
        data[..y0 * stride].fill(0);
    }
    if y1 < height as usize {
        data[y1 * stride..].fill(0);
    }
    if x0 > 0 || x1 < stride {
        for y in y0..y1 {
            let row = &mut data[y * stride..(y + 1) * stride];
            if x0 > 0 {
                row[..x0].fill(0);
            }
            if x1 < stride {
                row[x1..].fill(0);
            }
        }
    }
}

fn local_device_rect(dev_bounds: IRect, origin: (i32, i32), size: (u32, u32)) -> IRect {
    if dev_bounds.is_empty() || size.0 == 0 || size.1 == 0 {
        return IRect::ZERO;
    }
    let ox = i64::from(origin.0);
    let oy = i64::from(origin.1);
    let x0 = (i64::from(dev_bounds.x) - ox).max(0);
    let y0 = (i64::from(dev_bounds.y) - oy).max(0);
    let x1 = (dev_bounds.right() - ox).min(i64::from(size.0));
    let y1 = (dev_bounds.bottom() - oy).min(i64::from(size.1));
    if x1 <= x0 || y1 <= y0 {
        return IRect::ZERO;
    }
    IRect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32)
}

fn clamp_shadow_shape_to_mask(
    shifted: Rect,
    radius: f32,
    mask_bounds: (i64, i64, i64, i64),
    scale: f32,
) -> Rect {
    let eff_r = if radius.is_finite() {
        radius.clamp(0.0, shifted.width.min(shifted.height) * 0.5)
    } else {
        0.0
    };
    if eff_r > 16_384.0 {
        return shifted;
    }
    let inv_scale = 1.0 / f64::from(scale.max(1e-6));
    let margin = f64::from(eff_r) * 2.0 + 4.0 * inv_scale;
    let clip_l = (mask_bounds.0 as f64) * inv_scale - margin;
    let clip_t = (mask_bounds.1 as f64) * inv_scale - margin;
    let clip_r = (mask_bounds.2 as f64) * inv_scale + margin;
    let clip_b = (mask_bounds.3 as f64) * inv_scale + margin;

    let l = f64::from(shifted.x).max(clip_l);
    let t = f64::from(shifted.y).max(clip_t);
    let r = (f64::from(shifted.x) + f64::from(shifted.width)).min(clip_r);
    let b = (f64::from(shifted.y) + f64::from(shifted.height)).min(clip_b);
    if !l.is_finite() || !t.is_finite() || !r.is_finite() || !b.is_finite() || r <= l || b <= t {
        return Rect::ZERO;
    }
    Rect::new(l as f32, t as f32, (r - l) as f32, (b - t) as f32)
}

fn exact_local_device_rect(rect: Rect, scale: f32, origin: (i32, i32)) -> Option<IRect> {
    if rect.is_empty() {
        return None;
    }
    let l = f64::from(rect.x) * f64::from(scale) - f64::from(origin.0);
    let t = f64::from(rect.y) * f64::from(scale) - f64::from(origin.1);
    let r = f64::from(rect.right()) * f64::from(scale) - f64::from(origin.0);
    let b = f64::from(rect.bottom()) * f64::from(scale) - f64::from(origin.1);
    let is_int = |v: f64| v.is_finite() && (v - v.round()).abs() <= 1e-4;
    if is_int(l) && is_int(t) && is_int(r) && is_int(b) {
        let to_i32 = |v: f64| v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        Some(IRect::from_ltrb(to_i32(l), to_i32(t), to_i32(r), to_i32(b)))
    } else {
        None
    }
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn box_blur_radii_3pass(sigma: f32) -> [usize; 3] {
    let w_ideal = ((12.0 * sigma * sigma / 3.0) + 1.0).sqrt();
    let mut wl = w_ideal.floor() as usize;
    if wl % 2 == 0 {
        wl = wl.saturating_sub(1);
    }
    wl = wl.max(1);
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - (3 * wl * wl) as f32 - (12 * wl) as f32 - 9.0)
        / (-4.0 * wl as f32 - 4.0);
    let m = m_ideal.round().clamp(0.0, 3.0) as usize;
    let mut out = [0usize; 3];
    for (idx, slot) in out.iter_mut().enumerate() {
        let width = if idx < m { wl } else { wu };
        *slot = width / 2;
    }
    out
}

fn box_blur_alpha_3pass(data: &mut [u8], width: usize, height: usize, sigma: f32) {
    if width == 0 || height == 0 {
        return;
    }
    let radii = box_blur_radii_3pass(sigma);
    let mut scratch = vec![0_u8; width * height];
    for r in radii {
        if r == 0 {
            continue;
        }
        box_blur_alpha_h(data, &mut scratch, width, height, r);
        box_blur_alpha_v(&scratch, data, width, height, r);
    }
}

fn box_blur_alpha_h(src: &[u8], dst: &mut [u8], width: usize, height: usize, radius: usize) {
    let window = (radius * 2 + 1) as u32;
    let half = window / 2;
    for y in 0..height {
        let row = y * width;
        let first = u32::from(src[row]);
        let last = u32::from(src[row + width - 1]);
        let mut acc = first * (radius as u32 + 1);
        for x in 0..radius {
            acc += u32::from(src[row + x.min(width - 1)]);
        }
        for x in 0..width {
            acc += if x + radius < width {
                u32::from(src[row + x + radius])
            } else {
                last
            };
            if x > radius {
                acc -= u32::from(src[row + x - radius - 1]);
            } else {
                acc -= first;
            }
            dst[row + x] = ((acc + half) / window).min(255) as u8;
        }
    }
}

fn box_blur_alpha_v(src: &[u8], dst: &mut [u8], width: usize, height: usize, radius: usize) {
    let window = (radius * 2 + 1) as u32;
    let half = window / 2;
    for x in 0..width {
        let first = u32::from(src[x]);
        let last = u32::from(src[(height - 1) * width + x]);
        let mut acc = first * (radius as u32 + 1);
        for y in 0..radius {
            acc += u32::from(src[y.min(height - 1) * width + x]);
        }
        for y in 0..height {
            acc += if y + radius < height {
                u32::from(src[(y + radius) * width + x])
            } else {
                last
            };
            if y > radius {
                acc -= u32::from(src[(y - radius - 1) * width + x]);
            } else {
                acc -= first;
            }
            dst[y * width + x] = ((acc + half) / window).min(255) as u8;
        }
    }
}

fn box_blur_rgba_3pass(data: &mut [u8], width: usize, height: usize, sigma: f32) {
    if width == 0 || height == 0 {
        return;
    }
    let mut channel = vec![0_u8; width * height];
    for ch in 0..4 {
        for (i, slot) in channel.iter_mut().enumerate() {
            *slot = data[i * 4 + ch];
        }
        box_blur_alpha_3pass(&mut channel, width, height, sigma);
        for (i, &val) in channel.iter().enumerate() {
            data[i * 4 + ch] = val;
        }
    }
    // Enforce premultiplied invariant (r, g, b <= a) after independent channel blurring.
    for px in data.chunks_exact_mut(4) {
        let a = px[3];
        px[0] = px[0].min(a);
        px[1] = px[1].min(a);
        px[2] = px[2].min(a);
    }
}

fn build_skia_path(data: &PathData) -> Option<Path> {
    if data.is_empty() {
        return None;
    }
    let mut builder = PathBuilder::new();
    for &verb in data.verbs() {
        match verb {
            PathVerb::MoveTo(p) => {
                if !p.x.is_finite() || !p.y.is_finite() {
                    return None;
                }
                builder.move_to(p.x, p.y);
            }
            PathVerb::LineTo(p) => {
                if !p.x.is_finite() || !p.y.is_finite() {
                    return None;
                }
                builder.line_to(p.x, p.y);
            }
            PathVerb::QuadTo(c, p) => {
                if !c.x.is_finite() || !c.y.is_finite() || !p.x.is_finite() || !p.y.is_finite() {
                    return None;
                }
                builder.quad_to(c.x, c.y, p.x, p.y);
            }
            PathVerb::CubicTo(c1, c2, p) => {
                if !c1.x.is_finite()
                    || !c1.y.is_finite()
                    || !c2.x.is_finite()
                    || !c2.y.is_finite()
                    || !p.x.is_finite()
                    || !p.y.is_finite()
                {
                    return None;
                }
                builder.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y);
            }
            PathVerb::Close => builder.close(),
        }
    }
    builder.finish()
}

pub(crate) fn skia_color(color: Color) -> tiny_skia::Color {
    let unit = |value: f32| {
        if value.is_nan() {
            0.0
        } else {
            value.clamp(0.0, 1.0)
        }
    };
    tiny_skia::Color::from_rgba(unit(color.r), unit(color.g), unit(color.b), unit(color.a))
        .unwrap_or(tiny_skia::Color::TRANSPARENT)
}

fn paint(color: Color) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(skia_color(color));
    paint
}

fn positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

fn rounded_rect(rect: Rect, radius: f32) -> Option<Path> {
    rounded_rect_per_corner(rect, [radius; 4])
}

fn rounded_rect_per_corner(rect: Rect, radii: [f32; 4]) -> Option<Path> {
    if !positive(rect.width) || !positive(rect.height) {
        return None;
    }
    let max_r = rect.width.min(rect.height) / 2.0;
    let clamp_r = |r: f32| {
        if r.is_finite() {
            r.clamp(0.0, max_r)
        } else {
            0.0
        }
    };
    let [r_tl, r_tr, r_br, r_bl] = [
        clamp_r(radii[0]),
        clamp_r(radii[1]),
        clamp_r(radii[2]),
        clamp_r(radii[3]),
    ];
    let k = 1.0 - QUARTER_CIRCLE_HANDLE;
    let (left, top) = (rect.x, rect.y);
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    let mut builder = PathBuilder::new();
    builder.move_to(left + r_tl, top);
    builder.line_to(right - r_tr, top);
    if r_tr > 0.0 {
        let h = r_tr * k;
        builder.cubic_to(right - h, top, right, top + h, right, top + r_tr);
    }
    builder.line_to(right, bottom - r_br);
    if r_br > 0.0 {
        let h = r_br * k;
        builder.cubic_to(right, bottom - h, right - h, bottom, right - r_br, bottom);
    }
    builder.line_to(left + r_bl, bottom);
    if r_bl > 0.0 {
        let h = r_bl * k;
        builder.cubic_to(left + h, bottom, left, bottom - h, left, bottom - r_bl);
    }
    builder.line_to(left, top + r_tl);
    if r_tl > 0.0 {
        let h = r_tl * k;
        builder.cubic_to(left, top + h, left + h, top, left + r_tl, top);
    }
    builder.close();
    builder.finish()
}

fn push_circle(builder: &mut PathBuilder, center: Point, radius: f32) {
    if !positive(radius) {
        return;
    }
    let (x, y, r) = (center.x, center.y, radius);
    let k = r * QUARTER_CIRCLE_HANDLE;
    builder.move_to(x + r, y);
    builder.cubic_to(x + r, y + k, x + k, y + r, x, y + r);
    builder.cubic_to(x - k, y + r, x - r, y + k, x - r, y);
    builder.cubic_to(x - r, y - k, x - k, y - r, x, y - r);
    builder.cubic_to(x + k, y - r, x + r, y - k, x + r, y);
    builder.close();
}

fn push_quad(builder: &mut PathBuilder, mut corners: [Point; 4]) {
    let doubled_area: f32 = (0..4)
        .map(|index| {
            let (from, to) = (corners[index], corners[(index + 1) % 4]);
            from.x * to.y - to.x * from.y
        })
        .sum();
    if doubled_area < 0.0 {
        corners.reverse();
    }
    builder.move_to(corners[0].x, corners[0].y);
    for corner in &corners[1..] {
        builder.line_to(corner.x, corner.y);
    }
    builder.close();
}

fn ribbon(points: &[RibbonPoint]) -> Option<Path> {
    let mut builder = PathBuilder::new();
    for point in points {
        push_circle(&mut builder, point.at, point.width / 2.0);
    }
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let (dx, dy) = (to.at.x - from.at.x, to.at.y - from.at.y);
        let length = dx.hypot(dy);
        if !positive(length) {
            continue;
        }
        let (nx, ny) = (-dy / length, dx / length);
        let (from_half, to_half) = (from.width.max(0.0) / 2.0, to.width.max(0.0) / 2.0);
        push_quad(
            &mut builder,
            [
                Point::new(from.at.x + nx * from_half, from.at.y + ny * from_half),
                Point::new(to.at.x + nx * to_half, to.at.y + ny * to_half),
                Point::new(to.at.x - nx * to_half, to.at.y - ny * to_half),
                Point::new(from.at.x - nx * from_half, from.at.y - ny * from_half),
            ],
        );
    }
    builder.finish()
}

fn polygon(points: &[Point]) -> Option<Path> {
    if points.len() < 3
        || points
            .iter()
            .any(|at| !at.x.is_finite() || !at.y.is_finite())
    {
        return None;
    }
    let mut builder = PathBuilder::new();
    builder.move_to(points[0].x, points[0].y);
    for at in &points[1..] {
        builder.line_to(at.x, at.y);
    }
    builder.close();
    builder.finish()
}

fn arc(center: Point, radius: f32, start: f32, sweep: f32) -> Option<Path> {
    if !positive(radius) || !start.is_finite() || !sweep.is_finite() || sweep == 0.0 {
        return None;
    }
    let sweep = sweep.clamp(-std::f32::consts::TAU, std::f32::consts::TAU);
    let segments = (sweep.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0);
    let step = sweep / segments;
    let handle = 4.0 / 3.0 * (step / 4.0).tan() * radius;
    let at = |angle: f32| {
        Point::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        )
    };
    let mut builder = PathBuilder::new();
    let first = at(start);
    builder.move_to(first.x, first.y);
    for index in 0..segments as usize {
        let from = start + step * index as f32;
        let to = from + step;
        let (p0, p3) = (at(from), at(to));
        builder.cubic_to(
            p0.x - handle * from.sin(),
            p0.y + handle * from.cos(),
            p3.x + handle * to.sin(),
            p3.y - handle * to.cos(),
            p3.x,
            p3.y,
        );
    }
    builder.finish()
}
