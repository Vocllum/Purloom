use super::{
    ClipDockState, DockLayout, ID_CLIP_DOCK_STRETCH_RATIO, ID_CLIP_DOCK_WARP_MODE,
    ID_CLIP_DOCK_WARP_RATIO_CHIP_BASE,
};
use crate::snapshot::{ClipKindVm, ControlPhase, StudioViewModel, V2Action};
use purloom_ui_core::{InputState, Key, PointerButton, UiEvent};

pub const CLIP_WARP_MODES: &[&str] = &["关闭", "重采样", "均匀", "节拍", "音色", "复音", "纹理"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StretchDraft {
    clip_id: u64,
    start: f32,
    ratio: f32,
}

impl StretchDraft {
    fn current(&self, vm: &StudioViewModel) -> bool {
        vm.clip_edit_target()
            .is_some_and(|clip| clip.id == self.clip_id && clip.kind == ClipKindVm::Audio)
            && vm
                .clip_warp(self.clip_id)
                .is_none_or(|w| w.ratio == self.start)
    }
}

fn ratio_change(actions: &mut Vec<V2Action>, clip_id: u64, start: f32, value: f32) {
    if (value - start).abs() > 0.001 {
        actions.push(V2Action::SetClipWarpRatio {
            clip_id,
            ratio: value,
            phase: ControlPhase::End,
        });
    }
}

impl ClipDockState {
    pub fn sync_from_vm(&mut self, vm: &StudioViewModel) {
        let Some(clip) = vm.clip_edit_target() else {
            return;
        };
        let ex = self.extras_mut(clip.id);
        if let Some(warp) = vm.clip_warp(clip.id) {
            if ex.warp_mode != warp.mode {
                ex.warp_mode.clone_from(&warp.mode);
            }
            ex.stretch_ratio = warp.ratio;
        } else if clip.kind == ClipKindVm::Midi {
            if ex.warp_mode != "关闭" {
                ex.warp_mode = "关闭".into();
            }
        } else if !clip.stretch_mode.trim().is_empty() && ex.warp_mode != clip.stretch_mode {
            ex.warp_mode.clone_from(&clip.stretch_mode);
        }
        ex.follow_bars = clip.loop_bars.max(1.);
    }

    pub(super) fn ratio(&self, vm: &StudioViewModel, clip_id: u64) -> f32 {
        self.stretch.filter(|d| d.clip_id == clip_id).map_or_else(
            || {
                vm.clip_warp(clip_id)
                    .map_or_else(|| self.extras(clip_id).stretch_ratio, |w| w.ratio)
            },
            |d| d.ratio,
        )
    }
    pub(crate) fn reconcile_stretch(
        &mut self,
        vm: &StudioViewModel,
        layout: Option<&DockLayout>,
        input: &InputState,
    ) {
        if let Some(draft) = self.stretch {
            let editor = layout.and_then(|d| d.clip_editor.as_ref());
            if !draft.current(vm)
                || !input.is_dragging(ID_CLIP_DOCK_STRETCH_RATIO)
                || !editor.is_some_and(|c| {
                    c.clip_id == draft.clip_id && !c.stretch_ratio_field.is_empty()
                })
            {
                self.stretch = None;
            }
        }
    }

    pub(crate) fn handle_warp(
        &mut self,
        ev: UiEvent,
        vm: &StudioViewModel,
        dock: &DockLayout,
        input: &InputState,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        let Some(editor) = dock.clip_editor.as_ref() else {
            return false;
        };
        let cid = editor.clip_id;
        if editor.stretch_ratio_field.is_empty() {
            return false;
        }
        match ev {
            UiEvent::Click {
                id: ID_CLIP_DOCK_WARP_MODE,
                button: PointerButton::Primary,
                ..
            } => {
                let ex = self.extras_mut(cid);
                let current = vm
                    .clip_warp(cid)
                    .map_or(ex.warp_mode.as_str(), |warp| warp.mode.as_str());
                let idx = CLIP_WARP_MODES
                    .iter()
                    .position(|&mode| mode == current)
                    .map_or(0, |i| (i + 1) % CLIP_WARP_MODES.len());
                let mode = CLIP_WARP_MODES[idx].to_owned();
                ex.warp_mode.clone_from(&mode);
                actions.push(V2Action::SetClipWarpMode { clip_id: cid, mode });
            }
            UiEvent::Click {
                id,
                button: PointerButton::Primary,
                click_count,
            } => {
                let next = if id == ID_CLIP_DOCK_STRETCH_RATIO && click_count >= 2 {
                    1.
                } else if let Some((_, &(ratio, _))) = editor
                    .warp_ratio_chips
                    .iter()
                    .enumerate()
                    .find(|(idx, (_, r))| {
                        !r.is_empty() && id == ID_CLIP_DOCK_WARP_RATIO_CHIP_BASE.child(*idx as u64)
                    })
                {
                    ratio
                } else {
                    return false;
                };
                ratio_change(actions, cid, self.ratio(vm, cid), next);
            }
            UiEvent::DragStart {
                id: ID_CLIP_DOCK_STRETCH_RATIO,
                ..
            } => {
                let start = self.ratio(vm, cid);
                self.stretch = Some(StretchDraft {
                    clip_id: cid,
                    start,
                    ratio: start,
                });
            }
            UiEvent::DragMove {
                id: ID_CLIP_DOCK_STRETCH_RATIO,
                total,
                ..
            } => {
                if let Some(d) = &mut self.stretch {
                    let step = if input.modifiers().shift {
                        0.001
                    } else {
                        0.005
                    };
                    d.ratio = (d.start - total.y * step).clamp(0.25, 4.);
                }
            }
            UiEvent::DragEnd {
                id: ID_CLIP_DOCK_STRETCH_RATIO,
                ..
            } => {
                if let Some(d) = self
                    .stretch
                    .take()
                    .filter(|d| d.clip_id == cid && d.current(vm))
                {
                    ratio_change(actions, cid, d.start, d.ratio);
                }
            }
            UiEvent::Cancel(ID_CLIP_DOCK_STRETCH_RATIO) => {
                self.stretch = None;
            }
            UiEvent::Key {
                focus: Some(ID_CLIP_DOCK_STRETCH_RATIO),
                key,
                mods,
            } if !mods.ctrl && !mods.alt && !mods.meta && self.stretch.is_none() => {
                let direction = match key {
                    Key::Up | Key::Right => 1.,
                    Key::Down | Key::Left => -1.,
                    _ => return false,
                };
                let start = self.ratio(vm, cid);
                let step = if mods.shift { 0.01 } else { 0.1 };
                ratio_change(
                    actions,
                    cid,
                    start,
                    (start + step * direction).clamp(0.25, 4.),
                );
            }
            UiEvent::Scroll {
                id: ID_CLIP_DOCK_STRETCH_RATIO,
                delta,
                mods,
            } if delta.y != 0.
                && !mods.ctrl
                && !mods.alt
                && !mods.meta
                && self.stretch.is_none() =>
            {
                let start = self.ratio(vm, cid);
                let step = if mods.shift { 0.01 } else { 0.1 };
                ratio_change(
                    actions,
                    cid,
                    start,
                    (start + step * delta.y.signum()).clamp(0.25, 4.),
                );
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{parse_warp_mode_label, warp_mode_label};

    #[test]
    fn all_mode_names_return_the_displayed_algorithm() {
        for &name in CLIP_WARP_MODES {
            assert_eq!(warp_mode_label(parse_warp_mode_label(name)), name);
        }
    }
    #[test]
    fn inactive_clips_do_not_allocate_a_parallel_copy_of_project_state() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let mut dock = ClipDockState::default();
        assert!(vm.clips.len() > 1);
        vm.selected_clip_id = vm.clips[0].id;
        dock.sync_from_vm(&vm);
        assert_eq!(dock.per_clip.len(), 1);
        dock.extras_mut(vm.selected_clip_id).envelope_linked = false;
        vm.selected_clip_id = vm.clips[1].id;
        dock.sync_from_vm(&vm);
        vm.selected_clip_id = vm.clips[0].id;
        dock.sync_from_vm(&vm);
        assert_eq!(dock.per_clip.len(), 2);
        assert!(!dock.extras(vm.selected_clip_id).envelope_linked);
    }
}
