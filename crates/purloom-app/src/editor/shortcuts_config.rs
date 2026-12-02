use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use super::registry::{
    is_valid_extension_action_id, validate_trigger_list_unique, ActionId, ActionRegistry,
    ActionScope, ActionTrigger, RegistryError,
};

const VERSION: u32 = 1;
const LIMIT: usize = 64 * 1024;

#[derive(Debug)]
pub enum ShortcutConfigError {
    InvalidFile(String),
    Io(io::Error),
    Registry(RegistryError),
}

impl fmt::Display for ShortcutConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFile(reason) => f.write_str(reason),
            Self::Io(error) => error.fmt(f),
            Self::Registry(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ShortcutConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Registry(error) => Some(error),
            Self::InvalidFile(_) => None,
        }
    }
}

impl From<io::Error> for ShortcutConfigError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<RegistryError> for ShortcutConfigError {
    fn from(error: RegistryError) -> Self {
        Self::Registry(error)
    }
}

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

impl ActionRegistry {
    pub fn load_shortcuts(path: impl AsRef<Path>) -> Result<Self, ShortcutConfigError> {
        let mut registry = Self::builtins();
        registry.load_shortcuts_into(path)?;
        Ok(registry)
    }

    pub fn load_shortcuts_into(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<(), ShortcutConfigError> {
        let path = path.as_ref();
        let metadata = match fs::metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.reset_all_user_triggers();
                return Ok(());
            }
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
            .map_err(|error| ShortcutConfigError::InvalidFile(error.to_string()))?;
        if config.version != VERSION {
            return Err(ShortcutConfigError::InvalidFile(format!(
                "Unsupported shortcut file version {}",
                config.version
            )));
        }
        let mut overrides = Vec::with_capacity(config.bindings.len());
        let mut deferred_ext = BTreeMap::new();
        for Assignment { command, keys } in config.bindings {
            if let Some(desc) = self.get_str(&command) {
                let id = desc.id.clone();
                let parsed = parse_trigger_keys(&command, &keys)?;
                overrides.push((id, parsed));
            } else if is_valid_extension_action_id(&command) {
                let id = ActionId::owned(command.clone());
                if deferred_ext.contains_key(&id) {
                    return Err(RegistryError::DuplicateAction(id).into());
                }
                let parsed = parse_trigger_keys(&command, &keys)?;
                validate_trigger_list_unique(ActionScope::Global, &id, &parsed)?;
                deferred_ext.insert(id, parsed);
            } else {
                return Err(ShortcutConfigError::InvalidFile(format!(
                    "Unknown shortcut command {command:?}"
                )));
            }
        }
        self.apply_shortcut_overrides(overrides)?;
        self.set_deferred_extension_overrides(deferred_ext);
        Ok(())
    }

    pub fn save_shortcuts(&self, path: impl AsRef<Path>) -> Result<(), ShortcutConfigError> {
        let mut bindings: Vec<Assignment> = self
            .explicit_override_ids()
            .map(|id| {
                let triggers = self.effective_triggers(id);
                Assignment {
                    command: id.as_str().to_owned(),
                    keys: triggers.iter().map(ToString::to_string).collect(),
                }
            })
            .collect();
        for (id, triggers) in self.deferred_extension_overrides() {
            bindings.push(Assignment {
                command: id.as_str().to_owned(),
                keys: triggers.iter().map(ToString::to_string).collect(),
            });
        }
        let config = Config {
            version: VERSION,
            bindings,
        };
        let data = serde_json::to_vec_pretty(&config)
            .map_err(|error| ShortcutConfigError::InvalidFile(error.to_string()))?;
        if data.len() > LIMIT {
            return Err(invalid_size());
        }
        write_file(path.as_ref(), &data)?;
        Ok(())
    }
}

fn parse_trigger_keys(
    command: &str,
    keys: &[String],
) -> Result<Vec<ActionTrigger>, ShortcutConfigError> {
    keys.iter()
        .map(|key| {
            key.parse::<ActionTrigger>().map_err(|error| {
                ShortcutConfigError::InvalidFile(format!("{command} {key:?}: {error}"))
            })
        })
        .collect()
}

