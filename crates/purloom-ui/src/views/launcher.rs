use purloom_gfx::{Color, Command, Point, Rect};

use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    ACCENT_PLAYHEAD, ACCENT_SELECTION, RADIUS_CONTROL, RADIUS_PANEL, SHELL_BASE, SHELL_INSET,
    SPACE_1, SPACE_2, SPACE_3, SURFACE_HOVER, SURFACE_PANEL, SURFACE_RAISED, TEXT_10, TEXT_11,
    TEXT_12, TEXT_13, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::{Align, Axis, Button, ButtonKind, Scroll, Ui, WidgetId};

const LAUNCHER: WidgetId = WidgetId::new("launcher");
const VBAR: WidgetId = LAUNCHER.child(1);
const HBAR: WidgetId = LAUNCHER.child(2);
const CELL: u64 = 10_000;
const SCENE: u64 = 20_000;
const STOP: u64 = 30_000;
const ARRANGER: u64 = 40_000;
const CELL_WIDTH: f32 = 136.0;
const CELL_HEIGHT: f32 = 40.0;
const HEAD_HEIGHT: f32 = 56.0;
const SCENE_WIDTH: f32 = 78.0;
const BAR: f32 = 12.0;
const GAP: f32 = 4.0;

#[derive(Clone, Debug, PartialEq)]
pub struct LaunchTrack {
    pub id: u64,
    pub name: String,
    pub color: Color,
    pub on_clip: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellState {
    Idle,
    Queued,
    Playing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LaunchCell {
    pub name: String,
    pub notes: bool,
    pub state: CellState,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneRow {
    pub scene: u32,
    pub cells: Vec<(u64, LaunchCell)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LauncherView<'a> {
    pub tracks: &'a [LaunchTrack],
    pub rows: &'a [SceneRow],
    pub hint: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LauncherAction {
    Launch { track: u64, scene: u32 },
    Scene(u32),
    Stop(u64),
    Arranger(u64),
    Menu { track: u64, scene: u32, at: Point },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LauncherState {
    pub vertical: Scroll,
    pub horizontal: Scroll,
}

pub fn launcher_cell_rect(area: Rect, track: usize, scene: usize, scroll: (f32, f32)) -> Rect {
    let area = tidy(area);
    Rect::new(
        area.x + SCENE_WIDTH + GAP + track as f32 * (CELL_WIDTH + GAP) - scroll.0,
        area.y + HEAD_HEIGHT + GAP + scene as f32 * (CELL_HEIGHT + GAP) - scroll.1,
        CELL_WIDTH,
        CELL_HEIGHT,
    )
}

fn visible_span(offset: f32, extent: f32, pitch: f32, count: usize) -> std::ops::Range<usize> {
    if !(extent.is_finite() && offset.is_finite()) || pitch <= 0.0 {
        return 0..0;
    }
    let first = (offset.max(0.0) / pitch).floor() as usize;
    let last = ((offset.max(0.0) + extent.max(0.0)) / pitch).ceil() as usize + 1;
    first.min(count)..last.min(count)
}

pub fn launcher_body(area: Rect) -> Rect {
    let area = tidy(area);
    let (_, body) = split_bottom(area, BAR);
    let (_, body) = split_right(body, BAR);
    body
}

pub fn launcher_scene_rect(area: Rect, scene: usize, scroll: (f32, f32)) -> Rect {
    let first = launcher_cell_rect(area, 0, scene, scroll);
    inset(
        Rect::new(area.x, first.y, SCENE_WIDTH, CELL_HEIGHT),
        SPACE_1,
        0.0,
    )
}

pub fn launcher_head_buttons(area: Rect, track: usize, scroll: (f32, f32)) -> (Rect, Rect) {
    let rect = Rect::new(
        area.x + SCENE_WIDTH + GAP + track as f32 * (CELL_WIDTH + GAP) - scroll.0,
        area.y,
        CELL_WIDTH,
        HEAD_HEIGHT,
    );
    let (_, buttons) = split_top(inset(rect, SPACE_2, SPACE_1), 24.0);
    let (stop, rest) = split_left(
        Rect::new(buttons.x, buttons.y + 2.0, buttons.width, 22.0),
        (buttons.width / 2.0).floor() - 2.0,
    );
    (
        stop,
        Rect::new(rest.x + 4.0, rest.y, rest.width - 4.0, rest.height),
    )
}

impl Ui {
    pub fn launcher_page(
        &mut self,
        area: Rect,
        view: &LauncherView,
        state: &mut LauncherState,
    ) -> Vec<LauncherAction> {
        let area = tidy(area);
        let mut actions = Vec::new();
        if area.width <= 0.0 || area.height <= 0.0 {
            return actions;
        }
        self.scene().push(Command::Rect {
            rect: area,
            radius: 0.0,
            color: SHELL_BASE,
        });
        if view.tracks.is_empty() {
            self.label(
                area,
                "Add a track to launch clips from it",
                TEXT_12,
                TEXT_MUTED,
                Align::Center,
            );
            return actions;
        }
        let (bottom, body) = split_bottom(area, BAR);
        let (side, body) = split_right(body, BAR);
        debug_assert_eq!(body, launcher_body(area));
        let content_w = SCENE_WIDTH + GAP + view.tracks.len() as f32 * (CELL_WIDTH + GAP);
        let content_h = HEAD_HEIGHT + GAP + view.rows.len() as f32 * (CELL_HEIGHT + GAP);
        let wheel = self.interact(LAUNCHER, body).wheel;
        if wheel != 0.0 {
            state.vertical.offset =
                crate::wheel_offset(content_h, body.height, state.vertical.offset, wheel);
        }
        self.scrollbar(
            VBAR,
            side,
            Axis::Vertical,
            content_h,
            body.height,
            &mut state.vertical,
        );
        self.scrollbar(
            HBAR,
            Rect::new(body.x, bottom.y, body.width, BAR),
            Axis::Horizontal,
            content_w,
            body.width,
            &mut state.horizontal,
        );
        let scroll = (state.horizontal.offset, state.vertical.offset);
        let columns = visible_span(
            scroll.0,
            body.width - SCENE_WIDTH - GAP,
            CELL_WIDTH + GAP,
            view.tracks.len(),
        );
        let rows = visible_span(
            scroll.1,
            body.height - HEAD_HEIGHT - GAP,
            CELL_HEIGHT + GAP,
            view.rows.len(),
        );
        self.push_clip(body);
        for track in columns.clone() {
            self.launcher_head(body, track, &view.tracks[track], scroll, &mut actions);
        }
        for row in rows {
            let scene = &view.rows[row];
            let first = launcher_cell_rect(body, 0, row, scroll);
            let label = Rect::new(body.x, first.y, SCENE_WIDTH, CELL_HEIGHT);
            if self
                .action_button(
                    LAUNCHER.child(SCENE + row as u64),
                    inset(label, SPACE_1, 0.0),
                    &format!("Scene {}", u64::from(scene.scene) + 1),
                    ButtonKind::Plain,
                    true,
                )
                .clicked
            {
                actions.push(LauncherAction::Scene(scene.scene));
            }
            for track in columns.clone() {
                let rect = launcher_cell_rect(body, track, row, scroll);
                let info = &view.tracks[track];
                let cell = scene
                    .cells
                    .iter()
                    .find(|(id, _)| *id == info.id)
                    .map(|(_, cell)| cell);
                self.launcher_cell(rect, (row, track), (scene.scene, info), cell, &mut actions);
            }
        }
        if let Some(text) = view.hint {
            let plate = Rect::new(
                body.x + SPACE_3,
                body.bottom() - 28.0,
                body.width - 2.0 * SPACE_3,
                22.0,
            );
            self.label(plate, text, TEXT_11, TEXT_SECONDARY, Align::Start);
        }
        self.pop_clip();
        actions
    }

    fn launcher_head(
        &mut self,
        body: Rect,
        track: usize,
        info: &LaunchTrack,
        scroll: (f32, f32),
        actions: &mut Vec<LauncherAction>,
    ) {
        let rect = Rect::new(
            body.x + SCENE_WIDTH + GAP + track as f32 * (CELL_WIDTH + GAP) - scroll.0,
            body.y,
            CELL_WIDTH,
            HEAD_HEIGHT,
        );
        if rect.right() < body.x || rect.x > body.right() {
            return;
        }
        self.scene().push(Command::Rect {
            rect,
            radius: RADIUS_CONTROL,
            color: SURFACE_PANEL,
        });
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, 4.0),
            radius: 2.0,
            color: info.color,
        });
        let (name, _) = split_top(inset(rect, SPACE_2, SPACE_1), 24.0);
        self.label(
            name,
            &info.name,
            TEXT_13.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        let (stop, arranger) = launcher_head_buttons(body, track, scroll);
        if self
            .action_button(
                LAUNCHER.child(STOP + track as u64),
                stop,
                "Stop",
                ButtonKind::Plain,
                info.on_clip,
            )
            .clicked
        {
            actions.push(LauncherAction::Stop(info.id));
        }
        if self
            .action_button(
                LAUNCHER.child(ARRANGER + track as u64),
                arranger,
                "Arranger",
                ButtonKind::Plain,
                info.on_clip,
            )
            .clicked
        {
            actions.push(LauncherAction::Arranger(info.id));
        }
    }

    fn launcher_cell(
        &mut self,
        rect: Rect,
        (row, column): (usize, usize),
        (scene, track): (u32, &LaunchTrack),
        cell: Option<&LaunchCell>,
        actions: &mut Vec<LauncherAction>,
    ) {
        let color = track.color;
        let id = LAUNCHER.child(CELL + (row * 4_096 + column) as u64);
        let hit = self.interact(id, rect);
        let menu = self.interact_button(id, rect, Button::Secondary);
        if menu.pressed {
            let at = self.pointer().unwrap_or_default();
            actions.push(LauncherAction::Menu {
                track: track.id,
                scene,
                at,
            });
        }
        let Some(cell) = cell else {
            let face = if hit.hovered {
                SURFACE_HOVER
            } else {
                SHELL_INSET
            };
            self.scene().push(Command::Rect {
                rect,
                radius: RADIUS_CONTROL,
                color: face,
            });
            return;
        };
        let body = SURFACE_RAISED.mix(color, 0.35);
        let (face, edge) = match cell.state {
            CellState::Playing => (body.mix(ACCENT_SELECTION, 0.45), ACCENT_SELECTION),
            CellState::Queued => (body.mix(ACCENT_PLAYHEAD, 0.35), ACCENT_PLAYHEAD),
            CellState::Idle => (body, color.mix(TEXT_PRIMARY, 0.4)),
        };
        let face = if hit.hovered {
            face.mix(SURFACE_HOVER, 0.3)
        } else {
            face
        };
        self.scene().push(Command::Rect {
            rect,
            radius: RADIUS_PANEL,
            color: face,
        });
        self.scene().push(Command::Outline {
            rect,
            radius: RADIUS_PANEL,
            width: if cell.state == CellState::Idle {
                1.0
            } else {
                2.0
            },
            color: edge,
        });
        let glyph = Rect::new(rect.x + SPACE_2, rect.center().y - 7.0, 14.0, 14.0);
        let ink = if cell.state == CellState::Idle {
            TEXT_SECONDARY
        } else {
            TEXT_PRIMARY
        };
        self.scene().push(Command::Polygon {
            points: vec![
                Point::new(glyph.x + 2.0, glyph.y),
                Point::new(glyph.x + 2.0, glyph.bottom()),
                Point::new(glyph.right(), glyph.center().y),
            ],
            color: ink,
        });
        let text = Rect::new(
            rect.x + 28.0,
            rect.y,
            rect.width - 34.0,
            rect.height / 2.0 + 8.0,
        );
        self.label(
            text,
            &cell.name,
            TEXT_12.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        let kind = Rect::new(
            rect.x + 28.0,
            rect.center().y + 4.0,
            rect.width - 34.0,
            14.0,
        );
        let note = match cell.state {
            CellState::Playing => "playing",
            CellState::Queued => "queued",
            CellState::Idle if cell.notes => "notes",
            CellState::Idle => "audio",
        };
        self.label(kind, note, TEXT_10, TEXT_MUTED, Align::Start);
        if hit.clicked {
            actions.push(LauncherAction::Launch {
                track: track.id,
                scene,
            });
        }
    }
}
