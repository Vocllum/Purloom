use purloom_core::{
    ClipId, Device, KeySignatureSpec, PortDir, PortDomain, Project, SurfaceDef, SurfaceWidgetKind,
    TrackId, TrackInputSource, TrackOutputDest, WarpStretchMode,
};
use purloom_ui_core::PPQ;
use purloom_widgets::{FilterMode, OscWave};

use super::types::{
    device_kind_from_id, BrowserItemVm, ClipWarpVm, CompTakeVm, ContainerCellVm, ContainerLayerVm,
    DeviceContainerVm, DeviceGraphVm, DeviceParamVm, DevicePresetVm, DeviceSurfaceVm,
    DeviceViewportKind, DeviceVm, ExprLaneKind, GraphNodeVm, GraphPortDomainVm, GraphPortVm,
    GraphWireVm, MidiNoteVm, NoteEnvelopesVm, SendVm, StudioViewModel, SurfaceControlVm,
    SurfaceWidgetKindVm, TrackKindVm,
};

pub fn infer_viewport_kind(kind: &super::types::DeviceKindVm) -> DeviceViewportKind {
    use super::types::DeviceKindVm;
    match kind {
        DeviceKindVm::PolySynth
        | DeviceKindVm::BasicSynth
        | DeviceKindVm::WavetableSynth
        | DeviceKindVm::FmSynth
        | DeviceKindVm::AudioRateFm
        | DeviceKindVm::ModMatrixVoice => DeviceViewportKind::OscillatorAdsr,
        DeviceKindVm::Ladder24 | DeviceKindVm::TiltEq | DeviceKindVm::PeakEq => {
            DeviceViewportKind::FilterEq
        }
        DeviceKindVm::Compressor => DeviceViewportKind::CompressorDynamics,
        DeviceKindVm::Chorus
        | DeviceKindVm::Delay
        | DeviceKindVm::FeedbackEcho
        | DeviceKindVm::Reverb => DeviceViewportKind::TimeScope,
        DeviceKindVm::DrumKit | DeviceKindVm::DrumMachine => DeviceViewportKind::DrumPads,
        DeviceKindVm::Gain => DeviceViewportKind::GainMeter,
        DeviceKindVm::ParallelRack => DeviceViewportKind::Summary,
        DeviceKindVm::Generic { suite_id, .. } => {
            let sid = suite_id.to_ascii_lowercase();
            if sid.contains("peak-eq")
                || sid.contains("lowpass")
                || sid.contains("eq")
                || sid.contains("filter")
            {
                DeviceViewportKind::FilterEq
            } else if sid.contains("synth")
                || sid.contains("fm")
                || sid.contains("osc")
                || sid.contains("sampler")
            {
                DeviceViewportKind::OscillatorAdsr
            } else if sid.contains("compressor") {
                DeviceViewportKind::CompressorDynamics
            } else if sid.contains("delay")
                || sid.contains("echo")
                || sid.contains("reverb")
                || sid.contains("chorus")
            {
                DeviceViewportKind::TimeScope
            } else if sid.contains("drum") {
                DeviceViewportKind::DrumPads
            } else if sid.contains("gain") {
                DeviceViewportKind::GainMeter
            } else {
                DeviceViewportKind::Summary
            }
        }
    }
}

pub fn map_surface_widget_kind(kind: SurfaceWidgetKind) -> SurfaceWidgetKindVm {
    match kind {
        SurfaceWidgetKind::Knob => SurfaceWidgetKindVm::Knob,
        SurfaceWidgetKind::BipolarKnob => SurfaceWidgetKindVm::BipolarKnob,
        SurfaceWidgetKind::VerticalFader => SurfaceWidgetKindVm::VerticalFader,
        SurfaceWidgetKind::Toggle => SurfaceWidgetKindVm::Toggle,
        SurfaceWidgetKind::SteppedSelector => SurfaceWidgetKindVm::SteppedSelector,
        SurfaceWidgetKind::XyPad => SurfaceWidgetKindVm::XyPad,
        SurfaceWidgetKind::Meter => SurfaceWidgetKindVm::Meter,
        SurfaceWidgetKind::Label => SurfaceWidgetKindVm::Label,
        SurfaceWidgetKind::Divider => SurfaceWidgetKindVm::Divider,
    }
}

pub fn project_surface_def(
    def: &SurfaceDef,
    params: &[DeviceParamVm],
    kind: &super::types::DeviceKindVm,
) -> DeviceSurfaceVm {
    let controls = def
        .controls
        .iter()
        .map(|ctrl| {
            let target_param = ctrl.target_param.as_ref().and_then(|pk| {
                let key_str = pk.as_str();
                params.iter().find(|p| p.key == key_str).or_else(|| {
                    params
                        .iter()
                        .find(|p| p.key.rsplit('.').next() == Some(key_str))
                })
            });
            SurfaceControlVm {
                kind: map_surface_widget_kind(ctrl.kind),
                col: ctrl.col,
                row: ctrl.row,
                col_span: ctrl.col_span,
                row_span: ctrl.row_span,
                target_param_key: target_param
                    .map(|p| p.key.clone())
                    .or_else(|| ctrl.target_param.as_ref().map(|k| k.as_str().to_owned())),
                target_param_id: target_param.map(|p| p.id),
                label: ctrl.label.clone(),
            }
        })
        .collect();
    DeviceSurfaceVm {
        columns: def.columns,
        rows: def.rows,
        controls,
        viewport: infer_viewport_kind(kind),
    }
}

/// Normalized `gain_db` value corresponding to `0.0 dB` on `purloom.gain` (`[-120, +24] dB`).
pub const CONTAINER_UNITY_GAIN_NORM: f32 = 120.0 / 144.0;

