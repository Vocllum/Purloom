use purloom_gfx::{Command, Rect};

use super::ask::{AskQuestion, AskUnavailable, AskView, SEARCH_PLACEHOLDER};
use crate::layout::{coordinate, inset, split_left, split_right, split_top};
use crate::paint::frosted_surface;
use crate::theme::{
    COMMAND_BAR_INPUT_HEIGHT, COMMAND_BAR_WIDTH, CONTROL_COMPACT, ICON_SIZE, RADIUS_CONTROL,
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6, TEXT_10, TEXT_11, TEXT_12, TEXT_13,
};
use crate::{Align, Event, FieldResponse, Icon, Key, TextField, TextStyle, Ui, WidgetId};

const BAR: WidgetId = WidgetId::new("shell.command_bar");
const SCRIM: WidgetId = BAR.child(1);
const PANEL: WidgetId = BAR.child(2);
const QUERY: WidgetId = BAR.child(3);
const ASK: WidgetId = BAR.child(4);
const ROWS: WidgetId = BAR.child(5);
const PINS: WidgetId = BAR.child(6);
const MAX_SUGGESTIONS: usize = 5;
const RESULT_HEIGHT: f32 = 32.0;
const FOOTER_HEIGHT: f32 = 20.0;
const PIN_CELL: f32 = CONTROL_COMPACT;
const PIN_HINT: &str = "Pin to Top Bar";
const UNPIN_HINT: &str = "Unpin from Top Bar";
const PIN_PLACEHOLDER: &str = "Pin commands to the top bar…";
const RUN_FOOTER: &str = "↑↓ choose     Enter run     Tab ask     Esc close";
const PIN_FOOTER: &str = "↑↓ choose     Enter pin or unpin     Esc close";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandAvailability<'a> {
    Available,
    Unavailable(Option<&'a str>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandSuggestion<'a> {
    pub label: &'a str,
    pub shortcut: Option<&'a str>,
    pub group: Option<&'a str>,
    pub icon: Option<&'a str>,
    pub availability: CommandAvailability<'a>,
    pub pin: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandBarSelection {
    Suggestion(usize),
    Ask,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommandListMode {
    #[default]
    Run,
    Pin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandListView<'a> {
    pub suggestions: &'a [CommandSuggestion<'a>],
    pub selected: Option<CommandBarSelection>,
    pub ask_unavailable: Option<AskUnavailable>,
    pub mode: CommandListMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandBarView<'a> {
    Commands(CommandListView<'a>),
    Ask(AskView<'a>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandBarState {
    pub query: TextField,
    /// The caller saves this focus when opening the overlay and restores it on close.
    pub previous_focus: Option<WidgetId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommandBarResponse {
    pub field: FieldResponse,
    pub escape_pressed: bool,
    pub outside_pressed: bool,
    pub hovered: Option<CommandBarSelection>,
    pub clicked: Option<CommandBarSelection>,
    pub pin_clicked: Option<usize>,
}

#[derive(Clone, Copy)]
struct RowLook {
    selected: bool,
    hovered: bool,
    pin_hovered: bool,
}

fn pin_cell(row: Rect) -> Rect {
    let (cell, _) = split_right(inset(row, SPACE_2, 0.0), PIN_CELL);
    inset(cell, 0.0, ((cell.height - PIN_CELL) / 2.0).max(0.0))
}

fn panel_rect(window: Rect, transport_bottom: f32, height: f32) -> Rect {
    let width = COMMAND_BAR_WIDTH.min((window.width - 2.0 * SPACE_4).max(0.0));
    let height = height.min((window.height - 2.0 * SPACE_4).max(0.0));
    let bottom = (window.height - height - SPACE_4).max(0.0);
    let top = (coordinate(transport_bottom) + SPACE_6).clamp(0.0, bottom);
    Rect::new(
        ((window.width - width) / 2.0).round(),
        top.round(),
        width,
        height,
    )
}

impl Ui {
    /// Before each modal `begin_frame`, reserve input after consuming the opening shortcut and its paired text.
    pub fn prepare_command_bar_frame(&mut self) {
        self.prepare_modal_frame();
    }

    /// Draw the modal in a frame reserved with `prepare_command_bar_frame`.
    pub fn command_bar(
        &mut self,
        transport_bottom: f32,
        view: CommandBarView<'_>,
        state: &mut CommandBarState,
    ) -> CommandBarResponse {
        let (width, height) = self.size();
        let window = Rect::new(0.0, 0.0, width as f32, height as f32);
        let readonly = match view {
            CommandBarView::Ask(AskView {
                question: AskQuestion::Browser(question),
                ..
            }) => Some(question),
            _ => None,
        };
        self.begin_modal_overlay();
        self.focus(if readonly.is_some() { PANEL } else { QUERY });
        self.keep_focus(SCRIM);
        self.keep_focus(PANEL);
        let outside_pressed = self.interact(SCRIM, window).pressed;
        let p = self.theme().palette;
        self.scene().push(Command::Rect {
            rect: window,
            radius: 0.0,
            color: p.modal_scrim,
        });

        let body_height = match view {
            CommandBarView::Commands(list) => {
                let ask = usize::from(list.mode == CommandListMode::Run);
                let rows = list.suggestions.len().min(MAX_SUGGESTIONS) + ask;
                rows as f32 * RESULT_HEIGHT + FOOTER_HEIGHT
            }
            CommandBarView::Ask(ask) => ask.body_height(),
        };
        let panel = panel_rect(
            window,
            transport_bottom,
            COMMAND_BAR_INPUT_HEIGHT + body_height,
        );
        self.interact(PANEL, panel);
        let theme = self.theme().clone();
        let reduced_transparency = self.reduced_transparency();
        frosted_surface(self.scene(), panel, 14.0, &theme, reduced_transparency);
        let (head, body) = split_top(panel, COMMAND_BAR_INPUT_HEIGHT);
        self.push_clip(panel);
        self.scene().push(Command::Rect {
            rect: Rect::new(
                head.x + SPACE_3,
                head.bottom() - 1.0,
                (head.width - 2.0 * SPACE_3).max(0.0),
                1.0,
            ),
            radius: 0.0,
            color: p
                .border_subtle
                .with_alpha(if theme.is_dark() { 0.45 } else { 0.65 }),
        });
        let field = if let Some(question) = readonly {
            self.ask_question(head, question);
            FieldResponse::default()
        } else {
            let placeholder = match view {
                CommandBarView::Commands(list) if list.mode == CommandListMode::Pin => {
                    PIN_PLACEHOLDER
                }
                _ => SEARCH_PLACEHOLDER,
            };
            self.command_query(head, &mut state.query, placeholder)
        };
        let rows = match view {
            CommandBarView::Commands(list) => {
                self.command_results(body, list, state.query.edit.text())
            }
            CommandBarView::Ask(ask) => {
                self.ask_panel(ASK, body, ask);
                CommandBarResponse::default()
            }
        };
        self.pop_clip();
        let escape_pressed = (readonly.is_some() || field.cancelled)
            && self.events().iter().any(|event| {
                matches!(event, Event::Key { key: Key::Escape, pressed: true, repeat: false, modifiers } if !modifiers.primary() && !modifiers.alt)
            });
        self.end_modal_overlay();
        CommandBarResponse {
            field,
            escape_pressed,
            outside_pressed,
            hovered: rows.hovered,
            clicked: rows.clicked,
            pin_clicked: rows.pin_clicked,
        }
    }

    fn command_query(
        &mut self,
        head: Rect,
        query: &mut TextField,
        placeholder: &str,
    ) -> FieldResponse {
        let field = self.text_field(QUERY, inset(head, SPACE_3, SPACE_2), query);
        if query.edit.text().is_empty() && query.edit.preedit().is_none() {
            let muted = self.theme().palette.text_muted;
            self.label(
                inset(head, 2.0 * SPACE_3, 0.0),
                placeholder,
                TEXT_13,
                muted,
                Align::Start,
            );
        }
        field
    }

    fn command_results(
        &mut self,
        body: Rect,
        list: CommandListView<'_>,
        query: &str,
    ) -> CommandBarResponse {
        let mut rows = CommandBarResponse::default();
        let mut pin_hint = None;
        let mut rest = inset(body, SPACE_2, 0.0);
        for (index, result) in list.suggestions.iter().take(MAX_SUGGESTIONS).enumerate() {
            let (row, next) = split_top(rest, RESULT_HEIGHT);
            let selection = CommandBarSelection::Suggestion(index);
            let selected = list.selected == Some(selection);
            let result = match list.mode {
                CommandListMode::Run => *result,
                CommandListMode::Pin => CommandSuggestion {
                    pin: Some(result.pin.unwrap_or(false)),
                    ..*result
                },
            };
            pin_hint = self
                .command_row(&mut rows, selection, row, result, selected)
                .or(pin_hint);
            rest = next;
        }
        if list.mode == CommandListMode::Run && !query.is_empty() {
            let (row, next) = split_top(rest, RESULT_HEIGHT);
            let label = format!("Ask Assistant: \"{query}\"");
            let availability = list
                .ask_unavailable
                .map_or(CommandAvailability::Available, |state| {
                    CommandAvailability::Unavailable(Some(state.reason(false)))
                });
            let ask = CommandSuggestion {
                label: &label,
                shortcut: Some("Tab"),
                group: None,
                icon: None,
                availability,
                pin: None,
            };
            let selection = CommandBarSelection::Ask;
            let selected = list.selected == Some(selection);
            self.command_row(&mut rows, selection, row, ask, selected);
            rest = next;
        }
        let footer = match (list.mode, pin_hint) {
            (CommandListMode::Run, Some(hint)) => hint,
            (CommandListMode::Run, None) => RUN_FOOTER,
            (CommandListMode::Pin, _) => PIN_FOOTER,
        };
        let muted = self.theme().palette.text_muted;
        self.label(rest, footer, TEXT_11, muted, Align::Center);
        rows
    }

    fn command_row(
        &mut self,
        picks: &mut CommandBarResponse,
        selection: CommandBarSelection,
        row: Rect,
        result: CommandSuggestion<'_>,
        selected: bool,
    ) -> Option<&'static str> {
        let slot = match selection {
            CommandBarSelection::Suggestion(index) => index,
            CommandBarSelection::Ask => MAX_SUGGESTIONS,
        } as u64;
        let id = ROWS.child(slot);
        let body = self.interact(id, row);
        self.keep_focus(id);
        let mut look = RowLook {
            selected,
            hovered: body.hovered,
            pin_hovered: false,
        };
        let mut hint = None;
        if let Some(pinned) = result.pin {
            let pin_id = PINS.child(slot);
            let pin = self.interact(pin_id, pin_cell(row));
            self.keep_focus(pin_id);
            look.hovered |= pin.hovered;
            look.pin_hovered = pin.hovered;
            if pin.hovered {
                hint = Some(if pinned { UNPIN_HINT } else { PIN_HINT });
            }
            if let (true, CommandBarSelection::Suggestion(index)) = (pin.clicked, selection) {
                picks.pin_clicked = Some(index);
            }
        }
        if look.hovered {
            picks.hovered = Some(selection);
        }
        if body.clicked {
            picks.clicked = Some(selection);
        }
        self.command_suggestion(row, result, look);
        hint
    }

    fn measure(&mut self, text: &str, style: TextStyle) -> f32 {
        self.text().layout(text, style, None).width().ceil()
    }

    fn keycap_width(&mut self, shortcut: &str) -> f32 {
        (self.measure(shortcut, TEXT_10.medium()) + 2.0 * SPACE_2).max(CONTROL_COMPACT)
    }

    fn pin_mark(&mut self, cell: Rect, pinned: bool, look: RowLook) {
        let p = self.theme().palette;
        let lit = look.selected || look.hovered;
        let (icon, ink) = match (pinned, lit) {
            (true, _) if look.pin_hovered => (Icon::PinFilled, p.text_primary),
            (true, _) => (Icon::PinFilled, p.accent_selection),
            (false, true) if look.pin_hovered => (Icon::Pin, p.text_primary),
            (false, true) => (Icon::Pin, p.text_muted),
            (false, false) => return,
        };
        let inner = (cell.width - ICON_SIZE) / 2.0;
        self.draw_icon(icon, inset(cell, inner, inner), ink);
    }

    fn command_suggestion(&mut self, row: Rect, result: CommandSuggestion<'_>, look: RowLook) {
        let p = self.theme().palette;
        if look.selected {
            self.scene().push(Command::Rect {
                rect: row,
                radius: RADIUS_CONTROL,
                color: p.surface_active,
            });
            let (edge, _) = split_left(inset(row, 0.0, SPACE_1), 2.0);
            self.scene().push(Command::Rect {
                rect: edge,
                radius: 1.0,
                color: p.accent_selection,
            });
        }
        let (reason, ink) = match result.availability {
            CommandAvailability::Available => (None, p.text_primary),
            CommandAvailability::Unavailable(reason) => (
                Some(
                    reason
                        .filter(|reason| !reason.is_empty())
                        .unwrap_or("Not available right now."),
                ),
                p.text_disabled,
            ),
        };
        let mut text = inset(row, SPACE_2, 0.0);
        if let Some(pinned) = result.pin {
            self.pin_mark(pin_cell(row), pinned, look);
            text = split_right(split_right(text, PIN_CELL).1, SPACE_1).1;
        }
        if let Some(shortcut) = result.shortcut {
            let width = self.keycap_width(shortcut);
            let (cap, rest) = split_right(text, width.min(text.width / 2.0));
            let cap = inset(cap, 0.0, SPACE_2);
            self.scene().push(Command::Rect {
                rect: cap,
                radius: RADIUS_CONTROL,
                color: p.shell_inset,
            });
            self.scene().push(Command::Outline {
                rect: cap,
                radius: RADIUS_CONTROL,
                width: 1.0,
                color: p.border_subtle.with_alpha(0.65),
            });
            self.label(
                inset(cap, SPACE_1, 0.0),
                shortcut,
                TEXT_10.medium(),
                p.text_secondary,
                Align::Center,
            );
            text = split_right(rest, SPACE_2).1;
        }
        if let Some(group) = result.group {
            let width = self.measure(group, TEXT_11);
            let (slot, rest) = split_right(text, width.min(text.width / 3.0));
            self.label(slot, group, TEXT_11, p.text_muted, Align::End);
            text = split_right(rest, SPACE_2).1;
        }
        if let Some(icon) = result.icon {
            let (slot, rest) = split_left(text, CONTROL_COMPACT);
            self.label(slot, icon, TEXT_13, ink, Align::Start);
            text = rest;
        }
        let title = if let Some(reason) = reason {
            let (title, detail) = split_top(text, TEXT_12.line_height);
            self.label(detail, reason, TEXT_11, p.text_muted, Align::Start);
            title
        } else {
            text
        };
        self.label(title, result.label, TEXT_12, ink, Align::Start);
    }
}
