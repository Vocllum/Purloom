use std::fs;
use std::path::{Path, PathBuf};

use purloom_ui::views::{ChooserAction, ChooserEntry, ChooserState, ChooserView, EntryKind};
use purloom_ui::Modifiers;

use super::names::display_text;
use crate::lifecycle::{Generation, PROJECT_FILE};
use crate::studio::PRESET_EXTENSION;

const MAX_ENTRIES: usize = 5_000;
const MAX_PROJECT_PROBES: usize = 512;
pub(super) const SUITE_EXTENSION: &str = "purloom-suite";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Purpose {
    NewProject,
    OpenProject,
    ImportAudio,
    ProjectMedia(Generation),
    ExportTarget,
    SaveSuite,
    OpenSuite,
    SavePreset,
    LoadPreset,
}

impl Purpose {
    fn imports_audio(self) -> bool {
        matches!(self, Self::ImportAudio | Self::ProjectMedia(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Chosen {
    NewProject(PathBuf),
    OpenProject(PathBuf),
    Files(Vec<PathBuf>),
    ProjectMedia {
        generation: Generation,
        files: Vec<PathBuf>,
    },
    Target(PathBuf),
    SuiteTarget(PathBuf),
    SuiteFile(PathBuf),
    PresetTarget(PathBuf),
    PresetFile(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Stay,
    Cancel(Purpose),
    Done(Chosen),
}

#[derive(Debug)]
pub(super) struct Chooser {
    purpose: Purpose,
    dir: PathBuf,
    paths: Vec<PathBuf>,
    shown: Vec<ChooserEntry>,
    selected: Vec<usize>,
    anchor: Option<usize>,
    listing: Option<String>,
    ready: bool,
    problem: Option<String>,
    ui: ChooserState,
}

fn is_wav(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"))
}

fn is_suite(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(SUITE_EXTENSION))
}

fn is_preset(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(PRESET_EXTENSION))
}

fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub(super) fn start_directory(preferred: Option<&Path>) -> PathBuf {
    let usable = |path: &Path| path.is_dir().then(|| path.to_path_buf());
    let home = || {
        ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .find_map(|path| usable(&path))
    };
    preferred
        .and_then(usable)
        .or_else(home)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Chooser {
    pub(super) fn new(purpose: Purpose, start: &Path, name: &str) -> Self {
        let mut chooser = Self {
            purpose,
            dir: start.to_path_buf(),
            paths: Vec::new(),
            shown: Vec::new(),
            selected: Vec::new(),
            anchor: None,
            listing: None,
            ready: false,
            problem: None,
            ui: ChooserState::default(),
        };
        chooser.ui.name.edit.set_text(name);
        chooser.refresh();
        chooser
    }

    pub(super) fn directory(&self) -> &Path {
        &self.dir
    }

    fn refresh(&mut self) {
        self.paths.clear();
        self.shown.clear();
        self.selected.clear();
        self.anchor = None;
        self.listing = None;
        self.ui.scroll.offset = 0.0;
        self.ui.path.edit.set_text(&self.dir.to_string_lossy());
        match fs::read_dir(&self.dir) {
            Ok(items) => self.fill(items),
            Err(error) => {
                let reason = display_text(&error.to_string());
                self.listing = Some(format!("This folder cannot be read: {reason}"));
            }
        }
    }

    fn fill(&mut self, items: fs::ReadDir) {
        let wants_files = self.purpose.imports_audio() || self.purpose == Purpose::ExportTarget;
        let wants_suites = matches!(self.purpose, Purpose::SaveSuite | Purpose::OpenSuite);
        let wants_presets = matches!(self.purpose, Purpose::SavePreset | Purpose::LoadPreset);
        let mut rows: Vec<(bool, String, PathBuf, ChooserEntry)> = Vec::new();
        let mut probes = 0;
        for item in items.take(MAX_ENTRIES).flatten() {
            let path = item.path();
            let raw = item.file_name().to_string_lossy().into_owned();
            if raw.starts_with('.') {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let name = display_text(&raw);
            let (folder, entry) = if meta.is_dir() {
                probes += 1;
                let project = probes <= MAX_PROJECT_PROBES && path.join(PROJECT_FILE).is_file();
                let kind = if project {
                    EntryKind::Project
                } else {
                    EntryKind::Folder
                };
                let detail = if project { "project" } else { "" };
                (true, entry(&name, kind, detail))
            } else if wants_files && is_wav(&path) {
                (
                    false,
                    entry(&name, EntryKind::Audio, &size_text(meta.len())),
                )
            } else if (wants_suites && is_suite(&path)) || (wants_presets && is_preset(&path)) {
                (
                    false,
                    entry(&name, EntryKind::Suite, &size_text(meta.len())),
                )
            } else {
                continue;
            };
            rows.push((folder, raw.to_lowercase(), path, entry));
        }
        rows.sort_by(|a, b| (!a.0, &a.1).cmp(&(!b.0, &b.1)));
        for (_, _, path, entry) in rows {
            self.paths.push(path);
            self.shown.push(entry);
        }
    }

    pub(super) fn go_to(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.refresh();
    }

    fn go_up(&mut self) {
        if let Some(parent) = self.dir.parent().filter(|p| !p.as_os_str().is_empty()) {
            let parent = parent.to_path_buf();
            self.go_to(parent);
        }
    }

    fn type_path(&mut self, text: &str) {
        let text = text.trim();
        let path = PathBuf::from(text);
        if path.is_dir() {
            self.go_to(path);
        } else if let Some(parent) = path.parent().filter(|parent| parent.is_dir()) {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            self.go_to(parent.to_path_buf());
            let names = matches!(
                self.purpose,
                Purpose::ExportTarget | Purpose::SaveSuite | Purpose::SavePreset
            );
            if matches!(self.purpose, Purpose::OpenSuite | Purpose::LoadPreset) {
                let typed = path.file_name();
                let found = self
                    .paths
                    .iter()
                    .position(|known| known.file_name() == typed);
                if let Some(index) =
                    found.filter(|&index| self.shown[index].kind == EntryKind::Suite)
                {
                    self.selected = vec![index];
                    self.anchor = Some(index);
                }
            }
            if let Some(name) = name.filter(|_| names) {
                self.ui.name.edit.set_text(&name);
            }
        } else {
            self.listing = Some("There is no folder at that path".to_owned());
        }
    }

    fn pick(&mut self, index: usize, modifiers: Modifiers) {
        if index >= self.shown.len() {
            return;
        }
        let multi = self.purpose.imports_audio();
        let is_file = matches!(self.shown[index].kind, EntryKind::Audio | EntryKind::Suite);
        let names = matches!(
            self.purpose,
            Purpose::ExportTarget | Purpose::SaveSuite | Purpose::SavePreset
        );
        if names && is_file {
            self.selected = vec![index];
            self.ui.name.edit.set_text(&self.shown[index].name);
        } else if multi && modifiers.primary() {
            match self.selected.iter().position(|&at| at == index) {
                Some(at) => {
                    self.selected.remove(at);
                }
                None => self.selected.push(index),
            }
            self.anchor = Some(index);
        } else if multi && modifiers.shift {
            let from = self.anchor.unwrap_or(index);
            let (low, high) = (from.min(index), from.max(index));
            self.selected = (low..=high)
                .filter(|&at| self.shown[at].kind == EntryKind::Audio)
                .collect();
        } else {
            self.selected = vec![index];
            self.anchor = Some(index);
        }
    }

    fn open(&mut self, index: usize) -> Option<()> {
        let kind = self.shown.get(index)?.kind;
        if matches!(kind, EntryKind::Folder | EntryKind::Project) {
            let path = self.paths[index].clone();
            self.go_to(path);
        }
        Some(())
    }

    fn selected_folder(&self) -> Option<&Path> {
        let &index = self.selected.first()?;
        let folder = matches!(
            self.shown.get(index)?.kind,
            EntryKind::Folder | EntryKind::Project
        );
        folder.then(|| self.paths[index].as_path())
    }

    fn selected_files(&self) -> Result<Vec<PathBuf>, String> {
        let audio =
            |&&index: &&usize| self.shown.get(index).map(|e| e.kind) == Some(EntryKind::Audio);
        let mut picked: Vec<usize> = self.selected.iter().filter(audio).copied().collect();
        picked.sort_unstable();
        if picked.is_empty() {
            return Err(String::new());
        }
        Ok(picked
            .into_iter()
            .map(|index| self.paths[index].clone())
            .collect())
    }

    fn new_target(&self) -> Result<PathBuf, String> {
        let name = self.ui.name.edit.text().trim().to_owned();
        let target = if name.is_empty() {
            self.selected_folder().unwrap_or(&self.dir).to_path_buf()
        } else {
            if name.contains(['/', '\\']) || name == "." || name == ".." {
                return Err("A project name cannot contain slashes".to_owned());
            }
            self.dir.join(&name)
        };
        let shown = || {
            let label = target.file_name().map_or_else(
                || target.to_string_lossy().into_owned(),
                |name| name.to_string_lossy().into_owned(),
            );
            display_text(&label)
        };
        match fs::read_dir(&target) {
            Ok(mut items) => {
                if items.next().is_some() {
                    return Err(format!(
                        "\"{}\" is not empty. Type a new name or choose an empty folder.",
                        shown()
                    ));
                }
                Ok(target)
            }
            Err(_) if !target.exists() => Ok(target),
            Err(error) => Err(display_text(&error.to_string())),
        }
    }

    fn open_target(&self) -> Result<PathBuf, String> {
        let target = self
            .selected_folder()
            .map_or_else(|| self.dir.clone(), Path::to_path_buf);
        if target.join(PROJECT_FILE).is_file() {
            Ok(target)
        } else {
            Err(format!("Choose a folder that contains {PROJECT_FILE}."))
        }
    }

    fn suite_target(&self) -> Result<PathBuf, String> {
        let name = self.ui.name.edit.text().trim().to_owned();
        if name.is_empty() {
            return Err("Type a file name.".to_owned());
        }
        if name.contains(['/', '\\']) {
            return Err("A file name cannot contain slashes".to_owned());
        }
        let name = if is_suite(Path::new(&name)) {
            name
        } else {
            format!("{name}.{SUITE_EXTENSION}")
        };
        Ok(self.dir.join(name))
    }

    fn open_suite(&self) -> Result<PathBuf, String> {
        let chosen = self
            .selected
            .first()
            .filter(|&&index| self.shown.get(index).map(|e| e.kind) == Some(EntryKind::Suite));
        match chosen {
            Some(&index) => Ok(self.paths[index].clone()),
            None => Err(format!("Pick a .{SUITE_EXTENSION} file.")),
        }
    }

    fn preset_target(&self) -> Result<PathBuf, String> {
        let name = self.ui.name.edit.text().trim().to_owned();
        if name.is_empty() {
            return Err("Type a file name.".to_owned());
        }
        if name.contains(['/', '\\']) {
            return Err("A file name cannot contain slashes".to_owned());
        }
        let name = if is_preset(Path::new(&name)) {
            name
        } else {
            format!("{name}.{PRESET_EXTENSION}")
        };
        Ok(self.dir.join(name))
    }

    fn open_preset(&self) -> Result<PathBuf, String> {
        let chosen = self
            .selected
            .first()
            .filter(|&&index| self.shown.get(index).map(|e| e.kind) == Some(EntryKind::Suite));
        match chosen {
            Some(&index) => Ok(self.paths[index].clone()),
            None => Err(format!("Pick a .{PRESET_EXTENSION} file.")),
        }
    }

    fn export_target(&self) -> Result<PathBuf, String> {
        let name = self.ui.name.edit.text().trim().to_owned();
        if name.is_empty() {
            return Err("Type a file name.".to_owned());
        }
        if name.contains(['/', '\\']) {
            return Err("A file name cannot contain slashes".to_owned());
        }
        let name = if Path::new(&name).extension().is_some() {
            name
        } else {
            format!("{name}.wav")
        };
        Ok(self.dir.join(name))
    }

    fn verdict(&self) -> Result<Chosen, String> {
        match self.purpose {
            Purpose::NewProject => self.new_target().map(Chosen::NewProject),
            Purpose::OpenProject => self.open_target().map(Chosen::OpenProject),
            Purpose::ImportAudio => self.selected_files().map(Chosen::Files),
            Purpose::ProjectMedia(generation) => self
                .selected_files()
                .map(|files| Chosen::ProjectMedia { generation, files }),
            Purpose::ExportTarget => self.export_target().map(Chosen::Target),
            Purpose::SaveSuite => self.suite_target().map(Chosen::SuiteTarget),
            Purpose::OpenSuite => self.open_suite().map(Chosen::SuiteFile),
            Purpose::SavePreset => self.preset_target().map(Chosen::PresetTarget),
            Purpose::LoadPreset => self.open_preset().map(Chosen::PresetFile),
        }
    }

    pub(super) fn handle(&mut self, action: ChooserAction) -> Outcome {
        match action {
            ChooserAction::Up => self.go_up(),
            ChooserAction::Open(index) => {
                self.open(index);
                let suite = self.shown.get(index).map(|entry| entry.kind) == Some(EntryKind::Suite);
                if matches!(self.purpose, Purpose::OpenSuite | Purpose::LoadPreset) && suite {
                    self.selected = vec![index];
                    if let Ok(chosen) = self.verdict() {
                        return Outcome::Done(chosen);
                    }
                }
            }
            ChooserAction::Pick { index, modifiers } => self.pick(index, modifiers),
            ChooserAction::GoTo(text) => self.type_path(&text),
            ChooserAction::Cancel => return Outcome::Cancel(self.purpose),
            ChooserAction::Confirm => {
                if let Ok(chosen) = self.verdict() {
                    return Outcome::Done(chosen);
                }
            }
        }
        Outcome::Stay
    }

    fn settle(&mut self) {
        let verdict = self.verdict();
        self.ready = verdict.is_ok();
        self.problem = match (verdict, &self.listing) {
            (_, Some(text)) => Some(text.clone()),
            (Err(text), None) if !text.is_empty() && self.shows_problem() => Some(text),
            _ => None,
        };
    }

    pub(super) fn parts(&mut self) -> (ChooserView<'_>, &mut ChooserState) {
        self.settle();
        let (title, hint, confirm) = match self.purpose {
            Purpose::NewProject => (
                "New project",
                "Pick where the project goes and give it a name; an empty folder works too.",
                "Create project",
            ),
            Purpose::OpenProject => (
                "Open project",
                "Folders marked project hold a project.purloom file.",
                "Open project",
            ),
            Purpose::ImportAudio => (
                "Import audio",
                "Only WAV files can be imported. Ctrl or Shift click picks several.",
                "Import",
            ),
            Purpose::ProjectMedia(_) => (
                "Add Audio to Project Media",
                "Choose WAV files to copy into the project.",
                "Add to Project Media",
            ),
            Purpose::ExportTarget => (
                "Export to",
                "Pick a folder and name the WAV file.",
                "Use this file",
            ),
            Purpose::SaveSuite => (
                "Save suite",
                "The suite keeps its graph, panels and presets in one file.",
                "Save suite",
            ),
            Purpose::OpenSuite => (
                "Suite file",
                "Pick a .purloom-suite file; a double click inserts it.",
                "Insert suite",
            ),
            Purpose::SavePreset => (
                "Save device preset",
                "Saves the selected device's parameters to a .purloom-preset file.",
                "Save preset",
            ),
            Purpose::LoadPreset => (
                "Load device preset",
                "Pick a .purloom-preset file to apply to the selected device.",
                "Load preset",
            ),
        };
        let name_label = match self.purpose {
            Purpose::NewProject => Some("Project name"),
            Purpose::ExportTarget | Purpose::SaveSuite | Purpose::SavePreset => Some("File name"),
            _ => None,
        };
        let can_go_up = self.dir.parent().is_some_and(|p| !p.as_os_str().is_empty());
        let Self {
            shown,
            selected,
            ready,
            problem,
            ui,
            ..
        } = self;
        let view = ChooserView {
            title,
            hint,
            entries: shown,
            selected,
            can_go_up,
            confirm,
            confirm_enabled: *ready,
            problem: problem.as_deref(),
            name_label,
        };
        (view, ui)
    }

    fn shows_problem(&self) -> bool {
        match self.purpose {
            Purpose::NewProject => {
                !self.ui.name.edit.text().trim().is_empty() || !self.selected.is_empty()
            }
            Purpose::OpenProject => !self.selected.is_empty(),
            Purpose::ImportAudio | Purpose::ProjectMedia(_) => false,
            Purpose::ExportTarget | Purpose::SaveSuite | Purpose::SavePreset => {
                !self.ui.name.edit.text().trim().is_empty()
            }
            Purpose::OpenSuite | Purpose::LoadPreset => !self.selected.is_empty(),
        }
    }
}

fn entry(name: &str, kind: EntryKind, detail: &str) -> ChooserEntry {
    ChooserEntry {
        name: name.to_owned(),
        kind,
        detail: detail.to_owned(),
    }
}
