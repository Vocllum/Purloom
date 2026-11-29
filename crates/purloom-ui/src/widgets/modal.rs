use purloom_gfx::{Command, Rect};

use super::{window_rect, Align, Material};
use crate::layout::{extent, inset, split_top};
use crate::theme::{MODAL_TITLE_HEIGHT, SPACE_4, TEXT_15};
use crate::{Event, Key, Ui, WidgetId};

const SCRIM: u64 = 0;
const DIALOG: u64 = 1;

/// Backdrop treatment behind modal dialogs.
/// Preferences uses `Backdrop::Clear` (D29: no blur, live workspace preview behind Settings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Backdrop {
    Scrim(f32),
    Clear,
}

#[derive(Clone, Copy)]
pub(crate) struct Dismissal {
    pub(crate) outside: bool,
    pub(crate) escapes: usize,
}

impl Ui {
    /// Opens the overlay of a centred dialog and returns its content rectangle, ending a live pointer capture when the dialog first appears; `end_modal` closes it.
    pub fn begin_modal(&mut self, id: WidgetId, title: &str, size: (f32, f32)) -> Rect {
        let alpha = self.theme().palette.modal_scrim.a;
        self.begin_modal_with_backdrop(id, title, size, Backdrop::Scrim(alpha))
    }

    /// Like `begin_modal`, allowing an explicit `Backdrop` (e.g. `Backdrop::Clear` for live-preview Settings).
    pub fn begin_modal_with_backdrop(
        &mut self,
        id: WidgetId,
        title: &str,
        size: (f32, f32),
        backdrop: Backdrop,
    ) -> Rect {
        let window = window_rect(self);
        let opening = self.region(id.child(SCRIM)).is_none();
        if opening && self.is_dragging() {
            self.cancel_capture();
        }
        self.begin_overlay();
        let outside = self.interact(id.child(SCRIM), window).pressed;
        let escapes = self
            .events()
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            })
            .count();
        self.modals.push(Dismissal { outside, escapes });
        if opening || !self.wants_keyboard() {
            self.focus(id);
        }
        let room = |side: f32| (side - 2.0 * SPACE_4).max(0.0);
        let width = extent(size.0).min(room(window.width));
        let height = extent(size.1).min(room(window.height));
        let dialog = Rect::new(
            ((window.width - width) / 2.0).round(),
            ((window.height - height) / 2.0).round(),
            width,
            height,
        );
        self.interact(id.child(DIALOG), dialog);
        let p = self.theme().palette;
        match backdrop {
            Backdrop::Scrim(alpha) => {
                let color = p.modal_scrim.with_alpha(alpha.clamp(0.0, 1.0));
                self.scene().push(Command::Rect {
                    rect: window,
                    radius: 0.0,
                    color,
                });
            }
            Backdrop::Clear => {
                // D29: zero blur and no opaque dimming so workspace changes preview live behind Settings.
            }
        }
        self.panel(dialog, Material::Floating);
        let (head, body) = split_top(dialog, MODAL_TITLE_HEIGHT);
        self.label(
            inset(head, SPACE_4, 0.0),
            title,
            TEXT_15.medium(),
            p.text_primary,
            Align::Start,
        );
        let padded = inset(body, SPACE_4, 0.0);
        split_top(padded, padded.height - SPACE_4).0
    }

    /// Closes the overlay of the innermost `begin_modal`; true when an Escape no menu took or a press outside the dialog asked to dismiss it.
    pub fn end_modal(&mut self) -> bool {
        let Some(dismissal) = self.modals.pop() else {
            return false;
        };
        self.end_overlay();
        dismissal.outside || dismissal.escapes > 0
    }
}