/// Formats a normalized `purloom.gain` `gain_db` parameter (`0.0..=1.0` -> `[-120, +24] dB`)
/// for container per-layer gain readouts.
pub fn format_container_layer_gain_db(norm: f32) -> String {
    let db = -120.0 + norm.clamp(0.0, 1.0) * 144.0;
    if db <= -119.5 {
        "-∞ dB".to_owned()
    } else if db.abs() < 0.05 {
        "0.0 dB".to_owned()
    } else {
        format!("{db:+.1} dB")
    }
}

fn instrument_voice_target(
    suite: &purloom_core::Suite,
) -> Option<super::types::InstrumentVoiceTarget> {
    use purloom_core::{DeviceId, Wire};
    let incoming = |to: Option<DeviceId>, port: &str| {
        let mut wires = suite
            .wires
            .iter()
            .filter(|w| w.to.node == to && w.to.key.as_str() == port);
        let wire = wires.next()?;
        wires.next().is_none().then_some(wire)
    };
    let source = |wire: &Wire, kind: &str, port: &str| {
        let id = wire.from.node?;
        let node = suite.nodes.iter().find(|n| n.id == id)?;
        (node.enabled && node.kind.as_str() == kind && wire.from.key.as_str() == port).then_some(id)
    };
    let sum = source(incoming(None, "audio_out")?, "purloom.voice-sum", "out")?;
    let amp = source(incoming(Some(sum), "in")?, "purloom.vca", "out")?;
    let env = source(incoming(Some(amp), "gain")?, "purloom.adsr", "env")?;
    let note = source(incoming(Some(env), "gate")?, "purloom.note", "gate")?;
    let notes = incoming(Some(note), "events")?;
    if notes.from.node.is_some() || notes.from.key.as_str() != "notes" {
        return None;
    }
    let filter = source(incoming(Some(amp), "in")?, "purloom.lowpass", "out")?;
    let feed = incoming(Some(filter), "in")?;
    source(feed, "purloom.audio-math", "out")?;
    Some(super::types::InstrumentVoiceTarget {
        note_id: note.0,
        feed_wire_id: feed.id.0,
    })
}

