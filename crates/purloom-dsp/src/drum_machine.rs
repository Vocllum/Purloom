use std::f64::consts::TAU;

use crate::filter::Svf;
use crate::sample_rate::validated;
use crate::units::equal_power_pan;

pub const DRUM_PADS: usize = 16;
pub const DRUM_BASE_NOTE: u8 = 36;

const CHOKE_FADE_SECONDS: f32 = 0.002;
const SILENT_LEVEL: f32 = 1e-5;
const DENORMAL_FLOOR: f32 = 1e-24;
const METALLIC_RATIOS: [f64; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrumPad {
    Kick = 0,
    Rim = 1,
    Snare = 2,
    Clap = 3,
    ElectricSnare = 4,
    LowTom = 5,
    ClosedHat = 6,
    MidTom = 7,
    PedalHat = 8,
    HighTom = 9,
    OpenHat = 10,
    LowConga = 11,
    HighConga = 12,
    Crash = 13,
    Cowbell = 14,
    Ride = 15,
}

impl DrumPad {
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Kick),
            1 => Some(Self::Rim),
            2 => Some(Self::Snare),
            3 => Some(Self::Clap),
            4 => Some(Self::ElectricSnare),
            5 => Some(Self::LowTom),
            6 => Some(Self::ClosedHat),
            7 => Some(Self::MidTom),
            8 => Some(Self::PedalHat),
            9 => Some(Self::HighTom),
            10 => Some(Self::OpenHat),
            11 => Some(Self::LowConga),
            12 => Some(Self::HighConga),
            13 => Some(Self::Crash),
            14 => Some(Self::Cowbell),
            15 => Some(Self::Ride),
            _ => None,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn midi_note(self) -> u8 {
        DRUM_BASE_NOTE + self as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrumPadParams {
    pub tuning: f32,
    pub decay: f32,
    pub tone: f32,
    pub pan: f32,
    pub gain: f32,
    /// `0` disables choking; matching non-zero values mutually choke with a 2 ms click-free fade.
    pub choke_group: u8,
}

impl DrumPadParams {
    fn sanitized(self) -> Self {
        let finite = |v: f32, fallback: f32, lo: f32, hi: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        Self {
            tuning: finite(self.tuning, 0.0, -24.0, 24.0),
            decay: finite(self.decay, 1.0, 0.1, 4.0),
            tone: finite(self.tone, 0.5, 0.0, 1.0),
            pan: finite(self.pan, 0.0, -1.0, 1.0),
            gain: finite(self.gain, 1.0, 0.0, 2.0),
            choke_group: self.choke_group.min(8),
        }
    }

    const fn default_for(pad: DrumPad) -> Self {
        let (pan, choke_group, gain) = match pad {
            DrumPad::Kick => (0.0, 0, 1.05),
            DrumPad::Rim => (-0.12, 0, 0.85),
            DrumPad::Snare => (0.0, 0, 0.95),
            DrumPad::Clap => (0.08, 0, 0.9),
            DrumPad::ElectricSnare => (-0.06, 0, 0.9),
            DrumPad::LowTom => (-0.45, 0, 0.9),
            DrumPad::ClosedHat => (0.28, 1, 0.78),
            DrumPad::MidTom => (-0.1, 0, 0.9),
            DrumPad::PedalHat => (0.25, 1, 0.75),
            DrumPad::HighTom => (0.35, 0, 0.9),
            DrumPad::OpenHat => (0.32, 1, 0.82),
            DrumPad::LowConga => (-0.38, 0, 0.85),
            DrumPad::HighConga => (0.38, 0, 0.85),
            DrumPad::Crash => (-0.5, 2, 0.8),
            DrumPad::Cowbell => (0.18, 0, 0.75),
            DrumPad::Ride => (0.5, 2, 0.78),
        };
        Self {
            tuning: 0.0,
            decay: 1.0,
            tone: 0.5,
            pan,
            gain,
            choke_group,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct XorShift64(u64);

impl XorShift64 {
    const fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    #[inline]
    fn next_bipolar(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        let unit = ((x >> 40) as f32) * (1.0 / ((1u32 << 24) as f32));
        unit * 2.0 - 1.0
    }
}

#[inline]
fn decay_coeff(seconds: f32, sample_rate: f32) -> f32 {
    let samples = (seconds * sample_rate).max(1.0);
    0.001_f32.powf(1.0 / samples)
}

#[inline]
fn flush_f32(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < DENORMAL_FLOOR {
        0.0
    } else {
        x
    }
}

#[derive(Clone, Copy, Debug)]
struct PadVoice {
    kind: DrumPad,
    params: DrumPadParams,
    active: bool,
    velocity: f32,
    sample_index: u32,
    amp_env: f32,
    amp_decay: f32,
    body_env: f32,
    body_decay: f32,
    pitch_env: f32,
    pitch_decay: f32,
    phase: f64,
    phase2: f64,
    metal_phases: [f64; 6],
    filter: Svf,
    filter2: Svf,
    rng: XorShift64,
    choking: bool,
    choke_gain: f32,
    choke_step: f32,
}

impl PadVoice {
    fn new(kind: DrumPad) -> Self {
        let seed = 0xD1B5_4A32_D192_ED03u64 ^ ((kind.index() as u64 + 1).wrapping_mul(0x9E37_79B9));
        Self {
            kind,
            params: DrumPadParams::default_for(kind),
            active: false,
            velocity: 0.0,
            sample_index: 0,
            amp_env: 0.0,
            amp_decay: 0.0,
            body_env: 0.0,
            body_decay: 0.0,
            pitch_env: 0.0,
            pitch_decay: 0.0,
            phase: 0.0,
            phase2: 0.0,
            metal_phases: [0.0; 6],
            filter: Svf::default(),
            filter2: Svf::default(),
            rng: XorShift64::new(seed),
            choking: false,
            choke_gain: 1.0,
            choke_step: 0.0,
        }
    }

    fn reset(&mut self) {
        let params = self.params;
        *self = Self::new(self.kind);
        self.params = params;
    }

    fn start_choke(&mut self, sample_rate: f32) {
        if !self.active {
            return;
        }
        let fade_samples = (CHOKE_FADE_SECONDS * sample_rate).round().max(1.0);
        self.choking = true;
        self.choke_step = self.choke_gain / fade_samples;
    }

    fn pitch_ratio(&self, global_tuning: f32) -> f32 {
        ((self.params.tuning + global_tuning) / 12.0).exp2()
    }

    fn trigger(
        &mut self,
        velocity: f32,
        sample_rate: f32,
        global_tuning: f32,
        global_decay: f32,
        global_tone: f32,
    ) {
        let vel = if velocity.is_finite() {
            velocity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if vel <= 0.0 {
            return;
        }

        self.active = true;
        self.velocity = vel;
        self.sample_index = 0;
        self.phase = 0.0;
        self.phase2 = 0.0;
        self.metal_phases = [0.0; 6];
        self.choking = false;
        self.choke_gain = 1.0;
        self.choke_step = 0.0;
        self.filter.reset();
        self.filter2.reset();

        let decay_scale = (self.params.decay * global_decay).clamp(0.05, 6.0);
        let tone = (self.params.tone * 0.65 + global_tone * 0.35).clamp(0.0, 1.0);
        let pitch_ratio = self.pitch_ratio(global_tuning);

        self.amp_env = 1.0;
        self.body_env = 1.0;
        self.pitch_env = 1.0;

        match self.kind {
            DrumPad::Kick => {
                self.amp_decay = decay_coeff(0.42 * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.012, sample_rate);
                self.pitch_decay = decay_coeff(0.045, sample_rate);
                self.filter.set(
                    (180.0 + tone * 2_400.0) * (0.6 + 0.4 * vel),
                    0.8,
                    sample_rate,
                );
            }
            DrumPad::Rim => {
                self.amp_decay = decay_coeff(0.045 * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.018 * decay_scale, sample_rate);
                self.pitch_decay = decay_coeff(0.008, sample_rate);
                self.filter
                    .set((1_450.0 + tone * 900.0) * pitch_ratio, 4.5, sample_rate);
            }
            DrumPad::Snare => {
                self.amp_decay = decay_coeff(0.24 * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.13 * decay_scale, sample_rate);
                self.pitch_decay = decay_coeff(0.025, sample_rate);
                self.filter.set(
                    (1_400.0 + tone * 3_200.0) * (0.7 + 0.3 * vel),
                    1.1,
                    sample_rate,
                );
                self.filter2.set(650.0, 0.8, sample_rate);
            }
            DrumPad::Clap => {
                self.amp_decay = decay_coeff(0.26 * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.016, sample_rate);
                self.pitch_decay = decay_coeff(0.01, sample_rate);
                self.filter
                    .set((950.0 + tone * 1_600.0) * pitch_ratio, 2.2, sample_rate);
            }
            DrumPad::ElectricSnare => {
                self.amp_decay = decay_coeff(0.18 * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.10 * decay_scale, sample_rate);
                self.pitch_decay = decay_coeff(0.018, sample_rate);
                self.filter.set(
                    (2_200.0 + tone * 4_000.0) * (0.75 + 0.25 * vel),
                    1.3,
                    sample_rate,
                );
            }
            DrumPad::LowTom | DrumPad::MidTom | DrumPad::HighTom => {
                let base_decay = match self.kind {
                    DrumPad::LowTom => 0.38,
                    DrumPad::MidTom => 0.31,
                    _ => 0.25,
                };
                self.amp_decay = decay_coeff(base_decay * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.015, sample_rate);
                self.pitch_decay = decay_coeff(0.06, sample_rate);
                self.filter.set(900.0 + tone * 3_000.0, 0.8, sample_rate);
            }
            DrumPad::ClosedHat | DrumPad::PedalHat | DrumPad::OpenHat => {
                let base_decay = match self.kind {
                    DrumPad::ClosedHat => 0.055,
                    DrumPad::PedalHat => 0.095,
                    _ => 0.55,
                };
                self.amp_decay = decay_coeff(base_decay * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.012, sample_rate);
                self.pitch_decay = 0.0;
                self.filter.set(
                    (5_500.0 + tone * 4_500.0) * (0.8 + 0.2 * vel),
                    1.2,
                    sample_rate,
                );
                self.filter2.set(9_000.0, 1.5, sample_rate);
            }
            DrumPad::LowConga | DrumPad::HighConga => {
                self.amp_decay = decay_coeff(0.22 * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.02, sample_rate);
                self.pitch_decay = decay_coeff(0.032, sample_rate);
                self.filter.set(1_200.0 + tone * 2_400.0, 1.0, sample_rate);
            }
            DrumPad::Crash | DrumPad::Ride => {
                let base_decay = if self.kind == DrumPad::Crash {
                    DrumMachine::FACTORY_MAX_T60_SECONDS
                } else {
                    0.95
                };
                self.amp_decay = decay_coeff(base_decay * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.06 * decay_scale, sample_rate);
                self.pitch_decay = 0.0;
                self.filter.set(
                    (3_600.0 + tone * 4_800.0) * (0.8 + 0.2 * vel),
                    1.4,
                    sample_rate,
                );
                self.filter2.set(7_200.0 * pitch_ratio, 2.2, sample_rate);
            }
            DrumPad::Cowbell => {
                self.amp_decay = decay_coeff(0.28 * decay_scale, sample_rate);
                self.body_decay = decay_coeff(0.03, sample_rate);
                self.pitch_decay = 0.0;
                self.filter
                    .set((1_650.0 + tone * 1_200.0) * pitch_ratio, 3.0, sample_rate);
            }
        }
    }

    #[inline]
    fn metallic_bank(&mut self, pitch_ratio: f64, inv_sr: f64) -> f32 {
        let mut sum = 0.0f32;
        for (phase, &freq) in self.metal_phases.iter_mut().zip(METALLIC_RATIOS.iter()) {
            let dt = (freq * pitch_ratio * inv_sr).clamp(0.0, 0.49);
            sum += if *phase < 0.5 { 1.0 } else { -1.0 };
            *phase += dt;
            if *phase >= 1.0 {
                *phase -= 1.0;
            }
        }
        sum * (1.0 / 6.0)
    }

    #[inline]
    fn step(&mut self, sample_rate: f32, pitch_ratio: f32) -> f32 {
        let inv_sr = 1.0 / f64::from(sample_rate);
        let pitch_ratio = f64::from(pitch_ratio);

        let raw = match self.kind {
            DrumPad::Kick => {
                let freq = (50.0 + 125.0 * f64::from(self.pitch_env)) * pitch_ratio;
                let body = (TAU * self.phase).sin() as f32;
                let click = self.rng.next_bipolar() * self.body_env * 0.22;
                self.phase = (self.phase + (freq * inv_sr).min(0.49)).fract();
                let mixed = body * self.amp_env + click;
                self.filter.process(mixed).low * 1.15
            }
            DrumPad::Rim => {
                let f1 = 440.0 * pitch_ratio;
                let f2 = 1_680.0 * pitch_ratio;
                let tone = ((TAU * self.phase).sin() as f32 * 0.5
                    + (TAU * self.phase2).sin() as f32 * 0.5)
                    * self.amp_env;
                let snap = self.rng.next_bipolar() * self.body_env * 0.6;
                self.phase = (self.phase + (f1 * inv_sr).min(0.49)).fract();
                self.phase2 = (self.phase2 + (f2 * inv_sr).min(0.49)).fract();
                self.filter.process(tone + snap).band * 1.6
            }
            DrumPad::Snare => {
                let freq = (145.0 + 55.0 * f64::from(self.pitch_env)) * pitch_ratio;
                let shell = (TAU * self.phase).sin() as f32 * self.body_env * 0.55;
                self.phase = (self.phase + (freq * inv_sr).min(0.49)).fract();
                let noise = self.filter.process(self.rng.next_bipolar()).high;
                let snare_wire = self.filter2.process(noise).high * self.amp_env * 0.85;
                shell + snare_wire
            }
            DrumPad::Clap => {
                // Four staggered micro-bursts (~10 ms apart) feeding a resonant bandpass tail.
                let burst_period = (0.010 * sample_rate).max(1.0) as u32;
                let burst_idx = self.sample_index / burst_period;
                let burst_pos = self.sample_index % burst_period;
                let burst_env = if burst_idx < 4 {
                    let t = burst_pos as f32 / burst_period as f32;
                    (1.0 - t).powi(3)
                } else {
                    0.0
                };
                let env = (burst_env * 0.9 + self.amp_env * 0.55).min(1.0);
                self.filter.process(self.rng.next_bipolar() * env).band * 1.9
            }
            DrumPad::ElectricSnare => {
                let freq = (195.0 + 75.0 * f64::from(self.pitch_env)) * pitch_ratio;
                let shell = (TAU * self.phase).sin() as f32 * self.body_env * 0.45;
                self.phase = (self.phase + (freq * inv_sr).min(0.49)).fract();
                let noise = self.filter.process(self.rng.next_bipolar()).band * self.amp_env * 1.1;
                shell + noise
            }
            DrumPad::LowTom | DrumPad::MidTom | DrumPad::HighTom => {
                let (base, sweep) = match self.kind {
                    DrumPad::LowTom => (68.0, 48.0),
                    DrumPad::MidTom => (98.0, 62.0),
                    _ => (138.0, 80.0),
                };
                let freq = (base + sweep * f64::from(self.pitch_env)) * pitch_ratio;
                let tone = (TAU * self.phase).sin() as f32 * self.amp_env;
                let stick = self.rng.next_bipolar() * self.body_env * 0.15;
                self.phase = (self.phase + (freq * inv_sr).min(0.49)).fract();
                self.filter.process(tone + stick).low
            }
            DrumPad::ClosedHat | DrumPad::PedalHat | DrumPad::OpenHat => {
                let metal = self.metallic_bank(pitch_ratio, inv_sr);
                let noise = self.rng.next_bipolar() * 0.35;
                let hp = self.filter.process(metal * 0.8 + noise).high;
                let crisp = self.filter2.process(hp).high * 0.5 + hp * 0.5;
                crisp * self.amp_env * 0.95
            }
            DrumPad::LowConga | DrumPad::HighConga => {
                let (base, sweep) = if self.kind == DrumPad::LowConga {
                    (155.0, 45.0)
                } else {
                    (240.0, 55.0)
                };
                let freq = (base + sweep * f64::from(self.pitch_env)) * pitch_ratio;
                let tone = (TAU * self.phase).sin() as f32 * self.amp_env;
                let slap = self.rng.next_bipolar() * self.body_env * 0.18;
                self.phase = (self.phase + (freq * inv_sr).min(0.49)).fract();
                self.filter.process(tone + slap).low
            }
            DrumPad::Crash | DrumPad::Ride => {
                let metal = self.metallic_bank(pitch_ratio * 1.35, inv_sr);
                let shimmer = self.rng.next_bipolar() * 0.45;
                let hi = self.filter.process(metal * 0.75 + shimmer).high;
                let ping = if self.kind == DrumPad::Ride {
                    let pf = 2_850.0 * pitch_ratio;
                    let p = (TAU * self.phase).sin() as f32 * self.body_env * 0.4;
                    self.phase = (self.phase + (pf * inv_sr).min(0.49)).fract();
                    p
                } else {
                    0.0
                };
                (self.filter2.process(hi).band * 0.65 + hi * 0.55) * self.amp_env + ping
            }
            DrumPad::Cowbell => {
                let f1 = 540.0 * pitch_ratio;
                let f2 = 800.0 * pitch_ratio;
                let s1 = if self.phase < 0.5 { 1.0f32 } else { -1.0 };
                let s2 = if self.phase2 < 0.5 { 1.0f32 } else { -1.0 };
                self.phase = (self.phase + (f1 * inv_sr).min(0.49)).fract();
                self.phase2 = (self.phase2 + (f2 * inv_sr).min(0.49)).fract();
                let bell = (s1 + s2) * 0.5 * (self.amp_env * 0.7 + self.body_env * 0.3);
                self.filter.process(bell).band * 1.4
            }
        };

        self.sample_index = self.sample_index.saturating_add(1);
        self.amp_env = flush_f32(self.amp_env * self.amp_decay);
        self.body_env = flush_f32(self.body_env * self.body_decay);
        self.pitch_env = flush_f32(self.pitch_env * self.pitch_decay);

        if self.choking {
            self.choke_gain = (self.choke_gain - self.choke_step).max(0.0);
            if self.choke_gain <= 0.0 {
                self.active = false;
                self.choking = false;
            }
        } else if self.amp_env <= SILENT_LEVEL && self.body_env <= SILENT_LEVEL {
            self.active = false;
        }

        let gain = self.velocity * self.params.gain * self.choke_gain;
        flush_f32(raw * gain)
    }
}

/// 16-pad synthesized drum machine with velocity sensitivity and click-free 2 ms choke groups.
#[derive(Clone, Copy, Debug)]
pub struct DrumMachine {
    sample_rate: f32,
    master_gain: f32,
    global_tuning: f32,
    global_decay: f32,
    global_tone: f32,
    drive: f32,
    pads: [PadVoice; DRUM_PADS],
}

impl Default for DrumMachine {
    fn default() -> Self {
        Self::new(48_000.0)
    }
}

impl DrumMachine {
    /// Longest factory pad time to −60 dB, before global and per-pad decay scaling.
    pub const FACTORY_MAX_T60_SECONDS: f32 = 1.25;

    pub fn new(sample_rate: f32) -> Self {
        let pads =
            std::array::from_fn(|i| PadVoice::new(DrumPad::from_index(i).unwrap_or(DrumPad::Kick)));
        Self {
            sample_rate: validated(sample_rate),
            master_gain: 1.0,
            global_tuning: 0.0,
            global_decay: 1.0,
            global_tone: 0.5,
            drive: 0.15,
            pads,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = validated(sample_rate);
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn set_master_gain(&mut self, gain: f32) {
        self.master_gain = if gain.is_finite() {
            gain.clamp(0.0, 2.0)
        } else {
            1.0
        };
    }

    pub fn set_global_tuning(&mut self, semitones: f32) {
        self.global_tuning = if semitones.is_finite() {
            semitones.clamp(-24.0, 24.0)
        } else {
            0.0
        };
    }

    pub fn set_global_decay(&mut self, scale: f32) {
        self.global_decay = if scale.is_finite() {
            scale.clamp(0.1, 4.0)
        } else {
            1.0
        };
    }

    pub fn set_global_tone(&mut self, tone: f32) {
        self.global_tone = if tone.is_finite() {
            tone.clamp(0.0, 1.0)
        } else {
            0.5
        };
    }

    pub fn set_drive(&mut self, drive: f32) {
        self.drive = if drive.is_finite() {
            drive.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn pad_params(&self, pad: usize) -> Option<DrumPadParams> {
        self.pads.get(pad).map(|p| p.params)
    }

    pub fn set_pad_params(&mut self, pad: usize, params: DrumPadParams) {
        if let Some(voice) = self.pads.get_mut(pad) {
            voice.params = params.sanitized();
        }
    }

    pub fn trigger_pad(&mut self, pad: usize, velocity: f32) {
        if pad >= DRUM_PADS {
            return;
        }
        let vel = if velocity.is_finite() {
            velocity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if vel <= 0.0 {
            return;
        }
        let group = self.pads[pad].params.choke_group;
        if group != 0 {
            for (idx, voice) in self.pads.iter_mut().enumerate() {
                if idx != pad && voice.params.choke_group == group {
                    voice.start_choke(self.sample_rate);
                }
            }
        }
        self.pads[pad].trigger(
            vel,
            self.sample_rate,
            self.global_tuning,
            self.global_decay,
            self.global_tone,
        );
    }

    /// Triggers the pad mapped to GM drum notes `36..=51`; returns the pad index when matched.
    pub fn trigger_note(&mut self, midi_note: u8, velocity: f32) -> Option<usize> {
        if !(DRUM_BASE_NOTE..DRUM_BASE_NOTE + DRUM_PADS as u8).contains(&midi_note) {
            return None;
        }
        let pad = usize::from(midi_note - DRUM_BASE_NOTE);
        self.trigger_pad(pad, velocity);
        Some(pad)
    }

    /// Initiates a click-free 2 ms choke fade on every active pad in `group` (`group != 0`).
    pub fn choke_group(&mut self, group: u8) {
        if group == 0 {
            return;
        }
        for voice in &mut self.pads {
            if voice.params.choke_group == group {
                voice.start_choke(self.sample_rate);
            }
        }
    }

    pub fn all_sound_off(&mut self) {
        for voice in &mut self.pads {
            voice.active = false;
            voice.choking = false;
            voice.amp_env = 0.0;
            voice.body_env = 0.0;
            voice.filter.reset();
            voice.filter2.reset();
        }
    }

    pub fn is_active(&self) -> bool {
        self.pads.iter().any(|p| p.active)
    }

    pub fn is_pad_active(&self, pad: usize) -> bool {
        self.pads.get(pad).is_some_and(|p| p.active)
    }

    pub fn reset(&mut self) {
        for voice in &mut self.pads {
            voice.reset();
        }
    }

    /// Generates one stereo frame `[left, right]` with zero heap allocations.
    #[inline]
    pub fn next_frame(&mut self) -> [f32; 2] {
        let mut left = 0.0f32;
        let mut right = 0.0f32;
        let sr = self.sample_rate;
        let tuning = self.global_tuning;
        for voice in &mut self.pads {
            if voice.active {
                let pitch = voice.pitch_ratio(tuning);
                let sample = voice.step(sr, pitch);
                let (gl, gr) = equal_power_pan(voice.params.pan);
                left += sample * gl;
                right += sample * gr;
            }
        }

        let gain = self.master_gain;
        left *= gain;
        right *= gain;

        if self.drive > 0.0 {
            let pre = 1.0 + self.drive * 2.5;
            let comp = 1.0 / pre.tanh();
            left = (left * pre).tanh() * comp;
            right = (right * pre).tanh() * comp;
        } else {
            left = left.tanh();
            right = right.tanh();
        }

        [flush_f32(left), flush_f32(right)]
    }

    /// Renders stereo audio into `left` and `right` slices with zero heap allocations.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        left.fill(0.0);
        right.fill(0.0);
        if frames == 0 || !self.is_active() {
            return;
        }

        for voice in self.pads.iter_mut().filter(|v| v.active) {
            let pitch = voice.pitch_ratio(self.global_tuning);
            let (gl, gr) = equal_power_pan(voice.params.pan);
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let sample = voice.step(self.sample_rate, pitch);
                *l += sample * gl;
                *r += sample * gr;
                if !voice.active {
                    break;
                }
            }
        }

        let pre = 1.0 + self.drive * 2.5;
        let comp = if self.drive > 0.0 {
            1.0 / pre.tanh()
        } else {
            1.0
        };
        let finish = |x: f32| flush_f32((x * self.master_gain * pre).tanh() * comp);
        for (l, r) in left.iter_mut().zip(right) {
            *l = finish(*l);
            *r = finish(*r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drum_blocks_match_scalar_through_chokes_tails_and_retriggers() {
        for rate in [44_100.0, 48_000.0, 96_000.0] {
            let mut block = DrumMachine::new(rate);
            let mut scalar = block;
            for n in 0..64 {
                for dm in [&mut block, &mut scalar] {
                    match n {
                        0 => {
                            for pad in 0..DRUM_PADS {
                                dm.trigger_pad(pad, 0.61);
                            }
                        }
                        1 => dm.trigger_pad(DrumPad::OpenHat.index(), 1.0),
                        2 => dm.trigger_pad(DrumPad::ClosedHat.index(), 0.7),
                        3 => dm.choke_group(2),
                        4 => {
                            dm.set_global_tuning(-5.17);
                            dm.set_drive(0.0);
                            let mut kick = dm.pad_params(0).unwrap();
                            kick.pan = -0.75;
                            kick.tuning = 6.5;
                            dm.set_pad_params(0, kick);
                        }
                        5 => dm.all_sound_off(),
                        6 => dm.trigger_pad(0, f32::NAN),
                        7 => dm.trigger_pad(0, 0.9),
                        8 => dm.reset(),
                        9 => {
                            dm.set_drive(f32::NAN);
                            dm.set_global_tuning(f32::INFINITY);
                            dm.set_master_gain(f32::NAN);
                            dm.set_global_decay(0.1);
                            for pad in 0..DRUM_PADS {
                                let mut params = dm.pad_params(pad).unwrap();
                                params.choke_group = 0;
                                params.decay = 0.1;
                                dm.set_pad_params(pad, params);
                                dm.trigger_pad(pad, 0.95);
                            }
                        }
                        10 => dm.set_drive(0.73),
                        11 => dm.set_global_tuning(11.63),
                        _ => {}
                    }
                }
                let frames = match n {
                    0 => 0,
                    1 => 1,
                    2 => 95,
                    _ => 257,
                };
                let mut left = [f32::NAN; 258];
                let mut right = [f32::NAN; 257];
                block.process(&mut left[..=frames], &mut right[..frames]);
                assert!(left[frames].is_nan());
                for i in 0..frames {
                    assert_eq!(
                        [left[i], right[i]].map(f32::to_bits),
                        scalar.next_frame().map(f32::to_bits),
                        "rate {rate} block {n} frame {i}"
                    );
                }
                for (a, b) in block.pads.iter().zip(&scalar.pads) {
                    assert_eq!(a.active, b.active);
                    assert_eq!(a.choking, b.choking);
                    assert_eq!(a.sample_index, b.sample_index);
                    assert_eq!(a.rng.0, b.rng.0);
                }
            }
            assert!(!block.is_active());
        }
    }
}
