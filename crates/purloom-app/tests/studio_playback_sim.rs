mod editor_common;
mod playback_sim;
mod studio_port;
mod workbench_common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use editor_common as ec;
use playback_sim::sim::Sim;
use playback_sim::{range, Scene, SimPlayback, MS};
use purloom_app::studio::{Services, Studio, StudioEvent};
use purloom_app::PlaybackPort;
use purloom_app::{write_sample_project, AppAction as A, Applied, LiveConfig, LivePlayback};
use purloom_app::{PlaybackState, PlaybackStatus};
use purloom_core::{ChangeSet, ClipId, Command, LoopRange, Project, Tick};
use purloom_engine::ManualClock;
use purloom_ui::views::{ArrangementAction as Act, ClipEdge, ControlPhase, DragPhase, LoopGrab};
use studio_port::{attached, ctx, key, Call};
use workbench_common::PATIENCE;

const RATE: u32 = 48_000;
const SEEDS: [u64; 8] = [1, 7, 42, 99, 2_024, 31_337, 1_000_003, 0xDEAD_BEEF];
const STATES: [PlaybackState; 7] = [
    PlaybackState::Unavailable,
    PlaybackState::Starting,
    PlaybackState::Running,
    PlaybackState::Rebuilding,
    PlaybackState::Silent,
    PlaybackState::Faulted,
    PlaybackState::Failed,
];
const KEYS: [A; 25] = [
    A::Undo,
    A::Redo,
    A::SelectAll,
    A::Escape,
    A::SelectClipPrev { extend: false },
    A::SelectClipNext { extend: true },
    A::SelectTrackAbove,
    A::SelectTrackBelow,
    A::DeleteSelection,
    A::DuplicateSelection,
    A::SplitAtPlayStart,
    A::NudgeLeft { fine: false },
    A::NudgeRight { fine: true },
    A::AddAudioTrack,
    A::MoveTrackUp,
    A::MoveTrackDown,
    A::PlayStop,
    A::PlayStop,
    A::StopOrHome,
    A::StopOrHome,
    A::ToggleLoop,
    A::ToggleLoop,
    A::ToggleSnap,
    A::ZoomIn,
    A::OpenProject,
];

#[derive(Clone)]
struct Shared {
    live: Rc<RefCell<LivePlayback>>,
    changes: Rc<Cell<usize>>,
}

impl PlaybackPort for Shared {
    fn play_from(&mut self, tick: Tick) {
        self.live.borrow_mut().play_from(tick);
    }

    fn stop(&mut self) -> Tick {
        self.live.borrow_mut().stop()
    }

    fn seek(&mut self, tick: Tick) {
        self.live.borrow_mut().seek(tick);
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.live.borrow_mut().set_loop(range);
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        self.changes.set(self.changes.get() + 1);
        self.live.borrow_mut().project_changed(project, changes);
    }

    fn poll(&mut self) {
        self.live.borrow_mut().poll();
    }

    fn status(&mut self) -> PlaybackStatus {
        self.live.borrow_mut().status()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        self.live.borrow_mut().take_peaks()
    }

    fn restart(&mut self) {
        self.live.borrow_mut().restart();
    }

    fn restart_pending(&self) -> bool {
        self.live.borrow().restart_pending()
    }
}

struct Rig {
    studio: Studio,
    shared: Shared,
    sim: Sim,
    clock: Arc<ManualClock>,
    now: f64,
}

impl Rig {
    fn new(scene: &Scene) -> Self {
        let mut rig = Self::start(scene, |_| {});
        rig.settle();
        rig
    }

    fn start(scene: &Scene, configure: impl FnOnce(&mut LiveConfig)) -> Self {
        let mut studio = Studio::open_folder(&scene.dir, Services::headless()).unwrap();
        let project = studio.project().snapshot();
        let SimPlayback {
            live, clock, sim, ..
        } = SimPlayback::with(RATE, &project, scene, configure);
        let live = Rc::new(RefCell::new(live));
        let shared = Shared {
            live,
            changes: Rc::default(),
        };
        studio.attach_playback(Box::new(shared.clone()));
        Self {
            studio,
            shared,
            sim,
            clock,
            now: 0.0,
        }
    }

