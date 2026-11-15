use purloom_ui::timeline::{
    adaptive_step, coarser, finer, fit_scale, grid_ladder, parse_position, position_text, ruler,
    snap, GridMode, MeterEntry, RulerLevel, RulerMark, SnapSettings, Viewport, MAX_SCALE, MAX_TICK,
    MIN_SCALE,
};

mod common;
use common::SplitMix64;

const WIDTH: f64 = 1000.0;
const CONTENT: f64 = 400_000.0;
const FAR: f64 = (1_u64 << 40) as f64;
const MIN: f64 = 0.0025;
const NAN: f64 = f64::NAN;
const INF: f64 = f64::INFINITY;
const LO: i64 = i64::MIN;
const HI: i64 = i64::MAX;
const LIM: i64 = MAX_TICK;
const INTS: [i64; 12] = [
    LO,
    LO + 1,
    -1,
    0,
    1,
    7,
    960,
    LIM - 1,
    LIM,
    LIM + 1,
    HI - 1,
    HI,
];
const FLOATS: [f64; 14] = [
    0.0, -0.0, 0.5, 1.0, -1.0, 1e-320, 2.3e-308, 1e300, -1e300, 1.7e308, -1.7e308, NAN, INF, -INF,
];

const fn m(start: i64, beats_per_bar: u32, beat_ticks: i64) -> MeterEntry {
    MeterEntry {
        start,
        beats_per_bar,
        beat_ticks,
    }
}
const FOUR_FOUR: [MeterEntry; 1] = [m(0, 4, 960)];
const MIXED: [MeterEntry; 3] = [m(0, 4, 960), m(3840, 7, 480), m(9600, 3, 960)];
const UNALIGNED: [MeterEntry; 2] = [m(0, 4, 960), m(5000, 3, 480)];
const ODD: [MeterEntry; 2] = [m(0, 4, 960), m(1010, 4, 125)];
const CUT: [MeterEntry; 2] = [m(0, 4, 960), m(3841, 4, 960)];
const LISTS: [&[MeterEntry]; 5] = [&FOUR_FOUR, &MIXED, &UNALIGNED, &ODD, &CUT];

const fn on(enabled: bool, to_edges: bool) -> SnapSettings {
    SnapSettings { enabled, to_edges }
}
const GRID: SnapSettings = on(true, false);
const EDGES: SnapSettings = on(true, true);

fn vp(left: f64, scale: f64) -> Viewport {
    Viewport { left, scale }
}

fn mode(adaptive: bool, step: i64) -> GridMode {
    GridMode { adaptive, step }
}

fn cross<T: Copy>(a: &[T], b: &[T]) -> Vec<(T, T)> {
    a.iter()
        .flat_map(|&x| b.iter().map(move |&y| (x, y)))
        .collect()
}

trait Draw {
    fn unit(&mut self) -> f64;
    fn log(&mut self, low: f64, high: f64) -> f64;
}

