mod common;
#[path = "common/gen.rs"]
mod gen;
mod lanes_common;
#[path = "common/naive.rs"]
mod naive;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use std::collections::{BTreeMap, BTreeSet};

use gen::SplitMix64;
use lanes_common::{changes, lane_table, same_modulo_next_id};
use open::open_from_string;
use purloom_core::*;
use suite_common::{add_leaf, add_suite, key, synth};

const SEEDS: [u64; 8] = [1, 2, 3, 0xC0FFEE, 0xDEADBEEF, 7_777, 31_337, 0x5EED_5EED];
const STEPS: usize = 2_000;

fn unit(random: &mut SplitMix64) -> f64 {
    (random.next() >> 11) as f64 / (1u64 << 53) as f64
}

fn bounds(target: &Target) -> (f64, f64) {
    match target {
        Target::Param(_) => (0.0, 1.0),
        Target::Gain(_) => (0.0, 4.0),
        Target::Pan(_) => (-1.0, 1.0),
    }
}

fn resolves(project: &Project, target: &Target) -> bool {
    match target {
        Target::Param(addr) => project.resolve(addr).is_some(),
        Target::Gain(track) | Target::Pan(track) => project.tracks().iter().any(|t| t.id == *track),
    }
}

fn lane_diff(before: &Project, after: &Project) -> BTreeSet<u64> {
    let (a, b) = (before.lanes(), after.lanes());
    let changed = a
        .iter()
        .filter(|(id, lane)| b.get(id) != Some(lane))
        .map(|(id, _)| id.0);
    changed
        .chain(b.keys().filter(|id| !a.contains_key(id)).map(|id| id.0))
        .collect()
}

fn pick<T: Clone>(random: &mut SplitMix64, items: &[T]) -> Option<T> {
    (!items.is_empty()).then(|| items[random.choose(items.len())].clone())
}

fn device_ids(project: &Project) -> Vec<DeviceId> {
    fn walk(device: &Device, out: &mut Vec<DeviceId>) {
        out.push(device.id);
        device
            .inner
            .iter()
            .flat_map(|inner| &inner.nodes)
            .for_each(|node| walk(node, out));
    }
    let mut out = Vec::new();
    project
        .tracks()
        .iter()
        .flat_map(|track| &track.devices)
        .for_each(|device| walk(device, &mut out));
    out
}

fn target(project: &Project, random: &mut SplitMix64) -> Target {
    let tracks: Vec<TrackId> = project.tracks().iter().map(|track| track.id).collect();
    let track = pick(random, &tracks).unwrap_or(TrackId(9_999));
    let existing: Vec<Target> = project
        .lanes()
        .values()
        .map(|lane| lane.target.clone())
        .collect();
    let name = ["level", "cutoff", "res", "tune", "gain", "nope"][random.choose(6)];
    match random.choose(10) {
        0 | 1 => Target::Gain(track),
        2 => Target::Pan(track),
        3..=6 => Target::Param(Addr {
            device: pick(random, &device_ids(project)).unwrap_or(DeviceId(1)),
            key: key(name),
        }),
        7 => pick(random, &existing).unwrap_or(Target::Pan(track)),
        8 => Target::Param(Addr {
            device: DeviceId(9_000 + random.choose(3) as u64),
            key: key("level"),
        }),
        _ => Target::Gain(TrackId(9_999)),
    }
}

fn points(
    random: &mut SplitMix64,
    target: &Target,
    from: i64,
    until: i64,
    most: usize,
) -> Vec<LanePoint> {
    let (low, high) = bounds(target);
    let mut ticks: Vec<i64> = (0..random.choose(most + 1))
        .map(|_| from + random.choose((until - from).max(1) as usize) as i64)
        .collect();
    ticks.sort_unstable();
    ticks.dedup();
    let shape = |random: &mut SplitMix64| [Shape::Linear, Shape::Hold][random.choose(2)];
    let mut rows: Vec<LanePoint> = ticks
        .into_iter()
        .map(|tick| LanePoint {
            tick: Tick(tick),
            value: low + (high - low) * unit(random),
            shape: shape(random),
        })
        .collect();
    if !rows.is_empty() && random.choose(6) == 0 {
        let (at, other) = (random.choose(rows.len()), random.choose(rows.len()));
        match random.choose(8) {
            0 => rows[at].value = f64::NAN,
            1 => rows[at].value = high + 0.5,
            2 => rows[at].value = low - 0.5,
            3 => rows[at].tick = Tick(-1 - random.choose(10) as i64),
            4 => rows[at].tick = Tick(MAX_TIME + 1),
            5 => rows[at].tick = rows[other].tick,
            6 => rows[at].value = f64::INFINITY,
            _ => rows[at].value = -0.0,
        }
    }
    rows
}

