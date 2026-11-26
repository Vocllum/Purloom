use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::de::{DeserializeOwned, IgnoredAny};

const VERSION: u64 = 1;
const LIMIT: usize = 64 * 1024;
const JSON_WHITESPACE: [char; 4] = [' ', '\t', '\r', '\n'];
const INVALID_FILE: &str = "Preferences are invalid. Using defaults.";
const NEWER_FILE: &str = "Preferences are from a newer version. Using defaults.";
const READ_FAILED: &str = "Could not read preferences. Using defaults.";
const SAVE_FAILED: &str = "Could not save preferences.";
const SAVE_INVALID_VOLUME: &str =
    "Could not save preferences. Preview volume must be between -48 and 0 dB.";
const SAVE_TOO_LARGE: &str = "Could not save preferences. The file exceeds 64 KiB.";
const BACKUP_EXISTS: &str = "Could not save preferences. Move preferences.json.bad and try again.";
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

pub fn preferences_path() -> Option<PathBuf> {
    crate::shortcut_path().map(|path| path.with_file_name("preferences.json"))
}

impl Preferences {
    pub fn load(path: impl AsRef<Path>) -> (Self, Vec<String>) {
        match read_preferences(path.as_ref()) {
            Ok(preferences) => (preferences.unwrap_or_default(), Vec::new()),
            Err(error) => (Self::default(), vec![error.notice()]),
        }
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let data = encode_preferences(self)?;
        let archive_original = match read_preferences(path) {
            Ok(_) => false,
            Err(ReadError::Invalid | ReadError::Newer) => true,
            Err(ReadError::Io) => return Err(SAVE_FAILED.to_owned()),
        };
        write_preferences(path, data.as_bytes(), archive_original).map_err(str::to_owned)
    }
}

fn decode_preferences(data: &[u8]) -> Result<Preferences, ReadError> {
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

    let mut preview_fields = take_object(&mut unknown_fields, "preview_volume")?;
    let ui_locations = take_object(&mut unknown_fields, "ui_locations")?;
    let db = take_field::<f64>(&mut preview_fields, "db")?;
    if !(-48.0..=0.0).contains(&db) {
        return Err(ReadError::Invalid);
    }
    let preview_volume = if take_field::<bool>(&mut preview_fields, "off")? {
        PreviewVolumePreference::Off
    } else {
        PreviewVolumePreference::Db(db as f32 + 0.0)
    };
    Ok(Preferences {
        preview_volume,
        preview_fields,
        ui_locations,
        unknown_fields,
    })
}

fn encode_preferences(preferences: &Preferences) -> Result<String, &'static str> {
    let (db, off) = match preferences.preview_volume {
        PreviewVolumePreference::Db(db) => (db + 0.0, "false"),
        PreviewVolumePreference::Off => (0.0, "true"),
    };
    if !(-48.0..=0.0).contains(&db) {
        return Err(SAVE_INVALID_VOLUME);
    }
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

fn read_preferences(path: &Path) -> Result<Option<Preferences>, ReadError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ReadError::Io),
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

fn write_preferences(path: &Path, data: &[u8], archive_original: bool) -> Result<(), &'static str> {
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(directory).map_err(|_| SAVE_FAILED)?;
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let (mut file, temp) = loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = directory.join(format!(
            ".purloom-preferences-{}-{serial}.tmp",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (file, temp),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(SAVE_FAILED),
        }
    };
    let written = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    let result = written.map_err(|_| SAVE_FAILED).and_then(|()| {
        if archive_original {
            return replace_with_backup(path, &temp);
        }
        fs::rename(&temp, path).map_err(|_| SAVE_FAILED)
    });
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn replace_with_backup(path: &Path, temp: &Path) -> Result<(), &'static str> {
    let mut backup = path.as_os_str().to_owned();
    backup.push(".bad");
    fs::hard_link(path, &backup).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => BACKUP_EXISTS,
        _ => BACKUP_FAILED,
    })?;
    fs::rename(temp, path).map_err(|_| {
        let _ = fs::remove_file(backup);
        SAVE_FAILED
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_default_volume_and_distinct_off_position() {
        assert_eq!(
            decode_preferences(br#"{"version":1}"#),
            Ok(Preferences::default())
        );
        let mut preferences = Preferences::default();
        for volume in [
            PreviewVolumePreference::Db(-48.0),
            PreviewVolumePreference::Off,
        ] {
            preferences.preview_volume = volume;
            let data = encode_preferences(&preferences).unwrap();
            assert_eq!(decode_preferences(data.as_bytes()), Ok(preferences.clone()));
        }
    }

    #[test]
    fn rejects_invalid_known_fields() {
        for db in ["-48.000001", "0.000001", "1e999", "NaN", "-inf", "null"] {
            let data = format!(r#"{{"version":1,"preview_volume":{{"db":{db}}}}}"#);
            assert_eq!(decode_preferences(data.as_bytes()), Err(ReadError::Invalid));
        }
        for input in [
            br#"{"version":1,"version":1}"#.as_slice(),
            br#"{"version":1,"ui_locations":[]}"#,
            br#"{"version":1,"preview_volume":{"off":null}}"#,
            br#"{"version":1,}"#,
        ] {
            assert_eq!(decode_preferences(input), Err(ReadError::Invalid));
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
    fn preserves_unknown_json_values_without_rounding() {
        let unknown = r#"[1e999, 123456789123456789123456789, {"label": "\u0061"}]"#;
        let input = format!(r#"{{"version":1,"unknown":{unknown}}}"#);
        let mut preferences = decode_preferences(input.as_bytes()).unwrap();
        preferences.preview_volume = PreviewVolumePreference::Db(-12.0);
        let encoded = encode_preferences(&preferences).unwrap();
        assert!(encoded.contains(&format!(r#""unknown":{unknown}"#)));
        assert_eq!(decode_preferences(encoded.as_bytes()), Ok(preferences));
    }
}
