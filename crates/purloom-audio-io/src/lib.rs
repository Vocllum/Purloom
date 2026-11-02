//! WAV decoding, resampling to the project rate, waveform pyramids, and media import.

mod error;
mod import;
mod pyramid;
mod resample;
mod wav;

pub use error::{Error, Result};
pub use import::{import_wav, ImportedWav};
pub use pyramid::{Peak, PyramidBuilder, WaveformPyramid, LEAF_FRAMES};
pub use resample::{project_frames, resample_to_project_rate};
pub use wav::{SampleFormat, WavReader, WavSpec};
