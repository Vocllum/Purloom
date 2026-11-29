use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::Path;

use crate::{load_from_str, read_project_source, AssetId, Project, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetStatus {
    Ok,
    Missing,
    HashMismatch,
    Unreadable(String),
}

#[derive(Debug, PartialEq)]
pub struct OpenedProject {
    pub project: Project,
    pub asset_statuses: BTreeMap<AssetId, AssetStatus>,
}

pub fn hash_file(path: &Path) -> Result<String> {
    Ok(hash_regular_file(path)?)
}

fn hash_regular_file(path: &Path) -> io::Result<String> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    hash_open_regular_file(path)
}

fn hash_open_regular_file(path: &Path) -> io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(File::open(path)?)?;
    Ok(hasher.finalize().to_hex().to_string())
}

fn hash_contained_regular_file(canonical_dir: &Path, candidate: &Path) -> io::Result<String> {
    let canonical = fs::canonicalize(candidate)?;
    if !fs::metadata(&canonical)?.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if canonical == canonical_dir || !canonical.starts_with(canonical_dir) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "asset path escapes project directory",
        ));
    }
    hash_open_regular_file(&canonical)
}

pub fn open_project(path: &Path) -> Result<OpenedProject> {
    let project = load_from_str(&read_project_source(path)?)?;
    let canonical_path = fs::canonicalize(path)?;
    let canonical_dir = canonical_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mut asset_statuses = BTreeMap::new();
    for asset in project.assets().values() {
        let status =
            match hash_contained_regular_file(&canonical_dir, &canonical_dir.join(&asset.rel_path))
            {
                Ok(hash) if hash == asset.content_hash => AssetStatus::Ok,
                Ok(_) => AssetStatus::HashMismatch,
                Err(error) if names_no_existing_file(&error) => AssetStatus::Missing,
                Err(error) => AssetStatus::Unreadable(error.to_string()),
            };
        asset_statuses.insert(asset.id, status);
    }
    Ok(OpenedProject {
        project,
        asset_statuses,
    })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
const NAME_TOO_LONG: i32 = 36;
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
const NAME_TOO_LONG: i32 = 63;
#[cfg(windows)]
const NAME_TOO_LONG: i32 = 206;
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    windows
)))]
const NAME_TOO_LONG: i32 = -1;

// open(2) answers ENAMETOOLONG on macOS for a path over PATH_MAX (1024 bytes) where Linux answers ENOENT.
fn names_no_existing_file(error: &std::io::Error) -> bool {
    error.kind() == ErrorKind::NotFound || error.raw_os_error() == Some(NAME_TOO_LONG)
}

#[cfg(test)]
mod tests {
    use super::{names_no_existing_file, NAME_TOO_LONG};
    use std::io::{Error, ErrorKind};

    #[test]
    fn a_missing_file_and_an_over_long_name_both_name_no_existing_file() {
        assert!(names_no_existing_file(&Error::from(ErrorKind::NotFound)));
        assert!(names_no_existing_file(&Error::from_raw_os_error(
            NAME_TOO_LONG
        )));
    }

    #[test]
    fn other_failures_still_propagate() {
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::InvalidData,
            ErrorKind::Other,
            ErrorKind::UnexpectedEof,
        ] {
            assert!(!names_no_existing_file(&Error::from(kind)));
        }
    }
}
