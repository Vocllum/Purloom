use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use purloom_core::{Addr, ClipId, Device, DeviceId, ParamKey, TrackId};
use purloom_devices::{Normalized, ParameterDefinition, Unit};
use purloom_gfx::Color;
use purloom_ui_core::ClipHue;

use crate::device_params;
use crate::playback::PlaybackState;
use crate::studio::{BrowserId, RecordingActivity, Studio};
use crate::waveforms::{AssetPeaks, PyramidState};
use purloom_features::{
    BrowserCategory, BrowserItemVm, ClipKindVm, ClipVm, DeviceParamVm, StudioViewModel, TrackKindVm,
};

const METER_FLOOR_DB: f32 = -60.0;
const METER_FALL_DB_PER_SECOND: f32 = 24.0;
const SILENT_PEAK: f32 = 1.0e-6;
const WAVEFORM_COLUMNS: f64 = 256.0;

#[derive(Clone, Debug, Default)]
pub struct V2SyncState {
    last_revision: Option<u64>,
    last_generation: Option<u64>,
    last_folder: Option<PathBuf>,
    last_selected_track_id: u64,
    last_selected_clip_id: u64,
    last_browser_query: String,
    last_browser_category: BrowserCategory,
    pub(crate) param_keys: BTreeMap<(u64, u64), ParamKey>,
    pub(crate) browser_map: BTreeMap<u64, BrowserId>,
    pub(crate) browser_clip_targets: BTreeMap<u64, u64>,
    pub(crate) folded_tracks: BTreeSet<u64>,
    pub(crate) auto_open_tracks: BTreeSet<u64>,
    pub(crate) clip_custom_colors: BTreeMap<u64, Color>,
    pub(crate) track_hues: BTreeMap<u64, ClipHue>,
    pub(crate) metronome: bool,
    pub(crate) automation_arm: bool,
    pub(crate) play_pending: bool,
    pub(crate) smoothed_cpu_pct: f32,
    track_meter_db: BTreeMap<u64, [f32; 2]>,
    master_meter_db: [f32; 2],
    master_lufs_held: f32,
    short_lufs_held: f32,
    last_meter_time: Option<f64>,
    last_cpu_time: Option<f64>,
}

impl V2SyncState {
    pub fn reset_for_new_project(&mut self) {
        self.last_revision = None;
        self.last_generation = None;
        self.last_folder = None;
        self.last_selected_track_id = 0;
        self.last_selected_clip_id = 0;
        self.param_keys.clear();
        self.browser_map.clear();
        self.browser_clip_targets.clear();
        self.folded_tracks.clear();
        self.auto_open_tracks.clear();
        self.clip_custom_colors.clear();
        self.track_hues.clear();
        self.play_pending = false;
        self.smoothed_cpu_pct = 0.0;
        self.track_meter_db.clear();
        self.master_meter_db = [METER_FLOOR_DB; 2];
        self.master_lufs_held = METER_FLOOR_DB;
        self.short_lufs_held = METER_FLOOR_DB;
        self.last_meter_time = None;
        self.last_cpu_time = None;
    }

    pub(crate) fn param_key_for(&self, device_id: u64, param_id: u64) -> Option<&ParamKey> {
        self.param_keys.get(&(device_id, param_id))
    }

    pub(crate) fn browser_target(&self, item_id: u64) -> Option<&BrowserId> {
        self.browser_map.get(&item_id)
    }
}

