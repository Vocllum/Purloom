use purloom_gfx::Color;

use crate::{FontRole, TextStyle, Weight};

pub const SHELL_BASE: Color = Color::rgb(0xEA, 0xEE, 0xF3);
pub const SHELL_INSET: Color = Color::rgb(0xE2, 0xE7, 0xEE);
pub const SURFACE_PANEL: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub const SURFACE_CANVAS: Color = Color::rgb(0xF7, 0xF9, 0xFB);
pub const SURFACE_RAISED: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub const SURFACE_HOVER: Color = Color::rgb(0xF0, 0xF3, 0xF7);
pub const SURFACE_ACTIVE: Color = Color::rgb(0xE4, 0xE9, 0xF1);
pub const BORDER_SUBTLE: Color = Color::rgb(0xD9, 0xDF, 0xE8);
pub const BORDER_STRONG: Color = Color::rgb(0xBA, 0xC3, 0xD0);
pub const TEXT_PRIMARY: Color = Color::rgb(0x11, 0x14, 0x1B);
pub const TEXT_SECONDARY: Color = Color::rgb(0x3B, 0x42, 0x52);
pub const TEXT_MUTED: Color = Color::rgb(0x52, 0x5B, 0x6B);
pub const TEXT_DISABLED: Color = Color::rgb(0x98, 0xA2, 0xB3);
pub const ACCENT_SELECTION: Color = Color::rgb(0x25, 0x63, 0xEB);
pub const ACCENT_PRIMARY: Color = Color::rgb(0x18, 0x1C, 0x24);
pub const ACCENT_RUN: Color = Color::rgb(0x0F, 0x9D, 0x68);
pub const TEXT_ON_PRIMARY: Color = Color::rgb(0xF8, 0xFA, 0xFC);
pub const ACCENT_PLAYHEAD: Color = Color::rgb(0xC9, 0x7A, 0x12);
pub const ACCENT_RECORD: Color = Color::rgb(0xDC, 0x38, 0x48);
pub const ACCENT_INFO: Color = Color::rgb(0x2B, 0x6C, 0xB0);
pub const RAISED_TOP: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub const RAISED_BOTTOM: Color = Color::rgb(0xF4, 0xF6, 0xFA);
pub const HIGHLIGHT: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub const SHADOW: Color = Color::rgb(0x0F, 0x17, 0x2A);
pub const INK: Color = TEXT_PRIMARY;
pub const MODAL_SCRIM: Color = Color {
    a: 0.42,
    ..TEXT_PRIMARY
};
pub const FIELD_SELECTION: Color = Color {
    a: 0.28,
    ..ACCENT_SELECTION
};

pub const TRACK_DRUMS: Color = Color::rgb(0x44, 0x8B, 0xCB);
pub const TRACK_INSTRUMENTS: Color = Color::rgb(0x80, 0x8F, 0x31);
pub const TRACK_GUITAR: Color = Color::rgb(0xC1, 0x98, 0x3A);
pub const TRACK_VOCAL: Color = Color::rgb(0xBD, 0x71, 0x38);
pub const TRACK_TEXTURE: Color = Color::rgb(0x92, 0x74, 0xC3);
pub const TRACK_TEAL: Color = Color::rgb(0x03, 0x9A, 0x97);
pub const TRACK_GREEN: Color = Color::rgb(0x4A, 0x9A, 0x5E);
pub const TRACK_RED: Color = Color::rgb(0xC4, 0x67, 0x61);
pub const TRACK_MASTER: Color = Color::rgb(0x4A, 0x4F, 0x58);

pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_6: f32 = 24.0;

pub const RADIUS_MARK: f32 = 2.0;
pub const RADIUS_CONTROL: f32 = 6.0;
pub const RADIUS_PANEL: f32 = 10.0;
pub const RADIUS_WINDOW: f32 = 12.0;
pub const RADIUS_PILL: f32 = 999.0;
pub const ISLAND_GAP: f32 = 8.0;
pub const ISLAND_RADIUS: f32 = 12.0;

pub const CONTROL_COMPACT: f32 = 24.0;
pub const CONTROL_STANDARD: f32 = 28.0;
pub const CONTROL_PRIMARY: f32 = 32.0;
pub const MIN_HIT_SLOP: f32 = 24.0;

pub const SCROLLBAR_MIN_THUMB: f32 = 24.0;
pub const SCROLLBAR_INSET: f32 = 2.0;
pub const SLIDER_SLOT: f32 = 4.0;
pub const SLIDER_THUMB_LENGTH: f32 = 10.0;
pub const SLIDER_THUMB_BREADTH: f32 = 22.0;
pub const ICON_SIZE: f32 = 12.0;
pub const ICON_STROKE: f32 = 2.0;

pub const TRACK_HEADER_WIDTH: f32 = 220.0;
pub const GROUP_INDENT_PX: f32 = 12.0;
pub const LAUNCHER_SCENE_WIDTH: f32 = 62.0;
pub const RULER_HEIGHT: f32 = 28.0;
pub const LOOP_BAR_HEIGHT: f32 = 10.0;
pub const TRACK_ROW_HEIGHT: f32 = 72.0;
pub const CLIP_INSET: f32 = 3.0;
pub const CLIP_NAME_HEIGHT: f32 = 16.0;
pub const ARRANGEMENT_BAR: f32 = 12.0;
pub const MIN_CLIP_LABEL_PX: f32 = 28.0;
pub const HATCH_SPACING: f32 = 7.0;
pub const CLIP_FILL_MIX: f32 = 0.30;
pub const WAVE_MIX: f32 = 0.45;
pub const BASELINE_ALPHA: f32 = 0.5;
pub const DRAG_THRESHOLD_PX: f32 = 4.0;
pub const EDGE_HANDLE_PX: f32 = 6.0;
pub const LOOP_PREVIEW_EDGE_PX: f32 = 2.0;
pub const DIMMED_ALPHA: f32 = 0.4;
pub const GHOST_FILL_ALPHA: f32 = 0.3;
pub const GHOST_BORDER_ALPHA: f32 = 0.5;
pub const GHOST_PLUS_ARM: f32 = 4.0;
pub const GHOST_PLUS_STROKE: f32 = 2.0;

