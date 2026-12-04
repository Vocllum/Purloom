use purloom_core::{ClipId, KeySignatureSpec, LaneId, Tick, TrackId, MAX_TIME};
use purloom_features::{ChordVm, ClipKindVm, ClipVm, CompTakeVm, StudioViewModel};
use purloom_ui_core::PPQ;

use crate::studio::Studio;
use crate::waveforms::PyramidState;

use super::V2SyncState;

/// Multi-resolution mipmap bin sizes (samples per `(min, max)` bin) used by [`ZoomPeakPyramid`].
pub(crate) const LOD_BIN_SIZES: [usize; 4] = [64, 256, 1024, 4096];

const MIN_CLIP_WAVEFORM_COLUMNS: usize = 64;
const MAX_CLIP_WAVEFORM_COLUMNS: usize = 4096;
const MIN_COMP_TAKE_PEAK_COLUMNS: usize = 256;
const MAX_COMP_TAKE_PEAK_COLUMNS: usize = 4096;
const MAX_FINEST_QUERY_COLUMNS: usize = 16_384;
const MASTER_WAVEFORM_COLUMNS: usize = 1024;
const DEFAULT_ARRANGER_TIMELINE_PX: f64 = 1280.0;
const DEFAULT_COMP_TIMELINE_PX: f64 = 1040.0;

/// Select the optimal [`LOD_BIN_SIZES`] level (`0..=3`) for a given horizontal zoom scale.
///
/// Chooses the coarsest level whose `bin_size <= samples_per_pixel` (clamped to `[0, 3]`) so
/// zoomed-in clips preserve fine transient/sample detail (`64` samples/bin) while zoomed-out clips
/// read from downsampled mipmap envelopes (`1024` / `4096` samples/bin) without aliasing.
pub(crate) fn select_lod(samples_per_pixel: f64) -> usize {
    if !samples_per_pixel.is_finite() || samples_per_pixel <= 0.0 {
        return 0;
    }
    if samples_per_pixel < LOD_BIN_SIZES[1] as f64 {
        0
    } else if samples_per_pixel < LOD_BIN_SIZES[2] as f64 {
        1
    } else if samples_per_pixel < LOD_BIN_SIZES[3] as f64 {
        2
    } else {
        3
    }
}

/// 4-level `(min, max)` peak mipmap pyramid corresponding to `[64, 256, 1024, 4096]` samples/bin.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ZoomPeakPyramid {
    levels: [Vec<(f32, f32)>; 4],
}

impl ZoomPeakPyramid {
    pub(crate) fn from_finest_peaks(level0: Vec<(f32, f32)>) -> Self {
        let level1 = downsample_peak_level(&level0, 4);
        let level2 = downsample_peak_level(&level1, 4);
        let level3 = downsample_peak_level(&level2, 4);
        Self {
            levels: [level0, level1, level2, level3],
        }
    }

    pub(crate) fn bin_size(level: usize) -> usize {
        LOD_BIN_SIZES[level.min(LOD_BIN_SIZES.len() - 1)]
    }

    pub(crate) fn level_peaks(&self, level: usize) -> &[(f32, f32)] {
        &self.levels[level.min(self.levels.len() - 1)]
    }

    pub(crate) fn query_for_viewport(
        &self,
        samples_per_pixel: f64,
        target_columns: usize,
    ) -> Vec<(f32, f32)> {
        let level = select_lod(samples_per_pixel);
        resample_peak_envelope(self.level_peaks(level), target_columns)
    }
}

fn downsample_peak_level(src: &[(f32, f32)], factor: usize) -> Vec<(f32, f32)> {
    if src.is_empty() || factor <= 1 {
        return src.to_vec();
    }
    src.chunks(factor)
        .map(|chunk| {
            let mut min_v = f32::INFINITY;
            let mut max_v = f32::NEG_INFINITY;
            for &(lo, hi) in chunk {
                min_v = min_v.min(lo);
                max_v = max_v.max(hi);
            }
            if min_v > max_v {
                (0.0, 0.0)
            } else {
                (min_v, max_v)
            }
        })
        .collect()
}

fn resample_peak_envelope(src: &[(f32, f32)], target_columns: usize) -> Vec<(f32, f32)> {
    if src.is_empty() || target_columns == 0 {
        return Vec::new();
    }
    if src.len() == target_columns {
        return src.to_vec();
    }
    if src.len() < target_columns {
        let mut out = Vec::with_capacity(target_columns);
        for col in 0..target_columns {
            let idx = (col * src.len()) / target_columns;
            out.push(src[idx.min(src.len() - 1)]);
        }
        return out;
    }

    let mut out = Vec::with_capacity(target_columns);
    for col in 0..target_columns {
        let start = (col * src.len()) / target_columns;
        let end = (((col + 1) * src.len()) / target_columns)
            .max(start + 1)
            .min(src.len());
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        for &(lo, hi) in &src[start..end] {
            min_v = min_v.min(lo);
            max_v = max_v.max(hi);
        }
        out.push(if min_v > max_v {
            (0.0, 0.0)
        } else {
            (min_v, max_v)
        });
    }
    out
}