pub fn project_suite_container(
    owner_device_id: u64,
    suite: &purloom_core::Suite,
) -> Option<DeviceContainerVm> {
    let origin_kind = suite.origin.as_ref().map(|o| o.kind.as_str()).unwrap_or("");
    let entry_wires: Vec<&purloom_core::Wire> = suite
        .wires
        .iter()
        .filter(|w| {
            w.from.node.is_none()
                && matches!(w.from.key.as_str(), "audio_in" | "notes" | "in")
                && w.to.node.is_some()
        })
        .collect();
    let mix_rack = suite
        .exposed
        .iter()
        .any(|p| matches!(p.key.as_str(), "mix" | "wet_mix"));
    let direct_fx_tail = |id: u64| {
        let node = Some(purloom_core::DeviceId(id));
        let mut inputs = suite
            .wires
            .iter()
            .filter(|w| w.to.node == node && w.to.key.as_str() == "in");
        let mut outputs = suite
            .wires
            .iter()
            .filter(|w| w.from.node == node && w.from.key.as_str() == "out");
        match (inputs.next(), outputs.next()) {
            (Some(input), Some(output)) => {
                origin_kind == "purloom.fx-layer"
                    && inputs.next().is_none()
                    && outputs.next().is_none()
                    && output.to.node.is_none()
                    && output.to.key.as_str() == "audio_out"
                    && !(mix_rack && input.from.node.is_none())
            }
            _ => false,
        }
    };
    let is_named_container = matches!(
        origin_kind,
        "purloom.fx-layer" | "purloom.instrument-layer" | "purloom.fx-selector" | "purloom.note-fx"
    ) || suite.name.contains("Layer")
        || suite.name.contains("Selector")
        || suite.name.contains("Container")
        || suite.name.contains("Rack");

    let mut distinct_entry_nodes: Vec<purloom_core::DeviceId> = Vec::new();
    for w in &entry_wires {
        if let Some(nid) = w.to.node {
            if !distinct_entry_nodes.contains(&nid) {
                distinct_entry_nodes.push(nid);
            }
        }
    }
    let mut voice_target = None;
    if distinct_entry_nodes.len() == 1 {
        let first_id = distinct_entry_nodes[0];
        let is_note_splitter = suite
            .nodes
            .iter()
            .any(|n| n.id == first_id && n.kind.as_str() == "purloom.note");
        if is_note_splitter {
            let mut fanout: Vec<purloom_core::DeviceId> = Vec::new();
            for w in &suite.wires {
                if w.from.node == Some(first_id) && w.from.key.as_str() == "pitch" {
                    if let Some(tid) = w.to.node {
                        if !fanout.contains(&tid) {
                            fanout.push(tid);
                        }
                    }
                }
            }
            if !fanout.is_empty() {
                if origin_kind == "purloom.instrument-layer" {
                    voice_target = instrument_voice_target(suite)
                        .filter(|target| target.note_id == first_id.0);
                }
                distinct_entry_nodes = fanout;
            }
        }
    }
    if !is_named_container && distinct_entry_nodes.len() < 2 {
        return None;
    }

    let is_instrument = origin_kind == "purloom.instrument-layer"
        || suite
            .ports
            .iter()
            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Event);

    let mut incoming_audio_count: std::collections::BTreeMap<u64, usize> =
        std::collections::BTreeMap::new();
    for w in &suite.wires {
        if let Some(to_id) = w.to.node {
            if matches!(w.to.key.as_str(), "in" | "a" | "b") {
                *incoming_audio_count.entry(to_id.0).or_insert(0) += 1;
            }
        }
    }
    let is_shared_summer = |nid: purloom_core::DeviceId| -> bool {
        suite.nodes.iter().any(|n| {
            n.id == nid
                && n.kind.as_str() == "purloom.audio-math"
                && incoming_audio_count.get(&nid.0).copied().unwrap_or(0) >= 2
        })
    };

    let mut layers = Vec::new();
    for (idx, &start_id) in distinct_entry_nodes.iter().enumerate() {
        let mut chain_nodes: Vec<&purloom_core::Device> = Vec::new();
        let mut cur = Some(start_id);
        let mut visited = std::collections::BTreeSet::new();
        while let Some(nid) = cur {
            if !visited.insert(nid.0) || is_shared_summer(nid) {
                break;
            }
            let Some(node) = suite.nodes.iter().find(|n| n.id == nid) else {
                break;
            };
            chain_nodes.push(node);
            cur = suite
                .wires
                .iter()
                .find(|w| {
                    w.from.node == Some(nid)
                        && matches!(w.from.key.as_str(), "out" | "notes" | "audio_out")
                        && w.to.node.is_some()
                })
                .and_then(|w| w.to.node);
        }

        // If a layer ends with a leaf `purloom.gain` node, that node owns the per-layer
        // output level knob (`0 dB` = `CONTAINER_UNITY_GAIN_NORM` by default). For legacy
        // nested-suite layers (`fx-layer-1.json`), inspect the inner suite's tail `purloom.gain`.
        let mut gain_node_id: Option<u64> = None;
        let mut gain_norm: f32 = CONTAINER_UNITY_GAIN_NORM;
        let mut cell_nodes: &[&purloom_core::Device] = &chain_nodes;
        if let Some(&tail) = chain_nodes.last() {
            if tail.inner.is_none() && tail.kind.as_str() == "purloom.gain" {
                gain_node_id = Some(tail.id.0);
                gain_norm = tail
                    .params
                    .iter()
                    .find(|(k, _)| k.as_str() == "gain_db")
                    .map_or(CONTAINER_UNITY_GAIN_NORM, |(_, &v)| {
                        (v as f32).clamp(0.0, 1.0)
                    });
                cell_nodes = &chain_nodes[..chain_nodes.len() - 1];
            } else if let Some(inner_suite) = tail.inner.as_deref() {
                if let Some(inner_gain) = inner_suite
                    .nodes
                    .iter()
                    .rev()
                    .find(|n| n.inner.is_none() && n.kind.as_str() == "purloom.gain")
                {
                    gain_node_id = Some(inner_gain.id.0);
                    gain_norm = inner_gain
                        .params
                        .iter()
                        .find(|(k, _)| k.as_str() == "gain_db")
                        .map_or(CONTAINER_UNITY_GAIN_NORM, |(_, &v)| {
                            (v as f32).clamp(0.0, 1.0)
                        });
                }
            }
        }

        let mut cells = Vec::with_capacity(cell_nodes.len());
        for &node in cell_nodes {
            let kind_str = node.kind.as_str();
            let is_gain = node.inner.is_none() && kind_str == "purloom.gain";
            let is_passthrough_slot = is_gain
                && node.def == 0
                && node
                    .params
                    .iter()
                    .find(|(key, _)| key.as_str() == "gain_db")
                    .is_none_or(|(_, norm)| {
                        (*norm as f32 - CONTAINER_UNITY_GAIN_NORM).abs() < 1e-6
                    });
            let domain_badge = if is_passthrough_slot {
                "PASS"
            } else if kind_str.contains("synth")
                || kind_str.contains("osc")
                || kind_str.contains("drum")
            {
                "INST"
            } else if kind_str.contains("lfo")
                || kind_str.contains("env")
                || kind_str.contains("follower")
            {
                "MOD"
            } else {
                "FX"
            };
            let (label, primary_readout) =
                if kind_str == "purloom.osc" && origin_kind == "purloom.instrument-layer" {
                    let wave = node
                        .params
                        .iter()
                        .find(|(k, _)| k.as_str() == "wave")
                        .map_or(0, |(_, v)| (v.clamp(0.0, 1.0) * 3.0).round() as u8);
                    let label = match wave {
                        1 => "锯齿波",
                        2 => "方波",
                        3 => "三角波",
                        _ => "正弦波",
                    };
                    (label.to_owned(), "OSC".to_owned())
                } else if is_gain {
                    let norm = node
                        .params
                        .iter()
                        .find(|(k, _)| k.as_str() == "gain_db")
                        .map_or(CONTAINER_UNITY_GAIN_NORM, |(_, &v)| {
                            (v as f32).clamp(0.0, 1.0)
                        });
                    (
                        if is_passthrough_slot {
                            "空直通槽"
                        } else {
                            "增益"
                        }
                        .to_owned(),
                        format_container_layer_gain_db(norm),
                    )
                } else {
                    let readout = node
                        .params
                        .iter()
                        .next()
                        .map(|(k, v)| {
                            format!(
                                "{} {:.0}%",
                                short_kind_name(k.as_str()),
                                v.clamp(0.0, 1.0) * 100.0
                            )
                        })
                        .unwrap_or_else(|| "Active".to_owned());
                    let name = if kind_str == "purloom.lowpass" {
                        "单声道低通".to_owned()
                    } else if kind_str == "purloom.peq" {
                        "Peak EQ".to_owned()
                    } else {
                        short_kind_name(kind_str)
                    };
                    (name, readout)
                };
            let editable: &[(&str, &str)] = match (origin_kind, kind_str, node.inner.is_none()) {
                ("purloom.fx-layer", "purloom.lowpass", true) => {
                    &[("cutoff", "截止频率 Hz…"), ("q", "共振 Q…")]
                }
                ("purloom.fx-layer", "purloom.peq", true) => &[
                    ("freq", "中心频率 Hz…"),
                    ("gain_db", "增益 dB…"),
                    ("q", "带宽 Q…"),
                ],
                _ => &[],
            };
            let controls = editable
                .iter()
                .filter_map(|&(key, label)| {
                    let binding = if let Some(exp) = suite
                        .exposed
                        .iter()
                        .find(|e| e.node == node.id && e.target.as_str() == key)
                    {
                        exp.key.as_str().to_owned()
                    } else {
                        let qualified = format!("{}.{}", node.id.0, key);
                        if suite.exposed.iter().any(|e| e.key.as_str() == qualified) {
                            return None;
                        }
                        qualified
                    };
                    Some(super::types::LayerControlVm {
                        key,
                        label,
                        binding,
                    })
                })
                .collect();
            cells.push(ContainerCellVm {
                node_id: node.id.0,
                kind: kind_str.to_owned(),
                label,
                enabled: node.enabled,
                domain_badge,
                primary_readout,
                controls,
            });
        }
        if !cells.is_empty() || gain_node_id.is_some() {
            layers.push(ContainerLayerVm {
                index: idx,
                name: format!("L{}", idx + 1),
                cells,
                gain_node_id,
                gain_norm,
                effect_target: gain_node_id.filter(|&id| {
                    direct_fx_tail(id)
                        && cell_nodes.iter().all(|n| {
                            incoming_audio_count.get(&n.id.0) == Some(&1)
                                && suite
                                    .wires
                                    .iter()
                                    .filter(|w| {
                                        w.from.node == Some(n.id) && w.from.key.as_str() == "out"
                                    })
                                    .count()
                                    == 1
                        })
                }),
            });
        }
    }

    if layers.is_empty() {
        let fallback_cells: Vec<ContainerCellVm> = suite
            .nodes
            .iter()
            .filter(|n| !is_shared_summer(n.id))
            .map(|node| ContainerCellVm {
                node_id: node.id.0,
                kind: node.kind.as_str().to_owned(),
                label: short_kind_name(node.kind.as_str()),
                enabled: node.enabled,
                domain_badge: "FX",
                primary_readout: "Active".to_owned(),
                controls: Vec::new(),
            })
            .collect();
        if !fallback_cells.is_empty() {
            layers.push(ContainerLayerVm {
                index: 0,
                name: "L1".to_owned(),
                cells: fallback_cells,
                gain_node_id: None,
                gain_norm: CONTAINER_UNITY_GAIN_NORM,
                effect_target: None,
            });
        }
    }
    if layers.is_empty() {
        return None;
    }

    if origin_kind == "purloom.fx-layer" && layers.len() > 1 {
        let output_order: std::collections::BTreeMap<_, _> = suite
            .wires
            .iter()
            .filter(|w| w.to.node.is_none() && w.to.key.as_str() == "audio_out")
            .enumerate()
            .filter_map(|(index, w)| Some((w.from.node?.0, index)))
            .collect();
        let output_index = |l: &ContainerLayerVm| {
            l.gain_node_id
                .and_then(|id| output_order.get(&id).copied())
                .or_else(|| output_order.get(&l.cells.last()?.node_id).copied())
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut shared = std::collections::BTreeSet::new();
        for layer in &layers {
            for node in layer
                .cells
                .iter()
                .map(|c| c.node_id)
                .chain(layer.gain_node_id)
            {
                if !seen.insert(node) {
                    shared.insert(node);
                }
            }
        }
        if shared.is_empty() && layers.iter().all(|l| output_index(l).is_some()) {
            layers.sort_by_key(output_index);
            for (index, layer) in layers.iter_mut().enumerate() {
                layer.index = index;
                layer.name = format!("L{}", index + 1);
            }
        } else {
            for layer in &mut layers {
                layer.effect_target = None;
                if layer.gain_node_id.is_some_and(|id| shared.contains(&id)) {
                    layer.gain_node_id = None;
                }
            }
        }
    }

    let mode_label = match origin_kind {
        "purloom.fx-selector" => "Selector 切换层格".to_owned(),
        "purloom.instrument-layer" => "Instrument 层格".to_owned(),
        "purloom.note-fx" => "Note FX 层格".to_owned(),
        _ => "FX Layer 2D 容器".to_owned(),
    };
    Some(DeviceContainerVm {
        owner_device_id,
        mode_label,
        is_instrument,
        voice_target,
        layers,
        selected_node_id: None,
    })
}

