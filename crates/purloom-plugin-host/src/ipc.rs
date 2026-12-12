use std::fmt;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use crate::types::{Event, EventKind, WorkerGeneration};

pub const IPC_MAGIC: [u8; 4] = *b"PLWK";
pub const IPC_VERSION: u16 = 2;
pub const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;

const CMD_HANDSHAKE: u8 = 1;
const CMD_LOAD_DESCRIPTOR: u8 = 2;
const CMD_PROCESS_BLOCK: u8 = 3;
const CMD_QUERY_LATENCY: u8 = 4;
const CMD_SAVE_STATE: u8 = 5;
const CMD_LOAD_STATE: u8 = 6;
const CMD_SHUTDOWN: u8 = 7;

const SPEC_GAIN: u8 = 1;
const SPEC_DELAY_LATENCY: u8 = 2;
const SPEC_CRASH_ON_BLOCK: u8 = 3;
const SPEC_HANG_MS: u8 = 4;
const SPEC_EMIT_NAN_ON_BLOCK: u8 = 5;
const SPEC_CLAP: u8 = 6;
const SPEC_VST3: u8 = 7;

const EV_NOTE_ON: u8 = 1;
const EV_NOTE_OFF: u8 = 2;
const EV_NOTE_CHOKE: u8 = 3;
const EV_MIDI: u8 = 4;
const EV_ALL_NOTES_OFF: u8 = 5;
const EV_ALL_SOUND_OFF: u8 = 6;
const EV_PARAM_VALUE: u8 = 7;

const RESP_READY: u8 = 1;
const RESP_PROCESSED: u8 = 2;
const RESP_LATENCY: u8 = 3;
const RESP_STATE_BLOB: u8 = 4;
const RESP_FAULT: u8 = 5;

#[derive(Debug)]
pub enum IpcError {
    Io(io::Error),
    UnexpectedEof,
    FrameTooLarge(usize),
    InvalidMagic([u8; 4]),
    UnsupportedVersion(u16),
    UnknownTag(u8),
    Truncated,
    InvalidUtf8,
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "ipc io error: {err}"),
            Self::UnexpectedEof => write!(f, "ipc unexpected eof"),
            Self::FrameTooLarge(len) => write!(f, "ipc frame length {len} exceeds maximum"),
            Self::InvalidMagic(magic) => write!(f, "invalid ipc magic: {magic:?}"),
            Self::UnsupportedVersion(ver) => write!(f, "unsupported ipc version: {ver}"),
            Self::UnknownTag(tag) => write!(f, "unknown ipc message tag: {tag}"),
            Self::Truncated => write!(f, "truncated ipc frame payload"),
            Self::InvalidUtf8 => write!(f, "invalid utf-8 in ipc payload"),
        }
    }
}

impl std::error::Error for IpcError {}

