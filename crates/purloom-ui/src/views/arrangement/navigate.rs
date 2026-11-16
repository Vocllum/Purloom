use purloom_gfx::{Point, Rect};

use crate::layout::coordinate;
use crate::{Axis, Button, CursorIcon, Interaction, Ui, SCROLL_LINE_PIXELS};

use super::frame::{content_height, pixels, sane_scale};
use super::layout::ArrangementLayout;
use super::model::{ArrangementAction, ArrangementState, ArrangementView};
use super::ruler_press;
use super::{HBAR, HEADERS, LOOP_BAR, ROWS, RULER, VBAR};

pub const ZOOM_STEP: f64 = 1.2;
const DRAG_ZOOM_RATE: f64 = 0.01;
const ZOOM_LOG_LIMIT: f64 = 20.0;
const GESTURE_LIMIT: f64 = 1.0e12;

#[derive(Default)]
struct Gesture {
    pan: f64,
    rows: f64,
    zoom: f64,
}

fn amount(value: f32) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        f64::from(value).clamp(-GESTURE_LIMIT, GESTURE_LIMIT)
    }
}

impl Gesture {
    fn wheel(&mut self, touch: &Interaction) {
        let modifiers = touch.modifiers;
        let line = f64::from(SCROLL_LINE_PIXELS);
        self.pan -= amount(touch.wheel_x) * line;
        let vertical = amount(touch.wheel);
        if modifiers.control && modifiers.alt {
            self.zoom += vertical * ZOOM_STEP.ln();
        } else if modifiers.shift {
            self.pan -= vertical * line;
        } else {
            self.rows -= vertical * line;
        }
    }

    fn ruler_drag(&mut self, drag: Point) {
        self.pan -= amount(drag.x);
        self.zoom -= amount(drag.y) * DRAG_ZOOM_RATE;
    }

    fn middle_drag(&mut self, touch: &Interaction) {
        self.pan -= amount(touch.drag.x);
        self.rows -= amount(touch.drag.y);
    }
}

pub(super) fn run(
    ui: &mut Ui,
    view: &ArrangementView,
    layout: &ArrangementLayout,
    state: &mut ArrangementState,
) -> Vec<ArrangementAction> {
    let rows: Rect = layout.rows;
    let rows_range = (content_height(view.tracks.len()) - rows.height).max(0.0);
    let mut gesture = Gesture::default();
    let on_rows = ui.interact_button(ROWS, rows, Button::Middle);
    let on_ruler = ui.interact(RULER, layout.ruler);
    let on_ruler_middle = ui.interact_button(RULER, layout.ruler, Button::Middle);
    let on_loop = ui.interact(LOOP_BAR, layout.loop_bar);
    let on_headers = ui.interact(HEADERS, layout.headers);
    for touch in [&on_rows, &on_ruler, &on_loop, &on_headers] {
        gesture.wheel(touch);
    }
    let (ruler_drag, play_start) = ruler_press::run(ui, view, layout, state, &on_ruler);
    gesture.ruler_drag(ruler_drag);
    gesture.middle_drag(&on_rows);
    gesture.middle_drag(&on_ruler_middle);
    if on_rows.active || on_ruler.active || on_ruler_middle.active {
        ui.request_cursor(CursorIcon::Grabbing);
    }

    let (viewport, content) = (view.viewport, view.content_ticks);
    let width = f64::from(rows.width);
    let scale = sane_scale(viewport);
    let panned = viewport.scroll_px(gesture.pan, content, width);
    let mut left = (gesture.pan != 0.0 && panned.left != viewport.left).then_some(panned.left);
    let mut zoom = None;
    if gesture.zoom != 0.0 {
        let factor = gesture.zoom.clamp(-ZOOM_LOG_LIMIT, ZOOM_LOG_LIMIT).exp();
        let anchor = ui.pointer().map_or_else(
            || viewport.tick_to_px(view.playhead.unwrap_or(view.play_start) as f64),
            |at| coordinate(at.x - rows.x),
        );
        let moved = panned.zoom_at(f64::from(anchor), factor, content, width);
        if moved != panned {
            zoom = Some((anchor, factor));
        }
    }
    let mut top = None;
    let offset =
        (f64::from(state.vertical.offset) + gesture.rows).clamp(0.0, f64::from(rows_range));
    if gesture.rows != 0.0 && offset as f32 != state.vertical.offset {
        state.vertical.offset = offset as f32;
        top = Some(state.vertical.offset);
    }

    state.horizontal.offset = pixels(viewport.px_to_tick(0.0) * scale);
    let content_px = pixels(content * scale);
    let moved = ui.scrollbar(
        HBAR,
        layout.hbar,
        Axis::Horizontal,
        content_px,
        rows.width,
        &mut state.horizontal,
    );
    if let Some(offset) = moved.changed {
        left = Some(f64::from(offset) / scale);
    }
    let content_rows = content_height(view.tracks.len());
    let moved = ui.scrollbar(
        VBAR,
        layout.vbar,
        Axis::Vertical,
        content_rows,
        rows.height,
        &mut state.vertical,
    );
    if let Some(offset) = moved.changed {
        top = Some(offset);
    }

    let mut actions = Vec::new();
    actions.extend(left.map(|left_ticks| ArrangementAction::ScrollTimeline { left_ticks }));
    actions.extend(zoom.map(|(anchor_px, factor)| ArrangementAction::Zoom { anchor_px, factor }));
    actions.extend(top.map(|top_px| ArrangementAction::ScrollRows { top_px }));
    actions.extend(play_start);
    actions
}
