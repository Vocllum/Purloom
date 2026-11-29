use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::clap::loader::{resolve_clap_binary_path, ClapLibrary};
use crate::supervisor::resolve_worker_binary;
use crate::types::{sort_descriptors, PluginDescriptor, PluginFormat, PluginId};

pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_millis(3_000);

const CACHE_MAGIC: [u8; 8] = *b"PLSCACH1";
const CACHE_VERSION: u16 = 1;
const CACHE_HEADER_LEN: usize = 16;
const CACHE_CHECKSUM_LEN: usize = 32;
const MAX_CACHE_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;

const PROBE_WIRE_MAGIC: [u8; 8] = *b"PLPRB01\0";
const PROBE_WIRE_HEADER_LEN: usize = 12;
const PROBE_WIRE_CHECKSUM_LEN: usize = 32;
const MAX_PROBE_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROBE_STDERR_BYTES: usize = 64 * 1024;
const MAX_WALK_DEPTH: usize = 32;

const CACHE_TAG_VERIFIED: u8 = 1;
const CACHE_TAG_QUARANTINED: u8 = 2;

const PROBE_TAG_VERIFIED: u8 = 1;
const PROBE_TAG_FAILED: u8 = 2;

const REASON_LOAD_FAILED: u8 = 1;
const REASON_PROBE_CRASHED: u8 = 2;
const REASON_PROBE_TIMED_OUT: u8 = 3;
const REASON_INVALID_OUTPUT: u8 = 4;
const REASON_NO_DESCRIPTORS: u8 = 5;

const FORMAT_CLAP: u8 = 1;
const FORMAT_VST3: u8 = 2;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
        PluginFormat::Vst3 => PluginFormatStatus::UnimplementedStub {
            detail: "VST3 binary scanning is unimplemented; no VST3 plugins are discovered"
                .to_owned(),
        },
    }
}

#[must_use]
pub fn default_clap_search_paths() -> Vec<PathBuf> {
    let common_program_files = std::env::var("COMMONPROGRAMFILES").ok();
    let local_app_data = std::env::var("LOCALAPPDATA").ok();
    let home = std::env::var("HOME").ok();
    default_clap_search_paths_for_target(
        std::env::consts::OS,
        common_program_files.as_deref(),
        local_app_data.as_deref(),
        home.as_deref(),
    )
}

#[must_use]
pub fn default_clap_search_paths_for_target(
    target_os: &str,
    common_program_files: Option<&str>,
    local_app_data: Option<&str>,
    home: Option<&str>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    match target_os {
        "windows" => {
            if let Some(common) = common_program_files.filter(|v| !v.is_empty()) {
                paths.push(PathBuf::from(common).join("CLAP"));
            } else {
                paths.push(PathBuf::from(r"C:\Program Files\Common Files\CLAP"));
            }
            if let Some(local) = local_app_data.filter(|v| !v.is_empty()) {
                paths.push(
                    PathBuf::from(local)
                        .join("Programs")
                        .join("Common")
                        .join("CLAP"),
                );
            }
        }
        "macos" => {
            paths.push(PathBuf::from("/Library/Audio/Plug-Ins/CLAP"));
            if let Some(home_dir) = home.filter(|v| !v.is_empty()) {
                paths.push(
                    PathBuf::from(home_dir)
                        .join("Library")
                        .join("Audio")
                        .join("Plug-Ins")
                        .join("CLAP"),
                );
            }
        }
        _ => {
            paths.push(PathBuf::from("/usr/lib/clap"));
            if let Some(home_dir) = home.filter(|v| !v.is_empty()) {
                paths.push(PathBuf::from(home_dir).join(".clap"));
            }
        }
    }
    dedup_preserve_order(paths)
}

fn dedup_preserve_order(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if seen.insert(path.clone()) {
            out.push(path);
        }
    }
    out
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheEntry {
    Verified(PluginScanRecord),
    Quarantined {
        path: PathBuf,
        blake3_hex: String,
        size_bytes: u64,
        mtime_unix_secs: u64,
        mtime_subsec_nanos: u32,
        reason: QuarantineReason,
        quarantined_at_unix_s: u64,
    },
}

