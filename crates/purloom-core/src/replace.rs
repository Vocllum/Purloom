use std::collections::{BTreeMap, BTreeSet};

use crate::command::{owned_step, Edit, Step};
use crate::model::validate_params;
use crate::suite::Suite;
use crate::suite_check::{check_blobs, check_nesting, validate_device_at};
use crate::suite_index::{suite_entries, Entries};
use crate::{AssetId, Device, DeviceId, Error, ModuleKind, ParamKey, Project, Result, TrackId};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Instance {
    pub(crate) kind: ModuleKind,
    pub(crate) module_version: u32,
    pub(crate) params: BTreeMap<ParamKey, f64>,
    pub(crate) assets: BTreeMap<ParamKey, AssetId>,
    pub(crate) inner: Option<Box<Suite>>,
}

fn inner_entries(owner: DeviceId, inner: Option<&Suite>) -> Entries {
    let mut entries = Vec::new();
    if let Some(inner) = inner {
        suite_entries(owner, inner, &mut entries);
    }
    entries
}

impl Instance {
    pub(crate) fn inner_ids(&self) -> Vec<u64> {
        inner_entries(DeviceId(0), self.inner.as_deref())
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    fn swap_into(self, device: &mut Device) -> Self {
        Self {
            kind: std::mem::replace(&mut device.kind, self.kind),
            module_version: std::mem::replace(&mut device.module_version, self.module_version),
            params: std::mem::replace(&mut device.params, self.params),
            assets: std::mem::replace(&mut device.assets, self.assets),
            inner: std::mem::replace(&mut device.inner, self.inner),
        }
    }
}

impl Project {
    pub(crate) fn apply_replace(&mut self, id: DeviceId, instance: Instance) -> Result<Step> {
        let next_id = self.next_id;
        let result = self
            .plan_replace(id, instance)
            .and_then(|(forward, track)| {
                let inverse = forward.apply(self)?;
                Ok(owned_step(track, forward, inverse))
            });
        if result.is_err() {
            self.next_id = next_id;
        }
        result
    }

    fn plan_replace(&mut self, id: DeviceId, instance: Instance) -> Result<(Edit, TrackId)> {
        let track = self.owner_track(id).ok_or(Error::MissingDevice(id))?;
        let instance = Instance {
            params: validate_params(instance.params)?,
            ..instance
        };
        if let Some(inner) = instance.inner.as_deref() {
            check_nesting(inner, 1)?;
        }
        self.claim_fresh_ids(id, &instance)?;
        Ok((Edit::ReplaceInstance { id, instance }, track))
    }

    fn claim_fresh_ids(&mut self, id: DeviceId, instance: &Instance) -> Result<()> {
        let owned: BTreeSet<u64> = inner_entries(
            id,
            self.device(id).and_then(|device| device.inner.as_deref()),
        )
        .into_iter()
        .map(|(owned, _)| owned)
        .collect();
        let named = instance.inner_ids();
        let mut seen = BTreeSet::new();
        let mut highest = None;
        for new in named.iter().copied() {
            if !seen.insert(new) {
                return Err(Error::DuplicateId { id: new });
            }
            if owned.contains(&new) {
                continue;
            }
            if new >= self.next_id {
                highest = highest.max(Some(new));
            } else if self.id_in_use(new) {
                return Err(Error::DuplicateId { id: new });
            } else {
                return Err(Error::IdNotFresh {
                    id: new,
                    next_id: self.next_id,
                });
            }
        }
        if let Some(highest) = highest {
            if highest - self.next_id >= named.len() as u64 {
                return Err(Error::LimitExceeded("replacement id span"));
            }
            self.next_id = highest.checked_add(1).ok_or(Error::IdExhausted)?;
        }
        Ok(())
    }

    pub(crate) fn replace_instance(&mut self, id: DeviceId, new: Instance) -> Result<Instance> {
        let top = self.top_of(id).ok_or(Error::MissingDevice(id))?;
        if let Some(inner) = new.inner.as_deref() {
            check_blobs(inner)?;
            inner
                .nodes
                .iter()
                .try_for_each(|node| self.validate_device_assets(node))?;
        }
        let old_entries = inner_entries(
            id,
            self.device(id).and_then(|device| device.inner.as_deref()),
        );
        let new_entries = inner_entries(id, new.inner.as_deref());
        let old = new.swap_into(self.device_mut(id).ok_or(Error::MissingDevice(id))?);
        let checked =
            match validate_device_at(self.device(top).ok_or(Error::MissingDevice(top))?, 0) {
                Ok(()) => {
                    self.ids.remove(&old_entries);
                    let indexed = self.index_entries(new_entries);
                    if indexed.is_err() {
                        self.ids.add(old_entries);
                    }
                    indexed
                }
                Err(error) => Err(error),
            };
        match checked {
            Ok(()) => Ok(old),
            Err(error) => {
                if let Some(device) = self.device_mut(id) {
                    old.swap_into(device);
                }
                Err(error)
            }
        }
    }
}
