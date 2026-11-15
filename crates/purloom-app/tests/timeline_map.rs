use purloom_app::{content_ticks, meters_for_ui, source_frame_at};
use purloom_core::{Meter, MeterMap, RateMap, Tempo, TempoMap, Tick, MAX_TIME, PPQ};
use purloom_ui::timeline::{
    grid_ladder, position_text, snap, MeterEntry, SnapSettings, Viewport, MAX_TICK,
};

fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let z = (*state ^ (*state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

const fn entry(start: i64, beats_per_bar: u32, beat_ticks: i64) -> MeterEntry {
    MeterEntry {
        start,
        beats_per_bar,
        beat_ticks,
    }
}

fn mid_bar_change() -> MeterMap {
    MeterMap::new(&[
        (Tick(0), Meter::COMMON),
        (Tick(3_840), Meter::new(7, 8).unwrap()),
        (Tick(9_600), Meter::new(3, 4).unwrap()),
    ])
    .unwrap()
}

fn native(rate: u32) -> RateMap {
    let slower = [(Tick(1_920), Tempo::from_bpm(90).unwrap())];
    let tempo = TempoMap::new(Tempo::from_bpm(120).unwrap(), &slower).unwrap();
    tempo.at_rate(rate).unwrap()
}

fn frame_by_definition(rate: i128, tick: i64) -> i128 {
    let tick = i128::from(tick);
    if tick < 1_920 {
        (tick * 60_000 * rate).div_euclid(120_000 * 960)
    } else {
        rate + ((tick - 1_920) * 60_000 * rate).div_euclid(90_000 * 960)
    }
}

#[test]
fn the_meter_data_for_the_ui_carries_beats_per_bar_and_beat_ticks() {
    let expected = [entry(0, 4, 960), entry(3_840, 7, 480), entry(9_600, 3, 960)];
    assert_eq!(meters_for_ui(&mid_bar_change()), expected);
    assert_eq!(meters_for_ui(&MeterMap::default()), [entry(0, 4, 960)]);
    let odd = [
        (Tick(0), Meter::new(5, 32).unwrap()),
        (Tick(60), Meter::new(2, 1).unwrap()),
    ];
    let odd = meters_for_ui(&MeterMap::new(&odd).unwrap());
    assert_eq!(odd, [entry(0, 5, 120), entry(60, 2, 3_840)]);
}

#[test]
fn the_ui_defaults_and_limits_are_the_core_ones() {
    assert_eq!(MAX_TICK, MAX_TIME);
    let meters = meters_for_ui(&mid_bar_change());
    let texts = [3_840, 7_200, 9_599, 9_600].map(|tick| position_text(tick, &meters));
    assert_eq!(texts, ["2.1.1", "3.1.1", "3.5.480", "4.1.1"]);
    let common = meters_for_ui(&MeterMap::default());
    for tick in [0, 959, 960, 3_839, 3_840, 1_000_000] {
        assert_eq!(position_text(tick, &[]), position_text(tick, &common));
    }
    assert_eq!(
        grid_ladder(0, 0, 1.0),
        grid_ladder(PPQ, Meter::COMMON.bar().0, 1.0)
    );
    let floors = [Tick(0), Tick(-5), Tick(15_360), Tick(20_000)]
        .map(|project_end| content_ticks(project_end, Tick(0)));
    assert_eq!(floors, [15_360.0, 15_360.0, 15_360.0, 20_000.0]);
    assert_eq!(content_ticks(Tick(MAX_TIME), Tick(0)), MAX_TICK as f64);
}

#[test]
fn the_content_length_reaches_the_playhead_so_a_followed_view_keeps_it() {
    let reach = |project_end, playhead| content_ticks(Tick(project_end), Tick(playhead));
    let reached = [
        reach(0, 30_000),
        reach(20_000, 30_000),
        reach(40_000, 30_000),
    ];
    assert_eq!(reached, [30_000.0, 30_000.0, 40_000.0]);
    assert_eq!(reach(0, -7), 15_360.0);
    let view = Viewport {
        left: 0.0,
        scale: 0.5,
    };
    for (project_end, playhead) in [(0, 50_000), (20_000, 400_000), (1_000_000, 200_000)] {
        let content = reach(project_end, playhead);
        let moved = view.follow(playhead as f64, 800.0).clamped(content, 800.0);
        let seen = moved.left..moved.visible_end(800.0);
        assert!(
            seen.contains(&(playhead as f64)),
            "{project_end} {playhead}"
        );
    }
}

#[test]
fn source_frames_follow_the_rate_map_across_a_tempo_change() {
    let cases = [
        (44_100, 81_850, 81_880, 44_100, 51_450),
        (48_000, 89_000, 89_033, 48_000, 56_000),
        (96_000, 177_000, 177_066, 96_000, 112_000),
    ];
    for (rate, at_3840, at_3841, one_second, across) in cases {
        let map = native(rate);
        let from = |start, offset, tick| source_frame_at(&map, Tick(start), offset, Tick(tick));
        let at = (from(960, 1_000, 3_840), from(960, 1_000, 3_841));
        assert_eq!(at, (at_3840, at_3841), "{rate}");
        let span = (
            from(2_400, 0, 3_840),
            from(960, 0, 2_880),
            from(960, 1_000, 960),
        );
        assert_eq!(span, (one_second, across, 1_000), "{rate}");
    }
    let map = native(96_000);
    let (low, high) = (Tick(i64::MIN), Tick(i64::MAX));
    assert_eq!(source_frame_at(&map, low, i64::MAX, high), i64::MAX);
    assert_eq!(source_frame_at(&map, high, i64::MIN, low), i64::MIN);
    assert_eq!(source_frame_at(&map, Tick(0), i64::MAX, Tick(1)), i64::MAX);
}

#[test]
fn source_frames_match_the_definition_for_random_clips() {
    let mut state = 0x7157_0001;
    for rate in [44_100, 48_000, 96_000] {
        let map = native(rate);
        let by = |tick| frame_by_definition(i128::from(rate), tick);
        for _ in 0..2000 {
            let start = (next(&mut state) % 20_000) as i64;
            let tick = (next(&mut state) % 20_000) as i64;
            let offset = (next(&mut state) % 1_000_000) as i64 - 500_000;
            let got = source_frame_at(&map, Tick(start), offset, Tick(tick));
            let expected = i128::from(offset) + by(tick) - by(start);
            assert_eq!(i128::from(got), expected, "{rate} {start} {tick} {offset}");
        }
    }
}

#[test]
fn a_clip_reaches_its_last_source_frame_exactly_at_its_derived_end() {
    let mut state = 0x7157_0002;
    for rate in [44_100, 48_000, 96_000] {
        let map = native(rate);
        for _ in 0..500 {
            let start = Tick((next(&mut state) % 8_000) as i64);
            let offset = (next(&mut state) % 100_000) as i64;
            let frames = (next(&mut state) % 400_000) as i64 + 1;
            let end = map.ceil_tick_at(map.frame_at(start) + frames);
            let at = |tick| source_frame_at(&map, start, offset, tick);
            assert!(at(end) >= offset + frames && at(Tick(end.0 - 1)) < offset + frames);
        }
    }
}

#[test]
fn the_ui_snap_equals_the_core_snap_where_the_core_result_is_in_range() {
    let on = SnapSettings {
        enabled: true,
        to_edges: false,
    };
    let ours = |tick: i64, step: i64| snap(tick, step, &[], on, false);
    let core = |tick: i64, step: i64| Tick(tick).snap(Tick(step)).0;
    let mut compared = 0;
    let mut check = |tick: i64, step: i64| {
        if (0..=MAX_TIME).contains(&core(tick, step)) {
            assert_eq!(ours(tick, step), core(tick, step), "{tick} {step}");
            compared += 1;
        }
    };
    for tick in -300..300 {
        for step in 1..24 {
            check(tick, step);
        }
    }
    for (tick, step) in [(-1, MAX_TIME), (MAX_TIME - 1, 2), (MAX_TIME, 1)] {
        check(tick, step);
    }
    assert!(compared > 6_000, "{compared}");
    for (tick, step) in [(MAX_TIME - 1, 960), (MAX_TIME, 960), (MAX_TIME, 3)] {
        assert!(core(tick, step) > MAX_TIME);
        let top = Tick(MAX_TIME).floor_to(Tick(step)).0;
        assert_eq!(ours(tick, step), top, "{tick} {step}");
    }
    for (tick, step) in [(-5, 4), (-300, 7), (-MAX_TIME, 7)] {
        assert!(core(tick, step) < 0);
        assert_eq!(ours(tick, step), 0, "{tick} {step}");
    }
}
