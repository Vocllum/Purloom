use purloom_gfx::{Color, Command, Point, Rect};

use super::layout::{KNOB_CELL_HEIGHT, KNOB_CELL_WIDTH};
use super::{
    ControlPhase, GraphAction, GraphState, GraphView, LayoutAction, LayoutState, LayoutView,
};
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    ACCENT_SELECTION, BORDER_SUBTLE, RADIUS_CONTROL, SHELL_INSET, SPACE_1, SPACE_2, SPACE_3,
    SURFACE_RAISED, TEXT_11, TEXT_12, TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::{
    wheel_offset, Align, Axis, Button, ButtonKind, Event, Icon, Key, Knob, Response, Scroll, Ui,
    WidgetId,
};

const DEVICES: WidgetId = WidgetId::new("devices");
const BYPASS: WidgetId = DEVICES.child(1);
const LEFT: WidgetId = DEVICES.child(2);
const RIGHT: WidgetId = DEVICES.child(3);
const DUPLICATE: WidgetId = DEVICES.child(4);
const REMOVE: WidgetId = DEVICES.child(5);
const MODE: WidgetId = DEVICES.child(6);
const SAVE: WidgetId = DEVICES.child(7);
const KNOB: u64 = 2_000;
const PRESET: u64 = 3_000;

