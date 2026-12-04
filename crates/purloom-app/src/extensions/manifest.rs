use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::legacy_domain::views::ExtensionContribution;
use purloom_core::{
    hash_file, ClipId, Command, DeviceId, LoopRange, NewNote, ParamKey, Project, Tempo, TempoMap,
    Tick, TrackId, TrackMix,
};
use serde::{Deserialize, Deserializer};

use crate::editor::{ActionScope, Selection};
use crate::preferences::ExtensionTier;

pub const MANIFEST_FILENAME: &str = "purloom-extension.json";
pub const DIGEST_SIDECAR_FILENAME: &str = "purloom-extension.digest";
const MAX_MANIFEST_BYTES: u64 = 512 * 1024;
const MAX_ID_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExtensionContributionKind {
    Theme,
    FooterWidget,
    Panel,
    ContextMenu,
    Command,
    ExternalBridge,
}

impl ExtensionContributionKind {
    pub const fn to_ui(self) -> ExtensionContribution {
        match self {
            Self::Theme => ExtensionContribution::Theme,
            Self::FooterWidget => ExtensionContribution::FooterWidget,
            Self::Panel => ExtensionContribution::Panel,
            Self::ContextMenu => ExtensionContribution::ContextMenu,
            Self::Command => ExtensionContribution::Command,
            Self::ExternalBridge => ExtensionContribution::ExternalBridge,
        }
    }
}

impl<'de> Deserialize<'de> for ExtensionContributionKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        match raw.trim().to_ascii_lowercase().as_str() {
            "theme" => Ok(Self::Theme),
            "footerwidget" | "footer_widget" => Ok(Self::FooterWidget),
            "panel" => Ok(Self::Panel),
            "contextmenu" | "context_menu" => Ok(Self::ContextMenu),
            "command" => Ok(Self::Command),
            "externalbridge" | "external_bridge" => Ok(Self::ExternalBridge),
            _ => Err(serde::de::Error::custom(format!(
                "unknown extension contribution {raw:?}"
            ))),
        }
    }
}

pub fn deserialize_tier<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<ExtensionTier, D::Error> {
    let raw = String::deserialize(deserializer)?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "tier1" | "theme_data" | "themedata" | "tier1readtelemetryandtheme" => {
            Ok(ExtensionTier::ThemeData)
        }
        "tier2" | "sandboxed_ui" | "sandboxedui" | "tier2commandandpanel" => {
            Ok(ExtensionTier::SandboxedUi)
        }
        "tier3" | "trusted" | "tier3workspaceandexternalbridge" => Ok(ExtensionTier::Trusted),
        _ => Err(serde::de::Error::custom(format!(
            "unknown extension tier {raw:?}"
        ))),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExtensionCommandMode {
    #[default]
    Commit,
    Propose,
}

impl<'de> Deserialize<'de> for ExtensionCommandMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        match raw.trim().to_ascii_lowercase().as_str() {
            "commit" | "batch" => Ok(Self::Commit),
            "propose" | "proposal" => Ok(Self::Propose),
            _ => Err(serde::de::Error::custom(format!(
                "unknown command execution mode {raw:?}"
            ))),
        }
    }
}

pub fn deserialize_scope<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<ActionScope, D::Error> {
    let raw = String::deserialize(deserializer)?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "global" => Ok(ActionScope::Global),
        "arrangement" => Ok(ActionScope::Arrangement),
        "launcher" => Ok(ActionScope::Launcher),
        "mixer" => Ok(ActionScope::Mixer),
        "pianoroll" | "piano_roll" => Ok(ActionScope::PianoRoll),
        "graph" => Ok(ActionScope::Graph),
        "automation" => Ok(ActionScope::Automation),
        "audio" => Ok(ActionScope::Audio),
        _ => Err(serde::de::Error::custom(format!(
            "unsupported extension action scope {raw:?}"
        ))),
    }
}

