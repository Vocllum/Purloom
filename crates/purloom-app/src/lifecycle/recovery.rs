use std::env;
use std::fmt;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_audio_io::{
    atomic_write_bytes, atomic_write_stream_with, hash_regular_file_bounded,
    is_regular_non_symlink, NoopWriteHook,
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
    Corrupted(String),
    Io { path: PathBuf, source: io::Error },
    Core(purloom_core::Error),
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAvailable => f.write_str("no dirty crash-recovery journal is present"),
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

fn cleanup_stale_checkpoints(dir: &Path, keep_file: Option<&str>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_checkpoint = name.starts_with("checkpoint-rev-") && name.ends_with(".purloom");
        let is_orphan_tmp = name.ends_with(".s2tmp");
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
    let recovery_dir = project_dir.join(RECOVERY_DIR_NAME);
    ensure_regular_recovery_dir(&recovery_dir)?;

    let serialized = save_to_string(project);
    let checkpoint_bytes = serialized.len() as u64;
    let checkpoint_file = format!("checkpoint-rev-{revision}.purloom");
    let checkpoint_path = recovery_dir.join(&checkpoint_file);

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

    let project_identity = project_identity_for(&project_dir);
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
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|err| JournalError::Io {
        path: recovery_dir.join(RECOVERY_JOURNAL_FILE),
        source: io::Error::other(err),
    })?;
    let journal_path = recovery_dir.join(RECOVERY_JOURNAL_FILE);
    atomic_write_bytes(&journal_path, &manifest_bytes).map_err(|source| JournalError::Io {
        path: journal_path.clone(),
        source,
    })?;

    cleanup_stale_checkpoints(&recovery_dir, Some(&checkpoint_file));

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

pub fn mark_clean_shutdown(project_path: &Path, revision: u64) -> Result<(), JournalError> {
    let project_dir = resolve_project_dir(project_path);
    let recovery_dir = project_dir.join(RECOVERY_DIR_NAME);
    if !recovery_dir.exists() {
        return Ok(());
    }
    ensure_regular_recovery_dir(&recovery_dir)?;
    let journal_path = recovery_dir.join(RECOVERY_JOURNAL_FILE);
    let manifest = RecoveryJournalManifest {
        format: JOURNAL_FORMAT.to_owned(),
        version: JOURNAL_VERSION,
        project_identity: project_identity_for(&project_dir),
        state: RecoveryState::CleanShutdown,
        revision,
        timestamp_ms: now_epoch_ms(),
        checkpoint_file: None,
        checkpoint_blake3: None,
        checkpoint_bytes: None,
    };
    let bytes = serde_json::to_vec_pretty(&manifest).map_err(|err| JournalError::Io {
        path: journal_path.clone(),
        source: io::Error::other(err),
    })?;
    atomic_write_bytes(&journal_path, &bytes).map_err(|source| JournalError::Io {
        path: journal_path,
        source,
    })?;
    cleanup_stale_checkpoints(&recovery_dir, None);
    Ok(())
}

pub fn probe(project_path: &Path) -> RecoveryProbe {
    let recovery_dir = recovery_dir_for(project_path);
    let journal_path = recovery_dir.join(RECOVERY_JOURNAL_FILE);
    let manifest = match read_manifest(&journal_path) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return RecoveryProbe::None,
        Err(reason) => {
            return RecoveryProbe::Corrupted {
                reason,
                journal_path,
            };
        }
    };

    if manifest.state == RecoveryState::CleanShutdown {
        return RecoveryProbe::Clean;
    }

    match verify_and_load_checkpoint(&recovery_dir, &journal_path, &manifest) {
        Ok((_project, info)) => RecoveryProbe::Available(info),
        Err(reason) => RecoveryProbe::Corrupted {
            reason,
            journal_path,
        },
    }
}

pub fn recover(project_path: &Path) -> Result<RecoveredProject, JournalError> {
    let recovery_dir = recovery_dir_for(project_path);
    let journal_path = recovery_dir.join(RECOVERY_JOURNAL_FILE);
    let manifest = match read_manifest(&journal_path) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Err(JournalError::NotAvailable),
        Err(reason) => return Err(JournalError::Corrupted(reason)),
    };

    if manifest.state == RecoveryState::CleanShutdown {
        return Err(JournalError::NotAvailable);
    }

    let (project, info) = verify_and_load_checkpoint(&recovery_dir, &journal_path, &manifest)
        .map_err(JournalError::Corrupted)?;
    Ok(RecoveredProject { project, info })
}

pub fn clear(project_path: &Path) -> Result<(), JournalError> {
    let recovery_dir = recovery_dir_for(project_path);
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

pub fn probe_latest_unsaved_recovery(
    root: &Path,
    exclude_slot: Option<&Path>,
) -> Option<(PathBuf, RecoveryProbe)> {
    let entries = fs::read_dir(root).ok()?;
    let exclude_canon = exclude_slot.and_then(|p| fs::canonicalize(p).ok());
    let mut best_available: Option<(PathBuf, RecoverySnapshotInfo)> = None;
    let mut first_corrupted: Option<(PathBuf, RecoveryProbe)> = None;

    for entry in entries.flatten() {
        let slot_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&slot_path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        if let Some(excluded) = exclude_slot {
            if slot_path == excluded {
                continue;
            }
            if let (Some(ex), Ok(cur)) = (&exclude_canon, fs::canonicalize(&slot_path)) {
                if cur == *ex {
                    continue;
                }
            }
        }
        match probe(&slot_path) {
            RecoveryProbe::Available(info) => {
                let replace = best_available.as_ref().is_none_or(|(_, best)| {
                    (info.timestamp_ms, info.revision) > (best.timestamp_ms, best.revision)
                });
                if replace {
                    best_available = Some((slot_path, info));
                }
            }
            RecoveryProbe::Corrupted {
                reason,
                journal_path,
            } => {
                if first_corrupted.is_none() {
                    first_corrupted = Some((
                        slot_path,
                        RecoveryProbe::Corrupted {
                            reason,
                            journal_path,
                        },
                    ));
                }
            }
            RecoveryProbe::Clean | RecoveryProbe::None => {}
        }
    }

    if let Some((slot, info)) = best_available {
        Some((slot, RecoveryProbe::Available(info)))
    } else {
        first_corrupted
    }
}

pub fn remove_unsaved_recovery_slot(slot_dir: &Path) -> Result<(), JournalError> {
    clear(slot_dir)?;
    match fs::symlink_metadata(slot_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Ok(());
            }
            let _ = fs::remove_dir(slot_dir);
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(JournalError::Io {
            path: slot_dir.to_path_buf(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
