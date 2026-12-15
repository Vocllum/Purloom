use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::dto::{check_before_pruning, prune_unknown_fields, FileV1};
use crate::launcher_dto::LAUNCHER_READER_VERSION;
use crate::migrate::{migrate, CURRENT_VERSION, READER_VERSION};
use crate::{
    tree_cost, Clip, ClipId, EdgeFades, Error, InvariantViolation, LauncherClip, LauncherSlot,
    Project, Result, Suite, TrackKind,
};

const FORMAT: &str = "purloom-project";
const SAMPLER_READER_VERSION: u64 = 3;
pub(crate) const NODE_POSITIONS_READER_VERSION: u64 = 5;
pub(crate) const STRETCH_READER_VERSION: u64 = 6;
pub(crate) const FADES_READER_VERSION: u64 = 7;
pub(crate) const SHARING_CONTAINER_READER_VERSION: u64 = 8;
pub(crate) const MIXING_HIERARCHY_READER_VERSION: u64 = 9;
pub const PRODUCTION_EXTENSIONS_READER_VERSION: u64 = 10;
pub const STUDIO_STATE_READER_VERSION: u64 = 11;
pub const SAVED_INSERT_READER_VERSION: u64 = 12;
pub const CLIP_MUTE_READER_VERSION: u64 = 13;
const MAX_SHOWN_FORMAT_CHARS: usize = 64;
pub const MAX_PROJECT_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TREE_FILE_BYTES: usize = 32 * 1024 * 1024;

pub(crate) fn check_file_len(len: u64, limit: u64) -> Result<()> {
    if len <= limit {
        Ok(())
    } else {
        Err(Error::InvariantViolation(InvariantViolation::FileSize))
    }
}

fn read_bounded(reader: impl Read, declared_len: u64, limit: u64) -> Result<String> {
    check_file_len(declared_len, limit)?;
    let mut source = String::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_string(&mut source)?;
    check_file_len(source.len() as u64, limit)?;
    Ok(source)
}

pub(crate) fn read_source(path: &Path, limit: u64) -> Result<String> {
    let file = File::open(path)?;
    let declared_len = file.metadata()?.len();
    read_bounded(file, declared_len, limit)
}

pub(crate) fn read_project_source(path: &Path) -> Result<String> {
    read_source(path, MAX_PROJECT_FILE_BYTES)
}

#[path = "atomic_save.rs"]
mod atomic_save;

#[derive(Deserialize)]
pub(crate) struct Header {
    pub(crate) format: String,
    pub(crate) version: u64,
    #[serde(default)]
    pub(crate) min_reader: Option<u64>,
}

impl Header {
    pub(crate) fn required_version(&self) -> u64 {
        self.version.max(self.min_reader.unwrap_or(0))
    }
}

pub(crate) fn excerpt(text: &str) -> String {
    let mut shown: String = text
        .chars()
        .take(MAX_SHOWN_FORMAT_CHARS)
        .map(|character| {
            if character.is_control() {
                '\u{FFFD}'
            } else {
                character
            }
        })
        .collect();
    if text.chars().nth(MAX_SHOWN_FORMAT_CHARS).is_some() {
        shown.push('…');
    }
    shown
}

/// Oldest reader format version that can read everything the project holds.
pub fn required_reader(project: &Project) -> u64 {
    if project.production().has_muted_clips() {
        return CLIP_MUTE_READER_VERSION;
    }
    if !project.saved_inserts().is_empty() {
        return SAVED_INSERT_READER_VERSION;
    }
    if project.production().has_studio_state()
        || project
            .take_lanes()
            .values()
            .any(|lane| lane.source_clip.is_some())
    {
        return STUDIO_STATE_READER_VERSION;
    }
    if !project.production().is_empty() {
        return PRODUCTION_EXTENSIONS_READER_VERSION;
    }
    if project.tracks().iter().any(|track| {
        track.kind != TrackKind::AudioOrInstrument
            || track.parent_group.is_some()
            || !track.sends.is_empty()
    }) || !project.cue_routing().is_default()
    {
        return MIXING_HIERARCHY_READER_VERSION;
    }
    if !project.clip_pools().is_empty()
        || !project.clip_links().is_empty()
        || !project.containers().is_empty()
        || !project.take_lanes().is_empty()
    {
        return SHARING_CONTAINER_READER_VERSION;
    }
    if project.edge_fades() != EdgeFades::LEGACY {
        return FADES_READER_VERSION;
    }
    if has_stretch(project.clips(), project.launcher_slots()) {
        return STRETCH_READER_VERSION;
    }
    let mut devices = project.tracks().iter().flat_map(|track| &track.devices);
    if devices
        .clone()
        .filter_map(|device| device.inner.as_deref())
        .any(Suite::has_node_positions)
    {
        return NODE_POSITIONS_READER_VERSION;
    }
    if !project.launcher_slots().is_empty() {
        return LAUNCHER_READER_VERSION;
    }
    if devices.clone().any(crate::Device::has_asset_bindings) {
        return SAMPLER_READER_VERSION;
    }
    let needs_suite = devices.any(|device| device.inner.is_some() || device.def != 0);
    if needs_suite || !project.note_clips().is_empty() || !project.lanes().is_empty() {
        2
    } else {
        1
    }
}

