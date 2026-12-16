use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{Addr, Device, DeviceId, ParamKey, TrackId};
use purloom_engine::DSP_PROBE_SPECTRUM_BANDS;
use purloom_features::snapshot::{
    infer_viewport_kind, project_surface_def, DeviceParamAddress, DeviceSurfaceVm, DeviceUnit,
    SurfaceControlVm, SurfaceWidgetKindVm,
};
use purloom_features::{
    device_kind_from_id, DeviceKindVm, DeviceParamVm, DevicePresetVm, DeviceVm, StudioViewModel,
};
use purloom_widgets::{field::NumericDomain, FilterMode, OscWave};

use crate::device_params;
use crate::studio::{
    DeviceCategory, ModTelemetryBank, NodeCompileSummary, PresetSource, RichParamSpec, Studio,
};

use super::meter::DspProbeTelemetry;
use super::V2SyncState;

/// Per-device 60 Hz live DSP telemetry bundle (PDC + GR + FFT spectrum + live modulator values)
/// for UI overlay rendering (`HighFreqOverlay`) and `DeviceVm` synchronization.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DeviceLiveTelemetry {
    pub device_id: u64,
    pub pdc_frames: u32,
    pub pdc_ms: f32,
    pub gr_db: Option<f32>,
    pub spectrum_db: Option<[f32; DSP_PROBE_SPECTRUM_BANDS]>,
    pub mod_live_params: Vec<(u64, f32)>,
}

#[derive(Debug)]
struct ParameterUnit {
    definition: &'static purloom_devices::ParameterDefinition,
    address: DeviceParamAddress,
}

impl ParameterUnit {
    fn bind(generation: u64, param: &RichParamSpec) -> Self {
        Self {
            definition: param.definition,
            address: DeviceParamAddress {
                generation,
                leaf: param.target_device.0,
                kind: param.target_kind,
                version: param.target_version,
                key: param.definition.id().as_str(),
            },
        }
    }

    fn numeric_domain(&self) -> (NumericDomain, f32) {
        let spec = self.definition.spec();
        let (min, max) = (spec.min(), spec.max());
        let domain = match self.definition.display_unit_symbol() {
            "Hz" => NumericDomain::FrequencyHz { min, max },
            "dB" => NumericDomain::Decibels { min, max },
            ":1" => NumericDomain::Ratio { min, max },
            "ms" => NumericDomain::Milliseconds { min, max },
            "s" => NumericDomain::Seconds { min, max },
            "st" => NumericDomain::Semitones { min, max },
            "BPM" => NumericDomain::Bpm { min, max },
            "%" if max <= 1.0
                && (min >= -1.0 || self.definition.unit() == purloom_devices::Unit::Percent) =>
            {
                return (
                    NumericDomain::Percent {
                        min: min * 100.,
                        max: max * 100.,
                    },
                    100.,
                );
            }
            "%" if self.definition.unit() == purloom_devices::Unit::Percent => {
                NumericDomain::Percent { min, max }
            }
            _ => NumericDomain::Unitless { min, max },
        };
        (domain, 1.)
    }
}

impl DeviceUnit for ParameterUnit {
    fn address(&self) -> DeviceParamAddress {
        self.address
    }

    fn entry(&self, normalized: f32) -> (NumericDomain, f32) {
        let (domain, scale) = self.numeric_domain();
        let spec = self.definition.spec();
        let norm = purloom_devices::Normalized::new(normalized)
            .unwrap_or_else(|_| spec.default_normalized());
        (domain, spec.denormalize(norm) * scale)
    }

    fn normalize(&self, displayed: f32) -> Option<f32> {
        let (_, scale) = self.numeric_domain();
        self.definition
            .spec()
            .normalize(displayed / scale)
            .ok()
            .map(|n| n.value())
    }

    fn reading(&self, value: f32) -> String {
        self.definition.format_normalized(value)
    }
}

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

fn format_pdc_suffix(pdc_frames: u32, sample_rate: u32) -> String {
    let pdc_ms = frames_to_ms(pdc_frames, sample_rate);
    format!("PDC {pdc_frames} smp ({pdc_ms:.1} ms)")
}

fn strip_pdc_suffix(subtitle: &str) -> &str {
    if let Some(idx) = subtitle.find(" · PDC ") {
        &subtitle[..idx]
    } else if subtitle.starts_with("PDC ") {
        ""
    } else {
        subtitle
    }
}

