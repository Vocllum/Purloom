//! Industrial DAW design tokens: four calibrated built-in palettes (Day, Night, Meadow, Tide),
//! external JSON theme serialization, optical type scale, zero-gutter monoplate metrics,
//! 16-colour clip hues (D31), and strict colour-role rules.

use purloom_gfx::Color;
use serde::{Deserialize, Serialize};

const fn hex(rgb: u32) -> Color {
    Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

const fn hexa(rgba: u32) -> Color {
    Color::rgba(
        (rgba >> 24) as u8,
        (rgba >> 16) as u8,
        (rgba >> 8) as u8,
        rgba as u8,
    )
}

pub(crate) mod hex_color {
    use purloom_gfx::Color;
    use serde::{de, Deserialize, Deserializer, Serializer};

    pub fn parse_hex(raw: &str) -> Result<Color, String> {
        let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        match s.len() {
            6 => {
                let rgb = u32::from_str_radix(s, 16)
                    .map_err(|_| format!("invalid hex colour: {raw}"))?;
                Ok(Color::rgb(
                    ((rgb >> 16) & 0xFF) as u8,
                    ((rgb >> 8) & 0xFF) as u8,
                    (rgb & 0xFF) as u8,
                ))
            }
            8 => {
                let rgba = u32::from_str_radix(s, 16)
                    .map_err(|_| format!("invalid hex colour: {raw}"))?;
                Ok(Color::rgba(
                    ((rgba >> 24) & 0xFF) as u8,
                    ((rgba >> 16) & 0xFF) as u8,
                    ((rgba >> 8) & 0xFF) as u8,
                    (rgba & 0xFF) as u8,
                ))
            }
            _ => Err(format!(
                "hex colour must be #RRGGBB or #RRGGBBAA, got: {raw}"
            )),
        }
    }

    pub fn serialize<S: Serializer>(color: &Color, serializer: S) -> Result<S::Ok, S::Error> {
        let r = (color.r.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (color.g.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (color.b.clamp(0.0, 1.0) * 255.0).round() as u8;
        let a = (color.a.clamp(0.0, 1.0) * 255.0).round() as u8;
        if a == 255 {
            serializer.serialize_str(&format!("#{r:02X}{g:02X}{b:02X}"))
        } else {
            serializer.serialize_str(&format!("#{r:02X}{g:02X}{b:02X}{a:02X}"))
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Color, D::Error> {
        let raw = String::deserialize(deserializer)?;
        parse_hex(&raw).map_err(de::Error::custom)
    }
}

pub(crate) mod hex_color_opt {
    use purloom_gfx::Color;
    use serde::{de, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        color: &Option<Color>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match color {
            Some(c) => super::hex_color::serialize(c, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Color>, D::Error> {
        let raw = Option::<String>::deserialize(deserializer)?;
        raw.map(|s| super::hex_color::parse_hex(&s).map_err(de::Error::custom))
            .transpose()
    }
}

/// The four calibrated built-in themes. External themes (such as Anodized Aluminum) load as JSON
/// [`Palette`] overrides via `--theme <path.json>` or Preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ThemeId {
    #[default]
    Day,
    Night,
    Meadow,
    Tide,
}

impl ThemeId {
    pub const ALL: [ThemeId; 4] = [Self::Day, Self::Night, Self::Meadow, Self::Tide];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Day => "Day",
            Self::Night => "Night",
            Self::Meadow => "Meadow",
            Self::Tide => "Tide",
        }
    }

    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Night)
    }

    pub const fn palette(self) -> &'static Palette {
        match self {
            Self::Day => &DAY,
            Self::Night => &NIGHT,
            Self::Meadow => &MEADOW,
            Self::Tide => &TIDE,
        }
    }

    pub const fn has_backdrop_shader(self) -> bool {
        true
    }

    /// `BackdropShader` variant id understood by `purloom-gfx`.
    pub const fn backdrop_variant(self) -> u32 {
        match self {
            Self::Day => 0,
            Self::Night => 1,
            Self::Meadow => 2,
            Self::Tide => 3,
        }
    }
}

impl std::fmt::Display for ThemeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for ThemeId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "day" => Ok(Self::Day),
            "night" => Ok(Self::Night),
            "meadow" => Ok(Self::Meadow),
            "tide" => Ok(Self::Tide),
            other => Err(format!("unknown theme: {other}")),
        }
    }
}

