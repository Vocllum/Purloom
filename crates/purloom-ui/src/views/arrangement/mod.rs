mod badges;
mod bands;
mod clips;
mod controls;
mod docked;
mod draw;
mod feedback;
mod frame;
mod gesture;
mod headers;
mod hold;
mod layout;
mod loops;
mod model;
mod nav_motion;
mod navigate;
mod overlap;
mod range;
mod ruler_press;
mod tools;
mod tracks;
mod zones;

#[cfg(test)]
mod tests;

use purloom_gfx::Rect;

use crate::timeline::ruler;
use crate::{Ui, WidgetId};

pub use headers::{gain_text, header_name_rect, pan_text};
pub use layout::{arrangement_layout, ArrangementLayout};
pub use model::{
    ArrangementAction, ArrangementOutput, ArrangementState, ArrangementView, ClipEdge, ClipLook,
    ClipView, ContextTarget, DragPhase, Ghost, NoteMark, NotesLook, TrackView, WaveLook,
};
pub use model::{ControlPhase, LoopGrab};
pub use navigate::ZOOM_STEP;

#[allow(unused_imports)]
pub use badges::{
    draw_back_to_arranger_pill, draw_container_frame, draw_fade_overlays, draw_gain_strip,
    draw_global_restore_cue, draw_latency_chip, draw_link_decorations, draw_loop_seams,
    draw_make_unique_banner, draw_override_scrim, draw_quantize_ring, ClipLinkBadge,
    ContainerChildPreview, ContainerLook, FadeView, LatencyBadgeView, ShareView,
    OVERRIDE_SCRIM_ALPHA,
};
#[allow(unused_imports)]
pub use bands::{
    clamp_lane_height, clamp_track_height, LaneKind, TrackBand, TrackBandMetrics, TrackBands,
    TrackKey, TrackKindView, DEFAULT_SUB_LANE_HEIGHT, DEFAULT_TRACK_HEIGHT, MAX_SUB_LANE_HEIGHT,
    MAX_TRACK_HEIGHT, MIN_SUB_LANE_HEIGHT, MIN_TRACK_HEIGHT,
};
#[allow(unused_imports)]
pub use docked::{
    DockedArrangementAction, DockedArrangementOutput, DockedArrangementView, DockedClipView,
    DockedTrackView, MonitorModeView, TakeLaneView,
};
#[allow(unused_imports)]
pub use layout::{docked_arrangement_layout, DockedArrangementLayout};
#[allow(unused_imports)]
pub use nav_motion::{
    classify_wheel_nav, cursor_anchored_zoom, fit_project, zoom_at_playhead, zoom_to_selection,
    MotionPolicy, NavMotion, NavStep, WheelNavIntent, WheelSource, INERTIA_STOP_SPEED_PX,
    INERTIA_TAU_SECONDS, PLAYHEAD_ZOOM_STEP, TRACK_HEIGHT_ZOOM_STEP, WHEEL_ZOOM_FACTOR,
};
#[allow(unused_imports)]
pub use range::{
    action_bar_rect, action_bar_width, draw_range_action_bar, draw_range_overlay, RangeBarAction,
    RangeSelection,
};
#[allow(unused_imports)]
pub use tools::{
    draw_tool_bar, is_peek_click, resolve_body_drag_chord, ArrangeTool, DragChordMode,
};
#[allow(unused_imports)]
pub use zones::{
    edge_handle_width, fade_in_handle_rect, fade_out_handle_rect, gain_line_y, pick_clip_zone,
    y_to_gain_db, ClipZone, ClipZoneGeometry, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, EDGE_SLOP_PX,
    FADE_HANDLE_PX, GAIN_STRIP_HALF_PX,
};

use frame::Frame;

const ROOT: WidgetId = WidgetId::new("arrangement");
const ROWS: WidgetId = ROOT.child(1);
const RULER: WidgetId = ROOT.child(2);
const LOOP_BAR: WidgetId = ROOT.child(3);
const HEADERS: WidgetId = ROOT.child(4);
const HBAR: WidgetId = ROOT.child(5);
const VBAR: WidgetId = ROOT.child(6);
const HEADER_ID: WidgetId = ROOT.child(7);

impl Ui {
    pub fn arrangement(
        &mut self,
        rect: Rect,
        view: &ArrangementView,
        state: &mut ArrangementState,
    ) -> ArrangementOutput {
        let layout = arrangement_layout(rect);
        let actions = navigate::run(self, view, &layout, state);
        let frame = Frame::new(view, layout, state.vertical.offset);
        let overlaps = overlap::sweep(&view.clips, view.tracks.len());
        let mut output = ArrangementOutput {
            actions,
            clips: Vec::new(),
            headers: Vec::new(),
            overlaps: overlaps.pairs,
            layout,
            opened: Vec::new(),
        };
        let empty = view.tracks.is_empty();
        let marks = ruler(view.viewport, f64::from(frame.area.width), &view.meters);
        let mut shown = Vec::new();
        draw::backgrounds(self, &frame);
        if empty {
            draw::empty_hint(self, &frame);
        } else {
            draw::grid(self, &frame, &marks);
        }
        headers::draw(self, &frame, state, &mut output);
        if !empty {
            clips::draw(self, &frame, &overlaps, &mut output, &mut shown);
        }
        let (picked, opened) = gesture::run(self, &frame, state, shown);
        output.actions.extend(picked);
        output.opened = opened;
        output.actions.extend(loops::run(self, &frame, state));
        if !empty {
            let marquee = state.press.as_ref().and_then(|press| press.marquee(&frame));
            feedback::draw(self, &frame, marquee);
        }
        draw::ruler_band(self, &frame, &marks);
        draw::loop_band(self, &frame);
        draw::markers(self, &frame, empty);
        output
    }
}
