use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use purloom_core::{
    Addr, ClipId, Device, DeviceId, KeySignatureSpec, LaneId, ParamKey, ProjectStudioFlags, Tick,
    TrackId, MAX_TIME,
};
use purloom_devices::factory::TEMPLATES;
use purloom_devices::{factory_device_meta, FactoryCategory};
use purloom_features::{
    device_kind_from_id, group_browser_items_by_section, BrowserCategory, BrowserItemVm, ChordVm,
    ClipKindVm, DeviceKindVm, DeviceParamVm, DevicePresetVm, DeviceVm, StudioViewModel,
    TrackKindVm,
};
use purloom_ui_core::PPQ;
use purloom_widgets::{FilterMode, OscWave};

use crate::device_params;
use crate::playback::PlaybackState;
use crate::studio::{
    BrowserId, CatalogCategory, CatalogEntry, CatalogEntryId, DeviceCategory, NodeCompileSummary,
    ParamPageSpec, PresetSource, RecordingActivity, RichParamSpec, Studio, TrackMeterSnapshot,
};
use crate::waveforms::PyramidState;

const METER_FLOOR_DB: f32 = -60.0;
const METER_MAX_DB: f32 = 24.0;
const METER_FALL_DB_PER_SECOND: f32 = 24.0;
const SILENT_PEAK: f32 = 1.0e-6;
const WAVEFORM_COLUMNS: usize = 256;
const COMP_TAKE_PEAK_COLUMNS: usize = 256;
const MASTER_WAVEFORM_COLUMNS: usize = 512;

#[derive(Clone, Debug)]
pub struct V2SyncState {
    last_revision: Option<u64>,
    last_generation: Option<u64>,
    last_folder: Option<PathBuf>,
    last_selected_track_id: u64,
    last_selected_clip_id: u64,
    last_browser_query: String,
    last_browser_category: BrowserCategory,
    last_ready_waveform_count: usize,
    last_master_peak_range: Option<(Tick, Tick)>,
    pub(crate) param_keys: BTreeMap<(u64, u64), ParamKey>,
    pub(crate) param_addrs: BTreeMap<(u64, u64), Addr>,
    pub(crate) device_param_pages: BTreeMap<u64, Vec<ParamPageSpec>>,
    pub(crate) browser_map: BTreeMap<u64, BrowserId>,
    pub(crate) browser_catalog_map: BTreeMap<u64, CatalogEntryId>,
    pub(crate) browser_clip_targets: BTreeMap<u64, u64>,
    pub(crate) play_pending: bool,
    pub(crate) smoothed_cpu_pct: f32,
    pdc_sample_rate: u32,
    pdc_total_latency_frames: u32,
    pdc_track_latency_frames: BTreeMap<u64, (u32, u32)>,
    pdc_device_latency_frames: BTreeMap<u64, u32>,
    track_meter_db: BTreeMap<u64, [f32; 2]>,
    master_meter_db: [f32; 2],
    last_meter_time: Option<f64>,
    last_cpu_time: Option<f64>,
}

impl Default for V2SyncState {
    fn default() -> Self {
        Self {
            last_revision: None,
            last_generation: None,
            last_folder: None,
            last_selected_track_id: 0,
            last_selected_clip_id: 0,
            last_browser_query: String::new(),
            last_browser_category: BrowserCategory::default(),
            last_ready_waveform_count: 0,
            last_master_peak_range: None,
            param_keys: BTreeMap::new(),
            param_addrs: BTreeMap::new(),
            device_param_pages: BTreeMap::new(),
            browser_map: BTreeMap::new(),
            browser_catalog_map: BTreeMap::new(),
            browser_clip_targets: BTreeMap::new(),
            play_pending: false,
            smoothed_cpu_pct: 0.0,
            pdc_sample_rate: 48_000,
            pdc_total_latency_frames: 0,
            pdc_track_latency_frames: BTreeMap::new(),
            pdc_device_latency_frames: BTreeMap::new(),
            track_meter_db: BTreeMap::new(),
            master_meter_db: [METER_FLOOR_DB; 2],
            last_meter_time: None,
            last_cpu_time: None,
        }
    }
}

impl V2SyncState {
    pub fn reset_for_new_project(&mut self) {
        self.last_revision = None;
        self.last_generation = None;
        self.last_folder = None;
        self.last_selected_track_id = 0;
        self.last_selected_clip_id = 0;
        self.last_ready_waveform_count = 0;
        self.last_master_peak_range = None;
        self.param_keys.clear();
        self.param_addrs.clear();
        self.device_param_pages.clear();
        self.browser_map.clear();
        self.browser_catalog_map.clear();
        self.browser_clip_targets.clear();
        self.play_pending = false;
        self.smoothed_cpu_pct = 0.0;
        self.pdc_sample_rate = 48_000;
        self.pdc_total_latency_frames = 0;
        self.pdc_track_latency_frames.clear();
        self.pdc_device_latency_frames.clear();
        self.track_meter_db.clear();
        self.master_meter_db = [METER_FLOOR_DB; 2];
        self.last_meter_time = None;
        self.last_cpu_time = None;
    }

    pub(crate) fn param_key_for(&self, device_id: u64, param_id: u64) -> Option<&ParamKey> {
        self.param_keys.get(&(device_id, param_id))
    }

    pub fn param_addr_for(&self, device_id: u64, param_id: u64) -> Option<&Addr> {
        self.param_addrs.get(&(device_id, param_id))
    }

    pub fn device_param_pages(&self, device_id: u64) -> Option<&[ParamPageSpec]> {
        self.device_param_pages.get(&device_id).map(Vec::as_slice)
    }

    pub(crate) fn browser_target(&self, item_id: u64) -> Option<&BrowserId> {
        self.browser_map.get(&item_id)
    }

    pub fn browser_catalog_target(&self, item_id: u64) -> Option<&CatalogEntryId> {
        self.browser_catalog_map.get(&item_id)
    }

    pub fn total_pdc_latency_frames(&self) -> u32 {
        self.pdc_total_latency_frames
    }

    pub fn total_pdc_latency_ms(&self) -> f32 {
        frames_to_ms(self.pdc_total_latency_frames, self.pdc_sample_rate)
    }

    pub fn track_pdc_frames(&self, track_id: u64) -> (u32, u32) {
        self.pdc_track_latency_frames
            .get(&track_id)
            .copied()
            .unwrap_or((0, 0))
    }

