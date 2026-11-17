mod lanes_common;
mod suite_common;

use lanes_common::*;
use purloom_core::*;
use suite_common::key;

fn naive_value(points: &[LanePoint], tick: i64) -> Option<f64> {
    let first = points.first()?;
    let Some(at) = points.iter().rposition(|point| point.tick.0 <= tick) else {
        return Some(first.value);
    };
    let left = points[at];
    let Some(right) = points.get(at + 1) else {
        return Some(left.value);
    };
    let rise = (right.value - left.value) * (tick - left.tick.0) as f64;
    Some(match left.shape {
        Shape::Hold => left.value,
        Shape::Linear => left.value + rise / (right.tick.0 - left.tick.0) as f64,
    })
}

fn random_points(random: &mut SplitMix64, scale: f64) -> Vec<LanePoint> {
    let mut tick = random.below(1_000) as i64;
    let mut point = |random: &mut SplitMix64| {
        tick += 1 + random.below(960) as i64;
        let value = [0.0, scale, unit(random) * scale][random.below(3)];
        pt(tick, value, [Shape::Linear, Shape::Hold][random.below(2)])
    };
    (0..random.below(7)).map(|_| point(random)).collect()
}

#[test]
fn the_reference_evaluation_matches_a_naive_oracle_on_ten_thousand_seeded_probes() {
    let mut random = SplitMix64(0x1A4E_5EED);
    let mut world = World::new();
    let (mut probes, mut empty, mut single) = (0, 0, 0);
    for lane in 0..100 {
        let (target, scale) =
            [(cutoff(), 1.0), (Target::Gain(world.lead()), 4.0)][lane % 2].clone();
        let id = world.lane(target, &random_points(&mut random, scale));
        let lane = world.project.lane(LaneId(id)).unwrap();
        let points = lane.points();
        (empty, single) = (
            empty + usize::from(points.is_empty()),
            single + usize::from(points.len() == 1),
        );
        let end = points.last().map_or(0, |point| point.tick.0);
        let values = || points.iter().map(|point| point.value);
        let (low, high) = (
            values().fold(f64::INFINITY, f64::min),
            values().fold(f64::NEG_INFINITY, f64::max),
        );
        for _ in 0..100 {
            let tick = random.below(end as usize + 300) as i64 - 100;
            match (lane.value_at(Tick(tick)), naive_value(points, tick)) {
                (None, None) => {}
                (Some(got), Some(want)) => {
                    assert!(
                        (got - want).abs() <= 1e-12,
                        "tick {tick}: {got} against {want} on {points:?}"
                    );
                    assert!(low <= got && got <= high, "{got} outside {low}..{high}");
                }
                other => panic!("{other:?}"),
            }
            probes += 1;
        }
        points
            .iter()
            .for_each(|point| assert_eq!(lane.value_at(point.tick), Some(point.value)));
    }
    assert_eq!((probes, empty > 0, single > 0), (10_000, true, true));
}

#[test]
fn the_reference_evaluation_gives_the_hand_computed_values() {
    let mut world = World::new();
    let id = world.lane(
        cutoff(),
        &[
            lin(100, 0.0),
            lin(500, 1.0),
            hold(900, 0.5),
            lin(1_300, 0.0),
        ],
    );
    let lane = world.project.lane(LaneId(id)).unwrap();
    let table = [
        (i64::MIN, 0.0),
        (-5, 0.0),
        (100, 0.0),
        (200, 0.25),
        (300, 0.5),
        (499, 0.9975),
        (500, 1.0),
        (700, 0.75),
        (899, 0.50125),
        (900, 0.5),
        (1_100, 0.5),
        (1_299, 0.5),
        (1_300, 0.0),
        (1_301, 0.0),
        (i64::MAX, 0.0),
    ];
    for (tick, want) in table {
        let got = lane.value_at(Tick(tick)).unwrap();
        assert!((got - want).abs() <= 1e-12, "tick {tick}: {got}");
    }
    let single = world.lane(Target::Pan(world.bass()), &[hold(50, -0.25)]);
    let lane = world.project.lane(LaneId(single)).unwrap();
    assert_eq!(
        [i64::MIN, 49, 50, 51, i64::MAX].map(|tick| lane.value_at(Tick(tick))),
        [Some(-0.25); 5]
    );
    let none = world.lane(Target::Gain(world.bass()), &[]);
    assert_eq!(
        world.project.lane(LaneId(none)).unwrap().value_at(Tick(0)),
        None
    );
}

