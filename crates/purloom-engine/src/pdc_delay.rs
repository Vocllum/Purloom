use std::borrow::BorrowMut;
use std::f64::consts::PI;

pub(crate) const DEFAULT_PDC_CROSSFADE_FRAMES: u32 = 128;

/// Pre-allocated power-of-two stereo delay line for Plugin Delay Compensation (PDC)
/// with history-preserving raised-cosine crossfading on dynamic delay changes.
#[derive(Clone, Debug)]
pub(crate) struct PdcDelay {
    delay: usize,
    prev_delay: usize,
    max_delay: usize,
    mask: usize,
    write_pos: usize,
    history_frames: usize,
    fade_pos: u32,
    fade_len: u32,
    pending_fade: Option<(usize, u32)>,
    left: Box<[f32]>,
    right: Box<[f32]>,
}

impl PdcDelay {
    pub(crate) fn new(delay_frames: u32) -> Self {
        Self::with_capacity(delay_frames, delay_frames)
    }

    pub(crate) fn with_capacity(max_delay_frames: u32, delay_frames: u32) -> Self {
        let cap_needed = max_delay_frames.max(delay_frames) as usize;
        if cap_needed == 0 {
            return Self {
                delay: 0,
                prev_delay: 0,
                max_delay: 0,
                mask: 0,
                write_pos: 0,
                history_frames: 0,
                fade_pos: 0,
                fade_len: 0,
                pending_fade: None,
                left: Box::new([]),
                right: Box::new([]),
            };
        }
        let cap = (cap_needed + 1).next_power_of_two();
        let max_delay = cap - 1;
        let delay = (delay_frames as usize).min(max_delay);
        Self {
            delay,
            prev_delay: delay,
            max_delay,
            mask: max_delay,
            write_pos: 0,
            history_frames: max_delay,
            fade_pos: 0,
            fade_len: 0,
            pending_fade: None,
            left: vec![0.0; cap].into_boxed_slice(),
            right: vec![0.0; cap].into_boxed_slice(),
        }
    }

    pub(crate) fn estimate_bytes(delay_frames: u32) -> u64 {
        if delay_frames == 0 {
            return 0;
        }
        let cap = (delay_frames as usize + 1).next_power_of_two() as u64;
        cap * 2 * std::mem::size_of::<f32>() as u64
    }

    pub(crate) fn delay_frames(&self) -> u32 {
        self.delay as u32
    }

    #[allow(dead_code)]
    pub(crate) fn max_delay_frames(&self) -> u32 {
        self.max_delay as u32
    }

    #[inline]
    pub(crate) fn is_crossfading(&self) -> bool {
        self.fade_pos < self.fade_len
    }

    pub(crate) fn reset(&mut self) {
        // RT: invalidate pre-seek history without clearing an entire delay ring.
        if let Some((target, _)) = self.pending_fade {
            self.delay = target;
        }
        self.write_pos = 0;
        self.history_frames = 0;
        self.prev_delay = self.delay;
        self.fade_pos = 0;
        self.fade_len = 0;
        self.pending_fade = None;
    }

    /// Real-time safe: retargets the delay tap with a C1 raised-cosine crossfade
    /// and preserves all ring-buffer audio history without heap allocation.
    pub(crate) fn set_delay_crossfaded(&mut self, delay_frames: u32, fade_frames: u32) {
        let target = (delay_frames as usize).min(self.max_delay);
        if self.history_frames < self.delay && target != self.delay {
            self.delay = self.prev_delay;
            self.fade_len = 0;
        }
        if self.is_crossfading() {
            if target == self.delay {
                self.pending_fade = None;
            } else if fade_frames == 0 {
                self.delay = target;
                self.prev_delay = target;
                self.fade_pos = 0;
                self.fade_len = 0;
                self.pending_fade = None;
            } else {
                self.pending_fade = Some((target, fade_frames));
            }
            return;
        }
        if target == self.delay {
            return;
        }
        if fade_frames == 0 || self.left.is_empty() {
            self.delay = target;
            self.prev_delay = target;
            self.fade_pos = 0;
            self.fade_len = 0;
            self.pending_fade = None;
            return;
        }
        self.prev_delay = self.delay;
        self.delay = target;
        self.fade_pos = 0;
        self.fade_len = fade_frames;
    }

    /// Starts a raised-cosine crossfade from delay 0 (live input) into `self.delay`.
    pub(crate) fn start_fade_from_zero(&mut self, fade_frames: u32) {
        if self.delay == 0 || fade_frames == 0 || self.left.is_empty() {
            return;
        }
        self.prev_delay = 0;
        self.history_frames = 0;
        self.fade_pos = 0;
        self.fade_len = fade_frames;
        self.pending_fade = None;
    }

