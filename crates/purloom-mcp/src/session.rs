use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use purloom_app::studio::{LoomStageError, ProposalId, Services, Studio};
use purloom_app::TimeMap;
use purloom_core::{
    save_to_string, ClipId, Command, Device, History, ModuleKind, NewNote, Project, SendTap, Tick,
    TrackId, TrackKind, SUITE_KIND,
};
use purloom_devices::{ModuleOrigin, ModuleRegistry, RateCapability};
use purloom_engine::{audible, factory_def, factory_definitions};
use serde_json::{json, Value};

use crate::bridge::grant::{
    Action, Admission, AllowedFolders, ApprovalPort, ApprovalReadFailed, AuditIntent, AuditPort,
    AuditWriteFailed, Capability, Confirmation, Grant, GrantDenial, Operation, OperationId,
    OperationKey, OperationPermit, Permissions, Preset, SessionId,
};
use crate::evidence::Error;
use crate::proposal::{diff_to_json, proposal_summary_json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    R,
    P,
}

impl Mode {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::R => "R",
            Self::P => "P",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OpenSource {
    #[default]
    Auto,
    Builtin,
    ProjectRoot,
}

struct McpApprovalPort;

impl ApprovalPort for McpApprovalPort {
    fn accepted(
        &self,
        _key: OperationKey,
        _confirmation: Confirmation,
    ) -> Result<bool, ApprovalReadFailed> {
        Ok(false)
    }
}

#[derive(Clone, Default)]
struct McpAuditPort {
    entries: Arc<Mutex<Vec<(OperationKey, Capability, u64)>>>,
}

impl AuditPort for McpAuditPort {
    fn write_intent(&self, plan: &Operation) -> Result<(), AuditWriteFailed> {
        let mut guard = self.entries.lock().map_err(|_| AuditWriteFailed)?;
        guard.push((plan.key, plan.capability, plan.expected_revision));
        Ok(())
    }
}

struct ProposalGrantState {
    grant: Grant,
    bridge_session: SessionId,
    next_operation_id: u64,
    staged_permits: BTreeMap<ProposalId, (OperationPermit, AuditIntent)>,
    audit: McpAuditPort,
}

pub(crate) struct Session {
    studio: Studio,
    mode: Mode,
    revision: u64,
    source_label: &'static str,
    proposal_grant: Option<ProposalGrantState>,
}

pub(crate) fn headless() -> Services {
    Services::headless()
}

impl Session {
    pub(crate) fn sample(revision: u64, services: fn() -> Services) -> Self {
        Self {
            studio: studio(sample(), services),
            mode: Mode::R,
            revision,
            source_label: "builtin",
            proposal_grant: None,
        }
    }

