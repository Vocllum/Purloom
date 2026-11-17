mod lanes_common;
mod suite_common;

use std::mem::size_of;
use std::ops::Range;

use lanes_common::*;
use purloom_core::*;
use suite_common::TOP;

type Case = (Range<usize>, Vec<LanePoint>, Vec<LanePoint>, bool);

const PER_LANE: &str = "LimitExceeded(\"points per lane\")";
const PER_PROJECT: &str = "LimitExceeded(\"points per project\")";

fn base_lane(world: &mut World) -> u64 {
    world.lane(cutoff(), &[lin(0, 0.0), hold(480, 1.0), lin(960, 0.5)])
}

fn rows(count: usize) -> Vec<LanePoint> {
    (0..count as i64).map(|tick| lin(tick, 0.5)).collect()
}

fn fill(world: &mut World, tail: usize) -> (u64, u64) {
    let (target, full, first) = (
        Target::Gain(world.lead()),
        rows(MAX_POINTS_PER_LANE),
        world.next_lane(),
    );
    (0..61).for_each(|_| drop(world.apply(add(target.clone(), &full))));
    let last = world.next_lane();
    world.apply(add(target, &full[..tail]));
    (first, last)
}

fn total(project: &Project) -> usize {
    project
        .lanes()
        .values()
        .map(|lane| lane.points().len())
        .sum()
}

#[test]
fn add_and_remove_roundtrip_for_every_kind_of_target_and_ids_are_never_recycled() {
    let mut world = World::new();
    let targets = [
        cutoff(),
        param(world.inner(1), "res"),
        param(world.leaf(), "level"),
        Target::Gain(world.lead()),
        Target::Pan(world.bass()),
    ];
    let (points, mut last) = ([lin(0, 0.25), hold(480, 0.5)], 0);
    for target in targets {
        let id = world.next_lane();
        world.roundtrip(add(target.clone(), &points), changes(&[id], &[id]));
        assert_eq!(points_of(&world.project, id), points);
        assert_eq!(world.project.lanes()[&LaneId(id)].target, target);
        world.roundtrip(remove(id), changes(&[id], &[]));
        assert!(world.project.lanes().is_empty() && id > last);
        last = id;
    }
    let id = world.next_lane();
    world.roundtrip(add(cutoff(), &[]), changes(&[id], &[id]));
    assert!(points_of(&world.project, id).is_empty() && id > last);
}

#[test]
fn retarget_lane_swaps_the_target_and_a_same_target_is_an_accepted_empty_change() {
    let mut world = World::new();
    let (id, leaf) = (base_lane(&mut world), param(world.leaf(), "level"));
    world.roundtrip(
        retarget(id, Target::Gain(world.lead())),
        changes(&[id], &[]),
    );
    world.roundtrip(retarget(id, leaf.clone()), changes(&[id], &[]));
    assert_eq!(world.project.lanes()[&LaneId(id)].target, leaf);
    world.roundtrip(retarget(id, leaf), ChangeSet::default());
}

#[test]
fn edit_lane_replaces_rows_returns_the_exact_inverse_and_a_no_op_is_one_empty_undo_step() {
    let mut world = World::new();
    let id = base_lane(&mut world);
    let base = points_of(&world.project, id);
    let cases: Vec<Case> = vec![
        (
            1..1,
            vec![lin(100, 0.1), lin(200, 0.2)],
            vec![base[0], lin(100, 0.1), lin(200, 0.2), base[1], base[2]],
            true,
        ),
        (
            3..3,
            vec![lin(2_000, 0.9)],
            vec![base[0], base[1], base[2], lin(2_000, 0.9)],
            true,
        ),
        (0..2, vec![], vec![base[2]], true),
        (0..3, vec![], vec![], true),
        (
            1..2,
            vec![hold(300, 0.75), hold(400, 0.25)],
            vec![base[0], hold(300, 0.75), hold(400, 0.25), base[2]],
            true,
        ),
        (0..1, vec![lin(0, 0.0)], base.clone(), false),
        (0..0, vec![], base.clone(), false),
        (2..2, vec![], base.clone(), false),
    ];
    for (remove, insert, result, changed) in cases {
        let before = world.project.snapshot();
        let expected = if changed {
            changes(&[id], &[])
        } else {
            ChangeSet::default()
        };
        world.roundtrip(edit(id, remove, &insert), expected);
        assert_eq!(points_of(&world.project, id), result);
        world.history.undo(&mut world.project).unwrap();
        assert!(same_modulo_next_id(&world.project, &before));
    }
}

