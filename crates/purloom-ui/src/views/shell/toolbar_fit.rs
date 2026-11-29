use crate::theme::{
    INSPECTOR_WIDTH, LIBRARY_WIDTH, MIN_PAGE_WIDTH, SPACE_1, SPACE_3, TRANSPORT_BUTTON,
};

/// Breakpoint thresholds in logical pixels.
pub const BREAKPOINT_WIDE: f32 = 1600.0;
pub const BREAKPOINT_STANDARD: f32 = 1280.0;
pub const BREAKPOINT_COMPACT: f32 = 1024.0;

/// Minimum supported shell window size in logical pixels (`PANE-2`).
pub const MIN_WINDOW_WIDTH: f32 = 640.0;
pub const MIN_WINDOW_HEIGHT: f32 = 400.0;

/// Sidebar drag-clamp bounds and defaults (`PANE-2`).
pub const SIDEBAR_MIN_WIDTH: f32 = 240.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 420.0;
pub const INSPECTOR_DEFAULT_WIDTH: f32 = INSPECTOR_WIDTH;
pub const INSPECTOR_STANDARD_WIDTH: f32 = 240.0;
pub const LIBRARY_DEFAULT_WIDTH: f32 = LIBRARY_WIDTH;

/// Responsive shell width tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ViewportBreakpoint {
    /// `< 1024` logical px: at most one sidebar at a time; at `640x400` both hide.
    Narrow,
    /// `1024..1280` logical px: Inspector collapses to a toggle (no Rail per D12).
    Compact,
    /// `1280..1600` logical px: Inspector compacts to 240 px, Library stays 300 px.
    Standard,
    /// `>= 1600` logical px: full layout (Inspector 272 px, Library 300 px).
    Wide,
}

impl ViewportBreakpoint {
    pub fn from_width(width: f32) -> Self {
        let w = sanitize_non_negative(width);
        if w >= BREAKPOINT_WIDE {
            Self::Wide
        } else if w >= BREAKPOINT_STANDARD {
            Self::Standard
        } else if w >= BREAKPOINT_COMPACT {
            Self::Compact
        } else {
            Self::Narrow
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Wide => "Wide (>=1600)",
            Self::Standard => "Standard (1280-1599)",
            Self::Compact => "Compact (1024-1279)",
            Self::Narrow => "Narrow (<1024)",
        }
    }
}

/// Breakpoint-derived sidebar and center budgets aligned with D12, D27, and `PANE-2`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResponsiveShellPlan {
    pub breakpoint: ViewportBreakpoint,
    pub inspector_width: f32,
    pub library_width: f32,
    pub inspector_collapsed_to_toggle: bool,
    pub max_visible_sidebars: usize,
    pub min_center_width: f32,
}

impl ResponsiveShellPlan {
    pub fn for_viewport(width: f32, _height: f32) -> Self {
        let width = sanitize_non_negative(width);
        let breakpoint = ViewportBreakpoint::from_width(width);
        let min_center_width = MIN_PAGE_WIDTH;
        match breakpoint {
            ViewportBreakpoint::Wide => Self {
                breakpoint,
                inspector_width: INSPECTOR_DEFAULT_WIDTH,
                library_width: LIBRARY_DEFAULT_WIDTH,
                inspector_collapsed_to_toggle: false,
                max_visible_sidebars: 2,
                min_center_width,
            },
            ViewportBreakpoint::Standard => Self {
                breakpoint,
                inspector_width: INSPECTOR_STANDARD_WIDTH,
                library_width: LIBRARY_DEFAULT_WIDTH,
                inspector_collapsed_to_toggle: false,
                max_visible_sidebars: 2,
                min_center_width,
            },
            ViewportBreakpoint::Compact => {
                // D12: Inspector collapses to a footer/header toggle (no vertical Rail).
                let library_width = if width >= min_center_width + LIBRARY_DEFAULT_WIDTH {
                    LIBRARY_DEFAULT_WIDTH
                } else if width >= min_center_width + SIDEBAR_MIN_WIDTH {
                    (width - min_center_width).clamp(SIDEBAR_MIN_WIDTH, LIBRARY_DEFAULT_WIDTH)
                } else {
                    0.0
                };
                Self {
                    breakpoint,
                    inspector_width: 0.0,
                    library_width,
                    inspector_collapsed_to_toggle: true,
                    max_visible_sidebars: usize::from(library_width > 0.0),
                    min_center_width,
                }
            }
            ViewportBreakpoint::Narrow => {
                // PANE-2: Hide left first, then right. At 640x400 (< 480 + 240) both are hidden.
                let can_fit_one = width >= min_center_width + SIDEBAR_MIN_WIDTH;
                let library_width = if can_fit_one {
                    (width - min_center_width).clamp(SIDEBAR_MIN_WIDTH, LIBRARY_DEFAULT_WIDTH)
                } else {
                    0.0
                };
                Self {
                    breakpoint,
                    inspector_width: 0.0,
                    library_width,
                    inspector_collapsed_to_toggle: true,
                    max_visible_sidebars: usize::from(can_fit_one),
                    min_center_width,
                }
            }
        }
    }
}

