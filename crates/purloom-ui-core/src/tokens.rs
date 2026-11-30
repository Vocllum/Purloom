//! Figma design tokens: five theme palettes (Day, Night, Meadow, Tide, Anodized Aluminum),
//! type scale, radii, spacing, clip colours (D31) and the colour-role rules from
//! `Components & Motion`.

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

/// The five shipped themes. Default is Day, matching the Figma primary frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ThemeId {
    #[default]
    Day,
    Night,
    Meadow,
    Tide,
    Aluminum,
}

impl ThemeId {
    pub const ALL: [ThemeId; 5] = [
        Self::Day,
        Self::Night,
        Self::Meadow,
        Self::Tide,
        Self::Aluminum,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Day => "Day",
            Self::Night => "Night",
            Self::Meadow => "Meadow",
            Self::Tide => "Tide",
            Self::Aluminum => "Aluminum",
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
            Self::Aluminum => &ALUMINUM,
        }
    }

    pub const fn has_backdrop_shader(self) -> bool {
        !matches!(self, Self::Aluminum)
    }

    /// `BackdropShader` variant id understood by `purloom-gfx`.
    pub const fn backdrop_variant(self) -> u32 {
        match self {
            Self::Day | Self::Aluminum => 0,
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
            "aluminum" | "aluminium" => Ok(Self::Aluminum),
            other => Err(format!("unknown theme: {other}")),
        }
    }
}

/// Every semantic colour token from the Figma variable table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub desk: Color,
    pub sheet: Color,
    pub sheet_2: Color,
    pub sheet_3: Color,
    pub canvas: Color,
    pub well: Color,
    pub raised: Color,
    pub line: Color,
    pub line_strong: Color,
    pub ink: Color,
    pub sub: Color,
    pub muted: Color,
    pub on_primary: Color,
    /// Clay: one primary action per area.
    pub primary: Color,
    pub primary_soft: Color,
    /// Lake: selection only.
    pub select: Color,
    pub play: Color,
    pub play_on: Color,
    /// Moss: run / online / low meter.
    pub run: Color,
    /// Brass: loop / playhead / hot meter.
    pub playhead: Color,
    pub record: Color,
    pub shade: Color,
    pub shade_2: Color,
    pub shade_3: Color,
    pub light: Color,
    pub footer_bg: Color,
    pub footer_icon: Color,
    pub footer_icon_on: Color,
    pub footer_icon_on_bg: Color,
    pub control_track: Color,
}

#[rustfmt::skip]
pub const DAY: Palette = Palette {
    desk: hex(0xE8E5DE), sheet: hex(0xF9F7F2), sheet_2: hex(0xF3F1EB), sheet_3: hex(0xEEEBE4),
    canvas: hex(0xFCFBF8), well: hex(0xEFECE5), raised: hex(0xFFFFFF),
    line: hex(0xDEDAD2), line_strong: hex(0xC6C1B7),
    ink: hex(0x1D2026), sub: hex(0x3D424B), muted: hex(0x5C616B), on_primary: hex(0xFDFCF9),
    primary: hex(0xA44D37), primary_soft: hex(0xF3DDD4), select: hex(0x2C6A82),
    play: hex(0x2B2925), play_on: hex(0xFBFAF6),
    run: hex(0x557A3A), playhead: hex(0xA07A2A), record: hex(0xC2442E),
    shade: hexa(0x46341824), shade_2: hexa(0x46341814), shade_3: hexa(0x4634180B), light: hexa(0xFFFFFFF2),
    footer_bg: hex(0xF3F1EB), footer_icon: hex(0x5C616B), footer_icon_on: hex(0x1D2026),
    footer_icon_on_bg: hex(0xFFFFFF), control_track: hex(0xC6C1B7),
};

