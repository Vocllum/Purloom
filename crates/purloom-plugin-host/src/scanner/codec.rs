use std::path::PathBuf;

use crate::types::{PluginDescriptor, PluginFormat, PluginId};

use super::{FileFingerprint, ProbeOutcome, QuarantineReason, ScanError};

pub(super) const CACHE_MAGIC: [u8; 8] = *b"PLSCACH1";
pub(super) const CACHE_VERSION: u16 = 1;
pub(super) const CACHE_HEADER_LEN: usize = 16;
pub(super) const CACHE_CHECKSUM_LEN: usize = 32;
pub(super) const MAX_CACHE_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;

const PROBE_WIRE_MAGIC: [u8; 8] = *b"PLPRB01\0";
const PROBE_WIRE_HEADER_LEN: usize = 12;
const PROBE_WIRE_CHECKSUM_LEN: usize = 32;

pub(super) const CACHE_TAG_VERIFIED: u8 = 1;
pub(super) const CACHE_TAG_QUARANTINED: u8 = 2;

const PROBE_TAG_VERIFIED: u8 = 1;
const PROBE_TAG_FAILED: u8 = 2;

const REASON_LOAD_FAILED: u8 = 1;
const REASON_PROBE_CRASHED: u8 = 2;
const REASON_PROBE_TIMED_OUT: u8 = 3;
const REASON_INVALID_OUTPUT: u8 = 4;
const REASON_NO_DESCRIPTORS: u8 = 5;

const FORMAT_CLAP: u8 = 1;
const FORMAT_VST3: u8 = 2;

#[must_use]
pub fn encode_probe_wire_output(outcome: &ProbeOutcome) -> Vec<u8> {
    let mut payload = Vec::new();
    match outcome {
        ProbeOutcome::Verified(descriptors) => {
            payload.push(PROBE_TAG_VERIFIED);
            let count = u32::try_from(descriptors.len()).unwrap_or(u32::MAX);
            payload.extend_from_slice(&count.to_le_bytes());
            for desc in descriptors.iter().take(count as usize) {
                encode_descriptor(&mut payload, desc);
            }
        }
        ProbeOutcome::Failed(reason) => {
            payload.push(PROBE_TAG_FAILED);
            encode_quarantine_reason(&mut payload, reason);
        }
    }

    let len = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let mut frame =
        Vec::with_capacity(PROBE_WIRE_HEADER_LEN + payload.len() + PROBE_WIRE_CHECKSUM_LEN);
    frame.extend_from_slice(&PROBE_WIRE_MAGIC);
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&payload);
    let checksum = blake3::hash(&frame);
    frame.extend_from_slice(checksum.as_bytes());
    frame
}

pub fn decode_probe_wire_output(raw_stdout: &[u8]) -> Result<ProbeOutcome, ScanError> {
    let min_len = PROBE_WIRE_HEADER_LEN + PROBE_WIRE_CHECKSUM_LEN;
    if raw_stdout.len() < min_len {
        return Err(ScanError::InvalidWireFormat(
            "probe stdout shorter than wire header".to_owned(),
        ));
    }

    // Scan from the end to stay resilient if a third-party plugin wrote debug text to stdout.
    let mut search_end = raw_stdout.len() - min_len + 1;
    while search_end > 0 {
        let Some(pos) = raw_stdout[..search_end]
            .windows(PROBE_WIRE_MAGIC.len())
            .rposition(|w| w == PROBE_WIRE_MAGIC)
        else {
            break;
        };
        let slice = &raw_stdout[pos..];
        if slice.len() >= min_len {
            let payload_len =
                u32::from_le_bytes([slice[8], slice[9], slice[10], slice[11]]) as usize;
            let total = PROBE_WIRE_HEADER_LEN
                .saturating_add(payload_len)
                .saturating_add(PROBE_WIRE_CHECKSUM_LEN);
            if total <= slice.len() {
                let body_end = PROBE_WIRE_HEADER_LEN + payload_len;
                let checksum = blake3::hash(&slice[..body_end]);
                if checksum.as_bytes() == &slice[body_end..total] {
                    return decode_probe_payload(&slice[PROBE_WIRE_HEADER_LEN..body_end]);
                }
            }
        }
        search_end = pos;
    }

    Err(ScanError::InvalidWireFormat(
        "no valid checksummed probe frame found on worker stdout".to_owned(),
    ))
}

