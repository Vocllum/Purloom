use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use purloom_gfx::{Bitmap, Color, Image, ImageFit};
use serde::{Deserialize, Serialize};

use crate::material::{
    BrushedMetal, ClipMaterialSpec, ControlCraft, ControlCraftParams, Material, SheetMaterialSpec,
    ThemeCraft,
};
use crate::tokens::{Palette, ThemeId};

pub const THEME_PACK_SCHEMA_VERSION: u32 = 1;
pub const MAX_THEME_JSON_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_BACKDROP_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_BACKDROP_IMAGE_DIM: u32 = 4096;
pub const MAX_BACKDROP_IMAGE_PIXELS: u64 = 16_777_216;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemePackError {
    UnsupportedSchemaVersion(u32),
    NonFiniteFloat(&'static str),
    InvalidField(String),
    UnsafeImagePath(String),
    ImageTooLarge(String),
    Io(String),
    Parse(String),
    Decode(String),
}

impl fmt::Display for ThemePackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedSchemaVersion(v) => {
                write!(f, "unsupported theme schema_version {v} (expected 1)")
            }
            Self::NonFiniteFloat(field) => {
                write!(f, "non-finite floating-point value in {field}")
            }
            Self::InvalidField(msg) => write!(f, "invalid theme field: {msg}"),
            Self::UnsafeImagePath(msg) => write!(f, "unsafe backdrop image path: {msg}"),
            Self::ImageTooLarge(msg) => write!(f, "backdrop image exceeds limit: {msg}"),
            Self::Io(msg) => write!(f, "theme IO error: {msg}"),
            Self::Parse(msg) => write!(f, "theme JSON parse error: {msg}"),
            Self::Decode(msg) => write!(f, "backdrop image decode error: {msg}"),
        }
    }
}

impl std::error::Error for ThemePackError {}

const fn default_one() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropShaderKind {
    #[default]
    DayPaper,
    NightMoonlit,
    MeadowFiber,
    TideOcean,
    GradientWave,
}