    pub(crate) fn open_mode(
        mode: Mode,
        project_root: Option<&Path>,
        export_root: Option<&Path>,
        source: OpenSource,
        next_read_revision: u64,
        services: fn() -> Services,
    ) -> Result<Self, Error> {
        match mode {
            Mode::R => {
                if source == OpenSource::ProjectRoot {
                    return Err(Error(
                        "UNAVAILABLE",
                        "Project and export paths are not available in Mode R",
                    ));
                }
                Ok(Self::sample(next_read_revision, services))
            }
            Mode::P => {
                let use_project_root = match source {
                    OpenSource::Builtin => false,
                    OpenSource::ProjectRoot => {
                        if project_root.is_none() {
                            return Err(Error(
                                "UNAVAILABLE",
                                "No --project-root was configured for Mode P",
                            ));
                        }
                        true
                    }
                    OpenSource::Auto => {
                        project_root.is_some_and(|root| root.join("project.purloom").is_file())
                    }
                };
                let (studio_instance, source_label) = if use_project_root {
                    let root = project_root.ok_or(Error(
                        "UNAVAILABLE",
                        "No --project-root was configured for Mode P",
                    ))?;
                    let opened = Studio::open_folder(root, services()).map_err(|_| {
                        Error(
                            "OPEN_FAILED",
                            "Could not open the configured --project-root project",
                        )
                    })?;
                    (opened, "project_root")
                } else {
                    (studio(sample(), services), "builtin")
                };

                let folders = AllowedFolders::new(
                    project_root.map(Path::to_path_buf),
                    export_root.map(Path::to_path_buf),
                )
                .map_err(|_| Error("UNAVAILABLE", "Configured root folders are invalid"))?;

                let audit = McpAuditPort::default();
                let delivered = [
                    Capability::ReadProjectState,
                    Capability::ReadRendersAndSnapshots,
                    Capability::EditProject,
                ];
                let mut grant = Grant::new(
                    1,
                    1,
                    &delivered,
                    None,
                    folders,
                    Box::new(McpApprovalPort),
                    Box::new(audit.clone()),
                );
                grant.set_audit_ready(true);
                grant.select(Permissions::for_preset(Preset::ReviewEdits));
                let bridge_session = grant
                    .approve(&delivered)
                    .ok_or(Error("UNAVAILABLE", "Could not initialize proposal grant"))?;

                let revision = studio_instance.revision();
                Ok(Self {
                    studio: studio_instance,
                    mode: Mode::P,
                    revision,
                    source_label,
                    proposal_grant: Some(ProposalGrantState {
                        grant,
                        bridge_session,
                        next_operation_id: 1,
                        staged_permits: BTreeMap::new(),
                        audit,
                    }),
                })
            }
        }
    }

    pub(crate) fn source_label(&self) -> &'static str {
        self.source_label
    }

    pub(crate) fn revision(&self) -> u64 {
        match self.mode {
            Mode::R => self.revision,
            Mode::P => self.studio.revision(),
        }
    }

    pub(crate) fn project(&self) -> &Project {
        self.studio.project()
    }

