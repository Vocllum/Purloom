use purloom_gfx::{Color, Command, Point, Rect};

use crate::icons::draw_icon;
use crate::layout::{inset, split_left, split_right, tidy};
use crate::paint::tactile_pill;
use crate::theme::{
    best_text_on, ControlCraft, Theme, HOVER_SECONDS, RADIUS_CONTROL, SPACE_1, SPACE_2, SPACE_3,
    TEXT_10, TEXT_11, TEXT_12, TEXT_13, TEXT_18, TRANSPORT_BUTTON,
};
use crate::{Align, ButtonKind, Icon, TextField, Ui, WidgetId};

const HOVER_CHANNEL: u8 = 0;

const TRANSPORT: WidgetId = WidgetId::new("shell.transport");
const UNDO: WidgetId = TRANSPORT.child(1);
const REDO: WidgetId = TRANSPORT.child(2);
const PLAY: WidgetId = TRANSPORT.child(3);
const STOP: WidgetId = TRANSPORT.child(4);
const LOOP: WidgetId = TRANSPORT.child(5);
const TEMPO: WidgetId = TRANSPORT.child(6);
const GRID_FINER: WidgetId = TRANSPORT.child(7);
const GRID_TEXT: WidgetId = TRANSPORT.child(8);
const GRID_COARSER: WidgetId = TRANSPORT.child(9);
const SNAP: WidgetId = TRANSPORT.child(10);
const FOLLOW: WidgetId = TRANSPORT.child(11);
const RECORD: WidgetId = TRANSPORT.child(12);
const DISCARD: WidgetId = TRANSPORT.child(13);
const SIGNATURE: WidgetId = TRANSPORT.child(14);
const AUTO_WRITE: WidgetId = TRANSPORT.child(15);
const TAKE_LOOP: WidgetId = TRANSPORT.child(16);

const SMALL: f32 = 28.0;
const POSITION_WIDTH: f32 = 136.0;
const TEMPO_FIELD: f32 = 64.0;
const TEMPO_UNIT: f32 = 40.0;
const SIGNATURE_FIELD: f32 = 56.0;
const GRID_TEXT_WIDTH: f32 = 84.0;
const SNAP_WIDTH: f32 = 54.0;
const FOLLOW_WIDTH: f32 = 66.0;
const AUTO_WRITE_WIDTH: f32 = 82.0;
const TAKE_LOOP_WIDTH: f32 = 54.0;
const METER_WIDTH: f32 = 132.0;
const METER_HEIGHT: f32 = 12.0;
const READOUT_WIDTH: f32 = 40.0;
const GROUP_GAP: f32 = 18.0;
const CHIP_WIDTH: f32 = 96.0;
const DISCARD_WIDTH: f32 = 64.0;
const CHIP_DOT_SLOT: f32 = 14.0;
const CHIP_DOT_RADIUS: f32 = 4.0;
const RUN_BUTTONS: f32 = 4.0;
const SIDE_PAD: f32 = SPACE_3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecordPhase {
    #[default]
    Idle,
    Starting,
    Recording,
    Stopping,
    Finalizing,
    Discarding,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RecordView<'a> {
    pub phase: RecordPhase,
    pub elapsed: &'a str,
}

