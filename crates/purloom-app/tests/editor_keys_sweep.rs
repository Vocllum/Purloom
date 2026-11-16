mod editor_common;
mod keys_common;
mod workbench_common;

use editor_common::*;
use keys_common::*;
use purloom_app::{AppAction as A, Applied};
use purloom_core::{
    open_project, save_atomic, ClipId, Command, History, LoopRange, Tick, MAX_TIME,
};
use purloom_core::{Project, Tempo, TempoMap};
use purloom_gfx::Point;
use purloom_ui::views::{
    ArrangementAction as Act, ContextTarget, ControlPhase, DragPhase, LoopGrab,
};
use workbench_common::Scratch;

struct Dice(SplitMix64);

impl Dice {
    fn below(&mut self, bound: usize) -> usize {
        self.0.below(bound)
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }

    fn real(&mut self, low: i64, span: usize) -> f64 {
        let odd = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0e30, -1.0e30];
        let plain = low as f64 + self.below(span * 4) as f64 / 4.0;
        if self.chance(12) {
            self.pick(&odd)
        } else {
            plain
        }
    }
}

fn random_project(dice: &mut Dice) -> Project {
    let (rate, frames) = (
        dice.pick(&[8_000, 44_100, 96_000]),
        1 + dice.below(400_000) as i64,
    );
    let count = if dice.chance(10) {
        0
    } else {
        1 + dice.below(4)
    };
    let (mut p, asset, tracks) = project(rate, frames, count);
    let tempo = Tempo::from_milli_bpm(10_000 + dice.below(989_000) as u32).unwrap();
    p.apply(Command::SetTempoMap {
        tempo_map: TempoMap::constant(tempo),
    })
    .unwrap();
    for _ in 0..if count == 0 { 0 } else { 2 + dice.below(20) } {
        let offset = dice.below(frames as usize) as i64;
        let length =
            1 + dice.below((frames - offset) as usize) as i64 / (1 + 50 * dice.below(2) as i64);
        let late = MAX_TIME - dice.below(4_000) as i64;
        let start = if dice.chance(8) {
            late
        } else {
            dice.below(30_000) as i64
        };
        let _ = p.add_clip(dice.pick(&tracks), asset, Tick(start), offset, length);
    }
    let start = Tick(dice.below(10_000) as i64);
    let range = LoopRange {
        start,
        end: Tick(start.0 + 1 + dice.below(10_000) as i64),
    };
    p.apply(Command::SetLoopRange(dice.chance(30).then_some(range)))
        .unwrap();
    p
}

#[rustfmt::skip]
const DRAGS: [DragPhase; 4] = [
    DragPhase::Begin, DragPhase::Update, DragPhase::End, DragPhase::Cancel,
];
#[rustfmt::skip]
const HOLDS: [ControlPhase; 4] = [
    ControlPhase::Begin, ControlPhase::Update, ControlPhase::End, ControlPhase::Cancel,
];
#[rustfmt::skip]
const GRABS: [LoopGrab; 4] = [LoopGrab::New, LoopGrab::Move, LoopGrab::Start, LoopGrab::End];

#[rustfmt::skip]
const KEYS: [A; 22] = [
    A::Undo, A::Redo, A::SelectAll, A::Escape, A::SelectTrackAbove, A::SelectTrackBelow,
    A::SelectClipPrev { extend: false }, A::SelectClipPrev { extend: true },
    A::SelectClipNext { extend: false }, A::SelectClipNext { extend: true },
    A::DeleteSelection, A::DuplicateSelection, A::SplitAtPlayStart, A::AddAudioTrack,
    A::NudgeLeft { fine: false }, A::NudgeLeft { fine: true },
    A::NudgeRight { fine: false }, A::NudgeRight { fine: true },
    A::MoveTrackUp, A::MoveTrackDown, A::ToggleLoop, A::ToggleSnap,
];

#[derive(Debug)]
enum Step {
    Arr(Act),
    App(A),
}

fn phases<T: Copy>(
    dice: &mut Dice,
    [begin, update, end, cancel]: [T; 4],
    make: impl Fn(T) -> Act,
) -> Vec<Step> {
    if dice.chance(25) {
        return vec![Step::Arr(make(dice.pick(&[begin, update, end, cancel])))];
    }
    let middle = (0..dice.below(3)).map(|_| update);
    let last = dice.pick(&[end, end, cancel]);
    [begin]
        .into_iter()
        .chain(middle)
        .chain([last])
        .map(|p| Step::Arr(make(p)))
        .collect()
}