/// One candidate item in a priority-driven horizontal toolbar layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolbarItem {
    pub id: u32,
    /// Lower value = higher priority (kept longer as space tightens). `0` is highest.
    pub priority: u8,
    pub min_width: f32,
    pub ideal_width: f32,
    /// Required items are never dropped into overflow; they shrink if space is extreme.
    pub required: bool,
}

impl ToolbarItem {
    pub const fn fixed(id: u32, priority: u8, width: f32) -> Self {
        Self {
            id,
            priority,
            min_width: width,
            ideal_width: width,
            required: false,
        }
    }

    pub const fn required(id: u32, width: f32) -> Self {
        Self {
            id,
            priority: 0,
            min_width: width,
            ideal_width: width,
            required: true,
        }
    }

    pub const fn flexible(id: u32, priority: u8, min_width: f32, ideal_width: f32) -> Self {
        Self {
            id,
            priority,
            min_width,
            ideal_width,
            required: false,
        }
    }

    pub const fn required_flexible(id: u32, min_width: f32, ideal_width: f32) -> Self {
        Self {
            id,
            priority: 0,
            min_width,
            ideal_width,
            required: true,
        }
    }
}

/// Solved visibility and allocated width for a single `ToolbarItem`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FittedItem {
    pub id: u32,
    pub visible: bool,
    pub width: f32,
}

/// Output of `ToolbarFit::solve`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolbarFitResult {
    pub items: Vec<FittedItem>,
    pub overflow_count: usize,
    pub total_width: f32,
    pub breakpoint: ViewportBreakpoint,
}

impl ToolbarFitResult {
    pub fn is_visible(&self, id: u32) -> bool {
        self.items
            .iter()
            .find(|item| item.id == id)
            .is_some_and(|item| item.visible)
    }

    pub fn width_of(&self, id: u32) -> f32 {
        self.items
            .iter()
            .find(|item| item.id == id && item.visible)
            .map_or(0.0, |item| item.width)
    }

    pub fn visible_count(&self) -> usize {
        self.items.iter().filter(|item| item.visible).count()
    }

    pub fn has_overflow(&self) -> bool {
        self.overflow_count > 0
    }
}

/// Shared priority-ordered responsive fitting engine for transport, footer, and strip pins.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolbarFit {
    pub items: Vec<ToolbarItem>,
}

impl ToolbarFit {
    pub fn new(items: Vec<ToolbarItem>) -> Self {
        Self { items }
    }

