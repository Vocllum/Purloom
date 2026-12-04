use std::collections::{BTreeMap, VecDeque};
use std::f64::consts::PI;

use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{Project, TrackId};
use purloom_devices::ModuleRegistry;
use purloom_engine::{compile_with_project_fades, prepare_assets, Engine, EngineConfig, Processor};

use super::Studio;

const PEAK_HOLD_SECONDS: f64 = 1.5;
const FALLOFF_DB_PER_SEC: f64 = 24.0;
const MIN_METER_DB: f32 = -120.0;
const MAX_MIRROR_FRAMES_PER_POLL: usize = 4_800;

const TP_PHASE_1: [f64; 12] = [
    -3.681_079_133_938_626_7e-4,
    3.320_996_980_370_745e-3,
    -1.318_244_534_237_773_7e-2,
    3.779_369_392_490_545_4e-2,
    -9.499_858_805_416_377e-2,
    2.841_229_020_854_302_3e-1,
    8.948_802_549_525_011e-1,
    -1.545_134_411_333_421_2e-1,
    6.019_885_832_592_64e-2,
    -2.293_953_442_136_178_3e-2,
    7.002_895_963_696_072e-3,
    -1.317_485_368_190_673_7e-3,
];

const TP_PHASE_2: [f64; 12] = [
    -1.051_095_409_191_401_4e-3,
    6.937_701_207_995_99e-3,
    -2.479_336_138_421_507_6e-2,
    6.764_520_217_004_412e-2,
    -1.700_562_254_517_955e-1,
    6.213_177_788_671_618e-1,
    6.213_177_788_671_618e-1,
    -1.700_562_254_517_955e-1,
    6.764_520_217_004_412e-2,
    -2.479_336_138_421_507_6e-2,
    6.937_701_207_995_99e-3,
    -1.051_095_409_191_401_4e-3,
];

