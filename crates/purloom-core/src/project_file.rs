use std::cmp::Ordering;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::dto::{prune_unknown_fields, FileV1};
use crate::migrate::{migrate, CURRENT_VERSION};
use crate::{Error, Project, Result};

const FORMAT: &str = "purloom-project";

#[path = "atomic_save.rs"]
mod atomic_save;

#[derive(Deserialize)]
struct Header {
    format: String,
    version: u64,
    #[serde(default)]
    min_reader: Option<u64>,
}

impl Header {
    fn required_version(&self) -> u64 {
        self.version.max(self.min_reader.unwrap_or(0))
    }
}

/// Serializes project file v1 with a trailing newline.
pub fn save_to_string(project: &Project) -> String {
    let file = FileV1::from_project(project, FORMAT, CURRENT_VERSION);
    let mut serialized = serde_json::to_string_pretty(&file)
        .expect("project file fields have infallible JSON serialization");
    serialized.push('\n');
    serialized
}

pub(crate) fn load_from_str(source: &str) -> Result<Project> {
    let header: Header = serde_json::from_str(source)?;
    if header.format != FORMAT {
        return Err(Error::InvalidFormat {
            found: header.format,
        });
    }
    if header
        .min_reader
        .is_some_and(|min_reader| min_reader > CURRENT_VERSION)
    {
        return Err(Error::UnsupportedVersion {
            version: header.required_version(),
        });
    }
    let file: FileV1 = match header.version.cmp(&CURRENT_VERSION) {
        Ordering::Less => {
            let value = migrate(serde_json::from_str::<Value>(source)?, header.version)?;
            serde_json::from_value(value)?
        }
        Ordering::Equal => serde_json::from_str(source)?,
        Ordering::Greater => {
            let mut value: Value = serde_json::from_str(source)?;
            prune_unknown_fields(&mut value);
            serde_json::from_value(value)?
        }
    };
    file.into_project()
}

/// Saves through a synced temporary file, backing up an existing target; refuses to replace a newer file.
pub fn save_atomic(project: &Project, path: impl AsRef<Path>) -> Result<()> {
    refuse_newer_target(path.as_ref())?;
    atomic_save::save_atomic(project, path.as_ref())
}

pub fn save_atomic_overwriting_newer(project: &Project, path: impl AsRef<Path>) -> Result<()> {
    atomic_save::save_atomic(project, path.as_ref())
}

fn refuse_newer_target(path: &Path) -> Result<()> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    match serde_json::from_slice::<Header>(&bytes) {
        Ok(header) if header.format == FORMAT && header.required_version() > CURRENT_VERSION => {
            Err(Error::FileIsNewer {
                version: header.required_version(),
            })
        }
        _ => Ok(()),
    }
}
