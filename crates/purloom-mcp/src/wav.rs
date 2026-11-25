use std::fmt;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use purloom_audio_io::OutputFormat;

use crate::sha256::Sha256;

pub(crate) const MAX_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_SECONDS: u64 = 60;
pub(crate) const CHANNELS: u16 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Cancelled,
    Limit,
    InvalidWav,
}

impl fmt::Display for Stop {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Cancelled => "cancelled",
            Self::Limit => "WAV limit exceeded",
            Self::InvalidWav => "invalid WAV from the export engine",
        })
    }
}

impl std::error::Error for Stop {}

pub(crate) struct Receipt {
    pub(crate) bytes: u64,
    pub(crate) sha256: String,
}

pub(crate) struct BoundedWav<'a, W> {
    inner: W,
    cancel: &'a AtomicBool,
    rate: u32,
    frame_bytes: u16,
    header_len: usize,
    header: [u8; 58],
    declared: Option<u64>,
    bytes: u64,
    hash: Sha256,
}

impl<'a, W> BoundedWav<'a, W> {
    pub(crate) fn new(inner: W, cancel: &'a AtomicBool, rate: u32, format: OutputFormat) -> Self {
        let (sample_bytes, header_len) = match format {
            OutputFormat::Pcm16 => (2, 44),
            OutputFormat::Pcm24 => (3, 44),
            OutputFormat::Float32 => (4, 58),
        };
        Self {
            inner,
            cancel,
            rate,
            frame_bytes: CHANNELS * sample_bytes,
            header_len,
            header: [0; 58],
            declared: None,
            bytes: 0,
            hash: Sha256::new(),
        }
    }

    pub(crate) fn finish(self) -> Result<(W, Receipt), Stop> {
        if self.declared != Some(self.bytes) {
            return Err(Stop::InvalidWav);
        }
        Ok((
            self.inner,
            Receipt {
                bytes: self.bytes,
                sha256: self.hash.finish(),
            },
        ))
    }

    fn check_header(&self) -> Result<u64, Stop> {
        let header = &self.header[..self.header_len];
        let read32 = |offset| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
        let data_bytes = u64::from(read32(self.header_len - 4));
        let total = self.header_len as u64 + data_bytes;
        let frame_bytes = u64::from(self.frame_bytes);
        if &header[..4] != b"RIFF"
            || &header[8..16] != b"WAVEfmt "
            || &header[self.header_len - 8..self.header_len - 4] != b"data"
            || u16::from_le_bytes(header[22..24].try_into().unwrap()) != CHANNELS
            || read32(24) != self.rate
            || u16::from_le_bytes(header[32..34].try_into().unwrap()) != self.frame_bytes
            || data_bytes % frame_bytes != 0
            || u64::from(read32(4)) + 8 != total
        {
            return Err(Stop::InvalidWav);
        }
        if total > MAX_BYTES || data_bytes / frame_bytes > u64::from(self.rate) * MAX_SECONDS {
            return Err(Stop::Limit);
        }
        Ok(total)
    }
}

impl<W: Write> Write for BoundedWav<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::other(Stop::Cancelled));
        }
        let mut total = self.declared;
        let offer = if let Some(total) = total {
            if bytes.len() as u64 > total - self.bytes {
                return Err(io::Error::other(Stop::Limit));
            }
            bytes
        } else {
            let start = self.bytes as usize;
            let count = bytes.len().min(self.header_len - start);
            let end = start + count;
            self.header[start..end].copy_from_slice(&bytes[..count]);
            if end == self.header_len {
                total = Some(self.check_header().map_err(io::Error::other)?);
            }
            &bytes[..count]
        };
        let written = self.inner.write(offer)?;
        self.hash.update(&offer[..written]);
        self.bytes += written as u64;
        if self.bytes >= self.header_len as u64 {
            self.declared = total;
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::other(Stop::Cancelled));
        }
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use purloom_audio_io::{encode_wav, Dither};

    use super::*;
    use crate::sha256::digest;

    struct Short<'a> {
        bytes: Vec<u8>,
        cancel_after_first: Option<&'a AtomicBool>,
        calls: usize,
    }

    impl Write for Short<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            let count = bytes.len().min(3);
            self.bytes.extend_from_slice(&bytes[..count]);
            if let Some(cancel) = self.cancel_after_first {
                cancel.store(true, Ordering::Release);
            }
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn fragmented_header_counts_only_accepted_bytes() {
        let input = encode_wav(&[0.5; 20], 2, 48_000, OutputFormat::Float32, Dither::None).unwrap();
        let cancel = AtomicBool::new(false);
        let sink = Short {
            bytes: vec![],
            cancel_after_first: None,
            calls: 0,
        };
        let mut writer = BoundedWav::new(sink, &cancel, 48_000, OutputFormat::Float32);
        for chunk in input.chunks(7) {
            writer.write_all(chunk).unwrap();
        }
        let (sink, receipt) = writer.finish().unwrap();
        assert_eq!(sink.bytes, input);
        assert_eq!(receipt.bytes, input.len() as u64);
        assert_eq!(receipt.sha256, digest(&input));
    }

    #[test]
    fn cancellation_is_not_an_interrupted_retry() {
        let cancel = AtomicBool::new(false);
        let sink = Short {
            bytes: vec![],
            cancel_after_first: Some(&cancel),
            calls: 0,
        };
        let mut writer = BoundedWav::new(sink, &cancel, 48_000, OutputFormat::Pcm24);
        let error = writer.write_all(b"RIFF").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(
            error.get_ref().unwrap().downcast_ref::<Stop>(),
            Some(&Stop::Cancelled)
        );
        assert_eq!(writer.inner.calls, 1);
        assert_eq!(writer.bytes, 3);
    }

    #[test]
    fn header_rejects_each_limit_before_payload_and_caps_actual_writes() {
        let input = encode_wav(&[0.5; 20], 2, 48_000, OutputFormat::Pcm24, Dither::None).unwrap();
        let cancel = AtomicBool::new(false);
        for (rate, data_bytes) in [(48_000, 48_000 * 61 * 6_u32), (192_000, 68_000_004)] {
            let mut header = encode_wav(&[], 2, rate, OutputFormat::Pcm24, Dither::None).unwrap();
            header[4..8].copy_from_slice(&(data_bytes + 36).to_le_bytes());
            header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
            let mut writer = BoundedWav::new(Vec::new(), &cancel, rate, OutputFormat::Pcm24);
            writer.write_all(&header[..41]).unwrap();
            let error = writer.write_all(&header[41..]).unwrap_err();
            assert_eq!(
                error.get_ref().unwrap().downcast_ref::<Stop>(),
                Some(&Stop::Limit)
            );
            assert_eq!(writer.inner.len(), 41);
        }
        let mut writer = BoundedWav::new(Vec::new(), &cancel, 48_000, OutputFormat::Pcm24);
        writer.write_all(&input).unwrap();
        let error = writer.write_all(&[1]).unwrap_err();
        assert_eq!(
            error.get_ref().unwrap().downcast_ref::<Stop>(),
            Some(&Stop::Limit)
        );
        assert_eq!(writer.finish().unwrap().0, input);
    }
}
