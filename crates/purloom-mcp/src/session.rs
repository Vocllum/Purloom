use std::path::PathBuf;

use purloom_app::studio::{Services, Studio};
use purloom_app::{TimeMap, Workbench};
use purloom_core::{
    save_to_string, ClipId, Command, Device, History, ModuleKind, NewNote, Project, SendTap, Tick,
    TrackId, TrackKind, SUITE_KIND,
};
use purloom_devices::{ModuleOrigin, ModuleRegistry, RateCapability};
use purloom_engine::{audible, factory_def, factory_definitions};
use serde_json::{json, Value};

use crate::evidence::Error;

pub(crate) struct Session {
    studio: Studio,
    revision: u64,
}

pub(crate) fn headless() -> Services {
    Services::headless()
}

impl Session {
    pub(crate) fn sample(revision: u64, services: fn() -> Services) -> Self {
        Self {
            studio: studio(sample(), services),
            revision,
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn project(&self) -> &Project {
        self.studio.project()
    }

    pub(crate) fn inspect(&self) -> Value {
        let history = self.studio.history();
        json!({
            "revision": self.revision,
            "project_json": save_to_string(self.project()),
            "edits": self.studio.edits(),
            "history": { "undo": history.undo_len(), "redo": history.redo_len(), "dirty": history.is_dirty() }
        })
    }

    pub(crate) fn inspect_routing(&self) -> Value {
        let project = self.project();
        let tracks = project.tracks();
        let has_master = tracks.iter().any(|t| t.kind == TrackKind::Master);
        let any_solo = tracks.iter().any(|t| t.mix.solo);
        let (topological_order, routing_error) = match project.topological_mix_order() {
            Ok(order) => (
                Some(order.into_iter().map(|id| id.0).collect::<Vec<_>>()),
                Value::Null,
            ),
            Err(err) => (None, Value::String(err.to_string())),
        };
        let track_entries: Vec<Value> = tracks
            .iter()
            .map(|track| {
                let child_ids: Vec<u64> = project.child_tracks(track.id).map(|c| c.id.0).collect();
                let sends: Vec<Value> = track
                    .sends
                    .iter()
                    .map(|send| {
                        json!({
                            "target": send.target.0,
                            "gain": send.gain,
                            "tap": match send.tap {
                                SendTap::PreFader => "pre_fader",
                                SendTap::PostFader => "post_fader",
                            },
                            "enabled": send.enabled,
                        })
                    })
                    .collect();
                json!({
                    "id": track.id.0,
                    "name": track.name,
                    "kind": track_kind_name(track.kind),
                    "parent_group": track.parent_group.map(|id| id.0),
                    "child_ids": child_ids,
                    "mix": {
                        "gain": track.mix.gain,
                        "pan": track.mix.pan,
                        "mute": track.mix.mute,
                        "solo": track.mix.solo,
                        "audible": audible(any_solo, track.mix.solo, track.mix.mute),
                    },
                    "device_count": track.devices.len(),
                    "sends": sends,
                })
            })
            .collect();
        let cue = project.cue_routing();
        json!({
            "revision": self.revision,
            "track_count": tracks.len(),
            "has_master": has_master,
            "any_solo": any_solo,
            "topological_order": topological_order,
            "routing_error": routing_error,
            "tracks": track_entries,
            "cue_routing": {
                "output_bus": cue.output_bus.map(|id| id.0),
                "gain": cue.gain,
                "mute": cue.mute,
                "solo_exclusive": cue.solo_exclusive,
                "cued_tracks": cue.cued_tracks.iter().map(|id| id.0).collect::<Vec<_>>(),
            }
        })
    }

    pub(crate) fn inspect_timeline(
        &self,
        sample_rate_override: Option<u32>,
    ) -> Result<Value, Error> {
        let project = self.project();
        let sample_rate = sample_rate_override.unwrap_or_else(|| project.preferred_sample_rate());
        let mut time_map = TimeMap::new(project.tempo_map().clone());
        time_map.set_rate(Some(sample_rate));
        if time_map.segment_count() == 0 {
            return Err(Error(
                "INVALID_RATE",
                "The sample rate is not valid for timeline inspection",
            ));
        }

        let tempo_segments: Vec<Value> = project
            .tempo_map()
            .changes()
            .map(|(tick, tempo)| {
                json!({
                    "tick": tick.0,
                    "milli_bpm": tempo.milli_bpm(),
                    "bpm": tempo.bpm(),
                })
            })
            .collect();
        let meter_segments: Vec<Value> = project
            .meter_map()
            .entries()
            .iter()
            .map(|(tick, meter)| {
                json!({
                    "tick": tick.0,
                    "numerator": meter.numerator(),
                    "denominator": meter.denominator(),
                    "beat_ticks": meter.beat().0,
                    "bar_ticks": meter.bar().0,
                })
            })
            .collect();
        let loop_range = project.loop_range();
        let edge_fades = project.edge_fades();

        let mut content_end_tick = loop_range.map_or(0_i64, |r| r.end.0);
        for clip_id in project.clips().keys() {
            if let Some(end) = project.clip_end(*clip_id) {
                content_end_tick = content_end_tick.max(end.0);
            }
        }
        for note_clip in project.note_clips().values() {
            content_end_tick =
                content_end_tick.max(note_clip.start.0.saturating_add(note_clip.length.0));
        }

        let content_end_frames = time_map.frame_at(Tick(content_end_tick));
        let index_check = match project.check_index() {
            Ok(()) => json!({"ok": true, "error": Value::Null}),
            Err(err) => json!({"ok": false, "error": err}),
        };

        let segments_roundtrip_ok = project.tempo_map().changes().all(|(tick, _)| {
            let Some(frame) = time_map.frame_at(tick) else {
                return false;
            };
            let Some(ceil_tick) = time_map.ceil_tick_at(frame) else {
                return false;
            };
            let Some(beats) = time_map.beats_at_frame(frame) else {
                return false;
            };
            let Some(exact_frame) = time_map.exact_frame_at(tick) else {
                return false;
            };
            let Some(phase) = time_map.fractional_phase_at(tick) else {
                return false;
            };
            ceil_tick <= tick
                && beats.is_finite()
                && exact_frame.is_finite()
                && (0.0..1.0).contains(&phase)
        });
        let loop_roundtrip_ok = loop_range.is_none_or(|range| {
            range.start >= range.end || time_map.loop_frame_range(range).is_some()
        });

        Ok(json!({
            "revision": self.revision,
            "sample_rate": sample_rate,
            "tempo_segments": tempo_segments,
            "meter_segments": meter_segments,
            "loop_range": loop_range.map(|r| json!({"start": r.start.0, "end": r.end.0})),
            "edge_fades": {
                "length_us": edge_fades.length_us,
                "mode": format!("{:?}", edge_fades.mode),
            },
            "counts": {
                "audio_clips": project.clips().len(),
                "note_clips": project.note_clips().len(),
                "lanes": project.lanes().len(),
                "launcher_slots": project.launcher_slots().len(),
                "clip_pools": project.clip_pools().len(),
                "containers": project.containers().len(),
                "take_lanes": project.take_lanes().len(),
            },
            "content_end_tick": content_end_tick,
            "content_end_frames": content_end_frames,
            "index_check": index_check,
            "rate_map_probe": {
                "segment_count": time_map.segment_count(),
                "segments_roundtrip_ok": segments_roundtrip_ok,
                "loop_roundtrip_ok": loop_roundtrip_ok,
                "content_end_beats": content_end_frames.and_then(|f| time_map.beats_at_frame(f)),
                "content_end_ceil_tick": content_end_frames.and_then(|f| time_map.ceil_tick_at(f).map(|t| t.0)),
                "content_end_fractional_phase": time_map.fractional_phase_at(Tick(content_end_tick)),
            }
        }))
    }
}

pub(crate) fn inspect_device_catalog(
    kind_filter: Option<&str>,
    include_ports: bool,
    session: Option<&Session>,
) -> Value {
    let registry = ModuleRegistry::builtin();
    let descriptors = registry.descriptors();
    let modules: Vec<Value> = descriptors
        .into_iter()
        .filter(|desc| kind_filter.is_none_or(|kind| desc.kind.as_ref() == kind))
        .map(|desc| {
            let params: Vec<Value> = desc
                .params
                .definitions()
                .iter()
                .map(|param| {
                    let spec = param.spec();
                    json!({
                        "id": param.id().as_str(),
                        "name": param.name(),
                        "unit": format!("{:?}", param.unit()),
                        "is_live": param.is_live(),
                        "min": spec.min(),
                        "max": spec.max(),
                        "default_value": spec.default_value(),
                        "default_normalized": spec.default_normalized().value(),
                        "curve": format!("{:?}", spec.curve()),
                        "modulatable": spec.is_modulatable(),
                    })
                })
                .collect();
            let mut obj = json!({
                "kind": desc.kind.as_ref(),
                "version": desc.version,
                "version_id": desc.version_id.0,
                "origin": match desc.origin {
                    ModuleOrigin::BuiltinModule => "builtin_module",
                    ModuleOrigin::LegacyEffect => "legacy_effect",
                    ModuleOrigin::ModulatorWrapper => "modulator_wrapper",
                    ModuleOrigin::Plugin => "plugin",
                },
                "scope": format!("{:?}", desc.scope),
                "rate": match desc.rate {
                    RateCapability::ControlRate => "control_rate",
                    RateCapability::AudioRate => "audio_rate",
                },
                "latency_samples": desc.latency_samples,
                "is_cycle_cut": desc.is_cycle_cut(),
                "cost": desc.cost,
                "state_bytes": desc.state_bytes,
                "asset_slots": desc.asset_slots.iter().map(|s| s.as_ref()).collect::<Vec<_>>(),
                "note_range": desc.note_range.as_ref().map(|[lo, hi]| [lo.as_ref(), hi.as_ref()]),
                "params": params,
            });
            if include_ports {
                let ports: Vec<Value> = desc
                    .ports
                    .iter()
                    .map(|port| {
                        json!({
                            "id": port.desc.id.as_str(),
                            "name": port.desc.name.as_ref(),
                            "domain": format!("{:?}", port.desc.domain),
                            "dir": format!("{:?}", port.desc.dir),
                            "unit": format!("{:?}", port.desc.unit),
                            "channels": port.desc.channels,
                            "signal_domain": format!("{:?}", port.signal_domain),
                            "signal_rate": format!("{:?}", port.signal_rate),
                            "audio_rate_modulatable": port.audio_rate_modulatable,
                        })
                    })
                    .collect();
                obj["ports"] = Value::Array(ports);
            }
            obj
        })
        .collect();

    let factory_suites: Vec<Value> = factory_definitions()
        .filter_map(Result::ok)
        .filter(|def| kind_filter.is_none_or(|kind| def.kind == kind))
        .map(|def| {
            json!({
                "kind": def.kind,
                "suite_version": def.suite_version,
                "name": def.name,
                "node_count": def.suite.0.nodes.len(),
                "port_count": def.suite.0.ports.len(),
                "preset_count": def.suite.0.presets.len(),
            })
        })
        .collect();

    let mut out = json!({
        "builtin_count": modules.len(),
        "factory_suite_count": factory_suites.len(),
        "modules": modules,
        "factory_suites": factory_suites,
    });

    if let Some(session) = session {
        let mut session_devices = Vec::new();
        for track in session.project().tracks() {
            collect_session_devices(track.id, &track.devices, kind_filter, &mut session_devices);
        }
        out["session_devices"] = Value::Array(session_devices);
    }
    out
}

fn collect_session_devices(
    track_id: TrackId,
    devices: &[Device],
    kind_filter: Option<&str>,
    out: &mut Vec<Value>,
) {
    for device in devices {
        if kind_filter.is_none_or(|kind| device.kind.as_str() == kind) {
            out.push(json!({
                "track_id": track_id.0,
                "id": device.id.0,
                "kind": device.kind.as_str(),
                "module_version": device.module_version,
                "enabled": device.enabled,
                "is_suite": device.inner.is_some(),
                "param_count": device.params.len(),
                "asset_count": device.assets.len(),
                "nested_node_count": device.inner.as_deref().map_or(0, |suite| suite.nodes.len()),
            }));
        }
        if let Some(suite) = device.inner.as_deref() {
            collect_session_devices(track_id, &suite.nodes, kind_filter, out);
        }
    }
}

fn track_kind_name(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::AudioOrInstrument => "audio_or_instrument",
        TrackKind::Group => "group",
        TrackKind::Return => "return",
        TrackKind::Master => "master",
    }
}

fn studio(project: Project, services: fn() -> Services) -> Studio {
    Studio::from_project(project, Default::default(), PathBuf::new(), services())
}

pub(crate) fn snapshot_workbench(project: Project, services: fn() -> Services) -> Workbench {
    Workbench::from_studio(studio(project, services))
}

pub(crate) fn sample() -> Project {
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(project.next_id());
    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "Sample synth".into(),
            },
        )
        .unwrap();
    let definition = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    history
        .do_(
            &mut project,
            Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: definition.suite_version,
                params: Default::default(),
                inner: definition.suite,
            },
        )
        .unwrap();
    let clip = ClipId(project.next_id());
    history
        .do_(
            &mut project,
            Command::AddNoteClip {
                track,
                start: Tick(0),
                length: Tick(960),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(480),
                    key: 60,
                    velocity: 100,
                }],
            },
        )
        .unwrap();
    project
}