/// Complete semantic colour token table, serializable to/from CSS-hex JSON theme files.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Palette {
    #[serde(with = "hex_color")]
    pub desk: Color,
    #[serde(with = "hex_color")]
    pub sheet: Color,
    #[serde(with = "hex_color")]
    pub sheet_2: Color,
    #[serde(with = "hex_color")]
    pub sheet_3: Color,
    #[serde(with = "hex_color")]
    pub canvas: Color,
    #[serde(with = "hex_color")]
    pub well: Color,
    #[serde(with = "hex_color")]
    pub raised: Color,
    #[serde(with = "hex_color")]
    pub line: Color,
    #[serde(with = "hex_color")]
    pub line_strong: Color,
    #[serde(with = "hex_color")]
    pub ink: Color,
    #[serde(with = "hex_color")]
    pub sub: Color,
    #[serde(with = "hex_color")]
    pub muted: Color,
    #[serde(with = "hex_color")]
    pub on_primary: Color,
    /// Clay: one primary action per area.
    #[serde(with = "hex_color")]
    pub primary: Color,
    #[serde(with = "hex_color")]
    pub primary_soft: Color,
    /// Lake: selection and keyboard focus rings only.
    #[serde(with = "hex_color")]
    pub select: Color,
    #[serde(with = "hex_color")]
    pub play: Color,
    #[serde(with = "hex_color")]
    pub play_on: Color,
    /// Moss: run / online / low meter.
    #[serde(with = "hex_color")]
    pub run: Color,
    /// Brass: loop / playhead / hot meter.
    #[serde(with = "hex_color")]
    pub playhead: Color,
    #[serde(with = "hex_color")]
    pub record: Color,
    #[serde(with = "hex_color")]
    pub shade: Color,
    #[serde(with = "hex_color")]
    pub shade_2: Color,
    #[serde(with = "hex_color")]
    pub shade_3: Color,
    #[serde(with = "hex_color")]
    pub light: Color,
    #[serde(with = "hex_color")]
    pub footer_bg: Color,
    #[serde(with = "hex_color")]
    pub footer_icon: Color,
    #[serde(with = "hex_color")]
    pub footer_icon_on: Color,
    #[serde(with = "hex_color")]
    pub footer_icon_on_bg: Color,
    #[serde(with = "hex_color")]
    pub control_track: Color,
}

/// Day: crisp neutral Swiss architectural paper (#F5F5F3, zero warm-cream cast).
#[rustfmt::skip]
pub const DAY: Palette = Palette {
    desk: hex(0xEAEAE6), sheet: hex(0xF5F5F3), sheet_2: hex(0xEEEEEC), sheet_3: hex(0xE5E5E1),
    canvas: hex(0xFAFAFA), well: hex(0xE7E7E3), raised: hex(0xFFFFFF),
    line: hex(0xD6D6D1), line_strong: hex(0xB8B8B0),
    ink: hex(0x181A1F), sub: hex(0x3E434D), muted: hex(0x525863), on_primary: hex(0xFDFCF9),
    primary: hex(0xA44D37), primary_soft: hex(0xF3DDD4), select: hex(0x24627A),
    play: hex(0x24262B), play_on: hex(0xFAFAFA),
    run: hex(0x3B6E3A), playhead: hex(0x8E681E), record: hex(0xB83B28),
    shade: hexa(0x181A1F22), shade_2: hexa(0x181A1F14), shade_3: hexa(0x181A1F0A), light: hexa(0xFFFFFFF2),
    footer_bg: hex(0xEEEEEC), footer_icon: hex(0x525863), footer_icon_on: hex(0x181A1F),
    footer_icon_on_bg: hex(0xFFFFFF), control_track: hex(0xB8B8B0),
};

/// Night: cool moonlit studio obsidian (#141821).
#[rustfmt::skip]
pub const NIGHT: Palette = Palette {
    desk: hex(0x0F1219), sheet: hex(0x141821), sheet_2: hex(0x181D27), sheet_3: hex(0x1D232F),
    canvas: hex(0x11151D), well: hex(0x0D1017), raised: hex(0x232A38),
    line: hex(0x252C3A), line_strong: hex(0x374154),
    ink: hex(0xE6EBF3), sub: hex(0xB8C1CF), muted: hex(0x969FAF), on_primary: hex(0x11151D),
    primary: hex(0xE2947A), primary_soft: hex(0x3D2824), select: hex(0x7CB3D9),
    play: hex(0xD8DEEC), play_on: hex(0x11151D),
    run: hex(0x8FC482), playhead: hex(0xDFC37A), record: hex(0xE57A63),
    shade: hexa(0x03060C8C), shade_2: hexa(0x03060C52), shade_3: hexa(0x03060C2E), light: hexa(0xDFE8FF14),
    footer_bg: hex(0x181D27), footer_icon: hex(0x969FAF), footer_icon_on: hex(0xE6EBF3),
    footer_icon_on_bg: hex(0x232A38), control_track: hex(0x374154),
};

