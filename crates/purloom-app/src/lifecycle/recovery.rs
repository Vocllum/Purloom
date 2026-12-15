use std::env;
use std::fmt;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_audio_io::{
    atomic_write_bytes, atomic_write_stream_with, hash_regular_file_bounded,
    is_regular_non_symlink, NoopWriteHook, ParentDirectory, StagedTemp,
};
use purloom_core::{
    open_project, save_to_string, validate_project, Project, MAX_PROJECT_FILE_BYTES,
};
use serde::{Deserialize, Serialize};

pub const RECOVERY_DIR_NAME: &str = ".purloom-recovery";
pub const RECOVERY_JOURNAL_FILE: &str = "journal.json";
const JOURNAL_FORMAT: &str = "purloom-recovery-journal";
const JOURNAL_VERSION: u32 = 1;
const MAX_JOURNAL_BYTES: u64 = 1024 * 1024;
const SCOPE_CHANGED: &str = "恢复检查点已变化，请重新打开工程后再试";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryState {
    Dirty,
    CleanShutdown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RecoveryJournalManifest {
    format: String,
    version: u32,
    project_identity: String,
    state: RecoveryState,
    revision: u64,
    timestamp_ms: u64,
    checkpoint_file: Option<String>,
    checkpoint_blake3: Option<String>,
    checkpoint_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoverySnapshotInfo {
    pub project_identity: String,
    pub revision: u64,
    pub timestamp_ms: u64,
    pub checkpoint_file: String,
    pub checkpoint_blake3: String,
    pub checkpoint_bytes: u64,
    pub journal_path: PathBuf,
    pub checkpoint_path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryProbe {
    None,
    Clean,
    Available(RecoverySnapshotInfo),
    Corrupted {
        reason: String,
        journal_path: PathBuf,
    },
}

#[derive(Debug)]
pub struct RecoveredProject {
    pub project: Project,
    pub info: RecoverySnapshotInfo,
}

#[derive(Debug)]
pub enum JournalError {
    NotAvailable,
    Changed(String),
    Corrupted(String),
    Io { path: PathBuf, source: io::Error },
    Core(purloom_core::Error),
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAvailable => f.write_str("no dirty crash-recovery journal is present"),
            Self::Changed(reason) => f.write_str(reason),
            Self::Corrupted(reason) => write!(f, "corrupted crash-recovery journal: {reason}"),
            Self::Io { path, source } => {
                write!(f, "recovery I/O error at {}: {source}", path.display())
            }
            Self::Core(err) => write!(f, "recovery project validation error: {err}"),
        }
    }
}

impl std::error::Error for JournalError {}

impl From<purloom_core::Error> for JournalError {
    fn from(value: purloom_core::Error) -> Self {
        Self::Core(value)
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn resolve_project_dir(project_path: &Path) -> PathBuf {
    if project_path.is_dir() {
        return project_path.to_path_buf();
    }
    let is_purloom_file = project_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("purloom"));
    if is_purloom_file || project_path.is_file() {
        project_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    } else {
        project_path.to_path_buf()
    }
}

pub fn recovery_dir_for(project_path: &Path) -> PathBuf {
    resolve_project_dir(project_path).join(RECOVERY_DIR_NAME)
}

fn project_identity_for(project_dir: &Path) -> String {
    project_dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("project")
        .to_owned()
}

fn ensure_regular_recovery_dir(dir: &Path) -> Result<(), JournalError> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(JournalError::Io {
                    path: dir.to_path_buf(),
                    source: io::Error::new(
                        ErrorKind::InvalidInput,
                        "recovery directory path is a symlink or non-directory",
                    ),
                });
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(dir).map_err(|source| JournalError::Io {
                path: dir.to_path_buf(),
                source,
            })
        }
        Err(source) => Err(JournalError::Io {
            path: dir.to_path_buf(),
            source,
        }),
    }
}

fn is_safe_checkpoint_filename(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 {
        return false;
    }
    let path = Path::new(name);
    let mut components = path.components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    ) && name.starts_with("checkpoint-rev-")
        && name.ends_with(".purloom")
}

const SESSIONS_DIR_NAME: &str = "sessions";

fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn new_session_id() -> String {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}-{serial}", std::process::id(), now_epoch_ms())
}

enum Marker {
    Acquired(fs::File),
    Held,
    Missing,
}

/// Opens `<dir>/.purloom-session.lock` and takes the lease when `create` is set.
fn open_lock(dir: &Path, create: bool) -> Result<Marker, JournalError> {
    open_named_lock(dir, create, SLOT_LOCK)
}

#[cfg(unix)]
fn change_lease(file: &fs::File, operation: i32) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    // SAFETY: The file owns this live descriptor throughout the nonblocking flock call.
    if unsafe { flock(file.as_raw_fd(), operation) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) struct SettingsLease {
    _file: fs::File,
}

#[cfg(unix)]
impl Drop for SettingsLease {
    fn drop(&mut self) {
        // Closing the parent's descriptor alone does not release flock while a
        // concurrently spawned worker is between fork and exec.
        const LOCK_UN: i32 = 8;
        let _ = change_lease(&self._file, LOCK_UN);
    }
}

/// Settings read/modify/write cycles share the existing nonblocking OS lease
/// implementation but never compete with a document's recovery lease.
pub(crate) fn acquire_settings_lease(dir: &Path) -> Result<SettingsLease, String> {
    match open_named_lock(dir, true, ".purloom-settings.lock") {
        Ok(Marker::Acquired(file)) => Ok(SettingsLease { _file: file }),
        _ => Err("无法锁定设置目录，可能正被另一窗口写入，请稍后重试。".to_owned()),
    }
}

fn open_named_lock(dir: &Path, create: bool, name: &str) -> Result<Marker, JournalError> {
    let marker = dir.join(name);
    if create {
        ensure_regular_recovery_dir(dir)?;
    }
    let mut missing = false;
    match fs::symlink_metadata(&marker) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return Err(JournalError::Io {
                path: marker,
                source: io::Error::new(ErrorKind::InvalidInput, "恢复锁文件不可用"),
            })
        }
        Err(err) if err.kind() == ErrorKind::NotFound && !create => return Ok(Marker::Missing),
        Err(err) if err.kind() == ErrorKind::NotFound => missing = true,
        Err(err) => return Err(io_at(&marker)(err)),
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    if missing {
        options.create_new(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let file = match options.open(&marker) {
        Ok(file) => file,
        #[cfg(windows)]
        Err(_err) if !create => return Ok(Marker::Held),
        Err(err) => return Err(io_at(&marker)(err)),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;
        if let Err(error) = change_lease(&file, LOCK_EX | LOCK_NB) {
            if !create && error.kind() == ErrorKind::WouldBlock {
                return Ok(Marker::Held);
            }
            return Err(io_at(&marker)(error));
        }
        if create {
            let held = file.metadata().map_err(io_at(&marker))?;
            let current = fs::symlink_metadata(&marker).map_err(io_at(&marker))?;
            if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
                return Err(JournalError::Io {
                    path: marker,
                    source: io::Error::new(ErrorKind::WouldBlock, "恢复锁文件已变更"),
                });
            }
        }
    }
    Ok(Marker::Acquired(file))
}

