use std::fmt;
use std::io::{Seek, SeekFrom, Write};

use purloom_core::{MAX_CHANNELS, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};

use crate::{Error, Result};

const FORMAT_PCM: u16 = 0x0001;
const FORMAT_IEEE_FLOAT: u16 = 0x0003;
const FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SUBFORMAT_GUID_TAIL: [u8; 14] = [
    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
const RIFF_PREAMBLE_BYTES: usize = 12;
const CHUNK_HEADER_BYTES: usize = 8;
const FMT_PLAIN_BYTES: usize = 16;
const FMT_FLOAT_BYTES: usize = 18;
const FMT_EXTENSIBLE_BYTES: usize = 40;
const EXTENSIBLE_EXTENSION_BYTES: u16 = 22;
const FACT_CHUNK_BYTES: usize = 12;
const BATCH_FRAMES: usize = 4_096;
const DITHER_SEED: u64 = 0x7075_726C_6F6F_6D31;
const SEED_STRIDE: u64 = 0x9E37_79B9_7F4A_7C15;
const TWO_POW_32: f64 = 4_294_967_296.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Pcm16,
    Pcm24,
    Float32,
}

impl OutputFormat {
    pub fn default_dither(self) -> Dither {
        match self {
            Self::Pcm16 => Dither::Tpdf,
            Self::Pcm24 | Self::Float32 => Dither::None,
        }
    }

    fn sample_bytes(self) -> u16 {
        match self {
            Self::Pcm16 => 2,
            Self::Pcm24 => 3,
            Self::Float32 => 4,
        }
    }

    fn format_tag(self) -> u16 {
        match self {
            Self::Pcm16 | Self::Pcm24 => FORMAT_PCM,
            Self::Float32 => FORMAT_IEEE_FLOAT,
        }
    }

    fn fmt_bytes(self, channels: u16) -> usize {
        if channels > 2 {
            FMT_EXTENSIBLE_BYTES
        } else if self == Self::Float32 {
            FMT_FLOAT_BYTES
        } else {
            FMT_PLAIN_BYTES
        }
    }

    fn header_bytes(self, channels: u16) -> usize {
        let fact = if self == Self::Float32 {
            FACT_CHUNK_BYTES
        } else {
            0
        };
        RIFF_PREAMBLE_BYTES
            + CHUNK_HEADER_BYTES
            + self.fmt_bytes(channels)
            + fact
            + CHUNK_HEADER_BYTES
    }

