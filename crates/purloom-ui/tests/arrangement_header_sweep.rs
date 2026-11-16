use purloom_gfx::Command;
use purloom_ui::timeline::Viewport;
use purloom_ui::views::ArrangementAction::{self as A};
use purloom_ui::views::ControlPhase as C;
use purloom_ui::views::DragPhase as D;
use purloom_ui::views::LoopGrab as G;
use purloom_ui::views::{ArrangementView, ContextTarget};
use purloom_ui::{Button, Event, Modifiers};

mod arrangement_rig;
mod common;
#[macro_use]
mod arrangement_header_rig;
use arrangement_header_rig::*;
use arrangement_rig::*;
use common::SplitMix64;

#[derive(Default)]
struct Aim {
    last: Spot,
    held: Spot,
    bar: Option<G>,
    control: Option<(usize, bool)>,
}

#[rustfmt::skip]
fn control_step(aim: &mut Aim, key: (usize, bool), phase: C, text: &str) {
    match (phase, aim.control) {
        (C::Begin, None) => aim.control = Some(key),
        (C::Update, Some(held)) if held == key => {}
        (C::End | C::Cancel, Some(held)) if held == key => aim.control = None,
        (C::Instant, None) => {}
        _ => panic!("{text} while {:?}", aim.control),
    }
}

#[rustfmt::skip]
fn check(aim: &mut Aim, action: &A, tracks: usize) {
    let text = format!("{action:?}");
    assert!(!text.contains("NaN") && !text.contains("inf"), "{text}");
    let tick = |tick: f64| assert!((0.0..=9_007_199_254_740_992.0).contains(&tick), "{text}");
    match *action {
        A::SetPlayStart { tick: at } => tick(at),
        A::Loop { grab, phase, from_tick, to_tick, .. } => {
            tick(from_tick);
            tick(to_tick);
            match (phase, aim.bar) {
                (D::Begin, None) => aim.bar = Some(grab),
                (D::Update, Some(held)) if held == grab => {}
                (D::End | D::Cancel, Some(held)) if held == grab => aim.bar = None,
                _ => panic!("{text} while {:?}", aim.bar),
            }
        }
        A::SetGain { track, gain, phase } => {
            assert!((0.0..=4.0).contains(&gain) && (phase == C::Cancel || track < tracks), "{text}");
            control_step(aim, (track, true), phase, &text);
        }
        A::SetPan { track, pan, phase } => {
            assert!((-1.0..=1.0).contains(&pan) && (phase == C::Cancel || track < tracks), "{text}");
            control_step(aim, (track, false), phase, &text);
        }
        A::ClickTrack { track, .. } | A::RenameTrack { track } | A::ToggleMute { track } | A::ToggleSolo { track, .. }
        | A::ContextMenu { target: ContextTarget::Track(track), .. } => assert!(track < tracks, "{text}"),
        _ => {}
    }
}

#[rustfmt::skip]
fn random_range(rng: &mut SplitMix64) -> Option<(i64, i64)> {
    let ranges = [None, Some((100, 500)), Some((500, 100)), Some((300, 300)), Some((100, 112)), Some((100, 111))];
    let wild = [Some((i64::MIN, i64::MAX)), Some((i64::MAX, i64::MAX - 1)), Some((0, 1 << 53))];
    if rng.below(8) == 0 { wild[rng.below(3)] } else { ranges[rng.below(6)] }
}

#[rustfmt::skip]
fn random_view(rng: &mut SplitMix64) -> ArrangementView {
    let mut data = view(rng.below(6), Vec::new());
    data.viewport.left = [0.0, 150.0, 1.0e6][rng.below(3)];
    data.viewport.scale = [0.1, 1.0, 4.0][rng.below(3)];
    (data.loop_range, data.loop_preview) = (random_range(rng), random_range(rng));
    data
}

#[rustfmt::skip]
fn wild() -> ArrangementView {
    let mut data = view(3, Vec::new());
    data.viewport = Viewport { left: 9.0e15, scale: 1.0e-300 };
    data.loop_range = Some((i64::MIN, i64::MAX));
    data.loop_preview = Some((i64::MAX, i64::MIN));
    data.tracks.iter_mut().for_each(|track| (track.gain, track.pan) = (f32::NAN, f32::INFINITY));
    data
}

#[rustfmt::skip]
fn spot(rng: &mut SplitMix64, aim: &mut Aim) -> Spot {
    let wild = [f32::NAN, f32::INFINITY, -f32::INFINITY, 1.0e30, -1.0e30, f32::MAX];
    let near = |rng: &mut SplitMix64, from: f32| from + rng.below(41) as f32 - 20.0;
    let chosen = match rng.below(15) {
        0 => (wild[rng.below(6)], 33.0),
        1 => (500.0, wild[rng.below(6)]),
        2 | 3 => (220.0 + rng.below(1060) as f32, rng.below(28) as f32),
        4 | 5 => (220.0 + rng.below(1060) as f32, 28.0 + rng.below(10) as f32),
        6..=8 => ([322.0, 330.0, 500.0, 716.0, 719.0][rng.below(5)], 33.0),
        9..=11 => row([BACK, NAME, MUTE, SOLO, GAIN, PAN][rng.below(6)], rng.below(3)),
        12 | 13 => (near(rng, aim.last.0), near(rng, aim.last.1)),
        _ => (rng.below(1280) as f32, rng.below(720) as f32),
    };
    if chosen.0.is_finite() && chosen.1.is_finite() {
        aim.last = chosen;
    }
    chosen
}

