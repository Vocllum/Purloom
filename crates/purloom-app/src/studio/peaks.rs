use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use purloom_audio_io::WaveformPyramid;
use purloom_core::{AssetId, AssetStatus, ClipId, LaneId, Tick, TrackId, TrackKind};

use super::Studio;
use crate::waveforms::{AssetPeaks, PyramidRequest, PyramidState, PyramidWorker};

#[derive(Clone, Debug)]
pub(super) struct MasterPeakCache {
    pub(super) revision: u64,
    pub(super) start_tick: Tick,
    pub(super) end_tick: Tick,
    pub(super) columns: usize,
    pub(super) peaks: Vec<(f32, f32)>,
}

impl Studio {
    pub fn start_waveforms(&mut self) {
        self.snapshot_ready_peaks();
        let requests = self.waveform_requests();
        if self.waveforms_already_satisfied(&requests) {
            return;
        }
        let next_keys: BTreeMap<AssetId, (String, String)> = self
            .project
            .assets()
            .values()
            .filter(|a| self.statuses.get(&a.id) == Some(&AssetStatus::Ok))
            .map(|a| (a.id, (a.rel_path.clone(), a.content_hash.clone())))
            .collect();
        let uncached: Vec<PyramidRequest> = requests
            .into_iter()
            .filter(|req| !self.retained_peaks.contains_key(&req.asset))
            .collect();
        let retained: Vec<(AssetId, WaveformPyramid)> = self
            .retained_peaks
            .iter()
            .map(|(&id, (_, _, arc))| (id, (**arc).clone()))
            .collect();
        let worker = self.waveform_worker();
        worker.open(uncached);
        for (id, pyramid) in retained {
            worker.insert(id, pyramid);
        }
        self.opened_wave_keys = next_keys;
    }

    pub fn waveform_state(&self, asset: AssetId) -> Option<&PyramidState> {
        self.waves.as_ref()?.state(asset)
    }

    pub fn pending_waveforms(&self) -> usize {
        self.waves.as_ref().map_or(0, PyramidWorker::pending)
    }

    #[allow(dead_code)]
    pub(crate) fn start_waveforms_with(&mut self, wake: impl Fn() + Send + 'static) {
        self.snapshot_ready_peaks();
        let requests = self.waveform_requests();
        let next_keys: BTreeMap<AssetId, (String, String)> = self
            .project
            .assets()
            .values()
            .filter(|a| self.statuses.get(&a.id) == Some(&AssetStatus::Ok))
            .map(|a| (a.id, (a.rel_path.clone(), a.content_hash.clone())))
            .collect();
        let uncached: Vec<PyramidRequest> = requests
            .into_iter()
            .filter(|req| !self.retained_peaks.contains_key(&req.asset))
            .collect();
        let mut worker = PyramidWorker::start_with_wake(wake);
        worker.open(uncached);
        for (&id, (_, _, arc)) in &self.retained_peaks {
            worker.insert(id, (**arc).clone());
        }
        self.waves = Some(worker);
        self.opened_wave_keys = next_keys;
    }

    pub fn wait_waveforms(&mut self) {
        if let Some(worker) = self.waves.as_mut() {
            worker.wait();
        }
        self.snapshot_ready_peaks();
        self.master_peak_cache = None;
    }

    pub(crate) fn poll_waveforms(&mut self) {
        if let Some(worker) = self.waves.as_mut() {
            let had_pending = worker.pending() > 0;
            worker.poll();
            if had_pending && worker.pending() == 0 {
                self.master_peak_cache = None;
            }
        }
        self.snapshot_ready_peaks();
    }

    pub(super) fn sync_waveforms_incremental(&mut self) {
        if self.waves.is_none() {
            return;
        }
        self.snapshot_ready_peaks();
        let requests = self.waveform_requests();
        let needs_fetch = requests.iter().any(|req| {
            !self.retained_peaks.contains_key(&req.asset)
                && !matches!(self.waveform_state(req.asset), Some(PyramidState::Loading))
        });
        let has_stale = self.waves.as_ref().is_some_and(|w| {
            let ok_ids: BTreeSet<AssetId> = requests.iter().map(|r| r.asset).collect();
            self.retained_peaks.keys().any(|id| !ok_ids.contains(id))
                || ok_ids.iter().any(|id| w.state(*id).is_none())
        });
        if needs_fetch || has_stale {
            self.start_waveforms();
        }
    }

