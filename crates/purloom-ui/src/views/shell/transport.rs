use purloom_gfx::{Command, Rect};

use crate::layout::{inset, split_left, split_right, tidy};
use crate::theme::{
    SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_12, TEXT_13, TEXT_18, TRANSPORT_BUTTON,
};
use crate::{Align, ButtonKind, Icon, Material, TextField, Ui, WidgetId};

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

impl Ui {
    pub fn transport_bar(
        &mut self,
        rect: Rect,
        view: &TransportView,
        state: &mut TransportState,
    ) -> Vec<TransportAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        let p = self.theme().palette;
        let scene = self.scene();
        for (spread, alpha) in [(3.0, 0.05), (2.0, 0.06), (1.0, 0.08)] {
            scene.push(Command::Rect {
                rect: Rect::new(rect.x, rect.bottom(), rect.width, spread),
                radius: 0.0,
                color: p.shadow.with_alpha(alpha),
            });
        }
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_raised,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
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
            if self.toggle(SNAP, at, "Snap", view.snap).clicked {
                actions.push(TransportAction::ToggleSnap);
            }
        }
        if plan.follow {
            cursor.gap(SPACE_2);
            let at = cursor.take(FOLLOW_WIDTH, SMALL);
            if self.toggle(FOLLOW, at, "Follow", view.follow).clicked {
                actions.push(TransportAction::ToggleFollow);
            }
        }
        if plan.auto_write {
            cursor.gap(SPACE_2);
            let at = cursor.take(AUTO_WRITE_WIDTH, SMALL);
            let label = format!("Auto:{}", view.auto_write_mode);
            let writing = matches!(view.auto_write_mode, "Touch" | "Latch" | "Write");
            let kind = if writing {
                ButtonKind::Selected
            } else {
                ButtonKind::Plain
            };
            if self
                .action_button(AUTO_WRITE, at, &label, kind, true)
                .clicked
            {
                actions.push(TransportAction::CycleAutoWriteMode);
            }
        }
        if plan.take_loop {
            cursor.gap(SPACE_1);
            let at = cursor.take(TAKE_LOOP_WIDTH, SMALL);
            if self
                .toggle(TAKE_LOOP, at, "Takes", view.take_lane_loop_recording)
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

    fn history_buttons(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        actions: &mut Vec<TransportAction>,
    ) {
        let undo = cursor.take(SMALL, SMALL);
        cursor.gap(SPACE_1);
        let redo = cursor.take(SMALL, SMALL);
        if view.can_undo {
            if self.icon_button(UNDO, undo, Icon::Undo).clicked {
                actions.push(TransportAction::Undo);
            }
        } else {
            self.icon_disabled(undo, Icon::Undo);
        }
        if view.can_redo {
            if self.icon_button(REDO, redo, Icon::Redo).clicked {
                actions.push(TransportAction::Redo);
            }
        } else {
            self.icon_disabled(redo, Icon::Redo);
        }
    }

    fn run_buttons(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        actions: &mut Vec<TransportAction>,
    ) {
        let side = TRANSPORT_BUTTON;
        let play = cursor.take(side, side);
        cursor.gap(SPACE_1);
        let stop = cursor.take(side, side);
        cursor.gap(SPACE_1);
        let record = cursor.take(side, side);
        cursor.gap(SPACE_1);
        let repeat = cursor.take(side, side);
        if view.can_play {
            if self
                .icon_toggle(PLAY, play, Icon::Play, view.playing)
                .clicked
            {
                actions.push(TransportAction::PlayStop);
            }
            if self.icon_button(STOP, stop, Icon::Stop).clicked {
                actions.push(TransportAction::Stop);
            }
            self.record_button(record, view.record.phase, actions);
        } else {
            self.icon_disabled(play, Icon::Play);
            self.icon_disabled(stop, Icon::Stop);
            self.icon_disabled(record, Icon::Record);
        }
        if self
            .icon_toggle(LOOP, repeat, Icon::Loop, view.looping)
            .clicked
        {
            actions.push(TransportAction::ToggleLoop);
        }
    }

    fn record_button(&mut self, at: Rect, phase: RecordPhase, actions: &mut Vec<TransportAction>) {
        let on = match phase {
            RecordPhase::Idle => false,
            RecordPhase::Starting | RecordPhase::Recording => true,
            RecordPhase::Stopping | RecordPhase::Finalizing | RecordPhase::Discarding => {
                self.icon_disabled(at, Icon::Record);
                return;
            }
        };
        if self.icon_toggle(RECORD, at, Icon::Record, on).clicked {
            actions.push(TransportAction::Record);
        }
    }

    fn recording_chip(
        &mut self,
        cursor: &mut Cursor,
        view: &TransportView,
        actions: &mut Vec<TransportAction>,
    ) {
        let p = self.theme().palette;
        let well = cursor.take(CHIP_WIDTH, TRANSPORT_BUTTON);
        self.panel(well, Material::Recessed);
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
        let ink = self.theme().palette.text_primary;
        let well = cursor.take(POSITION_WIDTH, TRANSPORT_BUTTON);
        self.panel(well, Material::Recessed);
        self.label(
            inset(well, SPACE_3, 0.0),
            view.position,
            TEXT_18.mono().medium().tabular(),
            ink,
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
        let finer = cursor.take(SMALL, SMALL);
        let text = cursor.take(GRID_TEXT_WIDTH, SMALL);
        let coarser = cursor.take(SMALL, SMALL);
        if self.icon_button(GRID_FINER, finer, Icon::ArrowLeft).clicked {
            actions.push(TransportAction::GridFiner);
        }
        if self
            .icon_button(GRID_COARSER, coarser, Icon::ArrowRight)
            .clicked
        {
            actions.push(TransportAction::GridCoarser);
        }
        let hit = self.interact(GRID_TEXT, text);
        if hit.clicked {
            actions.push(TransportAction::ToggleAdaptiveGrid);
        }
        let p = self.theme().palette;
        if hit.hovered {
            self.scene().push(Command::Rect {
                rect: text,
                radius: crate::theme::RADIUS_CONTROL,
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
            TEXT_13,
            ink,
            Align::Center,
        );
    }

    fn transport_level_meter(&mut self, strip: Rect, inner: Rect, view: &TransportView) {
        let Some(levels) = view.level_db else {
            return;
        };
        let p = self.theme().palette;
        let (right, _) = split_right(inner, METER_WIDTH + READOUT_WIDTH);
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
            TEXT_10.mono(),
            ink,
            Align::End,
        );
    }
}