    pub(crate) fn propose_commands(
        &mut self,
        expected_revision: u64,
        label: String,
        mut commands: Vec<Command>,
        operation_id: Option<u64>,
    ) -> Result<Value, (Value, Error)> {
        if self.mode != Mode::P {
            return Err((
                json!({}),
                Error(
                    "PERMISSION_DENIED",
                    "Proposal staging is only authorized in Mode P",
                ),
            ));
        }
        let current_revision = self.studio.revision();
        let grant_state = self.proposal_grant.as_mut().ok_or((
            json!({}),
            Error("UNAVAILABLE", "Proposal grant is unavailable"),
        ))?;

        let op_id = match operation_id {
            Some(id) => id,
            None => {
                let id = grant_state.next_operation_id;
                grant_state.next_operation_id = grant_state.next_operation_id.saturating_add(1);
                id
            }
        };

        let op = Operation {
            key: OperationKey {
                session: grant_state.bridge_session,
                id: OperationId(op_id),
            },
            expected_revision,
            capability: Capability::EditProject,
            action: Action::Standard,
            claimed_preset: Some(Preset::ReviewEdits),
            destructive_edit: false,
            files: Vec::new(),
        };

        let permit = match grant_state.grant.admit(op, current_revision) {
            Admission::Ready(permit) => permit,
            Admission::InFlight => {
                return Err((
                    json!({
                        "operation_id": op_id.to_string(),
                        "current_revision": current_revision,
                    }),
                    Error(
                        "BUSY",
                        "An operation with this operation_id is already staged",
                    ),
                ));
            }
            Admission::Finished(receipt) => {
                let denial = match receipt.result {
                    crate::bridge::grant::OperationResult::Denied(d) => d.code(),
                    _ => "ALREADY_FINISHED",
                };
                return Err((
                    json!({
                        "expected_revision": expected_revision,
                        "current_revision": current_revision,
                        "denial": denial,
                        "receipt": receipt.to_json(),
                    }),
                    Error(
                        "OPERATION_DENIED",
                        "The proposal operation was denied or already completed",
                    ),
                ));
            }
        };

        if permit.confirmation() != Confirmation::Preview {
            let receipt =
                grant_state
                    .grant
                    .deny(permit, current_revision, GrantDenial::ConfirmationRequired);
            return Err((
                json!({"receipt": receipt.to_json()}),
                Error(
                    "CONFIRMATION_REQUIRED",
                    "Proposal staging requires PreviewThenAccept confirmation",
                ),
            ));
        }

        let audit_intent = match grant_state.grant.record_audit_intent(&permit) {
            Ok(intent) => intent,
            Err(reason) => {
                let receipt = grant_state.grant.deny(permit, current_revision, reason);
                return Err((
                    json!({"receipt": receipt.to_json()}),
                    Error(
                        "AUDIT_UNAVAILABLE",
                        "Could not record proposal audit intent",
                    ),
                ));
            }
        };

        if expected_revision != current_revision {
            let receipt =
                grant_state
                    .grant
                    .deny(permit, current_revision, GrantDenial::RevisionConflict);
            return Err((
                json!({
                    "expected_revision": expected_revision,
                    "current_revision": current_revision,
                    "denial": GrantDenial::RevisionConflict.code(),
                    "receipt": receipt.to_json(),
                }),
                Error(
                    "REVISION_CONFLICT",
                    "expected_revision does not match the current studio revision",
                ),
            ));
        }

        let project = self.studio.project();
        for command in &mut commands {
            if let Command::SetClipMixProps {
                clip,
                props: Some(props),
            } = command
            {
                props.muted = project.clip_mix_props(*clip).is_some_and(|mix| mix.muted);
            }
        }

        match self
            .studio
            .stage_proposal_at(expected_revision, label, commands)
        {
            Ok(proposal_id) => {
                grant_state
                    .staged_permits
                    .insert(proposal_id, (permit, audit_intent));
                let staged = self
                    .studio
                    .pending_proposals()
                    .get(&proposal_id)
                    .expect("staged proposal must exist immediately after insertion");
                let audit_count = grant_state.audit.entries.lock().map_or(0, |v| v.len());
                Ok(json!({
                    "proposal_id": proposal_id,
                    "label": staged.label(),
                    "base_revision": staged.base_revision(),
                    "current_revision": self.studio.revision(),
                    "confirmation": "preview",
                    "status": "staged_pending_acceptance",
                    "direct_mutation": false,
                    "operation_id": op_id.to_string(),
                    "session_id": grant_state.bridge_session.serial().to_string(),
                    "audit_entries": audit_count,
                    "diff": diff_to_json(staged.diff_summary(), self.studio.revision()),
                }))
            }
            Err(LoomStageError::StaleRevision { expected, current }) => {
                let receipt =
                    grant_state
                        .grant
                        .deny(permit, current, GrantDenial::RevisionConflict);
                Err((
                    json!({
                        "expected_revision": expected,
                        "current_revision": current,
                        "denial": GrantDenial::RevisionConflict.code(),
                        "receipt": receipt.to_json(),
                    }),
                    Error(
                        "REVISION_CONFLICT",
                        "expected_revision does not match the current studio revision",
                    ),
                ))
            }
            Err(err) => {
                let receipt =
                    grant_state
                        .grant
                        .deny(permit, current_revision, GrantDenial::ActionNotAllowed);
                Err((
                    json!({
                        "expected_revision": expected_revision,
                        "current_revision": current_revision,
                        "reason": err.to_string(),
                        "receipt": receipt.to_json(),
                    }),
                    Error(
                        "PROPOSAL_REJECTED",
                        "The staged proposal commands could not be applied to a scratch snapshot",
                    ),
                ))
            }
        }
    }

