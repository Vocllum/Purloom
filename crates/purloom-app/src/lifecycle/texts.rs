use std::io::ErrorKind;
use std::path::Path;

use purloom_audio_io::{Error as AudioError, MAX_CHANNELS, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};
use purloom_core::{AssetId, AssetStatus, Error as CoreError, Project};

const NAME_LIMIT: usize = 80;
const REASON_LIMIT: usize = 200;
const FOLDER_MISSING: &str = "the project folder is missing";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetNotice {
    pub id: AssetId,
    pub status: AssetStatus,
}

pub(super) fn is_hostile(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{61C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

pub(super) fn cleaned(text: &str) -> String {
    text.chars()
        .map(|character| {
            if is_hostile(character) {
                '\u{FFFD}'
            } else {
                character
            }
        })
        .collect()
}

pub(super) fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut shortened: String = text.chars().take(limit.saturating_sub(1)).collect();
    shortened.push('\u{2026}');
    shortened
}

pub(super) fn file_label(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    cut(&cleaned(&name.to_string_lossy()), NAME_LIMIT)
}

pub(super) fn short(text: &str) -> String {
    cut(&cleaned(text), REASON_LIMIT)
}

pub fn import_error_text(source: &Path, error: &AudioError) -> String {
    format!("{}: {}", file_label(source), import_reason(error))
}

pub fn not_a_file_text(path: &Path) -> String {
    format!("{}: not a file", file_label(path))
}

pub(super) fn folder_missing_text(source: &Path) -> String {
    format!("{}: {FOLDER_MISSING}", file_label(source))
}

pub fn open_error_text(folder: &Path, error: &CoreError) -> String {
    let reason = project_reason(error, "the project file is missing");
    format!("cannot open \"{}\": {reason}", file_label(folder))
}

pub fn save_error_text(folder: &Path, error: &CoreError) -> String {
    let reason = project_reason(error, FOLDER_MISSING);
    format!("cannot save \"{}\": {reason}", file_label(folder))
}

pub fn asset_notice_text(project: &Project, id: AssetId, status: &AssetStatus) -> String {
    let name = project.assets().get(&id).map_or_else(
        || format!("asset #{}", id.0),
        |asset| cut(&cleaned(&asset.rel_path), NAME_LIMIT),
    );
    let reason = match status {
        AssetStatus::Ok => "the audio file is intact".to_owned(),
        AssetStatus::Missing => "the audio file is missing".to_owned(),
        AssetStatus::HashMismatch => "the audio file has changed since it was imported".to_owned(),
        AssetStatus::Unreadable(why) => {
            format!("the audio file cannot be read ({})", short(why))
        }
    };
    format!("{name}: {reason}")
}

fn import_reason(error: &AudioError) -> String {
    match error {
        AudioError::Io(error) | AudioError::Project(CoreError::Io(error)) => {
            format!("cannot be imported ({})", short(&error.to_string()))
        }
        AudioError::Malformed("header ends early") => {
            "not a WAV file: the header ends early (the file is empty or cut off)".to_owned()
        }
        AudioError::Malformed("missing RIFF signature") => {
            "not a WAV file (no RIFF signature)".to_owned()
        }
        AudioError::Malformed("RIFF form is not WAVE") => {
            "not a WAV file (a RIFF file of another kind)".to_owned()
        }
        AudioError::Malformed(why) => format!("damaged WAV file ({})", short(why)),
        AudioError::UnsupportedFormat {
            format_tag,
            bits_per_sample,
        } => format!(
            "unsupported encoding (format tag {format_tag:#06x}, {bits_per_sample} bits per sample); use 16, 24 or 32 bit PCM or 32 bit float"
        ),
        AudioError::UnsupportedSampleRate { sample_rate } => format!(
            "unsupported sample rate {sample_rate} Hz ({MIN_SAMPLE_RATE} to {MAX_SAMPLE_RATE} Hz are supported)"
        ),
        AudioError::UnsupportedChannelCount { channels } => {
            format!("unsupported channel count {channels} (1 to {MAX_CHANNELS} are supported)")
        }
        AudioError::Truncated => "the audio data ends early; the file is cut off".to_owned(),
        AudioError::Project(error) => {
            format!("cannot be added to the project ({})", core_reason(error))
        }
        other => format!("cannot be imported ({})", short(&other.to_string())),
    }
}

fn project_reason(error: &CoreError, missing: &str) -> String {
    match error {
        CoreError::Io(error) if error.kind() == ErrorKind::NotFound => short(missing),
        CoreError::Io(error) => short(&format!(
            "the project file cannot be read or written ({error})"
        )),
        other => core_reason(other),
    }
}

fn core_reason(error: &CoreError) -> String {
    let reason = match error {
        CoreError::InvalidFormat { found } => {
            format!("not a Purloom project (format \"{}\")", short(found))
        }
        CoreError::UnsupportedVersion { version } => {
            format!("the project needs format version {version}, which this Purloom cannot read")
        }
        CoreError::FileIsNewer { version } => format!(
            "the project file has newer format version {version}; saving would discard data"
        ),
        CoreError::Migration { from, reason } => {
            format!("cannot upgrade the project from format version {from} ({reason})")
        }
        CoreError::DuplicateId { id } => {
            format!("the project file is damaged (id {id} is used twice)")
        }
        CoreError::IdNotBelowNextId { id, next_id } => {
            format!("the project file is damaged (id {id} is not below next_id {next_id})")
        }
        CoreError::InvalidJson(error) => {
            format!(
                "the project file is not valid JSON ({})",
                short(&error.to_string())
            )
        }
        other => other.to_string(),
    };
    short(&reason)
}