/// Meadow: restrained botanical studio linen with terracotta primary (#9A4A35).
#[rustfmt::skip]
pub const MEADOW: Palette = Palette {
    desk: hex(0xE0E4CE), sheet: hex(0xF4F5EA), sheet_2: hex(0xECEEDF), sheet_3: hex(0xE4E7D5),
    canvas: hex(0xF8F9F1), well: hex(0xE2E5D3), raised: hex(0xFCFDFA),
    line: hex(0xCBD1B8), line_strong: hex(0xB2BA9B),
    ink: hex(0x21281A), sub: hex(0x424E36), muted: hex(0x4E5942), on_primary: hex(0xFCFDFA),
    primary: hex(0x9A4A35), primary_soft: hex(0xEFE0D7), select: hex(0x276C74),
    play: hex(0x3D5224), play_on: hex(0xFCFDFA),
    run: hex(0x447430), playhead: hex(0x8B6718), record: hex(0xB8472E),
    shade: hexa(0x2A341824), shade_2: hexa(0x2A341814), shade_3: hexa(0x2A34180B), light: hexa(0xFFFFFFF2),
    footer_bg: hex(0xECEEDF), footer_icon: hex(0x4E5942), footer_icon_on: hex(0x21281A),
    footer_icon_on_bg: hex(0xFCFDFA), control_track: hex(0xB2BA9B),
};

/// Tide: deep pelagic ocean desk (#092734) framing crisp frosted sea-mist panels.
#[rustfmt::skip]
pub const TIDE: Palette = Palette {
    desk: hex(0x092734), sheet: hex(0xEDF5F6), sheet_2: hex(0xE3EFF2), sheet_3: hex(0xD7E7EB),
    canvas: hex(0xF4F9FA), well: hex(0xD8E7EC), raised: hex(0xFAFEFE),
    line: hex(0xBDD1D7), line_strong: hex(0x9CB7C0),
    ink: hex(0x12232A), sub: hex(0x324A53), muted: hex(0x445E67), on_primary: hex(0xFCFEFE),
    primary: hex(0x964736), primary_soft: hex(0xF0DBD3), select: hex(0x1D6E84),
    play: hex(0x1B5862), play_on: hex(0xF5FAFA),
    run: hex(0x2B7763), playhead: hex(0x8F6A1A), record: hex(0xBF4833),
    shade: hexa(0x08232E28), shade_2: hexa(0x08232E16), shade_3: hexa(0x08232E0C), light: hexa(0xFFFFFFF2),
    footer_bg: hex(0xE5EFF2), footer_icon: hex(0x445E67), footer_icon_on: hex(0x12232A),
    footer_icon_on_bg: hex(0xFAFEFE), control_track: hex(0x9CB7C0),
};

