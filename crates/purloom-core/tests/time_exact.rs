#[path = "common/exact.rs"]
mod exact;

use exact::{
    assert_inverses, assert_is_negative_q96_floor, assert_is_q96_floor,
    assert_negative_within_bound_of_exact, assert_within_bound_of_exact, exact_position,
    query_ticks, random_rate, random_segments, random_tempo, rate_map, Segments, SplitMix64,
};
use purloom_core::{Tick, MAX_TIME};

#[test]
fn frame_at_matches_the_exact_rational_position_within_the_guard_and_the_rounding_bound() {
    let mut random = SplitMix64(0x7157_a001);
    for _ in 0..400 {
        let segments = random_segments(&mut random);
        let rate = random_rate(&mut random);
        let map = rate_map(&segments, rate);
        let mut ticks = query_ticks(&mut random, &segments);
        ticks.extend([MAX_TIME - 1, MAX_TIME]);
        for tick in ticks {
            let frame = map.frame_at(Tick(tick));
            assert_within_bound_of_exact(&segments, rate, tick, frame);
        }
    }
}

#[test]
fn forty_four_one_and_forty_eight_khz_both_match_the_exact_position() {
    let mut random = SplitMix64(0x7157_a002);
    for _ in 0..120 {
        let segments = random_segments(&mut random);
        let ticks = query_ticks(&mut random, &segments);
        for rate in [44_100, 48_000] {
            let map = rate_map(&segments, rate);
            for &tick in &ticks {
                let frame = map.frame_at(Tick(tick));
                assert_within_bound_of_exact(&segments, rate, tick, frame);
            }
        }
    }
}

#[test]
fn a_thousand_one_tick_segments_at_98466_milli_bpm_do_not_trail() {
    let segments: Segments = (0..1_000).map(|tick| (tick, 98_466)).collect();
    let map = rate_map(&segments, 44_100);
    let constant = rate_map(&[(0, 98_466)], 44_100);
    for tick in 0..=1_000 {
        let frame = map.frame_at(Tick(tick));
        assert_eq!(frame, constant.frame_at(Tick(tick)), "tick {tick}");
        let (numerator, denominator) = exact_position(&[(0, 98_466)], 44_100, tick);
        assert!(numerator >= denominator.mul(frame as u64), "tick {tick}");
        assert!(numerator < denominator.mul(frame as u64 + 1), "tick {tick}");
    }
}

#[test]
fn frames_match_the_exact_position_across_tempo_changes_up_to_the_time_bound() {
    let segments: Segments = vec![
        (0, 133_333),
        (1, 71_250),
        (7_777, 999_000),
        (15_001, 10_000),
        (MAX_TIME, 500_000),
    ];
    for rate in [8_000, 44_100, 48_000, 88_200, 96_000, 192_000] {
        let map = rate_map(&segments, rate);
        for tick in [
            0,
            1,
            2,
            959,
            960,
            7_776,
            7_777,
            7_778,
            15_000,
            15_001,
            15_002,
            1_000_000,
            1 << 40,
            MAX_TIME - 1,
            MAX_TIME,
        ] {
            assert_within_bound_of_exact(&segments, rate, tick, map.frame_at(Tick(tick)));
        }
        assert_negative_within_bound_of_exact(133_333, rate, 3, map.frame_at(Tick(-3)));
    }
}

#[test]
fn a_marker_that_repeats_the_tempo_in_effect_changes_nothing() {
    let mut random = SplitMix64(0x7157_d001);
    let mut inserted = 0;
    while inserted < 120 {
        let segments = random_segments(&mut random);
        let rate = random_rate(&mut random);
        let last = segments[segments.len() - 1].0 as u64;
        let at = 1 + random.below(last + (1 << 20)) as i64;
        if segments.iter().any(|&(tick, _)| tick == at) {
            continue;
        }
        inserted += 1;
        let in_effect = segments.iter().rev().find(|segment| segment.0 <= at);
        let mut marked = segments.clone();
        marked.push((at, in_effect.unwrap().1));
        marked.sort_unstable();
        let (plain, with_marker) = (rate_map(&segments, rate), rate_map(&marked, rate));
        let mut ticks = query_ticks(&mut random, &segments);
        ticks.extend([at - 1, at, at + 1]);
        for tick in ticks.into_iter().map(Tick) {
            let frame = plain.frame_at(tick);
            assert_eq!(
                with_marker.frame_at(tick),
                frame,
                "{rate} Hz {tick:?} at {at}"
            );
            for probe in [frame - 1, frame, frame + 1] {
                assert_eq!(with_marker.tick_at(probe), plain.tick_at(probe));
                assert_eq!(with_marker.ceil_tick_at(probe), plain.ceil_tick_at(probe));
            }
        }
    }
    let evidence = rate_map(&[(0, 100_000), (1, 100_000)], 44_100);
    assert_eq!(evidence.frame_at(Tick(16)), 441);
    assert_eq!(evidence.tick_at(441), Tick(16));
}

