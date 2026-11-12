#[path = "common/frozen.rs"]
mod frozen;
#[path = "common/gen.rs"]
mod gen;
#[path = "common/naive.rs"]
mod naive;
#[path = "common/oracle.rs"]
mod oracle;

use frozen::Frozen;
use gen::{
    asset_id, clip_id, device_id, fixture, random_command, random_key, random_mix,
    random_param_value, random_start, removable_track_id, track_id, SplitMix64,
};
use naive::Model;
use oracle::Oracle;
use purloom_core::{Command, Error, History, Project};

#[derive(Debug, Default)]
struct Tally {
    commands: usize,
    rejected: usize,
    undone: usize,
    redone: usize,
    saves: usize,
    groups: usize,
    restarts: usize,
    group_rejections: usize,
    sabotage: usize,
    wild: usize,
    injection_rejected: usize,
}

struct Plan {
    name: &'static str,
    seed: u64,
    tracks: usize,
    limit: usize,
    steps: usize,
}

fn near(project: &Project, random: &mut SplitMix64, previous: Option<&Command>) -> Command {
    match previous {
        Some(Command::MoveClip { id, .. }) if random.choose(10) < 8 => Command::MoveClip {
            id: *id,
            track: track_id(project, random),
            start: random_start(random),
        },
        Some(Command::SetTrackMix { id, .. }) if random.choose(10) < 8 => Command::SetTrackMix {
            id: *id,
            mix: random_mix(random),
        },
        Some(Command::SetDeviceParam { id, key, .. }) if random.choose(10) < 8 => {
            Command::SetDeviceParam {
                id: *id,
                key: if random.choose(3) == 0 {
                    random_key(random)
                } else {
                    key.clone()
                },
                value: random_param_value(random),
            }
        }
        _ => random_command(project, random, 0),
    }
}

fn run_starter(project: &Project, random: &mut SplitMix64) -> Command {
    match random.choose(3) {
        0 => Command::MoveClip {
            id: clip_id(project, random),
            track: track_id(project, random),
            start: random_start(random),
        },
        1 => Command::SetTrackMix {
            id: track_id(project, random),
            mix: random_mix(random),
        },
        _ => Command::SetDeviceParam {
            id: device_id(project, random),
            key: random_key(random),
            value: random_param_value(random),
        },
    }
}

fn wild_injection(project: &Project, random: &mut SplitMix64) -> Command {
    match random.choose(8) {
        0..=1 => Command::RemoveClip {
            id: clip_id(project, random),
        },
        2 => Command::RemoveTrack {
            id: removable_track_id(project, random),
        },
        3 => Command::RemoveDevice {
            id: device_id(project, random),
        },
        4 => Command::RemoveAsset {
            id: asset_id(project, random),
        },
        _ => random_command(project, random, 0),
    }
}

fn inject(
    project: &mut Project,
    oracle: &mut Oracle,
    command: Command,
    tally: &mut Tally,
    context: &str,
) {
    let applied = project.apply(command.clone()).is_ok();
    assert_eq!(
        applied,
        oracle.inject(&command),
        "{context}: injected {command:?}"
    );
    if !applied {
        tally.injection_rejected += 1;
    }
}

fn step_undo(
    project: &mut Project,
    history: &mut History,
    oracle: &mut Oracle,
    random: &mut SplitMix64,
    tally: &mut Tally,
    context: &str,
) {
    if oracle.grouping {
        let before = Frozen::of(project);
        assert!(
            matches!(history.undo(project), Err(Error::GroupOpen)),
            "{context}: undo inside a group"
        );
        before.assert_unchanged(project);
        tally.group_rejections += 1;
        return;
    }
    if random.choose(3) == 0 {
        if let Some(command) = oracle.sabotage(random, false) {
            tally.sabotage += 1;
            inject(project, oracle, command, tally, context);
        }
    }
    let before = Frozen::of(project);
    match (history.undo(project), oracle.undo()) {
        (Ok(actual), Ok(expected)) => {
            assert_eq!(actual, expected, "{context}: undo outcome");
            tally.undone += usize::from(actual);
        }
        (Err(_), Err(())) => before.assert_unchanged(project),
        (actual, expected) => panic!("{context}: undo gave {actual:?}, oracle {expected:?}"),
    }
}

fn step_redo(
    project: &mut Project,
    history: &mut History,
    oracle: &mut Oracle,
    random: &mut SplitMix64,
    tally: &mut Tally,
    context: &str,
) {
    if oracle.grouping {
        let before = Frozen::of(project);
        assert!(
            matches!(history.redo(project), Err(Error::GroupOpen)),
            "{context}: redo inside a group"
        );
        before.assert_unchanged(project);
        tally.group_rejections += 1;
        return;
    }
    if random.choose(3) == 0 {
        if let Some(command) = oracle.sabotage(random, true) {
            tally.sabotage += 1;
            inject(project, oracle, command, tally, context);
        }
    }
    let before = Frozen::of(project);
    match (history.redo(project), oracle.redo()) {
        (Ok(actual), Ok(expected)) => {
            assert_eq!(actual, expected, "{context}: redo outcome");
            tally.redone += usize::from(actual);
        }
        (Err(_), Err(())) => before.assert_unchanged(project),
        (actual, expected) => panic!("{context}: redo gave {actual:?}, oracle {expected:?}"),
    }
}

