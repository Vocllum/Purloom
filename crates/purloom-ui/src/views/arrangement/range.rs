#![allow(dead_code)]

use purloom_gfx::{Command, Rect};

use crate::theme::{MIN_HIT_SLOP, RADIUS_CONTROL, RADIUS_PANEL, SPACE_1, SPACE_2, TEXT_11};
use crate::timeline::Viewport;
use crate::{Align, Ui, WidgetId};

use super::bands::{TrackBands, TrackKey};
use super::frame::fill;

const RANGE_BAR_ID: WidgetId = WidgetId::new("arrangement_range_bar");
const BAR_GAP_PX: f32 = 8.0;
const BAR_HEIGHT_PX: f32 = 30.0;
const BAR_BUTTON_HEIGHT_PX: f32 = MIN_HIT_SLOP;
const BAR_PAD_X: f32 = 6.0;
const BAR_ITEM_GAP: f32 = 4.0;
const EDGE_HANDLE_WIDTH: f32 = 2.0;

/// Cross-track time range selection produced by the Range tool or `Shift+drag` on empty space.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RangeSelection {
    pub start_tick: i64,
    pub end_tick: i64,
    pub tracks: Vec<TrackKey>,
}

impl RangeSelection {
    pub fn new(a: i64, b: i64, tracks: Vec<TrackKey>) -> Self {
        let mut unique_tracks = Vec::with_capacity(tracks.len());
        for key in tracks {
            if !unique_tracks.contains(&key) {
                unique_tracks.push(key);
            }
        }
        Self {
            start_tick: a.min(b),
            end_tick: a.max(b),
            tracks: unique_tracks,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.start_tick >= self.end_tick || self.tracks.is_empty()
    }

    pub fn span_ticks(&self) -> i64 {
        (self.end_tick - self.start_tick).max(0)
    }

    /// Computes the screen-space bounding rectangle of this cross-track time range
    /// using the shared `TrackBands` geometry and `Viewport`.
    pub fn bounds_rect(
        &self,
        bands: &TrackBands,
        viewport: Viewport,
        rows_area: Rect,
        scroll_y: f32,
    ) -> Option<Rect> {
        if self.is_empty() || rows_area.is_empty() {
            return None;
        }
        let mut min_top = f32::INFINITY;
        let mut max_bottom = f32::NEG_INFINITY;
        for &key in &self.tracks {
            if let Some(band_idx) = bands.index_of(key) {
                let rect = bands.band_rect(
                    band_idx,
                    rows_area.x,
                    rows_area.width,
                    scroll_y,
                    rows_area.y,
                );
                min_top = min_top.min(rect.y);
                max_bottom = max_bottom.max(rect.bottom());
            }
        }
        if !min_top.is_finite() || !max_bottom.is_finite() || max_bottom <= min_top {
            return None;
        }
        let x0 = (rows_area.x + viewport.tick_to_px(self.start_tick as f64)).round();
        let x1 = (rows_area.x + viewport.tick_to_px(self.end_tick as f64))
            .round()
            .max(x0 + 1.0);
        let raw = Rect::new(x0, min_top.round(), x1 - x0, (max_bottom - min_top).round());
        let clipped = raw.intersect(rows_area);
        (!clipped.is_empty()).then_some(clipped)
    }
}

/// Contextual actions offered in the Range-First floating action bar (Blueprint §3.5, M2b §4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RangeBarAction {
    Cut,
    Copy,
    Duplicate,
    DuplicateLinked,
    Delete,
    Consolidate,
    BounceInPlace,
    Loop,
    Split,
    Nest,
    InsertSilence,
    CopyToLauncher,
}

impl RangeBarAction {
    /// Default commercial range-first bar items.
    pub const PRIMARY: [Self; 9] = [
        Self::Cut,
        Self::Copy,
        Self::Duplicate,
        Self::Delete,
        Self::Consolidate,
        Self::BounceInPlace,
        Self::Loop,
        Self::Split,
        Self::Nest,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Duplicate => "Duplicate",
            Self::DuplicateLinked => "Link Dup",
            Self::Delete => "Delete",
            Self::Consolidate => "Consolidate",
            Self::BounceInPlace => "Bounce",
            Self::Loop => "Loop",
            Self::Split => "Split",
            Self::Nest => "Nest",
            Self::InsertSilence => "Silence",
            Self::CopyToLauncher => "\u{2192} Launch",
        }
    }

    /// Stable `ActionRegistry` command ID for Wave 2C dispatch.
    pub const fn action_id(self) -> &'static str {
        match self {
            Self::Cut => "arrangement.range.cut",
            Self::Copy => "arrangement.range.copy",
            Self::Duplicate => "arrangement.range.duplicate",
            Self::DuplicateLinked => "arrangement.range.duplicate_linked",
            Self::Delete => "arrangement.range.delete",
            Self::Consolidate => "arrangement.range.consolidate",
            Self::BounceInPlace => "arrangement.range.bounce_in_place",
            Self::Loop => "arrangement.range.loop",
            Self::Split => "arrangement.range.split",
            Self::Nest => "arrangement.range.nest",
            Self::InsertSilence => "arrangement.range.insert_silence",
            Self::CopyToLauncher => "arrangement.range.copy_to_launcher",
        }
    }

    pub const fn button_width(self) -> f32 {
        match self {
            Self::Cut | Self::Copy | Self::Loop | Self::Nest => 44.0,
            Self::Split => 46.0,
            Self::Delete => 54.0,
            Self::BounceInPlace => 60.0,
            Self::Duplicate
            | Self::DuplicateLinked
            | Self::InsertSilence
            | Self::CopyToLauncher => 68.0,
            Self::Consolidate => 84.0,
        }
    }

    const fn key(self) -> u64 {
        match self {
            Self::Cut => 1,
            Self::Copy => 2,
            Self::Duplicate => 3,
            Self::DuplicateLinked => 4,
            Self::Delete => 5,
            Self::Consolidate => 6,
            Self::Loop => 7,
            Self::Split => 8,
            Self::Nest => 9,
            Self::InsertSilence => 10,
            Self::CopyToLauncher => 11,
            Self::BounceInPlace => 12,
        }
    }
}