fn decode_probe_payload(payload: &[u8]) -> Result<ProbeOutcome, ScanError> {
    let mut cursor = ByteCursor::new(payload);
    let tag = cursor.read_u8().map_err(ScanError::InvalidWireFormat)?;
    let outcome = match tag {
        PROBE_TAG_VERIFIED => {
            let count = cursor.read_u32().map_err(ScanError::InvalidWireFormat)? as usize;
            let mut descriptors = Vec::with_capacity(count.min(256));
            for _ in 0..count {
                descriptors
                    .push(decode_descriptor(&mut cursor).map_err(ScanError::InvalidWireFormat)?);
            }
            ProbeOutcome::Verified(descriptors)
        }
        PROBE_TAG_FAILED => {
            let reason =
                decode_quarantine_reason(&mut cursor).map_err(ScanError::InvalidWireFormat)?;
            ProbeOutcome::Failed(reason)
        }
        other => {
            return Err(ScanError::InvalidWireFormat(format!(
                "unknown probe outcome tag {other}"
            )));
        }
    };
    if cursor.remaining() != 0 {
        return Err(ScanError::InvalidWireFormat(
            "trailing bytes in probe wire payload".to_owned(),
        ));
    }
    Ok(outcome)
}

pub(super) fn encode_string(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&bytes[..len as usize]);
}

pub(super) fn encode_fingerprint(out: &mut Vec<u8>, fp: &FileFingerprint) {
    out.extend_from_slice(&fp.size_bytes.to_le_bytes());
    out.extend_from_slice(&fp.mtime_unix_secs.to_le_bytes());
    out.extend_from_slice(&fp.mtime_subsec_nanos.to_le_bytes());
    encode_string(out, &fp.blake3_hex);
}

pub(super) fn decode_fingerprint(c: &mut ByteCursor<'_>) -> Result<FileFingerprint, String> {
    let size_bytes = c.read_u64()?;
    let mtime_unix_secs = c.read_u64()?;
    let mtime_subsec_nanos = c.read_u32()?;
    let blake3_hex = c.read_string()?;
    Ok(FileFingerprint {
        size_bytes,
        mtime_unix_secs,
        mtime_subsec_nanos,
        blake3_hex,
    })
}

pub(super) fn encode_descriptor(out: &mut Vec<u8>, desc: &PluginDescriptor) {
    out.extend_from_slice(&desc.id.0.to_le_bytes());
    encode_string(out, &desc.stable_id);
    encode_string(out, &desc.name);
    encode_string(out, &desc.vendor);
    encode_string(out, &desc.version);
    out.push(match desc.format {
        PluginFormat::Clap => FORMAT_CLAP,
        PluginFormat::Vst3 => FORMAT_VST3,
    });
    encode_string(out, &desc.path.to_string_lossy());
    out.extend_from_slice(&desc.audio_inputs.to_le_bytes());
    out.extend_from_slice(&desc.audio_outputs.to_le_bytes());
    let mut flags = 0_u8;
    if desc.supports_note_input {
        flags |= 1 << 0;
    }
    if desc.supports_param_mod {
        flags |= 1 << 1;
    }
    if desc.has_gui {
        flags |= 1 << 2;
    }
    out.push(flags);
    out.extend_from_slice(&desc.default_latency_frames.to_le_bytes());
}

