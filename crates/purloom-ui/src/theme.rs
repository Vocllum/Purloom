use purloom_gfx::Color;

use crate::{FontRole, TextStyle, Weight};

pub const SHELL_BASE: Color = Color::rgb(0x0D, 0x0E, 0x10);
pub const SHELL_INSET: Color = Color::rgb(0x08, 0x09, 0x0A);
pub const SURFACE_PANEL: Color = Color::rgb(0x14, 0x16, 0x19);
pub const SURFACE_RAISED: Color = Color::rgb(0x1A, 0x1D, 0x21);
pub const SURFACE_HOVER: Color = Color::rgb(0x22, 0x26, 0x2B);
pub const SURFACE_ACTIVE: Color = Color::rgb(0x2A, 0x2F, 0x35);
pub const BORDER_SUBTLE: Color = Color::rgb(0x23, 0x26, 0x2B);
pub const BORDER_STRONG: Color = Color::rgb(0x34, 0x39, 0x41);
pub const TEXT_PRIMARY: Color = Color::rgb(0xE8, 0xEA, 0xED);
pub const TEXT_SECONDARY: Color = Color::rgb(0xA2, 0xA8, 0xB0);
pub const TEXT_MUTED: Color = Color::rgb(0x8A, 0x90, 0x99);
pub const TEXT_DISABLED: Color = Color::rgb(0x68, 0x6E, 0x77);
pub const ACCENT_SELECTION: Color = Color::rgb(0x4D, 0xA3, 0xF5);
pub const ACCENT_PLAYHEAD: Color = Color::rgb(0xE0, 0xA0, 0x63);
pub const ACCENT_RECORD: Color = Color::rgb(0xE0, 0x6C, 0x75);
pub const RAISED_TOP: Color = Color::rgb(0x1C, 0x20, 0x24);
pub const RAISED_BOTTOM: Color = Color::rgb(0x17, 0x1A, 0x1E);
pub const MODAL_SCRIM: Color = Color {
    a: 0.55,
    ..SHELL_BASE
};
pub const FIELD_SELECTION: Color = Color {
    a: 0.35,
    ..ACCENT_SELECTION
};

pub const TRACK_DRUMS: Color = Color::rgb(0x7E, 0x9C, 0xB8);
pub const TRACK_INSTRUMENTS: Color = Color::rgb(0x8E, 0x9B, 0x88);
pub const TRACK_GUITAR: Color = Color::rgb(0x9C, 0x8A, 0x64);
pub const TRACK_VOCAL: Color = Color::rgb(0xA4, 0x81, 0x7D);
pub const TRACK_TEXTURE: Color = Color::rgb(0x6F, 0x8C, 0x8F);
pub const TRACK_MASTER: Color = Color::rgb(0xC4, 0xC8, 0xCB);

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
pub const LOOP_FILL: Color = translucent(ACCENT_SELECTION, 0.28);
pub const LOOP_EDGE: Color = ACCENT_SELECTION;
pub const LOOP_FILL_OFF: Color = translucent(TEXT_DISABLED, 0.22);
pub const LOOP_EDGE_OFF: Color = TEXT_DISABLED;
pub const HATCH_LINE: Color = translucent(TEXT_PRIMARY, 0.32);
pub const MISSING_FILL: Color = translucent(ACCENT_RECORD, 0.16);
pub const PLAY_START_MARK: Color = TEXT_PRIMARY;
pub const GUIDE_LINE: Color = translucent(ACCENT_SELECTION, 0.5);
pub const MARQUEE_FILL: Color = translucent(ACCENT_SELECTION, 0.15);
pub const MARQUEE_BORDER: Color = ACCENT_SELECTION;

pub const MENU_ROW_HEIGHT: f32 = 24.0;
pub const MENU_SEPARATOR_HEIGHT: f32 = 9.0;
pub const MENU_MIN_WIDTH: f32 = 160.0;
pub const MENU_MAX_WIDTH: f32 = 360.0;
pub const MENU_CHECK_RADIUS: f32 = 3.0;
pub const DROPDOWN_ARROW_WIDTH: f32 = 20.0;
pub const MODAL_TITLE_HEIGHT: f32 = 40.0;
pub const TOAST_HEIGHT: f32 = 34.0;
pub const TOAST_MIN_WIDTH: f32 = 24.0;
pub const TOAST_MAX_WIDTH: f32 = 420.0;
pub const TOAST_EDGE: f32 = 2.0;
pub const TOAST_BOTTOM_CLEARANCE: f32 = SPACE_4 + CONTROL_COMPACT;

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
