use std::io::{self, Read};

use purloom_core::{MAX_CHANNELS, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};

use crate::{Error, Result};

const FORMAT_PCM: u16 = 0x0001;
const FORMAT_IEEE_FLOAT: u16 = 0x0003;
const FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SUBFORMAT_GUID_TAIL: [u8; 14] = [
    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
const FMT_EXTENSIBLE_BYTES: u32 = 40;
const READ_CHUNK_BYTES: usize = 64 * 1024;
pub(crate) const CHUNK_FRAMES: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    Int16,
    Int24,
    Int32,
    Float32,
}

impl SampleFormat {
    fn bytes(self) -> usize {
        match self {
            Self::Int16 => 2,
            Self::Int24 => 3,
            Self::Int32 | Self::Float32 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavSpec {
    pub channels: u16,
    pub sample_rate: u32,
    pub format: SampleFormat,
    pub frames: u64,
}

pub struct WavReader<R> {
    inner: R,
    spec: WavSpec,
    remaining_frames: u64,
    remainder_bytes: usize,
    bytes: Vec<u8>,
}

impl<R> std::fmt::Debug for WavReader<R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WavReader")
            .field("spec", &self.spec)
            .field("remaining_frames", &self.remaining_frames)
            .finish_non_exhaustive()
    }
}

impl<R: Read> WavReader<R> {
    pub fn new(mut inner: R) -> Result<Self> {
        let mut riff = [0; 12];
        read_header(&mut inner, &mut riff)?;
        if &riff[0..4] != b"RIFF" {
            return Err(Error::Malformed("missing RIFF signature"));
        }
        if &riff[8..12] != b"WAVE" {
            return Err(Error::Malformed("RIFF form is not WAVE"));
        }

        let mut format = None;
        loop {
            let mut header = [0; 8];
            read_header(&mut inner, &mut header)?;
            let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
            match &header[0..4] {
                b"fmt " => {
                    format = Some(parse_format(&mut inner, size)?);
                }
                b"data" => {
                    let (channels, sample_rate, sample_format) =
                        format.ok_or(Error::Malformed("data chunk before fmt chunk"))?;
                    let block_align = u64::from(channels) * sample_format.bytes() as u64;
                    let spec = WavSpec {
                        channels,
                        sample_rate,
                        format: sample_format,
                        frames: u64::from(size) / block_align,
                    };
                    return Ok(Self {
                        inner,
                        spec,
                        remaining_frames: spec.frames,
                        remainder_bytes: (u64::from(size) % block_align) as usize,
                        bytes: Vec::new(),
                    });
                }
                _ => skip(&mut inner, u64::from(size) + u64::from(size & 1))?,
            }
        }
    }

    pub fn spec(&self) -> WavSpec {
        self.spec
    }

    pub(crate) fn stream(&mut self, mut sink: impl FnMut(&[f32]) -> Result<()>) -> Result<u64> {
        let channels = usize::from(self.spec.channels);
        let mut buffer = vec![0.0; CHUNK_FRAMES * channels];
        let mut emitted = 0;
        loop {
            let frames = self.read_frames(&mut buffer)?;
            if frames == 0 {
                return Ok(emitted);
            }
            sink(&buffer[..frames * channels])?;
            emitted += frames as u64;
        }
    }

