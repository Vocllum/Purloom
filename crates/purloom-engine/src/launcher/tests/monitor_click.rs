use super::{LaunchGrid, Meter, MeterMap, Tempo, TempoMap, Tick, PPQ};
use crate::monitor_click::MonitorClick;
use crate::MetronomeSynth;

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
