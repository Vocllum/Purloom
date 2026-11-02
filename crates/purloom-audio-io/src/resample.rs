use std::io::Read;

use purloom_core::SAMPLE_RATE;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};

use crate::{Error, Result, WavReader};

const CHUNK_FRAMES: usize = 4_096;

pub fn project_frames(source_frames: u64, source_rate: u32) -> u64 {
    let scaled = u128::from(source_frames) * u128::from(SAMPLE_RATE);
    let rate = u128::from(source_rate);
    u64::try_from(scaled.div_ceil(rate)).unwrap_or(u64::MAX)
}

/// Streams the reader's audio at the project rate into `sink` as interleaved chunks; returns frames emitted.
pub fn resample_to_project_rate<R: Read>(
    reader: &mut WavReader<R>,
    mut sink: impl FnMut(&[f32]) -> Result<()>,
) -> Result<u64> {
    let spec = reader.spec();
    let channels = usize::from(spec.channels);
    if spec.sample_rate == SAMPLE_RATE {
        let mut buffer = vec![0.0; CHUNK_FRAMES * channels];
        let mut emitted = 0;
        loop {
            let frames = reader.read_frames(&mut buffer)?;
            if frames == 0 {
                return Ok(emitted);
            }
            sink(&buffer[..frames * channels])?;
            emitted += frames as u64;
        }
    }

    let target = project_frames(spec.frames, spec.sample_rate);
    let mut resampler = Fft::<f32>::new(
        spec.sample_rate as usize,
        SAMPLE_RATE as usize,
        CHUNK_FRAMES,
        channels,
        FixedSync::Input,
    )
    .map_err(|error| Error::Resample(error.to_string()))?;
    let input_frames = resampler.input_frames_max();
    let output_frames = resampler.output_frames_max();
    let mut input = vec![0.0; input_frames * channels];
    let mut output = vec![0.0; output_frames * channels];
    let mut to_skip = resampler.output_delay() as u64;
    let mut emitted = 0;
    let mut input_done = false;

    while emitted < target {
        let mut filled = 0;
        while !input_done && filled < resampler.input_frames_next() {
            let frames = reader.read_frames(&mut input[filled * channels..])?;
            if frames == 0 {
                input_done = true;
            }
            filled += frames;
        }
        let indexing = Indexing {
            input_offset: 0,
            output_offset: 0,
            partial_len: input_done.then_some(filled),
            active_channels_mask: None,
        };
        let input_adapter = InterleavedSlice::new(&input, channels, input_frames)
            .map_err(|error| Error::Resample(error.to_string()))?;
        let mut output_adapter = InterleavedSlice::new_mut(&mut output, channels, output_frames)
            .map_err(|error| Error::Resample(error.to_string()))?;
        let (_, produced) = resampler
            .process_into_buffer(&input_adapter, &mut output_adapter, Some(&indexing))
            .map_err(|error| Error::Resample(error.to_string()))?;

        let skipped = to_skip.min(produced as u64);
        to_skip -= skipped;
        let available = produced as u64 - skipped;
        let take = available.min(target - emitted);
        if take > 0 {
            let start = skipped as usize * channels;
            sink(&output[start..start + take as usize * channels])?;
            emitted += take;
        }
    }
    Ok(emitted)
}
