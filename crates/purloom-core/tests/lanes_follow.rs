mod common;
mod lanes_common;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use std::collections::{BTreeMap, BTreeSet};

use lanes_common::*;
use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::{add_suite, end, exposed, leaf, port, suite_node, wire};

type Table = BTreeMap<u64, (Target, Vec<LanePoint>)>;

const COPY_IDS: u64 = 6;

struct Rack {
    world: World,
    rack: DeviceId,
    lanes: [u64; 7],
}

fn rack_suite() -> Suite {
    let echo = Suite {
        name: "Echo".to_owned(),
        nodes: vec![leaf(3, "delay", &[("time", 0.25)])],
        wires: vec![wire(4, end(None, "in"), end(Some(3), "in"), 1.0)],
        ports: vec![port("in", PortDomain::Audio, PortDir::In, 1)],
        exposed: vec![exposed("time", 3, "time")],
        ..Suite::default()
    };
    Suite {
        name: "Rack".to_owned(),
        nodes: vec![
            leaf(1, "lowpass", &[("cutoff", 0.5), ("res", 0.125)]),
            suite_node(2, echo),
        ],
        wires: vec![wire(5, end(Some(1), "out"), end(Some(2), "in"), 1.0)],
        exposed: vec![exposed("echo", 2, "time"), exposed("reso", 1, "res")],
        ..Suite::default()
    }
}

const A: [(i64, f64, bool); 3] = [(0, 0.25, false), (480, 0.75, true), (960, 0.5, false)];
const B: [(i64, f64, bool); 2] = [(0, 0.5, false), (240, 1.0, false)];

fn points(rows: &[(i64, f64, bool)]) -> Vec<LanePoint> {
    rows.iter()
        .map(|&(tick, value, held)| match held {
            true => hold(tick, value),
            false => lin(tick, value),
        })
        .collect()
}

fn rack() -> Rack {
    let mut world = World::new();
    let bass = world.bass();
    world.run(add_suite(bass, 1, rack_suite()));
    let rack_device = world.project.tracks()[1].devices[1].clone();
    let inner = rack_device.inner.as_deref().unwrap();
    let (rack, filter, echo) = (rack_device.id, inner.nodes[0].id, inner.nodes[1].id);
    let a = world.lane(param(filter, "cutoff"), &points(&A));
    let b = world.lane(param(echo, "time"), &points(&B));
    let c = world.lane(param(rack, "reso"), &[hold(0, 0.125)]);
    let d = world.lane(param(rack, "echo"), &[lin(0, 0.5), lin(96, 0.25)]);
    let reso = Exposed {
        node: filter,
        ..exposed("reso", 1, "res")
    };
    world.run(Command::SetExposed {
        owner: rack,
        exposed: vec![reso],
    });
    let gain = world.lane(Target::Gain(bass), &[lin(0, 0.5)]);
    let pan = world.lane(Target::Pan(bass), &[lin(0, 0.0)]);
    let other = world.lane(param(world.leaf(), "level"), &[lin(0, 0.75)]);
    Rack {
        lanes: [a, b, c, d, gain, pan, other],
        world,
        rack,
    }
}

fn duplicate(id: DeviceId, track: TrackId, position: usize, with_lanes: bool) -> Command {
    Command::DuplicateDevice {
        id,
        track,
        position,
        with_lanes,
    }
}

fn expected_copies(first: u64) -> Table {
    let device = |offset: u64| DeviceId(first + offset);
    let copies = [
        (param(device(1), "cutoff"), points(&A)),
        (param(device(2), "time"), points(&B)),
        (param(device(0), "reso"), vec![hold(0, 0.125)]),
        (param(device(0), "echo"), vec![lin(0, 0.5), lin(96, 0.25)]),
    ];
    (first + COPY_IDS..).zip(copies).collect()
}

