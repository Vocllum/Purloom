use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::de::{DeserializeOwned, IgnoredAny};

const VERSION: u64 = 1;
const LIMIT: usize = 64 * 1024;
const BACKUP_LIMIT: usize = 10;
const JSON_WHITESPACE: [char; 4] = [' ', '\t', '\r', '\n'];
const INVALID_FILE: &str = "Preferences are invalid. Using defaults.";
const NEWER_FILE: &str = "Preferences are from a newer version. Using defaults.";
const READ_FAILED: &str = "Could not read preferences. Using defaults.";
const VOLUME_FALLBACK: &str = "Preview volume setting is invalid. Using the default.";
const TOP_BAR_INVALID: &str = "The top bar setting is not a list of command names.";
const PIANO_TOOLBAR_INVALID: &str = "The piano roll tools setting is not a list of command names.";
const SAVE_FAILED: &str =
    "Could not save preferences. Check that the folder with your shortcuts file can be written to.";
const SAVE_CHANGED: &str = "Preferences changed on disk, not saved.";
const SAVE_INVALID_VOLUME: &str =
    "Could not save preferences. Preview volume must be between -48 and 0 dB.";
const SAVE_TOO_LARGE: &str = "Could not save preferences. The file exceeds 64 KiB.";
const BACKUP_FULL: &str = "Could not save preferences. There are too many old backup copies (preferences.json.bad) in the preferences folder. Delete some of them.";
const BACKUP_FAILED: &str = "Could not save preferences. Could not back up the original file.";

type JsonFields = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadError {
    Invalid,
    Newer,
    Io,
}