const TP_PHASE_3: [f64; 12] = [
    -1.317_485_368_190_673_7e-3,
    7.002_895_963_696_072e-3,
    -2.293_953_442_136_178_3e-2,
    6.019_885_832_592_64e-2,
    -1.545_134_411_333_421_2e-1,
    8.948_802_549_525_011e-1,
    2.841_229_020_854_302_3e-1,
    -9.499_858_805_416_377e-2,
    3.779_369_392_490_545_4e-2,
    -1.318_244_534_237_773_7e-2,
    3.320_996_980_370_745e-3,
    -3.681_079_133_938_626_7e-4,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterMeterSnapshot {
    pub peak_l: f32,
    pub peak_r: f32,
    pub peak_hold_l: f32,
    pub peak_hold_r: f32,
    pub true_peak_dbtp_l: f32,
    pub true_peak_dbtp_r: f32,
    pub true_peak_dbtp: f32,
    pub momentary_lufs: f32,
    pub short_term_lufs: f32,
    pub integrated_lufs: f32,
    pub clip_l: bool,
    pub clip_r: bool,
}

impl Default for MasterMeterSnapshot {
    fn default() -> Self {
        Self {
            peak_l: 0.0,
            peak_r: 0.0,
            peak_hold_l: 0.0,
            peak_hold_r: 0.0,
            true_peak_dbtp_l: MIN_METER_DB,
            true_peak_dbtp_r: MIN_METER_DB,
            true_peak_dbtp: MIN_METER_DB,
            momentary_lufs: MIN_METER_DB,
            short_term_lufs: MIN_METER_DB,
            integrated_lufs: MIN_METER_DB,
            clip_l: false,
            clip_r: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackMeterSnapshot {
    pub track: TrackId,
    pub peak_l: f32,
    pub peak_r: f32,
    pub peak_hold_l: f32,
    pub peak_hold_r: f32,
    pub clip_l: bool,
    pub clip_r: bool,
}

#[derive(Clone, Copy, Debug)]
struct BiquadF64 {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl BiquadF64 {
    fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Clone, Debug)]
struct KWeightChannel {
    shelf: BiquadF64,
    highpass: BiquadF64,
}

impl KWeightChannel {
    fn for_sample_rate(sample_rate: u32) -> Self {
        let fs = f64::from(sample_rate.max(8_000));
        if sample_rate == 48_000 {
            Self {
                shelf: BiquadF64::new(
                    1.535_124_859_586_97,
                    -2.691_696_189_406_38,
                    1.198_392_810_852_85,
                    -1.690_659_293_182_41,
                    0.732_480_774_215_85,
                ),
                highpass: BiquadF64::new(
                    1.0,
                    -2.0,
                    1.0,
                    -1.990_047_454_833_98,
                    0.990_072_250_366_21,
                ),
            }
        } else {
            // Bilinear transform per ITU-R BS.1770-4
            let db = 3.999_843_853_973_347_f64;
            let f0_shelf = 1_681.974_450_955_533_f64;
            let q_shelf = 0.707_175_236_955_419_6_f64;
            let k = (PI * f0_shelf / fs).tan();
            let vh = 10.0_f64.powf(db / 20.0);
            let vb = vh.powf(0.499_666_774_154_541_6);
            let a0_s = 1.0 + k / q_shelf + k * k;
            let shelf = BiquadF64::new(
                (vh + vb * k / q_shelf + k * k) / a0_s,
                2.0 * (k * k - vh) / a0_s,
                (vh - vb * k / q_shelf + k * k) / a0_s,
                2.0 * (k * k - 1.0) / a0_s,
                (1.0 - k / q_shelf + k * k) / a0_s,
            );

            let f0_hp = 38.135_470_876_024_44_f64;
            let q_hp = 0.500_327_037_323_877_3_f64;
            let kh = (PI * f0_hp / fs).tan();
            let a0_h = 1.0 + kh / q_hp + kh * kh;
            let highpass = BiquadF64::new(
                1.0 / a0_h,
                -2.0 / a0_h,
                1.0 / a0_h,
                2.0 * (kh * kh - 1.0) / a0_h,
                (1.0 - kh / q_hp + kh * kh) / a0_h,
            );
            Self { shelf, highpass }
        }
    }

    fn reset(&mut self) {
        self.shelf.reset();
        self.highpass.reset();
    }

    #[inline]
    fn process(&mut self, sample: f64) -> f64 {
        let s1 = self.shelf.process(sample);
        self.highpass.process(s1)
    }
}

#[derive(Clone, Debug)]
struct TruePeakChannel {
    hist: [f32; 12],
    max_linear: f32,
}

impl Default for TruePeakChannel {
    fn default() -> Self {
        Self {
            hist: [0.0; 12],
            max_linear: 0.0,
        }
    }
}

impl TruePeakChannel {
    fn reset(&mut self) {
        self.hist = [0.0; 12];
        self.max_linear = 0.0;
    }

    fn clear_history(&mut self) {
        self.hist = [0.0; 12];
    }

    #[inline]
    fn push(&mut self, sample: f32) -> f32 {
        self.hist.copy_within(1..12, 0);
        self.hist[11] = sample;
        let mut peak = f64::from(self.hist[6].abs());
        let mut acc1 = 0.0;
        let mut acc2 = 0.0;
        let mut acc3 = 0.0;
        for k in 0..12 {
            let s = f64::from(self.hist[k]);
            acc1 += s * TP_PHASE_1[k];
            acc2 += s * TP_PHASE_2[k];
            acc3 += s * TP_PHASE_3[k];
        }
        peak = peak.max(acc1.abs()).max(acc2.abs()).max(acc3.abs());
        let peak_f32 = peak as f32;
        if peak_f32 > self.max_linear {
            self.max_linear = peak_f32;
        }
        peak_f32
    }
}

const HIST_MIN_LUFS: f64 = -70.0;
const HIST_STEP_LU: f64 = 0.1;
const HIST_BINS: usize = 900; // -70.0 to +20.0 LUFS at 0.1 LU resolution

#[derive(Clone, Debug)]
struct LoudnessMeter {
    sample_rate: u32,
    k_left: KWeightChannel,
    k_right: KWeightChannel,
    tp_left: TruePeakChannel,
    tp_right: TruePeakChannel,
    block_frames: usize,
    acc_frames: usize,
    acc_energy: f64,
    recent_100ms: VecDeque<f64>,
    int_hist_counts: Vec<u64>,
    int_hist_energy: Vec<f64>,
    momentary_lufs: f32,
    short_term_lufs: f32,
    integrated_lufs: f32,
}

impl LoudnessMeter {
    fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(8_000);
        let block_frames = (rate as usize / 10).max(1);
        Self {
            sample_rate: rate,
            k_left: KWeightChannel::for_sample_rate(rate),
            k_right: KWeightChannel::for_sample_rate(rate),
            tp_left: TruePeakChannel::default(),
            tp_right: TruePeakChannel::default(),
            block_frames,
            acc_frames: 0,
            acc_energy: 0.0,
            recent_100ms: VecDeque::with_capacity(32),
            int_hist_counts: vec![0; HIST_BINS],
            int_hist_energy: vec![0.0; HIST_BINS],
            momentary_lufs: MIN_METER_DB,
            short_term_lufs: MIN_METER_DB,
            integrated_lufs: MIN_METER_DB,
        }
    }

    fn set_sample_rate(&mut self, sample_rate: u32) {
        let rate = sample_rate.max(8_000);
        if rate == self.sample_rate {
            return;
        }
        *self = Self::new(rate);
    }

    fn reset_integrated(&mut self) {
        self.int_hist_counts.fill(0);
        self.int_hist_energy.fill(0.0);
        self.integrated_lufs = MIN_METER_DB;
    }

    fn reset_all(&mut self) {
        self.k_left.reset();
        self.k_right.reset();
        self.tp_left.reset();
        self.tp_right.reset();
        self.acc_frames = 0;
        self.acc_energy = 0.0;
        self.recent_100ms.clear();
        self.reset_integrated();
        self.momentary_lufs = MIN_METER_DB;
        self.short_term_lufs = MIN_METER_DB;
    }

    fn process_interleaved(&mut self, interleaved: &[f32]) -> (f32, f32, bool, bool) {
        let mut block_peak_l = 0.0_f32;
        let mut block_peak_r = 0.0_f32;
        let mut clip_l = false;
        let mut clip_r = false;

        for frame in interleaved.chunks_exact(2) {
            let l_raw = frame[0];
            let r_raw = frame[1];
            let l = if l_raw.is_finite() {
                l_raw
            } else {
                clip_l = true;
                0.0
            };
            let r = if r_raw.is_finite() {
                r_raw
            } else {
                clip_r = true;
                0.0
            };
            let abs_l = l.abs();
            let abs_r = r.abs();
            if abs_l >= 1.0 {
                clip_l = true;
            }
            if abs_r >= 1.0 {
                clip_r = true;
            }
            if abs_l > block_peak_l {
                block_peak_l = abs_l;
            }
            if abs_r > block_peak_r {
                block_peak_r = abs_r;
            }

            let tp_l = self.tp_left.push(l);
            let tp_r = self.tp_right.push(r);
            if tp_l >= 1.0 {
                clip_l = true;
            }
            if tp_r >= 1.0 {
                clip_r = true;
            }

            let kl = self.k_left.process(f64::from(l));
            let kr = self.k_right.process(f64::from(r));
            self.acc_energy += kl * kl + kr * kr;
            self.acc_frames += 1;

            if self.acc_frames >= self.block_frames {
                let block_mean = self.acc_energy / (self.acc_frames as f64);
                self.acc_energy = 0.0;
                self.acc_frames = 0;
                self.push_100ms_block(block_mean);
            }
        }

        (block_peak_l, block_peak_r, clip_l, clip_r)
    }

    fn push_100ms_block(&mut self, mean_energy: f64) {
        if self.recent_100ms.len() >= 30 {
            self.recent_100ms.pop_front();
        }
        self.recent_100ms.push_back(mean_energy);

        // 400 ms Momentary (last 4 x 100ms blocks)
        let m_count = self.recent_100ms.len().min(4);
        let m_energy: f64 =
            self.recent_100ms.iter().rev().take(m_count).sum::<f64>() / (m_count as f64);
        self.momentary_lufs = energy_to_lufs(m_energy);

        // 3.0 s Short-Term (up to 30 x 100ms blocks)
        let s_energy: f64 =
            self.recent_100ms.iter().sum::<f64>() / (self.recent_100ms.len() as f64);
        self.short_term_lufs = energy_to_lufs(s_energy);

        // Overlapping 400 ms block for Integrated LUFS dual gating
        if self.recent_100ms.len() >= 4 {
            let lufs_400 = f64::from(self.momentary_lufs);
            if lufs_400 > HIST_MIN_LUFS {
                let bin = (((lufs_400 - HIST_MIN_LUFS) / HIST_STEP_LU).floor() as isize)
                    .clamp(0, (HIST_BINS - 1) as isize) as usize;
                self.int_hist_counts[bin] += 1;
                self.int_hist_energy[bin] += m_energy;
                self.recompute_integrated();
            }
        }
    }

    fn recompute_integrated(&mut self) {
        let mut total_count = 0_u64;
        let mut total_energy = 0.0_f64;
        for i in 0..HIST_BINS {
            total_count += self.int_hist_counts[i];
            total_energy += self.int_hist_energy[i];
        }
        if total_count == 0 || total_energy <= 0.0 {
            self.integrated_lufs = MIN_METER_DB;
            return;
        }
        let abs_lufs = -0.691 + 10.0 * (total_energy / (total_count as f64)).log10();
        let rel_thresh = abs_lufs - 10.0;

        let mut rel_count = 0_u64;
        let mut rel_energy = 0.0_f64;
        for i in 0..HIST_BINS {
            let c = self.int_hist_counts[i];
            if c == 0 {
                continue;
            }
            let bin_center = HIST_MIN_LUFS + ((i as f64) + 0.5) * HIST_STEP_LU;
            if bin_center > rel_thresh {
                rel_count += c;
                rel_energy += self.int_hist_energy[i];
            }
        }
        if rel_count == 0 || rel_energy <= 0.0 {
            self.integrated_lufs = MIN_METER_DB;
        } else {
            self.integrated_lufs = ((-0.691 + 10.0 * (rel_energy / (rel_count as f64)).log10())
                as f32)
                .clamp(MIN_METER_DB, 20.0);
        }
    }
}

#[inline]
fn energy_to_lufs(energy: f64) -> f32 {
    if energy <= 1.0e-12 || !energy.is_finite() {
        MIN_METER_DB
    } else {
        ((-0.691 + 10.0 * energy.log10()) as f32).clamp(MIN_METER_DB, 20.0)
    }
}

#[inline]
fn linear_to_dbtp(linear: f32) -> f32 {
    if linear <= 1.0e-6 || !linear.is_finite() {
        MIN_METER_DB
    } else {
        (20.0 * linear.log10()).clamp(MIN_METER_DB, 24.0)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PeakBallistic {
    current: f32,
    hold: f32,
    hold_remaining: f64,
    clip: bool,
}

impl PeakBallistic {
    fn update(&mut self, instant: f32, dt: f64) {
        let v = if instant.is_finite() {
            instant.max(0.0)
        } else {
            self.clip = true;
            0.0
        };
        if v >= 1.0 {
            self.clip = true;
        }
        self.current = v;
        if v >= self.hold {
            self.hold = v;
            self.hold_remaining = PEAK_HOLD_SECONDS;
        } else if self.hold_remaining > 0.0 {
            self.hold_remaining = (self.hold_remaining - dt).max(0.0);
        } else if dt > 0.0 && self.hold > 0.0 {
            let decay = 10.0_f64.powf((-FALLOFF_DB_PER_SEC * dt) / 20.0) as f32;
            self.hold = (self.hold * decay).max(v);
            if self.hold < 1.0e-5 {
                self.hold = 0.0;
            }
        }
    }
}

struct MirrorPlayback {
    revision: u64,
    sample_rate: u32,
    loop_frames: Option<std::ops::Range<i64>>,
    processor: Processor,
    engine: Engine,
    last_position_frames: i64,
    was_playing: bool,
    scratch: Vec<f32>,
}

pub(super) struct MeterBank {
    loudness: LoudnessMeter,
    master_l: PeakBallistic,
    master_r: PeakBallistic,
    tracks: BTreeMap<TrackId, (PeakBallistic, PeakBallistic)>,
    last_poll_time: Option<f64>,
    mirror: Option<MirrorPlayback>,
    pub(super) rt_probe_attached: bool,
}

impl Default for MeterBank {
    fn default() -> Self {
        Self {
            loudness: LoudnessMeter::new(48_000),
            master_l: PeakBallistic::default(),
            master_r: PeakBallistic::default(),
            tracks: BTreeMap::new(),
            last_poll_time: None,
            mirror: None,
            rt_probe_attached: false,
        }
    }
}

impl MeterBank {
    pub(super) fn reset(&mut self) {
        self.loudness.reset_all();
        self.master_l = PeakBallistic::default();
        self.master_r = PeakBallistic::default();
        self.tracks.clear();
        self.last_poll_time = None;
        self.mirror = None;
        self.rt_probe_attached = false;
    }

    pub(super) fn invalidate_mirror(&mut self) {
        self.mirror = None;
    }

    pub(super) fn analyze_master_block(&mut self, interleaved: &[f32], sample_rate: u32, dt: f64) {
        self.loudness.set_sample_rate(sample_rate);
        let (peak_l, peak_r, clip_l, clip_r) = self.loudness.process_interleaved(interleaved);
        self.master_l.update(peak_l, dt);
        self.master_r.update(peak_r, dt);
        if clip_l {
            self.master_l.clip = true;
        }
        if clip_r {
            self.master_r.clip = true;
        }
    }

    pub(super) fn update_track_peaks(&mut self, track_peaks: &[(TrackId, [f32; 2])], dt: f64) {
        for &(track, [pl, pr]) in track_peaks {
            let entry = self.tracks.entry(track).or_default();
            entry.0.update(pl, dt);
            entry.1.update(pr, dt);
        }
    }

    pub(super) fn master_snapshot(&self) -> MasterMeterSnapshot {
        let tp_l = linear_to_dbtp(self.loudness.tp_left.max_linear);
        let tp_r = linear_to_dbtp(self.loudness.tp_right.max_linear);
        MasterMeterSnapshot {
            peak_l: self.master_l.current,
            peak_r: self.master_r.current,
            peak_hold_l: self.master_l.hold,
            peak_hold_r: self.master_r.hold,
            true_peak_dbtp_l: tp_l,
            true_peak_dbtp_r: tp_r,
            true_peak_dbtp: tp_l.max(tp_r),
            momentary_lufs: self.loudness.momentary_lufs,
            short_term_lufs: self.loudness.short_term_lufs,
            integrated_lufs: self.loudness.integrated_lufs,
            clip_l: self.master_l.clip,
            clip_r: self.master_r.clip,
        }
    }

    pub(super) fn track_snapshot(&self, track: TrackId) -> TrackMeterSnapshot {
        match self.tracks.get(&track) {
            Some((l, r)) => TrackMeterSnapshot {
                track,
                peak_l: l.current,
                peak_r: r.current,
                peak_hold_l: l.hold,
                peak_hold_r: r.hold,
                clip_l: l.clip,
                clip_r: r.clip,
            },
            None => TrackMeterSnapshot {
                track,
                peak_l: 0.0,
                peak_r: 0.0,
                peak_hold_l: 0.0,
                peak_hold_r: 0.0,
                clip_l: false,
                clip_r: false,
            },
        }
    }
}

impl Studio {
    pub fn master_meter(&self) -> MasterMeterSnapshot {
        self.meter_bank.master_snapshot()
    }

    pub fn track_meters(&self) -> Vec<TrackMeterSnapshot> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .tracks()
            .iter()
            .map(|track| self.meter_bank.track_snapshot(track.id))
            .collect()
    }

    pub fn track_meter(&self, track: TrackId) -> TrackMeterSnapshot {
        self.meter_bank.track_snapshot(track)
    }

    pub fn clear_track_clip(&mut self, track: TrackId) {
        if let Some((l, r)) = self.meter_bank.tracks.get_mut(&track) {
            l.clip = false;
            r.clip = false;
        }
    }

    pub(super) fn latch_master_clip(&mut self, left: bool, right: bool) {
        if left {
            self.meter_bank.master_l.clip = true;
        }
        if right {
            self.meter_bank.master_r.clip = true;
        }
    }

    pub fn clear_master_clip(&mut self) {
        self.meter_bank.master_l.clip = false;
        self.meter_bank.master_r.clip = false;
        self.meter_bank.master_l.current = 0.0;
        self.meter_bank.master_r.current = 0.0;
        self.meter_bank.loudness.tp_left.reset();
        self.meter_bank.loudness.tp_right.reset();
    }

    pub fn clear_all_clips(&mut self) {
        self.clear_master_clip();
        for (l, r) in self.meter_bank.tracks.values_mut() {
            l.clip = false;
            r.clip = false;
        }
    }

    pub fn reset_integrated_loudness(&mut self) {
        self.meter_bank.loudness.reset_integrated();
    }

    pub fn analyze_master_stereo_block(&mut self, interleaved: &[f32], sample_rate: u32) {
        let frames = interleaved.len() / 2;
        let dt = if frames > 0 && sample_rate > 0 {
            (frames as f64) / f64::from(sample_rate)
        } else {
            0.0
        };
        self.meter_bank
            .analyze_master_block(interleaved, sample_rate, dt);
    }

    pub(super) fn poll_meters(&mut self, now: f64) {
        let dt = match self.meter_bank.last_poll_time {
            Some(prev) => (now - prev).clamp(0.0, 0.25),
            None => 0.0,
        };
        self.meter_bank.last_poll_time = Some(now);

        if !self.is_open() {
            return;
        }

        let track_peaks = self.track_peaks();
        if !track_peaks.is_empty() {
            self.meter_bank.update_track_peaks(&track_peaks, dt);
        } else if dt > 0.0 {
            let zeros: Vec<(TrackId, [f32; 2])> = self
                .meter_bank
                .tracks
                .keys()
                .map(|&id| (id, [0.0, 0.0]))
                .collect();
            self.meter_bank.update_track_peaks(&zeros, dt);
        }

        let Some(status) = self.audio().cloned() else {
            return;
        };
        if !status.playing {
            if let Some(mirror) = self.meter_bank.mirror.as_mut() {
                mirror.was_playing = false;
            }
            self.meter_bank.loudness.tp_left.clear_history();
            self.meter_bank.loudness.tp_right.clear_history();
            if dt > 0.0 {
                self.meter_bank.master_l.update(0.0, dt);
                self.meter_bank.master_r.update(0.0, dt);
            }
            return;
        }
        if self.meter_bank.rt_probe_attached {
            self.meter_bank.mirror = None;
            return;
        }

        let sample_rate = status
            .rate
            .unwrap_or_else(|| self.project.preferred_sample_rate());
        let Ok(view) = self.project.tempo_map().at_rate(sample_rate) else {
            return;
        };
        let target_frame = view.frame_at(status.position).max(0);
        let loop_frames = self
            .editor
            .loop_enabled()
            .then(|| self.project.loop_range())
            .flatten()
            .and_then(|r| {
                let start = view.frame_at(r.start).max(0);
                let end = view.frame_at(r.end).max(0);
                (end > start).then_some(start..end)
            });
        let revision = self.revision;
        let folder = self.folder.as_deref();

        let needs_rebuild = match &self.meter_bank.mirror {
            Some(mirror) => mirror.revision != revision || mirror.sample_rate != sample_rate,
            None => true,
        };
        if needs_rebuild {
            self.meter_bank.loudness.tp_left.clear_history();
            self.meter_bank.loudness.tp_right.clear_history();
            self.meter_bank.mirror = build_mirror_processor(
                &self.project,
                folder,
                sample_rate,
                revision,
                target_frame,
                loop_frames.clone(),
            );
        } else if let Some(mirror) = self.meter_bank.mirror.as_mut() {
            if mirror.loop_frames != loop_frames {
                let _ = mirror.engine.set_loop(loop_frames.clone());
                mirror.processor.process(&mut []);
                mirror.loop_frames = loop_frames.clone();
            }
        }

        let max_frames = (sample_rate as usize / 4).max(MAX_MIRROR_FRAMES_PER_POLL);
        if let Some(mirror) = self.meter_bank.mirror.as_mut() {
            if !mirror.was_playing {
                self.meter_bank.loudness.tp_left.clear_history();
                self.meter_bank.loudness.tp_right.clear_history();
                let _ = mirror.engine.seek(target_frame);
                mirror.processor.process(&mut []);
                mirror.last_position_frames = target_frame;
                mirror.was_playing = true;
                if dt > 0.0 {
                    self.meter_bank.master_l.update(0.0, dt);
                    self.meter_bank.master_r.update(0.0, dt);
                }
                return;
            }
            let delta_frames = target_frame - mirror.last_position_frames;
            let wrapped_frames = loop_frames.as_ref().and_then(|lr| {
                if delta_frames < 0
                    && mirror.last_position_frames >= lr.start
                    && mirror.last_position_frames <= lr.end
                    && target_frame >= lr.start
                    && target_frame < lr.end
                {
                    let total = (lr.end - mirror.last_position_frames)
                        .saturating_add(target_frame - lr.start);
                    (total > 0 && total <= max_frames as i64).then_some(total as usize)
                } else {
                    None
                }
            });
            let (render_frames, next_position_frames) = if let Some(wrapped) = wrapped_frames {
                (wrapped, target_frame)
            } else if delta_frames < 0 || delta_frames > max_frames as i64 {
                self.meter_bank.loudness.tp_left.clear_history();
                self.meter_bank.loudness.tp_right.clear_history();
                let _ = mirror.engine.seek(target_frame);
                mirror.processor.process(&mut []);
                mirror.last_position_frames = target_frame;
                if dt > 0.0 {
                    self.meter_bank.master_l.update(0.0, dt);
                    self.meter_bank.master_r.update(0.0, dt);
                }
                return;
            } else {
                let render = (delta_frames as usize).min(max_frames);
                (
                    render,
                    mirror.last_position_frames.saturating_add(render as i64),
                )
            };
            if render_frames > 0 {
                mirror.scratch.resize(render_frames * 2, 0.0);
                mirror.processor.process(&mut mirror.scratch);
                mirror.last_position_frames = next_position_frames;
                let block = std::mem::take(&mut mirror.scratch);
                self.meter_bank
                    .analyze_master_block(&block, sample_rate, dt);
                if let Some(m) = self.meter_bank.mirror.as_mut() {
                    m.scratch = block;
                }
            }
        }
    }
}

fn build_mirror_processor(
    project: &Project,
    folder: Option<&std::path::Path>,
    sample_rate: u32,
    revision: u64,
    start_frame: i64,
    loop_frames: Option<std::ops::Range<i64>>,
) -> Option<MirrorPlayback> {
    let root = folder
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf();
    let mut store = AssetStore::new(root, DEFAULT_BUDGET_BYTES);
    let _ = prepare_assets(project, &mut store, sample_rate);
    let registry = ModuleRegistry::builtin();
    let compiled = compile_with_project_fades(project, &store, &registry, sample_rate).ok()?;
    let config = EngineConfig::new(sample_rate);
    let (mut engine, mut processor) = Engine::new(config, compiled.plan).ok()?;
    let _ = engine.seek(start_frame);
    let _ = engine.set_loop(loop_frames.clone());
    processor.process(&mut []);
    let _ = engine.play();
    processor.process(&mut []);
    let cap = (sample_rate as usize / 4).max(MAX_MIRROR_FRAMES_PER_POLL);
    Some(MirrorPlayback {
        revision,
        sample_rate,
        loop_frames,
        processor,
        engine,
        last_position_frames: start_frame,
        was_playing: true,
        scratch: Vec::with_capacity(cap * 2),
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use purloom_core::{ChangeSet, LoopRange, Project, Tick};

    use super::*;
    use crate::playback::{PlaybackPort, PlaybackState, PlaybackStatus};
    use crate::studio::Services;

    #[test]
    fn poll_meters_flushes_fir_history_on_stop_and_seek_while_preserving_max_true_peak() {
        #[derive(Clone)]
        struct MockState(Rc<RefCell<PlaybackStatus>>);
        struct MockPort(MockState);
        impl PlaybackPort for MockPort {
            fn play_from(&mut self, tick: Tick) {
                let mut s = self.0 .0.borrow_mut();
                s.playing = true;
                s.position = tick;
            }
            fn stop(&mut self) -> Tick {
                let mut s = self.0 .0.borrow_mut();
                s.playing = false;
                s.position
            }
            fn seek(&mut self, tick: Tick) {
                self.0 .0.borrow_mut().position = tick;
            }
            fn set_loop(&mut self, _range: Option<LoopRange>) {}
            fn project_changed(&mut self, _project: &Project, _changes: &ChangeSet) {}
            fn poll(&mut self) {}
            fn status(&mut self) -> PlaybackStatus {
                self.0 .0.borrow().clone()
            }
            fn take_peaks(&mut self) -> [f32; 2] {
                [0.0, 0.0]
            }
        }

        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            std::path::PathBuf::from("metering-ut-virtual"),
            Services::headless(),
        );
        let state = MockState(Rc::new(RefCell::new(PlaybackStatus {
            state: PlaybackState::Running,
            rate: Some(96_000),
            buffer_frames: Some(512),
            muted: true,
            cpu_pct: 0.0,
            latency_ms: 0.0,
            playing: true,
            position: Tick(0),
            compiling: false,
            deadline_misses: 0,
            late_callbacks: 0,
            max_callback_ns: 0,
            notices: Vec::new(),
            banner: None,
        })));
        studio.attach_playback(Box::new(MockPort(state.clone())));
        studio.poll(0.0);

        // Populate FIR delay line (>= 6 frames so samples reach the centered tap hist[6])
        let loud = [0.75_f32; 24];
        studio.analyze_master_stereo_block(&loud, 96_000);
        let saved_max_l = studio.meter_bank.loudness.tp_left.max_linear;
        assert!(
            saved_max_l > 0.7,
            "expected saved_max_l > 0.7, got {saved_max_l}"
        );
        assert!(studio
            .meter_bank
            .loudness
            .tp_left
            .hist
            .iter()
            .any(|&v| v != 0.0));

        // Stop -> poll_meters flushes FIR history while preserving max_linear
        state.0.borrow_mut().playing = false;
        studio.poll(0.1);
        assert_eq!(studio.meter_bank.loudness.tp_left.hist, [0.0; 12]);
        assert_eq!(studio.meter_bank.loudness.tp_right.hist, [0.0; 12]);
        assert_eq!(studio.meter_bank.loudness.tp_left.max_linear, saved_max_l);

        // Resume, refill FIR history, then jump far forward (>2s) -> seek flushes FIR history + preserves max_linear
        state.0.borrow_mut().playing = true;
        studio.poll(0.2);
        let mid = [0.6_f32; 24];
        studio.analyze_master_stereo_block(&mid, 96_000);
        assert!(studio
            .meter_bank
            .loudness
            .tp_left
            .hist
            .iter()
            .any(|&v| v != 0.0));
        state.0.borrow_mut().position = Tick(960 * 20);
        studio.poll(0.3);
        assert_eq!(studio.meter_bank.loudness.tp_left.hist, [0.0; 12]);
        assert_eq!(studio.meter_bank.loudness.tp_right.hist, [0.0; 12]);
        assert_eq!(studio.meter_bank.loudness.tp_left.max_linear, saved_max_l);

        // clear_master_clip resets both hist and max_linear
        studio.analyze_master_stereo_block(&[0.5, -0.5], 96_000);
        studio.clear_master_clip();
        assert_eq!(studio.meter_bank.loudness.tp_left.hist, [0.0; 12]);
        assert_eq!(studio.meter_bank.loudness.tp_left.max_linear, 0.0);
    }

    #[test]
    fn poll_meters_tracks_was_playing_and_seeks_on_short_forward_jump() {
        #[derive(Clone)]
        struct MockState(Rc<RefCell<PlaybackStatus>>);
        struct MockPort(MockState);
        impl PlaybackPort for MockPort {
            fn play_from(&mut self, tick: Tick) {
                let mut s = self.0 .0.borrow_mut();
                s.playing = true;
                s.position = tick;
            }
            fn stop(&mut self) -> Tick {
                let mut s = self.0 .0.borrow_mut();
                s.playing = false;
                s.position
            }
            fn seek(&mut self, tick: Tick) {
                self.0 .0.borrow_mut().position = tick;
            }
            fn set_loop(&mut self, _range: Option<LoopRange>) {}
            fn project_changed(&mut self, _project: &Project, _changes: &ChangeSet) {}
            fn poll(&mut self) {}
            fn status(&mut self) -> PlaybackStatus {
                self.0 .0.borrow().clone()
            }
            fn take_peaks(&mut self) -> [f32; 2] {
                [0.0, 0.0]
            }
        }

        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            std::path::PathBuf::from("metering-ut-was-playing"),
            Services::headless(),
        );
        let state = MockState(Rc::new(RefCell::new(PlaybackStatus {
            state: PlaybackState::Running,
            rate: Some(96_000),
            buffer_frames: Some(512),
            muted: true,
            cpu_pct: 0.0,
            latency_ms: 0.0,
            playing: true,
            position: Tick(0),
            compiling: false,
            deadline_misses: 0,
            late_callbacks: 0,
            max_callback_ns: 0,
            notices: Vec::new(),
            banner: None,
        })));
        studio.attach_playback(Box::new(MockPort(state.clone())));
        studio.poll(0.0);
        assert!(studio.meter_bank.mirror.as_ref().unwrap().was_playing);
        assert_eq!(
            studio
                .meter_bank
                .mirror
                .as_ref()
                .unwrap()
                .last_position_frames,
            0
        );

        // Stop marks mirror.was_playing = false
        state.0.borrow_mut().playing = false;
        studio.poll(0.1);
        assert!(!studio.meter_bank.mirror.as_ref().unwrap().was_playing);

        // Resume at +1.0s forward (Tick(960 * 2) = 96,000 frames @ 96kHz) immediately syncs last_position_frames
        {
            let mut s = state.0.borrow_mut();
            s.playing = true;
            s.position = Tick(960 * 2);
        }
        studio.poll(0.2);
        let mirror = studio.meter_bank.mirror.as_ref().unwrap();
        assert!(mirror.was_playing);
        assert_eq!(mirror.last_position_frames, 96_000);

        // Playing forward jump > max_frames (24,000) but <= 2s (e.g. +1.0s -> 192,000 frames) seeks directly
        state.0.borrow_mut().position = Tick(960 * 4);
        studio.poll(0.3);
        let mirror = studio.meter_bank.mirror.as_ref().unwrap();
        assert_eq!(mirror.last_position_frames, 192_000);
    }
}
