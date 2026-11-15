use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::HATCH_LINE;
use purloom_ui::views::ArrangementAction::{self, ScrollRows};
use purloom_ui::views::{arrangement_layout, ArrangementOutput, ClipView};
use purloom_ui::{Event, TextSystem, Ui, WidgetId};

mod arrangement_rig;
mod common;
use arrangement_rig::*;
use common::SplitMix64;

fn check_rows(output: &ArrangementOutput, top: f32) {
    let (rows, headers) = (output.layout.rows, output.layout.headers);
    let (mut cells, mut clips) = (Vec::new(), Vec::new());
    for id in 0..24_u64 {
        let (index, odd) = ((id / 2) as usize, (id % 2) as f32);
        let y = rows.y + index as f32 * 72.0 - top;
        if y >= rows.bottom() || y + 72.0 <= rows.y {
            continue;
        }
        if odd == 0.0 {
            cells.push((index, Rect::new(headers.x, y, headers.width, 72.0)));
        }
        let (start, end) = (40.0 + 300.0 * odd, 300.0 + 350.0 * odd);
        if start < rows.width && end > 0.0 {
            clips.push((id, Rect::new(rows.x + start, y + 3.0, end - start, 66.0)));
        }
    }
    assert_eq!(output.headers, cells, "{rows:?} {top}");
    assert_eq!(output.clips, clips, "{rows:?} {top}");
}

#[test]
fn clips_lie_inside_their_rows_and_headers_line_up_with_their_rows() {
    for (width, height) in WINDOWS {
        for scale in SCALES {
            let mut harness = Harness::sized(view(12, spread_clips(12)), width, height, scale);
            let rows = arrangement_layout(harness.area).rows;
            let mut top = 0.0;
            for lines in [0.0, -2.0, -3.0, 5.0] {
                let output = harness.frame(&[scroll(rows, lines)]);
                if let Some(ScrollRows { top_px }) = output.actions.first() {
                    top = *top_px;
                }
                check_rows(&output, top);
            }
        }
    }
}

#[test]
fn clips_follow_the_viewport_in_whole_pixels_and_bad_clips_are_neither_drawn_nor_counted() {
    let mut data = view(2, Vec::new());
    data.viewport.left = 400.0;
    data.viewport.scale = 0.37;
    data.clips = vec![
        clip(1, 0, 1000, 3000),
        clip(2, 1, 0, 1),
        clip(3, 1, 300, 600),
        clip(4, 1, 500, 501),
        clip(5, 5, 10, 100),
        clip(6, 0, 50, 50),
        clip(7, 0, 90, 20),
        clip(8, 0, 1500, 2500),
    ];
    let output = Harness::new(data).frame(&[]);
    let px = |tick: i64| ROWS_X + (((tick - 400) as f64 * 0.37) as f32).round();
    let placed = |id: u64, row: f32, a: i64, b: i64| {
        let y = ROWS_Y + 72.0 * row + 3.0;
        (id, Rect::new(px(a), y, (px(b) - px(a)).max(1.0), 66.0))
    };
    let wanted = [
        placed(1, 0.0, 1000, 3000),
        placed(3, 1.0, 300, 600),
        placed(4, 1.0, 500, 501),
        placed(8, 0.0, 1500, 2500),
    ];
    assert_eq!(output.clips, wanted);
    assert_eq!(output.overlaps, 2);
}

fn naive(clips: &[ClipView], tracks: usize) -> (usize, Vec<(usize, i64, i64)>) {
    let valid: Vec<&ClipView> = clips
        .iter()
        .filter(|c| c.track < tracks && c.start < c.end)
        .collect();
    let mut cuts = Vec::new();
    for (index, a) in valid.iter().enumerate() {
        for b in &valid[index + 1..] {
            let (lo, hi) = (a.start.max(b.start), a.end.min(b.end));
            if a.track == b.track && lo < hi {
                cuts.push((a.track, lo, hi));
            }
        }
    }
    let pairs = cuts.len();
    cuts.sort_unstable();
    let mut merged: Vec<(usize, i64, i64)> = Vec::new();
    for (track, lo, hi) in cuts {
        match merged.last_mut() {
            Some(last) if last.0 == track && last.2 >= lo => last.2 = last.2.max(hi),
            _ => merged.push((track, lo, hi)),
        }
    }
    (pairs, merged)
}

type Hatch = (Rect, Vec<(Point, Point)>);

fn hatches(scene: &Scene) -> Vec<Hatch> {
    let mut found: Vec<Hatch> = Vec::new();
    for command in scene.commands() {
        match command {
            Command::PushClip(rect) if rect.x >= ROWS_X => found.push((*rect, Vec::new())),
            Command::Line {
                from, to, color, ..
            } => {
                assert_eq!(*color, HATCH_LINE);
                found.last_mut().unwrap().1.push((*from, *to));
            }
            _ => {}
        }
    }
    found
}

