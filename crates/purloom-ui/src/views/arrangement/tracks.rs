use purloom_gfx::{Point, Rect};

use crate::{Button, Interaction, Ui};

use super::frame::Frame;
use super::gesture::finite;
use super::headers::Parts;
use super::hold::{drive, Held, Step, Taps};
use super::model::{ArrangementAction, ArrangementState, ContextTarget};
use super::HEADERS;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cell {
    id: u64,
    row: usize,
    area: Rect,
    name: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HeaderPress {
    held: Held,
    id: u64,
    row: usize,
}

fn live(f: &Frame, id: u64, row: usize) -> bool {
    f.view.tracks.get(row).is_some_and(|track| track.id == id)
}

impl Cell {
    pub fn new(f: &Frame, row: usize, rect: Rect, parts: &Parts) -> Self {
        let headers = f.layout.headers;
        let clip = Rect::new(headers.x, f.area.y, headers.width, f.area.height);
        Self {
            id: f.view.tracks[row].id,
            row,
            area: rect.intersect(clip),
            name: parts.name.intersect(clip),
        }
    }
}

pub(super) fn run(
    ui: &mut Ui,
    f: &Frame,
    state: &mut ArrangementState,
    touch: &Interaction,
    out: &mut Vec<ArrangementAction>,
) {
    let menu = ui.interact_button(HEADERS, f.layout.headers, Button::Secondary);
    let pointer = ui.pointer().and_then(finite);
    let taps = Taps::scan(ui.events(), f.layout.headers);
    let cells = &state.cells;
    let pick = |at: Point| {
        let found = cells.iter().find(|cell| cell.area.contains(at));
        found.copied().filter(|cell| live(f, cell.id, cell.row))
    };
    if menu.pressed {
        let at = taps.menu.or(pointer).unwrap_or_default();
        out.extend(pick(at).map(|cell| ArrangementAction::ContextMenu {
            target: ContextTarget::Track(cell.row),
            at,
        }));
    }
    drive(
        &mut state.header,
        touch,
        pointer,
        &taps,
        |held, step| match (held, step) {
            (None, Step::Press(at)) => {
                let cell = pick(at)?;
                if touch.double_clicked && cell.name.contains(at) {
                    out.push(ArrangementAction::RenameTrack { track: cell.row });
                    return None;
                }
                Some(HeaderPress {
                    held: Held::new(at),
                    id: cell.id,
                    row: cell.row,
                })
            }
            (Some(mut press), Step::Hold(to)) => {
                press.held.follow(to);
                Some(press)
            }
            (Some(mut press), Step::Release(to)) => {
                press.held.follow(to);
                if !press.held.began && live(f, press.id, press.row) {
                    out.push(ArrangementAction::ClickTrack {
                        track: press.row,
                        modifiers: touch.modifiers,
                    });
                }
                None
            }
            _ => None,
        },
    );
}
