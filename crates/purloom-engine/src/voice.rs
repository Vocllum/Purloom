use std::f32::consts::TAU;

use crate::Instrument;

const SILENCE: f32 = 1.0e-4;
const SIXTY_DB: f32 = 1.0e-3;
const LOWEST_STRING_HZ: f32 = 20.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct NoteOn {
    pub(crate) instrument: Instrument,
    pub(crate) pitch: u8,
    pub(crate) velocity: f32,
    pub(crate) gate: i64,
    pub(crate) left: f32,
    pub(crate) right: f32,
    pub(crate) key: Option<(u8, u8)>,
}

pub(crate) struct Voice {
    sample_rate: f32,
    active: bool,
    serial: u64,
    instrument: Instrument,
    gate: i64,
    released: bool,
    key: Option<(u8, u8)>,
    sustained: bool,
    level: f32,
    attack: f32,
    attack_step: f32,
    hold: f32,
    release: f32,
    left: f32,
    right: f32,
    phases: [f32; 3],
    steps: [f32; 3],
    index: f32,
    index_decay: f32,
    string: Vec<f32>,
    string_len: usize,
    string_pos: usize,
    string_previous: f32,
    string_damping: f32,
    tuning: f32,
    tuning_input: f32,
    tuning_output: f32,
}

