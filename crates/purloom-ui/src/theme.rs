use purloom_gfx::Color;

use crate::{FontRole, TextStyle, Weight};

pub const SHELL_BASE: Color = Color::rgb(0xE8, 0xE5, 0xDE);
pub const SHELL_INSET: Color = Color::rgb(0xEF, 0xEC, 0xE5);
pub const SURFACE_PANEL: Color = Color::rgb(0xF9, 0xF7, 0xF2);
pub const SURFACE_CANVAS: Color = Color::rgb(0xFC, 0xFB, 0xF8);
pub const SURFACE_RAISED: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub const SURFACE_HOVER: Color = Color::rgb(0xF3, 0xF1, 0xEB);
pub const SURFACE_ACTIVE: Color = Color::rgb(0xEE, 0xEB, 0xE4);
pub const BORDER_SUBTLE: Color = Color::rgb(0xDE, 0xDA, 0xD2);
pub const BORDER_STRONG: Color = Color::rgb(0xC6, 0xC1, 0xB7);
pub const TEXT_PRIMARY: Color = Color::rgb(0x1D, 0x20, 0x26);
pub const TEXT_SECONDARY: Color = Color::rgb(0x3D, 0x42, 0x4B);
pub const TEXT_MUTED: Color = Color::rgb(0x5C, 0x61, 0x6B);
pub const TEXT_DISABLED: Color = Color::rgb(0xA3, 0xA7, 0xAE);
pub const ACCENT_SELECTION: Color = Color::rgb(0x2C, 0x6A, 0x82);
pub const ACCENT_PRIMARY: Color = Color::rgb(0xA4, 0x4D, 0x37);
pub const ACCENT_RUN: Color = Color::rgb(0x55, 0x7A, 0x3A);
pub const TEXT_ON_PRIMARY: Color = Color::rgb(0xFD, 0xFC, 0xF9);
pub const ACCENT_PLAYHEAD: Color = Color::rgb(0xA0, 0x7A, 0x2A);
pub const ACCENT_RECORD: Color = Color::rgb(0xC2, 0x44, 0x2E);
pub const ACCENT_INFO: Color = Color::rgb(0x4D, 0x6A, 0x85);
pub const RAISED_TOP: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub const RAISED_BOTTOM: Color = Color::rgb(0xF8, 0xF6, 0xF1);
pub const HIGHLIGHT: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub const SHADOW: Color = Color::rgb(0x26, 0x2B, 0x35);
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
pub const RADIUS_CONTROL: f32 = 4.0;
pub const RADIUS_PANEL: f32 = 8.0;
pub const RADIUS_WINDOW: f32 = 12.0;

pub const CONTROL_COMPACT: f32 = 24.0;
pub const CONTROL_STANDARD: f32 = 28.0;
pub const CONTROL_PRIMARY: f32 = 32.0;

pub const SCROLLBAR_MIN_THUMB: f32 = 24.0;
pub const SCROLLBAR_INSET: f32 = 2.0;
pub const SLIDER_SLOT: f32 = 4.0;
pub const SLIDER_THUMB_LENGTH: f32 = 10.0;
pub const SLIDER_THUMB_BREADTH: f32 = 22.0;
pub const ICON_SIZE: f32 = 12.0;
pub const ICON_STROKE: f32 = 2.0;

pub const TRACK_HEADER_WIDTH: f32 = 220.0;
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
pub const BROWSER_WIDTH: f32 = 272.0;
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
