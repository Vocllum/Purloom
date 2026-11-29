use std::path::PathBuf;
use std::sync::Arc;

use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, DeviceId, Meter, NoteExpression, NoteId,
    SegmentCurve, SurfaceDef, Target, Tick, TrackId,
};
use purloom_engine::{
    HostedPluginMonitor, HostedPluginSlot, PluginDescriptor, PluginError, PluginHostBackend,
    PluginOpaqueState, PluginStatus, RestoreDisposition, SupervisorConfig, WorkerFence,
    WorkerGeneration, WorkerPluginSpec, WorkerSupervisorBackend, MAX_DAG_WORKERS,
};

use super::{HostedPluginRecord, Studio};
use crate::editor::Applied;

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
        let fence = slot.fence();
        let monitor = slot.monitor();
        self.plugin_monitors.insert(slot_id, monitor);
        self.plugin_records.insert(
            slot_id,
            HostedPluginRecord {
                track_id: track,
                descriptor,
                generation,
            },
        );
        if self.audio.attached() {
            let _ = self.audio.set_bus_plugins(track.0, vec![slot]);
        }
        Ok(fence)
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
        let fence = slot.fence();
        let monitor = slot.monitor();
        self.plugin_monitors.insert(slot_id, monitor);
        if let Some(entry) = self.plugin_records.get_mut(&slot_id) {
            entry.generation = next_gen;
        }
        if self.audio.attached() {
            let _ = self.audio.set_bus_plugins(record.track_id.0, vec![slot]);
        }
        Ok((fence, outcomes))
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
