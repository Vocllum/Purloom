//! Arranger toolbar, track header, clip, and mixer strip click handlers.

use purloom_gfx::Rect;
use purloom_ui_core::{BottomTab, PeekTarget, PointerButton, WidgetId};

use crate::arranger::{self, ArrangerLayout};
use crate::automation_curve::AutomationPlot;
use crate::inspector;
use crate::mixer;
use crate::piano_roll;
use crate::shell::dispatch::snap_ticks_from_label;
use crate::shell::{ActivePopover, V2Workbench};
use crate::snapshot::{ControlPhase, EditTool, TrackKindVm, V2Action, ViewMode};

use super::{cycle_str, upsert_auto_point, SNAP_DIVISIONS};

const GRID_DIVISIONS: &[&str] = &["自适应", "1/4", "1/8", "1/16", "1/32", "1 小节"];

impl V2Workbench {
    pub(super) fn open_clip_in_dock(&mut self, cid: u64, actions: &mut Vec<V2Action>) {
        self.workspace.bottom_open = true;
        self.workspace.bottom_tab = BottomTab::Clip;
        self.workspace.bottom_height = self.workspace.bottom_height.max(260.0);
        actions.push(V2Action::OpenClipInDock(cid));
    }

    pub(super) fn handle_arranger_toolbar_click(
        &mut self,
        id: WidgetId,
        button: PointerButton,
        arr_l: &Option<ArrangerLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if id == arranger::ID_ADD_TRACK {
            self.popover = if self.popover == ActivePopover::AddTrackMenu {
                ActivePopover::None
            } else {
                ActivePopover::AddTrackMenu
            };
        } else if id == arranger::ID_DEL_TRACK {
            actions.push(V2Action::DeleteSelectedTrack);
        } else if id == arranger::ID_DEL_CLIP {
            actions.push(V2Action::DeleteSelectedClip);
        } else if id == arranger::ID_TOOL_PTR || id == piano_roll::ID_PR_SELECT {
            self.vm.edit_tool = EditTool::Pointer;
        } else if id == arranger::ID_TOOL_RANGE {
            self.vm.edit_tool = EditTool::Range;
        } else if id == arranger::ID_TOOL_DRAW || id == piano_roll::ID_PR_DRAW {
            self.vm.edit_tool = EditTool::Draw;
        } else if id == arranger::ID_TOOL_SLICE || id == piano_roll::ID_PR_SLICE {
            self.vm.edit_tool = EditTool::Slice;
        } else if id == arranger::ID_LAUNCHER_TOGGLE {
            self.toggle_launcher();
        } else if id == crate::selection_bar::ID_SELBAR_OPEN_EDITOR {
            let cid = self.vm.selected_clip_id;
            if cid != 0 {
                self.workspace.bottom_open = true;
                self.workspace.bottom_tab = BottomTab::Clip;
                if self.workspace.bottom_height < 260.0 {
                    self.workspace.bottom_height = 260.0;
                }
                actions.push(V2Action::OpenClipInDock(cid));
            }
        } else if id == crate::selection_bar::ID_SELBAR_OPEN_FX {
            self.workspace.bottom_open = true;
            self.workspace.bottom_tab = BottomTab::Devices;
        } else if id == crate::selection_bar::ID_SELBAR_LOOP_RANGE {
            let bounds = self.arranger_range.map(|(_, a, b)| (a, b)).or_else(|| {
                let clip = self.vm.selected_clip()?;
                Some((clip.start_tick, clip.start_tick + clip.length_ticks))
            });
            if let Some((start_tick, end_tick)) = bounds {
                actions.push(V2Action::LoopSelectedRange {
                    start_tick,
                    end_tick,
                });
            }
        } else if id == crate::selection_bar::ID_SELBAR_MORE {
            if self.popover == ActivePopover::SelectionBarMore {
                self.popover = ActivePopover::None;
                self.selbar_more_ctx = None;
            } else if !self.selbar_folded_items.is_empty() {
                self.open_selection_bar_more();
            }
        } else if id == crate::selection_bar::ID_SELBAR_CUSTOMIZE {
            self.toggle_actions_menu_zone(crate::actions_menu::ActionsMenuZone::Arrange);
        } else if id == crate::selection_bar::ID_SELBAR_REVERSE {
            self.execute_action_tile("reverse", actions);
        } else if id == crate::selection_bar::ID_SELBAR_NORMALIZE {
            self.execute_action_tile("normalize", actions);
        } else if id == crate::selection_bar::ID_SELBAR_OCTAVE_UP {
            self.execute_action_tile("octave_up", actions);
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
        } else {
            return false;
        }
        true
    }

    pub(crate) fn select_header_track(
        &mut self,
        tid: u64,
        extend: bool,
        actions: &mut Vec<V2Action>,
    ) {
        let primary = self.vm.selected_track_id;
        let ids = &mut self.vm.selected_track_ids;
        if extend {
            if ids.is_empty() && primary != 0 {
                ids.push(primary);
            }
            if let Some(pos) = ids.iter().position(|&x| x == tid) {
                if ids.len() > 1 {
                    ids.remove(pos);
                }
                self.vm.selected_track_id = if ids.contains(&primary) {
                    primary
                } else {
                    *ids.last().unwrap_or(&tid)
                };
            } else {
                ids.push(tid);
                self.vm.selected_track_id = tid;
            }
        } else {
            self.vm.selected_track_id = tid;
            ids.clear();
            ids.push(tid);
        }
        self.vm.refresh_multi_select_summary();
        actions.push(V2Action::SelectTrack(self.vm.selected_track_id));
    }

