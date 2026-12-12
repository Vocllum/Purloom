use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, CompSettings, DeviceId, ExprBreakpoint,
    KeySignatureSpec, Meter, Note, NoteExpression, NoteId, ProjectStudioFlags, SegmentCurve,
    SurfaceDef, Target, Tick, TrackId, TrackUiMeta,
};
use purloom_engine::{
    HostedPluginMonitor, HostedPluginSlot, PluginDescriptor, PluginError, PluginHostBackend,
    PluginOpaqueState, PluginStatus, RestoreDisposition, SupervisorConfig, WorkerFence,
    WorkerGeneration, WorkerPluginSpec, WorkerSupervisorBackend, MAX_DAG_WORKERS,
};

use super::{refused, AutomationTarget, HostedPluginRecord, RecordingInputChoices, Studio};
use crate::audio::DeviceListing;
use crate::editor::Applied;
use crate::playback::PlaybackState;

#[derive(Clone, Debug, PartialEq)]
pub struct AudioEngineSummary {
    pub driver_state: PlaybackState,
    pub sample_rate: u32,
    pub preferred_sample_rate: u32,
    pub buffer_frames: Option<u32>,
    pub latency_ms: f32,
    pub cpu_pct: f32,
    pub dag_workers: usize,
    pub muted: bool,
    pub deadline_misses: u64,
    pub late_callbacks: u64,
    pub max_callback_ns: u64,
    pub output_devices: DeviceListing,
    pub input_choices: RecordingInputChoices,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteExprField {
    Velocity(u8),
    ReleaseVelocity(u8),
    Chance(f32),
    GainDb(f32),
    Pan(f32),
    Timbre(f32),
    Pressure(f32),
    PitchBendCents(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteExprEnvelopeKind {
    Pitch,
    Pressure,
    Timbre,
}

impl Studio {
    pub fn clip_mix_props(&self, clip: ClipId) -> ClipMixProps {
        if !self.is_open() {
            return ClipMixProps::default();
        }
        self.project
            .clip_mix_props(clip)
            .copied()
            .unwrap_or_default()
    }

    pub fn set_clip_mix_props(&mut self, clip: ClipId, props: Option<ClipMixProps>) -> Applied {
        self.commit(Command::SetClipMixProps { clip, props })
    }

    pub fn clip_warp_spec(&self, clip: ClipId) -> ClipWarpSpec {
        if !self.is_open() {
            return ClipWarpSpec::default();
        }
        self.project
            .clip_warp_spec(clip)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_clip_warp_spec(&mut self, clip: ClipId, warp: Option<ClipWarpSpec>) -> Applied {
        self.commit(Command::SetClipWarpSpec { clip, warp })
    }

    pub fn segment_curve(&self, target: &Target, start_tick: Tick) -> SegmentCurve {
        if !self.is_open() {
            return SegmentCurve::default();
        }
        self.project
            .segment_curve(target, start_tick)
            .unwrap_or_default()
    }

    pub fn set_segment_curve(
        &mut self,
        target: Target,
        start_tick: Tick,
        curve: Option<SegmentCurve>,
    ) -> Applied {
        self.commit(Command::SetSegmentCurve {
            target,
            tick: start_tick,
            curve,
        })
    }

    pub fn note_expression(&self, note: NoteId) -> NoteExpression {
        if !self.is_open() {
            return NoteExpression::default();
        }
        self.project
            .note_expression(note)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_note_expression(&mut self, note: NoteId, expr: Option<NoteExpression>) -> Applied {
        self.commit(Command::SetNoteExpression {
            note,
            expression: expr,
        })
    }

    pub fn device_surface(&self, device: DeviceId) -> Option<&SurfaceDef> {
        if !self.is_open() {
            return None;
        }
        self.project.device_surface(device)
    }

    pub fn set_device_surface(&mut self, device: DeviceId, surface: Option<SurfaceDef>) -> Applied {
        self.commit(Command::SetDeviceSurface { device, surface })
    }

    pub fn dag_workers(&self) -> usize {
        self.dag_workers
    }

    pub fn set_dag_workers(&mut self, workers: usize) -> usize {
        let clamped = workers.clamp(1, MAX_DAG_WORKERS);
        self.dag_workers = clamped;
        self.audio.set_dag_workers(clamped);
        clamped
    }

    pub fn configure_plugin_worker(&mut self, config: SupervisorConfig) {
        self.plugin_backend = WorkerSupervisorBackend::new(config);
    }

    pub fn set_plugin_worker_spec(&mut self, stable_id: impl Into<String>, spec: WorkerPluginSpec) {
        self.plugin_backend.set_spec_override(stable_id, spec);
    }

    pub fn scan_external_plugins(&mut self, paths: &[PathBuf]) -> Vec<PluginDescriptor> {
        self.plugin_backend.scan(paths)
    }

    pub fn insert_external_plugin(
        &mut self,
        slot_id: u64,
        track: TrackId,
        descriptor: PluginDescriptor,
    ) -> Result<WorkerFence, PluginError> {
        let rate = self
            .audio()
            .and_then(|status| status.rate)
            .unwrap_or(48_000);
        let max_frames = 1024_u32;
        let mut slot = HostedPluginSlot::instantiate(
            slot_id,
            track.0,
            self.revision.max(1),
            &mut self.plugin_backend,
            descriptor.clone(),
            rate,
            max_frames,
        )?;
        let generation = WorkerGeneration::INITIAL;
        slot.set_generation(generation);
        if let Some(saved) = self.plugin_states.get(&slot_id).cloned() {
            slot.enqueue_state_restore(saved);
            let _ = slot.flush_state_restores();
        }
        let fence = self.attach_external_plugin_slot(track, slot);
        Ok(fence)
    }

    pub fn attach_external_plugin_slot(
        &mut self,
        track: TrackId,
        slot: HostedPluginSlot,
    ) -> WorkerFence {
        let slot_id = slot.slot_id();
        let descriptor = slot.descriptor().clone();
        let fence = slot.fence();
        let monitor = slot.monitor();
        let stale: Vec<u64> = self
            .plugin_records
            .iter()
            .filter(|(&id, rec)| id != slot_id && rec.track_id == track)
            .map(|(&id, _)| id)
            .collect();
        for old_id in stale {
            self.plugin_records.remove(&old_id);
            self.plugin_monitors.remove(&old_id);
        }
        self.plugin_monitors.insert(slot_id, monitor);
        self.plugin_records.insert(
            slot_id,
            HostedPluginRecord {
                track_id: track,
                descriptor,
                generation: fence.worker_generation,
            },
        );
        if self.audio.attached() {
            let _ = self.audio.set_bus_plugins(track.0, vec![slot]);
        }
        fence
    }

    pub fn remove_external_plugin(&mut self, slot_id: u64) -> bool {
        let Some(record) = self.plugin_records.remove(&slot_id) else {
            return false;
        };
        self.plugin_monitors.remove(&slot_id);
        if self.audio.attached() {
            let _ = self.audio.set_bus_plugins(record.track_id.0, Vec::new());
        }
        true
    }

    pub fn save_external_plugin_state(&mut self, slot_id: u64, state: PluginOpaqueState) {
        self.plugin_states.insert(slot_id, state);
    }

    pub fn recover_external_plugin(
        &mut self,
        slot_id: u64,
    ) -> Result<(WorkerFence, Vec<(u64, RestoreDisposition)>), PluginError> {
        let Some(record) = self.plugin_records.get(&slot_id).cloned() else {
            return Err(PluginError::InvalidState {
                expected: "hosted external plugin slot",
                actual: format!("unknown slot_id {slot_id}"),
            });
        };
        let next_gen = record.generation.next();
        let rate = self
            .audio()
            .and_then(|status| status.rate)
            .unwrap_or(48_000);
        let mut slot = HostedPluginSlot::instantiate(
            slot_id,
            record.track_id.0,
            self.revision.max(1),
            &mut self.plugin_backend,
            record.descriptor.clone(),
            rate,
            1024,
        )?;
        slot.set_generation(next_gen);
        let outcomes = if let Some(saved) = self.plugin_states.get(&slot_id).cloned() {
            slot.enqueue_state_restore(saved);
            slot.flush_state_restores()
        } else {
            Vec::new()
        };
        let fence = self.attach_external_plugin_slot(record.track_id, slot);
        Ok((fence, outcomes))
    }

    /// Returns summed active external hosted plugin latencies per bus (`track_id.0 -> latency_frames`).
    pub fn external_plugin_latencies(&self) -> BTreeMap<u64, u32> {
        let mut latencies = BTreeMap::new();
        for (&slot_id, record) in &self.plugin_records {
            let frames = self
                .plugin_monitors
                .get(&slot_id)
                .map_or(record.descriptor.default_latency_frames, |m| {
                    m.latency_frames()
                });
            if frames > 0 {
                let entry = latencies.entry(record.track_id.0).or_insert(0_u32);
                *entry = entry.saturating_add(frames);
            }
        }
        latencies
    }

    /// Returns per-slot active external hosted plugin latencies (`slot_id -> (track_id, latency_frames)`).
    pub fn external_plugin_slot_latencies(&self) -> BTreeMap<u64, (TrackId, u32)> {
        let mut out = BTreeMap::new();
        for (&slot_id, record) in &self.plugin_records {
            let frames = self
                .plugin_monitors
                .get(&slot_id)
                .map_or(record.descriptor.default_latency_frames, |m| {
                    m.latency_frames()
                });
            out.insert(slot_id, (record.track_id, frames));
        }
        out
    }

    pub fn external_plugin_monitor(&self, slot_id: u64) -> Option<&Arc<HostedPluginMonitor>> {
        self.plugin_monitors.get(&slot_id)
    }

    pub fn external_plugin_status(&self, slot_id: u64) -> Option<PluginStatus> {
        self.plugin_monitors
            .get(&slot_id)
            .map(|monitor| monitor.status())
    }

    pub fn external_plugin_generation(&self, slot_id: u64) -> Option<WorkerGeneration> {
        self.plugin_monitors
            .get(&slot_id)
            .map(|monitor| monitor.generation())
            .or_else(|| self.plugin_records.get(&slot_id).map(|r| r.generation))
    }

    pub fn bar_ticks(&self) -> i64 {
        if !self.is_open() {
            return Meter::COMMON.bar().0;
        }
        let at = self.playhead_tick();
        self.project.meter_map().meter_at(at).bar().0.max(1)
    }

    pub fn playhead_tick(&self) -> Tick {
        if !self.is_open() {
            return Tick::ZERO;
        }
        self.audio()
            .filter(|status| status.playing)
            .map_or_else(|| self.editor.play_start(), |status| status.position)
    }

    pub fn studio_flags(&self) -> ProjectStudioFlags {
        if !self.is_open() {
            return ProjectStudioFlags::default();
        }
        self.project.studio_flags().clone()
    }

    pub fn metronome_enabled(&self) -> bool {
        self.is_open() && self.project.studio_flags().metronome_enabled
    }

    pub fn set_metronome_enabled(&mut self, enabled: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        if flags.metronome_enabled == enabled {
            return Applied::default();
        }
        flags.metronome_enabled = enabled;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn automation_write_enabled(&self) -> bool {
        self.is_open() && self.project.studio_flags().automation_write_enabled
    }

    pub fn set_automation_write_enabled(&mut self, enabled: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        if flags.automation_write_enabled == enabled {
            return Applied::default();
        }
        flags.automation_write_enabled = enabled;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn groove_pct(&self) -> u32 {
        if !self.is_open() {
            return 0;
        }
        self.project.studio_flags().groove_pct
    }

    pub fn set_groove_pct(&mut self, pct: u32) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let clamped = pct.min(100);
        let mut flags = self.project.studio_flags().clone();
        if flags.groove_pct == clamped {
            return Applied::default();
        }
        flags.groove_pct = clamped;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn key_signature(&self) -> Option<KeySignatureSpec> {
        if !self.is_open() {
            return None;
        }
        self.project.studio_flags().key_signature
    }

    pub fn set_key_signature(&mut self, key: Option<KeySignatureSpec>) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        if flags.key_signature == key {
            return Applied::default();
        }
        flags.key_signature = key;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn snap_and_grid_labels(&self) -> (Option<&str>, Option<&str>) {
        if !self.is_open() {
            return (None, None);
        }
        let flags = self.project.studio_flags();
        (
            flags.snap_division.as_deref(),
            flags.grid_division.as_deref(),
        )
    }

    pub fn set_snap_and_grid_labels(
        &mut self,
        snap: Option<String>,
        grid: Option<String>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        if flags.snap_division == snap && flags.grid_division == grid {
            return Applied::default();
        }
        flags.snap_division = snap;
        flags.grid_division = grid;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn comp_settings(&self) -> CompSettings {
        if !self.is_open() {
            return CompSettings::default();
        }
        self.project.studio_flags().comp_settings
    }

    pub fn set_comp_settings(&mut self, settings: CompSettings) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        let sanitized = settings.sanitized();
        if flags.comp_settings == sanitized {
            return Applied::default();
        }
        flags.comp_settings = sanitized;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn track_ui_meta(&self, track: TrackId) -> TrackUiMeta {
        if !self.is_open() {
            return TrackUiMeta::default();
        }
        self.project
            .track_ui_meta(track)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_track_hue(
        &mut self,
        track: TrackId,
        hue_index: Option<u8>,
        custom_color: Option<[u8; 4]>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut meta = self.track_ui_meta(track);
        meta.hue_index = hue_index;
        meta.custom_color = custom_color;
        self.commit(Command::SetTrackUiMeta {
            track,
            meta: if meta.is_default() { None } else { Some(meta) },
        })
    }

    pub fn set_track_folded(&mut self, track: TrackId, folded: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut meta = self.track_ui_meta(track);
        if meta.folded == folded {
            return Applied::default();
        }
        meta.folded = folded;
        self.commit(Command::SetTrackUiMeta {
            track,
            meta: if meta.is_default() { None } else { Some(meta) },
        })
    }

    pub fn set_track_automation_open(&mut self, track: TrackId, open: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut meta = self.track_ui_meta(track);
        if meta.automation_open == open {
            return Applied::default();
        }
        meta.automation_open = open;
        self.commit(Command::SetTrackUiMeta {
            track,
            meta: if meta.is_default() { None } else { Some(meta) },
        })
    }

    pub fn set_track_automation_target(
        &mut self,
        track: TrackId,
        target: Option<Target>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut meta = self.track_ui_meta(track);
        if meta.active_automation_target == target {
            return Applied::default();
        }
        meta.active_automation_target = target;
        self.commit(Command::SetTrackUiMeta {
            track,
            meta: if meta.is_default() { None } else { Some(meta) },
        })
    }

    pub fn track_automation_targets(&self, track: TrackId) -> Vec<AutomationTarget> {
        if !self.is_open() {
            return Vec::new();
        }
        self.automation_targets(track)
    }

    pub fn clip_color(&self, clip: ClipId) -> Option<[u8; 4]> {
        if !self.is_open() {
            return None;
        }
        self.project.clip_color(clip)
    }

    pub fn set_clip_color(&mut self, clip: ClipId, color: Option<[u8; 4]>) -> Applied {
        if !self.is_open() {
            return refused();
        }
        self.commit(Command::SetClipColor { clip, color })
    }

    pub fn audio_engine_summary(&mut self) -> AudioEngineSummary {
        let preferred_sample_rate = if self.is_open() {
            self.project.preferred_sample_rate()
        } else {
            48_000
        };
        let status = self.audio().cloned();
        let output_devices = crate::audio::enumerate_output_devices();
        let input_choices = self.recording_input_choices();
        let (
            driver_state,
            sample_rate,
            buffer_frames,
            latency_ms,
            cpu_pct,
            muted,
            deadline_misses,
            late_callbacks,
            max_callback_ns,
        ) = match status {
            Some(status) => (
                status.state,
                status.rate.unwrap_or(preferred_sample_rate),
                status.buffer_frames,
                status.latency_ms,
                status.cpu_pct,
                status.muted,
                status.deadline_misses,
                status.late_callbacks,
                status.max_callback_ns,
            ),
            None => (
                PlaybackState::Unavailable,
                preferred_sample_rate,
                None,
                0.0,
                0.0,
                false,
                0,
                0,
                0,
            ),
        };
        AudioEngineSummary {
            driver_state,
            sample_rate,
            preferred_sample_rate,
            buffer_frames,
            latency_ms,
            cpu_pct,
            dag_workers: self.dag_workers,
            muted,
            deadline_misses,
            late_callbacks,
            max_callback_ns,
            output_devices,
            input_choices,
        }
    }

    pub fn set_notes_expression_field(
        &mut self,
        clip: ClipId,
        notes: &[NoteId],
        field: NoteExprField,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(note_clip) = self.project.note_clip(clip) else {
            return Applied::failed(&purloom_core::Error::MissingNoteClip(clip));
        };
        if notes.is_empty() {
            return Applied::default();
        }
        let wanted: BTreeSet<NoteId> = notes.iter().copied().collect();
        if let NoteExprField::Velocity(vel) = field {
            let clamped = vel.clamp(1, purloom_core::MAX_NOTE_VELOCITY);
            let edited: Vec<Note> = note_clip
                .notes()
                .iter()
                .filter(|note| wanted.contains(&note.id))
                .map(|note| Note {
                    velocity: clamped,
                    ..*note
                })
                .collect();
            if edited.is_empty() {
                return Applied::default();
            }
            return self.commit(Command::EditNotes {
                clip,
                notes: edited,
            });
        }
        let mut commands = Vec::new();
        for note in note_clip.notes() {
            if !wanted.contains(&note.id) {
                continue;
            }
            let mut expr = self.note_expression(note.id);
            match field {
                NoteExprField::Velocity(_) => unreachable!(),
                NoteExprField::ReleaseVelocity(rv) => expr.release_velocity = rv,
                NoteExprField::Chance(c) => expr.chance = c,
                NoteExprField::GainDb(db) => expr.gain_db = db,
                NoteExprField::Pan(pan) => expr.pan = pan,
                NoteExprField::Timbre(t) => expr.timbre = t,
                NoteExprField::Pressure(p) => expr.pressure = p,
                NoteExprField::PitchBendCents(cents) => expr.pitch_bend_cents = cents,
            }
            let sanitized = expr.sanitized();
            let expression = (!sanitized.is_default()).then_some(sanitized);
            commands.push(Command::SetNoteExpression {
                note: note.id,
                expression,
            });
        }
        if commands.is_empty() {
            return Applied::default();
        }
        if commands.len() == 1 {
            self.commit(commands.remove(0))
        } else {
            self.commit(Command::Batch(commands))
        }
    }

    pub fn set_note_expression_envelope(
        &mut self,
        note: NoteId,
        kind: NoteExprEnvelopeKind,
        points: Vec<ExprBreakpoint>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if !self
            .project
            .note_clips()
            .values()
            .any(|clip| clip.notes().iter().any(|candidate| candidate.id == note))
        {
            return Applied::failed(&purloom_core::Error::MissingNote(note));
        }
        let mut expr = self.note_expression(note);
        match kind {
            NoteExprEnvelopeKind::Pitch => expr.pitch_envelope = points,
            NoteExprEnvelopeKind::Pressure => expr.pressure_envelope = points,
            NoteExprEnvelopeKind::Timbre => expr.timbre_envelope = points,
        }
        let sanitized = expr.sanitized();
        let expression = (!sanitized.is_default()).then_some(sanitized);
        self.commit(Command::SetNoteExpression { note, expression })
    }

    pub fn clip_note_expressions(&self, clip: ClipId) -> Vec<(Note, NoteExpression)> {
        if !self.is_open() {
            return Vec::new();
        }
        let Some(note_clip) = self.project.note_clip(clip) else {
            return Vec::new();
        };
        note_clip
            .notes()
            .iter()
            .map(|note| (*note, self.note_expression(note.id)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use purloom_core::{
        Command, ModuleKind, NewNote, Project, SurfaceControlDef, SurfaceDef, SurfaceWidgetKind,
        Target, Tick, WarpPin, WarpStretchMode,
    };
    use purloom_engine::MAX_DAG_WORKERS;

    use super::super::{Services, Studio};
    use super::{ClipMixProps, ClipWarpSpec, NoteExpression, SegmentCurve};

    #[test]
    fn studio_production_v10_and_dag_workers_round_trip() {
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("."),
            Services::headless(),
        );

        assert_eq!(studio.dag_workers(), 1);
        assert_eq!(studio.set_dag_workers(0), 1);
        assert_eq!(studio.set_dag_workers(MAX_DAG_WORKERS + 5), MAX_DAG_WORKERS);
        assert_eq!(studio.set_dag_workers(4), 4);
        assert_eq!(studio.dag_workers(), 4);
        assert_eq!(studio.bar_ticks(), 3_840);
        assert_eq!(studio.playhead_tick(), Tick::ZERO);
        studio.set_play_start(960.0);
        assert_eq!(studio.playhead_tick(), Tick(960));

        assert!(
            studio
                .commit(Command::AddTrack {
                    name: "Lead".to_owned()
                })
                .changed
        );
        let track = studio.project().tracks()[0].id;
        assert!(
            studio
                .commit(Command::AddNoteClip {
                    track,
                    start: Tick(0),
                    length: Tick(3_840),
                })
                .changed
        );
        let clip_id = *studio.project().note_clips().keys().next().unwrap();
        assert!(
            studio
                .commit(Command::AddNotes {
                    clip: clip_id,
                    notes: vec![NewNote {
                        start: Tick(0),
                        length: Tick(480),
                        key: 60,
                        velocity: 100,
                    }],
                })
                .changed
        );
        let note_id = studio.project().note_clip(clip_id).unwrap().notes()[0].id;

        let mix = ClipMixProps {
            gain_db: -3.5,
            pitch_semitones: 2.0,
            ..ClipMixProps::default()
        };
        assert!(studio.set_clip_mix_props(clip_id, Some(mix)).changed);
        assert_eq!(studio.clip_mix_props(clip_id), mix);

        let expr = NoteExpression {
            pitch_bend_cents: 120.0,
            timbre: 0.65,
            pressure: 0.4,
            ..NoteExpression::default()
        };
        assert!(
            studio
                .set_note_expression(note_id, Some(expr.clone()))
                .changed
        );
        assert_eq!(studio.note_expression(note_id), expr);

        let target = Target::Gain(track);
        let curve = SegmentCurve::SCurve { tension: 0.5 };
        assert!(
            studio
                .set_segment_curve(target.clone(), Tick(0), Some(curve))
                .changed
        );
        assert_eq!(studio.segment_curve(&target, Tick(0)), curve);

        assert!(
            studio
                .commit(Command::AddDevice {
                    track,
                    position: 0,
                    kind: ModuleKind::new("purloom.gain").unwrap(),
                    module_version: 1,
                    enabled: true,
                    params: BTreeMap::new(),
                })
                .changed
        );
        let device = studio.project().tracks()[0].devices[0].id;
        let surface = SurfaceDef::new(
            2,
            1,
            vec![SurfaceControlDef {
                kind: SurfaceWidgetKind::Knob,
                col: 0,
                row: 0,
                col_span: 1,
                row_span: 1,
                target_param: None,
                label: "Gain".to_owned(),
            }],
        )
        .unwrap();
        assert!(
            studio
                .set_device_surface(device, Some(surface.clone()))
                .changed
        );
        assert_eq!(studio.device_surface(device), Some(&surface));

        let warp = ClipWarpSpec {
            mode: WarpStretchMode::Beats,
            pins: vec![WarpPin {
                source_frame: 0,
                song_tick: Tick(0),
                locked: true,
            }],
        };
        let empty = Studio::empty(Services::headless());
        assert_eq!(empty.clip_warp_spec(clip_id), ClipWarpSpec::default());
        assert!(!studio.set_clip_warp_spec(clip_id, Some(warp)).changed);
    }

    #[test]
    fn studio_hosts_and_recovers_external_plugin_via_worker_supervisor_backend() {
        use purloom_engine::{
            PluginDescriptor, PluginFormat, PluginId, PluginStatus, SupervisorConfig,
            WorkerGeneration, WorkerPluginSpec,
        };

        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("."),
            Services::headless(),
        );
        let track = purloom_core::TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "FX".to_owned(),
                })
                .changes
                .created[0],
        );

        let worker_bin = purloom_engine::resolve_worker_binary(None).expect("worker binary");
        let cfg = SupervisorConfig::default().with_worker_binary(worker_bin);
        studio.configure_plugin_worker(cfg);
        studio.set_plugin_worker_spec("studio.worker.gain", WorkerPluginSpec::Gain(0.5));

        let desc = PluginDescriptor {
            id: PluginId(55),
            stable_id: "studio.worker.gain".to_owned(),
            name: "StudioWorkerGain".to_owned(),
            vendor: "PurloomTest".to_owned(),
            version: "1.0.0".to_owned(),
            format: PluginFormat::Clap,
            path: PathBuf::from("studio-gain.clap"),
            audio_inputs: 2,
            audio_outputs: 2,
            supports_note_input: false,
            supports_param_mod: false,
            has_gui: false,
            default_latency_frames: 0,
        };

        let fence = studio.insert_external_plugin(1, track, desc).unwrap();
        assert_eq!(fence.worker_generation, WorkerGeneration::INITIAL);
        assert_eq!(studio.external_plugin_status(1), Some(PluginStatus::Ready));

        let (rec_fence, _) = studio.recover_external_plugin(1).unwrap();
        assert_eq!(rec_fence.worker_generation, WorkerGeneration(2));
        assert_eq!(
            studio.external_plugin_generation(1),
            Some(WorkerGeneration(2))
        );
    }
}