pub fn sync_from_studio(
    studio: &mut Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    now_s: f64,
) {
    let cur_gen = studio.generation().0;
    let cur_rev = studio.revision();
    let cur_folder = studio.folder().map(PathBuf::from);
    let gen_changed = sync.last_generation != Some(cur_gen);
    let rev_changed = sync.last_revision != Some(cur_rev);
    let folder_changed = sync.last_folder != cur_folder;

    if gen_changed {
        sync.play_pending = false;
        sync.smoothed_cpu_pct = 0.0;
        sync.track_meter_db.clear();
        sync.master_meter_db = [METER_FLOOR_DB; 2];
        sync.master_lufs_held = METER_FLOOR_DB;
        sync.short_lufs_held = METER_FLOOR_DB;
        sync.last_meter_time = None;
        sync.last_cpu_time = None;
        if sync.last_generation.is_some() {
            sync.folded_tracks.clear();
            sync.auto_open_tracks.clear();
            sync.clip_custom_colors.clear();
            sync.track_hues.clear();
        }
    } else if sync.last_revision.is_some() {
        for c in &vm.clips {
            if let Some(col) = c.custom_color {
                sync.clip_custom_colors.insert(c.id, col);
            } else {
                sync.clip_custom_colors.remove(&c.id);
            }
        }
        for t in &vm.tracks {
            if sync.track_hues.get(&t.id).copied() != Some(t.hue) {
                sync.track_hues.insert(t.id, t.hue);
            }
        }
    }

    let selected_note_ids: BTreeSet<u64> = vm
        .midi_notes
        .iter()
        .filter(|n| n.selected)
        .map(|n| n.id)
        .collect();
    let selected_browser_id = vm.browser_items.iter().find(|i| i.selected).map(|i| i.id);

    if rev_changed || gen_changed || folder_changed {
        let title = cur_folder
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let mut next = StudioViewModel::from_project(studio.project(), title.as_deref());

        // Preserve UI-owned settings
        next.view_mode = vm.view_mode;
        next.edit_tool = vm.edit_tool;
        next.expr_lane = vm.expr_lane;
        next.follow_playhead = vm.follow_playhead;
        next.visible_bars = vm.visible_bars;
        next.snap_label = vm.snap_label.clone();
        next.grid_label = vm.grid_label.clone();
        next.groove_pct = vm.groove_pct;
        next.key_signature = vm.key_signature.clone();
        next.comp_crossfade_ms = vm.comp_crossfade_ms;
        next.comp_curve = vm.comp_curve;
        next.comp_zero_cross = vm.comp_zero_cross;
        next.comp_auto_xfade = vm.comp_auto_xfade;
        next.comp_hide_unused = vm.comp_hide_unused;
        next.browser_query = vm.browser_query.clone();
        next.browser_category = vm.browser_category;
        next.color_picker_open = vm.color_picker_open;
        next.color_apply_to_track = vm.color_apply_to_track;

        // Reconcile selection coherence against the live project
        if !gen_changed
            && vm.selected_track_id != 0
            && next.tracks.iter().any(|t| t.id == vm.selected_track_id)
        {
            next.selected_track_id = vm.selected_track_id;
        } else if let Some(&tid) = studio.editor().selection().tracks.iter().next() {
            if next.tracks.iter().any(|t| t.id == tid.0) {
                next.selected_track_id = tid.0;
            }
        }

        if !gen_changed
            && vm.selected_clip_id != 0
            && next.clips.iter().any(|c| c.id == vm.selected_clip_id)
        {
            next.selected_clip_id = vm.selected_clip_id;
        } else if let Some(&cid) = studio
            .editor()
            .selection()
            .clips
            .iter()
            .next()
            .or_else(|| studio.editor().selection().note_clips.iter().next())
        {
            if next.clips.iter().any(|c| c.id == cid.0) {
                next.selected_clip_id = cid.0;
            } else {
                next.selected_clip_id = next
                    .clips
                    .iter()
                    .find(|c| c.track_id == next.selected_track_id)
                    .map_or(0, |c| c.id);
            }
        } else {
            next.selected_clip_id = next
                .clips
                .iter()
                .find(|c| c.track_id == next.selected_track_id)
                .map_or(0, |c| c.id);
        }

        if !gen_changed {
            next.selected_device_id = vm.selected_device_id;
        }
        next.reproject_selection(studio.project());

        // Apply track UI state (arm, fold, automation toggle, preserved hues)
        let armed = studio.armed_midi_track();
        for tr in &mut next.tracks {
            tr.arm = armed == Some(TrackId(tr.id));
            tr.folded = sync.folded_tracks.contains(&tr.id);
            if sync.auto_open_tracks.contains(&tr.id) {
                tr.auto_open = true;
            }
            if let Some(&hue) = sync.track_hues.get(&tr.id) {
                tr.hue = hue;
            } else {
                sync.track_hues.insert(tr.id, tr.hue);
            }
        }
        for c in &mut next.clips {
            if let Some(&col) = sync.clip_custom_colors.get(&c.id) {
                c.custom_color = Some(col);
            }
            if let Some(tr) = next.tracks.iter().find(|t| t.id == c.track_id) {
                c.hue = tr.hue;
            }
        }

        for n in &mut next.midi_notes {
            n.selected = selected_note_ids.contains(&n.id);
        }

        enrich_devices(studio, &mut next, sync);
        sync_clip_peaks(studio, &mut next);
        sync_browser_items(studio, &mut next, sync, selected_browser_id);

        *vm = next;
        sync.last_revision = Some(cur_rev);
        sync.last_generation = Some(cur_gen);
        sync.last_folder = cur_folder;
        sync.last_selected_track_id = vm.selected_track_id;
        sync.last_selected_clip_id = vm.selected_clip_id;
        sync.last_browser_query = vm.browser_query.clone();
        sync.last_browser_category = vm.browser_category;
    } else {
        if vm.selected_track_id != sync.last_selected_track_id
            || vm.selected_clip_id != sync.last_selected_clip_id
        {
            reproject_and_enrich(studio, vm, sync);
        }
        let armed = studio.armed_midi_track();
        for tr in &mut vm.tracks {
            tr.arm = armed == Some(TrackId(tr.id));
            tr.folded = sync.folded_tracks.contains(&tr.id);
            if sync.auto_open_tracks.contains(&tr.id) {
                tr.auto_open = true;
            }
        }
        if needs_waveform_refresh(studio, &vm.clips) {
            sync_clip_peaks(studio, vm);
        }
        if vm.browser_query != sync.last_browser_query
            || vm.browser_category != sync.last_browser_category
        {
            sync_browser_items(studio, vm, sync, selected_browser_id);
            sync.last_browser_query = vm.browser_query.clone();
            sync.last_browser_category = vm.browser_category;
        }
    }

    sync_live_state(studio, vm, sync, now_s);
}

