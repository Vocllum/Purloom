//! Press, drag, scroll, hover-hint, and key dispatch for `V2Workbench`
//! (clicks live in `shell_clicks.rs`).

use purloom_gfx::{Point, Rect, SpringSpec};
use purloom_ui_core::{
    rubber_band_clamp, springs, Key, Modifiers, PointerButton, UiEvent, WidgetId, WorkspaceMsg,
    PPQ,
};
use purloom_widgets::{
    db_to_fader_norm, fader_drag_value, fader_norm_to_db, knob_apply_wheel, knob_drag_delta,
    scrub_delta,
};

use crate::arranger::{self, ArrangerLayout};
use crate::comping::{self, CompLayout};
use crate::device_dock::{self, DockLayout};
use crate::footer;
use crate::inspector;
use crate::mixer;
use crate::peek::{self, PeekLayout};
use crate::piano_roll::{self, grid_pos_to_note, NoteDrawPreview, PianoRollLayout};
use crate::shell::{
    ActivePopover, V2Workbench, ANIM_ARR_OVERSCROLL, ANIM_PRESS, ID_PEEK_XFADE_LEN,
    ID_SPLIT_BOTTOM, ID_SPLIT_LEFT, ID_SPLIT_RIGHT, ID_TOAST_DISMISS,
};
use crate::shell::clicks::upsert_auto_point;
use crate::sidebar::{self, SidebarHits};
use crate::snapshot::{
    AutoPointVm, ControlPhase, DeviceParamVm, EditTool, ExprLaneKind, MidiNoteVm, StudioViewModel,
    TrackKindVm, V2Action, ViewMode,
};
use crate::topbar;

const MIXER_FADER_CAP_H: f32 = 10.0;
const FINE_SLIDER_MUL: f32 = 0.1;

#[derive(Clone, Debug)]
pub(crate) enum ActiveDrag {
    Clip {
        clip_id: u64,
        start_tick: f64,
        cur_tick: f64,
        duplicate: bool,
        clip_rect: Rect,
    },
    ClipDraw {
        track_id: u64,
        start_tick: f64,
        cur_len_ticks: f64,
        lane_rect: Rect,
    },
    TimelinePan {
        start_origin_tick: f64,
        start_scroll_y: f32,
    },
    MinimapScrub {
        start_tick: f64,
        start_origin_tick: f64,
    },
    AutoPoint {
        track_id: u64,
        lane: Rect,
        start_points: Vec<AutoPointVm>,
        cur_tick: f64,
        cur_val: f32,
    },
    PrAutoPoint {
        clip_id: u64,
        plot: Rect,
        clip_start_beat: f32,
        clip_beats: f32,
        start_points: Vec<AutoPointVm>,
        cur_tick: f64,
        cur_val: f32,
    },
    Knob {
        device_id: u64,
        param_id: u64,
        param_key: String,
        start_val: f32,
        cur_val: f32,
        start_readout: String,
    },
    KnobMod {
        device_id: u64,
        param_id: u64,
        param_key: String,
        knob_rect: Rect,
        start_mod: Option<f32>,
        cur_mod: f32,
    },
    Fader {
        track_id: u64,
        slot: Rect,
        grab_y: f32,
        start_db: f32,
        cur_norm: f32,
        cur_db: f32,
    },
    TrackGain {
        track_id: u64,
        slider: Rect,
        grab_x: f32,
        start_db: f32,
        cur_norm: f32,
        cur_db: f32,
    },
    TrackPan {
        track_id: u64,
        start_pan: f32,
        cur_pan: f32,
    },
    SendKnob {
        track_id: u64,
        send_idx: usize,
        send_id: u64,
        start_norm: f32,
        start_db: f32,
        cur_norm: f32,
        cur_db: f32,
    },
    Bpm {
        start_bpm: f64,
        cur_bpm: f64,
    },
    Groove {
        start_pct: u32,
        cur_pct_f: f32,
        cur_pct: u32,
    },
    PlayheadScrub {
        start_tick: f64,
        cur_tick: f64,
    },
    Ruler {
        start_tick: f64,
    },
    CompRuler {
        start_tick: f64,
        is_zoom: bool,
    },
    ClipGain {
        clip_id: u64,
        is_comp: bool,
        start_db: f32,
        cur_db: f32,
    },
    ClipTranspose {
        clip_id: u64,
        start_st: i32,
        cur_st_f: f32,
        cur_st: i32,
    },
    ClipFade {
        clip_id: u64,
        is_fade_in: bool,
        is_comp: bool,
        start_ticks: f64,
        start_ms: f32,
        cur_ticks: f64,
        cur_ms: f32,
    },
    CompXfade {
        start_ms: f32,
        cur_ms: f32,
    },
    CompSwipe {
        track_id: u64,
        lane_index: usize,
        lane_rect: Rect,
        start_x: f32,
        cur_x: f32,
    },
    NoteDraw {
        clip_id: u64,
        start_tick: i64,
        key: u8,
        cur_len_ticks: i64,
    },
    NoteEdit {
        clip_id: u64,
        note_id: u64,
        orig_start_tick: i64,
        orig_len_ticks: i64,
        orig_key: u8,
        cur_start_tick: i64,
        cur_len_ticks: i64,
        cur_key: u8,
        resize_right: bool,
    },
    NoteExpr {
        clip_id: u64,
        note_id: u64,
        lane: ExprLaneKind,
        plot: Rect,
        point_idx: Option<usize>,
        orig_vel: u8,
        cur_vel: u8,
        orig_val: f32,
        cur_val: f32,
        orig_mpe_curve: Vec<(f32, f32)>,
    },
    BrowserItem {
        item_id: u64,
        name: String,
    },
    Peek {
        peek_id: u64,
        start_offset: [f32; 2],
    },
    SplitLeft {
        start_w: f32,
    },
    SplitRight {
        start_w: f32,
    },
    SplitBottom {
        start_h: f32,
    },
}

/// Converts a snap label (`"1/16"`, `"1/8"`, `"1/4"`, `"1/1"`, etc.) into quarter-note beats.
pub(crate) fn snap_beats_from_label(label: &str) -> f32 {
    let beats = piano_roll::snap_label_to_beats(label, 4.0, 64.0);
    if beats > 0.0 {
        beats
    } else {
        0.25
    }
}

/// Converts a snap label into ticks for the current view model meter.
pub(crate) fn snap_ticks_from_label(label: &str, vm: &StudioViewModel) -> f64 {
    let bar_beats = (vm.bar_ticks() / PPQ).max(1.0) as f32;
    let beats = piano_roll::snap_label_to_beats(label, bar_beats, 64.0);
    if beats > 0.0 {
        f64::from(beats) * PPQ
    } else {
        PPQ * 0.25
    }
}

fn infer_param_unit(p: &DeviceParamVm) -> &'static str {
    let u = p.unit.trim();
    if !u.is_empty() {
        let lower = u.to_ascii_lowercase();
        if lower == "khz" {
            return "kHz";
        }
        if lower == "hz" {
            return "Hz";
        }
        if lower == "db" {
            return "dB";
        }
        if lower == "ms" {
            return "ms";
        }
        if lower == "s" || lower == "sec" {
            return "s";
        }
        if lower == "ct" || lower == "cents" {
            return "ct";
        }
        if lower == "st" || lower == "semi" {
            return "st";
        }
        if lower.contains(":1") || lower == "ratio" {
            return ":1";
        }
        if lower == "%" {
            return "%";
        }
    }

    let r = p.readout.trim();
    if r.ends_with("kHz") || r.ends_with("khz") {
        return "kHz";
    }
    if r.ends_with("Hz") || r.ends_with("hz") {
        return "Hz";
    }
    if r.ends_with("dB") || r.ends_with("db") {
        return "dB";
    }
    if r.ends_with("ms") {
        return "ms";
    }
    if r.ends_with(" s") {
        return "s";
    }
    if r.ends_with("ct") {
        return "ct";
    }
    if r.ends_with("st") {
        return "st";
    }
    if r.ends_with(":1") {
        return ":1";
    }
    if r.ends_with('%') {
        return "%";
    }

    let k = p.key.to_ascii_lowercase();
    if k.contains("cutoff") || k.contains("freq") || k.ends_with("_hz") {
        "Hz"
    } else if k.contains("gain")
        || k.contains("level")
        || k.contains("drive")
        || k.contains("threshold")
        || k.contains("makeup")
        || k.contains("knee")
        || k.contains("output")
    {
        "dB"
    } else if k.contains("attack")
        || k.contains("release")
        || k.contains("glide")
        || k.contains("predelay")
        || k.ends_with("_ms")
    {
        "ms"
    } else if k.contains("decay") || k.ends_with("_s") {
        "s"
    } else if k.contains("detune") {
        "ct"
    } else if k.contains("ratio") {
        ":1"
    } else if k == "voices" {
        "voices"
    } else {
        "%"
    }
}

/// Formats a normalized parameter value `[0.0, 1.0]` while preserving its musical unit
/// (`kHz`/`Hz`, `dB`, `ms`, `s`, `ct`, `st`, `:1`, `%`).
pub(crate) fn format_param_readout(p: &DeviceParamVm, norm: f32) -> String {
    let t = norm.clamp(0.0, 1.0);
    let unit = infer_param_unit(p);
    let has_real_range =
        p.min.is_finite() && p.max.is_finite() && p.max > p.min && (p.min != 0.0 || p.max != 1.0);

    if unit == "voices" {
        let v = if has_real_range {
            (p.min + (p.max - p.min) * t).round() as u32
        } else {
            (1.0 + t * 7.0).round() as u32
        };
        return format!("{v}");
    }

    match unit {
        "Hz" | "kHz" => {
            let hz = if has_real_range {
                let raw = if p.min > 0.0 && p.max / p.min >= 10.0 {
                    p.min * (p.max / p.min).powf(t)
                } else {
                    p.min + (p.max - p.min) * t
                };
                if unit == "kHz" && p.max <= 30.0 {
                    raw * 1000.0
                } else {
                    raw
                }
            } else {
                20.0 * (20_000.0_f32 / 20.0).powf(t)
            };
            if hz >= 1000.0 {
                format!("{:.2} kHz", hz / 1000.0)
            } else {
                format!("{hz:.0} Hz")
            }
        }
        "dB" => {
            let db = if has_real_range {
                p.min + (p.max - p.min) * t
            } else if p.bipolar {
                (t * 2.0 - 1.0) * 12.0
            } else if p.key.to_ascii_lowercase().contains("drive") {
                t * 24.0
            } else {
                fader_norm_to_db(t)
            };
            if db <= -59.5 {
                "-inf dB".to_owned()
            } else if p.bipolar || db > 0.05 {
                format!("{db:+.1} dB")
            } else {
                format!("{db:.1} dB")
            }
        }
        "ms" => {
            let ms = if has_real_range {
                p.min + (p.max - p.min) * t
            } else {
                t * t * 500.0
            };
            if ms >= 100.0 {
                format!("{ms:.0} ms")
            } else if ms >= 10.0 {
                format!("{ms:.1} ms")
            } else {
                format!("{ms:.2} ms")
            }
        }
        "s" => {
            let sec = if has_real_range {
                p.min + (p.max - p.min) * t
            } else {
                0.1 + t * 9.9
            };
            format!("{sec:.2} s")
        }
        "ct" => {
            let ct = if has_real_range {
                p.min + (p.max - p.min) * t
            } else if p.bipolar {
                (t * 2.0 - 1.0) * 50.0
            } else {
                t * 20.0
            };
            format!("{ct:+.0} ct")
        }
        "st" => {
            let st = if has_real_range {
                p.min + (p.max - p.min) * t
            } else {
                (t * 2.0 - 1.0) * 24.0
            };
            format!("{st:+.1} st")
        }
        ":1" => {
            let ratio = if has_real_range {
                p.min + (p.max - p.min) * t
            } else {
                1.0 + t * 19.0
            };
            format!("{ratio:.1}:1")
        }
        _ => {
            let pct = if has_real_range && p.max > 1.5 {
                p.min + (p.max - p.min) * t
            } else {
                t * 100.0
            };
            format!("{pct:.0}%")
        }
    }
}

fn fader_slot_for_rect(fader_rect: Rect) -> Rect {
    Rect::new(
        fader_rect.x,
        fader_rect.y + 4.0,
        fader_rect.width,
        (fader_rect.height - 8.0).max(16.0),
    )
}

fn note_expr_domain_value(note: &MidiNoteVm, lane: ExprLaneKind) -> f32 {
    match lane {
        ExprLaneKind::Velocity => f32::from(note.velocity),
        ExprLaneKind::Chance => note.chance,
        ExprLaneKind::Gain => note.gain_db,
        ExprLaneKind::Pan => note.pan,
        ExprLaneKind::Timbre => note.timbre,
        ExprLaneKind::Pressure => note.pressure,
        ExprLaneKind::Pitch => note.pitch_bend_cents,
    }
}

