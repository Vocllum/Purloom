use crate::snapshot::{ClipKindVm, ClipVm, StudioViewModel, V2Action};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LengthDraft {
    clip_id: u64,
    start_tick: i64,
    enabled: bool,
    duration: i64,
    origin: Option<i64>,
    step: i64,
    pub(crate) preview: i64,
}

impl LengthDraft {
    pub(crate) fn new(clip: &ClipVm, vm: &StudioViewModel) -> Self {
        let duration = (clip.length_ticks.round() as i64).max(1);
        let mut step = (vm.measure_at(clip.start_tick).beat as i64 / 4).max(1);
        if duration <= step {
            step = (duration / 4).max(1);
        }
        Self {
            clip_id: clip.id,
            start_tick: clip.start_tick.round() as i64,
            enabled: clip.loop_enabled,
            duration,
            origin: clip.loop_length_ticks,
            step,
            preview: clip.loop_ticks(),
        }
    }

    pub(crate) fn current(&self, clip: &ClipVm) -> bool {
        clip.kind == ClipKindVm::Audio
            && clip.id == self.clip_id
            && self.start_tick == clip.start_tick.round() as i64
            && self.enabled == clip.loop_enabled
            && self.origin == clip.loop_length_ticks
            && self.duration == clip.length_ticks.round() as i64
    }

    pub(crate) fn move_units(&mut self, units: i64, fine: bool) {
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

    pub(crate) fn drag_to(&mut self, raw_ticks: f64, snap: Option<f64>) {
        let start = self.origin.unwrap_or(self.duration).clamp(1, self.duration);
        let raw = raw_ticks.round() as i64;
        self.preview = if !raw_ticks.is_finite() || raw == start {
            start
        } else if raw >= self.duration {
            self.duration
        } else if let Some(step) = snap.filter(|step| step.is_finite() && *step >= 1.) {
            let snapped = ((raw_ticks / step).round() * step).round() as i64;
            let snapped = if raw < start {
                snapped.min(start)
            } else {
                snapped.max(start)
            };
            snapped.clamp(1, self.duration)
        } else {
            raw.clamp(1, self.duration)
        };
    }

    pub(crate) fn commit(self, clip: &ClipVm, activate: bool, actions: &mut Vec<V2Action>) {
        if self.current(clip) && clip.loop_ticks() != self.preview {
            actions.push(V2Action::SetClipLoopLength {
                clip_id: clip.id,
                length_ticks: Some(self.preview),
                activate,
            });
        }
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

    #[test]
    fn arranger_loop_preserves_off_grid_period_and_rejects_stale_target() {
        let vm = crate::snapshot::test_fixture_vm();
        let mut clip = ClipVm {
            kind: ClipKindVm::Audio,
            length_ticks: 1300.,
            loop_length_ticks: Some(150),
            ..Default::default()
        };
        let mut d = LengthDraft::new(&clip, &vm);
        for (raw, expected) in [
            (150., 150),
            (142., 150),
            (100., 1),
            (1234., 1200),
            (1350., 1300),
            (0., 1),
        ] {
            d.drag_to(raw, Some(240.));
            assert_eq!(d.preview, expected);
        }
        d.drag_to(159.5, None);
        assert_eq!(d.preview, 160);
        let mut a = Vec::new();
        clip.loop_enabled = true;
        d.commit(&clip, true, &mut a);
        clip.loop_enabled = false;
        clip.start_tick += 120.;
        d.commit(&clip, true, &mut a);
        assert!(a.is_empty());
    }
}
