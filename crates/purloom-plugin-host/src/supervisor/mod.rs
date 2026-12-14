use std::io::BufWriter;
use std::path::PathBuf;
use std::process::{Child, ChildStdin};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::ipc::{
    IpcError, ParamChange, WorkerCommand, WorkerFaultCode, WorkerPluginSpec, WorkerResponse,
};
use crate::types::{
    Event, EventKind, ParamModEvent, PluginError, PluginInstance, PluginStatus, RawWindowHandle,
    WorkerGeneration,
};
use crate::worker::BypassOnFaultPolicy;

mod backend;
mod bridge;
mod process;

pub use backend::WorkerSupervisorBackend;
pub use bridge::{
    decode_midi_channel_message, DecodedMidiMessage, WorkerBridgeInstance, WorkerStateReader,
};
pub use process::resolve_worker_binary;

use bridge::{BRIDGE_MAX_EVENTS, BRIDGE_MAX_PARAM_CHANGES};

pub const WORKER_BINARY_NAME: &str = "purloom-plugin-worker";

#[derive(Clone, Debug)]
pub struct SupervisorConfig {
    pub worker_binary: Option<PathBuf>,
    pub sample_rate: u32,
    pub max_block_size: u32,
    pub process_timeout: Duration,
    pub control_timeout: Duration,
    pub bypass_policy: BypassOnFaultPolicy,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            worker_binary: None,
            sample_rate: 48_000,
            max_block_size: 512,
            process_timeout: Duration::from_millis(100),
            control_timeout: Duration::from_secs(2),
            bypass_policy: BypassOnFaultPolicy::CleanBypass,
        }
    }
}

impl SupervisorConfig {
    #[must_use]
    pub fn with_worker_binary(mut self, path: impl Into<PathBuf>) -> Self {
        self.worker_binary = Some(path.into());
        self
    }

    #[must_use]
    pub const fn with_audio_format(mut self, sample_rate: u32, max_block_size: u32) -> Self {
        self.sample_rate = sample_rate;
        self.max_block_size = max_block_size;
        self
    }

    #[must_use]
    pub const fn with_process_timeout(mut self, timeout: Duration) -> Self {
        self.process_timeout = timeout;
        self
    }

