use purloom_core::{
    Error, InvariantViolation, Meter, MeterMap, RateMap, Tempo, TempoMap, Tick, MAX_TIME, PPQ,
};

fn tempo(milli_bpm: u32) -> Tempo {
    Tempo::from_milli_bpm(milli_bpm).unwrap()
}

fn invariant(result: purloom_core::Result<impl std::fmt::Debug>) -> InvariantViolation {
    match result {
        Err(Error::InvariantViolation(invariant)) => invariant,
        other => panic!("expected an invariant violation, got {other:?}"),
    }
}

#[test]
fn meters_measure_beats_and_bars_in_ticks() {
    assert_eq!(PPQ, 960);
    assert_eq!(Meter::COMMON.beat(), Tick(960));
    assert_eq!(Meter::COMMON.bar(), Tick(3_840));
    let compound = Meter::new(6, 8).unwrap();
    assert_eq!(compound.beat(), Tick(480));
    assert_eq!(compound.bar(), Tick(2_880));
    for (numerator, denominator) in [(0, 4), (4, 0), (4, 3), (4, 64)] {
        assert_eq!(
            invariant(Meter::new(numerator, denominator)),
            InvariantViolation::Meter
        );
    }
}

#[test]
fn tempo_range_is_ten_to_nine_hundred_ninety_nine_bpm() {
    assert_eq!(Tempo::from_bpm(120).unwrap().milli_bpm(), 120_000);
    assert_eq!(tempo(133_333).bpm(), 133.333);
    assert!(Tempo::from_milli_bpm(10_000).is_ok());
    assert!(Tempo::from_milli_bpm(999_000).is_ok());
    for milli_bpm in [0, 9_999, 999_001] {
        assert_eq!(
            invariant(Tempo::from_milli_bpm(milli_bpm)),
            InvariantViolation::Tempo
        );
    }
    assert_eq!(
        invariant(Tempo::from_bpm(u32::MAX)),
        InvariantViolation::Tempo
    );
}

#[test]
fn ticks_snap_to_the_nearest_grid_line_with_ties_rounding_up() {
    let eighth = Tick(480);
    assert_eq!(Tick(239).snap(eighth), Tick(0));
    assert_eq!(Tick(240).snap(eighth), Tick(480));
    assert_eq!(Tick(719).snap(eighth), Tick(480));
    assert_eq!(Tick(-240).snap(eighth), Tick(0));
    assert_eq!(Tick(-241).snap(eighth), Tick(-480));
    assert_eq!(Tick(959).floor_to(eighth), Tick(480));
    assert_eq!(Tick(-1).floor_to(eighth), Tick(-480));
    assert_eq!(Tick(5) + Tick(7), Tick(12));
    assert_eq!(Tick(5) - Tick(7), Tick(-2));
    assert_eq!(Tick::from_beats(3), Tick(2_880));
}

fn rate_map(map: &TempoMap, rate: u32) -> RateMap {
    map.at_rate(rate).unwrap()
}

#[test]
fn constant_tempo_converts_exactly_at_one_hundred_twenty_bpm() {
    let tempo_map = TempoMap::constant(Tempo::from_bpm(120).unwrap());
    let map = rate_map(&tempo_map, 48_000);
    assert_eq!(map.rate(), 48_000);
    assert_eq!(map.frame_at(Tick(1)), 25);
    assert_eq!(map.frame_at(Tick::from_beats(1)), 24_000);
    assert_eq!(map.frame_at(Tick(-1)), -25);
    assert_eq!(map.tick_at(24_000), Tick(960));
    assert_eq!(map.tick_at(24), Tick(0));
    assert_eq!(map.tick_at(25), Tick(1));
    assert_eq!(map.tick_at(-1), Tick(-1));
    assert_eq!(
        tempo_map.tempo_at(Tick(1_000_000)),
        Tempo::from_bpm(120).unwrap()
    );
}

fn three_segment_map() -> TempoMap {
    TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[
            (Tick::from_beats(1), Tempo::from_bpm(60).unwrap()),
            (Tick::from_beats(3), Tempo::from_bpm(240).unwrap()),
        ],
    )
    .unwrap()
}

#[test]
fn tempo_changes_accumulate_from_the_start_of_each_segment() {
    let tempo_map = three_segment_map();
    let map = rate_map(&tempo_map, 48_000);
    assert_eq!(map.frame_at(Tick::from_beats(1)), 24_000);
    assert_eq!(map.frame_at(Tick::from_beats(2)), 72_000);
    assert_eq!(map.frame_at(Tick::from_beats(3)), 120_000);
    assert_eq!(map.frame_at(Tick::from_beats(5)), 144_000);
    assert_eq!(map.tick_at(72_000), Tick::from_beats(2));
    assert_eq!(map.tick_at(132_000), Tick::from_beats(4));
    assert_eq!(tempo_map.tempo_at(Tick(959)), Tempo::from_bpm(120).unwrap());
    assert_eq!(tempo_map.tempo_at(Tick(960)), Tempo::from_bpm(60).unwrap());
    assert_eq!(
        tempo_map.changes().collect::<Vec<_>>(),
        vec![
            (Tick(0), Tempo::from_bpm(120).unwrap()),
            (Tick(960), Tempo::from_bpm(60).unwrap()),
            (Tick(2_880), Tempo::from_bpm(240).unwrap()),
        ]
    );
}