const fn translucent(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

pub const GRID_LINE: Color = translucent(BORDER_SUBTLE, 0.7);
pub const GRID_BAR_LINE: Color = translucent(BORDER_STRONG, 0.9);
pub const RULER_BACKGROUND: Color = SURFACE_RAISED;
pub const LOOP_FILL: Color = translucent(ACCENT_INFO, 0.30);
pub const LOOP_EDGE: Color = ACCENT_INFO;
pub const LOOP_FILL_OFF: Color = translucent(TEXT_DISABLED, 0.30);
pub const LOOP_EDGE_OFF: Color = TEXT_DISABLED;
pub const HATCH_LINE: Color = translucent(TEXT_PRIMARY, 0.32);
pub const MISSING_FILL: Color = translucent(ACCENT_RECORD, 0.16);
pub const PLAY_START_MARK: Color = TEXT_PRIMARY;
pub const PLAYHEAD_GLOW: Color = translucent(ACCENT_PLAYHEAD, 0.16);
pub const GUIDE_LINE: Color = translucent(ACCENT_SELECTION, 0.5);
pub const MARQUEE_FILL: Color = translucent(ACCENT_SELECTION, 0.15);
pub const MARQUEE_BORDER: Color = ACCENT_SELECTION;

pub const STITCH_LINE: Color = translucent(HIGHLIGHT, 0.92);
pub const STITCH_DASH: f32 = 5.0;
pub const STITCH_GAP: f32 = 4.0;
pub const STITCH_WIDTH: f32 = 1.5;
pub const THREAD_LIGHT: Color = translucent(HIGHLIGHT, 0.26);
pub const THREAD_PERIOD: f32 = 3.0;
pub const TWILL_RIB: Color = translucent(SHADOW, 0.055);
pub const TWILL_TILE: u32 = 12;
pub const TWILL_RIB_PX: u32 = 4;
pub const PIXEL_SIZE: f32 = 4.0;
pub const PIXEL_GAP: f32 = 2.0;
pub const PIXEL_ON: Color = ACCENT_SELECTION;
pub const PIXEL_OFF: Color = translucent(SHADOW, 0.14);

pub const MENU_ROW_HEIGHT: f32 = 24.0;
pub const MENU_SEPARATOR_HEIGHT: f32 = 9.0;
pub const MENU_MIN_WIDTH: f32 = 160.0;
pub const MENU_MAX_WIDTH: f32 = 360.0;
pub const MENU_CHECK_RADIUS: f32 = 3.0;
pub const DROPDOWN_ARROW_WIDTH: f32 = 20.0;
pub const MODAL_TITLE_HEIGHT: f32 = 40.0;
pub const PREFERENCES_WIDTH: f32 = 1320.0;
pub const PREFERENCES_HEIGHT: f32 = 840.0;
pub const WELCOME_WIDTH: f32 = 1160.0;
pub const WELCOME_HEIGHT: f32 = 720.0;
pub const COMMAND_BAR_WIDTH: f32 = 720.0;
pub const COMMAND_BAR_INPUT_HEIGHT: f32 = 52.0;
pub const TOAST_HEIGHT: f32 = 34.0;
pub const TOAST_MIN_WIDTH: f32 = 24.0;
pub const TOAST_MAX_WIDTH: f32 = 420.0;
pub const TOAST_EDGE: f32 = 2.0;
pub const TOAST_BOTTOM_CLEARANCE: f32 = SPACE_4 + CONTROL_COMPACT;
pub const TOAST_MAX_LINES: usize = 3;
pub const TOAST_MAX_TOTAL_LINES: usize = 5;

pub const MENU_STRIP_HEIGHT: f32 = 30.0;
pub const TRANSPORT_HEIGHT: f32 = 52.0;
pub const STATUS_HEIGHT: f32 = 26.0;
pub const DOCK_HEIGHT: f32 = 188.0;
pub const DOCK_TALL: f32 = 360.0;
pub const PAGES_HEIGHT: f32 = 32.0;
/// Legacy browser width kept at 272 px for pre-R2 shell tests; R2 `Theme::layout.browser_width` is `LIBRARY_WIDTH` (300 px).
pub const BROWSER_WIDTH: f32 = 272.0;
pub const LIBRARY_WIDTH: f32 = 300.0;
pub const INSPECTOR_WIDTH: f32 = 272.0;
pub const MIN_PAGE_WIDTH: f32 = 480.0;
pub const TRANSPORT_BUTTON: f32 = 36.0;

pub const HOVER_SECONDS: f32 = 0.12;
pub const PRESS_SECONDS: f32 = 0.08;

const fn ui(size: f32, line_height: f32) -> TextStyle {
    TextStyle {
        size,
        line_height,
        role: FontRole::Ui,
        weight: Weight::Regular,
        tabular: false,
    }
}

pub const TEXT_10: TextStyle = ui(10.0, 14.0);
pub const TEXT_11: TextStyle = ui(11.0, 15.0);
pub const TEXT_12: TextStyle = ui(12.0, 16.0);
pub const TEXT_13: TextStyle = ui(13.0, 18.0);
pub const TEXT_15: TextStyle = ui(15.0, 20.0);
pub const TEXT_18: TextStyle = ui(18.0, 24.0);
pub const TEXT_28: TextStyle = ui(28.0, 34.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemePreset {
    #[default]
    Day,
    Night,
    Meadow,
    Tide,
}

impl ThemePreset {
    pub const ALL: [Self; 4] = [Self::Day, Self::Night, Self::Meadow, Self::Tide];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Day => "Day",
            Self::Night => "Night",
            Self::Meadow => "Meadow",
            Self::Tide => "Tide",
        }
    }

    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Night | Self::Tide)
    }

    pub const fn default_control_style(self) -> ControlStyle {
        match self {
            Self::Day => ControlStyle::Paper,
            Self::Night => ControlStyle::Moonlit,
            Self::Meadow => ControlStyle::Meadow,
            Self::Tide => ControlStyle::Tide,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ControlStyle {
    #[default]
    Paper,
    Moonlit,
    Meadow,
    Tide,
}

impl ControlStyle {
    pub const ALL: [Self; 4] = [Self::Paper, Self::Moonlit, Self::Meadow, Self::Tide];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Paper => "Paper",
            Self::Moonlit => "Moonlit",
            Self::Meadow => "Meadow",
            Self::Tide => "Tide",
        }
    }

    pub const fn to_craft(self) -> ControlCraft {
        match self {
            Self::Paper => ControlCraft::ArchitecturalPaper,
            Self::Moonlit => ControlCraft::MoonlitGlass,
            Self::Meadow => ControlCraft::OrganicBotanical,
            Self::Tide => ControlCraft::SeaGlass,
        }
    }
}

/// Focus-safe ambient backdrop motion mode (user-configurable in Preferences -> Theme).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AmbientBackdropMode {
    Off,
    #[default]
    Static,
    Calm,
}

impl AmbientBackdropMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Static, Self::Calm];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Static => "Static",
            Self::Calm => "Calm",
        }
    }
}

/// Theme-driven atmospheric backdrop motif painted strictly in outer shell gutters and welcome space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackdropKind {
    #[default]
    PaperGrain,
    LunarHalo,
    BotanicalMist,
    OceanWaves,
    /// Opt-in brushed hardware sheen reserved for future Anodized Aluminum themes (never default).
    BrushedMetal,
}

/// Controlled ambient backdrop specification (Axis 1 of the 3-axis theme material system).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropSpec {
    pub kind: BackdropKind,
    pub mode: AmbientBackdropMode,
    pub primary: Color,
    pub secondary: Color,
    pub accent_glint: Color,
    pub intensity: f32,
    pub focus_dim: f32,
}

impl BackdropSpec {
    pub const fn for_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::Day => Self {
                kind: BackdropKind::PaperGrain,
                mode: AmbientBackdropMode::Static,
                primary: Color::rgb(0xF2, 0xF5, 0xF9),
                secondary: Color::rgb(0xE3, 0xE8, 0xF0),
                accent_glint: Color::rgb(0xFF, 0xFF, 0xFF),
                intensity: 0.75,
                focus_dim: 0.65,
            },
            ThemePreset::Night => Self {
                kind: BackdropKind::LunarHalo,
                mode: AmbientBackdropMode::Static,
                primary: Color::rgb(0x0D, 0x11, 0x1A),
                secondary: Color::rgb(0x08, 0x0A, 0x0F),
                accent_glint: Color::rgb(0x60, 0xA5, 0xFA),
                intensity: 0.85,
                focus_dim: 0.55,
            },
            ThemePreset::Meadow => Self {
                kind: BackdropKind::BotanicalMist,
                mode: AmbientBackdropMode::Static,
                primary: Color::rgb(0xEB, 0xF2, 0xED),
                secondary: Color::rgb(0xD8, 0xE5, 0xDC),
                accent_glint: Color::rgb(0x14, 0x78, 0x57),
                intensity: 0.80,
                focus_dim: 0.55,
            },
            ThemePreset::Tide => Self {
                kind: BackdropKind::OceanWaves,
                mode: AmbientBackdropMode::Calm,
                primary: Color::rgb(0x0A, 0x1E, 0x2E),
                secondary: Color::rgb(0x04, 0x0E, 0x17),
                accent_glint: Color::rgb(0x38, 0xBD, 0xF8),
                intensity: 0.92,
                focus_dim: 0.45,
            },
        }
    }
}

/// Theme-specific tactile widget craft personality (Axis 2 of the 3-axis theme material system).
/// Includes an extensible `AnodizedAluminum` slot for future opt-in hardware theme packs (never default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ControlCraft {
    #[default]
    ArchitecturalPaper,
    MoonlitGlass,
    OrganicBotanical,
    SeaGlass,
    AnodizedAluminum,
}

impl ControlCraft {
    pub const fn for_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::Day => Self::ArchitecturalPaper,
            ThemePreset::Night => Self::MoonlitGlass,
            ThemePreset::Meadow => Self::OrganicBotanical,
            ThemePreset::Tide => Self::SeaGlass,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ArchitecturalPaper => "Architectural Paper",
            Self::MoonlitGlass => "Moonlit Glass",
            Self::OrganicBotanical => "Organic Botanical",
            Self::SeaGlass => "Sea Glass",
            Self::AnodizedAluminum => "Anodized Aluminum",
        }
    }
}

/// Work-focus protection guardrails for ambient backdrops and translucent overlays (Axis 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusGuard {
    pub dim_ambient_while_editing: bool,
    pub pause_motion_on_reduced_motion: bool,
    pub solid_popovers_on_reduced_transparency: bool,
}

impl Default for FocusGuard {
    fn default() -> Self {
        Self {
            dim_ambient_while_editing: true,
            pause_motion_on_reduced_motion: true,
            solid_popovers_on_reduced_transparency: true,
        }
    }
}

/// Perceptual Lightness / Chroma / Hue adjustment applied to UI chrome tokens.
/// Never applied to `UserClipPalette` (D31 / Addendum §1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LchAdjust {
    /// Clamped to `[-0.25, 0.25]`.
    pub lightness_delta: f32,
    /// Clamped to `[0.0, 1.5]`.
    pub chroma_scale: f32,
    /// Wrapped into `[-180.0, 180.0]`.
    pub hue_shift_deg: f32,
}

