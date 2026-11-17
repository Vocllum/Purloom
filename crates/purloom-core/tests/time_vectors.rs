#[path = "common/exact.rs"]
mod exact;

use exact::{
    assert_inverses, assert_is_negative_q96_floor, assert_negative_within_bound_of_exact,
    random_rate, random_tempo, rate_map, Segments, SplitMix64, AWKWARD_TEMPOS,
};
use purloom_core::{RateMap, Tick, MAX_TEMPO_CHANGES, MAX_TIME};

const EXTREME_TICKS: [i64; 14] = [
    i64::MIN,
    i64::MIN + 1,
    -(1 << 53),
    -1_000_000,
    -1,
    0,
    1,
    1_000_000,
    MAX_TIME - 1,
    MAX_TIME,
    MAX_TIME + 1,
    1 << 60,
    i64::MAX - 1,
    i64::MAX,
];

fn dense_map() -> Segments {
    (0..=MAX_TEMPO_CHANGES as i64)
        .map(|tick| (tick, 10_000))
        .collect()
}

#[test]
fn every_conversion_is_total_and_monotone_at_the_extremes() {
    let maps = [
        vec![(0, 10_000)],
        vec![(0, 999_000)],
        vec![(0, 120_000), (MAX_TIME - 1, 10_000), (MAX_TIME, 999_000)],
        dense_map(),
    ];
    for segments in maps {
        for rate in [1, 8_000, 48_000, 384_000, u32::MAX] {
            let map = rate_map(&segments, rate);
            let frames: Vec<i64> = EXTREME_TICKS
                .iter()
                .map(|&tick| map.frame_at(Tick(tick)))
                .collect();
            assert!(
                frames.windows(2).all(|pair| pair[0] <= pair[1]),
                "{rate} Hz: {frames:?}"
            );
            for &frame in frames.iter().chain(&[i64::MIN, i64::MAX]) {
                for probe in [frame.saturating_sub(1), frame, frame.saturating_add(1)] {
                    assert_inverses(&map, probe);
                }
            }
        }
    }
}

#[test]
fn a_map_of_8193_equal_segments_equals_the_constant_map() {
    let mut random = SplitMix64(0x7157_c002);
    let dense = dense_map();
    assert_eq!(dense.len(), MAX_TEMPO_CHANGES + 1);
    for rate in [8_000, 44_100, 384_000] {
        let (many, one) = (rate_map(&dense, rate), rate_map(&[(0, 10_000)], rate));
        let mut ticks = EXTREME_TICKS.to_vec();
        ticks.extend((0..200).map(|_| random.next() as i64 >> random.below(40)));
        for tick in ticks.into_iter().map(Tick) {
            assert_eq!(
                many.frame_at(tick),
                one.frame_at(tick),
                "{rate} Hz {tick:?}"
            );
        }
        for frame in (0..200).map(|_| random.next() as i64 >> random.below(40)) {
            assert_eq!(many.tick_at(frame), one.tick_at(frame), "{rate} Hz {frame}");
            assert_eq!(many.ceil_tick_at(frame), one.ceil_tick_at(frame));
        }
    }
}

#[test]
fn saturation_starts_at_the_first_tick_that_reaches_i64_max_frames() {
    for (rate, frames_per_tick) in [(384_000_u32, 2_400_u64), (192_000, 1_200)] {
        let map = rate_map(&[(0, 10_000)], rate);
        let first = (i64::MAX as u64).div_ceil(frames_per_tick) as i64;
        assert!(first < MAX_TIME);
        assert!(map.frame_at(Tick(first - 1)) < i64::MAX);
        assert_eq!(map.frame_at(Tick(first)), i64::MAX);
        assert_eq!(map.frame_at(Tick(MAX_TIME)), i64::MAX);
        assert_eq!(map.ceil_tick_at(i64::MAX), Tick(first));
        assert_eq!(map.tick_at(i64::MAX - 1), Tick(first - 1));
        assert_eq!(map.tick_at(i64::MAX), Tick(i64::MAX));
        assert_eq!(map.frame_at(Tick(i64::MIN)), i64::MIN);
        assert_eq!(map.ceil_tick_at(i64::MIN), Tick(i64::MIN));
    }
    let slow = rate_map(&[(0, 10_000)], 96_000);
    assert!(slow.frame_at(Tick(MAX_TIME)) < i64::MAX);
    let fast = rate_map(&[(0, 999_000)], 8_000);
    assert!(fast.frame_at(Tick(i64::MAX)) < i64::MAX);
    assert_eq!(fast.ceil_tick_at(i64::MAX), Tick(i64::MAX));
    assert_eq!(fast.tick_at(i64::MIN), Tick(i64::MIN));
}