    /// Fits items into `available_width` separated by `gap`.
    /// When any item is dropped, reserves `overflow_trigger_width` (plus a `gap` if other items remain).
    pub fn solve(
        &self,
        available_width: f32,
        gap: f32,
        overflow_trigger_width: f32,
    ) -> ToolbarFitResult {
        let available = sanitize_non_negative(available_width);
        let gap = sanitize_non_negative(gap);
        let overflow_w = sanitize_non_negative(overflow_trigger_width);
        let breakpoint = ViewportBreakpoint::from_width(available);

        if self.items.is_empty() {
            return ToolbarFitResult {
                items: Vec::new(),
                overflow_count: 0,
                total_width: 0.0,
                breakpoint,
            };
        }

        let sanitized: Vec<(f32, f32)> = self
            .items
            .iter()
            .map(|item| {
                let min_w = sanitize_non_negative(item.min_width);
                let ideal_w = sanitize_non_negative(item.ideal_width).max(min_w);
                (min_w, ideal_w)
            })
            .collect();

        let mut visible = vec![true; self.items.len()];
        let mut overflow_count = 0usize;

        let measure = |vis: &[bool], use_ideal: bool, overflow: usize| -> f32 {
            let mut count = 0usize;
            let mut sum = 0.0_f32;
            for (idx, &shown) in vis.iter().enumerate() {
                if shown {
                    count += 1;
                    sum += if use_ideal {
                        sanitized[idx].1
                    } else {
                        sanitized[idx].0
                    };
                }
            }
            if count > 1 {
                sum += gap * (count - 1) as f32;
            }
            if overflow > 0 && overflow_w > 0.0 {
                if count > 0 {
                    sum += gap;
                }
                sum += overflow_w;
            }
            sum
        };

        // Fast path: everything fits at ideal width.
        let ideal_total = measure(&visible, true, 0);
        if ideal_total <= available {
            let items = self
                .items
                .iter()
                .enumerate()
                .map(|(idx, item)| FittedItem {
                    id: item.id,
                    visible: true,
                    width: sanitized[idx].1,
                })
                .collect();
            return ToolbarFitResult {
                items,
                overflow_count: 0,
                total_width: ideal_total,
                breakpoint,
            };
        }

        // Drop lowest-priority optional items (tie-break: rightmost first) until minimums fit.
        if measure(&visible, false, 0) > available {
            let mut drop_order: Vec<usize> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| !item.required)
                .map(|(idx, _)| idx)
                .collect();
            drop_order.sort_by(|&a, &b| {
                self.items[b]
                    .priority
                    .cmp(&self.items[a].priority)
                    .then_with(|| b.cmp(&a))
            });

            for idx in drop_order {
                visible[idx] = false;
                overflow_count += 1;
                if measure(&visible, false, overflow_count) <= available {
                    break;
                }
            }
        }

        // Assign minimum widths to surviving items.
        let mut widths: Vec<f32> = sanitized
            .iter()
            .enumerate()
            .map(|(idx, &(min_w, _))| if visible[idx] { min_w } else { 0.0 })
            .collect();

        let min_total = measure(&visible, false, overflow_count);

        if min_total > available {
            // Only required items (plus optional overflow button) exceeded available space.
            let visible_count = visible.iter().filter(|&&v| v).count();
            let gap_budget = gap * visible_count.saturating_sub(1) as f32
                + if overflow_count > 0 && overflow_w > 0.0 {
                    overflow_w + if visible_count > 0 { gap } else { 0.0 }
                } else {
                    0.0
                };
            let content_budget = (available - gap_budget).max(0.0);
            let sum_min: f32 = widths.iter().sum();
            if sum_min > 0.0 && content_budget < sum_min {
                let scale = content_budget / sum_min;
                for (idx, w) in widths.iter_mut().enumerate() {
                    if visible[idx] {
                        *w = (*w * scale).floor();
                    }
                }
            }
        } else {
            // Distribute remaining spare width back toward ideal_width (highest priority first).
            let mut spare = available - min_total;
            if spare > 0.0 {
                let mut grow_order: Vec<usize> = visible
                    .iter()
                    .enumerate()
                    .filter(|(_, &shown)| shown)
                    .map(|(idx, _)| idx)
                    .collect();
                grow_order.sort_by(|&a, &b| {
                    self.items[a]
                        .priority
                        .cmp(&self.items[b].priority)
                        .then_with(|| a.cmp(&b))
                });
                for idx in grow_order {
                    let want = (sanitized[idx].1 - widths[idx]).max(0.0);
                    if want > 0.0 {
                        let add = want.min(spare);
                        widths[idx] += add;
                        spare -= add;
                        if spare <= 0.0 {
                            break;
                        }
                    }
                }
            }
        }

        let visible_count = visible.iter().filter(|&&v| v).count();
        let mut total_width: f32 = widths.iter().sum();
        if visible_count > 1 {
            total_width += gap * (visible_count - 1) as f32;
        }
        if overflow_count > 0 && overflow_w > 0.0 {
            if visible_count > 0 {
                total_width += gap;
            }
            total_width += overflow_w;
        }

