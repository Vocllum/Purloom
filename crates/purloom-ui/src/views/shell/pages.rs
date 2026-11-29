use purloom_gfx::{Command, Rect};

use crate::layout::{inset, split_left, split_right, tidy};
use crate::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_13};
use crate::{Align, ButtonKind, Ui, WidgetId};

const PAGES: WidgetId = WidgetId::new("shell.pages");
const SWITCH: WidgetId = PAGES.child(1);
const DETAIL: WidgetId = PAGES.child(2);
const BROWSER: WidgetId = PAGES.child(3);

const SWITCH_CELL: f32 = 92.0;
const TAB_WIDTH: f32 = 88.0;
const BROWSER_WIDTH: f32 = 84.0;
const SIDE_PAD: f32 = SPACE_3;
const HEIGHT_PAD: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetailTab<'a> {
    pub label: &'a str,
    pub active: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PagesView<'a> {
    pub pages: &'a [&'a str],
    pub current: usize,
    pub details: &'a [DetailTab<'a>],
    pub browser: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PagesAction {
    Page(usize),
    Detail(usize),
    Browser,
}

impl Ui {
    pub(super) fn page_strip(&mut self, rect: Rect, view: &PagesView) -> Vec<PagesAction> {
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
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        self.push_clip(rect);
        let band = inset(
            Rect::new(rect.x, rect.y, rect.width, rect.height - 1.0),
            SIDE_PAD,
            HEIGHT_PAD,
        );
        let switch_width = SWITCH_CELL * view.pages.len() as f32;
        let (left, right) = split_left(band, switch_width.min(band.width));
        if view.pages.len() > 1 {
            if let Some(index) = self.segmented(SWITCH, left, view.pages, view.current) {
                actions.push(PagesAction::Page(index));
            }
        } else if let Some(name) = view.pages.first() {
            self.label(
                inset(left, SPACE_2, 0.0),
                name,
                TEXT_13.medium(),
                p.text_primary,
                Align::Start,
            );
        }
        let (browser, rest) = split_right(right, BROWSER_WIDTH);
        let kind = if view.browser {
            ButtonKind::Selected
        } else {
            ButtonKind::Plain
        };
        if self
            .action_button(BROWSER, browser, "Browser", kind, true)
            .clicked
        {
            actions.push(PagesAction::Browser);
        }
        let mut edge = rest.right() - SPACE_2;
        for (index, tab) in view.details.iter().enumerate().rev() {
            let cell = Rect::new(edge - TAB_WIDTH, rest.y, TAB_WIDTH, rest.height);
            edge = cell.x - SPACE_1;
            if cell.x < rest.x {
                break;
            }
            let kind = if tab.active {
                ButtonKind::Selected
            } else {
                ButtonKind::Plain
            };
            let reply = self.action_button(
                DETAIL.child(index as u64),
                cell,
                tab.label,
                kind,
                tab.enabled,
            );
            if reply.clicked {
                actions.push(PagesAction::Detail(index));
            }
        }
        self.pop_clip();
        actions
    }
}
