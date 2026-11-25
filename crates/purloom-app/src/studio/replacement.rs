use std::collections::BTreeMap;

use purloom_audio_io::AssetStore;
use purloom_core::{
    Addr, Command, Device, DeviceId, Error, IdMode, Lane, ModuleKind, ParamKey, PortDir,
    PortDomain, Project, Suite, SuiteDef, Target, TrackId, SUITE_KIND,
};
use purloom_devices::{Dir, Domain, ParameterDefinition};
use purloom_engine::{compile, ParamMap, ROOT_AUDIO_OUT, ROOT_NOTES};

use super::catalog::{registry, suite};
use super::{BrowserId, Studio};
use crate::editor::Applied;
use crate::lifecycle::Generation;

impl Studio {
    pub(crate) fn replace_browser_device(
        &mut self,
        generation: Generation,
        track: TrackId,
        device: DeviceId,
        selection: &BrowserId,
    ) -> Result<Applied, Vec<String>> {
        if generation != self.generation() || !self.is_open() {
            return Err(problem("The project changed. Select the device again."));
        }
        if self.lifecycle.busy() || self.question().is_some() {
            return Err(problem(
                "Wait for the current project operation before replacing a device.",
            ));
        }
        if self.editor().busy() {
            return Err(problem(
                "Finish the current edit before replacing a device.",
            ));
        }
        let definition = suite(selection)
            .ok_or_else(|| problem("Choose an available factory device in the Browser."))?;
        let rate = self
            .audio()
            .and_then(|status| status.rate)
            .unwrap_or_else(|| self.project().preferred_sample_rate());
        let command = plan(self.project(), track, device, definition, rate)?;
        let applied = self.commit(command);
        if applied.changed {
            Ok(applied)
        } else {
            Err(problem(
                applied
                    .message
                    .as_deref()
                    .unwrap_or("The project could not replace this device."),
            ))
        }
    }
}

fn problem(text: &str) -> Vec<String> {
    vec![text.to_owned()]
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DeviceRole {
    audio_input: bool,
    notes_input: bool,
}

fn role(device: &Device) -> Option<DeviceRole> {
    if let Some(suite) = &device.inner {
        if device.kind.as_str() != SUITE_KIND || device.module_version == 0 {
            return None;
        }
        let port = |key, dir, domain| {
            suite
                .ports
                .iter()
                .any(|p| p.key.as_str() == key && p.dir == dir && p.domain == domain)
        };
        return port(ROOT_AUDIO_OUT, PortDir::Out, PortDomain::Audio).then(|| DeviceRole {
            audio_input: suite
                .ports
                .iter()
                .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Audio),
            notes_input: port(ROOT_NOTES, PortDir::In, PortDomain::Event),
        });
    }
    let module = registry().module(device.kind.as_str(), device.module_version)?;
    let ports = &module.description.ports;
    ports
        .iter()
        .any(|p| p.dir == Dir::Out && p.domain == Domain::Audio)
        .then(|| DeviceRole {
            audio_input: ports
                .iter()
                .any(|p| p.dir == Dir::In && p.domain == Domain::Audio),
            notes_input: ports.iter().any(|p| {
                p.id.as_str() == ROOT_NOTES && p.dir == Dir::In && p.domain == Domain::Event
            }),
        })
}

fn factory_controls(project: &Project, device: &Device) -> bool {
    let Some(inner) = &device.inner else {
        return registry()
            .module(device.kind.as_str(), device.module_version)
            .is_some_and(|module| {
                device
                    .params
                    .keys()
                    .all(|key| module.description.params.get(key.as_str()).is_some())
            });
    };
    inner.exposed.iter().all(|alias| {
        project
            .resolve(&Addr {
                device: device.id,
                key: alias.key.clone(),
            })
            .and_then(|leaf| parameter(project.device(leaf.device)?, &leaf.key))
            .is_some()
    }) && inner
        .nodes
        .iter()
        .all(|node| factory_controls(project, node))
}

