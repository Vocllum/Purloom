use purloom_gfx::{Color, Command, Rect};

use super::Tone;
use crate::layout::{column, inset, split_left, split_right, split_top, tidy, Size};
use crate::theme::{
    CONTROL_COMPACT, CONTROL_STANDARD, SPACE_2, SPACE_3, SPACE_4, TEXT_10, TEXT_11, TEXT_12,
    TEXT_13,
};
use crate::{Align, ButtonKind, Icon, Material, MenuItem, MenuState, Ui, WidgetId};

const INSPECTOR: WidgetId = WidgetId::new("shell.inspector");
const CLOSE: WidgetId = INSPECTOR.child(1);
const DEVICE: WidgetId = INSPECTOR.child(2);
const CHANNELS: WidgetId = INSPECTOR.child(3);
const REFRESH: WidgetId = INSPECTOR.child(4);

const HEADER: f32 = 36.0;
const CARD: f32 = 56.0;
const COLOR_BAR: f32 = 4.0;
const LABEL_WIDTH: f32 = 68.0;
const REFRESH_WIDTH: f32 = 68.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionView<'a> {
    pub title: &'a str,
    pub detail: &'a str,
    pub swatch: Option<Color>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputView<'a> {
    pub device: &'a str,
    pub devices: &'a [MenuItem],
    pub channels: &'a str,
    pub channel_choices: &'a [MenuItem],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InspectorPanelView<'a> {
    pub selection: SelectionView<'a>,
    pub input: Option<InputView<'a>>,
    pub note: &'a str,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InspectorPanelState {
    pub device: MenuState,
    pub channels: MenuState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorPanelAction {
    Close,
    Device(usize),
    Channels(usize),
    Refresh,
}

struct Flow {
    area: Rect,
    y: f32,
}

impl Flow {
    fn take(&mut self, height: f32) -> Rect {
        let rect = Rect::new(self.area.x, self.y, self.area.width, height);
        self.y += height;
        rect
    }

    fn gap(&mut self, height: f32) {
        self.y += height;
    }

    fn rest(&self) -> Rect {
        Rect::new(
            self.area.x,
            self.y,
            self.area.width,
            (self.area.bottom() - self.y).max(0.0),
        )
    }
}

struct Choice<'a> {
    label: &'a str,
    id: WidgetId,
    current: &'a str,
    items: &'a [MenuItem],
}

impl Ui {
    pub(super) fn inspector_panel(
        &mut self,
        rect: Rect,
        view: &InspectorPanelView,
        state: &mut InspectorPanelState,
    ) -> Vec<InspectorPanelAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let p = self.theme().palette;
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.right() - 1.0, rect.y, 1.0, rect.height),
            radius: 0.0,
            color: p.border_subtle,
        });
        self.push_clip(rect);
        let body = inset(rect, SPACE_3, 0.0);
        let (head, rest) = split_top(body, HEADER);
        let (close, title) = split_right(head, CONTROL_COMPACT);
        self.label(
            title,
            "Inspector",
            TEXT_13.medium(),
            p.text_primary,
            Align::Start,
        );
        let close = Rect::new(
            close.x,
            (close.center().y - CONTROL_COMPACT / 2.0).round(),
            CONTROL_COMPACT,
            CONTROL_COMPACT,
        );
        if self.icon_button(CLOSE, close, Icon::Close).clicked {
            actions.push(InspectorPanelAction::Close);
        }
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, head.bottom() - 1.0, rect.width - 1.0, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        let mut flow = Flow {
            area: rest,
            y: rest.y + SPACE_3,
        };
        self.selection_card(flow.take(CARD), &view.selection);
        flow.gap(SPACE_4);
        if let Some(input) = &view.input {
            self.input_section(&mut flow, input, state, &mut actions);
        }
        let note = flow.rest();
        self.paragraph(note, view.note, TEXT_12, view.tone.ink(&p));
        self.pop_clip();
        actions
    }

    fn selection_card(&mut self, card: Rect, view: &SelectionView) {
        let p = self.theme().palette;
        self.panel(card, Material::Recessed);
        let mut text = inset(card, SPACE_3, 0.0);
        if let Some(color) = view.swatch {
            let (bar, rest) = split_left(text, COLOR_BAR);
            self.scene().push(Command::Rect {
                rect: Rect::new(
                    bar.x,
                    card.y + SPACE_2,
                    bar.width,
                    card.height - 2.0 * SPACE_2,
                ),
                radius: COLOR_BAR / 2.0,
                color,
            });
            text = Rect::new(
                rest.x + SPACE_2,
                rest.y,
                (rest.width - SPACE_2).max(0.0),
                rest.height,
            );
        }
        let lines = column(
            inset(text, 0.0, 10.0),
            &[
                Size::Fixed(TEXT_13.line_height),
                Size::Fixed(TEXT_11.line_height),
            ],
            2.0,
        );
        self.label(
            lines[0],
            view.title,
            TEXT_13.medium(),
            p.text_primary,
            Align::Start,
        );
        self.label(
            lines[1],
            view.detail,
            TEXT_11,
            p.text_secondary,
            Align::Start,
        );
    }

    fn input_section(
        &mut self,
        flow: &mut Flow,
        input: &InputView,
        state: &mut InspectorPanelState,
        actions: &mut Vec<InspectorPanelAction>,
    ) {
        let p = self.theme().palette;
        let (refresh, title) = split_right(flow.take(CONTROL_COMPACT), REFRESH_WIDTH);
        self.label(
            title,
            "RECORDING INPUT",
            TEXT_10.medium(),
            p.text_muted,
            Align::Start,
        );
        if self
            .action_button(REFRESH, refresh, "Refresh", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(InspectorPanelAction::Refresh);
        }
        flow.gap(SPACE_2);
        let device = Choice {
            label: "Device",
            id: DEVICE,
            current: input.device,
            items: input.devices,
        };
        if let Some(index) = self.choice_row(flow, &device, &mut state.device) {
            actions.push(InspectorPanelAction::Device(index));
        }
        flow.gap(SPACE_2);
        let channels = Choice {
            label: "Channels",
            id: CHANNELS,
            current: input.channels,
            items: input.channel_choices,
        };
        if let Some(index) = self.choice_row(flow, &channels, &mut state.channels) {
            actions.push(InspectorPanelAction::Channels(index));
        }
        flow.gap(SPACE_3);
    }

    fn choice_row(
        &mut self,
        flow: &mut Flow,
        choice: &Choice,
        state: &mut MenuState,
    ) -> Option<usize> {
        let p = self.theme().palette;
        let (name, field) = split_left(flow.take(CONTROL_STANDARD), LABEL_WIDTH);
        self.label(name, choice.label, TEXT_12, p.text_secondary, Align::Start);
        if choice.items.is_empty() {
            state.open = false;
            self.panel(field, Material::Recessed);
            self.label(
                inset(field, SPACE_2, 0.0),
                choice.current,
                TEXT_12,
                p.text_muted,
                Align::Start,
            );
            return None;
        }
        self.dropdown(choice.id, field, choice.current, choice.items, state)
    }
}