fn scope_held(dir: &Path) -> bool {
    match open_lock(dir, false) {
        Ok(Marker::Acquired(file)) => {
            drop(file);
            false
        }
        Ok(Marker::Held) | Err(_) => true,
        Ok(Marker::Missing) => false,
    }
}

fn recovery_root(project_dir: &Path) -> Option<PathBuf> {
    let recovery = project_dir.join(RECOVERY_DIR_NAME);
    match fs::symlink_metadata(&recovery) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Some(recovery),
        _ => None,
    }
}

fn session_scopes(recovery: &Path) -> Vec<PathBuf> {
    let mut scopes = Vec::new();
    let parent = recovery.join(SESSIONS_DIR_NAME);
    if !fs::symlink_metadata(&parent).is_ok_and(|m| m.is_dir()) {
        return scopes;
    }
    let Ok(entries) = fs::read_dir(parent) else {
        return scopes;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_valid_session_id(&name) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            scopes.push(path);
        }
    }
    scopes
}

fn scope_dirs(project_dir: &Path) -> Vec<PathBuf> {
    let Some(recovery) = recovery_root(project_dir) else {
        return Vec::new();
    };
    let mut scopes = vec![recovery.clone()];
    scopes.extend(session_scopes(&recovery));
    scopes
}

enum ScopeState {
    Empty,
    Clean,
    Available(RecoverySnapshotInfo),
    Corrupted(String),
}

fn probe_scope(scope: &Path) -> ScopeState {
    let journal_path = scope.join(RECOVERY_JOURNAL_FILE);
    let manifest = match read_manifest(&journal_path) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return ScopeState::Empty,
        Err(reason) => return ScopeState::Corrupted(reason),
    };
    if manifest.state == RecoveryState::CleanShutdown {
        return ScopeState::Clean;
    }
    match verify_and_load_checkpoint(scope, &journal_path, &manifest) {
        Ok((_project, info)) => ScopeState::Available(info),
        Err(reason) => ScopeState::Corrupted(reason),
    }
}

fn newest(
    best: &mut Option<RecoverySnapshotInfo>,
    damaged: &mut Option<(String, PathBuf)>,
    clean: &mut bool,
    scope: &Path,
) {
    match probe_scope(scope) {
        ScopeState::Available(info) => {
            let newer = best.as_ref().is_none_or(|other| {
                (info.timestamp_ms, info.revision) > (other.timestamp_ms, other.revision)
            });
            if newer {
                *best = Some(info);
            }
        }
        ScopeState::Corrupted(reason) => {
            if damaged.is_none() {
                *damaged = Some((reason, scope.join(RECOVERY_JOURNAL_FILE)));
            }
        }
        ScopeState::Clean => *clean = true,
        ScopeState::Empty => {}
    }
}

fn probe_result(
    best: Option<RecoverySnapshotInfo>,
    damaged: Option<(String, PathBuf)>,
    clean: bool,
) -> RecoveryProbe {
    if let Some(info) = best {
        return RecoveryProbe::Available(info);
    }
    if let Some((reason, journal_path)) = damaged {
        return RecoveryProbe::Corrupted {
            reason,
            journal_path,
        };
    }
    if clean {
        RecoveryProbe::Clean
    } else {
        RecoveryProbe::None
    }
}

fn clear_scope_files(dir: &Path) -> Result<(), JournalError> {
    match fs::symlink_metadata(dir) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(io_at(dir)(err)),
        Ok(meta) if !meta.is_dir() => {
            return Err(io_at(dir)(io::Error::new(
                ErrorKind::InvalidInput,
                "恢复会话目录不可用",
            )))
        }
        Ok(_) => {}
    }
    let journal = dir.join(RECOVERY_JOURNAL_FILE);
    match fs::remove_file(&journal) {
        Err(err) if err.kind() != ErrorKind::NotFound => return Err(io_at(&journal)(err)),
        _ => {}
    }
    cleanup_stale_checkpoints(dir, None);
    Ok(())
}

fn retire_empty_scope(dir: &Path) {
    let _ = fs::remove_file(dir.join(SLOT_LOCK));
    let _ = fs::remove_dir(dir);
}

fn remove_empty_dir(dir: PathBuf) {
    let _ = fs::remove_dir(dir);
}

fn acquire_lock(dir: &Path) -> Option<fs::File> {
    match open_lock(dir, true) {
        Ok(Marker::Acquired(file)) => Some(file),
        _ => None,
    }
}

fn sweep_empty_sessions(recovery: &Path) {
    for scope in session_scopes(recovery) {
        if scope_held(&scope) || scope.join(RECOVERY_JOURNAL_FILE).exists() {
            continue;
        }
        retire_empty_scope(&scope);
    }
}