impl From<io::Error> for IpcError {
    fn from(err: io::Error) -> Self {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            Self::UnexpectedEof
        } else {
            Self::Io(err)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct AudioExchangeHeader {
    pub generation: u64,
    pub block_index: u64,
    pub num_frames: u32,
    pub channels: u32,
    pub latency_samples: u32,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerHandshake {
    pub magic: [u8; 4],
    pub version: u16,
    pub generation: WorkerGeneration,
    pub sample_rate: u32,
    pub max_block_size: u32,
}

impl WorkerHandshake {
    #[must_use]
    pub const fn new(generation: WorkerGeneration, sample_rate: u32, max_block_size: u32) -> Self {
        Self {
            magic: IPC_MAGIC,
            version: IPC_VERSION,
            generation,
            sample_rate,
            max_block_size,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WorkerPluginSpec {
    Gain(f32),
    DelayLatency(u32),
    CrashOnBlock(u64),
    HangMs(u64),
    EmitNanOnBlock(u64),
    Clap { path: PathBuf, stable_id: String },
    Vst3 { path: PathBuf, stable_id: String },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamChange {
    pub sample_offset: u32,
    pub param_id: u32,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WorkerCommand {
    Handshake(WorkerHandshake),
    LoadDescriptor(WorkerPluginSpec),
    ProcessBlock {
        generation: WorkerGeneration,
        block_index: u64,
        num_frames: u32,
        stereo_f32_samples: Vec<f32>,
        param_changes: Vec<ParamChange>,
        midi_events: Vec<Event>,
    },
    QueryLatency,
    SaveState,
    LoadState(Vec<u8>),
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum WorkerFaultCode {
    ProtocolError = 1,
    LoadFailed = 2,
    NotLoaded = 3,
    ProcessFailed = 4,
    StateFailed = 5,
    StaleGeneration = 6,
}

impl WorkerFaultCode {
    #[must_use]
    pub const fn from_u16(raw: u16) -> Option<Self> {
        match raw {
            1 => Some(Self::ProtocolError),
            2 => Some(Self::LoadFailed),
            3 => Some(Self::NotLoaded),
            4 => Some(Self::ProcessFailed),
            5 => Some(Self::StateFailed),
            6 => Some(Self::StaleGeneration),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WorkerResponse {
    Ready {
        generation: WorkerGeneration,
        latency_samples: u32,
    },
    Processed {
        generation: WorkerGeneration,
        latency_samples: u32,
        stereo_f32_samples: Vec<f32>,
    },
    Latency {
        generation: WorkerGeneration,
        latency_samples: u32,
    },
    StateBlob {
        generation: WorkerGeneration,
        bytes: Vec<u8>,
    },
    Fault {
        generation: WorkerGeneration,
        code: WorkerFaultCode,
        message: String,
    },
}

impl WorkerResponse {
    #[must_use]
    pub const fn generation(&self) -> WorkerGeneration {
        match self {
            Self::Ready { generation, .. }
            | Self::Processed { generation, .. }
            | Self::Latency { generation, .. }
            | Self::StateBlob { generation, .. }
            | Self::Fault { generation, .. } => *generation,
        }
    }
}

pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), IpcError> {
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(payload.len()));
    }
    let len = u32::try_from(payload.len()).map_err(|_| IpcError::FrameTooLarge(payload.len()))?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: Read>(reader: &mut R, buf: &mut Vec<u8>) -> Result<(), IpcError> {
    let mut len_bytes = [0_u8; 4];
    reader.read_exact(&mut len_bytes)?;
    let len = u32::from_le_bytes(len_bytes) as usize;
    if len == 0 {
        return Err(IpcError::Truncated);
    }
    if len > MAX_IPC_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(len));
    }
    buf.resize(len, 0);
    reader.read_exact(buf)?;
    Ok(())
}

pub fn write_command<W: Write>(
    writer: &mut W,
    cmd: &WorkerCommand,
    scratch: &mut Vec<u8>,
) -> Result<(), IpcError> {
    encode_command(cmd, scratch);
    write_frame(writer, scratch)
}

pub fn read_command<R: Read>(
    reader: &mut R,
    scratch: &mut Vec<u8>,
) -> Result<WorkerCommand, IpcError> {
    read_frame(reader, scratch)?;
    decode_command(scratch)
}

pub fn write_response<W: Write>(
    writer: &mut W,
    resp: &WorkerResponse,
    scratch: &mut Vec<u8>,
) -> Result<(), IpcError> {
    encode_response(resp, scratch);
    write_frame(writer, scratch)
}

pub fn read_response<R: Read>(
    reader: &mut R,
    scratch: &mut Vec<u8>,
) -> Result<WorkerResponse, IpcError> {
    read_frame(reader, scratch)?;
    decode_response(scratch)
}

pub fn encode_command(cmd: &WorkerCommand, out: &mut Vec<u8>) {
    out.clear();
    match cmd {
        WorkerCommand::Handshake(hs) => {
            out.push(CMD_HANDSHAKE);
            out.extend_from_slice(&hs.magic);
            out.extend_from_slice(&hs.version.to_le_bytes());
            out.extend_from_slice(&hs.generation.0.to_le_bytes());
            out.extend_from_slice(&hs.sample_rate.to_le_bytes());
            out.extend_from_slice(&hs.max_block_size.to_le_bytes());
        }
        WorkerCommand::LoadDescriptor(spec) => {
            out.push(CMD_LOAD_DESCRIPTOR);
            match spec {
                WorkerPluginSpec::Gain(gain) => {
                    out.push(SPEC_GAIN);
                    out.extend_from_slice(&gain.to_le_bytes());
                }
                WorkerPluginSpec::DelayLatency(delay) => {
                    out.push(SPEC_DELAY_LATENCY);
                    out.extend_from_slice(&delay.to_le_bytes());
                }
                WorkerPluginSpec::CrashOnBlock(block) => {
                    out.push(SPEC_CRASH_ON_BLOCK);
                    out.extend_from_slice(&block.to_le_bytes());
                }
                WorkerPluginSpec::HangMs(ms) => {
                    out.push(SPEC_HANG_MS);
                    out.extend_from_slice(&ms.to_le_bytes());
                }
                WorkerPluginSpec::EmitNanOnBlock(block) => {
                    out.push(SPEC_EMIT_NAN_ON_BLOCK);
                    out.extend_from_slice(&block.to_le_bytes());
                }
                WorkerPluginSpec::Clap { path, stable_id } => {
                    out.push(SPEC_CLAP);
                    let path_str = path.to_string_lossy();
                    push_bytes(out, path_str.as_bytes());
                    push_bytes(out, stable_id.as_bytes());
                }
                WorkerPluginSpec::Vst3 { path, stable_id } => {
                    out.push(SPEC_VST3);
                    let path_str = path.to_string_lossy();
                    push_bytes(out, path_str.as_bytes());
                    push_bytes(out, stable_id.as_bytes());
                }
            }
        }
        WorkerCommand::ProcessBlock {
            generation,
            block_index,
            num_frames,
            stereo_f32_samples,
            param_changes,
            midi_events,
        } => {
            out.push(CMD_PROCESS_BLOCK);
            out.extend_from_slice(&generation.0.to_le_bytes());
            out.extend_from_slice(&block_index.to_le_bytes());
            out.extend_from_slice(&num_frames.to_le_bytes());
            out.extend_from_slice(&(stereo_f32_samples.len() as u32).to_le_bytes());
            out.reserve(
                stereo_f32_samples.len() * 4
                    + 4
                    + param_changes.len() * 16
                    + 4
                    + midi_events.len() * 25,
            );
            for &sample in stereo_f32_samples {
                out.extend_from_slice(&sample.to_le_bytes());
            }
            out.extend_from_slice(&(param_changes.len() as u32).to_le_bytes());
            for change in param_changes {
                out.extend_from_slice(&change.sample_offset.to_le_bytes());
                out.extend_from_slice(&change.param_id.to_le_bytes());
                out.extend_from_slice(&change.value.to_le_bytes());
            }
            out.extend_from_slice(&(midi_events.len() as u32).to_le_bytes());
            for ev in midi_events {
                encode_event(out, ev);
            }
        }
        WorkerCommand::QueryLatency => {
            out.push(CMD_QUERY_LATENCY);
        }
        WorkerCommand::SaveState => {
            out.push(CMD_SAVE_STATE);
        }
        WorkerCommand::LoadState(bytes) => {
            out.push(CMD_LOAD_STATE);
            push_bytes(out, bytes);
        }
        WorkerCommand::Shutdown => {
            out.push(CMD_SHUTDOWN);
        }
    }
}

pub fn decode_command(payload: &[u8]) -> Result<WorkerCommand, IpcError> {
    let mut r = Cursor::new(payload);
    let tag = r.read_u8()?;
    match tag {
        CMD_HANDSHAKE => {
            let magic = r.read_array::<4>()?;
            if magic != IPC_MAGIC {
                return Err(IpcError::InvalidMagic(magic));
            }
            let version = r.read_u16()?;
            if version != IPC_VERSION {
                return Err(IpcError::UnsupportedVersion(version));
            }
            let generation = WorkerGeneration(r.read_u64()?);
            let sample_rate = r.read_u32()?;
            let max_block_size = r.read_u32()?;
            Ok(WorkerCommand::Handshake(WorkerHandshake {
                magic,
                version,
                generation,
                sample_rate,
                max_block_size,
            }))
        }
        CMD_LOAD_DESCRIPTOR => {
            let spec_tag = r.read_u8()?;
            let spec = match spec_tag {
                SPEC_GAIN => WorkerPluginSpec::Gain(r.read_f32()?),
                SPEC_DELAY_LATENCY => WorkerPluginSpec::DelayLatency(r.read_u32()?),
                SPEC_CRASH_ON_BLOCK => WorkerPluginSpec::CrashOnBlock(r.read_u64()?),
                SPEC_HANG_MS => WorkerPluginSpec::HangMs(r.read_u64()?),
                SPEC_EMIT_NAN_ON_BLOCK => WorkerPluginSpec::EmitNanOnBlock(r.read_u64()?),
                SPEC_CLAP => {
                    let path_str = r.read_string()?;
                    let stable_id = r.read_string()?;
                    WorkerPluginSpec::Clap {
                        path: PathBuf::from(path_str),
                        stable_id,
                    }
                }
                SPEC_VST3 => {
                    let path_str = r.read_string()?;
                    let stable_id = r.read_string()?;
                    WorkerPluginSpec::Vst3 {
                        path: PathBuf::from(path_str),
                        stable_id,
                    }
                }
                other => return Err(IpcError::UnknownTag(other)),
            };
            Ok(WorkerCommand::LoadDescriptor(spec))
        }
        CMD_PROCESS_BLOCK => {
            let generation = WorkerGeneration(r.read_u64()?);
            let block_index = r.read_u64()?;
            let num_frames = r.read_u32()?;
            let sample_count = r.read_u32()? as usize;
            let stereo_f32_samples = r.read_f32_vec(sample_count)?;
            let param_count = r.read_u32()? as usize;
            if param_count.saturating_mul(16) > r.remaining() {
                return Err(IpcError::Truncated);
            }
            let mut param_changes = Vec::with_capacity(param_count);
            for _ in 0..param_count {
                let sample_offset = r.read_u32()?;
                let param_id = r.read_u32()?;
                let value = r.read_f64()?;
                param_changes.push(ParamChange {
                    sample_offset,
                    param_id,
                    value,
                });
            }
            let event_count = r.read_u32()? as usize;
            if event_count.saturating_mul(9) > r.remaining() {
                return Err(IpcError::Truncated);
            }
            let mut midi_events = Vec::with_capacity(event_count);
            for _ in 0..event_count {
                midi_events.push(decode_event(&mut r)?);
            }
            Ok(WorkerCommand::ProcessBlock {
                generation,
                block_index,
                num_frames,
                stereo_f32_samples,
                param_changes,
                midi_events,
            })
        }
        CMD_QUERY_LATENCY => Ok(WorkerCommand::QueryLatency),
        CMD_SAVE_STATE => Ok(WorkerCommand::SaveState),
        CMD_LOAD_STATE => {
            let bytes = r.read_bytes()?.to_vec();
            Ok(WorkerCommand::LoadState(bytes))
        }
        CMD_SHUTDOWN => Ok(WorkerCommand::Shutdown),
        other => Err(IpcError::UnknownTag(other)),
    }
}

pub fn encode_response(resp: &WorkerResponse, out: &mut Vec<u8>) {
    out.clear();
    match resp {
        WorkerResponse::Ready {
            generation,
            latency_samples,
        } => {
            out.push(RESP_READY);
            out.extend_from_slice(&generation.0.to_le_bytes());
            out.extend_from_slice(&latency_samples.to_le_bytes());
        }
        WorkerResponse::Processed {
            generation,
            latency_samples,
            stereo_f32_samples,
        } => {
            out.push(RESP_PROCESSED);
            out.extend_from_slice(&generation.0.to_le_bytes());
            out.extend_from_slice(&latency_samples.to_le_bytes());
            out.extend_from_slice(&(stereo_f32_samples.len() as u32).to_le_bytes());
            out.reserve(stereo_f32_samples.len() * 4);
            for &sample in stereo_f32_samples {
                out.extend_from_slice(&sample.to_le_bytes());
            }
        }
        WorkerResponse::Latency {
            generation,
            latency_samples,
        } => {
            out.push(RESP_LATENCY);
            out.extend_from_slice(&generation.0.to_le_bytes());
            out.extend_from_slice(&latency_samples.to_le_bytes());
        }
        WorkerResponse::StateBlob { generation, bytes } => {
            out.push(RESP_STATE_BLOB);
            out.extend_from_slice(&generation.0.to_le_bytes());
            push_bytes(out, bytes);
        }
        WorkerResponse::Fault {
            generation,
            code,
            message,
        } => {
            out.push(RESP_FAULT);
            out.extend_from_slice(&generation.0.to_le_bytes());
            out.extend_from_slice(&(*code as u16).to_le_bytes());
            push_bytes(out, message.as_bytes());
        }
    }
}

pub fn decode_response(payload: &[u8]) -> Result<WorkerResponse, IpcError> {
    let mut r = Cursor::new(payload);
    let tag = r.read_u8()?;
    match tag {
        RESP_READY => {
            let generation = WorkerGeneration(r.read_u64()?);
            let latency_samples = r.read_u32()?;
            Ok(WorkerResponse::Ready {
                generation,
                latency_samples,
            })
        }
        RESP_PROCESSED => {
            let generation = WorkerGeneration(r.read_u64()?);
            let latency_samples = r.read_u32()?;
            let sample_count = r.read_u32()? as usize;
            let stereo_f32_samples = r.read_f32_vec(sample_count)?;
            Ok(WorkerResponse::Processed {
                generation,
                latency_samples,
                stereo_f32_samples,
            })
        }
        RESP_LATENCY => {
            let generation = WorkerGeneration(r.read_u64()?);
            let latency_samples = r.read_u32()?;
            Ok(WorkerResponse::Latency {
                generation,
                latency_samples,
            })
        }
        RESP_STATE_BLOB => {
            let generation = WorkerGeneration(r.read_u64()?);
            let bytes = r.read_bytes()?.to_vec();
            Ok(WorkerResponse::StateBlob { generation, bytes })
        }
        RESP_FAULT => {
            let generation = WorkerGeneration(r.read_u64()?);
            let raw_code = r.read_u16()?;
            let code =
                WorkerFaultCode::from_u16(raw_code).unwrap_or(WorkerFaultCode::ProtocolError);
            let message = r.read_string()?;
            Ok(WorkerResponse::Fault {
                generation,
                code,
                message,
            })
        }
        other => Err(IpcError::UnknownTag(other)),
    }
}

fn encode_event(out: &mut Vec<u8>, ev: &Event) {
    out.extend_from_slice(&ev.sample_offset.to_le_bytes());
    out.extend_from_slice(&ev.flags.to_le_bytes());
    match ev.kind {
        EventKind::NoteOn {
            channel,
            key,
            note_id,
            velocity,
        } => {
            out.push(EV_NOTE_ON);
            out.extend_from_slice(&channel.to_le_bytes());
            out.extend_from_slice(&key.to_le_bytes());
            out.extend_from_slice(&note_id.to_le_bytes());
            out.extend_from_slice(&velocity.to_le_bytes());
        }
        EventKind::NoteOff {
            channel,
            key,
            note_id,
            velocity,
        } => {
            out.push(EV_NOTE_OFF);
            out.extend_from_slice(&channel.to_le_bytes());
            out.extend_from_slice(&key.to_le_bytes());
            out.extend_from_slice(&note_id.to_le_bytes());
            out.extend_from_slice(&velocity.to_le_bytes());
        }
        EventKind::NoteChoke {
            channel,
            key,
            note_id,
        } => {
            out.push(EV_NOTE_CHOKE);
            out.extend_from_slice(&channel.to_le_bytes());
            out.extend_from_slice(&key.to_le_bytes());
            out.extend_from_slice(&note_id.to_le_bytes());
        }
        EventKind::Midi { port_index, data } => {
            out.push(EV_MIDI);
            out.extend_from_slice(&port_index.to_le_bytes());
            out.extend_from_slice(&data);
        }
        EventKind::AllNotesOff => {
            out.push(EV_ALL_NOTES_OFF);
        }
        EventKind::AllSoundOff => {
            out.push(EV_ALL_SOUND_OFF);
        }
        EventKind::ParamValue {
            param_id,
            note_id,
            port_index,
            channel,
            key,
            value,
            ..
        } => {
            out.push(EV_PARAM_VALUE);
            out.extend_from_slice(&param_id.to_le_bytes());
            out.extend_from_slice(&note_id.to_le_bytes());
            out.extend_from_slice(&port_index.to_le_bytes());
            out.extend_from_slice(&channel.to_le_bytes());
            out.extend_from_slice(&key.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
}

fn decode_event(r: &mut Cursor<'_>) -> Result<Event, IpcError> {
    let sample_offset = r.read_u32()?;
    let flags = r.read_u32()?;
    let kind_tag = r.read_u8()?;
    let kind = match kind_tag {
        EV_NOTE_ON => EventKind::NoteOn {
            channel: r.read_u16()?,
            key: r.read_u16()?,
            note_id: r.read_i32()?,
            velocity: r.read_f64()?,
        },
        EV_NOTE_OFF => EventKind::NoteOff {
            channel: r.read_u16()?,
            key: r.read_u16()?,
            note_id: r.read_i32()?,
            velocity: r.read_f64()?,
        },
        EV_NOTE_CHOKE => EventKind::NoteChoke {
            channel: r.read_u16()?,
            key: r.read_u16()?,
            note_id: r.read_i32()?,
        },
        EV_MIDI => EventKind::Midi {
            port_index: r.read_u16()?,
            data: r.read_array::<3>()?,
        },
        EV_ALL_NOTES_OFF => EventKind::AllNotesOff,
        EV_ALL_SOUND_OFF => EventKind::AllSoundOff,
        EV_PARAM_VALUE => EventKind::ParamValue {
            param_id: r.read_u32()?,
            cookie: 0,
            note_id: r.read_i32()?,
            port_index: r.read_i16()?,
            channel: r.read_i16()?,
            key: r.read_i16()?,
            value: r.read_f64()?,
        },
        other => return Err(IpcError::UnknownTag(other)),
    };
    Ok(Event {
        sample_offset,
        flags,
        kind,
    })
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_exact(&mut self, len: usize) -> Result<&'a [u8], IpcError> {
        let end = self.pos.checked_add(len).ok_or(IpcError::Truncated)?;
        if end > self.buf.len() {
            return Err(IpcError::Truncated);
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], IpcError> {
        let slice = self.read_exact(N)?;
        let mut arr = [0_u8; N];
        arr.copy_from_slice(slice);
        Ok(arr)
    }

    fn read_u8(&mut self) -> Result<u8, IpcError> {
        Ok(self.read_array::<1>()?[0])
    }

    fn read_u16(&mut self) -> Result<u16, IpcError> {
        Ok(u16::from_le_bytes(self.read_array::<2>()?))
    }

    fn read_i16(&mut self) -> Result<i16, IpcError> {
        Ok(i16::from_le_bytes(self.read_array::<2>()?))
    }

    fn read_u32(&mut self) -> Result<u32, IpcError> {
        Ok(u32::from_le_bytes(self.read_array::<4>()?))
    }

    fn read_i32(&mut self) -> Result<i32, IpcError> {
        Ok(i32::from_le_bytes(self.read_array::<4>()?))
    }

    fn read_u64(&mut self) -> Result<u64, IpcError> {
        Ok(u64::from_le_bytes(self.read_array::<8>()?))
    }

    fn read_f32(&mut self) -> Result<f32, IpcError> {
        Ok(f32::from_le_bytes(self.read_array::<4>()?))
    }

    fn read_f64(&mut self) -> Result<f64, IpcError> {
        Ok(f64::from_le_bytes(self.read_array::<8>()?))
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], IpcError> {
        let len = self.read_u32()? as usize;
        self.read_exact(len)
    }

    fn read_string(&mut self) -> Result<String, IpcError> {
        let bytes = self.read_bytes()?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| IpcError::InvalidUtf8)
    }

    fn read_f32_vec(&mut self, count: usize) -> Result<Vec<f32>, IpcError> {
        let byte_len = count.checked_mul(4).ok_or(IpcError::Truncated)?;
        let raw = self.read_exact(byte_len)?;
        let mut samples = Vec::with_capacity(count);
        for chunk in raw.chunks_exact(4) {
            samples.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_ipc_command_and_response_roundtrip() {
        let mut wire = Vec::new();
        let mut scratch = Vec::new();

        let cmds = [
            WorkerCommand::Handshake(WorkerHandshake::new(WorkerGeneration(7), 48_000, 256)),
            WorkerCommand::LoadDescriptor(WorkerPluginSpec::DelayLatency(128)),
            WorkerCommand::LoadDescriptor(WorkerPluginSpec::Vst3 {
                path: PathBuf::from("/tmp/TestSynth.vst3"),
                stable_id: "0123456789ABCDEF0123456789ABCDEF".to_owned(),
            }),
            WorkerCommand::ProcessBlock {
                generation: WorkerGeneration(7),
                block_index: 42,
                num_frames: 2,
                stereo_f32_samples: vec![0.25, -0.5, 0.75, -1.0],
                param_changes: vec![ParamChange {
                    sample_offset: 1,
                    param_id: 0,
                    value: 0.5,
                }],
                midi_events: vec![
                    Event {
                        sample_offset: 0,
                        flags: 0,
                        kind: EventKind::NoteOn {
                            channel: 0,
                            key: 60,
                            note_id: 1,
                            velocity: 0.8,
                        },
                    },
                    Event {
                        sample_offset: 1,
                        flags: 0,
                        kind: EventKind::Midi {
                            port_index: 0,
                            data: [0x80, 60, 0],
                        },
                    },
                ],
            },
            WorkerCommand::QueryLatency,
            WorkerCommand::SaveState,
            WorkerCommand::LoadState(vec![1, 2, 3, 4]),
            WorkerCommand::Shutdown,
        ];

        for cmd in &cmds {
            write_command(&mut wire, cmd, &mut scratch).expect("encode command");
        }

        let mut reader = wire.as_slice();
        for expected in &cmds {
            let decoded = read_command(&mut reader, &mut scratch).expect("decode command");
            assert_eq!(&decoded, expected);
        }

        let mut resp_wire = Vec::new();
        let resps = [
            WorkerResponse::Ready {
                generation: WorkerGeneration(7),
                latency_samples: 0,
            },
            WorkerResponse::Processed {
                generation: WorkerGeneration(7),
                latency_samples: 128,
                stereo_f32_samples: vec![0.125, -0.25],
            },
            WorkerResponse::StateBlob {
                generation: WorkerGeneration(7),
                bytes: vec![9, 8, 7],
            },
            WorkerResponse::Fault {
                generation: WorkerGeneration(7),
                code: WorkerFaultCode::StaleGeneration,
                message: "stale".to_owned(),
            },
        ];

        for resp in &resps {
            write_response(&mut resp_wire, resp, &mut scratch).expect("encode response");
        }

        let mut resp_reader = resp_wire.as_slice();
        for expected in &resps {
            let decoded = read_response(&mut resp_reader, &mut scratch).expect("decode response");
            assert_eq!(&decoded, expected);
        }
    }
}
