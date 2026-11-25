use purloom_core::Meter;
use purloom_ui::theme::TRACK_ROW_HEIGHT;
use purloom_ui::timeline::{fit_scale, GridMode, Viewport, MAX_SCALE};
use purloom_ui::views::{ArrangementAction, ArrangementState, ZOOM_STEP};

use crate::editor::AppAction;

#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    pub viewport: Viewport,
    pub state: ArrangementState,
    pub grid: GridMode,
    pub fitted: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            viewport: Viewport {
                left: 0.0,
                scale: MAX_SCALE,
            },
            state: ArrangementState::default(),
            grid: GridMode::DEFAULT,
            fitted: false,
        }
    }
}

impl ViewState {
    pub fn fit(&mut self, content_ticks: f64, timeline_width: f64) {
        if !self.fitted {
            self.fit_viewport(content_ticks, timeline_width);
        }
    }

    fn fit_viewport(&mut self, content_ticks: f64, timeline_width: f64) {
        if timeline_width > 0.0 {
            self.viewport = Viewport {
                left: 0.0,
                scale: fit_scale(content_ticks, timeline_width),
            };
            self.fitted = true;
        }
    }

    pub fn apply(&mut self, action: ArrangementAction, content_ticks: f64, timeline_width: f64) {
        match action {
            ArrangementAction::Zoom { anchor_px, factor } => {
                self.viewport = self.viewport.zoom_at(
                    f64::from(anchor_px),
                    factor,
                    content_ticks,
                    timeline_width,
                );
            }
            ArrangementAction::ScrollTimeline { left_ticks } => {
                self.viewport = Viewport {
                    left: left_ticks,
                    scale: self.viewport.scale,
                }
                .clamped(content_ticks, timeline_width);
            }
            _ => {}
        }
    }

    pub fn apply_key(
        &mut self,
        action: AppAction,
        meter: Meter,
        content_ticks: f64,
        timeline_width: f64,
    ) {
        let (beat, bar, scale) = (meter.beat().0, meter.bar().0, self.viewport.scale);
        match action {
            AppAction::ZoomIn => self.zoom_middle(ZOOM_STEP, content_ticks, timeline_width),
            AppAction::ZoomOut => self.zoom_middle(1.0 / ZOOM_STEP, content_ticks, timeline_width),
            AppAction::ZoomFit => self.fit_viewport(content_ticks, timeline_width),
            AppAction::GridFiner => self.grid = self.grid.finer(beat, bar, scale),
            AppAction::GridCoarser => self.grid = self.grid.coarser(beat, bar, scale),
            AppAction::ToggleAdaptiveGrid => self.grid = self.grid.toggled(beat, bar, scale),
            _ => {}
        }
    }

    pub fn reveal_row(&mut self, row: usize, rows_height: f32) {
        let top = row as f32 * TRACK_ROW_HEIGHT;
        let bottom = top + TRACK_ROW_HEIGHT;
        let offset = self.state.scroll_rows();
        if top < offset {
            self.state.set_scroll_rows(top);
        } else if bottom > offset + rows_height {
            self.state.set_scroll_rows(bottom - rows_height);
        }
    }

    fn zoom_middle(&mut self, factor: f64, content_ticks: f64, timeline_width: f64) {
        let anchor_px = (timeline_width / 2.0) as f32;
        let zoom = ArrangementAction::Zoom { anchor_px, factor };
        self.apply(zoom, content_ticks, timeline_width);
    }
}