pub(super) fn gain_to_db(gain: f32) -> f32 {
    if gain <= 1e-4 {
        -60.0
    } else {
        (20.0 * gain.log10()).clamp(-60.0, 6.0)
    }
}

pub(super) fn short_kind_name(kind: &str) -> String {
    let tail = kind.rsplit('.').next().unwrap_or(kind);
    match tail {
        "peq" | "peak-eq" | "peak_eq" => return "Peak EQ".to_owned(),
        "eq" => return "EQ".to_owned(),
        "lfo" => return "LFO".to_owned(),
        "svf" => return "SVF Filter".to_owned(),
        "lowpass" => return "Ladder 24".to_owned(),
        "fm-synth" | "fm_synth" => return "FM Synth".to_owned(),
        "audio-rate-fm" | "audio_rate_fm" => return "Audio-Rate FM".to_owned(),
        "gain_db" | "gain-db" => return "Gain".to_owned(),
        _ => {}
    }
    let mut out = String::new();
    for (i, part) in tail.split(['-', '_']).filter(|s| !s.is_empty()).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        kind.to_owned()
    } else {
        out
    }
}

fn device_category(device: &Device) -> &'static str {
    if let Some(suite) = device.inner.as_deref() {
        let has_event_in = suite
            .ports
            .iter()
            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Event);
        if has_event_in {
            return "Instrument";
        }
        let has_audio_in = suite
            .ports
            .iter()
            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Audio);
        if has_audio_in {
            return "Effect";
        }
        "Utility"
    } else {
        "Module"
    }
}

fn find_suite_node(suite: &purloom_core::Suite, id: purloom_core::DeviceId) -> Option<&Device> {
    for node in &suite.nodes {
        if node.id == id {
            return Some(node);
        }
        if let Some(sub) = node.inner.as_deref() {
            if let Some(found) = find_suite_node(sub, id) {
                return Some(found);
            }
        }
    }
    None
}

