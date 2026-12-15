use super::{
    clip_loop::LengthDraft, clip_warp::ratio_change, ClipDockLayout, ClipDockState, DockLayout,
    ID_CLIP_DOCK_LOOP_LEN as LENGTH, ID_CLIP_DOCK_PITCH_FINE as FINE,
    ID_CLIP_DOCK_STRETCH_RATIO as RATE,
};
use crate::snapshot::{ClipKindVm, ClipVm, StudioViewModel, V2Action};
use purloom_ui_core::{InputState, Key, PointerButton, UiEvent, WidgetId};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Value {
    Loop(LengthDraft),
    Stretch {
        origin: f32,
        ratio: f32,
    },
    Fine {
        transpose: i32,
        origin: i32,
        cents: i32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Draft {
    clip_id: u64,
    value: Value,
}

impl Draft {
    fn id(&self) -> WidgetId {
        match self.value {
            Value::Loop(_) => LENGTH,
            Value::Stretch { .. } => RATE,
            Value::Fine { .. } => FINE,
        }
    }

    fn current(&self, clip: &ClipVm, vm: &StudioViewModel) -> bool {
        self.clip_id == clip.id
            && clip.kind == ClipKindVm::Audio
            && match self.value {
                Value::Loop(d) => d.current(clip),
                Value::Stretch { origin, .. } => {
                    vm.clip_warp(clip.id).is_none_or(|w| w.ratio == origin)
                }
                Value::Fine {
                    transpose, origin, ..
                } => clip.transpose == transpose && clip.fine_pitch_cents == origin,
            }
    }

    fn adjust(&mut self, distance: f32, drag: bool, fine: bool) {
        match &mut self.value {
            Value::Loop(d) => {
                let step = if drag && !fine { 8. } else { 1. };
                d.move_units((distance / step).round() as i64, fine);
            }
            Value::Stretch { origin, ratio } => {
                let step = match (drag, fine) {
                    (true, true) => 0.001,
                    (true, false) => 0.005,
                    (false, true) => 0.01,
                    (false, false) => 0.1,
                };
                *ratio = (*origin + distance * step).clamp(0.25, 4.);
            }
            Value::Fine {
                transpose,
                origin,
                cents,
            } => {
                let step = if fine && drag { 0.2 } else { 1. };
                let base = *transpose * 100;
                let next = origin
                    .saturating_add((distance * step).round() as i32)
                    .clamp(-50, 49);
                let max = (purloom_core::CLIP_PITCH_MAX_SEMITONES * 100.) as i32;
                *cents = (base + next).clamp(-max, max) - base;
            }
        }
    }

    fn commit(self, clip: &ClipVm, vm: &StudioViewModel, actions: &mut Vec<V2Action>) {
        if !self.current(clip, vm) {
            return;
        }
        match self.value {
            Value::Loop(d) => d.commit(clip, false, actions),
            Value::Stretch { origin, ratio } => ratio_change(actions, self.clip_id, origin, ratio),
            Value::Fine { origin, cents, .. } => {
                if origin != cents {
                    actions.push(V2Action::SetClipFinePitch {
                        clip_id: self.clip_id,
                        cents,
                    });
                }
            }
        }
    }
}

fn exposed(editor: &ClipDockLayout, id: WidgetId) -> bool {
    match id {
        LENGTH => !editor.loop_len_field.is_empty(),
        RATE => !editor.stretch_ratio_field.is_empty(),
        FINE => !editor.pitch_fine_knob.is_empty(),
        _ => false,
    }
}

impl ClipDockState {
    fn saved_ratio(&self, vm: &StudioViewModel, clip_id: u64) -> f32 {
        vm.clip_warp(clip_id)
            .map_or_else(|| self.extras(clip_id).stretch_ratio, |w| w.ratio)
    }
    pub(super) fn ratio(&self, vm: &StudioViewModel, clip_id: u64) -> f32 {
        match self.scrub {
            Some(Draft {
                clip_id: owner,
                value: Value::Stretch { ratio, .. },
            }) if owner == clip_id => ratio,
            _ => self.saved_ratio(vm, clip_id),
        }
    }
    pub(super) fn loop_preview(&self, clip: &ClipVm) -> i64 {
        match self.scrub {
            Some(Draft {
                value: Value::Loop(d),
                ..
            }) if d.current(clip) => d.preview,
            _ => clip.loop_ticks(),
        }
    }
    pub(super) fn loop_preview_active(&self, clip: &ClipVm) -> bool {
        matches!(self.scrub,Some(Draft{value:Value::Loop(d),..}) if d.current(clip))
    }
    pub(super) fn fine_preview(&self, clip: &ClipVm) -> i32 {
        match self.scrub {
            Some(Draft {
                clip_id,
                value: Value::Fine { cents, .. },
            }) if clip_id == clip.id => cents,
            _ => clip.fine_pitch_cents,
        }
    }

    pub(crate) fn reconcile_scrub(
        &mut self,
        vm: &StudioViewModel,
        layout: Option<&DockLayout>,
        input: &InputState,
    ) {
        if let Some(d) = self.scrub {
            let editor = layout.and_then(|dock| dock.clip_editor.as_ref());
            if !input.is_dragging(d.id())
                || !vm.clip_edit_target().is_some_and(|c| d.current(c, vm))
                || !editor.is_some_and(|c| c.clip_id == d.clip_id && exposed(c, d.id()))
            {
                self.scrub = None;
            }
        }
    }

    pub(crate) fn handle_scrub(
        &mut self,
        ev: UiEvent,
        vm: &StudioViewModel,
        dock: &DockLayout,
        input: &InputState,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        let id = match ev {
            UiEvent::Click {
                id,
                button: PointerButton::Primary,
                ..
            }
            | UiEvent::DragStart { id, .. }
            | UiEvent::DragMove { id, .. }
            | UiEvent::DragEnd { id, .. }
            | UiEvent::Cancel(id)
            | UiEvent::Key {
                focus: Some(id), ..
            }
            | UiEvent::Scroll { id, .. } => id,
            _ => return false,
        };
        let Some(editor) = dock.clip_editor.as_ref().filter(|e| exposed(e, id)) else {
            return false;
        };
        let Some(clip) = vm
            .clip_edit_target()
            .filter(|c| c.kind == ClipKindVm::Audio && c.id == editor.clip_id)
        else {
            return false;
        };
        let clip_id = clip.id;
        let draft = || Draft {
            clip_id,
            value: match id {
                RATE => {
                    let origin = self.saved_ratio(vm, clip_id);
                    Value::Stretch {
                        origin,
                        ratio: origin,
                    }
                }
                FINE => Value::Fine {
                    transpose: clip.transpose,
                    origin: clip.fine_pitch_cents,
                    cents: clip.fine_pitch_cents,
                },
                _ => Value::Loop(LengthDraft::new(clip, vm)),
            },
        };
        let (step, fine) = match ev {
            UiEvent::Cancel(_) => {
                if self.scrub.is_some_and(|d| d.id() == id) {
                    self.scrub = None;
                }
                return true;
            }
            UiEvent::DragStart { .. } => {
                self.scrub = Some(draft());
                return true;
            }
            UiEvent::DragMove { total, .. } => {
                if let Some(d) = self.scrub.as_mut().filter(|d| d.id() == id) {
                    d.adjust(-total.y, true, input.modifiers().shift);
                }
                return true;
            }
            UiEvent::DragEnd { .. } => {
                if let Some(d) = self.scrub.take().filter(|d| d.id() == id) {
                    d.commit(clip, vm, actions);
                }
                return true;
            }
            UiEvent::Click { click_count, .. } => {
                if click_count >= 2 {
                    match id {
                        LENGTH if clip.loop_length_ticks.is_some() => {
                            actions.push(V2Action::SetClipLoopLength {
                                clip_id,
                                length_ticks: None,
                                activate: false,
                            })
                        }
                        FINE if clip.fine_pitch_cents != 0 => {
                            actions.push(V2Action::SetClipFinePitch { clip_id, cents: 0 })
                        }
                        RATE => ratio_change(actions, clip_id, self.saved_ratio(vm, clip_id), 1.),
                        _ => {}
                    }
                }
                return true;
            }
            UiEvent::Key { key, mods, .. }
                if !mods.meta && !mods.ctrl && !mods.alt && self.scrub.is_none() =>
            {
                (
                    match key {
                        Key::Up | Key::Right => 1.,
                        Key::Down | Key::Left => -1.,
                        _ => return false,
                    },
                    mods.shift,
                )
            }
            UiEvent::Scroll { delta, mods, .. }
                if delta.y != 0.
                    && !mods.meta
                    && !mods.ctrl
                    && !mods.alt
                    && self.scrub.is_none() =>
            {
                (delta.y.signum(), mods.shift)
            }
            _ => return false,
        };
        let mut d = draft();
        d.adjust(step, false, fine);
        d.commit(clip, vm, actions);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuning_and_coarse_transpose_recompose_every_cent_without_losing_an_octave() {
        for total in -4800..=4800 {
            let pitch = total as f32 / 100.;
            let (coarse, cents) = ClipVm::pitch_parts(pitch);
            assert!((-50..50).contains(&cents));
            assert_eq!(coarse * 100 + cents, total);
        }
    }

    #[test]
    fn five_fine_pixels_equal_one_cent_in_either_direction() {
        let mut d = Draft {
            clip_id: 1,
            value: Value::Fine {
                transpose: -4,
                origin: -3,
                cents: -3,
            },
        };
        d.adjust(5., true, true);
        assert!(matches!(d.value, Value::Fine { cents: -2, .. }));
        d.adjust(-5., true, true);
        assert!(matches!(d.value, Value::Fine { cents: -4, .. }));
        d.adjust(0., true, true);
        assert!(matches!(d.value, Value::Fine { cents: -3, .. }));
    }
}
