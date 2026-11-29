mod common;
#[path = "common/gen.rs"]
mod gen;
#[path = "common/naive.rs"]
mod naive;

use std::path::Path;

use common::TestDirectory;
use gen::{
    command_kind, fixture, random_command, random_command_with_clip_pools, SplitMix64,
    CLIP_POOL_KIND_NAMES, KIND_NAMES,
};
use purloom_core::{
    open_project, save_atomic, save_to_string, validate_project, Command, History, Project,
};

const SEEDS: [u64; 8] = [
    0x0000_0000_0000_0001,
    0x0000_0000_00C0_FFEE,
    0x0000_0000_DEAD_BEEF,
    0x1234_5678_9ABC_DEF0,
    0x0000_0000_5EED_0005,
    0x0000_0000_0BAD_CAFE,
    0x0000_0000_FEED_FACE,
    0x7777_7777_7777_7777,
];
const COMMANDS: usize = 5_000;

fn reopen(project: &Project, directory: &TestDirectory) -> Project {
    let path = directory.path().join("stream.purloom");
    std::fs::write(&path, save_to_string(project)).unwrap();
    open_project(&path).unwrap().project
}

fn assert_valid(project: &Project, context: &str) {
    if let Err(error) = validate_project(project) {
        panic!("{context}: {error:?}; index: {:?}", project.check_index());
    }
}

#[test]
fn random_streams_keep_every_invariant_and_survive_save_and_reopen() {
    let directory = TestDirectory::new();
    let mut applied = [0_usize; 20];
    let (mut undone, mut redone) = (0, 0);
    for seed in SEEDS {
        let (mut project, ..) = fixture(3);
        let mut history = History::new();
        let mut random = SplitMix64(seed);
        let (mut commands, mut step) = (0, 0);
        while commands < COMMANDS {
            match random.choose(12) {
                0 | 1 => undone += usize::from(history.undo(&mut project).unwrap()),
                2 => redone += usize::from(history.redo(&mut project).unwrap()),
                _ => {
                    let command = random_command(&project, &mut random, 0);
                    let kind = command_kind(&command);
                    commands += 1;
                    if history.do_(&mut project, command).is_ok() {
                        applied[kind] += 1;
                    }
                }
            }
            step += 1;
            assert_valid(&project, &format!("seed {seed:#x} step {step}"));
            if step % 100 == 0 {
                let reopened = reopen(&project, &directory);
                assert!(
                    reopened == project,
                    "seed {seed:#x} step {step}: reopened differs"
                );
                assert_valid(&reopened, &format!("seed {seed:#x} step {step} reopened"));
            }
        }
    }
    for (kind, count) in applied.iter().enumerate() {
        assert!(*count > 0, "{} never applied", KIND_NAMES[kind]);
    }
    assert!(
        undone > 100 && redone > 100,
        "{undone} undos, {redone} redos"
    );
}

#[test]
fn random_streams_with_clip_pools_keep_invariants_after_every_success_and_failure() {
    let directory = TestDirectory::new();
    let mut outcomes = [[0_usize; 2]; CLIP_POOL_KIND_NAMES.len()];
    let (mut undone, mut redone) = (0, 0);
    for seed in &SEEDS[..4] {
        let (mut project, ..) = fixture(3);
        let mut history = History::new();
        let mut random = SplitMix64(*seed ^ 0xC11F_F001);
        for step in 0..2_000 {
            let label = format!("clip-pool seed {seed:#x} step {step}");
            match random.choose(12) {
                0 | 1 => undone += usize::from(history.undo(&mut project).unwrap()),
                2 => redone += usize::from(history.redo(&mut project).unwrap()),
                _ => {
                    let command = random_command_with_clip_pools(&project, &mut random, 0);
                    let kind = command_kind(&command);
                    let before = project.snapshot();
                    let before_next_id = project.next_id();
                    match history.do_(&mut project, command.clone()) {
                        Ok(()) => outcomes[kind][0] += 1,
                        Err(_) => {
                            outcomes[kind][1] += 1;
                            assert_eq!(
                                project.next_id(),
                                before_next_id,
                                "{label}: failed {command:?} changed next_id"
                            );
                            assert_eq!(
                                project, before,
                                "{label}: failed {command:?} leaked partial state"
                            );
                        }
                    }
                }
            }
            assert_valid(&project, &label);
            if step % 200 == 0 {
                let path = directory.path().join("clip-pool-stream.purloom");
                save_atomic(&project, &path).unwrap();
                let reopened = open_project(&path).unwrap().project;
                assert_eq!(reopened, project, "{label}: reopened differs");
                assert_valid(&reopened, &format!("{label} reopened"));
            }
        }
    }
    for (kind, [applied, rejected]) in outcomes.iter().enumerate() {
        assert!(*applied > 0, "{} never applied", CLIP_POOL_KIND_NAMES[kind]);
        if kind >= 20 {
            assert!(
                *rejected > 0,
                "{} never rejected",
                CLIP_POOL_KIND_NAMES[kind]
            );
        }
    }
    assert!(
        undone > 100 && redone > 100,
        "{undone} undos, {redone} redos"
    );
}

fn drive(project: &mut Project, random: &mut SplitMix64, commands: usize) -> usize {
    (0..commands)
        .filter(|_| {
            let command = random_command(project, random, 0);
            project.apply(command).is_ok()
        })
        .count()
}

#[test]
fn a_snapshot_validates_equals_and_then_diverges_independently() {
    let (mut project, ..) = fixture(3);
    let mut random = SplitMix64(0x0000_0000_5A17_0001);
    assert!(drive(&mut project, &mut random, 400) > 20);
    let mut snapshot = project.snapshot();
    assert_valid(&snapshot, "snapshot");
    assert!(snapshot == project);

    assert!(drive(&mut project, &mut random, 400) > 20);
    assert!(snapshot != project);
    assert_valid(&project, "original after the snapshot");
    assert_valid(&snapshot, "snapshot after the original moved on");

    let before = snapshot.snapshot();
    snapshot
        .apply(Command::AddTrack {
            name: "only in the snapshot".into(),
        })
        .unwrap();
    assert!(snapshot != before);
    assert_valid(&snapshot, "mutated snapshot");
    assert!(project
        .tracks()
        .iter()
        .all(|track| track.name != "only in the snapshot"));
}

#[test]
fn every_golden_project_validates_after_loading() {
    for name in ["v0_basic", "v1_basic", "v1_full", "v7_edge_fades"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(format!("{name}.purloom"));
        let opened = open_project(&path).unwrap();
        assert_valid(&opened.project, name);
        assert!(!opened.project.tracks().is_empty(), "{name}");
    }
}
