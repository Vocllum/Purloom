use purloom_gfx::{Command, Rect};

use crate::layout::{column, inset, row, split_left, split_right, Size};
use crate::theme::{
    CONTROL_STANDARD, SPACE_1, SPACE_2, SPACE_3, TEXT_11, TEXT_12, TEXT_13, TRACK_DRUMS,
    TRACK_TEXTURE,
};
use crate::{
    Align, Axis, ButtonKind, Event, Icon, Key, Modifiers, Scroll, TextField, Ui, WidgetId,
};

const WIDTH: f32 = 700.0;
const HEIGHT: f32 = 500.0;
const ROW_HEIGHT: f32 = 28.0;
const BAR_WIDTH: f32 = 12.0;
const BUTTON_WIDTH: f32 = 128.0;
const NAME_LABEL: f32 = 84.0;
const ICON_SLOT: f32 = 24.0;
const MAX_ROWS_DRAWN: usize = 4096;
const PATH: u64 = 16;
const LIST: u64 = 17;
const UP: u64 = 18;
const NAME: u64 = 19;
const CANCEL: u64 = 20;
const CONFIRM: u64 = 21;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Folder,
    Project,
    Audio,
    Suite,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChooserEntry {
    pub name: String,
    pub kind: EntryKind,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChooserView<'a> {
    pub title: &'a str,
    pub hint: &'a str,
    pub entries: &'a [ChooserEntry],
    pub selected: &'a [usize],
    pub can_go_up: bool,
    pub confirm: &'a str,
    pub confirm_enabled: bool,
    pub problem: Option<&'a str>,
    pub name_label: Option<&'a str>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChooserState {
    pub path: TextField,
    pub name: TextField,
    pub scroll: Scroll,
    pending_open: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChooserAction {
    Up,
    Open(usize),
    Pick { index: usize, modifiers: Modifiers },
    GoTo(String),
    Confirm,
    Cancel,
}

fn glyph(ui: &mut Ui, slot: Rect, kind: EntryKind) {
    let center = slot.center();
    let p = ui.theme().palette;
    let scene = ui.scene();
    match kind {
        EntryKind::Folder => {
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 8.0, center.y - 5.0, 7.0, 3.0),
                radius: 1.0,
                color: p.accent_playhead.mix(p.text_primary, 0.1),
            });
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 8.0, center.y - 3.0, 16.0, 10.0),
                radius: 2.0,
                color: p.accent_playhead,
            });
        }
        EntryKind::Project => {
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 7.0, center.y - 7.0, 14.0, 14.0),
                radius: 3.0,
                color: p.accent_selection,
            });
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 3.0, center.y - 3.0, 6.0, 6.0),
                radius: 1.0,
                color: p.highlight,
            });
        }
        EntryKind::Audio => {
            for (index, half) in [3.0_f32, 6.0, 8.0, 5.0, 2.0].into_iter().enumerate() {
                scene.push(Command::Rect {
                    rect: Rect::new(
                        center.x - 8.0 + index as f32 * 3.4,
                        center.y - half,
                        2.0,
                        2.0 * half,
                    ),
                    radius: 1.0,
                    color: TRACK_DRUMS,
                });
            }
        }
        EntryKind::Suite => {
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 7.0, center.y - 7.0, 11.0, 11.0),
                radius: 2.0,
                color: TRACK_TEXTURE.mix(p.text_primary, 0.1),
            });
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 3.0, center.y - 3.0, 11.0, 11.0),
                radius: 2.0,
                color: TRACK_TEXTURE,
            });
        }
        EntryKind::Other => {
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 5.0, center.y - 7.0, 10.0, 14.0),
                radius: 2.0,
                color: p.text_disabled,
            });
        }
    }
}

impl Ui {
    pub fn file_chooser(
        &mut self,
        id: WidgetId,
        view: &ChooserView,
        state: &mut ChooserState,
    ) -> Option<ChooserAction> {
        let path_id = id.child(PATH);
        let list_id = id.child(LIST);
        let opening = self.region(path_id).is_none();
        let content = self.begin_modal(id, view.title, (WIDTH, HEIGHT));
        if opening && view.name_label.is_some() {
            self.focus(id.child(NAME));
            state.name.edit.select_all();
        }
        let name_row = if view.name_label.is_some() {
            CONTROL_STANDARD + 4.0
        } else {
            0.0
        };
        let rows = column(
            content,
            &[
                Size::Fixed(CONTROL_STANDARD + 4.0),
                Size::Fill(1.0),
                Size::Fixed(TEXT_12.line_height),
                Size::Fixed(name_row),
                Size::Fixed(TEXT_12.line_height),
                Size::Fixed(CONTROL_STANDARD + 4.0),
            ],
            SPACE_2,
        );
        let mut action = None;
        let (up, path) = split_left(rows[0], CONTROL_STANDARD + 4.0);
        if view.can_go_up {
            if self.icon_button(id.child(UP), up, Icon::ArrowUp).clicked {
                action = Some(ChooserAction::Up);
            }
        } else {
            self.icon_disabled(up, Icon::ArrowUp);
        }
        let path = Rect::new(
            path.x + SPACE_2,
            path.y,
            (path.width - SPACE_2).max(0.0),
            path.height,
        );
        let reply = self.text_field(path_id, path, &mut state.path);
        if reply.submitted {
            action = Some(ChooserAction::GoTo(state.path.edit.text().to_owned()));
        }
        if let Some(chosen) = self.entry_list(list_id, rows[1], view, state) {
            action = Some(chosen);
        }
        let p = self.theme().palette;
        self.label(rows[2], view.hint, TEXT_12, p.text_muted, Align::Start);
        if let Some(name) = view.name_label {
            let (label, field) = split_left(rows[3], NAME_LABEL);
            self.label(label, name, TEXT_13, p.text_secondary, Align::Start);
            let reply = self.text_field(id.child(NAME), field, &mut state.name);
            if reply.submitted && view.confirm_enabled && !opening {
                action = Some(ChooserAction::Confirm);
            }
        }
        if let Some(problem) = view.problem {
            self.label(rows[4], problem, TEXT_12, p.accent_record, Align::Start);
        }
        let cells = row(
            rows[5],
            &[
                Size::Fill(1.0),
                Size::Fixed(BUTTON_WIDTH),
                Size::Fixed(BUTTON_WIDTH + 24.0),
            ],
            SPACE_3,
        );
        if self
            .action_button(
                id.child(CANCEL),
                cells[1],
                "Cancel",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            action = Some(ChooserAction::Cancel);
        }
        if self
            .action_button(
                id.child(CONFIRM),
                cells[2],
                view.confirm,
                ButtonKind::Primary,
                view.confirm_enabled,
            )
            .clicked
        {
            action = Some(ChooserAction::Confirm);
        }
        let entered = !opening && !self.wants_text_focus(id) && self.enter_pressed();
        if action.is_none() && entered && view.confirm_enabled {
            action = Some(ChooserAction::Confirm);
        }
        let dismissed = self.end_modal();
        if action.is_none() && dismissed {
            action = Some(ChooserAction::Cancel);
        }
        action
    }

