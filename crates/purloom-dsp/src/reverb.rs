use crate::{dynamics::finite, Allpass, Comb, WetDry};

const COMB_DELAYS: [usize; 4] = [1116, 1188, 1277, 1356];
const ALLPASS_DELAYS: [usize; 2] = [225, 556];

/// Four damped feedback combs and two Schroeder allpasses; delay lengths are fixed sample counts.
#[derive(Clone, Debug, PartialEq)]
pub struct Reverb {
    combs: [Comb; 4],
    allpasses: [Allpass; 2],
    mix: WetDry,
}

impl Reverb {
    pub fn new(max_delay_samples: usize) -> Self {
        let capacity = max_delay_samples.max(2_000);
        let mut reverb = Self {
            combs: COMB_DELAYS.map(|_| Comb::new(capacity)),
            allpasses: ALLPASS_DELAYS.map(|delay| {
                let mut allpass = Allpass::new(capacity);
                allpass.set(delay, 0.5);
                allpass
            }),
            mix: WetDry::new(),
        };
        reverb.set(0.33, 0.8, 0.2, 0.67);
        reverb
    }
    pub fn set(&mut self, wet: f32, room_size: f32, damp: f32, dry: f32) {
        self.mix.set(wet, dry);
        let feedback = 0.28 + 0.7 * finite(room_size, 0.5).clamp(0.0, 1.0);
        let damp = finite(damp, 0.5).clamp(0.0, 1.0);
        for (comb, delay) in self.combs.iter_mut().zip(COMB_DELAYS) {
            comb.set(delay as f32, feedback, damp);
        }
    }
    pub fn reset(&mut self) {
        for comb in &mut self.combs {
            comb.reset();
        }
        for allpass in &mut self.allpasses {
            allpass.reset();
        }
    }
    pub fn process(&mut self, input: f32) -> f32 {
        let mut mono = self
            .combs
            .iter_mut()
            .map(|comb| comb.process(input))
            .sum::<f32>()
            * 0.25;
        for allpass in &mut self.allpasses {
            mono = allpass.process(mono);
        }
        self.mix.process(input, mono)
    }
}
