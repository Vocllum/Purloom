#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct TestDirectory(PathBuf);

impl TestDirectory {
    pub fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "purloom-audio-io-{}-{nonce}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy)]
pub enum Encoding {
    Int16,
    Int24,
    Int32,
    Float32,
}

impl Encoding {
    fn bits(self) -> u16 {
        match self {
            Self::Int16 => 16,
            Self::Int24 => 24,
            Self::Int32 => 32,
            Self::Float32 => 32,
        }
    }

    fn tag(self) -> u16 {
        match self {
            Self::Float32 => 3,
            _ => 1,
        }
    }

    pub fn encode(self, sample: f64, out: &mut Vec<u8>) {
        match self {
            Self::Int16 => {
                out.extend_from_slice(&quantize(sample, 32_768.0, 32_767.0).to_le_bytes()[..2])
            }
            Self::Int24 => out
                .extend_from_slice(&quantize(sample, 8_388_608.0, 8_388_607.0).to_le_bytes()[..3]),
            Self::Int32 => out.extend_from_slice(
                &quantize(sample, 2_147_483_648.0, 2_147_483_647.0).to_le_bytes()[..4],
            ),
            Self::Float32 => out.extend_from_slice(&(sample as f32).to_le_bytes()),
        }
    }
}

fn quantize(sample: f64, scale: f64, max: f64) -> i64 {
    (sample * scale).round().clamp(-scale, max) as i64
}

pub struct WavBuilder {
    pub channels: u16,
    pub sample_rate: u32,
    pub encoding: Encoding,
    pub extensible: bool,
    pub chunks_before_fmt: Vec<([u8; 4], Vec<u8>)>,
    pub chunks_before_data: Vec<([u8; 4], Vec<u8>)>,
    pub data_size_override: Option<u32>,
}

impl WavBuilder {
    pub fn new(channels: u16, sample_rate: u32, encoding: Encoding) -> Self {
        Self {
            channels,
            sample_rate,
            encoding,
            extensible: false,
            chunks_before_fmt: Vec::new(),
            chunks_before_data: Vec::new(),
            data_size_override: None,
        }
    }

    pub fn fmt_chunk(&self) -> Vec<u8> {
        let bits = self.encoding.bits();
        let block_align = self.channels * bits / 8;
        let mut fmt = Vec::new();
        let tag = if self.extensible {
            0xFFFE
        } else {
            self.encoding.tag()
        };
        fmt.extend_from_slice(&tag.to_le_bytes());
        fmt.extend_from_slice(&self.channels.to_le_bytes());
        fmt.extend_from_slice(&self.sample_rate.to_le_bytes());
        fmt.extend_from_slice(&(self.sample_rate * u32::from(block_align)).to_le_bytes());
        fmt.extend_from_slice(&block_align.to_le_bytes());
        fmt.extend_from_slice(&bits.to_le_bytes());
        if self.extensible {
            fmt.extend_from_slice(&22u16.to_le_bytes());
            fmt.extend_from_slice(&bits.to_le_bytes());
            fmt.extend_from_slice(&0u32.to_le_bytes());
            fmt.extend_from_slice(&self.encoding.tag().to_le_bytes());
            fmt.extend_from_slice(&[
                0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
            ]);
        }
        fmt
    }

    pub fn build(&self, samples: &[f64]) -> Vec<u8> {
        let mut data = Vec::new();
        for &sample in samples {
            self.encoding.encode(sample, &mut data);
        }
        self.build_raw(self.fmt_chunk(), data)
    }

    pub fn build_raw(&self, fmt: Vec<u8>, data: Vec<u8>) -> Vec<u8> {
        let mut body = b"WAVE".to_vec();
        for (id, payload) in &self.chunks_before_fmt {
            push_chunk(&mut body, id, payload, None);
        }
        push_chunk(&mut body, b"fmt ", &fmt, None);
        for (id, payload) in &self.chunks_before_data {
            push_chunk(&mut body, id, payload, None);
        }
        push_chunk(&mut body, b"data", &data, self.data_size_override);
        let mut file = b"RIFF".to_vec();
        file.extend_from_slice(&(body.len() as u32).to_le_bytes());
        file.extend_from_slice(&body);
        file
    }
}

fn push_chunk(out: &mut Vec<u8>, id: &[u8; 4], payload: &[u8], size_override: Option<u32>) {
    out.extend_from_slice(id);
    out.extend_from_slice(&size_override.unwrap_or(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
}

pub fn sine(frames: usize, channels: u16, rate: u32, hz: f64, amplitude: f64) -> Vec<f64> {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        for channel in 0..channels {
            let phase = 2.0 * std::f64::consts::PI * hz * frame as f64 / f64::from(rate);
            samples.push(amplitude * (phase + f64::from(channel)).sin());
        }
    }
    samples
}

pub fn header_only(channels: u16, sample_rate: u32) -> Vec<u8> {
    let builder = WavBuilder::new(1, 48_000, Encoding::Int16);
    let block_align = channels.wrapping_mul(2);
    let byte_rate = sample_rate.wrapping_mul(u32::from(block_align));
    let mut fmt = builder.fmt_chunk();
    fmt[2..4].copy_from_slice(&channels.to_le_bytes());
    fmt[4..8].copy_from_slice(&sample_rate.to_le_bytes());
    fmt[8..12].copy_from_slice(&byte_rate.to_le_bytes());
    fmt[12..14].copy_from_slice(&block_align.to_le_bytes());
    builder.build_raw(fmt, Vec::new())
}

pub fn within_ten_seconds<T: Send + 'static>(
    what: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|_| panic!("{what} did not return within 10 seconds"))
}
