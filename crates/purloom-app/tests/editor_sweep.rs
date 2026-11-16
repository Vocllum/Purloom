mod editor_common;
mod workbench_common;

use editor_common::{click, drag, empty, marquee, mods, trim, Rig, SplitMix64};
use purloom_app::ViewContext;
use purloom_core::{open_project, save_atomic, ClipId, Command, History, Project};
use purloom_core::{Tempo, TempoMap, Tick, MAX_TIME};
use purloom_ui::views::{ArrangementAction as Act, ClipEdge, DragPhase, Ghost};
use purloom_ui::Modifiers;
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
        let special = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0e30];
        if self.chance(15) {
            self.pick(&special)
        } else {
            low as f64 + self.below(span * 4) as f64 / 4.0
        }
    }

    fn mods(&mut self) -> Modifiers {
        let bits = self.below(16);
        mods(bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0)
    }

    fn tempo(&mut self) -> Tempo {
        Tempo::from_milli_bpm(10_000 + self.below(989_000) as u32).unwrap()
    }
}

fn random_project(dice: &mut Dice) -> Project {
    let (mut p, mut at, mut changes) = (Project::new(), 0, Vec::new());
    let initial = dice.tempo();
    for _ in 0..dice.below(4) {
        at += 1 + dice.below(8_000) as i64;
        changes.push((Tick(at), dice.tempo()));
    }
    let tempo_map = TempoMap::new(initial, &changes).unwrap();
    p.apply(Command::SetTempoMap { tempo_map }).unwrap();
    let tracks: Vec<_> = (0..1 + dice.below(4))
        .map(|n| p.add_track(format!("T{n}")).unwrap())
        .collect();
    let frames = 1 + dice.below(2_000_000) as i64;
    let assets: Vec<_> = (0..2)
        .map(|n| {
            let rate = dice.pick(&[8_000, 44_100, 96_000, 192_000]);
            let path = format!("media/{n}.wav");
            p.add_asset(path, "0".repeat(64), 1, rate, frames).unwrap()
        })
        .collect();
    for _ in 0..2 + dice.below(24) {
        let asset = dice.pick(&assets);
        let offset = dice.below(frames as usize) as i64;
        let length = 1 + dice.below((frames - offset) as usize) as i64;
        let mut start = dice.below(40_000) as i64;
        if dice.chance(10) {
            start = MAX_TIME - dice.below(6_000) as i64;
        }
        let track = dice.pick(&tracks);
        let _ = p.add_clip(track, asset, Tick(start), offset, length);
    }
    p
}

fn randomize(dice: &mut Dice, ctx: &mut ViewContext) {
    ctx.viewport.left = dice.real(-100, 50_000);
    ctx.viewport.scale = 10f64.powf(dice.below(30) as f64 / 5.0 - 3.0);
    if dice.chance(30) {
        ctx.viewport.scale = dice.real(-2, 8);
    }
    ctx.width_px = dice.real(-5, 2_000);
    ctx.grid.adaptive = dice.chance(50);
    ctx.grid.step = dice.pick(&[-5, 0, 1, 15, 960, i64::MAX, i64::MIN]);
    ctx.mac = dice.chance(50);
}

fn gesture(dice: &mut Dice, clip: ClipId) -> Vec<Act> {
    let ticks = dice.real(-3_000, 40_000);
    let rows = dice.pick(&[i32::MIN, i32::MAX, -1, 0, 1, 2]);
    let (edge, modifiers) = (dice.pick(&[ClipEdge::Start, ClipEdge::End]), dice.mods());
    let trimming = dice.chance(40);
    let phase = |phase| match trimming {
        true => trim(clip, edge, phase, ticks, modifiers),
        false => drag(clip, phase, (ticks, rows), modifiers),
    };
    let last = dice.pick(&[DragPhase::End, DragPhase::End, DragPhase::Cancel]);
    let mut actions = vec![phase(DragPhase::Begin)];
    actions.extend((0..dice.below(3)).map(|_| phase(DragPhase::Update)));
    actions.push(phase(last));
    actions
}

