use std::collections::BTreeMap;

use purloom_core::{Device, Project};
use purloom_engine::{
    DspProbeConsumer, DspProbePacket, DEFAULT_DSP_PROBE_CAPACITY, DSP_PROBE_SPECTRUM_BANDS,
};
use purloom_features::dialogs_settings::{CurrentOutputVm, OutputStateVm};
use purloom_features::{StudioViewModel, TrackKindVm};

use crate::playback::PlaybackState;
use crate::studio::{RecordingActivity, Studio, TrackMeterSnapshot};

use super::devices::{apply_track_pdc_labels, frames_to_ms, refresh_pdc_summary};
use super::V2SyncState;

pub(super) const METER_FLOOR_DB: f32 = -60.0;
pub(super) const SPECTRUM_FLOOR_DB: f32 = -96.0;
const METER_MAX_DB: f32 = 24.0;
const METER_FALL_DB_PER_SECOND: f32 = 24.0;
const SILENT_PEAK: f32 = 1.0e-6;
const MAX_PROBE_PACKETS_PER_SYNC: usize = DEFAULT_DSP_PROBE_CAPACITY * 2;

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

#[allow(dead_code)]
pub(crate) fn spectrum_db_to_norm(db: f32) -> f32 {
    if !db.is_finite() || db <= SPECTRUM_FLOOR_DB {
        0.0
    } else {
        ((db - SPECTRUM_FLOOR_DB) / -SPECTRUM_FLOOR_DB).clamp(0.0, 1.0)
    }
}

