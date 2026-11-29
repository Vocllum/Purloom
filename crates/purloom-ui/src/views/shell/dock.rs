use purloom_gfx::{Color, Command, Rect};

use crate::layout::{inset, split_left, split_right, split_top, tidy};
use crate::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_13};
use crate::views::{
    AudioAction, AudioState, AudioView, AutomationAction, AutomationState, AutomationView,
    DeviceAction, DevicesState, DevicesView, NoteAction, NotesOutput, NotesState, NotesTool,
    NotesTools, NotesView,
};
use crate::{Align, Button, Icon, Ui, WidgetId};

const DOCK: WidgetId = WidgetId::new("shell.dock");
const CLOSE: WidgetId = DOCK.child(1);
const EXPAND: WidgetId = DOCK.child(2);
const TOOLS_STRIP: WidgetId = DOCK.child(0);
const FIRST_TOOL_BUTTON: u64 = 3;
const SWATCH: Rect = Rect::new(0.0, 0.0, 6.0, 16.0);
const CLOSE_SIDE: f32 = 24.0;
const NOTES_TOOLS: [(NotesTool, Icon); NotesTool::ALL.len()] = [
    (NotesTool::Select, Icon::Pointer),
    (NotesTool::Draw, Icon::Pencil),
    (NotesTool::Erase, Icon::Eraser),
];

const fn tool_button(index: u64) -> WidgetId {
    DOCK.child(FIRST_TOOL_BUTTON + index)
}

fn tools_width(count: usize) -> f32 {
    CLOSE_SIDE * count as f32 + SPACE_1 * count.saturating_sub(1) as f32
}

fn tool_title(tool: NotesTool, keys: &[Option<&str>]) -> String {
    match keys.get(tool as usize).copied().flatten() {
        Some(key) => format!("{} ({key})", tool.name()),
        None => tool.name().to_owned(),
    }
}

struct ToolsHeader {
    hovered: Option<NotesTool>,
    strip: Rect,
}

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
    pub(crate) fn dock_header_has_capture(&self) -> bool {
        let tools = (0..NotesTool::ALL.len() as u64).map(tool_button);
        [CLOSE, EXPAND, TOOLS_STRIP]
            .into_iter()
            .chain(tools)
            .any(|id| self.has_capture(id))
    }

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
        let p = self.theme().palette;
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        self.push_clip(rect);
        let body = inset(rect, SPACE_3, SPACE_2);
        let (header, _) = split_top(body, CLOSE_SIDE);
        let below = dock_body(rect);
        let tools = self.dock_header(header, view, &mut actions);
        match view.body {
            DockBody::Audio(editor) => {
                let moves = self.audio_editor(below, &editor, audio);
                actions.extend(moves.into_iter().map(DockAction::Audio));
            }
            DockBody::Notes(editor) => {
                self.mark_notes_dock_drawn();
                let mut output = self.notes_editor(below, &editor, notes);
                if let Some(tools) = tools {
                    output.tools_strip = tools.strip;
                    if let Some(tool) = tools.hovered {
                        self.notes_tool_hint(output.layout, tool);
                    }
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
    ) -> Option<ToolsHeader> {
        let (close, rest) = split_right(line, CLOSE_SIDE);
        let (expand, rest) = split_right(rest, CLOSE_SIDE + SPACE_1);
        let expand = Rect::new(expand.x, expand.y, CLOSE_SIDE, expand.height);
        let (rest, tools) = if let DockBody::Notes(notes) = view.body {
            let drawn = notes.tools.shown.with(notes.tools.tool, true);
            let (strip, rest) = split_right(rest, tools_width(drawn.count()) + SPACE_1 + SPACE_2);
            let (_, strip) = split_left(strip, SPACE_2);
            let (_, strip) = split_right(strip, SPACE_1);
            (
                rest,
                Some(self.dock_notes_tools(strip, notes.tools, actions)),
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
        let hovered = match (view.body, tools.as_ref().and_then(|tools| tools.hovered)) {
            (DockBody::Notes(notes), Some(tool)) => Some(tool_title(tool, notes.tool_keys)),
            _ => None,
        };
        let ink = self.theme().palette.text_primary;
        self.label(
            title,
            hovered.as_deref().unwrap_or(view.title),
            TEXT_13.medium(),
            ink,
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
        tools
    }

    fn dock_notes_tools(
        &mut self,
        strip: Rect,
        tools: NotesTools,
        actions: &mut Vec<DockAction>,
    ) -> ToolsHeader {
        let drawn = tools.shown.with(tools.tool, true);
        let mut rest = strip;
        let mut hovered = None;
        let mut customize = self
            .interact_button(TOOLS_STRIP, strip, Button::Secondary)
            .clicked;
        for (index, (tool, icon)) in NOTES_TOOLS.into_iter().enumerate() {
            if !drawn.contains(tool) {
                continue;
            }
            let (button, after) = split_left(rest, CLOSE_SIDE);
            if button.width <= 0.0 {
                break;
            }
            let id = tool_button(index as u64);
            let response = self.icon_toggle(id, button, icon, tools.tool == tool);
            if response.hovered {
                hovered = Some(tool);
            }
            if response.clicked {
                actions.push(DockAction::Notes(NoteAction::SetTool { tool }));
            }
            customize |= self.interact_button(id, button, Button::Secondary).clicked;
            (_, rest) = split_left(after, SPACE_1);
        }
        if customize {
            actions.push(DockAction::Notes(NoteAction::CustomizeTools {
                anchor: strip,
            }));
        }
        ToolsHeader { hovered, strip }
    }
}