fn default_scope() -> ActionScope {
    ActionScope::Global
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ManifestNote {
    pub start: i64,
    pub length: i64,
    pub key: u8,
    pub velocity: u8,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionRecipeStep {
    AddTrack {
        name: String,
    },
    RenameTrack {
        #[serde(default)]
        track_id: Option<u64>,
        name: String,
    },
    SetTrackMix {
        #[serde(default)]
        track_id: Option<u64>,
        #[serde(default = "default_gain")]
        gain: f32,
        #[serde(default)]
        pan: f32,
        #[serde(default)]
        mute: bool,
        #[serde(default)]
        solo: bool,
    },
    AddNoteClip {
        #[serde(default)]
        track_id: Option<u64>,
        start: i64,
        length: i64,
    },
    AddNotes {
        #[serde(default)]
        clip_id: Option<u64>,
        notes: Vec<ManifestNote>,
    },
    SetDeviceEnabled {
        device_id: u64,
        enabled: bool,
    },
    SetDeviceParam {
        device_id: u64,
        key: String,
        value: f64,
    },
    SetLoopRange {
        start: Option<i64>,
        end: Option<i64>,
    },
    SetTempoBpm {
        bpm: f64,
    },
}

fn default_gain() -> f32 {
    1.0
}

impl ExtensionRecipeStep {
    pub fn validate(&self) -> Result<(), ManifestError> {
        match self {
            Self::AddTrack { name } | Self::RenameTrack { name, .. } => {
                if name.trim().is_empty() {
                    return Err(ManifestError::InvalidField("recipe track name is empty"));
                }
            }
            Self::SetTrackMix { gain, pan, .. } => {
                if !gain.is_finite() || !pan.is_finite() {
                    return Err(ManifestError::InvalidField(
                        "recipe mix values must be finite",
                    ));
                }
            }
            Self::AddNoteClip { length, .. } => {
                if *length <= 0 {
                    return Err(ManifestError::InvalidField(
                        "recipe note clip length must be positive",
                    ));
                }
            }
            Self::AddNotes { notes, .. } => {
                if notes.is_empty() {
                    return Err(ManifestError::InvalidField("recipe notes cannot be empty"));
                }
                for n in notes {
                    if n.length <= 0 {
                        return Err(ManifestError::InvalidField(
                            "recipe note length must be positive",
                        ));
                    }
                }
            }
            Self::SetDeviceEnabled { .. } => {}
            Self::SetDeviceParam { key, value, .. } => {
                if ParamKey::new(key).is_err() || !value.is_finite() {
                    return Err(ManifestError::InvalidField(
                        "recipe device param key or value is invalid",
                    ));
                }
            }
            Self::SetLoopRange { start, end } => {
                if start.is_some() != end.is_some() {
                    return Err(ManifestError::InvalidField(
                        "recipe loop range requires both start and end or neither",
                    ));
                }
                if let (Some(s), Some(e)) = (start, end) {
                    if *s < 0 || *e <= *s {
                        return Err(ManifestError::InvalidField(
                            "recipe loop range start must be >= 0 and < end",
                        ));
                    }
                }
            }
            Self::SetTempoBpm { bpm } => {
                if !bpm.is_finite() || *bpm <= 0.0 || *bpm > 10_000.0 {
                    return Err(ManifestError::InvalidField("recipe tempo bpm is invalid"));
                }
                let milli = (bpm * 1000.0).round() as u32;
                if Tempo::from_milli_bpm(milli).is_err() {
                    return Err(ManifestError::InvalidField("recipe tempo bpm out of range"));
                }
            }
        }
        Ok(())
    }

    pub fn resolve(&self, project: &Project, selection: &Selection) -> Result<Command, String> {
        let resolve_track = |explicit: Option<u64>| -> Result<TrackId, String> {
            if let Some(id) = explicit {
                return Ok(TrackId(id));
            }
            selection
                .tracks
                .iter()
                .next()
                .copied()
                .or_else(|| project.tracks().first().map(|t| t.id))
                .ok_or_else(|| "no target track in project".to_owned())
        };
        let resolve_clip = |explicit: Option<u64>| -> Result<ClipId, String> {
            if let Some(id) = explicit {
                return Ok(ClipId(id));
            }
            selection
                .clips
                .iter()
                .copied()
                .find(|id| project.note_clip(*id).is_some())
                .or_else(|| project.note_clips().keys().next().copied())
                .ok_or_else(|| "no target note clip in project".to_owned())
        };

        match self {
            Self::AddTrack { name } => Ok(Command::AddTrack { name: name.clone() }),
            Self::RenameTrack { track_id, name } => Ok(Command::RenameTrack {
                id: resolve_track(*track_id)?,
                name: name.clone(),
            }),
            Self::SetTrackMix {
                track_id,
                gain,
                pan,
                mute,
                solo,
            } => Ok(Command::SetTrackMix {
                id: resolve_track(*track_id)?,
                mix: TrackMix {
                    gain: *gain,
                    pan: *pan,
                    mute: *mute,
                    solo: *solo,
                },
            }),
            Self::AddNoteClip {
                track_id,
                start,
                length,
            } => Ok(Command::AddNoteClip {
                track: resolve_track(*track_id)?,
                start: Tick(*start),
                length: Tick(*length),
            }),
            Self::AddNotes { clip_id, notes } => Ok(Command::AddNotes {
                clip: resolve_clip(*clip_id)?,
                notes: notes
                    .iter()
                    .map(|n| NewNote {
                        start: Tick(n.start),
                        length: Tick(n.length),
                        key: n.key,
                        velocity: n.velocity,
                    })
                    .collect(),
            }),
            Self::SetDeviceEnabled { device_id, enabled } => Ok(Command::SetDeviceEnabled {
                id: DeviceId(*device_id),
                enabled: *enabled,
            }),
            Self::SetDeviceParam {
                device_id,
                key,
                value,
            } => Ok(Command::SetDeviceParam {
                id: DeviceId(*device_id),
                key: ParamKey::new(key).map_err(|e| e.to_string())?,
                value: *value,
            }),
            Self::SetLoopRange { start, end } => {
                let range = match (start, end) {
                    (Some(s), Some(e)) => Some(LoopRange {
                        start: Tick(*s),
                        end: Tick(*e),
                    }),
                    _ => None,
                };
                Ok(Command::SetLoopRange(range))
            }
            Self::SetTempoBpm { bpm } => {
                let milli = (bpm * 1000.0).round() as u32;
                let tempo = Tempo::from_milli_bpm(milli).map_err(|e| e.to_string())?;
                Ok(Command::SetTempoMap {
                    tempo_map: TempoMap::constant(tempo),
                })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ManifestCommand {
    pub command: String,
    pub title: String,
    #[serde(default = "default_scope", deserialize_with = "deserialize_scope")]
    pub scope: ActionScope,
    pub capability: String,
    #[serde(default)]
    pub mode: ExtensionCommandMode,
    #[serde(default)]
    pub recipe: Vec<ExtensionRecipeStep>,
    #[serde(default)]
    pub external_action: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub search_keywords: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ManifestFooterWidget {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ManifestPanel {
    pub pane_id: u32,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub action_command: Option<String>,
    #[serde(default)]
    pub action_label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ManifestTheme {
    #[serde(default)]
    pub token_overrides: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    #[serde(default)]
    pub summary: String,
    #[serde(deserialize_with = "deserialize_tier")]
    pub tier: ExtensionTier,
    #[serde(default)]
    pub contributions: Vec<ExtensionContributionKind>,
    #[serde(default)]
    pub capabilities: BTreeSet<String>,
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub commands: Vec<ManifestCommand>,
    #[serde(default)]
    pub footer_widgets: Vec<ManifestFooterWidget>,
    #[serde(default)]
    pub panels: Vec<ManifestPanel>,
    #[serde(default)]
    pub theme: Option<ManifestTheme>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedExtensionManifest {
    pub manifest: ExtensionManifest,
    pub source_dir: PathBuf,
    pub computed_digest: String,
    pub digest_verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    NotADirectory(String),
    MissingManifest(String),
    Io(String),
    TooLarge,
    InvalidJson(String),
    InvalidId(String),
    InvalidField(&'static str),
    TierViolation(String),
    PathEscape(String),
    DigestMismatch { expected: String, actual: String },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotADirectory(p) => write!(f, "extension source is not a directory: {p}"),
            Self::MissingManifest(p) => write!(f, "missing {MANIFEST_FILENAME} in {p}"),
            Self::Io(e) => write!(f, "extension I/O error: {e}"),
            Self::TooLarge => write!(f, "{MANIFEST_FILENAME} exceeds {MAX_MANIFEST_BYTES} bytes"),
            Self::InvalidJson(e) => write!(f, "invalid {MANIFEST_FILENAME}: {e}"),
            Self::InvalidId(id) => write!(f, "invalid extension id {id:?}"),
            Self::InvalidField(msg) => write!(f, "invalid manifest field: {msg}"),
            Self::TierViolation(msg) => write!(f, "sandbox tier policy violation: {msg}"),
            Self::PathEscape(p) => write!(f, "extension file path escapes directory: {p}"),
            Self::DigestMismatch { expected, actual } => write!(
                f,
                "extension digest mismatch: expected {expected}, computed {actual}"
            ),
        }
    }
}

impl std::error::Error for ManifestError {}

pub fn is_external_capability(capability: &str) -> bool {
    let lower = capability.trim().to_ascii_lowercase();
    lower.starts_with("external.")
        || lower.starts_with("fs.")
        || lower.starts_with("net.")
        || lower.starts_with("ipc.")
        || lower.starts_with("workspace.")
        || lower.starts_with("shell.")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn valid_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        && !seg.starts_with('.')
        && !seg.ends_with('.')
        && !seg.contains("..")
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

fn valid_hex_color(raw: &str) -> bool {
    let Some(hex) = raw.trim().strip_prefix('#') else {
        return false;
    };
    (hex.len() == 6 || hex.len() == 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

impl ExtensionManifest {
    pub fn from_json_str(raw: &str) -> Result<Self, ManifestError> {
        let manifest: Self =
            serde_json::from_str(raw).map_err(|e| ManifestError::InvalidJson(e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        if !valid_id(&self.id) {
            return Err(ManifestError::InvalidId(self.id.clone()));
        }
        for (field, val) in [
            ("name", &self.name),
            ("version", &self.version),
            ("author", &self.author),
        ] {
            if val.trim().is_empty() || has_control(val) {
                return Err(ManifestError::InvalidField(match field {
                    "name" => "name must be non-empty without control characters",
                    "version" => "version must be non-empty without control characters",
                    _ => "author must be non-empty without control characters",
                }));
            }
        }
        if has_control(&self.summary) {
            return Err(ManifestError::InvalidField(
                "summary cannot contain control characters",
            ));
        }
        for cap in &self.capabilities {
            if cap.trim().is_empty() || has_control(cap) {
                return Err(ManifestError::InvalidField(
                    "capabilities must be non-empty strings",
                ));
            }
        }
        if let Some(theme) = &self.theme {
            for (k, v) in &theme.token_overrides {
                if k.trim().is_empty() || !valid_hex_color(v) {
                    return Err(ManifestError::InvalidField(
                        "theme token_overrides must have non-empty keys and #RRGGBB/#RRGGBBAA colors",
                    ));
                }
            }
        }

        let mut seen_cmds = BTreeSet::new();
        for cmd in &self.commands {
            if !valid_segment(&cmd.command) {
                return Err(ManifestError::InvalidField("invalid command segment"));
            }
            if !seen_cmds.insert(cmd.command.as_str()) {
                return Err(ManifestError::InvalidField("duplicate command name"));
            }
            if cmd.title.trim().is_empty() || has_control(&cmd.title) {
                return Err(ManifestError::InvalidField(
                    "command title must be non-empty",
                ));
            }
            if !self.capabilities.contains(&cmd.capability) {
                return Err(ManifestError::InvalidField(
                    "command capability must be declared in manifest capabilities",
                ));
            }
            for step in &cmd.recipe {
                step.validate()?;
            }
        }

        let mut seen_widgets = BTreeSet::new();
        for w in &self.footer_widgets {
            if !valid_segment(&w.id) || w.label.trim().is_empty() {
                return Err(ManifestError::InvalidField("invalid footer widget"));
            }
            if !seen_widgets.insert(w.id.as_str()) {
                return Err(ManifestError::InvalidField("duplicate footer widget id"));
            }
            if let Some(cmd) = &w.command {
                if !seen_cmds.contains(cmd.as_str()) {
                    return Err(ManifestError::InvalidField(
                        "footer widget references undeclared command",
                    ));
                }
            }
        }

        let mut seen_panes = BTreeSet::new();
        for p in &self.panels {
            if p.title.trim().is_empty() {
                return Err(ManifestError::InvalidField("panel title must be non-empty"));
            }
            if !seen_panes.insert(p.pane_id) {
                return Err(ManifestError::InvalidField("duplicate panel pane_id"));
            }
            if let Some(cmd) = &p.action_command {
                if !seen_cmds.contains(cmd.as_str()) {
                    return Err(ManifestError::InvalidField(
                        "panel references undeclared command",
                    ));
                }
            }
        }

        match self.tier {
            ExtensionTier::ThemeData => {
                if !self.commands.is_empty() {
                    return Err(ManifestError::TierViolation(
                        "Tier 1 (ThemeData) cannot declare commands".to_owned(),
                    ));
                }
                if self.contributions.iter().any(|c| {
                    !matches!(
                        c,
                        ExtensionContributionKind::Theme | ExtensionContributionKind::FooterWidget
                    )
                }) {
                    return Err(ManifestError::TierViolation(
                        "Tier 1 (ThemeData) only allows Theme and FooterWidget contributions"
                            .to_owned(),
                    ));
                }
                if self.footer_widgets.iter().any(|w| w.command.is_some()) {
                    return Err(ManifestError::TierViolation(
                        "Tier 1 (ThemeData) footer widgets cannot bind commands".to_owned(),
                    ));
                }
                if !self.panels.is_empty() {
                    return Err(ManifestError::TierViolation(
                        "Tier 1 (ThemeData) cannot contribute interactive panels".to_owned(),
                    ));
                }
                if self.capabilities.iter().any(|c| is_external_capability(c)) {
                    return Err(ManifestError::TierViolation(
                        "Tier 1 (ThemeData) cannot declare external/workspace capabilities"
                            .to_owned(),
                    ));
                }
            }
            ExtensionTier::SandboxedUi => {
                if self
                    .contributions
                    .contains(&ExtensionContributionKind::ExternalBridge)
                {
                    return Err(ManifestError::TierViolation(
                        "Tier 2 (SandboxedUi) cannot contribute ExternalBridge".to_owned(),
                    ));
                }
                if self.capabilities.iter().any(|c| is_external_capability(c)) {
                    return Err(ManifestError::TierViolation(
                        "Tier 2 (SandboxedUi) cannot declare external/workspace capabilities"
                            .to_owned(),
                    ));
                }
                for cmd in &self.commands {
                    if cmd.external_action.is_some() {
                        return Err(ManifestError::TierViolation(
                            "Tier 2 (SandboxedUi) commands cannot declare external_action"
                                .to_owned(),
                        ));
                    }
                    if cmd.recipe.is_empty() {
                        return Err(ManifestError::TierViolation(
                            "Tier 2 (SandboxedUi) commands must declare a sandboxed Command recipe"
                                .to_owned(),
                        ));
                    }
                }
            }
            ExtensionTier::Trusted => {
                for cmd in &self.commands {
                    if cmd.recipe.is_empty() && cmd.external_action.is_none() {
                        return Err(ManifestError::InvalidField(
                            "Tier 3 command must declare a recipe or external_action",
                        ));
                    }
                }
            }
        }

        Ok(())
    }
}

pub fn load_extension_from_dir(dir: &Path) -> Result<LoadedExtensionManifest, ManifestError> {
    let canonical_dir = fs::canonicalize(dir)
        .map_err(|_| ManifestError::NotADirectory(dir.display().to_string()))?;
    if !canonical_dir.is_dir() {
        return Err(ManifestError::NotADirectory(
            canonical_dir.display().to_string(),
        ));
    }
    let manifest_path = canonical_dir.join(MANIFEST_FILENAME);
    if !manifest_path.exists() {
        return Err(ManifestError::MissingManifest(
            canonical_dir.display().to_string(),
        ));
    }
    let canonical_manifest =
        fs::canonicalize(&manifest_path).map_err(|e| ManifestError::Io(e.to_string()))?;
    if !canonical_manifest.starts_with(&canonical_dir) {
        return Err(ManifestError::PathEscape(
            manifest_path.display().to_string(),
        ));
    }
    let meta = fs::metadata(&canonical_manifest).map_err(|e| ManifestError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(ManifestError::MissingManifest(
            canonical_dir.display().to_string(),
        ));
    }
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge);
    }

    let raw =
        fs::read_to_string(&canonical_manifest).map_err(|e| ManifestError::Io(e.to_string()))?;
    let manifest = ExtensionManifest::from_json_str(&raw)?;

    let manifest_blake3 =
        hash_file(&canonical_manifest).map_err(|e| ManifestError::Io(e.to_string()))?;

    let computed_digest = if manifest.files.is_empty() {
        format!("blake3:{manifest_blake3}")
    } else {
        let mut entries: Vec<(String, String)> = Vec::with_capacity(manifest.files.len());
        for rel in &manifest.files {
            let rel_path = Path::new(rel);
            if rel_path.is_absolute()
                || rel_path.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                return Err(ManifestError::PathEscape(rel.clone()));
            }
            let joined = canonical_dir.join(rel_path);
            let canonical_file =
                fs::canonicalize(&joined).map_err(|e| ManifestError::Io(e.to_string()))?;
            if !canonical_file.starts_with(&canonical_dir) || canonical_file == canonical_dir {
                return Err(ManifestError::PathEscape(rel.clone()));
            }
            let file_blake3 =
                hash_file(&canonical_file).map_err(|e| ManifestError::Io(e.to_string()))?;
            entries.push((rel.replace('\\', "/"), file_blake3));
        }
        entries.sort();
        let mut combined = format!("manifest:{manifest_blake3}\n");
        for (rel, digest) in entries {
            combined.push_str(&format!("{rel}:{digest}\n"));
        }
        format!(
            "blake3:{manifest_blake3}+bundle:{}",
            sha256_hex(combined.as_bytes())
        )
    };

    let sidecar_path = canonical_dir.join(DIGEST_SIDECAR_FILENAME);
    let sidecar_digest = if sidecar_path.exists() {
        let canonical_sidecar =
            fs::canonicalize(&sidecar_path).map_err(|e| ManifestError::Io(e.to_string()))?;
        if !canonical_sidecar.starts_with(&canonical_dir)
            || !fs::metadata(&canonical_sidecar)
                .map_err(|e| ManifestError::Io(e.to_string()))?
                .is_file()
        {
            return Err(ManifestError::PathEscape(
                sidecar_path.display().to_string(),
            ));
        }
        let raw_sidecar =
            fs::read_to_string(&canonical_sidecar).map_err(|e| ManifestError::Io(e.to_string()))?;
        let trimmed = raw_sidecar.trim().to_owned();
        if trimmed.is_empty() {
            return Err(ManifestError::InvalidField("empty sidecar digest"));
        }
        Some(trimmed)
    } else {
        None
    };

    let expected_digest = manifest.digest.as_ref().or(sidecar_digest.as_ref());
    let digest_verified = if let Some(expected) = expected_digest {
        if !expected.eq_ignore_ascii_case(&computed_digest) {
            return Err(ManifestError::DigestMismatch {
                expected: expected.clone(),
                actual: computed_digest,
            });
        }
        true
    } else {
        false
    };

    Ok(LoadedExtensionManifest {
        manifest,
        source_dir: canonical_dir,
        computed_digest,
        digest_verified,
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    const INITIAL: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    const ROUND: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state = INITIAL;
    let mut data = bytes.to_vec();
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in data.chunks_exact(64) {
        let mut w = [0_u32; 64];
        for (dst, src) in w.iter_mut().zip(chunk.chunks_exact(4)) {
            *dst = u32::from_be_bytes(src.try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(ROUND[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (dst, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *dst = dst.wrapping_add(delta);
        }
    }
    let mut out = String::with_capacity(64);
    for word in state {
        use std::fmt::Write;
        let _ = write!(out, "{word:08x}");
    }
    out
}
