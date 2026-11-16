use std::hint::black_box;
use std::time::Instant;

use purloom_gfx::{rasterize, Command, Rect, Scene};
use purloom_ui::views::ArrangementAction::{ScrollRows, ScrollTimeline, Zoom};
use purloom_ui::views::{ArrangementOutput, ArrangementState, ArrangementView};
use purloom_ui::views::{ClipLook, ClipView, WaveLook};
use purloom_ui::{Event, TextSystem, Ui};

mod arrangement_rig;
mod common;
use arrangement_rig::*;
use common::SplitMix64;

const NAN: f64 = f64::NAN;
const INF: f64 = f64::INFINITY;
const NANF: f32 = f32::NAN;
const INFF: f32 = f32::INFINITY;
const BIGF: f32 = f32::MAX;
const LOW: i64 = i64::MIN;
const HIGH: i64 = i64::MAX;
const BIG: i64 = 1 << 53;
const REALS: [f64; 10] = [NAN, INF, -INF, 0.0, -1.0, 1e-300, 1e300, 4.0, 1e-18, 9e15];
const TICKS: [i64; 8] = [LOW, HIGH, -1, 0, 1, BIG, HIGH - 1, LOW + 1];
const COORDS: [f32; 11] = [
    0.0, 3.0, 14.0, 400.0, 714.0, 1270.0, 1e20, -1e30, BIGF, NANF, INFF,
];

fn wild<T: Clone>(rng: &mut SplitMix64, sane: T, pool: &[T]) -> T {
    if rng.below(3) == 0 {
        pool[rng.below(pool.len())].clone()
    } else {
        sane
    }
}

fn wild_wave(rng: &mut SplitMix64) -> WaveLook {
    let first = wild(rng, 0, &[i32::MIN, i32::MAX, -2]);
    let spikes = vec![
        Some((NANF, INFF)),
        None,
        Some((-1e30, 1e30)),
        Some((1.0, -1.0)),
    ];
    let values = [spikes, vec![Some((-0.5, 0.5)); 5000]][rng.below(2)].clone();
    match rng.below(3) {
        0 => WaveLook::Absent,
        1 => WaveLook::Loading,
        _ => WaveLook::Columns { first, values },
    }
}

fn wild_view(rng: &mut SplitMix64) -> ArrangementView {
    let mut data = view(rng.below(4), spread_clips(3));
    data.viewport.left = wild(rng, 0.0, &REALS);
    data.viewport.scale = wild(rng, 0.05, &REALS);
    data.content_ticks = wild(rng, 1e6, &REALS);
    data.grid_step = wild(rng, 960, &TICKS);
    data.playhead = Some(wild(rng, 500, &TICKS));
    data.play_start = wild(rng, 0, &TICKS);
    data.loop_range = Some((wild(rng, 100, &TICKS), wild(rng, 900, &TICKS)));
    data.loop_enabled = rng.below(2) == 0;
    let long = "long ".repeat(500);
    for track in &mut data.tracks {
        track.name = wild(
            rng,
            "Track",
            &["", "\u{4e2d}\n\u{1f3b5}", "a\u{2029}\u{5d0}", long.as_str()],
        )
        .to_owned();
    }
    for clip in &mut data.clips {
        clip.start = wild(rng, clip.start, &TICKS);
        clip.end = wild(rng, clip.end, &TICKS);
        clip.track = wild(rng, clip.track, &[7, 1000, usize::MAX]);
        clip.look = wild(rng, ClipLook::Normal, &[ClipLook::Missing]);
        clip.selected = rng.below(2) == 0;
        clip.wave = wild_wave(rng);
    }
    data
}

fn wild_event(rng: &mut SplitMix64) -> Event {
    let (x, y) = (wild(rng, 500.0, &COORDS), wild(rng, 300.0, &COORDS));
    let turn = (wild(rng, 0.0, &COORDS), wild(rng, 1.0, &COORDS));
    let modifiers = keys(rng.below(2) == 0, rng.below(2) == 0, rng.below(2) == 0);
    match rng.below(8) {
        0 => wheel(x, y, turn.0, turn.1, modifiers),
        1 => press(x, y),
        2 | 3 => moved(x, y),
        4 => release(x, y),
        5 => middle_press(x, y),
        6 => middle_release(x, y),
        _ => Event::PointerLeft,
    }
}

fn sound(output: &ArrangementOutput, scene: &Scene) {
    let rects = output
        .clips
        .iter()
        .map(|c| c.1)
        .chain(output.headers.iter().map(|h| h.1));
    for rect in pieces(&output.layout).into_iter().chain(rects) {
        assert!(finite(rect), "{rect:?}");
    }
    for action in &output.actions {
        let sane = match *action {
            Zoom { anchor_px, factor } => {
                anchor_px.is_finite() && factor.is_normal() && factor > 0.0
            }
            ScrollTimeline { left_ticks } => left_ticks.is_finite() && left_ticks >= 0.0,
            ScrollRows { top_px } => top_px.is_finite() && top_px >= 0.0,
            _ => true,
        };
        assert!(sane, "{action:?}");
    }
    for command in scene.commands() {
        if let Command::Rect { rect, .. } | Command::PushClip(rect) = command {
            assert!(finite(*rect), "{command:?}");
        }
    }
}

