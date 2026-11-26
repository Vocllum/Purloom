mod asset_store;
mod error;
mod import;
mod pcm;
mod pyramid;
mod recording;
mod resample;
mod stretch;
mod wav;
mod wav_writer;

pub use asset_store::{
    channels_dropped, needed_bytes, AssetFailure, AssetStore, VerifiedWav, DEFAULT_BUDGET_BYTES,
};
pub use error::{Error, Result};
#[doc(hidden)]
pub use import::import_counts;
pub use import::{import_wav, import_wav_into, ImportedWav};
pub use pcm::Pcm;
pub use purloom_core::{MAX_CHANNELS, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};
pub use pyramid::{
    build_pyramid, Peak, PyramidBuilder, PyramidError, WaveformPyramid, LEAF_FRAMES,
};
pub use recording::{PreparedRecording, PublishedRecording, RecordingWav};
pub use resample::{resample_channels, resample_to_rate, resampled_frames};
pub use stretch::{StretchFailure, StretchMap};
pub use wav::{SampleFormat, WavReader, WavSpec};
pub use wav_writer::{encode_wav, Dither, OutputFormat, WavWriter, WriteReport};
