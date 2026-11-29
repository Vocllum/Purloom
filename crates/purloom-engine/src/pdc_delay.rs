/// Self-contained integer-frame pre-allocated stereo delay line for Plugin Delay Compensation (PDC).
#[derive(Clone, Debug)]
pub(crate) struct PdcDelay {
    delay: usize,
    mask: usize,
    write_pos: usize,
    left: Box<[f32]>,
    right: Box<[f32]>,
}

impl PdcDelay {
    pub(crate) fn new(delay_frames: u32) -> Self {
        let delay = delay_frames as usize;
        if delay == 0 {
            return Self {
                delay: 0,
                mask: 0,
                write_pos: 0,
                left: Box::new([]),
                right: Box::new([]),
            };
        }
        let cap = (delay + 1).next_power_of_two();
        Self {
            delay,
            mask: cap - 1,
            write_pos: 0,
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

    pub(crate) fn reset(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.write_pos = 0;
    }

    pub(crate) fn adopt(&mut self, previous: &mut Self) -> bool {
        if self.delay != previous.delay || self.left.len() != previous.left.len() {
            return false;
        }
        self.left.copy_from_slice(&previous.left);
        self.right.copy_from_slice(&previous.right);
        self.write_pos = previous.write_pos;
        true
    }

    #[inline]
    pub(crate) fn process_sample(&mut self, left: f32, right: f32) -> [f32; 2] {
        if self.delay == 0 {
            return [left, right];
        }
        let cap = self.left.len();
        let read_pos = (self.write_pos + cap - self.delay) & self.mask;
        let out = [self.left[read_pos], self.right[read_pos]];
        self.left[self.write_pos] = if left.is_finite() { left } else { 0.0 };
        self.right[self.write_pos] = if right.is_finite() { right } else { 0.0 };
        self.write_pos = (self.write_pos + 1) & self.mask;
        out
    }

    pub(crate) fn process_stereo_in_place(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.delay == 0 {
            return;
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let [dl, dr] = self.process_sample(*l, *r);
            *l = dl;
            *r = dr;
        }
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
        if self.delay == 0 {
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
        if self.delay == 0 {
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

#[cfg(test)]
mod tests {
    use super::PdcDelay;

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
}
