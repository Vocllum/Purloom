use purloom_core::{
    Error, InvariantViolation, Meter, MeterMap, Tempo, TempoMap, Tick, MAX_TEMPO_CHANGES, MAX_TIME,
    PPQ,
};

const TICKS: [i64; 13] = [
    i64::MIN,
    i64::MIN + 1,
    -MAX_TIME - 1,
    -MAX_TIME,
    -1,
    0,
    1,
    960 * 123_456,
    MAX_TIME - 1,
    MAX_TIME,
    MAX_TIME + 1,
    i64::MAX - 1,
    i64::MAX,
];
const RATES: [u32; 6] = [1, 8_000, 44_100, 192_000, 4_000_000_000, u32::MAX];
const GRIDS: [i64; 8] = [1, 2, 3, 960, 1 << 40, MAX_TIME, i64::MAX - 1, i64::MAX];

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: i64) -> i64 {
        (self.next() % bound as u64) as i64
    }
}

fn constant(milli_bpm: u32) -> TempoMap {
    TempoMap::constant(Tempo::from_milli_bpm(milli_bpm).unwrap())
}

fn busiest() -> TempoMap {
    let step = MAX_TIME / MAX_TEMPO_CHANGES as i64;
    let changes: Vec<_> = (1..=MAX_TEMPO_CHANGES as i64)
        .map(|index| {
            let milli_bpm = if index % 2 == 0 { 10_000 } else { 999_000 };
            (
                Tick(index * step),
                Tempo::from_milli_bpm(milli_bpm).unwrap(),
            )
        })
        .collect();
    assert_eq!(changes.last().unwrap().0, Tick(MAX_TIME));
    TempoMap::new(Tempo::DEFAULT, &changes).unwrap()
}

fn maps() -> Vec<TempoMap> {
    vec![
        constant(10_000),
        constant(120_000),
        constant(999_000),
        busiest(),
    ]
}

fn violation<T: std::fmt::Debug>(result: Result<T, Error>) -> InvariantViolation {
    match result {
        Err(Error::InvariantViolation(found)) => found,
        other => panic!("expected an invariant violation, found {other:?}"),
    }
}

#[test]
fn from_beats_is_exact_up_to_the_largest_beat_count_that_fits() {
    let domain = MAX_TIME / PPQ;
    assert_eq!(domain, 9_382_499_223_688);
    for beats in [-domain - 1, -domain, -1, 0, 1, domain, domain + 1] {
        let wide = i128::from(beats) * 960;
        assert_eq!(i128::from(Tick::from_beats(beats).0), wide, "{beats}");
    }
    let last = 9_607_679_205_057_058;
    assert_eq!(Tick::from_beats(last), Tick(9_223_372_036_854_775_680));
    assert_eq!(Tick::from_beats(-last), Tick(-9_223_372_036_854_775_680));
}

#[test]
fn addition_and_subtraction_are_exact_within_the_time_domain() {
    let edge = [-MAX_TIME, -1, 0, 1, MAX_TIME];
    for left in edge {
        for right in edge {
            let (a, b) = (Tick(left), Tick(right));
            let (left, right) = (i128::from(left), i128::from(right));
            assert_eq!(i128::from((a + b).0), left + right);
            assert_eq!(i128::from((a - b).0), left - right);
        }
    }
    assert_eq!(Tick(MAX_TIME) + Tick(MAX_TIME), Tick(1 << 54));
    assert_eq!(Tick(-MAX_TIME) - Tick(MAX_TIME), Tick(-(1 << 54)));
}

#[test]
fn snapping_matches_a_nearest_multiple_search_across_the_time_domain() {
    let mut random = SplitMix64(0x71C4_0001);
    let mut cases: Vec<(i64, i64)> = Vec::new();
    for tick in [-MAX_TIME, -MAX_TIME + 1, -1, 0, 1, MAX_TIME - 1, MAX_TIME] {
        cases.extend(GRIDS.iter().map(|&grid| (tick, grid)));
    }
    for _ in 0..20_000 {
        let tick = random.below(2 * MAX_TIME + 1) - MAX_TIME;
        let bits = 1 + random.below(60);
        let grid = 1 + random.below(1 << bits);
        cases.push((tick, grid));
    }
    for (tick, grid) in cases {
        let (x, g) = (i128::from(tick), i128::from(grid));
        let lower = x - x.rem_euclid(g);
        let nearest = if x - lower >= lower + g - x {
            lower + g
        } else {
            lower
        };
        let (snapped, floored) = (Tick(tick).snap(Tick(grid)), Tick(tick).floor_to(Tick(grid)));
        assert_eq!(i128::from(snapped.0), nearest, "snap {tick} to {grid}");
        assert_eq!(i128::from(floored.0), lower, "floor {tick} to {grid}");
    }
}

