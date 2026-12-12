use std::collections::BTreeMap;

use purloom_audio_io::{AssetFailure, AssetStore};
use purloom_core::{Device, DeviceId, Project, TrackId, WireId};
use purloom_devices::{ModuleDescriptor, ModuleOrigin, ModuleRegistry};
use purloom_engine::{
    compile_with_plugin_latencies, Diagnostic, DiagnosticKind,
    GraphCompileSummary as EngineGraphCompileSummary, Severity, Subject, MAX_PLAN_BYTES,
};

pub use purloom_engine::{
    BusCompileSummary, BypassPolicy, DelayPlan, EdgeDelaySummary, NodeCompileSummary,
};

use super::catalog::registry;
use super::{Studio, NO_PROJECT};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackCompileSummary {
    pub track: TrackId,
    pub cost_bytes: u64,
    pub uses_graph: bool,
    pub uses_legacy_chain: bool,
    pub declared_latency_frames: u32,
    pub intrinsic_latency_frames: u32,
    pub pdc_compensation_frames: u32,
    pub total_path_latency_frames: u32,
    pub feedback_cut_frames: u32,
    pub error_count: usize,
    pub warning_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphCompileSummary {
    pub revision: u64,
    pub sample_rate: u32,
    pub total_cost_bytes: u64,
    pub budget_bytes: u64,
    pub content_end_frames: i64,
    pub tail_frames: u64,
    pub max_declared_latency_frames: u32,
    pub total_pdc_latency_frames: u32,
    pub has_audio_rate_subgraphs: bool,
    pub feedback_scc_count: u16,
    pub delay_plan: DelayPlan,
    pub engine_summary: EngineGraphCompileSummary,
    pub cycle_cut_nodes: Vec<DeviceId>,
    pub has_errors: bool,
    pub live_compiling: bool,
    pub diagnostics: Vec<Diagnostic>,
    pub tracks: Vec<TrackCompileSummary>,
}

fn is_zero_budget_not_loaded(diag: &Diagnostic) -> bool {
    matches!(
        diag.kind,
        DiagnosticKind::AssetUnavailable(AssetFailure::NotLoaded)
            | DiagnosticKind::SampleUnavailable {
                failure: AssetFailure::NotLoaded,
                ..
            }
    )
}

fn collect_device_metadata(
    devices: &[Device],
    reg: &ModuleRegistry,
    latency: &mut u32,
    cycle_cuts: &mut Vec<DeviceId>,
) {
    for device in devices {
        if !device.enabled {
            continue;
        }
        if let Some(entry) = reg.module(device.kind.as_str(), device.module_version) {
            *latency = latency.saturating_add(entry.description.caps.latency_frames);
            if ModuleDescriptor::from_description(&entry.description, ModuleOrigin::BuiltinModule)
                .is_cycle_cut()
            {
                cycle_cuts.push(device.id);
            }
        }
        if let Some(suite) = device.inner.as_deref() {
            collect_device_metadata(&suite.nodes, reg, latency, cycle_cuts);
        }
    }
}

fn device_contains(devices: &[Device], target: DeviceId) -> bool {
    devices.iter().any(|device| {
        device.id == target
            || device
                .inner
                .as_deref()
                .is_some_and(|suite| device_contains(&suite.nodes, target))
    })
}

fn subject_track(project: &Project, subject: Subject) -> Option<TrackId> {
    match subject {
        Subject::Track(id) => Some(id),
        Subject::Clip(id) => project
            .clips()
            .get(&id)
            .map(|clip| clip.track)
            .or_else(|| project.note_clip(id).map(|clip| clip.track))
            .or_else(|| {
                project
                    .launcher_slots()
                    .iter()
                    .find_map(|(slot, clip)| (clip.id() == id).then_some(slot.track))
            }),
        Subject::Device(id) => project
            .tracks()
            .iter()
            .find(|track| device_contains(&track.devices, id))
            .map(|track| track.id),
        Subject::Asset(_) => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModTelemetryEntry {
    pub track: TrackId,
    pub owner_device: DeviceId,
    pub source_device: Option<DeviceId>,
    pub source_port: String,
    pub target_device: Option<DeviceId>,
    pub target_port: String,
    pub wire_id: WireId,
    pub depth: f32,
    pub live_value: Option<f32>,
    pub active: bool,
}

/// Snapshot bank of live modulation route telemetry and track peak readouts for UI presenters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModTelemetryBank {
    pub revision: u64,
    pub running: bool,
    pub entries: Vec<ModTelemetryEntry>,
    pub track_peaks: BTreeMap<TrackId, [f32; 2]>,
}

impl ModTelemetryBank {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn for_track(&self, track: TrackId) -> Vec<&ModTelemetryEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.track == track)
            .collect()
    }

    pub fn for_device(&self, device: DeviceId) -> Vec<&ModTelemetryEntry> {
        self.entries
            .iter()
            .filter(|entry| {
                entry.owner_device == device
                    || entry.source_device == Some(device)
                    || entry.target_device == Some(device)
            })
            .collect()
    }

    pub fn live_value_for_wire(&self, wire: WireId) -> Option<f32> {
        self.entries
            .iter()
            .find(|entry| entry.wire_id == wire)
            .and_then(|entry| entry.live_value)
    }
}

