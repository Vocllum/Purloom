use purloom_gfx::{Command, Rect};

use crate::layout::{inset, row, split_bottom, split_left, split_right, split_top, Size};
use crate::theme::{
    CONTROL_PRIMARY, CONTROL_STANDARD, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_10, TEXT_11,
    TEXT_12, TEXT_13,
};
use crate::{Align, ButtonKind, Event, Key, MenuItem, MenuState, TextField, Ui, WidgetId};

const WIDTH: f32 = 760.0;
const HEIGHT: f32 = 368.0;
const SUBTITLE: f32 = 18.0;
const FOOTER: f32 = 56.0;
const COLUMN_GAP: f32 = 32.0;
const LABEL_WIDTH: f32 = 92.0;
const BROWSE_WIDTH: f32 = 92.0;
const BUTTON_WIDTH: f32 = 96.0;
const SECTION: f32 = 14.0;
const VALUE_WIDTH: f32 = 148.0;
const RANGE_WIDTH: f32 = 188.0;
const PATH: u64 = 16;
const BROWSE: u64 = 17;
const RATE: u64 = 18;
const DEPTH: u64 = 19;
const DITHER: u64 = 20;
const CANCEL: u64 = 21;
const EXPORT: u64 = 22;
const RANGE: u64 = 23;
const SAFETY_NOTE: &str =
    "Renders offline to a temporary file. An existing file is never touched if the export fails.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeChoice<'a> {
    pub label: &'a str,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportView<'a> {
    pub subtitle: &'a str,
    pub ranges: &'a [RangeChoice<'a>],
    pub range: usize,
    pub rates: &'a [&'a str],
    pub rate: usize,
    pub depths: &'a [&'a str],
    pub depth: usize,
    pub dither: bool,
    pub dither_enabled: bool,
    pub problem: Option<&'a str>,
    pub summary: &'a str,
    pub footer: &'a str,
    pub can_export: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportState {
    pub path: TextField,
    pub range_menu: MenuState,
    pub rate_menu: MenuState,
    pub depth_menu: MenuState,
}

