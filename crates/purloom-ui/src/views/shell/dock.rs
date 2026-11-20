use purloom_gfx::{Color, Command, Point, Rect};

use crate::layout::{column, inset, split_left, split_right, split_top, tidy, Size};
use crate::paint::{pixel_loader, pixel_loader_size};
use crate::theme::{
    BASELINE_ALPHA, BORDER_SUBTLE, RADIUS_CONTROL, SHELL_INSET, SPACE_1, SPACE_2, SPACE_3,
    SURFACE_PANEL, TEXT_11, TEXT_12, TEXT_13, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WAVE_MIX,
};
use crate::views::{
    AutomationAction, AutomationState, AutomationView, DeviceAction, DevicesState, DevicesView,
    NoteAction, NotesOutput, NotesState, NotesView, WaveLook,
};
use crate::{Align, Icon, Ui, WidgetId};

const DOCK: WidgetId = WidgetId::new("shell.dock");
const CLOSE: WidgetId = DOCK.child(1);
const EXPAND: WidgetId = DOCK.child(2);
const SWATCH: Rect = Rect::new(0.0, 0.0, 6.0, 16.0);
const CLOSE_SIDE: f32 = 24.0;
const FACT_GAP: f32 = 22.0;
const LABEL_GAP: f32 = 6.0;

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
pub struct AudioBody<'a> {
    pub facts: &'a [(String, String)],
    pub wave: &'a WaveLook,
    pub missing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DockBody<'a> {
    Audio(AudioBody<'a>),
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
    Notes(NoteAction),
    Devices(DeviceAction),
    Automation(AutomationAction),
}

fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    }
}

impl Ui {
    pub(super) fn dock(
        &mut self,
        rect: Rect,
        view: &DockView,
        notes: &mut NotesState,
        devices: &mut DevicesState,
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
        actions.extend(self.dock_header(header, view));
        match view.body {
            DockBody::Audio(audio) => {
                let lines = column(
                    below,
                    &[Size::Fixed(TEXT_12.line_height), Size::Fill(1.0)],
                    SPACE_2,
                );
                self.dock_facts(lines[0], audio.facts);
                self.dock_wave(lines[1], view.color, &audio);
            }
            DockBody::Notes(editor) => {
                let mut output = self.notes_editor(below, &editor, notes);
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

    fn dock_header(&mut self, line: Rect, view: &DockView) -> Vec<DockAction> {
        let mut actions = Vec::new();
        let (close, rest) = split_right(line, CLOSE_SIDE);
        let (expand, rest) = split_right(rest, CLOSE_SIDE + SPACE_1);
        let expand = Rect::new(expand.x, expand.y, CLOSE_SIDE, expand.height);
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
            view.title,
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
        actions
    }

    fn dock_facts(&mut self, line: Rect, facts: &[(String, String)]) {
        let mut x = line.x;
        for (label, value) in facts {
            let text = self.text();
            let label_width = text.layout(label, TEXT_11, None).width();
            let value_width = text.layout(value, TEXT_12.mono(), None).width();
            let width = label_width + LABEL_GAP + value_width;
            if x + width > line.right() {
                break;
            }
            let first = Rect::new(x, line.y, label_width, line.height);
            self.label(first, label, TEXT_11, TEXT_MUTED, Align::Start);
            let second = Rect::new(
                x + label_width + LABEL_GAP,
                line.y,
                value_width,
                line.height,
            );
            self.label(second, value, TEXT_12.mono(), TEXT_SECONDARY, Align::Start);
            x += width + FACT_GAP;
        }
    }

    fn dock_wave(&mut self, well: Rect, color: Color, audio: &AudioBody) {
        if well.width <= 0.0 || well.height <= 0.0 {
            return;
        }
        self.scene().push(Command::Rect {
            rect: well,
            radius: RADIUS_CONTROL,
            color: SHELL_INSET,
        });
        let ink = color.mix(TEXT_PRIMARY, WAVE_MIX);
        let mid = well.y + well.height / 2.0;
        if audio.missing {
            self.label(
                well,
                "The audio file is missing",
                TEXT_12,
                TEXT_MUTED,
                Align::Center,
            );
            return;
        }
        match audio.wave {
            WaveLook::Absent | WaveLook::Notes(_) => {
                self.label(well, "No waveform", TEXT_12, TEXT_MUTED, Align::Center);
            }
            WaveLook::Loading => {
                let baseline = Rect::new(well.x, mid.round(), well.width, 1.0);
                self.scene().push(Command::Rect {
                    rect: baseline,
                    radius: 0.0,
                    color: ink.with_alpha(BASELINE_ALPHA),
                });
                let side = pixel_loader_size();
                let seconds = self.now();
                let at = Point::new(
                    (well.center().x - side / 2.0).round(),
                    (mid - side / 2.0).round(),
                );
                pixel_loader(self.scene(), at, seconds);
            }
            WaveLook::Columns { first, values } => {
                let half = (well.height - 2.0 * SPACE_2) / 2.0;
                let scene = self.scene();
                scene.push(Command::Rect {
                    rect: Rect::new(well.x, mid.round(), well.width, 1.0),
                    radius: 0.0,
                    color: ink.with_alpha(BASELINE_ALPHA * 0.5),
                });
                for (offset, value) in values.iter().enumerate() {
                    let column = i64::from(*first) + offset as i64;
                    let Some((min, max)) = value else { continue };
                    if column < 0 || column as f32 >= well.width {
                        continue;
                    }
                    let (low, high) = (unit(*min).min(unit(*max)), unit(*min).max(unit(*max)));
                    let top = (mid - high * half).round();
                    let bottom = (mid - low * half).round().max(top + 1.0);
                    scene.push(Command::Rect {
                        rect: Rect::new(well.x + column as f32, top, 1.0, bottom - top),
                        radius: 0.0,
                        color: ink,
                    });
                }
            }
        }
    }
}