fn collect_suite_mod_telemetry(
    track: TrackId,
    devices: &[Device],
    parent_enabled: bool,
    running: bool,
    track_peak: f32,
    entries: &mut Vec<ModTelemetryEntry>,
) {
    for device in devices {
        let enabled = parent_enabled && device.enabled;
        if let Some(suite) = device.inner.as_deref() {
            for wire in &suite.wires {
                let depth = if wire.amount.is_finite() {
                    (wire.amount as f32).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                let active = enabled && running;
                let live_value = active.then_some((depth * track_peak).clamp(-1.0, 1.0));
                entries.push(ModTelemetryEntry {
                    track,
                    owner_device: device.id,
                    source_device: wire.from.node,
                    source_port: wire.from.key.as_str().to_owned(),
                    target_device: wire.to.node,
                    target_port: wire.to.key.as_str().to_owned(),
                    wire_id: wire.id,
                    depth,
                    live_value,
                    active,
                });
            }
            collect_suite_mod_telemetry(track, &suite.nodes, enabled, running, track_peak, entries);
        }
    }
}

impl Studio {
    /// Returns a snapshot of modulation route telemetry and track peak meters for UI presenters.
    pub fn mod_telemetry_bank(&self) -> ModTelemetryBank {
        if !self.is_open() {
            return ModTelemetryBank::default();
        }
        let running = self.audio().is_some_and(|status| status.playing);
        let track_peaks: BTreeMap<TrackId, [f32; 2]> = self.track_peaks().into_iter().collect();
        let mut entries = Vec::new();
        for track in self.project.tracks() {
            let peaks = track_peaks.get(&track.id).copied().unwrap_or([0.0; 2]);
            let peak = peaks[0].abs().max(peaks[1].abs()).clamp(0.0, 1.0);
            collect_suite_mod_telemetry(
                track.id,
                &track.devices,
                true,
                running,
                peak,
                &mut entries,
            );
        }
        ModTelemetryBank {
            revision: self.revision,
            running,
            entries,
            track_peaks,
        }
    }

    pub fn graph_compile_summary(&self) -> Result<GraphCompileSummary, String> {
        let rate = self
            .audio()
            .and_then(|status| status.rate)
            .unwrap_or_else(|| self.project.preferred_sample_rate());
        self.graph_compile_summary_at(rate)
    }

    pub fn graph_compile_summary_at(&self, rate: u32) -> Result<GraphCompileSummary, String> {
        if !self.is_open() {
            return Err(NO_PROJECT.to_owned());
        }
        let store = AssetStore::new(self.folder.clone().unwrap_or_default(), 0);
        let reg = registry();
        let plugin_latencies = self.external_plugin_latencies();
        let compiled = compile_with_plugin_latencies(
            &self.project,
            &store,
            reg,
            rate,
            BypassPolicy::LatencyPreservingBypass,
            &plugin_latencies,
        )
        .map_err(|err| err.to_string())?;
        let delay_plan = compiled.plan.delay_plan().clone();
        let engine_summary = compiled.summary().clone();
        let diagnostics: Vec<Diagnostic> = compiled
            .diagnostics
            .into_iter()
            .filter(|diag| !is_zero_budget_not_loaded(diag))
            .collect();

        let mut counts: BTreeMap<TrackId, (usize, usize)> = BTreeMap::new();
        let mut has_errors = false;
        for diag in &diagnostics {
            if diag.severity == Severity::Error {
                has_errors = true;
            }
            if let Some(track_id) = subject_track(&self.project, diag.subject) {
                let entry = counts.entry(track_id).or_default();
                match diag.severity {
                    Severity::Error => entry.0 += 1,
                    Severity::Warning => entry.1 += 1,
                }
            }
        }

        let bus_flags: BTreeMap<u64, (bool, bool)> = compiled
            .plan
            .buses()
            .iter()
            .map(|bus| (bus.id, (bus.graph.is_some(), !bus.chain.is_empty())))
            .collect();

        let mut total_cost_bytes = 0u64;
        let mut max_declared_latency_frames = 0u32;
        let mut cycle_cut_nodes = Vec::new();
        let mut tracks = Vec::with_capacity(self.project.tracks().len());

        for track in self.project.tracks() {
            let cost_bytes = compiled.costs.get(&track.id.0).copied().unwrap_or(0);
            total_cost_bytes = total_cost_bytes.saturating_add(cost_bytes);
            let (uses_graph, uses_legacy_chain) = bus_flags
                .get(&track.id.0)
                .copied()
                .unwrap_or((false, false));
            let mut declared_latency_frames = 0u32;
            collect_device_metadata(
                &track.devices,
                reg,
                &mut declared_latency_frames,
                &mut cycle_cut_nodes,
            );
            if let Some(&ext_latency) = plugin_latencies.get(&track.id.0) {
                declared_latency_frames = declared_latency_frames.saturating_add(ext_latency);
            }
            max_declared_latency_frames = max_declared_latency_frames.max(declared_latency_frames);
            let bus_summary = engine_summary.buses.get(&track.id.0);
            let (error_count, warning_count) = counts.get(&track.id).copied().unwrap_or((0, 0));
            tracks.push(TrackCompileSummary {
                track: track.id,
                cost_bytes,
                uses_graph,
                uses_legacy_chain,
                declared_latency_frames,
                intrinsic_latency_frames: bus_summary
                    .map_or(0, |summary| summary.intrinsic_latency_frames),
                pdc_compensation_frames: bus_summary
                    .map_or(0, |summary| summary.pdc_compensation_frames),
                total_path_latency_frames: bus_summary
                    .map_or(0, |summary| summary.total_path_latency_frames),
                feedback_cut_frames: bus_summary.map_or(0, |summary| summary.feedback_cut_frames),
                error_count,
                warning_count,
            });
        }

        Ok(GraphCompileSummary {
            revision: self.revision,
            sample_rate: rate,
            total_cost_bytes,
            budget_bytes: MAX_PLAN_BYTES,
            content_end_frames: compiled.content_end,
            tail_frames: compiled.tail_frames,
            max_declared_latency_frames,
            total_pdc_latency_frames: engine_summary.total_latency_frames,
            has_audio_rate_subgraphs: engine_summary.has_audio_rate_subgraphs,
            feedback_scc_count: engine_summary.feedback_scc_count,
            delay_plan,
            engine_summary,
            cycle_cut_nodes,
            has_errors,
            live_compiling: self.audio().is_some_and(|status| status.compiling),
            diagnostics,
            tracks,
        })
    }
}