pub(crate) fn has_stretch(
    clips: &BTreeMap<ClipId, Clip>,
    launcher: &BTreeMap<LauncherSlot, LauncherClip>,
) -> bool {
    clips.values().any(|clip| clip.stretch_length.is_some())
        || launcher
            .values()
            .any(|clip| matches!(clip, LauncherClip::Audio(clip) if clip.stretch_length.is_some()))
}

/// Serializes the project file with a trailing newline.
pub fn save_to_string(project: &Project) -> String {
    serialize(project, required_reader(project))
}

fn serialize(project: &Project, reader: u64) -> String {
    let file = FileV1::from_project(project, FORMAT, reader);
    let mut serialized = serde_json::to_string_pretty(&file)
        .expect("project file fields have infallible JSON serialization");
    serialized.push('\n');
    serialized
}

pub(crate) fn load_from_str(source: &str) -> Result<Project> {
    load_with_reader(source, READER_VERSION)
}

fn load_with_reader(source: &str, reader_version: u64) -> Result<Project> {
    let header: Header = serde_json::from_str(source)?;
    if header.format != FORMAT {
        return Err(Error::InvalidFormat {
            found: excerpt(&header.format),
        });
    }
    if header
        .min_reader
        .is_some_and(|min_reader| min_reader > reader_version)
    {
        return Err(Error::UnsupportedVersion {
            version: header.required_version(),
        });
    }
    if header.version >= CURRENT_VERSION {
        tree_cost::check_blob_trees(source)?;
    }
    let file: FileV1 = match header.version.cmp(&CURRENT_VERSION) {
        Ordering::Less if source.len() > MAX_TREE_FILE_BYTES => {
            return Err(Error::Migration {
                from: header.version,
                reason: "the file is over 32 MiB",
            });
        }
        Ordering::Less => {
            tree_cost::check_migration(source, header.version)?;
            let value = migrate(serde_json::from_str::<Value>(source)?, header.version)?;
            serde_json::from_value(value)?
        }
        Ordering::Equal => serde_json::from_str(source)?,
        Ordering::Greater => match serde_json::from_str(source) {
            Ok(file) => file,
            Err(error) if source.len() > MAX_TREE_FILE_BYTES => return Err(error.into()),
            Err(_) => {
                tree_cost::check(source)?;
                check_before_pruning(source)?;
                let mut value: Value = serde_json::from_str(source)?;
                prune_unknown_fields(&mut value);
                serde_json::from_value(value)?
            }
        },
    };
    file.into_project()
}

/// Saves through a synced temporary file, backing up an existing target; refuses invalid projects, a newer target, and a file over the size cap.
pub fn save_atomic(project: &Project, path: impl AsRef<Path>) -> Result<()> {
    crate::validate_project(project)?;
    let path = path.as_ref();
    atomic_save::with_save_lock(path, |target| {
        refuse_newer_target(target)?;
        atomic_save::save_atomic_unlocked(project, target)
    })
}

/// Returns false if another project already occupies the destination under the save lock.
pub fn save_new_atomic(project: &Project, path: impl AsRef<Path>) -> Result<bool> {
    crate::validate_project(project)?;
    let path = path.as_ref();
    atomic_save::with_save_lock(path, |target| {
        match fs::symlink_metadata(path) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        atomic_save::save_atomic_unlocked(project, target)?;
        Ok(true)
    })
}

pub fn save_atomic_overwriting_newer(project: &Project, path: impl AsRef<Path>) -> Result<()> {
    crate::validate_project(project)?;
    let path = path.as_ref();
    atomic_save::with_save_lock(path, |target| {
        atomic_save::save_atomic_unlocked(project, target)
    })
}