#[test]
fn conversions_are_monotonic_and_floor_consistent_across_changes() {
    let tempo_map = TempoMap::new(
        tempo(133_333),
        &[(Tick(7_777), tempo(71_250)), (Tick(15_001), tempo(999_000))],
    )
    .unwrap();
    let map = rate_map(&tempo_map, 44_100);
    let mut previous = i64::MIN;
    for tick in (0..40_000).step_by(7).map(Tick) {
        let frame = map.frame_at(tick);
        assert!(frame >= previous, "frame_at decreased at {tick:?}");
        previous = frame;
        let back = map.tick_at(frame);
        assert!(back <= tick && back.0 >= tick.0 - 1, "{tick:?} -> {back:?}");
    }
    for frame in (0..600_000).step_by(997) {
        let tick = map.tick_at(frame);
        assert!(map.frame_at(tick) <= frame);
        assert!(map.frame_at(Tick(tick.0 + 1)) >= frame);
    }
}

#[test]
fn invalid_tempo_maps_are_rejected() {
    let base = Tempo::from_bpm(100).unwrap();
    for changes in [
        vec![(Tick(0), base)],
        vec![(Tick(-5), base)],
        vec![(Tick(100), base), (Tick(100), base)],
        vec![(Tick(200), base), (Tick(100), base)],
        vec![(Tick(MAX_TIME + 1), base)],
        vec![(Tick(100), base), (Tick(i64::MAX), base)],
    ] {
        assert_eq!(
            invariant(TempoMap::new(base, &changes)),
            InvariantViolation::TempoMap,
            "{changes:?}"
        );
    }
}

#[test]
fn rate_views_reject_only_a_zero_rate() {
    let map = TempoMap::constant(tempo(120_000));
    assert_eq!(invariant(map.at_rate(0)), InvariantViolation::SampleRate);
    for rate in [1, 8_000, 192_000, 384_000, u32::MAX] {
        assert_eq!(map.at_rate(rate).unwrap().rate(), rate);
    }
}

#[test]
fn max_time_is_two_to_the_fifty_third_and_tempo_changes_may_sit_on_it() {
    assert_eq!(MAX_TIME, 1 << 53);
    let base = tempo(120_000);
    let map = TempoMap::new(
        base,
        &[(Tick(MAX_TIME - 1), tempo(60_000)), (Tick(MAX_TIME), base)],
    )
    .unwrap();
    assert_eq!(map.changes().last(), Some((Tick(MAX_TIME), base)));
    assert_eq!(map.tempo_at(Tick(MAX_TIME)), base);
}

fn oracle_frame_at(rate: u32, initial: Tempo, changes: &[(Tick, Tempo)], tick: i64) -> i128 {
    let mut segments = vec![(0_i64, initial)];
    segments.extend(changes.iter().map(|&(tick, tempo)| (tick.0, tempo)));
    let mut anchor = 0_i128;
    for (index, &(start, tempo)) in segments.iter().enumerate() {
        let next = segments.get(index + 1).map(|segment| segment.0);
        let frames_per_tick_numerator = 60_000_i128 * i128::from(rate);
        let frames_per_tick_denominator = i128::from(tempo.milli_bpm()) * i128::from(PPQ);
        match next {
            Some(next) if tick >= next => {
                anchor += (i128::from(next - start) * frames_per_tick_numerator)
                    .div_euclid(frames_per_tick_denominator);
            }
            _ => {
                return anchor
                    + (i128::from(tick - start) * frames_per_tick_numerator)
                        .div_euclid(frames_per_tick_denominator)
            }
        }
    }
    unreachable!("the last segment always matches")
}

#[test]
fn rate_views_follow_the_segment_by_segment_definition_at_every_supported_rate() {
    let initial = tempo(133_333);
    let changes = [
        (Tick(1), tempo(71_250)),
        (Tick(7_777), tempo(999_000)),
        (Tick(15_001), tempo(10_000)),
        (Tick(MAX_TIME), tempo(500_000)),
    ];
    let tempo_map = TempoMap::new(initial, &changes).unwrap();
    for rate in [8_000, 44_100, 48_000, 88_200, 96_000, 192_000] {
        let map = rate_map(&tempo_map, rate);
        for tick in [
            -3,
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
            let expected = oracle_frame_at(rate, initial, &changes, tick);
            assert_eq!(
                i128::from(map.frame_at(Tick(tick))),
                expected.min(i128::from(i64::MAX)),
                "{rate} Hz, tick {tick}"
            );
        }
    }
}