pub fn project_devices_for_track(project: &Project, track_id: u64) -> Vec<DeviceVm> {
    let Some(track) = project.track(TrackId(track_id)) else {
        return Vec::new();
    };
    track
        .devices
        .iter()
        .map(|d| {
            let category = device_category(d).to_owned();
            if let Some(suite) = d.inner.as_deref() {
                let suite_id = suite.origin.as_ref().map_or_else(
                    || d.kind.as_str().to_owned(),
                    |o| o.kind.as_str().to_owned(),
                );
                let name = if suite.name.is_empty() {
                    short_kind_name(&suite_id)
                } else {
                    suite.name.clone()
                };
                let panel_order: Vec<&purloom_core::Exposed> = suite
                    .panels
                    .first()
                    .filter(|p| !p.bindings.is_empty())
                    .map(|p| {
                        p.bindings
                            .iter()
                            .filter_map(|b| suite.exposed.iter().find(|e| e.key == b.exposed))
                            .collect()
                    })
                    .unwrap_or_else(|| suite.exposed.iter().collect());
                let mut params = Vec::with_capacity(panel_order.len());
                for (idx, exp) in panel_order.into_iter().enumerate() {
                    let norm = find_suite_node(suite, exp.node)
                        .and_then(|node| node.params.get(&exp.target).copied())
                        .unwrap_or(0.5)
                        .clamp(0.0, 1.0) as f32;
                    let mod_sum: f32 = suite
                        .wires
                        .iter()
                        .filter(|w| w.to.node == Some(exp.node) && w.to.key == exp.target)
                        .map(|w| w.amount as f32)
                        .sum();
                    let mod_range = (mod_sum.abs() > 1e-4).then(|| mod_sum.clamp(-1.0, 1.0));
                    params.push(DeviceParamVm {
                        id: d.id.0.wrapping_mul(1024).wrapping_add(idx as u64),
                        key: exp.key.as_str().to_owned(),
                        label: if exp.name.is_empty() {
                            exp.key.as_str().to_owned()
                        } else {
                            exp.name.clone()
                        },
                        unit: "%".to_owned(),
                        min: 0.0,
                        max: 1.0,
                        default: 0.5,
                        value: norm,
                        bipolar: false,
                        mod_range,
                        readout: format!("{:.0}%", norm * 100.0),
                    });
                }
                let kind = device_kind_from_id(&suite_id, &category);
                let surface = project
                    .device_surface(d.id)
                    .map(|s| project_surface_def(s, &params, &kind));
                DeviceVm {
                    id: d.id.0,
                    name,
                    preset: "Default".to_owned(),
                    subtitle: category.clone(),
                    kind,
                    enabled: d.enabled,
                    osc_wave: OscWave::Saw,
                    filter_mode: FilterMode::LowPass24,
                    tilt_linear: true,
                    params,
                    presets: vec![DevicePresetVm {
                        name: "Default".to_owned(),
                        is_user: false,
                        category,
                    }],
                    active_param_page: 0,
                    surface,
                    show_all_params: false,
                    container: project_suite_container(d.id.0, suite),
                }
            } else {
                let kind_str = d.kind.as_str().to_owned();
                let params: Vec<DeviceParamVm> = d
                    .params
                    .iter()
                    .enumerate()
                    .map(|(idx, (k, v))| {
                        let norm = (*v).clamp(0.0, 1.0) as f32;
                        DeviceParamVm {
                            id: d.id.0.wrapping_mul(1024).wrapping_add(idx as u64),
                            key: k.as_str().to_owned(),
                            label: short_kind_name(k.as_str()),
                            unit: "%".to_owned(),
                            min: 0.0,
                            max: 1.0,
                            default: 0.5,
                            value: norm,
                            bipolar: false,
                            mod_range: None,
                            readout: format!("{:.0}%", norm * 100.0),
                        }
                    })
                    .collect();
                let kind = device_kind_from_id(&kind_str, &category);
                let surface = project
                    .device_surface(d.id)
                    .map(|s| project_surface_def(s, &params, &kind));
                DeviceVm {
                    id: d.id.0,
                    name: short_kind_name(&kind_str),
                    preset: "Default".to_owned(),
                    subtitle: category.clone(),
                    kind,
                    enabled: d.enabled,
                    osc_wave: OscWave::Saw,
                    filter_mode: FilterMode::LowPass24,
                    tilt_linear: true,
                    params,
                    presets: vec![DevicePresetVm {
                        name: "Default".to_owned(),
                        is_user: false,
                        category,
                    }],
                    active_param_page: 0,
                    surface,
                    show_all_params: false,
                    container: None,
                }
            }
        })
        .collect()
}

pub fn project_sends_for_track(project: &Project, track_id: u64) -> Vec<SendVm> {
    let Some(track) = project.track(TrackId(track_id)) else {
        return Vec::new();
    };
    track
        .sends
        .iter()
        .map(|s| {
            let name = project
                .track(s.target)
                .map_or_else(|| format!("Track {}", s.target.0), |t| t.name.clone());
            let db = gain_to_db(s.gain);
            let norm = (s.gain / 1.0).clamp(0.0, 1.0);
            SendVm {
                id: s.target.0,
                name,
                db,
                norm,
            }
        })
        .collect()
}

pub fn project_notes_for_clip(project: &Project, clip_id: u64) -> Vec<MidiNoteVm> {
    project_notes_for_lane(project, clip_id, ExprLaneKind::Timbre)
}