pub fn wcag_contrast_ratio(a: Color, b: Color) -> f32 {
    fn srgb_to_linear(c: f32) -> f32 {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    fn rel_luma(c: Color) -> f32 {
        0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
    }
    let la = rel_luma(a);
    let lb = rel_luma(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Colour roles: "colour follows the thing, not the screen".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorRole {
    /// Everything a track owns: clips, automation, device displays, Inspector swatch, Peek,
    /// sends, volume fill. Resolved from the track's own colour, never the theme.
    Track,
    /// Lake: selection and focus rings only (selected row, device outline, focused field).
    Selection,
    /// Clay: one primary action per area. Enforce with [`ClayBudget`].
    PrimaryAction,
    /// Moss: run / online. Status only.
    Run,
    /// Brass: loop / playhead. Status only.
    Playhead,
    /// Red: record. Status only.
    Record,
    /// Ink: active toggles, tabs, view switch (raised surface + ink, never blue).
    ActiveToggle,
    /// Neutral: section markers, master spectrum, rulers, grids.
    Neutral,
}

impl Palette {
    /// Parses a custom JSON theme palette (either legacy flat 30-token map or versioned `ThemePack`).
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        match serde_json::from_str::<Self>(json) {
            Ok(pal) => Ok(pal),
            Err(flat_err) => {
                if let Ok(manifest) = crate::theme_pack::ThemeManifest::from_json_str(json) {
                    Ok(manifest.resolved_palette())
                } else {
                    Err(flat_err)
                }
            }
        }
    }

    /// Serializes this palette as a pretty CSS-hex JSON theme file.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Whether this palette represents a dark surface theme (based on `sheet` luminance).
    pub fn is_dark(&self) -> bool {
        let luma = 0.2126 * self.sheet.r + 0.7152 * self.sheet.g + 0.0722 * self.sheet.b;
        luma < 0.35
    }

    /// Whether the Top Bar requires a `sheet` backing over `desk` to keep ink/sub contrast legible.
    pub fn topbar_needs_contrast_backing(&self) -> bool {
        wcag_contrast_ratio(self.ink, self.desk) < 7.0
            || wcag_contrast_ratio(self.sub, self.desk) < 4.5
    }

    /// Linearly interpolates every semantic token from `a` (`t = 0.0`) to `b` (`t = 1.0`)
    /// for 240 ms theme cross-fades.
    pub fn lerp(a: &Palette, b: &Palette, t: f32) -> Palette {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if t <= 0.0 {
            return *a;
        }
        if t >= 1.0 {
            return *b;
        }
        Palette {
            desk: a.desk.mix(b.desk, t),
            sheet: a.sheet.mix(b.sheet, t),
            sheet_2: a.sheet_2.mix(b.sheet_2, t),
            sheet_3: a.sheet_3.mix(b.sheet_3, t),
            canvas: a.canvas.mix(b.canvas, t),
            well: a.well.mix(b.well, t),
            raised: a.raised.mix(b.raised, t),
            line: a.line.mix(b.line, t),
            line_strong: a.line_strong.mix(b.line_strong, t),
            ink: a.ink.mix(b.ink, t),
            sub: a.sub.mix(b.sub, t),
            muted: a.muted.mix(b.muted, t),
            on_primary: a.on_primary.mix(b.on_primary, t),
            primary: a.primary.mix(b.primary, t),
            primary_soft: a.primary_soft.mix(b.primary_soft, t),
            select: a.select.mix(b.select, t),
            play: a.play.mix(b.play, t),
            play_on: a.play_on.mix(b.play_on, t),
            run: a.run.mix(b.run, t),
            playhead: a.playhead.mix(b.playhead, t),
            record: a.record.mix(b.record, t),
            shade: a.shade.mix(b.shade, t),
            shade_2: a.shade_2.mix(b.shade_2, t),
            shade_3: a.shade_3.mix(b.shade_3, t),
            light: a.light.mix(b.light, t),
            footer_bg: a.footer_bg.mix(b.footer_bg, t),
            footer_icon: a.footer_icon.mix(b.footer_icon, t),
            footer_icon_on: a.footer_icon_on.mix(b.footer_icon_on, t),
            footer_icon_on_bg: a.footer_icon_on_bg.mix(b.footer_icon_on_bg, t),
            control_track: a.control_track.mix(b.control_track, t),
        }
    }

    /// Resolves a role to a theme colour. `Track` needs the track colour, so it falls back to
    /// `muted` here; call [`clip_tint`] with the track's own colour instead.
    pub fn role(&self, role: ColorRole) -> Color {
        match role {
            ColorRole::Track | ColorRole::Neutral => self.muted,
            ColorRole::Selection => self.select,
            ColorRole::PrimaryAction => self.primary,
            ColorRole::Run => self.run,
            ColorRole::Playhead => self.playhead,
            ColorRole::Record => self.record,
            ColorRole::ActiveToggle => self.ink,
        }
    }
}

/// Structural guard for the "one Clay action per area" rule. Widgets claim the budget while
/// building a frame; a second claim in the same area is a design bug surfaced in debug builds.
#[derive(Debug, Default)]
pub struct ClayBudget {
    claimed: Vec<u64>,
}

impl ClayBudget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `false` when `area` already owns its primary action; render the loser neutral.
    pub fn claim(&mut self, area: u64) -> bool {
        if self.claimed.contains(&area) {
            return false;
        }
        self.claimed.push(area);
        true
    }

    pub fn reset(&mut self) {
        self.claimed.clear();
    }
}

/// User-owned 16-colour clip hue palette (D31): 8 primary studio hues + 8 soft studio hues.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClipHue {
    #[default]
    Blue,
    Green,
    Teal,
    Ochre,
    Orange,
    Rose,
    Violet,
    Slate,
    Sky,
    Mint,
    Aqua,
    Sand,
    Peach,
    Blush,
    Lavender,
    Mist,
}