impl Voice {
    pub(crate) fn new(sample_rate: u32) -> Self {
        let sample_rate = sample_rate as f32;
        let string_capacity = (sample_rate / LOWEST_STRING_HZ).ceil() as usize + 2;
        Self {
            sample_rate,
            active: false,
            serial: 0,
            instrument: Instrument::Pad,
            gate: 0,
            released: true,
            key: None,
            sustained: false,
            level: 0.0,
            attack: 0.0,
            attack_step: 1.0,
            hold: 1.0,
            release: 0.0,
            left: 0.0,
            right: 0.0,
            phases: [0.0; 3],
            steps: [0.0; 3],
            index: 0.0,
            index_decay: 1.0,
            string: vec![0.0; string_capacity],
            string_len: 1,
            string_pos: 0,
            string_previous: 0.0,
            string_damping: 1.0,
            tuning: 0.0,
            tuning_input: 0.0,
            tuning_output: 0.0,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    pub(crate) fn is_released(&self) -> bool {
        self.released
    }

    pub(crate) fn serial(&self) -> u64 {
        self.serial
    }

    pub(crate) fn release(&mut self) {
        self.released = true;
        self.sustained = false;
        self.gate = 0;
    }

    pub(crate) fn silence(&mut self) {
        self.release();
        self.active = false;
        self.key = None;
    }

    pub(crate) fn key(&self) -> Option<(u8, u8)> {
        self.key
    }

    pub(crate) fn channel(&self) -> Option<u8> {
        self.key.map(|(channel, _)| channel)
    }

    pub(crate) fn is_held_by(&self, key: (u8, u8)) -> bool {
        self.active && !self.released && self.key == Some(key)
    }

    pub(crate) fn is_sustained(&self) -> bool {
        self.sustained
    }

    pub(crate) fn sustain(&mut self) {
        self.sustained = true;
    }

    pub(crate) fn start(&mut self, note: NoteOn, serial: u64) {
        let frequency = 440.0 * ((f32::from(note.pitch) - 69.0) / 12.0).exp2();
        self.active = true;
        self.serial = serial;
        self.instrument = note.instrument;
        self.gate = note.gate;
        self.released = false;
        self.key = note.key;
        self.sustained = false;
        self.level = note.velocity;
        self.attack = 0.0;
        self.left = note.left;
        self.right = note.right;
        self.phases = [0.0; 3];
        match note.instrument {
            Instrument::Bell => {
                // Two-operator FM bell after Chowning (1973): carrier:modulator 1:1.4, decaying index.
                self.attack_step = self.ramp(0.002);
                self.hold = self.decay((2.8 * (261.63 / frequency).sqrt()).clamp(0.6, 6.0));
                self.release = self.decay(0.5);
                self.steps = [
                    frequency / self.sample_rate,
                    1.4 * frequency / self.sample_rate,
                    0.0,
                ];
                self.index = 1.5 + 3.0 * note.velocity;
                self.index_decay = self.decay(0.9);
            }
            Instrument::Pluck => {
                self.attack_step = 1.0;
                self.hold = 1.0;
                self.release = self.decay(0.12);
                self.excite_string(frequency, note.velocity, serial, note.pitch);
            }
            Instrument::Pad => {
                self.attack_step = self.ramp(0.4);
                self.hold = 1.0;
                self.release = self.decay(1.6);
                self.steps = [
                    0.996_54 * frequency / self.sample_rate,
                    1.003_47 * frequency / self.sample_rate,
                    2.0 * frequency / self.sample_rate,
                ];
            }
        }
    }

    pub(crate) fn render(&mut self, out: &mut [f32]) {
        for frame in out.chunks_exact_mut(2) {
            if !self.active {
                return;
            }
            if self.gate > 0 {
                self.gate -= 1;
            } else {
                self.released = true;
            }
            let sample = self.oscillate() * self.envelope();
            frame[0] += sample * self.left;
            frame[1] += sample * self.right;
        }
    }

    fn ramp(&self, seconds: f32) -> f32 {
        (1.0 / (seconds * self.sample_rate)).min(1.0)
    }

    fn decay(&self, sixty_db_seconds: f32) -> f32 {
        SIXTY_DB.powf(1.0 / (sixty_db_seconds * self.sample_rate))
    }

    fn envelope(&mut self) -> f32 {
        self.attack = (self.attack + self.attack_step).min(1.0);
        self.level *= if self.released {
            self.release
        } else {
            self.hold
        };
        if self.level < SILENCE {
            self.active = false;
        }
        self.attack * self.level
    }

    fn oscillate(&mut self) -> f32 {
        match self.instrument {
            Instrument::Bell => {
                let modulator = (TAU * self.phases[1]).sin() * self.index;
                let sample = (TAU * self.phases[0] + modulator).sin();
                self.index *= self.index_decay;
                self.advance();
                sample
            }
            Instrument::Pluck => self.pluck(),
            Instrument::Pad => {
                let detuned = (TAU * self.phases[0]).sin() + (TAU * self.phases[1]).sin();
                let sample = 0.3 * detuned + 0.15 * (TAU * self.phases[2]).sin();
                self.advance();
                sample
            }
        }
    }

    fn advance(&mut self) {
        for (phase, step) in self.phases.iter_mut().zip(self.steps) {
            *phase += step;
            *phase -= phase.floor();
        }
    }

    // Karplus–Strong plucked string (1983) tuned with a Jaffe–Smith (1983) first-order allpass;
    // the loop delay is the buffer length plus 0.5 (two-point average) plus the allpass delay.
    fn excite_string(&mut self, frequency: f32, velocity: f32, serial: u64, pitch: u8) {
        let period = self.sample_rate / frequency;
        let capacity = self.string.len();
        self.string_len = ((period - 0.6).floor() as usize).clamp(1, capacity);
        let fraction = (period - 0.5 - self.string_len as f32).clamp(0.1, 1.1);
        self.tuning = (1.0 - fraction) / (1.0 + fraction);
        self.string_damping = SIXTY_DB.powf(1.0 / (2.5 * frequency));
        self.string_pos = 0;
        self.string_previous = 0.0;
        self.tuning_input = 0.0;
        self.tuning_output = 0.0;
        let mut noise = Noise::new(serial, pitch);
        let brightness = 0.35 + 0.6 * velocity;
        let mut smoothed = 0.0;
        let mut sum = 0.0;
        for slot in &mut self.string[..self.string_len] {
            smoothed += brightness * (noise.next() - smoothed);
            *slot = smoothed;
            sum += smoothed;
        }
        let mean = sum / self.string_len as f32;
        for slot in &mut self.string[..self.string_len] {
            *slot -= mean;
        }
    }

    fn pluck(&mut self) -> f32 {
        let current = self.string[self.string_pos];
        let averaged = 0.5 * (current + self.string_previous) * self.string_damping;
        self.string_previous = current;
        let tuned = flush_tiny(
            self.tuning * averaged + self.tuning_input - self.tuning * self.tuning_output,
        );
        self.tuning_input = averaged;
        self.tuning_output = tuned;
        self.string[self.string_pos] = tuned;
        self.string_pos += 1;
        if self.string_pos == self.string_len {
            self.string_pos = 0;
        }
        current
    }
}

fn flush_tiny(value: f32) -> f32 {
    if value.abs() < 1.0e-30 {
        0.0
    } else {
        value
    }
}

struct Noise(u32);

impl Noise {
    fn new(serial: u64, pitch: u8) -> Self {
        Self((serial as u32 ^ (u32::from(pitch) << 24) ^ 0x9E37_79B9) | 1)
    }

    // Marsaglia (2003) xorshift32.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1_u32 << 23) as f32 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST_TWO_SECONDS: u64 = 9_388_869_458_141_233_453;
    const DAMPING_BITS: u32 = 1_064_937_036;

    fn fnv1a(hash: u64, samples: &[f32]) -> u64 {
        samples.iter().fold(hash, |hash, sample| {
            sample
                .to_bits()
                .to_le_bytes()
                .iter()
                .fold(hash, |hash, byte| {
                    (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01B3)
                })
        })
    }

    fn holds_subnormal(voice: &Voice) -> bool {
        voice
            .string
            .iter()
            .chain([
                &voice.string_previous,
                &voice.tuning_input,
                &voice.tuning_output,
            ])
            .any(|value| value.is_subnormal())
    }

    #[test]
    fn a_held_pluck_decays_to_exact_zero_instead_of_sticking_in_the_subnormal_range() {
        let mut voice = Voice::new(48_000);
        let note = NoteOn {
            instrument: Instrument::Pluck,
            pitch: 45,
            velocity: 0.8,
            gate: i64::MAX,
            left: 1.0,
            right: 1.0,
            key: None,
        };
        voice.start(note, 1);
        voice.string_damping = f32::from_bits(DAMPING_BITS);
        let mut block = vec![0.0; 2 * 480];
        let mut hash = 0xCBF2_9CE4_8422_2325;
        let mut subnormal_blocks = 0;
        for index in 0..6_000 {
            block.fill(0.0);
            voice.render(&mut block);
            if index < 200 {
                hash = fnv1a(hash, &block);
            }
            subnormal_blocks += usize::from(holds_subnormal(&voice));
        }
        assert_eq!((hash, subnormal_blocks), (FIRST_TWO_SECONDS, 0));
    }
}
