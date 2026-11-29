use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::editor::{EditorPlan, EditorSurface, EmbeddingMode};
use crate::types::{
    sort_descriptors, EditorSize, Event, EventKind, ParamModEvent, PluginDescriptor, PluginError,
    PluginFormat, PluginHostBackend, PluginId, PluginInstance, RawWindowHandle,
};
use crate::vst3::{
    merge_vst3_param_points, restore_vst3_state, Vst3EditDisposition, Vst3EditEvent, Vst3EditGuard,
    Vst3Endpoint, Vst3StateEnvelope, Vst3StateTarget,
};
use crate::worker::FaultReason;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimulatedPlatform {
    Windows,
    MacOs,
    LinuxX11,
    LinuxWayland,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditorCall {
    SetScale(f32),
    GetSize,
    SetParent(RawWindowHandle),
    OpenFloating(EditorSize),
    SetSize(EditorSize),
    Show,
    HostWmSizeApplied(EditorSize),
    HostWmSizeBlocked(EditorSize),
    PluginResizeApplied(EditorSize),
    PluginResizeBlocked(EditorSize),
    Closed,
}

#[derive(Clone, Debug)]
pub struct MockPluginSharedState {
    pub descriptor: PluginDescriptor,
    pub latency_frames: u32,
    pub base_gain: f64,
    pub last_effective_gain: f64,
    pub state_revision: u64,
    pub pending_faults: VecDeque<FaultReason>,
    pub restore_timeout: bool,
    pub instantiate_count: u64,
    pub process_count: u64,
    pub editor_calls: Vec<EditorCall>,
    pub editor_surface: EditorSurface,
    pub vst3_edit_guard: Vst3EditGuard,
    pub vst3_endpoint: Vst3Endpoint,
    pub out_of_process: bool,
}

impl MockPluginSharedState {
    fn new(descriptor: PluginDescriptor, base_gain: f64) -> Self {
        let format = descriptor.format;
        let latency_frames = descriptor.default_latency_frames;
        let stable_id = descriptor.stable_id.clone();
        Self {
            descriptor,
            latency_frames,
            base_gain,
            last_effective_gain: base_gain,
            state_revision: 0,
            pending_faults: VecDeque::new(),
            restore_timeout: false,
            instantiate_count: 0,
            process_count: 0,
            editor_calls: Vec::new(),
            editor_surface: EditorSurface::new(),
            vst3_edit_guard: Vst3EditGuard::new(),
            vst3_endpoint: Vst3Endpoint::new(
                stable_id,
                (format == PluginFormat::Vst3).then(|| "mock.vst3.controller".to_owned()),
                false,
            ),
            out_of_process: true,
        }
    }
}

#[derive(Clone)]
pub struct MockPluginControl {
    shared: Arc<Mutex<MockPluginSharedState>>,
}

impl MockPluginControl {
    pub fn inject_fault(&self, fault: FaultReason) {
        self.shared
            .lock()
            .expect("mock lock")
            .pending_faults
            .push_back(fault);
    }

    pub fn set_restore_timeout(&self, timeout: bool) {
        self.shared.lock().expect("mock lock").restore_timeout = timeout;
    }

    pub fn set_out_of_process(&self, oop: bool) {
        self.shared.lock().expect("mock lock").out_of_process = oop;
    }

    pub fn set_base_gain(&self, gain: f64) {
        self.shared.lock().expect("mock lock").base_gain = gain;
    }

    #[must_use]
    pub fn editor_calls(&self) -> Vec<EditorCall> {
        self.shared.lock().expect("mock lock").editor_calls.clone()
    }

    #[must_use]
    pub fn set_scale_call_count(&self) -> usize {
        self.shared
            .lock()
            .expect("mock lock")
            .editor_calls
            .iter()
            .filter(|call| matches!(call, EditorCall::SetScale(_)))
            .count()
    }

    #[must_use]
    pub fn instantiate_count(&self) -> u64 {
        self.shared.lock().expect("mock lock").instantiate_count
    }

    #[must_use]
    pub fn process_count(&self) -> u64 {
        self.shared.lock().expect("mock lock").process_count
    }

    #[must_use]
    pub fn suppressed_echo_edits(&self) -> u64 {
        self.shared
            .lock()
            .expect("mock lock")
            .vst3_edit_guard
            .suppressed_echo_edits()
    }

    #[must_use]
    pub fn blocked_reentrant_resizes(&self) -> u64 {
        self.shared
            .lock()
            .expect("mock lock")
            .editor_surface
            .blocked_reentrant_resizes()
    }

    pub fn trigger_dpi_change(&self, new_scale: f32) -> Result<bool, PluginError> {
        let mut guard = self.shared.lock().expect("mock lock");
        let applied = guard.editor_surface.on_dpi_changed(new_scale)?;
        if applied {
            guard.editor_calls.push(EditorCall::SetScale(new_scale));
        }
        Ok(applied)
    }

    pub fn simulate_wm_size_with_plugin_echo(
        &self,
        host_size: EditorSize,
        plugin_echo_size: EditorSize,
    ) -> (bool, bool) {
        let mut guard = self.shared.lock().expect("mock lock");
        let host_ok = guard.editor_surface.begin_host_resize();
        if host_ok {
            guard
                .editor_calls
                .push(EditorCall::HostWmSizeApplied(host_size));
        } else {
            guard
                .editor_calls
                .push(EditorCall::HostWmSizeBlocked(host_size));
        }

        let plugin_ok = guard.editor_surface.begin_plugin_request_resize();
        if plugin_ok {
            guard
                .editor_calls
                .push(EditorCall::PluginResizeApplied(plugin_echo_size));
            guard
                .editor_surface
                .end_plugin_request_resize(plugin_echo_size);
        } else {
            guard
                .editor_calls
                .push(EditorCall::PluginResizeBlocked(plugin_echo_size));
        }

        if host_ok {
            guard.editor_surface.end_host_resize(host_size);
        }
        (host_ok, plugin_ok)
    }
}

pub struct MockPluginBackend {
    entries: Vec<Arc<Mutex<MockPluginSharedState>>>,
}

impl Default for MockPluginBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockPluginBackend {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn register_plugin(
        &mut self,
        descriptor: PluginDescriptor,
        initial_gain: f64,
    ) -> MockPluginControl {
        let shared = Arc::new(Mutex::new(MockPluginSharedState::new(
            descriptor,
            initial_gain,
        )));
        self.entries.push(Arc::clone(&shared));
        MockPluginControl { shared }
    }
}

impl PluginHostBackend for MockPluginBackend {
    fn scan(&mut self, paths: &[PathBuf]) -> Vec<PluginDescriptor> {
        let mut out: Vec<PluginDescriptor> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let guard = entry.lock().expect("mock lock");
                if paths.is_empty()
                    || paths.iter().any(|p| {
                        guard.descriptor.path.starts_with(p) || &guard.descriptor.path == p
                    })
                {
                    Some(guard.descriptor.clone())
                } else {
                    None
                }
            })
            .collect();
        sort_descriptors(&mut out);
        out
    }

    fn instantiate(
        &mut self,
        desc: &PluginDescriptor,
        rate: u32,
        max_frames: u32,
    ) -> Result<Box<dyn PluginInstance>, PluginError> {
        if rate == 0 || max_frames == 0 {
            return Err(PluginError::ActivationFailed {
                rate,
                min_frames: 1,
                max_frames,
                reason: "invalid sample rate or max_frames".to_owned(),
            });
        }
        let Some(shared) = self.entries.iter().find(|entry| {
            let guard = entry.lock().expect("mock lock");
            guard.descriptor.id == desc.id && guard.descriptor.stable_id == desc.stable_id
        }) else {
            return Err(PluginError::LoadFailed(format!(
                "mock descriptor not registered: {}",
                desc.stable_id
            )));
        };
        {
            let mut guard = shared.lock().expect("mock lock");
            guard.instantiate_count = guard.instantiate_count.saturating_add(1);
            if guard.descriptor.format == PluginFormat::Vst3 {
                guard.vst3_endpoint.connect()?;
            }
        }
        Ok(Box::new(MockPluginInstance {
            shared: Arc::clone(shared),
            max_frames,
        }))
    }
}

