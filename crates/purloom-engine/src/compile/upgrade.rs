use std::collections::BTreeSet;
use std::fmt;

use purloom_core::{
    load_suite_from_str, AssetId, Command, Device, DeviceId, Error, History, LaneId, ParamKey,
    Project, SuiteDef, SuiteInit, SuiteRef, Target, WireId,
};
use purloom_devices::factory::{Template, DRUM_KIT_KIND, TEMPLATES};
use purloom_devices::{ModuleRegistry, SAMPLER_KIND, SAMPLE_SLOT};

mod expand;
mod lanes;
mod migrate;
mod suite;

#[derive(Debug)]
pub enum UpgradeError {
    NotASuite,
    UnknownKind,
    NoMigration,
    Core(Error),
}

impl fmt::Display for UpgradeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotASuite => f.write_str(
                "the device has the wrong shape: an upgrade to a suite needs a suite and an expand needs a leaf",
            ),
            Self::UnknownKind => f.write_str("the module kind or version is not registered"),
            Self::NoMigration => f.write_str(
                "there is no newer registered version or no registered migration to it",
            ),
            Self::Core(error) => write!(f, "the project refused the planned command: {error}"),
        }
    }
}

impl std::error::Error for UpgradeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Core(error) => Some(error),
            _ => None,
        }
    }
}

impl From<Error> for UpgradeError {
    fn from(error: Error) -> Self {
        Self::Core(error)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    pub command: Command,
    pub dropped: Vec<Dropped>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dropped {
    Node(DeviceId),
    Wire(WireId),
    Param {
        node: DeviceId,
        key: ParamKey,
    },
    Clamped {
        node: DeviceId,
        key: ParamKey,
    },
    Exposed(ParamKey),
    Lane {
        lane: LaneId,
        device: DeviceId,
        key: ParamKey,
    },
    LaneClamped {
        lane: LaneId,
        device: DeviceId,
        key: ParamKey,
    },
}

pub(super) struct Fresh(u64);

impl Fresh {
    pub(super) fn after(project: &Project) -> Self {
        Self(project.next_id())
    }

    pub(super) fn take(&mut self) -> Result<u64, Error> {
        let id = self.0;
        self.0 = id.checked_add(1).ok_or(Error::IdExhausted)?;
        Ok(id)
    }
}

fn checked(project: &Project, mut planned: Planned) -> Result<Planned, UpgradeError> {
    let mut after = project.snapshot();
    History::new().do_(&mut after, planned.command.clone())?;
    let known: BTreeSet<LaneId> = project
        .dangling_lanes()
        .iter()
        .map(|lane| lane.lane)
        .collect();
    for lane in after.dangling_lanes() {
        if let (false, Target::Param(addr)) = (known.contains(&lane.lane), lane.target) {
            planned.dropped.push(Dropped::Lane {
                lane: lane.lane,
                device: addr.device,
                key: addr.key,
            });
        }
    }
    Ok(planned)
}

fn device(project: &Project, id: DeviceId) -> Result<&Device, UpgradeError> {
    project
        .device(id)
        .ok_or(UpgradeError::Core(Error::MissingDevice(id)))
}

fn owner_of(project: &Project, id: DeviceId) -> Option<&Device> {
    fn within(device: &Device, id: DeviceId) -> Option<&Device> {
        let inner = device.inner.as_deref()?;
        if inner.nodes.iter().any(|node| node.id == id) {
            return Some(device);
        }
        inner.nodes.iter().find_map(|node| within(node, id))
    }
    project
        .tracks()
        .iter()
        .flat_map(|track| &track.devices)
        .find_map(|device| within(device, id))
}

pub fn template_def(
    templates: &[Template],
    kind: &str,
    version: u32,
) -> Option<Result<SuiteDef, Error>> {
    templates
        .iter()
        .find(|template| template.kind == kind && template.version == version)
        .map(|template| load_suite_from_str(template.json))
}

pub fn factory_def(kind: &str, version: u32) -> Option<Result<SuiteDef, Error>> {
    template_def(TEMPLATES, kind, version)
}

pub fn factory_definitions() -> impl Iterator<Item = Result<SuiteDef, Error>> {
    TEMPLATES
        .iter()
        .map(|template| load_suite_from_str(template.json))
}

pub fn drum_kit(kick: AssetId, snare: AssetId) -> Result<SuiteInit, Error> {
    let mut template = factory_def(DRUM_KIT_KIND, 1)
        .expect("registered drum kit")?
        .suite;
    let slot = ParamKey::new(SAMPLE_SLOT)?;
    for (pad, asset) in template.0.nodes.iter_mut().zip([kick, snare]) {
        let leaf = pad
            .inner
            .as_mut()
            .and_then(|inner| {
                inner
                    .nodes
                    .iter_mut()
                    .find(|node| node.kind.as_str() == SAMPLER_KIND)
            })
            .expect("one sampler in each factory pad");
        leaf.assets.insert(slot.clone(), asset);
    }
    Ok(template)
}

fn newest_template<'a>(
    templates: &'a [Template],
    origin: &SuiteRef,
) -> Result<&'a Template, UpgradeError> {
    templates
        .iter()
        .filter(|template| {
            template.kind == origin.kind.as_str() && template.version > origin.version
        })
        .max_by_key(|template| template.version)
        .ok_or(UpgradeError::NoMigration)
}

pub fn plan_upgrade(
    project: &Project,
    id: DeviceId,
    registry: &ModuleRegistry,
) -> Result<Command, UpgradeError> {
    plan_upgrade_report(project, id, registry).map(|planned| planned.command)
}

pub fn plan_expand(
    project: &Project,
    id: DeviceId,
    registry: &ModuleRegistry,
) -> Result<Command, UpgradeError> {
    plan_expand_report(project, id, registry).map(|planned| planned.command)
}

pub fn plan_upgrade_report(
    project: &Project,
    id: DeviceId,
    registry: &ModuleRegistry,
) -> Result<Planned, UpgradeError> {
    plan_upgrade_with(project, id, registry, TEMPLATES)
}

pub fn plan_upgrade_with(
    project: &Project,
    id: DeviceId,
    registry: &ModuleRegistry,
    templates: &[Template],
) -> Result<Planned, UpgradeError> {
    let device = device(project, id)?;
    let planned = match device.inner.as_deref() {
        None => migrate::upgrade_leaf(project, device, owner_of(project, id), registry)?,
        Some(inner) => {
            let origin = inner.origin.as_ref().ok_or(UpgradeError::NoMigration)?;
            let template = newest_template(templates, origin)?;
            let def = load_suite_from_str(template.json)?;
            suite::upgrade(project, device, &def, registry)?
        }
    };
    checked(project, planned)
}

pub fn plan_upgrade_to(
    project: &Project,
    id: DeviceId,
    def: &SuiteDef,
    registry: &ModuleRegistry,
) -> Result<Planned, UpgradeError> {
    let planned = suite::upgrade(project, device(project, id)?, def, registry)?;
    checked(project, planned)
}

pub fn plan_expand_report(
    project: &Project,
    id: DeviceId,
    registry: &ModuleRegistry,
) -> Result<Planned, UpgradeError> {
    let planned = expand::expand(project, device(project, id)?, registry)?;
    checked(project, planned)
}