fn cleanup_stale_checkpoints(dir: &Path, keep_file: Option<&str>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_checkpoint = name.starts_with("checkpoint-rev-") && name.ends_with(".purloom");
        let is_orphan_tmp = name.ends_with(".s2tmp")
            && (name.starts_with(".checkpoint-rev-") || name.starts_with(".journal.json."));
        if (is_checkpoint && keep_file != Some(name.as_str())) || is_orphan_tmp {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn read_manifest(journal_path: &Path) -> Result<Option<RecoveryJournalManifest>, String> {
    match fs::symlink_metadata(journal_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err("recovery journal is a symlink or non-regular file".to_owned());
            }
            if meta.len() > MAX_JOURNAL_BYTES {
                return Err(format!(
                    "recovery journal exceeds {} bytes",
                    MAX_JOURNAL_BYTES
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("cannot stat recovery journal: {err}")),
    }

    let raw =
        fs::read(journal_path).map_err(|err| format!("cannot read recovery journal: {err}"))?;
    let manifest: RecoveryJournalManifest = serde_json::from_slice(&raw)
        .map_err(|err| format!("malformed recovery journal JSON: {err}"))?;
    if manifest.format != JOURNAL_FORMAT {
        return Err(format!(
            "unexpected recovery journal format '{}'",
            manifest.format
        ));
    }
    if manifest.version != JOURNAL_VERSION {
        return Err(format!(
            "unsupported recovery journal version {}",
            manifest.version
        ));
    }
    Ok(Some(manifest))
}

fn hash_start(hash: &str) -> &str {
    hash.get(..8).unwrap_or(hash)
}

fn verify_and_load_checkpoint(
    recovery_dir: &Path,
    journal_path: &Path,
    manifest: &RecoveryJournalManifest,
) -> Result<(Project, RecoverySnapshotInfo), String> {
    let checkpoint_file = manifest
        .checkpoint_file
        .as_deref()
        .ok_or_else(|| "dirty recovery journal missing checkpoint_file".to_owned())?;
    if !is_safe_checkpoint_filename(checkpoint_file) {
        return Err(format!("unsafe checkpoint filename '{checkpoint_file}'"));
    }
    let expected_blake3 = manifest
        .checkpoint_blake3
        .as_deref()
        .ok_or_else(|| "dirty recovery journal missing checkpoint_blake3".to_owned())?;
    let expected_bytes = manifest
        .checkpoint_bytes
        .ok_or_else(|| "dirty recovery journal missing checkpoint_bytes".to_owned())?;

    let checkpoint_path = recovery_dir.join(checkpoint_file);
    match is_regular_non_symlink(&checkpoint_path) {
        Ok(true) => {}
        Ok(false) => {
            return Err(format!(
                "recovery checkpoint '{}' is missing or non-regular",
                checkpoint_file
            ));
        }
        Err(err) => return Err(format!("cannot stat recovery checkpoint: {err}")),
    }

    let (actual_bytes, actual_blake3) =
        hash_regular_file_bounded(&checkpoint_path, MAX_PROJECT_FILE_BYTES)
            .map_err(|err| format!("cannot hash recovery checkpoint: {err}"))?;
    if actual_bytes != expected_bytes {
        return Err(format!(
            "recovery checkpoint truncated/size mismatch: expected {expected_bytes} bytes, got {actual_bytes}"
        ));
    }
    if !actual_blake3.eq_ignore_ascii_case(expected_blake3) {
        eprintln!(
            "purloom: recovery checkpoint BLAKE3 mismatch: expected {expected_blake3}, got {actual_blake3}"
        );
        return Err(format!(
            "recovery checkpoint BLAKE3 mismatch: expected {}, got {}",
            hash_start(expected_blake3),
            hash_start(&actual_blake3)
        ));
    }

    let opened = open_project(&checkpoint_path)
        .map_err(|err| format!("recovery checkpoint failed project load: {err}"))?;
    validate_project(&opened.project)
        .map_err(|err| format!("recovery checkpoint failed project validation: {err}"))?;

    let info = RecoverySnapshotInfo {
        project_identity: manifest.project_identity.clone(),
        revision: manifest.revision,
        timestamp_ms: manifest.timestamp_ms,
        checkpoint_file: checkpoint_file.to_owned(),
        checkpoint_blake3: actual_blake3,
        checkpoint_bytes: actual_bytes,
        journal_path: journal_path.to_path_buf(),
        checkpoint_path,
    };
    Ok((opened.project, info))
}

pub fn write_checkpoint(
    project_path: &Path,
    project: &Project,
    revision: u64,
) -> Result<RecoverySnapshotInfo, JournalError> {
    let project_dir = resolve_project_dir(project_path);
    let _lease = lease_if_slot(&project_dir)?;
    let recovery_dir = project_dir.join(RECOVERY_DIR_NAME);
    publish_checkpoint(
        &recovery_dir,
        &project_identity_for(&project_dir),
        project,
        revision,
        None,
    )
}

fn publish_checkpoint(
    scope_dir: &Path,
    project_identity: &str,
    project: &Project,
    revision: u64,
    session: Option<&str>,
) -> Result<RecoverySnapshotInfo, JournalError> {
    ensure_regular_recovery_dir(scope_dir)?;

    let serialized = save_to_string(project);
    let checkpoint_bytes = serialized.len() as u64;
    let mut checkpoint_file = format!("checkpoint-rev-{revision}.purloom");
    let mut checkpoint_path = scope_dir.join(&checkpoint_file);
    let mut sequence = 0_u64;
    while is_regular_non_symlink(&checkpoint_path).map_err(io_at(&checkpoint_path))? {
        sequence += 1;
        checkpoint_file = format!("checkpoint-rev-{revision}-{sequence}.purloom");
        checkpoint_path = scope_dir.join(&checkpoint_file);
    }

    let mut hook = NoopWriteHook;
    let checkpoint_blake3 = atomic_write_stream_with(
        &checkpoint_path,
        |writer: &mut dyn Write| writer.write_all(serialized.as_bytes()),
        &mut hook,
    )
    .map_err(|source| JournalError::Io {
        path: checkpoint_path.clone(),
        source,
    })?;

    let project_identity = project_identity.to_owned();
    let timestamp_ms = now_epoch_ms();
    let manifest = RecoveryJournalManifest {
        format: JOURNAL_FORMAT.to_owned(),
        version: JOURNAL_VERSION,
        project_identity: project_identity.clone(),
        state: RecoveryState::Dirty,
        revision,
        timestamp_ms,
        checkpoint_file: Some(checkpoint_file.clone()),
        checkpoint_blake3: Some(checkpoint_blake3.clone()),
        checkpoint_bytes: Some(checkpoint_bytes),
        session: session.map(str::to_owned),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|err| JournalError::Io {
        path: scope_dir.join(RECOVERY_JOURNAL_FILE),
        source: io::Error::other(err),
    })?;
    let journal_path = scope_dir.join(RECOVERY_JOURNAL_FILE);
    atomic_write_bytes(&journal_path, &manifest_bytes).map_err(|source| JournalError::Io {
        path: journal_path.clone(),
        source,
    })?;

    cleanup_stale_checkpoints(scope_dir, Some(&checkpoint_file));

    Ok(RecoverySnapshotInfo {
        project_identity,
        revision,
        timestamp_ms,
        checkpoint_file,
        checkpoint_blake3,
        checkpoint_bytes,
        journal_path,
        checkpoint_path,
    })
}

fn write_clean_manifest(
    scope_dir: &Path,
    project_identity: &str,
    revision: u64,
    session: Option<&str>,
) -> Result<(), JournalError> {
    ensure_regular_recovery_dir(scope_dir)?;
    let journal_path = scope_dir.join(RECOVERY_JOURNAL_FILE);
    let manifest = RecoveryJournalManifest {
        format: JOURNAL_FORMAT.to_owned(),
        version: JOURNAL_VERSION,
        project_identity: project_identity.to_owned(),
        state: RecoveryState::CleanShutdown,
        revision,
        timestamp_ms: now_epoch_ms(),
        checkpoint_file: None,
        checkpoint_blake3: None,
        checkpoint_bytes: None,
        session: session.map(str::to_owned),
    };
    let bytes = serde_json::to_vec_pretty(&manifest).map_err(|err| JournalError::Io {
        path: journal_path.clone(),
        source: io::Error::other(err),
    })?;
    atomic_write_bytes(&journal_path, &bytes).map_err(|source| JournalError::Io {
        path: journal_path,
        source,
    })
}

pub fn mark_clean_shutdown(project_path: &Path, revision: u64) -> Result<(), JournalError> {
    let project_dir = resolve_project_dir(project_path);
    let _lease = lease_if_slot(&project_dir)?;
    let recovery_dir = project_dir.join(RECOVERY_DIR_NAME);
    if !recovery_dir.exists() {
        return Ok(());
    }
    if scope_held(&recovery_dir) {
        return Ok(());
    }
    if let Ok(Some(manifest)) = read_manifest(&recovery_dir.join(RECOVERY_JOURNAL_FILE)) {
        if manifest.state == RecoveryState::Dirty && manifest.session.is_some() {
            // A named window owns this point; a clean shutdown of another
            // session must not retire it.
            return Ok(());
        }
    }
    write_clean_manifest(
        &recovery_dir,
        &project_identity_for(&project_dir),
        revision,
        None,
    )?;
    cleanup_stale_checkpoints(&recovery_dir, None);
    Ok(())
}

pub fn probe(project_path: &Path) -> RecoveryProbe {
    let project_dir = resolve_project_dir(project_path);
    let (mut best, mut damaged, mut clean) = (None, None, false);
    for scope in scope_dirs(&project_dir) {
        newest(&mut best, &mut damaged, &mut clean, &scope);
    }
    probe_result(best, damaged, clean)
}

/// Probes the scopes that no live window still holds; a scope held by a running
/// window is an edit in progress, not a crash to offer.
pub fn probe_recoverable(project_path: &Path) -> RecoveryProbe {
    let project_dir = resolve_project_dir(project_path);
    let (mut best, mut damaged, mut clean) = (None, None, false);
    for scope in scope_dirs(&project_dir) {
        if scope_held(&scope) {
            continue;
        }
        newest(&mut best, &mut damaged, &mut clean, &scope);
    }
    probe_result(best, damaged, clean)
}

pub fn probe_all(project_path: &Path) -> Vec<RecoverySnapshotInfo> {
    let project_dir = resolve_project_dir(project_path);
    let mut points: Vec<RecoverySnapshotInfo> = scope_dirs(&project_dir)
        .into_iter()
        .filter_map(|scope| match probe_scope(&scope) {
            ScopeState::Available(info) => Some(info),
            _ => None,
        })
        .collect();
    points.sort_by(|left, right| {
        (right.timestamp_ms, right.revision).cmp(&(left.timestamp_ms, left.revision))
    });
    points
}

pub fn resume_project(
    project_dir: &Path,
    offered: Option<&RecoverySnapshotInfo>,
) -> Result<(RecoveredProject, RecoverySession), JournalError> {
    let latest;
    let info = match offered {
        Some(info) => info,
        None => {
            latest = match probe_recoverable(project_dir) {
                RecoveryProbe::Available(info) => info,
                RecoveryProbe::Corrupted { reason, .. } => {
                    return Err(JournalError::Corrupted(reason))
                }
                RecoveryProbe::Clean | RecoveryProbe::None => {
                    return Err(JournalError::NotAvailable)
                }
            };
            &latest
        }
    };
    let (scope, lease, manifest) = lock_offered_scope(info)?;
    let (project, info) = verify_and_load_checkpoint(&scope, &info.journal_path, &manifest)
        .map_err(JournalError::Corrupted)?;
    let mut session = RecoverySession::new(project_dir);
    if scope == session.recovery_dir() {
        *lock_handle(&session.primary_lease) = Some(lease);
    } else {
        let id = scope
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|id| is_valid_session_id(id))
            .ok_or(JournalError::NotAvailable)?;
        session.id = id.to_owned();
        if session.scope_dir() != scope {
            return Err(JournalError::NotAvailable);
        }
        session.pinned = true;
        *lock_handle(&session.session_lease) = Some(lease);
    }
    Ok((RecoveredProject { project, info }, session))
}

pub fn recover(project_path: &Path) -> Result<RecoveredProject, JournalError> {
    match probe(project_path) {
        RecoveryProbe::Available(info) => recover_at(&info.journal_path),
        RecoveryProbe::Corrupted { reason, .. } => Err(JournalError::Corrupted(reason)),
        RecoveryProbe::Clean | RecoveryProbe::None => Err(JournalError::NotAvailable),
    }
}

pub fn recover_at(journal_path: &Path) -> Result<RecoveredProject, JournalError> {
    let scope_dir = journal_path.parent().ok_or(JournalError::NotAvailable)?;
    let lease = match open_lock(scope_dir, false) {
        Ok(Marker::Acquired(file)) => Some(file),
        _ => None,
    };
    let manifest = match read_manifest(journal_path).map_err(JournalError::Corrupted)? {
        Some(manifest) => manifest,
        None => return Err(JournalError::NotAvailable),
    };
    if manifest.state == RecoveryState::CleanShutdown {
        return Err(JournalError::NotAvailable);
    }
    let (project, info) = verify_and_load_checkpoint(scope_dir, journal_path, &manifest)
        .map_err(JournalError::Corrupted)?;
    drop(lease);
    Ok(RecoveredProject { project, info })
}

fn load_checkpoint(project_dir: &Path) -> Result<RecoveredProject, JournalError> {
    recover_at(
        &project_dir
            .join(RECOVERY_DIR_NAME)
            .join(RECOVERY_JOURNAL_FILE),
    )
}

pub fn clear(project_path: &Path) -> Result<(), JournalError> {
    let project_dir = resolve_project_dir(project_path);
    let _lease = lease_if_slot(&project_dir)?;
    clear_dead_scopes(&project_dir)
}

/// Retires only the shared primary journal; every other window keeps its own scope.
pub fn clear_primary(project_path: &Path) -> Result<(), JournalError> {
    let project_dir = resolve_project_dir(project_path);
    let _lease = lease_if_slot(&project_dir)?;
    let Some(recovery_dir) = existing_recovery_dir(&project_dir)? else {
        return Ok(());
    };
    if scope_held(&recovery_dir) {
        return Ok(());
    }
    if let Ok(Some(manifest)) = read_manifest(&recovery_dir.join(RECOVERY_JOURNAL_FILE)) {
        if manifest.state == RecoveryState::Dirty && manifest.session.is_some() {
            // Only unnamed journals are retired here; a named one belongs to a window.
            return Ok(());
        }
    }
    clear_scope_files(&recovery_dir)?;
    let _ = fs::remove_file(recovery_dir.join(SLOT_LOCK));
    remove_empty_dir(recovery_dir.join(SESSIONS_DIR_NAME));
    remove_empty_dir(recovery_dir);
    Ok(())
}

/// Removes only the point the prompt showed; a point that changed since then is kept.
pub fn discard_point(info: &RecoverySnapshotInfo) -> Result<(), JournalError> {
    let (scope, lease, _) = lock_offered_scope(info)?;
    if scope
        .file_name()
        .is_some_and(|name| name == RECOVERY_DIR_NAME)
    {
        clear_scope_files(&scope)?;
        drop(lease);
        let _ = fs::remove_file(scope.join(SLOT_LOCK));
        if let Some(project_dir) = scope.parent() {
            remove_empty_dir(project_dir.join(RECOVERY_DIR_NAME).join(SESSIONS_DIR_NAME));
            remove_empty_dir(project_dir.join(RECOVERY_DIR_NAME));
        }
    } else {
        clear_scope_files(&scope)?;
        drop(lease);
        retire_empty_scope(&scope);
        if let Some(recovery) = scope.parent().and_then(Path::parent) {
            remove_empty_dir(recovery.join(SESSIONS_DIR_NAME));
            remove_empty_dir(recovery.to_path_buf());
        }
    }
    Ok(())
}

pub fn project_dir_of_journal(journal_path: &Path) -> Option<PathBuf> {
    let scope = journal_path.parent()?;
    if scope.file_name()? == RECOVERY_DIR_NAME {
        return scope.parent().map(Path::to_path_buf);
    }
    if scope.parent()?.file_name()? != SESSIONS_DIR_NAME {
        return None;
    }
    let recovery = scope.parent()?.parent()?;
    if recovery.file_name()? != RECOVERY_DIR_NAME {
        return None;
    }
    recovery.parent().map(Path::to_path_buf)
}

fn lock_offered_scope(
    info: &RecoverySnapshotInfo,
) -> Result<(PathBuf, fs::File, RecoveryJournalManifest), JournalError> {
    let scope = info
        .journal_path
        .parent()
        .ok_or(JournalError::NotAvailable)?
        .to_path_buf();
    match fs::symlink_metadata(&scope) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(JournalError::Io {
                path: scope,
                source: io::Error::new(ErrorKind::InvalidInput, "恢复目录不可用"),
            })
        }
        Err(source) => {
            return Err(JournalError::Io {
                path: scope,
                source,
            })
        }
    }
    let lease =
        acquire_lock(&scope).ok_or_else(|| JournalError::Changed(SCOPE_CHANGED.to_owned()))?;
    let manifest = read_manifest(&info.journal_path)
        .map_err(JournalError::Corrupted)?
        .filter(|manifest| matches_offer(manifest, info))
        .ok_or_else(|| JournalError::Changed(SCOPE_CHANGED.to_owned()))?;
    Ok((scope, lease, manifest))
}

