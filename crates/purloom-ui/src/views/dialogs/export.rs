use purloom_gfx::Rect;

use crate::layout::{column, row, split_left, split_right, Size};
use crate::theme::{
    ACCENT_RECORD, CONTROL_STANDARD, SPACE_2, SPACE_3, TEXT_12, TEXT_13, TEXT_MUTED, TEXT_SECONDARY,
};
use crate::{Align, ButtonKind, Event, Key, TextField, Ui, WidgetId};

const WIDTH: f32 = 580.0;
const HEIGHT: f32 = 344.0;
const LABEL_WIDTH: f32 = 108.0;
const BROWSE_WIDTH: f32 = 96.0;
const BUTTON_WIDTH: f32 = 112.0;
const ROW: f32 = CONTROL_STANDARD + 4.0;
const PATH: u64 = 16;
const BROWSE: u64 = 17;
const RATE: u64 = 18;
const DEPTH: u64 = 19;
const DITHER: u64 = 20;
const CANCEL: u64 = 21;
const EXPORT: u64 = 22;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportView<'a> {
    pub rates: &'a [&'a str],
    pub rate: usize,
    pub depths: &'a [&'a str],
    pub depth: usize,
    pub dither: bool,
    pub dither_enabled: bool,
    pub problem: Option<&'a str>,
    pub summary: &'a str,
    pub can_export: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportState {
    pub path: TextField,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportAction {
    Browse,
    Rate(usize),
    Depth(usize),
    Dither(bool),
    Submit,
    Cancel,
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
        let content = self.begin_modal(id, "Export audio", (WIDTH, HEIGHT));
        if opening {
            self.focus(path_id);
            state.path.edit.select_all();
        }
        let rows = column(
            content,
            &[
                Size::Fixed(ROW),
                Size::Fixed(TEXT_12.line_height),
                Size::Fixed(ROW),
                Size::Fixed(ROW),
                Size::Fixed(ROW),
                Size::Fixed(TEXT_12.line_height),
                Size::Fill(1.0),
                Size::Fixed(CONTROL_STANDARD + 4.0),
            ],
            SPACE_2,
        );
        let mut action = None;
        let (label, control) = split_left(rows[0], LABEL_WIDTH);
        self.label(label, "File", TEXT_13, TEXT_SECONDARY, Align::Start);
        let (browse, field) = split_right(control, BROWSE_WIDTH);
        let field = Rect::new(
            field.x,
            field.y,
            (field.width - SPACE_2).max(0.0),
            field.height,
        );
        let reply = self.text_field(path_id, field, &mut state.path);
        if reply.submitted && view.can_export {
            action = Some(ExportAction::Submit);
        }
        let browse_id = id.child(BROWSE);
        if self
            .action_button(browse_id, browse, "Choose\u{2026}", ButtonKind::Plain, true)
            .clicked
        {
            action = Some(ExportAction::Browse);
        }
        let (_, problem) = split_left(rows[1], LABEL_WIDTH);
        if let Some(text) = view.problem {
            self.label(problem, text, TEXT_12, ACCENT_RECORD, Align::Start);
        }
        let (label, control) = split_left(rows[2], LABEL_WIDTH);
        self.label(label, "Sample rate", TEXT_13, TEXT_SECONDARY, Align::Start);
        if let Some(rate) = self.segmented(id.child(RATE), control, view.rates, view.rate) {
            action = Some(ExportAction::Rate(rate));
        }
        let (label, control) = split_left(rows[3], LABEL_WIDTH);
        self.label(label, "Bit depth", TEXT_13, TEXT_SECONDARY, Align::Start);
        if let Some(depth) = self.segmented(id.child(DEPTH), control, view.depths, view.depth) {
            action = Some(ExportAction::Depth(depth));
        }
        let (label, control) = split_left(rows[4], LABEL_WIDTH);
        self.label(label, "Dither", TEXT_13, TEXT_SECONDARY, Align::Start);
        let toggle = Rect::new(
            control.x,
            control.y,
            148.0_f32.min(control.width),
            control.height,
        );
        let dither = id.child(DITHER);
        if view.dither_enabled {
            if self
                .toggle(dither, toggle, "TPDF dither", view.dither)
                .clicked
            {
                action = Some(ExportAction::Dither(!view.dither));
            }
        } else {
            self.label(
                toggle,
                "Not needed at this depth",
                TEXT_12,
                TEXT_MUTED,
                Align::Start,
            );
        }
        self.label(rows[5], view.summary, TEXT_12, TEXT_MUTED, Align::Start);
        let cells = row(
            rows[7],
            &[
                Size::Fill(1.0),
                Size::Fixed(BUTTON_WIDTH),
                Size::Fixed(BUTTON_WIDTH),
            ],
            SPACE_3,
        );
        if self
            .action_button(
                id.child(CANCEL),
                cells[1],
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
                cells[2],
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
        if action.is_none() && entered && view.can_export {
            action = Some(ExportAction::Submit);
        }
        let dismissed = self.end_modal();
        if action.is_none() && dismissed {
            action = Some(ExportAction::Cancel);
        }
        action
    }
}
