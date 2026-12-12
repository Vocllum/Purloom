use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::types::{sort_descriptors, PluginDescriptor, PluginFormat};

mod cache;
mod codec;
mod discovery;
mod probe;

pub use cache::{CacheEntry, PluginScanCache};
pub use codec::{decode_probe_wire_output, encode_probe_wire_output};
pub use discovery::{
    default_clap_search_paths, default_clap_search_paths_for_target, default_vst3_search_paths,
    default_vst3_search_paths_for_target, discover_clap_candidates, discover_vst3_candidates,
    fingerprint_clap_candidate, fingerprint_vst3_candidate,
};
pub use probe::{
    run_in_worker_clap_probe, run_in_worker_vst3_probe, OutOfProcessWorkerProbe,
    PluginProbeBackend, ProbeOutcome,
};

use discovery::{dedup_preserve_order, now_unix_secs};

pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_millis(3_000);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginFormatStatus {
    Supported {
        out_of_process: bool,
        detail: String,
    },
    UnimplementedStub {
        detail: String,
    },
}

impl PluginFormatStatus {
    #[must_use]
    pub const fn is_supported(&self) -> bool {
        matches!(self, Self::Supported { .. })
    }

    #[must_use]
    pub const fn is_unimplemented_stub(&self) -> bool {
        matches!(self, Self::UnimplementedStub { .. })
    }
}

#[must_use]
pub fn plugin_format_status(format: PluginFormat) -> PluginFormatStatus {
    match format {
        PluginFormat::Clap => PluginFormatStatus::Supported {
            out_of_process: true,
            detail: "out-of-process CLAP 1.2 scanner with BLAKE3+mtime cache and crash quarantine"
                .to_owned(),
        },
        PluginFormat::Vst3 => PluginFormatStatus::Supported {
            out_of_process: true,
            detail:
                "out-of-process VST3 C/COM scanner with BLAKE3+mtime cache and crash quarantine"
                    .to_owned(),
        },
    }
}

#[derive(Debug)]
pub enum ScanError {
    Io { path: PathBuf, source: io::Error },
    WorkerResolution(String),
    WorkerSpawnFailed(String),
    CorruptCache(String),
    InvalidWireFormat(String),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "scanner I/O error at {}: {source}", path.display())
            }
            Self::WorkerResolution(msg) => write!(f, "failed to locate probe worker: {msg}"),
            Self::WorkerSpawnFailed(msg) => write!(f, "failed to spawn probe worker: {msg}"),
            Self::CorruptCache(msg) => write!(f, "corrupt plugin scan cache: {msg}"),
            Self::InvalidWireFormat(msg) => write!(f, "invalid probe wire payload: {msg}"),
        }
    }
}

