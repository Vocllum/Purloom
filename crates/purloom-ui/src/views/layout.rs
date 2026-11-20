use purloom_gfx::{Command, Point, Rect};

use super::touch::{finite, Pad, Stroke};
use crate::layout::{inset, split_bottom, split_left, split_top, tidy};
use crate::theme::{
    ACCENT_RECORD, ACCENT_SELECTION, BORDER_SUBTLE, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3,
    SURFACE_RAISED, TEXT_10, TEXT_11, TEXT_12, TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY,
};
use crate::{Align, ButtonKind, Icon, Ui, WidgetId};

const LAYOUT: WidgetId = WidgetId::new("panel-layout");
const CREATE: WidgetId = LAYOUT.child(1);
const CANVAS: WidgetId = LAYOUT.child(2);
const LEFT: WidgetId = LAYOUT.child(3);
const RIGHT: WidgetId = LAYOUT.child(4);
const UP: WidgetId = LAYOUT.child(5);
const DOWN: WidgetId = LAYOUT.child(6);
const REMOVE: WidgetId = LAYOUT.child(7);
const ADD: u64 = 3_000;

pub const KNOB_CELL_WIDTH: f32 = 84.0;
pub const KNOB_CELL_HEIGHT: f32 = 100.0;
pub const MAX_COLUMNS: u16 = 12;
pub const MAX_ROWS: u16 = 32;
const TILE_HEIGHT: f32 = 52.0;
const TILE_MIN_WIDTH: f32 = 36.0;
const TOOLBAR: f32 = 28.0;
const BUTTON: f32 = 26.0;
const SPARE_HEIGHT: f32 = 30.0;
const LABEL_WIDTH: f32 = 200.0;
const REMOVE_WIDTH: f32 = 72.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotView {
    pub label: String,
    pub target: String,
    pub available: bool,
    pub cell: Option<(u16, u16)>,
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
    pub columns: u16,
    pub editable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutAction {
    Place {
        slot: usize,
        x: u16,
        y: u16,
        columns: u16,
    },
    Step {
        slot: usize,
        dx: i8,
        dy: i8,
        columns: u16,
    },
    Remove(usize),
    Add(usize),
    Create,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarButton {
    Left,
    Right,
    Up,
    Down,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutGeometry {
    pub toolbar: Rect,
    pub grid: Rect,
    pub spares: Rect,
    pub columns: u16,
    pub rows: u16,
    pub tile: (f32, f32),
}

impl LayoutGeometry {
    pub fn cell(&self, x: u16, y: u16) -> Rect {
        Rect::new(
            self.grid.x + f32::from(x) * self.tile.0,
            self.grid.y + f32::from(y) * self.tile.1,
            self.tile.0,
            self.tile.1,
        )
    }

    pub fn cell_at(&self, point: Point) -> Option<(u16, u16)> {
        let point = finite(point)?;
        if !self.grid.contains(point) {
            return None;
        }
        let x = ((point.x - self.grid.x) / self.tile.0).floor().max(0.0) as u16;
        let y = ((point.y - self.grid.y) / self.tile.1).floor().max(0.0) as u16;
        (x < self.columns && y < self.rows).then_some((x, y))
    }

    pub fn toolbar_button(&self, which: ToolbarButton) -> Rect {
        let first = self.toolbar.x + LABEL_WIDTH.min(self.toolbar.width * 0.4) + SPACE_2;
        let slot = |index: f32| {
            Rect::new(
                first + index * (BUTTON + SPACE_1),
                self.toolbar.y + 1.0,
                BUTTON,
                self.toolbar.height - 2.0,
            )
        };
        match which {
            ToolbarButton::Left => slot(0.0),
            ToolbarButton::Right => slot(1.0),
            ToolbarButton::Up => slot(2.0),
            ToolbarButton::Down => slot(3.0),
            ToolbarButton::Remove => Rect::new(
                first + 4.0 * (BUTTON + SPACE_1) + SPACE_2,
                self.toolbar.y + 1.0,
                REMOVE_WIDTH,
                self.toolbar.height - 2.0,
            ),
        }
    }
}

pub fn auto_columns(width: f32) -> u16 {
    if !width.is_finite() {
        return 1;
    }
    ((width / KNOB_CELL_WIDTH).floor() as u16).clamp(1, MAX_COLUMNS)
}

fn columns_of(view: &LayoutView, width: f32) -> u16 {
    if view.columns > 0 {
        view.columns.min(MAX_COLUMNS)
    } else {
        auto_columns(width)
    }
}

fn cell_of(view: &LayoutView, columns: u16, index: usize) -> (u16, u16) {
    view.slots[index].cell.unwrap_or_else(|| {
        let columns = usize::from(columns.max(1));
        (
            (index % columns) as u16,
            (index / columns).min(usize::from(MAX_ROWS) - 1) as u16,
        )
    })
}

pub fn layout_geometry(rect: Rect, view: &LayoutView) -> LayoutGeometry {
    let rect = tidy(rect);
    let (toolbar, rest) = split_top(rect, TOOLBAR);
    let (grid_area, spares) = if view.spare.is_empty() {
        (rest, Rect::new(rest.x, rest.bottom(), rest.width, 0.0))
    } else {
        let (spares, grid) = split_bottom(rest, SPARE_HEIGHT + TEXT_11.line_height + SPACE_1);
        (grid, spares)
    };
    let columns = columns_of(view, rect.width);
    let deepest = (0..view.slots.len())
        .map(|index| cell_of(view, columns, index).1)
        .max()
        .map_or(0, |row| row + 1);
    let wanted = (deepest + 1).clamp(2, MAX_ROWS);
    let fit = ((grid_area.height / TILE_HEIGHT).floor() as u16).max(1);
    let rows = wanted.min(fit).max(1);
    let width = (rect.width / f32::from(columns)).clamp(TILE_MIN_WIDTH, KNOB_CELL_WIDTH);
    let grid = Rect::new(
        grid_area.x,
        grid_area.y + SPACE_1,
        width * f32::from(columns),
        f32::from(rows) * TILE_HEIGHT,
    );
    LayoutGeometry {
        toolbar,
        grid,
        spares,
        columns,
        rows,
        tile: (width, TILE_HEIGHT),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutState {
    pub selected: Option<usize>,
    pad: Pad,
    grab: Option<usize>,
    ghost: Option<Point>,
}

impl LayoutState {
    pub fn release(&mut self) {
        self.grab = None;
        self.ghost = None;
    }

    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }
}

fn fill(ui: &mut Ui, rect: Rect, radius: f32, color: purloom_gfx::Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        ui.scene().push(Command::Rect {
            rect,
            radius,
            color,
        });
    }
}

fn outline(ui: &mut Ui, rect: Rect, width: f32, color: purloom_gfx::Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        ui.scene().push(Command::Outline {
            rect,
            radius: RADIUS_PANEL,
            width,
            color,
        });
    }
}

impl Ui {
    pub fn panel_layout(
        &mut self,
        rect: Rect,
        view: &LayoutView,
        state: &mut LayoutState,
    ) -> Vec<LayoutAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        if !view.has_panel {
            state.release();
            state.selected = None;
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
        if state.selected.is_some_and(|slot| slot >= view.slots.len()) {
            state.selected = None;
        }
        if state.grab.is_some_and(|slot| slot >= view.slots.len()) {
            state.release();
        }
        let geometry = layout_geometry(rect, view);
        let holds = view.slots.len() <= usize::from(geometry.columns) * usize::from(MAX_ROWS);
        let view = &LayoutView {
            editable: view.editable && holds,
            ..*view
        };
        self.push_clip(rect);
        self.layout_toolbar(&geometry, view, state, &mut actions);
        self.layout_grid(&geometry, view, state, &mut actions);
        self.layout_spares(&geometry, view, &mut actions);
        self.pop_clip();
        actions
    }

    fn layout_toolbar(
        &mut self,
        geometry: &LayoutGeometry,
        view: &LayoutView,
        state: &mut LayoutState,
        actions: &mut Vec<LayoutAction>,
    ) {
        let bar = geometry.toolbar;
        let (label, _) = split_left(bar, LABEL_WIDTH.min(bar.width * 0.4));
        let chosen = state.selected.map(|slot| &view.slots[slot]);
        let text = match (chosen, view.editable) {
            (_, false) => "Positions are read-only for this panel",
            (Some(slot), true) => slot.label.as_str(),
            (None, true) => "Select a control, then drag it or use the arrows",
        };
        self.label(label, text, TEXT_12, TEXT_MUTED, Align::Start);
        let Some(slot) = state.selected else {
            for (button, icon) in [
                (ToolbarButton::Left, Icon::ArrowLeft),
                (ToolbarButton::Right, Icon::ArrowRight),
                (ToolbarButton::Up, Icon::ArrowUp),
                (ToolbarButton::Down, Icon::ArrowDown),
            ] {
                self.icon_disabled(geometry.toolbar_button(button), icon);
            }
            self.disabled_remove(geometry);
            return;
        };
        let (x, y) = cell_of(view, geometry.columns, slot);
        let moves = [
            (
                ToolbarButton::Left,
                Icon::ArrowLeft,
                LEFT,
                -1_i8,
                0_i8,
                x > 0,
            ),
            (
                ToolbarButton::Right,
                Icon::ArrowRight,
                RIGHT,
                1,
                0,
                x + 1 < geometry.columns,
            ),
            (ToolbarButton::Up, Icon::ArrowUp, UP, 0, -1, y > 0),
            (
                ToolbarButton::Down,
                Icon::ArrowDown,
                DOWN,
                0,
                1,
                y + 1 < MAX_ROWS,
            ),
        ];
        for (button, icon, id, dx, dy, room) in moves {
            let area = geometry.toolbar_button(button);
            if room && view.editable {
                if self.icon_button(id, area, icon).clicked {
                    actions.push(LayoutAction::Step {
                        slot,
                        dx,
                        dy,
                        columns: geometry.columns,
                    });
                }
            } else {
                self.icon_disabled(area, icon);
            }
        }
        let remove = geometry.toolbar_button(ToolbarButton::Remove);
        if self
            .action_button(REMOVE, remove, "Remove", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(LayoutAction::Remove(slot));
            state.selected = None;
        }
    }

    fn disabled_remove(&mut self, geometry: &LayoutGeometry) {
        let remove = geometry.toolbar_button(ToolbarButton::Remove);
        self.action_button(REMOVE, remove, "Remove", ButtonKind::Plain, false);
    }

    fn layout_grid(
        &mut self,
        geometry: &LayoutGeometry,
        view: &LayoutView,
        state: &mut LayoutState,
        actions: &mut Vec<LayoutAction>,
    ) {
        let grid = geometry.grid;
        let strokes = state.pad.run(self, CANVAS, grid);
        let tile_at = |point: Point| {
            let target = geometry.cell_at(point)?;
            (0..view.slots.len()).find(|index| cell_of(view, geometry.columns, *index) == target)
        };
        for stroke in strokes {
            match stroke {
                Stroke::Tap { at, .. } => match tile_at(at) {
                    Some(slot) => state.selected = Some(slot),
                    None => match (state.selected, geometry.cell_at(at)) {
                        (Some(slot), Some((x, y))) if view.editable => {
                            actions.push(LayoutAction::Place {
                                slot,
                                x,
                                y,
                                columns: geometry.columns,
                            });
                        }
                        _ => state.selected = None,
                    },
                },
                Stroke::Begin { from, at, .. } => {
                    state.grab = tile_at(from).filter(|_| view.editable);
                    if let Some(slot) = state.grab {
                        state.selected = Some(slot);
                        state.ghost = Some(at);
                    }
                }
                Stroke::Update { at, .. } => {
                    if state.grab.is_some() {
                        state.ghost = Some(at);
                    }
                }
                Stroke::End { at, .. } => {
                    if let (Some(slot), Some((x, y))) = (state.grab, geometry.cell_at(at)) {
                        if (x, y) != cell_of(view, geometry.columns, slot) {
                            actions.push(LayoutAction::Place {
                                slot,
                                x,
                                y,
                                columns: geometry.columns,
                            });
                        }
                    }
                    state.release();
                }
                Stroke::Cancel { .. } => state.release(),
                Stroke::Menu { .. } => {}
            }
        }
        let target = state
            .ghost
            .filter(|_| state.grab.is_some())
            .and_then(|at| geometry.cell_at(at));
        for y in 0..geometry.rows {
            for x in 0..geometry.columns {
                let cell = inset(geometry.cell(x, y), 2.0, 2.0);
                outline(self, cell, 1.0, BORDER_SUBTLE.with_alpha(0.45));
            }
        }
        if let Some((x, y)) = target {
            let cell = inset(geometry.cell(x, y), 2.0, 2.0);
            fill(self, cell, RADIUS_PANEL, ACCENT_SELECTION.with_alpha(0.18));
            outline(self, cell, 1.5, ACCENT_SELECTION);
        }
        for (index, slot) in view.slots.iter().enumerate() {
            let (x, y) = cell_of(view, geometry.columns, index);
            if x >= geometry.columns || y >= geometry.rows {
                continue;
            }
            let tile = inset(geometry.cell(x, y), 3.0, 3.0);
            self.layout_tile(
                tile,
                slot,
                state.selected == Some(index),
                state.grab == Some(index),
            );
        }
    }

    fn layout_tile(&mut self, tile: Rect, slot: &SlotView, selected: bool, lifted: bool) {
        let face = if lifted {
            SURFACE_RAISED.with_alpha(0.5)
        } else {
            SURFACE_RAISED
        };
        fill(self, tile, RADIUS_PANEL, face);
        let edge = if selected {
            ACCENT_SELECTION
        } else if slot.available {
            BORDER_SUBTLE
        } else {
            ACCENT_RECORD
        };
        outline(self, tile, if selected { 2.0 } else { 1.0 }, edge);
        let body = inset(tile, SPACE_2, SPACE_1);
        let (title, rest) = split_top(body, TEXT_12.line_height);
        let ink = if slot.available {
            TEXT_PRIMARY
        } else {
            TEXT_DISABLED
        };
        self.push_clip(tile);
        self.label(title, &slot.label, TEXT_12.medium(), ink, Align::Start);
        let note = if slot.available {
            slot.target.as_str()
        } else {
            "target missing"
        };
        self.label(rest, note, TEXT_10, TEXT_MUTED, Align::Start);
        self.pop_clip();
    }

    fn layout_spares(
        &mut self,
        geometry: &LayoutGeometry,
        view: &LayoutView,
        actions: &mut Vec<LayoutAction>,
    ) {
        if view.spare.is_empty() {
            return;
        }
        let (caption, row) = split_top(geometry.spares, TEXT_11.line_height + SPACE_1);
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