fn original_scope(
    old: &Device,
    new: Option<&Device>,
    devices: &mut BTreeMap<DeviceId, Option<DeviceId>>,
) {
    let new = new.filter(|new| {
        old.kind == new.kind
            && old.module_version == new.module_version
            && match (&old.inner, &new.inner) {
                (Some(old), Some(new)) => old.origin == new.origin,
                (None, None) => true,
                _ => false,
            }
    });
    devices.insert(old.id, new.map(|node| node.id));
    let Some(inner) = &old.inner else {
        return;
    };
    let next = new.and_then(|node| node.inner.as_deref());
    for node in &inner.nodes {
        let counterpart = next.and_then(|next| {
            let mut old_defs = inner.nodes.iter().filter(|other| other.def == node.def);
            if node.def == 0 || old_defs.nth(1).is_some() {
                return None;
            }
            let mut new_defs = next.nodes.iter().filter(|other| other.def == node.def);
            let found = new_defs.next()?;
            new_defs.next().is_none().then_some(found)
        });
        original_scope(node, counterpart, devices);
    }
}

fn parameter(device: &Device, key: &ParamKey) -> Option<&'static ParameterDefinition> {
    let module = registry().module(device.kind.as_str(), device.module_version)?;
    module.description.params.get(key.as_str())
}

fn same_control(
    before: &Project,
    after: &Project,
    mapped: &BTreeMap<DeviceId, Option<DeviceId>>,
    mut old: Addr,
    mut new: Addr,
) -> Result<(), &'static str> {
    loop {
        if mapped.get(&old.device) != Some(&Some(new.device)) || old.key != new.key {
            return Err("no matching factory control at the original definition path");
        }
        let source = before
            .device(old.device)
            .ok_or("the original device is missing")?;
        let destination = after
            .device(new.device)
            .ok_or("the replacement device is missing")?;
        let (Some(old_suite), Some(new_suite)) = (&source.inner, &destination.inner) else {
            let from = parameter(source, &old.key).ok_or("the original parameter is unknown")?;
            let to =
                parameter(destination, &new.key).ok_or("the replacement parameter is unknown")?;
            return if from == to && from.is_live() {
                Ok(())
            } else {
                Err("the parameter's range, unit, or real-time behavior cannot be preserved")
            };
        };
        let exposed = |suite: &Suite, key: &ParamKey| {
            suite
                .exposed
                .iter()
                .find(|alias| alias.key == *key)
                .map(|alias| Addr {
                    device: alias.node,
                    key: alias.target.clone(),
                })
        };
        old = exposed(old_suite, &old.key).ok_or("the original exposed control is missing")?;
        new = exposed(new_suite, &new.key)
            .ok_or("the replacement has no matching exposed control")?;
    }
}

fn lane_problem(project: &Project, lane: &Lane, addr: &Addr, reason: &str) -> String {
    let label = project
        .device(addr.device)
        .and_then(|device| match &device.inner {
            Some(inner) => inner
                .exposed
                .iter()
                .find(|alias| alias.key == addr.key)
                .filter(|alias| !alias.name.is_empty())
                .map(|alias| format!("{} / {}", inner.name, alias.name)),
            None => parameter(device, &addr.key).map(|definition| definition.name().to_owned()),
        });
    let label =
        label.unwrap_or_else(|| format!("{} on device {}", addr.key.as_str(), addr.device.0));
    format!("{label} (automation lane {}) — {reason}.", lane.id.0)
}

struct Slots {
    map: Option<ParamMap>,
    counts: BTreeMap<u32, usize>,
}

impl Slots {
    fn compile(project: &Project, track: TrackId, rate: u32) -> Result<Self, Vec<String>> {
        let store = AssetStore::new(Default::default(), 0);
        let mut compiled = compile(project, &store, registry(), rate)
            .map_err(|error| problem(&error.to_string()))?;
        let map = compiled.live.remove(&track.0).map(|live| live.map);
        let mut counts = BTreeMap::new();
        if let Some(map) = &map {
            for lane in project.lanes().values() {
                if let Some(Target::Param(leaf)) = project.lane_leaf(lane.id) {
                    if let Some(slot) = map.slot(leaf.device.0, leaf.key.as_str()) {
                        *counts.entry(slot).or_default() += 1;
                    }
                }
            }
        }
        Ok(Self { map, counts })
    }