impl std::error::Error for ScanError {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFingerprint {
    pub size_bytes: u64,
    pub mtime_unix_secs: u64,
    pub mtime_subsec_nanos: u32,
    pub blake3_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginScanRecord {
    pub path: PathBuf,
    pub fingerprint: FileFingerprint,
    pub descriptors: Vec<PluginDescriptor>,
    pub scanned_at_unix_s: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuarantineReason {
    LoadFailed(String),
    ProbeCrashed {
        exit_code: Option<i32>,
        detail: String,
    },
    ProbeTimedOut {
        timeout_ms: u64,
    },
    InvalidProbeOutput(String),
    NoDescriptorsFound,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantinedPlugin {
    pub path: PathBuf,
    pub blake3_hex: String,
    pub reason: QuarantineReason,
    pub quarantined_at_unix_s: u64,
}

#[derive(Clone, Debug)]
pub struct ScannerConfig {
    pub search_paths: Vec<PathBuf>,
    pub cache_path: Option<PathBuf>,
    pub probe_timeout: Duration,
    pub include_default_paths: bool,
    pub include_default_vst3_paths: bool,
}

impl Default for ScannerConfig {
    fn default() -> Self {
        Self {
            search_paths: Vec::new(),
            cache_path: None,
            probe_timeout: DEFAULT_PROBE_TIMEOUT,
            include_default_paths: true,
            include_default_vst3_paths: true,
        }
    }
}

impl ScannerConfig {
    #[must_use]
    pub fn only_paths(paths: Vec<PathBuf>) -> Self {
        Self {
            search_paths: paths,
            cache_path: None,
            probe_timeout: DEFAULT_PROBE_TIMEOUT,
            include_default_paths: false,
            include_default_vst3_paths: false,
        }
    }

    #[must_use]
    pub fn with_custom_paths(mut self, paths: Vec<PathBuf>) -> Self {
        self.search_paths = paths;
        self
    }

    #[must_use]
    pub const fn with_include_default_paths(mut self, include: bool) -> Self {
        self.include_default_paths = include;
        self.include_default_vst3_paths = include;
        self
    }

    #[must_use]
    pub const fn with_include_default_vst3_paths(mut self, include: bool) -> Self {
        self.include_default_vst3_paths = include;
        self
    }

    #[must_use]
    pub fn with_cache_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.cache_path = Some(path.into());
        self
    }

    #[must_use]
    pub const fn with_probe_timeout(mut self, timeout: Duration) -> Self {
        self.probe_timeout = timeout;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanReport {
    pub discovered_candidates: usize,
    pub verified: Vec<PluginDescriptor>,
    pub quarantined: Vec<QuarantinedPlugin>,
    pub cache_hits_verified: usize,
    pub cache_hits_quarantined: usize,
    pub probed_count: usize,
    pub format_statuses: Vec<(PluginFormat, PluginFormatStatus)>,
}

impl ScanReport {
    #[must_use]
    pub fn format_status(&self, format: PluginFormat) -> Option<&PluginFormatStatus> {
        self.format_statuses
            .iter()
            .find(|(f, _)| *f == format)
            .map(|(_, status)| status)
    }
}

pub struct PluginScanner<P: PluginProbeBackend = OutOfProcessWorkerProbe> {
    config: ScannerConfig,
    probe: P,
    cache: PluginScanCache,
}

impl PluginScanner<OutOfProcessWorkerProbe> {
    pub fn new(config: ScannerConfig) -> Result<Self, ScanError> {
        let probe = OutOfProcessWorkerProbe::new(config.probe_timeout);
        Self::with_probe(config, probe)
    }
}

impl<P: PluginProbeBackend> PluginScanner<P> {
    pub fn with_probe(config: ScannerConfig, probe: P) -> Result<Self, ScanError> {
        let cache = match config.cache_path.as_deref() {
            Some(path) => PluginScanCache::load_or_default(path)?,
            None => PluginScanCache::new(),
        };
        Ok(Self {
            config,
            probe,
            cache,
        })
    }

    #[must_use]
    pub const fn config(&self) -> &ScannerConfig {
        &self.config
    }

    #[must_use]
    pub const fn cache(&self) -> &PluginScanCache {
        &self.cache
    }

    #[must_use]
    pub fn cache_mut(&mut self) -> &mut PluginScanCache {
        &mut self.cache
    }

    #[must_use]
    pub const fn probe(&self) -> &P {
        &self.probe
    }

    #[must_use]
    pub fn probe_mut(&mut self) -> &mut P {
        &mut self.probe
    }

    pub fn unquarantine(&mut self, path: &Path) -> Result<bool, ScanError> {
        let removed = self.cache.unquarantine(path);
        if removed {
            if let Some(cache_path) = self.config.cache_path.as_deref() {
                self.cache.save_atomic(cache_path)?;
            }
        }
        Ok(removed)
    }

    pub fn scan(&mut self) -> Result<ScanReport, ScanError> {
        let mut clap_roots = Vec::new();
        if self.config.include_default_paths {
            clap_roots.extend(default_clap_search_paths());
        }
        clap_roots.extend(self.config.search_paths.iter().cloned());
        let clap_roots = dedup_preserve_order(clap_roots);

        let mut vst3_roots = Vec::new();
        if self.config.include_default_vst3_paths {
            vst3_roots.extend(default_vst3_search_paths());
        }
        vst3_roots.extend(self.config.search_paths.iter().cloned());
        let vst3_roots = dedup_preserve_order(vst3_roots);

        let mut candidates: Vec<(PluginFormat, PathBuf)> = discover_clap_candidates(&clap_roots)
            .into_iter()
            .map(|p| (PluginFormat::Clap, p))
            .collect();
        candidates.extend(
            discover_vst3_candidates(&vst3_roots)
                .into_iter()
                .map(|p| (PluginFormat::Vst3, p)),
        );

        let mut verified = Vec::new();
        let mut quarantined = Vec::new();
        let mut cache_hits_verified = 0_usize;
        let mut cache_hits_quarantined = 0_usize;
        let mut probed_count = 0_usize;
        let mut cache_dirty = false;

        for (format, candidate) in &candidates {
            let fingerprint = match format {
                PluginFormat::Clap => fingerprint_clap_candidate(candidate)?,
                PluginFormat::Vst3 => fingerprint_vst3_candidate(candidate)?,
            };

            if let Some(existing) = self.cache.get(candidate) {
                if existing.matches_fingerprint(&fingerprint) {
                    match existing {
                        CacheEntry::Verified(record) => {
                            cache_hits_verified += 1;
                            verified.extend(record.descriptors.iter().cloned());
                        }
                        CacheEntry::Quarantined {
                            path,
                            blake3_hex,
                            reason,
                            quarantined_at_unix_s,
                            ..
                        } => {
                            cache_hits_quarantined += 1;
                            quarantined.push(QuarantinedPlugin {
                                path: path.clone(),
                                blake3_hex: blake3_hex.clone(),
                                reason: reason.clone(),
                                quarantined_at_unix_s: *quarantined_at_unix_s,
                            });
                        }
                    }
                    continue;
                }
            }

            probed_count += 1;
            let now = now_unix_secs();
            let outcome = match format {
                PluginFormat::Clap => self.probe.probe_clap(candidate)?,
                PluginFormat::Vst3 => self.probe.probe_vst3(candidate)?,
            };
            match outcome {
                ProbeOutcome::Verified(mut descriptors) if !descriptors.is_empty() => {
                    sort_descriptors(&mut descriptors);
                    verified.extend(descriptors.iter().cloned());
                    self.cache.insert(CacheEntry::Verified(PluginScanRecord {
                        path: candidate.clone(),
                        fingerprint,
                        descriptors,
                        scanned_at_unix_s: now,
                    }));
                    cache_dirty = true;
                }
                ProbeOutcome::Verified(_) => {
                    let reason = QuarantineReason::NoDescriptorsFound;
                    quarantined.push(QuarantinedPlugin {
                        path: candidate.clone(),
                        blake3_hex: fingerprint.blake3_hex.clone(),
                        reason: reason.clone(),
                        quarantined_at_unix_s: now,
                    });
                    self.cache.insert(CacheEntry::Quarantined {
                        path: candidate.clone(),
                        blake3_hex: fingerprint.blake3_hex,
                        size_bytes: fingerprint.size_bytes,
                        mtime_unix_secs: fingerprint.mtime_unix_secs,
                        mtime_subsec_nanos: fingerprint.mtime_subsec_nanos,
                        reason,
                        quarantined_at_unix_s: now,
                    });
                    cache_dirty = true;
                }
                ProbeOutcome::Failed(reason) => {
                    quarantined.push(QuarantinedPlugin {
                        path: candidate.clone(),
                        blake3_hex: fingerprint.blake3_hex.clone(),
                        reason: reason.clone(),
                        quarantined_at_unix_s: now,
                    });
                    self.cache.insert(CacheEntry::Quarantined {
                        path: candidate.clone(),
                        blake3_hex: fingerprint.blake3_hex,
                        size_bytes: fingerprint.size_bytes,
                        mtime_unix_secs: fingerprint.mtime_unix_secs,
                        mtime_subsec_nanos: fingerprint.mtime_subsec_nanos,
                        reason,
                        quarantined_at_unix_s: now,
                    });
                    cache_dirty = true;
                }
            }
        }

        sort_descriptors(&mut verified);
        quarantined.sort_by(|a, b| a.path.cmp(&b.path));

        if let Some(cache_path) = self.config.cache_path.as_deref() {
            if cache_dirty || !cache_path.exists() {
                self.cache.save_atomic(cache_path)?;
            }
        }

        Ok(ScanReport {
            discovered_candidates: candidates.len(),
            verified,
            quarantined,
            cache_hits_verified,
            cache_hits_quarantined,
            probed_count,
            format_statuses: vec![
                (PluginFormat::Clap, plugin_format_status(PluginFormat::Clap)),
                (PluginFormat::Vst3, plugin_format_status(PluginFormat::Vst3)),
            ],
        })
    }
}
