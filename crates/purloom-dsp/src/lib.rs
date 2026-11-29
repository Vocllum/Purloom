mod allpass;
mod audio_rate_interp;
mod biquad;
mod chorus_flanger;
mod comb;
mod compressor;
mod delay;
pub mod denormal;
mod dynamics;
mod envelope;
mod eq;
mod fdn_reverb;
mod filter;
mod lfo;
mod limiter;
mod mid_side;
mod mix;
mod oscillator;
mod pdc_delay;
mod reverb;
pub mod sample_rate;
mod saturation;
mod smooth;
mod soft_knee_compressor;
mod stereo_delay;
mod units;

pub use audio_rate_interp::{
    catmull_rom, cubic_hermite, render_slope, AudioRateCubic, AudioRateRamp, AudioRateSmoother,
    LinearSlope,
};
pub use chorus_flanger::{ChorusFlanger, ModDelayMode};
pub use compressor::Compressor;
pub use delay::DelayLine;
pub use denormal::DenormalGuard;
pub use envelope::{Adsr, AdsrStage};
pub use eq::PeakingEq;
pub use fdn_reverb::FdnReverb;
pub use filter::{Svf, SvfOutput};
pub use lfo::{Lfo, LfoShape};
pub use limiter::TruePeakLimiter;
pub use mid_side::{ms_decode, ms_encode, MidSide};
pub use oscillator::{Oscillator, Waveform};
pub use pdc_delay::{DryWetMix, LatencyMatchedBypass, PdcDelayLine, StereoPdcDelayLine};
pub use reverb::Reverb;
pub use saturation::{Oversampling, SaturationCurve, Saturator, StereoSaturator};
pub use smooth::{OnePole, Ramp};
pub use soft_knee_compressor::{DetectionMode, SoftKneeCompressor};
pub use stereo_delay::{NoteDivision, StereoDelay};
pub use units::{db_to_gain, equal_power_pan, gain_to_db, midi_to_hz, SILENCE_DB};

pub use allpass::Allpass;
pub use biquad::{Biquad, BiquadCoefficients};
pub use comb::Comb;
pub use dynamics::{GainComputer, PeakFollower};
pub use mix::{apply_gain, WetDry};

mod drum_machine;
mod fm_synth;
mod wavetable;

pub use drum_machine::{DrumMachine, DrumPad, DrumPadParams, DRUM_BASE_NOTE, DRUM_PADS};
pub use fm_synth::{FmAlgorithm, FmOperatorParams, FmVoice, FM_OPERATORS};
pub use wavetable::{
    WavetableBank, WavetableOsc, WAVETABLE_FRAMES_PER_BANK, WAVETABLE_MAX_UNISON,
    WAVETABLE_MIP_LEVELS, WAVETABLE_SIZE,
};
