//! Elevation recipes (Figma E1/E2/I1/E4) and per-theme material craft.
//!
//! Every surface is drawn as: drop shadows → fill → inner shadows / sheen. Materials add an
//! optional underlay (procedural backdrop, paper grain, brushed metal) beneath the fill.

use std::sync::Arc;

use purloom_gfx::{Backdrop, Bitmap, Color, Command, ImageFit, Mask, Point, Rect};
use serde::{Deserialize, Serialize};

use crate::tokens::{Palette, ThemeId};
use crate::workspace::AmbientMode;

/// Figma elevation effect styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Elevation {
    /// Buttons, transport play, raised toggles, knob caps.
    E1Raised,
    /// Inspector, arranger, dock, sidebar sheets.
    E2Sheet,
    /// Recessed inputs, readouts, EQ displays, fader wells.
    I1Well,
    /// Peek cards, popovers, context menus, command bar. Pair with [`Elevation::backdrop`].
    E4Float,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowKind {
    Drop,
    Inner,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    pub kind: ShadowKind,
    pub offset: Point,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
}

const fn layer(kind: ShadowKind, dy: f32, blur: f32, spread: f32, color: Color) -> ShadowLayer {
    ShadowLayer {
        kind,
        offset: Point::new(0.0, dy),
        blur,
        spread,
        color,
    }
}

impl Elevation {
    /// Exact Figma effect stack for this elevation in palette `p`.
    pub fn layers(self, p: &Palette) -> Vec<ShadowLayer> {
        use ShadowKind::{Drop, Inner};
        match self {
            Self::E1Raised => vec![
                layer(Drop, 1.0, 2.5, 0.0, p.shade),
                layer(Drop, 3.0, 7.0, -2.0, p.shade_2),
                layer(Inner, 1.0, 0.0, 0.0, p.light),
            ],
            Self::E2Sheet => vec![
                layer(Drop, 1.0, 3.0, 0.0, p.shade_2),
                layer(Drop, 8.0, 26.0, -10.0, p.shade_2),
                layer(Inner, 1.0, 0.0, 0.0, p.light),
            ],
            Self::I1Well => vec![
                layer(Inner, 1.25, 3.5, 0.0, p.shade),
                layer(Inner, 0.0, 2.0, 0.0, p.shade_2),
                layer(Inner, -1.0, 0.0, 0.0, p.light),
            ],
            Self::E4Float => vec![
                layer(Drop, 0.0, 0.0, 1.0, p.shade_2),
                layer(Drop, 2.0, 6.0, 0.0, p.shade_3),
                layer(Drop, 16.0, 36.0, -8.0, p.shade_2),
                layer(Inner, 1.0, 0.0, 0.0, p.light),
            ],
        }
    }

    /// Backdrop blur for floating glass; `None` for opaque elevations.
    pub fn backdrop(self, craft: &ThemeCraft) -> Option<Backdrop> {
        (self == Self::E4Float && craft.float_blur > 0.0).then_some(Backdrop::Blur {
            radius: craft.float_blur,
        })
    }

    /// Emits shadows, the rounded fill and inner shadows for a surface.
    pub fn emit(self, rect: Rect, radius: f32, fill: Color, p: &Palette, out: &mut Vec<Command>) {
        let layers = self.layers(p);
        for l in layers.iter().filter(|l| l.kind == ShadowKind::Drop) {
            out.push(Command::Shadow {
                rect,
                radius,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
            });
        }
        out.push(Command::RoundedRect {
            rect,
            radii: [radius; 4],
            fill,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        for l in layers.iter().filter(|l| l.kind == ShadowKind::Inner) {
            out.push(Command::InnerShadow {
                rect,
                radius,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
            });
        }
    }
}

/// Physical material each theme imitates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Material {
    /// Day: cotton rag paper. Warm grain on the desk, ink-like shadows, no glass.
    CottonPaper,
    /// Night: moonlit smoked glass. Cool backdrop, translucent floats, faint rim light.
    MoonlitGlass,
    /// Meadow: pressed botanical fibre. Organic grain, soft daylight from above.
    MeadowFiber,
    /// Tide: sea glass over a slow living ocean, tempo-locked and calm.
    TideGlass,
    /// Future theme hook: bead-blasted anodized aluminium with chamfer highlights.
    AnodizedAluminum,
}

/// Brushed-metal parameters for [`Material::AnodizedAluminum`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushedMetal {
    /// Anodized dye mixed into the bare metal.
    pub dye: Color,
    /// 0..1 strength of the horizontal brushing streaks.
    pub streak: f32,
    /// Chamfer highlight alpha on the top edge.
    pub chamfer: f32,
}

