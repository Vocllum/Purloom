use purloom_gfx::{Command, Rect};

use crate::layout::{inset, split_bottom, split_left, split_top, tidy};
use crate::theme::{
    BORDER_SUBTLE, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3, SURFACE_RAISED, TEXT_10, TEXT_11,
    TEXT_12, TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY,
};
use crate::{Align, ButtonKind, Icon, Ui, WidgetId};

const LAYOUT: WidgetId = WidgetId::new("panel-layout");
const CREATE: WidgetId = LAYOUT.child(1);
const MOVE: u64 = 1_000;
const REMOVE: u64 = 2_000;
const ADD: u64 = 3_000;

const CARD_WIDTH: f32 = 150.0;
const CARD_HEIGHT: f32 = 78.0;
const SPARE_HEIGHT: f32 = 30.0;
const BUTTON: f32 = 24.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotView {
    pub label: String,
    pub target: String,
    pub available: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpareView {
    pub label: String,
    pub target: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutView<'a> {
    pub slots: &'a [SlotView],
    pub spare: &'a [SpareView],
    pub has_panel: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutAction {
    Move { slot: usize, forward: bool },
    Remove(usize),
    Add(usize),
    Create,
}

impl Ui {
    pub fn panel_layout(&mut self, rect: Rect, view: &LayoutView) -> Vec<LayoutAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        if !view.has_panel {
            let (text, rest) = split_top(rect, TEXT_13.line_height + SPACE_2);
            self.label(
                text,
                "This device has no panel yet",
                TEXT_13,
                TEXT_MUTED,
                Align::Start,
            );
            let button = Rect::new(rect.x, rest.y, 168.0, 28.0);
            if self
                .action_button(CREATE, button, "Create panel", ButtonKind::Primary, true)
                .clicked
            {
                actions.push(LayoutAction::Create);
            }
            return actions;
        }
        let (slots, rest) = split_top(rect, CARD_HEIGHT + SPACE_2);
        self.push_clip(rect);
        let per_row = ((slots.width / (CARD_WIDTH + SPACE_2)).floor() as usize).max(1);
        for (index, slot) in view.slots.iter().enumerate() {
            let (column, line) = (index % per_row, index / per_row);
            let cell = Rect::new(
                slots.x + column as f32 * (CARD_WIDTH + SPACE_2),
                slots.y + line as f32 * (CARD_HEIGHT + SPACE_2),
                CARD_WIDTH,
                CARD_HEIGHT,
            );
            if cell.y + CARD_HEIGHT > rect.bottom() - SPARE_HEIGHT * 2.0 && line > 0 {
                break;
            }
            self.slot_card(cell, index, view.slots.len(), slot, &mut actions);
        }
        if view.slots.is_empty() {
            self.label(
                slots,
                "The panel has no controls: add one below",
                TEXT_12,
                TEXT_MUTED,
                Align::Start,
            );
        }
        let rows = view.slots.len().div_ceil(per_row).max(1);
        let spare_area = Rect::new(
            rest.x,
            slots.y + rows as f32 * (CARD_HEIGHT + SPACE_2) + SPACE_1,
            rest.width,
            (rect.bottom() - slots.y - rows as f32 * (CARD_HEIGHT + SPACE_2)).max(0.0),
        );
        self.spare_row(spare_area, view, &mut actions);
        self.pop_clip();
        actions
    }

    fn slot_card(
        &mut self,
        cell: Rect,
        index: usize,
        count: usize,
        slot: &SlotView,
        actions: &mut Vec<LayoutAction>,
    ) {
        self.scene().push(Command::Rect {
            rect: cell,
            radius: RADIUS_PANEL,
            color: SURFACE_RAISED,
        });
        self.scene().push(Command::Outline {
            rect: cell,
            radius: RADIUS_PANEL,
            width: 1.0,
            color: if slot.available {
                BORDER_SUBTLE
            } else {
                crate::theme::ACCENT_RECORD
            },
        });
        let body = inset(cell, SPACE_2, SPACE_2);
        let (title, rest) = split_top(body, TEXT_13.line_height);
        let ink = if slot.available {
            TEXT_PRIMARY
        } else {
            TEXT_DISABLED
        };
        self.label(title, &slot.label, TEXT_13.medium(), ink, Align::Start);
        let (target, rest) = split_top(rest, TEXT_10.line_height + 2.0);
        let text = if slot.available {
            slot.target.as_str()
        } else {
            "target missing"
        };
        self.label(target, text, TEXT_10, TEXT_MUTED, Align::Start);
        let (buttons, _) = split_bottom(rest, BUTTON);
        let (left, rest) = split_left(buttons, BUTTON);
        let (middle, rest) = split_left(
            Rect::new(
                rest.x + SPACE_1,
                rest.y,
                (rest.width - SPACE_1).max(0.0),
                rest.height,
            ),
            BUTTON,
        );
        let right = Rect::new(rest.x + SPACE_1, rest.y, BUTTON, rest.height);
        if index > 0 {
            if self
                .icon_button(LAYOUT.child(MOVE + 2 * index as u64), left, Icon::ArrowLeft)
                .clicked
            {
                actions.push(LayoutAction::Move {
                    slot: index,
                    forward: false,
                });
            }
        } else {
            self.icon_disabled(left, Icon::ArrowLeft);
        }
        if index + 1 < count {
            if self
                .icon_button(
                    LAYOUT.child(MOVE + 2 * index as u64 + 1),
                    right,
                    Icon::ArrowRight,
                )
                .clicked
            {
                actions.push(LayoutAction::Move {
                    slot: index,
                    forward: true,
                });
            }
        } else {
            self.icon_disabled(right, Icon::ArrowRight);
        }
        if self
            .icon_button(LAYOUT.child(REMOVE + index as u64), middle, Icon::Close)
            .clicked
        {
            actions.push(LayoutAction::Remove(index));
        }
    }

    fn spare_row(&mut self, area: Rect, view: &LayoutView, actions: &mut Vec<LayoutAction>) {
        if area.height < SPARE_HEIGHT {
            return;
        }
        let (caption, row) = split_top(area, TEXT_11.line_height + SPACE_1);
        if view.spare.is_empty() {
            self.label(
                caption,
                "Every exposed parameter is on the panel",
                TEXT_11,
                TEXT_MUTED,
                Align::Start,
            );
            return;
        }
        self.label(
            caption,
            "Not on the panel",
            TEXT_11,
            TEXT_MUTED,
            Align::Start,
        );
        let mut x = row.x;
        for (index, spare) in view.spare.iter().enumerate() {
            let text = format!("+ {}", spare.label);
            let width = self.text().layout(&text, TEXT_12, None).width() + 2.0 * SPACE_3;
            let cell = Rect::new(x, row.y, width, 26.0);
            x += width + SPACE_2;
            if cell.right() > row.right() {
                break;
            }
            if self
                .action_button(
                    LAYOUT.child(ADD + index as u64),
                    cell,
                    &text,
                    ButtonKind::Plain,
                    true,
                )
                .clicked
            {
                actions.push(LayoutAction::Add(index));
            }
        }
    }
}
