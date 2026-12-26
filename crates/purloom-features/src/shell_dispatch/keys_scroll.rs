//! Keyboard, wheel, and zoom/pan scroll dispatch helpers for `V2Workbench`.

use purloom_gfx::{Point, SpringSpec};
use purloom_ui_core::{rubber_band_clamp, Key, Modifiers, WidgetId, WorkspaceMsg, PPQ};
use purloom_widgets::knob_apply_wheel;

use crate::arranger::{self, ArrangerLayout};
use crate::comping;
use crate::device_dock;
use crate::inspector;
use crate::mixer;
use crate::peek;
use crate::piano_roll;
use crate::shell::{
    V2Workbench, ANIM_ARR_OVERSCROLL, ID_COMMAND_BAR_INPUT, ID_COMMAND_BAR_SEND, ID_PEEK_XFADE_LEN,
};
use crate::sidebar::{self, SidebarHits};
use crate::snapshot::{ControlPhase, V2Action, ViewMode};
use crate::topbar;

use super::format_param_readout;

impl V2Workbench {
    pub(in crate::shell) fn delete_selected_notes(&mut self, actions: &mut Vec<V2Action>) {
        let clip_id = self.vm.selected_clip_id;
        if clip_id == 0 {
            return;
        }
        let mut ids = self.vm.effective_selected_note_ids();
        if ids.is_empty() {
            return;
        }
        ids.sort_unstable();
        ids.dedup();
        self.vm.midi_notes.retain(|n| {
            if ids.binary_search(&n.id).is_ok() {
                actions.push(V2Action::RemoveNote {
                    clip_id,
                    note_id: n.id,
                });
                false
            } else {
                true
            }
        });
        self.vm.selected_note_ids.clear();
        self.input
            .set_focus(Some(piano_roll::ID_PR_GRID), &mut Vec::new());
    }

    pub(in crate::shell) fn handle_command_bar_key(
        &mut self,
        key: Key,
        mods: Modifiers,
        shortcut: bool,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if self.inline_edit.is_some() {
            return false;
        }
        if shortcut && self.active_dialog.is_none() {
            if self.command_bar_open {
                self.close_command_bar();
            } else {
                self.open_command_bar();
            }
            return true;
        }
        if !self.command_bar_open {
            return false;
        }
        let send = self.input.focus() == Some(ID_COMMAND_BAR_SEND);
        match key {
            Key::Escape => self.close_command_bar(),
            Key::Tab => {
                let target = if send {
                    ID_COMMAND_BAR_INPUT
                } else {
                    ID_COMMAND_BAR_SEND
                };
                self.input.set_focus(Some(target), &mut Vec::new());
            }
            Key::Enter | Key::Space if send && mods == Modifiers::default() => {
                self.handle_key_event(Some(ID_COMMAND_BAR_INPUT), Key::Enter, mods, actions);
            }
            _ if !send || mods.ctrl || mods.meta => {
                self.handle_key_event(Some(ID_COMMAND_BAR_INPUT), key, mods, actions);
            }
            _ => {}
        }
        true
    }

    pub(in crate::shell) fn project_shortcut(key: Key, mods: Modifiers) -> Option<V2Action> {
        if !mods.ctrl && !mods.meta {
            return None;
        }
        match key {
            Key::Char('n' | 'N' | '\u{0e}') if !mods.shift => {
                Some(V2Action::NewProject { folder: None })
            }
            Key::Char('o' | 'O' | '\u{0f}') if !mods.shift => {
                Some(V2Action::OpenProject { folder: None })
            }
            Key::Char('s' | 'S' | '\u{13}') if mods.shift => {
                Some(V2Action::SaveAs { folder: None })
            }
            Key::Char('s' | 'S' | '\u{13}') => Some(V2Action::Save),
            _ => None,
        }
    }

