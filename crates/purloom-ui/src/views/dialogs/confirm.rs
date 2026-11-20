use purloom_gfx::Rect;

use crate::layout::split_bottom;
use crate::theme::{MODAL_TITLE_HEIGHT, SPACE_2, SPACE_4, TEXT_13, TEXT_SECONDARY};
use crate::{ButtonKind, Event, Key, Ui, WidgetId};

const WIDTH: f32 = 460.0;
const BUTTON_WIDTH: f32 = 112.0;
const BUTTON_HEIGHT: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfirmButton<'a> {
    pub label: &'a str,
    pub kind: ButtonKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfirmView<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// Left to right.
    pub buttons: &'a [ConfirmButton<'a>],
    /// The button Enter presses; drawn as the primary one.
    pub default: usize,
    /// The button Escape and a click outside the dialog press.
    pub cancel: usize,
}

impl Ui {
    /// A modal question; returns the index of the button pressed this frame.
    pub fn confirm(&mut self, id: WidgetId, view: &ConfirmView) -> Option<usize> {
        let text_width = (WIDTH - 2.0 * SPACE_4).max(1.0);
        let body = self.paragraph_height(text_width, view.body, TEXT_13);
        let height = MODAL_TITLE_HEIGHT + body + SPACE_4 + BUTTON_HEIGHT + 2.0 * SPACE_4;
        let content = self.begin_modal(id, view.title, (WIDTH, height));
        let (footer, rest) = split_bottom(content, BUTTON_HEIGHT);
        self.paragraph(rest, view.body, TEXT_13, TEXT_SECONDARY);
        let count = view.buttons.len() as f32;
        let used = count * BUTTON_WIDTH + (count - 1.0).max(0.0) * SPACE_2;
        let mut x = (footer.right() - used).max(footer.x);
        let mut chosen = None;
        for (index, button) in view.buttons.iter().enumerate() {
            let cell = Rect::new(x, footer.y, BUTTON_WIDTH.min(footer.width), footer.height);
            x += BUTTON_WIDTH + SPACE_2;
            let kind = if index == view.default {
                ButtonKind::Primary
            } else {
                button.kind
            };
            let id = id.child(10 + index as u64);
            if self
                .action_button(id, cell, button.label, kind, true)
                .clicked
            {
                chosen = Some(index);
            }
        }
        let entered = self.events().iter().any(|event| {
            matches!(
                event,
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    repeat: false,
                    ..
                }
            )
        });
        if chosen.is_none() && entered && !view.buttons.is_empty() {
            chosen = Some(view.default);
        }
        let dismissed = self.end_modal();
        if chosen.is_none() && dismissed && !view.buttons.is_empty() {
            chosen = Some(view.cancel);
        }
        chosen
    }
}