fn random_steps(dice: &mut Dice, rig: &Rig, gone: &[ClipId]) -> Vec<Step> {
    let live: Vec<ClipId> = rig.project.clips().keys().copied().collect();
    let clip = match dice.below(10) {
        0 => ClipId(1 + dice.below(400) as u64),
        1 if !gone.is_empty() => dice.pick(gone),
        _ if !live.is_empty() => dice.pick(&live),
        _ => ClipId(7),
    };
    let rows = rig.project.tracks().len();
    let (row, m) = (
        dice.below(rows + 3),
        mods(
            dice.chance(50),
            dice.chance(30),
            dice.chance(30),
            dice.chance(30),
        ),
    );
    let ticks = (dice.real(-100, 40_000), dice.real(-100, 40_000));
    if dice.chance(45) {
        let select = match dice.below(4) {
            0 => Step::Arr(click(clip, m)),
            1 => Step::Arr(marquee((0.0, 40_000.0), (0, rows), NONE)),
            2 => Step::App(A::SelectAll),
            _ => Step::Arr(click_track(row, m)),
        };
        let keys = (0..1 + dice.below(3)).map(|_| Step::App(dice.pick(&KEYS)));
        return std::iter::once(select).chain(keys).collect();
    }
    let value = dice.real(-3, 12) as f32;
    let (gain_, grab) = (dice.chance(50), dice.pick(&GRABS));
    let other = [
        Act::RenameTrack { track: row },
        Act::ToggleMute { track: row },
        solo(row, m),
        Act::SetPlayStart { tick: ticks.0 },
    ];
    let menu = Act::ContextMenu {
        target: dice.pick(&[ContextTarget::Clip(clip.0), ContextTarget::Track(row)]),
        at: Point::default(),
    };
    match dice.below(14) {
        0 => vec![Step::Arr(empty(m))],
        1 => phases(dice, DRAGS, |p| drag(clip, p, (ticks.0, 1), m)),
        2 => phases(dice, DRAGS, |p| {
            trim(clip, purloom_ui::views::ClipEdge::End, p, ticks.0, m)
        }),
        3..=5 => phases(dice, DRAGS, |p| pull(grab, p, ticks, m)),
        6 | 7 => phases(dice, HOLDS, |p| {
            if gain_ {
                gain(row, value, p)
            } else {
                pan(row, value, p)
            }
        }),
        8 => vec![Step::Arr(gain(row, value, ControlPhase::Instant))],
        9 => vec![Step::Arr(menu)],
        11 => vec![Step::Arr(dice.pick(&other))],
        _ => vec![Step::App(dice.pick(&KEYS))],
    }
}

fn run(rig: &mut Rig, step: &Step) -> Applied {
    match step {
        Step::Arr(action) => rig.act(*action),
        Step::App(action) => rig.perform(*action),
    }
}

fn run_seed(seed: u64) -> (usize, usize) {
    let mut dice = Dice(SplitMix64(seed));
    let mut rig = Rig::new(random_project(&mut dice));
    let (scratch, mut gone, mut counts) = (Scratch::new("keys-sweep"), Vec::new(), (0, 0));
    std::fs::create_dir_all(scratch.path()).unwrap();
    let file = scratch.path().join("project.purloom");
    for round in 0..100 {
        let ctx = &mut rig.ctx;
        (ctx.viewport.left, ctx.width_px) = (dice.real(-100, 50_000), dice.real(-5, 2_000));
        ctx.viewport.scale = 10f64.powf(dice.below(30) as f64 / 5.0 - 3.0);
        (ctx.grid.adaptive, ctx.mac) = (dice.chance(50), dice.chance(50));
        ctx.grid.step = dice.pick(&[-5, 0, 1, 15, 960, i64::MAX, i64::MIN]);
        (rig.editor.snap.enabled, rig.editor.snap.to_edges) = (dice.chance(80), dice.chance(50));
        if let Some(id) = rig
            .project
            .clips()
            .keys()
            .next()
            .copied()
            .filter(|_| dice.chance(3))
        {
            rig.project.remove_clip(id).unwrap();
            rig.history = History::new();
            rig.act(Act::ScrollRows { top_px: 0.0 });
            gone.push(id);
        }
        for step in random_steps(&mut dice, &rig, &gone) {
            let (before, steps) = (rig.project.snapshot(), rig.undo_len());
            let applied = run(&mut rig, &step);
            let note = format!("seed {seed} round {round} {step:?}");
            let ok = |condition: bool| assert!(condition, "{note}");
            let delta = rig.undo_len() as i64 - steps as i64;
            ok((-1..=1).contains(&delta) && (delta < 1 || applied.changed));
            ok(!applied.changed || rig.project != before);
            ok(applied.changed || (rig.project == before && delta == 0));
            let ends = matches!(
                step,
                Step::Arr(Act::Loop {
                    phase: DragPhase::End,
                    ..
                })
            );
            ok(!ends || applied.message.is_none());
            ok(applied
                .message
                .as_deref()
                .is_none_or(|m| !m.is_empty() && !m.contains('\n')));
            rig.project.check_index().unwrap();
            let (clips, rows, picked) = (
                rig.project.clips(),
                rig.project.tracks(),
                rig.editor.selection(),
            );
            ok(picked.clips.iter().all(|id| clips.contains_key(id)));
            ok(picked
                .tracks
                .iter()
                .all(|id| rows.iter().any(|t| t.id == *id)));
            if applied.changed {
                counts = (
                    counts.0 + 1,
                    counts.1 + usize::from(matches!(step, Step::App(_))),
                );
                let after = rig.project.snapshot();
                save_atomic(&rig.project, &file).unwrap();
                ok(open_project(&file).unwrap().project == after);
            }
        }
    }
    rig.perform(A::Escape);
    assert!(rig.undo().message.is_none(), "seed {seed}");
    counts
}

#[test]
fn seeded_hostile_streams_of_pointer_and_key_actions_keep_every_invariant() {
    let mut totals = (0, 0);
    for seed in 0..24_u64 {
        let (commits, keyed) = run_seed(0x4B45_5900_0000 + seed);
        totals = (totals.0 + commits, totals.1 + keyed);
    }
    assert!(totals.0 >= 400 && totals.1 >= 250, "{totals:?}");
}
