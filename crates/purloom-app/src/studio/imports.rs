use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use purloom_core::{Device, DeviceId, Error, ParamKey, Project};
use purloom_engine::ModuleRegistry;

use super::lifecycle::BUSY;
use super::{Input, Studio, NO_PROJECT};
use crate::editor::Applied;
use crate::lifecycle::{AssetSelection, DeviceAssetImport, Generation, ImportDestination};

const PROJECT_CHANGED: &str = "the project changed before audio could be imported";
const SLOT_CHANGED: &str = "the sample slot changed before audio could be imported";

pub(super) type AssetImports = BTreeMap<(DeviceId, ParamKey), Weak<AssetSelection>>;

impl AssetSelection {
    fn key(&self) -> (DeviceId, ParamKey) {
        (self.device, self.slot.clone())
    }

    fn matches(&self, device: &Device) -> bool {
        device.inner.is_none()
            && device.kind == self.kind
            && device.module_version == self.version
            && device.assets.get(&self.slot).copied() == self.previous
    }
}

fn try_slot<'a>(project: &'a Project, id: DeviceId, slot: &ParamKey) -> Result<&'a Device, String> {
    let device = project
        .device(id)
        .ok_or_else(|| Error::MissingDevice(id).to_string())?;
    let registry = ModuleRegistry::builtin();
    let has_slot = registry
        .module(device.kind.as_str(), device.module_version)
        .is_some_and(|module| module.description.asset_slots.contains(&slot.as_str()));
    if !has_slot || device.inner.is_some() {
        return Err(format!(
            "{} has no sample slot {}",
            device.kind.as_str(),
            slot.as_str()
        ));
    }
    Ok(device)
}

impl Studio {
    pub fn import_project_audio(&mut self, generation: Generation, files: Vec<PathBuf>) -> Applied {
        match self.check_import_project(generation) {
            Ok(()) => self.feed(Input::ImportTo {
                destination: ImportDestination::ProjectAssets,
                files,
            }),
            Err(text) => Applied {
                message: Some(text),
                ..Applied::default()
            },
        }
    }

    pub fn begin_device_asset_import(
        &mut self,
        generation: Generation,
        device: DeviceId,
        slot: ParamKey,
    ) -> Result<DeviceAssetImport, String> {
        self.check_import_project(generation)?;
        let target = try_slot(&self.project, device, &slot)?;
        let selection = Arc::new(AssetSelection {
            generation,
            device,
            previous: target.assets.get(&slot).copied(),
            slot,
            kind: target.kind.clone(),
            version: target.module_version,
        });
        self.asset_imports
            .insert(selection.key(), Arc::downgrade(&selection));
        Ok(DeviceAssetImport(selection))
    }

    pub fn import_device_asset(&mut self, selection: DeviceAssetImport, path: PathBuf) -> Applied {
        match self.check_selection(&selection) {
            Ok(()) => self.feed(Input::ImportTo {
                destination: ImportDestination::DeviceAsset(selection),
                files: vec![path],
            }),
            Err(text) => Applied {
                message: Some(text),
                ..Applied::default()
            },
        }
    }

    pub(super) fn check_import_project(&self, generation: Generation) -> Result<(), String> {
        if generation != self.generation() {
            return Err(PROJECT_CHANGED.to_owned());
        }
        if !self.is_open() {
            return Err(NO_PROJECT.to_owned());
        }
        if self.lifecycle.replacing_or_closing() {
            return Err(BUSY.to_owned());
        }
        Ok(())
    }

    fn latest_selection(&self, selection: &DeviceAssetImport) -> bool {
        self.asset_imports
            .get(&selection.0.key())
            .is_some_and(|latest| std::ptr::eq(latest.as_ptr(), Arc::as_ptr(&selection.0)))
    }

    fn check_selection(&self, selection: &DeviceAssetImport) -> Result<(), String> {
        let target = &selection.0;
        self.check_import_project(target.generation)?;
        let device = try_slot(&self.project, target.device, &target.slot)?;
        if !self.latest_selection(selection) || !target.matches(device) {
            return Err(SLOT_CHANGED.to_owned());
        }
        Ok(())
    }

    pub(super) fn finish_selection(&mut self, selection: &DeviceAssetImport) -> Result<(), String> {
        let checked = self.check_selection(selection);
        if self.latest_selection(selection) {
            self.asset_imports.remove(&selection.0.key());
        }
        checked
    }

    pub(super) fn prune_selections(&mut self) {
        self.asset_imports.retain(|(id, _), selection| {
            selection.upgrade().is_some_and(|selection| {
                self.project
                    .device(*id)
                    .is_some_and(|device| selection.matches(device))
            })
        });
    }
}
