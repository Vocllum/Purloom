//! Click dispatch helpers for `V2Workbench`.

use purloom_gfx::Rect;
use purloom_ui_core::{
    AmbientMode, BottomTab, LeftTab, PeekTarget, PointerButton, RightTab, WidgetId, WorkspaceMsg,
    PPQ,
};
use purloom_widgets::{knob_double_click_reset, FilterMode, OscWave};

use crate::arranger::{self, ArrangerLayout, TRACK_HEADER_W};
use crate::comping::{self, CompLayout};
use crate::device_dock::{self, DockLayout};
use crate::footer;
use crate::inspector;
use crate::mixer;
use crate::peek::{self, PeekLayout};
use crate::piano_roll::{self, grid_pos_to_note, PianoRollLayout};
use crate::shell::{
    color_picker_swatch_color, ActivePopover, V2Workbench, ADD_DEVICE_MENU_ITEMS,
    ENGINE_BUFFER_SIZES, ENGINE_SAMPLE_RATES, ID_COLOR_APPLY_TRACK, ID_COLOR_DEFAULT,
    ID_COLOR_SWATCH_BASE, ID_MENU_ITEM_BASE, ID_POPOVER_BG, ID_TOAST_DISMISS, THEME_MENU_ITEMS,
};
use crate::shell::dispatch::{
    format_param_readout, snap_beats_from_label, snap_ticks_from_label,
};
use crate::sidebar;
use crate::snapshot::{
    AutoPointVm, BrowserCategory, ClipKindVm, CompToolMode, CompZoomTab, ControlPhase,
    CrossfadeCurve, DeviceKindVm, EditTool, ExprLaneKind, TrackKindVm, V2Action, ViewMode,
};
use crate::topbar;

const SNAP_DIVISIONS: &[&str] = &["1/4", "1/8", "1/16", "1/32", "1/1"];
const GRID_DIVISIONS: &[&str] = &["自适应", "1/4", "1/8", "1/16", "1/32", "1 小节"];
const INPUT_OPTIONS: &[&str] = &[
    "立体声输入 1–2",
    "单声道输入 1",
    "全部 MIDI · 通道 1",
    "全部 MIDI",
    "无输入",
];

fn cycle_str(list: &[&str], current: &str) -> String {
    let idx = list.iter().position(|&s| s == current).unwrap_or(0);
    list[(idx + 1) % list.len()].to_owned()
}