/// Tactile control finish decoupled from theme palette and desk material.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlCraft {
    #[default]
    Glaze,
    Letterpress,
    Frost,
    Anodized,
}

/// Tunable physical lighting and groove parameters for [`ControlCraft`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlCraftParams {
    pub highlight_strength: f32,
    pub shadow_strength: f32,
    pub gloss_exponent: f32,
    pub warmth: f32,
    pub groove_depth: f32,
}

impl ControlCraftParams {
    pub const DEFAULT: Self = Self {
        highlight_strength: 1.0,
        shadow_strength: 1.0,
        gloss_exponent: 18.0,
        warmth: 0.15,
        groove_depth: 1.0,
    };

    pub fn sanitized(self) -> Self {
        let clamp_finite = |v: f32, lo: f32, hi: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        Self {
            highlight_strength: clamp_finite(
                self.highlight_strength,
                0.0,
                1.5,
                Self::DEFAULT.highlight_strength,
            ),
            shadow_strength: clamp_finite(
                self.shadow_strength,
                0.0,
                1.5,
                Self::DEFAULT.shadow_strength,
            ),
            gloss_exponent: clamp_finite(
                self.gloss_exponent,
                4.0,
                64.0,
                Self::DEFAULT.gloss_exponent,
            ),
            warmth: clamp_finite(self.warmth, -1.0, 1.0, Self::DEFAULT.warmth),
            groove_depth: clamp_finite(self.groove_depth, 0.0, 1.5, Self::DEFAULT.groove_depth),
        }
    }
}

impl Default for ControlCraftParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Material recipe for a clip's top header strip (`[r, r, 0, 0]`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipHeaderMaterial {
    #[default]
    TintedFlat,
    SandGrain,
    PaperWash,
    CeramicGlaze,
    BrushedMetal,
}

/// Material recipe for a clip's waveform / MIDI note body area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipBodyMaterial {
    #[default]
    TintedFlat,
    SeaGlass,
    FrostedGlass,
    InkWash,
}

/// Declarative split clip material recipe for header and body regions.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipMaterialSpec {
    pub header_style: ClipHeaderMaterial,
    pub body_style: ClipBodyMaterial,
    pub header_opacity: f32,
    pub body_opacity: f32,
    #[serde(default, with = "crate::tokens::hex_color_opt")]
    pub sand_tint: Option<Color>,
    pub sand_grain: f32,
    pub shoreline_foam: f32,
    pub glass_rim_alpha: f32,
}

impl ClipMaterialSpec {
    pub const DEFAULT: Self = Self {
        header_style: ClipHeaderMaterial::TintedFlat,
        body_style: ClipBodyMaterial::TintedFlat,
        header_opacity: crate::tokens::CLIP_HEADER_ALPHA,
        body_opacity: crate::tokens::CLIP_BODY_ALPHA,
        sand_tint: None,
        sand_grain: 0.0,
        shoreline_foam: 0.0,
        glass_rim_alpha: 0.0,
    };

    pub const TIDE: Self = Self {
        header_style: ClipHeaderMaterial::SandGrain,
        body_style: ClipBodyMaterial::SeaGlass,
        header_opacity: 0.96,
        body_opacity: 0.30,
        sand_tint: Some(Color::rgb(0xEA, 0xD7, 0xB0)),
        sand_grain: 0.85,
        shoreline_foam: 0.85,
        glass_rim_alpha: 0.92,
    };

    pub const LETTERPRESS: Self = Self {
        header_style: ClipHeaderMaterial::PaperWash,
        body_style: ClipBodyMaterial::InkWash,
        header_opacity: 0.90,
        body_opacity: 0.14,
        sand_tint: None,
        sand_grain: 0.0,
        shoreline_foam: 0.0,
        glass_rim_alpha: 0.0,
    };