pub(super) fn enrich_devices(studio: &Studio, vm: &mut StudioViewModel, sync: &mut V2SyncState) {
    enrich_devices_with_telemetry(studio, vm, sync, None);
}

pub(crate) fn enrich_devices_with_telemetry(
    studio: &Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    probe: Option<&DspProbeTelemetry>,
) {
    vm.device_units.clear();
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
    let prev_show_all: BTreeMap<u64, bool> = vm
        .devices
        .iter()
        .map(|d| (d.id, d.show_all_params))
        .collect();
    let rich_specs = studio.track_devices_rich(track_id);
    let mod_bank = studio.mod_telemetry_bank();
    let project = studio.project();
    let raw_track = project.track(track_id);

    let mut devices = Vec::with_capacity(rich_specs.len());
    for (dev_idx, spec) in rich_specs.into_iter().enumerate() {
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
        let mut bank_mod_by_port: BTreeMap<(Option<DeviceId>, &str), f32> = BTreeMap::new();
        for entry in mod_bank.for_device(spec.id) {
            if entry.depth.is_finite() {
                *bank_mod_by_port
                    .entry((entry.target_device, entry.target_port.as_str()))
                    .or_insert(0.0) += entry.depth;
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
            let bank_signed = bank_mod_by_port
                .get(&(Some(rp.target_device), rp.target_key.as_str()))
                .or_else(|| bank_mod_by_port.get(&(Some(spec.id), rp.key.as_str())))
                .copied()
                .unwrap_or(0.0);
            let mod_range = if rp.mod_range.abs() > 1.0e-4 || bank_signed.abs() > 1.0e-4 {
                let signed = signed_mod
                    .get(&(rp.target_device, rp.target_key.as_str()))
                    .copied()
                    .unwrap_or(0.0);
                let effective = if signed.abs() > 1.0e-4 {
                    signed
                } else if bank_signed.abs() > 1.0e-4 {
                    bank_signed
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
            let unit = ParameterUnit::bind(studio.generation().0, rp);
            vm.device_units
                .insert((dev_id, pid), std::sync::Arc::new(unit));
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
        if kind == DeviceKindVm::Compressor && spec.enabled {
            if let Some(gr_db) = probe.and_then(|p| p.gr_for_device(track_id.0, dev_idx, dev_id)) {
                subtitle = format!("GR {gr_db:.1} dB");
            }
        }
        let pdc_frames = sync.device_pdc_frames(dev_id);
        if pdc_frames > 0 {
            let pdc_tag = format_pdc_suffix(pdc_frames, sync.pdc_sample_rate);
            if subtitle.is_empty() {
                subtitle = pdc_tag;
            } else {
                subtitle = format!("{subtitle} · {pdc_tag}");
            }
        }

        let page_count = spec.pages.len().max(1);
        let active_param_page = prev_pages
            .get(&dev_id)
            .copied()
            .unwrap_or(0)
            .min(page_count - 1);
        let show_all_params = prev_show_all.get(&dev_id).copied().unwrap_or(false);

        let surface = if let Some(surface_def) = studio.device_surface(spec.id) {
            Some(project_surface_def(surface_def, &params, &kind))
        } else {
            let raw_suite_panel_keys: Vec<String> = raw_track
                .and_then(|t| t.devices.iter().find(|d| d.id == spec.id))
                .and_then(|d| d.inner.as_deref())
                .and_then(|s| s.panels.first())
                .map(|p| {
                    p.bindings
                        .iter()
                        .map(|b| b.exposed.as_str().to_owned())
                        .collect()
                })
                .unwrap_or_default();
            Some(synthesize_curated_surface(
                &spec.pages,
                &raw_suite_panel_keys,
                &spec.params,
                &params,
                &kind,
            ))
        };
        sync.device_param_pages.insert(dev_id, spec.pages);

        let container = raw_track
            .and_then(|t| t.devices.iter().find(|d| d.id == spec.id))
            .and_then(|d| d.inner.as_deref())
            .and_then(|suite| purloom_features::snapshot::project_suite_container(dev_id, suite));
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
            surface,
            show_all_params,
            container,
        });
    }

    vm.devices = devices;
    if !vm.devices.iter().any(|d| d.id == vm.selected_device_id) {
        vm.selected_device_id = vm.devices.first().map_or(0, |d| d.id);
    }
}

fn synthesize_curated_surface(
    pages: &[crate::studio::ParamPageSpec],
    raw_panel_keys: &[String],
    rich_params: &[RichParamSpec],
    vm_params: &[DeviceParamVm],
    kind: &DeviceKindVm,
) -> DeviceSurfaceVm {
    const MAX_CURATED_CONTROLS: usize = 6;
    let mut curated_params: Vec<&DeviceParamVm> = Vec::with_capacity(MAX_CURATED_CONTROLS);
    let mut seen_ids: BTreeSet<u64> = BTreeSet::new();

    let preferred_keys: &[String] = pages
        .first()
        .filter(|p| !p.param_keys.is_empty() && p.name != "All")
        .map(|p| p.param_keys.as_slice())
        .filter(|keys| !keys.is_empty())
        .unwrap_or(raw_panel_keys);

    for key in preferred_keys {
        if curated_params.len() >= MAX_CURATED_CONTROLS {
            break;
        }
        if let Some(p) = vm_params.iter().find(|p| &p.key == key) {
            if seen_ids.insert(p.id) {
                curated_params.push(p);
            }
        }
    }

    if curated_params.is_empty() {
        for p in vm_params.iter().take(MAX_CURATED_CONTROLS) {
            if seen_ids.insert(p.id) {
                curated_params.push(p);
            }
        }
    }

    let count = curated_params.len();
    let cols: u16 = if count <= 4 { count.max(1) as u16 } else { 3 };
    let rows: u16 = count.div_ceil(usize::from(cols)).max(1) as u16;

    let controls = curated_params
        .into_iter()
        .enumerate()
        .map(|(idx, p)| {
            let rp = rich_params.iter().find(|r| r.key == p.key);
            let widget_kind = match rp.and_then(|r| r.stepped_levels) {
                Some(2) => SurfaceWidgetKindVm::Toggle,
                Some(n) if n > 2 => SurfaceWidgetKindVm::SteppedSelector,
                _ if p.bipolar => SurfaceWidgetKindVm::BipolarKnob,
                _ => SurfaceWidgetKindVm::Knob,
            };
            SurfaceControlVm {
                kind: widget_kind,
                col: (idx % usize::from(cols)) as u16,
                row: (idx / usize::from(cols)) as u16,
                col_span: 1,
                row_span: 1,
                target_param_key: Some(p.key.clone()),
                target_param_id: Some(p.id),
                label: p.label.clone(),
            }
        })
        .collect();

    DeviceSurfaceVm {
        columns: cols,
        rows,
        controls,
        viewport: infer_viewport_kind(kind),
    }
}

/// 60 Hz lightweight live device telemetry update (GR readouts, PDC suffix, and modulation depth)
/// without triggering full device re-projection.
#[allow(dead_code)]
pub(crate) fn sync_device_live_telemetry(
    studio: &Studio,
    vm: &mut StudioViewModel,
    sync: &V2SyncState,
    probe: Option<&DspProbeTelemetry>,
) {
    if !studio.is_open() || vm.devices.is_empty() {
        return;
    }
    let track_id = vm.selected_track_id;
    let mod_bank = studio.mod_telemetry_bank();

    for (dev_idx, dev) in vm.devices.iter_mut().enumerate() {
        let mut base = strip_pdc_suffix(&dev.subtitle);
        let gr = device_gr(probe, track_id, dev_idx, dev);
        if dev.kind == DeviceKindVm::Compressor && gr.is_none() && base.starts_with("GR ") {
            base = purloom_devices::factory_device_meta("purloom.compressor")
                .map_or("", |meta| meta.subtitle);
        }
        let next_base = gr.map_or_else(|| base.to_owned(), |gr_db| format!("GR {gr_db:.1} dB"));
        let pdc_frames = sync.device_pdc_frames(dev.id);
        dev.subtitle = if pdc_frames > 0 {
            let pdc_tag = format_pdc_suffix(pdc_frames, sync.pdc_sample_rate);
            if next_base.is_empty() {
                pdc_tag
            } else {
                format!("{next_base} · {pdc_tag}")
            }
        } else {
            next_base
        };

        apply_mod_bank_to_device_params(dev, &mod_bank);
    }
}

fn device_gr(
    probe: Option<&DspProbeTelemetry>,
    track_id: u64,
    index: usize,
    dev: &DeviceVm,
) -> Option<f32> {
    if !dev.enabled || dev.kind != DeviceKindVm::Compressor {
        return None;
    }
    probe?.gr_for_device(track_id, index, dev.id)
}

fn apply_mod_bank_to_device_params(dev: &mut DeviceVm, mod_bank: &ModTelemetryBank) {
    let entries = mod_bank.for_device(DeviceId(dev.id));
    if entries.is_empty() {
        return;
    }
    for param in &mut dev.params {
        let sum: f32 = entries
            .iter()
            .filter(|e| {
                e.depth.is_finite()
                    && (e.target_port == param.key
                        || param
                            .key
                            .rsplit('.')
                            .next()
                            .is_some_and(|tail| tail == e.target_port))
            })
            .map(|e| e.depth)
            .sum();
        if sum.abs() > 1.0e-4 {
            param.mod_range = Some(sum.clamp(-1.0, 1.0));
        }
    }
}

/// Collects per-device live telemetry bundles (`PDC` + `GR` + `FFT` + live `Modulator` values)
/// for `HighFreqOverlay` device card rendering.
#[allow(dead_code)]
pub(crate) fn collect_device_live_telemetry(
    vm: &StudioViewModel,
    studio: &Studio,
    sync: &V2SyncState,
    probe: Option<&DspProbeTelemetry>,
) -> Vec<DeviceLiveTelemetry> {
    let track_id = vm.selected_track_id;
    let mod_bank = studio.mod_telemetry_bank();
    let track_spectrum = probe.and_then(|p| {
        if !p.has_rt_spectrum {
            return None;
        }
        p.track_spectrum_db
            .get(&track_id)
            .copied()
            .or(Some(p.master_spectrum_db))
    });

    vm.devices
        .iter()
        .enumerate()
        .map(|(dev_idx, dev)| {
            let pdc_frames = sync.device_pdc_frames(dev.id);
            let pdc_ms = frames_to_ms(pdc_frames, sync.pdc_sample_rate);
            let gr_db = device_gr(probe, track_id, dev_idx, dev);
            let spectrum_db = if matches!(
                dev.kind,
                DeviceKindVm::Ladder24 | DeviceKindVm::PeakEq | DeviceKindVm::TiltEq
            ) || matches!(
                &dev.kind,
                DeviceKindVm::Generic { suite_id, .. }
                    if suite_id.contains("peak-eq") || suite_id.contains("lowpass")
            ) {
                track_spectrum
            } else {
                None
            };
            let entries = mod_bank.for_device(DeviceId(dev.id));
            let mut mod_live_params = Vec::new();
            for param in &dev.params {
                if let Some(depth) = param.mod_range.filter(|d| d.abs() > 1.0e-4) {
                    let probe_live = probe.and_then(|p| {
                        entries.iter().enumerate().find_map(|(slot_idx, e)| {
                            let matches_port = e.target_port == param.key
                                || param
                                    .key
                                    .rsplit('.')
                                    .next()
                                    .is_some_and(|tail| tail == e.target_port);
                            if matches_port {
                                p.modulator_value(track_id, slot_idx as u16)
                                    .or(e.live_value)
                            } else {
                                None
                            }
                        })
                    });
                    let fallback_live = entries.iter().find_map(|e| {
                        let matches_port = e.target_port == param.key
                            || param
                                .key
                                .rsplit('.')
                                .next()
                                .is_some_and(|tail| tail == e.target_port);
                        if matches_port {
                            e.live_value
                        } else {
                            None
                        }
                    });
                    if let Some(live) = probe_live.or(fallback_live).filter(|v| v.is_finite()) {
                        let effective = (param.value + live * depth).clamp(0.0, 1.0);
                        mod_live_params.push((param.id, effective));
                    }
                }
            }
            DeviceLiveTelemetry {
                device_id: dev.id,
                pdc_frames,
                pdc_ms,
                gr_db,
                spectrum_db,
                mod_live_params,
            }
        })
        .collect()
}

pub(super) fn frames_to_ms(frames: u32, sample_rate: u32) -> f32 {
    if frames == 0 || sample_rate == 0 {
        0.0
    } else {
        (frames as f32 * 1000.0) / (sample_rate as f32)
    }
}

fn is_parallel_container_kind(kind: &str) -> bool {
    kind.contains("layer") || kind.contains("selector") || kind.contains("parallel")
}

fn compute_device_pdc_frames(device: &Device, nodes: &BTreeMap<u64, NodeCompileSummary>) -> u32 {
    if !device.enabled {
        return 0;
    }
    if let Some(node_summary) = nodes.get(&device.id.0) {
        if device.inner.is_none() || node_summary.intrinsic_latency_frames > 0 {
            return node_summary.intrinsic_latency_frames;
        }
    }
    if let Some(suite) = device.inner.as_deref() {
        let parallel = is_parallel_container_kind(device.kind.as_str())
            || suite
                .origin
                .as_ref()
                .is_some_and(|o| is_parallel_container_kind(o.kind.as_str()));
        let mut total = 0_u32;
        for node in &suite.nodes {
            let child = compute_device_pdc_frames(node, nodes);
            total = if parallel {
                total.max(child)
            } else {
                total.saturating_add(child)
            };
        }
        return total;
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
    sync.pdc_plugin_latency_frames.clear();
    sync.last_plugin_latencies = studio.external_plugin_latencies();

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
    for (slot_id, (_track, frames)) in studio.external_plugin_slot_latencies() {
        if frames > 0 {
            sync.pdc_plugin_latency_frames.insert(slot_id, frames);
            sync.pdc_device_latency_frames
                .entry(slot_id)
                .or_insert(frames);
        }
    }
}

fn strip_pdc_label_suffix(label: &str) -> &str {
    for marker in [" · +", " · PDC "] {
        if let Some(pos) = label.rfind(marker) {
            if label[pos..].ends_with("ms") {
                return &label[..pos];
            }
        }
    }
    label
}

pub(super) fn apply_track_pdc_labels(vm: &mut StudioViewModel, sync: &V2SyncState) {
    for tr in &mut vm.tracks {
        let base = strip_pdc_label_suffix(&tr.routing_label).to_owned();
        let (intrinsic, comp) = sync.track_pdc_frames(tr.id);
        if intrinsic > 0 {
            let ms = frames_to_ms(intrinsic, sync.pdc_sample_rate);
            tr.routing_label = format!("{base} · +{ms:.1}ms");
        } else if comp > 0 {
            let ms = frames_to_ms(comp, sync.pdc_sample_rate);
            tr.routing_label = format!("{base} · PDC {ms:.1}ms");
        } else {
            tr.routing_label = base;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use purloom_core::{Command, DeviceId, ModuleKind, ParamKey, Project, TrackId};
    use purloom_devices::factory::TEMPLATES;
    use purloom_engine::DSP_PROBE_SPECTRUM_BANDS;

    use super::*;
    use crate::studio::Services;
    use crate::v2_sync::meter::SPECTRUM_FLOOR_DB;

    #[test]
    fn pdc_summary_mod_bank_and_device_live_telemetry_project_cleanly() {
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("devices-pdc-ut"),
            Services::headless(),
        );
        let tid = TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "Mix".to_owned(),
                })
                .changes
                .created[0],
        );
        for kind in ["purloom.compressor", "purloom.peak-eq"] {
            assert!(TEMPLATES.iter().any(|t| t.kind == kind));
            assert!(studio.insert_factory_device(kind, tid, None).changed);
        }

        let mut vm = StudioViewModel::empty(None);
        vm.selected_track_id = tid.0;
        let mut sync = V2SyncState::default();
        refresh_pdc_summary(&studio, &mut sync);
        vm.reproject_selection(studio.project());

        let mut probe = DspProbeTelemetry::default();
        probe.sync_gr_sources(
            studio.project(),
            0,
            crate::DspProbeGraph::Untracked,
            |_, _| 0,
        );
        probe.compressor_gr.insert((tid.0, 0), (-4.3, -10.0));
        probe.has_rt_spectrum = true;
        probe.master_spectrum_db = [SPECTRUM_FLOOR_DB; DSP_PROBE_SPECTRUM_BANDS];
        probe.master_spectrum_db[12] = -6.0;
        probe.modulator_values.insert((tid.0, 0), 0.5);

        enrich_devices_with_telemetry(&studio, &mut vm, &mut sync, Some(&probe));
        assert_eq!(vm.devices.len(), 2);
        let comp = vm
            .devices
            .iter()
            .find(|d| d.kind == DeviceKindVm::Compressor)
            .expect("Compressor device");
        assert_eq!(comp.subtitle, "GR -4.3 dB");

        let collected = collect_device_live_telemetry(&vm, &studio, &sync, Some(&probe));
        assert_eq!(collected.len(), 2);
        assert_eq!(collected[0].gr_db, Some(-4.3));
        assert!(collected[1].spectrum_db.is_some());

        // Verify explicit node latency propagates cleanly into device PDC suffix and sync_device_live_telemetry
        let dev_id = DeviceId(comp.id);
        let fake_nodes = BTreeMap::from([(
            dev_id.0,
            NodeCompileSummary {
                node_id: dev_id.0,
                intrinsic_latency_frames: 240,
                pdc_delay_frames: 0,
                feedback_domain: None,
                audio_rate: false,
            },
        )]);
        let raw_dev = studio
            .project()
            .track(tid)
            .unwrap()
            .devices
            .iter()
            .find(|d| d.id == dev_id)
            .unwrap();
        assert_eq!(compute_device_pdc_frames(raw_dev, &fake_nodes), 240);

        sync.pdc_device_latency_frames.insert(dev_id.0, 240);
        sync_device_live_telemetry(&studio, &mut vm, &sync, Some(&probe));
        assert!(vm.devices[0].subtitle.contains("PDC 240 smp (5.0 ms)"));
        let _ = (ModuleKind::new("purloom.peq"), ParamKey::new("freq"));
    }

    #[test]
    fn curated_surface_projects_explicit_surface_and_synthesizes_panel_defaults() {
        use purloom_core::{SurfaceControlDef, SurfaceDef, SurfaceWidgetKind};
        use purloom_features::snapshot::DeviceViewportKind;

        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("devices-surface-ut"),
            Services::headless(),
        );
        let tid = TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "Keys".to_owned(),
                })
                .changes
                .created[0],
        );
        assert!(
            studio
                .insert_factory_device("purloom.wavetable-synth", tid, None)
                .changed
        );

        let mut vm = StudioViewModel::empty(None);
        vm.selected_track_id = tid.0;
        let mut sync = V2SyncState::default();
        vm.reproject_selection(studio.project());
        enrich_devices_with_telemetry(&studio, &mut vm, &mut sync, None);

        assert_eq!(vm.devices.len(), 1);
        let wt = &vm.devices[0];
        assert!(wt.params.len() > 6, "full leaf params must remain intact");
        let surface = wt.surface.as_ref().expect("synthesized curated surface");
        assert_eq!(surface.viewport, DeviceViewportKind::OscillatorAdsr);
        assert_eq!(surface.controls.len(), 6);
        assert_eq!(surface.controls[0].target_param_id, Some(wt.params[0].id));

        let custom = SurfaceDef::new(
            2,
            1,
            vec![
                SurfaceControlDef {
                    kind: SurfaceWidgetKind::Knob,
                    col: 0,
                    row: 0,
                    col_span: 1,
                    row_span: 1,
                    target_param: Some(ParamKey::new("morph").unwrap()),
                    label: "Tone".to_owned(),
                },
                SurfaceControlDef {
                    kind: SurfaceWidgetKind::Knob,
                    col: 1,
                    row: 0,
                    col_span: 1,
                    row_span: 1,
                    target_param: Some(ParamKey::new("attack").unwrap()),
                    label: "Attack".to_owned(),
                },
            ],
        )
        .unwrap();
        assert!(
            studio
                .set_device_surface(DeviceId(wt.id), Some(custom))
                .changed
        );
        enrich_devices_with_telemetry(&studio, &mut vm, &mut sync, None);

        let explicit = vm.devices[0]
            .surface
            .as_ref()
            .expect("explicit SurfaceDef projected");
        assert_eq!(explicit.columns, 2);
        assert_eq!(explicit.controls.len(), 2);
        assert_eq!(explicit.controls[0].label, "Tone");
        assert_eq!(
            explicit.controls[0].target_param_key.as_deref(),
            Some("morph")
        );
    }
}