#[test]
fn a_point_value_is_accepted_exactly_when_the_manual_edit_of_that_target_accepts_it() {
    let mut random = SplitMix64(0x0DD5_17E5);
    let world = World::new();
    let (leaf, track) = (world.leaf(), world.bass());
    let mut values = vec![
        0.0,
        -0.0,
        1.0,
        1.000_000_000_000_000_2,
        -1.0,
        -0.999_999,
        4.0,
        4.000_000_5,
        0.5,
        -0.5,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MIN_POSITIVE,
        1e308,
        -1e308,
    ];
    values.extend((0..2_000).map(|_| unit(&mut random) * 10.0 - 5.0));
    let accepts = |command: Command| world.project.snapshot().apply(command).is_ok();
    let lane = |target: Target, value: f64| accepts(add(target, &[lin(0, value)]));
    let mix = |gain, pan| Command::SetTrackMix {
        id: track,
        mix: TrackMix {
            gain,
            pan,
            ..TrackMix::default()
        },
    };
    let (mut accepted, mut refused) = (0, 0);
    for value in values {
        let manual = accepts(Command::SetDeviceParam {
            id: leaf,
            key: key("level"),
            value,
        });
        let narrow = value as f32;
        assert_eq!(lane(param(leaf, "level"), value), manual, "param {value}");
        assert_eq!(
            lane(Target::Gain(track), f64::from(narrow)),
            accepts(mix(narrow, 0.0)),
            "gain {narrow}"
        );
        assert_eq!(
            lane(Target::Pan(track), f64::from(narrow)),
            accepts(mix(1.0, narrow)),
            "pan {narrow}"
        );
        (accepted, refused) = (
            accepted + usize::from(manual),
            refused + usize::from(!manual),
        );
    }
    assert!(accepted > 100 && refused > 100);
}

fn next_up(value: f64) -> f64 {
    f64::from_bits(value.to_bits() + 1)
}

fn bounds_are_exact_in_f64(
    target: fn(TrackId) -> Target,
    error: &str,
    inside: &[f64],
    outside: &[f64],
) {
    let mut world = World::new();
    let target = target(world.bass());
    let points: Vec<LanePoint> = inside
        .iter()
        .zip(0..)
        .map(|(&value, tick)| lin(tick, value))
        .collect();
    world.lane(target.clone(), &points);
    for &value in outside {
        world.fails(add(target.clone(), &[lin(0, value)]), error);
    }
}

#[test]
fn the_gain_bounds_are_exact_in_f64() {
    bounds_are_exact_in_f64(
        Target::Gain,
        "InvariantViolation(MixGain)",
        &[0.0, 3.999_999_999_9, 4.0],
        &[4.000_000_000_1, next_up(4.0), -1e-10, -f64::from_bits(1)],
    );
}

#[test]
fn the_pan_bounds_are_exact_in_f64() {
    bounds_are_exact_in_f64(
        Target::Pan,
        "InvariantViolation(MixPan)",
        &[-1.0, -0.999_999_999_9, 0.999_999_999_9, 1.0],
        &[
            1.000_000_000_1,
            next_up(1.0),
            -1.000_000_000_1,
            -next_up(1.0),
        ],
    );
}

#[test]
fn negative_zero_is_stored_as_zero() {
    let mut world = World::new();
    let id = world.lane(Target::Pan(world.lead()), &[lin(0, -0.0), hold(5, -0.0)]);
    world.run(edit(id, 1..1, &[lin(3, -0.0)]));
    let points = points_of(&world.project, id);
    assert_eq!(points.len(), 3);
    assert!(points.iter().all(|point| point.value.to_bits() == 0));
}

#[test]
fn queries_list_lanes_in_id_order_many_lanes_may_name_one_target_and_lanes_are_part_of_equality() {
    let mut world = World::new();
    let before = world.project.snapshot();
    let a = world.lane(cutoff(), &[lin(0, 0.5)]);
    let b = world.lane(Target::Gain(world.lead()), &[lin(0, 1.0)]);
    let c = world.lane(cutoff(), &[lin(0, 0.25), hold(10, 0.75)]);
    let project = &world.project;
    assert_eq!(
        project.lanes().keys().map(|id| id.0).collect::<Vec<_>>(),
        [a, b, c]
    );
    let ids = |target: Target| {
        project
            .lanes_of_target(&target)
            .map(|lane| lane.id.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (ids(cutoff()), ids(Target::Gain(world.lead()))),
        (vec![a, c], vec![b])
    );
    assert!(
        ids(Target::Pan(world.lead())).is_empty() && ids(Target::Gain(world.bass())).is_empty()
    );
    let lane = project.lane(LaneId(c)).unwrap();
    assert_eq!(
        (lane.id, &lane.target, lane.points()),
        (LaneId(c), &cutoff(), &[lin(0, 0.25), hold(10, 0.75)][..])
    );
    assert!(project.lane(LaneId(9_999)).is_none() && project.dangling_lanes().is_empty());
    assert_eq!(
        project.lane_leaf(LaneId(a)),
        Some(param(world.inner(1), "cutoff"))
    );
    assert_eq!(
        project.lane_leaf(LaneId(b)),
        Some(Target::Gain(world.lead()))
    );
    assert_eq!(project.lane_leaf(LaneId(9_999)), None);
    let snapshot = project.snapshot();
    assert!(*project != before && snapshot == *project);
    world.run(edit(a, 0..1, &[lin(0, 0.75)]));
    assert!(snapshot != world.project);
}