#[rustfmt::skip]
pub const NIGHT: Palette = Palette {
    desk: hex(0x11151E), sheet: hex(0x1C212C), sheet_2: hex(0x202633), sheet_3: hex(0x232A37),
    canvas: hex(0x171C26), well: hex(0x141923), raised: hex(0x29303D),
    line: hex(0x2A313E), line_strong: hex(0x3B4452),
    ink: hex(0xE7EBF2), sub: hex(0xB9C0CC), muted: hex(0x9299A7), on_primary: hex(0x11151E),
    primary: hex(0xE2947A), primary_soft: hex(0x3D2824), select: hex(0x8FBAD8),
    play: hex(0xD8DEEC), play_on: hex(0x141824),
    run: hex(0x9CC08A), playhead: hex(0xDCC88F), record: hex(0xE37B62),
    shade: hexa(0x03060C8C), shade_2: hexa(0x03060C52), shade_3: hexa(0x03060C2E), light: hexa(0xDFE8FF12),
    footer_bg: hex(0x202633), footer_icon: hex(0x9299A7), footer_icon_on: hex(0xE7EBF2),
    footer_icon_on_bg: hex(0x29303D), control_track: hex(0x3B4452),
};

#[rustfmt::skip]
pub const MEADOW: Palette = Palette {
    desk: hex(0xD8DCBC), sheet: hex(0xF6F5E5), sheet_2: hex(0xEFF0DA), sheet_3: hex(0xE7E9D1),
    canvas: hex(0xFAF9EC), well: hex(0xE5E8CF), raised: hex(0xFDFDF6),
    line: hex(0xD2D8BA), line_strong: hex(0xBFC8A8),
    ink: hex(0x262C1D), sub: hex(0x4C573E), muted: hex(0x58604D), on_primary: hex(0xFBFDF5),
    primary: hex(0x4F672C), primary_soft: hex(0xDCE6C4), select: hex(0x3D7C84),
    play: hex(0x4F672C), play_on: hex(0xFBFCF3),
    run: hex(0x5E8A36), playhead: hex(0xB38B2E), record: hex(0xC25B3A),
    shade: hexa(0x3E4A2229), shade_2: hexa(0x3E4A2217), shade_3: hexa(0x3E4A220D), light: hexa(0xFFFFFFF2),
    footer_bg: hex(0xEFF0DA), footer_icon: hex(0x58604D), footer_icon_on: hex(0x262C1D),
    footer_icon_on_bg: hex(0xFDFDF6), control_track: hex(0xBFC8A8),
};

#[rustfmt::skip]
pub const TIDE: Palette = Palette {
    desk: hex(0xD6E7EB), sheet: hex(0xF4F8F7), sheet_2: hex(0xEAF1F1), sheet_3: hex(0xE1ECEC),
    canvas: hex(0xF7FBFB), well: hex(0xDFE9EA), raised: hex(0xFCFEFE),
    line: hex(0xC6D6DA), line_strong: hex(0xB3C5CC),
    ink: hex(0x18282E), sub: hex(0x40555D), muted: hex(0x4E5F66), on_primary: hex(0xFFF9F5),
    primary: hex(0x904839), primary_soft: hex(0xF1D4C2), select: hex(0x2F8299),
    play: hex(0x1D6670), play_on: hex(0xF3FAFA),
    run: hex(0x3F8F7A), playhead: hex(0xC59A3E), record: hex(0xD0654C),
    shade: hexa(0x1F435029), shade_2: hexa(0x1F435017), shade_3: hexa(0x1F43500D), light: hexa(0xFFFFFFF2),
    footer_bg: hex(0xEAF1F1), footer_icon: hex(0x4E5F66), footer_icon_on: hex(0x18282E),
    footer_icon_on_bg: hex(0xFCFEFE), control_track: hex(0xB3C5CC),
};

