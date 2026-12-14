use std::collections::BTreeMap;
use std::mem::{size_of, size_of_val};

use serde_json::Value;

use crate::command::{Edit, Step};
use crate::lanes::Lane;
use crate::production::{
    CurveLaneExt, ExprBreakpoint, NoteExpression, SegmentCurve, SurfaceControlDef, SurfaceDef,
    WarpPin,
};
use crate::suite::{Exposed, Panel, Preset, Suite, SuitePort, Wire};
use crate::suite_ops::Lists;
use crate::{
    AssetId, ClipId, ContainerId, Device, DeviceId, LanePoint, ModuleKind, NodePosition, Note,
    NoteId, ParamKey, SendSpec, Target, Tempo, Tick, Track, TrackId,
};

const MAP_ENTRY_OVERHEAD: usize = 32;

fn device_bytes(device: &Device) -> usize {
    instance_bytes(
        &device.kind,
        &device.params,
        &device.assets,
        device.inner.as_deref(),
    )
}

fn instance_bytes(
    kind: &ModuleKind,
    params: &BTreeMap<ParamKey, f64>,
    assets: &BTreeMap<ParamKey, AssetId>,
    inner: Option<&Suite>,
) -> usize {
    fn map_bytes<V>(map: &BTreeMap<ParamKey, V>) -> usize {
        let entry = size_of::<(ParamKey, V)>() + MAP_ENTRY_OVERHEAD;
        map.keys().map(|key| key.as_str().len() + entry).sum()
    }
    kind.as_str().len() + map_bytes(params) + map_bytes(assets) + inner.map_or(0, suite_bytes)
}

fn value_bytes(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::String(text) => text.len(),
            Value::Array(items) => items.iter().map(value_bytes).sum(),
            Value::Object(map) => map
                .iter()
                .map(|(key, item)| key.len() + MAP_ENTRY_OVERHEAD + value_bytes(item))
                .sum(),
            _ => 0,
        }
}

fn wire_bytes(wire: &Wire) -> usize {
    size_of::<Wire>() + wire.from.key.as_str().len() + wire.to.key.as_str().len()
}

fn panel_bytes(panel: &Panel) -> usize {
    let bindings: usize = panel
        .bindings
        .iter()
        .map(|binding| {
            size_of_val(binding) + binding.control.len() + binding.exposed.as_str().len()
        })
        .sum();
    size_of::<Panel>() + panel.name.len() + bindings + value_bytes(&panel.blob)
}

fn preset_bytes(preset: &Preset) -> usize {
    let entry = size_of::<(ParamKey, f64)>() + MAP_ENTRY_OVERHEAD;
    let keys: usize = preset
        .values
        .keys()
        .map(|key| key.as_str().len() + entry)
        .sum();
    size_of::<Preset>() + preset.name.len() + keys
}

fn suite_bytes(suite: &Suite) -> usize {
    let nodes: usize = suite
        .nodes
        .iter()
        .map(|node| size_of::<Device>() + device_bytes(node))
        .sum();
    nodes
        + suite.name.len()
        + suite.node_positions.len() * (size_of::<(DeviceId, NodePosition)>() + MAP_ENTRY_OVERHEAD)
        + suite.wires.iter().map(wire_bytes).sum::<usize>()
        + suite
            .ports
            .iter()
            .map(|port| size_of::<SuitePort>() + port.key.as_str().len())
            .sum::<usize>()
        + suite.exposed.iter().map(exposed_bytes).sum::<usize>()
        + suite.panels.iter().map(panel_bytes).sum::<usize>()
        + suite.presets.iter().map(preset_bytes).sum::<usize>()
}

fn exposed_bytes(exposed: &Exposed) -> usize {
    size_of::<Exposed>()
        + exposed.key.as_str().len()
        + exposed.name.len()
        + exposed.target.as_str().len()
}

fn target_bytes(target: &Target) -> usize {
    match target {
        Target::Param(addr) => addr.key.as_str().len(),
        Target::Gain(_) | Target::Pan(_) => 0,
    }
}

fn lane_bytes(lane: &Lane) -> usize {
    lane.points.capacity() * size_of::<LanePoint>() + target_bytes(&lane.target)
}

fn track_bytes(track: &Track) -> usize {
    let devices: usize = track.devices.iter().map(device_bytes).sum();
    track.name.len()
        + track.devices.capacity() * size_of::<Device>()
        + devices
        + track.sends.capacity() * size_of::<SendSpec>()
}

