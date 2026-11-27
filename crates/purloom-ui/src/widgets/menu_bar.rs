use purloom_gfx::{Color, Command, Point, Rect};

use super::{raised, reach, snapped};
use crate::layout::{inset, tidy};
use crate::theme::{
    DROPDOWN_ARROW_WIDTH, RADIUS_CONTROL, RAISED_BOTTOM, RAISED_TOP, SHELL_INSET, SPACE_1, SPACE_2,
    SPACE_3, SURFACE_ACTIVE, SURFACE_HOVER, TEXT_10, TEXT_12, TEXT_13, TEXT_MUTED, TEXT_PRIMARY,
};
use crate::{Event, MenuItem, MenuState, Ui, WidgetId};

const ARROW: &str = "\u{25BC}";

impl Ui {
    pub(crate) fn menu_cells(&mut self, rect: Rect, titles: &[&str]) -> Vec<Rect> {
        let rect = tidy(rect);
        let mut x = rect.x;
        titles
            .iter()
            .map(|title| {
                let width = self.text().layout(title, TEXT_13, None).width();
                let cell = Rect::new(x, rect.y, width + 2.0 * SPACE_3, rect.height);
                x = cell.right();
                cell
            })
            .collect()
    }

    /// Titles left to right; returns the rectangle of the open title, the anchor for `menu`, or a zero rectangle.
    pub fn menu_bar(
        &mut self,
        id: WidgetId,
        rect: Rect,
        titles: &[&str],
        open: &mut Option<usize>,
    ) -> Rect {
        let rect = tidy(rect);
        let cells = self.menu_cells(rect, titles);
        *open = open.filter(|&index| index < cells.len());
        let mut hovered = None;
        for (index, cell) in cells.iter().enumerate() {
            let hit = self.interact(id.child(index as u64), cell.intersect(rect));
            if hit.hovered {
                hovered = Some(index);
            }
            if hit.clicked {
                *open = if *open == Some(index) {
                    None
                } else {
                    Some(index)
                };
            }
        }
        let moved = self.events().iter().rev().find_map(|event| match event {
            Event::PointerMoved(at) => Some(*at),
            _ => None,
        });
        if let (Some(_), Some(at)) = (*open, moved) {
            let under = cells
                .iter()
                .position(|cell| cell.intersect(rect).contains(at));
            *open = under.or(*open);
        }
        self.push_clip(rect);
        let (scene, system) = self.parts();
        for (index, (cell, title)) in cells.iter().zip(titles).enumerate() {
            let fill = if *open == Some(index) {
                Some(SURFACE_ACTIVE)
            } else if hovered == Some(index) {
                Some(SURFACE_HOVER)
            } else {
                None
            };
            if let Some(color) = fill {
                scene.push(Command::Rect {
                    rect: inset(*cell, 0.0, SPACE_1),
                    radius: RADIUS_CONTROL,
                    color,
                });
            }
            let y = cell.y + (cell.height - TEXT_13.line_height) / 2.0;
            let origin = Point::new(reach(cell.x + SPACE_3), reach(y));
            let layout = system.layout(title, TEXT_13, None);
            system.draw(scene, &layout, origin, TEXT_PRIMARY);
        }
        self.pop_clip();
        open.map_or(Rect::new(0.0, 0.0, 0.0, 0.0), |index| cells[index])
    }

    /// A button showing `current`; a click toggles the popup, which returns the chosen index once.
    pub fn dropdown(
        &mut self,
        id: WidgetId,
        rect: Rect,
        current: &str,
        items: &[MenuItem],
        state: &mut MenuState,
    ) -> Option<usize> {
        self.dropdown_button(id, rect, current, state);
        self.menu(id.child(0), items, state).chosen
    }

    /// Only the button of `dropdown`; call `menu` with `id.child(0)` after every other widget so that the popup stays on top.
    pub fn dropdown_button(
        &mut self,
        id: WidgetId,
        rect: Rect,
        current: &str,
        state: &mut MenuState,
    ) {
        let rect = tidy(rect);
        let hit = self.interact(id, rect);
        if hit.clicked {
            state.open = !state.open;
        }
        state.anchor = rect;
        let (hover, press) = self.feedback(id, &hit);
        let hover = if state.open { 1.0 } else { hover };
        let shape = snapped(rect);
        let shade = |base: Color| {
            base.mix(SURFACE_HOVER, hover)
                .mix(SHELL_INSET, 0.03 * press)
        };
        raised(self.scene(), shape, shade(RAISED_TOP), shade(RAISED_BOTTOM));
        self.push_clip(shape);
        let (scene, system) = self.parts();
        let arrow = system.layout(ARROW, TEXT_10, None);
        let room = (shape.width - SPACE_2 - DROPDOWN_ARROW_WIDTH).max(0.0);
        let label = system.truncated(current, TEXT_12.medium(), room);
        let middle = |height: f32| reach(shape.y + (shape.height - height) / 2.0);
        let origin = Point::new(reach(shape.x + SPACE_2), middle(label.height()));
        system.draw(scene, &label, origin, TEXT_PRIMARY);
        let arrow_x = shape.right() - (DROPDOWN_ARROW_WIDTH + arrow.width()) / 2.0;
        let origin = Point::new(reach(arrow_x), middle(arrow.height()));
        system.draw(scene, &arrow, origin, TEXT_MUTED);
        self.pop_clip();
    }
}