    pub(super) fn handle_track_click(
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
                self.select_header_track(tid, self.input.mods.shift, actions);
                return true;
            }
            if id == arranger::ID_FOLD_BASE.child(tid) {
                tr.folded = !tr.folded;
                actions.push(V2Action::ToggleGroupFold(tid));
                return true;
            }
            if id == arranger::ID_AUTO_BASE.child(tid)
                || (tr.auto_open && id == arranger::ID_AUTO_CLOSE_BASE.child(tid))
            {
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
                    if let Some(row) = al.rows.iter().find(|r| r.is_auto_lane && r.track_id == tid)
                    {
                        let plot = AutomationPlot::track(row.lane, &al.viewport, tr);
                        if plot.nearest(&tr.auto_points, pos).is_some() {
                            return true;
                        }
                        let (tick, val) = plot.read(pos);
                        let tick = tick.max(0.);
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

    pub(super) fn arranger_click_tick(&self, layout: &ArrangerLayout, x: f32) -> f64 {
        let raw = layout.viewport.x_to_tick(x).max(0.0);
        if self.vm.arr_snap_enabled && !self.input.mods.shift {
            let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
            layout.viewport.snap_tick(raw, grid, None).max(0.0)
        } else {
            raw
        }
    }

    pub(super) fn handle_clip_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
        arr_l: &Option<ArrangerLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                let cid = clip.id;
                let tid = clip.track_id;
                if self.vm.edit_tool == EditTool::Pointer
                    && (self.input.mods.ctrl || self.input.mods.meta)
                {
                    let mut ids = self.vm.effective_selected_clip_ids();
                    if let Some(index) = ids.iter().position(|&id| id == cid) {
                        ids.remove(index);
                        if self.vm.selected_clip_id == cid {
                            self.vm.selected_clip_id = ids.last().copied().unwrap_or(0);
                        }
                    } else {
                        ids.push(cid);
                        self.vm.selected_clip_id = cid;
                    }
                    if let Some(primary) = self.vm.selected_clip() {
                        self.vm.selected_track_id = primary.track_id;
                    }
                    self.arranger_range = None;
                    self.delete_key_removes_track = false;
                    self.vm.selected_clip_ids = ids.clone();
                    self.vm.refresh_multi_select_summary();
                    actions.push(V2Action::SetClipSelection(ids));
                    return true;
                }
                self.vm.selected_clip_id = cid;
                self.vm.selected_track_id = tid;
                self.vm.selected_clip_ids = vec![cid];
                self.arranger_range = None;
                self.vm.refresh_multi_select_summary();
                if click_count >= 2 {
                    self.open_clip_in_dock(cid, actions);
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
                        let tick = self.arranger_click_tick(al, pos.x);
                        self.vm.playhead_tick = tick;
                        actions.push(V2Action::SetPlayheadTick(tick));
                    }
                    actions.push(V2Action::SplitSelectedClip);
                } else {
                    actions.push(V2Action::SelectClip(cid));
                }
                return true;
            }
        }
        false
    }

    pub(crate) fn scrub_minimap_to(
        &mut self,
        al: &ArrangerLayout,
        pos_x: f32,
        actions: &mut Vec<V2Action>,
    ) {
        let Some(tick) = al.overview(&self.vm).tick_at(pos_x) else {
            return;
        };
        self.vm.playhead_tick = tick;
        let visible_span = f64::from(al.timeline_rect.width) / al.viewport.px_per_tick;
        if tick < self.vm.arranger_origin_tick || tick > self.vm.arranger_origin_tick + visible_span
        {
            self.vm.arranger_origin_tick = (tick - visible_span * 0.25).max(0.0);
        }
        actions.push(V2Action::SetPlayheadTick(tick));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_remove_keeps_a_visible_track_selected_across_views() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        let ids = wb
            .vm
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKindVm::Audio || t.kind == TrackKindVm::Midi)
            .take(3)
            .map(|t| t.id)
            .collect::<Vec<_>>();
        let (a, b, c) = (ids[0], ids[1], ids[2]);
        wb.vm.selected_track_id = c;
        wb.vm.selected_track_ids = vec![a, b, c];
        wb.input.mods.shift = true;
        for (origin, remove, expect, remain) in [
            (arranger::ID_TRACK_BASE, b, c, vec![a, c]),
            (mixer::ID_MIX_STRIP_BASE, c, a, vec![a]),
            (arranger::ID_TRACK_BASE, a, a, vec![a]),
            (mixer::ID_MIX_STRIP_BASE, b, b, vec![a, b]),
        ] {
            let mut actions = Vec::new();
            assert!(wb.handle_track_click(origin.child(remove), 1, &None, &mut actions));
            assert_eq!(wb.vm.selected_track_ids, remain);
            assert_eq!(wb.vm.selected_track_id, expect);
            assert!(matches!(actions.as_slice(),[V2Action::SelectTrack(id)] if *id==expect));
        }
    }
}