    pub(super) fn retain_peak(&mut self, asset_id: AssetId, pyramid: Arc<WaveformPyramid>) {
        if let Some(asset) = self.project.assets().get(&asset_id) {
            let key = (asset.rel_path.clone(), asset.content_hash.clone());
            self.opened_wave_keys.insert(asset_id, key.clone());
            self.retained_peaks
                .insert(asset_id, (key.0, key.1, pyramid));
            self.master_peak_cache = None;
        }
    }

    pub(super) fn waveform_worker(&mut self) -> &mut PyramidWorker {
        let wake = &self.exec.wake;
        self.waves.get_or_insert_with(|| {
            let wake = Arc::clone(wake);
            PyramidWorker::start_with_wake(move || wake())
        })
    }

    fn snapshot_ready_peaks(&mut self) {
        let ok_assets: BTreeMap<AssetId, (&str, &str)> = self
            .project
            .assets()
            .values()
            .filter(|a| self.statuses.get(&a.id) == Some(&AssetStatus::Ok))
            .map(|a| (a.id, (a.rel_path.as_str(), a.content_hash.as_str())))
            .collect();

        self.retained_peaks.retain(|id, (rel, hash, _)| {
            ok_assets
                .get(id)
                .is_some_and(|(r, h)| r == rel && h == hash)
        });

        let Some(worker) = self.waves.as_ref() else {
            return;
        };
        for (&id, &(rel, hash)) in &ok_assets {
            let matches_opened = self
                .opened_wave_keys
                .get(&id)
                .is_some_and(|(r, h)| r == rel && h == hash);
            if !matches_opened {
                continue;
            }
            if let Some(PyramidState::Ready(arc)) = worker.state(id) {
                self.retained_peaks
                    .insert(id, (rel.to_owned(), hash.to_owned(), Arc::clone(arc)));
            }
        }
    }

    fn waveforms_already_satisfied(&self, requests: &[PyramidRequest]) -> bool {
        let Some(worker) = self.waves.as_ref() else {
            return false;
        };
        if worker.pending() > 0 {
            return false;
        }
        if self.opened_wave_keys.len() != requests.len() {
            return false;
        }
        requests.iter().all(|req| {
            self.retained_peaks.contains_key(&req.asset)
                && self.opened_wave_keys.contains_key(&req.asset)
                && matches!(worker.state(req.asset), Some(PyramidState::Ready(_)))
        })
    }

    fn peak_for_asset(&self, asset: AssetId) -> Option<AssetPeaks> {
        if let Some(PyramidState::Ready(arc)) = self.waves.as_ref().and_then(|w| w.state(asset)) {
            return Some(AssetPeaks(Arc::clone(arc)));
        }
        self.retained_peaks
            .get(&asset)
            .map(|(_, _, arc)| AssetPeaks(Arc::clone(arc)))
    }

    fn waveform_requests(&self) -> Vec<PyramidRequest> {
        let folder = self.folder.as_deref().unwrap_or(Path::new(""));
        let assets = self.project.assets().values();
        assets
            .filter(|asset| self.statuses.get(&asset.id) == Some(&AssetStatus::Ok))
            .map(|asset| PyramidRequest {
                asset: asset.id,
                path: folder.join(&asset.rel_path),
            })
            .collect()
    }

    pub fn clip_peaks(&self, clip: ClipId, columns: usize) -> Vec<(f32, f32)> {
        if !self.is_open() || columns == 0 {
            return Vec::new();
        }
        let Some(clip_data) = self.project.clips().get(&clip) else {
            return Vec::new();
        };
        let Some(peaks) = self.peak_for_asset(clip_data.asset) else {
            return Vec::new();
        };
        let cols = columns.min(AssetPeaks::MAX_QUERY_COLUMNS);
        let from_frame = clip_data.source_offset;
        let to_frame = clip_data
            .source_offset
            .saturating_add(clip_data.source_frames);
        let mut out: Vec<(f32, f32)> = peaks
            .sample_columns(from_frame, to_frame, cols as f64)
            .into_iter()
            .map(|opt| opt.unwrap_or((0.0, 0.0)))
            .collect();
        if self.clip_mix_props(clip).reverse {
            out.reverse();
        }
        out
    }

    pub fn take_lane_peaks(&self, lane: LaneId, columns: usize) -> Vec<(f32, f32)> {
        if !self.is_open() || columns == 0 {
            return Vec::new();
        }
        let Some(clip_id) = self.take_lane_source_clip(lane) else {
            return Vec::new();
        };
        self.clip_peaks(clip_id, columns)
    }