#[rustfmt::skip]
fn event(rng: &mut SplitMix64, aim: &mut Aim) -> Event {
    let before = aim.last;
    let at_spot = spot(rng, aim);
    let modifiers = Modifiers { shift: rng.below(2) == 0, control: rng.below(2) == 0, ..PLAIN };
    let button = [Button::Secondary, Button::Middle][rng.below(2)];
    match rng.below(18) {
        0..=4 => go(at_spot),
        5..=7 => { aim.held = at_spot; press_with(at_spot, modifiers) }
        8 | 9 => up(if rng.below(2) == 0 { aim.held } else { at_spot }),
        10 => up(before),
        11 => Event::ButtonPressed { button, at: at(at_spot.0, at_spot.1), modifiers },
        12 => Event::ButtonReleased { button, at: at(at_spot.0, at_spot.1) },
        13 => wheel(at_spot.0, at_spot.1, 0.0, rng.below(7) as f32 - 3.0, modifiers),
        14 => Event::ModifiersChanged(modifiers),
        15 => Event::Focus(false),
        _ if rng.below(2) == 0 => Event::PointerLeft,
        _ => go(at_spot),
    }
}

#[rustfmt::skip]
fn mutate(rng: &mut SplitMix64, harness: &mut Harness) {
    let data = &mut harness.view;
    match rng.below(60) {
        0 => data.tracks.truncate(rng.below(6)),
        1 => data.tracks.push(track(data.tracks.len())),
        2 => data.loop_range = random_range(rng),
        3 => data.loop_preview = random_range(rng),
        4 => data.viewport.scale = [0.1, 1.0, 4.0, f64::NAN, 0.0, -1.0][rng.below(6)],
        5 => data.viewport.left = [0.0, 150.0, 1.0e6, f64::NAN, -5.0][rng.below(5)],
        6 => harness.ui.capture_lost(),
        7 => if let Some(last) = data.tracks.last_mut() {
            last.gain = [f32::NAN, f32::INFINITY, -3.0, 100.0, 1.0][rng.below(5)];
            last.pan = [f32::NAN, f32::NEG_INFINITY, -3.0, 100.0, 0.0][rng.below(5)];
        },
        _ => {}
    }
}

#[rustfmt::skip]
fn once(actions: &[A]) {
    let mut keys: Vec<String> = actions.iter().filter_map(|action| match *action {
        A::SetPlayStart { .. } => Some("play".to_string()),
        A::ToggleMute { track } => Some(format!("mute {track}")),
        A::ToggleSolo { track, .. } => Some(format!("solo {track}")),
        A::Loop { phase: D::Update, .. } => Some("loop".to_string()),
        A::SetGain { track, phase: phase @ (C::Update | C::Instant), .. } => Some(format!("gain {track} {phase:?}")),
        A::SetPan { track, phase: phase @ (C::Update | C::Instant), .. } => Some(format!("pan {track} {phase:?}")),
        _ => None,
    }).collect();
    let count = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), count, "{actions:?}");
}

#[rustfmt::skip]
fn drawn(harness: &mut Harness, aim: &mut Aim, log: &mut String, events: &[Event]) {
    let (output, scene) = harness.draw(events);
    once(&output.actions);
    for action in &output.actions {
        check(aim, action, harness.view.tracks.len());
        *log += &format!("{action:?}");
    }
    for command in scene.commands() {
        if let Command::Rect { rect, .. } | Command::PushClip(rect) = command {
            assert!(finite(*rect), "{rect:?}");
        }
    }
}

#[rustfmt::skip]
#[test]
fn hostile_views_and_random_event_storms_keep_the_protocol_and_every_number_finite() {
    let mut views = vec![wild(), view(0, Vec::new()), looped(Some((100, 500)), 1.0).view];
    views.extend((0..7).map(|seed| random_view(&mut SplitMix64(seed))));
    let mut log = String::new();
    for (index, data) in views.into_iter().enumerate() {
        let mut rng = SplitMix64(0x6B2 + index as u64);
        let (width, height) = [(640, 400), (300, 200), (1, 1), (0, 0)].get(index.wrapping_sub(6)).copied().unwrap_or((1280, 720));
        let (mut harness, mut aim) = (Harness::sized(data, width, height, 1.0), Aim::default());
        if index == 2 {
            let grabs = [vec![down((322.0, BAR))], vec![go((340.0, BAR))], vec![up((340.0, BAR))], vec![down((719.0, BAR)), go((700.0, BAR))], vec![up((700.0, BAR))]];
            grabs.iter().for_each(|events| drawn(&mut harness, &mut aim, &mut log, events));
        }
        for _ in 0..300 {
            mutate(&mut rng, &mut harness);
            let mut events: Vec<Event> = (0..rng.below(4)).map(|_| event(&mut rng, &mut aim)).collect();
            if rng.below(4) == 0 {
                let target = spot(&mut rng, &mut aim);
                for _ in 0..=rng.below(2) {
                    events.extend([down(target), up(target)]);
                }
            }
            if rng.below(6) == 0 {
                let target = row([GAIN, PAN][rng.below(2)], rng.below(3));
                events.push(wheel(target.0, target.1, 0.0, rng.below(7) as f32 - 3.0, PLAIN));
            }
            drawn(&mut harness, &mut aim, &mut log, &events);
        }
    }
    let wanted = [("SetPlayStart", 20), ("ClickTrack", 10), ("ToggleMute", 5), ("ToggleSolo", 5), ("phase: Begin", 20)];
    for (needle, least) in wanted {
        assert!(log.matches(needle).count() >= least, "{needle}");
    }
    let seen = ["phase: Update", "phase: End", "phase: Cancel", "phase: Instant", "grab: New", "grab: Move", "grab: Start", "grab: End"];
    for needle in seen.into_iter().chain(["target: Track(", "SetGain", "SetPan", "RenameTrack"]) {
        assert!(log.contains(needle), "{needle}");
    }
}