impl ReadError {
    fn notice(self) -> String {
        match self {
            Self::Invalid => INVALID_FILE,
            Self::Newer => NEWER_FILE,
            Self::Io => READ_FAILED,
        }
        .to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PreviewVolumePreference {
    Db(f32),
    Off,
}

impl Default for PreviewVolumePreference {
    fn default() -> Self {
        Self::Db(0.0)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preferences {
    pub preview_volume: PreviewVolumePreference,
    preview_fields: JsonFields,
    ui_locations: JsonFields,
    unknown_fields: JsonFields,
}

struct Decoded {
    preferences: Preferences,
    volume_fallback: bool,
}

impl Decoded {
    fn into_loaded(self) -> (Preferences, Vec<String>) {
        let notices = if self.volume_fallback {
            vec![VOLUME_FALLBACK.to_owned()]
        } else {
            Vec::new()
        };
        (self.preferences, notices)
    }
}

pub fn preferences_path() -> Option<PathBuf> {
    crate::shortcut_path().map(|path| path.with_file_name("preferences.json"))
}

impl Preferences {
    pub fn load(path: impl AsRef<Path>) -> (Self, Vec<String>) {
        let path = path.as_ref();
        let loaded = path_metadata(path)
            .map_err(|_| ReadError::Io)
            .and_then(|metadata| read_preferences(path, metadata.as_ref()));
        match loaded {
            Ok(decoded) => {
                decoded.map_or_else(|| (Self::default(), Vec::new()), Decoded::into_loaded)
            }
            Err(error) => (Self::default(), vec![error.notice()]),
        }
    }

    pub fn notes_tools_hidden(&self) -> Result<Vec<String>, String> {
        read_ids(&self.ui_locations, "piano_toolbar", "hidden")
            .map(Option::unwrap_or_default)
            .map_err(|_| PIANO_TOOLBAR_INVALID.to_owned())
    }

    pub fn set_notes_tools_hidden(&mut self, ids: &[String]) {
        write_ids(
            &mut self.ui_locations,
            "piano_toolbar",
            "hidden",
            Some(ids).filter(|ids| !ids.is_empty()),
        );
    }

    pub fn top_bar_pins(&self) -> Result<Option<Vec<String>>, String> {
        read_ids(&self.ui_locations, "top_bar", "pinned")
            .map(|ids| ids.map(first_occurrences))
            .map_err(|_| TOP_BAR_INVALID.to_owned())
    }

    pub fn set_top_bar_pins(&mut self, ids: Option<&[String]>) {
        write_ids(&mut self.ui_locations, "top_bar", "pinned", ids);
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let data = encode_preferences(self)?;
        let original = path_metadata(path).map_err(|_| SAVE_FAILED)?;
        let archive_original = match read_preferences(path, original.as_ref()) {
            Ok(_) => false,
            Err(ReadError::Invalid | ReadError::Newer) => true,
            Err(ReadError::Io) => return Err(SAVE_FAILED.to_owned()),
        };
        write_preferences(path, data.as_bytes(), original.as_ref(), archive_original)
            .map_err(str::to_owned)
    }
}

fn decode_preferences(data: &[u8]) -> Result<Decoded, ReadError> {
    if data.len() > LIMIT {
        return Err(ReadError::Invalid);
    }
    let input = std::str::from_utf8(data).map_err(|_| ReadError::Invalid)?;
    let mut unknown_fields = parse_object(input)?;
    let version = unknown_fields.remove("version").ok_or(ReadError::Invalid)?;
    match serde_json::from_str::<u64>(&version).map_err(|_| ReadError::Invalid)? {
        VERSION => {}
        version if version > VERSION => return Err(ReadError::Newer),
        _ => return Err(ReadError::Invalid),
    }

    let ui_locations = take_object(&mut unknown_fields, "ui_locations")?;
    let (preview_volume, preview_fields, volume_fallback) = take_volume(&mut unknown_fields);
    Ok(Decoded {
        preferences: Preferences {
            preview_volume,
            preview_fields,
            ui_locations,
            unknown_fields,
        },
        volume_fallback,
    })
}

fn read_ids(
    locations: &JsonFields,
    member: &str,
    key: &str,
) -> Result<Option<Vec<String>>, ReadError> {
    let Some(raw) = locations.get(member) else {
        return Ok(None);
    };
    parse_object(raw)?
        .get(key)
        .map(|ids| serde_json::from_str(ids).map_err(|_| ReadError::Invalid))
        .transpose()
}

fn write_ids(
    locations: &mut JsonFields,
    member: &str,
    key: &str,
    ids: Option<&[String]>,
) -> Option<()> {
    let mut fields = locations
        .get(member)
        .and_then(|raw| parse_object(raw).ok())
        .unwrap_or_default();
    match ids {
        Some(ids) => {
            fields.insert(key.to_owned(), serde_json::to_string(ids).ok()?);
        }
        None => {
            fields.remove(key);
        }
    }
    if fields.is_empty() {
        locations.remove(member);
    } else {
        locations.insert(member.to_owned(), encode_object(&[], &fields).ok()?);
    }
    Some(())
}

fn first_occurrences(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn take_volume(fields: &mut JsonFields) -> (PreviewVolumePreference, JsonFields, bool) {
    let Some(raw) = fields.remove("preview_volume") else {
        return (PreviewVolumePreference::default(), JsonFields::new(), false);
    };
    let Ok(mut members) = parse_object(&raw) else {
        return (PreviewVolumePreference::default(), JsonFields::new(), true);
    };
    let db = take_field::<f64>(&mut members, "db")
        .ok()
        .and_then(clamped_preview_db);
    let off = take_field::<bool>(&mut members, "off").ok();
    match (db, off) {
        (Some(_), Some(true)) => (PreviewVolumePreference::Off, members, false),
        (Some(db), Some(false)) => (PreviewVolumePreference::Db(db), members, false),
        _ => (PreviewVolumePreference::default(), members, true),
    }
}

fn clamped_preview_db(db: f64) -> Option<f32> {
    const TOLERANCE: f64 = 1e-6;
    (-48.0 - TOLERANCE..=TOLERANCE)
        .contains(&db)
        .then(|| db.clamp(-48.0, 0.0) as f32 + 0.0)
}

fn encode_preferences(preferences: &Preferences) -> Result<String, &'static str> {
    let (db, off) = match preferences.preview_volume {
        PreviewVolumePreference::Db(db) => (
            clamped_preview_db(f64::from(db)).ok_or(SAVE_INVALID_VOLUME)?,
            "false",
        ),
        PreviewVolumePreference::Off => (0.0, "true"),
    };
    let db = serde_json::to_string(&db).map_err(|_| SAVE_FAILED)?;
    let preview = encode_object(&[("db", &db), ("off", off)], &preferences.preview_fields)?;
    let locations = encode_object(&[], &preferences.ui_locations)?;
    let version = VERSION.to_string();
    let data = encode_object(
        &[
            ("version", &version),
            ("preview_volume", &preview),
            ("ui_locations", &locations),
        ],
        &preferences.unknown_fields,
    )?;
    if data.len() > LIMIT {
        return Err(SAVE_TOO_LARGE);
    }
    Ok(data)
}

fn take_object(fields: &mut JsonFields, key: &str) -> Result<JsonFields, ReadError> {
    fields
        .remove(key)
        .map_or_else(|| Ok(JsonFields::new()), |value| parse_object(&value))
}

fn take_field<T: DeserializeOwned + Default>(
    fields: &mut JsonFields,
    key: &str,
) -> Result<T, ReadError> {
    fields.remove(key).map_or_else(
        || Ok(T::default()),
        |value| serde_json::from_str(&value).map_err(|_| ReadError::Invalid),
    )
}

fn parse_object(input: &str) -> Result<JsonFields, ReadError> {
    let mut rest = input
        .trim_matches(JSON_WHITESPACE)
        .strip_prefix('{')
        .and_then(|input| input.strip_suffix('}'))
        .ok_or(ReadError::Invalid)?
        .trim_start_matches(JSON_WHITESPACE);
    let mut fields = JsonFields::new();
    if rest.is_empty() {
        return Ok(fields);
    }
    loop {
        let (key, after_key) = parse_prefix::<String>(rest)?;
        let value = after_key
            .trim_start_matches(JSON_WHITESPACE)
            .strip_prefix(':')
            .ok_or(ReadError::Invalid)?
            .trim_start_matches(JSON_WHITESPACE);
        let (_, after_value) = parse_prefix::<IgnoredAny>(value)?;
        let raw_value = &value[..value.len() - after_value.len()];
        if fields.insert(key, raw_value.to_owned()).is_some() {
            return Err(ReadError::Invalid);
        }
        rest = after_value.trim_start_matches(JSON_WHITESPACE);
        if rest.is_empty() {
            return Ok(fields);
        }
        rest = rest.strip_prefix(',').ok_or(ReadError::Invalid)?;
    }
}

fn parse_prefix<T: DeserializeOwned>(input: &str) -> Result<(T, &str), ReadError> {
    let mut stream = serde_json::Deserializer::from_str(input).into_iter::<T>();
    let value = stream
        .next()
        .ok_or(ReadError::Invalid)?
        .map_err(|_| ReadError::Invalid)?;
    Ok((value, &input[stream.byte_offset()..]))
}

fn encode_object(known: &[(&str, &str)], unknown: &JsonFields) -> Result<String, &'static str> {
    let mut data = String::from("{");
    for (key, value) in known.iter().copied().chain(
        unknown
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    ) {
        if data.len() > 1 {
            data.push(',');
        }
        data.push_str(&serde_json::to_string(key).map_err(|_| SAVE_FAILED)?);
        data.push(':');
        data.push_str(value);
    }
    data.push('}');
    Ok(data)
}

fn path_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_preferences(
    path: &Path,
    metadata: Option<&Metadata>,
) -> Result<Option<Decoded>, ReadError> {
    let Some(metadata) = metadata else {
        return Ok(None);
    };
    if !metadata.is_file() {
        return Err(ReadError::Io);
    }
    if metadata.len() > LIMIT as u64 {
        return Err(ReadError::Invalid);
    }
    let mut data = Vec::new();
    File::open(path)
        .map_err(|_| ReadError::Io)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| ReadError::Io)?;
    decode_preferences(&data).map(Some)
}

fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)
}