    pub const FROST: Self = Self {
        header_style: ClipHeaderMaterial::TintedFlat,
        body_style: ClipBodyMaterial::FrostedGlass,
        header_opacity: 0.88,
        body_opacity: 0.28,
        sand_tint: None,
        sand_grain: 0.0,
        shoreline_foam: 0.0,
        glass_rim_alpha: 0.78,
    };

    pub const ANODIZED: Self = Self {
        header_style: ClipHeaderMaterial::BrushedMetal,
        body_style: ClipBodyMaterial::TintedFlat,
        header_opacity: 0.92,
        body_opacity: 0.18,
        sand_tint: None,
        sand_grain: 0.0,
        shoreline_foam: 0.0,
        glass_rim_alpha: 0.0,
    };

    pub fn sanitized(self) -> Self {
        let clamp_f = |v: f32, lo: f32, hi: f32, fb: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fb
            }
        };
        Self {
            header_style: self.header_style,
            body_style: self.body_style,
            header_opacity: clamp_f(self.header_opacity, 0.35, 1.0, Self::DEFAULT.header_opacity),
            body_opacity: clamp_f(self.body_opacity, 0.08, 0.55, Self::DEFAULT.body_opacity),
            sand_tint: self.sand_tint,
            sand_grain: clamp_f(self.sand_grain, 0.0, 1.0, 0.0),
            shoreline_foam: clamp_f(self.shoreline_foam, 0.0, 1.0, 0.0),
            glass_rim_alpha: clamp_f(self.glass_rim_alpha, 0.0, 1.0, 0.0),
        }
    }
}

impl Default for ClipMaterialSpec {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Declarative sheet surface translucency and corner radius scale (D33/D37).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheetMaterialSpec {
    pub sheet_opacity: f32,
    pub sheet_blur_px: f32,
    pub corner_radius_scale: f32,
}

impl SheetMaterialSpec {
    pub const DEFAULT: Self = Self {
        sheet_opacity: 1.0,
        sheet_blur_px: 0.0,
        corner_radius_scale: 1.0,
    };

    pub const TIDE: Self = Self {
        sheet_opacity: 0.91,
        sheet_blur_px: 0.0,
        corner_radius_scale: 1.0,
    };

    pub fn sanitized(self) -> Self {
        let clamp_f = |v: f32, lo: f32, hi: f32, fb: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fb
            }
        };
        Self {
            sheet_opacity: clamp_f(self.sheet_opacity, 0.78, 1.0, 1.0),
            sheet_blur_px: clamp_f(self.sheet_blur_px, 0.0, 24.0, 0.0),
            corner_radius_scale: clamp_f(self.corner_radius_scale, 0.0, 2.0, 1.0),
        }
    }
}