    pub fn master_waveform_peaks(
        &mut self,
        start_tick: Tick,
        end_tick: Tick,
        columns: usize,
    ) -> Vec<(f32, f32)> {
        if !self.is_open() || columns == 0 || start_tick >= end_tick {
            return Vec::new();
        }
        let cols = columns.min(AssetPeaks::MAX_QUERY_COLUMNS);
        if let Some(cache) = &self.master_peak_cache {
            if cache.revision == self.revision
                && cache.start_tick == start_tick
                && cache.end_tick == end_tick
                && cache.columns == cols
            {
                return cache.peaks.clone();
            }
        }

        let tracks = self.project.tracks();
        let track_map: BTreeMap<TrackId, &purloom_core::Track> =
            tracks.iter().map(|t| (t.id, t)).collect();
        let master_gain = tracks
            .iter()
            .find(|t| t.kind == TrackKind::Master)
            .map_or(1.0_f32, |t| if t.mix.mute { 0.0 } else { t.mix.gain });
        let any_solo = tracks
            .iter()
            .any(|t| !matches!(t.kind, TrackKind::Master) && t.mix.solo && !t.mix.mute);

        let effective_track_gain = |track_id: TrackId| -> f32 {
            let Some(mut cur) = track_map.get(&track_id).copied() else {
                return 0.0;
            };
            if matches!(cur.kind, TrackKind::Master | TrackKind::Return) {
                return 0.0;
            }
            let mut gain = master_gain;
            let mut soloed = cur.mix.solo;
            let mut depth = 0;
            loop {
                if cur.mix.mute {
                    return 0.0;
                }
                if cur.mix.solo {
                    soloed = true;
                }
                gain *= cur.mix.gain;
                let Some(parent_id) = cur.parent_group else {
                    break;
                };
                depth += 1;
                if depth > 16 {
                    break;
                }
                let Some(parent) = track_map.get(&parent_id).copied() else {
                    break;
                };
                cur = parent;
            }
            if any_solo && !soloed {
                return 0.0;
            }
            gain
        };

        let mut out = vec![(0.0_f32, 0.0_f32); cols];
        let span = i128::from(end_tick.0) - i128::from(start_tick.0);
        let cols_i128 = cols as i128;

        for clip in self.project.clips().values() {
            let track_gain = effective_track_gain(clip.track);
            if track_gain <= 0.0 {
                continue;
            }
            let Some(clip_end) = self.project.clip_end(clip.id) else {
                continue;
            };
            if clip_end <= start_tick || clip.start >= end_tick {
                continue;
            }
            let Some(asset) = self.project.assets().get(&clip.asset) else {
                continue;
            };
            let Some(peaks) = self.peak_for_asset(clip.asset) else {
                continue;
            };
            let Ok(rate_map) = self.project.tempo_map().at_rate(asset.sample_rate) else {
                continue;
            };
            let mix = self.clip_mix_props(clip.id);
            let clip_gain = 10.0_f32.powf(mix.gain_db / 20.0);
            let total_gain = track_gain * clip_gain;
            if total_gain <= 0.0 {
                continue;
            }

            let clip_start_frame = rate_map.frame_at(clip.start);
            for (col, slot) in out.iter_mut().enumerate() {
                let col_i128 = col as i128;
                let c_start = Tick(
                    (i128::from(start_tick.0) + (span * col_i128) / cols_i128) as i64,
                );
                let c_end = Tick(
                    ((i128::from(start_tick.0) + (span * (col_i128 + 1)) / cols_i128) as i64)
                        .max(c_start.0 + 1),
                );
                let ov_start = c_start.max(clip.start);
                let ov_end = c_end.min(clip_end);
                if ov_start >= ov_end {
                    continue;
                }
                let f0 = clip.source_offset + (rate_map.frame_at(ov_start) - clip_start_frame);
                let f1 = clip.source_offset + (rate_map.frame_at(ov_end) - clip_start_frame);
                let (q0, q1) = if mix.reverse {
                    let clip_src_end = clip.source_offset + clip.source_frames;
                    let rel0 = f0 - clip.source_offset;
                    let rel1 = f1 - clip.source_offset;
                    (
                        (clip_src_end - rel1).max(0),
                        (clip_src_end - rel0).min(asset.frames),
                    )
                } else {
                    (f0.max(0), f1.min(asset.frames))
                };
                if let Some((pmin, pmax)) = peaks.query_range(q0, q1) {
                    slot.0 = (slot.0 + pmin * total_gain).clamp(-1.0, 1.0);
                    slot.1 = (slot.1 + pmax * total_gain).clamp(-1.0, 1.0);
                }
            }
        }

        self.master_peak_cache = Some(MasterPeakCache {
            revision: self.revision,
            start_tick,
            end_tick,
            columns: cols,
            peaks: out.clone(),
        });
        out
    }
}
