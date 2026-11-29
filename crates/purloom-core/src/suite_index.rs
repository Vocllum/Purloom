use std::collections::{BTreeMap, BTreeSet};

use crate::suite::{Dangling, DanglingItem, Suite};
use crate::suite_check::validate_device_at;
use crate::{
    Addr, AssetId, ClipId, ClipPoolId, ContainerId, Device, DeviceId, Error, InvariantViolation,
    LaneId, ParamKey, Project, Result, Track, TrackId, MAX_NESTING, MAX_NODES_PER_PROJECT,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Track(TrackId),
    Suite(DeviceId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Node(Place),
    Wire(DeviceId),
    Panel,
    Preset,
}

pub(crate) type Entries = Vec<(u64, Slot)>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IdIndex {
    slots: BTreeMap<u64, Slot>,
    nested: usize,
}

fn is_nested(slot: Slot) -> bool {
    matches!(slot, Slot::Node(Place::Suite(_)))
}

pub(crate) fn nested_count(entries: &[(u64, Slot)]) -> usize {
    entries.iter().filter(|(_, slot)| is_nested(*slot)).count()
}

pub(crate) fn device_entries(device: &Device, place: Place, out: &mut Entries) {
    out.push((device.id.0, Slot::Node(place)));
    if let Some(inner) = &device.inner {
        suite_entries(device.id, inner, out);
    }
}

pub(crate) fn suite_entries(owner: DeviceId, suite: &Suite, out: &mut Entries) {
    for node in &suite.nodes {
        device_entries(node, Place::Suite(owner), out);
    }
    out.extend(
        suite
            .wires
            .iter()
            .map(|wire| (wire.id.0, Slot::Wire(owner))),
    );
    out.extend(suite.panels.iter().map(|panel| (panel.id.0, Slot::Panel)));
    out.extend(
        suite
            .presets
            .iter()
            .map(|preset| (preset.id.0, Slot::Preset)),
    );
}

pub(crate) fn device_ids(device: &Device) -> Vec<u64> {
    let mut entries = Vec::new();
    device_entries(device, Place::Track(TrackId(0)), &mut entries);
    entries.into_iter().map(|(id, _)| id).collect()
}

impl IdIndex {
    pub(crate) fn from_tracks(tracks: &[Track]) -> Self {
        let mut entries = Vec::new();
        for track in tracks {
            for device in &track.devices {
                device_entries(device, Place::Track(track.id), &mut entries);
            }
        }
        let mut index = Self::default();
        index.add(entries);
        index
    }

    pub(crate) fn slot(&self, id: u64) -> Option<Slot> {
        self.slots.get(&id).copied()
    }

    pub(crate) fn place(&self, id: DeviceId) -> Option<Place> {
        match self.slot(id.0)? {
            Slot::Node(place) => Some(place),
            _ => None,
        }
    }

    pub(crate) fn add(&mut self, entries: Entries) {
        self.nested += nested_count(&entries);
        self.slots.extend(entries);
    }

    pub(crate) fn remove(&mut self, entries: &[(u64, Slot)]) {
        for (id, slot) in entries {
            if self.slots.remove(id).is_some() && is_nested(*slot) {
                self.nested = self.nested.saturating_sub(1);
            }
        }
    }

    pub(crate) fn set_place(&mut self, id: DeviceId, place: Place) {
        self.slots.insert(id.0, Slot::Node(place));
    }
}

impl Project {
    pub fn device(&self, id: DeviceId) -> Option<&Device> {
        match self.ids.place(id)? {
            Place::Track(track) => self
                .tracks
                .iter()
                .find(|entry| entry.id == track)?
                .devices
                .iter()
                .find(|device| device.id == id),
            Place::Suite(parent) => self
                .device(parent)?
                .inner
                .as_deref()?
                .nodes
                .iter()
                .find(|node| node.id == id),
        }
    }

    pub(crate) fn device_mut(&mut self, id: DeviceId) -> Option<&mut Device> {
        match self.ids.place(id)? {
            Place::Track(track) => self
                .tracks
                .iter_mut()
                .find(|entry| entry.id == track)?
                .devices
                .iter_mut()
                .find(|device| device.id == id),
            Place::Suite(parent) => self
                .device_mut(parent)?
                .inner
                .as_deref_mut()?
                .nodes
                .iter_mut()
                .find(|node| node.id == id),
        }
    }

    pub(crate) fn top_of(&self, id: DeviceId) -> Option<DeviceId> {
        let mut current = id;
        for _ in 0..=MAX_NESTING {
            match self.ids.place(current)? {
                Place::Track(_) => return Some(current),
                Place::Suite(parent) => current = parent,
            }
        }
        None
    }

    pub fn owner_track(&self, id: DeviceId) -> Option<TrackId> {
        match self.ids.place(self.top_of(id)?)? {
            Place::Track(track) => Some(track),
            Place::Suite(_) => None,
        }
    }

    pub(crate) fn suite(&self, owner: DeviceId) -> Result<&Suite> {
        self.device(owner)
            .ok_or(Error::MissingDevice(owner))?
            .inner
            .as_deref()
            .ok_or(Error::InvariantViolation(InvariantViolation::NotASuite))
    }

    pub(crate) fn suite_mut(&mut self, owner: DeviceId) -> Result<&mut Suite> {
        self.device_mut(owner)
            .ok_or(Error::MissingDevice(owner))?
            .inner
            .as_deref_mut()
            .ok_or(Error::InvariantViolation(InvariantViolation::NotASuite))
    }

    pub fn resolve(&self, addr: &Addr) -> Option<Addr> {
        let mut device = self.device(addr.device)?;
        let mut key = &addr.key;
        for _ in 0..=MAX_NESTING {
            let found = Addr {
                device: device.id,
                key: key.clone(),
            };
            let Some(inner) = device.inner.as_deref() else {
                return Some(found);
            };
            match inner.exposed.iter().find(|exposed| exposed.key == *key) {
                Some(exposed) => {
                    device = inner.nodes.iter().find(|node| node.id == exposed.node)?;
                    key = &exposed.target;
                }
                None if inner.ports.iter().any(|port| port.key == *key) => return Some(found),
                None => return None,
            }
        }
        None
    }

    pub fn dangling(&self) -> Vec<Dangling> {
        let mut found = Vec::new();
        for track in &self.tracks {
            for device in &track.devices {
                self.collect_dangling(device, &mut found);
            }
        }
        found
    }

    fn collect_dangling(&self, device: &Device, found: &mut Vec<Dangling>) {
        let Some(inner) = device.inner.as_deref() else {
            return;
        };
        let owner = device.id;
        let lost = |key: &ParamKey| {
            self.resolve(&Addr {
                device: owner,
                key: key.clone(),
            })
            .is_none()
        };
        let mut report = |item| found.push(Dangling { owner, item });
        for exposed in inner.exposed.iter().filter(|exposed| lost(&exposed.key)) {
            report(DanglingItem::Exposed(exposed.key.clone()));
        }
        for panel in &inner.panels {
            for binding in panel
                .bindings
                .iter()
                .filter(|binding| lost(&binding.exposed))
            {
                report(DanglingItem::Binding {
                    panel: panel.id,
                    control: binding.control.clone(),
                });
            }
        }
        for preset in &inner.presets {
            for key in preset.values.keys().filter(|key| lost(key)) {
                report(DanglingItem::PresetValue {
                    preset: preset.id,
                    key: key.clone(),
                });
            }
        }
        for node in &inner.nodes {
            self.collect_dangling(node, found);
        }
    }

    pub(crate) fn id_in_use(&self, id: u64) -> bool {
        self.clips.contains_key(&ClipId(id))
            || self.note_clips.contains_key(&ClipId(id))
            || self.launcher_ids.contains(&id)
            || self.lanes.contains_key(&LaneId(id))
            || self.clip_pools.contains_key(&ClipPoolId(id))
            || self.containers.contains_key(&ContainerId(id))
            || self.take_lanes.contains_key(&LaneId(id))
            || self.assets.contains_key(&AssetId(id))
            || self.index.contains_key(&TrackId(id))
            || self.ids.slot(id).is_some()
    }

    pub(crate) fn index_entries(&mut self, entries: Entries) -> Result<()> {
        let mut seen = BTreeSet::new();
        for &(id, _) in &entries {
            if !seen.insert(id) || self.id_in_use(id) {
                return Err(Error::DuplicateId { id });
            }
            if id >= self.next_id {
                return Err(Error::IdNotBelowNextId {
                    id,
                    next_id: self.next_id,
                });
            }
        }
        if self.ids.nested + nested_count(&entries) > MAX_NODES_PER_PROJECT {
            return Err(Error::LimitExceeded("nodes per project"));
        }
        self.ids.add(entries);
        Ok(())
    }

    pub(crate) fn edit_suite<R>(
        &mut self,
        owner: DeviceId,
        change: impl FnOnce(&mut Suite) -> Result<R>,
        revert: impl FnOnce(&mut Suite, R),
    ) -> Result<R> {
        let top = self.top_of(owner).ok_or(Error::MissingDevice(owner))?;
        let mut old_entries = Vec::new();
        suite_entries(owner, self.suite(owner)?, &mut old_entries);
        let undo = change(self.suite_mut(owner)?)?;
        match self.reindex_suite(owner, top, &old_entries) {
            Ok(()) => Ok(undo),
            Err(error) => {
                if let Ok(suite) = self.suite_mut(owner) {
                    revert(suite, undo);
                }
                Err(error)
            }
        }
    }

    fn reindex_suite(&mut self, owner: DeviceId, top: DeviceId, old: &Entries) -> Result<()> {
        validate_device_at(self.device(top).ok_or(Error::MissingDevice(top))?, 0)?;
        let mut entries = Vec::new();
        suite_entries(owner, self.suite(owner)?, &mut entries);
        self.ids.remove(old);
        let result = self.index_entries(entries);
        if result.is_err() {
            self.ids.add(old.clone());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nodes_inside_suites_count_as_nested() {
        let owner = DeviceId(1);
        let entries = vec![
            (1, Slot::Node(Place::Track(TrackId(9)))),
            (2, Slot::Node(Place::Suite(owner))),
            (3, Slot::Wire(owner)),
            (4, Slot::Panel),
            (5, Slot::Preset),
            (6, Slot::Node(Place::Suite(owner))),
        ];
        assert_eq!(nested_count(&entries), 2);
    }
}