impl Draw for SplitMix64 {
    fn unit(&mut self) -> f64 {
        (self.word() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn log(&mut self, low: f64, high: f64) -> f64 {
        low * (high / low).powf(self.unit())
    }
}

#[test]
fn zooming_keeps_the_anchor_tick_on_its_pixel() {
    let mut rng = SplitMix64(0x5EED_0001);
    for content in [CONTENT, FAR] {
        let min = fit_scale(content, WIDTH);
        let mut checked = 0;
        for _ in 0..2000 {
            let view = vp(rng.unit() * content, rng.log(min, MAX_SCALE));
            let anchor = match rng.below(2) {
                0 => rng.unit() * WIDTH,
                _ => f64::from(view.tick_to_px(rng.unit() * content)),
            };
            let factor = rng.log(0.1, 10.0);
            let tick = view.left + anchor / view.scale;
            let zoomed = view.zoom_at(anchor, factor, content, WIDTH);
            if zoomed.left > 0.0 && zoomed.left < content {
                let moved = (tick - zoomed.left) * zoomed.scale - anchor;
                assert!(moved.abs() <= 0.5, "{view:?} {anchor} {factor}: {moved}");
                assert!((f64::from(zoomed.tick_to_px(tick)) - anchor).abs() <= 0.5);
                checked += 1;
            }
        }
        assert!(checked > 1000, "{content}: {checked}");
    }
}

#[test]
fn scale_and_scroll_stay_inside_their_ranges() {
    let mut rng = SplitMix64(0x5EED_0002);
    assert_eq!(fit_scale(CONTENT, WIDTH), MIN);
    for _ in 0..2000 {
        let wild = vp((rng.unit() - 0.5) * 4.0 * CONTENT, rng.log(1e-6, 1e3));
        let zoomed = wild.zoom_at(rng.unit() * WIDTH, rng.log(1e-3, 1e3), CONTENT, WIDTH);
        let scrolled = wild.scroll_px((rng.unit() - 0.5) * 1e7, CONTENT, WIDTH);
        for view in [wild.clamped(CONTENT, WIDTH), zoomed, scrolled] {
            assert!((MIN..=MAX_SCALE).contains(&view.scale), "{wild:?} {view:?}");
            assert!((0.0..=CONTENT).contains(&view.left), "{wild:?} {view:?}");
        }
    }
}

#[test]
fn the_range_runs_from_fitting_the_project_to_four_pixels_per_tick() {
    assert_eq!(fit_scale(1000.0, 1000.0), 1.0);
    for content in [100.0, 249.0, 0.0, -5.0, NAN, INF] {
        assert_eq!(fit_scale(content, 1000.0), MAX_SCALE, "{content}");
    }
    let view = vp(123_456.0, 1.0);
    let out = view.zoom_at(500.0, 1e-9, CONTENT, WIDTH);
    assert_eq!(out, vp(0.0, MIN));
    assert!((out.visible_end(WIDTH) - CONTENT).abs() < 1e-6);
    assert_eq!(view.zoom_at(500.0, 1e9, CONTENT, WIDTH).scale, MAX_SCALE);
    assert_eq!(vp(0.0, 0.001).clamped(1000.0, WIDTH).scale, 1.0);
    let unchanged = [0.0, -2.0, NAN].map(|factor| view.zoom_at(500.0, factor, CONTENT, WIDTH));
    assert_eq!(unchanged, [view; 3]);
    let view = vp(1000.0, 2.0);
    let left = |dx| view.scroll_px(dx, CONTENT, WIDTH).left;
    assert_eq!((left(100.0), left(-100.0)), (1050.0, 950.0));
    assert_eq!((left(-1e6), left(1e12), left(NAN)), (0.0, CONTENT, 1000.0));
}

#[test]
fn zooming_multiplies_the_scale_by_the_factor_and_scrolling_leaves_it_alone() {
    let zoomed = |scale, factor| {
        vp(1000.0, scale)
            .zoom_at(300.0, factor, CONTENT, WIDTH)
            .scale
    };
    for scale in [0.01, 0.3, 1.0] {
        assert_eq!(
            (zoomed(scale, 2.0), zoomed(scale, 0.5)),
            (scale * 2.0, scale * 0.5)
        );
    }
    assert_eq!(
        (zoomed(3.0, 2.0), zoomed(MAX_SCALE, 2.0)),
        (MAX_SCALE, MAX_SCALE)
    );
    assert_eq!((zoomed(0.004, 0.5), zoomed(MIN, 0.5)), (MIN, MIN));
    for scale in [MIN, 0.01, 0.3, 1.0, 3.9, MAX_SCALE] {
        for dx in [-5000.0, -1.0, 0.0, 1.0, 5000.0] {
            assert_eq!(vp(1000.0, scale).scroll_px(dx, CONTENT, WIDTH).scale, scale);
        }
    }
}

#[test]
fn hostile_numbers_have_their_documented_fallback_values() {
    let view = vp(1000.0, 0.5);
    for width in [0.0, -50.0, NAN] {
        assert_eq!(view.clamped(CONTENT, width), view, "{width}");
        assert_eq!(view.follow(5000.0, width), view, "{width}");
        assert_eq!(fit_scale(CONTENT, width), MAX_SCALE, "{width}");
    }
    assert_eq!(view.zoom_at(NAN, 2.0, CONTENT, WIDTH), view);
    let (far, edge) = (
        view.zoom_at(INF, 2.0, CONTENT, WIDTH),
        view.zoom_at(1e12, 2.0, CONTENT, WIDTH),
    );
    assert_eq!(far, edge);
    assert_eq!(vp(0.0, 1e-30).clamped(CONTENT, 0.0).scale, 1e-18);
    assert_eq!(vp(NAN, NAN).clamped(CONTENT, WIDTH), vp(0.0, MAX_SCALE));
    assert_eq!(vp(INF, INF).clamped(CONTENT, WIDTH), vp(CONTENT, MAX_SCALE));
    assert_eq!(vp(-INF, -INF).clamped(CONTENT, WIDTH), vp(0.0, MIN));
}

#[test]
fn pixels_and_ticks_round_trip_and_keep_precision_far_from_zero() {
    let mut rng = SplitMix64(0x5EED_0003);
    for _ in 0..2000 {
        let view = vp(rng.unit() * CONTENT, rng.log(MIN, MAX_SCALE));
        let px = rng.unit() * 4096.0;
        let back = f64::from(view.tick_to_px(view.px_to_tick(px)));
        assert!((back - px).abs() < 0.01, "{view:?} {px} {back}");
        let tick = view.left + rng.unit() * 4096.0 / view.scale;
        let again = view.px_to_tick(f64::from(view.tick_to_px(tick)));
        assert!((again - tick).abs() * view.scale < 0.01, "{view:?} {tick}");
    }
    let far = vp((1_u64 << 52) as f64, 4.0);
    assert_eq!(far.tick_to_px(far.left + 100.0), 400.0);
    assert_eq!(far.px_to_tick(400.0), far.left + 100.0);
}

#[test]
fn the_view_flips_a_page_when_the_playhead_reaches_the_right_edge() {
    let view = vp(1000.0, 1.0);
    let follow = |playhead, width| view.follow(playhead, width);
    assert_eq!((follow(1000.0, 800.0), follow(1799.0, 800.0)), (view, view));
    let flipped = follow(1800.0, 800.0);
    assert_eq!(flipped, vp(1700.0, 1.0));
    assert_eq!(flipped.tick_to_px(1800.0), 100.0);
    assert_eq!(flipped.follow(1800.0, 800.0), flipped);
    let lefts = (follow(500.0, 800.0).left, follow(50.0, 800.0).left);
    assert_eq!(lefts, (400.0, 0.0));
    assert_eq!(follow(NAN, 800.0), view);
}

#[test]
fn the_page_flip_puts_the_playhead_an_eighth_of_the_width_from_the_left_at_any_zoom() {
    for scale in [0.25, 0.5, 1.0, 2.0, 4.0] {
        let view = vp(1000.0, scale);
        let edge = 1000.0 + 800.0 / scale;
        for playhead in [edge, edge + 5000.0, 400.0] {
            let flipped = view.follow(playhead, 800.0);
            assert_eq!(flipped.scale, scale);
            assert_eq!(flipped.tick_to_px(playhead), 100.0, "{scale} {playhead}");
        }
    }
}

#[test]
fn a_followed_playhead_stays_in_view_when_the_content_reaches_it() {
    let mut rng = SplitMix64(0x5EED_0060);
    for _ in 0..2000 {
        let end = rng.log(15_360.0, 1e12);
        let playhead = (rng.unit() * 1.5 * end).floor();
        let content = end.max(playhead);
        let scale = rng.log(fit_scale(content, WIDTH), MAX_SCALE);
        let view = vp(rng.unit() * content, scale).clamped(content, WIDTH);
        let moved = view.follow(playhead, WIDTH).clamped(content, WIDTH);
        let seen = moved.left..moved.visible_end(WIDTH);
        assert!(
            seen.contains(&playhead),
            "{view:?} {playhead} {content}: {moved:?}"
        );
    }
}

fn mark(tick: i64, level: RulerLevel, label: Option<String>) -> RulerMark {
    RulerMark { tick, level, label }
}

fn bounds(view: Viewport) -> (i64, i64) {
    let end = view.left + WIDTH / view.scale;
    (view.left.ceil() as i64, end as i64)
}

fn naive_ladder(beat: i64, bar: i64) -> Vec<i64> {
    let mut rungs = Vec::new();
    for power in (0..=6).rev() {
        if beat % (1 << power) == 0 {
            rungs.push(beat >> power);
        }
    }
    let mut step = bar;
    while step <= MAX_TICK {
        if rungs.last() != Some(&step) {
            rungs.push(step);
        }
        step *= 2;
    }
    rungs
}

fn naive_step(beat: i64, bar: i64, scale: f64) -> i64 {
    let ladder = naive_ladder(beat, bar);
    let found = ladder.iter().find(|step| **step as f64 * scale >= 12.0);
    *found.unwrap_or(&ladder[ladder.len() - 1])
}

type Bar = (i64, i64, i64, i64, i64);

fn bars_until(meters: &[MeterEntry], hi: i64) -> Vec<Bar> {
    let limit = |i: usize| meters.get(i + 1).map_or(i64::MAX, |next| next.start);
    let mut bars = Vec::new();
    for (i, e) in meters.iter().enumerate() {
        let length = i64::from(e.beats_per_bar) * e.beat_ticks;
        let mut start = e.start;
        while start < limit(i) && start <= hi {
            let end = limit(i).min(start + length);
            bars.push((start, bars.len() as i64 + 1, e.beat_ticks, length, end));
            start += length;
        }
    }
    bars
}

fn label_step(beat: i64, length: i64, scale: f64) -> Option<i64> {
    let inside = naive_ladder(beat, length)
        .into_iter()
        .filter(|rung| *rung < beat);
    inside.into_iter().find(|rung| *rung as f64 * scale >= 48.0)
}

fn spaced(mut marks: Vec<RulerMark>, scale: f64, gap: f64) -> Vec<RulerMark> {
    marks.sort_by_key(|item| item.tick);
    let mut order: Vec<usize> = (0..marks.len()).collect();
    order.sort_by_key(|&i| (marks[i].level, marks[i].tick));
    let mut kept = vec![false; marks.len()];
    for i in order {
        let crowded = |j: usize| (marks[i].tick - marks[j].tick).abs() as f64 * scale < gap;
        kept[i] = !(0..marks.len()).any(|j| kept[j] && crowded(j));
    }
    marks
        .into_iter()
        .zip(kept)
        .filter_map(|(item, keep)| keep.then_some(item))
        .collect()
}

fn naive_stride(length: i64, scale: f64) -> i64 {
    let mut stride = 1;
    while length as f64 * scale * (stride as f64) < 48.0 {
        stride *= 2;
    }
    stride
}

fn label_thinned(mut marks: Vec<RulerMark>, scale: f64) -> Vec<RulerMark> {
    let mut order: Vec<usize> = (0..marks.len())
        .filter(|&i| marks[i].label.is_some())
        .collect();
    order.sort_by_key(|&i| (marks[i].level, marks[i].tick));
    let mut kept: Vec<usize> = Vec::new();
    for i in order {
        let crowded = |j: &usize| (marks[i].tick - marks[*j].tick).abs() as f64 * scale < 48.0;
        if kept.iter().any(crowded) {
            marks[i].label = None;
        } else {
            kept.push(i);
        }
    }
    marks
}

fn expected_ruler(meters: &[MeterEntry], view: Viewport) -> Vec<RulerMark> {
    let (lo, hi) = bounds(view);
    let shown = |tick: i64| (lo..=hi).contains(&tick);
    let limit = |i: usize| meters.get(i + 1).map_or(i64::MAX, |next| next.start);
    let bars = bars_until(meters, hi);
    let seen: Vec<_> = (0..meters.len())
        .filter(|&i| meters[i].start <= hi && limit(i) > lo)
        .collect();
    let beat = seen.iter().map(|&i| meters[i].beat_ticks).min().unwrap();
    let beat_px = beat as f64 * view.scale;
    let mut marks = Vec::new();
    if beat_px < 24.0 {
        let bar = |&i: &usize| i64::from(meters[i].beats_per_bar) * meters[i].beat_ticks;
        let shortest = seen.iter().map(bar).min().unwrap() as f64;
        let mut stride = 1;
        while shortest * view.scale * (stride as f64) < 48.0 {
            stride *= 2;
        }
        for &(start, number, ..) in &bars {
            if (number - 1) % stride == 0 && shown(start) {
                marks.push(mark(start, RulerLevel::Bar, Some(number.to_string())));
            }
        }
        return spaced(marks, view.scale, 48.0);
    }
    for &(start, number, beat, length, end) in &bars {
        let step = naive_step(beat, length, view.scale);
        let wide = label_step(beat, length, view.scale);
        let stride = naive_stride(length, view.scale);
        let mut at = start;
        while at < end {
            let in_bar = (at - start) / beat + 1;
            let named = beat as f64 * view.scale >= 48.0;
            if shown(at) && in_bar == 1 {
                let label = ((number - 1) % stride == 0).then(|| number.to_string());
                marks.push(mark(at, RulerLevel::Bar, label));
            } else if shown(at) {
                let label = named.then(|| format!("{number}.{in_bar}"));
                marks.push(mark(at, RulerLevel::Beat, label));
            }
            let mut tick = (at / step + 1) * step;
            while beat_px >= 96.0 && tick < (at + beat).min(end) {
                let named = wide.is_some_and(|wide| tick % wide == 0);
                let label = named.then(|| format!("{number}.{in_bar}.{}", tick - at + 1));
                if shown(tick) {
                    marks.push(mark(tick, RulerLevel::Tick, label));
                }
                tick += step;
            }
            at += beat;
        }
    }
    label_thinned(spaced(marks, view.scale, 2.0), view.scale)
}

fn assert_labels_apart(marks: &[RulerMark], view: Viewport) {
    let labelled: Vec<&RulerMark> = marks.iter().filter(|item| item.label.is_some()).collect();
    for pair in labelled.windows(2) {
        let apart = (pair[1].tick - pair[0].tick) as f64 * view.scale;
        assert!(apart >= 48.0, "{view:?}: {pair:?}");
    }
}

fn assert_ordered(marks: &[RulerMark], view: Viewport) {
    let (lo, hi) = bounds(view);
    let ticks: Vec<i64> = marks.iter().map(|item| item.tick).collect();
    assert!(ticks.windows(2).all(|p| p[0] < p[1]), "{view:?}");
    assert!(ticks.iter().all(|t| (lo..=hi).contains(t)), "{view:?}");
    assert!(ticks.len() <= 90, "{view:?}: {}", ticks.len());
}

#[test]
fn the_ruler_matches_a_bar_by_bar_walk_and_its_marks_strictly_increase() {
    let mut rng = SplitMix64(0x5EED_0020);
    for meters in LISTS {
        for _ in 0..120 {
            let change = meters[rng.below(meters.len())].start;
            let near = (change - 4000 + rng.below(8001) as i64).max(0) as f64;
            let uniform = (rng.unit() * 60_000.0).floor();
            let left = [uniform, near][rng.below(2)] + [0.0, 0.5][rng.below(2)];
            let view = vp(left, rng.log(0.0004, MAX_SCALE));
            let marks = ruler(view, WIDTH, meters);
            assert_ordered(&marks, view);
            assert_labels_apart(&marks, view);
            assert_eq!(marks, expected_ruler(meters, view), "{view:?}");
        }
    }
}

#[test]
fn zooming_in_never_makes_the_ruler_level_coarser() {
    let top = |meters: &[MeterEntry], scale| {
        let marks = ruler(vp(0.0, scale), WIDTH, meters);
        marks.iter().map(|item| item.level).max().unwrap()
    };
    for meters in [&FOUR_FOUR[..], &MIXED[..]] {
        let mut previous = RulerLevel::Bar;
        for index in 0..400 {
            let scale = 1e-4 * (MAX_SCALE / 1e-4).powf(f64::from(index) / 399.0);
            let level = top(meters, scale);
            assert!(level >= previous, "{scale}: {level:?} after {previous:?}");
            previous = level;
        }
        assert_eq!(previous, RulerLevel::Tick);
    }
    let levels = [0.0249, 0.025, 0.0999, 0.1].map(|scale| top(&FOUR_FOUR, scale));
    let (bar, beat, tick) = (RulerLevel::Bar, RulerLevel::Beat, RulerLevel::Tick);
    assert_eq!(levels, [bar, beat, beat, tick]);
}

#[test]
fn ruler_labels_read_bar_then_beat_then_tick() {
    let marks = |scale, width| ruler(vp(0.0, scale), width, &FOUR_FOUR);
    let text = |s: &str| Some(s.to_owned());
    let mid = marks(0.1, WIDTH);
    assert_eq!(mid[0], mark(0, RulerLevel::Bar, text("1")));
    assert_eq!(mid[1], mark(120, RulerLevel::Tick, None));
    assert!(mid.contains(&mark(960, RulerLevel::Beat, text("1.2"))));
    assert!(mid.contains(&mark(3840, RulerLevel::Bar, text("2"))));
    let at = |scale, tick: i64| marks(scale, WIDTH).into_iter().find(|i| i.tick == tick);
    let label = |scale, tick| at(scale, tick).unwrap().label;
    assert_eq!((label(3.2, 15), label(3.19, 15)), (text("1.1.16"), None));
    assert_eq!((label(0.05, 960), label(0.0499, 960)), (text("1.2"), None));
    let wide = marks(0.001, 800.0);
    let labels: Vec<_> = wide.iter().map(|i| i.label.clone().unwrap()).collect();
    assert_eq!(labels.len(), 14);
    assert_eq!(labels[..4], ["1", "17", "33", "49"]);
}

#[test]
fn the_ruler_reads_the_shortest_beat_in_view_and_both_view_edges() {
    let bar = |tick, number: i64| mark(tick, RulerLevel::Bar, Some(number.to_string()));
    let ticks = [0, 3840, 7200, 9600, 12480, 15360, 18240, 21120, 24000];
    let bars: Vec<_> = (1..)
        .zip(ticks)
        .map(|(number, tick)| bar(tick, number))
        .collect();
    assert_eq!(ruler(vp(0.0, 0.04), WIDTH, &MIXED), bars);
    let right = ruler(vp(2840.0, 1.0), WIDTH, &MIXED);
    assert_eq!(right.last(), Some(&bar(3840, 2)));
    let left = ruler(vp(9600.0, 0.04), WIDTH, &MIXED);
    assert_eq!(
        left[..2],
        [bar(9600, 4), mark(10560, RulerLevel::Beat, None)]
    );
    let exact = ruler(vp(0.0, 0.0125), WIDTH, &FOUR_FOUR);
    let labels: Vec<_> = exact.iter().map(|i| i.label.clone().unwrap()).collect();
    assert_eq!(labels, (1..=21).map(|n| n.to_string()).collect::<Vec<_>>());
}

fn labelled_ticks(meters: &[MeterEntry], left: f64, scale: f64) -> Vec<(i64, String)> {
    let marks = ruler(vp(left, scale), WIDTH, meters);
    let ticks = marks.into_iter().filter(|i| i.level == RulerLevel::Tick);
    ticks.filter_map(|i| Some((i.tick, i.label?))).collect()
}

#[test]
fn tick_labels_sit_on_multiples_of_the_label_step_counted_from_tick_zero() {
    let four = labelled_ticks(&FOUR_FOUR, 0.0, 2.0);
    let ticks: Vec<i64> = four.iter().map(|item| item.0).collect();
    assert_eq!(ticks, (1..=16).map(|k| 30 * k).collect::<Vec<_>>());
    assert_eq!(four[0].1, "1.1.31");
    let shifted = labelled_ticks(&UNALIGNED, 5000.0, 0.5);
    let texts: Vec<_> = shifted[..8].iter().map(|item| item.1.as_str()).collect();
    let first = ["3.1.161", "3.1.281", "3.2.161", "3.2.281"];
    let second = ["3.3.161", "3.3.281", "4.1.161", "4.1.281"];
    assert_eq!(texts, [first, second].concat());
    let ticks: Vec<i64> = shifted[..8].iter().map(|item| item.0).collect();
    assert_eq!(ticks, [5160, 5280, 5640, 5760, 6120, 6240, 6600, 6720]);
}

#[test]
fn a_label_gives_way_to_a_label_of_a_higher_level_within_48_pixels() {
    let marks = ruler(vp(5000.0, 0.5), WIDTH, &UNALIGNED);
    let at = |tick: i64| marks.iter().find(|item| item.tick == tick).unwrap();
    let text = |value: &str| Some(value.to_owned());
    assert_eq!(at(5000), &mark(5000, RulerLevel::Bar, text("3")));
    assert_eq!(at(5480), &mark(5480, RulerLevel::Beat, text("3.2")));
    assert_eq!(at(5160), &mark(5160, RulerLevel::Tick, text("3.1.161")));
    for tick in [5040, 5400, 5520, 5880, 6000, 6360] {
        assert_eq!(at(tick), &mark(tick, RulerLevel::Tick, None), "{tick}");
    }
    let cut = [m(0, 4, 960), m(4850, 3, 480)];
    let marks = ruler(vp(3800.0, 0.5), WIDTH, &cut);
    let at = |tick: i64| marks.iter().find(|item| item.tick == tick).unwrap();
    assert_eq!(at(4800), &mark(4800, RulerLevel::Beat, None));
    assert_eq!(at(4850), &mark(4850, RulerLevel::Bar, text("3")));
    let short = [m(0, 4, 960), m(3900, 3, 480)];
    let marks = ruler(vp(3800.0, 0.5), WIDTH, &short);
    let at = |tick: i64| marks.iter().find(|item| item.tick == tick).unwrap();
    assert_eq!(at(3840), &mark(3840, RulerLevel::Bar, text("2")));
    assert_eq!(at(3900), &mark(3900, RulerLevel::Bar, None));
}

#[test]
fn labels_exactly_48_pixels_apart_are_all_kept() {
    let meters = [m(0, 4, 768)];
    let ticks: Vec<i64> = labelled_ticks(&meters, 0.0, 0.5)
        .iter()
        .map(|item| item.0)
        .collect();
    assert_eq!(ticks[..9], [96, 192, 288, 384, 480, 576, 672, 864, 960]);
    assert_eq!(labelled_ticks(&meters, 0.0, 0.5)[0].1, "1.1.97");
}

#[test]
fn the_ticks_of_a_beat_without_a_label_step_carry_no_label() {
    let marks = ruler(vp(1010.0, 1.0), WIDTH, &ODD);
    let ticks: Vec<&RulerMark> = marks
        .iter()
        .filter(|i| i.level == RulerLevel::Tick)
        .collect();
    let at: Vec<i64> = ticks.iter().take(4).map(|item| item.tick).collect();
    assert_eq!(at, [1125, 1250, 1375, 1500]);
    assert!(ticks.iter().all(|item| item.label.is_none()));
    assert_eq!(
        marks[2],
        mark(1135, RulerLevel::Beat, Some("2.2".to_owned()))
    );
}

#[test]
fn tick_labels_never_crowd_and_every_whole_beat_on_the_label_step_has_one() {
    let mut rng = SplitMix64(0x5EED_0070);
    for meters in LISTS {
        for _ in 0..200 {
            let narrowest = meters.iter().map(|entry| entry.beat_ticks).min().unwrap();
            let scale = rng.log(96.0 / narrowest as f64, MAX_SCALE);
            let view = vp((rng.unit() * 30_000.0).floor(), scale);
            let (lo, hi) = bounds(view);
            let labelled = labelled_ticks(meters, view.left, scale);
            for pair in labelled.windows(2) {
                let apart = (pair[1].0 - pair[0].0) as f64 * scale;
                assert!(apart >= 48.0, "{view:?}: {pair:?}");
            }
            for (tick, text) in &labelled {
                assert_eq!(parse_position(text, meters), Some(*tick), "{view:?}");
            }
            for (start, _, beat, length, end) in bars_until(meters, hi) {
                let wide = label_step(beat, length, scale);
                for at in (start..end).step_by(beat as usize) {
                    let stop = (at + beat).min(end);
                    let room = wide.is_some_and(|wide| stop - at == beat && at % wide == 0);
                    let here = labelled.iter().any(|item| item.0 > at && item.0 < stop);
                    assert!(here || !room || at < lo || stop > hi + 1, "{view:?} {at}");
                }
            }
        }
    }
}

fn bar_numbers(meters: &[MeterEntry], scale: f64) -> Vec<String> {
    let marks = ruler(vp(0.0, scale), WIDTH, meters);
    marks.into_iter().filter_map(|item| item.label).collect()
}

#[test]
fn a_bar_cut_by_a_meter_change_does_not_crowd_the_bar_numbers() {
    assert_eq!(bar_numbers(&CUT, 0.02)[..4], ["1", "2", "4", "5"]);
    assert_eq!(bar_numbers(&MIXED, 0.0167)[..5], ["1", "2", "3", "5", "6"]);
}

#[test]
fn a_bar_or_beat_mark_replaces_the_tick_that_crowds_it() {
    let tick = |at| mark(at, RulerLevel::Tick, None);
    let beat = mark(4801, RulerLevel::Beat, Some("3.2".to_owned()));
    let bar = mark(7681, RulerLevel::Bar, Some("4".to_owned()));
    let narrow = |left| ruler(vp(left, 0.5), 40.0, &CUT);
    assert_eq!(narrow(4770.0), [tick(4770), beat.clone(), tick(4830)]);
    assert_eq!(narrow(7650.0), [tick(7650), bar.clone(), tick(7710)]);
    for scale in [0.1, 1.0, 1.9] {
        let marks = |left: f64| ruler(vp(left, scale), 600.0 * scale, &CUT);
        let (first, second) = (marks(4500.0), marks(7400.0));
        assert!(first.contains(&beat) && first.iter().all(|item| item.tick != 4800));
        assert!(second.contains(&bar) && second.iter().all(|item| item.tick != 7680));
    }
    let two = ruler(vp(4500.0, 2.0), 1200.0, &CUT);
    assert!(two.contains(&beat) && two.iter().any(|item| item.tick == 4800));
}

#[test]
fn a_tick_that_a_beat_and_a_bar_in_a_chain_would_replace_stays_when_the_bar_is_far_enough() {
    let meters = [m(0, 4, 960), m(3841, 4, 960), m(4802, 4, 960)];
    let marks = ruler(vp(4700.0, 1.2), 200.0, &meters);
    let near: Vec<(i64, RulerLevel)> = marks
        .iter()
        .filter(|item| (4770..=4830).contains(&item.tick))
        .map(|item| (item.tick, item.level))
        .collect();
    let (tick, bar) = (RulerLevel::Tick, RulerLevel::Bar);
    let want = [(4770, tick), (4785, tick), (4800, tick), (4802, bar)];
    assert_eq!(near, [&want[..], &[(4815, tick), (4830, tick)]].concat());
}

#[test]
fn marks_exactly_two_pixels_apart_both_stay() {
    let meters = [m(0, 4, 960), m(3844, 4, 960)];
    let marks = ruler(vp(4700.0, 0.5), 200.0, &meters);
    let near: Vec<&RulerMark> = marks
        .iter()
        .filter(|item| (4770..=4830).contains(&item.tick))
        .collect();
    let beat = mark(4804, RulerLevel::Beat, Some("3.2".to_owned()));
    let tick = |at| mark(at, RulerLevel::Tick, None);
    assert_eq!(near, [&tick(4770), &tick(4800), &beat, &tick(4830)]);
}

fn bar_labels(meters: &[MeterEntry], left: f64, scale: f64) -> Vec<String> {
    let marks = ruler(vp(left, scale), 400.0, meters);
    let bars = marks
        .into_iter()
        .filter(|item| item.level == RulerLevel::Bar);
    bars.filter_map(|item| item.label).collect()
}

#[test]
fn bars_narrower_than_48_pixels_are_numbered_by_absolute_bar_number_whatever_the_view() {
    let quarter = [m(0, 1, 960)];
    for left in [0.0, 960.0, 1920.0, 6720.0] {
        let labels = bar_labels(&quarter, left, 0.03);
        let odd = labels
            .iter()
            .all(|text| text.parse::<u32>().unwrap() % 2 == 1);
        assert!(odd && labels.len() >= 6, "{left}: {labels:?}");
    }
    assert_eq!(bar_labels(&quarter, 0.0, 0.03)[..4], ["1", "3", "5", "7"]);
    assert_eq!(bar_labels(&quarter, 960.0, 0.03)[..3], ["3", "5", "7"]);
    assert_eq!(bar_labels(&quarter, 0.0, 0.0249)[..3], ["1", "5", "9"]);
    assert_eq!(bar_labels(&quarter, 0.0, 0.025)[..3], ["1", "3", "5"]);
    let wide = [m(0, 1, 768)];
    assert_eq!(bar_labels(&wide, 0.0, 0.0625)[..4], ["1", "2", "3", "4"]);
}

#[test]
fn labels_stay_where_they_are_when_the_view_scrolls() {
    let mut rng = SplitMix64(0x5EED_0090);
    for meters in [
        &[m(0, 1, 960)][..],
        &[m(0, 1, 480)][..],
        &FOUR_FOUR[..],
        &UNALIGNED[..],
        &CUT[..],
    ] {
        for _ in 0..150 {
            let scale = rng.log(0.02, 0.4);
            let first = (rng.unit() * 40_000.0).floor();
            let second = first + (rng.unit() * 3000.0).floor();
            let inside = |left: f64| -> Vec<RulerMark> {
                let pixel = |tick: i64| (tick as f64 - left) * scale;
                let marks = ruler(vp(left, scale), 1000.0, meters);
                marks
                    .into_iter()
                    .filter(|item| (60.0..=940.0).contains(&pixel(item.tick)))
                    .collect()
            };
            let (a, b) = (inside(first), inside(second));
            for item in &a {
                if let Some(other) = b.iter().find(|other| other.tick == item.tick) {
                    assert_eq!(item, other, "{meters:?} {scale} {first} {second}");
                }
            }
        }
    }
}

fn random_meters(rng: &mut SplitMix64) -> Vec<MeterEntry> {
    let beats = [60, 120, 240, 480, 960, 1920];
    let mut start = 0;
    let mut list = Vec::new();
    for _ in 0..=rng.below(12) {
        list.push(m(
            start,
            1 + rng.below(9) as u32,
            beats[rng.below(beats.len())],
        ));
        start += 1 + rng.below(12_000) as i64;
    }
    list
}

#[test]
fn ruler_marks_keep_their_distance_whatever_the_meter_list() {
    let mut rng = SplitMix64(0x5EED_0080);
    for _ in 0..600 {
        let meters = random_meters(&mut rng);
        let view = vp((rng.unit() * 40_000.0).floor(), rng.log(1e-4, MAX_SCALE));
        let (lo, hi) = bounds(view);
        let next = |i: usize| meters.get(i + 1).map_or(i64::MAX, |entry| entry.start);
        let seen = (0..meters.len()).filter(|&i| meters[i].start <= hi && next(i) > lo);
        let shortest = seen.map(|i| meters[i].beat_ticks).min().unwrap();
        let bars_only = shortest as f64 * view.scale < 24.0;
        let marks = ruler(view, WIDTH, &meters);
        assert_eq!(marks, expected_ruler(&meters, view), "{view:?} {meters:?}");
        assert_labels_apart(&marks, view);
        assert!(marks.len() as f64 <= WIDTH / 2.0 + 1.0, "{view:?}");
        for pair in marks.windows(2) {
            let apart = (pair[1].tick - pair[0].tick) as f64 * view.scale;
            assert!(apart >= 2.0, "{view:?} {meters:?}: {pair:?}");
            assert!(!bars_only || apart >= 48.0, "{view:?} {meters:?}: {pair:?}");
        }
    }
}

#[test]
fn a_long_meter_list_cannot_make_the_ruler_longer_than_the_width_allows() {
    let meters: Vec<MeterEntry> = (0..20_000).map(|start| m(start, 4, 960)).collect();
    let width = 16_000.0;
    let marks = ruler(vp(0.0, 1.0), width, &meters);
    assert!((8_000..=8_001).contains(&marks.len()), "{}", marks.len());
    assert!(marks
        .windows(2)
        .all(|pair| pair[1].tick - pair[0].tick >= 2));
}

const RUNGS: [(i64, i64); 5] = [(960, 3840), (480, 3360), (960, 2880), (120, 480), (7, 21)];

#[test]
fn the_ladder_runs_from_fractions_of_a_beat_up_through_bars() {
    let ladder = |beat, bar, scale| grid_ladder(beat, bar, scale);
    let nine = [15, 30, 60, 120, 240, 480, 960, 3840, 7680];
    assert_eq!(ladder(960, 3840, 0.0)[..9], nine);
    assert_eq!(ladder(960, 3840, 4.0), nine[..8]);
    let far = ladder(480, 3360, 0.0001);
    let probe = (far.len(), far[5], far[6], far[12]);
    assert_eq!(probe, (13, 480, 3360, 215_040));
    assert_eq!(ladder(120, 480, 4.0), [15, 30, 60, 120, 480]);
    assert_eq!(ladder(7, 21, 4.0), [7, 21]);
    assert_eq!(ladder(960, 960, 0.0)[6..9], [960, 1920, 3840]);
    let fallback = ladder(960, 3840, 1.0);
    for (beat, bar) in [(0, 0), (-5, 10), (960, 100), (LO, HI)] {
        assert_eq!(ladder(beat, bar, 1.0), fallback, "{beat} {bar}");
    }
    let mut rng = SplitMix64(0x5EED_0030);
    for (beat, bar) in RUNGS {
        for _ in 0..200 {
            let scale = rng.log(1e-16, MAX_SCALE);
            let rungs = ladder(beat, bar, scale);
            let last = *rungs.last().unwrap();
            let spaced = last as f64 * scale >= 12.0 || last * 2 > MAX_TICK;
            assert!(rungs.windows(2).all(|p| p[0] < p[1]), "{rungs:?}");
            assert!(spaced, "{rungs:?} {scale}");
        }
    }
}

#[test]
fn the_adaptive_step_is_the_finest_one_that_keeps_twelve_pixels() {
    for (beat, bar) in RUNGS {
        let ladder = naive_ladder(beat, bar);
        for index in 0..400 {
            let scale = 4.0 * (1e-15_f64 / 4.0).powf(f64::from(index) / 399.0);
            let step = adaptive_step(beat, bar, scale);
            assert_eq!(step, naive_step(beat, bar, scale), "{beat} {bar} {scale}");
            let rung = ladder.iter().position(|c| *c == step).unwrap();
            let below = rung.checked_sub(1).map(|index| ladder[index] as f64);
            assert!(step as f64 * scale >= 12.0 || rung == ladder.len() - 1);
            let fine_enough = below.is_none_or(|spacing| spacing * scale < 12.0);
            assert!(fine_enough, "{scale}");
        }
    }
}

#[test]
fn the_step_switches_exactly_at_twelve_pixels_between_neighbouring_rungs() {
    let step = |scale| adaptive_step(960, 3840, scale);
    for pair in grid_ladder(960, 3840, 0.0).windows(2) {
        let switch = 12.0 / pair[0] as f64;
        let (above, below) = (step(switch * 1.000_001), step(switch * 0.999_999));
        assert_eq!((above, below), (pair[0], pair[1]));
    }
    assert_eq!((step(0.8), step(0.799), step(4.0)), (15, 30, 15));
}

#[test]
fn manual_changes_step_along_the_ladder_and_leave_adaptive_mode() {
    let (beat, bar, scale) = (960, 3840, 0.05);
    assert_eq!(adaptive_step(beat, bar, scale), 240);
    let manual = |step| mode(false, step);
    assert_eq!(GridMode::DEFAULT.finer(beat, bar, scale), manual(120));
    assert_eq!(GridMode::DEFAULT.coarser(beat, bar, scale), manual(480));
    assert_eq!(manual(120).finer(beat, bar, scale), manual(60));
    assert_eq!(manual(120).coarser(beat, bar, scale), manual(240));
    let frozen = GridMode::DEFAULT.toggled(beat, bar, scale);
    assert_eq!(frozen, manual(240));
    assert_eq!(frozen.effective(beat, bar, 4.0), 240);
    assert_eq!(frozen.toggled(beat, bar, 4.0), mode(true, 240));
    assert_eq!(GridMode::DEFAULT.effective(beat, bar, 4.0), 15);
    let ladder = grid_ladder(beat, bar, 0.0);
    for pair in ladder.windows(2) {
        assert_eq!(finer(pair[1], beat, bar), pair[0]);
        assert_eq!(coarser(pair[0], beat, bar), pair[1]);
    }
    let end = *ladder.last().unwrap();
    assert_eq!((finer(15, beat, bar), coarser(end, beat, bar)), (15, end));
    let off = (finer(1000, beat, bar), coarser(1000, beat, bar));
    assert_eq!(off, (960, 3840));
    assert_eq!((finer(10, beat, bar), coarser(0, beat, bar)), (10, 15));
}

#[test]
fn the_grid_keys_have_documented_results_on_hostile_numbers() {
    let (last, before) = (8_444_249_301_319_680, 4_222_124_650_659_840);
    assert_eq!(*grid_ladder(960, 3840, 0.0).last().unwrap(), last);
    for step in [LO, -5, 0] {
        assert_eq!(
            (finer(step, 960, 3840), coarser(step, 960, 3840)),
            (step, 15)
        );
    }
    assert_eq!((finer(1, 960, 3840), finer(16, 960, 3840)), (1, 15));
    assert_eq!((finer(HI, 960, 3840), coarser(HI, 960, 3840)), (last, HI));
    for (beat, bar) in [(0, 0), (-5, 10), (960, 100), (LO, HI)] {
        for step in [LO, 0, 15, 100, last, HI] {
            assert_eq!(
                finer(step, beat, bar),
                finer(step, 960, 3840),
                "{beat} {bar}"
            );
            assert_eq!(
                coarser(step, beat, bar),
                coarser(step, 960, 3840),
                "{beat} {bar}"
            );
        }
        assert_eq!(GridMode::DEFAULT.effective(beat, bar, 1.0), 15);
    }
    for (step, finest, coarsest) in [(LO, LO, 15), (0, 0, 15), (HI, last, HI)] {
        let frozen = mode(false, step);
        assert_eq!(frozen.effective(960, 3840, 1.0), step);
        assert_eq!(frozen.toggled(960, 3840, 1.0), mode(true, step));
        assert_eq!(frozen.finer(960, 3840, 1.0), mode(false, finest));
        assert_eq!(frozen.coarser(960, 3840, 1.0), mode(false, coarsest));
    }
    let hostile = [
        (NAN, 15),
        (INF, 15),
        (-INF, last),
        (0.0, last),
        (-1.0, last),
    ];
    for (scale, step) in hostile {
        let adaptive = GridMode::DEFAULT;
        assert_eq!(adaptive.effective(960, 3840, scale), step, "{scale}");
        assert_eq!(
            adaptive.toggled(960, 3840, scale),
            mode(false, step),
            "{scale}"
        );
        let (finest, coarsest) = if step == 15 { (15, 30) } else { (before, last) };
        assert_eq!(
            adaptive.finer(960, 3840, scale),
            mode(false, finest),
            "{scale}"
        );
        assert_eq!(
            adaptive.coarser(960, 3840, scale),
            mode(false, coarsest),
            "{scale}"
        );
    }
}

fn naive_snap(tick: i64, step: i64, edges: &[i64], to_edges: bool) -> i64 {
    let base = tick.div_euclid(step) * step;
    let top = LIM.div_euclid(step) * step;
    let mut candidates = vec![0, top, base - step, base, base + step, base + 2 * step];
    if to_edges {
        candidates.extend_from_slice(edges);
    }
    let nearest = |c: &i64| ((c - tick).abs(), -*c);
    let usable = candidates.into_iter().filter(|c| (0..=LIM).contains(c));
    usable.min_by_key(nearest).unwrap()
}

#[test]
fn snap_picks_the_nearest_of_the_grid_and_the_event_edges() {
    let mut rng = SplitMix64(0x5EED_0040);
    for _ in 0..3000 {
        let tick = match rng.below(3) {
            0 => rng.below(2_000_000) as i64 - 1_000_000,
            1 => LIM - rng.below(20_000) as i64,
            _ => LIM + rng.below(20_000) as i64,
        };
        let step = rng.below(5000) as i64 + 1;
        let near = (0..rng.below(5)).map(|_| rng.below(2 * step as usize + 1) as i64 - step);
        let edges: Vec<i64> = near.map(|offset| tick + offset).collect();
        for bits in 0..8 {
            let (settings, invert) = (on(bits & 1 == 1, bits & 2 == 2), bits & 4 == 4);
            let snapped = naive_snap(tick, step, &edges, settings.to_edges);
            let active = settings.enabled != invert;
            let expected = if active { snapped } else { tick };
            let got = snap(tick, step, &edges, settings, invert);
            assert_eq!(got, expected, "{tick} {step} {edges:?} {bits}");
        }
    }
}

#[test]
fn snap_ties_go_up_and_impossible_snaps_return_the_input() {
    let grid = |tick, step| snap(tick, step, &[], GRID, false);
    for (tick, expected) in [(6, 8), (5, 4), (10, 12), (14, 16), (-2, 0), (2, 4), (0, 0)] {
        assert_eq!(grid(tick, 4), expected, "{tick}");
    }
    let eight = |tick, edges: &[i64], settings, invert| snap(tick, 8, edges, settings, invert);
    assert_eq!(eight(10, &[12], EDGES, false), 12);
    assert_eq!(eight(10, &[9], EDGES, false), 9);
    assert_eq!(eight(10, &[9], GRID, false), 8);
    assert_eq!(eight(10, &[9], EDGES, true), 10);
    assert_eq!((grid(77, 0), grid(77, -3)), (77, 77));
    assert_eq!(snap(77, -3, &[80], GRID, false), 77);
    assert_eq!(snap(77, 0, &[70, 80], EDGES, false), 80);
    for edges in [[90, 110], [110, 90]] {
        assert_eq!(snap(100, 0, &edges, EDGES, false), 110, "{edges:?}");
        assert_eq!(snap(100, 64, &edges, EDGES, false), 110, "{edges:?}");
    }
    assert_eq!(snap(LO, 0, &[HI, LO], EDGES, false), LO);
}

#[test]
fn snap_never_returns_a_tick_outside_zero_to_the_limit() {
    let grid = |tick, step| snap(tick, step, &[], GRID, false);
    let top = 9_007_199_254_740_480;
    assert_eq!([LIM - 1, LIM, HI].map(|tick| grid(tick, 960)), [top; 3]);
    assert_eq!(grid(LIM - 1, 2), LIM);
    assert_eq!([LIM, HI].map(|tick| grid(tick, 3)), [LIM - 2; 2]);
    assert_eq!([-1, -480, LO].map(|tick| grid(tick, 960)), [0; 3]);
    assert_eq!(
        (grid(LO, HI), grid(HI, 1 << 62), grid(5, LIM + 1)),
        (0, 0, 0)
    );
    let edges = |tick, edges: &[i64]| snap(tick, 960, edges, EDGES, false);
    assert_eq!(edges(LIM - 1, &[LIM]), LIM);
    assert_eq!(edges(LIM - 1, &[LIM + 1, HI]), top);
    assert_eq!(edges(-5, &[-4, -6]), 0);
    assert_eq!(snap(3, 0, &[-1, LIM + 1], EDGES, false), 3);
}

#[test]
fn positions_read_one_based_and_survive_a_mid_bar_meter_change() {
    let table = "0=1.1.1 959=1.1.960 960=1.2.1 3839=1.4.960 3840=2.1.1 4320=2.2.1 7199=2.7.480 7200=3.1.1 9599=3.5.480 9600=4.1.1 12479=4.3.960 12480=5.1.1 15360=6.1.1";
    for pair in table.split(' ') {
        let (tick, text) = pair.split_once('=').unwrap();
        let tick: i64 = tick.parse().unwrap();
        assert_eq!(position_text(tick, &MIXED), text);
        assert_eq!(parse_position(text, &MIXED), Some(tick), "{text}");
    }
    for text in "3.6.1 3.7.1 3.5.481 2.8.1 4.4.1 1.5.1 1.1.961".split(' ') {
        assert_eq!(parse_position(text, &MIXED), None, "{text}");
    }
    assert_eq!(parse_position("001.01.0001", &MIXED), Some(0));
}

#[test]
fn positions_round_trip_for_every_tick_and_at_the_limit() {
    let late = [m(1920, 3, 960), m(7000, 6, 480)];
    let mut rng = SplitMix64(0x5EED_0050);
    for meters in [&FOUR_FOUR[..], &MIXED[..], &late[..], &[][..]] {
        let random: Vec<i64> = (0..2000).map(|_| (rng.word() >> 11) as i64).collect();
        for tick in (0..=14_000).chain(random) {
            let text = position_text(tick, meters);
            assert_eq!(parse_position(&text, meters), Some(tick), "{text}");
        }
    }
    let last = position_text(LIM, &FOUR_FOUR);
    assert_eq!(last, "2345624805923.1.513");
    assert_eq!(parse_position(&last, &FOUR_FOUR), Some(LIM));
    for text in "2345624805923.1.514 2345624805924.1.1 9007199254740994.1.1".split(' ') {
        assert_eq!(parse_position(text, &FOUR_FOUR), None, "{text}");
    }
}

#[test]
fn the_largest_bars_and_beats_that_parse_end_exactly_at_the_limit() {
    let ones = [m(0, 1, 1)];
    assert_eq!(
        parse_position(&format!("{}.1.1", LIM + 1), &ones),
        Some(LIM)
    );
    assert_eq!(parse_position(&format!("{}.1.1", LIM + 2), &ones), None);
    let huge = [m(0, u32::MAX, 1 << 21)];
    let second = i64::from(u32::MAX) << 21;
    assert_eq!(second, LIM - (1 << 21));
    let at = |text| parse_position(text, &huge);
    assert_eq!((at("2.1.1"), at("2.2.1")), (Some(second), Some(LIM)));
    assert_eq!((at("2.2.2"), at("2.3.1"), at("3.1.1")), (None, None, None));
    assert_eq!(at("1.4294967295.2097152"), Some(second - 1));
    assert_eq!(at("1.4294967296.1"), None);
}

#[test]
fn text_that_is_not_three_positive_numbers_does_not_parse() {
    let junk = "|1|1.1|1.1.1.1|0.1.1|1.0.1|1.1.0|-1.1.1|+1.1.1|1.+1.1|a.1.1| 1.1.1|1.1.1 |1..1|1.1.|.1.1|1.1.1e0|\u{ff11}.1.1|99999999999999999999.1.1|1.18446744073709551616.1|1.1.4294967296";
    for text in junk.split('|') {
        assert_eq!(parse_position(text, &FOUR_FOUR), None, "{text:?}");
    }
}

#[test]
fn damaged_meter_lists_are_repaired_before_use() {
    let text = |meters: &[MeterEntry], tick| position_text(tick, meters);
    let late = [1919, 1920, 4800].map(|tick| text(&[m(1920, 3, 960)], tick));
    assert_eq!(late, ["1.2.960", "2.1.1", "3.1.1"]);
    let messy = [
        m(-50, 0, 960),
        m(0, 3, 0),
        m(0, 7, 480),
        m(0, 5, 240),
        m(3360, 4, 960),
    ];
    let meters = [&messy[..], &[m(3000, 2, 960)][..]].concat();
    let texts = [3359, 3360, 7200].map(|tick| text(&meters, tick));
    assert_eq!(texts, ["1.7.480", "2.1.1", "3.1.1"]);
    assert_eq!(text(&[m(-50, 7, 480)], 3360), "2.1.1");
}

fn assert_sane(view: Viewport) {
    assert!((0.0..=LIM as f64).contains(&view.left), "{view:?}");
    assert!((MIN_SCALE..=MAX_SCALE).contains(&view.scale), "{view:?}");
}

#[test]
fn viewport_functions_are_total_on_hostile_numbers() {
    for (left, scale) in cross(&FLOATS, &FLOATS) {
        let view = vp(left, scale);
        for (x, y) in cross(&FLOATS, &FLOATS) {
            assert!(view.tick_to_px(x).is_finite() && view.visible_end(x).is_finite());
            assert!((0.0..=LIM as f64).contains(&view.px_to_tick(x)));
            assert!((MIN_SCALE..=MAX_SCALE).contains(&fit_scale(x, y)));
            let moved = [
                view.clamped(x, y),
                view.zoom_at(x, y, CONTENT, WIDTH),
                view.zoom_at(y, 2.0, x, WIDTH),
                view.scroll_px(x, y, WIDTH),
                view.scroll_px(x, CONTENT, y),
                view.follow(x, y),
                view.zoom_at(x, 2.0, CONTENT, y),
                view.zoom_at(WIDTH / 2.0, x, y, WIDTH),
                view.zoom_at(WIDTH / 2.0, y, CONTENT, x),
            ];
            moved.into_iter().for_each(assert_sane);
        }
    }
}

#[test]
fn the_ruler_and_the_position_text_are_total_on_hostile_input() {
    let sane = |marks: &[RulerMark]| {
        let ticks: Vec<i64> = marks.iter().map(|item| item.tick).collect();
        assert!(ticks.len() <= 7000 && ticks.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(ticks.iter().all(|tick| (0..=LIM).contains(tick)));
    };
    for (left, scale) in cross(&FLOATS, &FLOATS) {
        for width in [0.0, -1.0, 800.0, 1e300, NAN, INF] {
            sane(&ruler(vp(left, scale), width, &MIXED));
        }
    }
    for (start, beat_ticks) in cross(&INTS, &INTS) {
        for beats in [0, 1, 255, u32::MAX] {
            let list = [m(0, 4, 960), m(start, beats, beat_ticks)];
            for tick in INTS {
                let back = parse_position(&position_text(tick, &list), &list);
                assert_eq!(back, Some(tick.clamp(0, LIM)), "{list:?} {tick}");
            }
            for scale in [1e-12, 0.01, 1.0, 4.0] {
                sane(&ruler(vp(3.0e6, scale), 800.0, &list));
            }
        }
    }
}

#[test]
fn grid_and_snap_are_total_on_hostile_numbers() {
    for (beat, bar) in cross(&INTS, &INTS) {
        for scale in FLOATS {
            let ladder = grid_ladder(beat, bar, scale);
            let step = adaptive_step(beat, bar, scale);
            assert!(ladder.windows(2).all(|p| p[0] < p[1]), "{ladder:?}");
            assert!(step > 0 && ladder.contains(&step), "{beat} {bar} {scale}");
            assert!(finer(step, beat, bar) <= step && coarser(step, beat, bar) >= step);
        }
    }
    for (tick, step) in cross(&INTS, &INTS) {
        for edges in [&[][..], &INTS[..]] {
            for bits in 0..8 {
                let (settings, invert) = (on(bits & 1 == 1, bits & 2 == 2), bits & 4 == 4);
                let out = snap(tick, step, edges, settings, invert);
                let active = settings.enabled != invert;
                assert!(active || out == tick);
                assert!(!(active && step > 0) || (0..=LIM).contains(&out));
            }
        }
    }
}