impl Default for SheetMaterialSpec {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Per-theme material traits consumed by surfaces, floats and the desk backdrop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeCraft {
    pub material: Material,
    pub control_craft: ControlCraft,
    pub craft_params: ControlCraftParams,
    pub clip_material: ClipMaterialSpec,
    pub sheet_material: SheetMaterialSpec,
    /// `BackdropShader` variant for the desk, if the material has a living backdrop.
    pub backdrop_variant: Option<u32>,
    /// Optional explicit shader color stops overriding `p.desk` / `p.sheet_3`.
    pub backdrop_primary: Option<Color>,
    pub backdrop_secondary: Option<Color>,
    /// Whether the Top Bar needs a frosted `E2Sheet` backing to preserve text contrast over the desk.
    pub topbar_needs_backing: bool,
    /// Paper / fibre grain alpha painted over the desk (0 = none).
    pub grain: f32,
    /// E4 float backdrop blur radius in logical px (0 = opaque floats).
    pub float_blur: f32,
    /// Float fill opacity when blurred (glass) — lower is more translucent.
    pub float_opacity: f32,
    /// Seconds per ambient cycle at 120 BPM; the clock locks it to the song tempo.
    pub ambient_period: f32,
    pub brushed: Option<BrushedMetal>,
}

impl ThemeCraft {
    pub const fn for_theme(theme: ThemeId) -> Self {
        match theme {
            ThemeId::Day => Self {
                material: Material::CottonPaper,
                control_craft: ControlCraft::Glaze,
                craft_params: ControlCraftParams::DEFAULT,
                clip_material: ClipMaterialSpec::DEFAULT,
                sheet_material: SheetMaterialSpec::DEFAULT,
                backdrop_variant: Some(0),
                backdrop_primary: None,
                backdrop_secondary: None,
                topbar_needs_backing: false,
                grain: 0.035,
                float_blur: 0.0,
                float_opacity: 1.0,
                ambient_period: 0.0,
                brushed: None,
            },
            ThemeId::Night => Self {
                material: Material::MoonlitGlass,
                control_craft: ControlCraft::Glaze,
                craft_params: ControlCraftParams {
                    warmth: -0.20,
                    ..ControlCraftParams::DEFAULT
                },
                clip_material: ClipMaterialSpec::DEFAULT,
                sheet_material: SheetMaterialSpec::DEFAULT,
                backdrop_variant: Some(1),
                backdrop_primary: None,
                backdrop_secondary: None,
                topbar_needs_backing: false,
                grain: 0.0,
                float_blur: 24.0,
                float_opacity: 0.86,
                ambient_period: 0.0,
                brushed: None,
            },
            ThemeId::Meadow => Self {
                material: Material::MeadowFiber,
                control_craft: ControlCraft::Glaze,
                craft_params: ControlCraftParams::DEFAULT,
                clip_material: ClipMaterialSpec::DEFAULT,
                sheet_material: SheetMaterialSpec::DEFAULT,
                backdrop_variant: Some(2),
                backdrop_primary: None,
                backdrop_secondary: None,
                topbar_needs_backing: false,
                grain: 0.045,
                float_blur: 12.0,
                float_opacity: 0.94,
                ambient_period: 0.0,
                brushed: None,
            },
            ThemeId::Tide => Self {
                material: Material::TideGlass,
                control_craft: ControlCraft::Glaze,
                craft_params: ControlCraftParams::DEFAULT,
                clip_material: ClipMaterialSpec::TIDE,
                sheet_material: SheetMaterialSpec::TIDE,
                backdrop_variant: Some(3),
                backdrop_primary: None,
                backdrop_secondary: None,
                topbar_needs_backing: true,
                grain: 0.0,
                float_blur: 22.0,
                float_opacity: 0.95,
                ambient_period: 16.0,
                brushed: None,
            },
        }
    }

    pub const fn with_control_craft(mut self, craft: ControlCraft) -> Self {
        self.control_craft = craft;
        self
    }

    pub const fn with_craft_params(mut self, params: ControlCraftParams) -> Self {
        self.craft_params = params;
        self
    }

    /// Forces opaque floating surfaces (`float_blur = 0.0`, `float_opacity = 1.0`) and opaque
    /// sheets when `reduce` is `true` (accessibility Reduce Transparency).
    pub const fn with_reduce_transparency(mut self, reduce: bool) -> Self {
        if reduce {
            self.float_blur = 0.0;
            self.float_opacity = 1.0;
            self.sheet_material.sheet_opacity = 1.0;
            self.sheet_material.sheet_blur_px = 0.0;
        }
        self
    }

    /// Whether the desk backdrop moves over time (only Tide today).
    pub const fn is_animated(&self) -> bool {
        self.ambient_period > 0.0
    }

    /// Hook for the Anodized Aluminum theme; usable for previews and live rendering.
    pub const fn anodized_aluminum(dye: Color) -> Self {
        Self {
            material: Material::AnodizedAluminum,
            control_craft: ControlCraft::Anodized,
            craft_params: ControlCraftParams::DEFAULT,
            clip_material: ClipMaterialSpec::ANODIZED,
            sheet_material: SheetMaterialSpec::DEFAULT,
            backdrop_variant: None,
            backdrop_primary: None,
            backdrop_secondary: None,
            topbar_needs_backing: false,
            grain: 0.02,
            float_blur: 0.0,
            float_opacity: 1.0,
            ambient_period: 0.0,
            brushed: Some(BrushedMetal {
                dye,
                streak: 0.5,
                chamfer: 0.55,
            }),
        }
    }