#[test]
fn negative_ticks_extend_the_first_tempo_below_zero() {
    let mut random = SplitMix64(0x7157_c001);
    for _ in 0..200 {
        let milli_bpm = random_tempo(&mut random);
        let rate = random_rate(&mut random);
        let map = rate_map(&[(0, milli_bpm), (1_000, 120_000)], rate);
        let ticks = 1 + random.below(1 << 40) as i64;
        let frame = map.frame_at(Tick(-ticks));
        assert_negative_within_bound_of_exact(milli_bpm, rate, ticks, frame);
    }
    let map = rate_map(&[(0, 120_000)], 48_000);
    for ticks in 0..1_000 {
        assert_eq!(map.frame_at(Tick(-ticks)), -25 * ticks);
        assert_eq!(map.tick_at(-25 * ticks), Tick(-ticks));
    }
}

#[test]
fn constant_tempos_with_whole_frames_per_tick_or_sixteenths_give_analytic_vectors() {
    let one_twenty = rate_map(&[(0, 120_000)], 48_000);
    for tick in 0..1_000_000 {
        assert_eq!(one_twenty.frame_at(Tick(tick)), 25 * tick);
    }
    for frame in (0..25_000_000).step_by(997) {
        assert_eq!(one_twenty.tick_at(frame), Tick(frame / 25));
        assert_eq!(one_twenty.ceil_tick_at(frame), Tick((frame + 24) / 25));
    }
    let double = rate_map(&[(0, 120_000)], 96_000);
    for tick in [1_450_000_000_000_000, MAX_TIME] {
        assert_eq!(one_twenty.frame_at(Tick(tick)), 25 * tick);
        assert_eq!(double.frame_at(Tick(tick)), 50 * tick);
    }
    let hundred = rate_map(&[(0, 100_000)], 44_100);
    assert_eq!(hundred.frame_at(Tick(16)), 441);
    for tick in 0..200_000 {
        assert_eq!(hundred.frame_at(Tick(tick)), tick * 441 / 16, "tick {tick}");
    }
}

#[test]
fn standard_midi_file_tempos_give_the_exact_floor_of_ticks_times_microseconds() {
    const TEMPOS: [(i64, u32, i128); 5] = [
        (0, 120_000, 500_000),
        (3_840, 100_000, 600_000),
        (8_640, 60_000, 1_000_000),
        (10_560, 75_000, 800_000),
        (14_400, 150_000, 400_000),
    ];
    let segments: Segments = TEMPOS
        .iter()
        .map(|&(tick, milli, _)| (tick, milli))
        .collect();
    let mut random = SplitMix64(0x7157_a006);
    let mut ticks = vec![
        0, 1, 959, 960, 3_839, 3_840, 3_841, 8_639, 8_640, 10_560, 14_400,
    ];
    ticks.extend((0..300).map(|_| random.below(40_000_000) as i64));
    for rate in [22_050, 44_100, 48_000, 96_000] {
        let map = rate_map(&segments, rate);
        for &tick in &ticks {
            let scaled_microseconds: i128 = TEMPOS
                .iter()
                .enumerate()
                .map(|(index, &(start, _, per_quarter))| {
                    let end = TEMPOS.get(index + 1).map_or(tick, |next| next.0.min(tick));
                    i128::from((end - start).max(0)) * per_quarter
                })
                .sum();
            let expected = scaled_microseconds * i128::from(rate) / (960 * 1_000_000);
            assert_eq!(
                i128::from(map.frame_at(Tick(tick))),
                expected,
                "{rate} Hz tick {tick}"
            );
        }
    }
}

const GOLDEN: &str = include_str!("data/time_frames.txt");

fn golden_segments() -> Segments {
    let mut random = SplitMix64(0x7157_901d);
    let mut segments = Vec::new();
    let mut tick = 0;
    for index in 0..300 {
        if index > 0 {
            let dividend = random.next();
            let modulus = [1, 4_000][random.below(2) as usize];
            tick += 1 + (dividend % modulus) as i64;
        }
        let milli_bpm = if random.below(6) == 0 {
            AWKWARD_TEMPOS[random.below(6) as usize]
        } else {
            10_000 + random.below(989_001) as u32
        };
        segments.push((tick, milli_bpm));
    }
    segments
}

#[test]
fn frames_equal_the_independently_generated_golden_table() {
    let segments = golden_segments();
    let maps: Vec<RateMap> = [44_100, 48_000, 96_000]
        .iter()
        .map(|&rate| rate_map(&segments, rate))
        .collect();
    let mut ticks: Vec<i64> = segments
        .iter()
        .flat_map(|&(tick, _)| [tick - 1, tick, tick + 1])
        .filter(|&tick| tick >= 0)
        .collect();
    let sweep = 10_000 - ticks.len() as i64;
    ticks.extend((0..sweep).map(|index| index * 34));
    let rows: Vec<&str> = GOLDEN.lines().collect();
    assert_eq!(rows.len(), 10_000);
    for (tick, row) in ticks.into_iter().map(Tick).zip(rows) {
        let frames: Vec<String> = maps
            .iter()
            .map(|map| map.frame_at(tick).to_string())
            .collect();
        assert_eq!(frames.join(" "), row, "tick {tick:?}");
    }
}

