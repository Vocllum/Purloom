mod upgrade_common;

use std::collections::BTreeMap;

use purloom_core::*;
use purloom_devices::{Dir, Domain, ModuleMigration, ModuleRegistry, Unit};
use purloom_engine::{
    plan_expand_report, plan_upgrade, plan_upgrade_report, plan_upgrade_to, Dropped,
};
use upgrade_common::*;

const FILTER: &str = "test.filter";
const ROWS: [(i64, f64); 2] = [(0, 0.25), (240, 0.75)];
const HERTZ: [f64; 2] = [0.314358825, 0.763002763];
const ONE: [(i64, f64); 1] = [(0, 0.5)];

type Rows = BTreeMap<LaneId, (Target, Vec<LanePoint>)>;

struct Bench {
    project: Project,
    history: History,
}

impl Bench {
    fn of<T>((project, history, built): (Project, History, T)) -> (Self, T) {
        (Self { project, history }, built)
    }

    fn run(&mut self, command: Command) {
        self.history.do_(&mut self.project, command).unwrap();
    }

    fn lane(&mut self, device: DeviceId, name: &str, rows: &[(i64, f64)]) -> LaneId {
        let command = Command::AddLane {
            target: target(device, name),
            points: points(rows),
        };
        let changes = self.history.do_changes(&mut self.project, command);
        LaneId(changes.unwrap().created[0])
    }

    fn settle(&mut self, command: Command) -> Project {
        let (before, steps) = (self.project.snapshot(), self.history.undo_len());
        self.run(command);
        validate_project(&self.project).unwrap();
        let after = self.project.snapshot();
        assert_eq!(self.history.undo_len(), steps + 1);
        assert!(self.history.undo(&mut self.project).unwrap());
        assert!(self.project.tracks() == before.tracks() && self.project.lanes() == before.lanes());
        assert_eq!(self.project.next_id(), after.next_id());
        assert!(self.history.redo(&mut self.project).unwrap());
        assert!(self.project == after);
        after
    }
}

fn target(device: DeviceId, name: &str) -> Target {
    Target::Param(addr(device.0, name))
}

fn points(rows: &[(i64, f64)]) -> Vec<LanePoint> {
    let line = |&(tick, value)| LanePoint {
        tick: Tick(tick),
        value,
        shape: Shape::Linear,
    };
    rows.iter().map(line).collect()
}

fn rows_of(project: &Project) -> Rows {
    let row = |lane: &Lane| (lane.id, (lane.target.clone(), lane.points().to_vec()));
    project.lanes().values().map(row).collect()
}

fn moved(rows: &mut Rows, lane: LaneId, to: Target) {
    rows.get_mut(&lane).unwrap().0 = to;
}

fn valued(rows: &mut Rows, lane: LaneId, values: &[f64]) {
    let points = rows.get_mut(&lane).unwrap().1.iter_mut();
    for (point, value) in points.zip(values) {
        point.value = *value;
    }
}

fn assert_rows(project: &Project, expected: &Rows) {
    let got = rows_of(project);
    assert!(got.keys().eq(expected.keys()));
    for (lane, (target, points)) in expected {
        let (now_target, now) = &got[lane];
        assert_eq!(now_target, target, "{lane:?}");
        assert_eq!(now.len(), points.len(), "{lane:?}");
        for (new, old) in now.iter().zip(points) {
            assert_eq!((new.tick, new.shape), (old.tick, old.shape), "{lane:?}");
            close(new.value, old.value);
        }
    }
}

fn gone(lane: LaneId, device: DeviceId, name: &str) -> Dropped {
    Dropped::Lane {
        lane,
        device,
        key: key(name),
    }
}

fn cut(lane: LaneId, device: DeviceId, name: &str) -> Dropped {
    Dropped::LaneClamped {
        lane,
        device,
        key: key(name),
    }
}

fn lane_drops(dropped: &[Dropped]) -> Vec<Dropped> {
    let lane = |e: &Dropped| matches!(e, Dropped::Lane { .. } | Dropped::LaneClamped { .. });
    let first = dropped.iter().position(lane).unwrap_or(dropped.len());
    assert!(dropped[first..].iter().all(lane), "{dropped:?}");
    dropped[first..].to_vec()
}

fn lane_steps(command: &Command) -> Vec<(LaneId, &'static str)> {
    let Command::Batch(commands) = command else {
        panic!("not a batch: {command:?}");
    };
    assert!(matches!(commands[0], Command::ReplaceInstance { .. }));
    let step = |command: &Command| match command {
        Command::RetargetLane { id, .. } => (*id, "retarget"),
        Command::EditLane { id, .. } => (*id, "edit"),
        other => panic!("not a lane step: {other:?}"),
    };
    commands[1..].iter().map(step).collect()
}