#[test]
fn a_duplicate_with_lanes_gives_the_copy_lanes_of_its_own_with_the_same_points() {
    let mut rack = rack();
    let (first, bass, before) = (
        rack.world.project.next_id(),
        rack.world.bass(),
        lane_table(&rack.world.project),
    );
    rack.world.run(duplicate(rack.rack, bass, 2, true));
    let mut expected = before.clone();
    expected.extend(expected_copies(first));
    let table = lane_table(&rack.world.project);
    assert_eq!(table, expected);
    assert_eq!(rack.world.project.next_id(), first + COPY_IDS + 4);
    assert_eq!(
        table.keys().copied().collect::<Vec<_>>(),
        rack.lanes
            .iter()
            .copied()
            .chain(first + COPY_IDS..first + COPY_IDS + 4)
            .collect::<Vec<_>>()
    );
    assert_eq!(table[&rack.lanes[0]], before[&rack.lanes[0]]);
    let dangling: Vec<u64> = rack
        .world
        .project
        .dangling_lanes()
        .iter()
        .map(|lane| lane.lane.0)
        .collect();
    assert_eq!(dangling, [rack.lanes[3], first + COPY_IDS + 3]);
}

#[test]
fn without_lanes_the_copy_is_the_same_device_and_no_lane_changes() {
    let (mut plain, mut with) = (rack(), rack());
    let (bass, before) = (plain.world.bass(), lane_table(&plain.world.project));
    plain.world.run(duplicate(plain.rack, bass, 2, false));
    with.world.run(duplicate(with.rack, bass, 2, true));
    assert_eq!(lane_table(&plain.world.project), before);
    assert_eq!(plain.world.project.tracks(), with.world.project.tracks());
    assert_eq!(
        with.world.project.next_id(),
        plain.world.project.next_id() + 4
    );
}

#[test]
fn undo_removes_the_copy_and_its_lanes_in_one_step_and_redo_repeats_the_ids() {
    let mut rack = rack();
    let (first, bass) = (rack.world.project.next_id(), rack.world.bass());
    let expected = ChangeSet {
        tracks: BTreeSet::from([bass]),
        lanes: (first + COPY_IDS..first + COPY_IDS + 4)
            .map(LaneId)
            .collect(),
        created: (first..first + COPY_IDS + 4).collect(),
        ..ChangeSet::default()
    };
    rack.world
        .roundtrip(duplicate(rack.rack, bass, 2, true), expected);
}

const LANES: &str = "LimitExceeded(\"lanes\")";
const POINTS: &str = "LimitExceeded(\"points per project\")";
const IN_RACK: usize = 4;
const POINTS_IN_RACK: usize = 8;
const POINTS_IN_FIXTURE: usize = 11;
const LANES_IN_FIXTURE: usize = 7;

fn reloaded(rack: Rack, change: impl FnOnce(&mut Value)) -> Rack {
    let mut value: Value = serde_json::from_str(&save_to_string(&rack.world.project)).unwrap();
    change(&mut value);
    let project = open_from_string(&value.to_string()).unwrap();
    let history = History::new();
    Rack {
        world: World { project, history },
        ..rack
    }
}

fn crowded(extra: usize) -> Rack {
    let rack = rack();
    let (first, bass) = (rack.world.project.next_id(), rack.world.bass().0);
    reloaded(rack, |value| {
        let padding = (first..first + extra as u64)
            .map(|id| json!({ "id": id, "target": { "gain": bass }, "points": [] }));
        value["lanes"].as_array_mut().unwrap().extend(padding);
        value["next_id"] = json!(first + extra as u64);
    })
}

fn fill(world: &mut World, total: usize) {
    let target = Target::Gain(world.bass());
    for start in (0..total).step_by(MAX_POINTS_PER_LANE) {
        let count = (total - start).min(MAX_POINTS_PER_LANE);
        let rows: Vec<LanePoint> = (0..count as i64).map(|tick| lin(tick, 0.5)).collect();
        world.apply(add(target.clone(), &rows));
    }
}

#[test]
fn a_leaf_duplicate_copies_the_lanes_of_the_leaf_only() {
    let mut rack = rack();
    let (leaf, bass) = (rack.world.leaf(), rack.world.bass());
    let first = rack.world.project.next_id();
    rack.world.run(duplicate(leaf, bass, 0, true));
    let copied = lane_table(&rack.world.project).split_off(&first);
    let expected = (param(DeviceId(first), "level"), vec![lin(0, 0.75)]);
    assert_eq!(copied, Table::from([(first + 1, expected)]));
}