fn lane_command(project: &Project, random: &mut SplitMix64) -> Command {
    let ids: Vec<LaneId> = project.lanes().keys().copied().collect();
    let existing = if random.choose(20) == 0 {
        Some(LaneId(8_888))
    } else {
        pick(random, &ids)
    };
    let Some(id) = existing.filter(|_| random.choose(8) != 0) else {
        let target = target(project, random);
        return Command::AddLane {
            points: points(random, &target, 0, 2_000, 5),
            target,
        };
    };
    let lane = project.lane(id);
    match (random.choose(7), lane) {
        (0, _) => Command::RemoveLane { id },
        (1, _) => Command::RetargetLane {
            id,
            target: if random.choose(4) == 0 {
                lane.map_or(Target::Gain(TrackId(1)), |l| l.target.clone())
            } else {
                target(project, random)
            },
        },
        (_, None) => Command::EditLane {
            id,
            remove: 0..0,
            insert: Vec::new(),
        },
        (_, Some(lane)) => {
            let held = lane.points();
            let start = random.choose(held.len() + 1);
            let end = start + random.choose(held.len() - start + 1);
            let from = if start > 0 {
                held[start - 1].tick.0 + 1
            } else {
                0
            };
            let until = if end < held.len() {
                held[end].tick.0
            } else {
                from + 2_000
            };
            let mut insert = if random.choose(10) == 0 {
                held[start..end].to_vec()
            } else {
                points(random, &lane.target, from, until, 4)
            };
            if random.choose(25) == 0 {
                insert.extend(held.first().copied());
            }
            let remove = if random.choose(12) == 0 {
                (held.len() + 1 + random.choose(2))..(held.len() + 1)
            } else {
                start..end
            };
            Command::EditLane { id, remove, insert }
        }
    }
}

fn suite_command(project: &Project, random: &mut SplitMix64) -> Command {
    let bogus = DeviceId(7_777);
    let all = device_ids(project);
    let tops: Vec<DeviceId> = project
        .tracks()
        .iter()
        .flat_map(|track| track.devices.iter().map(|device| device.id))
        .collect();
    let nested: Vec<DeviceId> = all
        .iter()
        .copied()
        .filter(|id| !tops.contains(id))
        .collect();
    let suites: Vec<DeviceId> = all
        .iter()
        .copied()
        .filter(|id| {
            project
                .device(*id)
                .is_some_and(|device| device.inner.is_some())
        })
        .collect();
    let tracks: Vec<TrackId> = project.tracks().iter().map(|track| track.id).collect();
    let owner = pick(random, &suites).unwrap_or(bogus);
    match random.choose(8) {
        0 | 1 => Command::RemoveNode {
            id: pick(random, &nested).unwrap_or(bogus),
        },
        2..=4 => {
            let suite = project
                .device(owner)
                .and_then(|device| device.inner.as_deref());
            let mut exposed = suite.map(|suite| suite.exposed.clone()).unwrap_or_default();
            let nodes: Vec<DeviceId> = suite
                .map(|suite| suite.nodes.iter().map(|node| node.id).collect())
                .unwrap_or_default();
            let (at, node) = (random.choose(exposed.len().max(1)), pick(random, &nodes));
            let target = key(["tune", "cutoff", "res", "gain", "nope"][random.choose(5)]);
            match (random.choose(3), node) {
                (0, _) if at < exposed.len() => drop(exposed.remove(at)),
                (1, Some(node)) if at < exposed.len() => {
                    (exposed[at].node, exposed[at].target) = (node, target)
                }
                _ => {}
            }
            Command::SetExposed { owner, exposed }
        }
        5 => Command::RemoveDevice {
            id: pick(random, &tops).unwrap_or(bogus),
        },
        6 => add_suite(pick(random, &tracks).unwrap_or(TrackId(1)), 0, synth()),
        _ => add_leaf(owner, "gain", &[("level", 0.5)]),
    }
}

