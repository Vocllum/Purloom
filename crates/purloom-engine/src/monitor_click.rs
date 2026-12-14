use crate::{launcher::LaunchGrid, MetronomeSynth};
use purloom_core::Tick;

#[derive(Clone, Copy)]
struct Beat {
    frame: i64,
    accent: bool,
}

impl Beat {
    fn at_or_after(grid: &LaunchGrid, position: i64) -> Self {
        let tick = grid.rate.ceil_tick_at(position).max(Tick::ZERO);
        let entries = grid.meter.entries();
        let index = entries.partition_point(|(start, _)| *start <= tick);
        let (anchor, meter) = entries[index - 1];
        let wait = (anchor.0 - tick.0).rem_euclid(meter.beat().0);
        let boundary = Tick(tick.0.saturating_add(wait));
        let frame = grid.rate.frame_at(boundary);
        if let Some(&(change, _)) = entries.get(index) {
            let restart = grid.rate.frame_at(change);
            if restart <= frame {
                return Self {
                    frame: restart,
                    accent: true,
                };
            }
        }
        Self {
            frame,
            accent: (boundary.0 - anchor.0) % meter.bar().0 == 0,
        }
    }
}

pub(crate) struct MonitorClick {
    voice: MetronomeSynth,
    next_frame: Option<i64>,
    next_beat: Option<Beat>,
}

impl MonitorClick {
    pub(crate) fn new(rate: u32) -> Self {
        let mut voice = MetronomeSynth::new(rate);
        voice.set_gain(0.2);
        Self {
            voice,
            next_frame: None,
            next_beat: None,
        }
    }

    pub(crate) fn set_gain(&mut self, gain: f32) {
        self.voice.set_gain(gain);
    }

    pub(crate) fn reset(&mut self) {
        self.voice.reset_grid();
        self.next_frame = None;
        self.next_beat = None;
    }

    pub(crate) fn grid_changed(&mut self) {
        self.next_beat = None;
    }

    pub(crate) fn mix(&mut self, grid: &LaunchGrid, mut position: i64, mut stereo: &mut [f32]) {
        if stereo.len() < 2 {
            return;
        }
        if self.next_frame != Some(position) {
            self.reset();
        }
        let mut beat = self
            .next_beat
            .unwrap_or_else(|| Beat::at_or_after(grid, position));
        while stereo.len() >= 2 {
            if position == beat.frame {
                self.voice.trigger_click(beat.accent);
                beat = Beat::at_or_after(grid, position.saturating_add(1));
            }
            let frames = usize::try_from(beat.frame.saturating_sub(position))
                .unwrap_or(usize::MAX)
                .clamp(1, stereo.len() / 2);
            let (span, rest) = stereo.split_at_mut(2 * frames);
            if self.voice.is_click_active() {
                self.voice.mix_click_tail(span);
            }
            stereo = rest;
            position = position.saturating_add(frames as i64);
        }
        self.next_frame = Some(position);
        self.next_beat = Some(beat);
    }
}

#[cfg(test)]
mod tests {
    use super::MonitorClick;
    use crate::{launcher::LaunchGrid, MetronomeSynth};
    use purloom_core::{Meter, MeterMap, Tempo, TempoMap, Tick, PPQ};

    fn standard_grid() -> LaunchGrid {
        LaunchGrid {
            rate: TempoMap::default().at_rate(48_000).unwrap(),
            meter: MeterMap::default(),
        }
    }

