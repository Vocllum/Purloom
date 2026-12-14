mod asset_store;
mod durability;
mod error;
mod import;
mod pcm;
mod pyramid;
mod recording;
mod recover_recording;
mod resample;
mod sidecar;
mod stretch;
mod transients;
mod warp_stream;
mod wav;
mod wav_writer;

pub use asset_store::{
    channels_dropped, needed_bytes, AssetFailure, AssetIntegrity, AssetProbeReport, AssetStore,
    VerifiedWav, DEFAULT_BUDGET_BYTES,
};
pub use durability::{
    atomic_write_bytes, atomic_write_bytes_with, atomic_write_stream_with,
    hash_regular_file_bounded, is_regular_non_symlink, NoopWriteHook, ParentDirectory, StagedTemp,
    WriteHook, WriteStep,
};
pub use error::{Error, Result};
#[doc(hidden)]
pub use import::import_counts;
pub use import::{import_wav, import_wav_into, ImportedWav};
pub use pcm::Pcm;
pub use purloom_core::{MAX_CHANNELS, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};
pub use pyramid::{
    build_pyramid, detect_transients_pcm, detect_transients_pyramid, Peak, PyramidBuilder,
    PyramidError, TransientConfig, TransientMarker, WaveformPyramid, LEAF_FRAMES,
};
pub use recording::{PreparedRecording, PublishedRecording, RecordingWav};
pub use recover_recording::recover_recording_into;
pub use resample::{resample_channels, resample_to_rate, resampled_frames};
pub use sidecar::{
    ContentDigest, IndexStatus, PutOutcome, RebuildReport, SidecarError, SidecarIntegrity,
    SidecarKind, SidecarRecord, SidecarVault, VaultProbeReport,
};
pub use stretch::{StretchFailure, StretchMap, WarpAnchor, WarpBoundary, WarpError, WarpMap};
pub use transients::{detect_transients_multiband, MultiBandTransientConfig};
pub use warp_stream::{WarpAlgorithm, WarpConfig, WarpSource, WarpStreamer};
pub use wav::{SampleFormat, WavReader, WavSpec};
pub use wav_writer::{encode_wav, Dither, OutputFormat, WavWriter, WriteReport};
