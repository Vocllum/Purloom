use std::io::Read;

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler, WindowFunction};

use crate::wav::CHUNK_FRAMES;
use crate::{Error, Result, WavReader};

const SUB_CHUNK_FRAMES: usize = 2_048;
const FFT_SAFE_AMPLITUDE: f32 = 1.0e30;
const WIDE_READ_BYTES: usize = 64 * 1024;
const SAMPLE_BYTES: usize = 4;

pub fn resampled_frames(source_frames: u64, from_rate: u32, to_rate: u32) -> u64 {
    let scaled = u128::from(source_frames) * u128::from(to_rate);
    u64::try_from(scaled.div_ceil(u128::from(from_rate))).unwrap_or(u64::MAX)
}

/// Streams the reader's audio at `target_rate` into `sink` as interleaved chunks, reading non-finite input as 0.0 and limiting magnitudes to 1e30 when the rate changes; returns frames emitted.
pub fn resample_to_rate<R: Read>(
    reader: &mut WavReader<R>,
    target_rate: u32,
    sink: impl FnMut(&[f32]) -> Result<()>,
) -> Result<u64> {
    resample_channels(reader, target_rate, u16::MAX, sink)
}

/// Like `resample_to_rate`, but only the first `keep_channels` channels are resampled and handed to `sink`.
pub fn resample_channels<R: Read>(
    reader: &mut WavReader<R>,
    target_rate: u32,
    keep_channels: u16,
    mut sink: impl FnMut(&[f32]) -> Result<()>,
) -> Result<u64> {
    if target_rate == 0 {
        return Err(Error::Resample("target rate must be positive".to_owned()));
    }
    if keep_channels == 0 {
        return Err(Error::Resample(
            "at least one channel must be kept".to_owned(),
        ));
    }
    let spec = reader.spec();
    let source_channels = usize::from(spec.channels);
    let channels = source_channels.min(usize::from(keep_channels));
    let mut narrow = Narrow::new(source_channels, channels);
    if spec.sample_rate == target_rate {
        if channels == source_channels {
            return reader.stream(sink);
        }
        let mut chunk = vec![0.0; CHUNK_FRAMES * channels];
        let mut emitted = 0;
        loop {
            let frames = narrow.read(reader, &mut chunk)?;
            if frames == 0 {
                return Ok(emitted);
            }
            sink(&chunk[..frames * channels])?;
            emitted += frames as u64;
        }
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
            let frames = narrow.read(reader, &mut input[filled * channels..])?;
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

struct Narrow {
    source_channels: usize,
    channels: usize,
    wide: Vec<f32>,
}

impl Narrow {
    fn new(source_channels: usize, channels: usize) -> Self {
        let wide_frames = if channels < source_channels {
            (WIDE_READ_BYTES / (SAMPLE_BYTES * source_channels)).max(1)
        } else {
            0
        };
        Self {
            source_channels,
            channels,
            wide: vec![0.0; wide_frames * source_channels],
        }
    }

    fn read<R: Read>(&mut self, reader: &mut WavReader<R>, out: &mut [f32]) -> Result<usize> {
        if self.wide.is_empty() {
            return reader.read_frames(out);
        }
        let wanted = (out.len() / self.channels).min(self.wide.len() / self.source_channels);
        let frames = reader.read_frames(&mut self.wide[..wanted * self.source_channels])?;
        let kept = out.chunks_exact_mut(self.channels);
        for (kept, frame) in kept
            .zip(self.wide.chunks_exact(self.source_channels))
            .take(frames)
        {
            kept.copy_from_slice(&frame[..self.channels]);
        }
        Ok(frames)
    }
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