        let items = self
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| FittedItem {
                id: item.id,
                visible: visible[idx],
                width: widths[idx],
            })
            .collect();

        ToolbarFitResult {
            items,
            overflow_count,
            total_width,
            breakpoint,
        }
    }
}

/// Stable IDs for responsive Transport groups.
pub mod transport_fit_ids {
    pub const HISTORY: u32 = 1;
    pub const RUN: u32 = 2;
    pub const RECORDING: u32 = 3;
    pub const POSITION: u32 = 4;
    pub const TEMPO: u32 = 5;
    pub const SIGNATURE: u32 = 6;
    pub const GRID: u32 = 7;
    pub const SNAP: u32 = 8;
    pub const FOLLOW: u32 = 9;
    pub const METER: u32 = 10;
}

/// Responsive `ToolbarFit` plan for the Transport bar matching `transport.rs` drop order.
pub fn transport_toolbar_fit(available_width: f32, recording: bool) -> ToolbarFitResult {
    const GROUP_GAP: f32 = 18.0;
    const SMALL: f32 = 28.0;
    const RUN_W: f32 = 4.0 * TRANSPORT_BUTTON + 3.0 * SPACE_1;
    const RECORDING_W: f32 = 96.0 + SPACE_1 + 64.0;
    const POSITION_W: f32 = 136.0;
    const TEMPO_W: f32 = 64.0 + 40.0;
    const SIGNATURE_W: f32 = 56.0;
    const HISTORY_W: f32 = 2.0 * SMALL + SPACE_1;
    const GRID_W: f32 = 2.0 * SMALL + 84.0;
    const SNAP_W: f32 = 54.0;
    const FOLLOW_W: f32 = 66.0;
    const METER_W: f32 = 132.0 + 40.0;

    let mut items = Vec::with_capacity(10);
    items.push(ToolbarItem::fixed(transport_fit_ids::HISTORY, 2, HISTORY_W));
    items.push(ToolbarItem::required(transport_fit_ids::RUN, RUN_W));
    if recording {
        items.push(ToolbarItem::required(
            transport_fit_ids::RECORDING,
            RECORDING_W,
        ));
    }
    items.push(ToolbarItem::required(
        transport_fit_ids::POSITION,
        POSITION_W,
    ));
    items.push(ToolbarItem::required(transport_fit_ids::TEMPO, TEMPO_W));
    items.push(ToolbarItem::fixed(
        transport_fit_ids::SIGNATURE,
        1,
        SIGNATURE_W,
    ));
    items.push(ToolbarItem::fixed(transport_fit_ids::GRID, 3, GRID_W));
    items.push(ToolbarItem::fixed(transport_fit_ids::SNAP, 4, SNAP_W));
    items.push(ToolbarItem::fixed(transport_fit_ids::FOLLOW, 5, FOLLOW_W));
    items.push(ToolbarItem::fixed(transport_fit_ids::METER, 6, METER_W));

    ToolbarFit::new(items).solve(available_width, GROUP_GAP, 0.0)
}

/// Stable IDs for responsive Footer bands (Addendum §3).
pub mod footer_fit_ids {
    pub const VIEW_WORD: u32 = 1;
    pub const PANEL_TOGGLES: u32 = 2;
    pub const HINT_BAR: u32 = 3;
    pub const EXTENSIONS: u32 = 4;
    pub const ENGINE_INFO: u32 = 5;
}

/// Responsive `ToolbarFit` plan for the Bitwig-style Footer bar (Addendum §3).
pub fn footer_toolbar_fit(
    available_width: f32,
    extension_slots: usize,
    has_engine_info: bool,
) -> ToolbarFitResult {
    let mut items = Vec::with_capacity(5);
    items.push(ToolbarItem::required_flexible(
        footer_fit_ids::VIEW_WORD,
        64.0,
        104.0,
    ));
    items.push(ToolbarItem::required(footer_fit_ids::PANEL_TOGGLES, 108.0));
    items.push(ToolbarItem::flexible(
        footer_fit_ids::HINT_BAR,
        2,
        120.0,
        520.0,
    ));
    if extension_slots > 0 {
        let min_w = (extension_slots.min(4) as f32) * 28.0;
        let ideal_w = (extension_slots.min(8) as f32) * 48.0;
        items.push(ToolbarItem::flexible(
            footer_fit_ids::EXTENSIONS,
            3,
            min_w,
            ideal_w.max(min_w),
        ));
    }
    if has_engine_info {
        items.push(ToolbarItem::flexible(
            footer_fit_ids::ENGINE_INFO,
            1,
            112.0,
            210.0,
        ));
    }

    ToolbarFit::new(items).solve(available_width, SPACE_3, 0.0)
}

