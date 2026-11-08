use crate::DelayLine;

const COMB_DELAYS: [usize; 4] = [1116, 1188, 1277, 1356];
const ALLPASS_DELAYS: [usize; 2] = [225, 556];

/// Mono Freeverb-style network: four feedback combs in parallel, then two allpasses.
#[derive(Clone, Debug, PartialEq)]
pub struct Reverb {
    combs: [Comb; 4],
    allpasses: [Allpass; 2],
    wet: f32,
    dry: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct Comb {
    line: DelayLine,
    filter: f32,
    feedback: f32,
    damp: f32,
    delay: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct Allpass {
    line: DelayLine,
    feedback: f32,
    delay: f32,
}

impl Reverb {
    pub fn new(max_delay_samples: usize) -> Self {
        let max_delay_samples = max_delay_samples.max(2_000);
        Self {
            combs: COMB_DELAYS.map(|delay| Comb {
                line: DelayLine::new(max_delay_samples),
                filter: 0.0,
                feedback: 0.84,
                damp: 0.2,
                delay: delay as f32,
            }),
            allpasses: ALLPASS_DELAYS.map(|delay| Allpass {
                line: DelayLine::new(max_delay_samples),
                feedback: 0.5,
                delay: delay as f32,
            }),
            wet: 0.33,
            dry: 0.67,
        }
    }

    pub fn set(&mut self, wet: f32, room_size: f32, damp: f32, dry: f32) {
        self.wet = if wet.is_finite() {
            wet.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.dry = if dry.is_finite() {
            dry.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let room_size = if room_size.is_finite() {
            room_size.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let damp = if damp.is_finite() {
            damp.clamp(0.0, 1.0)
        } else {
            0.5
        };
        for comb in &mut self.combs {
            comb.feedback = 0.28 + 0.7 * room_size;
            comb.damp = damp;
        }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let input = if input.is_finite() { input } else { 0.0 };
        let mut mono = 0.0;
        for comb in &mut self.combs {
            mono += comb.process(input);
        }
        mono *= 0.25;
        for allpass in &mut self.allpasses {
            mono = allpass.process(mono);
        }
        self.dry * input + self.wet * mono
    }
}

impl Comb {
    fn process(&mut self, input: f32) -> f32 {
        let delayed = self.line.read(self.delay);
        self.filter = delayed + (self.filter - delayed) * self.damp;
        self.line.push(input + self.filter * self.feedback);
        delayed
    }
}

impl Allpass {
    fn process(&mut self, input: f32) -> f32 {
        let delayed = self.line.read(self.delay);
        let output = -input + delayed;
        self.line.push(input + delayed * self.feedback);
        output
    }
}
