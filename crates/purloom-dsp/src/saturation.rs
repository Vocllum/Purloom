use crate::dynamics::{finite, flush_tiny};
use crate::sample_rate::validated;
use crate::units::db_to_gain;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Oversampling {
    X1,
    X2,
    X4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaturationCurve {
    Tanh,
    SoftAlgebraic,
    Cubic,
    HardClip,
}

// Kaiser-windowed 23-tap halfband FIR (M=6, beta=8.5, >83 dB stopband, exact 0.5 branch sum).
const OUTER_COEFFS: [f64; 6] = [
    -8.471_158_929_995_273e-5,
    2.550_239_303_592_846e-3,
    -1.490_856_567_071_626e-2,
    5.339_882_045_002_157_5e-2,
    -1.568_482_405_850_905_3e-1,
    6.158_924_580_914_923e-1,
];

// Kaiser-windowed 15-tap halfband FIR (M=4, beta=7.2, >75 dB upper alias band, 0.5 branch sum).
const INNER_COEFFS: [f64; 4] = [
    -4.481_486_554_038_577e-4,
    1.769_600_286_204_608_6e-2,
    -1.116_869_105_441_658_4e-1,
    5.944_390_563_375_236e-1,
];

#[derive(Clone, Copy, Debug, PartialEq)]
struct HalfbandUpOuter {
    buf: [f64; 12],
}

impl Default for HalfbandUpOuter {
    fn default() -> Self {
        Self { buf: [0.0; 12] }
    }
}

impl HalfbandUpOuter {
    fn reset(&mut self) {
        self.buf = [0.0; 12];
    }

    fn process(&mut self, x: f64) -> (f64, f64) {
        self.buf.copy_within(0..11, 1);
        self.buf[0] = x;
        let mut y0 = 0.0;
        for (p, &c) in OUTER_COEFFS.iter().enumerate() {
            y0 += c * (self.buf[p] + self.buf[11 - p]);
        }
        (y0, self.buf[5])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct HalfbandDownOuter {
    b0: [f64; 12],
    b1: [f64; 7],
}

impl Default for HalfbandDownOuter {
    fn default() -> Self {
        Self {
            b0: [0.0; 12],
            b1: [0.0; 7],
        }
    }
}

impl HalfbandDownOuter {
    fn reset(&mut self) {
        self.b0 = [0.0; 12];
        self.b1 = [0.0; 7];
    }

    fn process(&mut self, w0: f64, w1: f64) -> f64 {
        self.b0.copy_within(0..11, 1);
        self.b0[0] = w0;
        self.b1.copy_within(0..6, 1);
        self.b1[0] = w1;
        let mut sum = 0.0;
        for (p, &c) in OUTER_COEFFS.iter().enumerate() {
            sum += 0.5 * c * (self.b0[p] + self.b0[11 - p]);
        }
        0.5 * self.b1[6] + sum
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct HalfbandUpInner {
    buf: [f64; 8],
}

impl Default for HalfbandUpInner {
    fn default() -> Self {
        Self { buf: [0.0; 8] }
    }
}

impl HalfbandUpInner {
    fn reset(&mut self) {
        self.buf = [0.0; 8];
    }

    fn process(&mut self, x: f64) -> (f64, f64) {
        self.buf.copy_within(0..7, 1);
        self.buf[0] = x;
        let mut y0 = 0.0;
        for (p, &c) in INNER_COEFFS.iter().enumerate() {
            y0 += c * (self.buf[p] + self.buf[7 - p]);
        }
        (y0, self.buf[3])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct HalfbandDownInner {
    b0: [f64; 8],
    b1: [f64; 5],
}

impl Default for HalfbandDownInner {
    fn default() -> Self {
        Self {
            b0: [0.0; 8],
            b1: [0.0; 5],
        }
    }
}

impl HalfbandDownInner {
    fn reset(&mut self) {
        self.b0 = [0.0; 8];
        self.b1 = [0.0; 5];
    }

    fn process(&mut self, w0: f64, w1: f64) -> f64 {
        self.b0.copy_within(0..7, 1);
        self.b0[0] = w0;
        self.b1.copy_within(0..4, 1);
        self.b1[0] = w1;
        let mut sum = 0.0;
        for (p, &c) in INNER_COEFFS.iter().enumerate() {
            sum += 0.5 * c * (self.b0[p] + self.b0[7 - p]);
        }
        0.5 * self.b1[4] + sum
    }
}

fn eval_curve(curve: SaturationCurve, x: f64) -> f64 {
    match curve {
        SaturationCurve::Tanh => x.tanh(),
        SaturationCurve::SoftAlgebraic => x / (1.0 + x * x).sqrt(),
        SaturationCurve::Cubic => {
            if x.abs() <= 1.5 {
                x - (4.0 / 27.0) * x * x * x
            } else {
                x.signum()
            }
        }
        SaturationCurve::HardClip => x.clamp(-1.0, 1.0),
    }
}

/// Zero-allocation polyphase FIR oversampled waveshaper with latency-matched dry/wet mix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saturator {
    oversampling: Oversampling,
    curve: SaturationCurve,
    drive_gain: f64,
    bias: f64,
    bias_offset: f64,
    output_gain: f64,
    mix: f64,
    dc_block: bool,
    dc_r: f64,
    dc_x1: f64,
    dc_y1: f64,
    up_outer: HalfbandUpOuter,
    down_outer: HalfbandDownOuter,
    up_inner: HalfbandUpInner,
    down_inner: HalfbandDownInner,
    inner_z1: f64,
    dry_ring: [f32; 16],
    dry_write: usize,
}

impl Default for Saturator {
    fn default() -> Self {
        let mut sat = Self {
            oversampling: Oversampling::X2,
            curve: SaturationCurve::Tanh,
            drive_gain: 1.0,
            bias: 0.0,
            bias_offset: 0.0,
            output_gain: 1.0,
            mix: 1.0,
            dc_block: true,
            dc_r: 0.0,
            dc_x1: 0.0,
            dc_y1: 0.0,
            up_outer: HalfbandUpOuter::default(),
            down_outer: HalfbandDownOuter::default(),
            up_inner: HalfbandUpInner::default(),
            down_inner: HalfbandDownInner::default(),
            inner_z1: 0.0,
            dry_ring: [0.0; 16],
            dry_write: 0,
        };
        sat.set(
            Oversampling::X2,
            SaturationCurve::Tanh,
            0.0,
            0.0,
            0.0,
            1.0,
            48_000.0,
        );
        sat
    }
}

impl Saturator {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        oversampling: Oversampling,
        curve: SaturationCurve,
        drive_db: f32,
        bias: f32,
        output_db: f32,
        mix: f32,
        sample_rate: f32,
    ) {
        let rate = validated(sample_rate);
        if oversampling != self.oversampling {
            self.oversampling = oversampling;
            self.reset_paths();
        }
        self.curve = curve;
        let drive_clamped = finite(drive_db, 0.0).clamp(-24.0, 48.0);
        let output_clamped = finite(output_db, 0.0).clamp(-48.0, 24.0);
        self.drive_gain = f64::from(db_to_gain(drive_clamped));
        self.bias = f64::from(finite(bias, 0.0).clamp(-1.0, 1.0));
        self.bias_offset = eval_curve(curve, self.bias);
        self.output_gain = f64::from(db_to_gain(output_clamped));
        self.mix = f64::from(finite(mix, 1.0).clamp(0.0, 1.0));
        self.dc_r = (-std::f64::consts::TAU * 5.0 / f64::from(rate)).exp();
    }

    pub fn set_dc_block(&mut self, enabled: bool) {
        if self.dc_block != enabled {
            self.dc_block = enabled;
            self.dc_x1 = 0.0;
            self.dc_y1 = 0.0;
        }
    }

    pub fn latency_frames(&self) -> u32 {
        match self.oversampling {
            Oversampling::X1 => 0,
            Oversampling::X2 => 11,
            Oversampling::X4 => 15,
        }
    }

    pub fn reset(&mut self) {
        self.reset_paths();
        self.dc_x1 = 0.0;
        self.dc_y1 = 0.0;
    }

    fn reset_paths(&mut self) {
        self.up_outer.reset();
        self.down_outer.reset();
        self.up_inner.reset();
        self.down_inner.reset();
        self.inner_z1 = 0.0;
        self.dry_ring = [0.0; 16];
        self.dry_write = 0;
    }

    #[inline]
    fn shape(&self, x: f64) -> f64 {
        eval_curve(self.curve, x * self.drive_gain + self.bias) - self.bias_offset
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let clean_in = flush_tiny(finite(input, 0.0));
        self.dry_ring[self.dry_write] = clean_in;
        let lat = self.latency_frames() as usize;
        let dry = self.dry_ring[(self.dry_write + 16 - lat) & 15];
        self.dry_write = (self.dry_write + 1) & 15;

        let x = f64::from(clean_in);
        let wet = match self.oversampling {
            Oversampling::X1 => self.shape(x),
            Oversampling::X2 => {
                let (u0, u1) = self.up_outer.process(x);
                self.down_outer.process(self.shape(u0), self.shape(u1))
            }
            Oversampling::X4 => {
                let (u0, u1) = self.up_outer.process(x);
                let (v00, v01) = self.up_inner.process(u0);
                let d0 = self.down_inner.process(self.shape(v00), self.shape(v01));
                let w0 = self.inner_z1;
                self.inner_z1 = d0;
                let (v10, v11) = self.up_inner.process(u1);
                let d1 = self.down_inner.process(self.shape(v10), self.shape(v11));
                let w1 = self.inner_z1;
                self.inner_z1 = d1;
                self.down_outer.process(w0, w1)
            }
        };

        let blocked = if self.dc_block {
            let y = wet - self.dc_x1 + self.dc_r * self.dc_y1;
            self.dc_x1 = if wet.is_finite() && wet.abs() >= 1.0e-30 {
                wet
            } else {
                0.0
            };
            self.dc_y1 = if y.is_finite() && y.abs() >= 1.0e-30 {
                y
            } else {
                0.0
            };
            self.dc_y1
        } else {
            wet
        };

        let wet_scaled = blocked * self.output_gain;
        let out = f64::from(dry) * (1.0 - self.mix) + wet_scaled * self.mix;
        flush_tiny(finite(out as f32, 0.0))
    }

    pub fn process_block(&mut self, buffer: &mut [f32]) {
        for sample in buffer.iter_mut() {
            *sample = self.process(*sample);
        }
    }
}

/// Stereo pair of independent polyphase oversampled saturators.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StereoSaturator {
    left: Saturator,
    right: Saturator,
}

impl StereoSaturator {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        oversampling: Oversampling,
        curve: SaturationCurve,
        drive_db: f32,
        bias: f32,
        output_db: f32,
        mix: f32,
        sample_rate: f32,
    ) {
        self.left.set(
            oversampling,
            curve,
            drive_db,
            bias,
            output_db,
            mix,
            sample_rate,
        );
        self.right.set(
            oversampling,
            curve,
            drive_db,
            bias,
            output_db,
            mix,
            sample_rate,
        );
    }

    pub fn set_dc_block(&mut self, enabled: bool) {
        self.left.set_dc_block(enabled);
        self.right.set_dc_block(enabled);
    }

    pub fn latency_frames(&self) -> u32 {
        self.left.latency_frames()
    }

    pub fn reset(&mut self) {
        self.left.reset();
        self.right.reset();
    }

    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        (self.left.process(left), self.right.process(right))
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        self.left.process_block(&mut left[..frames]);
        self.right.process_block(&mut right[..frames]);
    }
}
