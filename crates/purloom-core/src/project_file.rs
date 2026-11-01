use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::validate_asset;
use crate::{Asset, Clip, Error, InvariantViolation, Project, Result, Track, TrackId, SAMPLE_RATE};

const FORMAT: &str = "purloom-project";
const VERSION: u64 = 0;

#[derive(Deserialize)]
struct Header {
    format: String,
    version: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectFile {
    format: String,
    version: u64,
    sample_rate: u32,
    next_id: u64,
    assets: Vec<Asset>,
    tracks: Vec<FileTrack>,
    clips: Vec<Clip>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileTrack {
    id: TrackId,
    name: String,
    order: u64,
}

/// Serializes project file v0 with a trailing newline.
pub fn save_to_string(project: &Project) -> String {
    let mut tracks: Vec<_> = project
        .tracks
        .iter()
        .enumerate()
        .map(|(order, track)| FileTrack {
            id: track.id,
            name: track.name.clone(),
            order: order as u64,
        })
        .collect();
    tracks.sort_unstable_by_key(|track| track.id);
    let file = ProjectFile {
        format: FORMAT.to_owned(),
        version: VERSION,
        sample_rate: project.sample_rate,
        next_id: project.next_id,
        assets: project.assets.values().cloned().collect(),
        tracks,
        clips: project.clips.values().copied().collect(),
    };
    let mut serialized = serde_json::to_string_pretty(&file)
        .expect("project file fields have infallible JSON serialization");
    serialized.push('\n');
    serialized
}

/// Loads and validates project file v0.
pub fn load_from_str(source: &str) -> Result<Project> {
    let header: Header = serde_json::from_str(source)?;
    if header.format != FORMAT {
        return Err(Error::InvalidFormat {
            found: header.format,
        });
    }
    if header.version != VERSION {
        return Err(Error::UnsupportedVersion {
            version: header.version,
        });
    }
    let mut file: ProjectFile = serde_json::from_str(source)?;
    if file.sample_rate != SAMPLE_RATE {
        return Err(Error::InvariantViolation(InvariantViolation::SampleRate));
    }
    let mut seen = BTreeSet::new();
    let ids = file
        .assets
        .iter()
        .map(|asset| asset.id.0)
        .chain(file.tracks.iter().map(|track| track.id.0))
        .chain(file.clips.iter().map(|clip| clip.id.0));
    for id in ids {
        if !seen.insert(id) {
            return Err(Error::DuplicateId { id });
        }
        if id >= file.next_id {
            return Err(Error::IdNotBelowNextId {
                id,
                next_id: file.next_id,
            });
        }
    }
    for asset in &file.assets {
        validate_asset(asset)?;
    }
    file.tracks.sort_unstable_by_key(|track| track.order);
    for (order, track) in file.tracks.iter().enumerate() {
        if track.order != order as u64 {
            return Err(Error::InvariantViolation(InvariantViolation::TrackOrder));
        }
    }
    let mut project = Project {
        sample_rate: file.sample_rate,
        next_id: file.next_id,
        assets: file
            .assets
            .into_iter()
            .map(|asset| (asset.id, asset))
            .collect(),
        tracks: file
            .tracks
            .into_iter()
            .map(|track| Track {
                id: track.id,
                name: track.name,
            })
            .collect(),
        clips: file.clips.into_iter().map(|clip| (clip.id, clip)).collect(),
        index: BTreeMap::new(),
    };
    for clip in project.clips.values() {
        project.validate_clip(clip)?;
    }
    project.rebuild_indexes();
    Ok(project)
}

/// Saves through a synced temporary file, backing up an existing target.
pub fn save_atomic(project: &Project, path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    let temporary = suffixed_path(path, ".tmp");
    let mut file = File::create(&temporary)?;
    file.write_all(save_to_string(project).as_bytes())?;
    file.flush()?;
    file.sync_all()?;
    drop(file);
    match fs::metadata(path) {
        Ok(_) => {
            fs::copy(path, suffixed_path(path, ".bak"))?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    fs::rename(temporary, path)?;
    Ok(())
}

fn suffixed_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}