#[test]
fn a_duplicate_past_the_lane_cap_fails_whole_and_exactly_at_the_cap_it_fits() {
    let mut rack = crowded(MAX_LANES - IN_RACK + 1 - LANES_IN_FIXTURE);
    let (bass, before) = (rack.world.bass(), rack.world.project.snapshot());
    assert_eq!(rack.world.project.lanes().len(), MAX_LANES - IN_RACK + 1);
    rack.world.fails(duplicate(rack.rack, bass, 2, true), LANES);
    rack.world.run(duplicate(rack.rack, bass, 2, false));
    rack.world.history.undo(&mut rack.world.project).unwrap();
    assert!(same_modulo_next_id(&rack.world.project, &before));
    rack.world.run(remove(rack.lanes[4]));
    rack.world.run(duplicate(rack.rack, bass, 2, true));
    assert_eq!(rack.world.project.lanes().len(), MAX_LANES);
}

#[test]
fn a_duplicate_past_the_point_cap_fails_whole_and_exactly_at_the_cap_it_fits() {
    let mut rack = rack();
    let bass = rack.world.bass();
    let room = MAX_POINTS_PER_PROJECT - POINTS_IN_FIXTURE;
    fill(&mut rack.world, room - POINTS_IN_RACK + 1);
    rack.world
        .fails(duplicate(rack.rack, bass, 2, true), POINTS);
    rack.world.run(edit(rack.lanes[4], 0..1, &[]));
    rack.world.run(duplicate(rack.rack, bass, 2, true));
    let total: usize = (rack.world.project.lanes().values())
        .map(|lane| lane.points().len())
        .sum();
    assert_eq!(total, MAX_POINTS_PER_PROJECT);
}

#[test]
fn an_exhausted_allocator_fails_at_the_third_lane_and_restores_the_counter() {
    let left = COPY_IDS + 2;
    let mut rack = reloaded(rack(), |value| value["next_id"] = json!(u64::MAX - left));
    let bass = rack.world.bass();
    rack.world
        .fails(duplicate(rack.rack, bass, 2, true), "IdExhausted");
    rack.world.run(duplicate(rack.rack, bass, 2, false));
    assert_eq!(rack.world.project.next_id(), u64::MAX - 2);
}

#[test]
fn a_duplicate_that_the_track_refuses_adds_no_lane_and_restores_the_counter() {
    let mut rack = rack();
    let bass = rack.world.bass();
    let refused = "InvariantViolation(DevicePosition)";
    rack.world
        .fails(duplicate(rack.rack, bass, 99, true), refused);
    assert_eq!(rack.world.project.lanes().len(), LANES_IN_FIXTURE);
}

fn subtree(device: &Device, found: &mut Vec<DeviceId>) {
    found.push(device.id);
    for node in device.inner.iter().flat_map(|inner| &inner.nodes) {
        subtree(node, found);
    }
}

fn expected_rows(
    project: &Project,
    source: DeviceId,
    copy: &Device,
) -> Vec<(Target, Vec<LanePoint>)> {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    subtree(project.device(source).unwrap(), &mut old);
    subtree(copy, &mut new);
    let mapped: BTreeMap<DeviceId, DeviceId> = old.into_iter().zip(new).collect();
    let rows = project.lanes().values().filter_map(|lane| {
        let Target::Param(addr) = &lane.target else {
            return None;
        };
        let device = *mapped.get(&addr.device)?;
        let key = addr.key.clone();
        Some((Target::Param(Addr { device, key }), lane.points().to_vec()))
    });
    rows.collect()
}

fn tops(project: &Project) -> Vec<(TrackId, usize, DeviceId)> {
    let mut found = Vec::new();
    for track in project.tracks() {
        for (at, device) in track.devices.iter().enumerate() {
            found.push((track.id, at, device.id));
        }
    }
    found
}

fn random_points(random: &mut SplitMix64) -> Vec<LanePoint> {
    let mut tick = 0;
    (0..random.below(4))
        .map(|_| {
            tick += 1 + random.below(480) as i64;
            let value = random.below(9) as f64 / 8.0;
            match random.below(2) {
                0 => lin(tick, value),
                _ => hold(tick, value),
            }
        })
        .collect()
}