    /// Fills `out` with interleaved samples; returns frames written, 0 at the end of data; a buffer smaller than one frame is an error.
    pub fn read_frames(&mut self, out: &mut [f32]) -> Result<usize> {
        let channels = usize::from(self.spec.channels);
        if out.len() < channels {
            return Err(Error::BufferTooSmall {
                samples: out.len(),
                channels: self.spec.channels,
            });
        }
        let frame_bytes = channels * self.spec.format.bytes();
        let capacity = (out.len() / channels).min((READ_CHUNK_BYTES / frame_bytes).max(1));
        let frames = capacity.min(usize::try_from(self.remaining_frames).unwrap_or(usize::MAX));
        if frames == 0 {
            if self.remainder_bytes > 0 {
                self.bytes.resize(self.remainder_bytes, 0);
                read_data(&mut self.inner, &mut self.bytes)?;
                self.remainder_bytes = 0;
            }
            return Ok(0);
        }
        self.bytes.resize(frames * frame_bytes, 0);
        read_data(&mut self.inner, &mut self.bytes)?;
        convert(self.spec.format, &self.bytes, &mut out[..frames * channels]);
        self.remaining_frames -= frames as u64;
        Ok(frames)
    }
}

fn convert(format: SampleFormat, bytes: &[u8], out: &mut [f32]) {
    match format {
        SampleFormat::Int16 => {
            for (sample, raw) in out.iter_mut().zip(bytes.chunks_exact(2)) {
                *sample = f32::from(i16::from_le_bytes([raw[0], raw[1]])) / 32_768.0;
            }
        }
        SampleFormat::Int24 => {
            for (sample, raw) in out.iter_mut().zip(bytes.chunks_exact(3)) {
                let value = i32::from_le_bytes([0, raw[0], raw[1], raw[2]]) >> 8;
                *sample = value as f32 / 8_388_608.0;
            }
        }
        SampleFormat::Int32 => {
            for (sample, raw) in out.iter_mut().zip(bytes.chunks_exact(4)) {
                let value = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                *sample = (f64::from(value) / 2_147_483_648.0) as f32;
            }
        }
        SampleFormat::Float32 => {
            for (sample, raw) in out.iter_mut().zip(bytes.chunks_exact(4)) {
                *sample = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            }
        }
    }
}

fn parse_format(inner: &mut impl Read, size: u32) -> Result<(u16, u32, SampleFormat)> {
    if size < 16 {
        return Err(Error::Malformed("fmt chunk shorter than 16 bytes"));
    }
    let kept = size.min(FMT_EXTENSIBLE_BYTES);
    let mut fmt = vec![0; kept as usize];
    read_header(inner, &mut fmt)?;
    skip(inner, u64::from(size - kept) + u64::from(size & 1))?;
    let field16 = |offset: usize| u16::from_le_bytes([fmt[offset], fmt[offset + 1]]);
    let mut format_tag = field16(0);
    let channels = field16(2);
    let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let block_align = field16(12);
    let bits_per_sample = field16(14);
    let mut valid_bits = bits_per_sample;

    if format_tag == FORMAT_EXTENSIBLE {
        if fmt.len() < 40 {
            return Err(Error::Malformed(
                "extensible fmt chunk shorter than 40 bytes",
            ));
        }
        if fmt[26..40] != SUBFORMAT_GUID_TAIL {
            return Err(Error::UnsupportedFormat {
                format_tag,
                bits_per_sample,
            });
        }
        if field16(16) < 22 {
            return Err(Error::Malformed(
                "extensible fmt extension shorter than 22 bytes",
            ));
        }
        valid_bits = field16(18);
        format_tag = field16(24);
    }

    let format = match (format_tag, bits_per_sample) {
        (FORMAT_PCM, 16) => SampleFormat::Int16,
        (FORMAT_PCM, 24) => SampleFormat::Int24,
        (FORMAT_PCM, 32) => SampleFormat::Int32,
        (FORMAT_IEEE_FLOAT, 32) => SampleFormat::Float32,
        _ => {
            return Err(Error::UnsupportedFormat {
                format_tag,
                bits_per_sample,
            })
        }
    };
    let valid_bits_ok = match format {
        SampleFormat::Float32 => valid_bits == 32,
        _ => (1..=bits_per_sample).contains(&valid_bits),
    };
    if !valid_bits_ok {
        return Err(Error::Malformed(
            "valid bits do not fit the sample container",
        ));
    }
    if channels == 0 {
        return Err(Error::Malformed("zero channels"));
    }
    if channels > MAX_CHANNELS {
        return Err(Error::UnsupportedChannelCount { channels });
    }
    if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
        return Err(Error::UnsupportedSampleRate { sample_rate });
    }
    if usize::from(block_align) != usize::from(channels) * format.bytes() {
        return Err(Error::Malformed(
            "block align does not match channels and sample size",
        ));
    }
    Ok((channels, sample_rate, format))
}

fn read_data(inner: &mut impl Read, buffer: &mut [u8]) -> Result<()> {
    inner.read_exact(buffer).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Error::Truncated
        } else {
            Error::Io(error)
        }
    })
}

fn read_header(inner: &mut impl Read, buffer: &mut [u8]) -> Result<()> {
    inner.read_exact(buffer).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Error::Malformed("header ends early")
        } else {
            Error::Io(error)
        }
    })
}

fn skip(inner: &mut impl Read, bytes: u64) -> Result<()> {
    let skipped = io::copy(&mut inner.take(bytes), &mut io::sink())?;
    if skipped != bytes {
        return Err(Error::Malformed("header ends early"));
    }
    Ok(())
}