    pub fn device_pdc_frames(&self, device_id: u64) -> u32 {
        self.pdc_device_latency_frames
            .get(&device_id)
            .copied()
            .unwrap_or(0)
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
        sync.last_ready_waveform_count = 0;
        sync.last_master_peak_range = None;
        sync.pdc_total_latency_frames = 0;
        sync.pdc_track_latency_frames.clear();
        sync.pdc_device_latency_frames.clear();
        sync.track_meter_db.clear();
        sync.master_meter_db = [METER_FLOOR_DB; 2];
        sync.last_meter_time = None;
        sync.last_cpu_time = None;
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
        let flags = studio.studio_flags();

        preserve_ui_only_state(vm, &mut next, &flags, gen_changed);
        reconcile_selection(studio, vm, &mut next, gen_changed);
        next.reproject_selection(studio.project());

        // Preserve per-device active parameter page across edits on the same project.
        if !gen_changed {
            for dev in &mut next.devices {
                if let Some(prev_dev) = vm.devices.iter().find(|d| d.id == dev.id) {
                    dev.active_param_page = prev_dev.active_param_page;
                }
            }
        }

        // Apply live track MIDI arm state (runtime state on Studio; TrackUiMeta & clip colors
        // are already projected authoritatively from Studio/Project by `from_project`).
        let armed = studio.armed_midi_track();
        for tr in &mut next.tracks {
            tr.arm = armed == Some(TrackId(tr.id));
        }

        if !gen_changed && next.selected_clip_id == vm.selected_clip_id {
            for n in &mut next.midi_notes {
                n.selected = selected_note_ids.contains(&n.id);
            }
        }

        refresh_pdc_summary(studio, sync);
        apply_track_pdc_labels(&mut next, sync);
        enrich_devices(studio, &mut next, sync);
        sync_clip_peaks(studio, &mut next);
        sync_comp_takes(studio, &mut next);
        sync_comp_clip_props(studio, vm, &mut next, gen_changed);
        sync.last_master_peak_range = None;
        sync_master_waveform_peaks(studio, &mut next, sync);
        sync_chords_and_pr_auto(studio, vm, &mut next, gen_changed);
        sync_browser_items(studio, &mut next, sync, selected_browser_id);

        *vm = next;
        sync.last_revision = Some(cur_rev);
        sync.last_generation = Some(cur_gen);
        sync.last_folder = cur_folder;
        sync.last_selected_track_id = vm.selected_track_id;
        sync.last_selected_clip_id = vm.selected_clip_id;
        sync.last_browser_query = vm.browser_query.clone();
        sync.last_browser_category = vm.browser_category;
        sync.last_ready_waveform_count = ready_waveform_count(studio);
    } else {
        if vm.selected_track_id != sync.last_selected_track_id
            || vm.selected_clip_id != sync.last_selected_clip_id
        {
            reproject_and_enrich(studio, vm, sync);
        }
        let armed = studio.armed_midi_track();
        for tr in &mut vm.tracks {
            tr.arm = armed == Some(TrackId(tr.id));
        }
        sync_comp_audition(studio, vm);

        let ready_waves = ready_waveform_count(studio);
        if ready_waves != sync.last_ready_waveform_count || needs_waveform_refresh(studio, vm) {
            sync_clip_peaks(studio, vm);
            sync_comp_takes(studio, vm);
            sync.last_master_peak_range = None;
            sync_master_waveform_peaks(studio, vm, sync);
            sync.last_ready_waveform_count = ready_waves;
        } else if sync.last_master_peak_range != Some(master_peak_range(vm)) {
            sync_master_waveform_peaks(studio, vm, sync);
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
    let same_clip = vm.selected_clip_id == sync.last_selected_clip_id;
    let same_track = vm.selected_track_id == sync.last_selected_track_id;
    let selected_note_ids: BTreeSet<u64> = if same_clip {
        vm.midi_notes
            .iter()
            .filter(|n| n.selected)
            .map(|n| n.id)
            .collect()
    } else {
        BTreeSet::new()
    };
    let prev_pages: BTreeMap<u64, usize> = if same_track {
        vm.devices
            .iter()
            .map(|d| (d.id, d.active_param_page))
            .collect()
    } else {
        BTreeMap::new()
    };

    vm.reproject_selection(studio.project());
    for dev in &mut vm.devices {
        if let Some(&page) = prev_pages.get(&dev.id) {
            dev.active_param_page = page;
        }
    }
    if !selected_note_ids.is_empty() {
        for n in &mut vm.midi_notes {
            n.selected = selected_note_ids.contains(&n.id);
        }
    }
    enrich_devices(studio, vm, sync);
    sync_comp_takes(studio, vm);
    sync_chords_and_pr_auto_in_place(studio, vm);
    sync.last_selected_track_id = vm.selected_track_id;
    sync.last_selected_clip_id = vm.selected_clip_id;
}

fn preserve_ui_only_state(
    prev: &StudioViewModel,
    next: &mut StudioViewModel,
    flags: &ProjectStudioFlags,
    gen_changed: bool,
) {
    next.view_mode = prev.view_mode;
    next.edit_tool = prev.edit_tool;
    next.expr_lane = prev.expr_lane;
    next.follow_playhead = prev.follow_playhead;
    next.visible_bars = prev.visible_bars;
    next.arr_snap_enabled = prev.arr_snap_enabled;

    // Persisted snap/grid labels come from Studio when explicitly stored; otherwise keep UI choice.
    if !gen_changed && flags.snap_division.is_none() && !prev.snap_label.is_empty() {
        next.snap_label = prev.snap_label.clone();
    }
    if !gen_changed && flags.grid_division.is_none() && !prev.grid_label.is_empty() {
        next.grid_label = prev.grid_label.clone();
    }

    // Viewport scroll/pan & assistant state reset cleanly on project replacement.
    if !gen_changed {
        next.arranger_origin_tick = prev.arranger_origin_tick;
        next.arranger_overscroll_tick = prev.arranger_overscroll_tick;
        next.arranger_scroll_y = prev.arranger_scroll_y;
        next.mixer_scroll_x = prev.mixer_scroll_x;
        next.browser_scroll_y = prev.browser_scroll_y;
        next.assistant_prompt = prev.assistant_prompt.clone();
        next.assistant_response = prev.assistant_response.clone();
    }

    // UI-owned Mixer, Piano Roll, Comping toolbar, Browser, and Popover settings.
    next.mixer_show_inserts = prev.mixer_show_inserts;
    next.mixer_show_sends = prev.mixer_show_sends;
    next.mixer_show_io = prev.mixer_show_io;
    next.lufs_target = prev.lufs_target;

    next.pr_scale_lock = prev.pr_scale_lock;
    next.pr_fold = prev.pr_fold;
    next.pr_ghost_notes = prev.pr_ghost_notes;
    next.pr_expr_visible = prev.pr_expr_visible;
    next.pr_follow = prev.pr_follow;
    next.pr_audition = prev.pr_audition;

    next.comp_mode = prev.comp_mode;
    next.comp_follow = prev.comp_follow;
    next.comp_audition = prev.comp_audition;
    next.comp_zoom_tab = prev.comp_zoom_tab;

    next.browser_query = prev.browser_query.clone();
    next.browser_category = prev.browser_category;
    next.color_picker_open = prev.color_picker_open;
    next.color_apply_to_track = prev.color_apply_to_track;
}

fn reconcile_selection(
    studio: &Studio,
    prev: &StudioViewModel,
    next: &mut StudioViewModel,
    gen_changed: bool,
) {
    if !gen_changed
        && prev.selected_track_id != 0
        && next.tracks.iter().any(|t| t.id == prev.selected_track_id)
    {
        next.selected_track_id = prev.selected_track_id;
    } else if let Some(&tid) = studio.editor().selection().tracks.iter().next() {
        if next.tracks.iter().any(|t| t.id == tid.0) {
            next.selected_track_id = tid.0;
        }
    }

    if !gen_changed
        && prev.selected_clip_id != 0
        && next.clips.iter().any(|c| c.id == prev.selected_clip_id)
    {
        next.selected_clip_id = prev.selected_clip_id;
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
        next.selected_device_id = prev.selected_device_id;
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

fn enrich_devices(studio: &Studio, vm: &mut StudioViewModel, sync: &mut V2SyncState) {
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

fn ready_waveform_count(studio: &Studio) -> usize {
    studio
        .project()
        .assets()
        .keys()
        .filter(|&&aid| matches!(studio.waveform_state(aid), Some(PyramidState::Ready(_))))
        .count()
}

fn needs_waveform_refresh(studio: &Studio, vm: &StudioViewModel) -> bool {
    let project = studio.project();
    let clip_needs = vm.clips.iter().any(|c| {
        c.kind == ClipKindVm::Audio
            && c.peaks.is_empty()
            && project
                .clips()
                .get(&ClipId(c.id))
                .and_then(|clip| studio.waveform_state(clip.asset))
                .is_some_and(|st| matches!(st, PyramidState::Ready(_)))
    });
    if clip_needs {
        return true;
    }
    vm.comp_takes.iter().any(|t| {
        t.peaks.is_empty()
            && t.source_clip_id
                .and_then(|cid| project.clips().get(&ClipId(cid)))
                .and_then(|clip| studio.waveform_state(clip.asset))
                .is_some_and(|st| matches!(st, PyramidState::Ready(_)))
    })
}

fn sync_clip_peaks(studio: &Studio, vm: &mut StudioViewModel) {
    for clip_vm in &mut vm.clips {
        if clip_vm.kind != ClipKindVm::Audio {
            continue;
        }
        let peaks = studio.clip_peaks(ClipId(clip_vm.id), WAVEFORM_COLUMNS);
        if !peaks.is_empty() {
            clip_vm.peaks = peaks;
        }
    }
}

fn sync_comp_audition(studio: &Studio, vm: &mut StudioViewModel) {
    let audition_idx = studio.audition_take_lane(TrackId(vm.selected_track_id));
    vm.comp_audition = audition_idx.is_some();
    for (idx, take) in vm.comp_takes.iter_mut().enumerate() {
        take.solo = audition_idx == Some(idx);
    }
}

fn sync_comp_takes(studio: &Studio, vm: &mut StudioViewModel) {
    sync_comp_audition(studio, vm);
    for take in &mut vm.comp_takes {
        take.peaks = studio.take_lane_peaks(LaneId(take.id), COMP_TAKE_PEAK_COLUMNS);
    }
}

fn sync_comp_clip_props(
    studio: &Studio,
    prev: &StudioViewModel,
    next: &mut StudioViewModel,
    gen_changed: bool,
) {
    let ref_clip_id = next
        .comp_takes
        .iter()
        .filter_map(|t| t.source_clip_id)
        .next()
        .or_else(|| {
            (next.selected_clip_id != 0
                && studio
                    .project()
                    .clips()
                    .contains_key(&ClipId(next.selected_clip_id)))
            .then_some(next.selected_clip_id)
        });
    if let Some(mix) = ref_clip_id.and_then(|cid| studio.project().clip_mix_props(ClipId(cid))) {
        let bpm = next.bpm.max(20.0);
        let ticks_to_ms =
            |ticks: i64| -> f32 { ((ticks.max(0) as f64 / PPQ) * (60_000.0 / bpm)) as f32 };
        next.comp_clip_gain_db = mix.gain_db;
        next.comp_fade_in_ms = ticks_to_ms(mix.fade_in_ticks.0);
        next.comp_fade_out_ms = ticks_to_ms(mix.fade_out_ticks.0);
        return;
    }
    if !gen_changed {
        next.comp_clip_gain_db = prev.comp_clip_gain_db;
        next.comp_fade_in_ms = prev.comp_fade_in_ms;
        next.comp_fade_out_ms = prev.comp_fade_out_ms;
    }
}

fn master_peak_range(vm: &StudioViewModel) -> (Tick, Tick) {
    let origin = if vm.arranger_origin_tick.is_finite() {
        vm.arranger_origin_tick.max(0.0)
    } else {
        0.0
    };
    let bar_ticks = vm.bar_ticks().max(1.0);
    let span = f64::from(vm.visible_bars.max(4)) * bar_ticks;
    let start_i64 = (origin.round() as i64).clamp(0, MAX_TIME - 1);
    let span_i64 = (span.round() as i64).max(1);
    let end_i64 = start_i64.saturating_add(span_i64).min(MAX_TIME);
    (Tick(start_i64), Tick(end_i64.max(start_i64 + 1)))
}

fn sync_master_waveform_peaks(
    studio: &mut Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
) {
    let range = master_peak_range(vm);
    sync.last_master_peak_range = Some(range);
    let peaks = studio.master_waveform_peaks(range.0, range.1, MASTER_WAVEFORM_COLUMNS);
    if peaks
        .iter()
        .any(|&(lo, hi)| lo.abs() > 1.0e-5 || hi.abs() > 1.0e-5)
    {
        vm.master_peaks = peaks;
    } else {
        vm.master_peaks.clear();
    }
}

fn sync_chords_and_pr_auto(
    studio: &Studio,
    prev: &StudioViewModel,
    next: &mut StudioViewModel,
    gen_changed: bool,
) {
    sync_chords_for_selected_clip(studio, next);
    let track_auto = next
        .selected_track()
        .map(|t| t.auto_points.clone())
        .unwrap_or_default();
    if !track_auto.is_empty() {
        next.piano_roll_auto = track_auto;
    } else if !gen_changed && next.selected_clip_id == prev.selected_clip_id {
        next.piano_roll_auto = prev.piano_roll_auto.clone();
    } else {
        next.piano_roll_auto.clear();
    }
}

fn sync_chords_and_pr_auto_in_place(studio: &Studio, vm: &mut StudioViewModel) {
    sync_chords_for_selected_clip(studio, vm);
    let track_auto = vm
        .selected_track()
        .map(|t| t.auto_points.clone())
        .unwrap_or_default();
    if !track_auto.is_empty() {
        vm.piano_roll_auto = track_auto;
    }
}

fn sync_chords_for_selected_clip(studio: &Studio, vm: &mut StudioViewModel) {
    let clip_id = ClipId(vm.selected_clip_id);
    if vm.selected_clip_id == 0 || studio.project().note_clip(clip_id).is_none() {
        vm.chords.clear();
        return;
    }
    let key_sig = studio
        .key_signature()
        .or_else(|| studio.detect_clip_key_signature(clip_id));
    vm.chords = studio
        .detect_clip_chords(clip_id)
        .into_iter()
        .map(|ch| {
            let start_beat = (ch.start_tick.0 as f64 / PPQ) as f32;
            let len_beats = ((ch.end_tick.0 - ch.start_tick.0).max(1) as f64 / PPQ) as f32;
            let roman = key_sig
                .and_then(|ks| chord_roman_numeral(&ch.label, ks))
                .unwrap_or_default();
            ChordVm {
                name: ch.label,
                roman,
                start_beat,
                len_beats,
            }
        })
        .collect();
}

fn chord_roman_numeral(label: &str, key_sig: KeySignatureSpec) -> Option<String> {
    let bytes = label.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let (root_pc, rest) = if label.len() >= 2 {
        match &label[..2] {
            "C#" | "Db" => (1_u8, &label[2..]),
            "D#" | "Eb" => (3_u8, &label[2..]),
            "F#" | "Gb" => (6_u8, &label[2..]),
            "G#" | "Ab" => (8_u8, &label[2..]),
            "A#" | "Bb" => (10_u8, &label[2..]),
            _ => (parse_natural_pc(bytes[0])?, &label[1..]),
        }
    } else {
        (parse_natural_pc(bytes[0])?, "")
    };

    const DEGREES: [&str; 12] = [
        "I", "bII", "II", "bIII", "III", "IV", "#IV", "V", "bVI", "VI", "bVII", "VII",
    ];
    let semi = (root_pc + 12 - (key_sig.root_pitch_class % 12)) % 12;
    let base = DEGREES[usize::from(semi)];
    let is_minor = (rest.starts_with('m') && !rest.starts_with("maj")) || rest.starts_with("dim");
    let mut numeral = if is_minor {
        let mut s = String::with_capacity(base.len());
        for ch in base.chars() {
            if ch == 'b' || ch == '#' {
                s.push(ch);
            } else {
                s.extend(ch.to_lowercase());
            }
        }
        s
    } else {
        base.to_owned()
    };

    if rest == "dim" || rest == "dim7" || rest == "m7b5" {
        numeral.push('°');
    } else if rest == "aug" {
        numeral.push('+');
    }
    if rest.contains('7') {
        numeral.push('7');
    }
    Some(numeral)
}

fn parse_natural_pc(byte: u8) -> Option<u8> {
    match byte {
        b'C' => Some(0),
        b'D' => Some(2),
        b'E' => Some(4),
        b'F' => Some(5),
        b'G' => Some(7),
        b'A' => Some(9),
        b'B' => Some(11),
        _ => None,
    }
}

fn frames_to_ms(frames: u32, sample_rate: u32) -> f32 {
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

fn refresh_pdc_summary(studio: &Studio, sync: &mut V2SyncState) {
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

fn apply_track_pdc_labels(vm: &mut StudioViewModel, sync: &V2SyncState) {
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

fn is_browser_visible_device(kind: &str) -> bool {
    if TEMPLATES.iter().any(|tpl| tpl.kind == kind) {
        return true;
    }
    let Some(meta) = factory_device_meta(kind) else {
        return true;
    };
    if meta.category == FactoryCategory::Utility {
        return false;
    }
    // Hide duplicate raw leaf aliases when a factory suite already exposes the device.
    !matches!(
        kind,
        "purloom.gain"
            | "purloom.peq"
            | "purloom.feedback_delay"
            | "purloom.osc"
            | "purloom.wavetable-osc"
            | "purloom.fm-voice"
            | "purloom.drum-pad-bank"
    )
}

fn compact_path_subtitle(path: &Path, project_folder: Option<&Path>) -> String {
    if let Some(rel) = project_folder.and_then(|root| path.strip_prefix(root).ok()) {
        let text = rel.to_string_lossy().replace('\\', "/");
        if !text.is_empty() {
            return text;
        }
    }
    let parent = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str());
    let file = path.file_name().and_then(|s| s.to_str());
    match (parent, file) {
        (Some(p), Some(f)) => format!("{p}/{f}"),
        (_, Some(f)) => f.to_owned(),
        _ => path.display().to_string(),
    }
}

fn file_stem_name(rel_path: &str) -> String {
    Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(rel_path)
        .to_owned()
}

fn browser_icon_for_device(kind: &str, cat: CatalogCategory) -> u8 {
    match cat {
        CatalogCategory::Instruments => 0,
        CatalogCategory::Effects | CatalogCategory::Modulators => {
            if kind.contains("eq")
                || kind.contains("lowpass")
                || kind.contains("filter")
                || cat == CatalogCategory::Modulators
            {
                1
            } else {
                2
            }
        }
        _ => 2,
    }
}

fn sync_browser_items(
    studio: &Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    selected_browser_id: Option<u64>,
) {
    sync.browser_map.clear();
    sync.browser_catalog_map.clear();
    sync.browser_clip_targets.clear();

    let mut items = Vec::new();
    let mut next_id = 1_u64;
    let query = vm.browser_query.trim();
    let query_lower = query.to_lowercase();

    // Map factory template kinds to legacy BrowserId so TriggerBrowserItem stays compatible
    // with callers using either `browser_catalog_target` or `browser_target`.
    let mut suite_browser_ids: BTreeMap<String, BrowserId> = BTreeMap::new();
    for entry in studio.browser_entries("") {
        match &entry.id {
            BrowserId::FactorySuite { kind, .. } | BrowserId::FactoryEffect { kind, .. } => {
                suite_browser_ids.insert(kind.clone(), entry.id);
            }
            BrowserId::Asset(_) => {}
        }
    }

    let project_folder = studio.folder();
    let push_device_entries = |entries: Vec<CatalogEntry>,
                                   items: &mut Vec<BrowserItemVm>,
                                   next_id: &mut u64,
                                   sync: &mut V2SyncState| {
        for entry in entries {
            let CatalogEntryId::FactoryDevice { ref kind, version } = entry.id else {
                continue;
            };
            if !is_browser_visible_device(kind) {
                continue;
            }
            let id = *next_id;
            *next_id += 1;
            let (section, category, key_prefix) = match entry.category {
                CatalogCategory::Instruments => {
                    ("合成器与乐器", BrowserCategory::Instruments, "inst")
                }
                CatalogCategory::Modulators => ("调制器", BrowserCategory::Effects, "mod"),
                _ => ("效果器", BrowserCategory::Effects, "fx"),
            };
            let icon_kind = browser_icon_for_device(kind, entry.category);
            if let Some(bid) = suite_browser_ids.get(kind) {
                sync.browser_map.insert(id, bid.clone());
            }
            sync.browser_catalog_map.insert(id, entry.id.clone());
            items.push(BrowserItemVm {
                id,
                entry_key: format!("{key_prefix}:{kind}:{version}"),
                section: section.to_owned(),
                name: entry.name,
                subtitle: entry.subtitle,
                icon_kind,
                selected: selected_browser_id == Some(id),
                category,
            });
        }
    };

    match vm.browser_category {
        BrowserCategory::Devices => {
            for cat in [
                CatalogCategory::Instruments,
                CatalogCategory::Effects,
                CatalogCategory::Modulators,
            ] {
                let entries = studio.catalog_entries(query, cat);
                push_device_entries(entries, &mut items, &mut next_id, sync);
            }
        }
        BrowserCategory::Instruments => {
            let entries = studio.catalog_entries(query, CatalogCategory::Instruments);
            push_device_entries(entries, &mut items, &mut next_id, sync);
        }
        BrowserCategory::Effects => {
            for cat in [CatalogCategory::Effects, CatalogCategory::Modulators] {
                let entries = studio.catalog_entries(query, cat);
                push_device_entries(entries, &mut items, &mut next_id, sync);
            }
        }
        BrowserCategory::Presets => {
            for entry in studio.catalog_entries(query, CatalogCategory::Presets) {
                let id = next_id;
                next_id += 1;
                let (section, entry_key, icon_kind, fallback_kind) = match &entry.id {
                    CatalogEntryId::FactoryPreset {
                        device_kind,
                        preset_name,
                    } => {
                        let cat = factory_device_meta(device_kind).map_or(
                            CatalogCategory::Effects,
                            |m| match m.category {
                                FactoryCategory::Instrument => CatalogCategory::Instruments,
                                FactoryCategory::Modulator => CatalogCategory::Modulators,
                                _ => CatalogCategory::Effects,
                            },
                        );
                        (
                            "工厂预设",
                            format!("preset:{device_kind}:{preset_name}"),
                            browser_icon_for_device(device_kind, cat),
                            Some(device_kind.as_str()),
                        )
                    }
                    CatalogEntryId::UserPreset { path, device_kind } => (
                        "用户预设",
                        format!("preset:user:{}", path.display()),
                        0,
                        (!device_kind.is_empty()).then_some(device_kind.as_str()),
                    ),
                    _ => continue,
                };
                if let Some(bid) = fallback_kind.and_then(|dk| suite_browser_ids.get(dk)) {
                    sync.browser_map.insert(id, bid.clone());
                }
                sync.browser_catalog_map.insert(id, entry.id);
                items.push(BrowserItemVm {
                    id,
                    entry_key,
                    section: section.to_owned(),
                    name: entry.name,
                    subtitle: entry.subtitle,
                    icon_kind,
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Presets,
                });
            }
        }
        BrowserCategory::Samples => {
            let mut asset_by_canon: BTreeMap<PathBuf, purloom_core::AssetId> = BTreeMap::new();
            let mut covered_assets: BTreeSet<purloom_core::AssetId> = BTreeSet::new();
            if let Some(root) = project_folder {
                for asset in studio.project().assets().values() {
                    let full = root.join(&asset.rel_path);
                    let canon = std::fs::canonicalize(&full).unwrap_or(full);
                    asset_by_canon.insert(canon, asset.id);
                }
            }
            for entry in studio.catalog_entries(query, CatalogCategory::Samples) {
                let CatalogEntryId::SampleFile(ref path) = entry.id else {
                    continue;
                };
                let id = next_id;
                next_id += 1;
                let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                let (catalog_id, entry_key, section) =
                    if let Some(&aid) = asset_by_canon.get(&canon) {
                        covered_assets.insert(aid);
                        sync.browser_map.insert(id, BrowserId::Asset(aid));
                        (
                            CatalogEntryId::ProjectAsset(aid),
                            format!("asset:{}", aid.0),
                            "工程采样",
                        )
                    } else {
                        (
                            entry.id.clone(),
                            format!("sample:{}", path.display()),
                            "采样库",
                        )
                    };
                sync.browser_catalog_map.insert(id, catalog_id);
                items.push(BrowserItemVm {
                    id,
                    entry_key,
                    section: section.to_owned(),
                    name: entry.name,
                    subtitle: compact_path_subtitle(path, project_folder),
                    icon_kind: 2,
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Samples,
                });
            }
            for asset in studio.project().assets().values() {
                if covered_assets.contains(&asset.id) {
                    continue;
                }
                let stem = file_stem_name(&asset.rel_path);
                if !query_lower.is_empty()
                    && !stem.to_lowercase().contains(&query_lower)
                    && !asset.rel_path.to_lowercase().contains(&query_lower)
                {
                    continue;
                }
                let id = next_id;
                next_id += 1;
                sync.browser_map.insert(id, BrowserId::Asset(asset.id));
                sync.browser_catalog_map
                    .insert(id, CatalogEntryId::ProjectAsset(asset.id));
                items.push(BrowserItemVm {
                    id,
                    entry_key: format!("asset:{}", asset.id.0),
                    section: "工程采样".to_owned(),
                    name: stem,
                    subtitle: asset.rel_path.clone(),
                    icon_kind: 2,
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Samples,
                });
            }
        }
        BrowserCategory::Files => {
            if let Some(root) = project_folder {
                let proj_file = root.join("project.purloom");
                let folder_name = root
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root.display().to_string());
                if proj_file.is_file()
                    && (query_lower.is_empty()
                        || "project.purloom".contains(&query_lower)
                        || folder_name.to_lowercase().contains(&query_lower))
                {
                    let id = next_id;
                    next_id += 1;
                    sync.browser_catalog_map
                        .insert(id, CatalogEntryId::ProjectFile(proj_file.clone()));
                    items.push(BrowserItemVm {
                        id,
                        entry_key: format!("file:proj:{}", proj_file.display()),
                        section: "工程文件".to_owned(),
                        name: "project.purloom".to_owned(),
                        subtitle: folder_name,
                        icon_kind: 2,
                        selected: selected_browser_id == Some(id),
                        category: BrowserCategory::Files,
                    });
                }
            }
            for entry in studio.catalog_entries(query, CatalogCategory::Files) {
                let id = next_id;
                next_id += 1;
                let (section, entry_key, subtitle, icon_kind) = match &entry.id {
                    CatalogEntryId::MidiFile(path) => (
                        "MIDI 文件",
                        format!("file:midi:{}", path.display()),
                        compact_path_subtitle(path, project_folder),
                        0,
                    ),
                    CatalogEntryId::ProjectFile(path) => (
                        "工程文件",
                        format!("file:proj:{}", path.display()),
                        compact_path_subtitle(path, project_folder),
                        2,
                    ),
                    CatalogEntryId::ProjectAsset(aid) => {
                        sync.browser_map.insert(id, BrowserId::Asset(*aid));
                        (
                            "工程媒体",
                            format!("asset:{}", aid.0),
                            entry.subtitle.clone(),
                            2,
                        )
                    }
                    _ => continue,
                };
                sync.browser_catalog_map.insert(id, entry.id);
                items.push(BrowserItemVm {
                    id,
                    entry_key,
                    section: section.to_owned(),
                    name: entry.name,
                    subtitle,
                    icon_kind,
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Files,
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
                    category: BrowserCategory::Clips,
                });
            }
        }
    }

    let mut grouped = group_browser_items_by_section(items);
    if !grouped.is_empty() && !grouped.iter().any(|i| i.selected) {
        grouped[0].selected = true;
    }
    vm.browser_items = grouped;
}

fn peak_to_db(peak: f32) -> f32 {
    if peak.is_finite() && peak > SILENT_PEAK {
        (20.0 * peak.log10()).clamp(METER_FLOOR_DB, METER_MAX_DB)
    } else {
        METER_FLOOR_DB
    }
}

fn db_to_meter_norm(db: f32) -> f32 {
    if !db.is_finite() || db <= METER_FLOOR_DB {
        0.0
    } else {
        ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0)
    }
}

fn sanitize_lufs(lufs: f32) -> f32 {
    if !lufs.is_finite() || lufs <= METER_FLOOR_DB {
        METER_FLOOR_DB
    } else {
        lufs.clamp(METER_FLOOR_DB, 20.0)
    }
}

fn sync_live_state(
    studio: &mut Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    now_s: f64,
) {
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

    let flags = studio.studio_flags();
    vm.metronome = flags.metronome_enabled;
    vm.automation_arm = flags.automation_write_enabled;
    vm.groove_pct = flags.groove_pct;

    if let Some(lr) = studio.project().loop_range() {
        vm.loop_start_tick = lr.start.0 as f64;
        vm.loop_end_tick = lr.end.0 as f64;
    }

    let dt_cpu = sync
        .last_cpu_time
        .map_or(0.0, |prev| (now_s - prev).clamp(0.0, 0.5) as f32);
    sync.last_cpu_time = Some(now_s);

    let live_rate = studio
        .audio()
        .and_then(|s| s.rate)
        .unwrap_or_else(|| studio.project().preferred_sample_rate())
        .max(1);
    if studio.is_open() && sync.pdc_sample_rate != live_rate {
        refresh_pdc_summary(studio, sync);
    }
    let pdc_ms = sync.total_pdc_latency_ms();

    let is_audio_running = if let Some(status) = studio.audio() {
        if status.playing {
            sync.play_pending = false;
        }
        vm.playing = status.playing || sync.play_pending;
        vm.playhead_tick = studio.playhead_tick().0 as f64;
        vm.buffer_frames = status.buffer_frames;
        vm.latency_ms = status.latency_ms + pdc_ms;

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
        } else if active_audio && dt_cpu > 0.0 {
            let decay = 0.85_f32.powf((dt_cpu / 0.1).clamp(0.0, 5.0));
            sync.smoothed_cpu_pct *= decay;
        } else if !active_audio {
            sync.smoothed_cpu_pct = 0.0;
        }
        vm.cpu_pct = sync.smoothed_cpu_pct;

        vm.audio_summary.driver = if status.muted {
            "Null".to_owned()
        } else if active_audio {
            "Native".to_owned()
        } else {
            "Offline".to_owned()
        };
        vm.audio_summary.device_name = if sync.pdc_total_latency_frames > 0 {
            format!("Default Output · PDC {pdc_ms:.1} ms")
        } else {
            "Default Output".to_owned()
        };
        vm.audio_summary.sample_rate = live_rate;
        vm.audio_summary.buffer_size = status.buffer_frames.unwrap_or(256);
        vm.audio_summary.latency_ms = vm.latency_ms;
        vm.audio_summary.cpu_pct = vm.cpu_pct;
        vm.audio_summary.active = active_audio;

        active_audio && status.playing
    } else {
        vm.playing = false;
        vm.playhead_tick = studio.playhead_tick().0 as f64;
        vm.buffer_frames = None;
        vm.latency_ms = pdc_ms;
        sync.smoothed_cpu_pct = 0.0;
        vm.cpu_pct = 0.0;

        vm.audio_summary.driver = "Offline".to_owned();
        vm.audio_summary.device_name = if sync.pdc_total_latency_frames > 0 {
            format!("Default Output · PDC {pdc_ms:.1} ms")
        } else {
            "Default Output".to_owned()
        };
        vm.audio_summary.sample_rate = live_rate;
        vm.audio_summary.latency_ms = vm.latency_ms;
        vm.audio_summary.cpu_pct = 0.0;
        vm.audio_summary.active = false;
        false
    };

    // Real BS.1770 loudness, 4x True Peak, and per-channel stereo clip/peak-hold meters.
    let master_snap = studio.master_meter();
    let rt_master_peaks = studio.take_peaks();
    let track_meters_by_id: BTreeMap<u64, TrackMeterSnapshot> = studio
        .track_meters()
        .into_iter()
        .map(|tm| (tm.track.0, tm))
        .collect();
    let live_track_peaks: BTreeMap<u64, [f32; 2]> = studio
        .track_peaks()
        .into_iter()
        .map(|(tid, lr)| (tid.0, lr))
        .collect();

    let dt_m = sync
        .last_meter_time
        .map_or(0.0, |prev| (now_s - prev).clamp(0.0, 1.0) as f32);
    sync.last_meter_time = Some(now_s);
    let fall = METER_FALL_DB_PER_SECOND * dt_m;

    let raw_master = [
        master_snap.peak_l.max(rt_master_peaks[0]),
        master_snap.peak_r.max(rt_master_peaks[1]),
    ];
    let (master_l_db, master_r_db) =
        if is_audio_running || raw_master[0] > SILENT_PEAK || raw_master[1] > SILENT_PEAK {
            for (held, raw) in sync.master_meter_db.iter_mut().zip(raw_master) {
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

    vm.master_peak_hold_l = db_to_meter_norm(peak_to_db(master_snap.peak_hold_l));
    vm.master_peak_hold_r = db_to_meter_norm(peak_to_db(master_snap.peak_hold_r));
    vm.master_clip_l = master_snap.clip_l;
    vm.master_clip_r = master_snap.clip_r;

    let any_solo = vm.tracks.iter().any(|t| t.solo);
    for tr in &mut vm.tracks {
        if tr.kind == TrackKindVm::Master {
            tr.meter_l = db_to_meter_norm(master_l_db);
            tr.meter_r = db_to_meter_norm(master_r_db);
            tr.peak_hold_l = vm.master_peak_hold_l;
            tr.peak_hold_r = vm.master_peak_hold_r;
            tr.clip_l = vm.master_clip_l;
            tr.clip_r = vm.master_clip_r;
            tr.peak_db = master_l_db.max(master_r_db);
            continue;
        }
        let tm = track_meters_by_id.get(&tr.id).copied();
        let live_lr = live_track_peaks.get(&tr.id).copied().unwrap_or([0.0, 0.0]);
        let muted = tr.mute || (any_solo && !tr.solo);
        let raw = if muted {
            [0.0, 0.0]
        } else {
            let snap_l = tm.map_or(0.0, |m| m.peak_l);
            let snap_r = tm.map_or(0.0, |m| m.peak_r);
            [snap_l.max(live_lr[0]), snap_r.max(live_lr[1])]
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
        tr.peak_hold_l = db_to_meter_norm(peak_to_db(tm.map_or(0.0, |m| m.peak_hold_l)));
        tr.peak_hold_r = db_to_meter_norm(peak_to_db(tm.map_or(0.0, |m| m.peak_hold_r)));
        tr.clip_l = tm.is_some_and(|m| m.clip_l);
        tr.clip_r = tm.is_some_and(|m| m.clip_r);
        tr.peak_db = held[0].max(held[1]);
    }

    // Use Studio's 4x oversampled True Peak (dBTP) and ITU-R BS.1770-4 LUFS measurements.
    vm.true_peak_db =
        if master_snap.true_peak_dbtp.is_finite() && master_snap.true_peak_dbtp > METER_FLOOR_DB {
            master_snap
                .true_peak_dbtp
                .clamp(METER_FLOOR_DB, METER_MAX_DB)
        } else if is_audio_running {
            master_l_db.max(master_r_db)
        } else {
            METER_FLOOR_DB
        };
    vm.momentary_lufs = sanitize_lufs(master_snap.momentary_lufs);
    vm.short_lufs = sanitize_lufs(master_snap.short_term_lufs);
    vm.master_lufs = sanitize_lufs(master_snap.integrated_lufs);
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::BufWriter;
    use std::sync::atomic::{AtomicU64, Ordering};

    use purloom_audio_io::{
        atomic_write_stream_with, Dither, NoopWriteHook, OutputFormat, WavWriter,
    };
    use purloom_core::{AssetStatus, Command, NewNote, Project};

    use super::*;
    use crate::studio::{CompSettings, Services};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "purloom-v2-sync-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_test_sine_wav(path: &Path, sr: u32, frames: usize, hz: f32, amp: f32) -> String {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = amp * (std::f32::consts::TAU * hz * (i as f32) / (sr as f32)).sin();
            samples.push(s);
            samples.push(s);
        }
        atomic_write_stream_with(
            path,
            |out| {
                let mut writer = WavWriter::new(
                    BufWriter::new(out),
                    sr,
                    2,
                    OutputFormat::Float32,
                    Dither::None,
                    frames as u64,
                )
                .map_err(|e| std::io::Error::other(e.to_string()))?;
                writer
                    .write_frames(&samples)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                writer
                    .finish()
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                Ok(())
            },
            &mut NoopWriteHook,
        )
        .unwrap()
    }

    #[test]
    fn real_bs1770_lufs_true_peak_and_clip_flags_sync_from_studio() {
        let dir = TestDir::new("metering");
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            dir.0.clone(),
            Services::headless(),
        );
        let sr = 48_000_u32;
        let amp = 0.5_f32;
        let mut sine = Vec::with_capacity(sr as usize * 2);
        for i in 0..sr {
            let s = amp * (std::f32::consts::TAU * 1_000.0 * (i as f32) / (sr as f32)).sin();
            sine.push(s);
            sine.push(s);
        }
        studio.analyze_master_stereo_block(&sine, sr);

        let mut vm = StudioViewModel::empty(None);
        let mut sync = V2SyncState::default();
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.1);

        assert!(vm.master_lufs > -10.0 && vm.master_lufs < -3.0);
        assert!(vm.short_lufs > -10.0);
        assert!(vm.momentary_lufs > -10.0);
        assert!(
            (vm.master_lufs - (vm.true_peak_db - 3.0)).abs() > 1.0,
            "master_lufs ({}) must be real BS.1770, not true_peak_db - 3.0 ({})",
            vm.master_lufs,
            vm.true_peak_db - 3.0
        );
        assert!(!vm.master_clip_l && !vm.master_clip_r);

        let mut clip_block = vec![0.0_f32; 32];
        for frame in clip_block.chunks_exact_mut(2).take(8) {
            frame[0] = 1.2;
            frame[1] = 0.1;
        }
        studio.analyze_master_stereo_block(&clip_block, sr);
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.2);
        assert!(vm.master_clip_l);
        assert!(!vm.master_clip_r);
        assert!(vm.true_peak_db > 0.0);

        studio.clear_master_clip();
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.3);
        assert!(!vm.master_clip_l && !vm.master_clip_r);
    }

    #[test]
    fn all_14_factory_devices_project_rich_kind_full_params_presets_and_mod_range() {
        let dir = TestDir::new("devices");
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            dir.0.clone(),
            Services::headless(),
        );
        let tid = TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "Lab".to_owned(),
                })
                .changes
                .created[0],
        );
        for tpl in TEMPLATES {
            assert!(
                studio.insert_factory_device(tpl.kind, tid, None).changed,
                "failed to insert {}",
                tpl.kind
            );
        }

        let mut vm = StudioViewModel::empty(None);
        let mut sync = V2SyncState::default();
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);

        assert_eq!(vm.devices.len(), 14);
        for dev in &vm.devices {
            assert!(
                !matches!(dev.kind, DeviceKindVm::Generic { .. }),
                "factory device {} fell back to Generic: {:?}",
                dev.name,
                dev.kind
            );
            assert!(
                dev.presets.len() >= 4,
                "factory device {} expected >=4 presets, got {}",
                dev.name,
                dev.presets.len()
            );
            assert!(sync.device_param_pages(dev.id).is_some());
            if let Some(p0) = dev.params.first() {
                assert!(sync.param_addr_for(dev.id, p0.id).is_some());
            }
        }

        let delay = vm
            .devices
            .iter()
            .find(|d| d.kind == DeviceKindVm::Delay)
            .expect("Delay device");
        assert!(
            delay.params.len() >= 9,
            "Delay must expose all >=9 params without 8-param cap, got {}",
            delay.params.len()
        );

        let mod_voice = vm
            .devices
            .iter()
            .find(|d| d.kind == DeviceKindVm::ModMatrixVoice)
            .expect("Mod Matrix Voice");
        assert!(
            mod_voice.params.len() > 8,
            "Mod Matrix Voice must expose >8 params across pages, got {}",
            mod_voice.params.len()
        );
        assert!(
            mod_voice.params.iter().any(|p| p.mod_range.is_some()),
            "Mod Matrix Voice must project non-None mod_range for modulated cutoff"
        );
    }

    #[test]
    fn peaks_chords_persisted_flags_and_separated_browser_categories_sync() {
        let dir = TestDir::new("full-sync");
        let wav_path = dir.0.join("media").join("lead_take.wav");
        let sr = 48_000_u32;
        let frames = sr as usize * 4;
        let content_hash = write_test_sine_wav(&wav_path, sr, frames, 220.0, 0.6);

        let mut project = Project::new();
        let audio_tid = project.add_track("Vox").unwrap();
        let asset_id = project
            .add_asset("media/lead_take.wav", content_hash, 2, sr, frames as i64)
            .unwrap();
        let mut statuses = BTreeMap::new();
        statuses.insert(asset_id, AssetStatus::Ok);

        let mut studio =
            Studio::from_project(project, statuses, dir.0.clone(), Services::headless());
        let bar = studio.bar_ticks();
        studio
            .split_recording_into_take_lanes(audio_tid, asset_id, Tick(0), Tick(bar), bar * 2)
            .unwrap();
        studio.set_audition_take_lane(audio_tid, Some(1));
        studio.start_waveforms();
        studio.wait_waveforms();

        let midi_tid = TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "Chords".to_owned(),
                })
                .changes
                .created[0],
        );
        let note_clip_id = ClipId(
            studio
                .commit(Command::AddNoteClip {
                    track: midi_tid,
                    start: Tick(0),
                    length: Tick(bar),
                })
                .changes
                .created[0],
        );
        studio.commit(Command::AddNotes {
            clip: note_clip_id,
            notes: vec![
                NewNote {
                    start: Tick(0),
                    length: Tick(1920),
                    key: 60,
                    velocity: 100,
                },
                NewNote {
                    start: Tick(0),
                    length: Tick(1920),
                    key: 64,
                    velocity: 100,
                },
                NewNote {
                    start: Tick(0),
                    length: Tick(1920),
                    key: 67,
                    velocity: 100,
                },
            ],
        });

        // Persist Studio flags & TrackUiMeta
        studio.set_metronome_enabled(true);
        studio.set_automation_write_enabled(true);
        studio.set_groove_pct(28);
        studio.set_track_folded(audio_tid, true);
        studio.set_track_automation_open(audio_tid, true);
        studio.set_comp_settings(CompSettings {
            crossfade_ms: 24.0,
            curve: -1.0,
            zero_cross: false,
            auto_xfade: false,
            hide_unused: true,
        });

        let mut vm = StudioViewModel::empty(None);
        vm.pr_scale_lock = true;
        vm.pr_ghost_notes = true;
        let mut sync = V2SyncState::default();
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);

        assert!(vm.metronome);
        assert!(vm.automation_arm);
        assert_eq!(vm.groove_pct, 28);
        assert_eq!(vm.comp_crossfade_ms, 24.0);
        assert!(vm.comp_hide_unused);
        assert!(vm.pr_scale_lock && vm.pr_ghost_notes);
        let vox = vm.tracks.iter().find(|t| t.id == audio_tid.0).unwrap();
        assert!(vox.folded && vox.auto_open);
        assert!(!vm.master_peaks.is_empty());
        assert_eq!(vm.comp_takes.len(), 2);
        assert!(!vm.comp_takes[0].peaks.is_empty());
        assert!(vm.comp_takes[1].solo && vm.comp_audition);

        // Select MIDI clip and verify chords populate via reproject_and_enrich
        vm.selected_track_id = midi_tid.0;
        vm.selected_clip_id = note_clip_id.0;
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.1);
        assert!(!vm.chords.is_empty());
        assert_eq!(vm.chords[0].name, "C");

        // Separated Browser categories return distinct lists and populate catalog targets
        let mut names_for = |cat: BrowserCategory| -> Vec<String> {
            vm.browser_category = cat;
            sync_from_studio(&mut studio, &mut vm, &mut sync, 0.2);
            if let Some(first) = vm.browser_items.first() {
                assert!(sync.browser_catalog_target(first.id).is_some());
            }
            vm.browser_items.iter().map(|i| i.name.clone()).collect()
        };
        let devices = names_for(BrowserCategory::Devices);
        let instruments = names_for(BrowserCategory::Instruments);
        let effects = names_for(BrowserCategory::Effects);
        let presets = names_for(BrowserCategory::Presets);
        let samples = names_for(BrowserCategory::Samples);
        let files = names_for(BrowserCategory::Files);

        assert!(devices.len() >= 14);
        assert!(!instruments.is_empty() && !effects.is_empty());
        assert_ne!(instruments, effects);
        assert_ne!(presets, devices);
        assert!(!presets.is_empty());
        assert_ne!(files, samples);
        assert!(samples.iter().any(|n| n == "lead_take"));
        assert!(files
            .iter()
            .any(|n| n == "lead_take.wav" || n == "project.purloom"));
    }
}