    pub(super) fn handle_key_event(
        &mut self,
        focus: Option<WidgetId>,
        key: Key,
        mods: Modifiers,
        actions: &mut Vec<V2Action>,
    ) {
        if self.inline_edit.is_some() {
            let mut session = self.inline_edit.take();
            let handled = self.handle_inline_numeric_key(&mut session, key, mods, actions);
            self.inline_edit = session;
            if handled {
                return;
            }
        }
        if Self::is_text_field(focus)
            && ((mods.ctrl || mods.meta || mods.alt)
                && !matches!(key, Key::Char('s' | 'S' | '\u{13}') if (mods.ctrl || mods.meta) && !mods.alt)
                || (key == Key::Enter && mods.shift))
        {
            return;
        }
        if let Some(command) = Self::project_shortcut(key, mods) {
            actions.push(command);
            return;
        }
        if mods.ctrl || mods.meta {
            match key {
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

        if let Some(id) = focus.filter(|id| self.hits.get(*id).is_some()) {
            if self.popover == crate::shell::ActivePopover::None
                && self.context_menu.is_none()
                && !mods.alt
                && !mods.ctrl
                && !mods.meta
                && self.drag.is_none()
            {
                let step = if mods.shift { 0.1 } else { 1. };
                let change = match key {
                    Key::Up | Key::Right => step,
                    Key::Down | Key::Left => -step,
                    _ => 0.,
                };
                if change != 0. && self.step_gain(id, change, actions) {
                    return;
                }
                if matches!(key, Key::Enter | Key::Delete)
                    && self
                        .vm
                        .tracks
                        .iter()
                        .any(|tr| mixer::gain_control(id, tr.id))
                {
                    if key == Key::Enter {
                        self.open_gain_entry(id);
                    }
                    return;
                }
            }
        }
        if key == Key::Delete && focus.and_then(device_dock::dock_tab).is_some() {
            return;
        }
        if focus == Some(device_dock::ID_RACK_POSITION)
            && matches!(key, Key::Left | Key::Right | Key::Enter | Key::Delete)
        {
            if mods != Modifiers::default()
                || self.hits.get(device_dock::ID_RACK_POSITION).is_none()
            {
                return;
            }
            let id = match key {
                Key::Left => device_dock::ID_RACK_PREV,
                Key::Right => device_dock::ID_RACK_NEXT,
                Key::Enter => device_dock::ID_RACK_POSITION,
                _ => return,
            };
            if let Some(did) = device_dock::rack_target(&self.vm, id) {
                self.show_inspected_device(did, actions);
            }
            return;
        }
        if matches!(key, Key::Enter | Key::Delete) {
            if let Some(device) = self
                .vm
                .devices
                .iter()
                .find(|d| focus == Some(inspector::ID_DEVICE_ROW_BASE.child(d.id)))
            {
                if key == Key::Enter && mods == Modifiers::default() {
                    self.show_inspected_device(device.id, actions);
                }
                return;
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
                    let matches = sidebar::filtered_browser_items(&self.vm);
                    if let Some(item) = matches
                        .iter()
                        .find(|item| item.selected)
                        .or_else(|| matches.first())
                    {
                        actions.push(V2Action::TriggerBrowserItem(item.id));
                    }
                }
                _ => {}
            }
            return;
        }

        if ((self.command_bar_open && focus == Some(ID_COMMAND_BAR_INPUT))
            || focus == Some(sidebar::ID_ASSISTANT_INPUT))
            && !mods.ctrl
            && !mods.alt
            && !mods.meta
        {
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

        let header_target = || {
            let wid = focus?;
            if wid == mixer::ID_MIX_STRIP_BASE.child(mixer::SYNTH_MASTER_TRACK_ID) {
                return Some(mixer::SYNTH_MASTER_TRACK_ID);
            }
            self.vm
                .tracks
                .iter()
                .find(|track| {
                    wid == arranger::ID_TRACK_BASE.child(track.id)
                        || wid == mixer::ID_MIX_STRIP_BASE.child(track.id)
                })
                .map(|t| t.id)
        };

        match key {
            Key::Space => {
                self.vm.playing = !self.vm.playing;
                actions.push(V2Action::TogglePlay);
            }
            Key::Delete => {
                let target = header_target();
                if target.is_some_and(|id| {
                    id != self.vm.selected_track_id
                        || !self.vm.track_selection().contains(&id)
                        || focus.is_none_or(|wid| self.hits.get(wid).is_none())
                }) {
                    return;
                }
                if self.vm.view_mode == ViewMode::Edit
                    || focus.is_some_and(|id| piano_roll::owns_note_focus(id, &self.vm))
                {
                    self.delete_selected_notes(actions);
                    return;
                }
                if self.vm.view_mode == ViewMode::Comp && self.vm.selected_clip_id == 0 {
                    return;
                }
                if self.arranger_range_clip_ids().is_some() {
                    actions.push(V2Action::DeleteSelectedClip);
                    return;
                }
                if target.is_some() {
                    actions.push(V2Action::DeleteSelectedTrack);
                } else if self.vm.selected_clip_id != 0 {
                    actions.push(V2Action::DeleteSelectedClip);
                } else if self.vm.selected_track_id != 0 && self.delete_key_removes_track {
                    actions.push(V2Action::DeleteSelectedTrack);
                }
            }
            Key::Enter => {
                if let Some(id) = header_target() {
                    if mods == Modifiers::default()
                        && id != mixer::SYNTH_MASTER_TRACK_ID
                        && focus.is_some_and(|wid| self.hits.get(wid).is_some())
                    {
                        self.select_header_track(id, false, actions);
                    }
                    return;
                }
                if let Some(item) = self.vm.browser_items.iter().find(|i| {
                    let id = sidebar::ID_ITEM_BASE.child(i.id);
                    focus == Some(id) && self.hits.get(id).is_some()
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

    pub(super) fn handle_scroll_event(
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
                    let raw_origin = self.vm.arranger_origin_tick
                        + self.vm.arranger_overscroll_tick
                        + delta_ticks;
                    let span = (f64::from(self.vm.visible_bars.max(4)) * bar) as f32;
                    if raw_origin < 0.0 {
                        self.vm.arranger_origin_tick = 0.0;
                        let clamped = rubber_band_clamp(raw_origin as f32, 0.0, f32::MAX, span);
                        self.vm.arranger_overscroll_tick = f64::from(clamped);
                        self.springs.set(ANIM_ARR_OVERSCROLL, clamped);
                        self.springs.animate_to(
                            ANIM_ARR_OVERSCROLL,
                            0.0,
                            SpringSpec::scroll_inertia(),
                        );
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
            self.vm.arranger_scroll_y =
                (self.vm.arranger_scroll_y - delta.y * 28.0).clamp(0.0, max_y);
            return;
        }
        if id == mixer::ID_MIX_SCROLL_AREA {
            let step = if delta.x.abs() > 0.01 {
                delta.x
            } else {
                delta.y
            };
            let max_x = (self.vm.tracks.len() as f32 * 149.0).max(0.0);
            self.vm.mixer_scroll_x = (self.vm.mixer_scroll_x - step * 36.0).clamp(0.0, max_x);
            return;
        }
        if self.project_scroll.scroll(id, delta.y) {
            return;
        }
        if id == sidebar::ID_BROWSER_LIST {
            let max_y = side_l.as_ref().map_or(0.0, |s| s.max_scroll_y);
            self.vm.browser_scroll_y = (self.vm.browser_scroll_y - delta.y).clamp(0.0, max_y);
            return;
        }
        if delta.y.abs() >= delta.x.abs() && delta.y != 0.0 {
            self.handle_param_wheel(id, delta.y, mods.shift, actions);
        }
    }

    fn step_gain(&mut self, id: WidgetId, change: f32, actions: &mut Vec<V2Action>) -> bool {
        let Some(track) = self
            .vm
            .tracks
            .iter_mut()
            .find(|tr| mixer::gain_control(id, tr.id))
        else {
            return false;
        };
        let next = if track.gain_db <= -59.5 && change > 0. {
            (-60. + change).max(-59.4)
        } else {
            (track.gain_db + change).clamp(-60., 6.)
        };
        let db = if next <= -59.5 { -60. } else { next };
        if db.is_finite() && db != track.gain_db {
            track.gain_db = db;
            actions.push(V2Action::SetTrackGainDb {
                track_id: track.id,
                db,
                phase: ControlPhase::End,
            });
        }
        true
    }

    fn handle_param_wheel(
        &mut self,
        id: WidgetId,
        wheel_y: f32,
        fine: bool,
        actions: &mut Vec<V2Action>,
    ) {
        let step = if fine { 0.1 } else { 1. };
        if self.step_gain(id, wheel_y / 24. * step, actions) {
            return;
        }
        for dev in &mut self.vm.devices {
            if let Some(cont) = dev.container.as_mut() {
                for layer in &mut cont.layers {
                    if let Some(gid) = layer.gain_node_id {
                        if id
                            == device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((dev.id << 24) ^ gid)
                        {
                            // The host converts one wheel notch to 24 px; a layer spans 144 dB.
                            let db_per_notch = if fine { 0.1 } else { 1.0 };
                            let next = (layer.gain_norm + wheel_y / 24.0 * db_per_notch / 144.0)
                                .clamp(0.0, 1.0);
                            if next == layer.gain_norm {
                                return;
                            }
                            layer.gain_norm = next;
                            actions.push(V2Action::SetDeviceParam {
                                device_id: gid,
                                param_id: 0,
                                param_key: "gain_db".to_owned(),
                                value: next,
                                phase: ControlPhase::End,
                            });
                            if self.input.hovered() == Some(id) {
                                self.handle_hover_enter(id);
                            }
                            return;
                        }
                    }
                }
            }
            if id == device_dock::ID_EQ_CURVE_BASE.child(dev.id)
                || (0..16_u64).any(|b| id == device_dock::ID_EQ_NODE_BASE.child(dev.id * 16 + b))
            {
                actions.extend(device_dock::apply_eq_band_wheel(dev, wheel_y, fine));
                return;
            }
            for p in &mut dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    let next = knob_apply_wheel(p.value, wheel_y, fine);
                    p.value = next;
                    p.readout = format_param_readout(&self.vm.device_units, dev.id, p, next);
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
            let cid = self.vm.clip_edit_target().map_or(0, |c| c.id);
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
            let cid = self.vm.clip_edit_target().map_or(0, |c| c.id);
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                let delta_st = if wheel_y > 0.0 { 1 } else { -1 };
                let limit = c.transpose_limit() as i32;
                c.transpose = (c.transpose + delta_st).clamp(-limit, limit);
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
            let cid = self.vm.clip_edit_target().map_or(0, |c| c.id);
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
}

#[cfg(test)]
mod track_focus_tests {
    use super::*;

    #[test]
    fn changing_focus_in_the_dock_must_not_delete_the_arrangement() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        assert_ne!(wb.vm.selected_clip_id, 0);
        for id in [
            device_dock::ID_TAB_DEVICES,
            device_dock::ID_TAB_CLIP,
            device_dock::ID_TAB_MIXER,
        ] {
            let mut actions = Vec::new();
            wb.handle_key_event(Some(id), Key::Delete, Modifiers::default(), &mut actions);
            assert!(
                actions.is_empty(),
                "the clip is unrelated to the device navigator: {actions:?}"
            );
        }
    }

    #[test]
    fn header_focus_requires_activation_before_a_keyboard_delete() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
        let first = wb.vm.selected_track_id;
        let next = wb
            .vm
            .tracks
            .iter()
            .find(|t| t.id != first && wb.hits.get(arranger::ID_TRACK_BASE.child(t.id)).is_some())
            .unwrap()
            .id;
        let focus = Some(arranger::ID_TRACK_BASE.child(next));
        let mut actions = Vec::new();
        wb.handle_key_event(focus, Key::Delete, Modifiers::default(), &mut actions);
        assert!(
            actions.is_empty(),
            "moved focus must not delete the last selected track: {actions:?}"
        );
        assert_eq!(wb.vm.selected_track_id, first);
        wb.handle_key_event(focus, Key::Enter, Modifiers::default(), &mut actions);
        assert!(matches!(actions.as_slice(),[V2Action::SelectTrack(id)] if *id==next));
        assert_eq!(wb.vm.track_selection(), &[next]);
        actions.clear();
        wb.handle_key_event(focus, Key::Delete, Modifiers::default(), &mut actions);
        assert!(matches!(
            actions.as_slice(),
            [V2Action::DeleteSelectedTrack]
        ));
    }
}