#[test]
fn an_interval_is_the_floor_or_the_ceiling_of_its_exact_length() {
    let mut random = SplitMix64(0x7157_e001);
    for _ in 0..160 {
        let segments = random_segments(&mut random);
        let rate = random_rate(&mut random);
        let map = rate_map(&segments, rate);
        let mut ticks = query_ticks(&mut random, &segments);
        ticks.sort_unstable();
        ticks.dedup();
        for _ in 0..30 {
            let first = random.below(ticks.len() as u64) as usize;
            let second = random.below(ticks.len() as u64) as usize;
            if first >= second {
                continue;
            }
            let (from, to) = (ticks[first], ticks[second]);
            let (start, common) = exact_position(&segments, rate, from);
            let (end, _) = exact_position(&segments, rate, to);
            let gap = (map.frame_at(Tick(to)) - map.frame_at(Tick(from))) as u64;
            let context = format!("{rate} Hz, {from}..{to}, {segments:?}");
            assert!(end < start.add(&common.mul(gap + 1)), "{context}");
            assert!(end.add(&common) > start.add(&common.mul(gap)), "{context}");
        }
    }
}

#[test]
fn a_rate_n_times_larger_disagrees_with_n_times_the_smaller_by_at_most_n_minus_one() {
    let mut random = SplitMix64(0x7157_f001);
    for _ in 0..120 {
        let segments = random_segments(&mut random);
        let ticks = query_ticks(&mut random, &segments);
        for base in [8_000, 11_025, 22_050, 44_100, 48_000, 96_000] {
            let small = rate_map(&segments, base);
            for n in 2..=4_u32 {
                let large = rate_map(&segments, base * n);
                for &tick in &ticks {
                    let low = i64::from(n) * small.frame_at(Tick(tick));
                    let frame = large.frame_at(Tick(tick));
                    let context = format!("{base} Hz x {n}, tick {tick}, {segments:?}");
                    assert!(low <= frame && frame < low + i64::from(n), "{context}");
                }
            }
        }
    }
}

#[test]
fn both_inverses_bracket_every_frame_on_random_maps() {
    let mut random = SplitMix64(0x7157_b005);
    for _ in 0..250 {
        let segments = random_segments(&mut random);
        let map = rate_map(&segments, random_rate(&mut random));
        let mut frames = vec![i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX];
        for tick in query_ticks(&mut random, &segments) {
            let frame = map.frame_at(Tick(tick));
            frames.extend([frame - 1, frame, frame + 1]);
        }
        let top = map.frame_at(Tick(1 << 41)) as u64;
        frames.extend((0..12).map(|_| random.below(top + 1) as i64));
        for frame in frames {
            assert_inverses(&map, frame);
        }
    }
}

#[test]
fn a_tick_of_at_least_one_frame_round_trips_through_both_inverses() {
    let mut random = SplitMix64(0x7157_b006);
    let (mut long, mut short) = (0, 0);
    for round in 0..400 {
        let segments = random_segments(&mut random);
        let rate = if round % 2 == 0 {
            random_rate(&mut random)
        } else {
            8_000 + random.below(8_000) as u32
        };
        let map = rate_map(&segments, rate);
        let at_least_one_frame = segments
            .iter()
            .all(|&(_, milli_bpm)| 2 * u64::from(milli_bpm) <= 125 * u64::from(rate));
        for tick in query_ticks(&mut random, &segments).into_iter().map(Tick) {
            let frame = map.frame_at(tick);
            if at_least_one_frame {
                assert_eq!(map.tick_at(frame), tick, "{rate} Hz, {segments:?}");
                assert_eq!(map.ceil_tick_at(frame), tick, "{rate} Hz, {segments:?}");
            } else {
                assert!(map.tick_at(frame) >= tick && map.ceil_tick_at(frame) <= tick);
            }
        }
        if at_least_one_frame {
            long += 1;
        } else {
            short += 1;
        }
    }
    assert!(long >= 100 && short >= 100, "{long} long, {short} short");
}

