mod ask;
mod audio;
mod auto_record;
mod automation;
mod browser;
mod chooser;
mod command_bar;
mod context_selection;
mod devices;
mod dispatch;
mod dock;
mod export;
pub mod extension_host;
mod feedback;
mod format;
mod frame;
mod graph;
mod launcher;
mod menus;
mod mixer;
mod modals;
mod names;
mod nav;
mod note_clips;
mod notes;
mod panel_grid;
mod plugins;
mod preferences_modal;
mod prefs;
mod presenters;
mod probe;
mod project_settings;
mod record;
mod state;
mod view;

use std::fmt;
use std::path::{Path, PathBuf};

use purloom_ui::views::{
    ArrangementOutput, AudioState, AutomationState, BrowserState, NotesOutput, NotesState,
    ShellLayout,
};
use purloom_ui::waveform::ColumnCache;
use purloom_ui::MenuState;

pub use names::{asset_name, display_text, track_color, window_title};
pub use state::ViewState;
pub use view::{arrangement_view, content_of, export_end, left_meter, WaveSource};

pub(crate) use command_bar::{opening_key_can_type, opening_pointer_event};
use feedback::Feedback;
use format::{folder_name, format_khz, format_tempo, plural, single_meter};
use frame::{FrameState, InputGate};
use modals::{ContextMenu, Overlay, OverlayStack, DIALOG, RENAME};
use nav::{NavState, Tab};
use presenters::{DetailState, Waves};

use crate::editor::ActionRegistry;
use crate::studio::{AutoRecordSession, AutoWriteMode, Services, Studio};

const PROJECT_FILE: &str = "project.purloom";
const COLUMN_CACHE_COLUMNS: usize = 1 << 16;
const WAITING_TITLE: &str = "Purloom Studio";

#[derive(Debug)]
pub enum WorkbenchError {
    NoFolder(PathBuf),
    NotAFolder(PathBuf),
    NoProject(PathBuf),
    Open {
        folder: PathBuf,
        source: purloom_core::Error,
    },
}

impl fmt::Display for WorkbenchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (folder, reason) = match self {
            Self::NoFolder(folder) => (folder, "no such folder".to_owned()),
            Self::NotAFolder(folder) => (folder, "not a folder".to_owned()),
            Self::NoProject(folder) => (folder, format!("no {PROJECT_FILE} in the folder")),
            Self::Open { folder, source } => (folder, source.to_string()),
        };
        let line = format!("cannot open {}: {reason}", folder.display());
        f.write_str(&display_text(&line))
    }
}

impl std::error::Error for WorkbenchError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    None,
    Question,
    Chooser,
    Export,
    Report,
    Recording,
    ProjectSettings,
    Preferences,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameOutput {
    pub changed: bool,
    pub arrangement: Option<ArrangementOutput>,
    pub notes: Option<NotesOutput>,
    pub layout: ShellLayout,
}

#[derive(Default)]
pub(super) struct WorkspaceUiState {
    pub(super) notes: NotesState,
    pub(super) audio: AudioState,
    pub(super) automation: AutomationState,
    pub(super) browser: BrowserState,
    pub(super) inspector_device_menu: MenuState,
    pub(super) inspector_channels_menu: MenuState,
}

pub struct Workbench {
    studio: Studio,
    registry: ActionRegistry,
    shortcuts_file: Option<PathBuf>,
    pub(crate) extension_host: extension_host::ExtensionHost,
    prefs: prefs::PreferenceState,
    command_bar: command_bar::CommandBar,
    view: ViewState,
    cache: ColumnCache,
    workspace_ui: WorkspaceUiState,
    feedback: Feedback,
    browser: browser::Browser,
    nav: NavState,
    detail: DetailState,
    modals: OverlayStack,
    input_gate: InputGate,
    recording: record::RecordingState,
    frame_state: FrameState,
    plugins: plugins::PluginScannerState,
    auto_write_mode: AutoWriteMode,
    auto_record: AutoRecordSession,
    was_playing: bool,
}

pub(crate) fn locate(folder: &Path) -> Result<PathBuf, WorkbenchError> {
    let owned = || folder.to_path_buf();
    if !folder.exists() {
        return Err(WorkbenchError::NoFolder(owned()));
    }
    if !folder.is_dir() {
        return Err(WorkbenchError::NotAFolder(owned()));
    }
    let file = folder.join(PROJECT_FILE);
    if file.is_file() {
        Ok(file)
    } else {
        Err(WorkbenchError::NoProject(owned()))
    }
}

pub fn open_workbench(folder: &Path) -> Result<Workbench, WorkbenchError> {
    Studio::open_folder(folder, Services::headless()).map(Workbench::from_studio)
}

impl Workbench {
    pub fn from_studio(studio: Studio) -> Self {
        let content = content_of(studio.project());
        let seen = (studio.generation(), studio.edits());
        Self {
            studio,
            registry: ActionRegistry::builtins(),
            shortcuts_file: None,
            extension_host: extension_host::ExtensionHost::default(),
            prefs: prefs::PreferenceState::default(),
            command_bar: command_bar::CommandBar::default(),
            view: ViewState::default(),
            cache: ColumnCache::new(COLUMN_CACHE_COLUMNS),
            workspace_ui: WorkspaceUiState::default(),
            feedback: Feedback::default(),
            browser: browser::Browser::default(),
            nav: NavState::default(),
            detail: DetailState::new(),
            modals: OverlayStack::default(),
            input_gate: InputGate::default(),
            recording: record::RecordingState::default(),
            frame_state: FrameState::new(content, seen),
            plugins: plugins::PluginScannerState::default(),
            auto_write_mode: AutoWriteMode::default(),
            auto_record: AutoRecordSession::new(AutoWriteMode::default()),
            was_playing: false,
        }
    }

    pub fn blank(services: Services) -> Self {
        Self::from_studio(Studio::empty(services))
    }

    pub fn extension_host(&self) -> &extension_host::ExtensionHost {
        &self.extension_host
    }

    pub fn extension_host_mut(&mut self) -> &mut extension_host::ExtensionHost {
        &mut self.extension_host
    }
}
