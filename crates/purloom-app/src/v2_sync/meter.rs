use std::collections::BTreeMap;

use purloom_features::{StudioViewModel, TrackKindVm};

use crate::playback::PlaybackState;
use crate::studio::{RecordingActivity, Studio, TrackMeterSnapshot};

use super::devices::refresh_pdc_summary;
use super::V2SyncState;

pub(super) const METER_FLOOR_DB: f32 = -60.0;
const METER_MAX_DB: f32 = 24.0;
const METER_FALL_DB_PER_SECOND: f32 = 24.0;
const SILENT_PEAK: f32 = 1.0e-6;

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

pub(super) fn sync_live_state(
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
