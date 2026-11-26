use purloom_gfx::{Color, Command, Rect};

use crate::layout::{inset, split_left, split_right, split_top, tidy};
use crate::theme::{
    BORDER_SUBTLE, SPACE_1, SPACE_2, SPACE_3, SURFACE_PANEL, TEXT_13, TEXT_PRIMARY,
};
use crate::views::{
    AudioAction, AudioState, AudioView, AutomationAction, AutomationState, AutomationView,
    DeviceAction, DevicesState, DevicesView, NoteAction, NotesOutput, NotesState, NotesTool,
    NotesView,
};
use crate::{Align, Icon, Ui, WidgetId};

const DOCK: WidgetId = WidgetId::new("shell.dock");
const CLOSE: WidgetId = DOCK.child(1);
const EXPAND: WidgetId = DOCK.child(2);
const SWATCH: Rect = Rect::new(0.0, 0.0, 6.0, 16.0);
const CLOSE_SIDE: f32 = 24.0;
const NOTES_TOOLS: [(NotesTool, Icon, &str); 3] = [
    (NotesTool::Select, Icon::Pointer, "Select"),
    (NotesTool::Draw, Icon::Pencil, "Draw"),
    (NotesTool::Erase, Icon::Eraser, "Erase"),
];
const NOTES_TOOLS_WIDTH: f32 =
    CLOSE_SIDE * NOTES_TOOLS.len() as f32 + SPACE_1 * (NOTES_TOOLS.len() - 1) as f32;

pub fn dock_body(rect: Rect) -> Rect {
    let body = inset(tidy(rect), SPACE_3, SPACE_2);
    let (_, below) = split_top(body, CLOSE_SIDE);
    Rect::new(
        below.x,
        below.y + SPACE_2,
        below.width,
        (below.height - SPACE_2).max(0.0),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DockBody<'a> {
    Audio(AudioView<'a>),
    Notes(NotesView<'a>),
    Devices(DevicesView<'a>),
    Automation(AutomationView<'a>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockView<'a> {
    pub title: &'a str,
    pub color: Color,
    pub body: DockBody<'a>,
    pub height: f32,
    pub expanded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DockAction {
    Close,
    Expand,
    Audio(AudioAction),
    Notes(NoteAction),
    Devices(DeviceAction),
    Automation(AutomationAction),
}

impl Ui {
    pub(super) fn dock(
        &mut self,
        rect: Rect,
        view: &DockView,
        notes: &mut NotesState,
        devices: &mut DevicesState,
        audio: &mut AudioState,
        automation: &mut AutomationState,
    ) -> (Vec<DockAction>, Option<NotesOutput>) {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        let mut shown = None;
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return (actions, shown);
        }
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: SURFACE_PANEL,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, 1.0),
            radius: 0.0,
            color: BORDER_SUBTLE,
        });
        self.push_clip(rect);
        let body = inset(rect, SPACE_3, SPACE_2);
        let (header, _) = split_top(body, CLOSE_SIDE);
        let below = dock_body(rect);
        let hovered_tool = self.dock_header(header, view, &mut actions);
        match view.body {
            DockBody::Audio(editor) => {
                let moves = self.audio_editor(below, &editor, audio);
                actions.extend(moves.into_iter().map(DockAction::Audio));
            }
            DockBody::Notes(editor) => {
                let mut output = self.notes_editor(below, &editor, notes);
                if let Some(tool) = hovered_tool {
                    self.notes_tool_hint(output.layout.grid, tool);
                }
                let moves = std::mem::take(&mut output.actions);
                actions.extend(moves.into_iter().map(DockAction::Notes));
                shown = Some(output);
            }
            DockBody::Devices(chain) => {
                let moves = self.devices_panel(below, &chain, devices);
                actions.extend(moves.into_iter().map(DockAction::Devices));
            }
            DockBody::Automation(lane) => {
                let moves = self.automation_editor(below, &lane, automation);
                actions.extend(moves.into_iter().map(DockAction::Automation));
            }
        }
        self.pop_clip();
        (actions, shown)
    }

    fn dock_header(
        &mut self,
        line: Rect,
        view: &DockView,
        actions: &mut Vec<DockAction>,
    ) -> Option<NotesTool> {
        let (close, rest) = split_right(line, CLOSE_SIDE);
        let (expand, rest) = split_right(rest, CLOSE_SIDE + SPACE_1);
        let expand = Rect::new(expand.x, expand.y, CLOSE_SIDE, expand.height);
        let (rest, hovered) = if let DockBody::Notes(notes) = view.body {
            let (strip, rest) = split_right(rest, NOTES_TOOLS_WIDTH + SPACE_1 + SPACE_2);
            let (_, strip) = split_left(strip, SPACE_2);
            let (_, strip) = split_right(strip, SPACE_1);
            (
                rest,
                self.dock_notes_tools(strip, notes.tools.tool, actions),
            )
        } else {
            (rest, None)
        };
        let swatch = Rect::new(
            line.x,
            (line.center().y - SWATCH.height / 2.0).round(),
            SWATCH.width,
            SWATCH.height,
        );
        self.scene().push(Command::Rect {
            rect: swatch,
            radius: 2.0,
            color: view.color,
        });
        let (_, title) = split_left(rest, SWATCH.width + SPACE_2);
        self.label(
            title,
            hovered.map_or(view.title, |(_, name)| name),
            TEXT_13.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        let icon = if view.expanded {
            Icon::ArrowDown
        } else {
            Icon::ArrowUp
        };
        if self.icon_button(EXPAND, expand, icon).clicked {
            actions.push(DockAction::Expand);
        }
        if self.icon_button(CLOSE, close, Icon::Close).clicked {
            actions.push(DockAction::Close);
        }
        hovered.map(|(tool, _)| tool)
    }

    fn dock_notes_tools(
        &mut self,
        mut strip: Rect,
        active: NotesTool,
        actions: &mut Vec<DockAction>,
    ) -> Option<(NotesTool, &'static str)> {
        let mut hovered = None;
        for (index, (tool, icon, name)) in NOTES_TOOLS.into_iter().enumerate() {
            let (button, rest) = split_left(strip, CLOSE_SIDE);
            if button.width <= 0.0 {
                break;
            }
            let response =
                self.icon_toggle(DOCK.child(3 + index as u64), button, icon, active == tool);
            if response.hovered {
                hovered = Some((tool, name));
            }
            if response.clicked {
                actions.push(DockAction::Notes(NoteAction::SetTool { tool }));
            }
            (_, strip) = split_left(rest, SPACE_1);
        }
        hovered
    }
}