impl RecordView<'_> {
    fn chip_text(&self) -> &str {
        match self.phase {
            RecordPhase::Idle => "",
            RecordPhase::Starting => "Starting\u{2026}",
            RecordPhase::Recording => self.elapsed,
            RecordPhase::Stopping => "Stopping\u{2026}",
            RecordPhase::Finalizing => "Saving\u{2026}",
            RecordPhase::Discarding => "Discarding\u{2026}",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransportView<'a> {
    pub playing: bool,
    pub can_play: bool,
    pub looping: bool,
    pub follow: bool,
    pub snap: bool,
    pub position: &'a str,
    pub tempo: &'a str,
    pub signature: &'a str,
    pub signature_editable: bool,
    pub project_generation: u64,
    pub grid: &'a str,
    pub grid_auto: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub level_db: Option<[f32; 2]>,
    pub record: RecordView<'a>,
    pub auto_write_mode: &'a str,
    pub take_lane_loop_recording: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransportState {
    pub tempo: TextField,
    tempo_held: Option<u64>,
    pub signature: TextField,
    signature_held: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TransportAction {
    Undo,
    Redo,
    PlayStop,
    Stop,
    Record,
    DiscardRecording,
    ToggleLoop,
    ToggleFollow,
    ToggleSnap,
    GridFiner,
    GridCoarser,
    ToggleAdaptiveGrid,
    CycleAutoWriteMode,
    ToggleTakeLaneLoopRecording,
    SetTempo {
        text: String,
        project_generation: u64,
    },
    SetSignature {
        text: String,
        project_generation: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    history: bool,
    recording: bool,
    grid: bool,
    snap: bool,
    follow: bool,
    auto_write: bool,
    take_loop: bool,
    meter: bool,
    signature: bool,
}

impl Plan {
    fn width(self) -> f32 {
        let mut groups = vec![RUN_BUTTONS * TRANSPORT_BUTTON + (RUN_BUTTONS - 1.0) * SPACE_1];
        if self.recording {
            groups.push(CHIP_WIDTH + SPACE_1 + DISCARD_WIDTH);
        }
        groups.push(POSITION_WIDTH);
        let signature = if self.signature {
            SPACE_1 + SIGNATURE_FIELD
        } else {
            0.0
        };
        groups.push(TEMPO_FIELD + TEMPO_UNIT + signature);
        if self.history {
            groups.push(2.0 * SMALL + SPACE_1);
        }
        if self.grid {
            groups.push(2.0 * SMALL + GRID_TEXT_WIDTH);
        }
        if self.snap {
            groups.push(SNAP_WIDTH);
        }
        if self.follow {
            groups.push(FOLLOW_WIDTH);
        }
        if self.auto_write {
            groups.push(AUTO_WRITE_WIDTH);
        }
        if self.take_loop {
            groups.push(TAKE_LOOP_WIDTH);
        }
        if self.meter {
            groups.push(METER_WIDTH + READOUT_WIDTH);
        }
        groups.iter().sum::<f32>() + GROUP_GAP * (groups.len() - 1) as f32
    }

    fn fitting(room: f32, recording: bool, has_auto_write: bool) -> Self {
        let mut plan = Self {
            history: true,
            recording,
            grid: true,
            snap: true,
            follow: true,
            auto_write: has_auto_write,
            take_loop: has_auto_write,
            meter: true,
            signature: true,
        };
        let drops: [fn(&mut Self); 8] = [
            |plan| plan.take_loop = false,
            |plan| plan.auto_write = false,
            |plan| plan.meter = false,
            |plan| plan.follow = false,
            |plan| plan.snap = false,
            |plan| plan.grid = false,
            |plan| plan.history = false,
            |plan| plan.signature = false,
        ];
        for drop in drops {
            if plan.width() <= room {
                break;
            }
            drop(&mut plan);
        }
        plan
    }
}

struct Cursor {
    x: f32,
    top: f32,
    height: f32,
}

impl Cursor {
    fn take(&mut self, width: f32, height: f32) -> Rect {
        let rect = Rect::new(
            self.x,
            (self.top + (self.height - height) / 2.0).round(),
            width,
            height,
        );
        self.x += width;
        rect
    }

    fn gap(&mut self, width: f32) {
        self.x += width;
    }
}

fn pill_ink(theme: &Theme, active: bool) -> Color {
    let p = &theme.palette;
    if active {
        match theme.craft {
            ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => p.text_on_primary,
            ControlCraft::SeaGlass => p.accent_primary,
            ControlCraft::MoonlitGlass | ControlCraft::AnodizedAluminum => p.text_primary,
        }
    } else {
        p.text_secondary
    }
}

fn draw_capsule_well(scene: &mut purloom_gfx::Scene, rect: Rect, radius: f32, theme: &Theme) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let p = &theme.palette;
    let dark = theme.is_dark();
    let r = theme.radius(radius);
    if !dark {
        scene.push(Command::Shadow {
            rect,
            radius: r,
            blur: 4.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: p.shadow.with_alpha(0.05),
        });
    }
    scene.push(Command::Rect {
        rect,
        radius: r,
        color: p.shell_inset.with_alpha(if dark { 0.84 } else { 0.78 }),
    });
    if rect.width > r * 2.0 + 4.0 {
        scene.push(Command::Rect {
            rect: Rect::new(rect.x + r, rect.y + 0.5, rect.width - r * 2.0, 1.0),
            radius: 0.0,
            color: p.highlight.with_alpha(if dark { 0.06 } else { 0.65 }),
        });
    }
    scene.push(Command::Outline {
        rect,
        radius: r,
        width: 1.0,
        color: p.border_subtle.with_alpha(if dark { 0.55 } else { 0.72 }),
    });
}

impl Ui {
    pub fn transport_bar(
        &mut self,
        rect: Rect,
        view: &TransportView,
        state: &mut TransportState,
    ) -> Vec<TransportAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel.with_alpha(if dark { 0.78 } else { 0.88 }),
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle.with_alpha(if dark { 0.38 } else { 0.55 }),
        });
        let inner = inset(rect, SIDE_PAD, 0.0);
        let plan = Plan::fitting(
            inner.width,
            view.record.phase != RecordPhase::Idle,
            !view.auto_write_mode.is_empty(),
        );
        self.push_clip(rect);
        let mut cursor = Cursor {
            x: inner.x,
            top: rect.y,
            height: rect.height - 1.0,
        };
        if plan.history {
            self.history_buttons(&mut cursor, view, &mut actions);
            cursor.gap(GROUP_GAP);
        }
        self.run_buttons(&mut cursor, view, &mut actions);
        cursor.gap(GROUP_GAP);
        if plan.recording {
            self.recording_chip(&mut cursor, view, &mut actions);
            cursor.gap(GROUP_GAP);
        }
        self.position_readout(&mut cursor, view);
        cursor.gap(GROUP_GAP);
        let clock_x = cursor.x;
        let clock_w = TEMPO_FIELD
            + TEMPO_UNIT
            + if plan.signature {
                SPACE_1 + SIGNATURE_FIELD
            } else {
                0.0
            };
        let clock_y = (cursor.top + (cursor.height - (SMALL + 6.0)) * 0.5).round();
        draw_capsule_well(
            self.scene(),
            Rect::new(clock_x - 3.0, clock_y, clock_w + 6.0, SMALL + 6.0),
            9.0,
            &theme,
        );
        self.tempo_field(&mut cursor, view, state, &mut actions);
        if plan.signature {
            cursor.gap(SPACE_1);
            self.signature_field(&mut cursor, view, state, &mut actions);
        } else {
            self.release_signature(state);
        }
        if plan.grid {
            cursor.gap(GROUP_GAP);
            self.grid_group(&mut cursor, view, &mut actions);
        }
        if plan.snap {
            cursor.gap(GROUP_GAP);
            let at = cursor.take(SNAP_WIDTH, SMALL);
            if self
                .transport_pill(SNAP, at, Some(Icon::Snap), "Snap", view.snap, None)
                .clicked
            {
                actions.push(TransportAction::ToggleSnap);
            }
        }
        if plan.follow {
            cursor.gap(SPACE_2);
            let at = cursor.take(FOLLOW_WIDTH, SMALL);
            if self
                .transport_pill(FOLLOW, at, Some(Icon::Follow), "Follow", view.follow, None)
                .clicked
            {
                actions.push(TransportAction::ToggleFollow);
            }
        }
        if plan.auto_write {
            cursor.gap(SPACE_2);
            let at = cursor.take(AUTO_WRITE_WIDTH, SMALL);
            self.auto_write_pill(at, view.auto_write_mode, &mut actions);
        }
        if plan.take_loop {
            cursor.gap(SPACE_1);
            let at = cursor.take(TAKE_LOOP_WIDTH, SMALL);
            if self
                .transport_pill(
                    TAKE_LOOP,
                    at,
                    None,
                    "Takes",
                    view.take_lane_loop_recording,
                    Some(p.accent_selection),
                )
                .clicked
            {
                actions.push(TransportAction::ToggleTakeLaneLoopRecording);
            }
        }
        if plan.meter {
            self.transport_level_meter(rect, inner, view);
        }
        self.pop_clip();
        actions
    }

    fn transport_pill(
        &mut self,
        id: WidgetId,
        rect: Rect,
        icon: Option<Icon>,
        label: &str,
        active: bool,
        accent_override: Option<Color>,
    ) -> crate::Interaction {
        let hit = self.interact(id, rect);
        let hover = self.ease(
            id,
            HOVER_CHANNEL,
            if hit.hovered { 1.0 } else { 0.0 },
            HOVER_SECONDS,
        );
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r = theme.radius(8.0);

        let ink = if active {
            if let Some(accent) = accent_override {
                let fill = accent.with_alpha(if dark { 0.24 } else { 0.16 });
                self.scene().push(Command::Rect {
                    rect,
                    radius: r,
                    color: fill,
                });
                self.scene().push(Command::Outline {
                    rect,
                    radius: r,
                    width: 1.0,
                    color: accent.with_alpha(if dark { 0.72 } else { 0.65 }),
                });
                if dark {
                    accent.mix(p.text_primary, 0.35)
                } else {
                    accent.mix(p.text_primary, 0.30)
                }
            } else {
                tactile_pill(self.scene(), rect, 8.0, true, hover, &theme);
                pill_ink(&theme, true)
            }
        } else {
            tactile_pill(self.scene(), rect, 8.0, false, hover, &theme);
            pill_ink(&theme, false)
        };

        if let Some(icon) = icon {
            let inner = inset(rect, 5.0, 0.0);
            let icon_side = 11.0_f32.min(inner.height - 4.0);
            let icon_box = Rect::new(
                inner.x,
                (inner.center().y - icon_side * 0.5).round(),
                icon_side,
                icon_side,
            );
            draw_icon(self.scene(), icon, icon_box, ink);
            let (_, text_slot) = split_left(inner, icon_side + 3.0);
            self.label(text_slot, label, TEXT_11.medium(), ink, Align::Start);
        } else {
            self.label(
                inset(rect, 4.0, 0.0),
                label,
                TEXT_11.medium(),
                ink,
                Align::Center,
            );
        }
        hit
    }

    fn auto_write_pill(&mut self, rect: Rect, mode: &str, actions: &mut Vec<TransportAction>) {
        let hit = self.interact(AUTO_WRITE, rect);
        if hit.hovered {
            self.hint("Cycle automation write mode (Read / Touch / Latch / Write)");
        }
        if hit.clicked {
            actions.push(TransportAction::CycleAutoWriteMode);
        }
        let hover = self.ease(
            AUTO_WRITE,
            HOVER_CHANNEL,
            if hit.hovered { 1.0 } else { 0.0 },
            HOVER_SECONDS,
        );
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r = theme.radius(8.0);
        let (accent, writing) = match mode {
            "Write" => (p.accent_record, true),
            "Touch" => (p.accent_playhead, true),
            "Latch" => (p.accent_info, true),
            _ => (p.accent_run, false),
        };
        if writing {
            if mode == "Write" {
                self.scene().push(Command::Shadow {
                    rect,
                    radius: r,
                    blur: 8.0,
                    spread: 0.0,
                    offset: Point::new(0.0, 0.0),
                    color: accent.with_alpha(if dark { 0.35 } else { 0.22 }),
                });
            }
            self.scene().push(Command::Rect {
                rect,
                radius: r,
                color: accent.with_alpha(if dark { 0.24 } else { 0.16 }),
            });
            self.scene().push(Command::Outline {
                rect,
                radius: r,
                width: 1.0,
                color: accent.with_alpha(0.75),
            });
        } else {
            tactile_pill(self.scene(), rect, 8.0, false, hover, &theme);
        }
        let inner = inset(rect, 6.0, 0.0);
        let dot_x = inner.x + 3.0;
        self.scene().push(Command::Circle {
            center: Point::new(dot_x, inner.center().y),
            radius: 3.0,
            color: accent,
        });
        let (_, text_slot) = split_left(inner, 9.0);
        let label = format!("Auto:{mode}");
        let ink = if writing {
            accent.mix(p.text_primary, if dark { 0.40 } else { 0.35 })
        } else {
            p.text_secondary
        };
        self.label(text_slot, &label, TEXT_10.medium(), ink, Align::Start);
    }

    fn history_buttons(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        actions: &mut Vec<TransportAction>,
    ) {
        let theme = self.theme().clone();
        let undo = cursor.take(SMALL, SMALL);
        cursor.gap(SPACE_1);
        let redo = cursor.take(SMALL, SMALL);
        let capsule = Rect::new(
            undo.x - 3.0,
            undo.y - 3.0,
            redo.right() - undo.x + 6.0,
            SMALL + 6.0,
        );
        draw_capsule_well(self.scene(), capsule, 9.0, &theme);
        if self
            .capsule_icon_button(UNDO, undo, Icon::Undo, view.can_undo, None, None)
            .clicked
        {
            actions.push(TransportAction::Undo);
        }
        if self
            .capsule_icon_button(REDO, redo, Icon::Redo, view.can_redo, None, None)
            .clicked
        {
            actions.push(TransportAction::Redo);
        }
    }

    fn run_buttons(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        actions: &mut Vec<TransportAction>,
    ) {
        let theme = self.theme().clone();
        let p = theme.palette;
        let side = TRANSPORT_BUTTON;
        let play = cursor.take(side, side);
        cursor.gap(SPACE_1);
        let stop = cursor.take(side, side);
        cursor.gap(SPACE_1);
        let record = cursor.take(side, side);
        cursor.gap(SPACE_1);
        let repeat = cursor.take(side, side);

        let capsule = Rect::new(
            play.x - 4.0,
            play.y - 3.0,
            repeat.right() - play.x + 8.0,
            side + 6.0,
        );
        draw_capsule_well(self.scene(), capsule, 11.0, &theme);

        if self
            .capsule_icon_button(
                PLAY,
                play,
                Icon::Play,
                view.can_play,
                view.playing.then_some(p.accent_run),
                None,
            )
            .clicked
        {
            actions.push(TransportAction::PlayStop);
        }
        if self
            .capsule_icon_button(STOP, stop, Icon::Stop, view.can_play, None, None)
            .clicked
        {
            actions.push(TransportAction::Stop);
        }
        self.record_button(record, view.can_play, view.record.phase, actions);
        if self
            .capsule_icon_button(
                LOOP,
                repeat,
                Icon::Loop,
                true,
                view.looping.then_some(p.accent_selection),
                None,
            )
            .clicked
        {
            actions.push(TransportAction::ToggleLoop);
        }
    }

    fn record_button(
        &mut self,
        at: Rect,
        can_play: bool,
        phase: RecordPhase,
        actions: &mut Vec<TransportAction>,
    ) {
        let p = self.theme().palette;
        let (enabled, active_glow) = match phase {
            RecordPhase::Idle => (can_play, None),
            RecordPhase::Starting | RecordPhase::Recording => (can_play, Some(p.accent_record)),
            RecordPhase::Stopping | RecordPhase::Finalizing | RecordPhase::Discarding => {
                (false, Some(p.accent_record.with_alpha(0.45)))
            }
        };
        let idle_tint = Some(p.accent_record.with_alpha(0.90));
        if self
            .capsule_icon_button(RECORD, at, Icon::Record, enabled, active_glow, idle_tint)
            .clicked
        {
            actions.push(TransportAction::Record);
        }
    }

    fn capsule_icon_button(
        &mut self,
        id: WidgetId,
        rect: Rect,
        icon: Icon,
        enabled: bool,
        active_accent: Option<Color>,
        idle_icon_tint: Option<Color>,
    ) -> crate::Interaction {
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r = theme.radius(8.0);
        let hit = if enabled {
            self.interact(id, rect)
        } else {
            crate::Interaction::default()
        };
        let hover = if enabled {
            self.ease(
                id,
                HOVER_CHANNEL,
                if hit.hovered || hit.active { 1.0 } else { 0.0 },
                HOVER_SECONDS,
            )
        } else {
            0.0
        };
        let face = inset(rect, 1.0, 1.0);
        let icon_color = if let Some(accent) = active_accent {
            self.scene().push(Command::Shadow {
                rect: face,
                radius: r,
                blur: if dark { 12.0 } else { 8.0 },
                spread: 0.0,
                offset: Point::new(0.0, 0.0),
                color: accent.with_alpha(if dark { 0.45 } else { 0.28 }),
            });
            self.scene().push(Command::Gradient {
                rect: face,
                radius: r,
                top: accent.mix(p.highlight, 0.14),
                bottom: accent,
            });
            if face.width > r * 2.0 + 2.0 {
                self.scene().push(Command::Rect {
                    rect: Rect::new(face.x + r, face.y + 0.5, face.width - r * 2.0, 1.0),
                    radius: 0.0,
                    color: p.highlight.with_alpha(0.28),
                });
            }
            best_text_on(
                accent,
                Color::rgb(0xFF, 0xFF, 0xFF),
                Color::rgb(0x0B, 0x10, 0x17),
            )
        } else if !enabled {
            p.text_disabled
        } else {
            if hover > 0.01 {
                let bg = if hit.active {
                    p.surface_active
                } else {
                    p.surface_hover.with_alpha(hover * 0.92)
                };
                self.scene().push(Command::Rect {
                    rect: face,
                    radius: r,
                    color: bg,
                });
            }
            idle_icon_tint.unwrap_or(if hit.hovered {
                p.text_primary
            } else {
                p.text_secondary
            })
        };
        let icon_side = 14.0_f32.min(face.width - 6.0).min(face.height - 6.0);
        let icon_box = Rect::new(
            (face.center().x - icon_side * 0.5).round(),
            (face.center().y - icon_side * 0.5).round(),
            icon_side,
            icon_side,
        );
        draw_icon(self.scene(), icon, icon_box, icon_color);
        hit
    }

    fn recording_chip(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        actions: &mut Vec<TransportAction>,
    ) {
        let theme = self.theme().clone();
        let p = theme.palette;
        let well = cursor.take(CHIP_WIDTH, TRANSPORT_BUTTON);
        let r = theme.radius(9.0);
        self.scene().push(Command::Rect {
            rect: well,
            radius: r,
            color: p
                .accent_record
                .with_alpha(if theme.is_dark() { 0.18 } else { 0.12 }),
        });
        self.scene().push(Command::Outline {
            rect: well,
            radius: r,
            width: 1.0,
            color: p.accent_record.with_alpha(0.55),
        });
        let (dot, text) = split_left(inset(well, SPACE_2, 0.0), CHIP_DOT_SLOT);
        self.scene().push(Command::Circle {
            center: dot.center(),
            radius: CHIP_DOT_RADIUS,
            color: p.accent_record,
        });
        let style = if view.record.phase == RecordPhase::Recording {
            TEXT_13.mono().medium().tabular()
        } else {
            TEXT_12
        };
        self.label(
            text,
            view.record.chip_text(),
            style,
            p.text_primary,
            Align::Start,
        );
        cursor.gap(SPACE_1);
        let discard = cursor.take(DISCARD_WIDTH, SMALL);
        let enabled = view.record.phase != RecordPhase::Discarding;
        if self
            .action_button(DISCARD, discard, "Discard", ButtonKind::Plain, enabled)
            .clicked
        {
            actions.push(TransportAction::DiscardRecording);
        }
    }

    fn position_readout(&mut self, cursor: &mut Cursor, view: &TransportView) {
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let well = cursor.take(POSITION_WIDTH, TRANSPORT_BUTTON);
        let r = theme.radius(9.0);
        self.scene().push(Command::Rect {
            rect: well,
            radius: r,
            color: if dark {
                p.shell_inset
            } else {
                p.surface_canvas
            },
        });
        self.scene().push(Command::Outline {
            rect: well,
            radius: r,
            width: 1.0,
            color: p.border_subtle.with_alpha(if dark { 0.65 } else { 0.85 }),
        });
        if well.width > r * 2.0 + 4.0 {
            self.scene().push(Command::Rect {
                rect: Rect::new(well.x + r, well.bottom() - 1.0, well.width - r * 2.0, 1.0),
                radius: 0.0,
                color: p.highlight.with_alpha(if dark { 0.08 } else { 0.70 }),
            });
        }
        let dot_color = if view.record.phase == RecordPhase::Recording {
            p.accent_record
        } else if view.playing {
            p.accent_run
        } else {
            p.text_disabled.with_alpha(0.65)
        };
        self.scene().push(Command::Circle {
            center: Point::new(well.x + 11.0, well.center().y),
            radius: 3.0,
            color: dot_color,
        });
        self.label(
            Rect::new(
                well.x + 18.0,
                well.y,
                (well.width - 26.0).max(0.0),
                well.height,
            ),
            view.position,
            TEXT_18.mono().medium().tabular(),
            p.text_primary,
            Align::Center,
        );
    }

    fn tempo_field(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        state: &mut TransportState,
        actions: &mut Vec<TransportAction>,
    ) {
        let field = cursor.take(TEMPO_FIELD, SMALL);
        let unit = cursor.take(TEMPO_UNIT, SMALL);
        let generation = view.project_generation;
        if state.tempo_held.is_some_and(|held| held != generation) {
            self.release_tempo(state);
        }
        if state.tempo_held.is_none()
            && !self.has_focus(TEMPO)
            && state.tempo.edit.text() != view.tempo
        {
            state.tempo.edit.set_text(view.tempo);
        }
        let reply = self.text_field(TEMPO, field, &mut state.tempo);
        if reply.submitted {
            actions.push(TransportAction::SetTempo {
                text: state.tempo.edit.text().to_owned(),
                project_generation: state.tempo_held.unwrap_or(generation),
            });
            self.blur();
            state.tempo_held = None;
        } else if reply.cancelled {
            state.tempo.edit.set_text(view.tempo);
            self.blur();
            state.tempo_held = None;
        } else if reply.focused {
            state.tempo_held = state.tempo_held.or(Some(generation));
        } else if let Some(held) = state.tempo_held.take() {
            let typed = state.tempo.edit.text().to_owned();
            if typed != view.tempo {
                actions.push(TransportAction::SetTempo {
                    text: typed,
                    project_generation: held,
                });
            }
        }
        let muted = self.theme().palette.text_muted;
        self.label(
            inset(unit, SPACE_1, 0.0),
            "BPM",
            TEXT_12,
            muted,
            Align::Start,
        );
    }

    fn release_tempo(&mut self, state: &mut TransportState) {
        state.tempo_held = None;
        if self.has_focus(TEMPO) {
            self.blur();
        }
    }

    fn signature_field(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        state: &mut TransportState,
        actions: &mut Vec<TransportAction>,
    ) {
        let field = cursor.take(SIGNATURE_FIELD, SMALL);
        if !view.signature_editable {
            self.release_signature(state);
            let ink = self.theme().palette.text_secondary;
            self.label(
                inset(field, SPACE_2, 0.0),
                view.signature,
                TEXT_13,
                ink,
                Align::Start,
            );
            return;
        }
        let generation = view.project_generation;
        if state.signature_held.is_some_and(|held| held != generation) {
            self.release_signature(state);
        }
        if state.signature_held.is_none()
            && !self.has_focus(SIGNATURE)
            && state.signature.edit.text() != view.signature
        {
            state.signature.edit.set_text(view.signature);
        }
        let reply = self.text_field(SIGNATURE, field, &mut state.signature);
        if reply.submitted {
            actions.push(TransportAction::SetSignature {
                text: state.signature.edit.text().to_owned(),
                project_generation: state.signature_held.unwrap_or(generation),
            });
            self.blur();
            state.signature_held = None;
        } else if reply.cancelled {
            state.signature.edit.set_text(view.signature);
            self.blur();
            state.signature_held = None;
        } else if reply.focused {
            state.signature_held = state.signature_held.or(Some(generation));
        } else if let Some(held) = state.signature_held.take() {
            let typed = state.signature.edit.text().to_owned();
            if typed != view.signature {
                actions.push(TransportAction::SetSignature {
                    text: typed,
                    project_generation: held,
                });
            }
        }
    }

    fn release_signature(&mut self, state: &mut TransportState) {
        state.signature_held = None;
        if self.has_focus(SIGNATURE) {
            self.blur();
        }
    }

    fn grid_group(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        actions: &mut Vec<TransportAction>,
    ) {
        let theme = self.theme().clone();
        let finer = cursor.take(SMALL, SMALL);
        let text = cursor.take(GRID_TEXT_WIDTH, SMALL);
        let coarser = cursor.take(SMALL, SMALL);
        let capsule = Rect::new(
            finer.x - 3.0,
            finer.y - 3.0,
            coarser.right() - finer.x + 6.0,
            SMALL + 6.0,
        );
        draw_capsule_well(self.scene(), capsule, 9.0, &theme);

        if self
            .capsule_icon_button(GRID_FINER, finer, Icon::ChevronLeft, true, None, None)
            .clicked
        {
            actions.push(TransportAction::GridFiner);
        }
        if self
            .capsule_icon_button(GRID_COARSER, coarser, Icon::ChevronRight, true, None, None)
            .clicked
        {
            actions.push(TransportAction::GridCoarser);
        }
        let hit = self.interact(GRID_TEXT, text);
        if hit.clicked {
            actions.push(TransportAction::ToggleAdaptiveGrid);
        }
        let p = theme.palette;
        if hit.hovered {
            self.scene().push(Command::Rect {
                rect: inset(text, 1.0, 1.0),
                radius: theme.radius(RADIUS_CONTROL),
                color: p.surface_hover,
            });
        }
        let label = if view.grid_auto {
            format!("Auto {}", view.grid)
        } else {
            view.grid.to_owned()
        };
        let ink = if view.grid_auto {
            p.text_secondary
        } else {
            p.text_primary
        };
        self.label(
            inset(text, SPACE_1, 0.0),
            &label,
            TEXT_12.medium(),
            ink,
            Align::Center,
        );
    }

    fn transport_level_meter(&mut self, strip: Rect, inner: Rect, view: &TransportView) {
        let Some(levels) = view.level_db else {
            return;
        };
        let theme = self.theme().clone();
        let p = theme.palette;
        let (right, _) = split_right(inner, METER_WIDTH + READOUT_WIDTH);
        let well_h = (SMALL + 2.0)
            .min(strip.height - 6.0)
            .max(METER_HEIGHT + 6.0);
        let well = Rect::new(
            right.x - 6.0,
            (strip.y + (strip.height - well_h) * 0.5).round(),
            right.width + 10.0,
            well_h,
        );
        draw_capsule_well(self.scene(), well, 8.0, &theme);

        let (bars, readout) = split_left(right, METER_WIDTH);
        let bars = Rect::new(
            bars.x,
            (strip.y + (strip.height - METER_HEIGHT) / 2.0).round(),
            bars.width,
            METER_HEIGHT,
        );
        self.hmeter(bars, levels);
        let peak = levels[0].max(levels[1]);
        let (text, ink) = if peak.is_nan() || peak <= -60.0 {
            ("-inf".to_owned(), p.text_muted)
        } else if peak > 0.0 {
            (format!("{peak:+.1}"), p.accent_record)
        } else {
            (format!("{peak:.1}"), p.accent_run.mix(p.text_primary, 0.45))
        };
        self.label(
            inset(readout, SPACE_2, 0.0),
            &text,
            TEXT_10.mono().tabular(),
            ink,
            Align::End,
        );
    }
}
