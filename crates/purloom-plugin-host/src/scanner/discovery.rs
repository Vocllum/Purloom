use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::clap::loader::resolve_clap_binary_path;
use crate::vst3::loader::resolve_vst3_binary_path;

use super::{FileFingerprint, ScanError};

const MAX_WALK_DEPTH: usize = 32;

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

#[must_use]
pub fn default_vst3_search_paths() -> Vec<PathBuf> {
    let common_program_files = std::env::var("COMMONPROGRAMFILES").ok();
    let local_app_data = std::env::var("LOCALAPPDATA").ok();
    let home = std::env::var("HOME").ok();
    default_vst3_search_paths_for_target(
        std::env::consts::OS,
        common_program_files.as_deref(),
        local_app_data.as_deref(),
        home.as_deref(),
    )
}

#[must_use]
pub fn default_vst3_search_paths_for_target(
    target_os: &str,
    common_program_files: Option<&str>,
    local_app_data: Option<&str>,
    home: Option<&str>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    match target_os {
        "windows" => {
            if let Some(common) = common_program_files.filter(|v| !v.is_empty()) {
                paths.push(PathBuf::from(common).join("VST3"));
            } else {
                paths.push(PathBuf::from(r"C:\Program Files\Common Files\VST3"));
            }
            if let Some(local) = local_app_data.filter(|v| !v.is_empty()) {
                paths.push(
                    PathBuf::from(local)
                        .join("Programs")
                        .join("Common")
                        .join("VST3"),
                );
            }
        }
        "macos" => {
            paths.push(PathBuf::from("/Library/Audio/Plug-Ins/VST3"));
            if let Some(home_dir) = home.filter(|v| !v.is_empty()) {
                paths.push(
                    PathBuf::from(home_dir)
                        .join("Library")
                        .join("Audio")
                        .join("Plug-Ins")
                        .join("VST3"),
                );
            }
        }
        _ => {
            paths.push(PathBuf::from("/usr/lib/vst3"));
            paths.push(PathBuf::from("/usr/local/lib/vst3"));
            if let Some(home_dir) = home.filter(|v| !v.is_empty()) {
                paths.push(PathBuf::from(home_dir).join(".vst3"));
            }
        }
    }
    dedup_preserve_order(paths)
}

pub(super) fn dedup_preserve_order(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if seen.insert(path.clone()) {
            out.push(path);
        }
    }
    out
}

#[must_use]
pub fn discover_clap_candidates(roots: &[PathBuf]) -> Vec<PathBuf> {
    discover_candidates_with_ext(roots, "clap")
}

#[must_use]
pub fn discover_vst3_candidates(roots: &[PathBuf]) -> Vec<PathBuf> {
    discover_candidates_with_ext(roots, "vst3")
}

fn discover_candidates_with_ext(roots: &[PathBuf], ext: &str) -> Vec<PathBuf> {
    let mut visited_dirs = HashSet::new();
    let mut seen_candidates = HashSet::new();
    let mut candidates = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        if has_extension_ci(root, ext) {
            push_unique_candidate(root.clone(), &mut seen_candidates, &mut candidates);
            continue;
        }
        if root.is_dir() {
            walk_plugin_dir(
                root,
                ext,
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

fn has_extension_ci(path: &Path, target_ext: &str) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(target_ext))
}

fn push_unique_candidate(path: PathBuf, seen: &mut HashSet<PathBuf>, out: &mut Vec<PathBuf>) {
    let dedup_key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    if seen.insert(dedup_key) {
        out.push(path);
    }
}

fn walk_plugin_dir(
    dir: &Path,
    ext: &str,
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
        if has_extension_ci(&child, ext) {
            push_unique_candidate(child, seen_candidates, out);
            continue;
        }
        if meta.is_dir() {
            walk_plugin_dir(&child, ext, depth + 1, visited_dirs, seen_candidates, out);
        }
    }
}

pub fn fingerprint_clap_candidate(path: &Path) -> Result<FileFingerprint, ScanError> {
    fingerprint_candidate_with_resolver(path, resolve_clap_binary_path)
}

pub fn fingerprint_vst3_candidate(path: &Path) -> Result<FileFingerprint, ScanError> {
    fingerprint_candidate_with_resolver(path, resolve_vst3_binary_path)
}

fn fingerprint_candidate_with_resolver(
    path: &Path,
    resolve_bin: fn(&Path) -> PathBuf,
) -> Result<FileFingerprint, ScanError> {
    let meta = fs::metadata(path).map_err(|source| ScanError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.is_file() {
        return fingerprint_regular_file(path, &meta);
    }
    if meta.is_dir() {
        let resolved = resolve_bin(path);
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

pub(super) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
