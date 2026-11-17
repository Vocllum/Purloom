mod upgrade_common;

use purloom_core::{
    validate_project, Command, Device, DeviceId, History, PortDir, PortDomain, Project, Suite,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::{plan_expand, plan_upgrade, plan_upgrade_to, UpgradeError};
use upgrade_common::*;

const KINDS: &str = "purloom.gain purloom.peq test.filter test.chain test.synth test.old absent";
const KEYS: &str = "freq res legacy gain_db time extra a level";
const NODE_KINDS: [&str; 4] = ["test.osc", "test.filter", "test.amp", "test.lfo"];
const FROM_KEYS: [&str; 5] = ["out", "freq", "res", "audio_in", "legacy"];
const TO_KEYS: [&str; 5] = ["in", "freq", "res", "audio_in", "legacy"];
const TARGETS: [&str; 3] = ["freq", "res", "legacy"];

fn pick<T: Copy>(rng: &mut SplitMix, items: &[T]) -> T {
    items[rng.below(items.len() as u64) as usize]
}

fn word(rng: &mut SplitMix, words: &'static str) -> &'static str {
    let words: Vec<&str> = words.split(' ').collect();
    pick(rng, &words)
}

fn params(rng: &mut SplitMix) -> Vec<(&'static str, f64)> {
    let count = rng.below(4);
    (0..count)
        .map(|_| (word(rng, KEYS), rng.below(9) as f64 / 8.0))
        .collect()
}

fn random_suite(rng: &mut SplitMix) -> Suite {
    let count = 1 + rng.below(4);
    let nodes = (1..=count)
        .map(|id| leaf(id, pick(rng, &NODE_KINDS), 1, &params(rng)))
        .collect();
    let mut wires = Vec::new();
    for id in 10..10 + rng.below(5) {
        let from = match rng.below(4) {
            0 => end(None, "notes"),
            _ => end(Some(1 + rng.below(count)), pick(rng, &FROM_KEYS)),
        };
        let to = match rng.below(4) {
            0 => end(None, "audio_out"),
            _ => end(Some(1 + rng.below(count)), pick(rng, &TO_KEYS)),
        };
        wires.push(wire(id, from, to, pick(rng, &[-1.0, -0.5, 0.5, 1.0])));
    }
    let exposures = (0..rng.below(3))
        .map(|i| exposed(&format!("e{i}"), 1 + rng.below(count), pick(rng, &TARGETS)));
    Suite {
        name: "S".to_owned(),
        nodes,
        wires,
        ports: vec![
            port("audio_out", PortDomain::Audio, PortDir::Out, 2),
            port("notes", PortDomain::Event, PortDir::In, 1),
        ],
        exposed: exposures.collect(),
        panels: vec![panel(30, "Main", &[])],
        origin: origin("test.synth", 1),
        ..Suite::default()
    }
}

fn all_ids(project: &Project) -> Vec<DeviceId> {
    let mut stack: Vec<&Device> = project.tracks().iter().flat_map(|t| &t.devices).collect();
    let mut found = Vec::new();
    while let Some(device) = stack.pop() {
        found.push(device.id);
        stack.extend(device.inner.iter().flat_map(|inner| &inner.nodes));
    }
    found
}

fn plan_twice(
    project: &Project,
    plan: impl Fn(&Project) -> Result<Command, UpgradeError>,
) -> Result<Command, UpgradeError> {
    let frozen = project.snapshot();
    let (first, second) = (plan(project), plan(project));
    assert!(*project == frozen, "planning changed the project");
    assert_eq!(format!("{first:?}"), format!("{second:?}"));
    first
}

fn settle(
    project: &mut Project,
    history: &mut History,
    planned: Result<Command, UpgradeError>,
) -> bool {
    let Ok(command) = planned else {
        return false;
    };
    let before = project.snapshot();
    history
        .do_(project, command)
        .expect("a planned command applies");
    let after = project.snapshot();
    assert!(history.undo(project).unwrap());
    assert!(project.tracks() == before.tracks());
    assert!(history.redo(project).unwrap());
    assert!(*project == after);
    true
}

fn step(
    rng: &mut SplitMix,
    project: &mut Project,
    history: &mut History,
    registry: &ModuleRegistry,
    tally: &mut [usize; 4],
) {
    let track = project.tracks()[0].id;
    let ids = all_ids(project);
    let target = match ids.len() as u64 {
        0 => DeviceId(rng.below(8)),
        length if rng.below(8) == 0 => DeviceId(rng.below(length + project.next_id() + 3)),
        _ => pick(rng, &ids),
    };
    let devices = project.tracks()[0].devices.len() as u64;
    let slot = match rng.below(12) {
        0 | 1 => {
            let (name, version) = (word(rng, KINDS), 1 + rng.below(2) as u32);
            let at = rng.below(devices + 1) as usize;
            let add = add_device(track, at, name, version, &params(rng));
            let _ = history.do_(project, add);
            None
        }
        2 if devices > 0 => {
            let id = project.tracks()[0].devices[rng.below(devices) as usize].id;
            let _ = history.do_(project, Command::RemoveDevice { id });
            None
        }
        3 => {
            let add = add_suite(track, rng.below(devices + 1) as usize, random_suite(rng));
            let _ = history.do_(project, add);
            None
        }
        4 | 5 => Some((
            0,
            plan_twice(project, |p| plan_upgrade(p, target, registry)),
        )),
        6 | 7 => Some((1, plan_twice(project, |p| plan_expand(p, target, registry)))),
        8 | 9 => {
            let plan = |p: &Project| {
                plan_upgrade_to(p, target, &v2_def(), registry).map(|planned| planned.command)
            };
            Some((2, plan_twice(project, plan)))
        }
        10 => {
            let _ = history.undo(project);
            None
        }
        _ => {
            let _ = history.redo(project);
            None
        }
    };
    if let Some((index, planned)) = slot {
        tally[if settle(project, history, planned) {
            index
        } else {
            3
        }] += 1;
    }
    validate_project(project).expect("the project stays valid");
}

#[test]
fn seeded_streams_of_edits_upgrades_and_expansions_never_panic_and_every_plan_applies() {
    let registry = registry();
    let mut tally = [0; 4];
    for seed in 1..=6 {
        let mut rng = SplitMix(0x5EED_0000 + seed);
        let (mut project, mut history, _) = project_on_one_track();
        for _ in 0..400 {
            step(&mut rng, &mut project, &mut history, &registry, &mut tally);
        }
    }
    assert!(tally.iter().all(|count| *count >= 10), "{tally:?}");
}
