use std::io::{self, BufReader, BufWriter};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use purloom_plugin_host::clap::{ClapLibrary, ClapPluginInstance};
use purloom_plugin_host::ipc::{
    read_command, write_response, IpcError, ParamChange, WorkerCommand, WorkerFaultCode,
    WorkerPluginSpec, WorkerResponse, IPC_MAGIC, IPC_VERSION,
};
use purloom_plugin_host::types::{
    sort_events_in_place, Event, EventKind, PluginInstance, WorkerGeneration,
};
use purloom_plugin_host::vst3::{Vst3Library, Vst3PluginInstance};

enum ActivePlugin {
    Gain {
        gain: f32,
    },
    DelayLatency {
        delay_frames: u32,
        ring_l: Vec<f32>,
        ring_r: Vec<f32>,
        cursor: usize,
    },
    CrashOnBlock {
        crash_block: u64,
    },
    HangMs {
        hang_ms: u64,
    },
    EmitNanOnBlock {
        nan_block: u64,
    },
    Clap {
        instance: ClapPluginInstance,
        in_l: Vec<f32>,
        in_r: Vec<f32>,
        out_l: Vec<f32>,
        out_r: Vec<f32>,
        events: Vec<Event>,
    },
    Vst3 {
        instance: Box<Vst3PluginInstance>,
        in_l: Vec<f32>,
        in_r: Vec<f32>,
        out_l: Vec<f32>,
        out_r: Vec<f32>,
        events: Vec<Event>,
    },
}

impl ActivePlugin {
    fn from_spec(
        spec: WorkerPluginSpec,
        sample_rate: u32,
        max_block_size: u32,
    ) -> Result<Self, String> {
        match spec {
            WorkerPluginSpec::Gain(gain) => Ok(Self::Gain { gain }),
            WorkerPluginSpec::DelayLatency(delay_frames) => {
                let len = delay_frames as usize;
                Ok(Self::DelayLatency {
                    delay_frames,
                    ring_l: vec![0.0; len],
                    ring_r: vec![0.0; len],
                    cursor: 0,
                })
            }
            WorkerPluginSpec::CrashOnBlock(crash_block) => Ok(Self::CrashOnBlock { crash_block }),
            WorkerPluginSpec::HangMs(hang_ms) => Ok(Self::HangMs { hang_ms }),
            WorkerPluginSpec::EmitNanOnBlock(nan_block) => Ok(Self::EmitNanOnBlock { nan_block }),
            WorkerPluginSpec::Clap { path, stable_id } => {
                Self::load_clap(&path, &stable_id, sample_rate, max_block_size)
            }
            WorkerPluginSpec::Vst3 { path, stable_id } => {
                Self::load_vst3(&path, &stable_id, sample_rate, max_block_size)
            }
        }
    }

    fn load_vst3(
        path: &Path,
        stable_id: &str,
        sample_rate: u32,
        max_block_size: u32,
    ) -> Result<Self, String> {
        let library = Arc::new(Vst3Library::load(path).map_err(|e| e.to_string())?);
        let descriptors = library.descriptors(path).map_err(|e| e.to_string())?;
        let desc = if stable_id.is_empty() {
            descriptors.first()
        } else {
            descriptors
                .iter()
                .find(|d| d.stable_id == stable_id || d.name == stable_id)
        }
        .ok_or_else(|| {
            format!(
                "no VST3 descriptor matching '{stable_id}' in {}",
                path.display()
            )
        })?;
        let instance = Vst3PluginInstance::instantiate_from_library(
            library,
            desc,
            sample_rate,
            max_block_size,
        )
        .map_err(|e| e.to_string())?;
        let cap = max_block_size as usize;
        Ok(Self::Vst3 {
            instance: Box::new(instance),
            in_l: vec![0.0; cap],
            in_r: vec![0.0; cap],
            out_l: vec![0.0; cap],
            out_r: vec![0.0; cap],
            events: Vec::with_capacity(64),
        })
    }