impl LchAdjust {
    pub const LIGHTNESS_MIN: f32 = -0.25;
    pub const LIGHTNESS_MAX: f32 = 0.25;
    pub const CHROMA_MIN: f32 = 0.0;
    pub const CHROMA_MAX: f32 = 1.5;
    pub const HUE_MIN: f32 = -180.0;
    pub const HUE_MAX: f32 = 180.0;

    pub const IDENTITY: Self = Self {
        lightness_delta: 0.0,
        chroma_scale: 1.0,
        hue_shift_deg: 0.0,
    };

    pub const fn new(lightness_delta: f32, chroma_scale: f32, hue_shift_deg: f32) -> Self {
        Self {
            lightness_delta,
            chroma_scale,
            hue_shift_deg,
        }
    }

    pub fn clamped(self) -> Self {
        let lightness_delta = if self.lightness_delta.is_nan() {
            0.0
        } else {
            self.lightness_delta
                .clamp(Self::LIGHTNESS_MIN, Self::LIGHTNESS_MAX)
        };
        let chroma_scale = if self.chroma_scale.is_nan() {
            1.0
        } else {
            self.chroma_scale.clamp(Self::CHROMA_MIN, Self::CHROMA_MAX)
        };
        let hue_shift_deg = wrap_hue_deg(self.hue_shift_deg);
        Self {
            lightness_delta,
            chroma_scale,
            hue_shift_deg,
        }
    }

    pub fn is_identity(self) -> bool {
        let c = self.clamped();
        c.lightness_delta.abs() <= 1.0e-6
            && (c.chroma_scale - 1.0).abs() <= 1.0e-6
            && c.hue_shift_deg.abs() <= 1.0e-6
    }

    /// Deterministically transforms `color` in perceptual OKLCH space with smooth sRGB gamut clamping.
    pub fn apply(self, color: Color) -> Color {
        let adj = self.clamped();
        if adj.is_identity() {
            return color;
        }
        let (l, c, h) = srgb_to_oklch(color);
        let next_l = (l + adj.lightness_delta).clamp(0.0, 1.0);
        let next_c = (c * adj.chroma_scale).max(0.0);
        let next_h = h + adj.hue_shift_deg.to_radians();
        oklch_to_srgb_clamped(next_l, next_c, next_h, color.a)
    }
}

impl Default for LchAdjust {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// Surface material & blur policy (D29, D33).
/// Opaque surfaces by default; translucency and blur are OFF unless opted in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialPolicy {
    /// D29: theme-scoped; `false` by default and forced `false` behind `PreferencesOverlay`.
    pub allow_glass_blur: bool,
    pub blur_radius: f32,
    pub paper_grain: f32,
    /// D33: default `1.0` for `2 / 4 / 8 / 12 / 999`.
    pub radius_scale: f32,
}

impl MaterialPolicy {
    pub const MAX_BLUR_RADIUS: f32 = 32.0;
    pub const MAX_RADIUS_SCALE: f32 = 2.0;

    pub const fn opaque() -> Self {
        Self {
            allow_glass_blur: false,
            blur_radius: 0.0,
            paper_grain: 0.0,
            radius_scale: 1.0,
        }
    }

    pub fn clamped(self) -> Self {
        let blur_radius = if self.blur_radius.is_nan() {
            0.0
        } else {
            self.blur_radius.clamp(0.0, Self::MAX_BLUR_RADIUS)
        };
        let paper_grain = if self.paper_grain.is_nan() {
            0.0
        } else {
            self.paper_grain.clamp(0.0, 1.0)
        };
        let radius_scale = if self.radius_scale.is_nan() {
            1.0
        } else {
            self.radius_scale.clamp(0.0, Self::MAX_RADIUS_SCALE)
        };
        Self {
            allow_glass_blur: self.allow_glass_blur,
            blur_radius,
            paper_grain,
            radius_scale,
        }
    }

    pub fn effective_blur_radius(self) -> f32 {
        let c = self.clamped();
        if c.allow_glass_blur {
            c.blur_radius
        } else {
            0.0
        }
    }

    /// D29 live-preview rule: backdrop behind Settings/Preferences overlay is never blurred.
    pub fn behind_preferences_overlay(self) -> Self {
        Self {
            allow_glass_blur: false,
            blur_radius: 0.0,
            ..self.clamped()
        }
    }

    pub fn scaled_radius(self, base: f32) -> f32 {
        if !base.is_finite() || base <= 0.0 {
            return 0.0;
        }
        if base >= RADIUS_PILL {
            return RADIUS_PILL;
        }
        let scale = self.clamped().radius_scale;
        if (scale - 1.0).abs() <= 1.0e-6 {
            base
        } else {
            (base * scale).clamp(0.0, RADIUS_PILL)
        }
    }
}

impl Default for MaterialPolicy {
    fn default() -> Self {
        Self::opaque()
    }
}

/// Complete semantic chrome palette for a UI theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SemanticPalette {
    pub shell_base: Color,
    pub shell_inset: Color,
    pub surface_panel: Color,
    pub surface_canvas: Color,
    pub surface_raised: Color,
    pub surface_floating: Color,
    pub surface_hover: Color,
    pub surface_active: Color,
    pub raised_top: Color,
    pub raised_bottom: Color,
    pub border_subtle: Color,
    pub border_strong: Color,
    pub border_focus: Color,
    pub highlight: Color,
    pub shadow: Color,
    pub modal_scrim: Color,
    pub field_selection: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub text_disabled: Color,
    pub text_on_primary: Color,
    pub text_on_selection: Color,
    pub accent_selection: Color,
    pub accent_primary: Color,
    pub accent_run: Color,
    pub accent_playhead: Color,
    pub accent_record: Color,
    pub accent_info: Color,
    pub accent_modulation: Color,
    pub accent_automation_override: Color,
    pub state_run: Color,
    pub state_queued: Color,
    pub state_rec: Color,
    pub state_warn: Color,
    pub load_ok: Color,
    pub load_warn: Color,
    pub load_crit: Color,
    pub alias_highlight: Color,
    pub scrim_override: Color,
    pub latency_ok: Color,
    pub latency_warn: Color,
    pub signal_audio: Color,
    pub signal_control: Color,
    pub signal_event: Color,
    pub signal_audio_rate_mod: Color,
    pub grid_line: Color,
    pub grid_bar_line: Color,
    pub ruler_background: Color,
    pub loop_fill: Color,
    pub loop_edge: Color,
    pub loop_fill_off: Color,
    pub loop_edge_off: Color,
    pub hatch_line: Color,
    pub missing_fill: Color,
    pub play_start_mark: Color,
    pub playhead_glow: Color,
    pub guide_line: Color,
    pub marquee_fill: Color,
    pub marquee_border: Color,
    pub stitch_line: Color,
    pub thread_light: Color,
    pub twill_rib: Color,
    pub pixel_on: Color,
    pub pixel_off: Color,
}