pub(super) fn project_notes_for_lane(
    project: &Project,
    clip_id: u64,
    lane: ExprLaneKind,
) -> Vec<MidiNoteVm> {
    let Some(nc) = project.note_clip(ClipId(clip_id)) else {
        return Vec::new();
    };
    nc.notes()
        .iter()
        .map(|n| {
            let expr = project.note_expression(n.id);
            let envelopes = expr
                .filter(|e| {
                    !(e.timbre_envelope.is_empty()
                        && e.pressure_envelope.is_empty()
                        && e.pitch_envelope.is_empty())
                })
                .map(|e| {
                    Box::new(NoteEnvelopesVm {
                        length_ticks: n.length.0.max(1),
                        timbre: e.timbre_envelope.clone(),
                        pressure: e.pressure_envelope.clone(),
                        pitch: e.pitch_envelope.clone(),
                    })
                });
            let mut note = MidiNoteVm {
                id: n.id.0,
                start_beat: (n.start.0 as f64 / PPQ) as f32,
                len_beats: ((n.length.0 as f64) / PPQ).max(0.01) as f32,
                pitch: i32::from(n.key),
                velocity: n.velocity,
                release_velocity: expr.map_or(64, |e| e.release_velocity),
                chance: expr.map_or(1.0, |e| e.chance),
                gain_db: expr.map_or(0.0, |e| e.gain_db),
                pan: expr.map_or(0.0, |e| e.pan),
                timbre: expr.map_or(0.0, |e| e.timbre),
                pressure: expr.map_or(0.0, |e| e.pressure),
                pitch_bend_cents: expr.map_or(0.0, |e| e.pitch_bend_cents),
                selected: false,
                envelopes,
                mpe_curve: Vec::new(),
            };
            note.project_curve(lane);
            note
        })
        .collect()
}

pub fn project_comp_takes_for_track(project: &Project, track_id: u64) -> Vec<CompTakeVm> {
    project
        .take_lanes()
        .values()
        .filter(|lane| lane.track.0 == track_id)
        .enumerate()
        .map(|(index, lane)| {
            let source_clip = lane
                .source_clip
                .or_else(|| lane.active_ranges.first().map(|&(_, _, cid)| cid));
            let peaks = source_clip
                .and_then(|cid| project.clips().get(&cid))
                .and_then(|c| project.assets().get(&c.asset).map(|a| (c, a)))
                .map(|(c, a)| {
                    if c.source_frames == 0 || a.frames == 0 {
                        Vec::new()
                    } else {
                        let cols = 128_usize;
                        let mut out = Vec::with_capacity(cols);
                        let seed = c.id.0 ^ lane.id.0.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                        for i in 0..cols {
                            let t = i as f32 / cols as f32;
                            let env = (0.35
                                + 0.45
                                    * (t * std::f32::consts::TAU * 4.0 + (seed % 7) as f32)
                                        .sin()
                                        .abs())
                            .clamp(0.1, 0.9);
                            out.push((-env, env));
                        }
                        out
                    }
                })
                .unwrap_or_default();
            CompTakeVm {
                id: lane.id.0,
                index: index + 1,
                label: lane.name.clone(),
                subtitle: format!("Take {}", index + 1),
                usage_label: if lane.active_ranges.is_empty() {
                    "未使用".to_owned()
                } else {
                    format!("{} 段", lane.active_ranges.len())
                },
                solo: false,
                source_clip_id: source_clip.map(|c| c.0),
                active_ranges: lane
                    .active_ranges
                    .iter()
                    .map(|(s, e, _)| ((s.0 as f64 / PPQ) as f32, (e.0 as f64 / PPQ) as f32))
                    .collect(),
                peaks,
            }
        })
        .collect()
}

/// Groups browser items contiguously by `section` in first-seen order so category headers
/// never repeat in the Browser list.
pub fn group_browser_items_by_section(items: Vec<BrowserItemVm>) -> Vec<BrowserItemVm> {
    let mut section_order: Vec<String> = Vec::new();
    for item in &items {
        if !section_order.iter().any(|s| s == &item.section) {
            section_order.push(item.section.clone());
        }
    }
    let mut out = Vec::with_capacity(items.len());
    for sec in section_order {
        for item in &items {
            if item.section == sec {
                out.push(item.clone());
            }
        }
    }
    out
}

pub(super) fn format_key_signature(spec: KeySignatureSpec) -> String {
    const ROOTS: [&str; 12] = [
        "C",
        "C#",
        "D",
        "E\u{266D}",
        "E",
        "F",
        "F#",
        "G",
        "A\u{266D}",
        "A",
        "B\u{266D}",
        "B",
    ];
    let root = ROOTS
        .get(usize::from(spec.root_pitch_class))
        .copied()
        .unwrap_or("C");
    let scale = match spec.scale_code {
        0 => "大调",
        1 => "小调",
        2 => "Dorian",
        3 => "Phrygian",
        4 => "Lydian",
        5 => "Mixolydian",
        6 => "Locrian",
        _ => "调式",
    };
    format!("{root} {scale}")
}

pub(super) fn format_track_input_label(
    input: TrackInputSource,
    project: &Project,
    kind: TrackKindVm,
) -> String {
    match input {
        TrackInputSource::None => match kind {
            TrackKindVm::Midi => "全部 MIDI · 通道 1".to_owned(),
            TrackKindVm::Audio => "立体声输入 1–2".to_owned(),
            TrackKindVm::AudioOrInstrument => TrackKindVm::AudioOrInstrument
                .default_input_label()
                .to_owned(),
            TrackKindVm::Group => "编组总线".to_owned(),
            TrackKindVm::Return => "效果返回".to_owned(),
            TrackKindVm::Master => "内部总线".to_owned(),
        },
        TrackInputSource::AllMidi { channel: Some(ch) } => format!("全部 MIDI · 通道 {ch}"),
        TrackInputSource::AllMidi { channel: None } => "全部 MIDI".to_owned(),
        TrackInputSource::StereoAudio { pair } => {
            let ch1 = pair.saturating_mul(2).saturating_add(1);
            format!("立体声输入 {ch1}–{}", ch1 + 1)
        }
        TrackInputSource::MonoAudio { channel } => format!("单声道输入 {}", channel + 1),
        TrackInputSource::TrackOutput { track } => project
            .track(track)
            .map_or_else(|| format!("轨道 {}", track.0), |t| t.name.clone()),
    }
}