    #[must_use]
    pub const fn with_bypass_policy(mut self, policy: BypassOnFaultPolicy) -> Self {
        self.bypass_policy = policy;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SupervisorFault {
    WorkerCrashed {
        generation: WorkerGeneration,
        exit_code: Option<i32>,
        detail: String,
    },
    WatchdogTimeout {
        generation: WorkerGeneration,
        timeout: Duration,
    },
    NonFiniteOutput {
        generation: WorkerGeneration,
        block_index: u64,
        non_finite_count: usize,
    },
    StaleGeneration {
        expected: WorkerGeneration,
        got: WorkerGeneration,
    },
    ProtocolError {
        generation: WorkerGeneration,
        detail: String,
    },
    PluginFault {
        generation: WorkerGeneration,
        code: WorkerFaultCode,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessOutcome {
    pub status: PluginStatus,
    pub generation: WorkerGeneration,
    pub latency_samples: u32,
    pub bypassed: bool,
    pub fault: Option<SupervisorFault>,
}

pub(super) struct ChildHandle {
    pub(super) child: Child,
    pub(super) stdin: Option<BufWriter<ChildStdin>>,
    pub(super) responses: Receiver<Result<WorkerResponse, IpcError>>,
    pub(super) reader_thread: Option<JoinHandle<()>>,
    pub(super) pid: u32,
}

pub(super) enum RecvFailure {
    Timeout,
    Crashed {
        exit_code: Option<i32>,
        detail: String,
    },
    Stale {
        expected: WorkerGeneration,
        got: WorkerGeneration,
    },
    NoWorker,
}

pub struct PluginWorkerSupervisor {
    pub(super) config: SupervisorConfig,
    pub(super) worker_binary: PathBuf,
    pub(super) spec: WorkerPluginSpec,
    pub(super) generation: WorkerGeneration,
    pub(super) status: PluginStatus,
    pub(super) latency_samples: u32,
    pub(super) next_block_index: u64,
    pub(super) last_fault: Option<SupervisorFault>,
    pub(super) last_saved_state: Option<Vec<u8>>,
    pub(super) stale_replies_dropped: u64,
    pub(super) child: Option<ChildHandle>,
    pub(super) wire_scratch: Vec<u8>,
    pub(super) planar_scratch: Vec<f32>,
    pub(super) planar_out_scratch: Vec<f32>,
    offline: bool,
}

impl PluginWorkerSupervisor {
    /// Live playback can fall back to dry audio, but offline media must not silently do so.
    #[must_use]
    pub fn for_offline_render(mut self) -> Self {
        self.offline = true;
        self
    }

    #[must_use]
    pub const fn generation(&self) -> WorkerGeneration {
        self.generation
    }

    #[must_use]
    pub const fn status(&self) -> PluginStatus {
        self.status
    }

    #[must_use]
    pub const fn latency_samples(&self) -> u32 {
        self.latency_samples
    }

    #[must_use]
    pub const fn last_fault(&self) -> Option<&SupervisorFault> {
        self.last_fault.as_ref()
    }

    #[must_use]
    pub const fn stale_replies_dropped(&self) -> u64 {
        self.stale_replies_dropped
    }

    #[must_use]
    pub fn child_pid(&self) -> Option<u32> {
        self.child.as_ref().map(|c| c.pid)
    }

    pub fn clear_bypass(&mut self) {
        if self.status == PluginStatus::Bypassed && self.child.is_some() {
            self.status = PluginStatus::Ready;
        }
    }

    pub fn validate_response(
        &mut self,
        response: WorkerResponse,
    ) -> Result<WorkerResponse, SupervisorFault> {
        let got = response.generation();
        if got == self.generation {
            Ok(response)
        } else {
            self.stale_replies_dropped = self.stale_replies_dropped.saturating_add(1);
            Err(SupervisorFault::StaleGeneration {
                expected: self.generation,
                got,
            })
        }
    }

    pub fn process_stereo_block(
        &mut self,
        input: &[f32],
        output: &mut [f32],
        param_changes: &[ParamChange],
    ) -> ProcessOutcome {
        self.process_stereo_block_with_events(input, output, param_changes, &[])
    }

    pub fn process_stereo_block_with_events(
        &mut self,
        input: &[f32],
        output: &mut [f32],
        param_changes: &[ParamChange],
        midi_events: &[Event],
    ) -> ProcessOutcome {
        let block_index = self.next_block_index;
        self.next_block_index = self.next_block_index.saturating_add(1);
        self.process_stereo_block_at_with_events(
            block_index,
            input,
            output,
            param_changes,
            midi_events,
        )
    }

    pub fn process_stereo_block_at(
        &mut self,
        block_index: u64,
        input: &[f32],
        output: &mut [f32],
        param_changes: &[ParamChange],
    ) -> ProcessOutcome {
        self.process_stereo_block_at_with_events(block_index, input, output, param_changes, &[])
    }

    pub fn process_stereo_block_at_with_events(
        &mut self,
        block_index: u64,
        input: &[f32],
        output: &mut [f32],
        param_changes: &[ParamChange],
        midi_events: &[Event],
    ) -> ProcessOutcome {
        if input.len() != output.len() || input.len() % 2 != 0 {
            let fault = SupervisorFault::ProtocolError {
                generation: self.generation,
                detail: format!(
                    "invalid stereo buffer lengths: in={}, out={}",
                    input.len(),
                    output.len()
                ),
            };
            self.write_fallback(input, output);
            self.last_fault = Some(fault.clone());
            return ProcessOutcome {
                status: self.status,
                generation: self.generation,
                latency_samples: self.latency_samples,
                bypassed: true,
                fault: Some(fault),
            };
        }

        let num_frames = (input.len() / 2) as u32;
        if num_frames > self.config.max_block_size {
            let fault = SupervisorFault::ProtocolError {
                generation: self.generation,
                detail: format!(
                    "num_frames {num_frames} exceeds max_block_size {}",
                    self.config.max_block_size
                ),
            };
            self.write_fallback(input, output);
            self.last_fault = Some(fault.clone());
            return ProcessOutcome {
                status: self.status,
                generation: self.generation,
                latency_samples: self.latency_samples,
                bypassed: true,
                fault: Some(fault),
            };
        }

        if self.status != PluginStatus::Ready {
            self.write_fallback(input, output);
            return ProcessOutcome {
                status: self.status,
                generation: self.generation,
                latency_samples: self.latency_samples,
                bypassed: true,
                fault: self.last_fault.clone(),
            };
        }

        let cmd = WorkerCommand::ProcessBlock {
            generation: self.generation,
            block_index,
            num_frames,
            stereo_f32_samples: input.to_vec(),
            param_changes: param_changes.to_vec(),
            midi_events: midi_events.to_vec(),
        };

        match self.send_and_recv(&cmd, self.config.process_timeout) {
            Ok(WorkerResponse::Processed {
                generation,
                latency_samples,
                stereo_f32_samples,
            }) => {
                if stereo_f32_samples.len() != output.len() {
                    let fault = SupervisorFault::ProtocolError {
                        generation,
                        detail: format!(
                            "worker returned {} samples, expected {}",
                            stereo_f32_samples.len(),
                            output.len()
                        ),
                    };
                    self.status = PluginStatus::Bypassed;
                    self.last_fault = Some(fault.clone());
                    self.write_fallback(input, output);
                    return ProcessOutcome {
                        status: self.status,
                        generation,
                        latency_samples: self.latency_samples,
                        bypassed: true,
                        fault: Some(fault),
                    };
                }

                let non_finite_count = stereo_f32_samples
                    .iter()
                    .filter(|sample| !sample.is_finite())
                    .count();
                if non_finite_count > 0 {
                    let fault = SupervisorFault::NonFiniteOutput {
                        generation,
                        block_index,
                        non_finite_count,
                    };
                    self.status = PluginStatus::Bypassed;
                    self.last_fault = Some(fault.clone());
                    self.write_fallback(input, output);
                    return ProcessOutcome {
                        status: self.status,
                        generation,
                        latency_samples: self.latency_samples,
                        bypassed: true,
                        fault: Some(fault),
                    };
                }

                self.latency_samples = latency_samples;
                output.copy_from_slice(&stereo_f32_samples);
                ProcessOutcome {
                    status: PluginStatus::Ready,
                    generation,
                    latency_samples,
                    bypassed: false,
                    fault: None,
                }
            }
            Ok(WorkerResponse::Fault {
                generation,
                code,
                message,
            }) => {
                let fault = SupervisorFault::PluginFault {
                    generation,
                    code,
                    message,
                };
                self.status = PluginStatus::Bypassed;
                self.last_fault = Some(fault.clone());
                self.write_fallback(input, output);
                ProcessOutcome {
                    status: self.status,
                    generation,
                    latency_samples: self.latency_samples,
                    bypassed: true,
                    fault: Some(fault),
                }
            }
            Ok(other) => {
                let fault = SupervisorFault::ProtocolError {
                    generation: other.generation(),
                    detail: format!("unexpected response to ProcessBlock: {other:?}"),
                };
                self.status = PluginStatus::Bypassed;
                self.last_fault = Some(fault.clone());
                self.write_fallback(input, output);
                ProcessOutcome {
                    status: self.status,
                    generation: self.generation,
                    latency_samples: self.latency_samples,
                    bypassed: true,
                    fault: Some(fault),
                }
            }
            Err(RecvFailure::Timeout) => {
                let fault = SupervisorFault::WatchdogTimeout {
                    generation: self.generation,
                    timeout: self.config.process_timeout,
                };
                self.status = PluginStatus::Crashed;
                self.last_fault = Some(fault.clone());
                self.write_fallback(input, output);
                ProcessOutcome {
                    status: self.status,
                    generation: self.generation,
                    latency_samples: self.latency_samples,
                    bypassed: true,
                    fault: Some(fault),
                }
            }
            Err(RecvFailure::Crashed { exit_code, detail }) => {
                let fault = SupervisorFault::WorkerCrashed {
                    generation: self.generation,
                    exit_code,
                    detail,
                };
                self.status = PluginStatus::Crashed;
                self.last_fault = Some(fault.clone());
                self.write_fallback(input, output);
                ProcessOutcome {
                    status: self.status,
                    generation: self.generation,
                    latency_samples: self.latency_samples,
                    bypassed: true,
                    fault: Some(fault),
                }
            }
            Err(RecvFailure::Stale { expected, got }) => {
                let fault = SupervisorFault::StaleGeneration { expected, got };
                self.status = PluginStatus::Bypassed;
                self.last_fault = Some(fault.clone());
                self.write_fallback(input, output);
                ProcessOutcome {
                    status: self.status,
                    generation: self.generation,
                    latency_samples: self.latency_samples,
                    bypassed: true,
                    fault: Some(fault),
                }
            }
            Err(RecvFailure::NoWorker) => {
                let fault = SupervisorFault::WorkerCrashed {
                    generation: self.generation,
                    exit_code: None,
                    detail: "no active worker process".to_owned(),
                };
                self.status = PluginStatus::Crashed;
                self.last_fault = Some(fault.clone());
                self.write_fallback(input, output);
                ProcessOutcome {
                    status: self.status,
                    generation: self.generation,
                    latency_samples: self.latency_samples,
                    bypassed: true,
                    fault: Some(fault),
                }
            }
        }
    }
}

impl Drop for PluginWorkerSupervisor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl PluginInstance for PluginWorkerSupervisor {
    fn latency_frames(&self) -> u32 {
        self.latency_samples
    }

    fn process(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        let frames = audio_out
            .first()
            .map(|ch| ch.len())
            .or_else(|| audio_in.first().map(|ch| ch.len()))
            .unwrap_or(0);
        if frames == 0 {
            return Ok(());
        }
        let sample_count = frames * 2;
        if sample_count > self.planar_scratch.len() || sample_count > self.planar_out_scratch.len()
        {
            return Err(PluginError::InvalidBufferLayout(format!(
                "frames {frames} exceeds pre-allocated max_block_size {}",
                self.config.max_block_size
            )));
        }

        for frame in 0..frames {
            self.planar_scratch[frame * 2] = audio_in
                .first()
                .and_then(|ch| ch.get(frame).copied())
                .unwrap_or(0.0);
            self.planar_scratch[frame * 2 + 1] = audio_in
                .get(1)
                .or_else(|| audio_in.first())
                .and_then(|ch| ch.get(frame).copied())
                .unwrap_or(0.0);
        }

        let mut param_changes = [ParamChange {
            sample_offset: 0,
            param_id: 0,
            value: 0.0,
        }; BRIDGE_MAX_PARAM_CHANGES];
        let mut param_count = 0usize;
        let mut midi_events = [Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::AllNotesOff,
        }; BRIDGE_MAX_EVENTS];
        let mut midi_count = 0usize;
        for event in events {
            match event.kind {
                EventKind::ParamValue {
                    param_id, value, ..
                } => {
                    if param_count < BRIDGE_MAX_PARAM_CHANGES {
                        param_changes[param_count] = ParamChange {
                            sample_offset: event.sample_offset,
                            param_id,
                            value,
                        };
                        param_count += 1;
                    }
                }
                _ => {
                    if midi_count < BRIDGE_MAX_EVENTS {
                        midi_events[midi_count] = *event;
                        midi_count += 1;
                    }
                }
            }
        }

        if self.offline && (param_count + midi_count != events.len() || !param_mods.is_empty()) {
            return Err(PluginError::ProcessFailed(
                "cannot faithfully forward all offline plugin events".to_owned(),
            ));
        }
        let latency = self.latency_samples;
        let input_buf = std::mem::take(&mut self.planar_scratch);
        let mut output_buf = std::mem::take(&mut self.planar_out_scratch);
        let outcome = self.process_stereo_block_with_events(
            &input_buf[..sample_count],
            &mut output_buf[..sample_count],
            &param_changes[..param_count],
            &midi_events[..midi_count],
        );

        for frame in 0..frames {
            if let Some(ch_l) = audio_out.first_mut() {
                if frame < ch_l.len() {
                    ch_l[frame] = output_buf[frame * 2];
                }
            }
            if let Some(ch_r) = audio_out.get_mut(1) {
                if frame < ch_r.len() {
                    ch_r[frame] = output_buf[frame * 2 + 1];
                }
            }
        }

        self.planar_scratch = input_buf;
        self.planar_out_scratch = output_buf;

        if self.offline && (outcome.bypassed || outcome.latency_samples != latency) {
            return Err(PluginError::ProcessFailed(
                "plugin bypassed or changed latency during offline render".to_owned(),
            ));
        }
        match outcome.fault {
            None => Ok(()),
            Some(SupervisorFault::WatchdogTimeout { generation, .. }) => {
                Err(PluginError::WorkerTimedOut { generation })
            }
            Some(SupervisorFault::WorkerCrashed {
                generation,
                exit_code,
                detail,
            }) => {
                if let Some(code) = exit_code {
                    Err(PluginError::ProcessDied(Some(code)))
                } else {
                    Err(PluginError::WorkerCrashed {
                        generation,
                        reason: detail,
                    })
                }
            }
            Some(SupervisorFault::StaleGeneration { expected, got }) => {
                Err(PluginError::StaleGeneration { expected, got })
            }
            Some(SupervisorFault::NonFiniteOutput { .. }) => Ok(()),
            Some(SupervisorFault::ProtocolError { detail, .. }) => {
                Err(PluginError::ProcessFailed(detail))
            }
            Some(SupervisorFault::PluginFault { message, .. }) => {
                Err(PluginError::ProcessFailed(message))
            }
        }
    }

    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
        self.save_state()
    }

    fn load_opaque_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        self.load_state(bytes)
    }

    fn open_editor(&mut self, _parent: RawWindowHandle, _scale: f32) -> Result<(), PluginError> {
        Err(PluginError::Unsupported(
            "out-of-process editor embedding is not configured on this supervisor".to_owned(),
        ))
    }

    fn close_editor(&mut self) {}
}