impl SemanticPalette {
    pub const fn day() -> Self {
        Self {
            shell_base: SHELL_BASE,
            shell_inset: SHELL_INSET,
            surface_panel: SURFACE_PANEL,
            surface_canvas: SURFACE_CANVAS,
            surface_raised: SURFACE_RAISED,
            surface_floating: SURFACE_RAISED,
            surface_hover: SURFACE_HOVER,
            surface_active: SURFACE_ACTIVE,
            raised_top: RAISED_TOP,
            raised_bottom: RAISED_BOTTOM,
            border_subtle: BORDER_SUBTLE,
            border_strong: BORDER_STRONG,
            border_focus: ACCENT_SELECTION,
            highlight: HIGHLIGHT,
            shadow: SHADOW,
            modal_scrim: MODAL_SCRIM,
            field_selection: FIELD_SELECTION,
            text_primary: TEXT_PRIMARY,
            text_secondary: TEXT_SECONDARY,
            text_muted: TEXT_MUTED,
            text_disabled: TEXT_DISABLED,
            text_on_primary: TEXT_ON_PRIMARY,
            text_on_selection: HIGHLIGHT,
            accent_selection: ACCENT_SELECTION,
            accent_primary: ACCENT_PRIMARY,
            accent_run: ACCENT_RUN,
            accent_playhead: ACCENT_PLAYHEAD,
            accent_record: ACCENT_RECORD,
            accent_info: ACCENT_INFO,
            accent_modulation: Color::rgb(0x1B, 0x7A, 0x78),
            accent_automation_override: ACCENT_PLAYHEAD,
            state_run: ACCENT_RUN,
            state_queued: ACCENT_INFO,
            state_rec: ACCENT_RECORD,
            state_warn: ACCENT_PLAYHEAD,
            load_ok: ACCENT_RUN,
            load_warn: ACCENT_PLAYHEAD,
            load_crit: ACCENT_RECORD,
            alias_highlight: ACCENT_SELECTION,
            scrim_override: translucent(SHELL_BASE, 0.35),
            latency_ok: TEXT_SECONDARY,
            latency_warn: ACCENT_PLAYHEAD,
            signal_audio: Color::rgb(0x3D, 0x62, 0x80),
            signal_control: Color::rgb(0x9A, 0x6B, 0x24),
            signal_event: Color::rgb(0x74, 0x56, 0x99),
            signal_audio_rate_mod: Color::rgb(0x1B, 0x7A, 0x78),
            grid_line: GRID_LINE,
            grid_bar_line: GRID_BAR_LINE,
            ruler_background: RULER_BACKGROUND,
            loop_fill: LOOP_FILL,
            loop_edge: LOOP_EDGE,
            loop_fill_off: LOOP_FILL_OFF,
            loop_edge_off: LOOP_EDGE_OFF,
            hatch_line: HATCH_LINE,
            missing_fill: MISSING_FILL,
            play_start_mark: PLAY_START_MARK,
            playhead_glow: PLAYHEAD_GLOW,
            guide_line: GUIDE_LINE,
            marquee_fill: MARQUEE_FILL,
            marquee_border: MARQUEE_BORDER,
            stitch_line: STITCH_LINE,
            thread_light: THREAD_LIGHT,
            twill_rib: TWILL_RIB,
            pixel_on: PIXEL_ON,
            pixel_off: PIXEL_OFF,
        }
    }

    pub const fn night() -> Self {
        let shell_base = Color::rgb(0x0B, 0x0E, 0x14);
        let shell_inset = Color::rgb(0x07, 0x0A, 0x0F);
        let surface_panel = Color::rgb(0x13, 0x18, 0x22);
        let surface_canvas = Color::rgb(0x0E, 0x12, 0x1A);
        let surface_raised = Color::rgb(0x1B, 0x22, 0x30);
        let surface_floating = Color::rgb(0x1F, 0x27, 0x37);
        let surface_hover = Color::rgb(0x23, 0x2C, 0x3E);
        let surface_active = Color::rgb(0x2C, 0x37, 0x4D);
        let border_subtle = Color::rgb(0x22, 0x2B, 0x3B);
        let border_strong = Color::rgb(0x36, 0x43, 0x59);
        let text_primary = Color::rgb(0xF3, 0xF6, 0xFA);
        let text_secondary = Color::rgb(0xBD, 0xC7, 0xD6);
        let text_muted = Color::rgb(0x95, 0xA3, 0xB8);
        let text_disabled = Color::rgb(0x5E, 0x6B, 0x80);
        let accent_selection = Color::rgb(0x60, 0xA5, 0xFA);
        let accent_primary = Color::rgb(0xE8, 0xEE, 0xF7);
        let accent_run = Color::rgb(0x34, 0xD3, 0x99);
        let accent_playhead = Color::rgb(0xFB, 0xBF, 0x24);
        let accent_record = Color::rgb(0xF8, 0x71, 0x71);
        let accent_info = Color::rgb(0x60, 0xA5, 0xFA);
        let accent_modulation = Color::rgb(0x5E, 0xEA, 0xD4);
        let highlight = Color::rgb(0xF0, 0xF5, 0xFF);
        let shadow = Color::rgb(0x02, 0x04, 0x08);
        Self {
            shell_base,
            shell_inset,
            surface_panel,
            surface_canvas,
            surface_raised,
            surface_floating,
            surface_hover,
            surface_active,
            raised_top: Color::rgb(0x22, 0x2B, 0x3C),
            raised_bottom: Color::rgb(0x17, 0x1E, 0x2B),
            border_subtle,
            border_strong,
            border_focus: accent_selection,
            highlight,
            shadow,
            modal_scrim: translucent(shadow, 0.58),
            field_selection: translucent(accent_selection, 0.30),
            text_primary,
            text_secondary,
            text_muted,
            text_disabled,
            text_on_primary: shell_inset,
            text_on_selection: shell_inset,
            accent_selection,
            accent_primary,
            accent_run,
            accent_playhead,
            accent_record,
            accent_info,
            accent_modulation,
            accent_automation_override: accent_playhead,
            state_run: accent_run,
            state_queued: accent_info,
            state_rec: accent_record,
            state_warn: accent_playhead,
            load_ok: accent_run,
            load_warn: accent_playhead,
            load_crit: accent_record,
            alias_highlight: accent_selection,
            scrim_override: translucent(shell_base, 0.35),
            latency_ok: text_secondary,
            latency_warn: accent_playhead,
            signal_audio: Color::rgb(0x60, 0xA5, 0xFA),
            signal_control: Color::rgb(0xFB, 0xBF, 0x24),
            signal_event: Color::rgb(0xC0, 0x84, 0xFC),
            signal_audio_rate_mod: accent_modulation,
            grid_line: translucent(border_subtle, 0.65),
            grid_bar_line: translucent(border_strong, 0.78),
            ruler_background: surface_panel,
            loop_fill: translucent(accent_info, 0.22),
            loop_edge: accent_info,
            loop_fill_off: translucent(text_disabled, 0.22),
            loop_edge_off: text_disabled,
            hatch_line: translucent(text_primary, 0.22),
            missing_fill: translucent(accent_record, 0.18),
            play_start_mark: text_primary,
            playhead_glow: translucent(accent_playhead, 0.20),
            guide_line: translucent(accent_selection, 0.55),
            marquee_fill: translucent(accent_selection, 0.16),
            marquee_border: accent_selection,
            stitch_line: translucent(highlight, 0.72),
            thread_light: translucent(highlight, 0.18),
            twill_rib: translucent(highlight, 0.04),
            pixel_on: accent_selection,
            pixel_off: translucent(highlight, 0.14),
        }
    }

    pub const fn meadow() -> Self {
        let shell_base = Color::rgb(0xE3, 0xEB, 0xE5);
        let shell_inset = Color::rgb(0xDA, 0xE5, 0xDD);
        let surface_panel = Color::rgb(0xFA, 0xFC, 0xFA);
        let surface_canvas = Color::rgb(0xF2, 0xF6, 0xF3);
        let surface_raised = Color::rgb(0xFF, 0xFF, 0xFF);
        let surface_floating = Color::rgb(0xFF, 0xFF, 0xFF);
        let surface_hover = Color::rgb(0xEC, 0xF2, 0xEE);
        let surface_active = Color::rgb(0xE1, 0xEA, 0xE4);
        let border_subtle = Color::rgb(0xCE, 0xDA, 0xD2);
        let border_strong = Color::rgb(0xAD, 0xBE, 0xB3);
        let text_primary = Color::rgb(0x13, 0x21, 0x18);
        let text_secondary = Color::rgb(0x31, 0x45, 0x38);
        let text_muted = Color::rgb(0x44, 0x59, 0x4B);
        let text_disabled = Color::rgb(0x8A, 0x9E, 0x91);
        let accent_selection = Color::rgb(0x14, 0x78, 0x57);
        let accent_primary = Color::rgb(0x1C, 0x3F, 0x2D);
        let accent_run = Color::rgb(0x16, 0x8F, 0x59);
        let accent_playhead = Color::rgb(0xB4, 0x76, 0x16);
        let accent_record = Color::rgb(0xCF, 0x3E, 0x44);
        let accent_info = Color::rgb(0x28, 0x6F, 0x8A);
        let accent_modulation = Color::rgb(0x14, 0x84, 0x72);
        let highlight = Color::rgb(0xFF, 0xFF, 0xFF);
        let shadow = Color::rgb(0x11, 0x24, 0x19);
        Self {
            shell_base,
            shell_inset,
            surface_panel,
            surface_canvas,
            surface_raised,
            surface_floating,
            surface_hover,
            surface_active,
            raised_top: Color::rgb(0xFF, 0xFF, 0xFF),
            raised_bottom: Color::rgb(0xF1, 0xF6, 0xF2),
            border_subtle,
            border_strong,
            border_focus: accent_selection,
            highlight,
            shadow,
            modal_scrim: translucent(shadow, 0.38),
            field_selection: translucent(accent_selection, 0.24),
            text_primary,
            text_secondary,
            text_muted,
            text_disabled,
            text_on_primary: Color::rgb(0xF8, 0xFC, 0xF9),
            text_on_selection: Color::rgb(0xFF, 0xFF, 0xFF),
            accent_selection,
            accent_primary,
            accent_run,
            accent_playhead,
            accent_record,
            accent_info,
            accent_modulation,
            accent_automation_override: accent_playhead,
            state_run: accent_run,
            state_queued: accent_info,
            state_rec: accent_record,
            state_warn: accent_playhead,
            load_ok: accent_run,
            load_warn: accent_playhead,
            load_crit: accent_record,
            alias_highlight: accent_selection,
            scrim_override: translucent(shell_base, 0.35),
            latency_ok: text_secondary,
            latency_warn: accent_playhead,
            signal_audio: Color::rgb(0x28, 0x6F, 0x8A),
            signal_control: Color::rgb(0xB4, 0x76, 0x16),
            signal_event: Color::rgb(0x6D, 0x52, 0x99),
            signal_audio_rate_mod: accent_modulation,
            grid_line: translucent(border_subtle, 0.65),
            grid_bar_line: translucent(border_strong, 0.80),
            ruler_background: surface_raised,
            loop_fill: translucent(accent_info, 0.24),
            loop_edge: accent_info,
            loop_fill_off: translucent(text_disabled, 0.24),
            loop_edge_off: text_disabled,
            hatch_line: translucent(text_primary, 0.26),
            missing_fill: translucent(accent_record, 0.16),
            play_start_mark: text_primary,
            playhead_glow: translucent(accent_playhead, 0.16),
            guide_line: translucent(accent_selection, 0.5),
            marquee_fill: translucent(accent_selection, 0.14),
            marquee_border: accent_selection,
            stitch_line: translucent(highlight, 0.90),
            thread_light: translucent(highlight, 0.26),
            twill_rib: translucent(shadow, 0.045),
            pixel_on: accent_selection,
            pixel_off: translucent(shadow, 0.14),
        }
    }