#[allow(dead_code)]
pub(crate) fn resample_spectrum_32_to_n(
    bins_db: &[f32; DSP_PROBE_SPECTRUM_BANDS],
    out_len: usize,
) -> Vec<f32> {
    if out_len == 0 {
        return Vec::new();
    }
    if out_len == DSP_PROBE_SPECTRUM_BANDS {
        return bins_db.iter().map(|&db| spectrum_db_to_norm(db)).collect();
    }
    let mut out = Vec::with_capacity(out_len);
    let src_last = (DSP_PROBE_SPECTRUM_BANDS - 1) as f32;
    let dst_last = (out_len.saturating_sub(1)).max(1) as f32;
    for i in 0..out_len {
        let pos = (i as f32 / dst_last) * src_last;
        let i0 = (pos.floor() as usize).min(DSP_PROBE_SPECTRUM_BANDS - 1);
        let i1 = (i0 + 1).min(DSP_PROBE_SPECTRUM_BANDS - 1);
        let frac = pos - i0 as f32;
        let db0 = bins_db[i0];
        let db1 = bins_db[i1];
        let interp = db0 + (db1 - db0) * frac;
        out.push(spectrum_db_to_norm(interp));
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GrSource {
    device_id: u64,
    leaf_id: u64,
    rack_revision: u64,
    skip_through: u64,
    awaiting_graph: bool,
}

impl GrSource {
    fn accepts(&self, sequence: u64, device_id: Option<u64>) -> bool {
        !self.awaiting_graph && sequence > self.skip_through && device_id == Some(self.device_id)
    }
}

fn compressor_leaf(device: &Device) -> Option<u64> {
    fn unique(device: &Device, found: &mut Option<u64>) -> bool {
        if !device.enabled {
            return true;
        }
        if let Some(inner) = device.inner.as_deref() {
            return inner.nodes.iter().all(|node| unique(node, found));
        }
        device.kind.as_str() != "purloom.compressor" || found.replace(device.id.0).is_none()
    }
    let mut found = None;
    if unique(device, &mut found) {
        found
    } else {
        None
    }
}

/// Real-time UI-side accumulator drained from [`DspProbeConsumer`] on the 60 Hz sync tick.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DspProbeTelemetry {
    pub master_pcm_peak: [f32; 2],
    pub master_rms: [f32; 2],
    pub master_rms_db: [f32; 2],
    pub master_spectrum_db: [f32; DSP_PROBE_SPECTRUM_BANDS],
    pub track_spectrum_db: BTreeMap<u64, [f32; DSP_PROBE_SPECTRUM_BANDS]>,
    gr_sources: BTreeMap<(u64, u16), GrSource>,
    gr_output: Option<(u64, u64)>,
    gr_awaiting: bool,
    pub compressor_gr: BTreeMap<(u64, u16), (f32, f32)>,
    pub modulator_values: BTreeMap<(u64, u16), f32>,
    pub has_rt_pcm: bool,
    pub has_rt_spectrum: bool,
    pub rt_clip_l: bool,
    pub rt_clip_r: bool,
    pub packets_drained: u64,
    pub dropped_packets: u64,
    pub last_sample_rate: u32,
    pub last_drain_time: Option<f64>,
}

impl Default for DspProbeTelemetry {
    fn default() -> Self {
        Self {
            master_pcm_peak: [0.0; 2],
            master_rms: [0.0; 2],
            master_rms_db: [METER_FLOOR_DB; 2],
            master_spectrum_db: [SPECTRUM_FLOOR_DB; DSP_PROBE_SPECTRUM_BANDS],
            track_spectrum_db: BTreeMap::new(),
            gr_sources: BTreeMap::new(),
            gr_output: None,
            gr_awaiting: false,
            compressor_gr: BTreeMap::new(),
            modulator_values: BTreeMap::new(),
            has_rt_pcm: false,
            has_rt_spectrum: false,
            rt_clip_l: false,
            rt_clip_r: false,
            packets_drained: 0,
            dropped_packets: 0,
            last_sample_rate: 48_000,
            last_drain_time: None,
        }
    }
}

#[allow(dead_code)]
impl DspProbeTelemetry {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn clear_clips(&mut self) {
        self.rt_clip_l = false;
        self.rt_clip_r = false;
    }

    pub fn master_spectrum_norm(&self, out_bins: usize) -> Vec<f32> {
        resample_spectrum_32_to_n(&self.master_spectrum_db, out_bins)
    }

    pub fn track_spectrum_norm(&self, track_id: u64, out_bins: usize) -> Vec<f32> {
        let bins = self
            .track_spectrum_db
            .get(&track_id)
            .unwrap_or(&self.master_spectrum_db);
        resample_spectrum_32_to_n(bins, out_bins)
    }

    /// A changed slot can have old samples queued across several UI ticks.
    /// Preserve each unchanged source's own FIFO boundary, not a frame timeout.
    pub(super) fn sync_gr_sources(
        &mut self,
        project: &Project,
        queued: usize,
        graph: crate::DspProbeGraph,
        slot_revision: impl Fn(u64, u16) -> u64,
    ) {
        let mut sources = BTreeMap::new();
        let boundary = self.packets_drained.saturating_add(queued as u64);
        for track in project.tracks() {
            for (i, device) in track.devices.iter().enumerate() {
                let (Ok(slot), Some(leaf_id)) = (u16::try_from(i), compressor_leaf(device)) else {
                    continue;
                };
                let key = (track.id.0, slot);
                let device_id = device.id.0;
                let rack_revision = slot_revision(key.0, key.1);
                let carried = self.gr_sources.get(&key).filter(|src| {
                    src.device_id == device_id
                        && src.leaf_id == leaf_id
                        && src.rack_revision == rack_revision
                });
                let source = carried.copied().unwrap_or(GrSource {
                    device_id,
                    leaf_id,
                    rack_revision,
                    skip_through: boundary,
                    awaiting_graph: graph != crate::DspProbeGraph::Untracked,
                });
                sources.insert(key, source);
            }
        }
        self.compressor_gr.retain(|key, _| {
            sources
                .get(key)
                .is_some_and(|src| self.gr_sources.get(key) == Some(src))
        });
        self.gr_awaiting = sources.values().any(|source| source.awaiting_graph);
        self.gr_sources = sources;
    }

    pub(super) fn other_gr_output(&self, graph: crate::DspProbeGraph) -> bool {
        matches!(graph, crate::DspProbeGraph::Applied { session, stream, .. }
            if self.gr_output != Some((session, stream)))
    }

    pub(super) fn sync_gr_graph(
        &mut self,
        graph: crate::DspProbeGraph,
        consumer: &DspProbeConsumer,
    ) {
        let crate::DspProbeGraph::Applied {
            session, stream, ..
        } = graph
        else {
            return;
        };
        let new_output = self.gr_output.replace((session, stream)) != Some((session, stream));
        if new_output {
            self.compressor_gr.clear();
        }
        if self.gr_awaiting || new_output {
            // The callback publishes its old samples before returning the retired graph.
            // Only the FIFO prefix observed after that return can include all of them.
            let through = self.packets_drained.saturating_add(consumer.len() as u64);
            for source in self.gr_sources.values_mut() {
                if source.awaiting_graph || new_output {
                    source.skip_through = source.skip_through.max(through);
                    source.awaiting_graph = false;
                }
            }
            self.gr_awaiting = false;
        }
    }

    pub(super) fn gr_for_device(&self, track_id: u64, index: usize, device_id: u64) -> Option<f32> {
        let slot = u16::try_from(index).ok()?;
        let source = self.gr_sources.get(&(track_id, slot))?;
        if source.device_id != device_id {
            return None;
        }
        self.device_gr_db(track_id, slot)
    }

    pub fn device_gr_db(&self, track_id: u64, device_idx: u16) -> Option<f32> {
        self.compressor_gr
            .get(&(track_id, device_idx))
            .map(|&(gr_db, _)| gr_db)
    }

    pub fn device_input_db(&self, track_id: u64, device_idx: u16) -> Option<f32> {
        self.compressor_gr
            .get(&(track_id, device_idx))
            .map(|&(_, input_db)| input_db)
    }

    pub fn modulator_value(&self, track_id: u64, slot_idx: u16) -> Option<f32> {
        self.modulator_values.get(&(track_id, slot_idx)).copied()
    }
}

fn decay_spectrum_bands(bands: &mut [f32; DSP_PROBE_SPECTRUM_BANDS], fall: f32) {
    if fall <= 0.0 {
        return;
    }
    for bin in bands.iter_mut() {
        *bin = (*bin - fall).max(SPECTRUM_FLOOR_DB);
    }
}

fn merge_spectrum_frame(
    dst: &mut [f32; DSP_PROBE_SPECTRUM_BANDS],
    incoming: &[f32; DSP_PROBE_SPECTRUM_BANDS],
) {
    for (cur, &val) in dst.iter_mut().zip(incoming.iter()) {
        if val.is_finite() {
            let clamped = val.clamp(-120.0, 12.0);
            *cur = (*cur).max(clamped).max(SPECTRUM_FLOOR_DB);
        }
    }
}

/// Non-blocking 60 Hz drain of `DspProbeConsumer` (`rtrb` SPSC from the audio thread).
///
/// Feeds real RT stereo PCM frames into `Studio::analyze_master_stereo_block` (ITU-R BS.1770-4
/// integrated/short-term/momentary LUFS, 4x True Peak, and >0 dBFS clip latches), updates the
/// 32-band log-spaced spectrum, compressor gain reduction, and live modulator values, then syncs
/// `StudioViewModel`.
#[allow(dead_code)]
pub(crate) fn drain_dsp_probe_consumer(
    probe: &mut DspProbeTelemetry,
    consumer: &mut DspProbeConsumer,
    studio: &mut Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    now_s: f64,
) -> usize {
    let dt = probe
        .last_drain_time
        .map_or(0.0, |prev| (now_s - prev).clamp(0.0, 0.5) as f32);
    probe.last_drain_time = Some(now_s);
    let fall = METER_FALL_DB_PER_SECOND * dt;

    decay_spectrum_bands(&mut probe.master_spectrum_db, fall);
    for bands in probe.track_spectrum_db.values_mut() {
        decay_spectrum_bands(bands, fall);
    }
    if fall > 0.0 {
        for (gr_db, input_db) in probe.compressor_gr.values_mut() {
            *gr_db = (*gr_db + fall).min(0.0);
            *input_db = (*input_db - fall).max(METER_FLOOR_DB);
        }
    }

    let mut pcm_interleaved: Vec<f32> = Vec::new();
    let mut pcm_sample_rate = probe.last_sample_rate.max(8_000);
    let mut batch_peak = [0.0_f32; 2];
    let mut batch_sq = [0.0_f64; 2];
    let mut batch_frames = 0_usize;
    let mut batch_clip = [false; 2];

    let mut ordinal = probe.packets_drained;
    let mut visit = |packet, sequence: u64, device_id: Option<u64>| match packet {
        DspProbePacket::MasterPcmChunk {
            frames,
            len,
            sample_rate,
        } => {
            let sr = sample_rate.max(8_000);
            if !pcm_interleaved.is_empty() && sr != pcm_sample_rate {
                studio.analyze_master_stereo_block(&pcm_interleaved, pcm_sample_rate);
                pcm_interleaved.clear();
            }
            pcm_sample_rate = sr;
            let count = usize::from(len).min(frames.len());
            pcm_interleaved.reserve(count * 2);
            for &[raw_l, raw_r] in &frames[..count] {
                let l = if raw_l.is_finite() {
                    raw_l
                } else {
                    batch_clip[0] = true;
                    0.0
                };
                let r = if raw_r.is_finite() {
                    raw_r
                } else {
                    batch_clip[1] = true;
                    0.0
                };
                let al = l.abs();
                let ar = r.abs();
                if al >= 1.0 {
                    batch_clip[0] = true;
                }
                if ar >= 1.0 {
                    batch_clip[1] = true;
                }
                if al > batch_peak[0] {
                    batch_peak[0] = al;
                }
                if ar > batch_peak[1] {
                    batch_peak[1] = ar;
                }
                batch_sq[0] += f64::from(l) * f64::from(l);
                batch_sq[1] += f64::from(r) * f64::from(r);
                batch_frames += 1;
                pcm_interleaved.push(l);
                pcm_interleaved.push(r);
            }
        }
        DspProbePacket::EqSpectrumFrame { track_id, bands_db } => {
            if track_id == 0 {
                merge_spectrum_frame(&mut probe.master_spectrum_db, &bands_db);
            } else {
                let entry = probe
                    .track_spectrum_db
                    .entry(track_id)
                    .or_insert([SPECTRUM_FLOOR_DB; DSP_PROBE_SPECTRUM_BANDS]);
                merge_spectrum_frame(entry, &bands_db);
            }
            probe.has_rt_spectrum = true;
        }
        DspProbePacket::CompressorGrSample {
            track_id,
            device_idx,
            gr_db,
            input_db,
        } => {
            let Some(source) = probe.gr_sources.get(&(track_id, device_idx)) else {
                return;
            };
            if !source.accepts(sequence, device_id) || !gr_db.is_finite() {
                return;
            }
            let clean_gr = (-gr_db.abs()).clamp(-48.0, 0.0);
            let clean_in = if input_db.is_finite() {
                input_db.clamp(-120.0, METER_MAX_DB)
            } else {
                METER_FLOOR_DB
            };
            let entry = probe
                .compressor_gr
                .entry((track_id, device_idx))
                .or_insert((0.0, METER_FLOOR_DB));
            entry.0 = entry.0.min(clean_gr);
            entry.1 = entry.1.max(clean_in);
        }
        DspProbePacket::ModulatorProbeSample {
            track_id,
            slot_idx,
            value,
        } => {
            if value.is_finite() {
                probe
                    .modulator_values
                    .insert((track_id, slot_idx), value.clamp(-1.0, 1.0));
            }
        }
    };
    let drained = consumer.drain_with_device(MAX_PROBE_PACKETS_PER_SYNC, |packet, device_id| {
        ordinal = ordinal.saturating_add(1);
        visit(packet, ordinal, device_id);
    });

    if !pcm_interleaved.is_empty() {
        studio.analyze_master_stereo_block(&pcm_interleaved, pcm_sample_rate);
        probe.has_rt_pcm = true;
        probe.last_sample_rate = pcm_sample_rate;
        probe.master_pcm_peak = batch_peak;
        let inv = 1.0 / (batch_frames.max(1) as f64);
        let rms_l = (batch_sq[0] * inv).sqrt() as f32;
        let rms_r = (batch_sq[1] * inv).sqrt() as f32;
        probe.master_rms = [rms_l, rms_r];
        probe.master_rms_db = [peak_to_db(rms_l), peak_to_db(rms_r)];
        if batch_clip[0] {
            probe.rt_clip_l = true;
        }
        if batch_clip[1] {
            probe.rt_clip_r = true;
        }
    } else if fall > 0.0 {
        for rms in &mut probe.master_rms {
            *rms *= 10.0_f32.powf(-fall / 20.0);
            if *rms < SILENT_PEAK {
                *rms = 0.0;
            }
        }
        probe.master_rms_db = [
            peak_to_db(probe.master_rms[0]),
            peak_to_db(probe.master_rms[1]),
        ];
        probe.master_pcm_peak = [0.0; 2];
    }

    let snap = studio.master_meter();
    if snap.true_peak_dbtp_l >= 0.0 || snap.clip_l {
        probe.rt_clip_l = true;
    } else if !snap.clip_l && !batch_clip[0] && snap.peak_l == 0.0 {
        // Sync explicit clear_master_clip() from Studio
        probe.rt_clip_l = false;
    }
    if snap.true_peak_dbtp_r >= 0.0 || snap.clip_r {
        probe.rt_clip_r = true;
    } else if !snap.clip_r && !batch_clip[1] && snap.peak_r == 0.0 {
        probe.rt_clip_r = false;
    }

    probe.packets_drained = probe.packets_drained.saturating_add(drained as u64);
    probe.dropped_packets = consumer.dropped();

    sync_live_state_inner(studio, vm, sync, Some(probe), now_s);
    drained
}

pub(super) fn sync_live_state(
    studio: &mut Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    now_s: f64,
) {
    sync_live_state_inner(studio, vm, sync, None, now_s);
}

fn sync_live_state_inner(
    studio: &mut Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    rt_probe: Option<&DspProbeTelemetry>,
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
    vm.sync_transport_loop(studio.project(), studio.editor().loop_enabled());
    vm.recording = studio.recording_activity() != RecordingActivity::Idle;

    let flags = studio.studio_flags();
    vm.metronome = flags.metronome_enabled;
    vm.automation_arm = flags.automation_write_enabled;
    vm.groove_pct = flags.groove_pct;

    let dt_cpu = sync
        .last_cpu_time
        .map_or(0.0, |prev| (now_s - prev).clamp(0.0, 0.5) as f32);
    sync.last_cpu_time = Some(now_s);

    let live_rate = studio
        .audio()
        .and_then(|s| s.rate)
        .unwrap_or_else(|| studio.project().preferred_sample_rate())
        .max(1);
    let cur_plugin_latencies = studio.external_plugin_latencies();
    if studio.is_open()
        && (sync.pdc_sample_rate != live_rate || sync.last_plugin_latencies != cur_plugin_latencies)
    {
        refresh_pdc_summary(studio, sync);
        apply_track_pdc_labels(vm, sync);
    }
    let pdc_ms = sync.total_pdc_latency_ms();

    let is_audio_running = if let Some(status) = studio.audio() {
        if status.playing {
            sync.play_pending = false;
        }
        vm.playing = studio.play_requested() && (status.playing || sync.play_pending);
        vm.playhead_tick = studio.playhead_tick().0 as f64;
        let state = match status.state {
            PlaybackState::Unavailable => OutputStateVm::Offline,
            PlaybackState::Starting => OutputStateVm::Starting,
            PlaybackState::Running if !status.muted => OutputStateVm::Running,
            PlaybackState::Running | PlaybackState::Silent => OutputStateVm::Muted,
            PlaybackState::Rebuilding => OutputStateVm::Rebuilding,
            PlaybackState::Faulted | PlaybackState::Failed => OutputStateVm::Failed,
        };
        let running = status.state == PlaybackState::Running;
        let sample_rate = status.current_sample_rate();
        let buffer_frames = status.buffer_frames.filter(|&frames| running && frames > 0);
        let current = sample_rate.zip(buffer_frames);
        vm.settings.output = CurrentOutputVm {
            state,
            sample_rate,
            buffer_frames,
        };
        vm.buffer_frames = buffer_frames;
        vm.latency_ms = current.map_or(0.0, |(rate, frames)| {
            status.latency_ms.max(frames_to_ms(frames, rate) + pdc_ms)
        });

        let active_audio = status.buffer_frames.is_some()
            && matches!(
                status.state,
                PlaybackState::Running | PlaybackState::Starting | PlaybackState::Rebuilding
            );
        if current.is_none() {
            sync.smoothed_cpu_pct = 0.0;
        } else if status.max_callback_ns > 0 || status.cpu_pct > 0.0 {
            sync.smoothed_cpu_pct = if sync.smoothed_cpu_pct <= 0.0 {
                status.cpu_pct
            } else {
                sync.smoothed_cpu_pct * 0.6 + status.cpu_pct * 0.4
            };
        } else if dt_cpu > 0.0 {
            let decay = 0.85_f32.powf((dt_cpu / 0.1).clamp(0.0, 5.0));
            sync.smoothed_cpu_pct *= decay;
        }
        vm.cpu_pct = sync.smoothed_cpu_pct;

        vm.audio_summary.driver = if status.muted {
            "Null".to_owned()
        } else if current.is_some() {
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
        vm.audio_summary.buffer_size = buffer_frames.unwrap_or(0);
        vm.audio_summary.latency_ms = vm.latency_ms;
        vm.audio_summary.cpu_pct = vm.cpu_pct;
        vm.audio_summary.active = current.is_some();

        active_audio && status.playing
    } else {
        vm.playing = false;
        vm.playhead_tick = studio.playhead_tick().0 as f64;
        vm.settings.output = CurrentOutputVm::default();
        vm.buffer_frames = None;
        vm.latency_ms = 0.0;
        sync.smoothed_cpu_pct = 0.0;
        vm.cpu_pct = 0.0;

        vm.audio_summary.driver = "Offline".to_owned();
        vm.audio_summary.device_name = if sync.pdc_total_latency_frames > 0 {
            format!("Default Output · PDC {pdc_ms:.1} ms")
        } else {
            "Default Output".to_owned()
        };
        vm.audio_summary.sample_rate = live_rate;
        vm.audio_summary.buffer_size = 0;
        vm.audio_summary.latency_ms = 0.0;
        vm.audio_summary.cpu_pct = 0.0;
        vm.audio_summary.active = false;
        false
    };

    // Real BS.1770 loudness, 4x True Peak, and per-channel stereo clip/peak-hold meters.
    let master_snap = studio.master_meter();
    let rt_master_peaks = studio.take_peaks();
    let rt_probe_peaks = rt_probe
        .filter(|p| p.has_rt_pcm)
        .map_or([0.0, 0.0], |p| p.master_pcm_peak);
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
        master_snap
            .peak_l
            .max(rt_master_peaks[0])
            .max(rt_probe_peaks[0]),
        master_snap
            .peak_r
            .max(rt_master_peaks[1])
            .max(rt_probe_peaks[1]),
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

    let hold_l_raw = master_snap
        .peak_hold_l
        .max(rt_master_peaks[0])
        .max(rt_probe_peaks[0]);
    let hold_r_raw = master_snap
        .peak_hold_r
        .max(rt_master_peaks[1])
        .max(rt_probe_peaks[1]);
    vm.master_peak_hold_l = db_to_meter_norm(peak_to_db(hold_l_raw));
    vm.master_peak_hold_r = db_to_meter_norm(peak_to_db(hold_r_raw));

    let tp_clip_l = master_snap.true_peak_dbtp_l.is_finite() && master_snap.true_peak_dbtp_l >= 0.0;
    let tp_clip_r = master_snap.true_peak_dbtp_r.is_finite() && master_snap.true_peak_dbtp_r >= 0.0;
    let rt_clip_l = !rt_master_peaks[0].is_finite()
        || rt_master_peaks[0] >= 1.0
        || rt_probe.is_some_and(|p| p.rt_clip_l);
    let rt_clip_r = !rt_master_peaks[1].is_finite()
        || rt_master_peaks[1] >= 1.0
        || rt_probe.is_some_and(|p| p.rt_clip_r);
    vm.master_clip_l = master_snap.clip_l || tp_clip_l || rt_clip_l;
    vm.master_clip_r = master_snap.clip_r || tp_clip_r || rt_clip_r;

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
        let ph_l = tm.map_or(0.0, |m| m.peak_hold_l).max(raw[0]);
        let ph_r = tm.map_or(0.0, |m| m.peak_hold_r).max(raw[1]);
        tr.peak_hold_l = db_to_meter_norm(peak_to_db(ph_l));
        tr.peak_hold_r = db_to_meter_norm(peak_to_db(ph_r));
        let latched = sync.track_clip.entry(tr.id).or_insert([false; 2]);
        if !muted && (live_lr[0] >= 1.0 || !live_lr[0].is_finite()) {
            latched[0] = true;
        } else if !vm.master_clip_l && !tm.is_some_and(|m| m.clip_l) && master_snap.peak_l == 0.0 {
            latched[0] = false;
        }
        if !muted && (live_lr[1] >= 1.0 || !live_lr[1].is_finite()) {
            latched[1] = true;
        } else if !vm.master_clip_r && !tm.is_some_and(|m| m.clip_r) && master_snap.peak_r == 0.0 {
            latched[1] = false;
        }
        tr.clip_l = tm.is_some_and(|m| m.clip_l) || latched[0];
        tr.clip_r = tm.is_some_and(|m| m.clip_r) || latched[1];
        tr.peak_db = held[0].max(held[1]);
    }

    // Use Studio's 4x oversampled True Peak (dBTP) and ITU-R BS.1770-4 LUFS measurements.
    let has_rt_pcm = rt_probe.is_some_and(|p| p.has_rt_pcm);
    vm.true_peak_db =
        if master_snap.true_peak_dbtp.is_finite() && master_snap.true_peak_dbtp > METER_FLOOR_DB {
            master_snap
                .true_peak_dbtp
                .clamp(METER_FLOOR_DB, METER_MAX_DB)
        } else if is_audio_running
            || has_rt_pcm
            || raw_master[0] > SILENT_PEAK
            || raw_master[1] > SILENT_PEAK
        {
            master_l_db.max(master_r_db)
        } else {
            METER_FLOOR_DB
        };
    vm.momentary_lufs = sanitize_lufs(master_snap.momentary_lufs);
    vm.short_lufs = sanitize_lufs(master_snap.short_term_lufs);
    vm.master_lufs = sanitize_lufs(master_snap.integrated_lufs);
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use crate::playback::{PlaybackPort, PlaybackStatus};
    use crate::studio::Services;
    use purloom_core::{ChangeSet, LoopRange, Project, Tick};
    use purloom_features::dialogs_settings::OutputStateVm;
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;

    type State = (PlaybackState, Option<u32>, Option<u32>);
    struct Output(Rc<Cell<State>>);

    impl PlaybackPort for Output {
        fn play_from(&mut self, _: Tick) {}
        fn stop(&mut self) -> Tick {
            Tick::ZERO
        }
        fn seek(&mut self, _: Tick) {}
        fn set_loop(&mut self, _: Option<LoopRange>) {}
        fn project_changed(&mut self, _: &Project, _: &ChangeSet) {}
        fn poll(&mut self) {}
        fn status(&mut self) -> PlaybackStatus {
            let (state, rate, buffer_frames) = self.0.get();
            PlaybackStatus {
                state,
                rate,
                buffer_frames,
                muted: false,
                cpu_pct: 31.,
                latency_ms: 7.25,
                playing: false,
                position: Tick::ZERO,
                compiling: false,
                deadline_misses: 0,
                late_callbacks: 0,
                max_callback_ns: 1,
                notices: Vec::new(),
                banner: None,
            }
        }
        fn take_peaks(&mut self) -> [f32; 2] {
            [0.; 2]
        }
    }

    #[test]
    fn n3y_meter_clears_device_telemetry_on_waiting_failed_and_unloaded_output() {
        let mut studio = Studio::from_project(
            Project::with_preferred_sample_rate(88_200).unwrap(),
            BTreeMap::new(),
            PathBuf::from("unplugged-meter"),
            Services::headless(),
        );
        let mut vm = StudioViewModel::empty(None);
        let mut sync = V2SyncState::default();
        sync_live_state(&mut studio, &mut vm, &mut sync, 0.);
        assert_eq!(vm.settings.output.state, OutputStateVm::Offline);
        assert_eq!(vm.audio_summary.sample_rate, 88_200);
        assert_eq!(vm.audio_summary.buffer_size, 0);
        let true_rate = Some(44_100);
        let true_buf = Some(192);
        let state = Rc::new(Cell::new((PlaybackState::Starting, true_rate, true_buf)));
        studio.attach_playback(Box::new(Output(state.clone())));
        for (i, (driver, rate, buf, display)) in [
            (
                PlaybackState::Starting,
                true_rate,
                true_buf,
                OutputStateVm::Starting,
            ),
            (
                PlaybackState::Running,
                true_rate,
                true_buf,
                OutputStateVm::Running,
            ),
            (
                PlaybackState::Rebuilding,
                true_rate,
                true_buf,
                OutputStateVm::Rebuilding,
            ),
            (
                PlaybackState::Failed,
                true_rate,
                true_buf,
                OutputStateVm::Failed,
            ),
            (
                PlaybackState::Running,
                true_rate,
                None,
                OutputStateVm::Running,
            ),
            (
                PlaybackState::Running,
                true_rate,
                true_buf,
                OutputStateVm::Running,
            ),
            (
                PlaybackState::Unavailable,
                None,
                None,
                OutputStateVm::Offline,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            state.set((driver, rate, buf));
            let at = (i + 1) as f64 * 0.5;
            studio.poll(at);
            sync_live_state(&mut studio, &mut vm, &mut sync, at);
            assert_eq!(vm.settings.output.state, display);
            let open = driver == PlaybackState::Running;
            assert_eq!(vm.settings.output.sample_rate, rate.filter(|_| open));
            assert_eq!(vm.settings.output.buffer_frames, buf.filter(|_| open));
            let ready = open && rate.is_some() && buf.is_some();
            assert_eq!(vm.audio_summary.active, ready);
            if ready {
                assert_eq!(vm.buffer_frames, true_buf);
                assert_eq!(vm.audio_summary.sample_rate, 44_100);
                assert_eq!(vm.audio_summary.buffer_size, 192);
                assert_eq!(vm.latency_ms, 7.25);
                assert_eq!(vm.cpu_pct, 31.);
            } else {
                assert_eq!(vm.buffer_frames, None);
                assert_eq!(vm.audio_summary.buffer_size, 0);
                assert_eq!(vm.latency_ms, 0.);
                assert_eq!(vm.audio_summary.latency_ms, 0.);
                assert_eq!(vm.cpu_pct, 0.);
            }
        }
        assert_eq!(vm.audio_summary.sample_rate, 88_200);
        assert_eq!(sync.pdc_sample_rate, 88_200);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use purloom_core::Project;
    use purloom_engine::{
        DspProbePacket, DspProbeRing, Engine, EngineConfig, Instrument, PlanNote, PlanTrack,
        RenderPlan,
    };

    use super::*;
    use crate::studio::Services;

    #[test]
    fn gr_source_matches_zero_id_and_never_accepts_prior_queued_packets() {
        let src = GrSource {
            device_id: 0,
            leaf_id: 4,
            rack_revision: 0,
            skip_through: 17,
            awaiting_graph: false,
        };
        assert!(!src.accepts(17, Some(0)));
        assert!(!src.accepts(16, None));
        assert!(!src.accepts(19, Some(4)));
        assert!(src.accepts(18, Some(0)));
        assert!(!src.accepts(18, None));
    }

    #[test]
    fn ambiguous_nested_compressor_is_not_an_individual_meter() {
        use purloom_core::{Command, DeviceId, TrackId};
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("gr-source-ut"),
            Services::headless(),
        );
        let track = TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "Rack".to_owned(),
                })
                .changes
                .created[0],
        );
        assert!(
            studio
                .insert_factory_device("purloom.compressor", track, None)
                .changed
        );
        let mut rack = studio.project().track(track).unwrap().devices[0].clone();
        let leaf = compressor_leaf(&rack).unwrap();
        let mut nested = rack.clone();
        nested.id = DeviceId(100);
        for n in &mut nested.inner.as_mut().unwrap().nodes {
            n.id.0 += 100;
        }
        rack.inner.as_mut().unwrap().nodes.push(nested);
        assert_eq!(compressor_leaf(&rack), None);
        rack.inner
            .as_mut()
            .unwrap()
            .nodes
            .last_mut()
            .unwrap()
            .enabled = false;
        assert_eq!(compressor_leaf(&rack), Some(leaf));
        rack.enabled = false;
        assert_eq!(compressor_leaf(&rack), None);
    }

    #[test]
    fn dsp_probe_consumer_drain_drives_real_lufs_true_peak_spectrum_gr_and_modulators() {
        let track = PlanTrack {
            instrument: Instrument::Bell,
            gain: 0.75,
            pan: 0.0,
            notes: vec![PlanNote {
                start: 0,
                length: 48_000,
                pitch: 69,
                velocity: 0.95,
            }],
        };
        let plan = RenderPlan::new(vec![track]).unwrap();
        let (mut engine, mut processor) = Engine::new(EngineConfig::new(48_000), plan).unwrap();
        let (mut probe_tx, mut probe_rx) = DspProbeRing::new(256);
        // Push GR & modulator samples alongside RT audio stream
        assert!(probe_tx.push_compressor_gr_for(10, 1, Some(2), -6.25, -8.5));
        assert!(probe_tx.push_modulator(10, 0, 0.73));
        processor = processor.with_dsp_probe(probe_tx);

        engine.play().unwrap();
        let mut out = vec![0.0_f32; 2_048 * 2];
        for _ in 0..10 {
            processor.process(&mut out);
        }

        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("meter-dsp-probe-ut"),
            Services::headless(),
        );
        let mut vm = StudioViewModel::empty(None);
        let mut sync = V2SyncState::default();
        let mut probe_state = DspProbeTelemetry::default();
        probe_state.gr_sources.insert(
            (10, 1),
            GrSource {
                device_id: 2,
                leaf_id: 3,
                rack_revision: 0,
                skip_through: 0,
                awaiting_graph: false,
            },
        );

        let drained = drain_dsp_probe_consumer(
            &mut probe_state,
            &mut probe_rx,
            &mut studio,
            &mut vm,
            &mut sync,
            0.1,
        );
        assert!(drained > 0);
        assert!(probe_state.has_rt_pcm);
        assert!(probe_state.has_rt_spectrum);
        assert!(probe_state.master_rms[0] > 0.0);
        assert!(vm.momentary_lufs > METER_FLOOR_DB);
        assert!(vm.true_peak_db > METER_FLOOR_DB);
        assert!(!vm.master_clip_l && !vm.master_clip_r);

        let bins_24 = probe_state.master_spectrum_norm(24);
        assert_eq!(bins_24.len(), 24);
        assert!(bins_24.iter().any(|&v| v > 0.25));
        assert_eq!(probe_state.device_gr_db(10, 1), Some(-6.25));
        assert_eq!(probe_state.modulator_value(10, 0), Some(0.73));

        // Verify > 0.0 dBFS RT PCM chunk latches clip LED and clears cleanly
        let (mut clip_tx, mut clip_rx) = DspProbeRing::new(16);
        clip_tx.push_master_pcm(&[1.15, 0.2, 0.8, 0.2], 48_000);
        let _ = drain_dsp_probe_consumer(
            &mut probe_state,
            &mut clip_rx,
            &mut studio,
            &mut vm,
            &mut sync,
            0.2,
        );
        assert!(vm.master_clip_l);
        assert!(!vm.master_clip_r);

        studio.clear_master_clip();
        let _ = drain_dsp_probe_consumer(
            &mut probe_state,
            &mut clip_rx,
            &mut studio,
            &mut vm,
            &mut sync,
            0.3,
        );
        assert!(!vm.master_clip_l && !vm.master_clip_r);

        // Verify direct EqSpectrumFrame track routing
        let (mut spec_tx, mut spec_rx) = DspProbeRing::new(4);
        let mut bands = [SPECTRUM_FLOOR_DB; DSP_PROBE_SPECTRUM_BANDS];
        bands[16] = -3.0;
        assert!(spec_tx
            .try_push(DspProbePacket::EqSpectrumFrame {
                track_id: 42,
                bands_db: bands,
            })
            .is_ok());
        let _ = drain_dsp_probe_consumer(
            &mut probe_state,
            &mut spec_rx,
            &mut studio,
            &mut vm,
            &mut sync,
            0.4,
        );
        let tr_bins = probe_state.track_spectrum_norm(42, 32);
        assert!(tr_bins[16] > 0.9);
    }
}
