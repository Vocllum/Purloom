use purloom_core::{Error, InvariantViolation, Meter, Tempo, TempoMap, Tick, PPQ};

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

#[test]
fn constant_tempo_converts_exactly_at_one_hundred_twenty_bpm() {
    let map = TempoMap::constant(48_000, Tempo::from_bpm(120).unwrap()).unwrap();
    assert_eq!(map.sample_rate(), 48_000);
    assert_eq!(map.frame_at(Tick(1)), 25);
    assert_eq!(map.frame_at(Tick::from_beats(1)), 24_000);
    assert_eq!(map.frame_at(Tick(-1)), -25);
    assert_eq!(map.tick_at(24_000), Tick(960));
    assert_eq!(map.tick_at(24), Tick(0));
    assert_eq!(map.tick_at(25), Tick(1));
    assert_eq!(map.tick_at(-1), Tick(-1));
    assert_eq!(map.tempo_at(Tick(1_000_000)), Tempo::from_bpm(120).unwrap());
}

#[test]
fn tempo_changes_accumulate_from_the_start_of_each_segment() {
    let map = TempoMap::new(
        48_000,
        Tempo::from_bpm(120).unwrap(),
        &[
            (Tick::from_beats(1), Tempo::from_bpm(60).unwrap()),
            (Tick::from_beats(3), Tempo::from_bpm(240).unwrap()),
        ],
    )
    .unwrap();
    assert_eq!(map.frame_at(Tick::from_beats(1)), 24_000);
    assert_eq!(map.frame_at(Tick::from_beats(2)), 72_000);
    assert_eq!(map.frame_at(Tick::from_beats(3)), 120_000);
    assert_eq!(map.frame_at(Tick::from_beats(5)), 144_000);
    assert_eq!(map.tick_at(72_000), Tick::from_beats(2));
    assert_eq!(map.tick_at(132_000), Tick::from_beats(4));
    assert_eq!(map.tempo_at(Tick(959)), Tempo::from_bpm(120).unwrap());
    assert_eq!(map.tempo_at(Tick(960)), Tempo::from_bpm(60).unwrap());
    assert_eq!(
        map.changes().collect::<Vec<_>>(),
        vec![
            (Tick(0), Tempo::from_bpm(120).unwrap()),
            (Tick(960), Tempo::from_bpm(60).unwrap()),
            (Tick(2_880), Tempo::from_bpm(240).unwrap()),
        ]
    );
}

#[test]
fn conversions_are_monotonic_and_floor_consistent_across_changes() {
    let map = TempoMap::new(
        44_100,
        tempo(133_333),
        &[(Tick(7_777), tempo(71_250)), (Tick(15_001), tempo(999_000))],
    )
    .unwrap();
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
    assert_eq!(
        invariant(TempoMap::constant(0, base)),
        InvariantViolation::SampleRate
    );
    for changes in [
        vec![(Tick(0), base)],
        vec![(Tick(-5), base)],
        vec![(Tick(100), base), (Tick(100), base)],
        vec![(Tick(200), base), (Tick(100), base)],
    ] {
        assert_eq!(
            invariant(TempoMap::new(48_000, base, &changes)),
            InvariantViolation::TempoMap
        );
    }
}