    pub const fn tide() -> Self {
        let shell_base = Color::rgb(0x07, 0x14, 0x1E);
        let shell_inset = Color::rgb(0x05, 0x0E, 0x16);
        let surface_panel = Color::rgb(0x0E, 0x22, 0x31);
        let surface_canvas = Color::rgb(0x0A, 0x19, 0x25);
        let surface_raised = Color::rgb(0x15, 0x31, 0x45);
        let surface_floating = Color::rgb(0x18, 0x38, 0x4E);
        let surface_hover = Color::rgb(0x1C, 0x3F, 0x56);
        let surface_active = Color::rgb(0x22, 0x4B, 0x65);
        let border_subtle = Color::rgb(0x1E, 0x41, 0x58);
        let border_strong = Color::rgb(0x2F, 0x5D, 0x7A);
        let text_primary = Color::rgb(0xEB, 0xF7, 0xFC);
        let text_secondary = Color::rgb(0xB8, 0xD7, 0xE4);
        let text_muted = Color::rgb(0x8E, 0xBB, 0xD0);
        let text_disabled = Color::rgb(0x52, 0x77, 0x8A);
        let accent_selection = Color::rgb(0x38, 0xBD, 0xF8);
        let accent_primary = Color::rgb(0xB8, 0xED, 0xFF);
        let accent_run = Color::rgb(0x34, 0xD3, 0x99);
        let accent_playhead = Color::rgb(0xFB, 0xBF, 0x24);
        let accent_record = Color::rgb(0xFB, 0x71, 0x85);
        let accent_info = Color::rgb(0x38, 0xBD, 0xF8);
        let accent_modulation = Color::rgb(0x2D, 0xD4, 0xBF);
        let highlight = Color::rgb(0xE0, 0xF7, 0xFF);
        let shadow = Color::rgb(0x02, 0x08, 0x0D);
        Self {
            shell_base,
            shell_inset,
            surface_panel,
            surface_canvas,
            surface_raised,
            surface_floating,
            surface_hover,
            surface_active,
            raised_top: Color::rgb(0x1A, 0x3A, 0x50),
            raised_bottom: Color::rgb(0x11, 0x28, 0x39),
            border_subtle,
            border_strong,
            border_focus: accent_selection,
            highlight,
            shadow,
            modal_scrim: translucent(shadow, 0.56),
            field_selection: translucent(accent_selection, 0.30),
            text_primary,
            text_secondary,
            text_muted,
            text_disabled,
            text_on_primary: shell_inset,
            text_on_selection: shell_inset,
            accent_selection,
            accent_primary,
            accent_run,
            accent_playhead,
            accent_record,
            accent_info,
            accent_modulation,
            accent_automation_override: accent_playhead,
            state_run: accent_run,
            state_queued: accent_info,
            state_rec: accent_record,
            state_warn: accent_playhead,
            load_ok: accent_run,
            load_warn: accent_playhead,
            load_crit: accent_record,
            alias_highlight: accent_selection,
            scrim_override: translucent(shell_base, 0.35),
            latency_ok: text_secondary,
            latency_warn: accent_playhead,
            signal_audio: Color::rgb(0x38, 0xBD, 0xF8),
            signal_control: Color::rgb(0xFB, 0xBF, 0x24),
            signal_event: Color::rgb(0xC0, 0x84, 0xFC),
            signal_audio_rate_mod: accent_modulation,
            grid_line: translucent(border_subtle, 0.65),
            grid_bar_line: translucent(border_strong, 0.78),
            ruler_background: surface_panel,
            loop_fill: translucent(accent_info, 0.24),
            loop_edge: accent_info,
            loop_fill_off: translucent(text_disabled, 0.24),
            loop_edge_off: text_disabled,
            hatch_line: translucent(text_primary, 0.22),
            missing_fill: translucent(accent_record, 0.18),
            play_start_mark: text_primary,
            playhead_glow: translucent(accent_playhead, 0.20),
            guide_line: translucent(accent_selection, 0.55),
            marquee_fill: translucent(accent_selection, 0.18),
            marquee_border: accent_selection,
            stitch_line: translucent(highlight, 0.72),
            thread_light: translucent(highlight, 0.20),
            twill_rib: translucent(highlight, 0.045),
            pixel_on: accent_selection,
            pixel_off: translucent(highlight, 0.14),
        }
    }

    pub const fn for_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::Day => Self::day(),
            ThemePreset::Night => Self::night(),
            ThemePreset::Meadow => Self::meadow(),
            ThemePreset::Tide => Self::tide(),
        }
    }

    pub fn adjusted(self, adjust: LchAdjust) -> Self {
        let adj = adjust.clamped();
        if adj.is_identity() {
            return self;
        }
        let m = |color: Color| adj.apply(color);
        let mut out = Self {
            shell_base: m(self.shell_base),
            shell_inset: m(self.shell_inset),
            surface_panel: m(self.surface_panel),
            surface_canvas: m(self.surface_canvas),
            surface_raised: m(self.surface_raised),
            surface_floating: m(self.surface_floating),
            surface_hover: m(self.surface_hover),
            surface_active: m(self.surface_active),
            raised_top: m(self.raised_top),
            raised_bottom: m(self.raised_bottom),
            border_subtle: m(self.border_subtle),
            border_strong: m(self.border_strong),
            border_focus: m(self.border_focus),
            highlight: m(self.highlight),
            shadow: m(self.shadow),
            modal_scrim: m(self.modal_scrim),
            field_selection: m(self.field_selection),
            text_primary: m(self.text_primary),
            text_secondary: m(self.text_secondary),
            text_muted: m(self.text_muted),
            text_disabled: m(self.text_disabled),
            text_on_primary: self.text_on_primary,
            text_on_selection: self.text_on_selection,
            accent_selection: m(self.accent_selection),
            accent_primary: m(self.accent_primary),
            accent_run: m(self.accent_run),
            accent_playhead: m(self.accent_playhead),
            accent_record: m(self.accent_record),
            accent_info: m(self.accent_info),
            accent_modulation: m(self.accent_modulation),
            accent_automation_override: m(self.accent_automation_override),
            state_run: m(self.state_run),
            state_queued: m(self.state_queued),
            state_rec: m(self.state_rec),
            state_warn: m(self.state_warn),
            load_ok: m(self.load_ok),
            load_warn: m(self.load_warn),
            load_crit: m(self.load_crit),
            alias_highlight: m(self.alias_highlight),
            scrim_override: m(self.scrim_override),
            latency_ok: m(self.latency_ok),
            latency_warn: m(self.latency_warn),
            signal_audio: m(self.signal_audio),
            signal_control: m(self.signal_control),
            signal_event: m(self.signal_event),
            signal_audio_rate_mod: m(self.signal_audio_rate_mod),
            grid_line: m(self.grid_line),
            grid_bar_line: m(self.grid_bar_line),
            ruler_background: m(self.ruler_background),
            loop_fill: m(self.loop_fill),
            loop_edge: m(self.loop_edge),
            loop_fill_off: m(self.loop_fill_off),
            loop_edge_off: m(self.loop_edge_off),
            hatch_line: m(self.hatch_line),
            missing_fill: m(self.missing_fill),
            play_start_mark: m(self.play_start_mark),
            playhead_glow: m(self.playhead_glow),
            guide_line: m(self.guide_line),
            marquee_fill: m(self.marquee_fill),
            marquee_border: m(self.marquee_border),
            stitch_line: m(self.stitch_line),
            thread_light: m(self.thread_light),
            twill_rib: m(self.twill_rib),
            pixel_on: m(self.pixel_on),
            pixel_off: m(self.pixel_off),
        };
        out.text_on_primary = best_text_on(
            out.accent_primary,
            Color::rgb(0xFD, 0xFC, 0xF9),
            Color::rgb(0x0E, 0x13, 0x1A),
        );
        out.text_on_selection = best_text_on(
            out.accent_selection,
            Color::rgb(0xFF, 0xFF, 0xFF),
            Color::rgb(0x0E, 0x13, 0x1A),
        );
        out
    }
}