    fn full_scale(self) -> f64 {
        match self {
            Self::Pcm16 => 32_768.0,
            Self::Pcm24 => 8_388_608.0,
            Self::Float32 => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dither {
    None,
    Tpdf,
}

impl Dither {
    /// Offset in LSB added before rounding; a pure function of the absolute frame index and the channel.
    pub fn sample(self, frame: u64, channel: u16, channels: u16) -> f64 {
        match self {
            Self::None => 0.0,
            // TPDF: the difference of two uniform variates (Lipshitz, Wannamaker and Vanderkooy, JAES 1992).
            Self::Tpdf => {
                let counter = frame
                    .wrapping_mul(u64::from(channels))
                    .wrapping_add(u64::from(channel));
                let bits = splitmix64(DITHER_SEED ^ counter.wrapping_mul(SEED_STRIDE));
                (f64::from((bits >> 32) as u32) - f64::from(bits as u32)) / TWO_POW_32
            }
        }
    }
}

// SplitMix64 finalizer (Steele, Lea and Flood, OOPSLA 2014).
fn splitmix64(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WriteReport {
    pub frames: u64,
    pub clipped: u64,
    pub peak: f32,
    pub sanitized: u64,
}

pub struct WavWriter<W: Write> {
    out: W,
    channels: u16,
    format: OutputFormat,
    dither: Dither,
    declared: u64,
    written: u64,
    dither_origin: u64,
    clipped: u64,
    sanitized: u64,
    peak: f32,
    pad: bool,
    buffer: Vec<u8>,
}

impl<W: Write> fmt::Debug for WavWriter<W> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WavWriter")
            .field("format", &self.format)
            .field("channels", &self.channels)
            .field("declared", &self.declared)
            .field("written", &self.written)
            .finish_non_exhaustive()
    }
}

impl<W: Write> WavWriter<W> {
    pub fn new(
        mut out: W,
        sample_rate: u32,
        channels: u16,
        format: OutputFormat,
        dither: Dither,
        frames: u64,
    ) -> Result<Self> {
        let (header, pad) = header(sample_rate, channels, format, frames)?;
        out.write_all(&header)?;
        Ok(Self {
            out,
            channels,
            format,
            dither,
            declared: frames,
            written: 0,
            dither_origin: 0,
            clipped: 0,
            sanitized: 0,
            peak: 0.0,
            pad,
            buffer: Vec::new(),
        })
    }

    /// Makes the dither counter of the file's first frame `frame`, so a partial export equals the slice of the full one.
    pub fn with_dither_origin(mut self, frame: u64) -> Self {
        self.dither_origin = frame;
        self
    }

    /// Appends whole interleaved frames; a call that would pass the declared length writes nothing.
    pub fn write_frames(&mut self, samples: &[f32]) -> Result<()> {
        let channels = usize::from(self.channels);
        if samples.len() % channels != 0 {
            return Err(Error::PartialFrame {
                samples: samples.len(),
                channels: self.channels,
            });
        }
        let frames = (samples.len() / channels) as u64;
        if frames > self.declared - self.written {
            return Err(Error::FrameCount {
                declared: self.declared,
                actual: self.written.saturating_add(frames),
            });
        }
        for batch in samples.chunks(BATCH_FRAMES * channels) {
            self.encode(batch);
            self.out.write_all(&self.buffer)?;
            self.written += (batch.len() / channels) as u64;
        }
        Ok(())
    }

    /// Fails unless exactly the declared number of frames was written.
    pub fn finish(mut self) -> Result<WriteReport> {
        if self.written != self.declared {
            return Err(Error::FrameCount {
                declared: self.declared,
                actual: self.written,
            });
        }
        if self.pad {
            self.out.write_all(&[0])?;
        }
        self.out.flush()?;
        Ok(WriteReport {
            frames: self.written,
            clipped: self.clipped,
            peak: self.peak,
            sanitized: self.sanitized,
        })
    }

    fn encode(&mut self, batch: &[f32]) {
        let channels = usize::from(self.channels);
        let width = usize::from(self.format.sample_bytes());
        self.buffer.clear();
        for (offset, frame) in batch.chunks_exact(channels).enumerate() {
            let index = self
                .dither_origin
                .wrapping_add(self.written + offset as u64);
            for (channel, &raw) in frame.iter().enumerate() {
                let value = self.sanitize(raw);
                if self.format == OutputFormat::Float32 {
                    self.clipped += u64::from(value.abs() > 1.0);
                    self.buffer.extend_from_slice(&value.to_le_bytes());
                } else {
                    let dither = self.dither.sample(index, channel as u16, self.channels);
                    let code = self.quantize(value, dither);
                    self.buffer.extend_from_slice(&code.to_le_bytes()[..width]);
                }
            }
        }
    }

    fn sanitize(&mut self, raw: f32) -> f32 {
        if !raw.is_finite() {
            self.sanitized += 1;
            return 0.0;
        }
        self.peak = self.peak.max(raw.abs());
        if raw == 0.0 {
            0.0
        } else {
            raw
        }
    }

    fn quantize(&mut self, value: f32, dither: f64) -> i32 {
        let scale = self.format.full_scale();
        let rounded = (f64::from(value) * scale + dither).round_ties_even();
        let code = rounded.clamp(-scale, scale - 1.0);
        self.clipped += u64::from(code != rounded);
        code as i32
    }
}

fn header(
    sample_rate: u32,
    channels: u16,
    format: OutputFormat,
    frames: u64,
) -> Result<(Vec<u8>, bool)> {
    if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
        return Err(Error::UnsupportedSampleRate { sample_rate });
    }
    if !(1..=MAX_CHANNELS).contains(&channels) {
        return Err(Error::UnsupportedChannelCount { channels });
    }
    let sample_bytes = format.sample_bytes();
    let header_bytes = format.header_bytes(channels);
    let data_bytes = u128::from(frames) * u128::from(channels) * u128::from(sample_bytes);
    let pad = data_bytes & 1;
    let riff_bytes = (header_bytes as u128 - 8) + data_bytes + pad;
    let riff_len = u32::try_from(riff_bytes).map_err(|_| Error::TooLarge)?;
    let data_len = u32::try_from(data_bytes).map_err(|_| Error::TooLarge)?;
    let block_align = channels * sample_bytes;
    let container_bits = sample_bytes * 8;
    let extensible = channels > 2;
    let format_tag = if extensible {
        FORMAT_EXTENSIBLE
    } else {
        format.format_tag()
    };
    let mut header = Vec::with_capacity(header_bytes);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&riff_len.to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&(format.fmt_bytes(channels) as u32).to_le_bytes());
    header.extend_from_slice(&format_tag.to_le_bytes());
    header.extend_from_slice(&channels.to_le_bytes());
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(&(sample_rate * u32::from(block_align)).to_le_bytes());
    header.extend_from_slice(&block_align.to_le_bytes());
    header.extend_from_slice(&container_bits.to_le_bytes());
    if extensible {
        header.extend_from_slice(&EXTENSIBLE_EXTENSION_BYTES.to_le_bytes());
        header.extend_from_slice(&container_bits.to_le_bytes());
        header.extend_from_slice(&0_u32.to_le_bytes());
        header.extend_from_slice(&format.format_tag().to_le_bytes());
        header.extend_from_slice(&SUBFORMAT_GUID_TAIL);
    } else if format == OutputFormat::Float32 {
        header.extend_from_slice(&0_u16.to_le_bytes());
    }
    if format == OutputFormat::Float32 {
        let fact_frames = u32::try_from(frames).map_err(|_| Error::TooLarge)?;
        header.extend_from_slice(b"fact");
        header.extend_from_slice(&4_u32.to_le_bytes());
        header.extend_from_slice(&fact_frames.to_le_bytes());
    }
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_len.to_le_bytes());
    Ok((header, pad == 1))
}