fn timeline_px_per_tick(vm: &StudioViewModel, viewport_width_px: f64) -> f64 {
    let bar_ticks = vm.bar_ticks().max(1.0);
    let beat_ticks = vm.beat_ticks().max(1.0);
    let span_ticks = f64::from(vm.visible_bars.max(1)) * bar_ticks;
    let visible_beats = (span_ticks / beat_ticks).max(1.0);
    let px_per_beat = viewport_width_px.max(1.0) / visible_beats;
    px_per_beat / beat_ticks
}

#[derive(Clone, Copy, Debug)]
struct ViewportLodQuery {
    samples_per_pixel: f64,
    finest_cols: usize,
    lod_cols: usize,
    target_cols: usize,
}

fn compute_lod_query(
    source_frames: i64,
    length_ticks: f64,
    px_per_tick: f64,
    min_cols: usize,
    max_cols: usize,
) -> Option<ViewportLodQuery> {
    if source_frames <= 0 {
        return None;
    }
    let frames = source_frames as f64;
    let span_px = (length_ticks.max(1.0) * px_per_tick).max(1.0);
    let samples_per_pixel = (frames / span_px).max(1.0);
    let lod = select_lod(samples_per_pixel);
    let bin_size = ZoomPeakPyramid::bin_size(lod) as f64;
    let lod_cols = (frames / bin_size).ceil().max(1.0) as usize;
    let target_cols = lod_cols
        .max(span_px.ceil() as usize)
        .clamp(min_cols, max_cols);
    let finest_cols = (frames / ZoomPeakPyramid::bin_size(0) as f64)
        .ceil()
        .max(min_cols as f64) as usize;
    Some(ViewportLodQuery {
        samples_per_pixel,
        finest_cols,
        lod_cols: lod_cols.clamp(min_cols, max_cols),
        target_cols,
    })
}

fn clip_lod_query(
    studio: &Studio,
    vm: &StudioViewModel,
    clip_vm: &ClipVm,
) -> Option<ViewportLodQuery> {
    let clip = studio.project().clips().get(&ClipId(clip_vm.id))?;
    let px_per_tick = timeline_px_per_tick(vm, DEFAULT_ARRANGER_TIMELINE_PX);
    compute_lod_query(
        clip.source_frames,
        clip_vm.length_ticks,
        px_per_tick,
        MIN_CLIP_WAVEFORM_COLUMNS,
        MAX_CLIP_WAVEFORM_COLUMNS,
    )
}

fn take_lod_query(
    studio: &Studio,
    vm: &StudioViewModel,
    take: &CompTakeVm,
) -> Option<ViewportLodQuery> {
    let cid = take.source_clip_id?;
    let clip = studio.project().clips().get(&ClipId(cid))?;
    let clip_ticks = vm
        .clips
        .iter()
        .find(|c| c.id == cid)
        .map(|c| c.length_ticks)
        .unwrap_or_else(|| f64::from(vm.visible_bars.max(1)) * vm.bar_ticks().max(1.0));
    let px_per_tick = timeline_px_per_tick(vm, DEFAULT_COMP_TIMELINE_PX);
    compute_lod_query(
        clip.source_frames,
        clip_ticks,
        px_per_tick,
        MIN_COMP_TAKE_PEAK_COLUMNS,
        MAX_COMP_TAKE_PEAK_COLUMNS,
    )
}

pub(super) fn adaptive_clip_columns(
    studio: &Studio,
    vm: &StudioViewModel,
    clip_vm: &ClipVm,
) -> usize {
    clip_lod_query(studio, vm, clip_vm)
        .map(|q| q.target_cols)
        .unwrap_or(0)
}

pub(super) fn adaptive_take_columns(
    studio: &Studio,
    vm: &StudioViewModel,
    take: &CompTakeVm,
) -> usize {
    take_lod_query(studio, vm, take)
        .map(|q| q.target_cols)
        .unwrap_or(MIN_COMP_TAKE_PEAK_COLUMNS)
}

pub(super) fn ready_waveform_count(studio: &Studio) -> usize {
    studio
        .project()
        .assets()
        .keys()
        .filter(|&&aid| matches!(studio.waveform_state(aid), Some(PyramidState::Ready(_))))
        .count()
}