    fn load_clap(
        path: &Path,
        stable_id: &str,
        sample_rate: u32,
        max_block_size: u32,
    ) -> Result<Self, String> {
        let library = Arc::new(ClapLibrary::load(path).map_err(|e| e.to_string())?);
        let descriptors = library.descriptors(path).map_err(|e| e.to_string())?;
        let desc = if stable_id.is_empty() {
            descriptors.first()
        } else {
            descriptors.iter().find(|d| d.stable_id == stable_id)
        }
        .ok_or_else(|| {
            format!(
                "no CLAP descriptor matching '{stable_id}' in {}",
                path.display()
            )
        })?;
        let instance = ClapPluginInstance::instantiate_from_library(
            library,
            desc,
            sample_rate,
            max_block_size,
        )
        .map_err(|e| e.to_string())?;
        let cap = max_block_size as usize;
        Ok(Self::Clap {
            instance,
            in_l: vec![0.0; cap],
            in_r: vec![0.0; cap],
            out_l: vec![0.0; cap],
            out_r: vec![0.0; cap],
            events: Vec::with_capacity(64),
        })
    }

    fn latency_samples(&self) -> u32 {
        match self {
            Self::DelayLatency { delay_frames, .. } => *delay_frames,
            Self::Clap { instance, .. } => instance.latency_frames(),
            Self::Vst3 { instance, .. } => instance.latency_frames(),
            Self::Gain { .. }
            | Self::CrashOnBlock { .. }
            | Self::HangMs { .. }
            | Self::EmitNanOnBlock { .. } => 0,
        }
    }

    fn process(
        &mut self,
        block_index: u64,
        num_frames: usize,
        stereo_in: &[f32],
        param_changes: &[ParamChange],
        midi_events: &[Event],
        stereo_out: &mut Vec<f32>,
    ) -> Result<(), String> {
        stereo_out.clear();
        stereo_out.resize(num_frames * 2, 0.0);

        match self {
            Self::Gain { gain } => {
                let mut sorted_changes = param_changes.to_vec();
                sorted_changes.sort_by_key(|c| c.sample_offset);
                let mut change_idx = 0;
                for frame in 0..num_frames {
                    while change_idx < sorted_changes.len()
                        && sorted_changes[change_idx].sample_offset as usize <= frame
                    {
                        if sorted_changes[change_idx].param_id == 0 {
                            *gain = sorted_changes[change_idx].value as f32;
                        }
                        change_idx += 1;
                    }
                    let base = frame * 2;
                    stereo_out[base] = stereo_in[base] * *gain;
                    stereo_out[base + 1] = stereo_in[base + 1] * *gain;
                }
                Ok(())
            }
            Self::DelayLatency {
                delay_frames,
                ring_l,
                ring_r,
                cursor,
            } => {
                if *delay_frames == 0 {
                    stereo_out.copy_from_slice(stereo_in);
                    return Ok(());
                }
                let len = ring_l.len();
                for frame in 0..num_frames {
                    let base = frame * 2;
                    stereo_out[base] = ring_l[*cursor];
                    stereo_out[base + 1] = ring_r[*cursor];
                    ring_l[*cursor] = stereo_in[base];
                    ring_r[*cursor] = stereo_in[base + 1];
                    *cursor += 1;
                    if *cursor >= len {
                        *cursor = 0;
                    }
                }
                Ok(())
            }
            Self::CrashOnBlock { crash_block } => {
                if block_index == *crash_block {
                    std::process::abort();
                }
                stereo_out.copy_from_slice(stereo_in);
                Ok(())
            }
            Self::HangMs { hang_ms } => {
                std::thread::sleep(Duration::from_millis(*hang_ms));
                stereo_out.copy_from_slice(stereo_in);
                Ok(())
            }
            Self::EmitNanOnBlock { nan_block } => {
                if block_index == *nan_block {
                    for (idx, sample) in stereo_out.iter_mut().enumerate() {
                        *sample = match idx % 3 {
                            0 => f32::NAN,
                            1 => f32::INFINITY,
                            _ => f32::NEG_INFINITY,
                        };
                    }
                } else {
                    stereo_out.copy_from_slice(stereo_in);
                }
                Ok(())
            }
            Self::Clap {
                instance,
                in_l,
                in_r,
                out_l,
                out_r,
                events,
            } => {
                if in_l.len() < num_frames {
                    return Err(format!(
                        "block size {num_frames} exceeds activated max_block_size {}",
                        in_l.len()
                    ));
                }
                for frame in 0..num_frames {
                    in_l[frame] = stereo_in[frame * 2];
                    in_r[frame] = stereo_in[frame * 2 + 1];
                }
                events.clear();
                events.extend_from_slice(midi_events);
                for change in param_changes {
                    events.push(Event {
                        sample_offset: change.sample_offset,
                        flags: 0,
                        kind: EventKind::ParamValue {
                            param_id: change.param_id,
                            cookie: 0,
                            note_id: -1,
                            port_index: -1,
                            channel: -1,
                            key: -1,
                            value: change.value,
                        },
                    });
                }
                sort_events_in_place(events);
                let audio_in: [&[f32]; 2] = [&in_l[..num_frames], &in_r[..num_frames]];
                let mut audio_out: [&mut [f32]; 2] =
                    [&mut out_l[..num_frames], &mut out_r[..num_frames]];
                instance
                    .process(&audio_in, &mut audio_out, events, &[])
                    .map_err(|e| e.to_string())?;
                for frame in 0..num_frames {
                    stereo_out[frame * 2] = out_l[frame];
                    stereo_out[frame * 2 + 1] = out_r[frame];
                }
                Ok(())
            }
            Self::Vst3 {
                instance,
                in_l,
                in_r,
                out_l,
                out_r,
                events,
            } => {
                if in_l.len() < num_frames {
                    return Err(format!(
                        "block size {num_frames} exceeds activated max_block_size {}",
                        in_l.len()
                    ));
                }
                for frame in 0..num_frames {
                    in_l[frame] = stereo_in[frame * 2];
                    in_r[frame] = stereo_in[frame * 2 + 1];
                }
                events.clear();
                events.extend_from_slice(midi_events);
                for change in param_changes {
                    events.push(Event {
                        sample_offset: change.sample_offset,
                        flags: 0,
                        kind: EventKind::ParamValue {
                            param_id: change.param_id,
                            cookie: 0,
                            note_id: -1,
                            port_index: -1,
                            channel: -1,
                            key: -1,
                            value: change.value,
                        },
                    });
                }
                sort_events_in_place(events);
                let audio_in: [&[f32]; 2] = [&in_l[..num_frames], &in_r[..num_frames]];
                let mut audio_out: [&mut [f32]; 2] =
                    [&mut out_l[..num_frames], &mut out_r[..num_frames]];
                instance
                    .process(&audio_in, &mut audio_out, events, &[])
                    .map_err(|e| e.to_string())?;
                for frame in 0..num_frames {
                    stereo_out[frame * 2] = out_l[frame];
                    stereo_out[frame * 2 + 1] = out_r[frame];
                }
                Ok(())
            }
        }
    }