fn invalid_size() -> ShortcutConfigError {
    ShortcutConfigError::InvalidFile(format!(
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::editor::{ActionId, ActionKey, ActionScope};

    fn temp_shortcuts_path(tag: &str) -> PathBuf {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "purloom-shortcuts-test-{tag}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir.join("shortcuts.json")
    }

    #[test]
    fn workbench_action_rebinds_persist_and_reload_without_dropping() {
        let path = temp_shortcuts_path("wb-rebind");
        let mut registry = ActionRegistry::builtins();
        let toggle_peek = ActionId::builtin("toggle_peek");
        let page_back = ActionId::builtin("page_back");
        registry
            .set_user_triggers(&toggle_peek, vec!["Alt+J".parse().unwrap()])
            .unwrap();
        registry
            .set_user_triggers(&page_back, vec!["Primary+B".parse().unwrap()])
            .unwrap();
        registry.save_shortcuts(&path).unwrap();

        let reloaded = ActionRegistry::load_shortcuts(&path).unwrap();
        let scopes = ActionScope::scope_chain(ActionScope::Arrangement);
        assert_eq!(
            reloaded.resolve_key(
                ActionKey::J,
                crate::legacy_domain::Modifiers {
                    alt: true,
                    ..Default::default()
                },
                &scopes,
                false,
                false,
            ),
            Some(&toggle_peek)
        );
        assert_eq!(
            reloaded.resolve_key(
                ActionKey::B,
                crate::legacy_domain::Modifiers {
                    control: true,
                    ..Default::default()
                },
                &scopes,
                false,
                false,
            ),
            Some(&page_back)
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn extension_overrides_survive_boot_load_and_apply_on_extension_registration() {
        let path = temp_shortcuts_path("ext-deferred");
        let play_stop = ActionId::builtin("play_stop");
        let ext_id = ActionId::extension("acme_meters", "reset_peaks");
        let ext_desc = crate::editor::ActionDescriptor::extension(
            "acme_meters",
            "reset_peaks",
            "Reset Peaks",
            "Meters",
            ActionScope::Mixer,
        );

        // Session 1: customize both builtin and extension action and save shortcuts.json.
        let mut reg = ActionRegistry::builtins();
        reg.register_extension_action("acme_meters", ext_desc.clone())
            .unwrap();
        reg.set_user_triggers(&play_stop, vec!["J".parse().unwrap()])
            .unwrap();
        reg.set_user_triggers(&ext_id, vec!["Alt+J".parse().unwrap()])
            .unwrap();
        reg.save_shortcuts(&path).unwrap();

        // Session 2 (boot before extensions load): load_shortcuts succeeds and keeps builtin + deferred ext override.
        let boot_reg = ActionRegistry::load_shortcuts(&path).unwrap();
        let arrange = ActionScope::scope_chain(ActionScope::Arrangement);
        assert_eq!(
            boot_reg.resolve_key(
                ActionKey::J,
                crate::legacy_domain::Modifiers::default(),
                &arrange,
                false,
                false
            ),
            Some(&play_stop)
        );

        // Saving before extension loads preserves the deferred extension override in shortcuts.json.
        boot_reg.save_shortcuts(&path).unwrap();
        let mut boot_reg = ActionRegistry::load_shortcuts(&path).unwrap();

        // Registering the extension automatically consumes and applies the deferred override.
        boot_reg
            .register_extension_action("acme_meters", ext_desc)
            .unwrap();
        let mixer = ActionScope::scope_chain(ActionScope::Mixer);
        assert_eq!(
            boot_reg.resolve_key(
                ActionKey::J,
                crate::legacy_domain::Modifiers {
                    alt: true,
                    ..Default::default()
                },
                &mixer,
                false,
                false
            ),
            Some(&ext_id)
        );
        assert_eq!(
            boot_reg.primary_shortcut_label(&ext_id, false).as_deref(),
            Some("Alt+J")
        );

        // Malformed ext.* IDs, invalid chords on ext.* IDs, and unknown non-ext commands still fail.
        for bad in [
            r#"{"version":1,"bindings":[{"command":"ext.","keys":["J"]}]}"#,
            r#"{"version":1,"bindings":[{"command":"ext.only_one","keys":["J"]}]}"#,
            r#"{"version":1,"bindings":[{"command":"ext.bad..cmd","keys":["J"]}]}"#,
            r#"{"version":1,"bindings":[{"command":"ext.acme_meters.reset_peaks","keys":["Other(123)"]}]}"#,
            r#"{"version":1,"bindings":[{"command":"unknown","keys":["J"]}]}"#,
        ] {
            fs::write(&path, bad).unwrap();
            assert!(
                matches!(
                    ActionRegistry::load_shortcuts(&path),
                    Err(ShortcutConfigError::InvalidFile(_))
                ),
                "expected InvalidFile for {bad}"
            );
        }

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