#[test]
fn overlap_counts_and_hatch_spans_match_a_naive_scan_on_random_clips() {
    let mut rng = SplitMix64(0xA11CE);
    let mut harness = Harness::new(view(6, Vec::new()));
    let mut hatched = 0;
    for _ in 0..150 {
        let clips: Vec<ClipView> = (0..1 + rng.below(14))
            .map(|id| {
                let start = 5 * rng.below(40) as i64 + rng.below(2) as i64;
                let end = start + 5 * rng.below(24) as i64 - 10 + rng.below(2) as i64;
                clip(id as u64, rng.below(7), start, end)
            })
            .collect();
        harness.view = view(6, clips.clone());
        let (output, scene) = harness.draw(&[]);
        let (pairs, spans) = naive(&clips, 6);
        assert_eq!(output.overlaps, pairs, "{clips:?}");
        let mut wanted = Vec::new();
        for (track, lo, hi) in spans.into_iter().filter(|span| span.2 - span.1 >= 2) {
            let y = ROWS_Y + 72.0 * track as f32 + 3.0;
            wanted.push(Rect::new(ROWS_X + lo as f32, y, (hi - lo) as f32, 66.0));
        }
        let drawn = hatches(&scene);
        let regions: Vec<Rect> = drawn.iter().map(|hatch| hatch.0).collect();
        assert_eq!(regions, wanted, "{clips:?}");
        hatched += drawn.len();
        for (region, lines) in drawn {
            assert_eq!(lines[0].1.x, region.x);
            assert!(lines[lines.len() - 1].0.x >= region.right());
            let rise = |line: &(Point, Point)| (line.0.y - line.1.y, line.1.x - line.0.x);
            assert!(lines
                .iter()
                .all(|l| rise(l) == (region.height, region.height)));
            assert!(lines
                .windows(2)
                .all(|pair| pair[1].0.x - pair[0].0.x == 7.0));
        }
    }
    assert!(hatched > 100, "{hatched}");
}

#[cfg(target_pointer_width = "64")]
#[test]
fn a_million_clips_on_one_track_are_counted_without_a_pairwise_scan() {
    let count: u64 = 1_000_000;
    let bare = |id: u64, start: i64, end: i64| ClipView {
        name: String::new(),
        ..clip(id, 900, start, end)
    };
    let mut harness = Harness::new(view(1000, (0..count).map(|id| bare(id, 0, 10)).collect()));
    let (output, scene) = harness.draw(&[]);
    assert_eq!(output.overlaps as u64, count * (count - 1) / 2);
    assert!(output.clips.is_empty() && hatches(&scene).is_empty());
    let length: u64 = 1000;
    let staggered = (0..count).map(|id| bare(id, id as i64, (id + length) as i64));
    harness.view.clips = staggered.collect();
    let pairs = (count - length + 1) * (length - 1) + (length - 1) * (length - 2) / 2;
    assert_eq!(harness.frame(&[]).overlaps as u64, pairs);
}

#[test]
fn a_million_tracks_draw_only_the_visible_rows() {
    let mut data = view(0, vec![clip(1, 999_990, 0, 500), clip(2, 3, 0, 500)]);
    data.tracks = (0..1_000_000).map(track).collect();
    let mut harness = Harness::new(data);
    let ids = |output: &ArrangementOutput| output.clips.iter().map(|c| c.0).collect::<Vec<_>>();
    let output = harness.frame(&[]);
    assert_eq!((output.headers.len(), ids(&output)), (10, vec![2]));
    let rows = output.layout.rows;
    let output = harness.frame(&[scroll(rows, -1.0e9)]);
    let top_px = 72_000_000.0 - rows.height;
    assert_eq!(output.actions, [ArrangementAction::ScrollRows { top_px }]);
    assert_eq!(ids(&output), vec![1]);
}

#[test]
fn the_pointer_is_the_position_of_the_latest_event_that_carried_one() {
    let mut ui = Ui::new(TextSystem::bundled());
    let after = |ui: &mut Ui, events: &[Event]| {
        ui.begin_frame(100, 100, 0.0, events);
        let pointer = ui.pointer();
        ui.end_frame();
        pointer
    };
    assert_eq!(ui.pointer(), None);
    let moves = [moved(5.0, 6.0), wheel(9.0, 10.0, 0.0, 1.0, PLAIN)];
    assert_eq!(after(&mut ui, &moves), Some(at(9.0, 10.0)));
    assert_eq!(after(&mut ui, &[Event::PointerLeft]), None);
    ui.begin_frame(100, 100, 3.0, &[]);
    ui.interact(WidgetId::new("held"), Rect::new(0.0, 0.0, 50.0, 50.0));
    ui.end_frame();
    let held = [press(10.0, 10.0), Event::PointerLeft];
    assert_eq!(after(&mut ui, &held), Some(at(10.0, 10.0)));
}