    /// Desk underlay: procedural backdrop + grain. `time` comes from [`AmbientClock`].
    pub fn desk_commands(
        &self,
        rect: Rect,
        p: &Palette,
        time: f32,
        grain: Option<&Arc<Mask>>,
    ) -> Vec<Command> {
        self.desk_commands_with_mode(rect, p, time, AmbientMode::Calm, grain)
    }

    /// Desk underlay honoring [`AmbientMode`]: `Off` emits a flat desk fill (no shader/grain),
    /// `Static` pins shader time to `0.0`, and `Calm` uses `time`.
    pub fn desk_commands_with_mode(
        &self,
        rect: Rect,
        p: &Palette,
        time: f32,
        mode: AmbientMode,
        grain: Option<&Arc<Mask>>,
    ) -> Vec<Command> {
        self.desk_commands_with_image(rect, p, time, mode, grain, None)
    }

    /// Desk underlay honoring [`AmbientMode`] and an optional FL-style custom image backdrop.
    pub fn desk_commands_with_image(
        &self,
        rect: Rect,
        p: &Palette,
        time: f32,
        mode: AmbientMode,
        grain: Option<&Arc<Mask>>,
        backdrop_image: Option<(&Arc<Bitmap>, ImageFit, Color, f32)>,
    ) -> Vec<Command> {
        if mode == AmbientMode::Off {
            return vec![Command::Rect {
                rect,
                radius: 0.0,
                color: p.desk,
            }];
        }
        let shader_time = match mode {
            AmbientMode::Off => 0.0,
            AmbientMode::Static => 0.0,
            AmbientMode::Calm => time,
        };
        let mut out = Vec::new();
        let mut extra_grain = self.grain;
        if let Some((bmp, fit, tint, img_grain)) = backdrop_image {
            out.push(Command::Rect {
                rect,
                radius: 0.0,
                color: p.desk,
            });
            out.push(Command::ImageStyled {
                rect,
                image: Arc::clone(bmp),
                fit,
                radii: [0.0; 4],
                tint,
            });
            extra_grain = extra_grain.max(img_grain);
        } else {
            match (self.backdrop_variant, self.brushed) {
                (Some(variant), _) => out.push(Command::BackdropShader {
                    rect,
                    radius: 0.0,
                    variant,
                    time_sec: shader_time,
                    primary: self.backdrop_primary.unwrap_or(p.desk),
                    secondary: self.backdrop_secondary.unwrap_or(p.sheet_3),
                }),
                (None, Some(metal)) => out.push(Command::BrushedMetal {
                    rect,
                    radius: [0.0; 4],
                    base: p.desk,
                    tint: metal.dye,
                    chamfer_light: Color::TRANSPARENT,
                    chamfer_shade: Color::TRANSPARENT,
                    grain_strength: metal.streak * 0.5,
                }),
                (None, None) => out.push(Command::Rect {
                    rect,
                    radius: 0.0,
                    color: p.desk,
                }),
            }
        }
        if let (Some(mask), true) = (grain, extra_grain > 0.0) {
            out.push(Command::Tile {
                rect,
                mask: Arc::clone(mask),
                color: p.ink.with_alpha(extra_grain),
            });
        }
        out
    }

    /// Material treatment for a raised surface. Aluminium gets GPU brushed metal + chamfer;
    /// others return the plain fill so callers can always route through here.
    pub fn surface_commands(&self, rect: Rect, radius: f32, fill: Color) -> Vec<Command> {
        let Some(metal) = self.brushed else {
            return vec![Command::Rect {
                rect,
                radius,
                color: fill,
            }];
        };
        vec![Command::BrushedMetal {
            rect,
            radius: [radius; 4],
            base: fill,
            tint: metal.dye,
            chamfer_light: Color::rgb(0xFF, 0xFF, 0xFF).with_alpha(metal.chamfer),
            chamfer_shade: Color::rgb(0x00, 0x00, 0x00).with_alpha(metal.chamfer * 0.35),
            grain_strength: metal.streak,
        }]
    }
}

/// Transport mood fed to the ambient clock so the backdrop never competes with the music.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransportMood {
    #[default]
    Idle,
    Playing,
    Recording,
}

