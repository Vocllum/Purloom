use purloom_app::TimeMap;
use purloom_core::{Tempo, TempoMap, Tick};

fn bpm(value: u32) -> Tempo {
    Tempo::from_bpm(value).unwrap()
}

fn tempo() -> TempoMap {
    TempoMap::new(bpm(120), &[(Tick(3840), bpm(90))]).unwrap()
}

fn at(rate: u32) -> TimeMap {
    let mut map = TimeMap::new(tempo());
    assert!(map.set_rate(Some(rate)));
    map
}

#[test]
fn ticks_and_frames_convert_as_the_hand_computed_tables_say() {
    let frames = [
        (48_000, 0, 0),
        (48_000, 3_840, 96_000),
        (48_000, 3_841, 96_033),
        (48_000, 4_800, 128_000),
        (44_100, 1_000, 22_968),
        (44_100, 3_840, 88_200),
        (44_100, 3_847, 88_414),
        (44_100, 4_800, 117_600),
        (96_000, 3_840, 192_000),
        (96_000, 4_800, 256_000),
    ];
    for (rate, tick, frame) in frames {
        let map = at(rate);
        assert_eq!(map.frame_at(Tick(tick)), Some(frame), "{rate} tick {tick}");
    }
    let ticks = [
        (48_000, 25, 1),
        (48_000, 95_999, 3_839),
        (48_000, 96_000, 3_840),
        (44_100, 22_967, 999),
        (44_100, 22_968, 1_000),
        (44_100, 22_991, 1_001),
        (48_000, 128_034, 4_801),
        (96_000, 256_000, 4_800),
    ];
    for (rate, frame, tick) in ticks {
        let map = at(rate);
        assert_eq!(map.tick_at(frame), Some(Tick(tick)), "{rate} frame {frame}");
    }
}

#[test]
fn the_cached_map_is_rebuilt_only_for_a_new_rate_or_tempo_and_a_gap_converts_nothing() {
    let mut map = at(48_000);
    assert!(!map.set_rate(Some(48_000)) && !map.set_tempo(&tempo()));
    assert!(map.set_rate(Some(96_000)));
    assert!(map.set_tempo(&TempoMap::constant(bpm(200))));
    assert_eq!((map.rebuilds(), map.frame_at(Tick(960))), (3, Some(28_800)));
    (0..100).for_each(|tick| assert!(map.frame_at(Tick(tick)).is_some()));
    assert_eq!(map.rebuilds(), 3);
    assert!(!map.set_rate(None));
    let gap = (map.rate(), map.frame_at(Tick(960)), map.tick_at(24_000));
    assert_eq!(gap, (None, None, None));
    assert!(!map.set_rate(Some(96_000)) && map.rebuilds() == 3);
    assert!(!map.set_rate(None) && map.set_tempo(&TempoMap::constant(bpm(60))));
    assert_eq!(map.rebuilds(), 3);
    assert!(map.set_rate(Some(96_000)) && map.rebuilds() == 4);
    assert_eq!(map.frame_at(Tick(960)), Some(96_000));
}

#[test]
fn extreme_ticks_frames_and_rates_never_panic() {
    let map = at(48_000);
    for extreme in [i64::MIN, -1, 0, i64::MAX] {
        assert!(map.frame_at(Tick(extreme)).is_some() && map.tick_at(extreme).is_some());
    }
    assert_eq!(map.frame_at(Tick(i64::MAX)), Some(i64::MAX));
    let mut odd = TimeMap::new(tempo());
    for rate in [1, u32::MAX, 0] {
        odd.set_rate(Some(rate));
        let _ = (odd.frame_at(Tick(i64::MAX)), odd.tick_at(i64::MIN));
    }
    assert_eq!((odd.frame_at(Tick(1)), odd.tick_at(1)), (None, None));
}