    fn wants_text_focus(&self, id: WidgetId) -> bool {
        [id.child(PATH), id.child(NAME)]
            .into_iter()
            .any(|field| self.has_focus(field))
    }

    fn enter_pressed(&self) -> bool {
        self.events().iter().any(|event| {
            matches!(
                event,
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    repeat: false,
                    ..
                }
            )
        })
    }

    fn entry_list(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &ChooserView,
        state: &mut ChooserState,
    ) -> Option<ChooserAction> {
        let (bar, well) = split_right(area, BAR_WIDTH);
        let well = Rect::new(well.x, well.y, (well.width - SPACE_1).max(0.0), well.height);
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        self.scene().push(Command::Rect {
            rect: area,
            radius: r_ctrl,
            color: p.shell_inset,
        });
        let content = view.entries.len() as f32 * ROW_HEIGHT;
        let mut wheel = 0.0;
        let touch = self.interact(id, well);
        wheel += touch.wheel;
        state.scroll.offset = state
            .scroll
            .offset
            .clamp(0.0, (content - well.height).max(0.0));
        let first = (state.scroll.offset / ROW_HEIGHT).floor().max(0.0) as usize;
        let shown = (well.height / ROW_HEIGHT).ceil() as usize + 1;
        let mut action = None;
        self.push_clip(well);
        for index in (first..view.entries.len()).take(shown.min(MAX_ROWS_DRAWN)) {
            let top = well.y + index as f32 * ROW_HEIGHT - state.scroll.offset;
            let rect = Rect::new(well.x, top, well.width, ROW_HEIGHT);
            let entry = &view.entries[index];
            let hit = self.interact(id.child(1 + index as u64), rect);
            wheel += hit.wheel;
            if hit.double_clicked {
                state.pending_open = Some(index);
            }
            if hit.clicked {
                action = Some(if state.pending_open.take() == Some(index) {
                    ChooserAction::Open(index)
                } else {
                    ChooserAction::Pick {
                        index,
                        modifiers: hit.modifiers,
                    }
                });
            }
            self.entry_row(rect, entry, view.selected.contains(&index), hit.hovered);
        }
        self.pop_clip();
        if view.entries.is_empty() {
            self.label(
                well,
                "This folder has nothing to choose",
                TEXT_12,
                p.text_muted,
                Align::Center,
            );
        }
        if wheel != 0.0 {
            state.scroll.offset =
                crate::wheel_offset(content, well.height, state.scroll.offset, wheel);
        }
        self.scrollbar(
            id.child(u64::MAX / 2),
            bar,
            Axis::Vertical,
            content,
            well.height,
            &mut state.scroll,
        );
        action
    }

    fn entry_row(&mut self, rect: Rect, entry: &ChooserEntry, selected: bool, hovered: bool) {
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let face = inset(rect, SPACE_1, 1.0);
        if selected || hovered {
            let color = if selected {
                p.surface_active
            } else {
                p.surface_hover
            };
            self.scene().push(Command::Rect {
                rect: face,
                radius: (r_ctrl - 1.0).max(0.0),
                color,
            });
        }
        if selected {
            self.scene().push(Command::Rect {
                rect: Rect::new(face.x, face.y + 4.0, 3.0, (face.height - 8.0).max(0.0)),
                radius: 1.5,
                color: p.accent_selection,
            });
        }
        let (slot, rest) = split_left(inset(rect, SPACE_2, 0.0), ICON_SLOT);
        glyph(self, slot, entry.kind);
        let dim = entry.kind == EntryKind::Other;
        let ink = if dim { p.text_disabled } else { p.text_primary };
        let detail_width = self.text().layout(&entry.detail, TEXT_11, None).width();
        let (detail, name) = split_right(rest, detail_width + SPACE_2);
        self.label(name, &entry.name, TEXT_13, ink, Align::Start);
        self.label(detail, &entry.detail, TEXT_11, p.text_secondary, Align::End);
    }
}