    pub(crate) fn inspect_proposal(&self, proposal_id: ProposalId) -> Result<Value, Error> {
        if self.mode != Mode::P {
            return Err(Error(
                "PERMISSION_DENIED",
                "Proposal inspection is only authorized in Mode P",
            ));
        }
        let current_revision = self.studio.revision();
        let staged = self
            .studio
            .pending_proposals()
            .get(&proposal_id)
            .ok_or(Error(
                "PROPOSAL_NOT_FOUND",
                "No staged proposal matches proposal_id",
            ))?;
        Ok(json!({
            "proposal_id": proposal_id,
            "label": staged.label(),
            "base_revision": staged.base_revision(),
            "current_revision": current_revision,
            "stale": staged.is_stale(current_revision),
            "command_count": staged.commands().len(),
            "diff": diff_to_json(staged.diff_summary(), current_revision),
            "scratch_project_json": save_to_string(staged.scratch()),
        }))
    }

    pub(crate) fn list_proposals(&self) -> Result<Value, Error> {
        if self.mode != Mode::P {
            return Err(Error(
                "PERMISSION_DENIED",
                "Proposal listing is only authorized in Mode P",
            ));
        }
        let current_revision = self.studio.revision();
        let proposals: Vec<Value> = self
            .studio
            .pending_proposals()
            .iter()
            .map(|(&id, staged)| proposal_summary_json(id, staged, current_revision))
            .collect();
        Ok(json!({
            "current_revision": current_revision,
            "count": proposals.len(),
            "proposals": proposals,
        }))
    }

    pub(crate) fn audition_proposal(
        &self,
        proposal_id: ProposalId,
        duration_secs: f32,
    ) -> Result<Value, Error> {
        if self.mode != Mode::P {
            return Err(Error(
                "PERMISSION_DENIED",
                "Proposal audition is only authorized in Mode P",
            ));
        }
        let current_revision = self.studio.revision();
        let staged = self
            .studio
            .pending_proposals()
            .get(&proposal_id)
            .ok_or(Error(
                "PROPOSAL_NOT_FOUND",
                "No staged proposal matches proposal_id",
            ))?;
        let pair = staged
            .try_audition_pair(self.studio.project(), duration_secs)
            .map_err(|_| Error("AUDITION_FAILED", "Could not render proposal audition pair"))?;
        Ok(json!({
            "proposal_id": proposal_id,
            "label": staged.label(),
            "base_revision": staged.base_revision(),
            "current_revision": current_revision,
            "stale": staged.is_stale(current_revision),
            "sample_rate": pair.sample_rate,
            "channels": pair.channels,
            "frames": pair.frames,
            "rms_original": pair.rms_original,
            "rms_staged": pair.rms_staged,
            "max_abs_diff": pair.max_abs_diff,
            "differs": pair.differs(),
        }))
    }

    pub(crate) fn discard_proposal(&mut self, proposal_id: ProposalId) -> Result<Value, Error> {
        if self.mode != Mode::P {
            return Err(Error(
                "PERMISSION_DENIED",
                "Proposal discard is only authorized in Mode P",
            ));
        }
        let removed = self.studio.discard_proposal(proposal_id).ok_or(Error(
            "PROPOSAL_NOT_FOUND",
            "No staged proposal matches proposal_id",
        ))?;
        let current_revision = self.studio.revision();
        let receipt = self.proposal_grant.as_mut().and_then(|grant_state| {
            grant_state
                .staged_permits
                .remove(&proposal_id)
                .map(|(permit, _)| grant_state.grant.cancel(permit, current_revision).to_json())
        });
        Ok(json!({
            "proposal_id": proposal_id,
            "label": removed.label(),
            "discarded": true,
            "current_revision": current_revision,
            "receipt": receipt,
        }))
    }

    pub(crate) fn inspect(&self) -> Value {
        let history = self.studio.history();
        json!({
            "revision": self.revision(),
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
            "revision": self.revision(),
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
            "revision": self.revision(),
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
