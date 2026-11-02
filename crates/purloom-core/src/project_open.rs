use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::Path;

use crate::{load_from_str, AssetId, Error, Project, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetStatus {
    Ok,
    Missing,
    HashMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedProject {
    pub project: Project,
    pub asset_statuses: BTreeMap<AssetId, AssetStatus>,
}

pub fn hash_file(path: &Path) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(File::open(path)?)?;
    Ok(hasher.finalize().to_hex().to_string())
}

pub fn open_project(path: &Path) -> Result<OpenedProject> {
    let project = load_from_str(&fs::read_to_string(path)?)?;
    let project_dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut asset_statuses = BTreeMap::new();
    for asset in project.assets().values() {
        let status = match hash_file(&project_dir.join(&asset.rel_path)) {
            Ok(hash) if hash == asset.content_hash => AssetStatus::Ok,
            Ok(_) => AssetStatus::HashMismatch,
            Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => AssetStatus::Missing,
            Err(error) => return Err(error),
        };
        asset_statuses.insert(asset.id, status);
    }
    Ok(OpenedProject {
        project,
        asset_statuses,
    })
}