pub(super) fn decode_descriptor(c: &mut ByteCursor<'_>) -> Result<PluginDescriptor, String> {
    let id = PluginId(c.read_u64()?);
    let stable_id = c.read_string()?;
    let name = c.read_string()?;
    let vendor = c.read_string()?;
    let version = c.read_string()?;
    let format = match c.read_u8()? {
        FORMAT_CLAP => PluginFormat::Clap,
        FORMAT_VST3 => PluginFormat::Vst3,
        other => return Err(format!("unknown plugin format tag {other}")),
    };
    let path = PathBuf::from(c.read_string()?);
    let audio_inputs = c.read_u16()?;
    let audio_outputs = c.read_u16()?;
    let flags = c.read_u8()?;
    let default_latency_frames = c.read_u32()?;
    Ok(PluginDescriptor {
        id,
        stable_id,
        name,
        vendor,
        version,
        format,
        path,
        audio_inputs,
        audio_outputs,
        supports_note_input: (flags & (1 << 0)) != 0,
        supports_param_mod: (flags & (1 << 1)) != 0,
        has_gui: (flags & (1 << 2)) != 0,
        default_latency_frames,
    })
}

pub(super) fn encode_quarantine_reason(out: &mut Vec<u8>, reason: &QuarantineReason) {
    match reason {
        QuarantineReason::LoadFailed(msg) => {
            out.push(REASON_LOAD_FAILED);
            encode_string(out, msg);
        }
        QuarantineReason::ProbeCrashed { exit_code, detail } => {
            out.push(REASON_PROBE_CRASHED);
            match exit_code {
                Some(code) => {
                    out.push(1);
                    out.extend_from_slice(&code.to_le_bytes());
                }
                None => {
                    out.push(0);
                    out.extend_from_slice(&0_i32.to_le_bytes());
                }
            }
            encode_string(out, detail);
        }
        QuarantineReason::ProbeTimedOut { timeout_ms } => {
            out.push(REASON_PROBE_TIMED_OUT);
            out.extend_from_slice(&timeout_ms.to_le_bytes());
        }
        QuarantineReason::InvalidProbeOutput(msg) => {
            out.push(REASON_INVALID_OUTPUT);
            encode_string(out, msg);
        }
        QuarantineReason::NoDescriptorsFound => {
            out.push(REASON_NO_DESCRIPTORS);
        }
    }
}

pub(super) fn decode_quarantine_reason(c: &mut ByteCursor<'_>) -> Result<QuarantineReason, String> {
    match c.read_u8()? {
        REASON_LOAD_FAILED => Ok(QuarantineReason::LoadFailed(c.read_string()?)),
        REASON_PROBE_CRASHED => {
            let has_code = c.read_u8()?;
            let code_val = c.read_i32()?;
            let exit_code = if has_code != 0 { Some(code_val) } else { None };
            let detail = c.read_string()?;
            Ok(QuarantineReason::ProbeCrashed { exit_code, detail })
        }
        REASON_PROBE_TIMED_OUT => Ok(QuarantineReason::ProbeTimedOut {
            timeout_ms: c.read_u64()?,
        }),
        REASON_INVALID_OUTPUT => Ok(QuarantineReason::InvalidProbeOutput(c.read_string()?)),
        REASON_NO_DESCRIPTORS => Ok(QuarantineReason::NoDescriptorsFound),
        other => Err(format!("unknown quarantine reason tag {other}")),
    }
}

pub(super) struct ByteCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ByteCursor<'a> {
    pub(super) const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub(super) const fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    pub(super) fn read_exact(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "cursor length overflow".to_owned())?;
        if end > self.buf.len() {
            return Err("unexpected end of buffer".to_owned());
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let slice = self.read_exact(N)?;
        let mut arr = [0_u8; N];
        arr.copy_from_slice(slice);
        Ok(arr)
    }

    pub(super) fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_array::<1>()?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.read_array::<2>()?))
    }

    pub(super) fn read_u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.read_array::<4>()?))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.read_array::<4>()?))
    }

    pub(super) fn read_u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.read_array::<8>()?))
    }

    pub(super) fn read_string(&mut self) -> Result<String, String> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_exact(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8 string".to_owned())
    }
}