pub(crate) fn recording_header(sample_rate: u32, channels: u16, frames: u64) -> Result<Vec<u8>> {
    Ok(header(sample_rate, channels, OutputFormat::Float32, frames)?.0)
}

pub(crate) struct CaptureWriter<W: Write + Seek> {
    writer: WavWriter<W>,
    sample_rate: u32,
}

impl<W: Write + Seek> CaptureWriter<W> {
    pub(crate) fn new(out: W, sample_rate: u32, channels: u16) -> Result<Self> {
        let format = OutputFormat::Float32;
        let mut writer = WavWriter::new(out, sample_rate, channels, format, Dither::None, 0)?;
        writer.declared = (u64::from(u32::MAX) + 8 - format.header_bytes(channels) as u64)
            / (u64::from(channels) * u64::from(format.sample_bytes()));
        Ok(Self {
            writer,
            sample_rate,
        })
    }

    pub(crate) fn frames(&self) -> u64 {
        self.writer.written
    }

    pub(crate) fn write_frames(&mut self, samples: &[f32]) -> Result<()> {
        let frames = (samples.len() / usize::from(self.writer.channels)) as u64;
        if frames > self.writer.declared - self.writer.written {
            return Err(Error::TooLarge);
        }
        self.writer.write_frames(samples)
    }

    pub(crate) fn finish(mut self, limit: u64) -> Result<(W, u64)> {
        let writer = &mut self.writer;
        let frames = writer.written.min(limit);
        let (header, _) = header(self.sample_rate, writer.channels, writer.format, frames)?;
        let bytes = header.len() as u64
            + frames * u64::from(writer.channels) * u64::from(writer.format.sample_bytes());
        writer.out.seek(SeekFrom::Start(0))?;
        writer.out.write_all(&header)?;
        writer.out.flush()?;
        Ok((self.writer.out, bytes))
    }
}

pub fn encode_wav(
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
    format: OutputFormat,
    dither: Dither,
) -> Result<Vec<u8>> {
    if channels == 0 {
        return Err(Error::UnsupportedChannelCount { channels });
    }
    let width = usize::from(channels);
    if samples.len() % width != 0 {
        return Err(Error::PartialFrame {
            samples: samples.len(),
            channels,
        });
    }
    let mut out = Vec::with_capacity(
        format.header_bytes(channels) + samples.len() * usize::from(format.sample_bytes()) + 1,
    );
    let mut writer = WavWriter::new(
        &mut out,
        sample_rate,
        channels,
        format,
        dither,
        (samples.len() / width) as u64,
    )?;
    writer.write_frames(samples)?;
    writer.finish()?;
    Ok(out)
}
