//! Click dispatch helpers for `V2Workbench`.

mod chrome;
mod editors;
pub(super) mod popover;
mod tracks;

use purloom_ui_core::{PointerButton, WidgetId};

use crate::arranger::ArrangerLayout;
use crate::comping::CompLayout;
use crate::device_dock::DockLayout;
use crate::peek::PeekLayout;
use crate::piano_roll::PianoRollLayout;
use crate::shell::{V2Workbench, ID_TOAST_DISMISS};
use crate::snapshot::{AutoPointVm, V2Action, ViewMode};

pub(super) const SNAP_DIVISIONS: &[&str] = &["1/4", "1/8", "1/16", "1/32", "1/1"];

pub(super) fn cycle_str(list: &[&str], current: &str) -> String {
    let idx = list.iter().position(|&s| s == current).unwrap_or(0);
    list[(idx + 1) % list.len()].to_owned()
}

impl V2Workbench {
    pub(crate) fn open_gain_entry(&mut self, id: WidgetId) {
        if let Some(hit) = self.hits.get(id) {
            let mut rect = hit.rect;
            let width = rect.width.max(92.);
            rect = purloom_gfx::Rect::new(
                rect.center().x - width / 2.,
                rect.center().y - 13.,
                width,
                26.,
            );
            if let Some(session) = self.begin_inline_numeric_edit(id, rect) {
                self.inline_edit = Some(session);
                self.input
                    .set_focus(Some(popover::ID_INLINE_NUMERIC_EDIT), &mut Vec::new());
            }
        }
    }

    pub(crate) fn switch_mode(&mut self, mode: ViewMode, actions: &mut Vec<V2Action>) {
        let prev_tid = self.vm.selected_track_id;
        let prev_cid = self.vm.selected_clip_id;
        self.set_view_mode(mode);
        let clear_clip = mode == ViewMode::Comp && self.vm.selected_clip_id == 0 && prev_cid != 0;
        if (self.vm.selected_track_id != prev_tid || clear_clip) && self.vm.selected_track_id != 0 {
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
        if self.context_menu.is_some() {
            let mut menu = self.context_menu.take();
            let mut clipboard = self.param_clipboard;
            let handled = self.handle_context_menu_click(id, &mut menu, &mut clipboard, actions);
            self.context_menu = menu;
            self.param_clipboard = clipboard;
            if handled {
                return;
            }
            if button == PointerButton::Secondary {
                return;
            }
        }
        let is_field_dblclick = click_count >= 2
            && (id == crate::topbar::ID_BPM_FIELD
                || id == crate::topbar::ID_GROOVE
                || id == crate::inspector::ID_INSP_GROOVE
                || id == crate::inspector::ID_INSP_CLIP_GAIN
                || id == crate::inspector::ID_INSP_CLIP_TRANSPOSE
                || id == crate::device_dock::ID_CLIP_DOCK_GAIN
                || id == crate::device_dock::ID_CLIP_DOCK_TRANSPOSE
                || id == crate::device_dock::ID_CLIP_DOCK_FADE_IN
                || id == crate::device_dock::ID_CLIP_DOCK_FADE_OUT
                || id == crate::comping::ID_COMP_SCRUB_GAIN
                || id == crate::comping::ID_COMP_SCRUB_FADE_IN
                || id == crate::comping::ID_COMP_SCRUB_FADE_OUT
                || id == crate::comping::ID_COMP_SCRUB_XFADE
                || id == crate::shell::ID_PEEK_XFADE_LEN);
        let is_ctrl_entry = self.input.mods.ctrl || self.input.mods.meta;
        if button == PointerButton::Primary
            && self.vm.tracks.iter().any(|tr| {
                crate::mixer::gain_value_id(id, tr.id)
                    || (is_ctrl_entry && crate::mixer::gain_control(id, tr.id))
            })
        {
            self.open_gain_entry(id);
            return;
        }
        if button == PointerButton::Primary && (is_ctrl_entry || is_field_dblclick) {
            if is_ctrl_entry && self.edit_layer_gain(id) {
                return;
            }
            let rect = self.hits.get(id).map(|h| h.rect).unwrap_or_default();
            if !rect.is_empty() {
                if let Some(session) = self.begin_inline_numeric_edit(id, rect) {
                    self.inline_edit = Some(session);
                    let mut dummy = Vec::new();
                    self.input
                        .set_focus(Some(popover::ID_INLINE_NUMERIC_EDIT), &mut dummy);
                    return;
                }
            }
        }
        if button != PointerButton::Primary
            && matches!(
                self.popover,
                crate::shell::ActivePopover::ExportMenu | crate::shell::ActivePopover::WavRateMenu
            )
        {
            return;
        }
        if self.handle_popover_click(id, arr_l, actions) {
            return;
        }
        if (button == PointerButton::Primary && self.handle_chrome_click(id, click_count, actions))
            || self.handle_peek_click(id, peek_ls, actions)
        {
            return;
        }
        if button != PointerButton::Primary && id == crate::device_dock::ID_DOCK_ADD_PARALLEL_LANE {
            return;
        }
        if (button == PointerButton::Primary
            && self.handle_piano_roll_click(id, click_count, pr_l, dock_l, actions))
            || self.handle_comping_and_dock_click(id, click_count, comp_l, actions)
        {
            return;
        }
        if button == PointerButton::Primary
            && click_count >= 2
            && self.vm.view_mode == ViewMode::Arrange
            && !self.input.mods.shift
        {
            if let Some(track) = self
                .vm
                .tracks
                .iter()
                .find(|t| crate::arranger::ID_TRACK_BASE.child(t.id) == id)
            {
                self.track_rename =
                    Some(super::track_rename::TrackRename::new(track.id, &track.name));
                return;
            }
        }
        if self.handle_arranger_toolbar_click(id, button, arr_l, actions)
            || self.handle_track_click(id, click_count, arr_l, actions)
            || self.handle_clip_click(id, click_count, arr_l, actions)
        {
            return;
        }
        if button == PointerButton::Primary {
            self.handle_device_click(id, click_count, dock_l, actions);
        }
    }

    pub(crate) fn upsert_piano_roll_auto_point(&mut self, tick: f64, value: f32) {
        let Some(tid) = self.vm.selected_clip().map(|clip| clip.track_id) else {
            return;
        };
        upsert_auto_point(&mut self.vm.piano_roll_auto, tick, value);
        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
            upsert_auto_point(&mut tr.auto_points, tick, value);
        }
    }
}

pub(crate) fn upsert_auto_point(points: &mut Vec<AutoPointVm>, tick: f64, value: f32) {
    if !tick.is_finite() || !value.is_finite() {
        return;
    }
    let tick = tick.round();
    match points.binary_search_by(|p| p.tick.total_cmp(&tick)) {
        Ok(i) => points[i].value = value,
        Err(i) => points.insert(
            i,
            AutoPointVm {
                tick,
                value,
                hold: false,
            },
        ),
    }
}
