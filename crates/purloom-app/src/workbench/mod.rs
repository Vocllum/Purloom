mod names;
mod state;
mod view;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use purloom_core::{open_project, AssetId, AssetStatus, Command, History, Project};
use purloom_gfx::{Point, Rect};
use purloom_ui::views::{arrangement_layout, ArrangementAction, ArrangementOutput, ContextTarget};
use purloom_ui::waveform::ColumnCache;
use purloom_ui::{Event, Ui};

pub use names::{asset_name, display_text, track_color, window_title};
pub use state::ViewState;
pub use view::{arrangement_view, content_of, left_meter, WaveSource};

use crate::editor::{key_actions, AppAction, Applied, Editor, ViewContext};
use crate::waveforms::{PyramidRequest, PyramidState, PyramidWorker};

const PROJECT_FILE: &str = "project.purloom";
const COLUMN_CACHE_COLUMNS: usize = 1 << 16;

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

struct Waves {
    worker: Option<PyramidWorker>,
    cache: ColumnCache,
}

impl WaveSource for Waves {
    fn state(&self, asset: AssetId) -> Option<PyramidState> {
        self.worker.as_ref()?.state(asset).cloned()
    }

    fn cache(&mut self) -> &mut ColumnCache {
        &mut self.cache
    }
}

pub struct Workbench {
    project: Project,
    history: History,
    editor: Editor,
    statuses: BTreeMap<AssetId, AssetStatus>,
    folder: PathBuf,
    content: f64,
    view: ViewState,
    waves: Waves,
}

fn locate(folder: &Path) -> Result<PathBuf, WorkbenchError> {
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
    let file = locate(folder)?;
    let opened = open_project(&file).map_err(|source| WorkbenchError::Open {
        folder: folder.to_path_buf(),
        source,
    })?;
    Ok(Workbench {
        content: content_of(&opened.project),
        project: opened.project,
        history: History::new(),
        editor: Editor::default(),
        statuses: opened.asset_statuses,
        folder: folder.to_path_buf(),
        view: ViewState::default(),
        waves: Waves {
            worker: None,
            cache: ColumnCache::new(COLUMN_CACHE_COLUMNS),
        },
    })
}

pub fn open_workbench_for_snapshot(folder: &Path) -> Result<Workbench, WorkbenchError> {
    let mut workbench = open_workbench(folder)?;
    workbench.load_waveforms(|| {});
    workbench.wait_waveforms();
    Ok(workbench)
}

impl Workbench {
    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    pub fn statuses(&self) -> &BTreeMap<AssetId, AssetStatus> {
        &self.statuses
    }

    fn settled(&mut self, applied: Applied) -> Applied {
        if applied.changed {
            self.content = content_of(&self.project);
        }
        applied
    }

    pub fn apply(&mut self, action: ArrangementAction, ctx: ViewContext) -> Applied {
        let (project, history) = (&mut self.project, &mut self.history);
        let applied = self.editor.apply(project, history, action, ctx);
        self.settled(applied)
    }

    pub fn perform(&mut self, action: AppAction, ctx: ViewContext) -> Applied {
        let view_key = matches!(
            action,
            AppAction::ZoomIn
                | AppAction::ZoomOut
                | AppAction::GridFiner
                | AppAction::GridCoarser
                | AppAction::ToggleAdaptiveGrid
        );
        if view_key {
            let meter = left_meter(&self.project, self.view.viewport);
            self.view
                .apply_key(action, meter, self.content, ctx.width_px);
            return Applied::default();
        }
        let (project, history) = (&mut self.project, &mut self.history);
        let applied = self.editor.perform(project, history, action, ctx);
        self.settled(applied)
    }

    pub fn commit(&mut self, command: Command) -> Applied {
        let (project, history) = (&mut self.project, &mut self.history);
        let applied = self.editor.commit(project, history, command);
        self.settled(applied)
    }

    pub fn commit_rename(&mut self, name: String) -> Applied {
        let (project, history) = (&mut self.project, &mut self.history);
        let applied = self.editor.commit_rename(project, history, name);
        self.settled(applied)
    }

    pub fn cancel_rename(&mut self) {
        self.editor.cancel_rename();
    }

    pub fn take_context_menu(&mut self) -> Option<(ContextTarget, Point)> {
        self.editor.take_context_menu()
    }

    pub fn undo(&mut self) -> Applied {
        let applied = self.editor.undo(&mut self.project, &mut self.history);
        self.settled(applied)
    }

    pub fn redo(&mut self) -> Applied {
        let applied = self.editor.redo(&mut self.project, &mut self.history);
        self.settled(applied)
    }

    pub fn set_play_start(&mut self, tick: f64) {
        self.editor.set_play_start(tick);
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn view_state(&self) -> &ViewState {
        &self.view
    }

    pub fn load_waveforms(&mut self, wake: impl Fn() + Send + 'static) {
        let requests = self
            .project
            .assets()
            .values()
            .filter(|asset| self.statuses.get(&asset.id) == Some(&AssetStatus::Ok))
            .map(|asset| PyramidRequest {
                asset: asset.id,
                path: self.folder.join(&asset.rel_path),
            })
            .collect();
        let mut worker = PyramidWorker::start_with_wake(wake);
        worker.open(requests);
        self.waves.cache.clear();
        self.waves.worker = Some(worker);
    }

    pub fn wait_waveforms(&mut self) {
        if let Some(worker) = &mut self.waves.worker {
            worker.wait();
        }
    }

    pub fn waveform_state(&self, asset: AssetId) -> Option<&PyramidState> {
        self.waves.worker.as_ref()?.state(asset)
    }

    pub fn pending_waveforms(&self) -> usize {
        self.waves.worker.as_ref().map_or(0, PyramidWorker::pending)
    }

    fn context(&self, width_px: f64) -> ViewContext {
        ViewContext {
            viewport: self.view.viewport,
            width_px,
            grid: self.view.grid,
            mac: cfg!(target_os = "macos"),
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) -> ArrangementOutput {
        if let Some(worker) = &mut self.waves.worker {
            worker.poll();
        }
        let rows = arrangement_layout(area).rows;
        let width = f64::from(rows.width);
        self.view.fit(self.content, width);
        for action in key_actions(events, ui.wants_keyboard()) {
            self.perform(action, self.context(width));
        }
        if let Some(track) = self.editor.take_reveal() {
            let row = self.project.tracks().iter().position(|t| t.id == track);
            if let Some(row) = row {
                self.view.reveal_row(row, rows.height);
            }
        }
        self.editor.prune(&self.project);
        let content = self.content;
        let mut view = arrangement_view(
            &self.project,
            &self.statuses,
            &self.view,
            content,
            width,
            &mut self.waves,
        );
        self.editor.overlay(&mut view);
        let ctx = self.context(width);
        let output = ui.arrangement(area, &view, &mut self.view.state);
        for action in &output.actions {
            self.view.apply(*action, content, width);
            self.apply(*action, ctx);
        }
        output
    }
}
