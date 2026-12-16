mod browser;
mod devices;
#[cfg(test)]
mod gr_lifecycle;
mod meter;
mod peaks;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use purloom_core::{Addr, ParamKey, ProjectStudioFlags, Tick, TrackId};
use purloom_features::{BrowserCategory, DeviceTelemetryVm, StudioViewModel};

use crate::studio::{BrowserId, CatalogEntryId, ParamPageSpec, Studio};

use meter::METER_FLOOR_DB;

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
    pdc_plugin_latency_frames: BTreeMap<u64, u32>,
    last_plugin_latencies: BTreeMap<u64, u32>,
    track_meter_db: BTreeMap<u64, [f32; 2]>,
    track_clip: BTreeMap<u64, [bool; 2]>,
    master_meter_db: [f32; 2],
    last_meter_time: Option<f64>,
    last_cpu_time: Option<f64>,
    pub(crate) dsp_probe_consumer: Option<purloom_engine::DspProbeConsumer>,
    pub(crate) dsp_probe_state: meter::DspProbeTelemetry,
}

impl fmt::Debug for V2SyncState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("V2SyncState")
            .field("last_revision", &self.last_revision)
            .field("last_generation", &self.last_generation)
            .field("pdc_total_latency_frames", &self.pdc_total_latency_frames)
            .field("has_dsp_probe", &self.dsp_probe_consumer.is_some())
            .finish()
    }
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
            pdc_plugin_latency_frames: BTreeMap::new(),
            last_plugin_latencies: BTreeMap::new(),
            track_meter_db: BTreeMap::new(),
            track_clip: BTreeMap::new(),
            master_meter_db: [METER_FLOOR_DB; 2],
            last_meter_time: None,
            last_cpu_time: None,
            dsp_probe_consumer: None,
            dsp_probe_state: meter::DspProbeTelemetry::default(),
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
        self.pdc_plugin_latency_frames.clear();
        self.last_plugin_latencies.clear();
        self.track_meter_db.clear();
        self.master_meter_db = [METER_FLOOR_DB; 2];
        self.last_meter_time = None;
        self.last_cpu_time = None;
        self.dsp_probe_state = meter::DspProbeTelemetry::default();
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
        devices::frames_to_ms(self.pdc_total_latency_frames, self.pdc_sample_rate)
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

    pub fn plugin_pdc_frames(&self, slot_id: u64) -> u32 {
        self.pdc_plugin_latency_frames
            .get(&slot_id)
            .copied()
            .unwrap_or(0)
    }
}

