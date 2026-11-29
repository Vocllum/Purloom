use crate::dynamics::{finite, flush_tiny};
use crate::Ramp;

/// Pre-allocated power-of-two integer delay line for exact PDC branch alignment.
#[derive(Clone, Debug, PartialEq)]
pub struct PdcDelayLine {
    buffer: Box<[f32]>,
    mask: usize,
    max_delay: usize,
    write: usize,
    delay: usize,
    prev_delay: usize,
    fade_pos: u32,
    fade_len: u32,
    pending_fade: Option<(usize, u32)>,
}

impl PdcDelayLine {
    pub fn new(max_delay_frames: usize) -> Self {
        let cap = max_delay_frames
            .saturating_add(1)
            .checked_next_power_of_two()
            .unwrap_or(1 << 24);
        let max_delay = max_delay_frames.min(cap - 1);
        Self {
            buffer: vec![0.0; cap].into_boxed_slice(),
            mask: cap - 1,
            max_delay,
            write: 0,
            delay: 0,
            prev_delay: 0,
            fade_pos: 0,
            fade_len: 0,
            pending_fade: None,
        }
    }

    pub fn with_delay(max_delay_frames: usize, delay_frames: usize) -> Self {
        let mut line = Self::new(max_delay_frames);
        line.set_delay_frames(delay_frames);
        line
    }

    pub fn max_delay_frames(&self) -> usize {
        self.max_delay
    }

    pub fn delay_frames(&self) -> usize {
        self.delay
    }

    pub fn is_crossfading(&self) -> bool {
        self.fade_pos < self.fade_len
    }

    pub fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.write = 0;
        self.prev_delay = self.delay;
        self.fade_pos = 0;
        self.fade_len = 0;
        self.pending_fade = None;
    }

    pub fn set_delay_frames(&mut self, delay_frames: usize) {
        // Real-time: updates tap index in place without reallocating.
        let clamped = delay_frames.min(self.max_delay);
        self.delay = clamped;
        self.prev_delay = clamped;
        self.fade_pos = 0;
        self.fade_len = 0;
        self.pending_fade = None;
    }

    pub fn set_delay_frames_crossfaded(&mut self, delay_frames: usize, fade_frames: u32) {
        let target = delay_frames.min(self.max_delay);
        if self.is_crossfading() {
            if target == self.delay {
                self.pending_fade = None;
            } else if fade_frames == 0 {
                self.set_delay_frames(target);
            } else {
                self.pending_fade = Some((target, fade_frames));
            }
            return;
        }
        if target == self.delay {
            return;
        }
        if fade_frames == 0 {
            self.set_delay_frames(target);
            return;
        }
        self.prev_delay = self.delay;
        self.delay = target;
        self.fade_pos = 0;
        self.fade_len = fade_frames;
    }

    pub fn process_sample(&mut self, input: f32) -> f32 {
        let x = flush_tiny(finite(input, 0.0));
        let cap = self.buffer.len();
        self.buffer[self.write] = x;
        let cur_idx = (self.write + cap - self.delay) & self.mask;
        let cur = self.buffer[cur_idx];
        let out = if self.fade_pos < self.fade_len {
            let old_idx = (self.write + cap - self.prev_delay) & self.mask;
            let old = self.buffer[old_idx];
            self.fade_pos += 1;
            let t = f64::from(self.fade_pos) / f64::from(self.fade_len);
            let mixed = (f64::from(old) * (1.0 - t) + f64::from(cur) * t) as f32;
            if self.fade_pos == self.fade_len {
                if let Some((next_target, next_fade)) = self.pending_fade.take() {
                    if next_target == self.delay {
                        self.prev_delay = self.delay;
                        self.fade_pos = 0;
                        self.fade_len = 0;
                    } else if next_fade == 0 {
                        self.prev_delay = next_target;
                        self.delay = next_target;
                        self.fade_pos = 0;
                        self.fade_len = 0;
                    } else {
                        self.prev_delay = self.delay;
                        self.delay = next_target;
                        self.fade_pos = 0;
                        self.fade_len = next_fade;
                    }
                } else {
                    self.prev_delay = self.delay;
                    self.fade_pos = 0;
                    self.fade_len = 0;
                }
            }
            flush_tiny(finite(mixed, 0.0))
        } else {
            cur
        };
        self.write = (self.write + 1) & self.mask;
        out
    }

    pub fn process_block(&mut self, samples: &mut [f32]) {
        for sample in samples.iter_mut() {
            *sample = self.process_sample(*sample);
        }
    }

    pub fn process_into(&mut self, input: &[f32], output: &mut [f32]) {
        let frames = input.len().min(output.len());
        for (src, dst) in input[..frames].iter().zip(output[..frames].iter_mut()) {
            *dst = self.process_sample(*src);
        }
    }
}

/// Stereo pair of integer-sample PDC delay lines.
#[derive(Clone, Debug, PartialEq)]
pub struct StereoPdcDelayLine {
    channels: [PdcDelayLine; 2],
}