impl Edit {
    fn heap_bytes(&self) -> usize {
        match self {
            Self::RestoreTrack { track, .. } => track_bytes(track),
            Self::RenameTrack { name, .. } => name.len(),
            Self::RestoreAsset { asset } => asset.rel_path.len() + asset.content_hash.len(),
            Self::SetTempoMap { tempo_map } => {
                tempo_map.changes().count() * size_of::<(Tick, Tempo)>()
            }
            Self::SetMeterMap { meter_map } => size_of_val(meter_map.entries()),
            Self::RestoreDevice { device, .. } => device_bytes(device),
            Self::SetDeviceParam { key, .. } => key.as_str().len(),
            Self::SetDeviceAsset { slot, .. } => slot.as_str().len(),
            Self::NodeSlot { node, wires, .. } => {
                node.as_ref()
                    .map_or(0, |node| size_of::<Device>() + device_bytes(node))
                    + wires
                        .iter()
                        .map(|(_, wire)| wire_bytes(wire))
                        .sum::<usize>()
            }
            Self::WireSlot { wire, .. } => wire.as_ref().map_or(0, wire_bytes),
            Self::PanelSlot { panel, .. } => panel.as_ref().map_or(0, panel_bytes),
            Self::ReplaceInstance { instance, .. } => instance_bytes(
                &instance.kind,
                &instance.params,
                &instance.assets,
                instance.inner.as_deref(),
            ),
            Self::SetLists { lists, .. } => match lists {
                Lists::Ports(ports) => ports
                    .iter()
                    .map(|port| size_of::<SuitePort>() + port.key.as_str().len())
                    .sum(),
                Lists::Exposed(exposed) => exposed.iter().map(exposed_bytes).sum(),
                Lists::Presets(presets) => presets.iter().map(preset_bytes).sum(),
            },
            Self::LauncherSlot { clip, .. } => {
                clip.as_ref().map_or(0, |clip| size_of_val(clip.notes()))
            }
            Self::RestoreNoteClip { clip } => clip.notes.capacity() * size_of::<Note>(),
            Self::RestoreNotes { notes, .. }
            | Self::ReplaceNotes { notes, .. }
            | Self::UpdateNotes { notes, .. } => notes.capacity() * size_of::<Note>(),
            Self::RemoveNotes { ids, .. } => ids.capacity() * size_of::<NoteId>(),
            Self::RestoreLane { lane } => lane_bytes(lane),
            Self::RetargetLane { target, .. } => target_bytes(target),
            Self::SpliceLane { insert, .. } => insert.capacity() * size_of::<LanePoint>(),
            Self::RestoreContainer { container } | Self::SetContainer { container } => {
                container.children.capacity() * size_of::<ClipId>()
                    + container.sub_containers.capacity() * size_of::<ContainerId>()
            }
            Self::RestoreTakeLane { lane } => {
                lane.name.len() + lane.active_ranges.capacity() * size_of::<(Tick, Tick, ClipId)>()
            }
            Self::SetCompRegion { active_ranges, .. } => {
                active_ranges.capacity() * size_of::<(Tick, Tick, ClipId)>()
            }
            Self::SetTrackSends { sends, .. } => sends.capacity() * size_of::<SendSpec>(),
            Self::SetCueRouting { cue } => {
                cue.cued_tracks.len() * (size_of::<TrackId>() + MAP_ENTRY_OVERHEAD)
            }
            Self::SetNoteExpression { expression, .. } => {
                expression.as_ref().map_or(0, |expr: &NoteExpression| {
                    (expr.pitch_envelope.capacity()
                        + expr.pressure_envelope.capacity()
                        + expr.timbre_envelope.capacity())
                        * size_of::<ExprBreakpoint>()
                })
            }
            Self::SetSegmentCurve { target, .. } => target_bytes(target),
            Self::SetCurveLane { target, curves } => {
                target_bytes(target)
                    + curves.as_ref().map_or(0, |ext: &CurveLaneExt| {
                        ext.segments.len()
                            * (size_of::<(Tick, SegmentCurve)>() + MAP_ENTRY_OVERHEAD)
                    })
            }
            Self::SetClipWarpSpec { warp, .. } => warp
                .as_ref()
                .map_or(0, |spec| spec.pins.capacity() * size_of::<WarpPin>()),
            Self::SetDeviceSurface { surface, .. } | Self::SetPanelSurface { surface, .. } => {
                surface.as_ref().map_or(0, |def: &SurfaceDef| {
                    def.controls.capacity() * size_of::<SurfaceControlDef>()
                        + def
                            .controls
                            .iter()
                            .map(|control| {
                                control.label.len()
                                    + control
                                        .target_param
                                        .as_ref()
                                        .map_or(0, |key| key.as_str().len())
                            })
                            .sum::<usize>()
                })
            }
            Self::SetProjectStudioFlags { flags } => {
                flags.snap_division.as_ref().map_or(0, String::len)
                    + flags.grid_division.as_ref().map_or(0, String::len)
            }
            Self::SetSavedInsert { insert, .. } => insert.as_ref().map_or(0, |s| {
                s.state.len()
                    + 2 * size_of::<usize>()
                    + s.stable_id.capacity()
                    + s.name.capacity()
                    + s.version.capacity()
            }),
            Self::SetTrackUiMeta { meta, .. } => meta
                .as_ref()
                .and_then(|m| m.active_automation_target.as_ref())
                .map_or(0, target_bytes),
            Self::SetClipMixProps { .. }
            | Self::SetTakeLaneSourceClip { .. }
            | Self::SetTrackIo { .. }
            | Self::SetClipColor { .. }
            | Self::RemoveLane { .. }
            | Self::RemoveNoteClip { .. }
            | Self::MoveNoteClip { .. }
            | Self::ResizeNoteClip { .. }
            | Self::RemoveTrack { .. }
            | Self::MoveTrack { .. }
            | Self::SetNodePosition { .. }
            | Self::SetTrackMix { .. }
            | Self::RemoveAsset { .. }
            | Self::RestoreClip { .. }
            | Self::RemoveClip { .. }
            | Self::MoveClip { .. }
            | Self::TrimClip { .. }
            | Self::SetAudioRange { .. }
            | Self::SetLoopRange(_)
            | Self::SetEdgeFades(_)
            | Self::RemoveDevice { .. }
            | Self::MoveDevice { .. }
            | Self::SetDeviceEnabled { .. }
            | Self::RestoreClipPool { .. }
            | Self::RemoveClipPool { .. }
            | Self::SetClipPoolLink { .. }
            | Self::SetAudioContent { .. }
            | Self::RemoveContainer { .. }
            | Self::RemoveTakeLane { .. }
            | Self::SetTrackKind { .. }
            | Self::SetTrackParent { .. } => 0,
        }
    }
}

