use std::sync::OnceLock;

use purloom_core::{Addr, Device, ParamKey, Project};
use purloom_engine::ModuleRegistry;

pub(crate) fn registry() -> &'static ModuleRegistry {
    static BUILTIN: OnceLock<ModuleRegistry> = OnceLock::new();
    BUILTIN.get_or_init(ModuleRegistry::builtin)
}

pub(crate) fn default_value(device: &Device, key: &ParamKey) -> Option<f64> {
    let registry = registry();
    let (kind, version) = (device.kind.as_str(), device.module_version);
    let parameters = match registry.module(kind, version) {
        Some(module) => &module.description.params,
        None => &registry.get(kind, version)?.parameters,
    };
    let definition = parameters.get(key.as_str())?;
    Some(f64::from(definition.spec().default_normalized().value()))
}

pub(crate) fn resolve(project: &Project, addr: &Addr) -> Option<(Addr, f64)> {
    let leaf = project.resolve(addr)?;
    let device = project.device(leaf.device)?;
    let default = default_value(device, &leaf.key)?;
    let value = device.params.get(&leaf.key).copied().unwrap_or(default);
    Some((leaf, value))
}