/// 13 fine-grained component tokens (`control/*`, `footer/*`, `meter/*`) per R2 §3.1 & Addendum §3.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComponentTokens {
    pub control_fill: Color,
    pub control_fill_hover: Color,
    pub control_fill_on: Color,
    pub control_ink: Color,
    pub control_border: Color,
    pub footer_bg: Color,
    pub footer_text: Color,
    pub footer_hint: Color,
    pub footer_divider: Color,
    pub meter_low: Color,
    pub meter_mid: Color,
    pub meter_high: Color,
    pub meter_clip: Color,
}

impl ComponentTokens {
    pub const TOKEN_COUNT: usize = 13;

    pub const fn from_palette(palette: &SemanticPalette) -> Self {
        Self {
            control_fill: palette.surface_raised,
            control_fill_hover: palette.surface_hover,
            control_fill_on: palette.surface_active,
            control_ink: palette.text_primary,
            control_border: palette.border_subtle,
            footer_bg: palette.surface_panel,
            footer_text: palette.text_primary,
            footer_hint: palette.text_muted,
            footer_divider: palette.border_subtle,
            meter_low: palette.accent_run,
            meter_mid: palette.accent_playhead,
            meter_high: palette.accent_record,
            meter_clip: palette.accent_record,
        }
    }

    pub fn adjusted(self, adjust: LchAdjust) -> Self {
        let adj = adjust.clamped();
        if adj.is_identity() {
            return self;
        }
        let m = |color: Color| adj.apply(color);
        Self {
            control_fill: m(self.control_fill),
            control_fill_hover: m(self.control_fill_hover),
            control_fill_on: m(self.control_fill_on),
            control_ink: m(self.control_ink),
            control_border: m(self.control_border),
            footer_bg: m(self.footer_bg),
            footer_text: m(self.footer_text),
            footer_hint: m(self.footer_hint),
            footer_divider: m(self.footer_divider),
            meter_low: m(self.meter_low),
            meter_mid: m(self.meter_mid),
            meter_high: m(self.meter_high),
            meter_clip: m(self.meter_clip),
        }
    }

    pub fn with_overrides(self, overrides: &ThemeOverrides) -> Self {
        Self {
            control_fill: overrides.control_fill.unwrap_or(self.control_fill),
            control_fill_hover: overrides
                .control_fill_hover
                .unwrap_or(self.control_fill_hover),
            control_fill_on: overrides.control_fill_on.unwrap_or(self.control_fill_on),
            control_ink: overrides.control_ink.unwrap_or(self.control_ink),
            control_border: overrides.control_border.unwrap_or(self.control_border),
            footer_bg: overrides.footer_bg.unwrap_or(self.footer_bg),
            footer_text: overrides.footer_text.unwrap_or(self.footer_text),
            footer_hint: overrides.footer_hint.unwrap_or(self.footer_hint),
            footer_divider: overrides.footer_divider.unwrap_or(self.footer_divider),
            meter_low: overrides.meter_low.unwrap_or(self.meter_low),
            meter_mid: overrides.meter_mid.unwrap_or(self.meter_mid),
            meter_high: overrides.meter_high.unwrap_or(self.meter_high),
            meter_clip: overrides.meter_clip.unwrap_or(self.meter_clip),
        }
    }
}

/// Declarative, data-only token overrides for user/community theme extensions (zero executable code).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ThemeOverrides {
    pub control_fill: Option<Color>,
    pub control_fill_hover: Option<Color>,
    pub control_fill_on: Option<Color>,
    pub control_ink: Option<Color>,
    pub control_border: Option<Color>,
    pub footer_bg: Option<Color>,
    pub footer_text: Option<Color>,
    pub footer_hint: Option<Color>,
    pub footer_divider: Option<Color>,
    pub meter_low: Option<Color>,
    pub meter_mid: Option<Color>,
    pub meter_high: Option<Color>,
    pub meter_clip: Option<Color>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadiusScale {
    pub mark: f32,
    pub control: f32,
    pub panel: f32,
    pub window: f32,
    pub pill: f32,
}

impl Default for RadiusScale {
    fn default() -> Self {
        Self {
            mark: RADIUS_MARK,
            control: RADIUS_CONTROL,
            panel: RADIUS_PANEL,
            window: RADIUS_WINDOW,
            pill: RADIUS_PILL,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpacingScale {
    pub s1: f32,
    pub s2: f32,
    pub s3: f32,
    pub s4: f32,
    pub s6: f32,
}

impl Default for SpacingScale {
    fn default() -> Self {
        Self {
            s1: SPACE_1,
            s2: SPACE_2,
            s3: SPACE_3,
            s4: SPACE_4,
            s6: SPACE_6,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypographyScale {
    pub t10: TextStyle,
    pub t11: TextStyle,
    pub t12: TextStyle,
    pub t13: TextStyle,
    pub t15: TextStyle,
    pub t18: TextStyle,
    pub t28: TextStyle,
}

impl Default for TypographyScale {
    fn default() -> Self {
        Self {
            t10: TEXT_10,
            t11: TEXT_11,
            t12: TEXT_12,
            t13: TEXT_13,
            t15: TEXT_15,
            t18: TEXT_18,
            t28: TEXT_28,
        }
    }
}

/// R2 canonical layout metrics exposed on `Theme` (e.g. `browser_width = 300.0` per PANE-2 / M2b).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutTokens {
    pub inspector_width: f32,
    pub browser_width: f32,
    pub track_header_width: f32,
    pub launcher_scene_width: f32,
    pub group_indent_px: f32,
    pub min_hit_slop: f32,
}

impl Default for LayoutTokens {
    fn default() -> Self {
        Self {
            inspector_width: INSPECTOR_WIDTH,
            browser_width: LIBRARY_WIDTH,
            track_header_width: 236.0,
            launcher_scene_width: LAUNCHER_SCENE_WIDTH,
            group_indent_px: GROUP_INDENT_PX,
            min_hit_slop: MIN_HIT_SLOP,
        }
    }
}

/// Indexed handle into `UserClipPalette` (`0..8` = `Primary8`, `8..16` = `Soft8`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClipColor(pub u8);

impl ClipColor {
    pub const fn new(index: u8) -> Self {
        Self(index % 16)
    }

    pub const fn bank(self) -> ClipPaletteBank {
        if (self.0 % 16) < 8 {
            ClipPaletteBank::Primary8
        } else {
            ClipPaletteBank::Soft8
        }
    }

    pub const fn slot(self) -> usize {
        (self.0 % 8) as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipPaletteBank {
    #[default]
    Primary8,
    Soft8,
}

impl ClipPaletteBank {
    pub const ALL: [Self; 2] = [Self::Primary8, Self::Soft8];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Primary8 => "Primary 8",
            Self::Soft8 => "Soft 8",
        }
    }
}

/// A user-owned track/clip color swatch with mandatory text label (color is never the sole cue).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipSwatch {
    pub name: &'static str,
    pub short_label: &'static str,
    pub color: Color,
}

/// Standard clip layer opacity scale (R2 §3.1 & Addendum §3: 0.18 / 0.55 / 0.85 / 0.70 / 0.85).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipAlphas {
    pub body: f32,
    pub border: f32,
    pub header: f32,
    pub waveform: f32,
    pub notes: f32,
}

impl ClipAlphas {
    pub const STANDARD: Self = Self {
        body: 0.18,
        border: 0.55,
        header: 0.85,
        waveform: 0.70,
        notes: 0.85,
    };
}

impl Default for ClipAlphas {
    fn default() -> Self {
        Self::STANDARD
    }
}

/// Resolved clip colors for painting on a specific canvas background, with contrast-safe label ink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipAppearance {
    pub body: Color,
    pub border: Color,
    pub header: Color,
    pub header_text: Color,
    pub waveform: Color,
    pub notes: Color,
    pub swatch_label: &'static str,
}

/// Decoupled 8+8 user clip & track palette (Primary8 + Soft8).
/// Owned by the user/project; never modified by UI theme presets or `LchAdjust`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UserClipPalette {
    pub primary8: [ClipSwatch; 8],
    pub soft8: [ClipSwatch; 8],
    pub alphas: ClipAlphas,
}

impl UserClipPalette {
    pub const fn standard() -> Self {
        Self {
            primary8: [
                ClipSwatch {
                    name: "Cobalt",
                    short_label: "CBL",
                    color: TRACK_DRUMS,
                },
                ClipSwatch {
                    name: "Olive",
                    short_label: "OLV",
                    color: TRACK_INSTRUMENTS,
                },
                ClipSwatch {
                    name: "Ochre",
                    short_label: "OCH",
                    color: TRACK_GUITAR,
                },
                ClipSwatch {
                    name: "Terracotta",
                    short_label: "TRC",
                    color: TRACK_VOCAL,
                },
                ClipSwatch {
                    name: "Violet",
                    short_label: "VLT",
                    color: TRACK_TEXTURE,
                },
                ClipSwatch {
                    name: "Teal",
                    short_label: "TEL",
                    color: TRACK_TEAL,
                },
                ClipSwatch {
                    name: "Emerald",
                    short_label: "EMR",
                    color: TRACK_GREEN,
                },
                ClipSwatch {
                    name: "Crimson",
                    short_label: "CRM",
                    color: TRACK_RED,
                },
            ],
            soft8: [
                ClipSwatch {
                    name: "Mist Blue",
                    short_label: "MST",
                    color: Color::rgb(0x6E, 0xA4, 0xD2),
                },
                ClipSwatch {
                    name: "Sage Leaf",
                    short_label: "SAG",
                    color: Color::rgb(0x9C, 0xA9, 0x62),
                },
                ClipSwatch {
                    name: "Sand Gold",
                    short_label: "SND",
                    color: Color::rgb(0xCF, 0xAE, 0x67),
                },
                ClipSwatch {
                    name: "Apricot Clay",
                    short_label: "APR",
                    color: Color::rgb(0xCE, 0x91, 0x68),
                },
                ClipSwatch {
                    name: "Lavender",
                    short_label: "LAV",
                    color: Color::rgb(0xAE, 0x97, 0xD3),
                },
                ClipSwatch {
                    name: "Sea Glass",
                    short_label: "SEA",
                    color: Color::rgb(0x52, 0xB3, 0xB1),
                },
                ClipSwatch {
                    name: "Mint Moss",
                    short_label: "MNT",
                    color: Color::rgb(0x74, 0xB4, 0x84),
                },
                ClipSwatch {
                    name: "Rose Clay",
                    short_label: "ROS",
                    color: Color::rgb(0xD2, 0x8B, 0x86),
                },
            ],
            alphas: ClipAlphas::STANDARD,
        }
    }

