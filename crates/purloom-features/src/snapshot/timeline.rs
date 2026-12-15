use std::sync::Arc;

use purloom_core::{Meter, Project, RateMap, TempoMap, Tick};
use purloom_ui_core::PPQ;

use super::StudioViewModel;

#[derive(Clone, Debug, Default)]
pub struct TimelineMap {
    clock: Option<Arc<RateMap>>,
    tempo: Option<Arc<TempoMap>>,
    signatures: Option<Arc<[Signature]>>,
}

#[derive(Clone, Copy, Debug)]
struct Signature {
    tick: f64,
    first: u64,
    pulse: f64,
    meter: Meter,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Measure {
    pub index: u64,
    pub start: f64,
    pub end: f64,
    pub beat: f64,
    pub signature: (u8, u8),
}

impl Measure {
    pub fn position(self, tick: f64) -> (u64, u32, u32) {
        let beats = (tick - self.start).max(0.0) / self.beat;
        (
            self.index + 1,
            beats.floor() as u32 + 1,
            (beats.fract() * 4.0) as u32 + 1,
        )
    }
}

impl TimelineMap {
    pub(super) fn from_project(project: &Project) -> Self {
        let clock = if project.tempo_map().changes().nth(1).is_some() {
            project
                .tempo_map()
                .at_rate(project.preferred_sample_rate())
                .ok()
                .map(Arc::new)
        } else {
            None
        };
        let entries = project.meter_map().entries();
        let signatures = (entries.len() > 1).then(|| {
            let mut first = 0;
            let mut pulse = 0.;
            let mut segments = Vec::with_capacity(entries.len());
            for (i, &(tick, meter)) in entries.iter().enumerate() {
                segments.push(Signature {
                    tick: tick.0 as f64,
                    first,
                    pulse,
                    meter,
                });
                if let Some(&(next, _)) = entries.get(i + 1) {
                    let length = (next.0 - tick.0) as u64;
                    first += length.div_ceil(meter.bar().0 as u64);
                    pulse += length as f64 / meter.beat().0 as f64;
                }
            }
            Arc::from(segments)
        });
        let tempo = clock
            .as_ref()
            .map(|_| Arc::new(project.tempo_map().clone()));
        Self {
            clock,
            signatures,
            tempo,
        }
    }
}

impl StudioViewModel {
    pub(crate) fn measure_at(&self, tick: f64) -> Measure {
        let tick = tick.max(0.0);
        let (origin, first, beat, bar, until, signature) = match self.timeline.signatures.as_deref()
        {
            Some(parts) => {
                let next = parts.partition_point(|p| p.tick <= tick);
                let segment = parts[next.saturating_sub(1)];
                (
                    segment.tick,
                    segment.first,
                    segment.meter.beat().0 as f64,
                    segment.meter.bar().0 as f64,
                    parts.get(next).map_or(f64::INFINITY, |s| s.tick),
                    (segment.meter.numerator(), segment.meter.denominator()),
                )
            }
            None => (
                0.0,
                0,
                self.beat_ticks(),
                self.bar_ticks(),
                f64::INFINITY,
                (self.meter_num, self.meter_den),
            ),
        };
        let offset = ((tick - origin) / bar).floor();
        let start = origin + offset * bar;
        Measure {
            index: first.saturating_add(offset as u64),
            start,
            end: (start + bar).min(until),
            signature,
            beat,
        }
    }

    pub(crate) fn playhead_bpm(&self) -> f64 {
        self.timeline.tempo.as_ref().map_or(self.bpm, |map| {
            map.tempo_at(Tick(self.playhead_tick.max(0.) as i64)).bpm()
        })
    }

    pub(crate) fn offset_beats(&self, origin: f64, delta: f64) -> f64 {
        let Some(segments) = self.timeline.signatures.as_deref() else {
            return (origin + delta * self.beat_ticks()).max(0.);
        };
        let index = segments.partition_point(|s| s.tick <= origin);
        let base = segments[index.saturating_sub(1)];
        let pulse =
            (base.pulse + (origin - base.tick) / base.meter.beat().0 as f64 + delta).max(0.);
        let destination = segments.partition_point(|s| s.pulse <= pulse);
        let target = segments[destination.saturating_sub(1)];
        target.tick + (pulse - target.pulse) * target.meter.beat().0 as f64
    }

    pub(crate) fn tempo_clock(&self) -> Option<&RateMap> {
        self.timeline.clock.as_deref()
    }

    pub(crate) fn elapsed_ms(&self, tick: f64) -> u64 {
        let tick = tick.max(0.0);
        self.timeline.clock.as_ref().map_or_else(
            || (tick / PPQ * 60_000.0 / self.bpm.max(1.0)).floor() as u64,
            |clock| {
                ((clock.frame_at_wide(tick as i64).max(0) * 1000 / i128::from(clock.rate()))
                    .min(i128::from(u64::MAX))) as u64
            },
        )
    }

