use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::clap::loader::ClapLibrary;
use crate::supervisor::resolve_worker_binary;
use crate::types::PluginDescriptor;
use crate::vst3::loader::Vst3Library;

use super::codec::decode_probe_wire_output;
use super::{QuarantineReason, ScanError, DEFAULT_PROBE_TIMEOUT};

const MAX_PROBE_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROBE_STDERR_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    Verified(Vec<PluginDescriptor>),
    Failed(QuarantineReason),
}

pub trait PluginProbeBackend: Send {
    fn probe_clap(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError>;

    fn probe_vst3(&mut self, candidate: &Path) -> Result<ProbeOutcome, ScanError> {
        self.probe_clap(candidate)
    }
}

/// Executes inside the isolated `purloom-plugin-worker --probe-clap <path>` subprocess.
#[must_use]
pub fn run_in_worker_clap_probe(path: &Path) -> ProbeOutcome {
    match ClapLibrary::load(path) {
        Ok(library) => match library.descriptors(path) {
            Ok(descriptors) if descriptors.is_empty() => {
                ProbeOutcome::Failed(QuarantineReason::NoDescriptorsFound)
            }
            Ok(descriptors) => ProbeOutcome::Verified(descriptors),
            Err(err) => ProbeOutcome::Failed(QuarantineReason::LoadFailed(err.to_string())),
        },
        Err(err) => ProbeOutcome::Failed(QuarantineReason::LoadFailed(err.to_string())),
    }
}

/// Executes inside the isolated `purloom-plugin-worker --probe-vst3 <path>` subprocess.
#[must_use]
pub fn run_in_worker_vst3_probe(path: &Path) -> ProbeOutcome {
    match Vst3Library::load(path) {
        Ok(library) => match library.descriptors(path) {
            Ok(descriptors) if descriptors.is_empty() => {
                ProbeOutcome::Failed(QuarantineReason::NoDescriptorsFound)
            }
            Ok(descriptors) => ProbeOutcome::Verified(descriptors),
            Err(err) => ProbeOutcome::Failed(QuarantineReason::LoadFailed(err.to_string())),
        },
        Err(err) => ProbeOutcome::Failed(QuarantineReason::LoadFailed(err.to_string())),
    }
}

#[derive(Clone, Debug)]
pub struct OutOfProcessWorkerProbe {
    worker_binary: Option<PathBuf>,
    timeout: Duration,
    extra_args: Vec<String>,
    spawn_count: u64,
    last_child_pid: Option<u32>,
}

impl Default for OutOfProcessWorkerProbe {
    fn default() -> Self {
        Self::new(DEFAULT_PROBE_TIMEOUT)
    }
}

impl OutOfProcessWorkerProbe {
    #[must_use]
    pub const fn new(timeout: Duration) -> Self {
        Self {
            worker_binary: None,
            timeout,
            extra_args: Vec::new(),
            spawn_count: 0,
            last_child_pid: None,
        }
    }

    #[must_use]
    pub fn with_worker_binary(mut self, path: impl Into<PathBuf>) -> Self {
        self.worker_binary = Some(path.into());
        self
    }

    #[must_use]
    pub fn with_extra_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.extra_args = args.into_iter().map(Into::into).collect();
        self
    }

    #[must_use]
    pub const fn spawn_count(&self) -> u64 {
        self.spawn_count
    }

    #[must_use]
    pub const fn last_child_pid(&self) -> Option<u32> {
        self.last_child_pid
    }
}

impl OutOfProcessWorkerProbe {
    fn probe_with_flag(&mut self, flag: &str, path: &Path) -> Result<ProbeOutcome, ScanError> {
        let binary = resolve_worker_binary(self.worker_binary.as_deref())
            .map_err(|err| ScanError::WorkerResolution(err.to_string()))?;

        let mut cmd = Command::new(&binary);
        cmd.arg(flag)
            .arg(path)
            .args(&self.extra_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|err| {
            ScanError::WorkerSpawnFailed(format!("failed to spawn {}: {err}", binary.display()))
        })?;

        self.spawn_count = self.spawn_count.saturating_add(1);
        let pid = child.id();
        self.last_child_pid = Some(pid);

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let stdout_reader = thread::Builder::new()
            .name(format!("purloom-probe-stdout-{pid}"))
            .spawn(move || read_bounded(stdout_pipe, MAX_PROBE_STDOUT_BYTES))
            .map_err(|err| {
                let _ = child.kill();
                let _ = child.wait();
                ScanError::WorkerSpawnFailed(format!("failed to spawn stdout reader: {err}"))
            })?;

        let stderr_reader = match thread::Builder::new()
            .name(format!("purloom-probe-stderr-{pid}"))
            .spawn(move || read_bounded(stderr_pipe, MAX_PROBE_STDERR_BYTES))
        {
            Ok(handle) => handle,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                return Err(ScanError::WorkerSpawnFailed(format!(
                    "failed to spawn stderr reader: {err}"
                )));
            }
        };

        let deadline = Instant::now() + self.timeout;
        let mut timed_out = false;
        let exit_status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    let now = Instant::now();
                    if now >= deadline {
                        timed_out = true;
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    let remaining = deadline.saturating_duration_since(now);
                    thread::sleep(remaining.min(Duration::from_millis(5)));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };

        let stdout_bytes = stdout_reader.join().unwrap_or_default();
        let stderr_bytes = stderr_reader.join().unwrap_or_default();

        if timed_out {
            let timeout_ms = u64::try_from(self.timeout.as_millis()).unwrap_or(u64::MAX);
            return Ok(ProbeOutcome::Failed(QuarantineReason::ProbeTimedOut {
                timeout_ms,
            }));
        }

        let Some(status) = exit_status else {
            return Ok(ProbeOutcome::Failed(QuarantineReason::ProbeCrashed {
                exit_code: None,
                detail: "probe worker wait failed unexpectedly".to_owned(),
            }));
        };

        if !status.success() {
            let stderr_text = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
            let detail = if stderr_text.is_empty() {
                format!("probe worker terminated abnormally (status: {status})")
            } else {
                format!("probe worker terminated abnormally (status: {status}): {stderr_text}")
            };
            return Ok(ProbeOutcome::Failed(QuarantineReason::ProbeCrashed {
                exit_code: status.code(),
                detail,
            }));
        }

        match decode_probe_wire_output(&stdout_bytes) {
            Ok(outcome) => Ok(outcome),
            Err(err) => Ok(ProbeOutcome::Failed(QuarantineReason::InvalidProbeOutput(
                err.to_string(),
            ))),
        }
    }
}

impl PluginProbeBackend for OutOfProcessWorkerProbe {
    fn probe_clap(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError> {
        self.probe_with_flag("--probe-clap", path)
    }

    fn probe_vst3(&mut self, candidate: &Path) -> Result<ProbeOutcome, ScanError> {
        self.probe_with_flag("--probe-vst3", candidate)
    }
}

fn read_bounded<R: Read>(mut reader: Option<R>, limit: usize) -> Vec<u8> {
    let Some(r) = reader.as_mut() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match r.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < limit {
                    let keep = n.min(limit - out.len());
                    out.extend_from_slice(&chunk[..keep]);
                }
            }
            Err(_) => break,
        }
    }
    out
}