fn dangling(project: &Project) -> Vec<LaneId> {
    let lanes = project.dangling_lanes();
    lanes.iter().map(|lane| lane.lane).collect()
}

#[derive(Clone, Copy)]
enum Fate {
    Gone,
    To(&'static str, &'static [f64], bool),
}
use Fate::*;

type Case = (&'static str, &'static str, &'static [(i64, f64)], Fate);

const RENAMED: &str = "test.renamed";
const CHAIN: &str = "test.chain";
const NARROW: &str = "test.narrow";
const DB: [(i64, f64); 4] = [(0, 0.5), (96, 0.9), (192, 0.1), (288, 0.375)];
const DB_OUT: [f64; 4] = [0.5, 1.0, 0.0, 0.25];

const LEAVES: [Case; 11] = [
    (FILTER, "res", &ROWS, To("resonance", &[], false)),
    (FILTER, "extra", &ROWS, To("extra", &[], false)),
    (FILTER, "legacy", &ROWS, Gone),
    (FILTER, "freq", &ROWS, To("freq", &HERTZ, false)),
    (FILTER, "gain_db", &DB, To("gain_db", &DB_OUT, true)),
    (FILTER, "legacy", &ROWS, Gone),
    (FILTER, "time", &ONE, To("time", &[0.9088073], false)),
    (RENAMED, "loud", &[(0, 0.9)], To("gain", &[1.0], true)),
    (RENAMED, "loud", &[(0, 0.4)], To("gain", &[0.3], false)),
    (CHAIN, "a", &[(0, 0.8)], To("c", &[0.08], false)),
    (NARROW, "a", &ONE, To("c", &[0.1], true)),
];

fn narrow_registry() -> ModuleRegistry {
    let mut registry = registry();
    for (version, name, max) in [(1, "a", 10.0), (2, "b", 1.0), (3, "c", 10.0)] {
        let params = vec![linear(name, name, Unit::Unitless, (0.0, max, 0.0))];
        let audio = |id, dir| desc_port(id, Domain::Audio, dir, 2, false);
        let ports = vec![audio("in", Dir::In), audio("out", Dir::Out)];
        let module = described(NARROW, version, ports, params);
        registry.register_module(module).unwrap();
    }
    for (from, to, renames) in [(1, 2, vec![("a", "b")]), (2, 3, vec![("b", "c")])] {
        let row = ModuleMigration {
            renames,
            ..ModuleMigration::default()
        };
        registry.register_migration(NARROW, from, to, row);
    }
    registry
}

#[test]
fn a_leaf_upgrade_follows_its_lanes_by_the_migration_and_leaves_every_other_lane_alone() {
    let registry = narrow_registry();
    for group in LEAVES.chunk_by(|left, right| left.0 == right.0) {
        let kind = group[0].0;
        let params: Vec<(&str, f64)> = group.iter().map(|c| (c.1, 0.5)).collect();
        let gain = ("purloom.gain", 1, NONE);
        let (mut bench, ids) = Bench::of(on_track(&[(kind, 1, &params[..]), gain, gain]));
        let (id, other, removed) = (ids[0], ids[1], ids[2]);
        let track = bench.project.tracks()[0].id;
        for target in [Target::Gain(track), Target::Pan(track)] {
            let points = points(&ROWS);
            bench.run(Command::AddLane { target, points });
        }
        bench.lane(removed, group[0].1, &ROWS);
        bench.run(Command::RemoveDevice { id: removed });
        assert_eq!(dangling(&bench.project).len(), 1);
        group.iter().for_each(|c| _ = bench.lane(other, c.1, c.2));
        let command = plan_upgrade(&bench.project, id, &registry).unwrap();
        assert!(matches!(command, Command::ReplaceInstance { .. }));
        let mine: Vec<LaneId> = group.iter().map(|c| bench.lane(id, c.1, c.2)).collect();
        let mut expected = rows_of(&bench.project);
        let (mut steps, mut reports) = (Vec::new(), Vec::new());
        for (&lane, &(_, name, _, fate)) in mine.iter().zip(group) {
            match fate {
                Gone => reports.push(gone(lane, id, name)),
                To(to, values, clamped) => {
                    if to != name {
                        steps.push((lane, "retarget"));
                        moved(&mut expected, lane, target(id, to));
                    }
                    if !values.is_empty() {
                        steps.push((lane, "edit"));
                        valued(&mut expected, lane, values);
                    }
                    if clamped {
                        reports.push(cut(lane, id, to));
                    }
                }
            }
        }
        let planned = plan_upgrade_report(&bench.project, id, &registry).unwrap();
        assert_eq!(lane_steps(&planned.command), steps, "{kind}");
        assert_eq!(lane_drops(&planned.dropped), reports, "{kind}");
        assert_rows(&bench.settle(planned.command), &expected);
    }
}

fn v1() -> Suite {
    let filter = [("freq", 0.5), ("res", 0.2), ("legacy", 0.7)];
    Suite {
        nodes: vec![
            leaf(1, "test.osc", 1, &[("tune", 0.5)]),
            leaf(2, FILTER, 1, &filter),
            leaf(3, "test.amp", 1, &[("gain", 0.75)]),
            leaf(4, "test.noise", 1, &[("gain", 0.25)]),
        ],
        exposed: vec![
            exposed("cutoff", 2, "freq"),
            exposed("leg", 2, "legacy"),
            exposed("noise", 4, "gain"),
            exposed("res", 2, "res"),
            exposed("drive", 2, "gain_db"),
        ],
        origin: origin("test.synth", 1),
        ..Suite::default()
    }
}

fn rack() -> (Bench, [DeviceId; 4], [LaneId; 11]) {
    let (mut bench, top) = Bench::of(project_with(v1()));
    bench.run(add_node(top, "test.lfo", &[("rate", 0.4)]));
    let nodes = &suite_of(&bench.project, top).nodes;
    let [osc, fx, amp, noise, lfo] = [0, 1, 2, 3, 4].map(|at| nodes[at].id);
    let owners = [fx, amp, fx, lfo, osc, top, top, fx, noise, top, top];
    let names = "res gain freq rate tune cutoff leg legacy gain noise res".split(' ');
    let names: Vec<&str> = names.collect();
    let lanes = std::array::from_fn(|at| bench.lane(owners[at], names[at], &ROWS));
    (bench, [top, fx, amp, noise], lanes)
}

#[test]
fn a_suite_upgrade_retargets_the_lanes_of_matched_nodes_and_reports_those_it_cannot_keep() {
    let (mut bench, [top, filter, amp, noise], lanes) = rack();
    let [res, gain, freq, _, _, cutoff, leg, legacy, dead, shown, named] = lanes;
    let mut expected = rows_of(&bench.project);
    moved(&mut expected, res, target(filter, "resonance"));
    moved(&mut expected, gain, target(amp, "level"));
    valued(&mut expected, freq, &HERTZ);
    valued(&mut expected, cutoff, &HERTZ);
    let planned = plan_upgrade_to(&bench.project, top, &v2_def(), &registry()).unwrap();
    assert!(planned.dropped.contains(&Dropped::Node(noise)));
    let reports = [
        gone(legacy, filter, "legacy"),
        gone(leg, top, "leg"),
        gone(dead, noise, "gain"),
        gone(shown, top, "noise"),
    ];
    assert_eq!(lane_drops(&planned.dropped), reports);
    let after = bench.settle(planned.command);
    assert_rows(&after, &expected);
    assert_eq!(after.lane_leaf(named), Some(target(filter, "resonance")));
    assert_eq!(dangling(&after), [leg, dead, shown]);
}

#[test]
fn a_nested_leaf_upgrade_follows_the_lanes_of_its_exposures_and_keeps_their_addresses() {
    let (mut bench, [top, filter, ..], lanes) = rack();
    let [res, _, freq, _, _, cutoff, leg, legacy, _, _, named] = lanes;
    let drive = bench.lane(top, "drive", &[(0, 0.9), (96, 0.5)]);
    let mut expected = rows_of(&bench.project);
    moved(&mut expected, res, target(filter, "resonance"));
    valued(&mut expected, freq, &HERTZ);
    valued(&mut expected, cutoff, &HERTZ);
    valued(&mut expected, drive, &[1.0, 0.5]);
    let planned = plan_upgrade_report(&bench.project, filter, &registry()).unwrap();
    assert_eq!(lane_steps(&planned.command).len(), 4);
    let reports = [
        gone(legacy, filter, "legacy"),
        cut(drive, top, "drive"),
        gone(leg, top, "leg"),
    ];
    assert_eq!(lane_drops(&planned.dropped), reports);
    let after = bench.settle(planned.command);
    assert_rows(&after, &expected);
    for (lane, name) in [(cutoff, "freq"), (named, "resonance"), (drive, "gain_db")] {
        assert_eq!(after.lane_leaf(lane), Some(target(filter, name)));
    }
    assert_eq!(dangling(&after), [leg]);
}

#[test]
fn expand_keeps_every_lane_resolving_and_reports_a_key_no_exposure_covers() {
    let params = [("freq", 0.5), ("resonance", 0.25), ("extra", 0.5)];
    let (mut bench, ids) = Bench::of(on_track(&[(FILTER, 2, &params)]));
    let id = ids[0];
    let [freq, resonance, extra] = ["freq", "resonance", "extra"].map(|n| bench.lane(id, n, &ONE));
    let before = rows_of(&bench.project);
    let planned = plan_expand_report(&bench.project, id, &registry()).unwrap();
    assert!(matches!(planned.command, Command::ReplaceInstance { .. }));
    assert_eq!(planned.dropped, [gone(extra, id, "extra")]);
    let after = bench.settle(planned.command);
    assert_rows(&after, &before);
    let inner = suite_of(&after, id).nodes[0].id;
    assert_eq!(after.lane_leaf(freq), Some(target(inner, "freq")));
    assert_eq!(after.lane_leaf(resonance), Some(target(inner, "resonance")));
    assert_eq!(after.lane_leaf(extra), None);
}

#[test]
fn a_rename_row_to_an_invalid_key_is_refused_as_core_only_when_a_lane_sits_on_the_key() {
    let (mut bench, [top, _, amp, _], _) = rack();
    let hostile = def(2, v2_def().suite.0, vec![rename(1, 3, "ghost", "bad key!")]);
    let plan = |project: &Project| plan_upgrade_to(project, top, &hostile, &registry());
    assert_eq!(label(&plan(&bench.project)), "ok");
    bench.lane(amp, "ghost", &ONE);
    let refused = refusal(&plan(&bench.project));
    assert_eq!(refused, "InvariantViolation(ParamKey)");
}

#[test]
fn a_batch_with_a_lane_step_that_the_dry_run_refuses_gives_the_error_of_core_and_changes_nothing() {
    let suite = lone(vec![node(1, FILTER, 1, &[("res", 0.5)], 1)], 1);
    let (mut bench, top) = Bench::of(project_with(suite));
    for _ in 1..MAX_SUITE_NODES {
        bench.run(add_node(top, "test.lfo", &[]));
    }
    bench.lane(suite_of(&bench.project, top).nodes[0].id, "res", &ONE);
    let before = bench.project.snapshot();
    let wanted = |count: u64| {
        let nodes = (1..=count).map(|id| leaf(id, FILTER, 2, &[])).collect();
        plan_upgrade_to(&bench.project, top, &plain_def(2, nodes), &registry())
    };
    assert_eq!(lane_steps(&wanted(1).unwrap().command).len(), 1);
    let grows = wanted(2);
    assert!(refusal(&grows).starts_with("LimitExceeded"), "{grows:?}");
    assert!(bench.project == before);
}

#[test]
fn a_lane_on_a_port_of_a_kept_nested_suite_stays_even_when_a_row_renames_that_name() {
    let inside = Suite {
        nodes: vec![leaf(3, "test.osc", 1, &[("tune", 0.1)])],
        ports: vec![port("fx", PortDomain::Control, PortDir::In, 1)],
        ..Suite::default()
    };
    let old = lone(vec![suite_node(2, 5, inside.clone())], 1);
    let (mut bench, top) = Bench::of(project_with(old));
    let nested = suite_of(&bench.project, top).nodes[0].id;
    bench.lane(nested, "fx", &ONE);
    let before = rows_of(&bench.project);
    let wanted = SuiteDef {
        renames: vec![rename(1, 5, "fx", "fx2")],
        ..plain_def(2, vec![suite_node(5, 0, inside)])
    };
    let planned = plan_upgrade_to(&bench.project, top, &wanted, &registry()).unwrap();
    assert!(lane_drops(&planned.dropped).is_empty());
    let after = bench.settle(planned.command);
    assert_rows(&after, &before);
    assert!(dangling(&after).is_empty());
}

const KINDS: [(&str, &[&str]); 3] = [
    (FILTER, &["res", "freq", "legacy", "extra", "gain_db"]),
    (CHAIN, &["a", "extra"]),
    (RENAMED, &["loud", "extra"]),
];
const LANE_KEYS: &str = "res freq legacy extra gain_db a b loud resonance audio_in";

fn renamed(kind: &str, name: &str) -> String {
    match (kind, name) {
        (FILTER, "res") => "resonance",
        (CHAIN, "a" | "b") => "c",
        (RENAMED, "loud") => "gain",
        _ => name,
    }
    .to_owned()
}

fn converted(kind: &str, name: &str, value: f64) -> f64 {
    let decibels = || lin_normalized(-24.0 + 48.0 * value, -12.0, 12.0).clamp(0.0, 1.0);
    match (kind, name) {
        (FILTER, "freq") => exp_normalized(exp_actual(value, 20.0, 20_000.0), 10.0, 22_050.0),
        (FILTER, "gain_db") | (RENAMED, "loud") => decibels(),
        (CHAIN, "a" | "b") => value / 10.0,
        _ => value,
    }
}

#[test]
fn seeded_projects_keep_every_lane_attached_and_each_upgrade_is_one_exact_undo_step() {
    let (registry, mut random) = (registry(), SplitMix(0x1A4E_0002));
    let first = |points: &[LanePoint]| points.first().map(|point| point.value);
    let (keys, mut seen) = (LANE_KEYS.split(' ').collect::<Vec<_>>(), [0; 4]);
    for _ in 0..400 {
        let kinds: Vec<(&str, Vec<(&str, f64)>)> = (0..1 + random.below(4))
            .map(|_| {
                let (kind, names) = KINDS[random.below(3) as usize];
                let keep =
                    |&name| (random.below(3) > 0).then(|| (name, random.below(9) as f64 / 8.0));
                (kind, names.iter().filter_map(keep).collect())
            })
            .collect();
        let specs: Vec<Spec> = (kinds.iter())
            .map(|(kind, set)| (*kind, 1, set.as_slice()))
            .collect();
        let (mut bench, ids) = Bench::of(on_track(&specs));
        for &id in &ids {
            for _ in 0..random.below(4) {
                let name = keys[random.below(keys.len() as u64) as usize];
                let count = random.below(4) as i64;
                let mut rows: Vec<(i64, f64)> = (0..count)
                    .map(|n| (n, random.below(9) as f64 / 8.0))
                    .collect();
                let stored = bench.project.device(id).unwrap().params.get(&key(name));
                if let (Some(value), Some(row)) = (stored.copied(), rows.first_mut()) {
                    row.1 = value;
                }
                bench.lane(id, name, &rows);
            }
        }
        for (&id, &(kind, _)) in ids.iter().zip(&kinds) {
            let before = bench.project.snapshot();
            let planned = plan_upgrade_report(&bench.project, id, &registry).unwrap();
            assert!(bench.project == before);
            let again = plan_upgrade_report(&bench.project, id, &registry).unwrap();
            assert_eq!(again, planned);
            let after = bench.settle(planned.command.clone());
            let (was, is) = (before.device(id).unwrap(), after.device(id).unwrap());
            let (mut expected, mut dropped) = (rows_of(&before), Vec::new());
            for lane in before.lanes().values() {
                let Target::Param(addr) = &lane.target else {
                    unreachable!("only parameter lanes are built here")
                };
                if addr.device != id {
                    continue;
                }
                let (old, name) = (addr.key.as_str(), renamed(kind, addr.key.as_str()));
                let values: Vec<f64> = (lane.points().iter())
                    .map(|point| converted(kind, old, point.value))
                    .collect();
                moved(&mut expected, lane.id, target(id, &name));
                valued(&mut expected, lane.id, &values);
                seen[0] += usize::from(old != name);
                let dropped_key = kind == FILTER && old == "legacy";
                if dropped_key {
                    dropped.push(lane.id);
                }
                let stored = was.params.get(&addr.key).copied();
                if !dropped_key && stored.is_some() && stored == first(lane.points()) {
                    let param = is.params.get(&key(&name)).copied();
                    assert_eq!(param, first(after.lanes()[&lane.id].points()));
                    seen[2] += 1;
                    seen[3] += usize::from(param != stored);
                }
            }
            assert_rows(&after, &expected);
            let reports = planned.dropped.iter().filter_map(|entry| match entry {
                Dropped::Lane { lane, .. } => Some(*lane),
                _ => None,
            });
            assert_eq!(reports.collect::<Vec<_>>(), dropped);
            seen[1] += dropped.len();
        }
    }
    let [moved, reported, linked, shifted] = seen;
    let enough = moved > 100 && reported > 25 && linked > 50 && shifted > 20;
    assert!(enough, "{seen:?}");
}
