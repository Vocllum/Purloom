use purloom_gfx::{Command, Rect};
use purloom_ui::views::ArrangementAction as A;
use purloom_ui::views::{ContextTarget, Ghost};
use purloom_ui::Event;

mod arrangement_gesture_rig;
mod arrangement_rig;
mod common;
use arrangement_gesture_rig::*;
use arrangement_rig::*;
use common::SplitMix64;

#[derive(Default)]
struct Aim {
    anchors: Vec<(f32, f32)>,
    last: (f32, f32),
}

fn check(open: &mut Option<String>, action: &A, tracks: usize) {
    let text = format!("{action:?}");
    assert!(!text.contains("NaN") && !text.contains("inf"), "{text}");
    let row = match *action {
        A::Marquee {
            tick_from,
            tick_to,
            row_from,
            row_to,
            ..
        } => {
            assert!(0.0 <= tick_from && tick_from <= tick_to && row_from <= row_to);
            Some(row_to)
        }
        A::ClickEmpty { track, .. }
        | A::ContextMenu {
            target: ContextTarget::Empty { track, .. },
            ..
        } => track,
        _ => None,
    };
    assert!(row.is_none_or(|row| row < tracks), "{text}");
    let Some((key, phase)) = text.split_once(", phase: ") else {
        return;
    };
    let key = key.split(',').next().unwrap_or(key);
    match (phase.split([',', ' ']).next(), open.as_deref()) {
        (Some("Instant"), _) => {}
        (Some("Begin"), None) => *open = Some(key.to_string()),
        (Some("Update"), Some(held)) if held == key => {}
        (Some("End" | "Cancel"), Some(held)) if held == key => *open = None,
        _ => panic!("{text} while {open:?}"),
    }
}

fn point(rng: &mut SplitMix64, aim: &mut Aim) -> (f32, f32) {
    let wild = [f32::NAN, f32::INFINITY, -1.0e30, f32::MAX];
    let near = |rng: &mut SplitMix64, from: f32| from + rng.below(41) as f32 - 20.0;
    let chosen = match rng.below(12) {
        0 => (wild[rng.below(4)], 100.0),
        1 => (500.0, wild[rng.below(4)]),
        2..=5 if !aim.anchors.is_empty() => aim.anchors[rng.below(aim.anchors.len())],
        6..=8 => (near(rng, aim.last.0), near(rng, aim.last.1)),
        _ => (230.0 + rng.below(700) as f32, 38.0 + rng.below(250) as f32),
    };
    if chosen.0.is_finite() && chosen.1.is_finite() {
        aim.last = chosen;
    }
    chosen
}

fn event(rng: &mut SplitMix64, aim: &mut Aim) -> Event {
    let before = aim.last;
    let (x, y) = point(rng, aim);
    let modifiers = mods(rng.below(16) as u8);
    match rng.below(16) {
        0..=5 => moved(x, y),
        6 | 7 => press_with(x, y, modifiers),
        8..=10 if rng.below(2) == 0 => release(before.0, before.1),
        8..=10 => release(x, y),
        11 => secondary(x, y),
        12 => middle_press(x, y),
        13 => wheel(x, y, 0.0, rng.below(7) as f32 - 3.0, modifiers),
        14 => Event::ModifiersChanged(modifiers),
        _ if rng.below(2) == 0 => Event::Focus(false),
        _ => Event::PointerLeft,
    }
}

fn mutate(rng: &mut SplitMix64, harness: &mut Harness) {
    let data = &mut harness.view;
    let start = [rng.below(900) as i64 - 100, i64::MIN, i64::MAX - 1][rng.below(3)];
    let end = [start.saturating_add(rng.below(500) as i64 - 50), i64::MAX]
        [usize::from(rng.below(5) == 0)];
    let (row, copy) = (rng.below(8), rng.below(2) == 0);
    match rng.below(80) {
        0 => drop(data.clips.pop()),
        1 => data.viewport.left = [0.0, 150.0, 700.0, f64::NAN, -5.0, 9.0e15][rng.below(6)],
        2 => data.viewport.scale = [0.1, 1.0, 4.0, f64::NAN, 0.0, 1.0e-300][rng.below(6)],
        3 => data.tracks.truncate(rng.below(7)),
        4 => data.tracks.push(track(data.tracks.len())),
        5 => harness.ui.capture_lost(),
        6 => data.guide = [None, Some(i64::MIN), Some(300)][rng.below(3)],
        7 | 8 => data.clips.push(clip(rng.below(6) as u64, row, start, end)),
        9 => data.ghosts.push(Ghost {
            track: row,
            start,
            end,
            copy,
        }),
        10 => harness.area = [AREA, Rect::new(f32::NAN, 0.0, 0.0, 9.0)][rng.below(2)],
        _ => {}
    }
}

#[test]
fn hostile_views_and_random_event_storms_keep_the_protocol_and_every_number_finite() {
    let mut log = String::new();
    for (index, tracks) in [0, 1, 3, 6].into_iter().enumerate() {
        let mut rng = SplitMix64(0x6B1 + index as u64);
        let mut harness = Harness::new(view(tracks, spread_clips(tracks)));
        let (mut aim, mut open) = (Aim::default(), None);
        for _ in 0..2000 {
            mutate(&mut rng, &mut harness);
            let events: Vec<Event> = (0..rng.below(4))
                .map(|_| event(&mut rng, &mut aim))
                .collect();
            let (output, scene) = harness.draw(&events);
            aim.anchors = output
                .clips
                .iter()
                .flat_map(|(_, r)| {
                    [r.x + 2.0, r.center().x, r.right() - 2.0].map(|x| (x, r.center().y))
                })
                .collect();
            for action in &output.actions {
                check(&mut open, action, harness.view.tracks.len());
                log += &format!("{action:?}");
            }
            for command in scene.commands() {
                if let Command::Rect { rect, .. } | Command::PushClip(rect) = command {
                    assert!(finite(*rect), "{rect:?}");
                }
            }
        }
    }
    for kind in "Begin Update End Cancel Trim Marquee ContextMenu ClickEmpty".split(' ') {
        assert!(log.matches(kind).count() >= 5, "{kind}");
    }
    assert!(log.contains("ClickClip"));
}