fn matches_offer(manifest: &RecoveryJournalManifest, info: &RecoverySnapshotInfo) -> bool {
    manifest.state == RecoveryState::Dirty
        && manifest.revision == info.revision
        && manifest.checkpoint_file.as_deref() == Some(info.checkpoint_file.as_str())
        && manifest
            .checkpoint_blake3
            .as_deref()
            .is_some_and(|hash| hash.eq_ignore_ascii_case(&info.checkpoint_blake3))
}

fn existing_recovery_dir(project_dir: &Path) -> Result<Option<PathBuf>, JournalError> {
    let recovery_dir = project_dir.join(RECOVERY_DIR_NAME);
    match fs::symlink_metadata(&recovery_dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => Err(JournalError::Io {
            path: recovery_dir,
            source: io::Error::new(
                ErrorKind::InvalidInput,
                "recovery path is a symlink or non-directory",
            ),
        }),
        Ok(_) => Ok(Some(recovery_dir)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(JournalError::Io {
            path: recovery_dir,
            source,
        }),
    }
}

fn clear_dead_scopes(project_dir: &Path) -> Result<(), JournalError> {
    let Some(recovery_dir) = existing_recovery_dir(project_dir)? else {
        return Ok(());
    };
    for scope in session_scopes(&recovery_dir) {
        if scope_held(&scope) {
            continue;
        }
        clear_scope_files(&scope)?;
        retire_empty_scope(&scope);
    }
    if !scope_held(&recovery_dir) {
        clear_scope_files(&recovery_dir)?;
        let _ = fs::remove_file(recovery_dir.join(SLOT_LOCK));
    }
    remove_empty_dir(recovery_dir.join(SESSIONS_DIR_NAME));
    remove_empty_dir(recovery_dir);
    Ok(())
}

fn clear_checkpoint(project_dir: &Path) -> Result<(), JournalError> {
    let recovery_dir = project_dir.join(RECOVERY_DIR_NAME);
    match fs::symlink_metadata(&recovery_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(JournalError::Io {
                    path: recovery_dir,
                    source: io::Error::new(
                        ErrorKind::InvalidInput,
                        "recovery path is a symlink or non-directory",
                    ),
                });
            }
            fs::remove_dir_all(&recovery_dir).map_err(|source| JournalError::Io {
                path: recovery_dir,
                source,
            })
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(JournalError::Io {
            path: recovery_dir,
            source,
        }),
    }
}