pub(super) fn format_track_output_label(
    output: TrackOutputDest,
    parent_group: Option<TrackId>,
    project: &Project,
    kind: TrackKindVm,
) -> String {
    match output {
        TrackOutputDest::ParentOrMaster => {
            if kind == TrackKindVm::Master {
                "输出 1–2".to_owned()
            } else if let Some(pid) = parent_group {
                project
                    .track(pid)
                    .map_or_else(|| "Master".to_owned(), |p| p.name.clone())
            } else {
                "Master".to_owned()
            }
        }
        TrackOutputDest::Master => "Master".to_owned(),
        TrackOutputDest::Track(tid) => project
            .track(tid)
            .map_or_else(|| format!("轨道 {}", tid.0), |t| t.name.clone()),
        TrackOutputDest::HardwareStereo { pair } => {
            let ch1 = pair.saturating_mul(2).saturating_add(1);
            format!("输出 {ch1}–{}", ch1 + 1)
        }
        TrackOutputDest::None => "无输出".to_owned(),
    }
}

fn infer_port_domain(port_key: &str) -> GraphPortDomainVm {
    let k = port_key.to_ascii_lowercase();
    if k.contains("note") || k.contains("event") || k.contains("midi") {
        GraphPortDomainVm::Event
    } else if k.contains("in")
        || k.contains("out")
        || k.contains("audio")
        || k.contains("left")
        || k.contains("right")
    {
        if k == "mod_out" || k == "lfo_out" || k == "env_out" {
            GraphPortDomainVm::Control
        } else {
            GraphPortDomainVm::Audio
        }
    } else {
        GraphPortDomainVm::Control
    }
}

fn port_domain_from_core(domain: PortDomain) -> GraphPortDomainVm {
    match domain {
        PortDomain::Audio => GraphPortDomainVm::Audio,
        PortDomain::Event => GraphPortDomainVm::Event,
        PortDomain::Control => GraphPortDomainVm::Control,
    }
}

pub fn project_device_graphs_for_track(project: &Project, track_id: u64) -> Vec<DeviceGraphVm> {
    let Some(track) = project.track(TrackId(track_id)) else {
        return Vec::new();
    };
    let mut graphs = Vec::new();
    for dev in &track.devices {
        let Some(suite) = dev.inner.as_deref() else {
            continue;
        };
        let mut suite_inputs = Vec::new();
        let mut suite_outputs = Vec::new();
        for p in &suite.ports {
            let vm = GraphPortVm {
                key: p.key.as_str().to_owned(),
                label: p.key.as_str().to_owned(),
                is_output: p.dir == PortDir::Out,
                domain: port_domain_from_core(p.domain),
            };
            if p.dir == PortDir::Out {
                suite_outputs.push(vm);
            } else {
                suite_inputs.push(vm);
            }
        }
        if suite_inputs.is_empty() {
            suite_inputs.push(GraphPortVm {
                key: "in".to_owned(),
                label: "In".to_owned(),
                is_output: false,
                domain: GraphPortDomainVm::Audio,
            });
        }
        if suite_outputs.is_empty() {
            suite_outputs.push(GraphPortVm {
                key: "out".to_owned(),
                label: "Out".to_owned(),
                is_output: true,
                domain: GraphPortDomainVm::Audio,
            });
        }

        let mut nodes = Vec::with_capacity(suite.nodes.len());
        for (idx, n) in suite.nodes.iter().enumerate() {
            let (x, y) = suite.node_positions.get(&n.id).map_or_else(
                || {
                    let col = (idx % 4) as f32;
                    let row = (idx / 4) as f32;
                    (110.0 + col * 204.0, 24.0 + row * 102.0)
                },
                |pos| (pos.x(), pos.y()),
            );
            let mut inputs: Vec<GraphPortVm> = Vec::new();
            let mut outputs: Vec<GraphPortVm> = Vec::new();
            for w in &suite.wires {
                if w.to.node == Some(n.id) {
                    let k = w.to.key.as_str();
                    if !inputs.iter().any(|p| p.key == k) {
                        inputs.push(GraphPortVm {
                            key: k.to_owned(),
                            label: k.to_owned(),
                            is_output: false,
                            domain: infer_port_domain(k),
                        });
                    }
                }
                if w.from.node == Some(n.id) {
                    let k = w.from.key.as_str();
                    if !outputs.iter().any(|p| p.key == k) {
                        let domain = if n.kind.as_str().contains("lfo")
                            || n.kind.as_str().contains("adsr")
                            || n.kind.as_str().contains("follower")
                            || n.kind.as_str().contains("macro")
                            || n.kind.as_str().contains("random")
                            || n.kind.as_str().contains("math")
                        {
                            GraphPortDomainVm::Control
                        } else {
                            infer_port_domain(k)
                        };
                        outputs.push(GraphPortVm {
                            key: k.to_owned(),
                            label: k.to_owned(),
                            is_output: true,
                            domain,
                        });
                    }
                }
            }
            if inputs.is_empty() {
                inputs.push(GraphPortVm {
                    key: "in".to_owned(),
                    label: "in".to_owned(),
                    is_output: false,
                    domain: GraphPortDomainVm::Audio,
                });
            }
            if outputs.is_empty() {
                let is_mod = n.kind.as_str().contains("lfo")
                    || n.kind.as_str().contains("adsr")
                    || n.kind.as_str().contains("follower")
                    || n.kind.as_str().contains("macro");
                outputs.push(GraphPortVm {
                    key: "out".to_owned(),
                    label: "out".to_owned(),
                    is_output: true,
                    domain: if is_mod {
                        GraphPortDomainVm::Control
                    } else {
                        GraphPortDomainVm::Audio
                    },
                });
            }
            let params: Vec<(String, f32)> = n
                .params
                .iter()
                .take(4)
                .map(|(k, v)| (k.as_str().to_owned(), *v as f32))
                .collect();
            nodes.push(GraphNodeVm {
                id: n.id.0,
                kind: n.kind.as_str().to_owned(),
                label: short_kind_name(n.kind.as_str()),
                x,
                y,
                inputs,
                outputs,
                params,
            });
        }

        let wires = suite
            .wires
            .iter()
            .map(|w| {
                let from_node = w.from.node.map(|id| id.0);
                let to_node = w.to.node.map(|id| id.0);
                let domain = if let Some(fnid) = from_node {
                    nodes
                        .iter()
                        .find(|n| n.id == fnid)
                        .and_then(|n| n.outputs.iter().find(|p| p.key == w.from.key.as_str()))
                        .map(|p| p.domain)
                        .unwrap_or_else(|| infer_port_domain(w.to.key.as_str()))
                } else {
                    suite_inputs
                        .iter()
                        .find(|p| p.key == w.from.key.as_str())
                        .map(|p| p.domain)
                        .unwrap_or_else(|| infer_port_domain(w.from.key.as_str()))
                };
                GraphWireVm {
                    id: w.id.0,
                    from_node,
                    from_port: w.from.key.as_str().to_owned(),
                    to_node,
                    to_port: w.to.key.as_str().to_owned(),
                    amount: w.amount as f32,
                    domain,
                }
            })
            .collect();

        let exposed_keys = suite
            .exposed
            .iter()
            .map(|e| e.key.as_str().to_owned())
            .collect();

        graphs.push(DeviceGraphVm {
            owner_device_id: dev.id.0,
            name: if suite.name.is_empty() {
                short_kind_name(dev.kind.as_str())
            } else {
                suite.name.clone()
            },
            suite_inputs,
            suite_outputs,
            nodes,
            wires,
            exposed_keys,
        });
    }
    graphs
}

