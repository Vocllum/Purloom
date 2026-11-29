use purloom_gfx::Rect;

use crate::layout::split_bottom;
use crate::theme::{MODAL_TITLE_HEIGHT, SPACE_2, SPACE_4, TEXT_13};
use crate::{ButtonKind, Event, Key, Ui, WidgetId};

const WIDTH: f32 = 460.0;
const BUTTON_WIDTH: f32 = 112.0;
const BUTTON_HEIGHT: f32 = 32.0;
const BUTTON: u64 = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfirmButton<'a> {
    pub label: &'a str,
    pub kind: ButtonKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfirmView<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub buttons: &'a [ConfirmButton<'a>],
    pub default: usize,
    pub cancel: usize,
}

impl Ui {
    pub fn confirm(&mut self, id: WidgetId, view: &ConfirmView) -> Option<usize> {
        let text_width = (WIDTH - 2.0 * SPACE_4).max(1.0);
        let body = self.paragraph_height(text_width, view.body, TEXT_13);
        let height = MODAL_TITLE_HEIGHT + body + SPACE_4 + BUTTON_HEIGHT + 2.0 * SPACE_4;
        let opening = self.region(id.child(BUTTON)).is_none();
        let entered = self.events().iter().enumerate().any(|(index, event)| {
            matches!(
                event,
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    repeat: false,
                    ..
                }
            ) && (!opening || self.keyboard_free_at(index))
        });
        let content = self.begin_modal(id, view.title, (WIDTH, height));
        let (footer, rest) = split_bottom(content, BUTTON_HEIGHT);
        let secondary = self.theme().palette.text_secondary;
        self.paragraph(rest, view.body, TEXT_13, secondary);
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
            let id = id.child(BUTTON + index as u64);
            if self
                .action_button(id, cell, button.label, kind, true)
                .clicked
            {
                chosen = Some(index);
            }
        }
        if chosen.is_none() {
            chosen = self.mnemonic(view);
        }
        if chosen.is_none() && entered && !view.buttons.is_empty() {
            chosen = Some(view.default);
        }
        let dismissed = self.end_modal();
        if chosen.is_none() && dismissed && !view.buttons.is_empty() {
            chosen = Some(view.cancel);
        }
        chosen
    }

    fn mnemonic(&self, view: &ConfirmView) -> Option<usize> {
        self.events().iter().find_map(|event| {
            let Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
            } = event
            else {
                return None;
            };
            if modifiers.shift || modifiers.control || modifiers.alt || modifiers.meta {
                return None;
            }
            let name = format!("{key:?}");
            let letter = name.chars().next().filter(|_| name.len() == 1)?;
            view.buttons.iter().position(|button| {
                let first = button.label.chars().find(|c| c.is_alphabetic());
                first.is_some_and(|c| c.eq_ignore_ascii_case(&letter))
            })
        })
    }
}