pub const UNSAVED_RECOVERY_DIR_NAME: &str = "unsaved-recovery";

fn absolute_env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub fn unsaved_recovery_root_from(
    xdg_config_home: Option<PathBuf>,
    xdg_data_home: Option<PathBuf>,
    appdata: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let (base, app) = if cfg!(windows) {
        (appdata.filter(|p| p.is_absolute()), "Purloom")
    } else if cfg!(target_os = "macos") {
        (
            home.filter(|p| p.is_absolute())
                .map(|p| p.join("Library/Application Support")),
            "Purloom",
        )
    } else {
        let base = xdg_config_home
            .filter(|p| p.is_absolute())
            .or_else(|| xdg_data_home.filter(|p| p.is_absolute()))
            .or_else(|| home.filter(|p| p.is_absolute()).map(|p| p.join(".config")));
        (base, "purloom")
    };
    Some(base?.join(app).join(UNSAVED_RECOVERY_DIR_NAME))
}

pub fn unsaved_recovery_root() -> Option<PathBuf> {
    unsaved_recovery_root_from(
        absolute_env_path("XDG_CONFIG_HOME"),
        absolute_env_path("XDG_DATA_HOME"),
        absolute_env_path("APPDATA"),
        absolute_env_path("HOME"),
    )
}

pub fn next_unsaved_recovery_slot(root: &Path) -> PathBuf {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    root.join(format!(
        "session-{}-{}-{serial}",
        std::process::id(),
        now_epoch_ms()
    ))
}

#[derive(Debug, Clone)]
pub enum CheckpointTarget {
    Unsaved(UnsavedSlot),
    Project(RecoverySession),
}

