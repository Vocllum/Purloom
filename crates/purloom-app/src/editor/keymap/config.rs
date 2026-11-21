use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use super::{Keymap, KeymapError, SHORTCUT_COMMANDS};

const VERSION: u32 = 1;
const LIMIT: usize = 64 * 1024;

fn absolute_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub fn shortcut_path() -> Option<PathBuf> {
    let (base, app) = if cfg!(windows) {
        (absolute_env("APPDATA"), "Purloom")
    } else if cfg!(target_os = "macos") {
        (
            absolute_env("HOME").map(|path| path.join("Library/Application Support")),
            "Purloom",
        )
    } else {
        let base = absolute_env("XDG_CONFIG_HOME")
            .or_else(|| absolute_env("HOME").map(|path| path.join(".config")));
        (base, "purloom")
    };
    Some(base?.join(app).join("shortcuts.json"))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u32,
    bindings: Vec<Assignment>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    command: String,
    keys: Vec<String>,
}

impl From<io::Error> for KeymapError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl Keymap {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, KeymapError> {
        let path = path.as_ref();
        let metadata = match fs::metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        if !metadata.is_file() || metadata.len() > LIMIT as u64 {
            return Err(invalid_size());
        }
        let mut data = Vec::new();
        File::open(path)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)?;
        if data.len() > LIMIT {
            return Err(invalid_size());
        }
        let config: Config = serde_json::from_slice(&data)
            .map_err(|error| KeymapError::InvalidFile(error.to_string()))?;
        if config.version != VERSION {
            return Err(KeymapError::InvalidFile(format!(
                "Unsupported shortcut file version {}",
                config.version
            )));
        }
        let mut overrides = Vec::new();
        for Assignment { command, keys } in config.bindings {
            let action = SHORTCUT_COMMANDS
                .iter()
                .find_map(|&(action, id)| (id == command).then_some(action))
                .ok_or_else(|| {
                    KeymapError::InvalidFile(format!("Unknown shortcut command {command:?}"))
                })?;
            let parsed = keys
                .iter()
                .map(|key| {
                    key.parse().map_err(|error| {
                        KeymapError::InvalidFile(format!("{command} {key:?}: {error}"))
                    })
                })
                .collect::<Result<_, _>>()?;
            overrides.push((action, parsed));
        }
        Self::new(overrides)
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), KeymapError> {
        let bindings = SHORTCUT_COMMANDS
            .iter()
            .filter_map(|&(action, id)| {
                let (_, keys) = self
                    .overrides
                    .iter()
                    .find(|(custom, _)| *custom == action)?;
                Some(Assignment {
                    command: id.to_owned(),
                    keys: keys.iter().map(ToString::to_string).collect(),
                })
            })
            .collect();
        let config = Config {
            version: VERSION,
            bindings,
        };
        let data = serde_json::to_vec_pretty(&config)
            .map_err(|error| KeymapError::InvalidFile(error.to_string()))?;
        if data.len() > LIMIT {
            return Err(invalid_size());
        }
        write_file(path.as_ref(), &data)?;
        Ok(())
    }
}

fn invalid_size() -> KeymapError {
    KeymapError::InvalidFile(format!(
        "Expected a regular shortcut file of at most {LIMIT} bytes"
    ))
}

fn write_file(path: &Path, data: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(directory)?;
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let (mut file, temp) = loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = directory.join(format!(
            ".purloom-shortcuts-{}-{serial}.tmp",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (file, temp),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