const NAN: f32 = f32::NAN;
const INF: f32 = f32::INFINITY;
const BIG: f32 = f32::MAX;
const HOSTILE: [f32; 12] = [
    0.0, -0.0, 0.5, -1.0, 1e13, BIG, -BIG, 1e-38, NAN, INF, -INF, 4096.0,
];

fn clean(value: f32) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        f64::from(value.clamp(-1.0e12, 1.0e12))
    }
}

fn area(rect: Rect) -> f64 {
    f64::from(rect.width) * f64::from(rect.height)
}

fn shared(a: Rect, b: Rect) -> f64 {
    let wide = f64::from(a.right().min(b.right())) - f64::from(a.x.max(b.x));
    let high = f64::from(a.bottom().min(b.bottom())) - f64::from(a.y.max(b.y));
    wide.max(0.0) * high.max(0.0)
}

fn assert_tiles(rect: Rect) {
    let all = pieces(&arrangement_layout(rect));
    let (x, y) = (clean(rect.x), clean(rect.y));
    let (width, height) = (clean(rect.width).max(0.0), clean(rect.height).max(0.0));
    let slack = 1.0e-6 * width * height + 1.0e-2;
    let tol = 1.0e-6 * (width + height) + 1.0e-3;
    let inside = |p: Rect| {
        let (left, top) = (f64::from(p.x), f64::from(p.y));
        let (right, bottom) = (left + f64::from(p.width), top + f64::from(p.height));
        left >= x - tol && top >= y - tol && right <= x + width + tol && bottom <= y + height + tol
    };
    for (index, piece) in all.into_iter().enumerate() {
        let message = format!("{rect:?} piece {index} {piece:?}");
        assert!(finite(piece) && inside(piece), "{message}");
        for other in all.into_iter().skip(index + 1) {
            assert!(shared(piece, other) <= slack, "{message} {other:?}");
        }
    }
    let total: f64 = all.into_iter().map(area).sum();
    assert!((total - width * height).abs() <= slack, "{rect:?} {total}");
}

#[test]
fn the_pieces_tile_a_window_and_a_narrow_window_gives_the_headers_a_third() {
    let layout = arrangement_layout(AREA);
    assert_eq!(layout.headers, Rect::new(0.0, 0.0, 220.0, 720.0));
    assert_eq!(layout.ruler, Rect::new(220.0, 0.0, 1060.0, 28.0));
    assert_eq!(layout.loop_bar, Rect::new(220.0, 28.0, 1060.0, 10.0));
    assert_eq!(layout.rows, Rect::new(ROWS_X, ROWS_Y, 1048.0, 670.0));
    assert_eq!(layout.vbar, Rect::new(1268.0, 38.0, 12.0, 670.0));
    assert_eq!(layout.hbar, Rect::new(220.0, 708.0, 1048.0, 12.0));
    assert_eq!(layout.corner, Rect::new(1268.0, 708.0, 12.0, 12.0));
    let narrow = arrangement_layout(Rect::new(10.0, 20.0, 640.0, 400.0));
    assert_eq!(narrow.headers, Rect::new(10.0, 20.0, 213.0, 400.0));
    assert_eq!(narrow.rows, Rect::new(223.0, 58.0, 415.0, 350.0));
}

#[test]
fn the_windows_and_scales_of_the_brief_tile_exactly() {
    for (width, height) in WINDOWS {
        for scale in SCALES {
            let size = (width as f32 / scale, height as f32 / scale);
            assert_tiles(Rect::new(0.0, 0.0, size.0, size.1));
            assert_tiles(Rect::new(10.5, -3.25, size.0, size.1));
        }
    }
}

#[test]
fn the_layout_is_total_for_hostile_rectangles() {
    let pairs = HOSTILE.into_iter().flat_map(|a| HOSTILE.map(|b| (a, b)));
    for (x, y) in pairs.clone() {
        for (width, height) in pairs.clone() {
            assert_tiles(Rect::new(x, y, width, height));
        }
    }
}

fn sweep(widths: &[u32]) {
    for scale in SCALES {
        for height in 0..=300_u32 {
            for &width in widths {
                let (w, h) = (width as f32 / scale, height as f32 / scale);
                assert_tiles(Rect::new(0.0, 0.0, w, h));
            }
        }
    }
}

#[test]
fn every_height_and_a_spread_of_widths_tile_at_every_scale() {
    let mut rng = SplitMix64(0x41);
    let mut widths: Vec<u32> = (0..=64).collect();
    widths.extend([143, 144, 145, 213, 219, 220, 221, 659, 660, 661, 4095, 4096]);
    widths.extend((7..13).map(|power| 1 << power));
    widths.extend((0..60).map(|_| 65 + rng.below(4032) as u32));
    sweep(&widths);
}

#[test]
#[ignore = "every height from 0 to 300 at every width from 0 to 4096"]
fn every_height_and_every_width_tile_at_every_scale() {
    sweep(&(0..=4096).collect::<Vec<_>>());
}