#[test]
fn ceiling_conversion_is_the_first_tick_at_or_after_the_frame_on_one_segment() {
    let tempo_map = TempoMap::constant(tempo(120_000));
    for rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
        let map = rate_map(&tempo_map, rate);
        for frame in (0..400_000).step_by(311) {
            let ceiled = map.ceil_tick_at(frame);
            let floored = map.tick_at(frame);
            assert!(map.frame_at(ceiled) >= frame, "{rate} Hz frame {frame}");
            assert!(ceiled.0 - floored.0 <= 1);
            if ceiled.0 > 0 {
                assert!(
                    map.frame_at(Tick(ceiled.0 - 1)) < frame,
                    "{rate} Hz frame {frame}"
                );
            }
        }
    }
    let map = rate_map(&tempo_map, 48_000);
    assert_eq!(map.ceil_tick_at(0), Tick(0));
    assert_eq!(map.ceil_tick_at(1), Tick(1));
    assert_eq!(map.ceil_tick_at(25), Tick(1));
    assert_eq!(map.ceil_tick_at(26), Tick(2));
    assert_eq!(map.ceil_tick_at(24_000), Tick(960));
    assert_eq!(map.ceil_tick_at(24_001), Tick(961));
    assert_eq!(map.ceil_tick_at(-1), Tick(0));
}

#[test]
fn ceiling_conversion_never_precedes_the_frame_across_tempo_changes() {
    let tempo_map = three_segment_map();
    for rate in [8_000, 44_100, 48_000, 192_000] {
        let map = rate_map(&tempo_map, rate);
        let mut previous = Tick(i64::MIN);
        for frame in (0..2_000_000).step_by(1_009) {
            let ceiled = map.ceil_tick_at(frame);
            assert!(map.frame_at(ceiled) >= frame, "{rate} Hz frame {frame}");
            assert!(ceiled >= previous, "ceil decreased at {frame}");
            assert!(ceiled >= map.tick_at(frame));
            previous = ceiled;
        }
    }
}

#[test]
fn conversions_saturate_instead_of_overflowing_at_the_extremes() {
    let slow = TempoMap::constant(tempo(10_000));
    let map = rate_map(&slow, 192_000);
    assert_eq!(map.frame_at(Tick(i64::MAX)), i64::MAX);
    assert_eq!(map.frame_at(Tick(i64::MIN)), i64::MIN);
    let fast = rate_map(&TempoMap::constant(tempo(999_000)), 8_000);
    assert_eq!(fast.tick_at(i64::MAX), Tick(i64::MAX));
    assert_eq!(fast.tick_at(i64::MIN), Tick(i64::MIN));
    assert_eq!(fast.ceil_tick_at(i64::MAX), Tick(i64::MAX));
}

fn meter(numerator: u8, denominator: u8) -> Meter {
    Meter::new(numerator, denominator).unwrap()
}

#[test]
fn meter_maps_start_at_zero_and_strictly_increase_within_max_time() {
    let map = MeterMap::new(&[
        (Tick(0), meter(4, 4)),
        (Tick(3_840), meter(3, 4)),
        (Tick(MAX_TIME), meter(7, 8)),
    ])
    .unwrap();
    assert_eq!(map.entries().len(), 3);
    assert_eq!(map.meter_at(Tick(-1)), meter(4, 4));
    assert_eq!(map.meter_at(Tick(3_839)), meter(4, 4));
    assert_eq!(map.meter_at(Tick(3_840)), meter(3, 4));
    assert_eq!(map.meter_at(Tick(MAX_TIME)), meter(7, 8));
    assert_eq!(
        MeterMap::constant(Meter::COMMON).entries(),
        [(Tick(0), Meter::COMMON)]
    );
    assert_eq!(MeterMap::default(), MeterMap::constant(Meter::COMMON));
    for entries in [
        vec![],
        vec![(Tick(1), meter(4, 4))],
        vec![(Tick(-1), meter(4, 4))],
        vec![(Tick(0), meter(4, 4)), (Tick(0), meter(3, 4))],
        vec![
            (Tick(0), meter(4, 4)),
            (Tick(10), meter(3, 4)),
            (Tick(10), meter(2, 4)),
        ],
        vec![
            (Tick(0), meter(4, 4)),
            (Tick(10), meter(3, 4)),
            (Tick(5), meter(2, 4)),
        ],
        vec![(Tick(0), meter(4, 4)), (Tick(MAX_TIME + 1), meter(3, 4))],
    ] {
        assert_eq!(
            invariant(MeterMap::new(&entries)),
            InvariantViolation::MeterMap,
            "{entries:?}"
        );
    }
}
