use super::{ClipDockState, DockLayout, ID_CLIP_DOCK_LOOP_LEN as LENGTH};
use crate::snapshot::{ClipKindVm, ClipVm, StudioViewModel, V2Action};
use purloom_ui_core::{InputState, Key, PointerButton, UiEvent};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LengthDraft {
    clip_id: u64,
    duration: i64,
    origin: Option<i64>,
    step: i64,
    preview: i64,
}

impl LengthDraft {
    fn new(clip: &ClipVm, vm: &StudioViewModel) -> Self {
        let duration = (clip.length_ticks.round() as i64).max(1);
        let mut step = (vm.measure_at(clip.start_tick).beat as i64 / 4).max(1);
        if duration <= step {
            step = (duration / 4).max(1);
        }
        Self {
            clip_id: clip.id,
            duration,
            origin: clip.loop_length_ticks,
            step,
            preview: clip.loop_ticks(),
        }
    }

    fn current(&self, clip: &ClipVm) -> bool {
        clip.kind == ClipKindVm::Audio
            && clip.id == self.clip_id
            && self.origin == clip.loop_length_ticks
            && self.duration == clip.length_ticks.round() as i64
    }

    fn move_units(&mut self, units: i64, fine: bool) {
        let start = self.origin.unwrap_or(self.duration).clamp(1, self.duration);
        let base = if fine || units == 0 {
            start
        } else if units < 0 {
            ((start - 1) / self.step + 1) * self.step
        } else {
            start / self.step * self.step
        };
        let delta = if fine {
            units
        } else {
            units.saturating_mul(self.step)
        };
        self.preview = base.saturating_add(delta).clamp(1, self.duration);
    }

    fn commit(self, clip: &ClipVm, actions: &mut Vec<V2Action>) {
        if self.current(clip) && clip.loop_ticks() != self.preview {
            actions.push(V2Action::SetClipLoopLength {
                clip_id: clip.id,
                length_ticks: Some(self.preview),
            });
        }
    }
}

impl ClipDockState {
    pub(super) fn loop_preview(&self, clip: &ClipVm) -> i64 {
        self.loop_draft
            .filter(|d| d.current(clip))
            .map_or_else(|| clip.loop_ticks(), |d| d.preview)
    }

    pub(crate) fn reconcile_loop(
        &mut self,
        vm: &StudioViewModel,
        layout: Option<&DockLayout>,
        input: &InputState,
    ) {
        if let Some(d) = self.loop_draft {
            if !input.is_dragging(LENGTH)
                || !vm.clip_edit_target().is_some_and(|clip| d.current(clip))
                || !layout
                    .and_then(|dock| dock.clip_editor.as_ref())
                    .is_some_and(|editor| {
                        editor.clip_id == d.clip_id && !editor.loop_len_field.is_empty()
                    })
            {
                self.loop_draft = None;
            }
        }
    }

    pub(crate) fn handle_loop(
        &mut self,
        ev: UiEvent,
        vm: &StudioViewModel,
        dock: &DockLayout,
        input: &InputState,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        let Some(editor) = dock
            .clip_editor
            .as_ref()
            .filter(|e| !e.loop_len_field.is_empty())
        else {
            return false;
        };
        let Some(clip) = vm
            .clip_edit_target()
            .filter(|c| c.id == editor.clip_id && c.kind == ClipKindVm::Audio)
        else {
            return false;
        };
        let (units, fine) = match ev {
            UiEvent::Cancel(LENGTH) => {
                self.loop_draft = None;
                return true;
            }
            UiEvent::DragStart { id: LENGTH, .. } => {
                self.loop_draft = Some(LengthDraft::new(clip, vm));
                return true;
            }
            UiEvent::DragMove {
                id: LENGTH, total, ..
            } => {
                if let Some(d) = &mut self.loop_draft {
                    let fine = input.modifiers().shift;
                    let pixels = if fine { 1. } else { 8. };
                    d.move_units((-total.y / pixels).round() as i64, fine);
                }
                return true;
            }
            UiEvent::DragEnd { id: LENGTH, .. } => {
                if let Some(d) = self.loop_draft.take() {
                    d.commit(clip, actions);
                }
                return true;
            }
            UiEvent::Click {
                id: LENGTH,
                button: PointerButton::Primary,
                click_count,
            } => {
                if click_count >= 2 && clip.loop_length_ticks.is_some() {
                    actions.push(V2Action::SetClipLoopLength {
                        clip_id: clip.id,
                        length_ticks: None,
                    });
                }
                return true;
            }
            UiEvent::Key {
                focus: Some(LENGTH),
                key,
                mods,
            } if !mods.meta && !mods.ctrl && !mods.alt && self.loop_draft.is_none() => (
                match key {
                    Key::Up | Key::Right => 1,
                    Key::Down | Key::Left => -1,
                    _ => return false,
                },
                mods.shift,
            ),
            UiEvent::Scroll {
                id: LENGTH,
                delta,
                mods,
            } if delta.y != 0.
                && !mods.meta
                && !mods.ctrl
                && !mods.alt
                && self.loop_draft.is_none() =>
            {
                (delta.y.signum() as i64, mods.shift)
            }
            _ => return false,
        };
        let mut d = LengthDraft::new(clip, vm);
        d.move_units(units, fine);
        d.commit(clip, actions);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subdivisions_snap_directionally_on_short_clips_and_do_not_accumulate_rounding() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.meter_den = 8;
        let clip = ClipVm {
            length_ticks: 575.,
            ..Default::default()
        };
        let mut d = LengthDraft::new(&clip, &vm);
        assert_eq!(d.step, 120);
        for (units, expected) in [
            (-1, 480),
            (-2, 360),
            (-1, 480),
            (0, 575),
            (1, 575),
            (-30, 1),
        ] {
            d.move_units(units, false);
            assert_eq!(d.preview, expected);
        }
        d.move_units(-1, true);
        assert_eq!(d.preview, 574);
        assert_eq!(clip.loop_label(&vm, d.preview), "574 tk");
    }

    #[test]
    fn automatic_and_explicit_lengths_are_distinct_at_the_same_duration() {
        let vm = crate::snapshot::test_fixture_vm();
        let mut clip = ClipVm {
            kind: ClipKindVm::Audio,
            length_ticks: 5.,
            ..Default::default()
        };
        let mut d = LengthDraft::new(&clip, &vm);
        assert!(d.current(&clip));
        d.move_units(-1, false);
        assert_eq!(d.preview, 4);
        clip.loop_length_ticks = Some(5);
        assert!(!d.current(&clip));
        assert_eq!(clip.loop_label(&vm, 5), "5 tk");
    }
}