    fn poll(&mut self) -> PlaybackStatus {
        self.now += 0.125;
        self.studio.poll(self.now);
        self.studio.audio().cloned().unwrap()
    }

    fn until(&mut self, what: &str, done: impl Fn(&PlaybackStatus) -> bool) -> PlaybackStatus {
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            let status = self.poll();
            if done(&status) {
                return status;
            }
            thread::yield_now();
        }
        panic!("gave up waiting until {what}");
    }

    fn wait_swaps(&mut self, swaps: u64) {
        let live = Rc::clone(&self.shared.live);
        let swapped = move |_: &PlaybackStatus| live.borrow().stats().counters.swaps >= swaps;
        self.until("swapped", swapped);
    }

    fn settle(&mut self) -> PlaybackStatus {
        self.clock.advance(60 * MS);
        self.until("compiled", |s| {
            !s.compiling && s.state == PlaybackState::Running
        });
        self.sim.render(512);
        self.until("swapped", |s| !s.compiling)
    }

    fn counts(&self) -> (u64, u64) {
        let stats = self.shared.live.borrow().stats();
        (stats.requests, stats.counters.swaps)
    }
}

fn sample(name: &str) -> Scene {
    let scene = Scene::new(name);
    write_sample_project(&scene.dir).unwrap();
    scene
}

#[test]
fn play_and_stop_move_the_playhead_by_the_tick_math_and_the_play_start_follows_the_stop() {
    let scene = sample("studio-sim-transport");
    let mut rig = Rig::new(&scene);
    assert_eq!(key(&mut rig.studio, A::PlayStop), Applied::default());
    rig.sim.render(30_000);
    let status = rig.poll();
    assert_eq!((status.playing, status.position), (true, Tick(1_000)));
    rig.sim.render(15_000);
    assert_eq!(rig.poll().position, Tick(1_500));
    key(&mut rig.studio, A::PlayStop);
    assert_eq!(rig.studio.editor().play_start(), Tick(1_500));
    rig.sim.render(2_000);
    assert!(!rig.poll().playing);
    key(&mut rig.studio, A::PlayStop);
    rig.sim.render(3_000);
    let again = rig.poll();
    assert!(
        again.playing && (1_500..1_700).contains(&again.position.0),
        "{again:?}"
    );
    key(&mut rig.studio, A::StopOrHome);
    rig.sim.render(2_000);
    assert!(!rig.poll().playing);
    key(&mut rig.studio, A::StopOrHome);
    assert_eq!(rig.studio.editor().play_start(), Tick(0));
    assert_eq!(
        rig.until("home", |s| s.position == Tick(0)).position,
        Tick(0)
    );
    let events = rig.studio.take_events();
    let states = events
        .iter()
        .filter(|e| matches!(e, StudioEvent::AudioState(_)));
    assert_eq!(
        states.last(),
        Some(&StudioEvent::AudioState(PlaybackState::Running))
    );
    assert!(
        events
            .iter()
            .all(|e| !matches!(e, StudioEvent::Notice { .. })),
        "{events:?}"
    );
}

