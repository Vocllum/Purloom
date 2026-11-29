use purloom_gfx::Rect;

use crate::layout::{column, inset, split_left, split_right, split_top, Size};
use crate::theme::{CONTROL_STANDARD, SPACE_1, SPACE_2, SPACE_3, TEXT_11, TEXT_12, TEXT_13};
use crate::{Align, ButtonKind, Material, Ui, WidgetId};

pub(super) const SEARCH_PLACEHOLDER: &str = "Search, or ask Assistant…";
pub(super) const NO_SERVICE: &str = "No assistant is set up yet.";
const OFFLINE_BROWSER: &str = "Offline: Ask is unavailable. Search keeps working.";
const NEVER_SENDS: &str = "Audio · other tracks · project name · collaborator · file paths and file names · audio and MIDI hardware names";
const PRIVACY: &str = "Nothing leaves this device until you press Send.";

const LABEL_WIDTH: f32 = 108.0;
const SERVICE_BUTTON_WIDTH: f32 = 144.0;
const SEND_WIDTH: f32 = 88.0;
const BODY_ROWS: [f32; 7] = [28.0, 32.0, 32.0, 32.0, 18.0, 32.0, 24.0];
const SAMPLE_NOTE_HEIGHT: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskQuestion<'a> {
    Editable,
    Browser(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskUnavailable {
    NoSelection,
    NotConfigured,
    Offline,
}

impl AskUnavailable {
    pub(super) fn reason(self, browser: bool) -> &'static str {
        match self {
            Self::NoSelection => "Select a track, clip, range or device to ask about.",
            Self::NotConfigured => NO_SERVICE,
            Self::Offline if browser => OFFLINE_BROWSER,
            Self::Offline => "Offline: Ask is unavailable. Local commands keep working.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AskView<'a> {
    pub question: AskQuestion<'a>,
    pub scope: &'a str,
    pub sends: &'a str,
    pub unavailable: AskUnavailable,
}

impl AskView<'_> {
    fn browser(self) -> bool {
        matches!(self.question, AskQuestion::Browser(_))
    }

    pub(super) fn body_height(self) -> f32 {
        BODY_ROWS.iter().sum::<f32>() + self.sample_note_height()
    }

    fn sample_note_height(self) -> f32 {
        if self.browser() {
            SAMPLE_NOTE_HEIGHT
        } else {
            0.0
        }
    }
}

impl Ui {
    pub(super) fn ask_question(&mut self, rect: Rect, question: &str) {
        let p = self.theme().palette;
        let rect = inset(rect, SPACE_3, SPACE_1);
        self.panel(rect, Material::Recessed);
        let style = TEXT_11;
        let inner = inset(rect, SPACE_2, 0.0);
        let visible = split_top(inner, 3.0 * style.line_height).0;
        self.paragraph(visible, question, style, p.text_primary);
    }

    pub(super) fn ask_panel(&mut self, id: WidgetId, rect: Rect, view: AskView<'_>) {
        let p = self.theme().palette;
        let mut heights = BODY_ROWS;
        heights[2] += view.sample_note_height();
        let rows = column(inset(rect, SPACE_3, 0.0), &heights.map(Size::Fixed), 0.0);

        let scope = self.ask_value(rows[0], "Scope");
        self.label(scope, view.scope, TEXT_12, p.text_primary, Align::Start);

        let sends = self.ask_value(rows[1], "Sends");
        self.paragraph(sends, view.sends, TEXT_12, p.text_primary);

        let (blocked, extra) = split_top(rows[2], BODY_ROWS[2]);
        let never = self.ask_value(blocked, "Never sends");
        self.paragraph(never, NEVER_SENDS, TEXT_12, p.text_primary);
        if view.browser() {
            let (_, note) = split_left(extra, LABEL_WIDTH);
            self.label(
                note,
                "Your own samples are never sent.",
                TEXT_11,
                p.text_muted,
                Align::Start,
            );
        }

        let service = self.ask_value(rows[3], "Service");
        let (choose, status) = split_right(service, SERVICE_BUTTON_WIDTH);
        self.label(
            status,
            "Not configured",
            TEXT_12,
            p.text_primary,
            Align::Start,
        );
        self.action_button(
            id.child(1),
            inset(choose, 0.0, SPACE_1 / 2.0),
            "Choose service…",
            ButtonKind::Plain,
            false,
        );

        let (_, reason) = split_left(rows[4], LABEL_WIDTH);
        self.label(
            reason,
            view.unavailable.reason(view.browser()),
            TEXT_12,
            p.text_muted,
            Align::Start,
        );

        let (send, next) = split_left(rows[5], SEND_WIDTH);
        self.action_button(
            id.child(2),
            split_top(send, CONTROL_STANDARD).0,
            "Send",
            ButtonKind::Primary,
            false,
        );
        if view.unavailable == AskUnavailable::NotConfigured {
            self.label(
                split_left(next, SPACE_2).1,
                "Choose a service to send.",
                TEXT_11,
                p.text_muted,
                Align::Start,
            );
        }
        self.label(rows[6], PRIVACY, TEXT_12, p.text_secondary, Align::Start);
    }

    fn ask_value(&mut self, row: Rect, label: &str) -> Rect {
        let p = self.theme().palette;
        let (heading, value) = split_left(row, LABEL_WIDTH);
        let heading = split_top(heading, TEXT_13.line_height).0;
        self.label(
            heading,
            label,
            TEXT_12.medium(),
            p.text_secondary,
            Align::Start,
        );
        value
    }
}
