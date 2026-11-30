use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{Addr, Device, DeviceId, ParamKey, TrackId};
use purloom_features::{
    device_kind_from_id, DeviceKindVm, DeviceParamVm, DevicePresetVm, DeviceVm, StudioViewModel,
};
use purloom_widgets::{FilterMode, OscWave};

use crate::device_params;
use crate::studio::{DeviceCategory, NodeCompileSummary, PresetSource, RichParamSpec, Studio};

use super::V2SyncState;

fn resolve_device_kind(kind_id: &str, category: &str) -> DeviceKindVm {
    let tail = kind_id.rsplit('.').next().unwrap_or(kind_id);
    match tail {
        "gain-effect" | "gain" => DeviceKindVm::Gain,
        "peq" => DeviceKindVm::PeakEq,
        "feedback_delay" => DeviceKindVm::FeedbackEcho,
        "wavetable-osc" => DeviceKindVm::WavetableSynth,
        "fm-voice" => DeviceKindVm::FmSynth,
        "drum-pad-bank" => DeviceKindVm::DrumMachine,
        _ => device_kind_from_id(kind_id, category),
    }
}

fn infer_osc_wave(params: &[RichParamSpec]) -> OscWave {
    let Some(wave_param) = params
        .iter()
        .find(|p| p.target_key == "wave" || p.key == "wave")
    else {
        return OscWave::Saw;
    };
    let levels = wave_param.stepped_levels.unwrap_or(4).max(2);
    let idx = (wave_param.value.clamp(0.0, 1.0) * f32::from(levels - 1)).round() as usize;
    match idx {
        0 => OscWave::Sine,
        1 => OscWave::Saw,
        2 => OscWave::Square,
        3 => OscWave::Triangle,
        _ => OscWave::Saw,
    }
}

fn infer_filter_mode(params: &[RichParamSpec]) -> FilterMode {
    let Some(mode_param) = params
        .iter()
        .find(|p| p.target_key == "filter_mode" || p.key == "filter_mode")
    else {
        return FilterMode::LowPass24;
    };
    let levels = mode_param.stepped_levels.unwrap_or(4).max(2);
    let idx = (mode_param.value.clamp(0.0, 1.0) * f32::from(levels - 1)).round() as usize;
    match idx {
        1 => FilterMode::LowPass12,
        2 => FilterMode::BandPass,
        3 => FilterMode::HighPass,
        _ => FilterMode::LowPass24,
    }
}

fn short_param_label(key: &str) -> String {
    let tail = key.rsplit('.').next().unwrap_or(key);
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
        key.to_owned()
    } else {
        out
    }
}

fn device_category_label(cat: DeviceCategory) -> &'static str {
    match cat {
        DeviceCategory::Instrument => "Instrument",
        DeviceCategory::Effect => "Effect",
        DeviceCategory::Modulator => "Modulator",
        DeviceCategory::Utility => "Utility",
    }
}