    fn check(&self, project: &Project, addr: &Addr) -> Result<(), &'static str> {
        let leaf = project
            .resolve(addr)
            .ok_or("the control no longer has a parameter target")?;
        let slot = self
            .map
            .as_ref()
            .and_then(|map| {
                map.slot(leaf.device.0, leaf.key.as_str())
                    .filter(|&slot| map.slot(addr.device.0, addr.key.as_str()) == Some(slot))
            })
            .ok_or("the control has no matching live automation slot")?;
        if self.counts.get(&slot) == Some(&1) {
            Ok(())
        } else {
            Err("another automation lane also targets this parameter")
        }
    }
}

fn plan(
    project: &Project,
    track: TrackId,
    device: DeviceId,
    definition: &SuiteDef,
    rate: u32,
) -> Result<Command, Vec<String>> {
    let old = project
        .tracks()
        .iter()
        .find(|found| found.id == track)
        .and_then(|track| track.devices.iter().find(|found| found.id == device))
        .ok_or_else(|| problem("The chosen device is no longer on this track."))?;
    let factory = &definition.suite.0;
    if !factory.origin.as_ref().is_some_and(|origin| {
        origin.kind.as_str() == definition.kind && origin.version == definition.suite_version
    }) {
        return Err(problem(
            "The selected factory device's definition could not be verified.",
        ));
    }

    let mut next_id = project.next_id();
    let (inner, _) = factory
        .instantiate(
            &mut || {
                let id = next_id;
                next_id = id.checked_add(1).ok_or(Error::IdExhausted)?;
                Ok(id)
            },
            IdMode::Template,
        )
        .map_err(|error| problem(&error.to_string()))?;
    let mut commands = vec![Command::ReplaceInstance {
        id: device,
        kind: ModuleKind::new(SUITE_KIND).map_err(|error| problem(&error.to_string()))?,
        module_version: definition.suite_version,
        params: Default::default(),
        inner: Some(Box::new(inner)),
    }];
    let mut after = project.snapshot();
    after
        .apply(commands[0].clone())
        .map_err(|error| problem(&error.to_string()))?;
    let new = after
        .device(device)
        .ok_or_else(|| problem("The replacement device is missing."))?;
    if !factory_controls(&after, new) {
        return Err(problem(
            "The selected factory device contains an unknown module or control.",
        ));
    }
    let same_role = role(old).is_some_and(|role_of_old| Some(role_of_old) == role(new));
    let mut issues = Vec::new();
    if !same_role {
        issues.push(
            "The selected factory device needs the same audio and note input role as the original."
                .to_owned(),
        );
    }

    let mut mapped = BTreeMap::new();
    original_scope(old, same_role.then_some(new), &mut mapped);
    let mut transfers = Vec::new();
    for lane in project.lanes().values() {
        let Target::Param(addr) = &lane.target else {
            continue;
        };
        if !mapped.contains_key(&addr.device) {
            if after.device(addr.device).is_some() && project.device(addr.device).is_none() {
                issues.push(lane_problem(
                    project,
                    lane,
                    addr,
                    "the new device would take over this dangling target",
                ));
            }
            continue;
        }
        let result = mapped
            .get(&addr.device)
            .copied()
            .flatten()
            .ok_or("no matching factory control at the original definition path")
            .and_then(|owner| {
                let destination = Addr {
                    device: owner,
                    key: addr.key.clone(),
                };
                same_control(project, &after, &mapped, addr.clone(), destination.clone())?;
                Ok(destination)
            });
        match result {
            Ok(destination) => transfers.push((lane, addr, destination)),
            Err(reason) => issues.push(lane_problem(project, lane, addr, reason)),
        }
    }

    if !transfers.is_empty() {
        for (lane, addr, destination) in &transfers {
            if *addr != destination {
                let retarget = Command::RetargetLane {
                    id: lane.id,
                    target: Target::Param(destination.clone()),
                };
                after
                    .apply(retarget.clone())
                    .map_err(|error| problem(&error.to_string()))?;
                commands.push(retarget);
            }
        }
        let before_slots = Slots::compile(project, track, rate)?;
        let after_slots = Slots::compile(&after, track, rate)?;
        for (lane, addr, destination) in transfers {
            if let Err(reason) = before_slots
                .check(project, addr)
                .and_then(|()| after_slots.check(&after, &destination))
            {
                issues.push(lane_problem(project, lane, addr, reason));
            }
        }
    }
    if issues.is_empty() {
        Ok(Command::Batch(commands))
    } else {
        Err(issues)
    }
}