    fn save_state(&mut self) -> Result<Vec<u8>, String> {
        match self {
            Self::Gain { gain } => Ok(gain.to_le_bytes().to_vec()),
            Self::DelayLatency { delay_frames, .. } => Ok(delay_frames.to_le_bytes().to_vec()),
            Self::CrashOnBlock { crash_block } => Ok(crash_block.to_le_bytes().to_vec()),
            Self::HangMs { hang_ms } => Ok(hang_ms.to_le_bytes().to_vec()),
            Self::EmitNanOnBlock { nan_block } => Ok(nan_block.to_le_bytes().to_vec()),
            Self::Clap { instance, .. } => instance.save_opaque_state().map_err(|e| e.to_string()),
            Self::Vst3 { instance, .. } => instance.save_opaque_state().map_err(|e| e.to_string()),
        }
    }

    fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        match self {
            Self::Gain { gain } => {
                let raw: [u8; 4] = bytes
                    .try_into()
                    .map_err(|_| "gain state must be 4 bytes".to_owned())?;
                let restored = f32::from_le_bytes(raw);
                if !restored.is_finite() {
                    return Err("gain state must be finite".to_owned());
                }
                *gain = restored;
                Ok(())
            }
            Self::DelayLatency {
                delay_frames,
                ring_l,
                ring_r,
                cursor,
            } => {
                let raw: [u8; 4] = bytes
                    .try_into()
                    .map_err(|_| "delay state must be 4 bytes".to_owned())?;
                let frames = u32::from_le_bytes(raw);
                *delay_frames = frames;
                ring_l.clear();
                ring_l.resize(frames as usize, 0.0);
                ring_r.clear();
                ring_r.resize(frames as usize, 0.0);
                *cursor = 0;
                Ok(())
            }
            Self::CrashOnBlock { crash_block } => {
                let raw: [u8; 8] = bytes
                    .try_into()
                    .map_err(|_| "crash state must be 8 bytes".to_owned())?;
                *crash_block = u64::from_le_bytes(raw);
                Ok(())
            }
            Self::HangMs { hang_ms } => {
                let raw: [u8; 8] = bytes
                    .try_into()
                    .map_err(|_| "hang state must be 8 bytes".to_owned())?;
                *hang_ms = u64::from_le_bytes(raw);
                Ok(())
            }
            Self::EmitNanOnBlock { nan_block } => {
                let raw: [u8; 8] = bytes
                    .try_into()
                    .map_err(|_| "nan state must be 8 bytes".to_owned())?;
                *nan_block = u64::from_le_bytes(raw);
                Ok(())
            }
            Self::Clap { instance, .. } => {
                instance.load_opaque_state(bytes).map_err(|e| e.to_string())
            }
            Self::Vst3 { instance, .. } => {
                instance.load_opaque_state(bytes).map_err(|e| e.to_string())
            }
        }
    }
}