impl ClipHue {
    pub const ALL: [ClipHue; 16] = [
        Self::Blue,
        Self::Green,
        Self::Teal,
        Self::Ochre,
        Self::Orange,
        Self::Rose,
        Self::Violet,
        Self::Slate,
        Self::Sky,
        Self::Mint,
        Self::Aqua,
        Self::Sand,
        Self::Peach,
        Self::Blush,
        Self::Lavender,
        Self::Mist,
    ];

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Blue => "钴蓝",
            Self::Green => "苔绿",
            Self::Teal => "青碧",
            Self::Ochre => "赭黄",
            Self::Orange => "赤陶",
            Self::Rose => "茜红",
            Self::Violet => "绛紫",
            Self::Slate => "岩灰",
            Self::Sky => "天青",
            Self::Mint => "薄荷",
            Self::Aqua => "浅汐",
            Self::Sand => "暖沙",
            Self::Peach => "杏橘",
            Self::Blush => "绯粉",
            Self::Lavender => "丁香",
            Self::Mist => "云灰",
        }
    }

    pub const fn label_en(self) -> &'static str {
        match self {
            Self::Blue => "Cobalt",
            Self::Green => "Moss",
            Self::Teal => "Teal",
            Self::Ochre => "Ochre",
            Self::Orange => "Terracotta",
            Self::Rose => "Crimson",
            Self::Violet => "Plum",
            Self::Slate => "Slate",
            Self::Sky => "Sky",
            Self::Mint => "Mint",
            Self::Aqua => "Aqua",
            Self::Sand => "Sand",
            Self::Peach => "Apricot",
            Self::Blush => "Blush",
            Self::Lavender => "Lavender",
            Self::Mist => "Mist",
        }
    }

    pub const fn color(self, theme: ThemeId) -> Color {
        let (light, dark) = match self {
            // 8 Primary studio hues
            Self::Blue => (0x3F82C4, 0x76B7F2),
            Self::Green => (0x448E58, 0x7BC68C),
            Self::Teal => (0x1B8E8C, 0x4EC9C4),
            Self::Ochre => (0xB88C30, 0xD8B05B),
            Self::Orange => (0xBD6B36, 0xEC9F6C),
            Self::Rose => (0xBF5373, 0xE286A1),
            Self::Violet => (0x7F61C2, 0xBC9FF0),
            Self::Slate => (0x62707D, 0x92A4B5),
            // 8 Soft studio hues
            Self::Sky => (0x5D9EC9, 0x92C8EC),
            Self::Mint => (0x63A67C, 0x96D4AC),
            Self::Aqua => (0x4CA3A8, 0x7ED1D6),
            Self::Sand => (0xC0A463, 0xDEC487),
            Self::Peach => (0xCC8A62, 0xEEB18D),
            Self::Blush => (0xC97A92, 0xEAA4B9),
            Self::Lavender => (0x9882CC, 0xCBB9F2),
            Self::Mist => (0x7F8D99, 0xABB8C4),
        };
        if theme.is_dark() {
            hex(dark)
        } else {
            hex(light)
        }
    }
}

/// Preserves user-chosen custom clip RGB hue and chroma unmodified across all themes.
pub fn adapt_custom_clip_color(color: Color, _theme: ThemeId) -> Color {
    color
}

/// D31 clip opacities: body 18 %, border 55 %, header 85 %, waveform 70 %, MIDI notes 85 %.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipTint {
    pub body: Color,
    pub border: Color,
    pub header: Color,
    pub waveform: Color,
    pub notes: Color,
}

pub const CLIP_BODY_ALPHA: f32 = 0.18;
pub const CLIP_BORDER_ALPHA: f32 = 0.55;
pub const CLIP_HEADER_ALPHA: f32 = 0.85;
pub const CLIP_WAVEFORM_ALPHA: f32 = 0.70;
pub const CLIP_NOTES_ALPHA: f32 = 0.85;