    pub(crate) fn timecode_at(&self, tick: f64) -> String {
        timecode(self.elapsed_ms(tick))
    }

    pub(crate) fn timecode_between(&self, start: f64, end: f64) -> String {
        timecode(self.elapsed_ms(start).abs_diff(self.elapsed_ms(end)))
    }

    pub(crate) fn musical_position(&self, tick: f64) -> String {
        let (bar, beat, sub) = self.measure_at(tick).position(tick);
        format!("{bar}.{beat}.{sub}")
    }

    pub(crate) fn musical_duration(&self, start: f64, duration: f64) -> String {
        let origin = self.measure_at(start);
        let elapsed = origin.start + duration.max(0.);
        let (bar, beat, sub) = self.measure_at(elapsed).position(elapsed);
        format!(
            "{}.{}.{}",
            bar.saturating_sub(origin.index + 1),
            beat - 1,
            sub - 1
        )
    }
}

fn timecode(ms: u64) -> String {
    format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_core::{Command, History, MeterMap, Tempo, TempoMap, Tick};

    #[test]
    fn clock_follows_the_project_tempo_map_independently_of_the_meter() {
        let mut project = Project::new();
        let mut history = History::new();
        let tempo_map = TempoMap::new(
            Tempo::from_bpm(100).unwrap(),
            &[
                (Tick(15_360), Tempo::from_bpm(120).unwrap()),
                (Tick(30_720), Tempo::from_bpm(60).unwrap()),
            ],
        )
        .unwrap();
        history
            .do_(&mut project, Command::SetTempoMap { tempo_map })
            .unwrap();
        let meter_map = MeterMap::constant(Meter::new(6, 8).unwrap());
        history
            .do_(&mut project, Command::SetMeterMap { meter_map })
            .unwrap();
        let vm = StudioViewModel::from_project(&project, None);
        assert_eq!(vm.timecode_at(-1.0), "00:00.000");
        assert_eq!(vm.timecode_at(15_360.0), "00:09.600");
        assert_eq!(vm.timecode_at(30_720.0), "00:17.600");
        assert_eq!(vm.timecode_at(31_200.0), "00:18.100");
        assert_eq!(vm.timecode_at(71_424.0), "01:00.000");
        assert_eq!(vm.timecode_between(15_360., 31_200.), "00:08.500");
        assert_eq!(vm.timecode_between(31_200., 15_360.), "00:08.500");
    }

    #[test]
    fn beat_offsets_are_reversible_across_multiple_mid_beat_signature_changes() {
        let mut project = Project::new();
        let meter_map = MeterMap::new(&[
            (Tick::ZERO, Meter::COMMON),
            (Tick(4320), Meter::new(7, 8).unwrap()),
            (Tick(5040), Meter::new(2, 2).unwrap()),
        ])
        .unwrap();
        History::new()
            .do_(&mut project, Command::SetMeterMap { meter_map })
            .unwrap();
        let vm = StudioViewModel::from_project(&project, None);
        assert_eq!(vm.offset_beats(3840., 0.5), 4320.);
        assert_eq!(vm.offset_beats(3840., 2.), 5040.);
        assert_eq!(vm.offset_beats(3840., 3.), 6960.);
        assert_eq!(vm.offset_beats(6960., -3.), 3840.);
        assert_eq!(vm.offset_beats(6960., -10.), 0.);
        for from in [0., 1., 4319., 4320., 4416., 5000., 5039., 5040., 5230.] {
            let to = vm.offset_beats(from, 2.25);
            assert!((vm.offset_beats(to, -2.25) - from).abs() < 1e-6);
        }
    }
    #[test]
    fn truncated_measure_counts_once_and_the_new_downbeat_starts_at_the_change() {
        let mut project = Project::new();
        let meter_map = MeterMap::new(&[
            (Tick::ZERO, Meter::COMMON),
            (Tick(4_320), Meter::new(7, 8).unwrap()),
        ])
        .unwrap();
        History::new()
            .do_(&mut project, Command::SetMeterMap { meter_map })
            .unwrap();
        let vm = StudioViewModel::from_project(&project, None);
        assert_eq!(vm.measure_at(4_319.0).end, 4_320.0);
        assert_eq!(vm.measure_at(4_320.0).position(4_320.0), (3, 1, 1));
        assert_eq!(vm.measure_at(7_679.0).position(7_679.0), (3, 7, 4));
        assert_eq!(vm.measure_at(7_680.0).position(7_680.0), (4, 1, 1));
    }
}
