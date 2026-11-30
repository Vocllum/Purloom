use purloom_core::{
    ClipId, Device, KeySignatureSpec, PortDir, PortDomain, Project, TrackId, TrackInputSource,
    TrackOutputDest,
};
use purloom_ui_core::PPQ;
use purloom_widgets::{FilterMode, OscWave};

use super::types::{
    device_kind_from_id, BrowserItemVm, CompTakeVm, DeviceParamVm, DevicePresetVm, DeviceVm,
    MidiNoteVm, SendVm, TrackKindVm,
};

pub(super) fn gain_to_db(gain: f32) -> f32 {
    if gain <= 1e-4 {
        -60.0
    } else {
        (20.0 * gain.log10()).clamp(-60.0, 6.0)
    }
}

pub(super) fn short_kind_name(kind: &str) -> String {
    let tail = kind.rsplit('.').next().unwrap_or(kind);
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
                let suite_id = suite
                    .origin
                    .as_ref()
                    .map_or_else(|| d.kind.as_str().to_owned(), |o| o.kind.as_str().to_owned());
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
                }
            } else {
                let kind_str = d.kind.as_str().to_owned();
                let params = d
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
    let Some(nc) = project.note_clip(ClipId(clip_id)) else {
        return Vec::new();
    };
    nc.notes()
        .iter()
        .map(|n| {
            let expr = project.note_expression(n.id);
            let note_len = n.length.0.max(1) as f32;
            let mpe_curve = expr
                .map(|e| {
                    e.timbre_envelope
                        .iter()
                        .map(|bp| ((bp.offset_ticks.0 as f32 / note_len).clamp(0.0, 1.0), bp.value))
                        .collect()
                })
                .unwrap_or_default();
            MidiNoteVm {
                id: n.id.0,
                start_beat: (n.start.0 as f64 / PPQ) as f32,
                len_beats: ((n.length.0 as f64) / PPQ).max(0.01) as f32,
                pitch: i32::from(n.key),
                velocity: n.velocity,
                release_velocity: expr.map_or(64, |e| e.release_velocity),
                chance: expr.map_or(1.0, |e| e.chance),
                gain_db: expr.map_or(0.0, |e| e.gain_db),
                pan: expr.map_or(0.0, |e| e.pan),
                timbre: expr.map_or(0.5, |e| e.timbre),
                pressure: expr.map_or(0.0, |e| e.pressure),
                pitch_bend_cents: expr.map_or(0.0, |e| e.pitch_bend_cents),
                selected: false,
                mpe_curve,
            }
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
                            let env = (0.35 + 0.45 * (t * std::f32::consts::TAU * 4.0 + (seed % 7) as f32).sin().abs()).clamp(0.1, 0.9);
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
        "C", "C#", "D", "E\u{266D}", "E", "F", "F#", "G", "A\u{266D}", "A", "B\u{266D}", "B",
    ];
    let root = ROOTS.get(usize::from(spec.root_pitch_class)).copied().unwrap_or("C");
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

pub(super) fn format_track_input_label(input: TrackInputSource, project: &Project, kind: TrackKindVm) -> String {
    match input {
        TrackInputSource::None => match kind {
            TrackKindVm::Midi => "全部 MIDI · 通道 1".to_owned(),
            TrackKindVm::Audio => "立体声输入 1–2".to_owned(),
            TrackKindVm::AudioOrInstrument => TrackKindVm::AudioOrInstrument.default_input_label().to_owned(),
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
