mod names;
mod state;
mod view;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use purloom_core::{open_project, AssetId, AssetStatus, Project};
use purloom_gfx::Rect;
use purloom_ui::views::{arrangement_layout, ArrangementOutput};
use purloom_ui::waveform::ColumnCache;
use purloom_ui::{Event, Ui};

pub use names::{asset_name, display_text, track_color, window_title};
pub use state::{key_action, key_actions, KeyAction, ViewState};
pub use view::{arrangement_view, content_of, left_meter, WaveSource};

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

    pub fn statuses(&self) -> &BTreeMap<AssetId, AssetStatus> {
        &self.statuses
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

    pub fn draw(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) -> ArrangementOutput {
        if let Some(worker) = &mut self.waves.worker {
            worker.poll();
        }
        let (width, content) = (f64::from(arrangement_layout(area).rows.width), self.content);
        self.view.fit(content, width);
        for action in key_actions(events) {
            let meter = left_meter(&self.project, self.view.viewport);
            self.view.apply_key(action, meter, content, width);
        }
        let view = arrangement_view(
            &self.project,
            &self.statuses,
            &self.view,
            content,
            width,
            &mut self.waves,
        );
        let output = ui.arrangement(area, &view, &mut self.view.state);
        for action in &output.actions {
            self.view.apply(*action, content, width);
        }
        output
    }
}
