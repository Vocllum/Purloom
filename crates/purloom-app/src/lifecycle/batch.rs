use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;

use purloom_audio_io::ImportedWav;
use purloom_core::{path_key, AssetId, Command, Project, Tick, TrackId};

use super::texts::{cleaned, file_label, short};

const TRACK_NAME_LIMIT: usize = 64;

#[derive(Debug, PartialEq)]
pub struct ImportBatch {
    pub command: Option<Command>,
    pub notices: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BatchError(pub String);

impl fmt::Display for BatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for BatchError {}

pub fn import_batch(
    project: &Project,
    imported: &[ImportedWav],
    start: Tick,
) -> Result<ImportBatch, BatchError> {
    let mut next_id = project.next_id();
    let mut assets: HashMap<String, (AssetId, &str)> = project
        .assets()
        .values()
        .map(|asset| {
            (
                path_key(&asset.rel_path),
                (asset.id, asset.content_hash.as_str()),
            )
        })
        .collect();
    let mut names: HashSet<String> = project
        .tracks()
        .iter()
        .map(|track| track.name.clone())
        .collect();
    let mut commands = Vec::new();
    let mut notices = Vec::new();
    for wav in imported {
        if wav.frames <= 0 {
            notices.push(format!(
                "{}: contains no audio",
                file_label(Path::new(&wav.rel_path))
            ));
            continue;
        }
        let key = path_key(&wav.rel_path);
        let asset = match assets.get(&key) {
            Some(&(id, hash)) if hash.eq_ignore_ascii_case(&wav.content_hash) => id,
            _ => {
                let id = AssetId(next_id);
                next_id = next_id.saturating_add(1);
                commands.push(wav.add_asset());
                assets.insert(key, (id, &wav.content_hash));
                id
            }
        };
        let track = TrackId(next_id);
        next_id = next_id.saturating_add(2);
        commands.push(Command::AddTrack {
            name: track_name(&wav.rel_path, &mut names),
        });
        commands.push(Command::AddClip {
            track,
            asset,
            start,
            source_offset: 0,
            source_frames: wav.frames,
        });
    }
    if commands.is_empty() {
        return Ok(ImportBatch {
            command: None,
            notices,
        });
    }
    let command = Command::Batch(commands);
    project
        .snapshot()
        .apply(command.clone())
        .map_err(|error| BatchError(short(&error.to_string())))?;
    Ok(ImportBatch {
        command: Some(command),
        notices,
    })
}

fn track_name(rel_path: &str, used: &mut HashSet<String>) -> String {
    let stem = Path::new(rel_path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut name: String = cleaned(&stem)
        .trim()
        .chars()
        .take(TRACK_NAME_LIMIT)
        .collect();
    let mut number = 1_u64;
    while name.is_empty() {
        let candidate = format!("Audio {number}");
        if !used.contains(&candidate) {
            name = candidate;
        }
        number += 1;
    }
    used.insert(name.clone());
    name
}