fn duplicate_at_random(world: &mut World, random: &mut SplitMix64) -> usize {
    let devices = tops(&world.project);
    let (_, _, source) = devices[random.below(devices.len())];
    let spans: Vec<(TrackId, usize)> = (world.project.tracks().iter())
        .map(|track| (track.id, track.devices.len()))
        .collect();
    let (track, len) = spans[random.below(spans.len())];
    let (position, with_lanes) = (random.below(len + 1), random.below(3) > 0);
    let (first, before) = (world.project.next_id(), world.project.snapshot());
    world.run(duplicate(source, track, position, with_lanes));
    let copy = &world
        .project
        .tracks()
        .iter()
        .find(|t| t.id == track)
        .unwrap()
        .devices[position];
    let expected = match with_lanes {
        true => expected_rows(&before, source, copy),
        false => Vec::new(),
    };
    let lanes = world.project.lanes().range(LaneId(first)..);
    let rows: Vec<_> = lanes
        .map(|(_, lane)| (lane.target.clone(), lane.points().to_vec()))
        .collect();
    assert_eq!(rows, expected);
    rows.len()
}

#[test]
fn a_seeded_stream_of_duplicates_edits_removals_undo_and_redo_stays_valid_and_unwinds() {
    let mut rack = rack();
    let world = &mut rack.world;
    let (start, base) = (world.project.snapshot(), world.history.undo_len());
    let (mut random, mut copied) = (SplitMix64(0x4C41_4E45), 0);
    for _ in 0..300 {
        let lanes: Vec<LaneId> = world.project.lanes().keys().copied().collect();
        let devices = tops(&world.project);
        let lane = |random: &mut SplitMix64| lanes[random.below(lanes.len())];
        match random.below(10) {
            0 if world.history.undo_len() > base => {
                world.history.undo(&mut world.project).unwrap();
            }
            1 => {
                world.history.redo(&mut world.project).unwrap();
            }
            2 | 3 if !lanes.is_empty() => {
                let id = lane(&mut random);
                let len = world.project.lanes()[&id].points().len();
                world.run(edit(id.0, 0..len, &random_points(&mut random)));
            }
            4 if !lanes.is_empty() => _ = world.run(remove(lane(&mut random).0)),
            5 if devices.len() > 1 => {
                let (_, _, id) = devices[random.below(devices.len())];
                world.run(Command::RemoveDevice { id });
            }
            _ if !devices.is_empty() => copied += duplicate_at_random(world, &mut random),
            _ => {}
        }
        validate_project(&world.project).unwrap();
    }
    assert!(copied > 40, "{copied}");
    let (end, depth) = (world.project.snapshot(), world.history.undo_len() - base);
    for _ in 0..depth {
        assert!(world.history.undo(&mut world.project).unwrap());
    }
    assert!(same_modulo_next_id(&world.project, &start));
    for _ in 0..depth {
        assert!(world.history.redo(&mut world.project).unwrap());
    }
    assert!(world.project == end);
}

#[test]
fn a_lane_that_names_a_wire_of_the_subtree_or_a_missing_device_is_not_copied() {
    let base = rack();
    let inner = base
        .world
        .project
        .device(base.rack)
        .unwrap()
        .inner
        .as_deref();
    let wire = inner.unwrap().wires[0].id.0;
    let mut rack = reloaded(base, |value| {
        let first = value["next_id"].as_u64().unwrap();
        let stray = |id: u64, device: u64| json!({ "id": id, "target": { "param": { "device": device, "key": "x" } }, "points": [] });
        let lanes = value["lanes"].as_array_mut().unwrap();
        lanes.extend([stray(first, wire), stray(first + 1, 9_999)]);
        value["next_id"] = json!(first + 2);
    });
    let (bass, first) = (rack.world.bass(), rack.world.project.next_id());
    let mut expected = lane_table(&rack.world.project);
    assert_eq!(expected.len(), LANES_IN_FIXTURE + 2);
    rack.world.run(duplicate(rack.rack, bass, 2, true));
    expected.extend(expected_copies(first));
    assert_eq!(lane_table(&rack.world.project), expected);
}
