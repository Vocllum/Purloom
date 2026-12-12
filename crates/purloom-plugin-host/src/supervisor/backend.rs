use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::clap::ClapHostBackend;
use crate::ipc::WorkerPluginSpec;
use crate::types::{
    sort_descriptors, PluginDescriptor, PluginError, PluginFormat, PluginHostBackend,
    PluginInstance,
};
use crate::vst3::Vst3HostBackend;

use super::{PluginWorkerSupervisor, SupervisorConfig, WorkerBridgeInstance};

/// [`PluginHostBackend`] backed by real [`PluginWorkerSupervisor`] OS subprocesses
/// (`purloom-plugin-worker`), connected to the RT audio thread via lock-free SPSC
/// ring buffers and a dedicated non-RT bridge thread.
pub struct WorkerSupervisorBackend {
    config: SupervisorConfig,
    overrides: BTreeMap<String, WorkerPluginSpec>,
}

impl WorkerSupervisorBackend {
    #[must_use]
    pub fn new(config: SupervisorConfig) -> Self {
        Self {
            config,
            overrides: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn with_spec_override(
        mut self,
        stable_id: impl Into<String>,
        spec: WorkerPluginSpec,
    ) -> Self {
        self.overrides.insert(stable_id.into(), spec);
        self
    }

    pub fn set_spec_override(&mut self, stable_id: impl Into<String>, spec: WorkerPluginSpec) {
        self.overrides.insert(stable_id.into(), spec);
    }

    #[must_use]
    pub fn config(&self) -> &SupervisorConfig {
        &self.config
    }

    fn resolve_spec(&self, desc: &PluginDescriptor) -> Result<WorkerPluginSpec, PluginError> {
        if let Some(spec) = self.overrides.get(&desc.stable_id) {
            return Ok(spec.clone());
        }
        match desc.format {
            PluginFormat::Clap => Ok(WorkerPluginSpec::Clap {
                path: desc.path.clone(),
                stable_id: desc.stable_id.clone(),
            }),
            PluginFormat::Vst3 => Ok(WorkerPluginSpec::Vst3 {
                path: desc.path.clone(),
                stable_id: desc.stable_id.clone(),
            }),
        }
    }
}

impl Default for WorkerSupervisorBackend {
    fn default() -> Self {
        Self::new(SupervisorConfig::default())
    }
}

impl PluginHostBackend for WorkerSupervisorBackend {
    fn scan(&mut self, paths: &[PathBuf]) -> Vec<PluginDescriptor> {
        let mut out = ClapHostBackend::new().scan(paths);
        out.extend(Vst3HostBackend::new().scan(paths));
        sort_descriptors(&mut out);
        out
    }

    fn instantiate(
        &mut self,
        desc: &PluginDescriptor,
        rate: u32,
        max_frames: u32,
    ) -> Result<Box<dyn PluginInstance>, PluginError> {
        let spec = self.resolve_spec(desc)?;
        let cfg = SupervisorConfig {
            sample_rate: rate,
            max_block_size: max_frames,
            ..self.config.clone()
        };
        let supervisor = PluginWorkerSupervisor::spawn(cfg, spec)?;
        let bridge = WorkerBridgeInstance::from_supervisor(supervisor)?;
        Ok(Box::new(bridge))
    }
}
