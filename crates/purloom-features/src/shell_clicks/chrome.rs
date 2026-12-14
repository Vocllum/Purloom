//! Topbar, sidebar, inspector, and footer chrome click handlers.

use purloom_ui_core::{BottomTab, RightTab, WidgetId, WorkspaceMsg};

use crate::actions_menu::{self, ACTION_TILES};
use crate::device_dock;
use crate::footer;
use crate::inspector;
use crate::shell::{
    ActivePopover, V2Workbench, ID_COMMAND_BAR_ACTION_BASE, ID_COMMAND_BAR_BG,
    ID_COMMAND_BAR_CLOSE, ID_COMMAND_BAR_SEND,
};
use crate::sidebar;
use crate::snapshot::{
    BrowserCategory, ControlPhase, EditTool, HistogramTargetKind, V2Action, ViewMode,
};
use crate::topbar;

impl V2Workbench {
    pub(super) fn handle_chrome_click(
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
            let bars = self.vm.settings.count_in_bars;
            let count_in = !self.vm.recording && self.input.mods.shift && bars > 0;
            self.vm.recording = !self.vm.recording;
            if count_in {
                actions.push(V2Action::TriggerCountInRecord { bars });
            } else {
                actions.push(V2Action::ToggleRecord);
            }
        } else if id == topbar::ID_LOOP {
            self.vm.loop_enabled = !self.vm.loop_enabled;
            actions.push(V2Action::ToggleLoop);
        } else if id == topbar::ID_METRONOME {
            self.vm.metronome = !self.vm.metronome;
            actions.push(V2Action::ToggleMetronome);
        } else if id == topbar::ID_AUTOMATION {
            let next = !self.vm.automation_arm;
            self.vm.automation_arm = next;
            self.vm.auto_write_mode = if next {
                if self.vm.auto_write_mode == topbar::TopBarAutoMode::Read {
                    topbar::TopBarAutoMode::Touch
                } else {
                    self.vm.auto_write_mode
                }
            } else {
                topbar::TopBarAutoMode::Read
            };
            actions.push(V2Action::ToggleAutomationArm);
        } else if id == inspector::ID_INSP_AUTO_MODE {
            self.popover = if self.popover == ActivePopover::AutoModeMenu {
                ActivePopover::None
            } else {
                ActivePopover::AutoModeMenu
            };
        } else if id == topbar::ID_CAPTURE_MIDI {
            actions.push(V2Action::CaptureMidi);
        } else if id == topbar::ID_AUTO_MODE {
            self.popover = if self.popover == ActivePopover::TopBarAutoModeMenu {
                ActivePopover::None
            } else {
                ActivePopover::TopBarAutoModeMenu
            };
        } else if id == topbar::ID_FREEZE_TRACK {
            actions.push(V2Action::ToggleFreezeSelectedTrack);
        } else if id == topbar::ID_TOPBAR_ACTIONS {
            self.toggle_actions_menu();
        } else if id == topbar::ID_ASSISTANT {
            self.popover = ActivePopover::None;
            self.workspace
                .update(WorkspaceMsg::SetRightTab(RightTab::Assistant));
        } else if id == topbar::ID_TOPBAR_COMMAND_BAR {
            if self.command_bar_open {
                self.close_command_bar();
            } else {
                self.open_command_bar();
            }
        } else if id == actions_menu::ID_ACTIONS_MENU_BG {
            return true;
        } else if id == topbar::ID_SETTINGS {
            self.open_preferences(0);
            actions.push(V2Action::OpenSettings(
                crate::dialogs_settings::SettingsTab::General,
            ));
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
            if self.launcher_in_left_slot {
                self.set_launcher_open(false);
                if !self.workspace.left_open {
                    self.workspace.update(WorkspaceMsg::ToggleLeft);
                }
            } else {
                self.workspace.update(WorkspaceMsg::ToggleLeft);
            }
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
        } else if inspector::handle_panel_click(id, &mut self.workspace, &self.vm) {
            if id != inspector::ID_TAB_TRACK && id != inspector::ID_TAB_INSPECTOR {
                actions.push(V2Action::SaveInspectorLayout);
            }
            self.popover = ActivePopover::None;
            self.vm.color_picker_open = false;
        } else if id == inspector::ID_CLIP_SWATCH {
            self.vm.color_picker_open = !self.vm.color_picker_open;
        } else if id == inspector::ID_INSP_CLIP_LOOP || id == device_dock::ID_CLIP_DOCK_LOOP {
            let cid = self.vm.clip_edit_target().map_or(0, |c| c.id);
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
            let cid = self.vm.clip_edit_target().map_or(0, |c| c.id);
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
            let cid = self.vm.clip_edit_target().map_or(0, |c| c.id);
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
        } else if id == inspector::ID_INSP_QUANTIZE {
            self.popover = if self.popover == ActivePopover::QuantizeMenu {
                ActivePopover::None
            } else {
                ActivePopover::QuantizeMenu
            };
        } else if id == inspector::ID_INSP_IO_IN {
            self.popover = if self.popover == ActivePopover::IoInMenu {
                ActivePopover::None
            } else {
                ActivePopover::IoInMenu
            };
        } else if id == inspector::ID_INSP_IO_MIDI_IN {
            self.popover = if self.popover == ActivePopover::IoMidiInMenu {
                ActivePopover::None
            } else {
                ActivePopover::IoMidiInMenu
            };
        } else if id == inspector::ID_INSP_IO_AUDIO_IN {
            self.popover = if self.popover == ActivePopover::IoAudioInMenu {
                ActivePopover::None
            } else {
                ActivePopover::IoAudioInMenu
            };
        } else if id == inspector::ID_INSP_IO_OUT {
            self.popover = if self.popover == ActivePopover::IoOutMenu {
                ActivePopover::None
            } else {
                ActivePopover::IoOutMenu
            };
        } else if id == inspector::ID_INSP_AUTO_TARGET {
            self.popover = if self.popover == ActivePopover::AutoTargetMenu {
                ActivePopover::None
            } else {
                ActivePopover::AutoTargetMenu
            };
        } else if let Some((_, tab, _)) = sidebar::TABS.into_iter().find(|item| item.0 == id) {
            if self.workspace.right_tab != tab {
                self.workspace.update(WorkspaceMsg::SetRightTab(tab));
            }
        } else if id == sidebar::ID_ASSISTANT_EXPAND {
            self.open_command_bar();
        } else if id == sidebar::ID_ASSISTANT_CLEAR {
            self.vm.assistant_prompt.clear();
            self.input
                .set_focus(Some(sidebar::ID_ASSISTANT_INPUT), &mut Vec::new());
        } else if let Some((_, prompt)) =
            sidebar::QUICK_PROMPTS.iter().enumerate().find(|(i, _)| {
                id == sidebar::ID_ASSISTANT_QUICK.child(*i as u64)
                    || id == ID_COMMAND_BAR_ACTION_BASE.child(*i as u64)
            })
        {
            self.vm.assistant_prompt = (*prompt).to_owned();
            actions.push(V2Action::RunAssistantPrompt(
                self.vm.assistant_prompt.clone(),
            ));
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
        } else if id == ID_COMMAND_BAR_BG {
            return true;
        } else if id == ID_COMMAND_BAR_CLOSE {
            self.close_command_bar();
        } else if id == ID_COMMAND_BAR_SEND || id == sidebar::ID_ASSISTANT_SEND {
            let prompt = self.vm.assistant_prompt.trim().to_owned();
            if !prompt.is_empty() {
                actions.push(V2Action::RunAssistantPrompt(prompt));
            }
        } else if id == sidebar::ID_PROJ_SAVE {
            actions.push(V2Action::Save);
        } else if id == sidebar::ID_PROJ_EXPORT_WAV {
            actions.push(V2Action::ExportWav { path: None });
        } else if id == sidebar::ID_PROJ_EXPORT_MIDI {
            actions.push(V2Action::ExportMidi { path: None });
        } else if id == sidebar::ID_PROJ_EXPORT_DAWPROJECT {
            actions.push(V2Action::ExportDawproject { path: None });
        } else {
            for (idx, def) in ACTION_TILES.iter().enumerate() {
                if id == actions_menu::ID_ACTION_TILE_BASE.child(idx as u64) {
                    self.execute_action_tile(def.id, actions);
                    self.actions_menu_open = false;
                    return true;
                }
                if id == actions_menu::ID_ACTION_PIN_BASE.child(idx as u64) {
                    if actions_menu::can_pin(def.id) {
                        actions.push(V2Action::TogglePinnedAction(def.id.to_owned()));
                    }
                    return true;
                }
            }
            for idx in 0..topbar::MAX_TOPBAR_PINNED {
                if id == topbar::ID_TOPBAR_PINNED_BASE.child(idx as u64) {
                    let top_pins: Vec<String> = topbar::topbar_pinned_actions(&self.workspace)
                        .into_iter()
                        .map(str::to_owned)
                        .collect();
                    if let Some(action_id) = top_pins.get(idx).cloned() {
                        self.execute_action_tile(&action_id, actions);
                    }
                    return true;
                }
            }
            let hist_targets: &[HistogramTargetKind] = if self.vm.view_mode == ViewMode::Edit
                && self.vm.effective_selected_note_ids().len() > 1
            {
                &[
                    HistogramTargetKind::NoteVelocity,
                    HistogramTargetKind::NotePitch,
                    HistogramTargetKind::NoteTimingOffset,
                    HistogramTargetKind::NoteDuration,
                ]
            } else if self.vm.effective_selected_clip_ids().len() > 1 {
                &[
                    HistogramTargetKind::ClipGain,
                    HistogramTargetKind::ClipTranspose,
                    HistogramTargetKind::ClipPan,
                    HistogramTargetKind::ClipFades,
                ]
            } else {
                &[
                    HistogramTargetKind::TrackGain,
                    HistogramTargetKind::TrackPan,
                ]
            };
            for (idx, &kind) in hist_targets.iter().enumerate() {
                if id == inspector::ID_INSP_HIST_TARGET_BASE.child(idx as u64) {
                    self.vm.multi_select.active_histogram = kind;
                    self.vm.multi_select.hist_offset_delta = 0.0;
                    self.vm.multi_select.hist_spread_pct = 100.0;
                    self.vm.multi_select.hist_humanize_pct = 0.0;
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
            if let Some(item) = self.vm.browser_items.iter().find(|item| {
                id == sidebar::ID_ITEM_BASE.child(item.id)
                    || id == sidebar::ID_ITEM_AUDITION_BASE.child(item.id)
            }) {
                let item_id = item.id;
                let audition_btn = id == sidebar::ID_ITEM_AUDITION_BASE.child(item_id);
                if audition_btn {
                    self.input
                        .set_focus(Some(sidebar::ID_ITEM_BASE.child(item_id)), &mut Vec::new());
                }
                if !audition_btn && click_count >= 2 {
                    if item.category == BrowserCategory::Clips
                        && actions.last() == Some(&V2Action::StartBrowserAudition(item_id))
                    {
                        actions.pop();
                    }
                    actions.push(V2Action::TriggerBrowserItem(item_id));
                } else if audition_btn
                    || matches!(
                        item.category,
                        BrowserCategory::Samples | BrowserCategory::Clips | BrowserCategory::Files
                    )
                {
                    let key = if item.entry_key.is_empty() {
                        format!("row:{:?}:{item_id}", item.category)
                    } else {
                        item.entry_key.clone()
                    };
                    if audition_btn && self.auditioning_browser_key.as_ref() == Some(&key) {
                        self.auditioning_browser_key = None;
                        actions.push(V2Action::StopBrowserAudition);
                        self.workspace.hover_hint = Some(format!("停止试听 › {}", item.name));
                    } else {
                        self.auditioning_browser_key = Some(key);
                        actions.push(V2Action::StartBrowserAudition(item_id));
                        self.workspace.hover_hint = Some(format!(
                            "试听 › {} ({}) · 双击或拖拽到轨道插入",
                            item.name, item.subtitle
                        ));
                    }
                } else {
                    self.workspace.hover_hint = Some(format!(
                        "{} ({}) · 双击或拖拽插入",
                        item.name, item.subtitle
                    ));
                }
                for it in &mut self.vm.browser_items {
                    it.selected = it.id == item_id;
                }
                return true;
            }
            return false;
        }
        true
    }

    pub(super) fn execute_action_tile(&mut self, action_id: &str, actions: &mut Vec<V2Action>) {
        match action_id {
            "select" => self.vm.edit_tool = EditTool::Pointer,
            "range" => self.vm.edit_tool = EditTool::Range,
            "draw" => self.vm.edit_tool = EditTool::Draw,
            "slice" => self.vm.edit_tool = EditTool::Slice,
            "snap" => self.vm.arr_snap_enabled = !self.vm.arr_snap_enabled,
            "undo" => actions.push(V2Action::Undo),
            "redo" => actions.push(V2Action::Redo),
            "split" => actions.push(V2Action::SplitSelectedClip),
            "duplicate" => actions.push(V2Action::DuplicateSelectedClip),
            "consolidate" => actions.push(V2Action::ConsolidateSelectedClips),
            "quantize" => {
                if self.vm.view_mode == ViewMode::Edit && self.vm.selected_clip_id != 0 {
                    actions.push(V2Action::QuantizeNotes {
                        clip_id: self.vm.selected_clip_id,
                    });
                } else {
                    actions.push(V2Action::QuantizeSelection);
                }
            }
            "bounce" => actions.push(V2Action::BounceSelectionOrTrack),
            "octave_up" if self.vm.selected_clip_id != 0 => {
                actions.push(V2Action::TransposeSelectedNotes {
                    clip_id: self.vm.selected_clip_id,
                    semitones: 12,
                })
            }
            "reverse" => {
                if self.vm.selected_clip_id != 0 {
                    actions.push(V2Action::ReverseAudioClip(self.vm.selected_clip_id));
                }
            }
            "normalize" => {
                if self.vm.selected_clip_id != 0 {
                    actions.push(V2Action::NormalizeAudioClip {
                        clip_id: self.vm.selected_clip_id,
                        target_db: -0.3,
                    });
                }
            }
            "freeze" => actions.push(V2Action::ToggleFreezeSelectedTrack),
            "capture_midi" => actions.push(V2Action::CaptureMidi),
            "metronome" => {
                self.vm.metronome = !self.vm.metronome;
                actions.push(V2Action::ToggleMetronome);
            }
            "loop" => {
                self.vm.loop_enabled = !self.vm.loop_enabled;
                actions.push(V2Action::ToggleLoop);
            }
            "mixer" => {
                if self.workspace.bottom_open && self.workspace.bottom_tab == BottomTab::Mixer {
                    self.workspace.update(WorkspaceMsg::ToggleBottom);
                } else {
                    self.workspace.bottom_open = true;
                    self.workspace.bottom_tab = BottomTab::Mixer;
                }
            }
            "launcher" => self.toggle_launcher(),
            "browser" => {
                self.workspace.update(WorkspaceMsg::ToggleRight);
            }
            "theme" => {
                let next = if self.workspace.theme.is_dark() {
                    purloom_ui_core::ThemeId::Day
                } else {
                    purloom_ui_core::ThemeId::Night
                };
                self.switch_theme_animated(next);
                actions.push(V2Action::SetTheme(next));
            }
            "settings" => {
                self.open_preferences(0);
                actions.push(V2Action::OpenSettings(
                    crate::dialogs_settings::SettingsTab::General,
                ));
            }
            _ => {}
        }
    }
}