#[test]
fn steps_replayed_on_a_project_that_did_not_make_them_check_every_kind_of_id() {
    let mut world = World::new();
    let before = world.project.snapshot();
    let id = before.next_id();
    let lane = world.apply(add(cutoff(), &[lin(0, 0.5)]));
    let device = Command::AddDevice {
        track: world.lead(),
        position: 0,
        kind: suite_common::kind("gain"),
        module_version: 1,
        enabled: true,
        params: Default::default(),
    };
    let others = [
        Command::AddTrack { name: "t".into() },
        device,
        suite_common::add_leaf(TOP, "gain", &[]),
    ];
    for step in std::iter::once(lane.clone())
        .chain(others.map(|command| before.snapshot().apply(command).unwrap()))
    {
        let error = step.redo(&mut world.project).unwrap_err();
        assert_eq!(format!("{error:?}"), format!("DuplicateId {{ id: {id} }}"));
    }
    assert_eq!(world.project.lanes().len(), 1);
    let error = lane.redo(&mut before.snapshot()).unwrap_err();
    assert!(
        format!("{error:?}").starts_with("IdNotBelowNextId"),
        "{error:?}"
    );
}

#[test]
fn a_lane_step_replayed_on_a_project_whose_note_holds_its_id_is_refused() {
    let mut world = World::new();
    let clip = ClipId(
        world
            .run(Command::AddNoteClip {
                track: world.lead(),
                start: Tick(0),
                length: Tick(960),
            })
            .created[0],
    );
    let id = world.next_lane();
    let step = world
        .project
        .snapshot()
        .apply(add(cutoff(), &[lin(0, 0.5)]))
        .unwrap();
    let note = NewNote {
        start: Tick(0),
        length: Tick(10),
        key: 60,
        velocity: 100,
    };
    world.run(Command::AddNotes {
        clip,
        notes: vec![note],
    });
    assert_eq!(
        world.project.note_clip(clip).unwrap().notes()[0].id,
        NoteId(id)
    );
    let before = world.project.snapshot();
    let error = step.redo(&mut world.project).unwrap_err();
    assert_eq!(format!("{error:?}"), format!("DuplicateId {{ id: {id} }}"));
    assert!(world.project == before);
}

