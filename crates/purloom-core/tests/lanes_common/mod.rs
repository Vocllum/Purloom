#![allow(dead_code)]

use std::collections::BTreeMap;
use std::ops::Range;

use purloom_core::*;

use crate::suite_common::{key, kind, project_with_synth, TOP, TRACK};

pub use crate::suite_common::SplitMix64;

pub fn unit(random: &mut SplitMix64) -> f64 {
    (random.next() >> 11) as f64 / (1u64 << 53) as f64
}
pub fn pt(tick: i64, value: f64, shape: Shape) -> LanePoint {
    LanePoint {
        tick: Tick(tick),
        value,
        shape,
    }
}
pub fn lin(tick: i64, value: f64) -> LanePoint {
    pt(tick, value, Shape::Linear)
}
pub fn hold(tick: i64, value: f64) -> LanePoint {
    pt(tick, value, Shape::Hold)
}
pub fn param(device: DeviceId, name: &str) -> Target {
    Target::Param(Addr {
        device,
        key: key(name),
    })
}
pub fn cutoff() -> Target {
    param(TOP, "cutoff")
}
pub fn add(target: Target, points: &[LanePoint]) -> Command {
    Command::AddLane {
        target,
        points: points.to_vec(),
    }
}
pub fn remove(id: u64) -> Command {
    Command::RemoveLane { id: LaneId(id) }
}
pub fn retarget(id: u64, target: Target) -> Command {
    Command::RetargetLane {
        id: LaneId(id),
        target,
    }
}
pub fn edit(id: u64, remove: Range<usize>, insert: &[LanePoint]) -> Command {
    Command::EditLane {
        id: LaneId(id),
        remove,
        insert: insert.to_vec(),
    }
}
pub fn changes(lanes: &[u64], created: &[u64]) -> ChangeSet {
    ChangeSet {
        lanes: lanes.iter().map(|&id| LaneId(id)).collect(),
        created: created.to_vec(),
        ..ChangeSet::default()
    }
}
pub fn points_of(project: &Project, id: u64) -> Vec<LanePoint> {
    project.lanes()[&LaneId(id)].points().to_vec()
}
pub fn lane_table(project: &Project) -> BTreeMap<u64, (Target, Vec<LanePoint>)> {
    project
        .lanes()
        .values()
        .map(|lane| (lane.id.0, (lane.target.clone(), lane.points().to_vec())))
        .collect()
}

pub fn same_modulo_next_id(left: &Project, right: &Project) -> bool {
    crate::suite_common::same_modulo_next_id(left, right)
        && left.note_clips() == right.note_clips()
        && left.lanes() == right.lanes()
        && left.meter_map() == right.meter_map()
        && left.preferred_sample_rate() == right.preferred_sample_rate()
}

pub struct World {
    pub project: Project,
    pub history: History,
}

impl World {
    pub fn new() -> Self {
        let (project, history, _, _) = project_with_synth();
        let mut world = Self { project, history };
        world.run(Command::AddTrack {
            name: "Bass".to_owned(),
        });
        let (track, params) = (world.bass(), BTreeMap::from([(key("level"), 0.5)]));
        world.run(Command::AddDevice {
            track,
            position: 0,
            kind: kind("gain"),
            module_version: 1,
            enabled: true,
            params,
        });
        world
    }

    pub fn lead(&self) -> TrackId {
        TRACK
    }
    pub fn bass(&self) -> TrackId {
        self.project.tracks()[1].id
    }
    pub fn leaf(&self) -> DeviceId {
        self.project.tracks()[1].devices[0].id
    }
    pub fn inner(&self, index: usize) -> DeviceId {
        self.project
            .device(TOP)
            .unwrap()
            .inner
            .as_deref()
            .unwrap()
            .nodes[index]
            .id
    }
    pub fn next_lane(&self) -> u64 {
        self.project.next_id()
    }

    pub fn run(&mut self, command: Command) -> ChangeSet {
        let changes = self.history.do_changes(&mut self.project, command).unwrap();
        validate_project(&self.project).unwrap();
        changes
    }

    pub fn lane(&mut self, target: Target, points: &[LanePoint]) -> u64 {
        self.run(add(target, points)).created[0]
    }

    pub fn roundtrip(&mut self, command: Command, expected: ChangeSet) {
        let (before, len) = (self.project.snapshot(), self.history.undo_len());
        assert_eq!(self.run(command), expected);
        let after = self.project.snapshot();
        let undone = self
            .history
            .undo_changes(&mut self.project)
            .unwrap()
            .unwrap();
        assert!(
            same_modulo_next_id(&self.project, &before)
                && self.project.next_id() == after.next_id()
        );
        validate_project(&self.project).unwrap();
        assert_eq!(
            undone,
            ChangeSet {
                created: Vec::new(),
                ..expected.clone()
            }
        );
        let redone = self
            .history
            .redo_changes(&mut self.project)
            .unwrap()
            .unwrap();
        assert!(self.project == after && self.history.undo_len() == len + 1);
        assert_eq!(redone, expected);
    }

    pub fn apply(&mut self, command: Command) -> Applied {
        self.project.apply(command).unwrap()
    }

    pub fn fails(&mut self, command: Command, expected: &str) {
        let before = self.project.snapshot();
        let (undo_len, redo_len) = (self.history.undo_len(), self.history.redo_len());
        let error = self
            .history
            .do_(&mut self.project, command.clone())
            .unwrap_err();
        assert!(self.project == before && self.project.next_id() == before.next_id());
        assert_eq!(
            (self.history.undo_len(), self.history.redo_len()),
            (undo_len, redo_len)
        );
        validate_project(&self.project).unwrap();
        let error = format!("{error:?}");
        assert!(error.starts_with(expected), "{command:?}: {error}");
    }
}