    pub const fn bank(&self, bank: ClipPaletteBank) -> &[ClipSwatch; 8] {
        match bank {
            ClipPaletteBank::Primary8 => &self.primary8,
            ClipPaletteBank::Soft8 => &self.soft8,
        }
    }

    pub const fn swatch(&self, bank: ClipPaletteBank, index: usize) -> ClipSwatch {
        self.bank(bank)[index % 8]
    }

    pub const fn get(&self, color: ClipColor) -> ClipSwatch {
        self.swatch(color.bank(), color.slot())
    }

    pub const fn color(&self, bank: ClipPaletteBank, index: usize) -> Color {
        self.swatch(bank, index).color
    }

    pub const fn label(&self, bank: ClipPaletteBank, index: usize) -> &'static str {
        self.swatch(bank, index).name
    }

    pub const fn all_swatches(&self) -> [ClipSwatch; 16] {
        [
            self.primary8[0],
            self.primary8[1],
            self.primary8[2],
            self.primary8[3],
            self.primary8[4],
            self.primary8[5],
            self.primary8[6],
            self.primary8[7],
            self.soft8[0],
            self.soft8[1],
            self.soft8[2],
            self.soft8[3],
            self.soft8[4],
            self.soft8[5],
            self.soft8[6],
            self.soft8[7],
        ]
    }

    pub fn resolve(&self, bank: ClipPaletteBank, index: usize, canvas_bg: Color) -> ClipAppearance {
        let swatch = self.swatch(bank, index);
        self.resolve_color(swatch.color, swatch.name, canvas_bg)
    }

    pub fn resolve_color(
        &self,
        color: Color,
        swatch_label: &'static str,
        canvas_bg: Color,
    ) -> ClipAppearance {
        let header = color.with_alpha(self.alphas.header);
        let composited_header = composite_over(header, canvas_bg);
        let preferred = best_text_on(
            composited_header,
            Color::rgb(0xFF, 0xFF, 0xFF),
            Color::rgb(0x11, 0x14, 0x18),
        );
        let header_text = if contrast_ratio(preferred, composited_header) >= 4.5 {
            preferred
        } else {
            best_text_on(
                composited_header,
                Color::rgb(0xFF, 0xFF, 0xFF),
                Color::rgb(0x00, 0x00, 0x00),
            )
        };
        ClipAppearance {
            body: color.with_alpha(self.alphas.body),
            border: color.with_alpha(self.alphas.border),
            header,
            header_text,
            waveform: color.with_alpha(self.alphas.waveform),
            notes: color.with_alpha(self.alphas.notes),
            swatch_label,
        }
    }
}

