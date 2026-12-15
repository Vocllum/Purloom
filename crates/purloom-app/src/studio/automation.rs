use std::collections::BTreeMap;

use purloom_core::{
    Addr, Command, Device, Lane, LaneId, LanePoint, ParamKey, Project, Target, Tick, TrackId,
};

use super::{refused, Studio};
use crate::editor::Applied;
use crate::legacy_domain::display_text;

#[derive(Clone, Debug, PartialEq)]
pub struct AutomationTarget {
    pub target: Target,
    pub name: String,
    pub base: f64,
    pub lanes: Vec<LaneId>,
}

fn leaf(project: &Project, target: &Target) -> Option<Target> {
    match target {
        Target::Param(addr) => project.resolve(addr).map(Target::Param),
        Target::Gain(_) | Target::Pan(_) => Some(target.clone()),
    }
}

fn fallback(project: &Project, addr: &Addr) -> Option<f64> {
    let leaf = project.resolve(addr)?;
    let device = project.device(leaf.device)?;
    let registry = super::catalog::registry();
    let (kind, version) = (device.kind.as_str(), device.module_version);
    let param = registry
        .module(kind, version)?
        .description
        .params
        .get(leaf.key.as_str())?;
    if !param.is_live() {
        return None;
    }
    Some(
        device
            .params
            .get(&leaf.key)
            .copied()
            .unwrap_or_else(|| f64::from(param.spec().default_normalized().value())),
    )
}

struct Targets<'a> {
    project: &'a Project,
    lanes: BTreeMap<Target, Vec<LaneId>>,
    found: Vec<AutomationTarget>,
}

impl Targets<'_> {
    fn add(&mut self, target: Target, name: String, base: f64) {
        let Some(destination) = leaf(self.project, &target) else {
            return;
        };
        self.found.push(AutomationTarget {
            target,
            name: display_text(&name),
            base,
            lanes: self.lanes.get(&destination).cloned().unwrap_or_default(),
        });
    }

    fn param(&mut self, addr: Addr, name: String) {
        if let Some(value) = fallback(self.project, &addr) {
            self.add(Target::Param(addr), name, value);
        }
    }

    fn device(&mut self, device: &Device) {
        if let Some(suite) = &device.inner {
            for exposed in &suite.exposed {
                let addr = Addr {
                    device: device.id,
                    key: exposed.key.clone(),
                };
                self.param(addr, format!("{} · {}", suite.name, exposed.name));
            }
            for node in &suite.nodes {
                self.device(node);
            }
        } else if let Some(def) =
            super::catalog::registry().module(device.kind.as_str(), device.module_version)
        {
            for param in def.description.params.definitions() {
                if let Ok(key) = ParamKey::new(param.id().as_str()) {
                    let addr = Addr {
                        device: device.id,
                        key,
                    };
                    self.param(addr, format!("{} · {}", device.kind.as_str(), param.name()));
                }
            }
        }
    }
}

fn lane_at(project: &Project, target: &Target) -> Option<LaneId> {
    let target = leaf(project, target)?;
    project
        .lanes()
        .keys()
        .copied()
        .find(|id| project.lane_leaf(*id).as_ref() == Some(&target))
}

fn point_range(lane: &Lane, tick: Tick) -> std::ops::Range<usize> {
    let points = lane.points();
    let start = points.partition_point(|point| point.tick < tick);
    let end = start + usize::from(points.get(start).is_some_and(|point| point.tick == tick));
    start..end
}

impl Studio {
    pub(crate) fn discard_editor_gesture(&mut self) -> Applied {
        self.edit(|_, project, history| {
            if let Err(error) = history.cancel_group(project) {
                return Applied::failed(&error);
            }
            Applied {
                changed: true,
                changes: purloom_core::ChangeSet {
                    global: true,
                    ..Default::default()
                },
                ..Default::default()
            }
        })
    }

    pub fn automation_targets(&self, track: TrackId) -> Vec<AutomationTarget> {
        let Some(track) = self
            .project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            return Vec::new();
        };
        let mut targets = Targets {
            project: &self.project,
            lanes: BTreeMap::new(),
            found: Vec::new(),
        };
        for &id in self.project.lanes().keys() {
            if let Some(target) = self.project.lane_leaf(id) {
                targets.lanes.entry(target).or_default().push(id);
            }
        }
        targets.add(
            Target::Gain(track.id),
            "Gain".to_owned(),
            f64::from(track.mix.gain),
        );
        targets.add(
            Target::Pan(track.id),
            "Pan".to_owned(),
            f64::from(track.mix.pan),
        );
        for device in &track.devices {
            targets.device(device);
        }
        targets.found
    }

    pub fn set_automation_point(&mut self, target: Target, point: LanePoint) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if matches!(&target, Target::Param(addr) if fallback(&self.project, addr).is_none()) {
            return Applied::failed(&"the parameter is not available for automation");
        }
        let command = match lane_at(&self.project, &target).and_then(|id| self.project.lane(id)) {
            Some(lane) => Command::EditLane {
                id: lane.id,
                remove: point_range(lane, point.tick),
                insert: vec![point],
            },
            None => Command::AddLane {
                target,
                points: vec![point],
            },
        };
        self.commit(command)
    }

    pub fn remove_automation_point(&mut self, id: LaneId, tick: Tick) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(lane) = self.project.lane(id) else {
            return Applied::failed(&purloom_core::Error::MissingLane(id));
        };
        let remove = point_range(lane, tick);
        if remove.is_empty() {
            return Applied::default();
        }
        self.commit(Command::EditLane {
            id,
            remove,
            insert: Vec::new(),
        })
    }
}