impl CacheEntry {
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Verified(rec) => &rec.path,
            Self::Quarantined { path, .. } => path,
        }
    }

    #[must_use]
    pub fn matches_fingerprint(&self, fp: &FileFingerprint) -> bool {
        match self {
            Self::Verified(rec) => &rec.fingerprint == fp,
            Self::Quarantined {
                blake3_hex,
                size_bytes,
                mtime_unix_secs,
                mtime_subsec_nanos,
                ..
            } => {
                blake3_hex == &fp.blake3_hex
                    && *size_bytes == fp.size_bytes
                    && *mtime_unix_secs == fp.mtime_unix_secs
                    && *mtime_subsec_nanos == fp.mtime_subsec_nanos
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginScanCache {
    entries: BTreeMap<PathBuf, CacheEntry>,
}

impl PluginScanCache {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn entries(&self) -> &BTreeMap<PathBuf, CacheEntry> {
        &self.entries
    }

    #[must_use]
    pub fn get(&self, path: &Path) -> Option<&CacheEntry> {
        self.entries.get(path)
    }

    pub fn insert(&mut self, entry: CacheEntry) {
        self.entries.insert(entry.path().to_path_buf(), entry);
    }

    pub fn remove(&mut self, path: &Path) -> Option<CacheEntry> {
        self.entries.remove(path)
    }

    pub fn unquarantine(&mut self, path: &Path) -> bool {
        if matches!(self.entries.get(path), Some(CacheEntry::Quarantined { .. })) {
            self.entries.remove(path);
            return true;
        }
        if let Ok(target_canon) = fs::canonicalize(path) {
            let matching_key = self
                .entries
                .iter()
                .find(|(k, v)| {
                    matches!(v, CacheEntry::Quarantined { .. })
                        && fs::canonicalize(k).is_ok_and(|c| c == target_canon)
                })
                .map(|(k, _)| k.clone());
            if let Some(key) = matching_key {
                self.entries.remove(&key);
                return true;
            }
        }
        false
    }

    #[must_use]
    pub fn verified_descriptors(&self) -> Vec<PluginDescriptor> {
        let mut out = Vec::new();
        for entry in self.entries.values() {
            if let CacheEntry::Verified(record) = entry {
                out.extend(record.descriptors.iter().cloned());
            }
        }
        sort_descriptors(&mut out);
        out
    }

    #[must_use]
    pub fn quarantined_plugins(&self) -> Vec<QuarantinedPlugin> {
        let mut out = Vec::new();
        for entry in self.entries.values() {
            if let CacheEntry::Quarantined {
                path,
                blake3_hex,
                reason,
                quarantined_at_unix_s,
                ..
            } = entry
            {
                out.push(QuarantinedPlugin {
                    path: path.clone(),
                    blake3_hex: blake3_hex.clone(),
                    reason: reason.clone(),
                    quarantined_at_unix_s: *quarantined_at_unix_s,
                });
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    pub fn load(path: &Path) -> Result<Self, ScanError> {
        let bytes = fs::read(path).map_err(|source| ScanError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::decode_bytes(&bytes)
    }

    pub fn load_or_default(path: &Path) -> Result<Self, ScanError> {
        match fs::read(path) {
            Ok(bytes) => Self::decode_bytes(&bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::new()),
            Err(source) => Err(ScanError::Io {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), ScanError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| ScanError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }
        let encoded = self.encode_bytes()?;
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("plugin-scan-cache");
        let tmp_name = format!(".{file_name}.{pid}.{seq}.tmp");
        let tmp_path = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
            _ => PathBuf::from(tmp_name),
        };

        let write_result = (|| -> io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&encoded)?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(source) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(ScanError::Io {
                path: tmp_path,
                source,
            });
        }

        if let Err(source) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(ScanError::Io {
                path: path.to_path_buf(),
                source,
            });
        }

        Ok(())
    }

    pub fn encode_bytes(&self) -> Result<Vec<u8>, ScanError> {
        let mut payload = Vec::new();
        let count = u32::try_from(self.entries.len())
            .map_err(|_| ScanError::CorruptCache("too many cache entries".to_owned()))?;
        payload.extend_from_slice(&count.to_le_bytes());

        let mut entry_buf = Vec::new();
        for entry in self.entries.values() {
            entry_buf.clear();
            let tag = match entry {
                CacheEntry::Verified(rec) => {
                    encode_string(&mut entry_buf, &rec.path.to_string_lossy());
                    encode_fingerprint(&mut entry_buf, &rec.fingerprint);
                    entry_buf.extend_from_slice(&rec.scanned_at_unix_s.to_le_bytes());
                    let desc_count = u32::try_from(rec.descriptors.len()).map_err(|_| {
                        ScanError::CorruptCache("too many descriptors in record".to_owned())
                    })?;
                    entry_buf.extend_from_slice(&desc_count.to_le_bytes());
                    for desc in &rec.descriptors {
                        encode_descriptor(&mut entry_buf, desc);
                    }
                    CACHE_TAG_VERIFIED
                }
                CacheEntry::Quarantined {
                    path,
                    blake3_hex,
                    size_bytes,
                    mtime_unix_secs,
                    mtime_subsec_nanos,
                    reason,
                    quarantined_at_unix_s,
                } => {
                    encode_string(&mut entry_buf, &path.to_string_lossy());
                    encode_string(&mut entry_buf, blake3_hex);
                    entry_buf.extend_from_slice(&size_bytes.to_le_bytes());
                    entry_buf.extend_from_slice(&mtime_unix_secs.to_le_bytes());
                    entry_buf.extend_from_slice(&mtime_subsec_nanos.to_le_bytes());
                    entry_buf.extend_from_slice(&quarantined_at_unix_s.to_le_bytes());
                    encode_quarantine_reason(&mut entry_buf, reason);
                    CACHE_TAG_QUARANTINED
                }
            };

            let val_len = u32::try_from(entry_buf.len()).map_err(|_| {
                ScanError::CorruptCache("cache entry exceeds u32 length".to_owned())
            })?;
            payload.push(tag);
            payload.extend_from_slice(&val_len.to_le_bytes());
            payload.extend_from_slice(&entry_buf);
        }

        if payload.len() > MAX_CACHE_PAYLOAD_BYTES {
            return Err(ScanError::CorruptCache(format!(
                "cache payload {} exceeds maximum {}",
                payload.len(),
                MAX_CACHE_PAYLOAD_BYTES
            )));
        }
        let payload_len = u32::try_from(payload.len())
            .map_err(|_| ScanError::CorruptCache("cache payload length overflow".to_owned()))?;

        let mut out = Vec::with_capacity(CACHE_HEADER_LEN + payload.len() + CACHE_CHECKSUM_LEN);
        out.extend_from_slice(&CACHE_MAGIC);
        out.extend_from_slice(&CACHE_VERSION.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&payload_len.to_le_bytes());
        out.extend_from_slice(&payload);
        let checksum = blake3::hash(&out);
        out.extend_from_slice(checksum.as_bytes());
        Ok(out)
    }

    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, ScanError> {
        if bytes.len() < CACHE_HEADER_LEN + CACHE_CHECKSUM_LEN {
            return Err(ScanError::CorruptCache(
                "cache file shorter than header and checksum".to_owned(),
            ));
        }
        if bytes[0..8] != CACHE_MAGIC {
            return Err(ScanError::CorruptCache("invalid cache magic".to_owned()));
        }
        let version = u16::from_le_bytes([bytes[8], bytes[9]]);
        if version != CACHE_VERSION {
            return Err(ScanError::CorruptCache(format!(
                "unsupported cache version {version}"
            )));
        }
        let payload_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        if payload_len > MAX_CACHE_PAYLOAD_BYTES {
            return Err(ScanError::CorruptCache(format!(
                "cache payload length {payload_len} exceeds limit"
            )));
        }
        let expected_total = CACHE_HEADER_LEN
            .checked_add(payload_len)
            .and_then(|v| v.checked_add(CACHE_CHECKSUM_LEN))
            .ok_or_else(|| ScanError::CorruptCache("cache size overflow".to_owned()))?;
        if bytes.len() != expected_total {
            return Err(ScanError::CorruptCache(format!(
                "cache file length {} does not match header expectation {}",
                bytes.len(),
                expected_total
            )));
        }
        let body_end = CACHE_HEADER_LEN + payload_len;
        let computed = blake3::hash(&bytes[..body_end]);
        if computed.as_bytes() != &bytes[body_end..expected_total] {
            return Err(ScanError::CorruptCache(
                "cache BLAKE3 integrity checksum mismatch".to_owned(),
            ));
        }

        let mut cursor = ByteCursor::new(&bytes[CACHE_HEADER_LEN..body_end]);
        let entry_count = cursor.read_u32().map_err(ScanError::CorruptCache)? as usize;
        let mut entries = BTreeMap::new();
        for _ in 0..entry_count {
            let tag = cursor.read_u8().map_err(ScanError::CorruptCache)?;
            let val_len = cursor.read_u32().map_err(ScanError::CorruptCache)? as usize;
            let raw_val = cursor
                .read_exact(val_len)
                .map_err(ScanError::CorruptCache)?;
            let mut ec = ByteCursor::new(raw_val);
            let entry = match tag {
                CACHE_TAG_VERIFIED => {
                    let path = PathBuf::from(ec.read_string().map_err(ScanError::CorruptCache)?);
                    let fingerprint =
                        decode_fingerprint(&mut ec).map_err(ScanError::CorruptCache)?;
                    let scanned_at_unix_s = ec.read_u64().map_err(ScanError::CorruptCache)?;
                    let desc_count = ec.read_u32().map_err(ScanError::CorruptCache)? as usize;
                    let mut descriptors = Vec::with_capacity(desc_count.min(256));
                    for _ in 0..desc_count {
                        descriptors
                            .push(decode_descriptor(&mut ec).map_err(ScanError::CorruptCache)?);
                    }
                    if ec.remaining() != 0 {
                        return Err(ScanError::CorruptCache(
                            "trailing bytes in verified cache entry".to_owned(),
                        ));
                    }
                    CacheEntry::Verified(PluginScanRecord {
                        path,
                        fingerprint,
                        descriptors,
                        scanned_at_unix_s,
                    })
                }
                CACHE_TAG_QUARANTINED => {
                    let path = PathBuf::from(ec.read_string().map_err(ScanError::CorruptCache)?);
                    let blake3_hex = ec.read_string().map_err(ScanError::CorruptCache)?;
                    let size_bytes = ec.read_u64().map_err(ScanError::CorruptCache)?;
                    let mtime_unix_secs = ec.read_u64().map_err(ScanError::CorruptCache)?;
                    let mtime_subsec_nanos = ec.read_u32().map_err(ScanError::CorruptCache)?;
                    let quarantined_at_unix_s = ec.read_u64().map_err(ScanError::CorruptCache)?;
                    let reason =
                        decode_quarantine_reason(&mut ec).map_err(ScanError::CorruptCache)?;
                    if ec.remaining() != 0 {
                        return Err(ScanError::CorruptCache(
                            "trailing bytes in quarantined cache entry".to_owned(),
                        ));
                    }
                    CacheEntry::Quarantined {
                        path,
                        blake3_hex,
                        size_bytes,
                        mtime_unix_secs,
                        mtime_subsec_nanos,
                        reason,
                        quarantined_at_unix_s,
                    }
                }
                other => {
                    return Err(ScanError::CorruptCache(format!(
                        "unknown cache entry tag {other}"
                    )));
                }
            };
            entries.insert(entry.path().to_path_buf(), entry);
        }

        if cursor.remaining() != 0 {
            return Err(ScanError::CorruptCache(
                "trailing bytes after cache entries".to_owned(),
            ));
        }

        Ok(Self { entries })
    }
}

#[must_use]
pub fn discover_clap_candidates(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut visited_dirs = HashSet::new();
    let mut seen_candidates = HashSet::new();
    let mut candidates = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        if is_clap_path(root) {
            push_unique_candidate(root.clone(), &mut seen_candidates, &mut candidates);
            continue;
        }
        if root.is_dir() {
            walk_clap_dir(
                root,
                0,
                &mut visited_dirs,
                &mut seen_candidates,
                &mut candidates,
            );
        }
    }

    candidates.sort();
    candidates
}

fn is_clap_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("clap"))
}

fn push_unique_candidate(path: PathBuf, seen: &mut HashSet<PathBuf>, out: &mut Vec<PathBuf>) {
    let dedup_key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    if seen.insert(dedup_key) {
        out.push(path);
    }
}

fn walk_clap_dir(
    dir: &Path,
    depth: usize,
    visited_dirs: &mut HashSet<PathBuf>,
    seen_candidates: &mut HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let Ok(canonical_dir) = fs::canonicalize(dir) else {
        return;
    };
    if !visited_dirs.insert(canonical_dir) {
        return;
    }

    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut child_paths: Vec<PathBuf> = read_dir
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    child_paths.sort();

    for child in child_paths {
        let Ok(meta) = fs::metadata(&child) else {
            continue;
        };
        if is_clap_path(&child) {
            push_unique_candidate(child, seen_candidates, out);
            continue;
        }
        if meta.is_dir() {
            walk_clap_dir(&child, depth + 1, visited_dirs, seen_candidates, out);
        }
    }
}

pub fn fingerprint_clap_candidate(path: &Path) -> Result<FileFingerprint, ScanError> {
    let meta = fs::metadata(path).map_err(|source| ScanError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.is_file() {
        return fingerprint_regular_file(path, &meta);
    }
    if meta.is_dir() {
        let resolved = resolve_clap_binary_path(path);
        if resolved != path && resolved.is_file() {
            let bin_meta = fs::metadata(&resolved).map_err(|source| ScanError::Io {
                path: resolved.clone(),
                source,
            })?;
            return fingerprint_regular_file(&resolved, &bin_meta);
        }
        return fingerprint_bundle_dir(path);
    }
    Err(ScanError::Io {
        path: path.to_path_buf(),
        source: io::Error::new(
            io::ErrorKind::InvalidInput,
            "candidate is neither file nor directory",
        ),
    })
}

fn fingerprint_regular_file(
    path: &Path,
    meta: &fs::Metadata,
) -> Result<FileFingerprint, ScanError> {
    let (mtime_unix_secs, mtime_subsec_nanos) = extract_mtime(meta);
    let mut file = File::open(path).map_err(|source| ScanError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).map_err(|source| ScanError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(FileFingerprint {
        size_bytes: meta.len(),
        mtime_unix_secs,
        mtime_subsec_nanos,
        blake3_hex: hasher.finalize().to_hex().to_string(),
    })
}

fn fingerprint_bundle_dir(root: &Path) -> Result<FileFingerprint, ScanError> {
    let mut files = Vec::new();
    let mut visited = HashSet::new();
    collect_bundle_files(root, 0, &mut visited, &mut files);
    files.sort();

    let mut hasher = blake3::Hasher::new();
    let mut total_size = 0_u64;
    let mut max_mtime = (0_u64, 0_u32);
    let mut buf = [0_u8; 64 * 1024];

    for file_path in files {
        let meta = fs::metadata(&file_path).map_err(|source| ScanError::Io {
            path: file_path.clone(),
            source,
        })?;
        total_size = total_size.saturating_add(meta.len());
        let mtime = extract_mtime(&meta);
        if mtime > max_mtime {
            max_mtime = mtime;
        }
        let rel = file_path
            .strip_prefix(root)
            .unwrap_or(&file_path)
            .to_string_lossy();
        hasher.update(rel.as_bytes());
        hasher.update(&[0]);
        hasher.update(&meta.len().to_le_bytes());

        let mut f = File::open(&file_path).map_err(|source| ScanError::Io {
            path: file_path.clone(),
            source,
        })?;
        loop {
            let n = f.read(&mut buf).map_err(|source| ScanError::Io {
                path: file_path.clone(),
                source,
            })?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
    }

    Ok(FileFingerprint {
        size_bytes: total_size,
        mtime_unix_secs: max_mtime.0,
        mtime_subsec_nanos: max_mtime.1,
        blake3_hex: hasher.finalize().to_hex().to_string(),
    })
}

fn collect_bundle_files(
    dir: &Path,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let Ok(canon) = fs::canonicalize(dir) else {
        return;
    };
    if !visited.insert(canon) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let p = entry.path();
        let Ok(meta) = fs::metadata(&p) else {
            continue;
        };
        if meta.is_file() {
            out.push(p);
        } else if meta.is_dir() {
            collect_bundle_files(&p, depth + 1, visited, out);
        }
    }
}

fn extract_mtime(meta: &fs::Metadata) -> (u64, u32) {
    meta.modified()
        .ok()
        .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()))
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    Verified(Vec<PluginDescriptor>),
    Failed(QuarantineReason),
}

pub trait PluginProbeBackend: Send {
    fn probe_clap(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError>;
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

impl PluginProbeBackend for OutOfProcessWorkerProbe {
    fn probe_clap(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError> {
        let binary = resolve_worker_binary(self.worker_binary.as_deref())
            .map_err(|err| ScanError::WorkerResolution(err.to_string()))?;

        let mut cmd = Command::new(&binary);
        cmd.arg("--probe-clap")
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

#[derive(Clone, Debug)]
pub struct ScannerConfig {
    pub search_paths: Vec<PathBuf>,
    pub cache_path: Option<PathBuf>,
    pub probe_timeout: Duration,
    pub include_default_paths: bool,
}

impl Default for ScannerConfig {
    fn default() -> Self {
        Self {
            search_paths: Vec::new(),
            cache_path: None,
            probe_timeout: DEFAULT_PROBE_TIMEOUT,
            include_default_paths: true,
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
        let mut roots = Vec::new();
        if self.config.include_default_paths {
            roots.extend(default_clap_search_paths());
        }
        roots.extend(self.config.search_paths.iter().cloned());
        let roots = dedup_preserve_order(roots);

        let candidates = discover_clap_candidates(&roots);
        let mut verified = Vec::new();
        let mut quarantined = Vec::new();
        let mut cache_hits_verified = 0_usize;
        let mut cache_hits_quarantined = 0_usize;
        let mut probed_count = 0_usize;
        let mut cache_dirty = false;

        for candidate in &candidates {
            let fingerprint = fingerprint_clap_candidate(candidate)?;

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
            match self.probe.probe_clap(candidate)? {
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

fn encode_string(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&bytes[..len as usize]);
}

fn encode_fingerprint(out: &mut Vec<u8>, fp: &FileFingerprint) {
    out.extend_from_slice(&fp.size_bytes.to_le_bytes());
    out.extend_from_slice(&fp.mtime_unix_secs.to_le_bytes());
    out.extend_from_slice(&fp.mtime_subsec_nanos.to_le_bytes());
    encode_string(out, &fp.blake3_hex);
}

fn decode_fingerprint(c: &mut ByteCursor<'_>) -> Result<FileFingerprint, String> {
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

fn encode_descriptor(out: &mut Vec<u8>, desc: &PluginDescriptor) {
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

fn decode_descriptor(c: &mut ByteCursor<'_>) -> Result<PluginDescriptor, String> {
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

fn encode_quarantine_reason(out: &mut Vec<u8>, reason: &QuarantineReason) {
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

fn decode_quarantine_reason(c: &mut ByteCursor<'_>) -> Result<QuarantineReason, String> {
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

struct ByteCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ByteCursor<'a> {
    const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_exact(&mut self, len: usize) -> Result<&'a [u8], String> {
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

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_array::<1>()?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.read_array::<2>()?))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.read_array::<4>()?))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.read_array::<4>()?))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.read_array::<8>()?))
    }

    fn read_string(&mut self) -> Result<String, String> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_exact(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8 string".to_owned())
    }
}