fn note_command(project: &Project, random: &mut SplitMix64) -> Command {
    let tracks: Vec<TrackId> = project.tracks().iter().map(|track| track.id).collect();
    let clips: Vec<ClipId> = project.note_clips().keys().copied().collect();
    let note = |random: &mut SplitMix64| NewNote {
        start: Tick(random.choose(500) as i64),
        length: Tick(1 + random.choose(500) as i64),
        key: 60,
        velocity: 100,
    };
    match (random.choose(3), pick(random, &clips)) {
        (1, Some(clip)) => Command::AddNotes {
            clip,
            notes: vec![note(random), note(random)],
        },
        (2, Some(id)) => Command::RemoveNoteClip { id },
        _ => Command::AddNoteClip {
            track: pick(random, &tracks).unwrap_or(TrackId(1)),
            start: Tick(0),
            length: Tick(2_000),
        },
    }
}

fn start() -> Project {
    let mut project = gen::fixture(3).0;
    let (lead, other) = (project.tracks()[0].id, project.tracks()[1].id);
    project.apply(add_suite(lead, 0, synth())).unwrap();
    let (kind, params) = (
        suite_common::kind("gain"),
        BTreeMap::from([(key("level"), 0.5)]),
    );
    project
        .apply(Command::AddDevice {
            track: other,
            position: 0,
            kind,
            module_version: 1,
            enabled: true,
            params,
        })
        .unwrap();
    project
}

struct Entry {
    lanes: BTreeSet<u64>,
    created: Option<Vec<u64>>,
    projects: [Project; 2],
}

struct Stream {
    project: Project,
    history: History,
    random: SplitMix64,
    stacks: [Vec<Entry>; 2],
    seen: BTreeMap<String, usize>,
}

fn check_dangling(project: &Project, number: usize) -> bool {
    let oracle: Vec<(LaneId, Target)> = project
        .lanes()
        .values()
        .filter(|lane| !resolves(project, &lane.target))
        .map(|lane| (lane.id, lane.target.clone()))
        .collect();
    let listed: Vec<(LaneId, Target)> = project
        .dangling_lanes()
        .into_iter()
        .map(|entry| (entry.lane, entry.target))
        .collect();
    assert_eq!(listed, oracle, "step {number}");
    for lane in project.lanes().values() {
        assert_eq!(
            project.lane_leaf(lane.id).is_some(),
            resolves(project, &lane.target),
            "step {number}"
        );
    }
    !oracle.is_empty()
}

fn command(project: &Project, random: &mut SplitMix64, pure: bool) -> Command {
    match random.choose(20) {
        _ if !pure => gen::random_command(project, random, 0),
        0..=13 => lane_command(project, random),
        14..=16 => Command::Batch(
            (0..1 + random.choose(3))
                .map(|_| lane_command(project, random))
                .collect(),
        ),
        17 => note_command(project, random),
        _ => suite_command(project, random),
    }
}

fn is_lane_command(command: &Command) -> bool {
    matches!(
        command,
        Command::Batch(_)
            | Command::AddLane { .. }
            | Command::RemoveLane { .. }
            | Command::RetargetLane { .. }
            | Command::EditLane { .. }
    )
}

impl Stream {
    fn new(seed: u64) -> Self {
        Self {
            project: start(),
            history: History::with_limit(100_000),
            random: SplitMix64(seed),
            stacks: Default::default(),
            seen: BTreeMap::new(),
        }
    }

    fn bump(&mut self, what: impl Into<String>) {
        *self.seen.entry(what.into()).or_default() += 1;
    }

    fn step(&mut self, number: usize) {
        match self.random.choose(100) {
            0..=59 => self.apply_random(),
            60..=79 => self.replay(true),
            _ => self.replay(false),
        }
        validate_project(&self.project).unwrap();
        if check_dangling(&self.project, number) {
            self.bump("dangling state");
        }
        if number % 200 == 199 {
            let text = save_to_string(&self.project);
            let loaded = open_from_string(&text).unwrap();
            assert!(loaded == self.project && save_to_string(&loaded) == text);
            self.bump("saved");
        }
    }