#[test]
fn an_edit_while_playing_makes_one_swap_after_the_throttle_and_undo_makes_another() {
    let scene = sample("studio-sim-edit");
    let mut rig = Rig::new(&scene);
    key(&mut rig.studio, A::PlayStop);
    rig.sim.render(512);
    let (id, first) = rig
        .studio
        .project()
        .clips()
        .iter()
        .map(|(i, c)| (*i, *c))
        .next()
        .unwrap();
    let moved = |by: i64| Command::MoveClip {
        id,
        track: first.track,
        start: Tick(first.start.0 + by),
    };
    let (requests, swaps) = rig.counts();
    assert!(rig.studio.commit(moved(960)).changed);
    rig.settle();
    assert_eq!(rig.counts(), (requests + 1, swaps + 1));
    assert!(rig.studio.commit(moved(1_920)).changed);
    let after_second = rig.studio.project().snapshot();
    assert!(rig.studio.commit(moved(2_880)).changed);
    assert_eq!(rig.counts().0, requests + 2);
    rig.wait_swaps(swaps + 2);
    assert!(rig.poll().compiling);
    assert_eq!(rig.counts(), (requests + 2, swaps + 2));
    rig.clock.advance(50 * MS);
    rig.settle();
    assert_eq!(rig.counts(), (requests + 3, swaps + 3));
    assert!(rig.studio.undo().changed);
    assert_eq!(rig.studio.project(), &after_second);
    rig.settle();
    assert_eq!(rig.counts(), (requests + 4, swaps + 4));
    assert!(rig.poll().playing);
}

#[test]
fn a_loop_wraps_the_playhead_in_the_hand_computed_tick() {
    let scene = sample("studio-sim-loop");
    let mut rig = Rig::new(&scene);
    rig.studio
        .commit(Command::SetLoopRange(Some(range(960, 1_920))));
    key(&mut rig.studio, A::ToggleLoop);
    rig.studio.set_play_start(1_500.0);
    rig.settle();
    key(&mut rig.studio, A::PlayStop);
    rig.sim.render(15_000);
    assert_eq!(rig.poll().position, Tick(1_040));
    key(&mut rig.studio, A::ToggleLoop);
    rig.sim.render(30_000);
    assert!(rig.poll().position.0 > 1_920);
}

#[test]
fn two_presses_before_the_next_callback_play_and_stop() {
    let scene = sample("studio-sim-double");
    let mut rig = Rig::new(&scene);
    key(&mut rig.studio, A::PlayStop);
    key(&mut rig.studio, A::PlayStop);
    rig.sim.render(30_000);
    assert!(!rig.poll().playing);
    assert_eq!(rig.studio.editor().play_start(), Tick(0));
}

#[test]
fn a_press_before_the_stream_opens_is_cancelled_by_the_next_press() {
    let scene = sample("studio-sim-held");
    let mut rig = Rig::start(&scene, |config| {
        let mut device = std::mem::replace(&mut config.backend, Box::new(|| Err(String::new())));
        let mut first = true;
        config.backend = Box::new(move || {
            if std::mem::take(&mut first) {
                Err("no device".to_owned())
            } else {
                device()
            }
        });
    });
    key(&mut rig.studio, A::PlayStop);
    key(&mut rig.studio, A::PlayStop);
    assert_eq!(rig.poll().state, PlaybackState::Unavailable);
    rig.clock.advance(1_000 * MS);
    rig.studio.restart_audio();
    rig.settle();
    rig.sim.render(30_000);
    assert!(!rig.poll().playing);
    assert_eq!(rig.studio.editor().play_start(), Tick(0));
}

type Dice = ec::SplitMix64;

