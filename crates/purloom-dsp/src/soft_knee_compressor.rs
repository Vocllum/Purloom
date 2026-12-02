use crate::dynamics::{finite, flush_tiny};
use crate::sample_rate::validated;

const MIN_THRESHOLD_DB: f32 = -60.0;
const MAX_THRESHOLD_DB: f32 = 0.0;
const MIN_RATIO: f32 = 1.0;
const MAX_RATIO: f32 = 20.0;
const MIN_KNEE_DB: f32 = 0.0;
const MAX_KNEE_DB: f32 = 36.0;
const MIN_ATTACK_MS: f32 = 0.1;
const MAX_ATTACK_MS: f32 = 200.0;
const MIN_RELEASE_MS: f32 = 5.0;
const MAX_RELEASE_MS: f32 = 2000.0;
const MIN_MAKEUP_DB: f32 = -12.0;
const MAX_MAKEUP_DB: f32 = 24.0;
const RMS_WINDOW_SECONDS: f64 = 0.010;
const PARAM_SMOOTH_SECONDS: f64 = 0.005;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectionMode {
    Peak,
    Rms,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoftKneeCompressor {
    sample_rate: f32,
    mode: DetectionMode,
    threshold_db: f32,
    ratio: f32,
    knee_db: f32,
    attack_ms: f32,
    release_ms: f32,
    makeup_db: f32,
    mix: f32,
    attack_coeff: f64,
    release_coeff: f64,
    rms_coeff: f64,
    param_coeff: f64,
    env: f64,
    rms_sq: f64,
    mix_state: f64,
    makeup_state: f64,
    last_gain_reduction_db: f32,
}

impl SoftKneeCompressor {
    pub fn new(sample_rate: f32) -> Self {
        let rate = validated(sample_rate);
        let mut comp = Self {
            sample_rate: rate,
            mode: DetectionMode::Peak,
            threshold_db: -18.0,
            ratio: 4.0,
            knee_db: 6.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            makeup_db: 0.0,
            mix: 1.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            rms_coeff: 0.0,
            param_coeff: 0.0,
            env: 0.0,
            rms_sq: 0.0,
            mix_state: 1.0,
            makeup_state: 0.0,
            last_gain_reduction_db: 0.0,
        };
        comp.update_coefficients();
        comp.snap_smoothers();
        comp
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        threshold_db: f32,
        ratio: f32,
        knee_db: f32,
        attack_ms: f32,
        release_ms: f32,
        makeup_db: f32,
        mix: f32,
    ) {
        self.threshold_db = finite(threshold_db, -18.0).clamp(MIN_THRESHOLD_DB, MAX_THRESHOLD_DB);
        self.ratio = finite(ratio, 4.0).clamp(MIN_RATIO, MAX_RATIO);
        self.knee_db = finite(knee_db, 6.0).clamp(MIN_KNEE_DB, MAX_KNEE_DB);
        self.attack_ms = finite(attack_ms, 10.0).clamp(MIN_ATTACK_MS, MAX_ATTACK_MS);
        self.release_ms = finite(release_ms, 100.0).clamp(MIN_RELEASE_MS, MAX_RELEASE_MS);
        self.makeup_db = finite(makeup_db, 0.0).clamp(MIN_MAKEUP_DB, MAX_MAKEUP_DB);
        self.mix = finite(mix, 1.0).clamp(0.0, 1.0);
        self.update_coefficients();
    }

    pub fn set_detection_mode(&mut self, mode: DetectionMode) {
        self.mode = mode;
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let rate = validated(sample_rate);
        if (rate - self.sample_rate).abs() <= f32::EPSILON {
            return;
        }
        self.sample_rate = rate;
        self.update_coefficients();
    }

    pub fn snap_smoothers(&mut self) {
        self.mix_state = f64::from(self.mix);
        self.makeup_state = f64::from(self.makeup_db);
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.rms_sq = 0.0;
        self.last_gain_reduction_db = 0.0;
        self.snap_smoothers();
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.last_gain_reduction_db
    }

    pub fn tail_frames(&self) -> u64 {
        0
    }

    pub fn compute_gain_db(&self, input_db: f64) -> f64 {
        if !input_db.is_finite() {
            return input_db;
        }
        let threshold = f64::from(self.threshold_db);
        let ratio = f64::from(self.ratio);
        if ratio <= 1.0 {
            return input_db;
        }
        let knee = f64::from(self.knee_db);
        let delta = input_db - threshold;
        if 2.0 * delta <= -knee {
            input_db
        } else if 2.0 * delta >= knee {
            threshold + delta / ratio
        } else {
            let t = delta + 0.5 * knee;
            input_db + (1.0 / ratio - 1.0) * (t * t) / (2.0 * knee)
        }
    }

    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        self.process_frame_with_sidechain(left, right, left, right)
    }

    /// Processes stereo audio `(left, right)` using an external sidechain detector `(sc_left, sc_right)`.
    pub fn process_frame_with_sidechain(
        &mut self,
        left: f32,
        right: f32,
        sc_left: f32,
        sc_right: f32,
    ) -> (f32, f32) {
        let dry_l = flush_tiny(finite(left, 0.0));
        let dry_r = flush_tiny(finite(right, 0.0));
        let dl = f64::from(dry_l);
        let dr = f64::from(dry_r);

        let det_l = f64::from(flush_tiny(finite(sc_left, 0.0)));
        let det_r = f64::from(flush_tiny(finite(sc_right, 0.0)));

        let inst = match self.mode {
            DetectionMode::Peak => det_l.abs().max(det_r.abs()),
            DetectionMode::Rms => {
                let power = 0.5 * (det_l * det_l + det_r * det_r);
                self.rms_sq = flush_f64(power + (self.rms_sq - power) * self.rms_coeff);
                self.rms_sq.sqrt()
            }
        };

        let coeff = if inst > self.env {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.env = flush_f64(inst + (self.env - inst) * coeff);

        self.mix_state =
            f64::from(self.mix) + (self.mix_state - f64::from(self.mix)) * self.param_coeff;
        self.makeup_state = f64::from(self.makeup_db)
            + (self.makeup_state - f64::from(self.makeup_db)) * self.param_coeff;

        let gr_db = if self.ratio <= 1.0 || self.env <= 1.0e-12 {
            0.0
        } else {
            let env_db = 20.0 * self.env.log10();
            let out_db = self.compute_gain_db(env_db);
            (env_db - out_db).max(0.0)
        };
        self.last_gain_reduction_db = gr_db as f32;

        if self.mix <= 0.0 && self.mix_state <= 1.0e-7 {
            return (dry_l, dry_r);
        }
        if self.ratio <= 1.0 && self.makeup_db == 0.0 && self.makeup_state.abs() <= 1.0e-7 {
            return (dry_l, dry_r);
        }

        let total_db = -gr_db + self.makeup_state;
        let wet_gain = 10.0_f64.powf(total_db / 20.0);
        let wet_l = dl * wet_gain;
        let wet_r = dr * wet_gain;

        let mix = self.mix_state.clamp(0.0, 1.0);
        let out_l = dl * (1.0 - mix) + wet_l * mix;
        let out_r = dr * (1.0 - mix) + wet_r * mix;
        (
            flush_tiny(finite(out_l as f32, 0.0)),
            flush_tiny(finite(out_r as f32, 0.0)),
        )
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.process_with_sidechain(left, right, None);
    }

    pub fn process_with_sidechain(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        sidechain: Option<(&[f32], &[f32])>,
    ) {
        let frames = left.len().min(right.len());
        match sidechain {
            Some((sc_l, sc_r)) if sc_l.len() >= frames && sc_r.len() >= frames => {
                for i in 0..frames {
                    let (out_l, out_r) =
                        self.process_frame_with_sidechain(left[i], right[i], sc_l[i], sc_r[i]);
                    left[i] = out_l;
                    right[i] = out_r;
                }
            }
            _ => {
                for (l, r) in left[..frames].iter_mut().zip(right[..frames].iter_mut()) {
                    let (out_l, out_r) = self.process_frame(*l, *r);
                    *l = out_l;
                    *r = out_r;
                }
            }
        }
    }

    fn update_coefficients(&mut self) {
        let rate = f64::from(self.sample_rate);
        let attack_s = f64::from(self.attack_ms) / 1000.0;
        let release_s = f64::from(self.release_ms) / 1000.0;
        self.attack_coeff = (-1.0 / (attack_s * rate)).exp();
        self.release_coeff = (-1.0 / (release_s * rate)).exp();
        self.rms_coeff = (-1.0 / (RMS_WINDOW_SECONDS * rate)).exp();
        self.param_coeff = (-1.0 / (PARAM_SMOOTH_SECONDS * rate)).exp();
    }
}

fn flush_f64(value: f64) -> f64 {
    if !value.is_finite() || value.abs() < 1.0e-30 {
        0.0
    } else {
        value
    }
}