impl StereoPdcDelayLine {
    pub fn new(max_delay_frames: usize) -> Self {
        Self {
            channels: [
                PdcDelayLine::new(max_delay_frames),
                PdcDelayLine::new(max_delay_frames),
            ],
        }
    }

    pub fn with_delay(max_delay_frames: usize, delay_frames: usize) -> Self {
        Self {
            channels: [
                PdcDelayLine::with_delay(max_delay_frames, delay_frames),
                PdcDelayLine::with_delay(max_delay_frames, delay_frames),
            ],
        }
    }

    pub fn max_delay_frames(&self) -> usize {
        self.channels[0].max_delay_frames()
    }

    pub fn delay_frames(&self) -> usize {
        self.channels[0].delay_frames()
    }

    pub fn is_crossfading(&self) -> bool {
        self.channels[0].is_crossfading()
    }

    pub fn clear(&mut self) {
        self.channels[0].clear();
        self.channels[1].clear();
    }

    pub fn set_delay_frames(&mut self, delay_frames: usize) {
        self.channels[0].set_delay_frames(delay_frames);
        self.channels[1].set_delay_frames(delay_frames);
    }

    pub fn set_delay_frames_crossfaded(&mut self, delay_frames: usize, fade_frames: u32) {
        self.channels[0].set_delay_frames_crossfaded(delay_frames, fade_frames);
        self.channels[1].set_delay_frames_crossfaded(delay_frames, fade_frames);
    }

    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        (
            self.channels[0].process_sample(left),
            self.channels[1].process_sample(right),
        )
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        self.channels[0].process_block(&mut left[..frames]);
        self.channels[1].process_block(&mut right[..frames]);
    }

    pub fn process_into(
        &mut self,
        in_left: &[f32],
        in_right: &[f32],
        out_left: &mut [f32],
        out_right: &mut [f32],
    ) {
        let frames = in_left
            .len()
            .min(in_right.len())
            .min(out_left.len())
            .min(out_right.len());
        self.channels[0].process_into(&in_left[..frames], &mut out_left[..frames]);
        self.channels[1].process_into(&in_right[..frames], &mut out_right[..frames]);
    }
}

/// Latency-aligned dry/wet mixer that continuously feeds its dry delay buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct DryWetMix {
    dry_delay: StereoPdcDelayLine,
    wet: f32,
}

impl DryWetMix {
    pub fn new(max_latency_frames: usize) -> Self {
        Self {
            dry_delay: StereoPdcDelayLine::new(max_latency_frames),
            wet: 1.0,
        }
    }

    pub fn with_latency(max_latency_frames: usize, latency_frames: usize) -> Self {
        Self {
            dry_delay: StereoPdcDelayLine::with_delay(max_latency_frames, latency_frames),
            wet: 1.0,
        }
    }

    pub fn max_latency_frames(&self) -> usize {
        self.dry_delay.max_delay_frames()
    }

    pub fn latency_frames(&self) -> usize {
        self.dry_delay.delay_frames()
    }

    pub fn wet(&self) -> f32 {
        self.wet
    }

    pub fn set_latency_frames(&mut self, latency_frames: usize) {
        self.dry_delay.set_delay_frames(latency_frames);
    }

    pub fn set_latency_frames_crossfaded(&mut self, latency_frames: usize, fade_frames: u32) {
        self.dry_delay
            .set_delay_frames_crossfaded(latency_frames, fade_frames);
    }

    pub fn set_wet(&mut self, wet: f32) {
        self.wet = finite(wet, 0.0).clamp(0.0, 1.0);
    }

    pub fn clear(&mut self) {
        self.dry_delay.clear();
    }

    pub fn process_mono(&mut self, dry: &[f32], wet_in_out: &mut [f32]) {
        let frames = dry.len().min(wet_in_out.len());
        let wet_gain = self.wet;
        let dry_gain = 1.0 - wet_gain;
        for (&d, w) in dry[..frames].iter().zip(wet_in_out[..frames].iter_mut()) {
            let dry_aligned = self.dry_delay.channels[0].process_sample(d);
            let wet_clean = flush_tiny(finite(*w, 0.0));
            *w = flush_tiny(finite(dry_aligned * dry_gain + wet_clean * wet_gain, 0.0));
        }
    }

    pub fn process_stereo(
        &mut self,
        dry_left: &[f32],
        dry_right: &[f32],
        wet_left: &mut [f32],
        wet_right: &mut [f32],
    ) {
        let frames = dry_left
            .len()
            .min(dry_right.len())
            .min(wet_left.len())
            .min(wet_right.len());
        let wet_gain = self.wet;
        let dry_gain = 1.0 - wet_gain;
        for i in 0..frames {
            let (dl, dr) = self.dry_delay.process_frame(dry_left[i], dry_right[i]);
            let wl = flush_tiny(finite(wet_left[i], 0.0));
            let wr = flush_tiny(finite(wet_right[i], 0.0));
            wet_left[i] = flush_tiny(finite(dl * dry_gain + wl * wet_gain, 0.0));
            wet_right[i] = flush_tiny(finite(dr * dry_gain + wr * wet_gain, 0.0));
        }
    }
}