fn apply_note_expr_to_vm(
    note: &mut MidiNoteVm,
    lane: ExprLaneKind,
    value: f32,
    norm: f32,
    t_frac: f32,
    point_idx: Option<usize>,
) {
    match lane {
        ExprLaneKind::Velocity => {
            note.velocity = value.round().clamp(1.0, 127.0) as u8;
            return;
        }
        ExprLaneKind::Chance => note.chance = value.clamp(0.0, 1.0),
        ExprLaneKind::Gain => {
            note.gain_db = value.clamp(-piano_roll::EXPR_GAIN_MAX_DB, piano_roll::EXPR_GAIN_MAX_DB);
        }
        ExprLaneKind::Pan => note.pan = value.clamp(-1.0, 1.0),
        ExprLaneKind::Timbre => note.timbre = value.clamp(0.0, 1.0),
        ExprLaneKind::Pressure => note.pressure = value.clamp(0.0, 1.0),
        ExprLaneKind::Pitch => {
            note.pitch_bend_cents = value.clamp(
                -piano_roll::EXPR_PITCH_MAX_CENTS,
                piano_roll::EXPR_PITCH_MAX_CENTS,
            );
        }
    }
    let y_norm = norm.clamp(0.0, 1.0);
    let tf = t_frac.clamp(0.0, 1.0);
    if let Some(idx) = point_idx {
        if let Some(pt) = note.mpe_curve.get_mut(idx) {
            pt.1 = y_norm;
            return;
        }
    }
    if note.mpe_curve.is_empty() {
        note.mpe_curve = vec![(0.0, y_norm), (1.0, y_norm)];
    } else if let Some(existing) = note.mpe_curve.iter_mut().find(|p| (p.0 - tf).abs() < 0.12) {
        existing.1 = y_norm;
    } else {
        note.mpe_curve.push((tf, y_norm));
        note.mpe_curve.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
}

fn apply_optimistic_comp_swipe(
    vm: &mut StudioViewModel,
    lane_index: usize,
    r_start: f32,
    r_end: f32,
) {
    let (lo, hi) = if r_start <= r_end {
        (r_start, r_end)
    } else {
        (r_end, r_start)
    };
    if hi - lo <= 1e-4 || lane_index >= vm.comp_takes.len() {
        return;
    }
    for (idx, take) in vm.comp_takes.iter_mut().enumerate() {
        let mut trimmed = Vec::with_capacity(take.active_ranges.len() + 1);
        for &(a, b) in &take.active_ranges {
            if b <= lo + 1e-4 || a >= hi - 1e-4 {
                trimmed.push((a, b));
            } else {
                if a < lo - 1e-4 {
                    trimmed.push((a, lo));
                }
                if b > hi + 1e-4 {
                    trimmed.push((hi, b));
                }
            }
        }
        if idx == lane_index {
            trimmed.push((lo, hi));
            trimmed.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut merged: Vec<(f32, f32)> = Vec::with_capacity(trimmed.len());
            for (a, b) in trimmed {
                if let Some(last) = merged.last_mut() {
                    if a <= last.1 + 1e-3 {
                        last.1 = last.1.max(b);
                        continue;
                    }
                }
                merged.push((a, b));
            }
            take.active_ranges = merged;
        } else {
            take.active_ranges = trimmed;
        }
    }
}

impl V2Workbench {
    pub(crate) fn active_note_draw_preview(&self) -> Option<NoteDrawPreview> {
        match &self.drag {
            Some(ActiveDrag::NoteDraw {
                start_tick,
                key,
                cur_len_ticks,
                ..
            }) if self.drag_active => Some(NoteDrawPreview {
                start_tick: *start_tick,
                length_ticks: *cur_len_ticks,
                key: *key,
            }),
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch_ui_events(
        &mut self,
        events: &[UiEvent],
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        comp_l: &Option<CompLayout>,
        dock_l: &Option<DockLayout>,
        side_l: &Option<SidebarHits>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        for &ev in events {
            match ev {
                UiEvent::HoverEnter(id) => {
                    if !self.drag_active {
                        self.workspace.hover_hint = self.hover_hint_for_widget(id);
                    }
                }
                UiEvent::HoverLeave(_) => {
                    if !self.drag_active {
                        self.workspace.hover_hint = None;
                    }
                }
                UiEvent::Escape => {
                    if self.popover != ActivePopover::None {
                        self.popover = ActivePopover::None;
                    } else if self.vm.color_picker_open {
                        self.vm.color_picker_open = false;
                    } else if self.input.focus() == Some(sidebar::ID_SEARCH)
                        || self.input.focus() == Some(sidebar::ID_ASSISTANT_INPUT)
                    {
                        let mut dummy = Vec::new();
                        self.input.set_focus(None, &mut dummy);
                    } else if let Some(oid) = self.overlays.escape() {
                        self.workspace.update(WorkspaceMsg::ClosePeek(oid.0));
                    } else {
                        self.workspace.update(WorkspaceMsg::Escape);
                    }
                }
                UiEvent::Key { focus, key, mods } => {
                    self.handle_key_event(focus, key, mods, actions);
                }
                UiEvent::Click {
                    id,
                    button,
                    click_count,
                } => {
                    self.release_press_spring();
                    self.handle_click(
                        id,
                        button,
                        click_count,
                        arr_l,
                        pr_l,
                        comp_l,
                        dock_l,
                        peek_ls,
                        actions,
                    );
                    self.drag = None;
                    self.drag_active = false;
                }
                UiEvent::Press {
                    id,
                    pos,
                    button,
                    mods,
                    ..
                } => {
                    self.last_press_pos = Some(pos);
                    self.drag = None;
                    self.drag_active = false;
                    self.trigger_press_spring();
                    self.handle_press(
                        id, pos, button, mods, arr_l, pr_l, comp_l, dock_l, peek_ls, actions,
                    );
                }
                UiEvent::DragStart { .. } => {
                    self.drag_active = true;
                    self.emit_drag_phase(ControlPhase::Begin, actions);
                }
                UiEvent::DragMove {
                    pos, delta, total, ..
                } => {
                    self.handle_drag_move(pos, delta, total, arr_l, pr_l, comp_l, actions);
                }
                UiEvent::DragEnd { pos, .. } => {
                    self.release_press_spring();
                    self.finish_drag(false, Some(pos), arr_l, comp_l, dock_l, actions);
                }
                UiEvent::Cancel(_) => {
                    self.release_press_spring();
                    self.finish_drag(true, None, arr_l, comp_l, dock_l, actions);
                }
                UiEvent::Scroll { id, delta, mods } => {
                    self.handle_scroll_event(id, delta, mods, arr_l, side_l, actions);
                }
                _ => {}
            }
        }
    }

    fn trigger_press_spring(&mut self) {
        if self.workspace.reduced_motion {
            self.springs.set(ANIM_PRESS, 1.0);
        } else {
            self.springs.set(ANIM_PRESS, 0.0);
            self.springs.animate_to(ANIM_PRESS, 1.0, springs::press());
        }
    }

    fn release_press_spring(&mut self) {
        if self.workspace.reduced_motion {
            self.springs.set(ANIM_PRESS, 0.0);
        } else if self.springs.get(ANIM_PRESS).is_some() {
            self.springs.animate_to(ANIM_PRESS, 0.0, springs::press());
        }
    }

    fn delete_selected_notes(&mut self, actions: &mut Vec<V2Action>) -> bool {
        let cid = self.vm.selected_clip_id;
        let mut removed: Vec<u64> = self
            .vm
            .midi_notes
            .iter()
            .filter(|n| n.selected)
            .map(|n| n.id)
            .collect();
        removed.sort_unstable();
        removed.dedup();
        if removed.is_empty() {
            return false;
        }
        self.vm.midi_notes.retain(|n| !n.selected);
        actions.reserve(removed.len());
        for note_id in removed {
            actions.push(V2Action::RemoveNote {
                clip_id: cid,
                note_id,
            });
        }
        true
    }

    fn handle_key_event(
        &mut self,
        focus: Option<WidgetId>,
        key: Key,
        mods: Modifiers,
        actions: &mut Vec<V2Action>,
    ) {
        if mods.ctrl || mods.meta {
            match key {
                Key::Char('n' | 'N' | '\u{0e}') if !mods.shift => {
                    actions.push(V2Action::NewProject { folder: None });
                    return;
                }
                Key::Char('o' | 'O' | '\u{0f}') if !mods.shift => {
                    actions.push(V2Action::OpenProject { folder: None });
                    return;
                }
                Key::Char('s' | 'S' | '\u{13}') => {
                    if mods.shift {
                        actions.push(V2Action::SaveAs { folder: None });
                    } else {
                        actions.push(V2Action::Save);
                    }
                    return;
                }
                Key::Char('z' | 'Z' | '\u{1a}') => {
                    if mods.shift {
                        actions.push(V2Action::Redo);
                    } else {
                        actions.push(V2Action::Undo);
                    }
                    return;
                }
                Key::Char('y' | 'Y' | '\u{19}') => {
                    actions.push(V2Action::Redo);
                    return;
                }
                _ => {}
            }
        }

        if focus == Some(sidebar::ID_SEARCH) && !mods.ctrl && !mods.alt && !mods.meta {
            match key {
                Key::Delete | Key::Char('\u{8}') => {
                    if self.vm.browser_query.pop().is_some() {
                        self.vm.browser_scroll_y = 0.0;
                        actions.push(V2Action::SetBrowserQuery(self.vm.browser_query.clone()));
                    }
                }
                Key::Space => {
                    self.vm.browser_query.push(' ');
                    self.vm.browser_scroll_y = 0.0;
                    actions.push(V2Action::SetBrowserQuery(self.vm.browser_query.clone()));
                }
                Key::Char(c) if !c.is_control() => {
                    self.vm.browser_query.push(c);
                    self.vm.browser_scroll_y = 0.0;
                    actions.push(V2Action::SetBrowserQuery(self.vm.browser_query.clone()));
                }
                Key::Enter => {
                    if let Some(item) = self.vm.browser_items.iter().find(|i| i.selected) {
                        actions.push(V2Action::TriggerBrowserItem(item.id));
                    }
                }
                _ => {}
            }
            return;
        }

        if focus == Some(sidebar::ID_ASSISTANT_INPUT) && !mods.ctrl && !mods.alt && !mods.meta {
            match key {
                Key::Delete | Key::Char('\u{8}') => {
                    self.vm.assistant_prompt.pop();
                }
                Key::Space => {
                    self.vm.assistant_prompt.push(' ');
                }
                Key::Char(c) if !c.is_control() => {
                    self.vm.assistant_prompt.push(c);
                }
                Key::Enter => {
                    let prompt = self.vm.assistant_prompt.trim().to_owned();
                    if !prompt.is_empty() {
                        actions.push(V2Action::RunAssistantPrompt(prompt));
                    }
                }
                _ => {}
            }
            return;
        }

        match key {
            Key::Space => {
                self.vm.playing = !self.vm.playing;
                actions.push(V2Action::TogglePlay);
            }
            Key::Delete => {
                if self.vm.view_mode == ViewMode::Edit && self.delete_selected_notes(actions) {
                    return;
                }
                let track_focused = focus.is_some_and(|fid| {
                    self.vm.tracks.iter().any(|t| {
                        fid == arranger::ID_TRACK_BASE.child(t.id)
                            || fid == mixer::ID_MIX_STRIP_BASE.child(t.id)
                    })
                });
                if track_focused {
                    actions.push(V2Action::DeleteSelectedTrack);
                } else if self.vm.selected_clip_id != 0 {
                    actions.push(V2Action::DeleteSelectedClip);
                } else if self.vm.selected_track_id != 0 {
                    actions.push(V2Action::DeleteSelectedTrack);
                }
            }
            Key::Enter => {
                if let Some(item) = self.vm.browser_items.iter().find(|i| {
                    focus == Some(sidebar::ID_ITEM_BASE.child(i.id)) || i.selected
                }) {
                    actions.push(V2Action::TriggerBrowserItem(item.id));
                }
            }
            Key::Char('1') => self.switch_mode(ViewMode::Arrange, actions),
            Key::Char('2') => self.switch_mode(ViewMode::Mix, actions),
            Key::Char('3') => self.switch_mode(ViewMode::Edit, actions),
            Key::Char('4') => self.switch_mode(ViewMode::Comp, actions),
            Key::Char('t') | Key::Char('T') => {
                if self.workspace.update(WorkspaceMsg::CycleTheme) {
                    let next = self.workspace.theme;
                    self.begin_theme_transition(next);
                    actions.push(V2Action::SetTheme(next));
                }
            }
            _ => {}
        }
    }

    fn emit_drag_phase(&self, phase: ControlPhase, actions: &mut Vec<V2Action>) {
        match &self.drag {
            Some(ActiveDrag::Bpm { cur_bpm, .. }) => actions.push(V2Action::SetBpm {
                bpm: *cur_bpm,
                phase,
            }),
            Some(ActiveDrag::Groove { cur_pct, .. }) => actions.push(V2Action::SetGroovePct {
                pct: *cur_pct,
                phase,
            }),
            Some(ActiveDrag::Clip {
                clip_id,
                cur_tick,
                duplicate: false,
                ..
            }) => actions.push(V2Action::MoveClip {
                clip_id: *clip_id,
                start_tick: *cur_tick,
                phase,
            }),
            Some(ActiveDrag::AutoPoint {
                track_id,
                cur_tick,
                cur_val,
                ..
            }) => actions.push(V2Action::SetTrackAutoPoint {
                track_id: *track_id,
                tick: *cur_tick,
                value: *cur_val,
                phase,
            }),
            Some(ActiveDrag::PrAutoPoint {
                clip_id,
                cur_tick,
                cur_val,
                ..
            }) => actions.push(V2Action::SetPianoRollAutoPoint {
                clip_id: *clip_id,
                tick: *cur_tick,
                value: *cur_val,
                phase,
            }),
            Some(ActiveDrag::Knob {
                device_id,
                param_id,
                param_key,
                cur_val,
                ..
            }) => actions.push(V2Action::SetDeviceParam {
                device_id: *device_id,
                param_id: *param_id,
                param_key: param_key.clone(),
                value: *cur_val,
                phase,
            }),
            Some(ActiveDrag::KnobMod {
                device_id,
                param_id,
                param_key,
                cur_mod,
                ..
            }) => actions.push(V2Action::SetDeviceParamModRange {
                device_id: *device_id,
                param_id: *param_id,
                param_key: param_key.clone(),
                mod_range: (cur_mod.abs() >= 0.01).then_some(*cur_mod),
                phase,
            }),
            Some(ActiveDrag::Fader {
                track_id, cur_db, ..
            })
            | Some(ActiveDrag::TrackGain {
                track_id, cur_db, ..
            }) => actions.push(V2Action::SetTrackGainDb {
                track_id: *track_id,
                db: *cur_db,
                phase,
            }),
            Some(ActiveDrag::TrackPan {
                track_id, cur_pan, ..
            }) => actions.push(V2Action::SetTrackPan {
                track_id: *track_id,
                pan: *cur_pan,
                phase,
            }),
            Some(ActiveDrag::SendKnob {
                track_id,
                send_idx,
                cur_db,
                ..
            }) => actions.push(V2Action::SetSendGainDb {
                track_id: *track_id,
                send_idx: *send_idx,
                db: *cur_db,
                phase,
            }),
            Some(ActiveDrag::ClipGain {
                clip_id,
                is_comp,
                cur_db,
                ..
            }) => {
                if *is_comp {
                    let (fi, fo) = self
                        .vm
                        .clips
                        .iter()
                        .find(|c| c.id == *clip_id)
                        .map_or((0.0, 0.0), |c| (c.fade_in_ticks, c.fade_out_ticks));
                    actions.push(V2Action::SetCompClipFades {
                        clip_id: *clip_id,
                        gain_db: *cur_db,
                        fade_in_ticks: fi,
                        fade_out_ticks: fo,
                        phase,
                    });
                } else {
                    actions.push(V2Action::SetClipProperties {
                        clip_id: *clip_id,
                        start_tick: None,
                        length_ticks: None,
                        source_offset_ticks: None,
                        loop_enabled: None,
                        loop_bars: None,
                        gain_db: Some(*cur_db),
                        transpose: None,
                        phase,
                    });
                }
            }
            Some(ActiveDrag::ClipTranspose {
                clip_id, cur_st, ..
            }) => actions.push(V2Action::SetClipProperties {
                clip_id: *clip_id,
                start_tick: None,
                length_ticks: None,
                source_offset_ticks: None,
                loop_enabled: None,
                loop_bars: None,
                gain_db: None,
                transpose: Some(*cur_st),
                phase,
            }),
            Some(ActiveDrag::ClipFade {
                clip_id,
                is_fade_in,
                cur_ticks,
                ..
            }) => {
                let (gain_db, fi, fo) = self
                    .vm
                    .clips
                    .iter()
                    .find(|c| c.id == *clip_id)
                    .map_or((self.vm.comp_clip_gain_db, 0.0, 0.0), |c| {
                        (c.gain_db, c.fade_in_ticks, c.fade_out_ticks)
                    });
                actions.push(V2Action::SetCompClipFades {
                    clip_id: *clip_id,
                    gain_db,
                    fade_in_ticks: if *is_fade_in { *cur_ticks } else { fi },
                    fade_out_ticks: if *is_fade_in { fo } else { *cur_ticks },
                    phase,
                });
            }
            Some(ActiveDrag::NoteEdit {
                clip_id,
                note_id,
                cur_start_tick,
                cur_len_ticks,
                cur_key,
                ..
            }) => actions.push(V2Action::EditNote {
                clip_id: *clip_id,
                note_id: *note_id,
                start_tick: *cur_start_tick,
                length_ticks: *cur_len_ticks,
                key: *cur_key,
                phase,
            }),
            Some(ActiveDrag::NoteExpr {
                clip_id,
                note_id,
                lane,
                cur_vel,
                cur_val,
                ..
            }) => {
                if *lane == ExprLaneKind::Velocity {
                    actions.push(V2Action::SetNoteVelocity {
                        clip_id: *clip_id,
                        note_id: *note_id,
                        velocity: *cur_vel,
                        phase,
                    });
                } else {
                    actions.push(V2Action::SetNoteExpression {
                        clip_id: *clip_id,
                        note_id: *note_id,
                        lane: *lane,
                        value: *cur_val,
                        phase,
                    });
                }
            }
            _ => {}
        }
    }

    fn revert_canceled_drag(&mut self, drag: ActiveDrag, actions: &mut Vec<V2Action>) {
        match drag {
            ActiveDrag::Bpm { start_bpm, .. } => {
                self.vm.bpm = start_bpm;
                actions.push(V2Action::SetBpm {
                    bpm: start_bpm,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::Groove { start_pct, .. } => {
                self.vm.groove_pct = start_pct;
                actions.push(V2Action::SetGroovePct {
                    pct: start_pct,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::PlayheadScrub { start_tick, .. }
            | ActiveDrag::Ruler { start_tick }
            | ActiveDrag::CompRuler { start_tick, .. } => {
                self.vm.playhead_tick = start_tick;
                actions.push(V2Action::SetPlayheadTick(start_tick));
            }
            ActiveDrag::MinimapScrub {
                start_tick,
                start_origin_tick,
            } => {
                self.vm.playhead_tick = start_tick;
                self.vm.arranger_origin_tick = start_origin_tick;
                actions.push(V2Action::SetPlayheadTick(start_tick));
            }
            ActiveDrag::TimelinePan {
                start_origin_tick,
                start_scroll_y,
            } => {
                self.vm.arranger_origin_tick = start_origin_tick;
                self.vm.arranger_overscroll_tick = 0.0;
                self.vm.arranger_scroll_y = start_scroll_y;
                self.springs.remove(ANIM_ARR_OVERSCROLL);
            }
            ActiveDrag::Clip {
                clip_id,
                start_tick,
                duplicate: false,
                ..
            } => {
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.start_tick = start_tick;
                }
                actions.push(V2Action::MoveClip {
                    clip_id,
                    start_tick,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::AutoPoint {
                track_id,
                start_points,
                ..
            } => {
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.auto_points = start_points;
                }
            }
            ActiveDrag::PrAutoPoint { start_points, .. } => {
                self.vm.piano_roll_auto = start_points;
            }
            ActiveDrag::Knob {
                device_id,
                param_id,
                param_key,
                start_val,
                start_readout,
                ..
            } => {
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.value = start_val;
                        p.readout = start_readout;
                    }
                }
                actions.push(V2Action::SetDeviceParam {
                    device_id,
                    param_id,
                    param_key,
                    value: start_val,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::KnobMod {
                device_id,
                param_id,
                param_key,
                start_mod,
                ..
            } => {
                self.frame_mod_ring = None;
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.mod_range = start_mod;
                    }
                }
                actions.push(V2Action::SetDeviceParamModRange {
                    device_id,
                    param_id,
                    param_key,
                    mod_range: start_mod,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::Fader {
                track_id, start_db, ..
            }
            | ActiveDrag::TrackGain {
                track_id, start_db, ..
            } => {
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = start_db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id,
                    db: start_db,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::TrackPan {
                track_id,
                start_pan,
                ..
            } => {
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.pan = start_pan;
                }
                actions.push(V2Action::SetTrackPan {
                    track_id,
                    pan: start_pan,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::SendKnob {
                track_id,
                send_idx,
                send_id,
                start_norm,
                start_db,
                ..
            } => {
                if send_id != 0 {
                    if let Some(s) = self.vm.sends.iter_mut().find(|s| s.id == send_id) {
                        s.norm = start_norm;
                        s.db = start_db;
                    }
                }
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    if send_idx == 0 {
                        t.fx_send = start_norm;
                    } else if send_idx == 1 {
                        t.room_send = start_norm;
                    }
                }
                actions.push(V2Action::SetSendGainDb {
                    track_id,
                    send_idx,
                    db: start_db,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::ClipGain {
                clip_id,
                is_comp,
                start_db,
                ..
            } => {
                if is_comp {
                    self.vm.comp_clip_gain_db = start_db;
                }
                let (fi, fo) = if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.gain_db = start_db;
                    (c.fade_in_ticks, c.fade_out_ticks)
                } else {
                    (0.0, 0.0)
                };
                if is_comp {
                    actions.push(V2Action::SetCompClipFades {
                        clip_id,
                        gain_db: start_db,
                        fade_in_ticks: fi,
                        fade_out_ticks: fo,
                        phase: ControlPhase::Update,
                    });
                } else {
                    actions.push(V2Action::SetClipProperties {
                        clip_id,
                        start_tick: None,
                        length_ticks: None,
                        source_offset_ticks: None,
                        loop_enabled: None,
                        loop_bars: None,
                        gain_db: Some(start_db),
                        transpose: None,
                        phase: ControlPhase::Update,
                    });
                }
            }
            ActiveDrag::ClipTranspose {
                clip_id, start_st, ..
            } => {
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.transpose = start_st;
                }
                actions.push(V2Action::SetClipProperties {
                    clip_id,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: None,
                    loop_bars: None,
                    gain_db: None,
                    transpose: Some(start_st),
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::ClipFade {
                clip_id,
                is_fade_in,
                is_comp,
                start_ticks,
                start_ms,
                ..
            } => {
                if is_comp {
                    if is_fade_in {
                        self.vm.comp_fade_in_ms = start_ms;
                    } else {
                        self.vm.comp_fade_out_ms = start_ms;
                    }
                }
                let (gain_db, fi, fo) =
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                        if is_fade_in {
                            c.fade_in_ticks = start_ticks;
                        } else {
                            c.fade_out_ticks = start_ticks;
                        }
                        (c.gain_db, c.fade_in_ticks, c.fade_out_ticks)
                    } else {
                        (self.vm.comp_clip_gain_db, 0.0, 0.0)
                    };
                actions.push(V2Action::SetCompClipFades {
                    clip_id,
                    gain_db,
                    fade_in_ticks: fi,
                    fade_out_ticks: fo,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::CompXfade { start_ms, .. } => {
                self.vm.comp_crossfade_ms = start_ms;
                self.emit_comp_settings(actions);
            }
            ActiveDrag::NoteEdit {
                clip_id,
                note_id,
                orig_start_tick,
                orig_len_ticks,
                orig_key,
                ..
            } => {
                if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) {
                    n.start_beat = (orig_start_tick as f64 / PPQ) as f32;
                    n.len_beats = (orig_len_ticks as f64 / PPQ) as f32;
                    n.pitch = i32::from(orig_key);
                }
                actions.push(V2Action::EditNote {
                    clip_id,
                    note_id,
                    start_tick: orig_start_tick,
                    length_ticks: orig_len_ticks,
                    key: orig_key,
                    phase: ControlPhase::Update,
                });
            }
            ActiveDrag::NoteExpr {
                clip_id,
                note_id,
                lane,
                orig_vel,
                orig_val,
                orig_mpe_curve,
                ..
            } => {
                if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) {
                    n.velocity = orig_vel;
                    n.mpe_curve = orig_mpe_curve;
                    match lane {
                        ExprLaneKind::Velocity => {}
                        ExprLaneKind::Chance => n.chance = orig_val,
                        ExprLaneKind::Gain => n.gain_db = orig_val,
                        ExprLaneKind::Pan => n.pan = orig_val,
                        ExprLaneKind::Timbre => n.timbre = orig_val,
                        ExprLaneKind::Pressure => n.pressure = orig_val,
                        ExprLaneKind::Pitch => n.pitch_bend_cents = orig_val,
                    }
                }
                if lane == ExprLaneKind::Velocity {
                    actions.push(V2Action::SetNoteVelocity {
                        clip_id,
                        note_id,
                        velocity: orig_vel,
                        phase: ControlPhase::Update,
                    });
                } else {
                    actions.push(V2Action::SetNoteExpression {
                        clip_id,
                        note_id,
                        lane,
                        value: orig_val,
                        phase: ControlPhase::Update,
                    });
                }
            }
            ActiveDrag::Peek {
                peek_id,
                start_offset,
            } => {
                self.workspace
                    .update(WorkspaceMsg::MovePeek(peek_id, start_offset));
            }
            ActiveDrag::SplitLeft { start_w } => {
                self.workspace.update(WorkspaceMsg::ResizeLeft(start_w));
            }
            ActiveDrag::SplitRight { start_w } => {
                self.workspace.update(WorkspaceMsg::ResizeRight(start_w));
            }
            ActiveDrag::SplitBottom { start_h } => {
                self.workspace.update(WorkspaceMsg::ResizeBottom(start_h));
            }
            ActiveDrag::Clip {
                duplicate: true, ..
            }
            | ActiveDrag::ClipDraw { .. }
            | ActiveDrag::CompSwipe { .. }
            | ActiveDrag::NoteDraw { .. }
            | ActiveDrag::BrowserItem { .. } => {}
        }
    }

    fn finish_drag(
        &mut self,
        canceled: bool,
        end_pos: Option<Point>,
        arr_l: &Option<ArrangerLayout>,
        comp_l: &Option<CompLayout>,
        dock_l: &Option<DockLayout>,
        actions: &mut Vec<V2Action>,
    ) {
        let was_active = self.drag_active;
        let drag = self.drag.take();
        self.drag_active = false;
        self.workspace.hover_hint = None;

        let Some(drag) = drag else {
            return;
        };
        if canceled {
            self.frame_drag_ghost = None;
            self.revert_canceled_drag(drag, actions);
            return;
        }
        if !was_active {
            return;
        }
        match drag {
            ActiveDrag::NoteDraw {
                clip_id,
                start_tick,
                key,
                cur_len_ticks,
            } => {
                actions.push(V2Action::AddNote {
                    clip_id,
                    start_tick,
                    length_ticks: cur_len_ticks,
                    key,
                    velocity: 100,
                });
            }
            ActiveDrag::ClipDraw {
                track_id,
                start_tick,
                cur_len_ticks,
                ..
            } => {
                actions.push(V2Action::CreateClip {
                    track_id,
                    start_tick,
                    length_ticks: cur_len_ticks.max(PPQ),
                });
            }
            ActiveDrag::Clip {
                clip_id,
                duplicate: true,
                ..
            } => {
                actions.push(V2Action::SelectClip(clip_id));
                actions.push(V2Action::DuplicateSelectedClip);
            }
            ActiveDrag::CompSwipe {
                track_id,
                lane_index,
                start_x,
                cur_x,
                ..
            } => {
                if let Some(cl) = comp_l {
                    if (cur_x - start_x).abs() >= 3.0 {
                        let t0 = comping::comp_x_to_tick(cl, start_x.min(cur_x));
                        let t1 = comping::comp_x_to_tick(cl, start_x.max(cur_x));
                        let (r0, r1) = comping::comp_ticks_to_range(&self.vm, cl, t0, t1);
                        apply_optimistic_comp_swipe(&mut self.vm, lane_index, r0, r1);
                        actions.push(V2Action::SwipeCompRange {
                            track_id,
                            lane_index,
                            start_tick: t0,
                            end_tick: t1,
                        });
                    }
                }
            }
            ActiveDrag::CompXfade { .. } => {
                self.emit_comp_settings(actions);
            }
            ActiveDrag::TimelinePan { .. } => {
                if self.vm.arranger_overscroll_tick.abs() > 0.1 {
                    let cur = self.vm.arranger_overscroll_tick as f32;
                    self.springs.set(ANIM_ARR_OVERSCROLL, cur);
                    self.springs
                        .animate_to(ANIM_ARR_OVERSCROLL, 0.0, SpringSpec::scroll_inertia());
                }
            }
            ActiveDrag::BrowserItem { item_id, .. } => {
                if let Some(pos) = end_pos {
                    if let Some(al) = arr_l {
                        if al.timeline_rect.contains(pos) {
                            let track_id = al
                                .rows
                                .iter()
                                .find(|r| {
                                    !r.is_auto_lane
                                        && pos.y >= r.lane.y
                                        && pos.y <= r.lane.bottom()
                                })
                                .map_or(self.vm.selected_track_id, |r| r.track_id);
                            let raw_tick = al.viewport.x_to_tick(pos.x).max(0.0);
                            let tick = if self.vm.arr_snap_enabled && !self.input.mods.shift {
                                let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                                al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                            } else {
                                raw_tick
                            };
                            actions.push(V2Action::InsertBrowserItemAt {
                                item_id,
                                track_id,
                                tick,
                            });
                            return;
                        }
                    }
                    if dock_l.as_ref().is_some_and(|d| d.body.contains(pos)) {
                        actions.push(V2Action::TriggerBrowserItem(item_id));
                    }
                }
            }
            other => {
                self.drag = Some(other);
                self.emit_drag_phase(ControlPhase::End, actions);
                self.drag = None;
            }
        }
    }

    fn handle_scroll_event(
        &mut self,
        id: WidgetId,
        delta: Point,
        mods: Modifiers,
        arr_l: &Option<ArrangerLayout>,
        side_l: &Option<SidebarHits>,
        actions: &mut Vec<V2Action>,
    ) {
        if id == arranger::ID_TIMELINE {
            if let Some(al) = arr_l {
                let bar = self.vm.bar_ticks().max(1.0);
                if mods.ctrl || mods.meta {
                    // Cursor-anchored horizontal zoom
                    let cursor_x = self
                        .input
                        .pointer
                        .map_or(al.timeline_rect.center().x, |p| p.x);
                    let frac = ((cursor_x - al.timeline_rect.x) / al.timeline_rect.width.max(1.0))
                        .clamp(0.0, 1.0);
                    let anchor_tick = al.viewport.x_to_tick(cursor_x).max(0.0);
                    if delta.y > 0.0 && self.vm.visible_bars > 8 {
                        self.vm.visible_bars = self.vm.visible_bars.saturating_sub(2).max(8);
                    } else if delta.y < 0.0 && self.vm.visible_bars < 48 {
                        self.vm.visible_bars = (self.vm.visible_bars + 2).min(48);
                    }
                    let new_span = f64::from(self.vm.visible_bars.max(4)) * bar;
                    self.vm.arranger_origin_tick =
                        (anchor_tick - f64::from(frac) * new_span).max(0.0);
                    self.vm.arranger_overscroll_tick = 0.0;
                    return;
                }
                if delta.x.abs() > 0.01 || mods.shift {
                    // Horizontal pan with rubber-band overscroll past tick 0
                    let wheel_px = if delta.x.abs() > 0.01 {
                        -delta.x
                    } else {
                        -delta.y * 48.0
                    };
                    let delta_ticks = f64::from(wheel_px) / al.viewport.px_per_tick.max(1e-6);
                    let raw_origin =
                        self.vm.arranger_origin_tick + self.vm.arranger_overscroll_tick + delta_ticks;
                    let span = (f64::from(self.vm.visible_bars.max(4)) * bar) as f32;
                    if raw_origin < 0.0 {
                        self.vm.arranger_origin_tick = 0.0;
                        let clamped = rubber_band_clamp(raw_origin as f32, 0.0, f32::MAX, span);
                        self.vm.arranger_overscroll_tick = f64::from(clamped);
                        self.springs.set(ANIM_ARR_OVERSCROLL, clamped);
                        self.springs
                            .animate_to(ANIM_ARR_OVERSCROLL, 0.0, SpringSpec::scroll_inertia());
                    } else {
                        self.vm.arranger_origin_tick = raw_origin;
                        self.vm.arranger_overscroll_tick = 0.0;
                        self.springs.remove(ANIM_ARR_OVERSCROLL);
                    }
                    return;
                }
            }
            if delta.y > 0.0 && self.vm.visible_bars > 8 {
                self.vm.visible_bars = self.vm.visible_bars.saturating_sub(2).max(8);
            } else if delta.y < 0.0 && self.vm.visible_bars < 48 {
                self.vm.visible_bars = (self.vm.visible_bars + 2).min(48);
            }
            return;
        }
        if id == arranger::ID_ARR_HEADER_COL {
            let max_y = (self.vm.tracks.len() as f32 * 56.0 - 120.0).max(0.0);
            self.vm.arranger_scroll_y = (self.vm.arranger_scroll_y - delta.y * 28.0).clamp(0.0, max_y);
            return;
        }
        if id == mixer::ID_MIX_SCROLL_AREA {
            let step = if delta.x.abs() > 0.01 { delta.x } else { delta.y };
            let max_x = (self.vm.tracks.len() as f32 * 96.0).max(0.0);
            self.vm.mixer_scroll_x = (self.vm.mixer_scroll_x - step * 36.0).clamp(0.0, max_x);
            return;
        }
        if id == sidebar::ID_BROWSER_LIST {
            let max_y = side_l.as_ref().map_or(0.0, |s| s.max_scroll_y);
            self.vm.browser_scroll_y =
                (self.vm.browser_scroll_y - delta.y * 32.0).clamp(0.0, max_y);
            return;
        }
        self.handle_param_wheel(id, delta.y, mods.shift, actions);
    }

    fn handle_param_wheel(
        &mut self,
        id: WidgetId,
        wheel_y: f32,
        fine: bool,
        actions: &mut Vec<V2Action>,
    ) {
        for dev in &mut self.vm.devices {
            for p in &mut dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    let next = knob_apply_wheel(p.value, wheel_y, fine);
                    p.value = next;
                    p.readout = format_param_readout(p, next);
                    actions.push(V2Action::SetDeviceParam {
                        device_id: dev.id,
                        param_id: p.id,
                        param_key: p.key.clone(),
                        value: next,
                        phase: ControlPhase::End,
                    });
                    return;
                }
            }
        }
        let step_mul = if fine { 0.1 } else { 1.0 };
        if id == topbar::ID_BPM_FIELD {
            let next = (self.vm.bpm + f64::from(wheel_y * step_mul)).clamp(40.0, 260.0);
            self.vm.bpm = next;
            actions.push(V2Action::SetBpm {
                bpm: next,
                phase: ControlPhase::End,
            });
            return;
        }
        if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
            let next = (self.vm.groove_pct as f32 + wheel_y * 5.0 * step_mul)
                .round()
                .clamp(0.0, 100.0) as u32;
            self.vm.groove_pct = next;
            actions.push(V2Action::SetGroovePct {
                pct: next,
                phase: ControlPhase::End,
            });
            return;
        }
        if id == comping::ID_COMP_SCRUB_XFADE || id == ID_PEEK_XFADE_LEN {
            self.vm.comp_crossfade_ms =
                (self.vm.comp_crossfade_ms + wheel_y * 2.0 * step_mul).clamp(0.0, 100.0);
            self.emit_comp_settings(actions);
            return;
        }
        if id == inspector::ID_INSP_CLIP_GAIN
            || id == device_dock::ID_CLIP_DOCK_GAIN
            || id == comping::ID_COMP_SCRUB_GAIN
        {
            let cid = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or(0, |c| c.id);
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                let next = (c.gain_db + wheel_y * 0.5 * step_mul).clamp(-24.0, 24.0);
                c.gain_db = next;
                if id == comping::ID_COMP_SCRUB_GAIN {
                    self.vm.comp_clip_gain_db = next;
                    actions.push(V2Action::SetCompClipFades {
                        clip_id: cid,
                        gain_db: next,
                        fade_in_ticks: c.fade_in_ticks,
                        fade_out_ticks: c.fade_out_ticks,
                        phase: ControlPhase::End,
                    });
                } else {
                    actions.push(V2Action::SetClipProperties {
                        clip_id: cid,
                        start_tick: None,
                        length_ticks: None,
                        source_offset_ticks: None,
                        loop_enabled: None,
                        loop_bars: None,
                        gain_db: Some(next),
                        transpose: None,
                        phase: ControlPhase::End,
                    });
                }
            }
            return;
        }
        if id == inspector::ID_INSP_CLIP_TRANSPOSE || id == device_dock::ID_CLIP_DOCK_TRANSPOSE {
            let cid = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or(0, |c| c.id);
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                let delta_st = if wheel_y > 0.0 { 1 } else { -1 };
                c.transpose = (c.transpose + delta_st).clamp(-24, 24);
                actions.push(V2Action::SetClipProperties {
                    clip_id: cid,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: None,
                    loop_bars: None,
                    gain_db: None,
                    transpose: Some(c.transpose),
                    phase: ControlPhase::End,
                });
            }
            return;
        }
        if id == device_dock::ID_CLIP_DOCK_FADE_IN
            || id == device_dock::ID_CLIP_DOCK_FADE_OUT
            || id == comping::ID_COMP_SCRUB_FADE_IN
            || id == comping::ID_COMP_SCRUB_FADE_OUT
        {
            let is_in =
                id == device_dock::ID_CLIP_DOCK_FADE_IN || id == comping::ID_COMP_SCRUB_FADE_IN;
            let ticks_per_ms = self.vm.bpm.max(20.0) * PPQ / 60_000.0;
            let cid = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or(0, |c| c.id);
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                let cur_ticks = if is_in {
                    c.fade_in_ticks
                } else {
                    c.fade_out_ticks
                };
                let cur_ms = (cur_ticks / ticks_per_ms.max(1e-6)) as f32;
                let next_ms = (cur_ms + wheel_y * 5.0 * step_mul).clamp(0.0, 2000.0);
                let next_ticks = f64::from(next_ms) * ticks_per_ms;
                if is_in {
                    c.fade_in_ticks = next_ticks;
                    self.vm.comp_fade_in_ms = next_ms;
                } else {
                    c.fade_out_ticks = next_ticks;
                    self.vm.comp_fade_out_ms = next_ms;
                }
                actions.push(V2Action::SetCompClipFades {
                    clip_id: cid,
                    gain_db: c.gain_db,
                    fade_in_ticks: c.fade_in_ticks,
                    fade_out_ticks: c.fade_out_ticks,
                    phase: ControlPhase::End,
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_press(
        &mut self,
        id: WidgetId,
        pos: Point,
        button: PointerButton,
        mods: Modifiers,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        comp_l: &Option<CompLayout>,
        dock_l: &Option<DockLayout>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        if id == topbar::ID_BPM_FIELD {
            self.drag = Some(ActiveDrag::Bpm {
                start_bpm: self.vm.bpm,
                cur_bpm: self.vm.bpm,
            });
            return;
        }
        if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
            self.drag = Some(ActiveDrag::Groove {
                start_pct: self.vm.groove_pct,
                cur_pct_f: self.vm.groove_pct as f32,
                cur_pct: self.vm.groove_pct,
            });
            return;
        }
        if id == topbar::ID_POS_FIELD {
            self.drag = Some(ActiveDrag::PlayheadScrub {
                start_tick: self.vm.playhead_tick,
                cur_tick: self.vm.playhead_tick,
            });
            return;
        }
        if id == arranger::ID_RULER {
            if button == PointerButton::Middle {
                self.drag = Some(ActiveDrag::TimelinePan {
                    start_origin_tick: self.vm.arranger_origin_tick,
                    start_scroll_y: self.vm.arranger_scroll_y,
                });
                return;
            }
            let start_tick = self.vm.playhead_tick;
            if let Some(al) = arr_l {
                let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
            self.drag = Some(ActiveDrag::Ruler { start_tick });
            return;
        }
        if id == arranger::ID_MINIMAP {
            let start_tick = self.vm.playhead_tick;
            let start_origin_tick = self.vm.arranger_origin_tick;
            if let Some(al) = arr_l {
                self.scrub_minimap_to(al, pos.x, actions);
            }
            self.drag = Some(ActiveDrag::MinimapScrub {
                start_tick,
                start_origin_tick,
            });
            return;
        }
        if id == arranger::ID_TIMELINE {
            if button == PointerButton::Middle {
                self.drag = Some(ActiveDrag::TimelinePan {
                    start_origin_tick: self.vm.arranger_origin_tick,
                    start_scroll_y: self.vm.arranger_scroll_y,
                });
                return;
            }
            if button == PointerButton::Primary && self.vm.edit_tool == EditTool::Draw {
                if let Some(al) = arr_l {
                    if let Some(row) = al.rows.iter().find(|r| {
                        !r.is_auto_lane
                            && pos.y >= r.lane.y
                            && pos.y <= r.lane.bottom()
                            && self
                                .vm
                                .tracks
                                .iter()
                                .find(|t| t.id == r.track_id)
                                .is_some_and(|t| t.kind != TrackKindVm::Group)
                    }) {
                        let raw_tick = al.viewport.x_to_tick(pos.x).max(0.0);
                        let start_tick = if self.vm.arr_snap_enabled && !mods.shift {
                            let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                            al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                        } else {
                            raw_tick
                        };
                        self.drag = Some(ActiveDrag::ClipDraw {
                            track_id: row.track_id,
                            start_tick,
                            cur_len_ticks: self.vm.bar_ticks(),
                            lane_rect: row.lane,
                        });
                    }
                }
                return;
            }
        }
        if id == comping::ID_COMP_RULER || id == comping::ID_COMP_ZOOM_WAVE {
            let start_tick = self.vm.playhead_tick;
            let is_zoom = id == comping::ID_COMP_ZOOM_WAVE;
            if let Some(cl) = comp_l {
                let tick = if is_zoom {
                    comping::comp_zoom_x_to_tick(cl, pos.x)
                } else {
                    comping::comp_x_to_tick(cl, pos.x)
                };
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
            self.drag = Some(ActiveDrag::CompRuler {
                start_tick,
                is_zoom,
            });
            return;
        }
        if id == inspector::ID_INSP_CLIP_GAIN
            || id == device_dock::ID_CLIP_DOCK_GAIN
            || id == comping::ID_COMP_SCRUB_GAIN
        {
            let is_comp = id == comping::ID_COMP_SCRUB_GAIN;
            let (cid, cur_db) = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or((0, self.vm.comp_clip_gain_db), |c| {
                    let db = if is_comp && self.vm.comp_clip_gain_db.abs() > 1e-4 {
                        self.vm.comp_clip_gain_db
                    } else {
                        c.gain_db
                    };
                    (c.id, db)
                });
            if cid != 0 || is_comp {
                self.drag = Some(ActiveDrag::ClipGain {
                    clip_id: cid,
                    is_comp,
                    start_db: cur_db,
                    cur_db,
                });
            }
            return;
        }
        if id == inspector::ID_INSP_CLIP_TRANSPOSE || id == device_dock::ID_CLIP_DOCK_TRANSPOSE {
            if let Some(c) = self.vm.selected_clip().or_else(|| self.vm.clips.first()) {
                self.drag = Some(ActiveDrag::ClipTranspose {
                    clip_id: c.id,
                    start_st: c.transpose,
                    cur_st_f: c.transpose as f32,
                    cur_st: c.transpose,
                });
            }
            return;
        }
        if id == device_dock::ID_CLIP_DOCK_FADE_IN
            || id == device_dock::ID_CLIP_DOCK_FADE_OUT
            || id == comping::ID_COMP_SCRUB_FADE_IN
            || id == comping::ID_COMP_SCRUB_FADE_OUT
        {
            let is_fade_in =
                id == device_dock::ID_CLIP_DOCK_FADE_IN || id == comping::ID_COMP_SCRUB_FADE_IN;
            let is_comp =
                id == comping::ID_COMP_SCRUB_FADE_IN || id == comping::ID_COMP_SCRUB_FADE_OUT;
            let ms_per_tick = 60_000.0 / (self.vm.bpm.max(20.0) * PPQ);
            let (cid, cur_ticks) = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or((0, 0.0), |c| {
                    (
                        c.id,
                        if is_fade_in {
                            c.fade_in_ticks
                        } else {
                            c.fade_out_ticks
                        },
                    )
                });
            let cur_ms = if is_comp {
                let v = if is_fade_in {
                    self.vm.comp_fade_in_ms
                } else {
                    self.vm.comp_fade_out_ms
                };
                if v > 0.0 {
                    v
                } else {
                    (cur_ticks * ms_per_tick) as f32
                }
            } else {
                (cur_ticks * ms_per_tick) as f32
            };
            self.drag = Some(ActiveDrag::ClipFade {
                clip_id: cid,
                is_fade_in,
                is_comp,
                start_ticks: cur_ticks,
                start_ms: cur_ms,
                cur_ticks,
                cur_ms,
            });
            return;
        }
        if id == comping::ID_COMP_SCRUB_XFADE || id == ID_PEEK_XFADE_LEN {
            self.drag = Some(ActiveDrag::CompXfade {
                start_ms: self.vm.comp_crossfade_ms,
                cur_ms: self.vm.comp_crossfade_ms,
            });
            return;
        }
        if id == ID_SPLIT_LEFT {
            self.drag = Some(ActiveDrag::SplitLeft {
                start_w: self.workspace.left_width,
            });
            return;
        }
        if id == ID_SPLIT_RIGHT {
            self.drag = Some(ActiveDrag::SplitRight {
                start_w: self.workspace.right_width,
            });
            return;
        }
        if id == ID_SPLIT_BOTTOM {
            self.drag = Some(ActiveDrag::SplitBottom {
                start_h: self.workspace.bottom_height,
            });
            return;
        }
        for pl in peek_ls {
            if id == peek::ID_PEEK_HEADER_BASE.child(pl.id) {
                if let Some(p) = self.workspace.peeks.iter().find(|p| p.id == pl.id) {
                    self.drag = Some(ActiveDrag::Peek {
                        peek_id: pl.id,
                        start_offset: p.offset,
                    });
                }
                return;
            }
        }
        if let Some(cl) = comp_l {
            for &(tid, lane_rect) in &cl.take_lanes {
                if id == comping::ID_COMP_TAKE_BASE.child(tid) {
                    if let Some(lane_index) = self.vm.comp_takes.iter().position(|t| t.id == tid) {
                        self.drag = Some(ActiveDrag::CompSwipe {
                            track_id: self.vm.selected_track_id,
                            lane_index,
                            lane_rect,
                            start_x: pos.x.clamp(lane_rect.x, lane_rect.right()),
                            cur_x: pos.x.clamp(lane_rect.x, lane_rect.right()),
                        });
                    }
                    return;
                }
            }
        }
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                let clip_rect = arr_l
                    .as_ref()
                    .and_then(|al| {
                        al.clip_rects
                            .iter()
                            .find(|&&(cid, _)| cid == clip.id)
                            .map(|&(_, r)| r)
                    })
                    .unwrap_or(Rect::ZERO);
                self.drag = Some(ActiveDrag::Clip {
                    clip_id: clip.id,
                    start_tick: clip.start_tick,
                    cur_tick: clip.start_tick,
                    duplicate: mods.alt,
                    clip_rect,
                });
                return;
            }
        }
        for dev in &self.vm.devices {
            for p in &dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    if mods.alt {
                        let knob_rect = self.hits.get(id).map_or(Rect::ZERO, |h| h.rect);
                        let cur_mod = p.mod_range.unwrap_or(0.0);
                        self.drag = Some(ActiveDrag::KnobMod {
                            device_id: dev.id,
                            param_id: p.id,
                            param_key: p.key.clone(),
                            knob_rect,
                            start_mod: p.mod_range,
                            cur_mod,
                        });
                    } else {
                        self.drag = Some(ActiveDrag::Knob {
                            device_id: dev.id,
                            param_id: p.id,
                            param_key: p.key.clone(),
                            start_val: p.value,
                            cur_val: p.value,
                            start_readout: p.readout.clone(),
                        });
                    }
                    return;
                }
            }
        }
        let sel_tid = self.vm.selected_track_id;
        for (send_idx, s) in self.vm.sends.iter().enumerate() {
            if id == inspector::ID_SEND_KNOB_BASE.child(s.id) {
                self.drag = Some(ActiveDrag::SendKnob {
                    track_id: sel_tid,
                    send_idx,
                    send_id: s.id,
                    start_norm: s.norm,
                    start_db: s.db,
                    cur_norm: s.norm,
                    cur_db: s.db,
                });
                return;
            }
        }
        for item in &self.vm.browser_items {
            if id == sidebar::ID_ITEM_BASE.child(item.id) {
                self.drag = Some(ActiveDrag::BrowserItem {
                    item_id: item.id,
                    name: item.name.clone(),
                });
                return;
            }
        }
        if let Some(pl) = pr_l {
            if id == piano_roll::ID_PR_GRID && self.vm.edit_tool == EditTool::Draw {
                let beat_w = (pl.grid_rect.width / pl.clip_beats.max(1.0)).max(1.0);
                let snap_b = piano_roll::snap_beats_for_vm(&self.vm, beat_w);
                let (start_tick, key) = grid_pos_to_note(pl, pos, snap_b);
                let default_len = if snap_b > 0.0 {
                    (f64::from(snap_b) * PPQ).round().max(120.0) as i64
                } else {
                    480
                };
                self.drag = Some(ActiveDrag::NoteDraw {
                    clip_id: self.vm.selected_clip_id,
                    start_tick,
                    key,
                    cur_len_ticks: default_len,
                });
                return;
            }
            for &(nid, nr) in &pl.note_rects {
                if id == piano_roll::ID_PR_NOTE_BASE.child(nid) {
                    if let Some(note) = self.vm.midi_notes.iter().find(|n| n.id == nid) {
                        let start_t = (f64::from(note.start_beat) * PPQ).round() as i64;
                        let len_t = (f64::from(note.len_beats) * PPQ).round().max(120.0) as i64;
                        let k = note.pitch.clamp(0, 127) as u8;
                        let resize_right = nr.width > 12.0 && pos.x >= nr.right() - 6.0;
                        self.drag = Some(ActiveDrag::NoteEdit {
                            clip_id: self.vm.selected_clip_id,
                            note_id: nid,
                            orig_start_tick: start_t,
                            orig_len_ticks: len_t,
                            orig_key: k,
                            cur_start_tick: start_t,
                            cur_len_ticks: len_t,
                            cur_key: k,
                            resize_right,
                        });
                        return;
                    }
                }
            }
            for &(nid, pt_idx, _) in &pl.expr_points {
                if id == piano_roll::ID_PR_EXPR_POINT_BASE.child(piano_roll::expr_point_child_id(nid, pt_idx)) {
                    if let Some(note) = self.vm.midi_notes.iter().find(|n| n.id == nid) {
                        let lane = self.vm.expr_lane;
                        let orig_val = note_expr_domain_value(note, lane);
                        self.drag = Some(ActiveDrag::NoteExpr {
                            clip_id: self.vm.selected_clip_id,
                            note_id: nid,
                            lane,
                            plot: pl.expr_plot,
                            point_idx: Some(pt_idx),
                            orig_vel: note.velocity,
                            cur_vel: note.velocity,
                            orig_val,
                            cur_val: orig_val,
                            orig_mpe_curve: note.mpe_curve.clone(),
                        });
                        return;
                    }
                }
            }
            for note in &self.vm.midi_notes {
                if id == piano_roll::ID_PR_EXPR_STEM_BASE.child(note.id) {
                    let lane = self.vm.expr_lane;
                    let orig_val = note_expr_domain_value(note, lane);
                    self.drag = Some(ActiveDrag::NoteExpr {
                        clip_id: self.vm.selected_clip_id,
                        note_id: note.id,
                        lane,
                        plot: pl.expr_plot,
                        point_idx: None,
                        orig_vel: note.velocity,
                        cur_vel: note.velocity,
                        orig_val,
                        cur_val: orig_val,
                        orig_mpe_curve: note.mpe_curve.clone(),
                    });
                    return;
                }
            }
            if id == piano_roll::ID_PR_EXPR_PLOT {
                let target_note = self
                    .vm
                    .midi_notes
                    .iter()
                    .find(|n| n.selected)
                    .or_else(|| {
                        let beat_w = (pl.expr_plot.width / pl.clip_beats.max(1.0)).max(1.0);
                        let beat = (pos.x - pl.expr_plot.x) / beat_w;
                        self.vm
                            .midi_notes
                            .iter()
                            .min_by(|a, b| (a.start_beat - beat).abs().total_cmp(&(b.start_beat - beat).abs()))
                    });
                if let Some(note) = target_note {
                    let lane = self.vm.expr_lane;
                    let orig_val = note_expr_domain_value(note, lane);
                    self.drag = Some(ActiveDrag::NoteExpr {
                        clip_id: self.vm.selected_clip_id,
                        note_id: note.id,
                        lane,
                        plot: pl.expr_plot,
                        point_idx: None,
                        orig_vel: note.velocity,
                        cur_vel: note.velocity,
                        orig_val,
                        cur_val: orig_val,
                        orig_mpe_curve: note.mpe_curve.clone(),
                    });
                    return;
                }
            }
            if id == piano_roll::ID_PR_AUTO_PLOT {
                let ap = pl.auto_plot;
                let tx = ((pos.x - ap.x) / ap.width.max(1.0)).clamp(0.0, 1.0);
                let val = ((ap.bottom() - pos.y) / ap.height.max(1.0)).clamp(0.0, 1.0);
                let tick =
                    (f64::from(pl.clip_start_beat) + f64::from(tx) * f64::from(pl.clip_beats))
                        * PPQ;
                self.drag = Some(ActiveDrag::PrAutoPoint {
                    clip_id: self.vm.selected_clip_id,
                    plot: ap,
                    clip_start_beat: pl.clip_start_beat,
                    clip_beats: pl.clip_beats,
                    start_points: self.vm.piano_roll_auto.clone(),
                    cur_tick: tick,
                    cur_val: val,
                });
                return;
            }
        }
        if let Some(al) = arr_l {
            for row in &al.rows {
                if row.is_auto_lane && id == arranger::ID_AUTO_LANE_BASE.child(row.track_id) {
                    let start_points = self
                        .vm
                        .tracks
                        .iter()
                        .find(|t| t.id == row.track_id)
                        .map_or_else(Vec::new, |t| t.auto_points.clone());
                    let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                    let pad = 8.0;
                    let usable = (row.lane.height - pad * 2.0).max(4.0);
                    let val = ((row.lane.bottom() - pad - pos.y) / usable).clamp(0.0, 1.0);
                    self.drag = Some(ActiveDrag::AutoPoint {
                        track_id: row.track_id,
                        lane: row.lane,
                        start_points,
                        cur_tick: tick,
                        cur_val: val,
                    });
                    return;
                }
                if id == arranger::ID_GAIN_BASE.child(row.track_id) {
                    if let Some(sr) = row.gain_slider {
                        let cur_db = self
                            .vm
                            .tracks
                            .iter()
                            .find(|t| t.id == row.track_id)
                            .map_or(0.0, |t| t.gain_db);
                        let cur_norm = db_to_fader_norm(cur_db);
                        let usable = sr.width.max(1.0);
                        let grab_x = pos.x - (sr.x + cur_norm * usable);
                        self.drag = Some(ActiveDrag::TrackGain {
                            track_id: row.track_id,
                            slider: sr,
                            grab_x,
                            start_db: cur_db,
                            cur_norm,
                            cur_db,
                        });
                        return;
                    }
                }
            }
        }
        if let Some(mx) = dock_l.as_ref().and_then(|d| d.mixer.as_ref()) {
            for st in &mx.strips {
                let tr_opt = self.vm.tracks.iter().find(|t| t.id == st.track_id);
                if id == mixer::ID_MIX_FADER_BASE.child(st.track_id) {
                    let cur_db = tr_opt.map_or(0.0, |t| t.gain_db);
                    let slot = fader_slot_for_rect(st.fader_rect);
                    let usable = (slot.height - MIXER_FADER_CAP_H).max(1.0);
                    let cur_norm = db_to_fader_norm(cur_db);
                    let cap_top = slot.y + (1.0 - cur_norm) * usable;
                    let grab_y = pos.y - cap_top;
                    self.drag = Some(ActiveDrag::Fader {
                        track_id: st.track_id,
                        slot,
                        grab_y,
                        start_db: cur_db,
                        cur_norm,
                        cur_db,
                    });
                    return;
                }
                if id == mixer::ID_MIX_PAN_BASE.child(st.track_id) {
                    let pan = tr_opt.map_or(0.0, |t| t.pan);
                    self.drag = Some(ActiveDrag::TrackPan {
                        track_id: st.track_id,
                        start_pan: pan,
                        cur_pan: pan,
                    });
                    return;
                }
                if id == mixer::ID_MIX_FX_BASE.child(st.track_id) {
                    let norm = tr_opt.map_or(0.0, |t| t.fx_send);
                    let db = fader_norm_to_db(norm);
                    self.drag = Some(ActiveDrag::SendKnob {
                        track_id: st.track_id,
                        send_idx: 0,
                        send_id: 0,
                        start_norm: norm,
                        start_db: db,
                        cur_norm: norm,
                        cur_db: db,
                    });
                    return;
                }
                if id == mixer::ID_MIX_ROOM_BASE.child(st.track_id) {
                    let norm = tr_opt.map_or(0.0, |t| t.room_send);
                    let db = fader_norm_to_db(norm);
                    self.drag = Some(ActiveDrag::SendKnob {
                        track_id: st.track_id,
                        send_idx: 1,
                        send_id: 0,
                        start_norm: norm,
                        start_db: db,
                        cur_norm: norm,
                        cur_db: db,
                    });
                    return;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_drag_move(
        &mut self,
        pos: Point,
        delta: Point,
        total: Point,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        comp_l: &Option<CompLayout>,
        actions: &mut Vec<V2Action>,
    ) {
        let fine = self.input.mods.shift;
        match self.drag.clone() {
            Some(ActiveDrag::Bpm { cur_bpm, .. }) => {
                let next =
                    (cur_bpm + f64::from(scrub_delta(delta.y, 1.0, fine))).clamp(40.0, 260.0);
                self.vm.bpm = next;
                self.workspace.hover_hint = Some(format!("速度  {next:.2} BPM · Shift 精调 / Esc 取消"));
                if let Some(ActiveDrag::Bpm { cur_bpm: c, .. }) = &mut self.drag {
                    *c = next;
                }
                actions.push(V2Action::SetBpm {
                    bpm: next,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::Groove { cur_pct_f, .. }) => {
                let next_f = (cur_pct_f + scrub_delta(delta.y, 2.0, fine)).clamp(0.0, 100.0);
                let next = next_f.round() as u32;
                self.vm.groove_pct = next;
                self.workspace.hover_hint = Some(format!("律动  {next}% · Shift 精调 / Esc 取消"));
                if let Some(ActiveDrag::Groove {
                    cur_pct_f: cf,
                    cur_pct: cp,
                    ..
                }) = &mut self.drag
                {
                    *cf = next_f;
                    *cp = next;
                }
                actions.push(V2Action::SetGroovePct {
                    pct: next,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::PlayheadScrub { cur_tick, .. }) => {
                let next = (cur_tick + f64::from(scrub_delta(delta.y, 1.0, fine)) * PPQ).max(0.0);
                self.vm.playhead_tick = next;
                if let Some(ActiveDrag::PlayheadScrub { cur_tick: ct, .. }) = &mut self.drag {
                    *ct = next;
                }
                actions.push(V2Action::SetPlayheadTick(next));
            }
            Some(ActiveDrag::Ruler { .. }) => {
                if let Some(al) = arr_l {
                    let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                    self.vm.playhead_tick = tick;
                    actions.push(V2Action::SetPlayheadTick(tick));
                }
            }
            Some(ActiveDrag::CompRuler { is_zoom, .. }) => {
                if let Some(cl) = comp_l {
                    let tick = if is_zoom {
                        comping::comp_zoom_x_to_tick(cl, pos.x)
                    } else {
                        comping::comp_x_to_tick(cl, pos.x)
                    };
                    self.vm.playhead_tick = tick;
                    actions.push(V2Action::SetPlayheadTick(tick));
                }
            }
            Some(ActiveDrag::MinimapScrub { .. }) => {
                if let Some(al) = arr_l {
                    self.scrub_minimap_to(al, pos.x, actions);
                }
            }
            Some(ActiveDrag::TimelinePan {
                start_origin_tick,
                start_scroll_y,
            }) => {
                if let Some(al) = arr_l {
                    let bar = self.vm.bar_ticks().max(1.0);
                    let raw_origin =
                        start_origin_tick - f64::from(total.x) / al.viewport.px_per_tick.max(1e-6);
                    let span = (f64::from(self.vm.visible_bars.max(4)) * bar) as f32;
                    if raw_origin < 0.0 {
                        self.vm.arranger_origin_tick = 0.0;
                        let clamped = rubber_band_clamp(raw_origin as f32, 0.0, f32::MAX, span);
                        self.vm.arranger_overscroll_tick = f64::from(clamped);
                        self.springs.set(ANIM_ARR_OVERSCROLL, clamped);
                    } else {
                        self.vm.arranger_origin_tick = raw_origin;
                        self.vm.arranger_overscroll_tick = 0.0;
                        self.springs.remove(ANIM_ARR_OVERSCROLL);
                    }
                    let max_y = (self.vm.tracks.len() as f32 * 56.0 - 120.0).max(0.0);
                    self.vm.arranger_scroll_y = (start_scroll_y - total.y).clamp(0.0, max_y);
                }
            }
            Some(ActiveDrag::Clip {
                clip_id,
                start_tick,
                duplicate,
                clip_rect,
                ..
            }) => {
                if let Some(al) = arr_l {
                    let raw =
                        (start_tick + f64::from(total.x) / al.viewport.px_per_tick.max(1e-6)).max(0.0);
                    let next = if self.vm.arr_snap_enabled && !fine {
                        let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                        al.viewport.snap_tick(raw, grid, None).max(0.0)
                    } else {
                        raw
                    };
                    if let Some(ActiveDrag::Clip { cur_tick, .. }) = &mut self.drag {
                        *cur_tick = next;
                    }
                    let bar_num = (next / self.vm.bar_ticks().max(1.0)) + 1.0;
                    if duplicate {
                        let dx = ((next - start_tick) * al.viewport.px_per_tick) as f32;
                        let ghost = Rect::new(
                            clip_rect.x + dx,
                            clip_rect.y,
                            clip_rect.width,
                            clip_rect.height,
                        );
                        self.frame_drag_ghost = Some(ghost);
                        self.workspace.hover_hint =
                            Some(format!("复制片段 › 小节 {bar_num:.2} · Esc 取消"));
                    } else {
                        if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                            c.start_tick = next;
                        }
                        self.workspace.hover_hint =
                            Some(format!("移动片段 › 小节 {bar_num:.2} · Shift 自由移动 / Esc 取消"));
                        actions.push(V2Action::MoveClip {
                            clip_id,
                            start_tick: next,
                            phase: ControlPhase::Update,
                        });
                    }
                }
            }
            Some(ActiveDrag::ClipDraw {
                start_tick,
                lane_rect,
                ..
            }) => {
                if let Some(al) = arr_l {
                    let raw_end = al.viewport.x_to_tick(pos.x).max(start_tick + PPQ);
                    let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                    let end_tick = if self.vm.arr_snap_enabled && !fine {
                        al.viewport.snap_tick(raw_end, grid, None).max(start_tick + grid)
                    } else {
                        raw_end
                    };
                    let len = (end_tick - start_tick).max(PPQ);
                    if let Some(ActiveDrag::ClipDraw { cur_len_ticks, .. }) = &mut self.drag {
                        *cur_len_ticks = len;
                    }
                    let x0 = al.viewport.tick_to_x(start_tick);
                    let x1 = al.viewport.tick_to_x(start_tick + len);
                    self.frame_drag_ghost = Some(Rect::new(
                        x0,
                        lane_rect.y + 3.0,
                        (x1 - x0).max(8.0),
                        (lane_rect.height - 6.0).max(8.0),
                    ));
                    self.workspace.hover_hint = Some(format!(
                        "绘制片段 › {:.2} 小节 · Esc 取消",
                        len / self.vm.bar_ticks().max(1.0)
                    ));
                }
            }
            Some(ActiveDrag::AutoPoint {
                track_id, lane, ..
            }) => {
                if let Some(al) = arr_l {
                    let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                    let pad = 8.0;
                    let usable = (lane.height - pad * 2.0).max(4.0);
                    let val = ((lane.bottom() - pad - pos.y) / usable).clamp(0.0, 1.0);
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                        upsert_auto_point(&mut tr.auto_points, tick, val);
                    }
                    if let Some(ActiveDrag::AutoPoint {
                        cur_tick, cur_val, ..
                    }) = &mut self.drag
                    {
                        *cur_tick = tick;
                        *cur_val = val;
                    }
                    self.workspace.hover_hint =
                        Some(format!("自动化  {:.0}% · Esc 取消", val * 100.0));
                    actions.push(V2Action::SetTrackAutoPoint {
                        track_id,
                        tick,
                        value: val,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::PrAutoPoint {
                clip_id,
                plot,
                clip_start_beat,
                clip_beats,
                ..
            }) => {
                let tx = ((pos.x - plot.x) / plot.width.max(1.0)).clamp(0.0, 1.0);
                let val = ((plot.bottom() - pos.y) / plot.height.max(1.0)).clamp(0.0, 1.0);
                let tick =
                    (f64::from(clip_start_beat) + f64::from(tx) * f64::from(clip_beats)) * PPQ;
                self.upsert_piano_roll_auto_point(tick, val);
                if let Some(ActiveDrag::PrAutoPoint {
                    cur_tick, cur_val, ..
                }) = &mut self.drag
                {
                    *cur_tick = tick;
                    *cur_val = val;
                }
                actions.push(V2Action::SetPianoRollAutoPoint {
                    clip_id,
                    tick,
                    value: val,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::Knob {
                device_id,
                param_id,
                param_key,
                cur_val,
                ..
            }) => {
                let next = (cur_val + knob_drag_delta(delta.y, fine)).clamp(0.0, 1.0);
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.value = next;
                        p.readout = format_param_readout(p, next);
                        self.workspace.hover_hint = Some(format!(
                            "{} › {}  {} · Shift 精调 / Esc 取消",
                            dev.name, p.label, p.readout
                        ));
                    }
                }
                if let Some(ActiveDrag::Knob { cur_val: cv, .. }) = &mut self.drag {
                    *cv = next;
                }
                actions.push(V2Action::SetDeviceParam {
                    device_id,
                    param_id,
                    param_key,
                    value: next,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::KnobMod {
                device_id,
                param_id,
                param_key,
                knob_rect,
                cur_mod,
                ..
            }) => {
                let next = (cur_mod + knob_drag_delta(delta.y, fine)).clamp(-1.0, 1.0);
                let mod_range = (next.abs() >= 0.01).then_some(next);
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.mod_range = mod_range;
                        self.workspace.hover_hint = Some(format!(
                            "{} › {} 调制深度  {:+.0}% · Esc 取消",
                            dev.name,
                            p.label,
                            next * 100.0
                        ));
                    }
                }
                self.frame_mod_ring = Some((knob_rect, next.abs().max(0.08)));
                if let Some(ActiveDrag::KnobMod { cur_mod: cm, .. }) = &mut self.drag {
                    *cm = next;
                }
                actions.push(V2Action::SetDeviceParamModRange {
                    device_id,
                    param_id,
                    param_key,
                    mod_range,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::Fader {
                track_id,
                slot,
                grab_y,
                cur_norm,
                ..
            }) => {
                let usable = (slot.height - MIXER_FADER_CAP_H).max(1.0);
                let (next_norm, next_grab_y) = if fine {
                    let nn = (cur_norm - (delta.y / usable) * FINE_SLIDER_MUL).clamp(0.0, 1.0);
                    let cap_top = slot.y + (1.0 - nn) * usable;
                    (nn, pos.y - cap_top)
                } else {
                    (fader_drag_value(slot, pos.y, grab_y, MIXER_FADER_CAP_H), grab_y)
                };
                let db = fader_norm_to_db(next_norm);
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = db;
                    self.workspace.hover_hint =
                        Some(format!("{} › 推子  {db:.1} dB · Shift 精调 / Esc 取消", t.name));
                }
                if let Some(ActiveDrag::Fader {
                    grab_y: gy,
                    cur_norm: cn,
                    cur_db: cd,
                    ..
                }) = &mut self.drag
                {
                    *gy = next_grab_y;
                    *cn = next_norm;
                    *cd = db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::TrackGain {
                track_id,
                slider,
                grab_x,
                cur_norm,
                ..
            }) => {
                let usable = slider.width.max(1.0);
                let (next_norm, next_grab_x) = if fine {
                    let nn = (cur_norm + (delta.x / usable) * FINE_SLIDER_MUL).clamp(0.0, 1.0);
                    (nn, pos.x - (slider.x + nn * usable))
                } else {
                    (((pos.x - grab_x - slider.x) / usable).clamp(0.0, 1.0), grab_x)
                };
                let db = fader_norm_to_db(next_norm);
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = db;
                    self.workspace.hover_hint =
                        Some(format!("{} › 音量  {db:.1} dB · Shift 精调 / Esc 取消", t.name));
                }
                if let Some(ActiveDrag::TrackGain {
                    grab_x: gx,
                    cur_norm: cn,
                    cur_db: cd,
                    ..
                }) = &mut self.drag
                {
                    *gx = next_grab_x;
                    *cn = next_norm;
                    *cd = db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::TrackPan {
                track_id, cur_pan, ..
            }) => {
                let pan = (cur_pan + knob_drag_delta(delta.y, fine) * 2.0).clamp(-1.0, 1.0);
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.pan = pan;
                    self.workspace.hover_hint =
                        Some(format!("{} › 声像  {pan:+.2} · Shift 精调 / Esc 取消", t.name));
                }
                if let Some(ActiveDrag::TrackPan { cur_pan: cp, .. }) = &mut self.drag {
                    *cp = pan;
                }
                actions.push(V2Action::SetTrackPan {
                    track_id,
                    pan,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::SendKnob {
                track_id,
                send_idx,
                send_id,
                cur_norm,
                ..
            }) => {
                let next = (cur_norm + knob_drag_delta(delta.y, fine)).clamp(0.0, 1.0);
                let db = fader_norm_to_db(next);
                if send_id != 0 {
                    if let Some(s) = self.vm.sends.iter_mut().find(|s| s.id == send_id) {
                        s.norm = next;
                        s.db = db;
                    }
                }
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    if send_idx == 0 {
                        t.fx_send = next;
                    } else if send_idx == 1 {
                        t.room_send = next;
                    }
                }
                self.workspace.hover_hint =
                    Some(format!("发送 {}  {db:.1} dB · Shift 精调 / Esc 取消", send_idx + 1));
                if let Some(ActiveDrag::SendKnob {
                    cur_norm: cn,
                    cur_db: cd,
                    ..
                }) = &mut self.drag
                {
                    *cn = next;
                    *cd = db;
                }
                actions.push(V2Action::SetSendGainDb {
                    track_id,
                    send_idx,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::ClipGain {
                clip_id,
                is_comp,
                cur_db,
                ..
            }) => {
                let next = (cur_db + scrub_delta(delta.y, 0.5, fine)).clamp(-24.0, 24.0);
                if is_comp {
                    self.vm.comp_clip_gain_db = next;
                }
                let (fi, fo) = if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.gain_db = next;
                    (c.fade_in_ticks, c.fade_out_ticks)
                } else {
                    (0.0, 0.0)
                };
                self.workspace.hover_hint =
                    Some(format!("片段增益  {next:+.1} dB · Shift 精调 / Esc 取消"));
                if let Some(ActiveDrag::ClipGain { cur_db: cd, .. }) = &mut self.drag {
                    *cd = next;
                }
                if is_comp {
                    actions.push(V2Action::SetCompClipFades {
                        clip_id,
                        gain_db: next,
                        fade_in_ticks: fi,
                        fade_out_ticks: fo,
                        phase: ControlPhase::Update,
                    });
                } else {
                    actions.push(V2Action::SetClipProperties {
                        clip_id,
                        start_tick: None,
                        length_ticks: None,
                        source_offset_ticks: None,
                        loop_enabled: None,
                        loop_bars: None,
                        gain_db: Some(next),
                        transpose: None,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::ClipTranspose {
                clip_id, cur_st_f, ..
            }) => {
                let next_f = (cur_st_f + scrub_delta(delta.y, 0.5, fine)).clamp(-24.0, 24.0);
                let next = next_f.round() as i32;
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.transpose = next;
                }
                self.workspace.hover_hint =
                    Some(format!("片段移调  {next:+} st · Esc 取消"));
                if let Some(ActiveDrag::ClipTranspose {
                    cur_st_f: cf,
                    cur_st: cs,
                    ..
                }) = &mut self.drag
                {
                    *cf = next_f;
                    *cs = next;
                }
                actions.push(V2Action::SetClipProperties {
                    clip_id,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: None,
                    loop_bars: None,
                    gain_db: None,
                    transpose: Some(next),
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::ClipFade {
                clip_id,
                is_fade_in,
                is_comp,
                cur_ms,
                ..
            }) => {
                let next_ms = (cur_ms + scrub_delta(delta.y, 4.0, fine)).clamp(0.0, 2000.0);
                let ticks_per_ms = self.vm.bpm.max(20.0) * PPQ / 60_000.0;
                let next_ticks = f64::from(next_ms) * ticks_per_ms;
                if is_comp {
                    if is_fade_in {
                        self.vm.comp_fade_in_ms = next_ms;
                    } else {
                        self.vm.comp_fade_out_ms = next_ms;
                    }
                }
                let (gain_db, fi, fo) =
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                        if is_fade_in {
                            c.fade_in_ticks = next_ticks;
                        } else {
                            c.fade_out_ticks = next_ticks;
                        }
                        (c.gain_db, c.fade_in_ticks, c.fade_out_ticks)
                    } else {
                        (
                            self.vm.comp_clip_gain_db,
                            if is_fade_in { next_ticks } else { 0.0 },
                            if is_fade_in { 0.0 } else { next_ticks },
                        )
                    };
                self.workspace.hover_hint = Some(format!(
                    "{}  {next_ms:.0} ms · Shift 精调 / Esc 取消",
                    if is_fade_in { "淡入" } else { "淡出" }
                ));
                if let Some(ActiveDrag::ClipFade {
                    cur_ticks: ct,
                    cur_ms: cm,
                    ..
                }) = &mut self.drag
                {
                    *ct = next_ticks;
                    *cm = next_ms;
                }
                actions.push(V2Action::SetCompClipFades {
                    clip_id,
                    gain_db,
                    fade_in_ticks: fi,
                    fade_out_ticks: fo,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::CompXfade { cur_ms, .. }) => {
                let next = (cur_ms + scrub_delta(delta.y, 1.0, fine)).clamp(0.0, 100.0);
                self.vm.comp_crossfade_ms = next;
                self.workspace.hover_hint =
                    Some(format!("交叉淡化  {next:.1} ms · Shift 精调 / Esc 取消"));
                if let Some(ActiveDrag::CompXfade { cur_ms: cm, .. }) = &mut self.drag {
                    *cm = next;
                }
                self.emit_comp_settings(actions);
            }
            Some(ActiveDrag::CompSwipe {
                lane_rect,
                start_x,
                ..
            }) => {
                let cx = pos.x.clamp(lane_rect.x, lane_rect.right());
                if let Some(ActiveDrag::CompSwipe { cur_x, .. }) = &mut self.drag {
                    *cur_x = cx;
                }
                let x0 = start_x.min(cx);
                let x1 = start_x.max(cx);
                self.frame_drag_ghost = Some(Rect::new(
                    x0,
                    lane_rect.y + 2.0,
                    (x1 - x0).max(2.0),
                    (lane_rect.height - 4.0).max(4.0),
                ));
                self.workspace.hover_hint = Some("划选拼接区间 · 释放生效 / Esc 取消".to_owned());
            }
            Some(ActiveDrag::NoteDraw { start_tick, .. }) => {
                if let Some(pl) = pr_l {
                    let beat_w = (pl.grid_rect.width / pl.clip_beats.max(1.0)).max(1.0);
                    let snap_b = if fine {
                        0.0
                    } else {
                        piano_roll::snap_beats_for_vm(&self.vm, beat_w)
                    };
                    let step_ticks = if snap_b > 0.0 {
                        (f64::from(snap_b) * PPQ).round().max(60.0) as i64
                    } else {
                        60
                    };
                    let end_tick =
                        (f64::from((pos.x - pl.grid_rect.x) / beat_w) * PPQ).round() as i64;
                    let len = ((end_tick - start_tick) / step_ticks).max(1) * step_ticks;
                    if let Some(ActiveDrag::NoteDraw { cur_len_ticks, .. }) = &mut self.drag {
                        *cur_len_ticks = len;
                    }
                    self.workspace.hover_hint = Some(format!(
                        "绘制音符  {:.2} 拍 · Esc 取消",
                        len as f64 / PPQ
                    ));
                }
            }
            Some(ActiveDrag::NoteEdit {
                clip_id,
                note_id,
                orig_start_tick,
                orig_len_ticks,
                orig_key,
                resize_right,
                ..
            }) => {
                if let Some(pl) = pr_l {
                    let beat_w = (pl.grid_rect.width / pl.clip_beats.max(1.0)).max(1.0);
                    let snap_b = if fine {
                        0.0
                    } else {
                        piano_roll::snap_beats_for_vm(&self.vm, beat_w)
                    };
                    let step_ticks = if snap_b > 0.0 {
                        (f64::from(snap_b) * PPQ).round().max(60.0) as i64
                    } else {
                        30
                    };
                    let raw_dt = f64::from(total.x / beat_w) * PPQ;
                    let d_ticks = (raw_dt / step_ticks as f64).round() as i64 * step_ticks;
                    let (new_start, new_len, new_key) = if resize_right {
                        (
                            orig_start_tick,
                            (orig_len_ticks + d_ticks).max(step_ticks),
                            orig_key,
                        )
                    } else {
                        let new_k = if total.y.abs() >= pl.row_height() * 0.45 {
                            pl.y_to_pitch(pos.y)
                        } else {
                            orig_key
                        };
                        ((orig_start_tick + d_ticks).max(0), orig_len_ticks, new_k)
                    };
                    if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) {
                        n.start_beat = (new_start as f64 / PPQ) as f32;
                        n.len_beats = (new_len as f64 / PPQ) as f32;
                        n.pitch = i32::from(new_key);
                    }
                    if let Some(ActiveDrag::NoteEdit {
                        cur_start_tick,
                        cur_len_ticks,
                        cur_key,
                        ..
                    }) = &mut self.drag
                    {
                        *cur_start_tick = new_start;
                        *cur_len_ticks = new_len;
                        *cur_key = new_key;
                    }
                    actions.push(V2Action::EditNote {
                        clip_id,
                        note_id,
                        start_tick: new_start,
                        length_ticks: new_len,
                        key: new_key,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::NoteExpr {
                clip_id,
                note_id,
                lane,
                plot,
                point_idx,
                ..
            }) => {
                let norm = piano_roll::expr_y_to_norm(plot, pos.y);
                let domain_val = piano_roll::expr_norm_to_value(lane, norm);
                let vel = domain_val.round().clamp(1.0, 127.0) as u8;
                let t_frac = if let Some(pl) = pr_l {
                    let beat_w = (plot.width / pl.clip_beats.max(1.0)).max(1.0);
                    let beat = (pos.x - plot.x) / beat_w;
                    self.vm
                        .midi_notes
                        .iter()
                        .find(|n| n.id == note_id)
                        .map_or(0.5, |n| {
                            ((beat - n.start_beat) / n.len_beats.max(0.01)).clamp(0.0, 1.0)
                        })
                } else {
                    0.5
                };
                if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) {
                    apply_note_expr_to_vm(n, lane, domain_val, norm, t_frac, point_idx);
                }
                if let Some(ActiveDrag::NoteExpr {
                    cur_vel, cur_val, ..
                }) = &mut self.drag
                {
                    if lane == ExprLaneKind::Velocity {
                        *cur_vel = vel;
                    }
                    *cur_val = domain_val;
                }
                if lane == ExprLaneKind::Velocity {
                    self.workspace.hover_hint = Some(format!("力度  {vel} · Esc 取消"));
                    actions.push(V2Action::SetNoteVelocity {
                        clip_id,
                        note_id,
                        velocity: vel,
                        phase: ControlPhase::Update,
                    });
                } else {
                    self.workspace.hover_hint =
                        Some(format!("{lane:?}  {domain_val:.2} · Esc 取消"));
                    actions.push(V2Action::SetNoteExpression {
                        clip_id,
                        note_id,
                        lane,
                        value: domain_val,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::BrowserItem { name, .. }) => {
                self.frame_drag_ghost = Some(Rect::new(pos.x - 54.0, pos.y - 12.0, 108.0, 24.0));
                self.workspace.hover_hint =
                    Some(format!("插入 › {name} · 释放到时间轴或设备栏 / Esc 取消"));
            }
            Some(ActiveDrag::Peek {
                peek_id,
                start_offset,
            }) => {
                self.workspace.update(WorkspaceMsg::MovePeek(
                    peek_id,
                    [start_offset[0] + total.x, start_offset[1] + total.y],
                ));
            }
            Some(ActiveDrag::SplitLeft { start_w }) => {
                self.workspace
                    .update(WorkspaceMsg::ResizeLeft(start_w + total.x));
            }
            Some(ActiveDrag::SplitRight { start_w }) => {
                self.workspace
                    .update(WorkspaceMsg::ResizeRight(start_w - total.x));
            }
            Some(ActiveDrag::SplitBottom { start_h }) => {
                self.workspace
                    .update(WorkspaceMsg::ResizeBottom(start_h - total.y));
            }
            None => {}
        }
    }

    fn hover_hint_for_widget(&self, id: WidgetId) -> Option<String> {
        if id == topbar::ID_MENU {
            return Some("工程菜单 · 新建 / 打开 / 保存 / 导入".to_owned());
        }
        if id == topbar::ID_UNDO {
            return Some("撤销  Ctrl+Z".to_owned());
        }
        if id == topbar::ID_REDO {
            return Some("重做  Ctrl+Shift+Z".to_owned());
        }
        if id == topbar::ID_SAVE {
            return Some("保存工程  Ctrl+S".to_owned());
        }
        if id == topbar::ID_EXPORT {
            return Some("导出音频 / MIDI / DAWproject".to_owned());
        }
        if id == topbar::ID_PLAY {
            return Some("播放 / 暂停  Space".to_owned());
        }
        if id == topbar::ID_STOP {
            return Some("停止".to_owned());
        }
        if id == topbar::ID_RECORD {
            return Some("录制".to_owned());
        }
        if id == topbar::ID_LOOP {
            return Some("循环区间开关".to_owned());
        }
        if id == topbar::ID_METRONOME {
            return Some("节拍器开关".to_owned());
        }
        if id == topbar::ID_AUTOMATION {
            return Some("自动化写入待命".to_owned());
        }
        if id == topbar::ID_BPM_FIELD {
            return Some(format!(
                "速度  {:.2} BPM · 拖拽 / 滚轮调节，Shift 精调，双击重置",
                self.vm.bpm
            ));
        }
        if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
            return Some(format!(
                "全局律动  {}% · 点击切换 / 拖拽调节 / 双击归零",
                self.vm.groove_pct
            ));
        }
        if id == topbar::ID_POS_FIELD {
            return Some("播放头位置 · 上下拖拽微调".to_owned());
        }
        if id == topbar::ID_LAYOUT_PRESET {
            return Some("切换主题 (Day / Night / Meadow / Tide / Aluminum)  T".to_owned());
        }
        if id == topbar::ID_THEME_MENU_BTN {
            return Some("打开主题选择菜单".to_owned());
        }
        if id == footer::ID_ENGINE_GEAR {
            return Some("音频引擎与渲染偏好设置 (采样率 / 缓冲 / 动效)".to_owned());
        }
        if id == footer::ID_VIEW_ARRANGE {
            return Some("编排视图 (Arrange)  1".to_owned());
        }
        if id == footer::ID_VIEW_MIX {
            return Some("混音视图 (Mix)  2".to_owned());
        }
        if id == footer::ID_VIEW_EDIT {
            return Some("钢琴卷帘 (Edit)  3".to_owned());
        }
        if id == footer::ID_TOGGLE_COMP {
            return Some("多轨拼接视图 (Comp)  4".to_owned());
        }
        if id == footer::ID_TOGGLE_LEFT {
            return Some("切换左侧检查器".to_owned());
        }
        if id == footer::ID_TOGGLE_BOTTOM {
            return Some("切换底部设备/混音栏".to_owned());
        }
        if id == footer::ID_TOGGLE_RIGHT {
            return Some("切换右侧浏览器/助手栏".to_owned());
        }
        if id == arranger::ID_SNAP_TOGGLE {
            return Some(format!(
                "吸附网格 {} · 点击开关 / Shift+点击切换精度",
                self.vm.snap_label
            ));
        }
        if id == arranger::ID_GRID_CYCLE {
            return Some(format!("时间轴网格 {} · 点击切换", self.vm.grid_label));
        }
        if id == arranger::ID_CONSOLIDATE {
            return Some("整合选中片段".to_owned());
        }
        if id == arranger::ID_QUANTIZE {
            return Some("量化选中片段或音符".to_owned());
        }
        if id == arranger::ID_BOUNCE {
            return Some("并轨选中片段或轨道".to_owned());
        }
        if id == arranger::ID_MINIMAP {
            return Some("工程缩略图 · 点击或拖拽快速定位".to_owned());
        }
        if id == arranger::ID_TIMELINE {
            return Some("时间轴 · 中键拖拽平移 / Ctrl+滚轮锚点缩放 / Shift+滚轮横向滚动".to_owned());
        }
        if id == inspector::ID_ADD_DEVICE {
            return Some("向当前轨道添加设备".to_owned());
        }
        if id == inspector::ID_ADD_SEND {
            return Some("为当前轨道新建发送总线".to_owned());
        }
        if id == ID_TOAST_DISMISS {
            return Some("点击关闭提示".to_owned());
        }
        for dev in &self.vm.devices {
            for p in &dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    return Some(format!(
                        "{} › {}  {} · 拖拽调节 / Shift 精调 / Alt 调制 / 双击重置",
                        dev.name, p.label, p.readout
                    ));
                }
            }
            if id == device_dock::ID_DEV_PRESET_BASE.child(dev.id) {
                return Some(format!("{} 预设: {} · 点击切换", dev.name, dev.preset));
            }
            if id == device_dock::ID_DEV_BYPASS_BASE.child(dev.id) {
                return Some(format!("{} 旁通开关", dev.name));
            }
        }
        for tr in &self.vm.tracks {
            if id == mixer::ID_MIX_FADER_BASE.child(tr.id)
                || id == arranger::ID_GAIN_BASE.child(tr.id)
            {
                return Some(format!(
                    "{} › 音量  {:.1} dB · 拖拽调节 / Shift 精调 / 双击归零",
                    tr.name, tr.gain_db
                ));
            }
            if id == mixer::ID_MIX_PAN_BASE.child(tr.id) {
                return Some(format!(
                    "{} › 声像  {:+.2} · 拖拽调节 / Shift 精调 / 双击居中",
                    tr.name, tr.pan
                ));
            }
            if id == mixer::ID_MIX_METER_BASE.child(tr.id) {
                return Some(format!("{} 电平表 · 点击清除削波指示", tr.name));
            }
        }
        if id == mixer::ID_MIX_MASTER_METER {
            return Some("主总线响度与削波表 · 点击清除削波指示".to_owned());
        }
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                return Some(format!(
                    "片段 {} · 拖拽移动 / Alt+拖拽复制 / Shift+点击浮窗 / 双击编辑",
                    clip.title
                ));
            }
        }
        for take in &self.vm.comp_takes {
            if id == comping::ID_COMP_TAKE_BASE.child(take.id) {
                return Some(format!(
                    "{} · 水平划选拼接区间 / 点击独奏试听",
                    take.label
                ));
            }
            if id == comping::ID_COMP_TAKE_SOLO_BASE.child(take.id) {
                return Some(format!("{} 独奏试听开关", take.label));
            }
        }
        for item in &self.vm.browser_items {
            if id == sidebar::ID_ITEM_BASE.child(item.id) {
                return Some(format!(
                    "{} ({}) · 单击试听 / 双击或拖拽插入",
                    item.name, item.subtitle
                ));
            }
        }
        None
    }
}