#[test]
fn every_failing_command_changes_nothing_and_names_its_error() {
    let mut world = World::new();
    let id = base_lane(&mut world);
    let pan = world.lane(Target::Pan(world.bass()), &[lin(0, -0.5)]);
    let gain = world.lane(Target::Gain(world.bass()), &[lin(0, 3.5)]);
    let (lead, missing) = (world.lead(), 9_999);
    let order = "InvariantViolation(LaneOrder)";
    let (tick, param_value, mix_gain, mix_pan) = (
        "InvariantViolation(LaneTick)",
        "InvariantViolation(ParamValue)",
        "InvariantViolation(MixGain)",
        "InvariantViolation(MixPan)",
    );
    let range = "LimitExceeded(\"lane point range\")";
    let (no_lane, no_device, no_track) = (
        format!("MissingLane(LaneId({missing}))"),
        format!("MissingDevice(DeviceId({missing}))"),
        format!("MissingTrack(TrackId({missing}))"),
    );
    let (no_lane, no_device, no_track) = (no_lane.as_str(), no_device.as_str(), no_track.as_str());
    let mut oversized = rows(MAX_POINTS_PER_LANE + 1);
    oversized[0].value = f64::NAN;
    let mut over_unsorted = rows(MAX_POINTS_PER_LANE + 1);
    over_unsorted.swap(0, 1);
    let cases: Vec<(Command, &str)> = vec![
        (add(cutoff(), &[lin(10, 0.5), lin(5, 0.5)]), order),
        (add(cutoff(), &[lin(10, 0.5), hold(10, 0.25)]), order),
        (add(cutoff(), &[lin(-1, 0.5)]), tick),
        (add(cutoff(), &[lin(MAX_TIME + 1, 0.5)]), tick),
        (add(cutoff(), &[lin(i64::MAX, 0.5)]), tick),
        (add(cutoff(), &[lin(0, f64::NAN)]), param_value),
        (add(cutoff(), &[lin(0, f64::INFINITY)]), param_value),
        (add(cutoff(), &[lin(0, 1.5)]), param_value),
        (add(Target::Gain(lead), &[lin(0, 4.5)]), mix_gain),
        (add(Target::Gain(lead), &[lin(0, -0.5)]), mix_gain),
        (add(Target::Pan(lead), &[lin(0, 1.5)]), mix_pan),
        (add(Target::Gain(lead), &[lin(-1, 9.0)]), mix_gain),
        (
            add(cutoff(), &[lin(-1, 0.5), lin(5, f64::NAN)]),
            param_value,
        ),
        (add(cutoff(), &over_unsorted), PER_LANE),
        (add(param(DeviceId(missing), "x"), &[]), no_device),
        (add(Target::Gain(TrackId(missing)), &[]), no_track),
        (
            add(param(TOP, "nope"), &[]),
            "InvariantViolation(ParamMissing)",
        ),
        (remove(missing), no_lane),
        (retarget(missing, cutoff()), no_lane),
        (edit(missing, 0..0, &[]), no_lane),
        (retarget(id, Target::Pan(TrackId(missing))), no_track),
        (retarget(id, param(DeviceId(missing), "x")), no_device),
        (retarget(gain, cutoff()), param_value),
        (retarget(gain, Target::Pan(lead)), mix_pan),
        (retarget(pan, Target::Gain(lead)), mix_gain),
        (edit(id, 2..4, &[]), range),
        (edit(id, 4..4, &[]), range),
        (
            Command::EditLane {
                id: LaneId(id),
                remove: Range { start: 2, end: 1 },
                insert: vec![],
            },
            range,
        ),
        (edit(id, 1..1, &[lin(480, 0.5)]), order),
        (edit(id, 1..2, &[lin(700, 0.5), lin(960, 0.5)]), order),
        (edit(id, 2..2, &[lin(100, 0.5)]), order),
        (edit(id, 2..2, &[lin(100, 0.5), lin(700, 0.5)]), order),
        (edit(id, 3..3, &[lin(3_000, 0.5), lin(2_000, 0.5)]), order),
        (edit(id, 0..1, &[lin(0, f64::NAN)]), param_value),
        (edit(id, 0..0, &[lin(-5, 0.5)]), tick),
        (
            edit(id, 0..0, &[lin(-5, 0.5), lin(10, f64::NAN)]),
            param_value,
        ),
        (edit(id, 0..3, &oversized), PER_LANE),
        (edit(gain, 1..1, &[lin(10, 9.0)]), mix_gain),
        (edit(pan, 1..1, &[lin(10, 1.25)]), mix_pan),
    ];
    for (command, expected) in cases {
        world.fails(command, expected);
    }
}

#[test]
fn a_batch_unions_its_lanes_and_a_failing_member_rolls_everything_back() {
    let mut world = World::new();
    let old = base_lane(&mut world);
    let (first, second) = (world.next_lane(), world.next_lane() + 1);
    world.fails(
        Command::Batch(vec![
            add(cutoff(), &[lin(0, 0.5)]),
            remove(old),
            edit(old, 0..0, &[]),
        ]),
        "MissingLane",
    );
    let batch = Command::Batch(vec![
        add(cutoff(), &[lin(0, 0.5)]),
        add(Target::Gain(world.lead()), &[lin(0, 1.0)]),
        remove(old),
    ]);
    world.roundtrip(batch, changes(&[first, second, old], &[first, second]));
}

#[test]
fn dragging_a_point_in_ten_steps_is_one_undo_step_and_plain_edits_are_separate_steps() {
    let mut world = World::new();
    let id = base_lane(&mut world);
    let undo_len = world.history.undo_len();
    for value in [0.25, 0.5, 0.75] {
        world.run(edit(id, 0..1, &[lin(0, value)]));
    }
    assert_eq!(world.history.undo_len(), undo_len + 3);
    let start = world.project.snapshot();
    world.history.begin_group().unwrap();
    for step in 1..=10 {
        world.run(edit(
            id,
            1..2,
            &[hold(480 + 40 * step, 1.0 - step as f64 / 32.0)],
        ));
    }
    world.history.end_group().unwrap();
    assert_eq!(world.history.undo_len(), undo_len + 4);
    let end = world.project.snapshot();
    assert_eq!(points_of(&end, id)[1], hold(880, 0.6875));
    world.history.undo(&mut world.project).unwrap();
    assert!(world.project == start);
    world.history.redo(&mut world.project).unwrap();
    assert!(world.project == end);
}