pub struct MockPluginInstance {
    shared: Arc<Mutex<MockPluginSharedState>>,
    max_frames: u32,
}

struct MockVst3Target {
    restored_gain: f64,
    restored_revision: u64,
}

impl Vst3StateTarget for MockVst3Target {
    fn set_component_state(
        &mut self,
        bytes: &[u8],
        _guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError> {
        if bytes.len() != 16 {
            return Err(PluginError::StateLoadFailed(
                "invalid mock VST3 component state length".to_owned(),
            ));
        }
        self.restored_gain = f64::from_le_bytes(bytes[0..8].try_into().expect("8 bytes"));
        self.restored_revision = u64::from_le_bytes(bytes[8..16].try_into().expect("8 bytes"));
        Ok(())
    }

    fn set_controller_component_state(
        &mut self,
        _bytes: &[u8],
        guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError> {
        let disp = guard.record_edit(
            Vst3EditEvent::PerformEdit {
                param_id: 0,
                value: self.restored_gain,
            },
            true,
        );
        if disp != Vst3EditDisposition::SuppressedEcho {
            return Err(PluginError::StateLoadFailed(
                "expected VST3 echo edit to be suppressed during state restore".to_owned(),
            ));
        }
        Ok(())
    }

    fn set_controller_state(
        &mut self,
        _bytes: &[u8],
        _guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError> {
        Ok(())
    }
}

impl PluginInstance for MockPluginInstance {
    fn latency_frames(&self) -> u32 {
        self.shared.lock().expect("mock lock").latency_frames
    }

    fn process(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        let mut guard = self.shared.lock().expect("mock lock");
        if let Some(fault) = guard.pending_faults.pop_front() {
            return match fault {
                FaultReason::AudioHang => Err(PluginError::AudioHang),
                FaultReason::ProcessDied(code) => Err(PluginError::ProcessDied(code)),
            };
        }

        let frames = audio_out.first().map_or(0, |ch| ch.len());
        if frames > self.max_frames as usize {
            return Err(PluginError::InvalidBufferLayout(format!(
                "frames {frames} exceed max_frames {}",
                self.max_frames
            )));
        }

        if guard.descriptor.format == PluginFormat::Vst3 {
            guard.vst3_endpoint.ensure_connected()?;
            let points = merge_vst3_param_points(events, param_mods);
            if let Some(last) = points.iter().rfind(|p| p.param_id == 0) {
                guard.last_effective_gain = last.value;
            } else {
                guard.last_effective_gain = guard.base_gain;
            }
            for e in events {
                if let EventKind::ParamValue {
                    param_id: 0, value, ..
                } = e.kind
                {
                    guard.base_gain = value;
                }
            }
        } else {
            for e in events {
                if let EventKind::ParamValue {
                    param_id: 0, value, ..
                } = e.kind
                {
                    guard.base_gain = value;
                }
            }
            let mod_sum: f64 = param_mods
                .iter()
                .filter(|m| m.param_id == 0)
                .map(|m| m.amount)
                .sum();
            guard.last_effective_gain = (guard.base_gain + mod_sum).clamp(0.0, 2.0);
        }

        let gain = guard.last_effective_gain as f32;
        for (ch_idx, out_ch) in audio_out.iter_mut().enumerate() {
            if let Some(in_ch) = audio_in.get(ch_idx) {
                for (dst, src) in out_ch.iter_mut().zip(in_ch.iter()) {
                    *dst = *src * gain;
                }
            } else {
                out_ch.fill(0.0);
            }
        }
        guard.process_count = guard.process_count.saturating_add(1);
        Ok(())
    }

    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
        let guard = self.shared.lock().expect("mock lock");
        let mut payload = Vec::with_capacity(16);
        payload.extend_from_slice(&guard.base_gain.to_le_bytes());
        payload.extend_from_slice(&guard.state_revision.to_le_bytes());
        if guard.descriptor.format == PluginFormat::Vst3 {
            let env = Vst3StateEnvelope {
                component_state: payload,
                controller_state: vec![1, 2, 3, 4],
            };
            Ok(env.encode())
        } else {
            let mut clap_blob = Vec::with_capacity(24);
            clap_blob.extend_from_slice(b"MCKCLAP1");
            clap_blob.extend_from_slice(&payload);
            Ok(clap_blob)
        }
    }

    fn load_opaque_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        let mut guard = self.shared.lock().expect("mock lock");
        if guard.restore_timeout {
            return Err(PluginError::AudioHang);
        }
        if guard.descriptor.format == PluginFormat::Vst3 {
            let envelope = Vst3StateEnvelope::decode(bytes)?;
            let mut target = MockVst3Target {
                restored_gain: guard.base_gain,
                restored_revision: guard.state_revision,
            };
            restore_vst3_state(&mut target, &mut guard.vst3_edit_guard, &envelope)?;
            guard.base_gain = target.restored_gain;
            guard.last_effective_gain = target.restored_gain;
            guard.state_revision = target.restored_revision;
            Ok(())
        } else {
            if bytes.len() != 24 || &bytes[0..8] != b"MCKCLAP1" {
                return Err(PluginError::StateLoadFailed(
                    "invalid mock CLAP state blob".to_owned(),
                ));
            }
            let gain = f64::from_le_bytes(bytes[8..16].try_into().expect("8 bytes"));
            let rev = u64::from_le_bytes(bytes[16..24].try_into().expect("8 bytes"));
            if !gain.is_finite() {
                return Err(PluginError::StateLoadFailed(
                    "non-finite mock gain".to_owned(),
                ));
            }
            guard.base_gain = gain;
            guard.last_effective_gain = gain;
            guard.state_revision = rev;
            Ok(())
        }
    }

    fn open_editor(&mut self, parent: RawWindowHandle, scale: f32) -> Result<(), PluginError> {
        let mut guard = self.shared.lock().expect("mock lock");
        let oop = guard.out_of_process;
        let initial_size = EditorSize {
            width: 800,
            height: 600,
        };
        let plan: EditorPlan = guard
            .editor_surface
            .open(parent, scale, initial_size, oop)?;
        if plan.should_call_set_scale {
            guard.editor_calls.push(EditorCall::SetScale(scale));
        }
        guard.editor_calls.push(EditorCall::GetSize);
        match plan.embedding_mode {
            EmbeddingMode::Embedded => guard.editor_calls.push(EditorCall::SetParent(parent)),
            EmbeddingMode::FloatingWorkerWindow => {
                guard
                    .editor_calls
                    .push(EditorCall::OpenFloating(initial_size));
            }
        }
        guard.editor_calls.push(EditorCall::Show);
        Ok(())
    }

    fn close_editor(&mut self) {
        let mut guard = self.shared.lock().expect("mock lock");
        guard.editor_surface.close();
        guard.editor_calls.push(EditorCall::Closed);
    }
}

#[must_use]
pub fn make_mock_descriptor(
    id: u64,
    stable_id: &str,
    format: PluginFormat,
    latency_frames: u32,
) -> PluginDescriptor {
    PluginDescriptor {
        id: PluginId(id),
        stable_id: stable_id.to_owned(),
        name: format!("Mock {stable_id}"),
        vendor: "Purloom Mock".to_owned(),
        version: "1.0.0".to_owned(),
        format,
        path: PathBuf::from(format!("/mock/{stable_id}.plugin")),
        audio_inputs: 2,
        audio_outputs: 2,
        supports_note_input: true,
        supports_param_mod: true,
        has_gui: true,
        default_latency_frames: latency_frames,
    }
}