    fn apply_random(&mut self) {
        let pure = self.random.choose(10) < 7;
        let command = command(&self.project, &mut self.random, pure);
        let lane_only = pure && is_lane_command(&command);
        let before = self.project.snapshot();
        let mut shadow = before.snapshot();
        let (mut touched, mut valid) = (BTreeSet::new(), true);
        let members = match &command {
            Command::Batch(members) => members.clone(),
            other => vec![other.clone()],
        };
        for member in members.into_iter().filter(|_| lane_only) {
            let prior = shadow.snapshot();
            valid &= shadow.apply(member).is_ok();
            touched.extend(lane_diff(&prior, &shadow));
        }
        let name = format!("{command:?}");
        let name = name.split(['(', ' ']).next().unwrap_or_default().to_owned();
        let Ok(got) = self.history.do_changes(&mut self.project, command) else {
            assert!(!(lane_only && valid) && self.project == before);
            return self.bump("rejected");
        };
        let created: Vec<u64> = (before.next_id()..self.project.next_id()).collect();
        if lane_only {
            assert!(valid && self.project == shadow, "{name}");
            assert_eq!(
                got,
                changes(&touched.iter().copied().collect::<Vec<_>>(), &created)
            );
            self.bump(if touched.is_empty() {
                "empty set"
            } else {
                "changed"
            });
            self.bump(name);
        } else {
            assert!(got.lanes.is_empty() && lane_table(&before) == lane_table(&self.project));
            self.bump("other");
        }
        let entry = Entry {
            lanes: touched,
            created: lane_only.then_some(created),
            projects: [before, self.project.snapshot()],
        };
        self.stacks[0].push(entry);
        self.stacks[1].clear();
    }

    fn replay(&mut self, undo: bool) {
        let got = if undo {
            self.history.undo_changes(&mut self.project)
        } else {
            self.history.redo_changes(&mut self.project)
        };
        let Some(entry) = self.stacks[usize::from(!undo)].pop() else {
            return assert!(got.unwrap().is_none());
        };
        let got = got
            .unwrap()
            .expect("the history holds the step the stream recorded");
        match &entry.created {
            Some(created) => {
                let lanes: Vec<u64> = entry.lanes.iter().copied().collect();
                assert_eq!(got, changes(&lanes, if undo { &[] } else { created }));
            }
            None => assert!(got.lanes.is_empty()),
        }
        assert!(same_modulo_next_id(
            &self.project,
            &entry.projects[usize::from(!undo)]
        ));
        self.stacks[usize::from(undo)].push(entry);
        self.bump(if undo { "undone" } else { "redone" });
    }

    fn finish(&mut self) {
        while self.history.redo(&mut self.project).unwrap() {}
        let end = self.project.snapshot();
        while self.history.undo(&mut self.project).unwrap() {
            validate_project(&self.project).unwrap();
        }
        assert!(same_modulo_next_id(&self.project, &start()) && self.project.lanes().is_empty());
        while self.history.redo(&mut self.project).unwrap() {}
        assert!(self.project == end);
    }
}

#[test]
fn seeded_command_streams_keep_every_invariant_and_every_change_set_equals_an_independent_diff() {
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for seed in SEEDS {
        let mut stream = Stream::new(seed);
        (0..STEPS).for_each(|number| stream.step(number));
        stream.finish();
        for (what, count) in stream.seen {
            *totals.entry(what).or_default() += count;
        }
    }
    let least = [
        ("changed", 1_800),
        ("empty set", 350),
        ("rejected", 1_800),
        ("other", 1_400),
        ("undone", 1_800),
        ("redone", 500),
        ("saved", 80),
        ("dangling state", 1_400),
        ("AddLane", 300),
        ("RemoveLane", 300),
        ("RetargetLane", 150),
        ("EditLane", 1_200),
        ("Batch", 240),
    ];
    for (what, count) in least {
        assert!(totals.get(what) >= Some(&count), "{what}: {totals:?}");
    }
}