pub(crate) fn reproject_and_enrich(
    studio: &Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
) {
    let selected_note_ids: BTreeSet<u64> = if vm.selected_clip_id == sync.last_selected_clip_id {
        vm.midi_notes
            .iter()
            .filter(|n| n.selected)
            .map(|n| n.id)
            .collect()
    } else {
        BTreeSet::new()
    };
    vm.reproject_selection(studio.project());
    if !selected_note_ids.is_empty() {
        for n in &mut vm.midi_notes {
            n.selected = selected_note_ids.contains(&n.id);
        }
    }
    enrich_devices(studio, vm, sync);
    sync.last_selected_track_id = vm.selected_track_id;
    sync.last_selected_clip_id = vm.selected_clip_id;
}

fn find_suite_node(suite: &purloom_core::Suite, id: DeviceId) -> Option<&Device> {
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

fn find_param_def(kind: &str, version: u32, key: &str) -> Option<&'static ParameterDefinition> {
    let reg = device_params::registry();
    if let Some(module) = reg.module(kind, version) {
        if let Some(def) = module.description.params.get(key) {
            return Some(def);
        }
    }
    reg.get(kind, version)
        .and_then(|entry| entry.parameters.get(key))
}

fn module_param_defs(kind: &str, version: u32) -> Option<&'static [ParameterDefinition]> {
    let reg = device_params::registry();
    if let Some(module) = reg.module(kind, version) {
        return Some(module.description.params.definitions());
    }
    reg.get(kind, version)
        .map(|entry| entry.parameters.definitions())
}

fn unit_label(unit: Unit) -> &'static str {
    match unit {
        Unit::Unitless | Unit::Any | Unit::Bipolar => "",
        Unit::Hertz => "Hz",
        Unit::Seconds => "s",
        Unit::Decibels => "dB",
        Unit::Percent => "%",
        Unit::Ratio => "x",
        Unit::Semitones => "st",
        Unit::Beats => "beats",
    }
}