pub(crate) fn save_text_atomic_unlocked(text: &str, path: &Path) -> Result<()> {
    atomic_save::save_text_unlocked(text, path)
}

pub(crate) fn with_save_lock<T>(path: &Path, action: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    atomic_save::with_save_lock(path, action)
}

fn refuse_newer_target(path: &Path) -> Result<()> {
    refuse_newer(path, MAX_PROJECT_FILE_BYTES, |bytes, header| {
        header.format == FORMAT
            && header.required_version() > CURRENT_VERSION
            && !is_readable_without_loss(bytes, header)
    })
}

pub(crate) fn refuse_newer(
    path: &Path,
    limit: u64,
    is_newer: impl Fn(&[u8], &Header) -> bool,
) -> Result<()> {
    match fs::metadata(path) {
        Ok(metadata) => check_file_len(metadata.len(), limit)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    match serde_json::from_slice::<Header>(&bytes) {
        Ok(header) if is_newer(&bytes, &header) => Err(Error::FileIsNewer {
            version: header.required_version(),
        }),
        _ => Ok(()),
    }
}

fn is_readable_without_loss(bytes: &[u8], header: &Header) -> bool {
    header.required_version() <= READER_VERSION
        && std::str::from_utf8(bytes).is_ok_and(|text| tree_cost::check_blob_trees(text).is_ok())
        && serde_json::from_slice::<FileV1>(bytes).is_ok()
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor};

    use super::*;

    #[test]
    fn reader_six_rejects_a_project_that_changes_the_edge_fades() {
        let source = include_str!("../tests/golden/v7_edge_fades.purloom");
        assert!(load_from_str(source).is_ok());
        assert!(matches!(
            load_with_reader(source, 6),
            Err(Error::UnsupportedVersion { version: 7 })
        ));
    }

    fn is_file_size<T: std::fmt::Debug>(result: Result<T>) -> bool {
        matches!(
            result,
            Err(Error::InvariantViolation(InvariantViolation::FileSize))
        )
    }

    struct Unreadable;

    impl Read for Unreadable {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("a file over the limit must not be read");
        }
    }

    #[test]
    fn a_file_written_for_reader_two_is_version_two_and_loads_back() {
        let project = Project::new();
        let text = serialize(&project, 2);
        assert!(text.contains("\"version\": 2,\n  \"min_reader\": 2,\n"));
        assert_eq!(load_from_str(&text).unwrap(), project);
    }

    #[test]
    fn the_file_limit_admits_exactly_the_limit() {
        for len in [0, MAX_PROJECT_FILE_BYTES] {
            assert!(check_file_len(len, MAX_PROJECT_FILE_BYTES).is_ok());
        }
        for len in [MAX_PROJECT_FILE_BYTES + 1, u64::MAX] {
            assert!(is_file_size(check_file_len(len, MAX_PROJECT_FILE_BYTES)));
        }
    }

    #[test]
    fn a_declared_length_over_the_limit_is_refused_before_a_byte_is_read() {
        assert!(is_file_size(read_bounded(Unreadable, 11, 10)));
    }

    #[test]
    fn a_stream_longer_than_declared_is_cut_one_byte_past_the_limit_and_refused() {
        let at_limit = read_bounded(Cursor::new(b"0123456789"), 0, 10).unwrap();
        assert_eq!(at_limit, "0123456789");
        let mut longer = Cursor::new(vec![b'a'; 1_000]);
        assert!(is_file_size(read_bounded(&mut longer, 0, 10)));
        assert_eq!(longer.position(), 11);
    }

    #[test]
    fn save_atomic_refuses_invalid_project_before_writing_to_disk() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "purloom-presave-validate-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("project.purloom");

        let valid = Project::new();
        save_atomic(&valid, &path).unwrap();
        let original_bytes = fs::read_to_string(&path).unwrap();

        let mut invalid = Project::new();
        invalid.add_track("Main").unwrap();
        invalid.next_id = 1; // violates IdNotBelowNextId

        let err = save_atomic(&invalid, &path).unwrap_err();
        assert!(matches!(err, Error::IdNotBelowNextId { .. }));
        assert_eq!(fs::read_to_string(&path).unwrap(), original_bytes);

        let fresh_path = dir.join("never-created.purloom");
        let err = save_atomic_overwriting_newer(&invalid, &fresh_path).unwrap_err();
        assert!(matches!(err, Error::IdNotBelowNextId { .. }));
        assert!(!fresh_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
