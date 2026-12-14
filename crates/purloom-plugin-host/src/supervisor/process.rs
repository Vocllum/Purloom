use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::ipc::{
    read_response, write_command, WorkerCommand, WorkerHandshake, WorkerPluginSpec, WorkerResponse,
};
use crate::types::{PluginError, PluginStatus, WorkerGeneration};
use crate::worker::BypassOnFaultPolicy;

use super::{
    ChildHandle, PluginWorkerSupervisor, RecvFailure, SupervisorConfig, SupervisorFault,
    WORKER_BINARY_NAME,
};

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

impl ChildHandle {
    pub(super) fn spawn(binary: &Path) -> Result<Self, PluginError> {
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

    pub(super) fn kill_and_reap(mut self) -> Option<i32> {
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

    pub(super) fn graceful_shutdown(mut self, timeout: Duration, scratch: &mut Vec<u8>) {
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
        let scratch_len = (config.max_block_size as usize).saturating_mul(2);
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
            planar_scratch: vec![0.0; scratch_len],
            planar_out_scratch: vec![0.0; scratch_len],
            offline: false,
        };
        supervisor.boot_worker(false)?;
        Ok(supervisor)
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

    pub(super) fn send_and_recv(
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

    pub(super) fn write_fallback(&self, input: &[f32], output: &mut [f32]) {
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