fn format_param_readout(def: &ParameterDefinition, norm: f32) -> (String, String) {
    let spec = def.spec();
    let clamped = if norm.is_finite() {
        norm.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let actual = spec.denormalize(Normalized::new(clamped).unwrap_or(Normalized::ZERO));
    let readout = match def.unit() {
        Unit::Hertz => {
            if actual >= 1000.0 {
                format!("{:.2} kHz", actual / 1000.0)
            } else {
                format!("{actual:.0} Hz")
            }
        }
        Unit::Seconds => {
            if actual < 1.0 {
                format!("{:.0} ms", actual * 1000.0)
            } else {
                format!("{actual:.2} s")
            }
        }
        Unit::Decibels => format!("{actual:+.1} dB"),
        Unit::Percent => {
            if spec.max() <= 1.5 && spec.min() >= -1.5 {
                format!("{:.0}%", actual * 100.0)
            } else {
                format!("{actual:.0}%")
            }
        }
        Unit::Ratio => {
            if spec.min() >= 0.0 && spec.max() <= 1.0 {
                format!("{:.0}%", actual * 100.0)
            } else {
                format!("{actual:.1}:1")
            }
        }
        Unit::Semitones => format!("{actual:+.1} st"),
        Unit::Bipolar => {
            if spec.max() <= 1.5 && spec.min() >= -1.5 {
                format!("{:+.0}%", actual * 100.0)
            } else {
                format!("{actual:+.2}")
            }
        }
        Unit::Beats => format!("{actual:.2}"),
        Unit::Unitless | Unit::Any => {
            if (spec.max() - spec.min()).abs() > 10.0 {
                format!("{actual:.1}")
            } else {
                format!("{actual:.2}")
            }
        }
    };
    (unit_label(def.unit()).to_owned(), readout)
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

fn enrich_devices(studio: &Studio, vm: &mut StudioViewModel, sync: &mut V2SyncState) {
    sync.param_keys.clear();
    let project = studio.project();
    let Some(track) = project.track(TrackId(vm.selected_track_id)) else {
        return;
    };

    for dev_vm in &mut vm.devices {
        let Some(dev) = track.devices.iter().find(|d| d.id.0 == dev_vm.id) else {
            continue;
        };
        if let Some(suite) = dev.inner.as_deref() {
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
                let pid = dev.id.0.wrapping_mul(1024).wrapping_add(idx as u64);
                let addr = Addr {
                    device: dev.id,
                    key: exp.key.clone(),
                };
                let def = find_suite_node(suite, exp.node)
                    .and_then(|leaf| find_param_def(leaf.kind.as_str(), leaf.module_version, exp.target.as_str()));
                let default_norm = def.map_or(0.5_f32, |d| d.spec().default_normalized().value());
                let norm = studio
                    .device_param_value(&addr)
                    .unwrap_or(f64::from(default_norm))
                    .clamp(0.0, 1.0) as f32;
                let (unit, min, max, bipolar, readout) = if let Some(d) = def {
                    let spec = d.spec();
                    let (unit_s, ro) = format_param_readout(d, norm);
                    let bip = d.unit() == Unit::Bipolar || (spec.min() < 0.0 && spec.max() > 0.0);
                    (unit_s, spec.min(), spec.max(), bip, ro)
                } else {
                    ("%".to_owned(), 0.0, 1.0, false, format!("{:.0}%", norm * 100.0))
                };
                let label = if exp.name.is_empty() {
                    def.map_or_else(|| exp.key.as_str().to_owned(), |d| d.name().to_owned())
                } else {
                    exp.name.clone()
                };
                sync.param_keys.insert((dev.id.0, pid), exp.key.clone());
                params.push(DeviceParamVm {
                    id: pid,
                    key: exp.key.as_str().to_owned(),
                    label,
                    unit,
                    min,
                    max,
                    default: default_norm,
                    value: norm,
                    bipolar,
                    mod_range: None,
                    readout,
                });
            }
            dev_vm.params = params;
        } else if let Some(defs) = module_param_defs(dev.kind.as_str(), dev.module_version) {
            let mut params = Vec::with_capacity(defs.len());
            let mut seen = BTreeSet::new();
            for (idx, def) in defs.iter().enumerate() {
                let Ok(key) = ParamKey::new(def.id().as_str()) else {
                    continue;
                };
                seen.insert(key.as_str().to_owned());
                let pid = dev.id.0.wrapping_mul(1024).wrapping_add(idx as u64);
                let addr = Addr {
                    device: dev.id,
                    key: key.clone(),
                };
                let spec = def.spec();
                let default_norm = spec.default_normalized().value();
                let norm = studio
                    .device_param_value(&addr)
                    .unwrap_or(f64::from(default_norm))
                    .clamp(0.0, 1.0) as f32;
                let (unit, readout) = format_param_readout(def, norm);
                let bipolar = def.unit() == Unit::Bipolar || (spec.min() < 0.0 && spec.max() > 0.0);
                sync.param_keys.insert((dev.id.0, pid), key.clone());
                params.push(DeviceParamVm {
                    id: pid,
                    key: key.as_str().to_owned(),
                    label: def.name().to_owned(),
                    unit,
                    min: spec.min(),
                    max: spec.max(),
                    default: default_norm,
                    value: norm,
                    bipolar,
                    mod_range: None,
                    readout,
                });
            }
            for (extra_idx, (k, v)) in dev.params.iter().enumerate() {
                if seen.contains(k.as_str()) {
                    continue;
                }
                let pid = dev
                    .id
                    .0
                    .wrapping_mul(1024)
                    .wrapping_add((defs.len() + extra_idx) as u64);
                let norm = (*v).clamp(0.0, 1.0) as f32;
                sync.param_keys.insert((dev.id.0, pid), k.clone());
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
            dev_vm.params = params;
        } else {
            for p in &mut dev_vm.params {
                if let Ok(key) = ParamKey::new(&p.key) {
                    sync.param_keys.insert((dev.id.0, p.id), key);
                }
            }
        }
    }
}

fn needs_waveform_refresh(studio: &Studio, clips: &[ClipVm]) -> bool {
    let project = studio.project();
    clips.iter().any(|c| {
        c.kind == ClipKindVm::Audio
            && c.peaks.is_empty()
            && project
                .clips()
                .get(&ClipId(c.id))
                .and_then(|clip| studio.waveform_state(clip.asset))
                .is_some_and(|st| matches!(st, PyramidState::Ready(_)))
    })
}

fn sync_clip_peaks(studio: &Studio, vm: &mut StudioViewModel) {
    let project = studio.project();
    for clip_vm in &mut vm.clips {
        if clip_vm.kind != ClipKindVm::Audio {
            continue;
        }
        let Some(clip) = project.clips().get(&ClipId(clip_vm.id)) else {
            continue;
        };
        if let Some(PyramidState::Ready(pyramid)) = studio.waveform_state(clip.asset) {
            let peaks = AssetPeaks(Arc::clone(pyramid));
            let cols = peaks.sample_columns(
                clip.source_offset,
                clip.source_offset.saturating_add(clip.source_frames),
                WAVEFORM_COLUMNS,
            );
            clip_vm.peaks = cols
                .into_iter()
                .map(|c| c.unwrap_or((0.0, 0.0)))
                .collect();
        }
    }
}

fn sync_browser_items(
    studio: &Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    selected_browser_id: Option<u64>,
) {
    sync.browser_map.clear();
    sync.browser_clip_targets.clear();
    let mut items = Vec::new();
    let mut next_id = 1_u64;
    let query_lower = vm.browser_query.trim().to_lowercase();
    let entries = studio.browser_entries(&vm.browser_query);

    match vm.browser_category {
        BrowserCategory::Devices | BrowserCategory::Presets => {
            let is_presets = vm.browser_category == BrowserCategory::Presets;
            for entry in entries {
                let (entry_key, section, icon_kind, subtitle) = match &entry.id {
                    BrowserId::FactorySuite { kind, version } => (
                        format!("suite:{kind}:{version}"),
                        if is_presets {
                            "默认乐器预设".to_owned()
                        } else {
                            "合成器与乐器".to_owned()
                        },
                        0,
                        if is_presets {
                            format!("Default · {kind}")
                        } else {
                            kind.clone()
                        },
                    ),
                    BrowserId::FactoryEffect { kind, version } => {
                        let icon = if kind.contains("eq") || kind.contains("filter") {
                            1
                        } else {
                            2
                        };
                        (
                            format!("effect:{kind}:{version}"),
                            if is_presets {
                                "默认效果预设".to_owned()
                            } else {
                                "效果器".to_owned()
                            },
                            icon,
                            if is_presets {
                                format!("Default · {kind}")
                            } else {
                                kind.clone()
                            },
                        )
                    }
                    BrowserId::Asset(_) => continue,
                };
                let id = next_id;
                next_id += 1;
                sync.browser_map.insert(id, entry.id);
                items.push(BrowserItemVm {
                    id,
                    entry_key,
                    section,
                    name: entry.name,
                    subtitle,
                    icon_kind,
                    selected: selected_browser_id == Some(id),
                });
            }
        }
        BrowserCategory::Samples | BrowserCategory::Files => {
            let section = if vm.browser_category == BrowserCategory::Samples {
                "工程采样".to_owned()
            } else {
                "工程媒体文件".to_owned()
            };
            for entry in entries {
                let BrowserId::Asset(aid) = &entry.id else {
                    continue;
                };
                let id = next_id;
                next_id += 1;
                let entry_key = format!("asset:{}", aid.0);
                sync.browser_map.insert(id, entry.id);
                items.push(BrowserItemVm {
                    id,
                    entry_key,
                    section: section.clone(),
                    name: entry.name,
                    subtitle: entry.detail,
                    icon_kind: 2,
                    selected: selected_browser_id == Some(id),
                });
            }
        }
        BrowserCategory::Clips => {
            let project = studio.project();
            for c in &vm.clips {
                if !query_lower.is_empty() && !c.title.to_lowercase().contains(&query_lower) {
                    continue;
                }
                let id = next_id;
                next_id += 1;
                let kind_lbl = match c.kind {
                    ClipKindVm::Midi => "MIDI 片段",
                    ClipKindVm::Audio => "音频片段",
                };
                let track_name = project
                    .track(TrackId(c.track_id))
                    .map_or("Track", |t| t.name.as_str());
                sync.browser_clip_targets.insert(id, c.id);
                items.push(BrowserItemVm {
                    id,
                    entry_key: format!("clip:{}", c.id),
                    section: "工程片段".to_owned(),
                    name: c.title.clone(),
                    subtitle: format!("{kind_lbl} · {track_name}"),
                    icon_kind: if c.kind == ClipKindVm::Midi { 0 } else { 2 },
                    selected: selected_browser_id == Some(id),
                });
            }
        }
    }

    if !items.is_empty() && !items.iter().any(|i| i.selected) {
        items[0].selected = true;
    }
    vm.browser_items = items;
}

fn peak_to_db(peak: f32) -> f32 {
    if peak.is_finite() && peak > SILENT_PEAK {
        (20.0 * peak.log10()).clamp(METER_FLOOR_DB, 6.0)
    } else {
        METER_FLOOR_DB
    }
}

fn db_to_meter_norm(db: f32) -> f32 {
    if db <= METER_FLOOR_DB {
        0.0
    } else {
        ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0)
    }
}

fn sync_live_state(studio: &mut Studio, vm: &mut StudioViewModel, sync: &mut V2SyncState, now_s: f64) {
    vm.is_dirty = studio.is_dirty();
    let jobs = studio.jobs();
    vm.save_status = if jobs.saving {
        "保存中...".to_owned()
    } else if vm.is_dirty {
        "未保存".to_owned()
    } else {
        "已保存".to_owned()
    };
    vm.loop_enabled = studio.editor().loop_enabled();
    vm.recording = studio.recording_activity() != RecordingActivity::Idle;
    vm.metronome = sync.metronome;
    vm.automation_arm = sync.automation_arm;
    if let Some(lr) = studio.project().loop_range() {
        vm.loop_start_tick = lr.start.0 as f64;
        vm.loop_end_tick = lr.end.0 as f64;
    }

    let dt_cpu = sync
        .last_cpu_time
        .map_or(0.0, |prev| (now_s - prev).clamp(0.0, 0.5) as f32);
    sync.last_cpu_time = Some(now_s);

    let is_audio_running = if let Some(status) = studio.audio() {
        if status.playing {
            sync.play_pending = false;
        }
        vm.playing = status.playing || sync.play_pending;
        vm.playhead_tick = studio.playhead_tick().0 as f64;
        vm.buffer_frames = status.buffer_frames;
        vm.latency_ms = status.latency_ms;

        let active_audio = status.buffer_frames.is_some()
            && matches!(
                status.state,
                PlaybackState::Running | PlaybackState::Starting | PlaybackState::Rebuilding
            );
        if status.max_callback_ns > 0 || status.cpu_pct > 0.0 {
            sync.smoothed_cpu_pct = if sync.smoothed_cpu_pct <= 0.0 {
                status.cpu_pct
            } else {
                sync.smoothed_cpu_pct * 0.6 + status.cpu_pct * 0.4
            };
        } else if active_audio {
            if dt_cpu > 0.0 {
                let decay = 0.85_f32.powf((dt_cpu / 0.1).clamp(0.0, 5.0));
                sync.smoothed_cpu_pct *= decay;
            }
        } else {
            sync.smoothed_cpu_pct = 0.0;
        }
        vm.cpu_pct = sync.smoothed_cpu_pct;
        active_audio && status.playing
    } else {
        vm.playing = false;
        vm.playhead_tick = studio.playhead_tick().0 as f64;
        vm.buffer_frames = None;
        vm.latency_ms = 0.0;
        sync.smoothed_cpu_pct = 0.0;
        vm.cpu_pct = 0.0;
        false
    };

    // Real-time meters with 24 dB/s ballistic falloff
    let master_peaks = studio.take_peaks();
    let track_peaks_vec = studio.track_peaks();
    let dt_m = sync
        .last_meter_time
        .map_or(0.0, |prev| (now_s - prev).clamp(0.0, 1.0) as f32);
    sync.last_meter_time = Some(now_s);
    let fall = METER_FALL_DB_PER_SECOND * dt_m;

    let any_solo = vm.tracks.iter().any(|t| t.solo);
    let peak_by_track: BTreeMap<u64, [f32; 2]> = track_peaks_vec
        .into_iter()
        .map(|(tid, lr)| (tid.0, lr))
        .collect();

    let (master_l_db, master_r_db) =
        if is_audio_running || master_peaks[0] > SILENT_PEAK || master_peaks[1] > SILENT_PEAK {
            for (held, raw) in sync.master_meter_db.iter_mut().zip(master_peaks) {
                let instant_db = peak_to_db(raw);
                *held = instant_db.max(*held - fall).max(METER_FLOOR_DB);
            }
            (sync.master_meter_db[0], sync.master_meter_db[1])
        } else {
            for held in &mut sync.master_meter_db {
                *held = (*held - fall).max(METER_FLOOR_DB);
            }
            (sync.master_meter_db[0], sync.master_meter_db[1])
        };

    for tr in &mut vm.tracks {
        if tr.kind == TrackKindVm::Master {
            tr.meter_l = db_to_meter_norm(master_l_db);
            tr.meter_r = db_to_meter_norm(master_r_db);
            tr.peak_db = master_l_db.max(master_r_db);
            continue;
        }
        let muted = tr.mute || (any_solo && !tr.solo);
        let raw = if muted {
            [0.0, 0.0]
        } else {
            peak_by_track.get(&tr.id).copied().unwrap_or([0.0, 0.0])
        };
        let held = sync
            .track_meter_db
            .entry(tr.id)
            .or_insert([METER_FLOOR_DB; 2]);
        for (h, r) in held.iter_mut().zip(raw) {
            let instant_db = peak_to_db(r);
            *h = instant_db.max(*h - fall).max(METER_FLOOR_DB);
        }
        tr.meter_l = db_to_meter_norm(held[0]);
        tr.meter_r = db_to_meter_norm(held[1]);
        tr.peak_db = held[0].max(held[1]);
    }

    let true_peak = master_l_db.max(master_r_db);
    vm.true_peak_db = true_peak;
    let instant_lufs = if true_peak > METER_FLOOR_DB {
        (true_peak - 3.0).max(METER_FLOOR_DB)
    } else {
        METER_FLOOR_DB
    };
    if instant_lufs > sync.short_lufs_held {
        sync.short_lufs_held = sync.short_lufs_held * 0.5 + instant_lufs * 0.5;
    } else {
        sync.short_lufs_held = (sync.short_lufs_held - fall * 0.5).max(METER_FLOOR_DB);
    }
    if instant_lufs > sync.master_lufs_held {
        sync.master_lufs_held = sync.master_lufs_held * 0.8 + instant_lufs * 0.2;
    } else {
        sync.master_lufs_held = (sync.master_lufs_held - fall * 0.25).max(METER_FLOOR_DB);
    }
    vm.short_lufs = sync.short_lufs_held;
    vm.master_lufs = sync.master_lufs_held;
}
