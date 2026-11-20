mod clips;
mod controls;
mod draw;
mod feedback;
mod frame;
mod gesture;
mod headers;
mod hold;
mod layout;
mod loops;
mod model;
mod navigate;
mod overlap;
mod ruler_press;
mod tracks;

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