fn run_worker() -> Result<(), IpcError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut in_scratch = Vec::with_capacity(4096);
    let mut out_scratch = Vec::with_capacity(4096);
    let mut audio_out = Vec::new();

    let first = match read_command(&mut reader, &mut in_scratch) {
        Ok(cmd) => cmd,
        Err(IpcError::UnexpectedEof) => return Ok(()),
        Err(err) => return Err(err),
    };

    let (active_gen, sample_rate, max_block_size) = match first {
        WorkerCommand::Handshake(hs) if hs.magic == IPC_MAGIC && hs.version == IPC_VERSION => {
            write_response(
                &mut writer,
                &WorkerResponse::Ready {
                    generation: hs.generation,
                    latency_samples: 0,
                },
                &mut out_scratch,
            )?;
            (hs.generation, hs.sample_rate, hs.max_block_size)
        }
        _ => {
            let _ = write_response(
                &mut writer,
                &WorkerResponse::Fault {
                    generation: WorkerGeneration(0),
                    code: WorkerFaultCode::ProtocolError,
                    message: "expected valid Handshake as first message".to_owned(),
                },
                &mut out_scratch,
            );
            return Ok(());
        }
    };

    let mut plugin: Option<ActivePlugin> = None;

    loop {
        let cmd = match read_command(&mut reader, &mut in_scratch) {
            Ok(cmd) => cmd,
            Err(IpcError::UnexpectedEof) => break,
            Err(err) => return Err(err),
        };

        let response = match cmd {
            WorkerCommand::Handshake(_) => WorkerResponse::Fault {
                generation: active_gen,
                code: WorkerFaultCode::ProtocolError,
                message: "duplicate Handshake".to_owned(),
            },
            WorkerCommand::LoadDescriptor(spec) => {
                match ActivePlugin::from_spec(spec, sample_rate, max_block_size) {
                    Ok(loaded) => {
                        let latency_samples = loaded.latency_samples();
                        plugin = Some(loaded);
                        WorkerResponse::Ready {
                            generation: active_gen,
                            latency_samples,
                        }
                    }
                    Err(message) => WorkerResponse::Fault {
                        generation: active_gen,
                        code: WorkerFaultCode::LoadFailed,
                        message,
                    },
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
                if generation != active_gen {
                    WorkerResponse::Fault {
                        generation: active_gen,
                        code: WorkerFaultCode::StaleGeneration,
                        message: format!(
                            "expected generation {}, got {}",
                            active_gen.0, generation.0
                        ),
                    }
                } else if num_frames > max_block_size
                    || stereo_f32_samples.len() != (num_frames as usize).saturating_mul(2)
                {
                    WorkerResponse::Fault {
                        generation: active_gen,
                        code: WorkerFaultCode::ProcessFailed,
                        message: format!(
                            "invalid block layout: num_frames={num_frames}, samples={}, max={max_block_size}",
                            stereo_f32_samples.len()
                        ),
                    }
                } else if let Some(active) = plugin.as_mut() {
                    match active.process(
                        block_index,
                        num_frames as usize,
                        &stereo_f32_samples,
                        &param_changes,
                        &midi_events,
                        &mut audio_out,
                    ) {
                        Ok(()) => WorkerResponse::Processed {
                            generation: active_gen,
                            latency_samples: active.latency_samples(),
                            stereo_f32_samples: audio_out.clone(),
                        },
                        Err(message) => WorkerResponse::Fault {
                            generation: active_gen,
                            code: WorkerFaultCode::ProcessFailed,
                            message,
                        },
                    }
                } else {
                    WorkerResponse::Fault {
                        generation: active_gen,
                        code: WorkerFaultCode::NotLoaded,
                        message: "no plugin loaded".to_owned(),
                    }
                }
            }
            WorkerCommand::QueryLatency => {
                let latency_samples = plugin.as_ref().map_or(0, ActivePlugin::latency_samples);
                WorkerResponse::Latency {
                    generation: active_gen,
                    latency_samples,
                }
            }
            WorkerCommand::SaveState => match plugin.as_mut() {
                Some(active) => match active.save_state() {
                    Ok(bytes) => WorkerResponse::StateBlob {
                        generation: active_gen,
                        bytes,
                    },
                    Err(message) => WorkerResponse::Fault {
                        generation: active_gen,
                        code: WorkerFaultCode::StateFailed,
                        message,
                    },
                },
                None => WorkerResponse::Fault {
                    generation: active_gen,
                    code: WorkerFaultCode::NotLoaded,
                    message: "no plugin loaded".to_owned(),
                },
            },
            WorkerCommand::LoadState(bytes) => match plugin.as_mut() {
                Some(active) => match active.load_state(&bytes) {
                    Ok(()) => WorkerResponse::Ready {
                        generation: active_gen,
                        latency_samples: active.latency_samples(),
                    },
                    Err(message) => WorkerResponse::Fault {
                        generation: active_gen,
                        code: WorkerFaultCode::StateFailed,
                        message,
                    },
                },
                None => WorkerResponse::Fault {
                    generation: active_gen,
                    code: WorkerFaultCode::NotLoaded,
                    message: "no plugin loaded".to_owned(),
                },
            },
            WorkerCommand::Shutdown => {
                let latency_samples = plugin.as_ref().map_or(0, ActivePlugin::latency_samples);
                let _ = write_response(
                    &mut writer,
                    &WorkerResponse::Ready {
                        generation: active_gen,
                        latency_samples,
                    },
                    &mut out_scratch,
                );
                break;
            }
        };

        write_response(&mut writer, &response, &mut out_scratch)?;
    }

    Ok(())
}