pub fn warp_mode_label(mode: WarpStretchMode) -> &'static str {
    match mode {
        WarpStretchMode::Off => "关闭",
        WarpStretchMode::Uniform => "均匀",
        WarpStretchMode::RePitch => "重采样",
        WarpStretchMode::Beats => "节拍",
        WarpStretchMode::Monophonic => "音色",
        WarpStretchMode::Polyphonic => "复音",
        WarpStretchMode::Texture => "纹理",
    }
}

pub fn parse_warp_mode_label(label: &str) -> WarpStretchMode {
    match label.trim() {
        "关闭" | "Off" | "off" => WarpStretchMode::Off,
        "均匀" | "Uniform" | "uniform" => WarpStretchMode::Uniform,
        "重采样" | "RePitch" | "repitch" => WarpStretchMode::RePitch,
        "节拍" | "Beats" | "beats" => WarpStretchMode::Beats,
        "音色" | "Monophonic" | "monophonic" | "Tones" => WarpStretchMode::Monophonic,
        "复音" | "Polyphonic" | "polyphonic" | "Complex" => WarpStretchMode::Polyphonic,
        "纹理" | "Texture" | "texture" => WarpStretchMode::Texture,
        _ => WarpStretchMode::Beats,
    }
}

pub fn project_clip_warps(project: &Project) -> Vec<ClipWarpVm> {
    let mut out = Vec::new();
    for clip in project.clips().values() {
        let natural_ticks = project
            .assets()
            .get(&clip.asset)
            .map(|asset| {
                let seconds =
                    clip.source_frames.max(1) as f64 / f64::from(asset.sample_rate.max(1));
                let bpm = project.tempo_map().tempo_at(clip.start).bpm().max(1.0);
                (seconds * (bpm / 60.0) * PPQ).max(1.0)
            })
            .unwrap_or(PPQ * 4.0);
        let ratio = clip.stretch_length.map_or(1.0_f32, |len| {
            (len.0 as f64 / natural_ticks).clamp(0.125, 8.0) as f32
        });
        let spec = project.clip_warp_spec(clip.id);
        let mode = spec.map_or("关闭", |s| warp_mode_label(s.mode)).to_owned();
        let markers = spec
            .map(|s| {
                s.pins
                    .iter()
                    .map(|p| (p.song_tick.0 as f64 / PPQ, p.source_frame as i64))
                    .collect()
            })
            .unwrap_or_default();
        out.push(ClipWarpVm {
            clip_id: clip.id.0,
            mode,
            ratio,
            markers,
        });
    }
    out
}

pub fn project_launcher_panel(
    project: &Project,
    vm: &StudioViewModel,
) -> crate::launcher::LauncherPanelVm {
    let mut panel = crate::launcher::LauncherPanelVm::from_tracks(vm);
    let mut max_scene = 3_u32;
    for slot in project.launcher_slots().keys() {
        max_scene = max_scene.max(slot.scene);
    }
    if panel.scenes.len() <= max_scene as usize {
        for s in (panel.scenes.len() as u32)..=max_scene {
            panel.scenes.push(crate::launcher::LauncherSceneVm {
                scene: s,
                name: format!("S{}", s + 1),
                color: None,
                playing: false,
                queued: false,
            });
        }
    }
    for (slot, lclip) in project.launcher_slots() {
        let track_vm = vm.tracks.iter().find(|t| t.id == slot.track.0);
        let (title, is_midi) = match lclip {
            purloom_core::LauncherClip::Audio(_) => (
                format!(
                    "{} S{}",
                    track_vm.map_or("Audio", |t| t.name.as_str()),
                    slot.scene + 1
                ),
                false,
            ),
            purloom_core::LauncherClip::Notes(_) => (
                format!(
                    "{} S{}",
                    track_vm.map_or("MIDI", |t| t.name.as_str()),
                    slot.scene + 1
                ),
                true,
            ),
        };
        panel.slots.push(crate::launcher::LauncherSlotVm {
            track_id: slot.track.0,
            scene: slot.scene,
            clip_id: Some(slot.track.0 * 1000 + u64::from(slot.scene) + 1),
            title,
            is_midi,
            hue: track_vm.map_or(purloom_ui_core::ClipHue::Ochre, |t| t.hue),
            custom_color: track_vm.and_then(|t| t.custom_color),
            state: crate::launcher::LauncherSlotState::Stopped,
            progress: 0.0,
            follow_action: None,
            launch_quantize: None,
        });
    }
    panel
}
