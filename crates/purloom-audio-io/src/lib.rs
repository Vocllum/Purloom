//! WAV decoding, resampling to the project rate, waveform pyramids, and media import.

mod error;
mod wav;

pub use error::{Error, Result};
pub use wav::{SampleFormat, WavReader, WavSpec};
