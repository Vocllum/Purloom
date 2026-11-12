use std::io::Read;

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler, WindowFunction};

use crate::wav::CHUNK_FRAMES;
use crate::{Error, Result, WavReader};

const SUB_CHUNK_FRAMES: usize = 2_048;
const FFT_SAFE_AMPLITUDE: f32 = 1.0e30;

pub fn resampled_frames(source_frames: u64, from_rate: u32, to_rate: u32) -> u64 {
    let scaled = u128::from(source_frames) * u128::from(to_rate);
    u64::try_from(scaled.div_ceil(u128::from(from_rate))).unwrap_or(u64::MAX)
}

/// Streams the reader's audio at `target_rate` into `sink` as interleaved chunks, reading non-finite input as 0.0 and limiting magnitudes to 1e30 when the rate changes; returns frames emitted.
pub fn resample_to_rate<R: Read>(
    reader: &mut WavReader<R>,
    target_rate: u32,
    mut sink: impl FnMut(&[f32]) -> Result<()>,
) -> Result<u64> {
    if target_rate == 0 {
        return Err(Error::Resample("target rate must be positive".to_owned()));
    }
    let spec = reader.spec();
    let channels = usize::from(spec.channels);
    if spec.sample_rate == target_rate {
        return reader.stream(sink);
    }

    let target = resampled_frames(spec.frames, spec.sample_rate, target_rate);
    let mut resampler = fft_resampler(spec.sample_rate, target_rate, channels)?;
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
            for sample in &mut input[filled * channels..(filled + frames) * channels] {
                *sample = fft_safe(*sample);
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

fn fft_safe(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-FFT_SAFE_AMPLITUDE, FFT_SAFE_AMPLITUDE)
    } else {
        0.0
    }
}

fn fft_resampler(source_rate: u32, target_rate: u32, channels: usize) -> Result<Fft<f32>> {
    let source_rate = source_rate as usize;
    let target_rate = target_rate as usize;
    let gcd = greatest_common_divisor(source_rate, target_rate);
    let min_in = source_rate / gcd;
    let min_out = target_rate / gcd;
    let blocks = even_block_count(min_in.min(min_out));
    let sub_chunk = blocks * min_in;
    let sub_chunks = (CHUNK_FRAMES / sub_chunk).max(1);
    Fft::new_custom(
        source_rate,
        target_rate,
        sub_chunk * sub_chunks,
        sub_chunks,
        channels,
        WindowFunction::BlackmanHarris2,
        FixedSync::Input,
    )
    .map_err(|error| Error::Resample(error.to_string()))
}

fn even_block_count(smaller_side: usize) -> usize {
    SUB_CHUNK_FRAMES.div_ceil(smaller_side).next_multiple_of(2)
}

fn greatest_common_divisor(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}
