//! Topbar, sidebar, inspector, and footer chrome click handlers.

use purloom_ui_core::{LeftTab, RightTab, WidgetId, WorkspaceMsg};

use crate::device_dock;
use crate::footer;
use crate::inspector;
use crate::shell::{ActivePopover, V2Workbench};
use crate::sidebar;
use crate::snapshot::{
    format_hybrid_input_label, split_hybrid_input_labels, BrowserCategory, ControlPhase,
    HistogramTargetKind, TrackKindVm, V2Action, ViewMode,
};
use crate::topbar;

use super::{cycle_str, SNAP_DIVISIONS};

const INPUT_OPTIONS: &[&str] = &[
    "立体声输入 1–2",
    "单声道输入 1",
    "全部 MIDI · 通道 1",
    "全部 MIDI",
    "无输入",
];

const HYBRID_MIDI_OPTIONS: &[&str] = &[
    "全部 MIDI · 通道 1",
    "全部 MIDI",
    "MIDI 通道 2",
    "无输入",
];

const HYBRID_AUDIO_OPTIONS: &[&str] = &[
    "立体声输入 1–2",
    "立体声输入 3–4",
    "单声道输入 1",
    "无输入",
];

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
        } else if id == topbar::ID_CAPTURE_MIDI {
            actions.push(V2Action::CaptureMidi);
        } else if id == topbar::ID_AUTO_MODE {
            actions.push(V2Action::CycleAutoWriteMode);
        } else if id == topbar::ID_FREEZE_TRACK {
            actions.push(V2Action::ToggleFreezeSelectedTrack);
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
        } else if id == inspector::ID_INSP_IO_MIDI_IN {
            let tid = self.vm.selected_track_id;
            if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                let (cur_midi, cur_audio) = split_hybrid_input_labels(&tr.input_label);
                let next_midi = cycle_str(HYBRID_MIDI_OPTIONS, &cur_midi);
                let combined = format_hybrid_input_label(&next_midi, &cur_audio);
                tr.input_label = combined.clone();
                actions.push(V2Action::SetTrackInput {
                    track_id: tid,
                    input_label: combined,
                });
            }
        } else if id == inspector::ID_INSP_IO_AUDIO_IN {
            let tid = self.vm.selected_track_id;
            if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                let (cur_midi, cur_audio) = split_hybrid_input_labels(&tr.input_label);
                let next_audio = cycle_str(HYBRID_AUDIO_OPTIONS, &cur_audio);
                let combined = format_hybrid_input_label(&cur_midi, &next_audio);
                tr.input_label = combined.clone();
                actions.push(V2Action::SetTrackInput {
                    track_id: tid,
                    input_label: combined,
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
        } else if id == sidebar::ID_TAB_ASSISTANT {
            self.workspace
                .update(WorkspaceMsg::SetRightTab(RightTab::Assistant));
        } else if id == sidebar::ID_TAB_BROWSER {
            self.workspace
                .update(WorkspaceMsg::SetRightTab(RightTab::Browser));
        } else if id == sidebar::ID_TAB_PROJECT {
            self.workspace
                .update(WorkspaceMsg::SetRightTab(RightTab::Project));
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
}