impl CheckpointTarget {
    pub(crate) fn write(
        &self,
        folder: &Path,
        project: &Project,
        revision: u64,
    ) -> Result<RecoverySnapshotInfo, JournalError> {
        match self {
            Self::Unsaved(slot) => slot.write(folder, project, revision),
            Self::Project(session) => session.write(project, revision),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RecoverySession {
    project_dir: PathBuf,
    id: String,
    pinned: bool,
    session_lease: Arc<Mutex<Option<fs::File>>>,
    primary_lease: Arc<Mutex<Option<fs::File>>>,
}

fn lock_handle(lease: &Mutex<Option<fs::File>>) -> std::sync::MutexGuard<'_, Option<fs::File>> {
    lease
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl RecoverySession {
    pub fn new(project_dir: &Path) -> Self {
        Self {
            project_dir: project_dir.to_owned(),
            id: new_session_id(),
            pinned: false,
            session_lease: Arc::default(),
            primary_lease: Arc::default(),
        }
    }

    pub(crate) fn for_deferred_offer(project_dir: &Path) -> Self {
        Self {
            pinned: true,
            ..Self::new(project_dir)
        }
    }

    pub fn project_dir(&self) -> &Path {
        &self.project_dir
    }

    fn recovery_dir(&self) -> PathBuf {
        recovery_dir_for(&self.project_dir)
    }

    fn scope_dir(&self) -> PathBuf {
        self.recovery_dir().join(SESSIONS_DIR_NAME).join(&self.id)
    }

    fn ensure_scope(&self) -> Result<(), JournalError> {
        ensure_regular_recovery_dir(&self.recovery_dir())?;
        ensure_regular_recovery_dir(&self.recovery_dir().join(SESSIONS_DIR_NAME))?;
        ensure_regular_recovery_dir(&self.scope_dir())
    }

    fn ensure_session_lease(&self) -> Result<(), JournalError> {
        let mut lease = lock_handle(&self.session_lease);
        if lease.is_some() {
            return Ok(());
        }
        self.ensure_scope()?;
        match open_lock(&self.scope_dir(), true)? {
            Marker::Acquired(file) => {
                *lease = Some(file);
                Ok(())
            }
            Marker::Held | Marker::Missing => Err(JournalError::Io {
                path: self.scope_dir(),
                source: io::Error::new(ErrorKind::WouldBlock, "恢复会话已被占用"),
            }),
        }
    }

    fn try_claim_primary(&self) -> Result<(), JournalError> {
        if self.pinned || self.holds_primary() {
            return Ok(());
        }
        let recovery = self.recovery_dir();
        ensure_regular_recovery_dir(&recovery)?;
        let Some(file) = acquire_lock(&recovery) else {
            return Ok(());
        };
        if self.foreign_journal(&recovery) {
            return Ok(());
        }
        *lock_handle(&self.primary_lease) = Some(file);
        Ok(())
    }

    /// A closed window may still have a pending recovery offer.
    fn foreign_journal(&self, recovery: &Path) -> bool {
        match read_manifest(&recovery.join(RECOVERY_JOURNAL_FILE)) {
            Ok(Some(manifest)) => {
                manifest.state == RecoveryState::Dirty
                    && manifest.session.as_deref() != Some(self.id.as_str())
            }
            _ => false,
        }
    }

    fn holds_primary(&self) -> bool {
        lock_handle(&self.primary_lease).is_some()
    }

    pub fn write(
        &self,
        project: &Project,
        revision: u64,
    ) -> Result<RecoverySnapshotInfo, JournalError> {
        self.ensure_session_lease()?;
        self.try_claim_primary()?;
        let identity = project_identity_for(&self.project_dir);
        if self.holds_primary() {
            let info = publish_checkpoint(
                &self.recovery_dir(),
                &identity,
                project,
                revision,
                Some(&self.id),
            )?;
            sweep_empty_sessions(&self.recovery_dir());
            clear_scope_files(&self.scope_dir())?;
            Ok(info)
        } else {
            publish_checkpoint(
                &self.scope_dir(),
                &identity,
                project,
                revision,
                Some(&self.id),
            )
        }
    }

    pub fn mark_clean_shutdown(&self, revision: u64) -> Result<(), JournalError> {
        if self.holds_primary() {
            let identity = project_identity_for(&self.project_dir);
            write_clean_manifest(&self.recovery_dir(), &identity, revision, Some(&self.id))?;
            cleanup_stale_checkpoints(&self.recovery_dir(), None);
            lock_handle(&self.primary_lease).take();
        }
        self.retire_scope()
    }

    pub fn clear(&self) -> Result<(), JournalError> {
        if self.holds_primary() {
            clear_scope_files(&self.recovery_dir())?;
            lock_handle(&self.primary_lease).take();
        }
        self.retire_scope()
    }

    fn retire_scope(&self) -> Result<(), JournalError> {
        let mut lease = lock_handle(&self.session_lease);
        if lease.is_some() {
            let dir = self.scope_dir();
            clear_scope_files(&dir)?;
            lease.take();
            retire_empty_scope(&dir);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum Cleanup {
    Clear(PathBuf),
    ClearSession(RecoverySession),
    Reset(UnsavedSlot),
    Remove(UnsavedSlot),
    CleanShutdown {
        folder: PathBuf,
        revision: u64,
    },
    CleanShutdownSession {
        session: RecoverySession,
        revision: u64,
    },
}

impl Cleanup {
    pub(crate) fn run(self) -> Result<(), JournalError> {
        match self {
            Self::Clear(folder) => clear_primary(&folder),
            Self::ClearSession(session) => session.clear(),
            Self::Reset(slot) => clear_checkpoint(&slot.path),
            Self::Remove(slot) => slot.remove(),
            Self::CleanShutdown { folder, revision } => mark_clean_shutdown(&folder, revision),
            Self::CleanShutdownSession { session, revision } => {
                session.mark_clean_shutdown(revision)
            }
        }
    }
}

const SLOT_LOCK: &str = ".purloom-session.lock";

fn io_at(path: &Path) -> impl FnOnce(io::Error) -> JournalError + '_ {
    move |source| JournalError::Io {
        path: path.to_owned(),
        source,
    }
}

fn try_lease(slot: &Path, fresh: bool) -> Result<fs::File, JournalError> {
    let marker = slot.join(SLOT_LOCK);
    if !fs::symlink_metadata(slot).map_err(io_at(&marker))?.is_dir() {
        return Err(JournalError::Io {
            path: marker,
            source: io::Error::new(ErrorKind::InvalidInput, "恢复目录不可用"),
        });
    }
    if !fresh
        && fs::symlink_metadata(&marker).is_err()
        && !fs::symlink_metadata(slot.join(RECOVERY_DIR_NAME)).is_ok_and(|meta| meta.is_dir())
    {
        return Err(JournalError::Io {
            path: marker,
            source: io::Error::new(ErrorKind::InvalidInput, "恢复目录不可用"),
        });
    }
    match open_lock(slot, true)? {
        Marker::Acquired(file) => Ok(file),
        Marker::Held | Marker::Missing => Err(JournalError::Io {
            path: marker,
            source: io::Error::new(ErrorKind::WouldBlock, "恢复槽已被占用"),
        }),
    }
}

fn lease_if_slot(dir: &Path) -> Result<Option<fs::File>, JournalError> {
    match fs::symlink_metadata(dir.join(SLOT_LOCK)) {
        Ok(_) => try_lease(dir, false).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_at(dir)(error)),
    }
}

#[derive(Debug, Clone)]
pub struct UnsavedSlot {
    path: PathBuf,
    lease: Arc<Mutex<Option<fs::File>>>,
}

impl UnsavedSlot {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            lease: Arc::default(),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn claim(path: &Path) -> Result<Self, JournalError> {
        let lease = try_lease(path, false)?;
        Ok(Self {
            path: path.to_owned(),
            lease: Arc::new(Mutex::new(Some(lease))),
        })
    }

    fn create(&self) -> Result<fs::File, JournalError> {
        let root = self.path.parent().ok_or(JournalError::NotAvailable)?;
        ensure_regular_recovery_dir(root)?;
        ensure_regular_recovery_dir(&self.path)?;
        for entry in fs::read_dir(&self.path).map_err(io_at(&self.path))? {
            if entry.map_err(io_at(&self.path))?.file_name() != SLOT_LOCK {
                return Err(JournalError::NotAvailable);
            }
        }
        try_lease(&self.path, true)
    }

    pub(crate) fn write(
        &self,
        folder: &Path,
        project: &Project,
        revision: u64,
    ) -> Result<RecoverySnapshotInfo, JournalError> {
        let mut lease = self
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if lease.is_none() {
            *lease = Some(self.create()?);
        }
        let recovery = self.path.join(RECOVERY_DIR_NAME);
        ensure_regular_recovery_dir(&recovery)?;
        let assets = recovery.join("assets");
        ensure_regular_recovery_dir(&assets)?;
        for asset in project.assets().values() {
            let source = media_path(folder, &asset.rel_path, false)?;
            let target = assets.join(&asset.content_hash);
            copy_verified(&source, &target, &asset.content_hash).map_err(io_at(&source))?;
        }
        let info = publish_checkpoint(
            &recovery,
            &project_identity_for(&self.path),
            project,
            revision,
            None,
        )?;
        let keep: std::collections::HashSet<_> = project
            .assets()
            .values()
            .map(|a| a.content_hash.as_str())
            .collect();
        if let Ok(entries) = fs::read_dir(&assets) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if let Some(hash) = name.to_str() {
                    if hash.len() == 64
                        && hash.bytes().all(|ch| ch.is_ascii_hexdigit())
                        && !keep.contains(hash)
                    {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        }
        Ok(info)
    }

    fn retire_empty(self) {
        let Some(_lease) = lock_handle(&self.lease).take() else {
            return;
        };
        if self
            .path
            .join(RECOVERY_DIR_NAME)
            .try_exists()
            .unwrap_or(true)
        {
            return;
        }
        #[cfg(windows)]
        drop(_lease);
        retire_empty_scope(&self.path);
    }

    fn move_offered_to(
        &self,
        next: &Self,
        offered: &RecoverySnapshotInfo,
    ) -> Result<(), JournalError> {
        let lease = lock_handle(&self.lease);
        if lease.is_none() {
            return Err(JournalError::NotAvailable);
        }
        let changed = || JournalError::Changed(SCOPE_CHANGED.to_owned());
        let old = existing_recovery_dir(&self.path)?.ok_or_else(changed)?;
        if old.join(RECOVERY_JOURNAL_FILE) != offered.journal_path {
            return Err(changed());
        }
        let manifest = read_manifest(&offered.journal_path)
            .map_err(JournalError::Corrupted)?
            .filter(|m| {
                matches_offer(m, offered)
                    && m.project_identity == offered.project_identity
                    && m.timestamp_ms == offered.timestamp_ms
                    && m.checkpoint_bytes == Some(offered.checkpoint_bytes)
            })
            .ok_or_else(changed)?;
        *lock_handle(&next.lease) = Some(next.create()?);
        let new = next.path.join(RECOVERY_DIR_NAME);
        fs::rename(&old, &new).map_err(io_at(&old))?;
        let verify = || {
            let moved = existing_recovery_dir(&next.path)?.ok_or_else(changed)?;
            let file = moved.join(&offered.checkpoint_file);
            let (bytes, hash) =
                hash_regular_file_bounded(&file, MAX_PROJECT_FILE_BYTES).map_err(io_at(&file))?;
            if bytes != offered.checkpoint_bytes
                || hash != offered.checkpoint_blake3
                || read_manifest(&moved.join(RECOVERY_JOURNAL_FILE))
                    .map_err(JournalError::Corrupted)?
                    .as_ref()
                    != Some(&manifest)
            {
                return Err(changed());
            }
            Ok(())
        };
        if let Err(error) = verify() {
            if !old.try_exists().unwrap_or(true) {
                let _ = fs::rename(&new, &old);
            }
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn discard_offer(self, info: &RecoverySnapshotInfo) -> Result<(), JournalError> {
        let root = self.path.parent().ok_or(JournalError::NotAvailable)?;
        let detached = Self::new(next_unsaved_recovery_slot(root));
        if let Err(error) = self.move_offered_to(&detached, info) {
            detached.retire_empty();
            return Err(error);
        }
        self.retire_empty();
        detached.remove()
    }

    pub(crate) fn restore(
        self,
        working_root: &Path,
        starter: &Path,
        offered: Option<&RecoverySnapshotInfo>,
    ) -> Result<(RecoveredProject, PathBuf, Self), JournalError> {
        let old = self.path.join(RECOVERY_DIR_NAME);
        if !fs::symlink_metadata(&old).map_err(io_at(&old))?.is_dir() {
            return Err(JournalError::NotAvailable);
        }
        let mut recovered = load_checkpoint(&self.path)?;
        if offered.is_some_and(|offer| offer != &recovered.info) {
            return Err(JournalError::Changed(SCOPE_CHANGED.to_owned()));
        }
        let assets = old.join("assets");
        let legacy = !assets.try_exists().map_err(io_at(&assets))?;
        if !legacy {
            ensure_regular_recovery_dir(&assets)?;
        }
        let root = self.path.parent().ok_or(JournalError::NotAvailable)?;
        let next = Self::new(next_unsaved_recovery_slot(root));
        let new = next.path.join(RECOVERY_DIR_NAME);
        let folder = working_root.join(next.path.file_name().ok_or(JournalError::NotAvailable)?);
        fs::create_dir(&folder).map_err(io_at(&folder))?;
        let prepare = || -> Result<(), JournalError> {
            for asset in recovered.project.assets().values() {
                let source = if legacy {
                    media_path(starter, &asset.rel_path, false)?
                } else {
                    assets.join(&asset.content_hash)
                };
                let target = media_path(&folder, &asset.rel_path, true)?;
                copy_verified(&source, &target, &asset.content_hash).map_err(io_at(&target))?;
            }
            self.move_offered_to(&next, &recovered.info)
        };
        if let Err(error) = prepare() {
            let _ = fs::remove_dir_all(&folder);
            next.retire_empty();
            return Err(error);
        }
        recovered.info.journal_path = new.join(RECOVERY_JOURNAL_FILE);
        recovered.info.checkpoint_path = new.join(&recovered.info.checkpoint_file);
        self.retire_empty();
        Ok((recovered, folder, next))
    }

    pub(crate) fn remove(self) -> Result<(), JournalError> {
        let mut lease = self
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if lease.is_none() {
            return Ok(());
        }
        clear_checkpoint(&self.path)?;
        #[cfg(windows)]
        lease.take();
        let marker = self.path.join(SLOT_LOCK);
        fs::remove_file(&marker).map_err(io_at(&marker))?;
        lease.take();
        fs::remove_dir(&self.path).map_err(io_at(&self.path))
    }
}

fn media_path(folder: &Path, relative: &str, create: bool) -> Result<PathBuf, JournalError> {
    let mut path = folder.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case(RECOVERY_DIR_NAME) {
            return Err(JournalError::Corrupted(
                "音频素材路径指向恢复目录".to_owned(),
            ));
        }
        path.push(part);
        if parts.peek().is_some() {
            if create {
                ensure_regular_recovery_dir(&path)?;
            } else if !fs::symlink_metadata(&path).map_err(io_at(&path))?.is_dir() {
                return Err(JournalError::Corrupted("音频素材目录不可用".to_owned()));
            }
        }
    }
    Ok(path)
}

fn copy_verified(source: &Path, target: &Path, hash: &str) -> io::Result<()> {
    const MAX_WAV_BYTES: u64 = u32::MAX as u64 + 8;
    if is_regular_non_symlink(target)? {
        if hash_regular_file_bounded(target, MAX_WAV_BYTES)?.1 == hash {
            return Ok(());
        }
        return Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "同名音频素材内容不一致",
        ));
    }
    if !is_regular_non_symlink(source)? || fs::metadata(source)?.len() > MAX_WAV_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "音频素材丢失或不可用",
        ));
    }
    let stage_name = target.with_file_name(hash);
    let (stage, mut output) = StagedTemp::create_for(&stage_name)?;
    io::copy(&mut fs::File::open(source)?, &mut output)?;
    output.sync_all()?;
    drop(output);
    if hash_regular_file_bounded(stage.path(), MAX_WAV_BYTES)?.1 != hash {
        return Err(io::Error::new(ErrorKind::InvalidData, "音频素材校验失败"));
    }
    fs::hard_link(stage.path(), target)?;
    ParentDirectory::open(target)?.sync()
}

pub fn probe_latest_unsaved_recovery(
    root: &Path,
    exclude_slot: Option<&Path>,
) -> Option<(PathBuf, RecoveryProbe)> {
    claim_latest_unsaved(root, exclude_slot).map(|(slot, probe)| (slot.path, probe))
}

pub(crate) fn claim_latest_unsaved(
    root: &Path,
    exclude_slot: Option<&Path>,
) -> Option<(UnsavedSlot, RecoveryProbe)> {
    if !fs::symlink_metadata(root).ok()?.is_dir() {
        return None;
    }
    let entries = fs::read_dir(root).ok()?;
    let exclude_canon = exclude_slot.and_then(|p| fs::canonicalize(p).ok());
    let mut best: Option<(UnsavedSlot, RecoverySnapshotInfo)> = None;
    let mut damaged = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|kind| kind.is_dir())
            || !fs::symlink_metadata(path.join(RECOVERY_DIR_NAME)).is_ok_and(|m| m.is_dir())
            || super::project_file(&path).is_file()
            || exclude_slot == Some(path.as_path())
            || exclude_canon
                .as_ref()
                .is_some_and(|excluded| fs::canonicalize(&path).is_ok_and(|dir| dir == *excluded))
        {
            continue;
        }
        let Ok(slot) = UnsavedSlot::claim(&path) else {
            continue;
        };
        match probe(&path) {
            RecoveryProbe::Available(info) => {
                if best.as_ref().is_none_or(|(_, other)| {
                    (info.timestamp_ms, info.revision) > (other.timestamp_ms, other.revision)
                }) {
                    best = Some((slot, info));
                }
            }
            broken @ RecoveryProbe::Corrupted { .. } if damaged.is_none() => {
                damaged = Some((slot, broken))
            }
            _ => {}
        }
    }
    best.map(|(slot, info)| (slot, RecoveryProbe::Available(info)))
        .or(damaged)
}

