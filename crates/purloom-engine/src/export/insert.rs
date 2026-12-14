use std::{collections::BTreeMap, io};

use purloom_core::{Project, SavedInsert, SavedInsertFormat};
use purloom_plugin_host::PluginWorkerSupervisor;

use crate::{
    ExportError, HostedPluginSlot, PluginDescriptor, PluginFormat, PluginOpaqueState,
    SupervisorConfig, WorkerPluginSpec, MAX_PDC_FRAMES,
};

// Worker paths are serialized as UTF-8. A lossy path could identify a different binary.
fn native_target(desc: &PluginDescriptor, spec: &WorkerPluginSpec) -> bool {
    let (format, path, id) = match spec {
        WorkerPluginSpec::Clap { path, stable_id } => (PluginFormat::Clap, path, stable_id),
        WorkerPluginSpec::Vst3 { path, stable_id } => (PluginFormat::Vst3, path, stable_id),
        _ => return false,
    };
    format == desc.format
        && id == &desc.stable_id
        && path.is_absolute()
        && path.to_str().is_some()
        && path.as_os_str() == desc.path.as_os_str()
}

/// Only examine a locally selected worker target, never a project-supplied path.
pub fn local_insert_hash(
    desc: &PluginDescriptor,
    spec: &WorkerPluginSpec,
) -> Result<[u8; 32], String> {
    use purloom_plugin_host::{fingerprint_clap_candidate, fingerprint_vst3_candidate};
    if !native_target(desc, spec) {
        return Err("离线插件并非本机已核验的目标".into());
    }
    let fingerprint = match desc.format {
        PluginFormat::Clap => fingerprint_clap_candidate(&desc.path),
        PluginFormat::Vst3 => fingerprint_vst3_candidate(&desc.path),
    }
    .map_err(|e| format!("无法核验本机插件文件：{e}"))?;
    purloom_audio_io::ContentDigest::from_hex(&fingerprint.blake3_hex)
        .map(|digest| *digest.as_bytes())
        .map_err(|e| e.to_string())
}

/// A fresh offline instance whose applied state cannot be changed through this handle.
pub struct RenderInsert {
    slot: HostedPluginSlot,
    rate: u32,
    verified: Option<AppliedState>,
}

struct AppliedState {
    spec: WorkerPluginSpec,
    binary_hash: [u8; 32],
    state: PluginOpaqueState,
}

impl RenderInsert {
    /// Checks recipe identity only. A successful comparison is not permission to run a plug-in.
    pub fn matches_recipe(
        saved: &SavedInsert,
        slot_id: u64,
        desc: &PluginDescriptor,
        spec: &WorkerPluginSpec,
        verified_binary_hash: Option<[u8; 32]>,
        state: Option<&PluginOpaqueState>,
    ) -> bool {
        let format = match desc.format {
            PluginFormat::Clap => SavedInsertFormat::Clap,
            PluginFormat::Vst3 => SavedInsertFormat::Vst3,
        };
        slot_id == saved.slot_id
            && desc.stable_id == saved.stable_id
            && format == saved.format
            && desc.version == saved.version
            && verified_binary_hash == Some(saved.binary_hash)
            && native_target(desc, spec)
            && state.is_some_and(|state| {
                state.format == desc.format
                    && state.plugin_id == desc.stable_id
                    && state.version == desc.version
                    && state.blake3_hash == saved.state_hash
                    && state
                        .verified_bytes()
                        .is_ok_and(|bytes| bytes == saved.state.as_ref())
            })
    }

    /// The caller supplies a trusted local worker and target; no project path is resolved here.
    #[allow(clippy::too_many_arguments)]
    pub fn instantiate(
        slot_id: u64,
        bus_id: u64,
        descriptor: &PluginDescriptor,
        rate: u32,
        config: &SupervisorConfig,
        spec: &WorkerPluginSpec,
        state: Option<&PluginOpaqueState>,
        verified_binary_hash: Option<[u8; 32]>,
    ) -> Result<Self, String> {
        let check_binary = || -> Result<(), String> {
            if let Some(pin) = verified_binary_hash {
                if local_insert_hash(descriptor, spec)? != pin {
                    return Err("本机插件二进制已变更，请重新扫描并连接".into());
                }
            }
            Ok(())
        };
        let frames = 1024;
        let config = config.clone().with_audio_format(rate, frames);
        check_binary()?;
        let mut worker =
            PluginWorkerSupervisor::spawn(config, spec.clone()).map_err(|e| e.to_string())?;
        check_binary()?;
        if let Some(state) = state {
            if state.format != descriptor.format || state.plugin_id != descriptor.stable_id {
                return Err("保存的状态与插件不匹配".into());
            }
            let bytes = state.verified_bytes().map_err(|e| e.to_string())?;
            worker.load_state(bytes).map_err(|e| e.to_string())?;
        }
        if worker.query_latency().map_err(|e| e.to_string())? > MAX_PDC_FRAMES {
            return Err("延迟超过补偿上限".into());
        }
        let verified = verified_binary_hash
            .zip(state)
            .map(|(binary_hash, state)| AppliedState {
                spec: spec.clone(),
                binary_hash,
                state: state.clone(),
            });
        Ok(Self {
            slot: HostedPluginSlot::new(
                slot_id,
                bus_id,
                1,
                descriptor.clone(),
                rate,
                frames,
                Box::new(worker.for_offline_render()),
            ),
            rate,
            verified,
        })
    }

    /// Extracting the raw slot consumes its proof of initialization.
    pub fn into_slot(self) -> HostedPluginSlot {
        self.slot
    }

    fn matches(&self, saved: &SavedInsert, rate: u32) -> bool {
        self.rate == rate
            && self.verified.as_ref().is_some_and(|proof| {
                Self::matches_recipe(
                    saved,
                    self.slot.slot_id(),
                    self.slot.descriptor(),
                    &proof.spec,
                    Some(proof.binary_hash),
                    Some(&proof.state),
                )
            })
    }
}

pub(super) enum ExportSlots {
    Raw(Vec<HostedPluginSlot>),
    Prepared(Vec<RenderInsert>),
}

impl ExportSlots {
    pub(super) fn resolve(
        self,
        project: &Project,
        rate: u32,
    ) -> Result<Vec<HostedPluginSlot>, ExportError> {
        if !project.saved_inserts().is_empty() {
            let mut by_bus = BTreeMap::new();
            if let Self::Prepared(slots) = &self {
                for slot in slots {
                    if by_bus.insert(slot.slot.bus_id(), slot).is_some() {
                        return Err(io::Error::other("多个外部插件占用同一导出轨道").into());
                    }
                }
            }
            for (&track, saved) in project.saved_inserts() {
                if !by_bus
                    .get(&track.0)
                    .is_some_and(|slot| slot.matches(saved, rate))
                {
                    return Err(io::Error::other(format!(
                        "轨道 {} 的已保存外部插件槽 {} 未核验，请重新连接后导出。",
                        track.0, saved.slot_id
                    ))
                    .into());
                }
            }
        }
        Ok(match self {
            Self::Raw(slots) => slots,
            Self::Prepared(slots) => slots.into_iter().map(RenderInsert::into_slot).collect(),
        })
    }
}
