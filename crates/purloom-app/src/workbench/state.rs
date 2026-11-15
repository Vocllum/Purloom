use purloom_core::Meter;
use purloom_ui::timeline::{fit_scale, GridMode, Viewport, MAX_SCALE};
use purloom_ui::views::{ArrangementAction, ArrangementState, ZOOM_STEP};
use purloom_ui::{Event, Key, Modifiers};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    ZoomIn,
    ZoomOut,
    GridFiner,
    GridCoarser,
    GridAdaptive,
}

impl KeyAction {
    fn repeats(self) -> bool {
        matches!(self, Self::ZoomIn | Self::ZoomOut)
    }
}

pub fn key_action(key: Key, modifiers: Modifiers) -> Option<KeyAction> {
    if modifiers.control || modifiers.alt || modifiers.meta {
        return None;
    }
    match key {
        Key::Plus => Some(KeyAction::ZoomIn),
        Key::Minus => Some(KeyAction::ZoomOut),
        Key::Comma => Some(KeyAction::GridFiner),
        Key::Period => Some(KeyAction::GridCoarser),
        Key::Slash => Some(KeyAction::GridAdaptive),
        _ => None,
    }
}

pub fn key_actions(events: &[Event]) -> impl Iterator<Item = KeyAction> + '_ {
    events.iter().filter_map(|event| match event {
        Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
        } => key_action(*key, *modifiers).filter(|action| !*repeat || action.repeats()),
        _ => None,
    })
}

impl ViewState {
    pub fn fit(&mut self, content_ticks: f64, timeline_width: f64) {
        if !self.fitted && timeline_width > 0.0 {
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
            ArrangementAction::ScrollRows { .. } => {}
        }
    }

    pub fn apply_key(
        &mut self,
        action: KeyAction,
        meter: Meter,
        content_ticks: f64,
        timeline_width: f64,
    ) {
        let (beat, bar, scale) = (meter.beat().0, meter.bar().0, self.viewport.scale);
        match action {
            KeyAction::ZoomIn => self.zoom_middle(ZOOM_STEP, content_ticks, timeline_width),
            KeyAction::ZoomOut => self.zoom_middle(1.0 / ZOOM_STEP, content_ticks, timeline_width),
            KeyAction::GridFiner => self.grid = self.grid.finer(beat, bar, scale),
            KeyAction::GridCoarser => self.grid = self.grid.coarser(beat, bar, scale),
            KeyAction::GridAdaptive => self.grid = self.grid.toggled(beat, bar, scale),
        }
    }

    fn zoom_middle(&mut self, factor: f64, content_ticks: f64, timeline_width: f64) {
        let anchor_px = (timeline_width / 2.0) as f32;
        let zoom = ArrangementAction::Zoom { anchor_px, factor };
        self.apply(zoom, content_ticks, timeline_width);
    }
}