fn random_act(dice: &mut Dice, project: &Project) -> Act {
    let ids: Vec<ClipId> = project.clips().keys().copied().collect();
    let clip = if ids.is_empty() || dice.below(10) == 0 {
        ClipId(1 + dice.below(40) as u64)
    } else {
        ids[dice.below(ids.len())]
    };
    let tick = dice.below(40_000) as f64 - 100.0;
    let phase = [
        DragPhase::Begin,
        DragPhase::Update,
        DragPhase::End,
        DragPhase::Cancel,
    ][dice.below(4)];
    let control = [
        ControlPhase::Begin,
        ControlPhase::Update,
        ControlPhase::End,
        ControlPhase::Cancel,
    ][dice.below(4)];
    let grab = [
        LoopGrab::New,
        LoopGrab::Move,
        LoopGrab::Start,
        LoopGrab::End,
    ][dice.below(4)];
    let edge = [ClipEdge::Start, ClipEdge::End][dice.below(2)];
    let track = dice.below(5);
    match dice.below(11) {
        0 | 1 => ec::click(clip, ec::NONE),
        2 => ec::empty(ec::NONE),
        3 | 4 => ec::drag(clip, phase, (tick, dice.below(3) as i32 - 1), ec::NONE),
        5 => ec::trim(clip, edge, phase, tick, ec::NONE),
        6 => Act::Loop {
            grab,
            phase,
            from_tick: tick.abs(),
            to_tick: tick.abs() + 960.0,
            modifiers: ec::NONE,
        },
        7 => Act::SetPlayStart { tick },
        8 => Act::SetGain {
            track,
            gain: dice.below(41) as f32 / 10.0,
            phase: control,
        },
        9 => Act::RenameTrack { track },
        _ => Act::ScrollTimeline { left_ticks: tick },
    }
}

fn gesture(dice: &mut Dice, project: &Project) -> Vec<Act> {
    let ids: Vec<ClipId> = project.clips().keys().copied().collect();
    if ids.is_empty() {
        return vec![random_act(dice, project)];
    }
    let clip = ids[dice.below(ids.len())];
    let at = project.clips()[&clip].start.0 as f64;
    let (track, tick, rows) = (
        dice.below(3),
        at + dice.below(900) as f64,
        dice.below(2) as i32,
    );
    let last = if dice.below(8) == 0 {
        DragPhase::Cancel
    } else {
        DragPhase::End
    };
    let phases = [DragPhase::Begin, DragPhase::Update, last];
    let controls = [ControlPhase::Begin, ControlPhase::Update, ControlPhase::End];
    let acts = match dice.below(4) {
        0 => phases.map(|phase| ec::drag(clip, phase, (tick - at, rows), ec::NONE)),
        1 => phases.map(|phase| ec::trim(clip, ClipEdge::End, phase, tick, ec::NONE)),
        2 => phases.map(|phase| Act::Loop {
            grab: LoopGrab::New,
            phase,
            from_tick: at,
            to_tick: tick + 960.0,
            modifiers: ec::NONE,
        }),
        _ => controls.map(|phase| Act::SetGain {
            track,
            gain: 0.5 + (at / 8_000.0) as f32,
            phase,
        }),
    };
    acts.to_vec()
}

fn stream(
    seed: u64,
    studio: &mut Studio,
    mut clock: impl FnMut(&mut Studio, &mut Dice, f64),
    mut after: impl FnMut(&Studio, bool),
) -> usize {
    let (mut dice, ctx, mut changed, mut now) = (ec::SplitMix64(seed), ctx(), 0, 0.0);
    let mut run = |studio: &Studio, applied: Applied| {
        changed += usize::from(applied.changed);
        after(studio, applied.changed);
    };
    for _ in 0..150 {
        match dice.below(10) {
            0..=2 => {
                for act in gesture(&mut dice, studio.project()) {
                    let applied = studio.apply(act, ctx);
                    run(studio, applied);
                }
            }
            3 => {
                let act = random_act(&mut dice, studio.project());
                let applied = studio.apply(act, ctx);
                run(studio, applied);
            }
            4..=6 => {
                let applied = studio.perform(KEYS[dice.below(KEYS.len())], ctx);
                run(studio, applied);
            }
            _ => {
                now += [0.01, 0.05, 0.1, 0.3][dice.below(4)];
                clock(studio, &mut dice, now);
                run(studio, Applied::default());
            }
        }
    }
    changed
}

fn slot(call: &Call) -> Option<usize> {
    match call {
        Call::Play(_) => Some(0),
        Call::Stop => Some(1),
        Call::Seek(_) => Some(2),
        Call::Loop(Some(_)) => Some(3),
        Call::Loop(None) => Some(4),
        Call::Changed(_) => Some(5),
        _ => None,
    }
}