fn color_to_rgba_u8(c: purloom_gfx::Color) -> [u8; 4] {
    [
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.a.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

impl V2Workbench {
    pub(crate) fn switch_mode(&mut self, mode: ViewMode, actions: &mut Vec<V2Action>) {
        let prev_tid = self.vm.selected_track_id;
        let prev_cid = self.vm.selected_clip_id;
        self.set_view_mode(mode);
        if self.vm.selected_track_id != prev_tid && self.vm.selected_track_id != 0 {
            actions.push(V2Action::SelectTrack(self.vm.selected_track_id));
        }
        if self.vm.selected_clip_id != prev_cid && self.vm.selected_clip_id != 0 {
            actions.push(V2Action::SelectClip(self.vm.selected_clip_id));
        }
        actions.push(V2Action::SetViewMode(mode));
    }

    pub(crate) fn emit_comp_settings(&self, actions: &mut Vec<V2Action>) {
        actions.push(V2Action::SetCompSettings {
            crossfade_ms: self.vm.comp_crossfade_ms,
            curve: self.vm.comp_curve,
            zero_cross: self.vm.comp_zero_cross,
            auto_xfade: self.vm.comp_auto_xfade,
            hide_unused: self.vm.comp_hide_unused,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_click(
        &mut self,
        id: WidgetId,
        button: PointerButton,
        click_count: u8,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        comp_l: &Option<CompLayout>,
        dock_l: &Option<DockLayout>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        if id == ID_TOAST_DISMISS {
            self.clear_notice();
            return;
        }
        if self.handle_popover_click(id, actions) {
            return;
        }
        if self.handle_chrome_click(id, button, click_count, arr_l, comp_l, actions)
            || self.handle_peek_click(id, peek_ls, actions)
        {
            return;
        }
        if self.handle_piano_roll_click(id, button, click_count, pr_l, actions) {
            return;
        }
        if self.handle_track_click(id, click_count, arr_l, actions) {
            return;
        }
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                let cid = clip.id;
                let tid = clip.track_id;
                self.vm.selected_clip_id = cid;
                self.vm.selected_track_id = tid;
                if click_count >= 2 {
                    self.workspace.bottom_open = true;
                    self.workspace.bottom_tab = BottomTab::Clip;
                    actions.push(V2Action::OpenClipInDock(cid));
                } else if self.input.mods.shift {
                    let anchor = arr_l
                        .as_ref()
                        .and_then(|al| {
                            al.clip_rects
                                .iter()
                                .find(|&&(id, _)| id == cid)
                                .map(|&(_, r)| r)
                        })
                        .or_else(|| self.hits.get(id).map(|h| h.rect))
                        .unwrap_or(Rect::ZERO);
                    self.open_peek_with_anchor(PeekTarget::Clip(cid), anchor);
                    actions.push(V2Action::OpenClipPeek(cid));
                } else if self.vm.edit_tool == EditTool::Slice {
                    actions.push(V2Action::SelectClip(cid));
                    if let (Some(al), Some(pos)) = (arr_l, self.last_press_pos) {
                        let raw_tick = al.viewport.x_to_tick(pos.x).max(0.0);
                        let tick = if self.vm.arr_snap_enabled && !self.input.mods.shift {
                            let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                            al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                        } else {
                            raw_tick
                        };
                        self.vm.playhead_tick = tick;
                        actions.push(V2Action::SetPlayheadTick(tick));
                    }
                    actions.push(V2Action::SplitSelectedClip);
                } else {
                    actions.push(V2Action::SelectClip(cid));
                }
                return;
            }
        }
        self.handle_device_click(id, click_count, dock_l, actions);
    }

    fn handle_popover_click(&mut self, id: WidgetId, actions: &mut Vec<V2Action>) -> bool {
        if id == ID_POPOVER_BG {
            return true;
        }
        if self.vm.color_picker_open {
            if id == ID_COLOR_APPLY_TRACK {
                self.vm.color_apply_to_track = !self.vm.color_apply_to_track;
                return true;
            }
            if id == ID_COLOR_DEFAULT {
                let tid = self.vm.selected_track_id;
                let cid = self.vm.selected_clip_id;
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                    c.custom_color = None;
                }
                if cid != 0 {
                    actions.push(V2Action::SetClipColor {
                        clip_id: cid,
                        custom_color: None,
                    });
                }
                if self.vm.color_apply_to_track && tid != 0 {
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                        tr.custom_color = None;
                    }
                    actions.push(V2Action::SetTrackColor {
                        track_id: tid,
                        hue_index: None,
                        custom_color: None,
                    });
                }
                self.vm.color_picker_open = false;
                return true;
            }
            for i in 0..16 {
                if id == ID_COLOR_SWATCH_BASE.child(i as u64) {
                    let (col, hue) = color_picker_swatch_color(self.workspace.theme, i);
                    let rgba = color_to_rgba_u8(col);
                    let tid = self.vm.selected_track_id;
                    let cid = self.vm.selected_clip_id;
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                        c.custom_color = Some(col);
                        c.hue = hue;
                    }
                    if cid != 0 {
                        actions.push(V2Action::SetClipColor {
                            clip_id: cid,
                            custom_color: Some(rgba),
                        });
                    }
                    if self.vm.color_apply_to_track {
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                            tr.hue = hue;
                            tr.custom_color = Some(col);
                        }
                        for c in self.vm.clips.iter_mut().filter(|c| c.track_id == tid) {
                            c.custom_color = Some(col);
                            c.hue = hue;
                        }
                        if tid != 0 {
                            actions.push(V2Action::SetTrackColor {
                                track_id: tid,
                                hue_index: Some((i % 8) as u8),
                                custom_color: Some(rgba),
                            });
                        }
                    }
                    self.vm.color_picker_open = false;
                    return true;
                }
            }
        }
        if self.popover == ActivePopover::None {
            return false;
        }
        let pop = self.popover;
        match pop {
            ActivePopover::FileMenu => {
                for idx in 0..9_u64 {
                    if id == ID_MENU_ITEM_BASE.child(idx) {
                        self.popover = ActivePopover::None;
                        let act = match idx {
                            0 => V2Action::NewProject { folder: None },
                            1 => V2Action::OpenProject { folder: None },
                            2 => V2Action::Save,
                            3 => V2Action::SaveAs { folder: None },
                            4 => V2Action::ImportAudio { files: Vec::new() },
                            5 => V2Action::ImportMidi { path: None },
                            6 => V2Action::ImportDawproject { path: None },
                            7 => V2Action::Undo,
                            _ => V2Action::Redo,
                        };
                        actions.push(act);
                        return true;
                    }
                }
            }
            ActivePopover::ExportMenu => {
                for idx in 0..3_u64 {
                    if id == ID_MENU_ITEM_BASE.child(idx) {
                        self.popover = ActivePopover::None;
                        let act = match idx {
                            0 => V2Action::ExportWav { path: None },
                            1 => V2Action::ExportMidi { path: None },
                            _ => V2Action::ExportDawproject { path: None },
                        };
                        actions.push(act);
                        return true;
                    }
                }
            }
            ActivePopover::AddTrackMenu => {
                for (idx, kind) in [
                    TrackKindVm::Midi,
                    TrackKindVm::Audio,
                    TrackKindVm::Group,
                    TrackKindVm::Return,
                ]
                .into_iter()
                .enumerate()
                {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        actions.push(V2Action::AddTrack { kind, name: None });
                        return true;
                    }
                }
            }
            ActivePopover::AddDeviceMenu => {
                for (idx, &(_, kind)) in ADD_DEVICE_MENU_ITEMS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        actions.push(V2Action::AddDevice {
                            track_id: self.vm.selected_track_id,
                            kind: kind.to_owned(),
                        });
                        return true;
                    }
                }
            }
            ActivePopover::ThemeMenu => {
                for (idx, &(theme, _, _)) in THEME_MENU_ITEMS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        self.switch_theme_animated(theme);
                        actions.push(V2Action::SetTheme(theme));
                        return true;
                    }
                }
            }
            ActivePopover::EngineMenu => {
                for (idx, &sr) in ENGINE_SAMPLE_RATES.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        self.vm.audio_summary.sample_rate = sr;
                        actions.push(V2Action::SetAudioSampleRate(sr));
                        return true;
                    }
                }
                let buf_base = ENGINE_SAMPLE_RATES.len();
                for (i, &buf) in ENGINE_BUFFER_SIZES.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child((buf_base + i) as u64) {
                        self.popover = ActivePopover::None;
                        self.vm.audio_summary.buffer_size = buf;
                        self.vm.buffer_frames = Some(buf);
                        actions.push(V2Action::SetAudioBufferSize(buf));
                        return true;
                    }
                }
                let pref_base = (buf_base + ENGINE_BUFFER_SIZES.len()) as u64;
                if id == ID_MENU_ITEM_BASE.child(pref_base) {
                    let next = match self.workspace.ambient_mode {
                        AmbientMode::Calm => AmbientMode::Static,
                        AmbientMode::Static => AmbientMode::Off,
                        AmbientMode::Off => AmbientMode::Calm,
                    };
                    self.workspace.update(WorkspaceMsg::SetAmbientMode(next));
                    return true;
                }
                if id == ID_MENU_ITEM_BASE.child(pref_base + 1) {
                    let next = !self.workspace.reduced_motion;
                    self.workspace.update(WorkspaceMsg::SetReducedMotion(next));
                    return true;
                }
                if id == ID_MENU_ITEM_BASE.child(pref_base + 2) {
                    let next = !self.workspace.reduce_transparency;
                    self.workspace
                        .update(WorkspaceMsg::SetReduceTransparency(next));
                    return true;
                }
            }
            ActivePopover::DevicePresetMenu(dev_id) => {
                let preset_names: Vec<String> = self
                    .vm
                    .devices
                    .iter()
                    .find(|d| d.id == dev_id)
                    .map(|d| {
                        if d.presets.is_empty() {
                            vec![d.preset.clone()]
                        } else {
                            d.presets.iter().map(|p| p.name.clone()).collect()
                        }
                    })
                    .unwrap_or_default();
                for (idx, preset_name) in preset_names.into_iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == dev_id) {
                            dev.preset = preset_name.clone();
                        }
                        actions.push(V2Action::LoadDevicePreset {
                            track_id: self.vm.selected_track_id,
                            device_id: dev_id,
                            preset_name,
                        });
                        return true;
                    }
                }
            }
            ActivePopover::None => {}
        }
        false
    }

    fn handle_piano_roll_click(
        &mut self,
        id: WidgetId,
        button: PointerButton,
        click_count: u8,
        pr_l: &Option<PianoRollLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if id == piano_roll::ID_PR_SNAP {
            let next = cycle_str(SNAP_DIVISIONS, &self.vm.snap_label);
            self.vm.snap_label = next.clone();
            actions.push(V2Action::SetSnapDivision(next));
            return true;
        }
        if id == piano_roll::ID_PR_SCALE {
            self.vm.pr_scale_lock = !self.vm.pr_scale_lock;
            actions.push(V2Action::ToggleScaleLock(self.vm.pr_scale_lock));
            return true;
        }
        if id == piano_roll::ID_PR_FOLD {
            self.vm.pr_fold = !self.vm.pr_fold;
            return true;
        }
        if id == piano_roll::ID_PR_GHOST {
            self.vm.pr_ghost_notes = !self.vm.pr_ghost_notes;
            return true;
        }
        if id == piano_roll::ID_PR_EXPR_TOGGLE {
            self.vm.pr_expr_visible = !self.vm.pr_expr_visible;
            return true;
        }
        if id == piano_roll::ID_PR_FOLLOW {
            self.vm.follow_playhead = !self.vm.follow_playhead;
            self.vm.pr_follow = self.vm.follow_playhead;
            return true;
        }
        if id == piano_roll::ID_PR_AUDITION {
            self.vm.pr_audition = !self.vm.pr_audition;
            return true;
        }
        for (idx, kind) in [
            ExprLaneKind::Velocity,
            ExprLaneKind::Chance,
            ExprLaneKind::Gain,
            ExprLaneKind::Pan,
            ExprLaneKind::Timbre,
            ExprLaneKind::Pressure,
            ExprLaneKind::Pitch,
        ]
        .into_iter()
        .enumerate()
        {
            if id == piano_roll::ID_PR_EXPR_BASE.child(idx as u64) {
                self.vm.expr_lane = kind;
                return true;
            }
        }
        let cid = self.vm.selected_clip_id;
        if let Some(pos) = self
            .vm
            .midi_notes
            .iter()
            .position(|n| id == piano_roll::ID_PR_NOTE_BASE.child(n.id))
        {
            let nid = self.vm.midi_notes[pos].id;
            if button == PointerButton::Secondary || self.vm.edit_tool == EditTool::Slice {
                self.vm.midi_notes.remove(pos);
                actions.push(V2Action::RemoveNote {
                    clip_id: cid,
                    note_id: nid,
                });
            } else if self.input.mods.shift {
                self.vm.midi_notes[pos].selected = !self.vm.midi_notes[pos].selected;
            } else {
                for n in &mut self.vm.midi_notes {
                    n.selected = n.id == nid;
                }
            }
            return true;
        }
        if id == piano_roll::ID_PR_GRID {
            if self.vm.edit_tool == EditTool::Draw || click_count >= 2 {
                if let (Some(pl), Some(pos)) = (pr_l, self.last_press_pos) {
                    let snap_b = snap_beats_from_label(&self.vm.snap_label);
                    let (start_tick, key) = grid_pos_to_note(pl, pos, snap_b);
                    let len_ticks = (f64::from(snap_b) * PPQ).round().max(240.0) as i64;
                    actions.push(V2Action::AddNote {
                        clip_id: cid,
                        start_tick,
                        length_ticks: len_ticks,
                        key,
                        velocity: 100,
                    });
                }
            } else {
                for n in &mut self.vm.midi_notes {
                    n.selected = false;
                }
            }
            return true;
        }
        if id == piano_roll::ID_PR_AUTO_PLOT {
            if let (Some(pl), Some(pos)) = (pr_l, self.last_press_pos) {
                let ap = pl.auto_plot;
                let tx = ((pos.x - ap.x) / ap.width.max(1.0)).clamp(0.0, 1.0);
                let val = ((ap.bottom() - pos.y) / ap.height.max(1.0)).clamp(0.0, 1.0);
                let tick =
                    (f64::from(pl.clip_start_beat) + f64::from(tx) * f64::from(pl.clip_beats))
                        * PPQ;
                self.upsert_piano_roll_auto_point(tick, val);
                actions.push(V2Action::SetPianoRollAutoPoint {
                    clip_id: cid,
                    tick,
                    value: val,
                    phase: ControlPhase::End,
                });
            }
            return true;
        }
        false
    }

    fn handle_track_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
        arr_l: &Option<ArrangerLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if click_count >= 2 {
            for tr in &mut self.vm.tracks {
                let tid = tr.id;
                if id == mixer::ID_MIX_FADER_BASE.child(tid)
                    || id == arranger::ID_GAIN_BASE.child(tid)
                {
                    tr.gain_db = 0.0;
                    actions.push(V2Action::SetTrackGainDb {
                        track_id: tid,
                        db: 0.0,
                        phase: ControlPhase::End,
                    });
                    return true;
                }
                if id == mixer::ID_MIX_PAN_BASE.child(tid) {
                    tr.pan = 0.0;
                    actions.push(V2Action::SetTrackPan {
                        track_id: tid,
                        pan: 0.0,
                        phase: ControlPhase::End,
                    });
                    return true;
                }
                if id == mixer::ID_MIX_FX_BASE.child(tid) {
                    tr.fx_send = 0.0;
                    actions.push(V2Action::SetSendGainDb {
                        track_id: tid,
                        send_idx: 0,
                        db: -60.0,
                        phase: ControlPhase::End,
                    });
                    return true;
                }
                if id == mixer::ID_MIX_ROOM_BASE.child(tid) {
                    tr.room_send = 0.0;
                    actions.push(V2Action::SetSendGainDb {
                        track_id: tid,
                        send_idx: 1,
                        db: -60.0,
                        phase: ControlPhase::End,
                    });
                    return true;
                }
            }
            let sel_tid = self.vm.selected_track_id;
            for (send_idx, s) in self.vm.sends.iter_mut().enumerate() {
                if id == inspector::ID_SEND_KNOB_BASE.child(s.id) {
                    s.norm = 0.0;
                    s.db = -60.0;
                    actions.push(V2Action::SetSendGainDb {
                        track_id: sel_tid,
                        send_idx,
                        db: -60.0,
                        phase: ControlPhase::End,
                    });
                    return true;
                }
            }
        }
        if id == mixer::ID_MIX_MASTER_METER {
            self.vm.master_clip_l = false;
            self.vm.master_clip_r = false;
            actions.push(V2Action::ClearMasterClip);
            return true;
        }
        for tr in &mut self.vm.tracks {
            let tid = tr.id;
            if id == arranger::ID_TRACK_BASE.child(tid) || id == mixer::ID_MIX_STRIP_BASE.child(tid)
            {
                self.vm.selected_track_id = tid;
                actions.push(V2Action::SelectTrack(tid));
                return true;
            }
            if id == arranger::ID_FOLD_BASE.child(tid) {
                tr.folded = !tr.folded;
                actions.push(V2Action::ToggleGroupFold(tid));
                return true;
            }
            if id == arranger::ID_AUTO_BASE.child(tid) {
                tr.auto_open = !tr.auto_open;
                actions.push(V2Action::ToggleTrackAutomation(tid));
                return true;
            }
            if id == arranger::ID_MUTE_BASE.child(tid) || id == mixer::ID_MIX_MUTE_BASE.child(tid) {
                tr.mute = !tr.mute;
                actions.push(V2Action::ToggleTrackMute(tid));
                return true;
            }
            if id == arranger::ID_SOLO_BASE.child(tid) || id == mixer::ID_MIX_SOLO_BASE.child(tid) {
                tr.solo = !tr.solo;
                actions.push(V2Action::ToggleTrackSolo(tid));
                return true;
            }
            if id == arranger::ID_ARM_BASE.child(tid) || id == mixer::ID_MIX_ARM_BASE.child(tid) {
                tr.arm = !tr.arm;
                actions.push(V2Action::ToggleTrackArm(tid));
                return true;
            }
            if id == mixer::ID_MIX_METER_BASE.child(tid) {
                tr.clip_l = false;
                tr.clip_r = false;
                actions.push(V2Action::ClearTrackClip(tid));
                return true;
            }
            for (dev_id, _, enabled) in &mut tr.insert_states {
                if id == mixer::ID_MIX_INSERT_BASE.child(*dev_id) {
                    let did = *dev_id;
                    *enabled = !*enabled;
                    self.vm.selected_track_id = tid;
                    self.vm.selected_device_id = did;
                    actions.push(V2Action::ToggleTrackDeviceBypass {
                        track_id: tid,
                        device_id: did,
                    });
                    return true;
                }
            }
            if id == arranger::ID_AUTO_LANE_BASE.child(tid) {
                if let (Some(al), Some(pos)) = (arr_l, self.last_press_pos) {
                    if let Some(row) = al
                        .rows
                        .iter()
                        .find(|r| r.is_auto_lane && r.track_id == tid)
                    {
                        let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                        let pad = 8.0;
                        let usable = (row.lane.height - pad * 2.0).max(4.0);
                        let val = ((row.lane.bottom() - pad - pos.y) / usable).clamp(0.0, 1.0);
                        upsert_auto_point(&mut tr.auto_points, tick, val);
                        actions.push(V2Action::SetTrackAutoPoint {
                            track_id: tid,
                            tick,
                            value: val,
                            phase: ControlPhase::End,
                        });
                    }
                }
                return true;
            }
        }
        false
    }

    fn handle_device_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
        dock_l: &Option<DockLayout>,
        actions: &mut Vec<V2Action>,
    ) {
        for dev in &mut self.vm.devices {
            let did = dev.id;
            if id == device_dock::ID_DEV_CARD_BASE.child(did)
                || id == inspector::ID_DEVICE_ROW_BASE.child(did)
            {
                self.vm.selected_device_id = did;
                actions.push(V2Action::SelectDevice(did));
                if click_count >= 2 || self.input.mods.shift {
                    let anchor = dock_l
                        .as_ref()
                        .and_then(|dl| dl.cards.iter().find(|c| c.device_id == did).map(|c| c.rect))
                        .or_else(|| self.hits.get(id).map(|h| h.rect))
                        .unwrap_or(Rect::ZERO);
                    self.open_peek_with_anchor(PeekTarget::Device(did), anchor);
                    actions.push(V2Action::OpenDevicePeek(did));
                }
                return;
            }
            if id == device_dock::ID_DEV_BYPASS_BASE.child(did) {
                dev.enabled = !dev.enabled;
                actions.push(V2Action::ToggleDeviceBypass(did));
                return;
            }
            if id == device_dock::ID_DEV_PRESET_BASE.child(did) {
                self.popover = if self.popover == ActivePopover::DevicePresetMenu(did) {
                    ActivePopover::None
                } else {
                    ActivePopover::DevicePresetMenu(did)
                };
                return;
            }
            if click_count >= 2 {
                for p in &mut dev.params {
                    if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                        || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                    {
                        if let Some(def) = knob_double_click_reset(click_count, p.default) {
                            p.value = def;
                            p.readout = format_param_readout(p, def);
                            actions.push(V2Action::SetDeviceParam {
                                device_id: did,
                                param_id: p.id,
                                param_key: p.key.clone(),
                                value: def,
                                phase: ControlPhase::End,
                            });
                        }
                        return;
                    }
                }
            }
            for (m, wave) in [
                OscWave::Saw,
                OscWave::Square,
                OscWave::Triangle,
                OscWave::Sine,
            ]
            .into_iter()
            .enumerate()
            {
                if id == device_dock::ID_WAVE_BASE.child(did * 16 + m as u64) {
                    dev.osc_wave = wave;
                    let (pid, pkey) = dev
                        .params
                        .iter()
                        .find(|p| p.key.contains("wave"))
                        .map_or((0, "waveform".to_owned()), |p| (p.id, p.key.clone()));
                    actions.push(V2Action::SetDeviceParam {
                        device_id: did,
                        param_id: pid,
                        param_key: pkey,
                        value: m as f32 / 3.0,
                        phase: ControlPhase::End,
                    });
                    return;
                }
            }
            for (m, fm) in [
                FilterMode::LowPass24,
                FilterMode::LowPass12,
                FilterMode::BandPass,
                FilterMode::HighPass,
            ]
            .into_iter()
            .enumerate()
            {
                if id == device_dock::ID_FILTER_BASE.child(did * 16 + m as u64) {
                    if dev.kind == DeviceKindVm::TiltEq {
                        dev.tilt_linear = m == 0;
                        actions.push(V2Action::SetDeviceParam {
                            device_id: did,
                            param_id: 0,
                            param_key: "tilt_mode".to_owned(),
                            value: m as f32,
                            phase: ControlPhase::End,
                        });
                    } else {
                        dev.filter_mode = fm;
                        actions.push(V2Action::SetDeviceParam {
                            device_id: did,
                            param_id: 0,
                            param_key: "filter_mode".to_owned(),
                            value: m as f32 / 3.0,
                            phase: ControlPhase::End,
                        });
                    }
                    return;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_chrome_click(
        &mut self,
        id: WidgetId,
        button: PointerButton,
        click_count: u8,
        arr_l: &Option<ArrangerLayout>,
        comp_l: &Option<CompLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if id == topbar::ID_MENU {
            self.popover = if self.popover == ActivePopover::FileMenu {
                ActivePopover::None
            } else {
                ActivePopover::FileMenu
            };
        } else if id == topbar::ID_EXPORT {
            self.popover = if self.popover == ActivePopover::ExportMenu {
                ActivePopover::None
            } else {
                ActivePopover::ExportMenu
            };
        } else if id == arranger::ID_ADD_TRACK {
            self.popover = if self.popover == ActivePopover::AddTrackMenu {
                ActivePopover::None
            } else {
                ActivePopover::AddTrackMenu
            };
        } else if id == inspector::ID_ADD_DEVICE {
            self.popover = if self.popover == ActivePopover::AddDeviceMenu {
                ActivePopover::None
            } else {
                ActivePopover::AddDeviceMenu
            };
        } else if id == inspector::ID_ADD_SEND {
            actions.push(V2Action::AddSend {
                track_id: self.vm.selected_track_id,
                target_track_id: None,
            });
        } else if id == arranger::ID_DEL_TRACK {
            actions.push(V2Action::DeleteSelectedTrack);
        } else if id == arranger::ID_DEL_CLIP {
            actions.push(V2Action::DeleteSelectedClip);
        } else if id == topbar::ID_REWIND {
            self.vm.playhead_tick = 0.0;
            actions.push(V2Action::SetPlayheadTick(0.0));
        } else if id == topbar::ID_PLAY {
            self.vm.playing = !self.vm.playing;
            actions.push(V2Action::TogglePlay);
        } else if id == topbar::ID_STOP {
            self.vm.playing = false;
            self.vm.recording = false;
            actions.push(V2Action::Stop);
        } else if id == topbar::ID_RECORD {
            self.vm.recording = !self.vm.recording;
            actions.push(V2Action::ToggleRecord);
        } else if id == topbar::ID_LOOP {
            self.vm.loop_enabled = !self.vm.loop_enabled;
            actions.push(V2Action::ToggleLoop);
        } else if id == topbar::ID_METRONOME {
            self.vm.metronome = !self.vm.metronome;
            actions.push(V2Action::ToggleMetronome);
        } else if id == topbar::ID_AUTOMATION || id == inspector::ID_INSP_AUTO_MODE {
            self.vm.automation_arm = !self.vm.automation_arm;
            actions.push(V2Action::ToggleAutomationArm);
        } else if id == topbar::ID_BPM_FIELD && click_count >= 2 {
            self.vm.bpm = 120.0;
            actions.push(V2Action::SetBpm {
                bpm: 120.0,
                phase: ControlPhase::End,
            });
        } else if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
            let next = if click_count >= 2 {
                0
            } else {
                match self.vm.groove_pct {
                    0..=12 => 25,
                    13..=37 => 50,
                    38..=60 => 66,
                    _ => 0,
                }
            };
            self.vm.groove_pct = next;
            actions.push(V2Action::SetGroovePct {
                pct: next,
                phase: ControlPhase::End,
            });
        } else if id == topbar::ID_UNDO {
            actions.push(V2Action::Undo);
        } else if id == topbar::ID_REDO {
            actions.push(V2Action::Redo);
        } else if id == topbar::ID_SAVE {
            actions.push(V2Action::Save);
        } else if id == topbar::ID_WIN_MIN {
            actions.push(V2Action::MinimizeWindow);
        } else if id == topbar::ID_WIN_MAX {
            actions.push(V2Action::MaximizeWindow);
        } else if id == topbar::ID_WIN_CLOSE {
            actions.push(V2Action::CloseWindow);
        } else if id == topbar::ID_LAYOUT_PRESET {
            self.popover = ActivePopover::None;
            if self.workspace.update(WorkspaceMsg::CycleTheme) {
                let next = self.workspace.theme;
                self.begin_theme_transition(next);
                actions.push(V2Action::SetTheme(next));
            }
        } else if id == topbar::ID_THEME_MENU_BTN {
            self.popover = if self.popover == ActivePopover::ThemeMenu {
                ActivePopover::None
            } else {
                ActivePopover::ThemeMenu
            };
        } else if id == footer::ID_ENGINE_GEAR {
            self.popover = if self.popover == ActivePopover::EngineMenu {
                ActivePopover::None
            } else {
                ActivePopover::EngineMenu
            };
        } else if id == footer::ID_VIEW_ARRANGE {
            self.switch_mode(ViewMode::Arrange, actions);
        } else if id == footer::ID_VIEW_MIX {
            self.switch_mode(ViewMode::Mix, actions);
        } else if id == footer::ID_VIEW_EDIT {
            self.switch_mode(ViewMode::Edit, actions);
        } else if id == footer::ID_TOGGLE_LEFT {
            self.popover = ActivePopover::None;
            self.workspace.update(WorkspaceMsg::ToggleLeft);
        } else if id == footer::ID_TOGGLE_BOTTOM {
            self.popover = ActivePopover::None;
            self.workspace.update(WorkspaceMsg::ToggleBottom);
        } else if id == footer::ID_TOGGLE_RIGHT {
            self.popover = ActivePopover::None;
            self.workspace.update(WorkspaceMsg::ToggleRight);
        } else if id == footer::ID_TOGGLE_COMP {
            let next = if self.vm.view_mode == ViewMode::Comp {
                ViewMode::Arrange
            } else {
                ViewMode::Comp
            };
            self.switch_mode(next, actions);
        } else if id == footer::ID_TOGGLE_LAYOUT_EDIT {
            self.workspace.update(WorkspaceMsg::ToggleLayoutEdit);
        } else if id == inspector::ID_TAB_INSPECTOR {
            self.workspace
                .update(WorkspaceMsg::SetLeftTab(LeftTab::Inspector));
        } else if id == inspector::ID_TAB_TRACK {
            self.workspace
                .update(WorkspaceMsg::SetLeftTab(LeftTab::Track));
        } else if id == inspector::ID_CLIP_SWATCH {
            self.vm.color_picker_open = !self.vm.color_picker_open;
        } else if id == inspector::ID_INSP_CLIP_LOOP || id == device_dock::ID_CLIP_DOCK_LOOP {
            let cid = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or(0, |c| c.id);
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                c.loop_enabled = !c.loop_enabled;
                let loop_enabled = c.loop_enabled;
                actions.push(V2Action::SetClipProperties {
                    clip_id: cid,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: Some(loop_enabled),
                    loop_bars: None,
                    gain_db: None,
                    transpose: None,
                    phase: ControlPhase::End,
                });
            }
        } else if (id == inspector::ID_INSP_CLIP_GAIN || id == device_dock::ID_CLIP_DOCK_GAIN)
            && click_count >= 2
        {
            let cid = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or(0, |c| c.id);
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                c.gain_db = 0.0;
                actions.push(V2Action::SetClipProperties {
                    clip_id: cid,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: None,
                    loop_bars: None,
                    gain_db: Some(0.0),
                    transpose: None,
                    phase: ControlPhase::End,
                });
            }
        } else if (id == inspector::ID_INSP_CLIP_TRANSPOSE
            || id == device_dock::ID_CLIP_DOCK_TRANSPOSE)
            && click_count >= 2
        {
            let cid = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or(0, |c| c.id);
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                c.transpose = 0;
                actions.push(V2Action::SetClipProperties {
                    clip_id: cid,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: None,
                    loop_bars: None,
                    gain_db: None,
                    transpose: Some(0),
                    phase: ControlPhase::End,
                });
            }
        } else if (id == device_dock::ID_CLIP_DOCK_FADE_IN
            || id == device_dock::ID_CLIP_DOCK_FADE_OUT
            || id == comping::ID_COMP_SCRUB_FADE_IN
            || id == comping::ID_COMP_SCRUB_FADE_OUT
            || id == comping::ID_COMP_SCRUB_GAIN)
            && click_count >= 2
        {
            let cid = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .map_or(0, |c| c.id);
            if id == comping::ID_COMP_SCRUB_GAIN {
                self.vm.comp_clip_gain_db = 0.0;
            } else if id == comping::ID_COMP_SCRUB_FADE_IN {
                self.vm.comp_fade_in_ms = 0.0;
            } else if id == comping::ID_COMP_SCRUB_FADE_OUT {
                self.vm.comp_fade_out_ms = 0.0;
            }
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                if id == comping::ID_COMP_SCRUB_GAIN {
                    c.gain_db = 0.0;
                } else if id == device_dock::ID_CLIP_DOCK_FADE_IN
                    || id == comping::ID_COMP_SCRUB_FADE_IN
                {
                    c.fade_in_ticks = 0.0;
                } else {
                    c.fade_out_ticks = 0.0;
                }
                actions.push(V2Action::SetCompClipFades {
                    clip_id: cid,
                    gain_db: c.gain_db,
                    fade_in_ticks: c.fade_in_ticks,
                    fade_out_ticks: c.fade_out_ticks,
                    phase: ControlPhase::End,
                });
            }
        } else if id == comping::ID_COMP_SCRUB_XFADE && click_count >= 2 {
            self.vm.comp_crossfade_ms = 12.0;
            self.emit_comp_settings(actions);
        } else if id == device_dock::ID_CLIP_DOCK_OPEN_EDIT {
            let is_midi = self
                .vm
                .selected_clip()
                .or_else(|| self.vm.clips.first())
                .is_some_and(|c| c.kind == ClipKindVm::Midi);
            let target = if is_midi {
                ViewMode::Edit
            } else {
                ViewMode::Comp
            };
            self.switch_mode(target, actions);
        } else if id == inspector::ID_INSP_QUANTIZE {
            let next = cycle_str(SNAP_DIVISIONS, &self.vm.snap_label);
            self.vm.snap_label = next.clone();
            actions.push(V2Action::SetSnapDivision(next));
        } else if id == inspector::ID_INSP_IO_IN {
            let tid = self.vm.selected_track_id;
            if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                let next = cycle_str(INPUT_OPTIONS, &tr.input_label);
                tr.input_label = next.clone();
                actions.push(V2Action::SetTrackInput {
                    track_id: tid,
                    input_label: next,
                });
            }
        } else if id == inspector::ID_INSP_IO_OUT {
            let tid = self.vm.selected_track_id;
            let mut opts: Vec<String> = vec![
                "Master".to_owned(),
                "输出 1–2".to_owned(),
                "无输出".to_owned(),
            ];
            for g in &self.vm.tracks {
                if g.kind == TrackKindVm::Group && g.id != tid && !opts.contains(&g.name) {
                    opts.push(g.name.clone());
                }
            }
            if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                let idx = opts
                    .iter()
                    .position(|s| s == &tr.routing_label)
                    .unwrap_or(0);
                let next = opts[(idx + 1) % opts.len()].clone();
                tr.routing_label = next.clone();
                actions.push(V2Action::SetTrackOutput {
                    track_id: tid,
                    output_label: next,
                });
            }
        } else if id == inspector::ID_INSP_AUTO_TARGET {
            let tid = self.vm.selected_track_id;
            if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                let param = if tr.auto_targets.is_empty() {
                    if tr.auto_label == "Pan" {
                        "Volume".to_owned()
                    } else {
                        "Pan".to_owned()
                    }
                } else {
                    let idx = tr
                        .auto_targets
                        .iter()
                        .position(|s| s == &tr.auto_label)
                        .unwrap_or(0);
                    tr.auto_targets[(idx + 1) % tr.auto_targets.len()].clone()
                };
                tr.auto_label = param.clone();
                tr.auto_open = true;
                actions.push(V2Action::SelectTrackAutomationTarget {
                    track_id: tid,
                    param,
                });
            }
        } else if id == device_dock::ID_TAB_DEVICES {
            self.workspace
                .update(WorkspaceMsg::SetBottomTab(BottomTab::Devices));
        } else if id == device_dock::ID_TAB_CLIP {
            self.workspace
                .update(WorkspaceMsg::SetBottomTab(BottomTab::Clip));
        } else if id == device_dock::ID_TAB_MIXER {
            self.workspace
                .update(WorkspaceMsg::SetBottomTab(BottomTab::Mixer));
        } else if id == device_dock::ID_MIX_TOGGLE_IO {
            self.vm.mixer_show_io = !self.vm.mixer_show_io;
        } else if id == device_dock::ID_MIX_TOGGLE_SENDS {
            self.vm.mixer_show_sends = !self.vm.mixer_show_sends;
        } else if id == device_dock::ID_MIX_TOGGLE_INSERTS {
            self.vm.mixer_show_inserts = !self.vm.mixer_show_inserts;
        } else if id == sidebar::ID_TAB_ASSISTANT {
            self.workspace
                .update(WorkspaceMsg::SetRightTab(RightTab::Assistant));
        } else if id == sidebar::ID_TAB_BROWSER {
            self.workspace
                .update(WorkspaceMsg::SetRightTab(RightTab::Browser));
        } else if id == sidebar::ID_TAB_PROJECT {
            self.workspace
                .update(WorkspaceMsg::SetRightTab(RightTab::Project));
        } else if id == arranger::ID_TOOL_PTR || id == piano_roll::ID_PR_SELECT {
            self.vm.edit_tool = EditTool::Pointer;
        } else if id == arranger::ID_TOOL_DRAW || id == piano_roll::ID_PR_DRAW {
            self.vm.edit_tool = EditTool::Draw;
        } else if id == arranger::ID_TOOL_SLICE || id == piano_roll::ID_PR_SLICE {
            self.vm.edit_tool = EditTool::Slice;
        } else if id == arranger::ID_SNAP_TOGGLE {
            if self.input.mods.shift || button == PointerButton::Secondary {
                let next = cycle_str(SNAP_DIVISIONS, &self.vm.snap_label);
                self.vm.snap_label = next.clone();
                self.vm.arr_snap_enabled = true;
                actions.push(V2Action::SetSnapDivision(next));
            } else {
                self.vm.arr_snap_enabled = !self.vm.arr_snap_enabled;
            }
        } else if id == arranger::ID_GRID_CYCLE {
            let next = cycle_str(GRID_DIVISIONS, &self.vm.grid_label);
            self.vm.grid_label = next.clone();
            actions.push(V2Action::SetGridDivision(next));
        } else if id == arranger::ID_FOLLOW {
            self.vm.follow_playhead = !self.vm.follow_playhead;
        } else if id == arranger::ID_ZOOM_OUT {
            self.vm.visible_bars = (self.vm.visible_bars + 4).min(48);
        } else if id == arranger::ID_ZOOM_IN {
            self.vm.visible_bars = self.vm.visible_bars.saturating_sub(4).max(8);
        } else if id == arranger::ID_SPLIT {
            actions.push(V2Action::SplitSelectedClip);
        } else if id == arranger::ID_DUP {
            actions.push(V2Action::DuplicateSelectedClip);
        } else if id == arranger::ID_CONSOLIDATE {
            actions.push(V2Action::ConsolidateSelectedClips);
        } else if id == arranger::ID_QUANTIZE {
            if self.vm.view_mode == ViewMode::Edit && self.vm.selected_clip_id != 0 {
                actions.push(V2Action::QuantizeNotes {
                    clip_id: self.vm.selected_clip_id,
                });
            } else {
                actions.push(V2Action::QuantizeSelection);
            }
        } else if id == arranger::ID_BOUNCE {
            actions.push(V2Action::BounceSelectionOrTrack);
        } else if id == arranger::ID_MINIMAP {
            if let (Some(al), Some(pos)) = (arr_l, self.last_press_pos) {
                self.scrub_minimap_to(al, pos.x, actions);
            }
        } else if id == arranger::ID_TIMELINE {
            if self.vm.edit_tool == EditTool::Draw {
                if let (Some(al), Some(pos)) = (arr_l, self.last_press_pos) {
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
                        let start_tick = if self.vm.arr_snap_enabled && !self.input.mods.shift {
                            let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                            al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                        } else {
                            raw_tick
                        };
                        let length_ticks = self.vm.bar_ticks();
                        actions.push(V2Action::CreateClip {
                            track_id: row.track_id,
                            start_tick,
                            length_ticks,
                        });
                    }
                }
            }
        } else if id == comping::ID_COMP_FLATTEN {
            actions.push(V2Action::FlattenComp);
        } else if id == comping::ID_COMP_NEW_CLIP {
            actions.push(V2Action::BounceCompNewClip);
        } else if id == comping::ID_COMP_RULER {
            if let (Some(cl), Some(pos)) = (comp_l, self.last_press_pos) {
                let tick = comping::comp_x_to_tick(cl, pos.x);
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
        } else if id == comping::ID_COMP_ZOOM_WAVE {
            if let (Some(cl), Some(pos)) = (comp_l, self.last_press_pos) {
                let tick = comping::comp_zoom_x_to_tick(cl, pos.x);
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
        } else if id == comping::ID_COMP_XFADE_BADGE {
            let existing = self
                .workspace
                .peeks
                .iter()
                .find(|p| matches!(p.target, PeekTarget::Crossfade(_)))
                .map(|p| p.id);
            if let Some(pid) = existing {
                self.workspace.update(WorkspaceMsg::ClosePeek(pid));
            } else {
                let anchor = comp_l
                    .as_ref()
                    .map(|c| c.xfade_anchor)
                    .unwrap_or(Rect::ZERO);
                self.open_peek_with_anchor(PeekTarget::Crossfade(1), anchor);
            }
        } else if id == comping::ID_COMP_MODE_COMP {
            self.vm.comp_mode = CompToolMode::Comp;
        } else if id == comping::ID_COMP_MODE_AUDITION {
            self.vm.comp_mode = CompToolMode::Audition;
        } else if id == comping::ID_COMP_MODE_TRIM {
            self.vm.comp_mode = CompToolMode::Trim;
        } else if id == comping::ID_COMP_AUTO_XFADE {
            self.vm.comp_auto_xfade = !self.vm.comp_auto_xfade;
            self.emit_comp_settings(actions);
        } else if id == comping::ID_COMP_HIDE_UNUSED {
            self.vm.comp_hide_unused = !self.vm.comp_hide_unused;
            self.emit_comp_settings(actions);
        } else if id == comping::ID_COMP_FOLLOW {
            self.vm.follow_playhead = !self.vm.follow_playhead;
            self.vm.comp_follow = self.vm.follow_playhead;
        } else if id == comping::ID_COMP_AUDITION {
            self.vm.comp_audition = !self.vm.comp_audition;
            let lane_index = self.vm.comp_audition.then_some(0);
            actions.push(V2Action::AuditionTakeLane {
                track_id: self.vm.selected_track_id,
                lane_index,
            });
        } else if id == comping::ID_COMP_ZOOM_TRANSIENT {
            self.vm.comp_zoom_tab = CompZoomTab::Transient;
        } else if id == comping::ID_COMP_ZOOM_ZERO {
            self.vm.comp_zoom_tab = CompZoomTab::ZeroCrossing;
        } else if id == comping::ID_COMP_ZOOM_SPECTRUM {
            self.vm.comp_zoom_tab = CompZoomTab::Spectrum;
        } else if id == sidebar::ID_SEARCH_CLEAR {
            self.vm.browser_query.clear();
            self.vm.browser_scroll_y = 0.0;
            actions.push(V2Action::SetBrowserQuery(String::new()));
        } else if id == sidebar::ID_SUBCAT_ALL {
            self.vm.browser_category = BrowserCategory::Devices;
            self.vm.browser_scroll_y = 0.0;
            actions.push(V2Action::SetBrowserCategory(BrowserCategory::Devices));
        } else if id == sidebar::ID_SUBCAT_INSTRUMENTS {
            self.vm.browser_category = BrowserCategory::Instruments;
            self.vm.browser_scroll_y = 0.0;
            actions.push(V2Action::SetBrowserCategory(BrowserCategory::Instruments));
        } else if id == sidebar::ID_SUBCAT_EFFECTS {
            self.vm.browser_category = BrowserCategory::Effects;
            self.vm.browser_scroll_y = 0.0;
            actions.push(V2Action::SetBrowserCategory(BrowserCategory::Effects));
        } else if id == sidebar::ID_ASSISTANT_SEND || id == sidebar::ID_ASSISTANT_APPLY {
            let prompt = self.vm.assistant_prompt.trim().to_owned();
            if !prompt.is_empty() {
                actions.push(V2Action::RunAssistantPrompt(prompt));
            }
        } else if id == sidebar::ID_ASSISTANT_DISMISS {
            self.vm.assistant_response.clear();
        } else if id == sidebar::ID_PROJ_SAVE {
            actions.push(V2Action::Save);
        } else if id == sidebar::ID_PROJ_EXPORT_WAV {
            actions.push(V2Action::ExportWav { path: None });
        } else if id == sidebar::ID_PROJ_EXPORT_MIDI {
            actions.push(V2Action::ExportMidi { path: None });
        } else if id == sidebar::ID_PROJ_EXPORT_DAWPROJECT {
            actions.push(V2Action::ExportDawproject { path: None });
        } else {
            if let Some(cl) = comp_l {
                for &(seam_idx, anchor) in &cl.xfade_badges {
                    if id == comping::ID_COMP_XFADE_BADGE_BASE.child(seam_idx as u64) {
                        let target_id = (seam_idx + 1) as u64;
                        let existing = self
                            .workspace
                            .peeks
                            .iter()
                            .find(|p| p.target == PeekTarget::Crossfade(target_id))
                            .map(|p| p.id);
                        if let Some(pid) = existing {
                            self.workspace.update(WorkspaceMsg::ClosePeek(pid));
                        } else {
                            self.open_peek_with_anchor(PeekTarget::Crossfade(target_id), anchor);
                        }
                        return true;
                    }
                }
            }
            for (idx, take) in self.vm.comp_takes.iter().enumerate() {
                if id == comping::ID_COMP_TAKE_SOLO_BASE.child(take.id)
                    || id == comping::ID_COMP_TAKE_BASE.child(take.id)
                {
                    let next_solo = !take.solo;
                    for (j, t) in self.vm.comp_takes.iter_mut().enumerate() {
                        t.solo = next_solo && j == idx;
                    }
                    actions.push(V2Action::AuditionTakeLane {
                        track_id: self.vm.selected_track_id,
                        lane_index: next_solo.then_some(idx),
                    });
                    return true;
                }
            }
            for (i, &(_, prompt)) in sidebar::ASSISTANT_QUICK_PROMPTS.iter().enumerate() {
                if id == sidebar::ID_ASSISTANT_ACTION_BASE.child(i as u64) {
                    self.vm.assistant_prompt = prompt.to_owned();
                    actions.push(V2Action::RunAssistantPrompt(prompt.to_owned()));
                    return true;
                }
            }
            for tr in &self.vm.tracks {
                if id == sidebar::ID_PROJ_TRACK_BASE.child(tr.id) {
                    let tid = tr.id;
                    self.vm.selected_track_id = tid;
                    actions.push(V2Action::SelectTrack(tid));
                    return true;
                }
            }
            for dev in &mut self.vm.devices {
                let did = dev.id;
                if id == sidebar::ID_PROJ_DEVICE_BASE.child(did) {
                    self.vm.selected_device_id = did;
                    actions.push(V2Action::SelectDevice(did));
                    return true;
                }
                if id == sidebar::ID_PROJ_DEVICE_BYPASS_BASE.child(did) {
                    dev.enabled = !dev.enabled;
                    actions.push(V2Action::ToggleDeviceBypass(did));
                    return true;
                }
            }
            for (i, cat) in [
                BrowserCategory::Devices,
                BrowserCategory::Presets,
                BrowserCategory::Samples,
                BrowserCategory::Clips,
                BrowserCategory::Files,
            ]
            .into_iter()
            .enumerate()
            {
                if id == sidebar::ID_CAT_BASE.child(i as u64) {
                    self.vm.browser_category = cat;
                    self.vm.browser_scroll_y = 0.0;
                    actions.push(V2Action::SetBrowserCategory(cat));
                    return true;
                }
            }
            if let Some((item_id, item_name, item_sub, item_cat)) = self
                .vm
                .browser_items
                .iter()
                .find(|item| {
                    id == sidebar::ID_ITEM_BASE.child(item.id)
                        || id == sidebar::ID_ITEM_AUDITION_BASE.child(item.id)
                })
                .map(|i| (i.id, i.name.clone(), i.subtitle.clone(), i.category))
            {
                let audition_btn = id == sidebar::ID_ITEM_AUDITION_BASE.child(item_id);
                for it in &mut self.vm.browser_items {
                    it.selected = it.id == item_id;
                }
                if audition_btn && self.auditioning_browser_item == Some(item_id) {
                    self.auditioning_browser_item = None;
                    self.workspace.hover_hint = Some(format!("停止试听 › {item_name}"));
                } else {
                    self.auditioning_browser_item = Some(item_id);
                    let hint = if audition_btn
                        || matches!(
                            item_cat,
                            BrowserCategory::Samples
                                | BrowserCategory::Clips
                                | BrowserCategory::Files
                        )
                    {
                        format!("试听 › {item_name} ({item_sub}) · 双击或拖拽到轨道插入")
                    } else {
                        format!("{item_name} ({item_sub}) · 双击或拖拽插入")
                    };
                    self.workspace.hover_hint = Some(hint);
                }
                if !audition_btn && click_count >= 2 {
                    actions.push(V2Action::TriggerBrowserItem(item_id));
                }
                return true;
            }
            return false;
        }
        true
    }

    pub(crate) fn scrub_minimap_to(
        &mut self,
        al: &ArrangerLayout,
        pos_x: f32,
        actions: &mut Vec<V2Action>,
    ) {
        let mm = al.minimap_rect;
        let map_x = mm.x + TRACK_HEADER_W + 6.0;
        let map_w = (mm.width - TRACK_HEADER_W - 12.0).max(20.0);
        let frac = ((pos_x - map_x) / map_w).clamp(0.0, 1.0);
        let bar = self.vm.bar_ticks();
        let max_clip_end = self
            .vm
            .clips
            .iter()
            .map(|c| c.start_tick + c.length_ticks)
            .fold(0.0_f64, f64::max);
        let total_ticks = max_clip_end
            .max(f64::from(self.vm.visible_bars.max(8)) * bar)
            .max(self.vm.loop_end_tick)
            .max(bar);
        let tick = (f64::from(frac) * total_ticks).max(0.0);
        self.vm.playhead_tick = tick;
        let visible_span = f64::from(self.vm.visible_bars.max(4)) * bar;
        if tick < self.vm.arranger_origin_tick
            || tick > self.vm.arranger_origin_tick + visible_span
        {
            self.vm.arranger_origin_tick = (tick - visible_span * 0.25).max(0.0);
        }
        actions.push(V2Action::SetPlayheadTick(tick));
    }

    pub(crate) fn upsert_piano_roll_auto_point(&mut self, tick: f64, value: f32) {
        upsert_auto_point(&mut self.vm.piano_roll_auto, tick, value);
        let tid = self.vm.selected_track_id;
        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
            upsert_auto_point(&mut tr.auto_points, tick, value);
        }
    }

    fn handle_peek_click(
        &mut self,
        id: WidgetId,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if id == peek::ID_XFADE_CURVE_EQ {
            self.vm.comp_curve = CrossfadeCurve::EqualPower;
            self.emit_comp_settings(actions);
            return true;
        }
        if id == peek::ID_XFADE_CURVE_LIN {
            self.vm.comp_curve = CrossfadeCurve::Linear;
            self.emit_comp_settings(actions);
            return true;
        }
        if id == peek::ID_XFADE_ZERO {
            self.vm.comp_zero_cross = !self.vm.comp_zero_cross;
            self.emit_comp_settings(actions);
            return true;
        }
        for pl in peek_ls {
            if id == peek::ID_PEEK_CLOSE_BASE.child(pl.id) {
                self.workspace.update(WorkspaceMsg::ClosePeek(pl.id));
                return true;
            }
            if id == peek::ID_PEEK_PIN_BASE.child(pl.id) {
                let cur = self
                    .workspace
                    .peeks
                    .iter()
                    .find(|p| p.id == pl.id)
                    .is_some_and(|p| p.pinned);
                self.workspace.update(WorkspaceMsg::PinPeek(pl.id, !cur));
                return true;
            }
            if id == peek::ID_PEEK_PROMOTE_BASE.child(pl.id) {
                self.workspace.update(WorkspaceMsg::PromotePeek(pl.id));
                if matches!(pl.target, PeekTarget::Clip(_)) {
                    self.switch_mode(ViewMode::Edit, actions);
                }
                return true;
            }
        }
        false
    }
}

pub(crate) fn upsert_auto_point(points: &mut Vec<AutoPointVm>, tick: f64, value: f32) {
    let val = value.clamp(0.0, 1.0);
    if let Some(existing) = points.iter_mut().find(|p| (p.tick - tick).abs() < 60.0) {
        existing.tick = tick;
        existing.value = val;
    } else {
        points.push(AutoPointVm { tick, value: val });
        points.sort_by(|a, b| a.tick.total_cmp(&b.tick));
    }
}