impl Step {
    pub(crate) fn approx_bytes(&self) -> usize {
        size_of::<Self>() + self.forward.heap_bytes() + self.inverse.heap_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Applied, ClipId, Command, EdgeFadeMode, EdgeFades, Meter, MeterMap, ModuleKind, NoteClip,
        Project, TempoMap, TrackId,
    };

    #[test]
    fn every_command_counts_exactly_the_payload_its_edits_hold() {
        let key = |name: &str| ParamKey::new(name).unwrap();
        let entry = size_of::<(ParamKey, f64)>() + 32;
        let mut project = Project::new();
        let track = project.add_track("abc").unwrap();
        let params = [(key("a"), 0.5), (key("bcd"), 0.5)];
        let kind = ModuleKind::new("filter").unwrap();
        let add = |project: &mut Project| {
            let params = params.clone().into();
            project
                .add_device(track, 0, kind.clone(), 1, true, params)
                .unwrap()
        };
        let device = add(&mut project);
        let asset = project.add_asset("audio/a.wav", "c".repeat(64), 1, 48_000, 10);
        let old_meters = project.meter_map().entries().len();
        let tempos = [(Tick(960), Tempo::DEFAULT), (Tick(1_920), Tempo::DEFAULT)];
        let meters = [0, 960, 1_920].map(|tick| (Tick(tick), Meter::COMMON));
        let set = |name: &str| Command::SetDeviceParam {
            id: device,
            key: key(name),
            value: 0.7,
        };
        #[rustfmt::skip]
        let cases = [
            (Command::RenameTrack { id: track, name: "xyz12".into() }, 5 + 3),
            (set("a"), 3),
            (set("long_key"), 3 * 8),
            (Command::RemoveAsset { id: asset.unwrap() }, 11 + 64),
            (Command::SetTempoMap { tempo_map: TempoMap::new(Tempo::DEFAULT, &tempos).unwrap() }, 4 * size_of::<(Tick, Tempo)>()),
            (Command::SetMeterMap { meter_map: MeterMap::new(&meters).unwrap() }, (3 + old_meters) * size_of::<(Tick, Meter)>()),
            (Command::SetEdgeFades(EdgeFades { length_us: 2_000, mode: EdgeFadeMode::OnDemand }), 0),
            (Command::RemoveDevice { id: device }, 6 + (1 + entry) + (3 + entry) + (8 + entry)),
        ];
        let heap = |project: &mut Project, command: Command| {
            let applied: Applied = project.apply(command).unwrap();
            applied.approx_bytes() - size_of::<Applied>() - size_of::<Step>()
        };
        for (command, expected) in cases {
            assert_eq!(heap(&mut project, command.clone()), expected, "{command:?}");
        }
        add(&mut project);
        let slots = project.tracks()[0].devices.capacity() * size_of::<Device>();
        let removed = heap(&mut project, Command::RemoveTrack { id: track });
        assert_eq!(removed, 5 + slots + 6 + (1 + entry) + (3 + entry));
    }

    #[test]
    #[rustfmt::skip]
    fn note_edits_count_the_spare_capacity_of_the_vectors_they_hold() {
        let (clip, rows) = (ClipId(1), || Vec::<Note>::with_capacity(1_000));
        let (row_slots, id_slots) = (rows().capacity(), Vec::<NoteId>::with_capacity(1_000).capacity());
        let held = NoteClip { id: clip, track: TrackId(1), start: Tick(0), length: Tick(1), notes: rows() };
        let edits = [Edit::RestoreNoteClip { clip: held }, Edit::RestoreNotes { clip, notes: rows() }, Edit::ReplaceNotes { clip, notes: rows() }, Edit::UpdateNotes { clip, notes: rows() }];
        for edit in &edits {
            assert_eq!(edit.heap_bytes(), row_slots * size_of::<Note>());
        }
        let removal = Edit::RemoveNotes { clip, ids: Vec::with_capacity(1_000) };
        assert_eq!(removal.heap_bytes(), id_slots * size_of::<NoteId>());
    }
}