const ROW: f32 = 28.0;
const CHIP_MAX: f32 = 150.0;
const CHIP_MIN: f32 = 64.0;
const SMALL: f32 = 26.0;
const MODE_WIDTH: f32 = 216.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipView {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlView {
    pub label: String,
    pub value: f32,
    pub default: f32,
    pub display: String,
    pub bipolar: bool,
    pub available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceMode {
    Panel,
    Graph,
    Layout,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelGrid<'a> {
    pub columns: u16,
    pub cells: &'a [(u16, u16)],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DevicesView<'a> {
    pub mode: DeviceMode,
    pub graph: Option<GraphView<'a>>,
    pub layout: Option<LayoutView<'a>>,
    pub grid: Option<PanelGrid<'a>>,
    pub can_edit: bool,
    pub color: Color,
    pub rack: WidgetId,
    pub chain: &'a [ChipView],
    pub name: &'a str,
    pub enabled: bool,
    pub position: (usize, usize),
    pub controls: &'a [ControlView],
    pub presets: &'a [String],
    pub empty: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeviceAction {
    Select(usize),
    ChipMenu {
        rack: WidgetId,
        device: u64,
        at: Point,
    },
    Bypass,
    Duplicate,
    Remove,
    MoveLeft,
    MoveRight,
    SaveSuite,
    Preset(usize),
    Mode(DeviceMode),
    Graph(GraphAction),
    Layout(LayoutAction),
    Param {
        control: usize,
        phase: ControlPhase,
        value: f32,
    },
}

fn chip_rect(row: Rect, count: usize, index: usize) -> Rect {
    let count = count.max(1) as f32;
    let width = ((row.width - SPACE_1 * (count - 1.0)) / count).clamp(CHIP_MIN, CHIP_MAX);
    Rect::new(
        row.x + index as f32 * (width + SPACE_1),
        row.y,
        width,
        row.height,
    )
}

pub fn device_chip_visible(body: Rect, count: usize, index: usize) -> bool {
    let row = split_top(tidy(body), ROW).0;
    let visible = chip_rect(row, count, index).intersect(row);
    visible.width > 0.0 && visible.height > 0.0
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Grip {
    control: usize,
    last: f32,
    reset: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DevicesState {
    grip: Option<Grip>,
    pub graph: GraphState,
    pub layout: LayoutState,
}

impl DevicesState {
    pub fn release(&mut self) {
        self.grip = None;
        self.graph.release();
        self.layout.release();
    }

    pub fn holding(&self) -> bool {
        self.grip.is_some() || self.graph.holding() || self.layout.dragging()
    }
}

pub fn panel_control_rect(
    body: Rect,
    grid: Option<&PanelGrid>,
    count: usize,
    index: usize,
) -> Rect {
    let fitted = grid.filter(|grid| {
        grid.cells.len() == count
            && grid.columns > 0
            && f32::from(grid.columns) * KNOB_CELL_WIDTH <= body.width
    });
    let (column, line) = match fitted {
        Some(grid) => {
            let (x, y) = grid.cells[index];
            (usize::from(x), usize::from(y))
        }
        None => {
            let per_row = ((body.width / KNOB_CELL_WIDTH).floor() as usize).max(1);
            (index % per_row, index / per_row)
        }
    };
    Rect::new(
        body.x + column as f32 * KNOB_CELL_WIDTH,
        body.y + line as f32 * KNOB_CELL_HEIGHT,
        KNOB_CELL_WIDTH,
        KNOB_CELL_HEIGHT,
    )
}

fn knob_phase(
    grip: &mut Option<Grip>,
    index: usize,
    current: f32,
    reply: &Response,
    out: &mut Vec<DeviceAction>,
) {
    let param = |phase, value| DeviceAction::Param {
        control: index,
        phase,
        value,
    };
    if let Some(held) = grip.filter(|held| held.control == index) {
        let end = reply.changed.unwrap_or(held.last);
        if reply.drag_cancelled || (!reply.active && !reply.drag_started && !reply.drag_ended) {
            if !held.reset {
                out.push(param(ControlPhase::Cancel, held.last));
            }
            *grip = None;
        } else if reply.drag_ended {
            if !held.reset {
                out.push(param(ControlPhase::End, end));
            }
            *grip = None;
        } else if let Some(value) = reply.changed.filter(|_| !held.reset) {
            *grip = Some(Grip {
                last: value,
                ..held
            });
            out.push(param(ControlPhase::Update, value));
        }
        return;
    }
    if grip.is_some() {
        return;
    }
    if reply.drag_started {
        if reply.double_clicked {
            if let Some(value) = reply.changed {
                out.push(param(ControlPhase::Instant, value));
            }
            if reply.active && !reply.drag_ended {
                *grip = Some(Grip {
                    control: index,
                    last: current,
                    reset: true,
                });
            }
            return;
        }
        out.push(param(ControlPhase::Begin, current));
        if reply.drag_cancelled {
            out.push(param(ControlPhase::Cancel, current));
        } else if reply.drag_ended && !reply.active {
            out.push(param(ControlPhase::End, reply.changed.unwrap_or(current)));
        } else {
            let last = reply.changed.unwrap_or(current);
            if let Some(value) = reply.changed {
                out.push(param(ControlPhase::Update, value));
            }
            *grip = Some(Grip {
                control: index,
                last,
                reset: false,
            });
        }
        return;
    }
    if let Some(value) = reply.changed {
        out.push(param(ControlPhase::Instant, value));
    }
}

impl Ui {
    pub fn devices_panel(
        &mut self,
        rect: Rect,
        view: &DevicesView,
        state: &mut DevicesState,
    ) -> Vec<DeviceAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        if let Some(text) = view.empty {
            self.label(rect, text, TEXT_12, TEXT_MUTED, Align::Center);
            return actions;
        }
        let (chain_row, rest) = crate::layout::split_top(rect, ROW);
        let (tool_row, rest) = crate::layout::split_top(inset(rest, 0.0, SPACE_1), ROW);
        self.device_chain_row(chain_row, view, &mut actions);
        self.device_tools(tool_row, view, &mut actions);
        let body = inset(rest, 0.0, SPACE_2);
        self.push_clip(body);
        match (view.mode, view.graph.as_ref(), view.layout.as_ref()) {
            (DeviceMode::Graph, Some(graph), _) => {
                let moves = self.graph_editor(body, graph, &mut state.graph);
                actions.extend(moves.into_iter().map(DeviceAction::Graph));
            }
            (DeviceMode::Layout, _, Some(layout)) => {
                let moves = self.panel_layout(body, layout, &mut state.layout);
                actions.extend(moves.into_iter().map(DeviceAction::Layout));
            }
            _ => self.device_controls(body, view, state, &mut actions),
        }
        self.pop_clip();
        actions
    }

    fn device_chain_row(&mut self, row: Rect, view: &DevicesView, actions: &mut Vec<DeviceAction>) {
        self.push_clip(row);
        for (index, chip) in view.chain.iter().enumerate() {
            let cell = chip_rect(row, view.chain.len(), index);
            let id = view.rack.child(chip.id);
            let hit = self.interact(id, cell);
            if self.interact_button(id, cell, Button::Secondary).pressed {
                actions.push(DeviceAction::ChipMenu {
                    rack: view.rack,
                    device: chip.id,
                    at: Point::new(cell.x, cell.bottom()),
                });
            }
            let face = if chip.selected {
                SURFACE_RAISED
            } else if hit.hovered {
                crate::theme::SURFACE_HOVER
            } else {
                SHELL_INSET
            };
            self.scene().push(Command::Rect {
                rect: cell,
                radius: RADIUS_CONTROL,
                color: face,
            });
            if chip.selected {
                self.scene().push(Command::Outline {
                    rect: cell,
                    radius: RADIUS_CONTROL,
                    width: 1.5,
                    color: ACCENT_SELECTION,
                });
            }
            let ink = if chip.enabled {
                TEXT_PRIMARY
            } else {
                TEXT_DISABLED
            };
            let (dot, label) = split_left(inset(cell, SPACE_2, 0.0), 12.0);
            self.scene().push(Command::Circle {
                center: dot.center(),
                radius: 3.0,
                color: if chip.enabled {
                    ACCENT_SELECTION
                } else {
                    BORDER_SUBTLE
                },
            });
            self.label(label, &chip.name, TEXT_12.medium(), ink, Align::Start);
            if hit.clicked {
                actions.push(DeviceAction::Select(index));
            }
        }
        self.pop_clip();
    }

    pub fn device_replacement_report(
        &mut self,
        id: WidgetId,
        title: &str,
        text: &str,
        scroll: &mut Scroll,
    ) -> bool {
        let entered = self.has_focus(id)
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
        let content = self.begin_modal(id, title, (560.0, 420.0));
        let (footer, body) = split_bottom(content, 36.0);
        let (bar, body) = split_right(body, 12.0);
        let viewport = inset(body, 0.0, SPACE_2);
        let extent = self.paragraph_height(viewport.width, text, TEXT_13);
        self.gate_wheel(true);
        let wheel = self.wheel_over(viewport);
        scroll.offset = wheel_offset(extent, viewport.height, scroll.offset, wheel);
        self.scrollbar(
            id.child(2),
            bar,
            Axis::Vertical,
            extent,
            viewport.height,
            scroll,
        );
        self.push_clip(viewport);
        let text_rect = Rect::new(
            viewport.x,
            viewport.y - scroll.offset,
            viewport.width,
            extent,
        );
        self.paragraph(text_rect, text, TEXT_13, TEXT_SECONDARY);
        self.pop_clip();
        let button = split_right(footer, 100.0).0;
        let clicked = self
            .action_button(id.child(3), button, "OK", ButtonKind::Primary, true)
            .clicked;
        self.end_modal() || clicked || entered
    }

    fn device_tools(&mut self, row: Rect, view: &DevicesView, actions: &mut Vec<DeviceAction>) {
        let (modes, row) = if view.can_edit {
            let (modes, row) = split_right(row, MODE_WIDTH);
            (Some(modes), row)
        } else {
            (None, row)
        };
        if let Some(modes) = modes {
            let labels = ["Panel", "Graph", "Layout"];
            let selected = match view.mode {
                DeviceMode::Panel => 0,
                DeviceMode::Graph => 1,
                DeviceMode::Layout => 2,
            };
            let chosen = self.segmented(MODE, inset(modes, 0.0, 1.0), &labels, selected);
            actions.extend(chosen.map(|index| {
                DeviceAction::Mode(
                    [DeviceMode::Panel, DeviceMode::Graph, DeviceMode::Layout][index],
                )
            }));
        }
        let (name, rest) = split_left(row, (row.width * 0.28).clamp(120.0, 320.0));
        self.label(
            name,
            view.name,
            TEXT_13.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        let mut x = name.right() + SPACE_2;
        let mut next = |width: f32| {
            let cell = Rect::new(x, row.y + 1.0, width, row.height - 2.0);
            x += width + SPACE_1;
            cell
        };
        let bypass = next(64.0);
        if self.toggle(BYPASS, bypass, "Active", view.enabled).clicked {
            actions.push(DeviceAction::Bypass);
        }
        let (index, count) = view.position;
        let left = next(SMALL);
        let right = next(SMALL);
        if index > 0 {
            if self.icon_button(LEFT, left, Icon::ArrowLeft).clicked {
                actions.push(DeviceAction::MoveLeft);
            }
        } else {
            self.icon_disabled(left, Icon::ArrowLeft);
        }
        if index + 1 < count {
            if self.icon_button(RIGHT, right, Icon::ArrowRight).clicked {
                actions.push(DeviceAction::MoveRight);
            }
        } else {
            self.icon_disabled(right, Icon::ArrowRight);
        }
        let duplicate = next(84.0);
        if self
            .action_button(DUPLICATE, duplicate, "Duplicate", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(DeviceAction::Duplicate);
        }
        let save = next(92.0);
        if self
            .action_button(SAVE, save, "Save suite", ButtonKind::Plain, view.can_edit)
            .clicked
        {
            actions.push(DeviceAction::SaveSuite);
        }
        let remove = next(72.0);
        if self
            .action_button(REMOVE, remove, "Remove", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(DeviceAction::Remove);
        }
        let presets = Rect::new(
            x + SPACE_3,
            row.y,
            (rest.right() - x - SPACE_3).max(0.0),
            row.height,
        );
        self.device_presets(presets, view, actions);
    }

    fn device_presets(&mut self, area: Rect, view: &DevicesView, actions: &mut Vec<DeviceAction>) {
        if view.presets.is_empty() || area.width < 60.0 {
            return;
        }
        let (label, mut rest) = split_left(area, 52.0);
        self.label(label, "Presets", TEXT_11, TEXT_MUTED, Align::Start);
        self.push_clip(area);
        for (index, name) in view.presets.iter().enumerate() {
            let width = (self.text().layout(name, TEXT_12, None).width() + 2.0 * SPACE_2).max(48.0);
            let (cell, remainder) = split_left(rest, width);
            rest = Rect::new(
                remainder.x + SPACE_1,
                remainder.y,
                (remainder.width - SPACE_1).max(0.0),
                remainder.height,
            );
            let cell = inset(cell, 0.0, 1.0);
            if self
                .action_button(
                    DEVICES.child(PRESET + index as u64),
                    cell,
                    name,
                    ButtonKind::Plain,
                    true,
                )
                .clicked
            {
                actions.push(DeviceAction::Preset(index));
            }
        }
        self.pop_clip();
    }

    fn device_controls(
        &mut self,
        body: Rect,
        view: &DevicesView,
        state: &mut DevicesState,
        actions: &mut Vec<DeviceAction>,
    ) {
        if view.controls.is_empty() {
            self.label(
                body,
                "This device has no panel controls",
                TEXT_12,
                TEXT_MUTED,
                Align::Center,
            );
            return;
        }
        let count = view.controls.len();
        for (index, control) in view.controls.iter().enumerate() {
            let cell = panel_control_rect(body, view.grid.as_ref(), count, index);
            if cell.y > body.bottom() {
                continue;
            }
            if control.available {
                let knob = Knob {
                    label: &control.label,
                    value: control.value.clamp(0.0, 1.0),
                    default: control.default.clamp(0.0, 1.0),
                    bipolar: control.bipolar,
                    modulation: None,
                    display: &control.display,
                    color: ACCENT_SELECTION,
                };
                let reply = self.knob(DEVICES.child(KNOB + index as u64), cell, &knob);
                knob_phase(&mut state.grip, index, control.value, &reply, actions);
            } else {
                self.label(
                    inset(cell, 4.0, 0.0),
                    &control.label,
                    TEXT_12,
                    TEXT_DISABLED,
                    Align::Center,
                );
                let note = Rect::new(cell.x, cell.center().y, cell.width, TEXT_11.line_height);
                self.label(note, "target missing", TEXT_11, TEXT_MUTED, Align::Center);
            }
        }
    }
}