#[test]
fn a_seeded_stream_keeps_the_calls_legal_and_the_hook_exact_against_a_recording_port() {
    let mut seen = [0_usize; 6];
    for seed in SEEDS {
        let (mut studio, handle) = attached();
        let (mut last_loop, mut changes) = (Some(None), 0);
        let mut mirror = studio.project().snapshot();
        let flip = handle.clone();
        let clock = |studio: &mut Studio, dice: &mut Dice, now: f64| {
            let polled = studio.poll(now);
            let status = studio.audio().unwrap();
            let wants = match status.state {
                PlaybackState::Starting | PlaybackState::Rebuilding => true,
                PlaybackState::Running
                | PlaybackState::Silent
                | PlaybackState::Faulted
                | PlaybackState::Unavailable
                | PlaybackState::Failed => status.playing || status.compiling,
            };
            assert_eq!(polled.wants_frame, wants, "seed {seed}");
            assert!(polled.wake_at.is_none_or(|at| at > now));
            assert!(!wants || polled.wake_at.is_some());
            flip.edit(|status| {
                status.state = STATES[dice.below(STATES.len())];
                status.compiling = dice.below(3) == 0;
                status.playing ^= dice.below(4) == 0;
                status.notices = (0..dice.below(12)).map(|n| n.to_string()).collect();
            });
        };
        let after = |studio: &Studio, changed: bool| {
            let calls = handle.take();
            let sent: Vec<&Call> = calls
                .iter()
                .filter(|c| matches!(c, Call::Changed(_)))
                .collect();
            assert_eq!(sent.len(), usize::from(changed));
            changes += sent.len();
            if changed {
                assert_eq!(sent[0], &Call::Changed(studio.project().snapshot()));
                mirror = studio.project().snapshot();
            }
            assert_eq!(studio.project(), &mirror, "seed {seed}");
            for (at, call) in calls.iter().enumerate() {
                if let Some(index) = slot(call) {
                    seen[index] += 1;
                }
                match call {
                    Call::Play(_) | Call::Stop => {
                        assert_eq!(
                            calls.get(at.wrapping_sub(1)),
                            Some(&Call::Poll),
                            "{calls:?}"
                        );
                    }
                    Call::Loop(range) => {
                        assert_ne!(last_loop, Some(*range), "{calls:?}");
                        last_loop = Some(*range);
                    }
                    _ => {}
                }
            }
            let editor = studio.editor();
            let wanted = editor.loop_enabled().then(|| studio.project().loop_range());
            assert_eq!(last_loop, Some(wanted.flatten()), "seed {seed}");
        };
        let changed = stream(seed, &mut studio, clock, after);
        assert_eq!(changes, changed, "seed {seed}");
        assert_eq!(studio.edits() as usize, changed, "seed {seed}");
    }
    assert!(seen.iter().all(|count| *count > 0), "{seen:?}");
}

#[test]
fn a_seeded_stream_against_the_simulated_device_never_panics_and_hands_over_each_change_once() {
    let scene = sample("studio-sim-stream");
    for seed in SEEDS {
        let mut rig = Rig::new(&scene);
        let before = rig.shared.changes.get();
        let (sim, clock, shared) = (rig.sim.clone(), Arc::clone(&rig.clock), rig.shared.clone());
        let mut seen = before;
        let step = |studio: &mut Studio, dice: &mut Dice, now: f64| {
            sim.render(dice.below(6_000));
            clock.advance(dice.below(80) as u64 * MS);
            studio.poll(now);
        };
        let after = |_: &Studio, changed: bool| {
            seen += usize::from(changed);
            assert_eq!(shared.changes.get(), seen);
        };
        let changed = stream(seed, &mut rig.studio, step, after);
        assert_eq!(rig.shared.changes.get(), before + changed, "seed {seed}");
        let status = rig.settle();
        assert_eq!(status.state, PlaybackState::Running, "seed {seed}");
        assert_eq!(rig.studio.edits() as usize, changed);
    }
}