    /// Real-time safe: adopts audio history from `previous` and crossfades smoothly
    /// across dynamic delay changes using a raised-cosine window.
    pub(crate) fn adopt(&mut self, previous: &mut Self) -> bool {
        self.adopt_with_fade(previous, DEFAULT_PDC_CROSSFADE_FRAMES)
    }

    /// Real-time safe: adopts history from `previous` with an explicit crossfade length.
    /// Allocates and frees nothing on the audio thread (`previous` retains the swapped
    /// storage for control-thread retirement).
    pub(crate) fn adopt_with_fade(&mut self, previous: &mut Self, fade_frames: u32) -> bool {
        let target = self.delay_frames();
        if previous.left.len() >= self.left.len() {
            std::mem::swap(self, previous);
            self.set_delay_crossfaded(target, fade_frames);
            return true;
        }
        if previous.left.is_empty() {
            self.start_fade_from_zero(fade_frames);
            return true;
        }

        // New buffer is strictly larger than previous: copy chronological history into self.
        let prev_cap = previous.left.len();
        let new_cap = self.left.len();
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.write_pos = 0;
        for k in 1..prev_cap {
            let src = (previous.write_pos + prev_cap - k) & previous.mask;
            let dst = (new_cap - k) & self.mask;
            self.left[dst] = previous.left[src];
            self.right[dst] = previous.right[src];
        }
        self.delay = previous.delay;
        self.prev_delay = previous.prev_delay;
        self.fade_pos = previous.fade_pos;
        self.fade_len = previous.fade_len;
        self.history_frames = previous.history_frames;
        self.set_delay_crossfaded(target, fade_frames);
        true
    }

    #[inline]
    pub(crate) fn process_sample(&mut self, left: f32, right: f32) -> [f32; 2] {
        let xl = if left.is_finite() { left } else { 0.0 };
        let xr = if right.is_finite() { right } else { 0.0 };
        if self.left.is_empty() {
            return [xl, xr];
        }
        let cap = self.left.len();
        self.left[self.write_pos] = xl;
        self.right[self.write_pos] = xr;
        // Keep playing the old tap until the new one has actual history.
        let history = self.history_frames;
        self.history_frames = (history + 1).min(self.max_delay);
        let old = || {
            if history < self.prev_delay {
                return [0.0; 2];
            }
            let pos = (self.write_pos + cap - self.prev_delay) & self.mask;
            [self.left[pos], self.right[pos]]
        };
        if history < self.delay {
            let out = if self.is_crossfading() {
                old()
            } else {
                [0.0; 2]
            };
            self.write_pos = (self.write_pos + 1) & self.mask;
            return out;
        }
        let cur_pos = (self.write_pos + cap - self.delay) & self.mask;
        let cur_l = self.left[cur_pos];
        let cur_r = self.right[cur_pos];
        let out = if self.fade_pos < self.fade_len {
            let [old_l, old_r] = old();
            self.fade_pos += 1;
            let t = f64::from(self.fade_pos) / f64::from(self.fade_len);
            let alpha = 0.5 * (1.0 - (PI * t).cos());
            let old_w = 1.0 - alpha;
            let mixed_l = (f64::from(old_l) * old_w + f64::from(cur_l) * alpha) as f32;
            let mixed_r = (f64::from(old_r) * old_w + f64::from(cur_r) * alpha) as f32;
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
            [mixed_l, mixed_r]
        } else {
            [cur_l, cur_r]
        };
        self.write_pos = (self.write_pos + 1) & self.mask;
        out
    }

    pub(crate) fn process_stereo_in_place(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.left.is_empty() {
            return;
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let [dl, dr] = self.process_sample(*l, *r);
            *l = dl;
            *r = dr;
        }
    }