#[rustfmt::skip]
pub const ALUMINUM: Palette = Palette {
    desk: hex(0xCDD3DA), sheet: hex(0xE8ECF0), sheet_2: hex(0xDFE4EA), sheet_3: hex(0xD6DCE3),
    canvas: hex(0xEEF1F4), well: hex(0xCFD5DD), raised: hex(0xF4F6F9),
    line: hex(0xBCC3CC), line_strong: hex(0x9FA8B4),
    ink: hex(0x171B21), sub: hex(0x39414C), muted: hex(0x4B5562), on_primary: hex(0xFAFBFD),
    primary: hex(0xA84B31), primary_soft: hex(0xECD9D2), select: hex(0x2B6B8E),
    play: hex(0x22272F), play_on: hex(0xF4F6F9),
    run: hex(0x3F7E4E), playhead: hex(0xA57A25), record: hex(0xC43E2B),
    shade: hexa(0x10182428), shade_2: hexa(0x10182416), shade_3: hexa(0x1018240C), light: hexa(0xFFFFFFEB),
    footer_bg: hex(0xDFE4EA), footer_icon: hex(0x4B5562), footer_icon_on: hex(0x171B21),
    footer_icon_on_bg: hex(0xF4F6F9), control_track: hex(0x9FA8B4),
};

/// Colour roles: "colour follows the thing, not the screen".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorRole {
    /// Everything a track owns: clips, automation, device displays, Inspector swatch, Peek,
    /// sends, volume fill. Resolved from the track's own colour, never the theme.
    Track,
    /// Lake: selection only (selected row, device outline, focused field).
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

/// User-owned clip hues (D31): identical hue in every theme, tone adapts for dark themes.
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
}

impl ClipHue {
    pub const ALL: [ClipHue; 8] = [
        Self::Blue,
        Self::Green,
        Self::Teal,
        Self::Ochre,
        Self::Orange,
        Self::Rose,
        Self::Violet,
        Self::Slate,
    ];

    pub const fn color(self, theme: ThemeId) -> Color {
        let (light, dark) = match self {
            Self::Blue => (0x448BCB, 0x7DBDFA),
            Self::Green => (0x4A9A5E, 0x82CB92),
            Self::Teal => (0x039A97, 0x50CEC9),
            Self::Ochre => (0xC1983A, 0xD8B260),
            Self::Orange => (0xBD7138, 0xEEA471),
            Self::Rose => (0xC45B7A, 0xE389A4),
            Self::Violet => (0x8668C9, 0xC2A7F4),
            Self::Slate => (0x6A7885, 0x97A8B8),
        };
        if theme.is_dark() {
            hex(dark)
        } else {
            hex(light)
        }
    }
}

/// Adapts a custom (picker) clip colour for dark themes: same hue, lifted tone.
pub fn adapt_custom_clip_color(color: Color, theme: ThemeId) -> Color {
    if theme.is_dark() {
        color
            .mix(Color::rgb(0xFF, 0xFF, 0xFF), 0.32)
            .with_alpha(color.a)
    } else {
        color
    }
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

/// One step of the Figma type scale.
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

/// Figma type scale. Line heights follow Apple's inverse rule: tighter as size grows.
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

/// Corner radii by hierarchy (bigger surfaces read rounder; never one radius for all).
pub mod radius {
    pub const CHIP: f32 = 4.0;
    pub const CONTROL: f32 = 6.0;
    pub const CARD: f32 = 8.0;
    pub const SHEET: f32 = 10.0;
    pub const FLOAT: f32 = 12.0;
}

/// 4-pt spacing grid and fixed chrome metrics measured from the 1920×1080 Figma frames.
pub mod space {
    pub const S1: f32 = 4.0;
    pub const S2: f32 = 8.0;
    pub const S3: f32 = 12.0;
    pub const S4: f32 = 16.0;
    pub const S6: f32 = 24.0;
    pub const TITLEBAR_H: f32 = 54.0;
    pub const FOOTER_H: f32 = 36.0;
    pub const TOOLBAR_H: f32 = 40.0;
    pub const TRACK_ROW_H: f32 = 54.0;
    pub const DESK_GUTTER: f32 = 8.0;
    pub const CONTROL_H: f32 = 24.0;
}