#[test]
fn hostile_views_and_events_draw_and_navigate_without_panicking() {
    let mut rng = SplitMix64(0xBAD);
    for _ in 0..150 {
        let mut harness = Harness::new(wild_view(&mut rng));
        for _ in 0..6 {
            let events: Vec<Event> = (0..1 + rng.below(4))
                .map(|_| wild_event(&mut rng))
                .collect();
            let (output, scene) = harness.draw(&events);
            sound(&output, &scene);
        }
    }
}

fn walk(sizes: impl Iterator<Item = (u32, u32, f32)>) {
    let mut data = view(12, spread_clips(12));
    (data.loop_range, data.playhead, data.grid_step) = (Some((100, 700)), Some(200), 240);
    data.viewport.scale = 0.05;
    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = ArrangementState::default();
    for (frame, (width, height, scale)) in sizes.enumerate() {
        ui.set_scale(scale);
        ui.begin_frame(width, height, frame as f64, &[]);
        let area = Rect::new(0.0, 0.0, width as f32, height as f32);
        let output = ui.arrangement(area, &data, &mut state);
        let scene = ui.end_frame();
        sound(&output, &scene);
        let pixels = u64::from(scene.width()) * u64::from(scene.height());
        if frame % 25 == 0 && (1..=250_000).contains(&pixels) {
            assert!(rasterize(&scene).is_ok(), "{width}x{height} at {scale}");
        }
    }
}

#[test]
fn the_view_draws_at_every_height_and_scale_over_a_rotation_of_widths() {
    let sizes = (0..=300_u32).flat_map(|h| SCALES.map(|s| (h, s)));
    walk(sizes.enumerate().map(|(frame, (height, scale))| {
        let width = match frame % 2 {
            0 => (frame as u32 / 2) % 65,
            _ => (frame as u32 * 37) % 4097,
        };
        (width, height, scale)
    }));
}

#[test]
#[ignore = "every width from 0 to 4096 at every scale over a rotation of heights"]
fn the_view_draws_at_every_width_and_scale_over_a_rotation_of_heights() {
    let sizes = (0..=4096_u32).flat_map(|w| SCALES.map(move |s| (w, s)));
    walk(
        sizes
            .enumerate()
            .map(|(frame, (width, scale))| (width, frame as u32 * 53 % 301, scale)),
    );
}

const TRACKS: usize = 20;
const CLIPS: usize = 500;

#[test]
#[ignore = "prints the frame time of 500 clips on 20 tracks at 1920x1080"]
fn frame_time_of_500_clips_on_20_tracks() {
    let mut data = view(TRACKS, Vec::new());
    data.viewport.scale = 0.05;
    for id in 0..CLIPS {
        let (track, slot) = (id % TRACKS, (id / TRACKS) as i64);
        let start = slot * 1_300 + (track as i64 * 37) % 400;
        let length = if id % 3 == 0 { 1_500 } else { 1_000 };
        let values = (0..50).map(|k| Some((-0.1 * (k % 8) as f32, 0.1 * (k % 9) as f32)));
        let first = (start / 20) as i32;
        let wave = WaveLook::Columns {
            first,
            values: values.collect(),
        };
        let item = clip(id as u64, track, start, start + length);
        data.clips.push(ClipView { wave, ..item });
    }
    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = ArrangementState::default();
    let area = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let (mut times, mut shown, mut pairs) = (Vec::new(), 0, 0);
    for frame in 0..43 {
        let started = Instant::now();
        ui.begin_frame(1920, 1080, frame as f64 * 0.016, &[]);
        let output = ui.arrangement(area, &data, &mut state);
        black_box(rasterize(&ui.end_frame()).unwrap());
        times.push(started.elapsed().as_secs_f64() * 1000.0);
        (shown, pairs) = (output.clips.len(), output.overlaps);
    }
    let mut t = times.split_off(3);
    t.sort_by(f64::total_cmp);
    let (p50, p95) = (t[t.len() / 2], t[(t.len() * 95).div_ceil(100) - 1]);
    let build = ["release", "debug"][usize::from(cfg!(debug_assertions))];
    println!(
        "arrangement frame (draw + rasterize), {CLIPS} clips on {TRACKS} tracks ({shown} visible, {pairs} overlapping pairs) at 1920x1080: p50 {p50:.2} ms, p95 {p95:.2} ms over 40 frames, {build} build"
    );
}