/// Derives every clip surface from one track/clip colour (D31).
pub fn clip_tint(color: Color) -> ClipTint {
    ClipTint {
        body: color.with_alpha(CLIP_BODY_ALPHA),
        border: color.with_alpha(CLIP_BORDER_ALPHA),
        header: color.with_alpha(CLIP_HEADER_ALPHA),
        waveform: color.with_alpha(CLIP_WAVEFORM_ALPHA),
        notes: color.with_alpha(CLIP_NOTES_ALPHA),
    }
}

/// Font role → bundled family. CJK falls back to OS fonts automatically.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontRole {
    #[default]
    Ui,
    Mono,
    DisplaySerif,
}

impl FontRole {
    pub const fn family(self) -> &'static str {
        match self {
            Self::Ui => "Geist",
            Self::Mono => "Geist Mono",
            Self::DisplaySerif => "Instrument Serif",
        }
    }
}

/// One step of the DAW type scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeStyle {
    pub role: FontRole,
    pub size: f32,
    pub weight: u16,
    pub line_height: f32,
    /// Letter spacing in em.
    pub tracking: f32,
    pub italic: bool,
    pub tabular: bool,
}

impl TypeStyle {
    const fn new(role: FontRole, size: f32, weight: u16, line_height: f32) -> Self {
        Self {
            role,
            size,
            weight,
            line_height,
            tracking: 0.0,
            italic: false,
            tabular: false,
        }
    }

    pub const fn with_weight(mut self, weight: u16) -> Self {
        self.weight = weight;
        self
    }

    pub const fn with_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

/// Calibrated DAW type scale. Line heights follow Apple's inverse rule: tighter as size grows.
pub mod type_scale {
    use super::{FontRole, TypeStyle};

    pub const TITLE_15: TypeStyle = TypeStyle {
        italic: true,
        tracking: -0.005,
        ..TypeStyle::new(FontRole::DisplaySerif, 15.0, 400, 18.0)
    };
    pub const DISPLAY_SERIF_13: TypeStyle = TypeStyle {
        italic: true,
        ..TypeStyle::new(FontRole::DisplaySerif, 13.5, 400, 16.0)
    };
    pub const TRANSPORT_LCD_17: TypeStyle = TypeStyle {
        tabular: true,
        ..TypeStyle::new(FontRole::Mono, 17.0, 500, 20.0)
    };
    pub const LABEL_13: TypeStyle = TypeStyle::new(FontRole::Ui, 13.0, 500, 16.0);
    pub const LABEL_12: TypeStyle = TypeStyle::new(FontRole::Ui, 12.0, 500, 15.0);
    pub const BODY_12: TypeStyle = TypeStyle::new(FontRole::Ui, 12.0, 400, 17.0);
    pub const READOUT_11: TypeStyle = TypeStyle {
        tabular: true,
        ..TypeStyle::new(FontRole::Mono, 11.0, 500, 14.0)
    };
    pub const MONO_10_5: TypeStyle = TypeStyle {
        tabular: true,
        ..TypeStyle::new(FontRole::Mono, 10.5, 400, 13.0)
    };
    pub const SMALL_10_5: TypeStyle = TypeStyle::new(FontRole::Ui, 10.5, 400, 13.0);
    pub const CAPTION_10: TypeStyle = TypeStyle {
        tracking: 0.01,
        ..TypeStyle::new(FontRole::Ui, 10.0, 500, 12.0)
    };
}

/// Corner radii by paper-on-desk hierarchy: floating sheets take 12px radius,
/// and overlays take a 10px float radius.
pub mod radius {
    pub const SHEET: f32 = 12.0;
    pub const CHIP: f32 = 3.0;
    pub const CONTROL: f32 = 4.0;
    pub const CARD: f32 = 6.0;
    pub const FLOAT: f32 = 10.0;
}

/// 4-pt spacing grid and paper-on-desk chrome metrics.
pub mod space {
    pub const S1: f32 = 4.0;
    pub const S2: f32 = 8.0;
    pub const S3: f32 = 12.0;
    pub const S4: f32 = 16.0;
    pub const S6: f32 = 24.0;
    pub const TOPBAR_H: f32 = 48.0;
    pub const FOOTER_H: f32 = 28.0;
    pub const TOOLBAR_H: f32 = 34.0;
    pub const TRACK_ROW_H: f32 = 54.0;
    pub const DESK_GUTTER: f32 = 8.0;
    pub const CONTROL_H: f32 = 24.0;
}