#[test]
fn the_point_limits_are_checked_before_anything_is_built_and_an_undo_at_a_limit_fails() {
    let mut world = World::new();
    let target = Target::Gain(world.lead());
    let small = world.next_lane();
    world.apply(add(target.clone(), &[lin(0, 0.5), lin(1, 0.5)]));
    let removal = world.apply(remove(small));
    let (first, tail) = fill(&mut world, 2_302);
    removal.undo(&mut world.project).unwrap();
    assert_eq!(total(&world.project), MAX_POINTS_PER_PROJECT);
    world.fails(add(target, &[lin(0, 0.5)]), PER_PROJECT);
    world.fails(edit(tail, 2_302..2_302, &[lin(10_000, 0.5)]), PER_PROJECT);
    world.fails(edit(first, 65_536..65_536, &[lin(70_000, 0.5)]), PER_LANE);
    removal.redo(&mut world.project).unwrap();
    world.apply(edit(tail, 2_302..2_302, &[lin(10_000, 0.5)]));
    let before = world.project.snapshot();
    let error = removal.undo(&mut world.project).unwrap_err();
    assert_eq!(format!("{error:?}"), PER_PROJECT);
    assert!(world.project == before);
    validate_project(&world.project).unwrap();
}

#[test]
fn an_add_of_too_many_rows_is_refused_by_count_before_any_value_is_looked_at() {
    let mut world = World::new();
    let mut oversized = rows(MAX_POINTS_PER_LANE + 1);
    oversized[0].value = f64::NAN;
    world.fails(add(cutoff(), &oversized), PER_LANE);
}

#[test]
fn an_edit_is_counted_by_its_net_length_at_the_per_lane_limit() {
    let mut world = World::new();
    let id = world.lane(Target::Gain(world.lead()), &rows(MAX_POINTS_PER_LANE));
    world.run(edit(id, 10..11, &[lin(10, 0.25)]));
    world.run(edit(id, 10..12, &[lin(10, 0.5)]));
    assert_eq!(points_of(&world.project, id).len(), MAX_POINTS_PER_LANE - 1);
    world.run(edit(id, 11..11, &[lin(11, 0.5)]));
    assert_eq!(points_of(&world.project, id).len(), MAX_POINTS_PER_LANE);
    world.fails(edit(id, 11..11, &[lin(100_000, 0.5)]), PER_LANE);
    world.fails(edit(id, 10..11, &[lin(10, 0.5), lin(11, 0.5)]), PER_LANE);
    world.fails(
        edit(id, 10..12, &[lin(10, 0.5), lin(11, 0.5), lin(12, 0.5)]),
        PER_LANE,
    );
}

#[test]
fn the_history_budget_counts_the_row_capacity_of_every_row_carrying_edit() {
    let mut world = World::new();
    let (target, rows) = (Target::Gain(world.lead()), rows(4_000));
    let (row_bytes, id) = (rows.len() * size_of::<LanePoint>(), world.next_lane());
    let mut history = History::with_byte_budget(1_000, row_bytes * 3 / 2);
    for command in [
        add(target.clone(), &rows),
        edit(id, 0..4_000, &[]),
        edit(id, 0..0, &rows),
        remove(id),
    ] {
        history.do_(&mut world.project, command).unwrap();
        assert!(history.approx_bytes() >= row_bytes && history.undo_len() == 1);
    }
    let (mut history, id) = (History::new(), world.next_lane());
    for command in [add(target, &rows), edit(id, 1..4_000, &[])] {
        history.do_(&mut world.project, command).unwrap();
    }
    let before = history.approx_bytes();
    history.do_(&mut world.project, remove(id)).unwrap();
    assert!(history.approx_bytes() - before >= row_bytes);
    let (id, mut spare) = (
        world.lane(Target::Gain(world.lead()), &[]),
        Vec::with_capacity(4_000),
    );
    spare.push(lin(0, 0.5));
    let before = history.approx_bytes();
    let command = Command::EditLane {
        id: LaneId(id),
        remove: 0..0,
        insert: spare,
    };
    history.do_(&mut world.project, command).unwrap();
    assert!(history.approx_bytes() - before >= row_bytes);
}