/// Drives `BackdropShader::time_sec`. Tide's ocean breathes once per 8 bars at song tempo,
/// slows to a near-still swell while playing, freezes while recording or with reduced motion.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AmbientClock {
    time: f32,
}

impl AmbientClock {
    pub fn time(&self) -> f32 {
        self.time
    }

    /// Like [`AmbientClock::advance`] but holds time constant for static materials
    /// (`ambient_period == 0`: Day / Night / Meadow / Aluminium), so their desk scene stays
    /// byte-identical frame to frame and the GPU static cache keeps hitting.
    pub fn advance_for(
        &mut self,
        craft: &ThemeCraft,
        dt: f32,
        bpm: f32,
        mood: TransportMood,
        reduced_motion: bool,
    ) -> f32 {
        if craft.is_animated() {
            self.advance(dt, bpm, mood, reduced_motion)
        } else {
            self.time
        }
    }

    /// Advances and returns the decoupled `FrameScene::backdrop_time_sec` uniform override for
    /// `craft` and `mode`, leaving `Scene` geometry static so GPU static caches never invalidate.
    pub fn advance_with_mode(
        &mut self,
        craft: &ThemeCraft,
        mode: AmbientMode,
        dt: f32,
        bpm: f32,
        mood: TransportMood,
        reduced_motion: bool,
    ) -> Option<f32> {
        if !craft.is_animated() {
            return None;
        }
        match mode {
            AmbientMode::Off => None,
            AmbientMode::Static => Some(0.0),
            AmbientMode::Calm => Some(self.advance(dt, bpm, mood, reduced_motion)),
        }
    }

    /// Reads the current decoupled `FrameScene::backdrop_time_sec` override without advancing.
    pub const fn backdrop_time_for(&self, craft: &ThemeCraft, mode: AmbientMode) -> Option<f32> {
        if !craft.is_animated() {
            return None;
        }
        match mode {
            AmbientMode::Off => None,
            AmbientMode::Static => Some(0.0),
            AmbientMode::Calm => Some(self.time),
        }
    }

    /// Advances and returns shader time. `bpm` locks the cycle to the song tempo.
    pub fn advance(&mut self, dt: f32, bpm: f32, mood: TransportMood, reduced_motion: bool) -> f32 {
        let rate = match (reduced_motion, mood) {
            (true, _) | (_, TransportMood::Recording) => 0.0,
            (false, TransportMood::Playing) => 0.25,
            (false, TransportMood::Idle) => 1.0,
        };
        let tempo = if bpm.is_finite() && bpm > 0.0 {
            bpm / 120.0
        } else {
            1.0
        };
        if dt.is_finite() && dt > 0.0 {
            self.time = (self.time + dt.min(0.1) * rate * tempo) % 3600.0;
        }
        self.time
    }
}

/// Deterministic tileable paper grain (value noise, 1 byte coverage) for `Command::Tile`.
pub fn paper_grain_mask(size: u32, seed: u32) -> Arc<Mask> {
    let size = size.clamp(8, 512);
    let mut coverage = Vec::with_capacity((size * size) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ seed;
            h ^= h >> 15;
            h = h.wrapping_mul(0x2C1B_3C6D);
            h ^= h >> 12;
            // Sparse fibres: most texels empty, a few soft specks.
            let v = (h & 0xFF) as u8;
            coverage.push(if v > 200 { v - 200 } else { 0 });
        }
    }
    Arc::new(Mask::new(size, size, coverage).expect("grain mask dimensions are valid"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::NIGHT;

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn tide_craft_keeps_high_frosted_legibility_and_night_stays_smoked_glass() {
        let tide = ThemeCraft::for_theme(ThemeId::Tide);
        assert_eq!(tide.material, Material::TideGlass);
        assert!(tide.float_opacity >= 0.93);
        assert!(tide.float_blur >= 18.0);
        assert!(tide.is_animated());

        let night = ThemeCraft::for_theme(ThemeId::Night);
        assert_eq!(night.material, Material::MoonlitGlass);
        assert!(night.float_blur >= 20.0);
        assert!(NIGHT.raised.r < 0.25 && NIGHT.raised.g < 0.25 && NIGHT.raised.b < 0.30);
    }
}