#[cfg(windows)]
fn suppress_crash_dialogs() {
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetErrorMode(u_mode: u32) -> u32;
    }
    // SAFETY: Process-wide Windows error mode flag suppressing interactive crash dialogs.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
}

fn try_run_probe_cli() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    let mut probe_clap_path: Option<std::path::PathBuf> = None;
    let mut probe_vst3_path: Option<std::path::PathBuf> = None;
    let mut simulate_crash = false;
    let mut simulate_hang_ms: Option<u64> = None;

    while let Some(arg) = args.next() {
        if arg == "--probe-clap" {
            let Some(path) = args.next() else {
                return Some(2);
            };
            probe_clap_path = Some(std::path::PathBuf::from(path));
        } else if arg == "--probe-vst3" {
            let Some(path) = args.next() else {
                return Some(2);
            };
            probe_vst3_path = Some(std::path::PathBuf::from(path));
        } else if arg == "--probe-simulate-crash" {
            simulate_crash = true;
        } else if arg == "--probe-simulate-hang-ms" {
            let Some(ms) = args
                .next()
                .and_then(|val| val.to_str().and_then(|s| s.parse::<u64>().ok()))
            else {
                return Some(2);
            };
            simulate_hang_ms = Some(ms);
        }
    }

    let (is_vst3, path) = if let Some(p) = probe_vst3_path {
        (true, p)
    } else if let Some(p) = probe_clap_path {
        (false, p)
    } else {
        return None;
    };
    if simulate_crash {
        std::process::abort();
    }
    if let Some(ms) = simulate_hang_ms {
        std::thread::sleep(Duration::from_millis(ms));
    }

    let outcome = if is_vst3 {
        purloom_plugin_host::scanner::run_in_worker_vst3_probe(&path)
    } else {
        purloom_plugin_host::scanner::run_in_worker_clap_probe(&path)
    };
    let frame = purloom_plugin_host::scanner::encode_probe_wire_output(&outcome);
    let mut stdout = io::stdout().lock();
    if io::Write::write_all(&mut stdout, &frame).is_err() || io::Write::flush(&mut stdout).is_err()
    {
        return Some(3);
    }
    Some(0)
}

fn main() {
    #[cfg(windows)]
    suppress_crash_dialogs();

    if let Some(code) = try_run_probe_cli() {
        std::process::exit(code);
    }

    if run_worker().is_err() {
        std::process::exit(2);
    }
}
