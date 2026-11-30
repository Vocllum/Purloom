//! Click dispatch helpers for `V2Workbench`.

use purloom_ui_core::{
    BottomTab, LeftTab, PeekState, PeekTarget, PointerButton, RightTab, WidgetId, WorkspaceMsg,
};
use purloom_widgets::{knob_double_click_reset, FilterMode, OscWave};

use crate::arranger::{self, ArrangerLayout};
use crate::comping;
use crate::device_dock;
use crate::footer;
use crate::inspector;
use crate::mixer;
use crate::peek::{self, PeekLayout};
use crate::piano_roll::{self, grid_pos_to_note, PianoRollLayout};
use crate::shell::{
    color_picker_swatch_color, ActivePopover, V2Workbench, ADD_DEVICE_MENU_ITEMS, ID_COLOR_APPLY_TRACK,
    ID_COLOR_DEFAULT, ID_COLOR_SWATCH_BASE, ID_MENU_ITEM_BASE, ID_POPOVER_BG,
};
use crate::sidebar;
use crate::snapshot::{
    BrowserCategory, ControlPhase, CrossfadeCurve, DeviceKindVm, EditTool, ExprLaneKind,
    TrackKindVm, V2Action, ViewMode,
};
use crate::topbar;

impl V2Workbench {
    pub(crate) fn switch_mode(&mut self, mode: ViewMode, actions: &mut Vec<V2Action>) {
        self.set_view_mode(mode);
        actions.push(V2Action::SetViewMode(mode));
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_click(
        &mut self,
        id: WidgetId,
        button: PointerButton,
        click_count: u8,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        if self.handle_popover_click(id, actions) {
            return;
        }
        if self.handle_chrome_click(id, click_count, actions)
            || self.handle_peek_click(id, peek_ls, actions)
        {
            return;
        }
        if self.handle_piano_roll_click(id, button, click_count, pr_l, actions) {
            return;
        }
        if self.handle_track_click(id, click_count, actions) {
            return;
        }
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                let cid = clip.id;
                self.vm.selected_clip_id = cid;
                self.vm.selected_track_id = clip.track_id;
                if click_count >= 2 {
                    self.workspace.bottom_open = true;
                    self.workspace.bottom_tab = BottomTab::Clip;
                    actions.push(V2Action::OpenClipInDock(cid));
                } else if self.input.mods.shift {
                    let pid = self.next_peek_id;
                    self.next_peek_id += 1;
                    self.workspace.update(WorkspaceMsg::OpenPeek(PeekState::new(
                        pid,
                        PeekTarget::Clip(cid),
                        [0.0; 4],
                    )));
                    actions.push(V2Action::OpenClipPeek(cid));
                } else if self.vm.edit_tool == EditTool::Slice {
                    actions.push(V2Action::SelectClip(cid));
                    if let (Some(al), Some(pos)) = (arr_l, self.last_press_pos) {
                        let tick = al.viewport.x_to_tick(pos.x).max(0.0);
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
        self.handle_device_click(id, click_count, actions);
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
                if let Some(c) = self
                    .vm
                    .clips
                    .iter_mut()
                    .find(|c| c.id == self.vm.selected_clip_id)
                {
                    c.custom_color = None;
                }
                self.vm.color_picker_open = false;
                return true;
            }
            for i in 0..16 {
                if id == ID_COLOR_SWATCH_BASE.child(i as u64) {
                    let (col, hue) = color_picker_swatch_color(self.workspace.theme, i);
                    let tid = self.vm.selected_track_id;
                    let cid = self.vm.selected_clip_id;
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                        c.custom_color = Some(col);
                        c.hue = hue;
                    }
                    if self.vm.color_apply_to_track {
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                            tr.hue = hue;
                        }
                        for c in self.vm.clips.iter_mut().filter(|c| c.track_id == tid) {
                            c.custom_color = Some(col);
                            c.hue = hue;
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
        if let Some(pos) = self.vm.midi_notes.iter().position(|n| id == piano_roll::ID_PR_NOTE_BASE.child(n.id)) {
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
                    let (start_tick, key) = grid_pos_to_note(pl, pos, 0.5);
                    actions.push(V2Action::AddNote {
                        clip_id: cid,
                        start_tick,
                        length_ticks: 480,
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
        false
    }

    fn handle_track_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if click_count >= 2 {
            for tr in &mut self.vm.tracks {
                let tid = tr.id;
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
        }
        false
    }

    fn handle_device_click(&mut self, id: WidgetId, click_count: u8, actions: &mut Vec<V2Action>) {
        for dev in &mut self.vm.devices {
            let did = dev.id;
            if id == device_dock::ID_DEV_CARD_BASE.child(did)
                || id == inspector::ID_DEVICE_ROW_BASE.child(did)
            {
                self.vm.selected_device_id = did;
                actions.push(V2Action::SelectDevice(did));
                if click_count >= 2 || self.input.mods.shift {
                    let pid = self.next_peek_id;
                    self.next_peek_id += 1;
                    self.workspace.update(WorkspaceMsg::OpenPeek(PeekState::new(
                        pid,
                        PeekTarget::Device(did),
                        [0.0; 4],
                    )));
                    actions.push(V2Action::OpenDevicePeek(did));
                }
                return;
            }
            if id == device_dock::ID_DEV_BYPASS_BASE.child(did) {
                dev.enabled = !dev.enabled;
                actions.push(V2Action::ToggleDeviceBypass(did));
                return;
            }
            if click_count >= 2 {
                for p in &mut dev.params {
                    if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                        || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                    {
                        if let Some(def) = knob_double_click_reset(click_count, p.default) {
                            p.value = def;
                            p.readout = format!("{:.0}%", def * 100.0);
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

    fn handle_chrome_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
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
        } else if id == topbar::ID_AUTOMATION {
            self.vm.automation_arm = !self.vm.automation_arm;
            actions.push(V2Action::ToggleAutomationArm);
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
        } else if id == topbar::ID_LAYOUT_PRESET || id == footer::ID_ENGINE_GEAR {
            if self.workspace.update(WorkspaceMsg::CycleTheme) {
                self.theme_epoch = self.theme_epoch.wrapping_add(1);
                actions.push(V2Action::SetTheme(self.workspace.theme));
            }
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
        } else if id == device_dock::ID_TAB_DEVICES {
            self.workspace
                .update(WorkspaceMsg::SetBottomTab(BottomTab::Devices));
        } else if id == device_dock::ID_TAB_CLIP {
            self.workspace
                .update(WorkspaceMsg::SetBottomTab(BottomTab::Clip));
        } else if id == device_dock::ID_TAB_MIXER {
            self.workspace
                .update(WorkspaceMsg::SetBottomTab(BottomTab::Mixer));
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
        } else if id == comping::ID_COMP_FLATTEN {
            actions.push(V2Action::FlattenComp);
        } else if id == comping::ID_COMP_NEW_CLIP {
            actions.push(V2Action::BounceCompNewClip);
        } else if id == sidebar::ID_SEARCH_CLEAR {
            self.vm.browser_query.clear();
            actions.push(V2Action::SetBrowserQuery(String::new()));
        } else {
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
                    actions.push(V2Action::SetBrowserCategory(cat));
                    return true;
                }
            }
            for item in &mut self.vm.browser_items {
                if id == sidebar::ID_ITEM_BASE.child(item.id) {
                    let item_id = item.id;
                    for it in &mut self.vm.browser_items {
                        it.selected = it.id == item_id;
                    }
                    if click_count >= 2 {
                        actions.push(V2Action::TriggerBrowserItem(item_id));
                    }
                    return true;
                }
            }
            return false;
        }
        true
    }

    fn handle_peek_click(
        &mut self,
        id: WidgetId,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if id == peek::ID_XFADE_CURVE_EQ {
            self.vm.comp_curve = CrossfadeCurve::EqualPower;
            return true;
        }
        if id == peek::ID_XFADE_CURVE_LIN {
            self.vm.comp_curve = CrossfadeCurve::Linear;
            return true;
        }
        if id == peek::ID_XFADE_ZERO {
            self.vm.comp_zero_cross = !self.vm.comp_zero_cross;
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
