use purloom_gfx::{Command, Point, Rect};

use crate::layout::{column, inset, row, tidy, Size};
use crate::paint::{pixel_loader, pixel_loader_size, soft_shadow};
use crate::theme::{
    BORDER_SUBTLE, RADIUS_PANEL, SHELL_BASE, SPACE_2, SPACE_3, SURFACE_RAISED, TEXT_11, TEXT_13,
    TEXT_28, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::{Align, ButtonKind, Ui, WidgetId};

const START: WidgetId = WidgetId::new("shell.start");
const NEW: WidgetId = START.child(1);
const OPEN: WidgetId = START.child(2);
const CARD_WIDTH: f32 = 440.0;
const CARD_HEIGHT: f32 = 224.0;
const CARD_PAD: f32 = 28.0;
const BUTTON_HEIGHT: f32 = 36.0;
const SCREEN_MARGIN: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StartView<'a> {
    /// The folder being opened in the background, if any.
    pub opening: Option<&'a str>,
    /// `Ctrl` or `Cmd`, for the shortcut hint.
    pub primary_key: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartAction {
    New,
    Open,
}

fn centered(area: Rect, width: f32, height: f32) -> Rect {
    let width = width.min((area.width - 2.0 * SCREEN_MARGIN).max(0.0));
    let height = height.min((area.height - 2.0 * SCREEN_MARGIN).max(0.0));
    Rect::new(
        (area.x + (area.width - width) / 2.0).round(),
        (area.y + (area.height - height) / 2.0).round(),
        width,
        height,
    )
}

impl Ui {
    pub(super) fn start_page(&mut self, rect: Rect, view: &StartView) -> Option<StartAction> {
        let rect = tidy(rect);
        self.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color: SHELL_BASE,
        });
        self.twill(rect);
        let card = centered(rect, CARD_WIDTH, CARD_HEIGHT);
        if card.width <= 0.0 || card.height <= 0.0 {
            return None;
        }
        let scene = self.scene();
        soft_shadow(scene, card, RADIUS_PANEL, 10.0, 6, 0.22);
        scene.push(Command::Rect {
            rect: card,
            radius: RADIUS_PANEL,
            color: SURFACE_RAISED,
        });
        scene.push(Command::Outline {
            rect: card,
            radius: RADIUS_PANEL,
            width: 1.0,
            color: BORDER_SUBTLE,
        });
        let body = inset(card, CARD_PAD, CARD_PAD);
        let lines = column(
            body,
            &[
                Size::Fixed(TEXT_28.line_height),
                Size::Fixed(TEXT_13.line_height),
                Size::Fill(1.0),
                Size::Fixed(BUTTON_HEIGHT),
                Size::Fixed(TEXT_11.line_height),
            ],
            SPACE_2,
        );
        self.label(
            lines[0],
            "Purloom",
            TEXT_28.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        if let Some(folder) = view.opening {
            self.opening_row(lines[1], lines[3], folder);
            return None;
        }
        self.label(
            lines[1],
            "Start a project, or open one you already have.",
            TEXT_13,
            TEXT_SECONDARY,
            Align::Start,
        );
        let buttons = row(lines[3], &[Size::Fill(1.0), Size::Fill(1.0)], SPACE_3);
        let mut action = None;
        if self
            .action_button(
                NEW,
                buttons[0],
                "New project\u{2026}",
                ButtonKind::Primary,
                true,
            )
            .clicked
        {
            action = Some(StartAction::New);
        }
        if self
            .action_button(
                OPEN,
                buttons[1],
                "Open project\u{2026}",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            action = Some(StartAction::Open);
        }
        let hint = format!("{0}+N starts a project, {0}+O opens one.", view.primary_key);
        self.label(lines[4], &hint, TEXT_11, TEXT_MUTED, Align::Start);
        action
    }

    fn opening_row(&mut self, subtitle: Rect, row_rect: Rect, folder: &str) {
        let text = format!("Opening {folder}\u{2026}");
        self.label(subtitle, &text, TEXT_13, TEXT_SECONDARY, Align::Start);
        let side = pixel_loader_size();
        let origin = Point::new(row_rect.x, (row_rect.center().y - side / 2.0).round());
        let seconds = self.now();
        pixel_loader(self.scene(), origin, seconds);
    }
}