    fn add_fixed_route(
        &mut self,
        sources: [&[f32]; 2],
        outputs: [&mut [f32]; 2],
        gains: [f32; 2],
        frames: usize,
    ) {
        let cap = self.left.len();
        let head = frames.min(self.delay);
        let read = (self.write_pos + cap - self.delay) & self.mask;
        let head_first = head.min(cap - read);
        let history_len = frames.min(cap);
        let history_start = frames - history_len;
        let write = self.write_pos.wrapping_add(history_start) & self.mask;
        let write_first = history_len.min(cap - write);

        let clean = |x: f32| if x.is_finite() { x } else { 0.0 };
        for (((ring, input), output), gain) in [&mut self.left, &mut self.right]
            .into_iter()
            .zip(sources)
            .zip(outputs)
            .zip(gains)
        {
            // A fixed tap reads old history before it reaches the current block.
            let (old, live) = output[..frames].split_at_mut(head);
            let (old_before_wrap, old_after_wrap) = old.split_at_mut(head_first);
            for (dst, &sample) in old_before_wrap
                .iter_mut()
                .zip(&ring[read..read + head_first])
            {
                *dst += sample * gain;
            }
            for (dst, &sample) in old_after_wrap.iter_mut().zip(&ring[..head - head_first]) {
                *dst += sample * gain;
            }
            for (dst, &sample) in live.iter_mut().zip(&input[..frames - head]) {
                *dst += clean(sample) * gain;
            }

            // Only inputs still in the ring when this call returns are observable.
            let (first, second) = input[history_start..frames].split_at(write_first);
            for (dst, &sample) in ring[write..write + write_first].iter_mut().zip(first) {
                *dst = clean(sample);
            }
            for (dst, &sample) in ring[..second.len()].iter_mut().zip(second) {
                *dst = clean(sample);
            }
        }
        self.write_pos = self.write_pos.wrapping_add(frames) & self.mask;
    }

    pub(crate) fn process_into_add(
        &mut self,
        src_left: &[f32],
        src_right: &[f32],
        dst_left: &mut [f32],
        dst_right: &mut [f32],
        gain_left: f32,
        gain_right: f32,
    ) {
        if self.left.is_empty() {
            for ((dl, dr), (&sl, &sr)) in dst_left
                .iter_mut()
                .zip(dst_right.iter_mut())
                .zip(src_left.iter().zip(src_right.iter()))
            {
                *dl += sl * gain_left;
                *dr += sr * gain_right;
            }
            return;
        }
        let frames = src_left
            .len()
            .min(src_right.len())
            .min(dst_left.len())
            .min(dst_right.len());
        if frames >= 16 && self.history_frames == self.max_delay && !self.is_crossfading() {
            self.add_fixed_route(
                [src_left, src_right],
                [dst_left, dst_right],
                [gain_left, gain_right],
                frames,
            );
            return;
        }
        for ((dl, dr), (&sl, &sr)) in dst_left
            .iter_mut()
            .zip(dst_right.iter_mut())
            .zip(src_left.iter().zip(src_right.iter()))
        {
            let [out_l, out_r] = self.process_sample(sl, sr);
            *dl += out_l * gain_left;
            *dr += out_r * gain_right;
        }
    }

    pub(crate) fn process_into_add_interleaved(
        &mut self,
        src_left: &[f32],
        src_right: &[f32],
        out: &mut [f32],
        gain_left: f32,
        gain_right: f32,
    ) {
        if self.left.is_empty() {
            for (frame, (&sl, &sr)) in out
                .chunks_exact_mut(2)
                .zip(src_left.iter().zip(src_right.iter()))
            {
                frame[0] += sl * gain_left;
                frame[1] += sr * gain_right;
            }
            return;
        }
        for (frame, (&sl, &sr)) in out
            .chunks_exact_mut(2)
            .zip(src_left.iter().zip(src_right.iter()))
        {
            let [out_l, out_r] = self.process_sample(sl, sr);
            frame[0] += out_l * gain_left;
            frame[1] += out_r * gain_right;
        }
    }
}