pub(super) fn enrich_devices(studio: &Studio, vm: &mut StudioViewModel, sync: &mut V2SyncState) {
    sync.param_keys.clear();
    sync.param_addrs.clear();
    sync.device_param_pages.clear();
    let track_id = TrackId(vm.selected_track_id);
    if !studio.is_open() {
        vm.devices.clear();
        vm.selected_device_id = 0;
        return;
    }

    let prev_pages: BTreeMap<u64, usize> = vm
        .devices
        .iter()
        .map(|d| (d.id, d.active_param_page))
        .collect();
    let rich_specs = studio.track_devices_rich(track_id);
    let project = studio.project();
    let raw_track = project.track(track_id);

    let mut devices = Vec::with_capacity(rich_specs.len());
    for spec in rich_specs {
        let dev_id = spec.id.0;
        let category_str = device_category_label(spec.category);
        let kind = resolve_device_kind(&spec.kind, category_str);
        let osc_wave = infer_osc_wave(&spec.params);
        let filter_mode = infer_filter_mode(&spec.params);

        let mut signed_mod: BTreeMap<(DeviceId, &str), f32> = BTreeMap::new();
        for route in &spec.mod_routes {
            if route.amount.is_finite() {
                *signed_mod
                    .entry((route.target_device, route.target_key.as_str()))
                    .or_insert(0.0) += route.amount as f32;
            }
        }

        // Order parameters by page definitions first so panel 0 controls stay leading,
        // then include every remaining parameter across all pages (zero 8-param cap).
        let mut ordered: Vec<&RichParamSpec> = Vec::with_capacity(spec.params.len());
        let mut seen_keys: BTreeSet<String> = BTreeSet::new();
        for page in &spec.pages {
            for key in &page.param_keys {
                if seen_keys.contains(key) {
                    continue;
                }
                if let Some(rp) = spec.params.iter().find(|p| &p.key == key) {
                    seen_keys.insert(rp.key.clone());
                    ordered.push(rp);
                }
            }
        }
        for rp in &spec.params {
            if seen_keys.insert(rp.key.clone()) {
                ordered.push(rp);
            }
        }

        let mut params = Vec::with_capacity(ordered.len());
        for (idx, rp) in ordered.into_iter().enumerate() {
            let pid = dev_id.wrapping_mul(1024).wrapping_add(idx as u64);
            if let Ok(pk) = ParamKey::new(&rp.key) {
                sync.param_keys.insert((dev_id, pid), pk.clone());
                if !rp.key.contains('.') {
                    sync.param_addrs.insert(
                        (dev_id, pid),
                        Addr {
                            device: spec.id,
                            key: pk,
                        },
                    );
                } else if let Ok(tk) = ParamKey::new(&rp.target_key) {
                    sync.param_addrs.insert(
                        (dev_id, pid),
                        Addr {
                            device: rp.target_device,
                            key: tk,
                        },
                    );
                }
            } else if let Ok(tk) = ParamKey::new(&rp.target_key) {
                sync.param_addrs.insert(
                    (dev_id, pid),
                    Addr {
                        device: rp.target_device,
                        key: tk,
                    },
                );
            }
            let mod_range = if rp.mod_range.abs() > 1.0e-4 {
                let signed = signed_mod
                    .get(&(rp.target_device, rp.target_key.as_str()))
                    .copied()
                    .unwrap_or(rp.mod_range);
                let effective = if signed.abs() > 1.0e-4 {
                    signed
                } else {
                    rp.mod_range
                };
                Some(effective.clamp(-1.0, 1.0))
            } else {
                None
            };
            let value = if rp.value.is_finite() {
                rp.value.clamp(0.0, 1.0)
            } else {
                rp.default_value.clamp(0.0, 1.0)
            };
            params.push(DeviceParamVm {
                id: pid,
                key: rp.key.clone(),
                label: rp.name.clone(),
                unit: rp.unit_symbol.to_owned(),
                min: rp.min,
                max: rp.max,
                default: rp.default_value.clamp(0.0, 1.0),
                value,
                bipolar: rp.min < 0.0 && rp.max > 0.0,
                mod_range,
                readout: rp.formatted.clone(),
            });
        }

        // Preserve any raw parameters on non-registry/custom devices.
        if let Some(raw_dev) = raw_track.and_then(|t| t.devices.iter().find(|d| d.id == spec.id)) {
            if let Some(suite) = raw_dev.inner.as_deref() {
                for exp in &suite.exposed {
                    if !seen_keys.insert(exp.key.as_str().to_owned()) {
                        continue;
                    }
                    let idx = params.len();
                    let pid = dev_id.wrapping_mul(1024).wrapping_add(idx as u64);
                    let addr = Addr {
                        device: raw_dev.id,
                        key: exp.key.clone(),
                    };
                    let norm = studio
                        .device_param_value(&addr)
                        .unwrap_or(0.5)
                        .clamp(0.0, 1.0) as f32;
                    let wire_sum: f32 = suite
                        .wires
                        .iter()
                        .filter(|w| w.to.node == Some(exp.node) && w.to.key == exp.target)
                        .filter(|w| w.amount.is_finite())
                        .map(|w| w.amount as f32)
                        .sum();
                    let mod_range = (wire_sum.abs() > 1.0e-4).then(|| wire_sum.clamp(-1.0, 1.0));
                    sync.param_keys.insert((dev_id, pid), exp.key.clone());
                    sync.param_addrs.insert((dev_id, pid), addr);
                    params.push(DeviceParamVm {
                        id: pid,
                        key: exp.key.as_str().to_owned(),
                        label: if exp.name.is_empty() {
                            short_param_label(exp.key.as_str())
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
            } else {
                for (k, v) in &raw_dev.params {
                    if !seen_keys.insert(k.as_str().to_owned()) {
                        continue;
                    }
                    let idx = params.len();
                    let pid = dev_id.wrapping_mul(1024).wrapping_add(idx as u64);
                    let norm = (*v).clamp(0.0, 1.0) as f32;
                    sync.param_keys.insert((dev_id, pid), k.clone());
                    sync.param_addrs.insert(
                        (dev_id, pid),
                        Addr {
                            device: raw_dev.id,
                            key: k.clone(),
                        },
                    );
                    params.push(DeviceParamVm {
                        id: pid,
                        key: k.as_str().to_owned(),
                        label: short_param_label(k.as_str()),
                        unit: "%".to_owned(),
                        min: 0.0,
                        max: 1.0,
                        default: 0.5,
                        value: norm,
                        bipolar: false,
                        mod_range: None,
                        readout: format!("{:.0}%", norm * 100.0),
                    });
                }
            }
        }

        let mut presets: Vec<DevicePresetVm> = studio
            .list_device_presets(spec.id)
            .into_iter()
            .map(|p| {
                let is_user = matches!(p.source, PresetSource::User(_));
                DevicePresetVm {
                    name: p.name,
                    is_user,
                    category: if is_user {
                        "User".to_owned()
                    } else {
                        "Factory".to_owned()
                    },
                }
            })
            .collect();
        if presets.is_empty() {
            presets.push(DevicePresetVm {
                name: "Default".to_owned(),
                is_user: false,
                category: category_str.to_owned(),
            });
        }
        let preset = spec.active_preset.clone().unwrap_or_else(|| {
            presets
                .first()
                .map_or_else(|| "Default".to_owned(), |p| p.name.clone())
        });

        let mut subtitle = spec.subtitle;
        let pdc_frames = sync.device_pdc_frames(dev_id);
        if pdc_frames > 0 {
            let pdc_ms = frames_to_ms(pdc_frames, sync.pdc_sample_rate);
            if subtitle.is_empty() {
                subtitle = format!("PDC {pdc_frames} smp ({pdc_ms:.1} ms)");
            } else {
                subtitle = format!("{subtitle} · PDC {pdc_frames} smp ({pdc_ms:.1} ms)");
            }
        }

        let page_count = spec.pages.len().max(1);
        let active_param_page = prev_pages
            .get(&dev_id)
            .copied()
            .unwrap_or(0)
            .min(page_count - 1);
        sync.device_param_pages.insert(dev_id, spec.pages);

        devices.push(DeviceVm {
            id: dev_id,
            name: spec.name,
            preset,
            subtitle,
            kind,
            enabled: spec.enabled,
            osc_wave,
            filter_mode,
            tilt_linear: true,
            params,
            presets,
            active_param_page,
        });
    }

    vm.devices = devices;
    if !vm.devices.iter().any(|d| d.id == vm.selected_device_id) {
        vm.selected_device_id = vm.devices.first().map_or(0, |d| d.id);
    }
}

pub(super) fn frames_to_ms(frames: u32, sample_rate: u32) -> f32 {
    if frames == 0 || sample_rate == 0 {
        0.0
    } else {
        (frames as f32 * 1000.0) / (sample_rate as f32)
    }
}

fn compute_device_pdc_frames(device: &Device, nodes: &BTreeMap<u64, NodeCompileSummary>) -> u32 {
    if !device.enabled {
        return 0;
    }
    if let Some(suite) = device.inner.as_deref() {
        let mut total = 0_u32;
        for node in &suite.nodes {
            total = total.saturating_add(compute_device_pdc_frames(node, nodes));
        }
        return total;
    }
    if let Some(node_summary) = nodes.get(&device.id.0) {
        return node_summary.intrinsic_latency_frames;
    }
    device_params::registry()
        .module(device.kind.as_str(), device.module_version)
        .map_or(0, |entry| entry.description.caps.latency_frames)
}

pub(super) fn refresh_pdc_summary(studio: &Studio, sync: &mut V2SyncState) {
    let fallback_rate = studio
        .audio()
        .and_then(|s| s.rate)
        .unwrap_or_else(|| studio.project().preferred_sample_rate())
        .max(1);
    sync.pdc_sample_rate = fallback_rate;
    sync.pdc_total_latency_frames = 0;
    sync.pdc_track_latency_frames.clear();
    sync.pdc_device_latency_frames.clear();

    if !studio.is_open() {
        return;
    }
    let Ok(summary) = studio.graph_compile_summary() else {
        return;
    };
    sync.pdc_sample_rate = summary.sample_rate.max(1);
    sync.pdc_total_latency_frames = summary.total_pdc_latency_frames;
    for tr in &summary.tracks {
        let intrinsic = tr.intrinsic_latency_frames.max(tr.declared_latency_frames);
        sync.pdc_track_latency_frames
            .insert(tr.track.0, (intrinsic, tr.pdc_compensation_frames));
    }
    for track in studio.project().tracks() {
        for dev in &track.devices {
            let frames = compute_device_pdc_frames(dev, &summary.engine_summary.nodes);
            if frames > 0 {
                sync.pdc_device_latency_frames.insert(dev.id.0, frames);
            }
        }
    }
}

pub(super) fn apply_track_pdc_labels(vm: &mut StudioViewModel, sync: &V2SyncState) {
    for tr in &mut vm.tracks {
        let (intrinsic, comp) = sync.track_pdc_frames(tr.id);
        if intrinsic > 0 {
            let ms = frames_to_ms(intrinsic, sync.pdc_sample_rate);
            tr.routing_label = format!("{} · +{ms:.1}ms", tr.routing_label);
        } else if comp > 0 {
            let ms = frames_to_ms(comp, sync.pdc_sample_rate);
            tr.routing_label = format!("{} · PDC {ms:.1}ms", tr.routing_label);
        }
    }
}