#[test]
fn the_round_trip_condition_is_tight_at_exactly_one_frame_per_tick() {
    let exact = rate_map(&[(0, 500_000)], 8_000);
    let shorter = rate_map(&[(0, 500_001)], 8_000);
    for tick in (0..100_000).map(Tick) {
        assert_eq!(exact.frame_at(tick), tick.0);
        assert_eq!(exact.tick_at(tick.0), tick);
    }
    assert_eq!(shorter.frame_at(Tick(0)), 0);
    assert_eq!(shorter.frame_at(Tick(1)), 0);
    assert_eq!(shorter.tick_at(0), Tick(1));
    assert_eq!(shorter.ceil_tick_at(0), Tick(0));
}

#[test]
fn a_tick_of_exactly_one_frame_round_trips_at_every_scale_up_to_the_time_bound() {
    let mut pairs: Vec<(u32, u32, i64)> = (8_000..16_000_u32)
        .step_by(2)
        .map(|rate| (rate, rate / 2 * 125, 1 << 50))
        .filter(|&(_, milli_bpm, _)| milli_bpm <= 999_000)
        .collect();
    assert_eq!(pairs.len(), 3_993);
    pairs.extend([
        (8_006, 500_375, 7_019_309_008_260_864),
        (15_830, 989_375, 2_372_266_470_384_458),
    ]);
    for (rate, milli_bpm, tick) in pairs {
        let map = rate_map(&[(0, milli_bpm)], rate);
        for tick in [tick, tick + 1, MAX_TIME - 1, MAX_TIME] {
            let frame = map.frame_at(Tick(tick));
            let context = format!("{rate} Hz, {milli_bpm} mBPM, tick {tick}");
            assert_eq!(frame, tick, "{context}");
            assert_eq!(map.tick_at(frame), Tick(tick), "{context}");
            assert_eq!(map.ceil_tick_at(frame), Tick(tick), "{context}");
        }
    }
}

#[test]
fn a_tick_that_starts_inside_a_frame_belongs_to_that_frame() {
    let map = rate_map(&[(0, 120_000)], 44_100);
    assert_eq!(map.frame_at(Tick(96)), 2_205);
    assert_eq!(map.frame_at(Tick(97)), 2_227);
    assert_eq!(map.frame_at(Tick(98)), 2_250);
    assert_eq!(map.tick_at(2_226), Tick(96));
    assert_eq!(map.tick_at(2_227), Tick(97));
    assert_eq!(map.tick_at(2_249), Tick(97));
    assert_eq!(map.ceil_tick_at(2_227), Tick(97));
    assert_eq!(map.ceil_tick_at(2_228), Tick(98));
}

fn random_wide_segments(random: &mut SplitMix64) -> Segments {
    let count = 1 + random.below(40);
    let mut ticks: Vec<i64> = (1..count)
        .map(|_| 1 + (random.below(MAX_TIME as u64) >> random.below(40)) as i64)
        .collect();
    ticks.sort_unstable();
    ticks.dedup();
    let mut segments = vec![(0, random_tempo(random))];
    for tick in ticks {
        segments.push((tick, random_tempo(random)));
    }
    segments
}

#[test]
fn frame_at_is_bit_exact_against_the_q96_formula_in_big_integers_for_every_i64_tick() {
    let mut random = SplitMix64(0x7157_a0f1);
    for _ in 0..300 {
        let segments = random_wide_segments(&mut random);
        let rate = random_rate(&mut random);
        let map = rate_map(&segments, rate);
        let mut ticks = vec![
            0,
            1,
            MAX_TIME - 1,
            MAX_TIME,
            MAX_TIME + 1,
            i64::MAX - 1,
            i64::MAX,
        ];
        for &(tick, _) in &segments {
            ticks.extend([tick - 1, tick, tick + 1]);
        }
        ticks.extend((0..12).map(|_| (random.next() >> 1 >> random.below(60)) as i64));
        for tick in ticks.into_iter().filter(|&tick| tick >= 0) {
            assert_is_q96_floor(&segments, rate, tick, map.frame_at(Tick(tick)));
        }
        let ticks = 1 + (random.below(1 << 50) >> random.below(50)) as i64;
        let frame = map.frame_at(Tick(-ticks));
        assert_is_negative_q96_floor(segments[0].1, rate, ticks, frame);
    }
}