#[test]
fn a_constant_tempo_gives_the_exact_floor_at_every_integer_bpm_up_to_the_time_bound() {
    let ticks = [
        1_i64 << 40,
        (1 << 46) + 1,
        1 << 50,
        (1 << 52) + 7,
        MAX_TIME - 1,
        MAX_TIME,
    ];
    let mut whole = 0;
    for bpm in 10..=999_u32 {
        let milli_bpm = bpm * 1_000;
        for rate in [8_000_u32, 44_100, 48_000, 96_000, 192_000, 384_000] {
            let map = rate_map(&[(0, milli_bpm)], rate);
            for tick in ticks {
                let scaled = i128::from(tick) * 125 * i128::from(rate);
                let divisor = 2 * i128::from(milli_bpm);
                let frame = i64::try_from(scaled / divisor).unwrap_or(i64::MAX);
                let context = format!("{milli_bpm} mBPM, {rate} Hz, tick {tick}");
                assert_eq!(map.frame_at(Tick(tick)), frame, "{context}");
                let whole_and_unsaturated = scaled % divisor == 0 && frame < i64::MAX;
                if whole_and_unsaturated && divisor <= 125 * i128::from(rate) {
                    whole += 1;
                    assert_eq!(map.tick_at(frame), Tick(tick), "{context}");
                    assert_eq!(map.ceil_tick_at(frame), Tick(tick), "{context}");
                }
            }
        }
    }
    assert!(whole >= 1_000, "{whole}");
}

#[test]
fn whole_seconds_are_exact_on_both_sides_of_zero_when_the_step_is_a_power_of_two() {
    for (milli_bpm, ticks_per_second) in [
        (16_000, 256),
        (32_000, 512),
        (64_000, 1_024),
        (128_000, 2_048),
        (256_000, 4_096),
        (512_000, 8_192),
    ] {
        for rate in [1, 8_000, 44_100, 48_000, 384_000] {
            let map = rate_map(&[(0, milli_bpm)], rate);
            for seconds in 1..=3_i64 {
                let ticks = ticks_per_second * seconds;
                let frames = i64::from(rate) * seconds;
                let context = format!("{milli_bpm} mBPM, {rate} Hz, {seconds} s");
                assert_eq!(map.frame_at(Tick(ticks)), frames, "{context}");
                assert_eq!(map.frame_at(Tick(-ticks)), -frames, "{context}");
                assert_eq!(map.ceil_tick_at(-frames), Tick(-ticks), "{context}");
                if i64::from(rate) >= ticks_per_second {
                    assert_eq!(map.tick_at(frames), Tick(ticks), "{context}");
                    assert_eq!(map.tick_at(-frames), Tick(-ticks), "{context}");
                }
            }
        }
    }
    let slowest_rate = rate_map(&[(0, 16_000)], 1);
    assert_eq!(slowest_rate.frame_at(Tick(i64::MIN)), -(1 << 55));
}

#[test]
fn the_guard_is_two_to_the_minus_32_frame_so_the_first_frame_lost_before_zero_at_120_bpm_is_pinned()
{
    let map = rate_map(&[(0, 120_000)], 48_000);
    let step_excess_in_fifteenths_of_a_unit = 13_u64;
    let excess_per_tick = 48_000 * step_excess_in_fifteenths_of_a_unit / 15;
    let first_lost = (u64::MAX / excess_per_tick) as i64 + 1;
    for ticks in [first_lost - 1, first_lost, first_lost + 1] {
        let frame = map.frame_at(Tick(-ticks));
        assert_is_negative_q96_floor(120_000, 48_000, ticks, frame);
    }
    assert_eq!(map.frame_at(Tick(1 - first_lost)), -25 * (first_lost - 1));
    assert_eq!(map.frame_at(Tick(-first_lost)), -25 * first_lost - 1);
}

#[test]
fn rate_maps_are_cloneable_comparable_and_shareable_between_threads() {
    fn assert_traits<T: Clone + Eq + std::fmt::Debug + Send + Sync>() {}
    assert_traits::<RateMap>();
    let map = rate_map(&[(0, 120_000), (960, 90_000)], 48_000);
    assert_eq!(map.clone(), map);
    assert_ne!(map, rate_map(&[(0, 120_000), (961, 90_000)], 48_000));
}