fn random_actions(dice: &mut Dice, rig: &Rig, gone: &[ClipId]) -> Vec<Act> {
    let ids: Vec<ClipId> = rig.project.clips().keys().copied().collect();
    let clip = match dice.below(10) {
        0 => ClipId(1 + dice.below(400) as u64),
        1 if !gone.is_empty() => dice.pick(gone),
        _ if !ids.is_empty() => dice.pick(&ids),
        _ => ClipId(7),
    };
    let (modifiers, rows) = (dice.mods(), (dice.below(7), dice.below(7)));
    let ticks = (dice.real(-100, 40_000), dice.real(-100, 40_000));
    match dice.below(10) {
        0 | 1 => vec![click(clip, modifiers)],
        2 => vec![empty(modifiers)],
        3 => vec![marquee(ticks, rows, modifiers)],
        4..=7 => gesture(dice, clip),
        8 => vec![Act::ScrollRows { top_px: 5.0 }],
        _ => {
            let phase = dice.pick(&[DragPhase::Update, DragPhase::End, DragPhase::Cancel]);
            vec![drag(clip, phase, (ticks.0, 1), modifiers)]
        }
    }
}

fn matches_preview(rig: &Rig, moving: &[u64], free: u64, action: Act, ghosts: &[Ghost]) {
    let tail = rig.project.clips().range(ClipId(free)..);
    let ids = match action {
        Act::Trim { clip, .. } => vec![clip],
        _ if ghosts.iter().any(|ghost| ghost.copy) => tail.map(|(id, _)| id.0).collect(),
        _ => moving.to_vec(),
    };
    assert_eq!(ids.len(), ghosts.len());
    for (id, ghost) in ids.into_iter().zip(ghosts) {
        assert_eq!(rig.place(ClipId(id)), (ghost.track, ghost.start, ghost.end));
    }
}

fn run_seed(seed: u64) -> (usize, usize) {
    let mut dice = Dice(SplitMix64(seed));
    let mut rig = Rig::new(random_project(&mut dice));
    let (scratch, mut gone, mut counts) = (Scratch::new("editor-sweep"), Vec::new(), (0, 0));
    std::fs::create_dir_all(scratch.path()).unwrap();
    let file = scratch.path().join("project.purloom");
    for step in 0..120 {
        randomize(&mut dice, &mut rig.ctx);
        rig.editor.snap.enabled = dice.chance(80);
        rig.editor.snap.to_edges = dice.chance(50);
        let first = rig.project.clips().keys().next().copied();
        if let Some(id) = first.filter(|_| dice.chance(4)) {
            rig.project.remove_clip(id).unwrap();
            rig.history = History::new();
            gone.push(id);
        }
        if dice.chance(5) {
            rig.editor.set_play_start(dice.real(-5, 90_000));
        }
        for action in random_actions(&mut dice, &rig, &gone) {
            let (before, steps, ghosts) =
                (rig.project.snapshot(), rig.undo_len(), rig.view().ghosts);
            let (moving, free) = (rig.selected(), rig.project.next_id());
            let applied = rig.act(action);
            let note = format!("seed {seed} step {step} {action:?}");
            for ghost in rig.view().ghosts {
                let rows = rig.project.tracks().len();
                assert!(
                    ghost.track < rows && 0 <= ghost.start && ghost.start < ghost.end,
                    "{note}"
                );
                assert!(ghost.end <= MAX_TIME, "{note}");
            }
            let ok = |condition: bool| assert!(condition, "{note}");
            let hint_only = applied
                .message
                .as_deref()
                .is_none_or(|text| text.starts_with("Clips overlap on "));
            ok(rig.undo_len() - steps == usize::from(applied.changed) && hint_only);
            if !applied.changed {
                ok(rig.project == before);
                continue;
            }
            rig.project.check_index().unwrap();
            matches_preview(&rig, &moving, free, action, &ghosts);
            counts.0 += 1;
            counts.1 += usize::from(ghosts.iter().any(|ghost| ghost.copy));
            let after = rig.project.snapshot();
            save_atomic(&rig.project, &file).unwrap();
            ok(open_project(&file).unwrap().project == after);
            ok(rig.undo().changed && rig.project.clips() == before.clips());
            ok(rig.undo_len() == steps && rig.redo().changed && rig.project == after);
        }
        let exists = |id: &u64| rig.project.clips().contains_key(&ClipId(*id));
        assert!(rig.selected().iter().all(exists), "seed {seed} step {step}");
        if dice.chance(10) && rig.undo().changed {
            rig.project.check_index().unwrap();
            assert!(rig.redo().changed);
        }
    }
    counts
}

#[test]
fn seeded_hostile_action_streams_never_panic_and_every_commit_survives_round_trips() {
    let mut totals = (0, 0);
    for seed in 0..24_u64 {
        let (commits, copies) = run_seed(0x5EED_0000_0000 + seed);
        totals = (totals.0 + commits, totals.1 + copies);
    }
    assert!(totals.0 >= 500 && totals.1 >= 100, "{totals:?}");
}
