use crate::dynamics::{finite, flush_tiny};
use crate::units::{db_to_gain, SILENCE_DB};

pub fn ms_encode(left: f32, right: f32) -> (f32, f32) {
    let left = finite(left, 0.0);
    let right = finite(right, 0.0);
    let half_l = 0.5 * left;
    let half_r = 0.5 * right;
    (
        flush_tiny(finite(half_l + half_r, 0.0)),
        flush_tiny(finite(half_l - half_r, 0.0)),
    )
}

pub fn ms_decode(mid: f32, side: f32) -> (f32, f32) {
    let mid = finite(mid, 0.0);
    let side = finite(side, 0.0);
    (
        flush_tiny(finite(mid + side, 0.0)),
        flush_tiny(finite(mid - side, 0.0)),
    )
}

/// Zero-latency 0.5-scaled mid-side width and balance matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MidSide {
    width: f32,
    mid_gain: f32,
    side_gain: f32,
    left_trim: f32,
    right_trim: f32,
}

impl Default for MidSide {
    fn default() -> Self {
        Self {
            width: 1.0,
            mid_gain: 1.0,
            side_gain: 1.0,
            left_trim: 1.0,
            right_trim: 1.0,
        }
    }
}

impl MidSide {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, width: f32, mid_gain_db: f32, side_gain_db: f32, balance: f32) {
        let mid_db = finite(mid_gain_db, 0.0).clamp(SILENCE_DB, 24.0);
        let side_db = finite(side_gain_db, 0.0).clamp(SILENCE_DB, 24.0);
        self.set_linear(width, db_to_gain(mid_db), db_to_gain(side_db), balance);
    }

    pub fn set_linear(&mut self, width: f32, mid_gain: f32, side_gain: f32, balance: f32) {
        self.width = finite(width, 1.0).clamp(0.0, 4.0);
        self.mid_gain = finite(mid_gain, 1.0).clamp(0.0, 16.0);
        self.side_gain = finite(side_gain, 1.0).clamp(0.0, 16.0);
        let bal = finite(balance, 0.0).clamp(-1.0, 1.0);
        self.left_trim = (1.0 - bal).min(1.0);
        self.right_trim = (1.0 + bal).min(1.0);
    }

    pub fn latency_frames(&self) -> u32 {
        0
    }

    pub fn reset(&mut self) {}

    pub fn process_frame(&self, left: f32, right: f32) -> (f32, f32) {
        let l = f64::from(finite(left, 0.0));
        let r = f64::from(finite(right, 0.0));
        let mid = 0.5 * (l + r) * f64::from(self.mid_gain);
        let side = 0.5 * (l - r) * f64::from(self.side_gain) * f64::from(self.width);
        let out_l = (mid + side) * f64::from(self.left_trim);
        let out_r = (mid - side) * f64::from(self.right_trim);
        (
            flush_tiny(finite(out_l as f32, 0.0)),
            flush_tiny(finite(out_r as f32, 0.0)),
        )
    }

    pub fn process_block(&self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        for (l, r) in left[..frames].iter_mut().zip(right[..frames].iter_mut()) {
            let (out_l, out_r) = self.process_frame(*l, *r);
            *l = out_l;
            *r = out_r;
        }
    }
}