fn run(plan: &Plan) -> (Tally, Oracle) {
    let (mut project, _, _, _) = fixture(plan.tracks);
    let mut history = History::with_limit(plan.limit);
    let mut oracle = Oracle::new(Model::from_project(&project), plan.limit);
    let mut random = SplitMix64(plan.seed);
    let mut previous: Option<Command> = None;
    let mut tally = Tally::default();
    let mut redo_next = false;
    for step in 0..plan.steps {
        let context = format!("{} step {step}", plan.name);
        let roll = if std::mem::take(&mut redo_next) {
            7
        } else {
            random.choose(28)
        };
        let failed_before = oracle.failed_undos + oracle.failed_redos;
        match roll {
            0..=1 if !oracle.grouping => {
                history.begin_group().unwrap();
                oracle.begin_group();
                tally.groups += 1;
            }
            2..=3 if oracle.grouping => {
                history.end_group().unwrap();
                oracle.end_group();
            }
            4..=6 => {
                let undone = tally.undone;
                step_undo(
                    &mut project,
                    &mut history,
                    &mut oracle,
                    &mut random,
                    &mut tally,
                    &context,
                );
                redo_next = tally.undone > undone && random.choose(2) == 0;
            }
            7..=8 => step_redo(
                &mut project,
                &mut history,
                &mut oracle,
                &mut random,
                &mut tally,
                &context,
            ),
            9 => {
                history.mark_saved();
                oracle.mark_saved();
                tally.saves += 1;
            }
            10..=11 => {
                let command = wild_injection(&project, &mut random);
                tally.wild += 1;
                inject(&mut project, &mut oracle, command, &mut tally, &context);
            }
            12 if !oracle.grouping && random.choose(6) == 0 => {
                history = History::with_limit(plan.limit);
                oracle = oracle.restarted();
                tally.restarts += 1;
            }
            _ => {
                let command = if oracle.grouping && random.choose(3) == 0 {
                    run_starter(&project, &mut random)
                } else {
                    near(&project, &mut random, previous.as_ref())
                };
                let applied = history.do_(&mut project, command.clone()).is_ok();
                assert_eq!(applied, oracle.do_(&command), "{context}: {command:?}");
                tally.commands += 1;
                tally.rejected += usize::from(!applied);
                previous = Some(command);
            }
        }
        if oracle.failed_undos + oracle.failed_redos > failed_before
            && !oracle.grouping
            && random.choose(2) == 0
        {
            history = History::with_limit(plan.limit);
            oracle = oracle.restarted();
            tally.restarts += 1;
        }
        oracle.check(&project, &history, &context);
    }
    if oracle.grouping {
        history.end_group().unwrap();
        oracle.end_group();
        oracle.check(&project, &history, "closing the last group");
    }
    while oracle.has_undo() {
        let before = Frozen::of(&project);
        match (history.undo(&mut project), oracle.undo()) {
            (Ok(actual), Ok(expected)) => assert_eq!(actual, expected),
            (Err(_), Err(())) => {
                before.assert_unchanged(&project);
                break;
            }
            (actual, expected) => panic!("unwinding gave {actual:?}, oracle {expected:?}"),
        }
        oracle.check(&project, &history, "unwinding all undo entries");
    }
    while oracle.has_redo() {
        let before = Frozen::of(&project);
        match (history.redo(&mut project), oracle.redo()) {
            (Ok(actual), Ok(expected)) => assert_eq!(actual, expected),
            (Err(_), Err(())) => {
                before.assert_unchanged(&project);
                break;
            }
            (actual, expected) => panic!("replaying gave {actual:?}, oracle {expected:?}"),
        }
        oracle.check(&project, &history, "replaying all redo entries");
    }
    (tally, oracle)
}

fn assert_covered(plan: &Plan, tally: &Tally, oracle: &Oracle) {
    let report = format!(
        "{}: {tally:?}, merged {}, failed undos {}, failed redos {}, partial failures {}",
        plan.name, oracle.merged, oracle.failed_undos, oracle.failed_redos, oracle.partial_failures
    );
    assert!(tally.commands > plan.steps / 2, "{report}");
    assert!(tally.rejected > 100, "{report}");
    assert!(tally.undone > 80, "{report}");
    assert!(tally.redone > 40, "{report}");
    assert!(tally.groups > 100, "{report}");
    assert!(tally.saves > 100, "{report}");
    assert!(tally.sabotage > 40, "{report}");
    assert!(tally.group_rejections > 50, "{report}");
    assert!(oracle.merged > 100, "{report}");
    assert!(oracle.failed_undos > 25, "{report}");
    assert!(oracle.failed_redos > 8, "{report}");
    assert!(oracle.partial_failures > 4, "{report}");
}

fn fuzz(plan: Plan) {
    let (tally, oracle) = run(&plan);
    assert_covered(&plan, &tally, &oracle);
}

#[test]
fn fuzz_one_track_with_a_small_limit() {
    fuzz(Plan {
        name: "one track, limit 17",
        seed: 0x00f0_0d01,
        tracks: 1,
        limit: 17,
        steps: 6_000,
    });
}

#[test]
fn fuzz_two_tracks_with_a_tiny_limit() {
    fuzz(Plan {
        name: "two tracks, limit 4",
        seed: 0x00f0_0d02,
        tracks: 2,
        limit: 4,
        steps: 6_000,
    });
}

#[test]
fn fuzz_three_tracks_with_the_default_limit() {
    fuzz(Plan {
        name: "three tracks, limit 1000",
        seed: 0x00f0_0d03,
        tracks: 3,
        limit: 1_000,
        steps: 6_000,
    });
}

#[test]
fn fuzz_with_a_limit_of_one_entry() {
    fuzz(Plan {
        name: "two tracks, limit 1",
        seed: 0x00f0_0d04,
        tracks: 2,
        limit: 1,
        steps: 5_000,
    });
}