pub(super) fn needs_waveform_refresh(studio: &Studio, vm: &StudioViewModel) -> bool {
    let project = studio.project();
    let clip_needs = vm.clips.iter().any(|c| {
        if c.kind != ClipKindVm::Audio {
            return false;
        }
        let Some(clip) = project.clips().get(&ClipId(c.id)) else {
            return false;
        };
        if clip.source_frames <= 0
            || !studio
                .waveform_state(clip.asset)
                .is_some_and(|st| matches!(st, PyramidState::Ready(_)))
        {
            return false;
        }
        let target_cols = adaptive_clip_columns(studio, vm, c);
        target_cols > 0 && c.peaks.len() != target_cols
    });
    if clip_needs {
        return true;
    }
    vm.comp_takes.iter().any(|t| {
        let Some(cid) = t.source_clip_id else {
            return false;
        };
        let Some(clip) = project.clips().get(&ClipId(cid)) else {
            return false;
        };
        if clip.source_frames <= 0
            || !studio
                .waveform_state(clip.asset)
                .is_some_and(|st| matches!(st, PyramidState::Ready(_)))
        {
            return false;
        }
        let target_cols = adaptive_take_columns(studio, vm, t);
        t.peaks.len() != target_cols
    })
}

pub(super) fn sync_clip_peaks(studio: &Studio, vm: &mut StudioViewModel) {
    let queries: Vec<(usize, Option<ViewportLodQuery>)> = vm
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind == ClipKindVm::Audio)
        .map(|(idx, c)| (idx, clip_lod_query(studio, vm, c)))
        .collect();

    for (idx, query_opt) in queries {
        let clip_id = ClipId(vm.clips[idx].id);
        let peaks = match query_opt {
            Some(q) if q.finest_cols <= MAX_FINEST_QUERY_COLUMNS => {
                let finest = studio.clip_peaks(clip_id, q.finest_cols);
                if finest.is_empty() {
                    finest
                } else {
                    ZoomPeakPyramid::from_finest_peaks(finest)
                        .query_for_viewport(q.samples_per_pixel, q.target_cols)
                }
            }
            Some(q) => {
                let lod_peaks = studio.clip_peaks(clip_id, q.lod_cols.max(q.target_cols));
                resample_peak_envelope(&lod_peaks, q.target_cols)
            }
            None => studio.clip_peaks(clip_id, MIN_CLIP_WAVEFORM_COLUMNS),
        };
        if !peaks.is_empty() {
            vm.clips[idx].peaks = peaks;
        }
    }
}

pub(super) fn sync_comp_audition(studio: &Studio, vm: &mut StudioViewModel) {
    let audition_idx = studio.audition_take_lane(TrackId(vm.selected_track_id));
    vm.comp_audition = audition_idx.is_some();
    for (idx, take) in vm.comp_takes.iter_mut().enumerate() {
        take.solo = audition_idx == Some(idx);
    }
}

pub(super) fn sync_comp_takes(studio: &Studio, vm: &mut StudioViewModel) {
    sync_comp_audition(studio, vm);
    let queries: Vec<(usize, Option<ViewportLodQuery>)> = vm
        .comp_takes
        .iter()
        .enumerate()
        .map(|(idx, t)| (idx, take_lod_query(studio, vm, t)))
        .collect();

    for (idx, query_opt) in queries {
        let lane_id = LaneId(vm.comp_takes[idx].id);
        vm.comp_takes[idx].peaks = match query_opt {
            Some(q) if q.finest_cols <= MAX_FINEST_QUERY_COLUMNS => {
                let finest = studio.take_lane_peaks(lane_id, q.finest_cols);
                if finest.is_empty() {
                    finest
                } else {
                    ZoomPeakPyramid::from_finest_peaks(finest)
                        .query_for_viewport(q.samples_per_pixel, q.target_cols)
                }
            }
            Some(q) => {
                let lod_peaks = studio.take_lane_peaks(lane_id, q.lod_cols.max(q.target_cols));
                resample_peak_envelope(&lod_peaks, q.target_cols)
            }
            None => studio.take_lane_peaks(lane_id, MIN_COMP_TAKE_PEAK_COLUMNS),
        };
    }
}