    fn check_beats(grid: &LaunchGrid, beats: &[(usize, bool)]) {
        let rate = grid.rate.rate();
        let quarter = rate as usize / 2;
        let tail = rate as usize / 20;
        let mut voice = MetronomeSynth::new(rate);
        voice.set_enabled(true);
        voice.set_gain(0.2);
        let mut tones = vec![0.0; quarter + tail];
        let mut right = tones.clone();
        voice.render_clicks(&mut tones, &mut right, true);
        assert!(tones[0] != 0.0 && tones[quarter] != 0.0 && tones[0] != tones[quarter]);
        let frames = beats.last().unwrap().0 + tail;
        let mut expected = [0.125_f32, -0.0625].repeat(frames);
        for &(start, accent) in beats {
            let offset = if accent { 0 } else { quarter };
            for (frame, &click) in expected[start * 2..]
                .chunks_exact_mut(2)
                .zip(&tones[offset..offset + tail])
            {
                frame[0] += click;
                frame[1] += click;
            }
        }
        for sizes in [&[frames][..], &[1, 257, 31, 1_023, 8, 511][..]] {
            let mut got = [0.125_f32, -0.0625].repeat(frames);
            let mut click = MonitorClick::new(rate);
            let mut from = 0;
            for &n in sizes.iter().cycle() {
                let to = (from + n).min(frames);
                click.mix(grid, from as i64, &mut got[from * 2..to * 2]);
                if to == frames {
                    break;
                }
                from = to;
            }
            if let Some(index) = got.iter().zip(&expected).position(|(a, b)| a != b) {
                panic!(
                    "frame {}, channel {}: {} instead of {}, blocks {sizes:?}",
                    index / 2,
                    index % 2,
                    got[index],
                    expected[index]
                );
            }
        }
    }

    #[test]
    fn common_time_adds_centered_accents_without_replacing_the_cue() {
        check_beats(
            &standard_grid(),
            &[
                (0, true),
                (24_000, false),
                (48_000, false),
                (72_000, false),
                (96_000, true),
            ],
        );
    }

    #[test]
    fn a_mid_bar_change_starts_six_eighths_at_its_own_downbeat() {
        let grid = LaunchGrid {
            meter: MeterMap::new(&[
                (Tick::ZERO, Meter::COMMON),
                (Tick(PPQ * 3 / 2), Meter::new(6, 8).unwrap()),
            ])
            .unwrap(),
            ..standard_grid()
        };
        check_beats(
            &grid,
            &[
                (0, true),
                (24_000, false),
                (36_000, true),
                (48_000, false),
                (60_000, false),
                (72_000, false),
                (84_000, false),
                (96_000, false),
                (108_000, true),
            ],
        );
    }

    #[test]
    fn tempo_changes_neither_retrigger_the_tail_nor_shift_the_downbeat() {
        let tempo = TempoMap::new(
            Tempo::DEFAULT,
            &[
                (Tick(24), Tempo::from_bpm(150).unwrap()),
                (Tick(2 * PPQ), Tempo::from_bpm(60).unwrap()),
            ],
        )
        .unwrap();
        let grid = LaunchGrid {
            rate: tempo.at_rate(48_000).unwrap(),
            meter: MeterMap::default(),
        };
        check_beats(
            &grid,
            &[
                (0, true),
                (19_320, false),
                (38_520, false),
                (86_520, false),
                (134_520, true),
            ],
        );
    }

    #[test]
    fn fractional_beats_land_at_the_exact_frame_without_accumulated_rounding() {
        let grid = LaunchGrid {
            rate: TempoMap::constant(Tempo::from_milli_bpm(123_456).unwrap())
                .at_rate(44_100)
                .unwrap(),
            meter: MeterMap::default(),
        };
        let beats = (0..=16u64)
            .map(|n| ((n * 44_100 * 60_000 / 123_456) as usize, n % 4 == 0))
            .collect::<Vec<_>>();
        check_beats(&grid, &beats);
    }

    #[test]
    fn cold_start_reset_and_wrapping_do_not_leak_a_previous_beat() {
        let grid = standard_grid();
        let mut click = MonitorClick::new(48_000);
        let mut silence = vec![0.0; 2 * 23_999];
        click.mix(&grid, 1, &mut silence);
        assert!(silence.iter().all(|&v| v == 0.0));
        let mut beat = [0.0; 128];
        click.mix(&grid, 24_000, &mut beat);
        assert_ne!(beat[0], 0.0);
        click.reset();
        let mut muted = [0.0; 128];
        click.mix(&grid, 24_064, &mut muted);
        assert_eq!(muted, [0.0; 128]);
        let mut downbeat = [0.0; 128];
        click.mix(&grid, 96_000, &mut downbeat);
        assert!(downbeat[0].abs() > beat[0].abs());
        click.mix(&grid, 23_936, &mut muted);
        assert_eq!(muted, [0.0; 128]);
        let mut again = [0.0; 128];
        click.mix(&grid, 24_000, &mut again);
        assert_eq!(again, beat);
    }
}