/// Responsive `ToolbarFit` plan for top-bar pinned command buttons.
pub fn strip_pins_fit(
    available_width: f32,
    total_pins: usize,
    pin_size: f32,
    pin_gap: f32,
) -> ToolbarFitResult {
    let items = (0..total_pins)
        .map(|index| ToolbarItem::fixed(index as u32, 1, pin_size))
        .collect();
    ToolbarFit::new(items).solve(available_width, pin_gap, pin_size)
}

fn sanitize_non_negative(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else if value.is_sign_positive() && value.is_infinite() {
        1.0e9
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints_match_1600_1280_1024_thresholds() {
        assert_eq!(
            ViewportBreakpoint::from_width(1920.0),
            ViewportBreakpoint::Wide
        );
        assert_eq!(
            ViewportBreakpoint::from_width(1600.0),
            ViewportBreakpoint::Wide
        );
        assert_eq!(
            ViewportBreakpoint::from_width(1599.0),
            ViewportBreakpoint::Standard
        );
        assert_eq!(
            ViewportBreakpoint::from_width(1280.0),
            ViewportBreakpoint::Standard
        );
        assert_eq!(
            ViewportBreakpoint::from_width(1279.0),
            ViewportBreakpoint::Compact
        );
        assert_eq!(
            ViewportBreakpoint::from_width(1024.0),
            ViewportBreakpoint::Compact
        );
        assert_eq!(
            ViewportBreakpoint::from_width(1023.0),
            ViewportBreakpoint::Narrow
        );
        assert_eq!(
            ViewportBreakpoint::from_width(640.0),
            ViewportBreakpoint::Narrow
        );
        assert_eq!(
            ViewportBreakpoint::from_width(f32::NAN),
            ViewportBreakpoint::Narrow
        );
    }

    #[test]
    fn responsive_shell_plan_obeys_d12_d27_and_pane2() {
        let wide = ResponsiveShellPlan::for_viewport(1680.0, 960.0);
        assert_eq!(wide.inspector_width, 272.0);
        assert_eq!(wide.library_width, 300.0);
        assert!(!wide.inspector_collapsed_to_toggle);
        assert_eq!(wide.max_visible_sidebars, 2);

        let std = ResponsiveShellPlan::for_viewport(1280.0, 720.0);
        assert_eq!(std.inspector_width, 240.0);
        assert_eq!(std.library_width, 300.0);
        assert!(!std.inspector_collapsed_to_toggle);

        let compact = ResponsiveShellPlan::for_viewport(1024.0, 720.0);
        assert_eq!(compact.inspector_width, 0.0);
        assert_eq!(compact.library_width, 300.0);
        assert!(compact.inspector_collapsed_to_toggle);
        assert_eq!(compact.max_visible_sidebars, 1);

        let narrow_one = ResponsiveShellPlan::for_viewport(800.0, 600.0);
        assert_eq!(narrow_one.inspector_width, 0.0);
        assert_eq!(narrow_one.library_width, 300.0);
        assert_eq!(narrow_one.max_visible_sidebars, 1);

        let min_win = ResponsiveShellPlan::for_viewport(640.0, 400.0);
        assert_eq!(min_win.inspector_width, 0.0);
        assert_eq!(min_win.library_width, 0.0);
        assert_eq!(min_win.max_visible_sidebars, 0);
    }

    #[test]
    fn toolbar_fit_drops_low_priority_first_and_never_drops_required() {
        let fit = ToolbarFit::new(vec![
            ToolbarItem::required(1, 100.0),
            ToolbarItem::fixed(2, 1, 80.0),
            ToolbarItem::fixed(3, 3, 80.0),
            ToolbarItem::fixed(4, 2, 80.0),
        ]);
        // All fit: 100 + 80 + 80 + 80 + 3*10 = 370
        let wide = fit.solve(400.0, 10.0, 24.0);
        assert_eq!(wide.visible_count(), 4);
        assert_eq!(wide.overflow_count, 0);

        // Tighter: 300 px -> drop prio 3 (id 3) -> 100 + 80 + 80 + 24 + 3*10 = 314 (>300)
        // -> also drop prio 2 (id 4) -> 100 + 80 + 24 + 2*10 = 224 (<=300)
        let med = fit.solve(300.0, 10.0, 24.0);
        assert!(med.is_visible(1));
        assert!(med.is_visible(2));
        assert!(!med.is_visible(3));
        assert!(!med.is_visible(4));
        assert_eq!(med.overflow_count, 2);
        assert!(med.total_width <= 300.0);

        // Extreme narrow: required item survives and is clamped cleanly.
        let tiny = fit.solve(60.0, 10.0, 24.0);
        assert!(tiny.is_visible(1));
        assert_eq!(tiny.overflow_count, 3);
        assert!(tiny.total_width <= 60.0);
    }

    #[test]
    fn transport_fit_drops_meter_before_follow_snap_grid_history_signature() {
        let full = transport_toolbar_fit(1600.0, false);
        assert!(full.is_visible(transport_fit_ids::METER));
        assert!(full.is_visible(transport_fit_ids::FOLLOW));
        assert!(full.is_visible(transport_fit_ids::SNAP));
        assert!(full.is_visible(transport_fit_ids::GRID));
        assert!(full.is_visible(transport_fit_ids::HISTORY));
        assert!(full.is_visible(transport_fit_ids::SIGNATURE));

        // Progressively narrowing should drop Meter first while keeping Run/Position/Tempo.
        let mid = transport_toolbar_fit(880.0, false);
        assert!(!mid.is_visible(transport_fit_ids::METER));
        assert!(mid.is_visible(transport_fit_ids::RUN));
        assert!(mid.is_visible(transport_fit_ids::POSITION));
        assert!(mid.is_visible(transport_fit_ids::TEMPO));

        let tight = transport_toolbar_fit(640.0, true);
        assert!(tight.is_visible(transport_fit_ids::RUN));
        assert!(tight.is_visible(transport_fit_ids::RECORDING));
        assert!(tight.is_visible(transport_fit_ids::POSITION));
        assert!(tight.is_visible(transport_fit_ids::TEMPO));
    }

    #[test]
    fn footer_fit_preserves_view_word_and_panel_toggles_across_breakpoints() {
        let wide = footer_toolbar_fit(1600.0, 3, true);
        assert!(wide.is_visible(footer_fit_ids::VIEW_WORD));
        assert!(wide.is_visible(footer_fit_ids::PANEL_TOGGLES));
        assert!(wide.is_visible(footer_fit_ids::HINT_BAR));
        assert!(wide.is_visible(footer_fit_ids::EXTENSIONS));
        assert!(wide.is_visible(footer_fit_ids::ENGINE_INFO));

        let narrow = footer_toolbar_fit(360.0, 3, true);
        assert!(narrow.is_visible(footer_fit_ids::VIEW_WORD));
        assert!(narrow.is_visible(footer_fit_ids::PANEL_TOGGLES));
        assert!(narrow.is_visible(footer_fit_ids::ENGINE_INFO));
        assert!(!narrow.is_visible(footer_fit_ids::EXTENSIONS));
    }

    #[test]
    fn strip_pins_fit_handles_overflow_and_nan() {
        let fits_all = strip_pins_fit(200.0, 6, 24.0, 4.0);
        assert_eq!(fits_all.visible_count(), 6);
        assert_eq!(fits_all.overflow_count, 0);

        let overflows = strip_pins_fit(120.0, 6, 24.0, 4.0);
        assert!(overflows.has_overflow());
        assert_eq!(overflows.visible_count() + overflows.overflow_count, 6);
        assert!(overflows.total_width <= 120.0);

        let nan_safe = strip_pins_fit(f32::NAN, 4, 24.0, 4.0);
        assert_eq!(nan_safe.visible_count(), 0);
        assert_eq!(nan_safe.overflow_count, 4);
    }
}