pub(super) fn sync_comp_clip_props(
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

pub(super) fn master_peak_range(vm: &StudioViewModel) -> (Tick, Tick) {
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

pub(super) fn sync_master_waveform_peaks(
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

pub(super) fn sync_chords_and_pr_auto(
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

pub(super) fn sync_chords_and_pr_auto_in_place(studio: &Studio, vm: &mut StudioViewModel) {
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

#[cfg(test)]
impl ZoomPeakPyramid {
    fn from_pcm(samples: &[f32]) -> Self {
        let level0 = if samples.is_empty() {
            Vec::new()
        } else {
            samples
                .chunks(LOD_BIN_SIZES[0])
                .map(|chunk| {
                    let mut min_v = f32::INFINITY;
                    let mut max_v = f32::NEG_INFINITY;
                    for &s in chunk {
                        min_v = min_v.min(s);
                        max_v = max_v.max(s);
                    }
                    (min_v, max_v)
                })
                .collect()
        };
        Self::from_finest_peaks(level0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_lod_picks_expected_level_across_zoom_scales() {
        assert_eq!(select_lod(f64::NAN), 0);
        assert_eq!(select_lod(0.0), 0);
        assert_eq!(select_lod(32.0), 0);
        assert_eq!(select_lod(64.0), 0);
        assert_eq!(select_lod(255.9), 0);
        assert_eq!(select_lod(256.0), 1);
        assert_eq!(select_lod(1023.9), 1);
        assert_eq!(select_lod(1024.0), 2);
        assert_eq!(select_lod(4095.9), 2);
        assert_eq!(select_lod(4096.0), 3);
        assert_eq!(select_lod(24_000.0), 3);
    }

    #[test]
    fn zoom_peak_pyramid_preserves_transients_without_aliasing() {
        // 16,384 samples -> 256 / 64 / 16 / 4 mipmap bins across the 4 LODs.
        let mut pcm = vec![0.04_f32; 16_384];
        for (i, s) in pcm.iter_mut().enumerate() {
            if i % 2 == 1 {
                *s = -0.04;
            }
        }
        // Sharp isolated transient at sample 130..136 (falls inside level-0 bin 2).
        pcm[130] = 0.95;
        pcm[131] = -0.92;
        pcm[132] = 0.88;

        let pyramid = ZoomPeakPyramid::from_pcm(&pcm);
        assert_eq!(pyramid.level_peaks(0).len(), 256);
        assert_eq!(pyramid.level_peaks(1).len(), 64);
        assert_eq!(pyramid.level_peaks(2).len(), 16);
        assert_eq!(pyramid.level_peaks(3).len(), 4);

        // Finest LOD keeps the transient crisp in bin 2 without smearing into bin 1 or 3.
        assert!((pyramid.level_peaks(0)[2].1 - 0.95).abs() < 1e-4);
        assert!((pyramid.level_peaks(0)[2].0 - (-0.92)).abs() < 1e-4);
        assert!(pyramid.level_peaks(0)[1].1 < 0.1);
        assert!(pyramid.level_peaks(0)[3].1 < 0.1);

        // Coarsest LOD preserves exact envelope peak in bin 0 without aliasing away.
        assert!((pyramid.level_peaks(3)[0].1 - 0.95).abs() < 1e-4);
        assert!((pyramid.level_peaks(3)[0].0 - (-0.92)).abs() < 1e-4);

        let zoomed_out = pyramid.query_for_viewport(4096.0, 64);
        assert_eq!(zoomed_out.len(), 64);
        assert!(zoomed_out.iter().any(|&(_, hi)| hi > 0.9));

        let zoomed_in = pyramid.query_for_viewport(64.0, 256);
        assert_eq!(zoomed_in.len(), 256);
        assert!((zoomed_in[2].1 - 0.95).abs() < 1e-4);
        assert!(zoomed_in[1].1 < 0.1);
    }

    #[test]
    fn adaptive_columns_scale_with_zoom_and_meter() {
        let mut vm = StudioViewModel {
            bpm: 120.0,
            meter_num: 4,
            meter_den: 4,
            visible_bars: 64,
            ..StudioViewModel::default()
        };
        let frames_4_bars = 384_000_i64; // 8s @ 48 kHz
        let len_4_bars = 4.0 * vm.bar_ticks();

        let zoomed_out_px = timeline_px_per_tick(&vm, DEFAULT_ARRANGER_TIMELINE_PX);
        let q_out = compute_lod_query(
            frames_4_bars,
            len_4_bars,
            zoomed_out_px,
            MIN_CLIP_WAVEFORM_COLUMNS,
            MAX_CLIP_WAVEFORM_COLUMNS,
        )
        .expect("lod query");
        assert_eq!(select_lod(q_out.samples_per_pixel), 3);

        vm.visible_bars = 2;
        let zoomed_in_px = timeline_px_per_tick(&vm, DEFAULT_ARRANGER_TIMELINE_PX);
        let q_in = compute_lod_query(
            frames_4_bars,
            len_4_bars,
            zoomed_in_px,
            MIN_CLIP_WAVEFORM_COLUMNS,
            MAX_CLIP_WAVEFORM_COLUMNS,
        )
        .expect("lod query");
        assert_eq!(select_lod(q_in.samples_per_pixel), 0);
        assert!(q_in.target_cols > q_out.target_cols);
    }
}