fn temporary_file(directory: &Path) -> io::Result<(File, PathBuf)> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = directory.join(format!(
            ".purloom-preferences-{}-{serial}.tmp",
            std::process::id()
        ));
        match create_private_file(&temp) {
            Ok(file) => return Ok((file, temp)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

fn ensure_unchanged(path: &Path, original: Option<&Metadata>) -> Result<(), &'static str> {
    let current = path_metadata(path).map_err(|_| SAVE_FAILED)?;
    match (original, current) {
        (None, None) => Ok(()),
        (Some(original), Some(current)) if current.is_file() => {
            #[cfg(unix)]
            if (original.dev(), original.ino(), original.mode())
                != (current.dev(), current.ino(), current.mode())
            {
                return Err(SAVE_CHANGED);
            }
            if original.len() != current.len()
                || original.modified().map_err(|_| SAVE_FAILED)?
                    != current.modified().map_err(|_| SAVE_FAILED)?
            {
                return Err(SAVE_CHANGED);
            }
            Ok(())
        }
        _ => Err(SAVE_CHANGED),
    }
}

fn write_preferences(
    path: &Path,
    data: &[u8],
    original: Option<&Metadata>,
    archive_original: bool,
) -> Result<(), &'static str> {
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(directory).map_err(|_| SAVE_FAILED)?;
    let (mut file, temp) = temporary_file(directory).map_err(|_| SAVE_FAILED)?;
    let result = (|| {
        file.write_all(data).map_err(|_| SAVE_FAILED)?;
        #[cfg(unix)]
        if let Some(original) = original {
            file.set_permissions(original.permissions())
                .map_err(|_| SAVE_FAILED)?;
        }
        file.sync_all().map_err(|_| SAVE_FAILED)?;
        drop(file);
        if let Some(original) = original.filter(|_| archive_original) {
            backup_preferences(path, directory, original)?;
        }
        ensure_unchanged(path, original)?;
        fs::rename(&temp, path).map_err(|_| SAVE_FAILED)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn backup_path(path: &Path, slot: usize) -> PathBuf {
    let mut backup = path.as_os_str().to_owned();
    backup.push(".bad");
    if slot > 0 {
        backup.push(format!(".{slot}"));
    }
    PathBuf::from(backup)
}

fn backup_preferences(
    path: &Path,
    directory: &Path,
    original: &Metadata,
) -> Result<(), &'static str> {
    ensure_unchanged(path, Some(original))?;
    for slot in 0..BACKUP_LIMIT {
        let backup = backup_path(path, slot);
        if path_metadata(&backup).map_err(|_| BACKUP_FAILED)?.is_none()
            && copy_backup(path, directory, &backup, original)?
        {
            return Ok(());
        }
        if backup_matches(path, &backup, original.len()).unwrap_or(false) {
            return Ok(());
        }
    }
    Err(BACKUP_FULL)
}

fn backup_matches(path: &Path, backup: &Path, len: u64) -> io::Result<bool> {
    if !path_metadata(backup)?.is_some_and(|metadata| metadata.is_file() && metadata.len() == len) {
        return Ok(false);
    }
    let mut original = File::open(path)?;
    let mut previous = File::open(backup)?;
    let (mut left, mut right) = ([0; 8192], [0; 8192]);
    let mut remaining = len;
    while remaining > 0 {
        let chunk = remaining.min(left.len() as u64) as usize;
        original.read_exact(&mut left[..chunk])?;
        previous.read_exact(&mut right[..chunk])?;
        if left[..chunk] != right[..chunk] {
            return Ok(false);
        }
        remaining -= chunk as u64;
    }
    Ok(true)
}

fn copy_backup(
    path: &Path,
    directory: &Path,
    backup: &Path,
    original: &Metadata,
) -> Result<bool, &'static str> {
    let (file, temp) = temporary_file(directory).map_err(|_| BACKUP_FAILED)?;
    let result = (|| {
        fs::copy(path, &temp).map_err(|_| BACKUP_FAILED)?;
        file.sync_all().map_err(|_| BACKUP_FAILED)?;
        drop(file);
        ensure_unchanged(path, Some(original))?;
        match create_private_file(backup) {
            Ok(reservation) => drop(reservation),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
            Err(_) => return Err(BACKUP_FAILED),
        }
        fs::rename(&temp, backup).map_err(|_| {
            let _ = fs::remove_file(backup);
            BACKUP_FAILED
        })?;
        Ok(true)
    })();
    if result != Ok(true) {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(data: &[u8]) -> Result<Preferences, ReadError> {
        decode_preferences(data).map(|decoded| decoded.preferences)
    }

    #[test]
    fn decodes_default_volume_and_distinct_off_position() {
        assert_eq!(decoded(br#"{"version":1}"#), Ok(Preferences::default()));
        let mut preferences = Preferences::default();
        for volume in [
            PreviewVolumePreference::Db(-48.0),
            PreviewVolumePreference::Off,
        ] {
            preferences.preview_volume = volume;
            let data = encode_preferences(&preferences).unwrap();
            assert_eq!(decoded(data.as_bytes()), Ok(preferences.clone()));
        }
    }

    #[test]
    fn rejects_invalid_known_fields() {
        for db in ["NaN", "-inf"] {
            let data = format!(r#"{{"version":1,"preview_volume":{{"db":{db}}}}}"#);
            assert_eq!(decoded(data.as_bytes()), Err(ReadError::Invalid));
        }
        for input in [
            br#"{"version":1,"version":1}"#.as_slice(),
            br#"{"version":1,"ui_locations":[]}"#,
            br#"{"version":1,}"#,
        ] {
            assert_eq!(decoded(input), Err(ReadError::Invalid));
        }
        for db in [-49.0, 1.0, f32::NEG_INFINITY, f32::INFINITY, f32::NAN] {
            let preferences = Preferences {
                preview_volume: PreviewVolumePreference::Db(db),
                ..Preferences::default()
            };
            assert_eq!(encode_preferences(&preferences), Err(SAVE_INVALID_VOLUME));
        }
    }

    #[test]
    fn a_bad_volume_member_falls_back_alone() {
        for volume in [
            r#"{"db":-48.0000011}"#,
            r#"{"db":0.0000011}"#,
            r#"{"db":1e999}"#,
            r#"{"db":null}"#,
            r#"{"off":null}"#,
            r#"[-12.0]"#,
        ] {
            let data = format!(r#"{{"version":1,"preview_volume":{volume},"extra":1}}"#);
            let decoded = decode_preferences(data.as_bytes()).unwrap();
            assert!(decoded.volume_fallback, "{volume}");
            assert_eq!(
                decoded.preferences.preview_volume,
                PreviewVolumePreference::Db(0.0)
            );
            assert!(decoded.preferences.unknown_fields.contains_key("extra"));
        }
    }

    #[test]
    fn clamps_db_values_within_one_micro_decibel_of_the_range() {
        for (db, expected) in [
            ("-48.000000000000001", -48.0),
            ("-48.000001", -48.0),
            ("0.000001", 0.0),
        ] {
            let data = format!(r#"{{"version":1,"preview_volume":{{"db":{db}}}}}"#);
            assert_eq!(
                decoded(data.as_bytes()).unwrap().preview_volume,
                PreviewVolumePreference::Db(expected)
            );
        }
        let near_zero = Preferences {
            preview_volume: PreviewVolumePreference::Db(0.0000005),
            ..Preferences::default()
        };
        let encoded = encode_preferences(&near_zero).unwrap();
        assert_eq!(decoded(encoded.as_bytes()), Ok(Preferences::default()));
    }

    #[test]
    fn save_aborts_if_a_newer_file_is_published_after_its_initial_read() {
        struct TestDirectory(PathBuf);

        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "purloom-preferences-concurrent-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&directory).unwrap();
        let directory = TestDirectory(directory);
        let path = directory.0.join("preferences.json");
        let replacement = directory.0.join("replacement.json");
        let newer = br#"{"version":2,"ui_locations":{"top_bar":["save"]}}"#;
        let older = br#"{"version":1}"#;
        let data = encode_preferences(&Preferences::default()).unwrap();

        for initial in [None, Some(older.as_slice())] {
            if let Some(bytes) = initial {
                fs::write(&path, bytes).unwrap();
            }
            let original = path_metadata(&path).unwrap();
            assert!(read_preferences(&path, original.as_ref()).is_ok());

            fs::write(&replacement, newer).unwrap();
            fs::rename(&replacement, &path).unwrap();
            assert_eq!(
                write_preferences(&path, data.as_bytes(), original.as_ref(), false),
                Err(SAVE_CHANGED)
            );
            assert_eq!(fs::read(&path).unwrap(), newer.as_slice());
            assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
            fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn preserves_unknown_json_values_without_rounding() {
        let unknown = r#"[1e999, 123456789123456789123456789, {"label": "\u0061"}]"#;
        let input = format!(r#"{{"version":1,"unknown":{unknown}}}"#);
        let mut preferences = decoded(input.as_bytes()).unwrap();
        preferences.preview_volume = PreviewVolumePreference::Db(-12.0);
        let encoded = encode_preferences(&preferences).unwrap();
        assert!(encoded.contains(&format!(r#""unknown":{unknown}"#)));
        assert_eq!(decoded(encoded.as_bytes()), Ok(preferences));
    }
}