/// Latency-preserving bypass wrapper with click-free dry/wet crossfading.
#[derive(Clone, Debug, PartialEq)]
pub struct LatencyMatchedBypass {
    mix: DryWetMix,
    bypass_ramp: Ramp,
    bypassed: bool,
}

impl LatencyMatchedBypass {
    pub fn new(max_latency_frames: usize) -> Self {
        Self {
            mix: DryWetMix::new(max_latency_frames),
            bypass_ramp: Ramp::new(0.0),
            bypassed: false,
        }
    }

    pub fn with_latency(max_latency_frames: usize, latency_frames: usize) -> Self {
        Self {
            mix: DryWetMix::with_latency(max_latency_frames, latency_frames),
            bypass_ramp: Ramp::new(0.0),
            bypassed: false,
        }
    }

    pub fn max_latency_frames(&self) -> usize {
        self.mix.max_latency_frames()
    }

    pub fn latency_frames(&self) -> usize {
        self.mix.latency_frames()
    }

    pub fn wet(&self) -> f32 {
        self.mix.wet()
    }

    pub fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    pub fn is_fading(&self) -> bool {
        let target = if self.bypassed { 1.0 } else { 0.0 };
        (self.bypass_ramp.value() - target).abs() > 0.0
    }

    pub fn set_latency_frames(&mut self, latency_frames: usize) {
        self.mix.set_latency_frames(latency_frames);
    }

    pub fn set_latency_frames_crossfaded(&mut self, latency_frames: usize, fade_frames: u32) {
        self.mix
            .set_latency_frames_crossfaded(latency_frames, fade_frames);
    }

    pub fn set_wet(&mut self, wet: f32) {
        self.mix.set_wet(wet);
    }

    pub fn set_bypassed(&mut self, bypassed: bool, fade_frames: u32) {
        if self.bypassed == bypassed {
            return;
        }
        self.bypassed = bypassed;
        self.bypass_ramp
            .set_target(if bypassed { 1.0 } else { 0.0 }, fade_frames);
    }

    pub fn clear(&mut self) {
        self.mix.clear();
        self.bypass_ramp.jump(if self.bypassed { 1.0 } else { 0.0 });
    }

    pub fn process_mono(&mut self, dry: &[f32], wet_in_out: &mut [f32]) {
        let frames = dry.len().min(wet_in_out.len());
        let wet = self.mix.wet();
        let fallback_b = if self.bypassed { 1.0 } else { 0.0 };
        for (&d, w) in dry[..frames].iter().zip(wet_in_out[..frames].iter_mut()) {
            let dry_aligned = self.mix.dry_delay.channels[0].process_sample(d);
            let b = finite(self.bypass_ramp.next_value(), fallback_b).clamp(0.0, 1.0);
            let w_eff = wet * (1.0 - b);
            let d_eff = 1.0 - w_eff;
            let wet_clean = flush_tiny(finite(*w, 0.0));
            *w = flush_tiny(finite(dry_aligned * d_eff + wet_clean * w_eff, 0.0));
        }
    }

    pub fn process_stereo(
        &mut self,
        dry_left: &[f32],
        dry_right: &[f32],
        wet_left: &mut [f32],
        wet_right: &mut [f32],
    ) {
        let frames = dry_left
            .len()
            .min(dry_right.len())
            .min(wet_left.len())
            .min(wet_right.len());
        let wet = self.mix.wet();
        let fallback_b = if self.bypassed { 1.0 } else { 0.0 };
        for i in 0..frames {
            let (dl, dr) = self.mix.dry_delay.process_frame(dry_left[i], dry_right[i]);
            let b = finite(self.bypass_ramp.next_value(), fallback_b).clamp(0.0, 1.0);
            let w_eff = wet * (1.0 - b);
            let d_eff = 1.0 - w_eff;
            let wl = flush_tiny(finite(wet_left[i], 0.0));
            let wr = flush_tiny(finite(wet_right[i], 0.0));
            wet_left[i] = flush_tiny(finite(dl * d_eff + wl * w_eff, 0.0));
            wet_right[i] = flush_tiny(finite(dr * d_eff + wr * w_eff, 0.0));
        }
    }

    pub fn process_bypassed_mono(&mut self, samples: &mut [f32]) {
        for sample in samples.iter_mut() {
            let _ = self.bypass_ramp.next_value();
            *sample = self.mix.dry_delay.channels[0].process_sample(*sample);
        }
    }

    pub fn process_bypassed_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        for (l, r) in left[..frames].iter_mut().zip(right[..frames].iter_mut()) {
            let _ = self.bypass_ramp.next_value();
            let (dl, dr) = self.mix.dry_delay.process_frame(*l, *r);
            *l = dl;
            *r = dr;
        }
    }
}