#[test]
#[should_panic(expected = "snap grid must be positive")]
fn snap_keeps_its_asserted_precondition() {
    let _ = Tick(1).snap(Tick(0));
}

#[test]
#[should_panic(expected = "floor grid must be positive")]
fn floor_to_keeps_its_asserted_precondition() {
    let _ = Tick(1).floor_to(Tick(-1));
}

#[test]
fn every_conversion_is_total_and_monotone_at_the_extremes_for_every_rate() {
    for map in maps() {
        for rate in RATES {
            let view = map.at_rate(rate).unwrap();
            assert_eq!(view.rate(), rate);
            let frames: Vec<i64> = TICKS
                .iter()
                .map(|&tick| view.frame_at(Tick(tick)))
                .collect();
            assert!(
                frames.windows(2).all(|pair| pair[0] <= pair[1]),
                "{rate}: {frames:?}"
            );
            let mut ticks_of_frames = Vec::new();
            for &frame in &TICKS {
                let (floor, ceil) = (view.tick_at(frame), view.ceil_tick_at(frame));
                if floor.0 > i64::MIN && ceil.0 < i64::MAX {
                    assert!(ceil.0 - floor.0 <= 1, "{rate} frame {frame}");
                    assert_eq!(
                        view.frame_at(ceil) == frame,
                        ceil <= floor,
                        "{rate} frame {frame}"
                    );
                }
                ticks_of_frames.push((floor, ceil));
            }
            assert!(ticks_of_frames
                .windows(2)
                .all(|pair| pair[0].0 <= pair[1].0));
            assert!(ticks_of_frames
                .windows(2)
                .all(|pair| pair[0].1 <= pair[1].1));
            if map.changes().count() == 1 {
                for tick in [0, 1, 960, MAX_TIME - 1, MAX_TIME] {
                    let frame = view.frame_at(Tick(tick));
                    if frame < i64::MAX {
                        assert!(view.ceil_tick_at(frame).0 <= tick, "{rate} tick {tick}");
                        assert!(tick <= view.tick_at(frame).0, "{rate} tick {tick}");
                    }
                }
            }
        }
        assert_eq!(violation(map.at_rate(0)), InvariantViolation::SampleRate);
    }
}

#[test]
fn conversions_match_hand_computed_constants_at_the_time_bound() {
    let view = constant(120_000).at_rate(48_000).unwrap();
    assert_eq!(view.frame_at(Tick(MAX_TIME)), 225_179_981_368_524_800);
    assert_eq!(view.frame_at(Tick(-MAX_TIME)), -225_179_981_368_524_801);
    assert_eq!(view.frame_at(Tick(1 - MAX_TIME)), -225_179_981_368_524_776);
    assert_eq!(view.tick_at(225_179_981_368_524_800), Tick(MAX_TIME));
    assert_eq!(view.tick_at(-225_179_981_368_524_800), Tick(-MAX_TIME));
    assert_eq!(view.tick_at(-225_179_981_368_524_801), Tick(-MAX_TIME));
    assert_eq!(view.ceil_tick_at(-225_179_981_368_524_801), Tick(-MAX_TIME));
    assert_eq!(
        view.ceil_tick_at(-225_179_981_368_524_800),
        Tick(1 - MAX_TIME)
    );

    let slow = constant(10_000).at_rate(192_000).unwrap();
    assert_eq!(
        slow.frame_at(Tick(7_686_143_364_045_646)),
        9_223_372_036_854_775_200
    );
    assert_eq!(slow.frame_at(Tick(7_686_143_364_045_647)), i64::MAX);
    assert_eq!(slow.frame_at(Tick(MAX_TIME)), i64::MAX);
    assert_eq!(slow.frame_at(Tick(i64::MAX)), i64::MAX);
    assert_eq!(slow.frame_at(Tick(i64::MIN)), i64::MIN);
    assert_eq!(slow.tick_at(i64::MAX), Tick(i64::MAX));
    assert_eq!(slow.tick_at(i64::MAX - 1), Tick(7_686_143_364_045_646));
    assert_eq!(slow.ceil_tick_at(i64::MAX), Tick(7_686_143_364_045_647));
    assert_eq!(slow.tick_at(i64::MIN), Tick(-7_686_143_364_045_647));
    assert_eq!(slow.ceil_tick_at(i64::MIN), Tick(i64::MIN));
    assert_eq!(
        slow.ceil_tick_at(i64::MIN + 1),
        Tick(-7_686_143_364_045_646)
    );

    let fast = constant(999_000).at_rate(8_000).unwrap();
    assert_eq!(fast.tick_at(i64::MAX), Tick(i64::MAX));
    assert_eq!(fast.ceil_tick_at(i64::MAX), Tick(i64::MAX));
    assert_eq!(fast.tick_at(i64::MIN), Tick(i64::MIN));
}