fn selected_browser_key(vm: &StudioViewModel) -> Option<&str> {
    vm.browser_items
        .iter()
        .find(|item| item.selected)
        .map(|item| item.entry_key.as_str())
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
        sync.pdc_plugin_latency_frames.clear();
        sync.last_plugin_latencies.clear();
        sync.track_meter_db.clear();
        sync.master_meter_db = [METER_FLOOR_DB; 2];
        sync.last_meter_time = None;
        sync.last_cpu_time = None;
        sync.dsp_probe_state = meter::DspProbeTelemetry::default();
    }

    let selected_note_ids: BTreeSet<u64> = vm
        .midi_notes
        .iter()
        .filter(|n| n.selected)
        .map(|n| n.id)
        .collect();

    if rev_changed || gen_changed || folder_changed {
        let title = cur_folder
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let mut next = StudioViewModel::from_project(studio.project(), title.as_deref());
        next.audio_edge_scope = (cur_gen, cur_rev);
        let flags = studio.studio_flags();

        preserve_ui_only_state(vm, &mut next, &flags, gen_changed);
        reconcile_selection(studio, vm, &mut next, gen_changed);
        next.reproject_selection(studio.project());

        // Preserve per-device active parameter page and expanded toggle across edits on the same project.
        if !gen_changed {
            for dev in &mut next.devices {
                if let Some(prev_dev) = vm.devices.iter().find(|d| d.id == dev.id) {
                    dev.active_param_page = prev_dev.active_param_page;
                    dev.show_all_params = prev_dev.show_all_params;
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

        devices::refresh_pdc_summary(studio, sync);
        devices::apply_track_pdc_labels(&mut next, sync);
        devices::enrich_devices(studio, &mut next, sync);
        peaks::sync_clip_peaks(studio, &mut next);
        peaks::sync_comp_takes(studio, &mut next);
        if next.view_mode != purloom_features::ViewMode::Comp {
            peaks::sync_comp_clip_props(studio, vm, &mut next, gen_changed);
        }
        sync.last_master_peak_range = None;
        peaks::sync_master_waveform_peaks(studio, &mut next, sync);
        peaks::sync_chords_and_pr_auto_in_place(studio, &mut next);
        let selected_key = if gen_changed {
            None
        } else {
            selected_browser_key(vm)
        };
        next.browser_items = browser::sync_browser_items(studio, &next, sync, selected_key);

        next.dock_scroll_x =
            if !gen_changed && next.selected_track_id == sync.last_selected_track_id {
                vm.dock_scroll_x
            } else {
                0.0
            };
        *vm = next;
        sync.last_revision = Some(cur_rev);
        sync.last_generation = Some(cur_gen);
        sync.last_folder = cur_folder;
        sync.last_selected_track_id = vm.selected_track_id;
        sync.last_selected_clip_id = vm.selected_clip_id;
        sync.last_browser_query = vm.browser_query.clone();
        sync.last_browser_category = vm.browser_category;
        sync.last_ready_waveform_count = peaks::ready_waveform_count(studio);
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
        peaks::sync_comp_audition(studio, vm);

        let ready_waves = peaks::ready_waveform_count(studio);
        if ready_waves != sync.last_ready_waveform_count
            || peaks::needs_waveform_refresh(studio, vm)
        {
            peaks::sync_clip_peaks(studio, vm);
            peaks::sync_comp_takes(studio, vm);
            sync.last_master_peak_range = None;
            peaks::sync_master_waveform_peaks(studio, vm, sync);
            sync.last_ready_waveform_count = ready_waves;
        } else if sync.last_master_peak_range != Some(peaks::master_peak_range(vm)) {
            peaks::sync_master_waveform_peaks(studio, vm, sync);
        }

        if vm.browser_query != sync.last_browser_query
            || vm.browser_category != sync.last_browser_category
        {
            vm.browser_items =
                browser::sync_browser_items(studio, vm, sync, selected_browser_key(vm));
            sync.last_browser_query = vm.browser_query.clone();
            sync.last_browser_category = vm.browser_category;
        }
    }

    if !studio.dsp_probe_attached() && sync.dsp_probe_consumer.take().is_some() {
        sync.dsp_probe_state = meter::DspProbeTelemetry::default();
    }
    let graph = studio.dsp_probe_graph();
    let mut attaching = sync.dsp_probe_consumer.is_none();
    if (attaching || sync.dsp_probe_state.other_gr_output(graph)) && studio.is_open() {
        if let Some(consumer) = studio.take_dsp_probe_consumer() {
            sync.dsp_probe_consumer = Some(consumer);
            sync.dsp_probe_state = meter::DspProbeTelemetry::default();
            attaching = true;
        }
    }
    if let Some(mut consumer) = sync.dsp_probe_consumer.take() {
        let mut probe_state = std::mem::take(&mut sync.dsp_probe_state);
        if attaching || gen_changed || rev_changed {
            let queued = if attaching { 0 } else { consumer.len() };
            probe_state.sync_gr_sources(studio.project(), queued, graph, |track, slot| {
                studio.dsp_probe_slot_revision(track, slot)
            });
        }
        probe_state.sync_gr_graph(graph, &consumer);
        meter::drain_dsp_probe_consumer(&mut probe_state, &mut consumer, studio, vm, sync, now_s);
        vm.master_rms_db = probe_state.master_rms_db;
        if probe_state.has_rt_spectrum {
            vm.master_spectrum_bins = probe_state.master_spectrum_db.to_vec();
        }
        sync.dsp_probe_state = probe_state;
        sync.dsp_probe_consumer = Some(consumer);
    } else {
        meter::sync_live_state(studio, vm, sync, now_s);
    }
    devices::sync_device_live_telemetry(studio, vm, sync, Some(&sync.dsp_probe_state));
    let collected =
        devices::collect_device_live_telemetry(vm, studio, sync, Some(&sync.dsp_probe_state));
    vm.device_telemetry = collected
        .into_iter()
        .map(|item| DeviceTelemetryVm {
            device_id: item.device_id,
            pdc_frames: item.pdc_frames,
            pdc_ms: item.pdc_ms,
            gr_db: item.gr_db,
            spectrum_db: item.spectrum_db.map(|s| s.to_vec()).unwrap_or_default(),
            mod_live_values: item.mod_live_params,
        })
        .collect();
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
    let prev_device_ui: BTreeMap<u64, (usize, bool)> = if same_track {
        vm.devices
            .iter()
            .map(|d| (d.id, (d.active_param_page, d.show_all_params)))
            .collect()
    } else {
        BTreeMap::new()
    };

    vm.reproject_selection(studio.project());
    if !same_track {
        vm.dock_scroll_x = 0.0;
    }
    for dev in &mut vm.devices {
        if let Some(&(page, show_all)) = prev_device_ui.get(&dev.id) {
            dev.active_param_page = page;
            dev.show_all_params = show_all;
        }
    }
    if !selected_note_ids.is_empty() {
        for n in &mut vm.midi_notes {
            n.selected = selected_note_ids.contains(&n.id);
        }
    }
    devices::enrich_devices(studio, vm, sync);
    peaks::sync_comp_takes(studio, vm);
    peaks::sync_chords_and_pr_auto_in_place(studio, vm);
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
    if gen_changed {
        let end = next
            .clips
            .iter()
            .map(|c| c.start_tick + c.length_ticks)
            .fold(0., f64::max);
        if end > 0.0 {
            next.visible_bars = ((end / next.bar_ticks()).ceil() as u32).clamp(8, 48);
        }
    } else {
        next.visible_bars = prev.visible_bars;
    }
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
    next.launcher.open = prev.launcher.open;
    next.launcher.width = prev.launcher.width;
    next.launcher.quantize = prev.launcher.quantize;
    next.settings = prev.settings.clone();
    next.crash_recovery = prev.crash_recovery.clone();
    next.clap_crash_banner = prev.clap_crash_banner.clone();
    if !gen_changed {
        next.selected_track_ids = prev.selected_track_ids.clone();
        next.selected_clip_ids = prev.selected_clip_ids.clone();
        next.selected_note_ids = prev.selected_note_ids.clone();
        next.multi_select.active_histogram = prev.multi_select.active_histogram;
        next.open_device_graph_id = prev.open_device_graph_id;
    }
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

    let first_clip_of_track = |next: &StudioViewModel| {
        if gen_changed || prev.selected_clip_id != 0 {
            next.clips
                .iter()
                .find(|c| c.track_id == next.selected_track_id)
                .map_or(0, |c| c.id)
        } else {
            0
        }
    };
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
            next.selected_clip_id = first_clip_of_track(next);
        }
    } else {
        next.selected_clip_id = first_clip_of_track(next);
    }

    if !gen_changed {
        next.selected_device_id = prev.selected_device_id;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::BufWriter;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    use purloom_audio_io::{
        atomic_write_stream_with, Dither, NoopWriteHook, OutputFormat, WavWriter,
    };
    use purloom_core::{AssetStatus, ClipId, Command, NewNote, Project};
    use purloom_devices::factory::TEMPLATES;
    use purloom_features::DeviceKindVm;

    use super::*;
    use crate::studio::{CompSettings, Services};

    pub(super) struct TestDir(pub(super) PathBuf);

    impl TestDir {
        pub(super) fn new(label: &str) -> Self {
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

    #[test]
    fn browser_rail_search_keeps_the_selected_device_not_its_row_number() {
        let dir = TestDir::new("browser-selection");
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            dir.0.clone(),
            Services::headless(),
        );
        let mut vm = StudioViewModel::empty(None);
        vm.browser_category = BrowserCategory::Devices;
        let mut sync = V2SyncState::default();
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);

        let effect = vm
            .browser_items
            .iter()
            .filter(|item| item.category == BrowserCategory::Effects)
            .nth(1)
            .unwrap()
            .clone();
        let target = sync.browser_catalog_target(effect.id).unwrap().clone();
        for item in &mut vm.browser_items {
            item.selected = item.id == effect.id;
        }

        for (query, filtered) in [("effects", true), ("", false)] {
            vm.browser_query = query.to_owned();
            sync_from_studio(&mut studio, &mut vm, &mut sync, 0.1);
            let mut selected = vm.browser_items.iter().filter(|item| item.selected);
            let active = selected.next().unwrap();
            assert!(selected.next().is_none());
            assert_eq!(active.entry_key, effect.entry_key);
            assert_eq!(active.id != effect.id, filtered);
            assert_eq!(sync.browser_catalog_target(active.id), Some(&target));
        }

        vm.browser_query = "instruments".to_owned();
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.2);
        assert!(vm.browser_items[0].selected);
        assert_eq!(vm.browser_items[0].category, BrowserCategory::Instruments);
        assert!(!vm.browser_items[1..].iter().any(|item| item.selected));
    }

    #[test]
    fn browser_rail_same_frame_app_inserts_only_the_searched_device() {
        use crate::v2_app::V2HeadlessApp;
        use purloom_features::{sidebar::ID_SEARCH, V2Action};
        use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton};

        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        app.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Devices)]);
        app.tick(1280, 720, 1.0, 0.016, &[], 0.0);
        let id = app
            .vm()
            .browser_items
            .iter()
            .find(|item| item.entry_key == "fx:purloom.chorus:1")
            .unwrap()
            .id;
        assert!(matches!(
            app.controller().sync.browser_catalog_target(id),
            Some(CatalogEntryId::FactoryDevice { kind, .. }) if kind == "purloom.chorus"
        ));
        let pos = app
            .workbench()
            .hit_stack()
            .get(ID_SEARCH)
            .unwrap()
            .rect
            .center();
        let click = [
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.1,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: 0.12,
            },
        ];
        app.tick(1280, 720, 1.0, 0.016, &click, 0.12);
        assert_eq!(app.workbench().focused_widget(), Some(ID_SEARCH));
        let burst = |query: &str| {
            query
                .chars()
                .map(Key::Char)
                .chain([Key::Enter])
                .map(|key| InputEvent::Key {
                    key,
                    mods: Modifiers::default(),
                })
                .collect::<Vec<_>>()
        };
        let before = app.vm().devices.len();
        let step = app.tick(1280, 720, 1.0, 0.016, &burst("Chorus"), 0.2);
        assert!(step
            .frame
            .actions
            .contains(&V2Action::TriggerBrowserItem(id)));
        assert_eq!(app.vm().devices.len(), before + 1);
        let added = app
            .studio()
            .project()
            .device(purloom_core::DeviceId(app.vm().selected_device_id))
            .unwrap();
        let origin = added.inner.as_deref().unwrap().origin.as_ref().unwrap();
        assert_eq!(origin.kind.as_str(), "purloom.chorus");
        let revision = app.studio().revision();
        let step = app.tick(1280, 720, 1.0, 0.016, &burst("!"), 0.3);
        assert!(app.vm().browser_items.is_empty());
        assert!(!step
            .frame
            .actions
            .iter()
            .any(|a| matches!(a, V2Action::TriggerBrowserItem(_))));
        assert_eq!(app.studio().revision(), revision);
    }
}