pub fn remove_unsaved_recovery_slot(slot_dir: &Path) -> Result<(), JournalError> {
    if !slot_dir.try_exists().map_err(io_at(slot_dir))? {
        return Ok(());
    }
    UnsavedSlot::claim(slot_dir)?.remove()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn n3x_inherited_descriptor_does_not_prolong_a_settings_write() {
        let dir = std::env::temp_dir().join(format!("purloom-lease-{}", new_session_id()));
        fs::create_dir(&dir).unwrap();
        let lease = acquire_settings_lease(&dir).unwrap();
        // A child between fork and exec shares this open file description.
        let inherited = lease._file.try_clone().unwrap();
        assert!(acquire_settings_lease(&dir).is_err());
        drop(lease);
        let next = acquire_settings_lease(&dir).unwrap();
        drop(inherited);
        assert!(acquire_settings_lease(&dir).is_err());
        drop(next);
        fs::remove_file(dir.join(".purloom-settings.lock")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn unsaved_recovery_root_prefers_xdg_config_then_xdg_data_then_home_on_unix() {
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let cfg = PathBuf::from("/tmp/xdg-cfg");
            let data = PathBuf::from("/tmp/xdg-data");
            let home = PathBuf::from("/tmp/home");

            assert_eq!(
                unsaved_recovery_root_from(
                    Some(cfg.clone()),
                    Some(data.clone()),
                    None,
                    Some(home.clone())
                ),
                Some(cfg.join("purloom").join(UNSAVED_RECOVERY_DIR_NAME))
            );
            assert_eq!(
                unsaved_recovery_root_from(None, Some(data.clone()), None, Some(home.clone())),
                Some(data.join("purloom").join(UNSAVED_RECOVERY_DIR_NAME))
            );
            assert_eq!(
                unsaved_recovery_root_from(None, None, None, Some(home.clone())),
                Some(home.join(".config/purloom").join(UNSAVED_RECOVERY_DIR_NAME))
            );
        }
    }
}