/// Real-time safe slot adoption across plan swaps (`Some<->Some`, `Some->None`, `None->Some`).
pub(crate) fn adopt_delay_slot<T: BorrowMut<PdcDelay>>(
    to: &mut Option<T>,
    from: &mut Option<T>,
    fade_frames: u32,
) {
    match (to.as_mut(), from.as_mut()) {
        (Some(new_d), Some(old_d)) => {
            new_d
                .borrow_mut()
                .adopt_with_fade(old_d.borrow_mut(), fade_frames);
        }
        (None, Some(_)) => {
            if let Some(mut old_d) = from.take() {
                old_d.borrow_mut().set_delay_crossfaded(0, fade_frames);
                *to = Some(old_d);
            }
        }
        (Some(new_d), None) => {
            new_d.borrow_mut().start_fade_from_zero(fade_frames);
        }
        (None, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::PdcDelay;

    #[test]
    fn fixed_routing_matches_the_scalar_output_and_history_through_transitions() {
        use purloom_dsp::DenormalGuard;

        fn pcm_bits(samples: &[f32]) -> Vec<u32> {
            samples.iter().map(|x| x.to_bits()).collect()
        }

        fn state(a: &PdcDelay, b: &PdcDelay) {
            assert_eq!(a.delay, b.delay);
            assert_eq!(a.prev_delay, b.prev_delay);
            assert_eq!(a.max_delay, b.max_delay);
            assert_eq!(a.mask, b.mask);
            assert_eq!(a.write_pos, b.write_pos);
            assert_eq!(a.history_frames, b.history_frames);
            assert_eq!(a.fade_pos, b.fade_pos);
            assert_eq!(a.fade_len, b.fade_len);
            assert_eq!(a.pending_fade, b.pending_fade);
            assert_eq!(pcm_bits(&a.left), pcm_bits(&b.left));
            assert_eq!(pcm_bits(&a.right), pcm_bits(&b.right));
        }

        let count = 1_061;
        let sample = |i: usize| match i % 17 {
            0 => -0.0,
            1 => 0.0,
            2 => f32::from_bits(1),
            3 => -f32::from_bits(1),
            4 => f32::NAN,
            5 => f32::INFINITY,
            6 => f32::NEG_INFINITY,
            _ => ((i * 23 % 219) as i32 - 109) as f32 / 128.0,
        };
        let input_l: Vec<_> = (0..count).map(sample).collect();
        let input_r: Vec<_> = (0..count).rev().map(sample).collect();
        for ftz in [false, true] {
            let _guard = ftz.then(DenormalGuard::enter);
            for (capacity, delay) in [
                (0, 0),
                (64, 0),
                (1, 1),
                (16, 16),
                (32, 32),
                (63, 63),
                (64, 16),
                (128, 128),
                (128, 48),
                (1024, 511),
                (1024, 729),
            ] {
                let seed = PdcDelay::with_capacity(capacity, delay);
                for phase in 0..4 {
                    let mut actual = seed.clone();
                    let mut scalar = seed.clone();
                    for tap in [&mut actual, &mut scalar] {
                        for _ in 0..37 {
                            tap.process_sample(-0.25, 0.75);
                        }
                        match phase {
                            1 => tap.reset(),
                            2 if capacity > 0 => tap.set_delay_crossfaded(capacity, 53),
                            3 if capacity > 0 => {
                                tap.set_delay_crossfaded(capacity ^ delay, 91);
                                tap.set_delay_crossfaded(delay, 35);
                            }
                            _ => {}
                        }
                    }
                    let lengths = [0, 1, 7, 16, 31, 32, 63, 127, 257, count, 11];
                    for length in lengths {
                        let gain_l = -0.8125;
                        let gain_r = if length % 2 == 0 { -0.0 } else { 0.375 };
                        let n = length.min(count);
                        let mut lhs: Vec<_> = (0..n)
                            .map(|i| if i % 2 == 0 { -0.0 } else { 0.5 })
                            .collect();
                        let mut rhs = lhs.clone();
                        let mut oracle_l = lhs.clone();
                        let mut oracle_r = rhs.clone();
                        actual.process_into_add(
                            &input_l[..n],
                            &input_r,
                            &mut lhs,
                            &mut rhs,
                            gain_l,
                            gain_r,
                        );
                        for i in 0..n {
                            let [l, r] = if scalar.left.is_empty() {
                                [input_l[i], input_r[i]]
                            } else {
                                scalar.process_sample(input_l[i], input_r[i])
                            };
                            oracle_l[i] += l * gain_l;
                            oracle_r[i] += r * gain_r;
                        }
                        for (value, want) in
                            lhs.iter().chain(&rhs).zip(oracle_l.iter().chain(&oracle_r))
                        {
                            if want.is_nan() {
                                assert!(value.is_nan());
                            } else {
                                assert_eq!(
                                    value.to_bits(),
                                    want.to_bits(),
                                    "delay={delay} phase={phase} n={n}"
                                );
                            }
                        }
                        state(&actual, &scalar);
                    }
                    for tap in [&mut actual, &mut scalar] {
                        tap.set_delay_crossfaded(delay / 2, 111);
                    }
                    let adopt_capacity = (capacity * 2).max(127);
                    let mut next = PdcDelay::with_capacity(adopt_capacity, delay / 3);
                    let mut oracle = next.clone();
                    assert!(next.adopt(&mut actual));
                    assert!(oracle.adopt(&mut scalar));
                    for i in 0..137 {
                        assert_eq!(
                            next.process_sample(input_l[i], input_r[i])
                                .map(f32::to_bits),
                            oracle
                                .process_sample(input_l[i], input_r[i])
                                .map(f32::to_bits),
                        );
                    }
                    state(&next, &oracle);
                }
            }
        }
    }

    #[test]
    fn pdc_delay_delays_by_exact_frame_count() {
        let mut delay = PdcDelay::new(5);
        let mut l = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let mut r = [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0];
        delay.process_stereo_in_place(&mut l, &mut r);
        assert_eq!(l, [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0]);
        assert_eq!(r, [0.0, 0.0, 0.0, 0.0, 0.0, 10.0, 20.0, 30.0]);
    }

    #[test]
    fn pdc_delay_reset_clears_state() {
        let mut delay = PdcDelay::new(3);
        let mut l = [1.0, 2.0, 3.0];
        let mut r = [1.0, 2.0, 3.0];
        delay.process_stereo_in_place(&mut l, &mut r);
        delay.reset();
        let mut z = [0.0, 0.0, 0.0];
        let mut zr = [0.0, 0.0, 0.0];
        delay.process_stereo_in_place(&mut z, &mut zr);
        assert_eq!(z, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn seek_followed_by_retargeting_cannot_revive_old_ring_data() {
        for target in [0, 1, 7, 64] {
            let mut tap = PdcDelay::with_capacity(64, 32);
            for _ in 0..256 {
                tap.process_sample(1.0, -1.0);
            }
            tap.reset();
            tap.set_delay_crossfaded(target, 16);
            for _ in 0..128 {
                assert_eq!(tap.process_sample(0.0, 0.0), [0.0; 2]);
            }
        }
    }

    #[test]
    fn pdc_delay_adopt_crossfades_without_hard_step_when_delay_changes() {
        // Warm up a 64-frame delay line with a smooth low-frequency sine wave.
        let mut old = PdcDelay::new(64);
        let freq = 2.0 * std::f32::consts::PI * 220.0 / 48_000.0;
        let mut out = Vec::new();
        for i in 0..256 {
            let s = (i as f32 * freq).sin();
            let [l, _] = old.process_sample(s, s);
            out.push(l);
        }

        // Grow delay from 64 -> 128 via adopt_with_fade and verify no step click.
        let mut grown = PdcDelay::new(128);
        assert!(grown.adopt_with_fade(&mut old, 128));
        assert!(grown.is_crossfading());
        for i in 256..640 {
            let s = (i as f32 * freq).sin();
            let [l, _] = grown.process_sample(s, s);
            out.push(l);
        }
        assert!(!grown.is_crossfading());

        // Shrink delay from 128 -> 32 via adopt_with_fade and verify no step click.
        let mut shrunk = PdcDelay::new(32);
        assert!(shrunk.adopt_with_fade(&mut grown, 128));
        assert!(shrunk.is_crossfading());
        for i in 640..1024 {
            let s = (i as f32 * freq).sin();
            let [l, _] = shrunk.process_sample(s, s);
            out.push(l);
        }
        assert!(!shrunk.is_crossfading());

        // Check max per-sample delta across both transitions (after initial warmup).
        let mut max_delta = 0.0_f32;
        for w in out[128..].windows(2) {
            max_delta = max_delta.max((w[1] - w[0]).abs());
        }
        assert!(
            max_delta < 0.08,
            "expected click-free raised-cosine transitions, max_delta={max_delta}"
        );
    }

    #[test]
    fn pdc_delay_in_place_crossfade_preserves_dc_unity() {
        let mut delay = PdcDelay::with_capacity(256, 32);
        for _ in 0..256 {
            delay.process_sample(0.75, -0.5);
        }
        delay.set_delay_crossfaded(160, 64);
        assert!(delay.is_crossfading());
        for _ in 0..128 {
            let [l, r] = delay.process_sample(0.75, -0.5);
            assert!((l - 0.75).abs() < 1e-6, "DC droop on L: {l}");
            assert!((r + 0.5).abs() < 1e-6, "DC droop on R: {r}");
        }
        assert!(!delay.is_crossfading());
    }

    #[test]
    fn pdc_delay_adopt_same_size_swaps_buffers_and_preserves_continuity() {
        let mut old = PdcDelay::new(64);
        for i in 0..128 {
            old.process_sample((i + 1) as f32 * 0.01, -((i + 1) as f32) * 0.01);
        }
        let old_left_ptr = old.left.as_ptr();
        let old_right_ptr = old.right.as_ptr();

        let mut fresh = PdcDelay::new(64);
        assert!(fresh.adopt_with_fade(&mut old, 128));
        assert!(!fresh.is_crossfading());
        assert_eq!(fresh.left.as_ptr(), old_left_ptr);
        assert_eq!(fresh.right.as_ptr(), old_right_ptr);

        let [l0, r0] = fresh.process_sample(1.29, -1.29);
        assert!((l0 - 0.65).abs() < 1e-6, "unexpected L: {l0}");
        assert!((r0 + 0.65).abs() < 1e-6, "unexpected R: {r0}");
    }
}