#[test]
fn the_history_budget_counts_the_key_of_a_param_target() {
    let world = World::new();
    let (gain, pan) = (Target::Gain(world.lead()), Target::Pan(world.lead()));
    let spent = |first: Target, then: Option<Target>| {
        let (mut project, mut history) = (world.project.snapshot(), History::new());
        let id = project.next_id();
        history
            .do_(&mut project, add(first, &[lin(0, 0.5)]))
            .unwrap();
        let before = history.approx_bytes();
        if let Some(target) = then {
            history.do_(&mut project, retarget(id, target)).unwrap();
        }
        (before, history.approx_bytes() - before)
    };
    assert_eq!(
        spent(cutoff(), None).0 - spent(gain.clone(), None).0,
        "cutoff".len()
    );
    assert_eq!(
        spent(pan.clone(), Some(cutoff())).1 - spent(pan, Some(gain)).1,
        "cutoff".len()
    );
}

fn dangle(world: &mut World, command: Command, expected: &[u64]) {
    let table = lane_table(&world.project);
    let mut plain = World::new();
    plain.run(command.clone());
    world.run(command);
    assert_eq!(lane_table(&world.project), table);
    assert_eq!(world.project.dangling(), plain.project.dangling());
    let listed = world.project.dangling_lanes();
    assert_eq!(
        listed.iter().map(|entry| entry.lane.0).collect::<Vec<_>>(),
        expected
    );
    for entry in listed {
        assert_eq!(entry.target, table[&entry.lane.0].0);
        assert!(world.project.lane_leaf(entry.lane).is_none());
    }
    world.history.undo(&mut world.project).unwrap();
    assert!(world.project.dangling_lanes().is_empty() && lane_table(&world.project) == table);
}

#[test]
fn lanes_whose_targets_vanish_stay_in_the_project_and_are_listed_as_dangling() {
    let mut world = World::new();
    let targets = [
        cutoff(),
        param(world.inner(1), "res"),
        param(world.leaf(), "level"),
        Target::Gain(world.lead()),
        Target::Pan(world.bass()),
    ];
    let ids: Vec<u64> = targets
        .into_iter()
        .map(|target| world.lane(target, &[lin(0, 0.5)]))
        .collect();
    let [on_cutoff, on_res, on_leaf, on_gain, on_pan] = ids[..] else {
        unreachable!()
    };
    assert!(world.project.dangling_lanes().is_empty());
    let (leaf, node, bass, lead) = (world.leaf(), world.inner(1), world.bass(), world.lead());
    dangle(&mut world, Command::RemoveDevice { id: leaf }, &[on_leaf]);
    dangle(
        &mut world,
        Command::RemoveNode { id: node },
        &[on_cutoff, on_res],
    );
    dangle(
        &mut world,
        Command::RemoveTrack { id: bass },
        &[on_leaf, on_pan],
    );
    dangle(
        &mut world,
        Command::RemoveDevice { id: TOP },
        &[on_cutoff, on_res],
    );
    dangle(
        &mut world,
        Command::RemoveTrack { id: lead },
        &[on_cutoff, on_res, on_gain],
    );
}

#[test]
fn an_exposed_key_that_is_retargeted_moves_the_resolved_leaf_and_a_dropped_key_dangles() {
    let mut world = World::new();
    let id = world.lane(cutoff(), &[lin(0, 0.5)]);
    let (osc, filter) = (world.inner(0), world.inner(1));
    assert_eq!(
        world.project.lane_leaf(LaneId(id)),
        Some(param(filter, "cutoff"))
    );
    let exposed = world
        .project
        .device(TOP)
        .unwrap()
        .inner
        .as_deref()
        .unwrap()
        .exposed
        .clone();
    let moved = exposed
        .iter()
        .cloned()
        .map(|entry| match entry.key.as_str() {
            "cutoff" => Exposed {
                node: osc,
                target: suite_common::key("tune"),
                ..entry
            },
            _ => entry,
        });
    world.run(Command::SetExposed {
        owner: TOP,
        exposed: moved.collect(),
    });
    assert_eq!(
        world.project.lane_leaf(LaneId(id)),
        Some(param(osc, "tune"))
    );
    assert!(world.project.dangling_lanes().is_empty());
    let kept = exposed
        .into_iter()
        .filter(|entry| entry.key.as_str() != "cutoff");
    world.run(Command::SetExposed {
        owner: TOP,
        exposed: kept.collect(),
    });
    assert_eq!(
        world.project.dangling_lanes(),
        [DanglingLane {
            lane: LaneId(id),
            target: cutoff()
        }]
    );
    assert_eq!(world.project.lane_leaf(LaneId(id)), None);
    assert_eq!(points_of(&world.project, id), [lin(0, 0.5)]);
}