impl ExportState {
    fn popup_open(&self) -> bool {
        self.range_menu.open || self.rate_menu.open || self.depth_menu.open
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportAction {
    Browse,
    Range(usize),
    Rate(usize),
    Depth(usize),
    Dither(bool),
    Submit,
    Cancel,
}

fn choices(labels: &[&str], selected: usize) -> Vec<MenuItem> {
    labels
        .iter()
        .enumerate()
        .map(|(index, label)| MenuItem {
            label: (*label).to_owned(),
            shortcut: None,
            enabled: true,
            checked: Some(index == selected),
            separator_after: false,
        })
        .collect()
}

fn range_choices(view: &ExportView) -> Vec<MenuItem> {
    view.ranges
        .iter()
        .enumerate()
        .map(|(index, choice)| MenuItem {
            label: choice.label.to_owned(),
            shortcut: None,
            enabled: choice.enabled,
            checked: Some(index == view.range),
            separator_after: false,
        })
        .collect()
}

struct Column {
    area: Rect,
    y: f32,
}

impl Column {
    fn take(&mut self, height: f32) -> Rect {
        let rect = Rect::new(self.area.x, self.y, self.area.width, height);
        self.y += height;
        rect
    }

    fn gap(&mut self, height: f32) {
        self.y += height;
    }
}

impl Ui {
    pub fn export_dialog(
        &mut self,
        id: WidgetId,
        view: &ExportView,
        state: &mut ExportState,
    ) -> Option<ExportAction> {
        let path_id = id.child(PATH);
        let opening = self.region(path_id).is_none();
        let content = self.begin_modal(id, "Export", (WIDTH, HEIGHT));
        if opening {
            self.focus(path_id);
            state.path.edit.select_all();
        }
        let p = self.theme().palette;
        let mut action = None;
        let (subtitle, rest) = split_top(content, SUBTITLE);
        self.label(subtitle, view.subtitle, TEXT_12, p.text_muted, Align::Start);
        let (footer, rest) = split_bottom(rest, FOOTER);
        let (gap, body) = split_top(rest, SPACE_2 + 1.0);
        for y in [gap.bottom() - 1.0, footer.y] {
            self.scene().push(Command::Rect {
                rect: Rect::new(content.x - SPACE_4, y, content.width + 2.0 * SPACE_4, 1.0),
                radius: 0.0,
                color: p.border_subtle,
            });
        }
        let columns = row(
            inset(body, 0.0, SPACE_3),
            &[Size::Fill(1.0), Size::Fixed(COLUMN_GAP), Size::Fill(1.0)],
            0.0,
        );
        self.source_column(id, columns[0], view, state);
        if let Some(chosen) = self.format_column(id, columns[2], view, state, opening) {
            action = Some(chosen);
        }
        let footer = inset(footer, 0.0, SPACE_3);
        let (buttons, text) = split_right(footer, 2.0 * BUTTON_WIDTH + SPACE_2);
        let lines = [
            Rect::new(text.x, text.y, text.width, TEXT_12.line_height),
            Rect::new(
                text.x,
                text.y + TEXT_12.line_height + 1.0,
                text.width,
                TEXT_11.line_height,
            ),
        ];
        self.label(lines[0], view.footer, TEXT_12, p.text_primary, Align::Start);
        self.label(lines[1], SAFETY_NOTE, TEXT_11, p.text_muted, Align::Start);
        let cells = row(
            buttons,
            &[Size::Fixed(BUTTON_WIDTH), Size::Fixed(BUTTON_WIDTH)],
            SPACE_2,
        );
        let cells = cells.iter().map(|cell| {
            Rect::new(
                cell.x,
                cell.y + (cell.height - CONTROL_PRIMARY) / 2.0,
                cell.width,
                CONTROL_PRIMARY,
            )
        });
        let cells: Vec<Rect> = cells.collect();
        if self
            .action_button(
                id.child(CANCEL),
                cells[0],
                "Cancel",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            action = Some(ExportAction::Cancel);
        }
        if self
            .action_button(
                id.child(EXPORT),
                cells[1],
                "Export",
                ButtonKind::Primary,
                view.can_export,
            )
            .clicked
        {
            action = Some(ExportAction::Submit);
        }
        let entered = !self.has_focus(path_id)
            && self.events().iter().any(|event| {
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
        if action.is_none() && entered && view.can_export && !opening && !state.popup_open() {
            action = Some(ExportAction::Submit);
        }
        action = self.format_popups(id, view, state).or(action);
        let dismissed = self.end_modal();
        if action.is_none() && dismissed {
            action = Some(ExportAction::Cancel);
        }
        action
    }

    fn format_popups(
        &mut self,
        id: WidgetId,
        view: &ExportView,
        state: &mut ExportState,
    ) -> Option<ExportAction> {
        let ranges = range_choices(view);
        let range = self.menu(id.child(RANGE).child(0), &ranges, &mut state.range_menu);
        let rates = choices(view.rates, view.rate);
        let rate = self.menu(id.child(RATE).child(0), &rates, &mut state.rate_menu);
        let depths = choices(view.depths, view.depth);
        let depth = self.menu(id.child(DEPTH).child(0), &depths, &mut state.depth_menu);
        let range = range.chosen.filter(|index| *index != view.range);
        let rate = rate.chosen.filter(|index| *index != view.rate);
        let depth = depth.chosen.filter(|index| *index != view.depth);
        range
            .map(ExportAction::Range)
            .or_else(|| rate.map(ExportAction::Rate))
            .or_else(|| depth.map(ExportAction::Depth))
    }

    fn source_column(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &ExportView,
        state: &mut ExportState,
    ) {
        let p = self.theme().palette;
        let mut column = Column { area, y: area.y };
        self.section_label(column.take(SECTION), "SOURCE");
        column.gap(SPACE_2);
        self.value_line(column.take(TEXT_13.line_height), "Master mix");
        self.label(
            column.take(TEXT_11.line_height),
            "Every track after its devices and mix settings",
            TEXT_11,
            p.text_muted,
            Align::Start,
        );
        column.gap(SPACE_4 + SPACE_2);
        self.section_label(column.take(SECTION), "RANGE");
        column.gap(SPACE_2);
        let field = column.take(CONTROL_STANDARD);
        let field = Rect::new(field.x, field.y, field.width.min(RANGE_WIDTH), field.height);
        let current = view
            .ranges
            .get(view.range)
            .map_or("", |choice| choice.label);
        self.dropdown_button(id.child(RANGE), field, current, &mut state.range_menu);
        column.gap(SPACE_2);
        let rest = Rect::new(
            area.x,
            column.y,
            area.width,
            (area.bottom() - column.y).max(0.0),
        );
        self.paragraph(rest, view.summary, TEXT_11, p.text_muted);
    }

    fn format_column(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &ExportView,
        state: &mut ExportState,
        opening: bool,
    ) -> Option<ExportAction> {
        let p = self.theme().palette;
        let mut action = None;
        let mut column = Column { area, y: area.y };
        let heading = column.take(SECTION);
        self.section_label(heading, "FORMAT");
        self.label(heading, "WAV", TEXT_11, p.text_muted, Align::End);
        column.gap(SPACE_2);
        let (label, field) = split_left(column.take(CONTROL_STANDARD), LABEL_WIDTH);
        self.label(
            label,
            "Sample rate",
            TEXT_12,
            p.text_secondary,
            Align::Start,
        );
        let current = view.rates.get(view.rate).copied().unwrap_or_default();
        self.dropdown_button(id.child(RATE), field, current, &mut state.rate_menu);
        column.gap(SPACE_2);
        let (label, field) = split_left(column.take(CONTROL_STANDARD), LABEL_WIDTH);
        self.label(label, "Bit depth", TEXT_12, p.text_secondary, Align::Start);
        let current = view.depths.get(view.depth).copied().unwrap_or_default();
        self.dropdown_button(id.child(DEPTH), field, current, &mut state.depth_menu);
        column.gap(SPACE_2);
        let (label, field) = split_left(column.take(CONTROL_STANDARD), LABEL_WIDTH);
        self.label(label, "Dither", TEXT_12, p.text_secondary, Align::Start);
        let toggle = Rect::new(field.x, field.y, VALUE_WIDTH.min(field.width), field.height);
        if view.dither_enabled {
            if self
                .toggle(id.child(DITHER), toggle, "TPDF dither", view.dither)
                .clicked
            {
                action = Some(ExportAction::Dither(!view.dither));
            }
        } else {
            self.label(
                field,
                "Not needed at this depth",
                TEXT_12,
                p.text_muted,
                Align::Start,
            );
        }
        column.gap(SPACE_3);
        self.section_label(column.take(SECTION), "SAVE AS");
        column.gap(SPACE_2);
        let (field, browse) = split_left(
            column.take(CONTROL_STANDARD),
            (area.width - BROWSE_WIDTH - SPACE_2).max(0.0),
        );
        let path_id = id.child(PATH);
        let reply = self.text_field(path_id, field, &mut state.path);
        if reply.submitted && view.can_export && !opening && !state.popup_open() {
            action = Some(ExportAction::Submit);
        }
        let browse = Rect::new(
            browse.x + SPACE_2,
            browse.y,
            browse.width - SPACE_2,
            browse.height,
        );
        if self
            .action_button(
                id.child(BROWSE),
                browse,
                "Choose\u{2026}",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            action = Some(ExportAction::Browse);
        }
        column.gap(SPACE_1);
        if let Some(text) = view.problem {
            self.label(
                column.take(TEXT_12.line_height),
                text,
                TEXT_12,
                p.accent_record,
                Align::Start,
            );
        }
        action
    }

    fn section_label(&mut self, rect: Rect, text: &str) {
        let muted = self.theme().palette.text_muted;
        self.label(rect, text, TEXT_10.medium(), muted, Align::Start);
    }

    fn value_line(&mut self, rect: Rect, text: &str) {
        let primary = self.theme().palette.text_primary;
        self.label(rect, text, TEXT_13.medium(), primary, Align::Start);
    }
}