#[test]
fn lookups_by_tick_answer_for_every_i64() {
    let map = busiest();
    let last = map.changes().last().unwrap().1;
    let first = map.changes().next().unwrap().1;
    assert_eq!(map.tempo_at(Tick(i64::MIN)), first);
    assert_eq!(map.tempo_at(Tick(-1)), first);
    assert_eq!(map.tempo_at(Tick(MAX_TIME)), last);
    assert_eq!(map.tempo_at(Tick(i64::MAX)), last);
    let meters = MeterMap::new(&[
        (Tick(0), Meter::COMMON),
        (Tick(MAX_TIME), Meter::new(7, 8).unwrap()),
    ])
    .unwrap();
    assert_eq!(meters.meter_at(Tick(i64::MIN)), Meter::COMMON);
    assert_eq!(meters.meter_at(Tick(MAX_TIME - 1)), Meter::COMMON);
    assert_eq!(meters.meter_at(Tick(i64::MAX)), Meter::new(7, 8).unwrap());
}

#[test]
fn constructors_refuse_values_outside_the_domain_without_arithmetic() {
    let tempo = Tempo::DEFAULT;
    for tick in [MAX_TIME + 1, i64::MAX, 0, -1, i64::MIN] {
        assert_eq!(
            violation(TempoMap::new(tempo, &[(Tick(tick), tempo)])),
            InvariantViolation::TempoMap,
            "{tick}"
        );
    }
    let too_many = vec![(Tick(1), tempo); MAX_TEMPO_CHANGES + 1];
    assert_eq!(
        violation(TempoMap::new(tempo, &too_many)),
        InvariantViolation::TempoChangeCount
    );
    for entries in [
        vec![(Tick(MAX_TIME + 1), Meter::COMMON)],
        vec![(Tick(-1), Meter::COMMON), (Tick(0), Meter::COMMON)],
        vec![(Tick(0), Meter::COMMON), (Tick(i64::MAX), Meter::COMMON)],
        vec![],
    ] {
        assert_eq!(
            violation(MeterMap::new(&entries)),
            InvariantViolation::MeterMap
        );
    }
    for milli in [0, 9_999, 999_001, u32::MAX] {
        assert_eq!(
            violation(Tempo::from_milli_bpm(milli)),
            InvariantViolation::Tempo
        );
    }
    for bpm in [0, 1_000, u32::MAX] {
        assert_eq!(violation(Tempo::from_bpm(bpm)), InvariantViolation::Tempo);
    }
    assert!(Tempo::from_bpm(999).is_ok() && Tempo::from_bpm(10).is_ok());
}

#[test]
fn meter_lengths_are_exact_for_every_legal_meter() {
    for denominator in [1_u8, 2, 4, 8, 16, 32] {
        for numerator in 1..=u8::MAX {
            let meter = Meter::new(numerator, denominator).unwrap();
            let beat = 3_840 / i64::from(denominator);
            assert_eq!(meter.beat(), Tick(beat));
            assert_eq!(meter.bar(), Tick(beat * i64::from(numerator)));
        }
    }
    assert_eq!(Meter::new(255, 1).unwrap().bar(), Tick(979_200));
    assert_eq!(violation(Meter::new(0, 4)), InvariantViolation::Meter);
    assert_eq!(violation(Meter::new(4, 3)), InvariantViolation::Meter);
    assert_eq!(violation(Meter::new(4, 64)), InvariantViolation::Meter);
}