#[cfg(test)]
mod tests {
    use purloom_core::{save_to_string, Tick};
    use purloom_ui::views::ControlPhase;

    use super::*;
    use crate::studio::{Request, Services};

    fn synth() -> BrowserId {
        BrowserId::FactorySuite {
            kind: "purloom.basic-synth".to_owned(),
            version: 1,
        }
    }

    fn studio() -> (Studio, TrackId, TrackId, DeviceId) {
        let mut project = Project::new();
        let track = project.add_track("Keys").unwrap();
        let other = project.add_track("Other").unwrap();
        let mut studio = Studio::from_project(
            project,
            Default::default(),
            Default::default(),
            Services::headless(),
        );
        let applied = studio.insert_browser_entry(&synth(), track, Tick::ZERO);
        assert!(applied.changed);
        (studio, track, other, DeviceId(applied.changes.created[0]))
    }

    fn state(studio: &Studio) -> (String, usize, usize, u64, bool) {
        (
            save_to_string(studio.project()),
            studio.history().undo_len(),
            studio.history().redo_len(),
            studio.edits(),
            studio.is_dirty(),
        )
    }

    #[test]
    fn device_replacement_rejects_a_stale_generation_wrong_track_or_unknown_browser_definition() {
        let (mut studio, track, other, device) = studio();
        let generation = studio.generation();
        let before = state(&studio);
        let stale = Generation(generation.0 + 1);
        let missing = BrowserId::FactorySuite {
            kind: "purloom.unknown".to_owned(),
            version: 1,
        };
        for (requested, owner, selection, reason) in [
            (stale, track, synth(), "project changed"),
            (generation, other, synth(), "no longer on this track"),
            (generation, track, missing, "available factory device"),
        ] {
            let issues = studio
                .replace_browser_device(requested, owner, device, &selection)
                .unwrap_err();
            assert!(issues[0].contains(reason), "{issues:?}");
            assert_eq!(state(&studio), before);
        }
        let effect = BrowserId::FactoryEffect {
            kind: "purloom.gain-effect".to_owned(),
            version: 1,
        };
        let issues = studio
            .replace_browser_device(generation, track, device, &effect)
            .unwrap_err();
        assert!(
            issues[0].contains("same audio and note input role"),
            "{issues:?}"
        );
        assert_eq!(state(&studio), before);
    }

    #[test]
    fn device_replacement_refuses_a_busy_editor_without_finishing_its_gesture() {
        let (mut studio, track, _, device) = studio();
        let generation = studio.generation();
        let addr = Addr {
            device,
            key: ParamKey::new("cutoff").unwrap(),
        };
        let value = studio.device_param_value(&addr).unwrap();
        assert!(studio
            .edit_device_param(addr.clone(), ControlPhase::Begin, value)
            .message
            .is_none());
        assert!(studio.editor().busy());
        let before = state(&studio);
        let issues = studio
            .replace_browser_device(generation, track, device, &synth())
            .unwrap_err();
        assert!(issues[0].contains("Finish the current edit"), "{issues:?}");
        assert_eq!(state(&studio), before);
        assert!(studio.editor().busy());
        studio.edit_device_param(addr, ControlPhase::Cancel, value);
        assert!(!studio.editor().busy());
    }

    #[test]
    fn device_replacement_refuses_while_a_close_decision_is_pending() {
        let (mut studio, track, _, device) = studio();
        let generation = studio.generation();
        studio.request(Request::Close);
        assert!(studio.question().is_some());
        let before = state(&studio);
        let issues = studio
            .replace_browser_device(generation, track, device, &synth())
            .unwrap_err();
        assert!(
            issues[0].contains("current project operation"),
            "{issues:?}"
        );
        assert_eq!(state(&studio), before);
        assert!(studio.question().is_some());
    }
}