/// Computes the exact width needed for the floating action bar containing `actions`.
pub fn action_bar_width(actions: &[RangeBarAction]) -> f32 {
    if actions.is_empty() {
        return 0.0;
    }
    let sum: f32 = actions.iter().map(|a| a.button_width()).sum();
    let gaps = BAR_ITEM_GAP * actions.len().saturating_sub(1) as f32;
    sum + gaps + 2.0 * BAR_PAD_X
}

/// Computes the anchored floating rectangle for the Range-First contextual action bar:
/// 8px above `range_rect` when space permits, flipping cleanly 8px below otherwise,
/// and clamped horizontally within `container`.
pub fn action_bar_rect(range_rect: Rect, container: Rect, actions: &[RangeBarAction]) -> Rect {
    if actions.is_empty() || range_rect.is_empty() || container.is_empty() {
        return Rect::default();
    }
    let ideal_w = action_bar_width(actions);
    let width = ideal_w.min((container.width - 2.0 * SPACE_2).max(MIN_HIT_SLOP));
    let height = BAR_HEIGHT_PX.min(container.height.max(0.0));

    let centered_x = range_rect.center().x - width * 0.5;
    let min_x = container.x + SPACE_1;
    let max_x = (container.right() - width - SPACE_1).max(min_x);
    let x = centered_x.clamp(min_x, max_x).round();

    let above_y = range_rect.y - BAR_GAP_PX - height;
    let below_y = range_rect.bottom() + BAR_GAP_PX;
    let y = if above_y >= container.y + SPACE_1 {
        above_y
    } else if below_y + height <= container.bottom() - SPACE_1 {
        below_y
    } else {
        (container.y + SPACE_1).min((container.bottom() - height).max(container.y))
    }
    .round();

    Rect::new(x, y, width.round(), height.round())
}

/// Paints the translucent cross-track time range highlight and vertical edge handles.
pub fn draw_range_overlay(ui: &mut Ui, rows_area: Rect, range_rect: Rect) {
    let clipped = range_rect.intersect(rows_area);
    if clipped.is_empty() {
        return;
    }
    let palette = ui.theme().palette;
    fill(ui, clipped, palette.marquee_fill);
    // Top and bottom hairline borders.
    fill(
        ui,
        Rect::new(clipped.x, clipped.y, clipped.width, 1.0),
        palette.marquee_border.with_alpha(0.75),
    );
    fill(
        ui,
        Rect::new(clipped.x, clipped.bottom() - 1.0, clipped.width, 1.0),
        palette.marquee_border.with_alpha(0.75),
    );
    // Crisp 2px vertical edge handles.
    fill(
        ui,
        Rect::new(clipped.x, clipped.y, EDGE_HANDLE_WIDTH, clipped.height),
        palette.accent_selection,
    );
    fill(
        ui,
        Rect::new(
            (clipped.right() - EDGE_HANDLE_WIDTH).max(clipped.x),
            clipped.y,
            EDGE_HANDLE_WIDTH,
            clipped.height,
        ),
        palette.accent_selection,
    );
}

/// Paints the anchored floating Range-First action bar and returns `(bar_rect, clicked_action)`.
pub fn draw_range_action_bar(
    ui: &mut Ui,
    range_rect: Rect,
    container: Rect,
    actions: &[RangeBarAction],
) -> (Rect, Option<RangeBarAction>) {
    let bar = action_bar_rect(range_rect, container, actions);
    if bar.is_empty() {
        return (bar, None);
    }
    let palette = ui.theme().palette;
    ui.scene().push(Command::Rect {
        rect: bar,
        radius: RADIUS_PANEL,
        color: palette.surface_floating,
    });
    ui.scene().push(Command::Outline {
        rect: bar,
        radius: RADIUS_PANEL,
        width: 1.0,
        color: palette.border_strong,
    });

    let mut cursor_x = bar.x + BAR_PAD_X;
    let btn_y = (bar.center().y - BAR_BUTTON_HEIGHT_PX * 0.5).round();
    let mut clicked = None;

    for &action in actions {
        let w = action.button_width();
        if cursor_x + w > bar.right() - BAR_PAD_X + 0.5 {
            break;
        }
        let btn = Rect::new(cursor_x.round(), btn_y, w, BAR_BUTTON_HEIGHT_PX);
        let id = RANGE_BAR_ID.keyed(action.key());
        let hit = ui.interact(id, btn);
        let bg = if hit.active {
            palette.surface_active
        } else if hit.hovered {
            palette.surface_hover
        } else {
            palette.surface_raised
        };
        ui.scene().push(Command::Rect {
            rect: btn,
            radius: RADIUS_CONTROL,
            color: bg,
        });
        ui.scene().push(Command::Outline {
            rect: btn,
            radius: RADIUS_CONTROL,
            width: 1.0,
            color: palette.border_subtle,
        });
        let ink = if matches!(action, RangeBarAction::Delete) {
            palette.accent_record
        } else {
            palette.text_primary
        };
        ui.label(btn, action.label(), TEXT_11.medium(), ink, Align::Center);
        if hit.clicked {
            clicked = Some(action);
        }
        cursor_x += w + BAR_ITEM_GAP;
    }

    (bar, clicked)
}
