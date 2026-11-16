mod names;
mod state;
mod view;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use purloom_core::{AssetId, AssetStatus, Command, History, Project};
use purloom_gfx::{Point, Rect};
use purloom_ui::views::{arrangement_layout, ArrangementAction, ArrangementOutput, ContextTarget};
use purloom_ui::waveform::ColumnCache;
use purloom_ui::{Event, Ui};

pub use names::{asset_name, display_text, track_color, window_title};
pub use state::ViewState;
pub use view::{arrangement_view, content_of, left_meter, WaveSource};

use crate::editor::{key_actions, AppAction, Applied, Editor, ViewContext};
use crate::lifecycle::{Choice, Generation};
use crate::studio::{Polled, Request, Services, Studio, StudioEvent};
use crate::waveforms::PyramidState;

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

struct Waves<'a> {
    studio: &'a Studio,
    cache: &'a mut ColumnCache,
}

impl WaveSource for Waves<'_> {
    fn state(&self, asset: AssetId) -> Option<PyramidState> {
        self.studio.waveform_state(asset).cloned()
    }

    fn cache(&mut self) -> &mut ColumnCache {
        self.cache
    }
}

pub struct Workbench {
    studio: Studio,
    content: f64,
    view: ViewState,
    cache: ColumnCache,
    seen: (Generation, u64),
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

pub fn open_workbench_for_snapshot(folder: &Path) -> Result<Workbench, WorkbenchError> {
    let mut workbench = open_workbench(folder)?;
    workbench.load_waveforms(|| {});
    workbench.wait_waveforms();
    Ok(workbench)
}

impl Workbench {
    pub fn from_studio(studio: Studio) -> Self {
        Self {
            content: content_of(studio.project()),
            seen: (studio.generation(), studio.edits()),
            studio,
            view: ViewState::default(),
            cache: ColumnCache::new(COLUMN_CACHE_COLUMNS),
        }
    }

    pub fn studio(&self) -> &Studio {
        &self.studio
    }

    pub fn project(&self) -> &Project {
        self.studio.project()
    }

    pub fn history(&self) -> &History {
        self.studio.history()
    }

    pub fn editor(&self) -> &Editor {
        self.studio.editor()
    }

    pub fn statuses(&self) -> &BTreeMap<AssetId, AssetStatus> {
        self.studio.statuses()
    }

    fn settled(&mut self, applied: Applied) -> Applied {
        self.follow();
        applied
    }

    pub fn apply(&mut self, action: ArrangementAction, ctx: ViewContext) -> Applied {
        let applied = self.studio.apply(action, ctx);
        self.settled(applied)
    }

    pub fn perform(&mut self, action: AppAction, ctx: ViewContext) -> Applied {
        if action.view_level() {
            let meter = left_meter(self.studio.project(), self.view.viewport);
            self.view
                .apply_key(action, meter, self.content, ctx.width_px);
            return Applied::default();
        }
        let applied = self.studio.perform(action, ctx);
        self.settled(applied)
    }

    pub fn commit(&mut self, command: Command) -> Applied {
        let applied = self.studio.commit(command);
        self.settled(applied)
    }

    pub fn commit_rename(&mut self, name: String) -> Applied {
        let applied = self.studio.commit_rename(name);
        self.settled(applied)
    }

    pub fn cancel_rename(&mut self) {
        self.studio.cancel_rename();
    }

    pub fn take_context_menu(&mut self) -> Option<(ContextTarget, Point)> {
        self.studio.take_context_menu()
    }

    pub fn undo(&mut self) -> Applied {
        let applied = self.studio.undo();
        self.settled(applied)
    }

    pub fn redo(&mut self) -> Applied {
        let applied = self.studio.redo();
        self.settled(applied)
    }

    pub fn set_play_start(&mut self, tick: f64) {
        self.studio.set_play_start(tick);
    }

    pub fn poll(&mut self, now: f64) -> Polled {
        let polled = self.studio.poll(now);
        self.follow();
        polled
    }

    pub fn request(&mut self, request: Request) -> Applied {
        let applied = self.studio.request(request);
        self.follow();
        applied
    }

    pub fn answer(&mut self, choice: Choice) -> Applied {
        let applied = self.studio.answer(choice);
        self.follow();
        applied
    }

    pub fn take_events(&mut self) -> Vec<StudioEvent> {
        self.studio.take_events()
    }

    fn follow(&mut self) {
        let seen = (self.studio.generation(), self.studio.edits());
        if seen == self.seen {
            return;
        }
        if seen.0 != self.seen.0 {
            self.view = ViewState::default();
            self.cache.clear();
        }
        self.seen = seen;
        self.content = content_of(self.studio.project());
    }

    pub fn folder(&self) -> &Path {
        self.studio.folder().unwrap_or(Path::new(""))
    }

    pub fn view_state(&self) -> &ViewState {
        &self.view
    }

    pub fn load_waveforms(&mut self, wake: impl Fn() + Send + 'static) {
        self.studio.start_waveforms_with(wake);
        self.cache.clear();
    }

    pub fn wait_waveforms(&mut self) {
        self.studio.wait_waveforms();
    }

    pub fn waveform_state(&self, asset: AssetId) -> Option<&PyramidState> {
        self.studio.waveform_state(asset)
    }

    pub fn pending_waveforms(&self) -> usize {
        self.studio.pending_waveforms()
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
        self.studio.poll_waveforms();
        self.follow();
        let rows = arrangement_layout(area).rows;
        let width = f64::from(rows.width);
        self.view.fit(self.content, width);
        for action in key_actions(events, ui.wants_keyboard()) {
            self.perform(action, self.context(width));
        }
        if let Some(track) = self.studio.take_reveal() {
            let row = self
                .studio
                .project()
                .tracks()
                .iter()
                .position(|t| t.id == track);
            if let Some(row) = row {
                self.view.reveal_row(row, rows.height);
            }
        }
        let content = self.content;
        let mut waves = Waves {
            studio: &self.studio,
            cache: &mut self.cache,
        };
        let mut view = arrangement_view(
            self.studio.project(),
            self.studio.statuses(),
            &self.view,
            content,
            width,
            &mut waves,
        );
        self.studio.editor().overlay(&mut view);
        let ctx = self.context(width);
        let output = ui.arrangement(area, &view, &mut self.view.state);
        for action in &output.actions {
            self.view.apply(*action, content, width);
            self.apply(*action, ctx);
        }
        output
    }
}
