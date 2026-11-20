use purloom_gfx::{Command, Point, Rect};

use crate::layout::{inset, split_bottom, split_right, tidy};
use crate::theme::{
    ACCENT_PLAYHEAD, BORDER_SUBTLE, SPACE_3, SPACE_4, SURFACE_PANEL, TEXT_12, TEXT_SECONDARY,
};
use crate::{Align, MenuItem, MenuState, Ui, WidgetId};

const STRIP: WidgetId = WidgetId::new("shell.strip");
const BAR: WidgetId = STRIP.child(0);
const MENU: WidgetId = STRIP.child(1);
const DIRTY_RADIUS: f32 = 3.5;
const NAME_SHARE: f32 = 0.4;

#[derive(Clone, Debug, PartialEq)]
pub struct MenuTitle {
    pub label: String,
    pub items: Vec<MenuItem>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripView<'a> {
    pub menus: &'a [MenuTitle],
    /// Shown at the right; empty while no project is open.
    pub project: &'a str,
    pub dirty: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StripState {
    pub open: Option<usize>,
    pub menu: MenuState,
}

impl Ui {
    /// Draws the strip and, while a menu is open, its popup; returns the title and item a click chose.
    pub(super) fn menu_strip(
        &mut self,
        rect: Rect,
        view: &StripView,
        state: &mut StripState,
    ) -> Option<(usize, usize)> {
        let rect = tidy(rect);
        let (edge, _) = split_bottom(rect, 1.0);
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: SURFACE_PANEL,
        });
        scene.push(Command::Rect {
            rect: edge,
            radius: 0.0,
            color: BORDER_SUBTLE,
        });
        let titles: Vec<&str> = view.menus.iter().map(|menu| menu.label.as_str()).collect();
        let anchor = self.menu_bar(BAR, rect, &titles, &mut state.open);
        if !view.project.is_empty() {
            self.project_name(rect, view);
        }
        let Some(index) = state.open.filter(|&index| index < view.menus.len()) else {
            state.open = None;
            state.menu.open = false;
            self.menu(MENU, &[], &mut state.menu);
            return None;
        };
        state.menu.open = true;
        state.menu.anchor = anchor;
        let response = self.menu(MENU, &view.menus[index].items, &mut state.menu);
        if response.chosen.is_some() || response.dismissed {
            state.open = None;
        }
        response.chosen.map(|item| (index, item))
    }

    fn project_name(&mut self, rect: Rect, view: &StripView) {
        let (_, share) = split_right(rect, (rect.width * NAME_SHARE).floor());
        let area = inset(share, SPACE_4, 0.0);
        let style = TEXT_12.medium();
        let width = self
            .text()
            .truncated(view.project, style, area.width)
            .width();
        self.label(area, view.project, style, TEXT_SECONDARY, Align::End);
        if view.dirty {
            let x = area.right() - width - SPACE_3 + DIRTY_RADIUS;
            self.scene().push(Command::Circle {
                center: Point::new(x.max(area.x), area.center().y),
                radius: DIRTY_RADIUS,
                color: ACCENT_PLAYHEAD,
            });
        }
    }
}
