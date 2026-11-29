use purloom_gfx::Rect;

use crate::layout::{inset, split_top, tidy};
use crate::theme::{SPACE_2, SPACE_3};
use crate::views::{AudioAction, AutomationAction, DeviceAction, NoteAction};

const CLOSE_SIDE: f32 = 24.0;

pub fn dock_body(rect: Rect) -> Rect {
    let body = inset(tidy(rect), SPACE_3, SPACE_2);
    let (_, below) = split_top(body, CLOSE_SIDE);
    Rect::new(
        below.x,
        below.y + SPACE_2,
        below.width,
        (below.height - SPACE_2).max(0.0),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DockAction {
    Close,
    Expand,
    Audio(AudioAction),
    Notes(NoteAction),
    Devices(DeviceAction),
    Automation(AutomationAction),
}
