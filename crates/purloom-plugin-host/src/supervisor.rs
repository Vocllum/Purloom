use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::ipc::{
    read_response, write_command, IpcError, ParamChange, WorkerCommand, WorkerFaultCode,
    WorkerHandshake, WorkerPluginSpec, WorkerResponse,
};
use crate::types::{
    Event, EventKind, ParamModEvent, PluginError, PluginInstance, PluginStatus, RawWindowHandle,
    WorkerGeneration,
};
use crate::worker::BypassOnFaultPolicy;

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

pub fn resolve_worker_binary(override_path: Option<&Path>) -> Result<PathBuf, PluginError> {
    if let Some(path) = override_path {
        if path.exists() {
            return Ok(path.to_path_buf());
        }
        return Err(PluginError::LoadFailed(format!(
            "configured worker binary does not exist: {}",
            path.display()
        )));
    }

    if let Some(env_bin) = option_env!("CARGO_BIN_EXE_purloom-plugin-worker") {
        let p = PathBuf::from(env_bin);
        if p.exists() {
            return Ok(p);
        }
    }

    let exe_name = format!("{WORKER_BINARY_NAME}{}", std::env::consts::EXE_SUFFIX);
    if let Ok(current) = std::env::current_exe() {
        if let Some(dir) = current.parent() {
            let sibling = dir.join(&exe_name);
            if sibling.exists() {
                return Ok(sibling);
            }
            if dir.file_name().is_some_and(|name| name == "deps") {
                if let Some(parent) = dir.parent() {
                    let target_bin = parent.join(&exe_name);
                    if target_bin.exists() {
                        return Ok(target_bin);
                    }
                }
            }
        }
    }

    Err(PluginError::LoadFailed(format!(
        "could not locate worker executable '{exe_name}'"
    )))
}

struct ChildHandle {
    child: Child,
    stdin: Option<BufWriter<ChildStdin>>,
    responses: Receiver<Result<WorkerResponse, IpcError>>,
    reader_thread: Option<JoinHandle<()>>,
    pid: u32,
}

