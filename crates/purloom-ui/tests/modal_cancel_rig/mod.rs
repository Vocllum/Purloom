#![allow(dead_code)]

use purloom_gfx::{Point, Scene};
use purloom_ui::{Event, Modifiers, Ui, WidgetId};

use crate::chrome_rig::{at, Rig};

pub const DIALOG: WidgetId = WidgetId::new("test.modal-cancel.dialog");

pub fn down(point: Point) -> Event {
    Event::PointerPressed {
        at: point,
        modifiers: Modifiers::default(),
    }
}

pub fn up(point: Point) -> Event {
    Event::PointerReleased { at: point }
}

pub fn moved(point: Point) -> Event {
    Event::PointerMoved(point)
}

pub fn beyond(point: Point) -> Point {
    at(point.x + 40.0, point.y)
}

pub fn frame<T>(
    rig: &mut Rig,
    events: &[Event],
    open: bool,
    base: impl FnOnce(&mut Ui) -> T,
) -> (T, Scene) {
    rig.frame(events, |ui| {
        let drawn = base(ui);
        if open {
            ui.begin_modal(DIALOG, "Export", (200.0, 120.0));
            ui.end_modal();
        }
        drawn
    })
}
