//! Press, drag, scroll, and key dispatch for `V2Workbench` (clicks live in `shell_clicks.rs`).

use purloom_gfx::{Point, Rect};
use purloom_ui_core::{Key, UiEvent, WidgetId, WorkspaceMsg, PPQ};
use purloom_widgets::{
    fader_drag_value, fader_norm_to_db, knob_apply_drag, knob_apply_wheel, scrub_delta,
};

use crate::arranger::{self, ArrangerLayout};
use crate::device_dock::{self, DockLayout};
use crate::mixer;
use crate::peek::{self, PeekLayout};
use crate::piano_roll::{self, grid_pos_to_note, PianoRollLayout};
use crate::shell::{
    ActivePopover, V2Workbench, ID_SPLIT_BOTTOM, ID_SPLIT_LEFT, ID_SPLIT_RIGHT,
};
use crate::sidebar;
use crate::snapshot::{ControlPhase, EditTool, V2Action, ViewMode};
use crate::topbar;

#[derive(Clone, Debug)]
pub(crate) enum ActiveDrag {
    Clip {
        clip_id: u64,
        start_tick: f64,
        cur_tick: f64,
    },
    Knob {
        device_id: u64,
        param_id: u64,
        param_key: String,
        start_val: f32,
        cur_val: f32,
    },
    Fader {
        track_id: u64,
        slot: Rect,
        grab_y: f32,
        cur_db: f32,
    },
    TrackGain {
        track_id: u64,
        slider: Rect,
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
        cur_db: f32,
    },
    Bpm {
        start_bpm: f64,
        cur_bpm: f64,
    },
    PlayheadScrub {
        start_tick: f64,
    },
    Ruler,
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
    NoteVelocity {
        clip_id: u64,
        note_id: u64,
        plot: Rect,
        cur_vel: u8,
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

impl V2Workbench {
    pub(crate) fn dispatch_ui_events(
        &mut self,
        events: &[UiEvent],
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        dock_l: &Option<DockLayout>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        for &ev in events {
            match ev {
                UiEvent::Escape => {
                    if self.popover != ActivePopover::None {
                        self.popover = ActivePopover::None;
                    } else if self.vm.color_picker_open {
                        self.vm.color_picker_open = false;
                    } else if self.input.focus() == Some(sidebar::ID_SEARCH) {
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
                    self.handle_click(id, button, click_count, arr_l, pr_l, peek_ls, actions);
                    self.drag = None;
                    self.drag_active = false;
                }
                UiEvent::Press { id, pos, .. } => {
                    self.last_press_pos = Some(pos);
                    self.drag = None;
                    self.drag_active = false;
                    self.handle_press(id, pos, arr_l, pr_l, dock_l, peek_ls, actions);
                }
                UiEvent::DragStart { .. } => {
                    self.drag_active = true;
                    self.emit_drag_phase(ControlPhase::Begin, actions);
                }
                UiEvent::DragMove { pos, total, .. } => {
                    self.handle_drag_move(pos, total, arr_l, pr_l, actions);
                }
                UiEvent::DragEnd { .. } => {
                    self.finish_drag(false, actions);
                }
                UiEvent::Cancel(_) => {
                    self.finish_drag(true, actions);
                }
                UiEvent::Scroll { id, delta, mods } => {
                    if id == arranger::ID_TIMELINE {
                        if delta.y > 0.0 && self.vm.visible_bars > 8 {
                            self.vm.visible_bars -= 2;
                        } else if delta.y < 0.0 && self.vm.visible_bars < 48 {
                            self.vm.visible_bars += 2;
                        }
                    } else {
                        self.handle_param_wheel(id, delta.y, mods.shift, actions);
                    }
                }
                _ => {}
            }
        }
    }

    fn handle_key_event(
        &mut self,
        focus: Option<WidgetId>,
        key: Key,
        mods: purloom_ui_core::Modifiers,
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
                        actions.push(V2Action::SetBrowserQuery(self.vm.browser_query.clone()));
                    }
                }
                Key::Space => {
                    self.vm.browser_query.push(' ');
                    actions.push(V2Action::SetBrowserQuery(self.vm.browser_query.clone()));
                }
                Key::Char(c) if !c.is_control() => {
                    self.vm.browser_query.push(c);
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

        match key {
            Key::Space => {
                self.vm.playing = !self.vm.playing;
                actions.push(V2Action::TogglePlay);
            }
            Key::Delete => {
                if self.vm.view_mode == ViewMode::Edit {
                    let cid = self.vm.selected_clip_id;
                    let removed: Vec<u64> = self
                        .vm
                        .midi_notes
                        .iter()
                        .filter(|n| n.selected)
                        .map(|n| n.id)
                        .collect();
                    if !removed.is_empty() {
                        self.vm.midi_notes.retain(|n| !n.selected);
                        for nid in removed {
                            actions.push(V2Action::RemoveNote {
                                clip_id: cid,
                                note_id: nid,
                            });
                        }
                        return;
                    }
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
                    self.theme_epoch = self.theme_epoch.wrapping_add(1);
                    actions.push(V2Action::SetTheme(self.workspace.theme));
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
            Some(ActiveDrag::Clip {
                clip_id, cur_tick, ..
            }) => actions.push(V2Action::MoveClip {
                clip_id: *clip_id,
                start_tick: *cur_tick,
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
            Some(ActiveDrag::NoteVelocity {
                clip_id,
                note_id,
                cur_vel,
                ..
            }) => actions.push(V2Action::SetNoteVelocity {
                clip_id: *clip_id,
                note_id: *note_id,
                velocity: *cur_vel,
                phase,
            }),
            _ => {}
        }
    }

    fn finish_drag(&mut self, canceled: bool, actions: &mut Vec<V2Action>) {
        if self.drag_active {
            if let Some(ActiveDrag::NoteDraw {
                clip_id,
                start_tick,
                key,
                cur_len_ticks,
            }) = &self.drag
            {
                if !canceled {
                    actions.push(V2Action::AddNote {
                        clip_id: *clip_id,
                        start_tick: *start_tick,
                        length_ticks: *cur_len_ticks,
                        key: *key,
                        velocity: 100,
                    });
                }
            } else {
                self.emit_drag_phase(ControlPhase::End, actions);
            }
        }
        self.drag = None;
        self.drag_active = false;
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
                    p.readout = format!("{:.0}%", next * 100.0);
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
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_press(
        &mut self,
        id: WidgetId,
        pos: Point,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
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
        if id == topbar::ID_POS_FIELD {
            self.drag = Some(ActiveDrag::PlayheadScrub {
                start_tick: self.vm.playhead_tick,
            });
            return;
        }
        if id == arranger::ID_RULER {
            if let Some(al) = arr_l {
                let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
            self.drag = Some(ActiveDrag::Ruler);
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
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                self.drag = Some(ActiveDrag::Clip {
                    clip_id: clip.id,
                    start_tick: clip.start_tick,
                    cur_tick: clip.start_tick,
                });
                return;
            }
        }
        for dev in &self.vm.devices {
            for p in &dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    self.drag = Some(ActiveDrag::Knob {
                        device_id: dev.id,
                        param_id: p.id,
                        param_key: p.key.clone(),
                        start_val: p.value,
                        cur_val: p.value,
                    });
                    return;
                }
            }
        }
        let sel_tid = self.vm.selected_track_id;
        for (send_idx, s) in self.vm.sends.iter().enumerate() {
            if id == crate::inspector::ID_SEND_KNOB_BASE.child(s.id) {
                self.drag = Some(ActiveDrag::SendKnob {
                    track_id: sel_tid,
                    send_idx,
                    send_id: s.id,
                    start_norm: s.norm,
                    cur_db: s.db,
                });
                return;
            }
        }
        if let Some(pl) = pr_l {
            if id == piano_roll::ID_PR_GRID && self.vm.edit_tool == EditTool::Draw {
                let (start_tick, key) = grid_pos_to_note(pl, pos, 0.5);
                self.drag = Some(ActiveDrag::NoteDraw {
                    clip_id: self.vm.selected_clip_id,
                    start_tick,
                    key,
                    cur_len_ticks: 480,
                });
                return;
            }
            for &(nid, nr) in &pl.note_rects {
                if id == piano_roll::ID_PR_NOTE_BASE.child(nid) {
                    if let Some(note) = self.vm.midi_notes.iter().find(|n| n.id == nid) {
                        let start_t = (f64::from(note.start_beat) * PPQ).round() as i64;
                        let len_t = (f64::from(note.len_beats) * PPQ).round().max(240.0) as i64;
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
            for note in &self.vm.midi_notes {
                if id == piano_roll::ID_PR_EXPR_STEM_BASE.child(note.id) {
                    self.drag = Some(ActiveDrag::NoteVelocity {
                        clip_id: self.vm.selected_clip_id,
                        note_id: note.id,
                        plot: pl.expr_plot,
                        cur_vel: note.velocity,
                    });
                    return;
                }
            }
        }
        if let Some(al) = arr_l {
            for row in &al.rows {
                if id == arranger::ID_GAIN_BASE.child(row.track_id) {
                    if let Some(sr) = row.gain_slider {
                        let cur_db = self
                            .vm
                            .tracks
                            .iter()
                            .find(|t| t.id == row.track_id)
                            .map_or(0.0, |t| t.gain_db);
                        self.drag = Some(ActiveDrag::TrackGain {
                            track_id: row.track_id,
                            slider: sr,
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
                    self.drag = Some(ActiveDrag::Fader {
                        track_id: st.track_id,
                        slot: st.fader_rect,
                        grab_y: 5.0,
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
                    self.drag = Some(ActiveDrag::SendKnob {
                        track_id: st.track_id,
                        send_idx: 0,
                        send_id: 0,
                        start_norm: norm,
                        cur_db: fader_norm_to_db(norm),
                    });
                    return;
                }
                if id == mixer::ID_MIX_ROOM_BASE.child(st.track_id) {
                    let norm = tr_opt.map_or(0.0, |t| t.room_send);
                    self.drag = Some(ActiveDrag::SendKnob {
                        track_id: st.track_id,
                        send_idx: 1,
                        send_id: 0,
                        start_norm: norm,
                        cur_db: fader_norm_to_db(norm),
                    });
                    return;
                }
            }
        }
    }

    fn handle_drag_move(
        &mut self,
        pos: Point,
        total: Point,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        actions: &mut Vec<V2Action>,
    ) {
        let fine = self.input.mods.shift;
        match self.drag.clone() {
            Some(ActiveDrag::Bpm { start_bpm, .. }) => {
                let next =
                    (start_bpm + f64::from(scrub_delta(total.y, 1.0, fine))).clamp(40.0, 260.0);
                self.vm.bpm = next;
                if let Some(ActiveDrag::Bpm { cur_bpm, .. }) = &mut self.drag {
                    *cur_bpm = next;
                }
                actions.push(V2Action::SetBpm {
                    bpm: next,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::PlayheadScrub { start_tick }) => {
                let next = (start_tick + f64::from(scrub_delta(total.y, 1.0, fine)) * PPQ).max(0.0);
                self.vm.playhead_tick = next;
                actions.push(V2Action::SetPlayheadTick(next));
            }
            Some(ActiveDrag::Ruler) => {
                if let Some(al) = arr_l {
                    let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                    self.vm.playhead_tick = tick;
                    actions.push(V2Action::SetPlayheadTick(tick));
                }
            }
            Some(ActiveDrag::Clip {
                clip_id,
                start_tick,
                ..
            }) => {
                if let Some(al) = arr_l {
                    let next = (start_tick + f64::from(total.x) / al.viewport.px_per_tick).max(0.0);
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                        c.start_tick = next;
                    }
                    if let Some(ActiveDrag::Clip { cur_tick, .. }) = &mut self.drag {
                        *cur_tick = next;
                    }
                    actions.push(V2Action::MoveClip {
                        clip_id,
                        start_tick: next,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::Knob {
                device_id,
                param_id,
                param_key,
                start_val,
                ..
            }) => {
                let next = knob_apply_drag(start_val, total.y, fine);
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.value = next;
                        p.readout = format!("{:.0}%", next * 100.0);
                        self.workspace.hover_hint =
                            Some(format!("{} › {}  {}", dev.name, p.label, p.readout));
                    }
                }
                if let Some(ActiveDrag::Knob { cur_val, .. }) = &mut self.drag {
                    *cur_val = next;
                }
                actions.push(V2Action::SetDeviceParam {
                    device_id,
                    param_id,
                    param_key,
                    value: next,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::Fader {
                track_id,
                slot,
                grab_y,
                ..
            }) => {
                let db = fader_norm_to_db(fader_drag_value(slot, pos.y, grab_y, 10.0));
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = db;
                    self.workspace.hover_hint = Some(format!("{} › Fader  {:.1} dB", t.name, db));
                }
                if let Some(ActiveDrag::Fader { cur_db, .. }) = &mut self.drag {
                    *cur_db = db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::TrackGain {
                track_id, slider, ..
            }) => {
                let db =
                    fader_norm_to_db(((pos.x - slider.x) / slider.width.max(1.0)).clamp(0.0, 1.0));
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = db;
                }
                if let Some(ActiveDrag::TrackGain { cur_db, .. }) = &mut self.drag {
                    *cur_db = db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::TrackPan {
                track_id,
                start_pan,
                ..
            }) => {
                let norm = knob_apply_drag((start_pan + 1.0) * 0.5, total.y, fine);
                let pan = (norm * 2.0 - 1.0).clamp(-1.0, 1.0);
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.pan = pan;
                    self.workspace.hover_hint = Some(format!("{} › Pan  {:.2}", t.name, pan));
                }
                if let Some(ActiveDrag::TrackPan { cur_pan, .. }) = &mut self.drag {
                    *cur_pan = pan;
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
                start_norm,
                ..
            }) => {
                let next = knob_apply_drag(start_norm, total.y, fine);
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
                if let Some(ActiveDrag::SendKnob { cur_db, .. }) = &mut self.drag {
                    *cur_db = db;
                }
                actions.push(V2Action::SetSendGainDb {
                    track_id,
                    send_idx,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::NoteDraw { start_tick, .. }) => {
                if let Some(pl) = pr_l {
                    let beat_w = (pl.grid_rect.width / pl.clip_beats.max(1.0)).max(1.0);
                    let end_tick = (f64::from((pos.x - pl.grid_rect.x) / beat_w) * PPQ).round() as i64;
                    let len = ((end_tick - start_tick) / 240).max(1) * 240;
                    if let Some(ActiveDrag::NoteDraw { cur_len_ticks, .. }) = &mut self.drag {
                        *cur_len_ticks = len;
                    }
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
                    let rows = (pl.pitch_max - pl.pitch_min + 1).max(1) as f32;
                    let row_h = (pl.grid_rect.height / rows).max(1.0);
                    let (new_start, new_len, new_key) = if resize_right {
                        let d_ticks = (f64::from(total.x / beat_w) * PPQ / 240.0).round() as i64 * 240;
                        (orig_start_tick, (orig_len_ticks + d_ticks).max(240), orig_key)
                    } else {
                        let d_ticks = (f64::from(total.x / beat_w) * PPQ / 240.0).round() as i64 * 240;
                        let d_rows = (-total.y / row_h).round() as i32;
                        (
                            (orig_start_tick + d_ticks).max(0),
                            orig_len_ticks,
                            (i32::from(orig_key) + d_rows).clamp(0, 127) as u8,
                        )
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
            Some(ActiveDrag::NoteVelocity {
                clip_id,
                note_id,
                plot,
                ..
            }) => {
                let norm = ((plot.bottom() - pos.y) / (plot.height - 14.0).max(1.0)).clamp(0.0, 1.0);
                let vel = (norm * 126.0 + 1.0).round().clamp(1.0, 127.0) as u8;
                if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) {
                    n.velocity = vel;
                }
                if let Some(ActiveDrag::NoteVelocity { cur_vel, .. }) = &mut self.drag {
                    *cur_vel = vel;
                }
                actions.push(V2Action::SetNoteVelocity {
                    clip_id,
                    note_id,
                    velocity: vel,
                    phase: ControlPhase::Update,
                });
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
}