impl Default for UserClipPalette {
    fn default() -> Self {
        Self::standard()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeManifest {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub preset: ThemePreset,
    pub control_style: ControlStyle,
    pub lch: LchAdjust,
    pub material: MaterialPolicy,
    pub clip_bank: ClipPaletteBank,
    pub signed: bool,
}

impl ThemeManifest {
    pub fn to_theme(&self) -> Theme {
        Theme::from_preset(self.preset)
            .with_control_style(self.control_style)
            .with_lch(self.lch)
            .with_material(self.material)
            .with_clip_bank(self.clip_bank)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContrastCheck {
    pub name: &'static str,
    pub ratio: f32,
    pub min_required: f32,
}

impl ContrastCheck {
    pub fn passed(self) -> bool {
        self.ratio >= self.min_required
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeContrastReport {
    pub checks: Vec<ContrastCheck>,
    pub min_ratio: f32,
    pub passes_aa: bool,
}

/// WCAG 2.1 relative luminance for an sRGB `Color` (`0.0..=1.0`).
pub fn relative_luminance(color: Color) -> f32 {
    let r = srgb_channel_to_linear(color.r.clamp(0.0, 1.0));
    let g = srgb_channel_to_linear(color.g.clamp(0.0, 1.0));
    let b = srgb_channel_to_linear(color.b.clamp(0.0, 1.0));
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG 2.1 contrast ratio in `[1.0, 21.0]`.
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Alpha-composites `fg` over opaque `bg` in sRGB space.
pub fn composite_over(fg: Color, bg: Color) -> Color {
    let a = if fg.a.is_nan() {
        0.0
    } else {
        fg.a.clamp(0.0, 1.0)
    };
    Color {
        r: fg.r * a + bg.r * (1.0 - a),
        g: fg.g * a + bg.g * (1.0 - a),
        b: fg.b * a + bg.b * (1.0 - a),
        a: 1.0,
    }
}

/// Chooses whichever of `light` or `dark` yields the higher contrast ratio against `background`.
pub fn best_text_on(background: Color, light: Color, dark: Color) -> Color {
    if contrast_ratio(light, background) >= contrast_ratio(dark, background) {
        light
    } else {
        dark
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub preset: ThemePreset,
    pub control_style: ControlStyle,
    pub craft: ControlCraft,
    pub backdrop: BackdropSpec,
    pub focus_guard: FocusGuard,
    pub lch: LchAdjust,
    pub material: MaterialPolicy,
    pub palette: SemanticPalette,
    pub components: ComponentTokens,
    pub radii: RadiusScale,
    pub spacing: SpacingScale,
    pub typography: TypographyScale,
    pub layout: LayoutTokens,
    pub clip_palette: UserClipPalette,
    pub clip_bank: ClipPaletteBank,
}

impl Theme {
    pub fn from_preset(preset: ThemePreset) -> Self {
        let palette = SemanticPalette::for_preset(preset);
        let components = ComponentTokens::from_palette(&palette);
        Self {
            preset,
            control_style: preset.default_control_style(),
            craft: ControlCraft::for_preset(preset),
            backdrop: BackdropSpec::for_preset(preset),
            focus_guard: FocusGuard::default(),
            lch: LchAdjust::IDENTITY,
            material: MaterialPolicy::opaque(),
            palette,
            components,
            radii: RadiusScale::default(),
            spacing: SpacingScale::default(),
            typography: TypographyScale::default(),
            layout: LayoutTokens::default(),
            clip_palette: UserClipPalette::standard(),
            clip_bank: ClipPaletteBank::Primary8,
        }
    }

    pub fn day() -> Self {
        Self::from_preset(ThemePreset::Day)
    }

    pub fn night() -> Self {
        Self::from_preset(ThemePreset::Night)
    }

    pub fn meadow() -> Self {
        Self::from_preset(ThemePreset::Meadow)
    }

    pub fn tide() -> Self {
        Self::from_preset(ThemePreset::Tide)
    }

    /// Rebuilds semantic and component chrome tokens with `adjust` applied.
    /// `UserClipPalette` is strictly preserved untouched.
    pub fn with_lch(&self, adjust: LchAdjust) -> Self {
        let lch = adjust.clamped();
        let base_palette = SemanticPalette::for_preset(self.preset);
        let palette = base_palette.adjusted(lch);
        let components = ComponentTokens::from_palette(&palette);
        Self {
            lch,
            palette,
            components,
            ..self.clone()
        }
    }

    pub fn with_control_style(&self, control_style: ControlStyle) -> Self {
        Self {
            control_style,
            craft: control_style.to_craft(),
            ..self.clone()
        }
    }

    pub fn with_craft(&self, craft: ControlCraft) -> Self {
        let mut backdrop = self.backdrop;
        if craft == ControlCraft::AnodizedAluminum {
            backdrop.kind = BackdropKind::BrushedMetal;
        }
        Self {
            craft,
            backdrop,
            ..self.clone()
        }
    }

    pub fn with_ambient_mode(&self, mode: AmbientBackdropMode) -> Self {
        let mut backdrop = self.backdrop;
        backdrop.mode = mode;
        Self {
            backdrop,
            ..self.clone()
        }
    }

    pub fn with_focus_guard(&self, focus_guard: FocusGuard) -> Self {
        Self {
            focus_guard,
            ..self.clone()
        }
    }

    pub fn with_material(&self, material: MaterialPolicy) -> Self {
        Self {
            material: material.clamped(),
            ..self.clone()
        }
    }

    pub fn with_component_overrides(&self, components: ComponentTokens) -> Self {
        Self {
            components,
            ..self.clone()
        }
    }

    pub fn with_overrides(&self, overrides: &ThemeOverrides) -> Self {
        Self {
            components: self.components.with_overrides(overrides),
            ..self.clone()
        }
    }

    pub fn with_clip_bank(&self, clip_bank: ClipPaletteBank) -> Self {
        Self {
            clip_bank,
            ..self.clone()
        }
    }

    pub fn radius(&self, base: f32) -> f32 {
        self.material.scaled_radius(base)
    }

    pub fn group_indent(&self, group_depth: u16) -> f32 {
        f32::from(group_depth) * self.layout.group_indent_px
    }

    pub fn is_dark(&self) -> bool {
        relative_luminance(self.palette.surface_panel) < 0.25
    }

    pub fn contrast_report(&self) -> ThemeContrastReport {
        let p = &self.palette;
        let checks = vec![
            ContrastCheck {
                name: "primary on panel",
                ratio: contrast_ratio(p.text_primary, p.surface_panel),
                min_required: 4.5,
            },
            ContrastCheck {
                name: "primary on canvas",
                ratio: contrast_ratio(p.text_primary, p.surface_canvas),
                min_required: 4.5,
            },
            ContrastCheck {
                name: "primary on raised",
                ratio: contrast_ratio(p.text_primary, p.surface_raised),
                min_required: 4.5,
            },
            ContrastCheck {
                name: "secondary on panel",
                ratio: contrast_ratio(p.text_secondary, p.surface_panel),
                min_required: 4.5,
            },
            ContrastCheck {
                name: "muted on panel",
                ratio: contrast_ratio(p.text_muted, p.surface_panel),
                min_required: 4.5,
            },
            ContrastCheck {
                name: "muted on shell",
                ratio: contrast_ratio(p.text_muted, p.shell_base),
                min_required: 4.5,
            },
            ContrastCheck {
                name: "on_primary on primary",
                ratio: contrast_ratio(p.text_on_primary, p.accent_primary),
                min_required: 4.5,
            },
            ContrastCheck {
                name: "on_selection on selection",
                ratio: contrast_ratio(p.text_on_selection, p.accent_selection),
                min_required: 4.5,
            },
        ];
        let min_ratio = checks.iter().map(|c| c.ratio).fold(f32::INFINITY, f32::min);
        let passes_aa = checks.iter().all(|c| c.passed());
        ThemeContrastReport {
            checks,
            min_ratio,
            passes_aa,
        }
    }

    pub fn manifest(&self, id: &str, name: &str, author: &str, version: &str) -> ThemeManifest {
        ThemeManifest {
            id: id.to_owned(),
            name: name.to_owned(),
            author: author.to_owned(),
            version: version.to_owned(),
            preset: self.preset,
            control_style: self.control_style,
            lch: self.lch,
            material: self.material,
            clip_bank: self.clip_bank,
            signed: false,
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::day()
    }
}

fn wrap_hue_deg(deg: f32) -> f32 {
    if !deg.is_finite() {
        return 0.0;
    }
    let wrapped = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped == -180.0 && deg > 0.0 {
        180.0
    } else if wrapped == 0.0 {
        0.0
    } else {
        wrapped
    }
}

fn srgb_channel_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_channel_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Converts an sRGB `Color` into perceptual `(L, C, h_rad)` in OKLCH space.
pub fn to_oklch(color: Color) -> (f32, f32, f32) {
    srgb_to_oklch(color)
}

/// Converts perceptual `(L, C, h_rad)` in OKLCH space into a gamut-clamped opaque sRGB `Color`.
pub fn from_oklch(l: f32, c: f32, h_rad: f32) -> Color {
    let l = if l.is_nan() { 0.0 } else { l.clamp(0.0, 1.0) };
    let c = if c.is_nan() { 0.0 } else { c.max(0.0) };
    let h = if h_rad.is_finite() { h_rad } else { 0.0 };
    oklch_to_srgb_clamped(l, c, h, 1.0)
}

fn srgb_to_oklch(color: Color) -> (f32, f32, f32) {
    let r = srgb_channel_to_linear(color.r.clamp(0.0, 1.0));
    let g = srgb_channel_to_linear(color.g.clamp(0.0, 1.0));
    let b = srgb_channel_to_linear(color.b.clamp(0.0, 1.0));

    let l = 0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    let ok_l = 0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_;
    let ok_a = 1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_;
    let ok_b = 0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_;

    let chroma = ok_a.hypot(ok_b);
    let hue = ok_b.atan2(ok_a);
    (ok_l, chroma, hue)
}

fn oklch_to_linear_rgb(l: f32, c: f32, h: f32) -> (f32, f32, f32) {
    let a = c * h.cos();
    let b = c * h.sin();

    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let bl = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    (r, g, bl)
}

fn in_linear_srgb_gamut((r, g, b): (f32, f32, f32)) -> bool {
    const EPS: f32 = 1.0e-5;
    let range = -EPS..=1.0 + EPS;
    range.contains(&r) && range.contains(&g) && range.contains(&b)
}

fn oklch_to_srgb_clamped(l: f32, c: f32, h: f32, alpha: f32) -> Color {
    if l <= 0.0 {
        return Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: alpha,
        };
    }
    if l >= 1.0 {
        return Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: alpha,
        };
    }
    let raw = oklch_to_linear_rgb(l, c, h);
    let (r, g, b) = if in_linear_srgb_gamut(raw) {
        raw
    } else {
        // Binary search maximum in-gamut chroma preserving perceptual lightness & hue.
        let (mut lo, mut hi) = (0.0_f32, c);
        for _ in 0..16 {
            let mid = 0.5 * (lo + hi);
            if in_linear_srgb_gamut(oklch_to_linear_rgb(l, mid, h)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        oklch_to_linear_rgb(l, lo, h)
    };
    Color {
        r: linear_channel_to_srgb(r),
        g: linear_channel_to_srgb(g),
        b: linear_channel_to_srgb(b),
        a: alpha,
    }
}