impl BackdropShaderKind {
    pub const fn variant_id(self) -> u32 {
        match self {
            Self::DayPaper => 0,
            Self::NightMoonlit => 1,
            Self::MeadowFiber => 2,
            Self::TideOcean => 3,
            Self::GradientWave => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropFit {
    #[default]
    Cover,
    Contain,
    Stretch,
    Tile,
}

impl BackdropFit {
    pub const fn into_image_fit(self, img_w: u32, img_h: u32) -> ImageFit {
        match self {
            Self::Cover => ImageFit::Cover,
            Self::Contain => ImageFit::Contain,
            Self::Stretch => ImageFit::Stretch,
            Self::Tile => ImageFit::Tile {
                tile_w: img_w as f32,
                tile_h: img_h as f32,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackdropShaderParams {
    #[serde(default, with = "crate::tokens::hex_color_opt")]
    pub primary: Option<Color>,
    #[serde(default, with = "crate::tokens::hex_color_opt")]
    pub secondary: Option<Color>,
    pub caustic_intensity: f32,
    pub wave_amplitude: f32,
    pub speed: f32,
    pub grain: f32,
}

impl Default for BackdropShaderParams {
    fn default() -> Self {
        Self {
            primary: None,
            secondary: None,
            caustic_intensity: 1.0,
            wave_amplitude: 1.0,
            speed: 1.0,
            grain: 0.0,
        }
    }
}

impl BackdropShaderParams {
    pub fn validate(&self) -> Result<(), ThemePackError> {
        for (name, v) in [
            ("backdrop.params.caustic_intensity", self.caustic_intensity),
            ("backdrop.params.wave_amplitude", self.wave_amplitude),
            ("backdrop.params.speed", self.speed),
            ("backdrop.params.grain", self.grain),
        ] {
            if !v.is_finite() {
                return Err(ThemePackError::NonFiniteFloat(name));
            }
        }
        Ok(())
    }

    pub fn sanitized(self) -> Self {
        Self {
            primary: self.primary,
            secondary: self.secondary,
            caustic_intensity: self.caustic_intensity.clamp(0.0, 1.5),
            wave_amplitude: self.wave_amplitude.clamp(0.0, 1.5),
            speed: self.speed.clamp(0.0, 2.0),
            grain: self.grain.clamp(0.0, 0.25),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackdropSpec {
    #[default]
    Solid,
    Shader {
        shader: BackdropShaderKind,
        #[serde(default)]
        params: BackdropShaderParams,
    },
    Image {
        path: String,
        #[serde(default)]
        fit: BackdropFit,
        #[serde(default = "default_one")]
        opacity: f32,
        #[serde(default)]
        blur_px: f32,
        #[serde(default, with = "crate::tokens::hex_color_opt")]
        tint: Option<Color>,
        #[serde(default)]
        grain: f32,
    },
}

/// Partial or full semantic palette token override map resolved atop `base_preset`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaletteOverrides {
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub desk: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub sheet: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub sheet_2: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub sheet_3: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub canvas: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub well: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub raised: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub line: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub line_strong: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub ink: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub sub: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub muted: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub on_primary: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub primary: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub primary_soft: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub select: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub play: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub play_on: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub run: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub playhead: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub record: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub shade: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub shade_2: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub shade_3: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub light: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub footer_bg: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub footer_icon: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub footer_icon_on: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub footer_icon_on_bg: Option<Color>,
    #[serde(with = "crate::tokens::hex_color_opt")]
    pub control_track: Option<Color>,
}

impl PaletteOverrides {
    pub fn from_palette(p: &Palette) -> Self {
        Self {
            desk: Some(p.desk),
            sheet: Some(p.sheet),
            sheet_2: Some(p.sheet_2),
            sheet_3: Some(p.sheet_3),
            canvas: Some(p.canvas),
            well: Some(p.well),
            raised: Some(p.raised),
            line: Some(p.line),
            line_strong: Some(p.line_strong),
            ink: Some(p.ink),
            sub: Some(p.sub),
            muted: Some(p.muted),
            on_primary: Some(p.on_primary),
            primary: Some(p.primary),
            primary_soft: Some(p.primary_soft),
            select: Some(p.select),
            play: Some(p.play),
            play_on: Some(p.play_on),
            run: Some(p.run),
            playhead: Some(p.playhead),
            record: Some(p.record),
            shade: Some(p.shade),
            shade_2: Some(p.shade_2),
            shade_3: Some(p.shade_3),
            light: Some(p.light),
            footer_bg: Some(p.footer_bg),
            footer_icon: Some(p.footer_icon),
            footer_icon_on: Some(p.footer_icon_on),
            footer_icon_on_bg: Some(p.footer_icon_on_bg),
            control_track: Some(p.control_track),
        }
    }

    pub fn resolve(&self, base: &Palette) -> Palette {
        Palette {
            desk: self.desk.unwrap_or(base.desk),
            sheet: self.sheet.unwrap_or(base.sheet),
            sheet_2: self.sheet_2.unwrap_or(base.sheet_2),
            sheet_3: self.sheet_3.unwrap_or(base.sheet_3),
            canvas: self.canvas.unwrap_or(base.canvas),
            well: self.well.unwrap_or(base.well),
            raised: self.raised.unwrap_or(base.raised),
            line: self.line.unwrap_or(base.line),
            line_strong: self.line_strong.unwrap_or(base.line_strong),
            ink: self.ink.unwrap_or(base.ink),
            sub: self.sub.unwrap_or(base.sub),
            muted: self.muted.unwrap_or(base.muted),
            on_primary: self.on_primary.unwrap_or(base.on_primary),
            primary: self.primary.unwrap_or(base.primary),
            primary_soft: self.primary_soft.unwrap_or(base.primary_soft),
            select: self.select.unwrap_or(base.select),
            play: self.play.unwrap_or(base.play),
            play_on: self.play_on.unwrap_or(base.play_on),
            run: self.run.unwrap_or(base.run),
            playhead: self.playhead.unwrap_or(base.playhead),
            record: self.record.unwrap_or(base.record),
            shade: self.shade.unwrap_or(base.shade),
            shade_2: self.shade_2.unwrap_or(base.shade_2),
            shade_3: self.shade_3.unwrap_or(base.shade_3),
            light: self.light.unwrap_or(base.light),
            footer_bg: self.footer_bg.unwrap_or(base.footer_bg),
            footer_icon: self.footer_icon.unwrap_or(base.footer_icon),
            footer_icon_on: self.footer_icon_on.unwrap_or(base.footer_icon_on),
            footer_icon_on_bg: self.footer_icon_on_bg.unwrap_or(base.footer_icon_on_bg),
            control_track: self.control_track.unwrap_or(base.control_track),
        }
    }
}

/// FL-Studio-inspired declarative custom theme manifest (`schema_version: 1`, D37).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemePack {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_preset: Option<ThemeId>,
    #[serde(default)]
    pub palette: PaletteOverrides,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_craft: Option<ControlCraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub craft_params: Option<ControlCraftParams>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<BackdropSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_material: Option<ClipMaterialSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet_material: Option<SheetMaterialSpec>,
}

impl ThemePack {
    pub fn from_json_str(json: &str) -> Result<Self, ThemePackError> {
        let mut pack: Self =
            serde_json::from_str(json).map_err(|e| ThemePackError::Parse(e.to_string()))?;
        pack.validate_and_sanitize()?;
        Ok(pack)
    }

    pub fn validate_and_sanitize(&mut self) -> Result<(), ThemePackError> {
        if self.schema_version != THEME_PACK_SCHEMA_VERSION {
            return Err(ThemePackError::UnsupportedSchemaVersion(
                self.schema_version,
            ));
        }
        let id_trim = self.id.trim();
        if id_trim.is_empty()
            || id_trim.contains("..")
            || id_trim.contains('/')
            || id_trim.contains('\\')
        {
            return Err(ThemePackError::InvalidField(
                "theme id must be a non-empty identifier without path separators".to_owned(),
            ));
        }
        if self.name.trim().is_empty() {
            return Err(ThemePackError::InvalidField(
                "theme name must not be empty".to_owned(),
            ));
        }

        if let Some(craft_params) = &mut self.craft_params {
            for (field, val) in [
                (
                    "craft_params.highlight_strength",
                    craft_params.highlight_strength,
                ),
                ("craft_params.shadow_strength", craft_params.shadow_strength),
                ("craft_params.gloss_exponent", craft_params.gloss_exponent),
                ("craft_params.warmth", craft_params.warmth),
                ("craft_params.groove_depth", craft_params.groove_depth),
            ] {
                if !val.is_finite() {
                    return Err(ThemePackError::NonFiniteFloat(field));
                }
            }
            *craft_params = craft_params.sanitized();
        }

        if let Some(clip_material) = &mut self.clip_material {
            for (field, val) in [
                ("clip_material.header_opacity", clip_material.header_opacity),
                ("clip_material.body_opacity", clip_material.body_opacity),
                ("clip_material.sand_grain", clip_material.sand_grain),
                ("clip_material.shoreline_foam", clip_material.shoreline_foam),
                (
                    "clip_material.glass_rim_alpha",
                    clip_material.glass_rim_alpha,
                ),
            ] {
                if !val.is_finite() {
                    return Err(ThemePackError::NonFiniteFloat(field));
                }
            }
            *clip_material = clip_material.sanitized();
        }

        if let Some(sheet_material) = &mut self.sheet_material {
            for (field, val) in [
                ("sheet_material.sheet_opacity", sheet_material.sheet_opacity),
                ("sheet_material.sheet_blur_px", sheet_material.sheet_blur_px),
                (
                    "sheet_material.corner_radius_scale",
                    sheet_material.corner_radius_scale,
                ),
            ] {
                if !val.is_finite() {
                    return Err(ThemePackError::NonFiniteFloat(field));
                }
            }
            *sheet_material = sheet_material.sanitized();
        }

        if let Some(backdrop) = &mut self.backdrop {
            match backdrop {
                BackdropSpec::Solid => {}
                BackdropSpec::Shader { params, .. } => {
                    params.validate()?;
                    *params = params.sanitized();
                }
                BackdropSpec::Image {
                    path,
                    opacity,
                    blur_px,
                    grain,
                    ..
                } => {
                    validate_relative_asset_path(path)?;
                    if !opacity.is_finite() {
                        return Err(ThemePackError::NonFiniteFloat("backdrop.opacity"));
                    }
                    if !blur_px.is_finite() {
                        return Err(ThemePackError::NonFiniteFloat("backdrop.blur_px"));
                    }
                    if !grain.is_finite() {
                        return Err(ThemePackError::NonFiniteFloat("backdrop.grain"));
                    }
                    *opacity = opacity.clamp(0.0, 1.0);
                    *blur_px = blur_px.clamp(0.0, 32.0);
                    *grain = grain.clamp(0.0, 0.25);
                }
            }
        }
        Ok(())
    }

    pub fn resolved_palette(&self) -> Palette {
        let base = self.base_preset.unwrap_or(ThemeId::Day).palette();
        self.palette.resolve(base)
    }

    pub fn effective_theme_id(&self, resolved_palette: &Palette) -> ThemeId {
        if resolved_palette.is_dark() {
            match self.base_preset {
                Some(t) if t.is_dark() => t,
                _ => ThemeId::Night,
            }
        } else {
            match self.base_preset {
                Some(t) if !t.is_dark() => t,
                _ => ThemeId::Day,
            }
        }
    }

    pub fn resolved_control_craft(&self, resolved_palette: &Palette) -> ControlCraft {
        self.control_craft.unwrap_or_else(|| {
            ThemeCraft::for_theme(self.effective_theme_id(resolved_palette)).control_craft
        })
    }

    pub fn resolved_craft_params(&self, resolved_palette: &Palette) -> ControlCraftParams {
        self.craft_params.unwrap_or_else(|| {
            ThemeCraft::for_theme(self.effective_theme_id(resolved_palette)).craft_params
        })
    }

    pub fn resolved_backdrop(&self, resolved_palette: &Palette) -> BackdropSpec {
        if let Some(backdrop) = &self.backdrop {
            return backdrop.clone();
        }
        let eff = self.effective_theme_id(resolved_palette);
        let base = ThemeCraft::for_theme(eff);
        let shader = match eff {
            ThemeId::Day => BackdropShaderKind::DayPaper,
            ThemeId::Night => BackdropShaderKind::NightMoonlit,
            ThemeId::Meadow => BackdropShaderKind::MeadowFiber,
            ThemeId::Tide => BackdropShaderKind::TideOcean,
        };
        BackdropSpec::Shader {
            shader,
            params: BackdropShaderParams {
                primary: base.backdrop_primary,
                secondary: base.backdrop_secondary,
                grain: base.grain,
                ..BackdropShaderParams::default()
            },
        }
    }

    pub fn resolved_clip_material(&self, resolved_palette: &Palette) -> ClipMaterialSpec {
        self.clip_material.unwrap_or_else(|| {
            ThemeCraft::for_theme(self.effective_theme_id(resolved_palette)).clip_material
        })
    }

    pub fn resolved_sheet_material(&self, resolved_palette: &Palette) -> SheetMaterialSpec {
        self.sheet_material.unwrap_or_else(|| {
            ThemeCraft::for_theme(self.effective_theme_id(resolved_palette)).sheet_material
        })
    }

    pub fn to_theme_craft(&self, resolved_palette: &Palette) -> ThemeCraft {
        let base = ThemeCraft::for_theme(self.effective_theme_id(resolved_palette));
        let control_craft = self.resolved_control_craft(resolved_palette);
        let craft_params = self.resolved_craft_params(resolved_palette);
        let clip_material = self.resolved_clip_material(resolved_palette);
        let sheet_material = self.resolved_sheet_material(resolved_palette);

        let mut craft = ThemeCraft {
            material: match control_craft {
                ControlCraft::Anodized => Material::AnodizedAluminum,
                ControlCraft::Frost => Material::TideGlass,
                ControlCraft::Letterpress => Material::CottonPaper,
                ControlCraft::Glaze => base.material,
            },
            control_craft,
            craft_params,
            clip_material,
            sheet_material,
            backdrop_variant: base.backdrop_variant,
            backdrop_primary: base.backdrop_primary,
            backdrop_secondary: base.backdrop_secondary,
            topbar_needs_backing: base.topbar_needs_backing
                || sheet_material.sheet_opacity < 0.99
                || resolved_palette.topbar_needs_contrast_backing(),
            grain: base.grain,
            float_blur: match control_craft {
                ControlCraft::Frost => base.float_blur.max(18.0),
                _ => base.float_blur,
            },
            float_opacity: match control_craft {
                ControlCraft::Frost => 0.88,
                _ => base.float_opacity,
            },
            ambient_period: base.ambient_period,
            brushed: if control_craft == ControlCraft::Anodized {
                Some(BrushedMetal {
                    dye: resolved_palette.select.with_alpha(0.28),
                    streak: 0.5,
                    chamfer: 0.55,
                })
            } else {
                None
            },
        };

        if let Some(backdrop) = &self.backdrop {
            match backdrop {
                BackdropSpec::Solid => {
                    craft.backdrop_variant = None;
                    craft.backdrop_primary = None;
                    craft.backdrop_secondary = None;
                    craft.grain = 0.0;
                    craft.ambient_period = 0.0;
                    craft.topbar_needs_backing = sheet_material.sheet_opacity < 0.99
                        || resolved_palette.topbar_needs_contrast_backing();
                }
                BackdropSpec::Shader { shader, params } => {
                    craft.backdrop_variant = Some(shader.variant_id());
                    craft.backdrop_primary = params.primary;
                    craft.backdrop_secondary = params.secondary;
                    craft.grain = params.grain;
                    if *shader == BackdropShaderKind::TideOcean {
                        craft.ambient_period = 16.0 * (1.0 / params.speed.max(0.25));
                        craft.topbar_needs_backing = true;
                    } else if *shader == BackdropShaderKind::GradientWave {
                        craft.ambient_period = 0.0;
                        craft.topbar_needs_backing = true;
                    } else {
                        craft.ambient_period = 0.0;
                        craft.topbar_needs_backing = sheet_material.sheet_opacity < 0.99
                            || resolved_palette.topbar_needs_contrast_backing();
                    }
                }
                BackdropSpec::Image { grain, .. } => {
                    craft.backdrop_variant = None;
                    craft.backdrop_primary = None;
                    craft.backdrop_secondary = None;
                    craft.grain = *grain;
                    craft.ambient_period = 0.0;
                    craft.topbar_needs_backing = true;
                }
            }
        }
        craft
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedBackdropImage {
    pub bitmap: Arc<Bitmap>,
    pub fit: ImageFit,
    pub tint: Color,
    pub grain: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedThemePack {
    pub pack: ThemePack,
    pub palette: Palette,
    pub craft: ThemeCraft,
    pub backdrop_image: Option<LoadedBackdropImage>,
}

impl LoadedThemePack {
    pub fn effective_theme_id(&self) -> ThemeId {
        self.pack.effective_theme_id(&self.palette)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ThemeManifest {
    Pack(Box<ThemePack>),
    LegacyPalette(Box<Palette>),
}

impl ThemeManifest {
    pub fn from_json_str(json: &str) -> Result<Self, ThemePackError> {
        let val: serde_json::Value =
            serde_json::from_str(json).map_err(|e| ThemePackError::Parse(e.to_string()))?;
        let is_pack = val.as_object().is_some_and(|obj| {
            obj.contains_key("schema_version")
                || obj.contains_key("control_craft")
                || obj.contains_key("backdrop")
                || obj.contains_key("clip_material")
                || obj.contains_key("sheet_material")
                || obj.contains_key("palette")
        });
        if is_pack {
            ThemePack::from_json_str(json).map(|p| Self::Pack(Box::new(p)))
        } else {
            serde_json::from_str::<Palette>(json)
                .map(|p| Self::LegacyPalette(Box::new(p)))
                .map_err(|e| ThemePackError::Parse(e.to_string()))
        }
    }

    pub fn resolved_palette(&self) -> Palette {
        match self {
            Self::Pack(pack) => pack.resolved_palette(),
            Self::LegacyPalette(pal) => **pal,
        }
    }

    pub fn load_from_path(path: &Path) -> Result<LoadedThemePack, ThemePackError> {
        let meta = fs::symlink_metadata(path).map_err(|e| ThemePackError::Io(e.to_string()))?;
        if !meta.is_file() {
            return Err(ThemePackError::Io(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        if meta.len() > MAX_THEME_JSON_BYTES {
            return Err(ThemePackError::Io(format!(
                "{} exceeds {} byte theme JSON limit",
                path.display(),
                MAX_THEME_JSON_BYTES
            )));
        }
        let json = fs::read_to_string(path).map_err(|e| ThemePackError::Io(e.to_string()))?;
        match Self::from_json_str(&json)? {
            Self::LegacyPalette(palette) => {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("custom")
                    .to_owned();
                let is_alu = stem.to_ascii_lowercase().contains("alumin");
                let control_craft = if is_alu {
                    ControlCraft::Anodized
                } else {
                    ControlCraft::Glaze
                };
                let mut craft = if is_alu {
                    ThemeCraft::anodized_aluminum(palette.select.with_alpha(0.28))
                } else if palette.is_dark() {
                    ThemeCraft::for_theme(ThemeId::Night)
                } else {
                    ThemeCraft::for_theme(ThemeId::Day)
                };
                if palette.topbar_needs_contrast_backing() {
                    craft.topbar_needs_backing = true;
                }
                let pack = ThemePack {
                    schema_version: THEME_PACK_SCHEMA_VERSION,
                    id: stem.clone(),
                    name: stem,
                    base_preset: None,
                    palette: PaletteOverrides::from_palette(&palette),
                    control_craft: Some(control_craft),
                    craft_params: Some(craft.craft_params),
                    backdrop: Some(BackdropSpec::Solid),
                    clip_material: Some(craft.clip_material),
                    sheet_material: Some(craft.sheet_material),
                };
                Ok(LoadedThemePack {
                    pack,
                    palette: *palette,
                    craft,
                    backdrop_image: None,
                })
            }
            Self::Pack(pack) => {
                let palette = pack.resolved_palette();
                let craft = pack.to_theme_craft(&palette);
                let pack_dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                let backdrop_image = match pack.backdrop.as_ref() {
                    Some(BackdropSpec::Image {
                        path: rel,
                        fit,
                        opacity,
                        tint,
                        grain,
                        ..
                    }) => Some(load_backdrop_image(
                        pack_dir, rel, *fit, *opacity, *tint, *grain,
                    )?),
                    _ => None,
                };
                Ok(LoadedThemePack {
                    pack: *pack,
                    palette,
                    craft,
                    backdrop_image,
                })
            }
        }
    }
}

fn validate_relative_asset_path(raw: &str) -> Result<(), ThemePackError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ThemePackError::UnsafeImagePath(
            "backdrop image path cannot be empty".to_owned(),
        ));
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        return Err(ThemePackError::UnsafeImagePath(format!(
            "backdrop image path must be relative: {trimmed}"
        )));
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ThemePackError::UnsafeImagePath(format!(
                    "backdrop image path cannot traverse outside pack directory: {trimmed}"
                )));
            }
        }
    }
    Ok(())
}

pub fn resolve_safe_pack_image_path(pack_dir: &Path, rel: &str) -> Result<PathBuf, ThemePackError> {
    validate_relative_asset_path(rel)?;
    let canon_dir = fs::canonicalize(pack_dir).map_err(|e| ThemePackError::Io(e.to_string()))?;
    let joined = canon_dir.join(rel.trim());
    let canon_img = fs::canonicalize(&joined).map_err(|e| ThemePackError::Io(e.to_string()))?;
    if !canon_img.starts_with(&canon_dir) {
        return Err(ThemePackError::UnsafeImagePath(format!(
            "resolved path {} escapes theme directory {}",
            canon_img.display(),
            canon_dir.display()
        )));
    }
    let meta = fs::symlink_metadata(&canon_img).map_err(|e| ThemePackError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(ThemePackError::UnsafeImagePath(format!(
            "{} is not a regular file",
            canon_img.display()
        )));
    }
    if meta.len() > MAX_BACKDROP_IMAGE_BYTES {
        return Err(ThemePackError::ImageTooLarge(format!(
            "{} bytes exceeds {} byte ceiling",
            meta.len(),
            MAX_BACKDROP_IMAGE_BYTES
        )));
    }
    Ok(canon_img)
}

fn load_backdrop_image(
    pack_dir: &Path,
    rel: &str,
    fit: BackdropFit,
    opacity: f32,
    tint: Option<Color>,
    grain: f32,
) -> Result<LoadedBackdropImage, ThemePackError> {
    let canon_img = resolve_safe_pack_image_path(pack_dir, rel)?;
    decode_backdrop_image_path(&canon_img, fit, opacity, tint, grain)
}

/// Decodes a user-selected standalone PNG/WebP backdrop image file with size and pixel limits.
pub fn load_backdrop_image_file(
    path: &Path,
    fit: BackdropFit,
    opacity: f32,
    tint: Option<Color>,
    grain: f32,
) -> Result<LoadedBackdropImage, ThemePackError> {
    let meta = fs::symlink_metadata(path).map_err(|e| ThemePackError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(ThemePackError::UnsafeImagePath(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    if meta.len() > MAX_BACKDROP_IMAGE_BYTES {
        return Err(ThemePackError::ImageTooLarge(format!(
            "{} bytes exceeds {} byte ceiling",
            meta.len(),
            MAX_BACKDROP_IMAGE_BYTES
        )));
    }
    decode_backdrop_image_path(path, fit, opacity, tint, grain)
}

fn decode_backdrop_image_path(
    path: &Path,
    fit: BackdropFit,
    opacity: f32,
    tint: Option<Color>,
    grain: f32,
) -> Result<LoadedBackdropImage, ThemePackError> {
    let file = File::open(path).map_err(|e| ThemePackError::Io(e.to_string()))?;
    let mut buf = Vec::new();
    file.take(MAX_BACKDROP_IMAGE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| ThemePackError::Io(e.to_string()))?;
    if buf.len() as u64 > MAX_BACKDROP_IMAGE_BYTES {
        return Err(ThemePackError::ImageTooLarge(format!(
            "exceeds {} byte ceiling",
            MAX_BACKDROP_IMAGE_BYTES
        )));
    }
    let img = Image::decode_png_or_webp(&buf).map_err(|e| ThemePackError::Decode(e.to_string()))?;
    let w = img.width();
    let h = img.height();
    let total_px = u64::from(w) * u64::from(h);
    if w > MAX_BACKDROP_IMAGE_DIM
        || h > MAX_BACKDROP_IMAGE_DIM
        || total_px > MAX_BACKDROP_IMAGE_PIXELS
    {
        return Err(ThemePackError::ImageTooLarge(format!(
            "{w}x{h} exceeds 4096x4096 / 16,777,216 pixel ceiling"
        )));
    }
    let bitmap = Arc::new(
        img.into_bitmap()
            .ok_or_else(|| ThemePackError::Decode("failed to convert decoded image".to_owned()))?,
    );
    let base_tint = tint.unwrap_or(Color::rgb(0xFF, 0xFF, 0xFF));
    let eff_tint = base_tint.with_alpha((base_tint.a * opacity).clamp(0.0, 1.0));
    Ok(LoadedBackdropImage {
        bitmap,
        fit: fit.into_image_fit(w, h),
        tint: eff_tint,
        grain,
    })
}

/// Curated built-in craft theme packs shipped as declarative `ThemePack` JSON manifests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CuratedThemeKind {
    AnodizedAluminum,
    LetterpressCotton,
    FrostGlass,
}

impl CuratedThemeKind {
    pub const ALL: [Self; 3] = [
        Self::AnodizedAluminum,
        Self::LetterpressCotton,
        Self::FrostGlass,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::AnodizedAluminum => "anodized_aluminum",
            Self::LetterpressCotton => "letterpress_cotton",
            Self::FrostGlass => "frost_glass",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::AnodizedAluminum => "Anodized Aluminum",
            Self::LetterpressCotton => "Letterpress Cotton",
            Self::FrostGlass => "Frost Glass",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::AnodizedAluminum => "Anodized · Brushed Metal",
            Self::LetterpressCotton => "Letterpress · Cotton Rag",
            Self::FrostGlass => "Frost · Gradient Wave",
        }
    }

    pub const fn json_str(self) -> &'static str {
        match self {
            Self::AnodizedAluminum => {
                include_str!("../../purloom-app/tests/fixtures/themes/anodized_aluminum.json")
            }
            Self::LetterpressCotton => {
                include_str!("../../purloom-app/tests/fixtures/themes/letterpress_cotton.json")
            }
            Self::FrostGlass => {
                include_str!("../../purloom-app/tests/fixtures/themes/frost_glass.json")
            }
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "anodized_aluminum" | "anodized aluminum" => Some(Self::AnodizedAluminum),
            "letterpress_cotton" | "letterpress cotton" => Some(Self::LetterpressCotton),
            "frost_glass" | "frost glass" => Some(Self::FrostGlass),
            _ => None,
        }
    }

    pub fn load(self) -> LoadedThemePack {
        let pack = ThemePack::from_json_str(self.json_str())
            .expect("embedded curated ThemePack JSON must be valid");
        let palette = pack.resolved_palette();
        let craft = pack.to_theme_craft(&palette);
        LoadedThemePack {
            pack,
            palette,
            craft,
            backdrop_image: None,
        }
    }
}