impl ChildHandle {
    fn spawn(binary: &Path) -> Result<Self, PluginError> {
        let mut child = Command::new(binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| {
                PluginError::LoadFailed(format!(
                    "failed to spawn worker {}: {err}",
                    binary.display()
                ))
            })?;

        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| PluginError::LoadFailed("worker stdin pipe missing".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| PluginError::LoadFailed("worker stdout pipe missing".to_owned()))?;

        let (tx, rx) = mpsc::channel();
        let reader_thread = thread::Builder::new()
            .name(format!("purloom-worker-rx-{pid}"))
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut scratch = Vec::with_capacity(4096);
                loop {
                    let res = read_response(&mut reader, &mut scratch);
                    let is_err = res.is_err();
                    if tx.send(res).is_err() || is_err {
                        break;
                    }
                }
            })
            .map_err(|err| {
                let _ = child.kill();
                let _ = child.wait();
                PluginError::LoadFailed(format!("failed to spawn worker reader thread: {err}"))
            })?;

        Ok(Self {
            child,
            stdin: Some(BufWriter::new(stdin)),
            responses: rx,
            reader_thread: Some(reader_thread),
            pid,
        })
    }

    fn kill_and_reap(mut self) -> Option<i32> {
        drop(self.stdin.take());
        let exit_code = match self.child.try_wait() {
            Ok(Some(status)) => status.code(),
            _ => {
                let _ = self.child.kill();
                self.child.wait().ok().and_then(|s| s.code())
            }
        };
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
        exit_code
    }

    fn graceful_shutdown(mut self, timeout: Duration, scratch: &mut Vec<u8>) {
        if let Some(stdin) = self.stdin.as_mut() {
            if write_command(stdin, &WorkerCommand::Shutdown, scratch).is_ok() {
                let _ = self.responses.recv_timeout(timeout);
            }
        }
        drop(self.stdin.take());

        let deadline = Instant::now() + timeout;
        let exited_cleanly = loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break true,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        break false;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break false,
            }
        };
        if !exited_cleanly {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

enum RecvFailure {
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
    config: SupervisorConfig,
    worker_binary: PathBuf,
    spec: WorkerPluginSpec,
    generation: WorkerGeneration,
    status: PluginStatus,
    latency_samples: u32,
    next_block_index: u64,
    last_fault: Option<SupervisorFault>,
    last_saved_state: Option<Vec<u8>>,
    stale_replies_dropped: u64,
    child: Option<ChildHandle>,
    wire_scratch: Vec<u8>,
    planar_scratch: Vec<f32>,
    planar_out_scratch: Vec<f32>,
}

impl PluginWorkerSupervisor {
    pub fn spawn(config: SupervisorConfig, spec: WorkerPluginSpec) -> Result<Self, PluginError> {
        if config.sample_rate == 0 || config.max_block_size == 0 {
            return Err(PluginError::ActivationFailed {
                rate: config.sample_rate,
                min_frames: 1,
                max_frames: config.max_block_size,
                reason: "sample_rate and max_block_size must be non-zero".to_owned(),
            });
        }
        let worker_binary = resolve_worker_binary(config.worker_binary.as_deref())?;
        let mut supervisor = Self {
            config,
            worker_binary,
            spec,
            generation: WorkerGeneration::INITIAL,
            status: PluginStatus::Respawning,
            latency_samples: 0,
            next_block_index: 0,
            last_fault: None,
            last_saved_state: None,
            stale_replies_dropped: 0,
            child: None,
            wire_scratch: Vec::with_capacity(4096),
            planar_scratch: Vec::new(),
            planar_out_scratch: Vec::new(),
        };
        supervisor.boot_worker(false)?;
        Ok(supervisor)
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
        let block_index = self.next_block_index;
        self.next_block_index = self.next_block_index.saturating_add(1);
        self.process_stereo_block_at(block_index, input, output, param_changes)
    }

    pub fn process_stereo_block_at(
        &mut self,
        block_index: u64,
        input: &[f32],
        output: &mut [f32],
        param_changes: &[ParamChange],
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

    pub fn query_latency(&mut self) -> Result<u32, PluginError> {
        let resp = self
            .send_and_recv(&WorkerCommand::QueryLatency, self.config.control_timeout)
            .map_err(|err| self.map_control_failure(err))?;
        match resp {
            WorkerResponse::Latency {
                latency_samples, ..
            } => {
                self.latency_samples = latency_samples;
                Ok(latency_samples)
            }
            WorkerResponse::Fault { message, .. } => Err(PluginError::ProcessFailed(message)),
            other => Err(PluginError::ProcessFailed(format!(
                "unexpected latency response: {other:?}"
            ))),
        }
    }

    pub fn save_state(&mut self) -> Result<Vec<u8>, PluginError> {
        let resp = self
            .send_and_recv(&WorkerCommand::SaveState, self.config.control_timeout)
            .map_err(|err| self.map_control_failure(err))?;
        match resp {
            WorkerResponse::StateBlob { bytes, .. } => {
                self.last_saved_state = Some(bytes.clone());
                Ok(bytes)
            }
            WorkerResponse::Fault { message, .. } => Err(PluginError::StateSaveFailed(message)),
            other => Err(PluginError::StateSaveFailed(format!(
                "unexpected save_state response: {other:?}"
            ))),
        }
    }

    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        let resp = self
            .send_and_recv(
                &WorkerCommand::LoadState(bytes.to_vec()),
                self.config.control_timeout,
            )
            .map_err(|err| self.map_control_failure(err))?;
        match resp {
            WorkerResponse::Ready {
                latency_samples, ..
            } => {
                self.latency_samples = latency_samples;
                self.last_saved_state = Some(bytes.to_vec());
                Ok(())
            }
            WorkerResponse::Fault { message, .. } => Err(PluginError::StateLoadFailed(message)),
            other => Err(PluginError::StateLoadFailed(format!(
                "unexpected load_state response: {other:?}"
            ))),
        }
    }

    pub fn respawn(&mut self) -> Result<WorkerGeneration, PluginError> {
        self.respawn_inner(None)
    }

    pub fn respawn_with_spec(
        &mut self,
        spec: WorkerPluginSpec,
    ) -> Result<WorkerGeneration, PluginError> {
        self.respawn_inner(Some(spec))
    }

    fn respawn_inner(
        &mut self,
        new_spec: Option<WorkerPluginSpec>,
    ) -> Result<WorkerGeneration, PluginError> {
        self.status = PluginStatus::Respawning;
        if let Some(child) = self.child.take() {
            child.graceful_shutdown(Duration::from_millis(100), &mut self.wire_scratch);
        }
        if let Some(spec) = new_spec {
            self.spec = spec;
            self.last_saved_state = None;
        }
        self.generation = self.generation.next();
        self.boot_worker(true)?;
        Ok(self.generation)
    }

    pub fn shutdown(&mut self) {
        if let Some(child) = self.child.take() {
            child.graceful_shutdown(Duration::from_millis(150), &mut self.wire_scratch);
        }
        if self.status == PluginStatus::Ready {
            self.status = PluginStatus::Bypassed;
        }
    }

    fn boot_worker(&mut self, restore_saved_state: bool) -> Result<(), PluginError> {
        let child = ChildHandle::spawn(&self.worker_binary)?;
        self.child = Some(child);

        let handshake = WorkerCommand::Handshake(WorkerHandshake::new(
            self.generation,
            self.config.sample_rate,
            self.config.max_block_size,
        ));
        match self.send_and_recv(&handshake, self.config.control_timeout) {
            Ok(WorkerResponse::Ready { .. }) => {}
            Ok(WorkerResponse::Fault { message, .. }) => {
                self.terminate_child_on_boot_error();
                return Err(PluginError::InitFailed(message));
            }
            Ok(other) => {
                self.terminate_child_on_boot_error();
                return Err(PluginError::InitFailed(format!(
                    "unexpected handshake response: {other:?}"
                )));
            }
            Err(err) => {
                self.terminate_child_on_boot_error();
                return Err(self.map_control_failure(err));
            }
        }

        let load_cmd = WorkerCommand::LoadDescriptor(self.spec.clone());
        match self.send_and_recv(&load_cmd, self.config.control_timeout) {
            Ok(WorkerResponse::Ready {
                latency_samples, ..
            }) => {
                self.latency_samples = latency_samples;
            }
            Ok(WorkerResponse::Fault { message, .. }) => {
                self.terminate_child_on_boot_error();
                return Err(PluginError::LoadFailed(message));
            }
            Ok(other) => {
                self.terminate_child_on_boot_error();
                return Err(PluginError::LoadFailed(format!(
                    "unexpected load response: {other:?}"
                )));
            }
            Err(err) => {
                self.terminate_child_on_boot_error();
                return Err(self.map_control_failure(err));
            }
        }

        if restore_saved_state {
            if let Some(saved) = self.last_saved_state.clone() {
                if let Err(err) = self.load_state(&saved) {
                    self.terminate_child_on_boot_error();
                    return Err(err);
                }
            }
        }

        self.status = PluginStatus::Ready;
        self.last_fault = None;
        Ok(())
    }

    fn terminate_child_on_boot_error(&mut self) {
        if let Some(child) = self.child.take() {
            let _ = child.kill_and_reap();
        }
        self.status = PluginStatus::Crashed;
    }

    fn send_and_recv(
        &mut self,
        cmd: &WorkerCommand,
        timeout: Duration,
    ) -> Result<WorkerResponse, RecvFailure> {
        let Some(child) = self.child.as_mut() else {
            return Err(RecvFailure::NoWorker);
        };
        let Some(stdin) = child.stdin.as_mut() else {
            let exit_code = self.child.take().and_then(ChildHandle::kill_and_reap);
            return Err(RecvFailure::Crashed {
                exit_code,
                detail: "worker stdin closed".to_owned(),
            });
        };

        if let Err(err) = write_command(stdin, cmd, &mut self.wire_scratch) {
            let exit_code = self.child.take().and_then(ChildHandle::kill_and_reap);
            return Err(RecvFailure::Crashed {
                exit_code,
                detail: err.to_string(),
            });
        }

        let recv_result = child.responses.recv_timeout(timeout);
        match recv_result {
            Ok(Ok(response)) => match self.validate_response(response) {
                Ok(valid) => Ok(valid),
                Err(SupervisorFault::StaleGeneration { expected, got }) => {
                    Err(RecvFailure::Stale { expected, got })
                }
                Err(_) => unreachable!("validate_response only emits StaleGeneration"),
            },
            Ok(Err(ipc_err)) => {
                let exit_code = self.child.take().and_then(ChildHandle::kill_and_reap);
                Err(RecvFailure::Crashed {
                    exit_code,
                    detail: ipc_err.to_string(),
                })
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some(mut child) = self.child.take() {
                    if let Ok(Some(status)) = child.child.try_wait() {
                        drop(child.stdin.take());
                        if let Some(handle) = child.reader_thread.take() {
                            let _ = handle.join();
                        }
                        return Err(RecvFailure::Crashed {
                            exit_code: status.code(),
                            detail: format!(
                                "worker process exited unexpectedly (code={:?})",
                                status.code()
                            ),
                        });
                    }
                    let _ = child.kill_and_reap();
                }
                Err(RecvFailure::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => {
                let exit_code = self.child.take().and_then(ChildHandle::kill_and_reap);
                Err(RecvFailure::Crashed {
                    exit_code,
                    detail: "worker stdout channel disconnected".to_owned(),
                })
            }
        }
    }

    fn map_control_failure(&self, err: RecvFailure) -> PluginError {
        match err {
            RecvFailure::Timeout => PluginError::WorkerTimedOut {
                generation: self.generation,
            },
            RecvFailure::Crashed { exit_code, detail } => {
                if let Some(code) = exit_code {
                    PluginError::ProcessDied(Some(code))
                } else {
                    PluginError::WorkerCrashed {
                        generation: self.generation,
                        reason: detail,
                    }
                }
            }
            RecvFailure::Stale { expected, got } => PluginError::StaleGeneration { expected, got },
            RecvFailure::NoWorker => PluginError::WorkerCrashed {
                generation: self.generation,
                reason: "no active worker process".to_owned(),
            },
        }
    }

    fn write_fallback(&self, input: &[f32], output: &mut [f32]) {
        match self.config.bypass_policy {
            BypassOnFaultPolicy::Silence => output.fill(0.0),
            BypassOnFaultPolicy::CleanBypass => {
                let len = input.len().min(output.len());
                for i in 0..len {
                    let sample = input[i];
                    output[i] = if sample.is_finite() { sample } else { 0.0 };
                }
                if len < output.len() {
                    output[len..].fill(0.0);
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
        _param_mods: &[ParamModEvent],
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
        self.planar_scratch.resize(sample_count, 0.0);
        self.planar_out_scratch.resize(sample_count, 0.0);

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

        let mut param_changes = Vec::new();
        for event in events {
            if let EventKind::ParamValue {
                param_id, value, ..
            } = event.kind
            {
                param_changes.push(ParamChange {
                    sample_offset: event.sample_offset,
                    param_id,
                    value,
                });
            }
        }

        let input_buf = std::mem::take(&mut self.planar_scratch);
        let mut output_buf = std::mem::take(&mut self.planar_out_scratch);
        let outcome = self.process_stereo_block(&input_buf, &mut output_buf, &param_changes);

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
