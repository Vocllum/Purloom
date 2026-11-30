//! Click dispatch helpers for `V2Workbench`.

use purloom_ui_core::{
    BottomTab, LeftTab, PeekState, PeekTarget, RightTab, WidgetId, WorkspaceMsg,
};
use purloom_widgets::{knob_double_click_reset, FilterMode, OscWave};

use crate::arranger;
use crate::comping;
use crate::device_dock;
use crate::footer;
use crate::inspector;
use crate::mixer;
use crate::peek::{self, PeekLayout};
use crate::piano_roll;
use crate::shell::V2Workbench;
use crate::sidebar;
use crate::snapshot::{BrowserCategory, CrossfadeCurve, EditTool, V2Action, ViewMode};
use crate::topbar;

impl V2Workbench {
    pub(crate) fn switch_mode(&mut self, mode: ViewMode, actions: &mut Vec<V2Action>) {
        self.set_view_mode(mode);
        actions.push(V2Action::SetViewMode(mode));
    }

    pub(crate) fn handle_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        if self.handle_chrome_click(id, actions) || self.handle_peek_click(id, peek_ls, actions) {
            return;
        }
        if self.handle_track_click(id, actions) {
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
                } else {
                    actions.push(V2Action::SelectClip(cid));
                }
                return;
            }
        }
        self.handle_device_click(id, click_count, actions);
    }

    fn handle_track_click(&mut self, id: WidgetId, actions: &mut Vec<V2Action>) -> bool {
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
                        if let Some(def) = knob_double_click_reset(click_count, p.default_value) {
                            p.value = def;
                            actions.push(V2Action::SetDeviceParam {
                                device_id: did,
                                param_id: p.id,
                                value: def,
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
                if did == 1 && id == device_dock::ID_WAVE_BASE.child(m as u64) {
                    dev.osc_wave = wave;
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
                    dev.filter_mode = fm;
                    return;
                }
            }
        }
    }

    fn handle_chrome_click(&mut self, id: WidgetId, actions: &mut Vec<V2Action>) -> bool {
        if id == topbar::ID_REWIND {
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
        } else if id == topbar::ID_AUTOMATION {
            self.vm.automation_arm = !self.vm.automation_arm;
        } else if id == topbar::ID_UNDO {
            actions.push(V2Action::Undo);
        } else if id == topbar::ID_REDO {
            actions.push(V2Action::Redo);
        } else if id == topbar::ID_SAVE {
            actions.push(V2Action::Save);
        } else if id == topbar::ID_EXPORT {
            actions.push(V2Action::Export);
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
            self.workspace.update(WorkspaceMsg::ToggleLeft);
        } else if id == footer::ID_TOGGLE_BOTTOM {
            self.workspace.update(WorkspaceMsg::ToggleBottom);
        } else if id == footer::ID_TOGGLE_RIGHT {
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
