mod ask;
mod audio;
mod automation;
mod browser;
mod chooser;
mod command_bar;
mod context_selection;
mod devices;
mod dock;
mod export;
mod feedback;
mod graph;
mod launcher;
mod menus;
mod mixer;
mod names;
mod note_clips;
mod notes;
mod panel_grid;
mod prefs;
mod project_settings;
mod record;
mod state;
mod view;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use purloom_core::{
    AssetId, AssetStatus, ClipId, Command, DeviceId, History, Meter, MeterMap, Project, Tempo,
    TempoMap, Tick, TrackId, MAX_TIME,
};
use purloom_gfx::{Point, Rect};
use purloom_ui::theme::{DOCK_HEIGHT, DOCK_TALL};
use purloom_ui::timeline::position_text;
use purloom_ui::views::{
    arrangement_layout, dock_body, header_name_rect, notes_layout, shell_layout_for,
    ArrangementAction, ArrangementOutput, AudioChip, AudioState, AutomationAction, AutomationView,
    BrowserView, ConfirmButton, ConfirmView, ContextTarget, ControlPhase, DetailTab, DeviceAction,
    DevicesView, DockAction, DockBody, DockView, DragPhase, ExportAction, GraphView, LaneLook,
    LauncherAction, LauncherView, LayoutView, MixStrip, MixerAction, MixerView, NoteAction,
    NotesTool, NotesToolSet, NotesView, PageView, PagesAction, PagesView, PanelGrid, RecordView,
    ShellAction, ShellLayout, ShellParts, ShellState, ShellView, StartAction, StartView,
    StatusAction, StatusView, StripView, Tone, TransportAction, TransportView,
};
use purloom_ui::waveform::ColumnCache;
use purloom_ui::{
    Button, ButtonKind, Event, MenuItem, MenuOptions, MenuState, Scroll, TextField, ToastKind, Ui,
    WidgetId,
};

pub use names::{asset_name, display_text, track_color, window_title};
pub use state::ViewState;
pub use view::{arrangement_view, content_of, export_end, left_meter, WaveSource};

use chooser::{start_directory, Chooser, Chosen, Outcome, Purpose};
pub(crate) use command_bar::{opening_key_can_type, opening_pointer_event};
use export::ExportDraft;
use feedback::{Feedback, Report};
use menus::{Command as Menu, Pick};
use project_settings::ProjectSettingsDraft;

use crate::editor::{AppAction, Applied, Editor, Keymap, ViewContext};
use crate::lifecycle::{Choice, DeviceAssetImport, Generation, Intent};
use crate::studio::{
    BrowserId, FolderUse, InputRoute, Need, Polled, PreviewState, Question, RecordingActivity,
    RecordingError, RecordingInputChoices, Request, Services, Studio, StudioEvent,
    SuiteInsertTarget, EVENT_LIMIT,
};
use crate::timeline_map::meters_for_ui;
use crate::waveforms::PyramidState;
use crate::PlaybackState;

const PROJECT_FILE: &str = "project.purloom";
const COLUMN_CACHE_COLUMNS: usize = 1 << 16;
const DIALOG: WidgetId = WidgetId::new("workbench.dialog");
const QUESTION: WidgetId = WidgetId::new("workbench.question");
const CONTEXT: WidgetId = WidgetId::new("workbench.context");
const DEVICE_REPORT: WidgetId = WidgetId::new("workbench.device-replacement-report");
const RENAME: WidgetId = WidgetId::new("workbench.rename");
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    None,
    Question,
    Chooser,
    Export,
    Report,
    Recording,
    ProjectSettings,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameOutput {
    pub changed: bool,
    pub arrangement: Option<ArrangementOutput>,
    pub notes: Option<purloom_ui::views::NotesOutput>,
    pub layout: ShellLayout,
}

enum Overlay {
    Chooser(Box<Chooser>),
    Export(Box<ExportDraft>),
    Report(Report),
    ReplacementReport { report: Report, scroll: Scroll },
    Recording,
    ProjectSettings(Box<ProjectSettingsDraft>),
}

struct ContextMenu {
    state: MenuState,
    items: Vec<MenuItem>,
    picks: Vec<Pick>,
    keep_open: bool,
}

pub struct Workbench {
    studio: Studio,
    keymap: Keymap,
    reported_shortcut_notices: BTreeSet<String>,
    prefs: prefs::PreferenceState,
    command_bar: command_bar::CommandBar,
    content: f64,
    view: ViewState,
    cache: ColumnCache,
    seen: (Generation, u64),
    shell: ShellState,
    feedback: Feedback,
    lost_file_drop: bool,
    overlays: Vec<Overlay>,
    context: Option<ContextMenu>,
    rename: TextField,
    dock: Option<ClipId>,
    tab: Option<Tab>,
    page: Page,
    devices: devices::Devices,
    last_track: Option<TrackId>,
    full: bool,
    browser: browser::Browser,
    note_clips: note_clips::NoteClips,
    note_editor: notes::NoteEditor,
    pending_note_tool: Option<NotesTool>,
    shown_note_tool: NotesTool,
    notes_have_capture: bool,
    audio: audio::AudioEditor,
    suite_request: Option<devices::SuiteRequest>,
    sample_request: Option<DeviceAssetImport>,
    drop_capture: bool,
    focus_dock: bool,
    notes_width: f64,
    automation: automation::Automation,
    automation_width: f64,
    follow: bool,
    last_dir: Option<PathBuf>,
    hovering: usize,
    opening: Option<String>,
    noted_until: Option<f64>,
    shown_chip: Option<(String, Tone)>,
    shown_preview: Option<(AssetId, PreviewState)>,
    touched: u64,
    now: f64,
    last: Option<FrameOutput>,
    had_dialog: bool,
    shown_modal: Option<(Dialog, usize)>,
    backlog: Vec<Event>,
    handed: Vec<StudioEvent>,
    input: record::Input,
    inspector_open: bool,
    inspector_reach: record::Reach,
    recording_failure: Option<record::Failure>,
    gate: Option<record::Gate>,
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

fn format_tempo(bpm: f64) -> String {
    let text = format!("{bpm:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn single_meter(meters: &MeterMap) -> Option<Meter> {
    match meters.entries() {
        [(Tick(0), meter)] => Some(*meter),
        _ => None,
    }
}

fn signature_text(meters: &MeterMap) -> String {
    let first = meters.meter_at(Tick::ZERO);
    let text = format!("{}/{}", first.numerator(), first.denominator());
    match meters.entries().len().saturating_sub(1) {
        0 => text,
        later => format!("{text} +{later}"),
    }
}

fn parse_signature(text: &str) -> Option<Meter> {
    let (beats, unit) = text.split_once('/')?;
    let number = |part: &str| {
        let part = part.trim();
        let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        part.parse::<u8>().ok().filter(|_| digits)
    };
    Meter::new(number(beats)?, number(unit)?).ok()
}

fn grid_label(step: i64, bar: i64) -> String {
    const WHOLE_NOTE: i64 = 3_840;
    if bar > 0 && step >= bar && step % bar == 0 {
        let bars = step / bar;
        return if bars == 1 {
            "1 bar".to_owned()
        } else {
            format!("{bars} bars")
        };
    }
    if step > 0 && WHOLE_NOTE % step == 0 {
        return format!("1/{}", WHOLE_NOTE / step);
    }
    format!("{step} ticks")
}

fn visible_note<'a>(
    note: Option<(&'a str, Tone)>,
    chip: Option<&(String, Tone)>,
) -> Option<(&'a str, Tone)> {
    note.filter(|(text, _)| chip.is_none_or(|(shown, _)| shown.as_str() != *text))
}

fn format_khz(rate: u32) -> String {
    format!("{} kHz", f64::from(rate) / 1000.0)
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn folder_name(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || display_text(&folder.to_string_lossy()),
        |name| display_text(&name.to_string_lossy()),
    )
}

fn tool_id(tool: NotesTool) -> Option<&'static str> {
    AppAction::SetNotesTool(tool).shortcut_id()
}

fn during_notes_tool_change(action: NoteAction) -> bool {
    matches!(
        action,
        NoteAction::SetTool { .. }
            | NoteAction::Draw {
                phase: ControlPhase::Cancel,
                ..
            }
            | NoteAction::Erase {
                phase: ControlPhase::Cancel,
                ..
            }
            | NoteAction::Velocity {
                phase: ControlPhase::Cancel,
                ..
            }
            | NoteAction::Move {
                phase: DragPhase::Cancel,
                ..
            }
            | NoteAction::Resize {
                phase: DragPhase::Cancel,
                ..
            }
            | NoteAction::Zoom { .. }
            | NoteAction::ScrollTimeline { .. }
    )
}

impl Workbench {
    pub fn from_studio(studio: Studio) -> Self {
        Self {
            content: content_of(studio.project()),
            seen: (studio.generation(), studio.edits()),
            studio,
            keymap: Keymap::default(),
            reported_shortcut_notices: BTreeSet::new(),
            prefs: prefs::PreferenceState::default(),
            command_bar: command_bar::CommandBar::default(),
            view: ViewState::default(),
            cache: ColumnCache::new(COLUMN_CACHE_COLUMNS),
            shell: ShellState::default(),
            feedback: Feedback::default(),
            lost_file_drop: false,
            overlays: Vec::new(),
            context: None,
            rename: TextField::default(),
            dock: None,
            tab: None,
            page: Page::default(),
            devices: devices::Devices::new(),
            last_track: None,
            full: false,
            browser: browser::Browser::default(),
            note_clips: note_clips::NoteClips::default(),
            note_editor: notes::NoteEditor::new(),
            pending_note_tool: None,
            shown_note_tool: NotesTool::default(),
            notes_have_capture: false,
            audio: audio::AudioEditor::new(),
            suite_request: None,
            sample_request: None,
            drop_capture: false,
            focus_dock: false,
            notes_width: 0.0,
            automation: automation::Automation::new(),
            automation_width: 0.0,
            follow: true,
            last_dir: None,
            hovering: 0,
            opening: None,
            noted_until: None,
            shown_chip: None,
            shown_preview: None,
            touched: 0,
            now: 0.0,
            last: None,
            had_dialog: false,
            shown_modal: None,
            backlog: Vec::new(),
            handed: Vec::new(),
            input: record::Input::default(),
            inspector_open: true,
            inspector_reach: record::Reach::default(),
            recording_failure: None,
            gate: None,
        }
    }

    pub fn blank(services: Services) -> Self {
        Self::from_studio(Studio::empty(services))
    }

    pub fn studio(&self) -> &Studio {
        &self.studio
    }

    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = keymap;
        for binding in self.keymap.displaced_defaults() {
            let keys = binding.label(cfg!(target_os = "macos"));
            let command = Menu::App(binding.action).definition().map_or_else(
                || binding.action.shortcut_id().unwrap_or("this command"),
                |found| found.label,
            );
            let message = format!(
                "\"{keys}\" is used by your shortcuts file, so \"{command}\" has no default key."
            );
            if self.reported_shortcut_notices.insert(message.clone()) {
                self.feedback.toast(&message, ToastKind::Info, self.now);
                self.feedback.note(message, Tone::Info, self.now);
            }
        }
        if let Some(menu) = &mut self.context {
            let mac = cfg!(target_os = "macos");
            for (item, pick) in menu.items.iter_mut().zip(&menu.picks) {
                if let Some(action) = pick.action() {
                    item.shortcut = menus::shortcut_text(&self.keymap, action, mac);
                }
            }
        }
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

    pub fn dialog(&self) -> Dialog {
        if self.studio.question().is_some() {
            return Dialog::Question;
        }
        match self.overlays.last() {
            None => Dialog::None,
            Some(Overlay::Chooser(_)) => Dialog::Chooser,
            Some(Overlay::Export(_)) => Dialog::Export,
            Some(Overlay::Report(_) | Overlay::ReplacementReport { .. }) => Dialog::Report,
            Some(Overlay::Recording) => Dialog::Recording,
            Some(Overlay::ProjectSettings(_)) => Dialog::ProjectSettings,
        }
    }

    pub fn take_backlog(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.backlog)
    }

    pub(crate) fn take_drop_capture(&mut self) -> bool {
        std::mem::take(&mut self.drop_capture) || self.pending_note_tool.is_some()
    }

    pub(crate) fn tool_change_pending(&self) -> bool {
        self.pending_note_tool.is_some()
    }

    pub fn keep_backlog(&mut self, events: Vec<Event>) {
        self.backlog = events;
    }

    pub fn last_frame(&self) -> Option<&FrameOutput> {
        self.last.as_ref()
    }

    pub fn set_start_directory(&mut self, dir: PathBuf) {
        self.last_dir = Some(dir);
    }

    pub fn following(&self) -> bool {
        self.follow
    }

    pub fn detail(&self) -> Option<ClipId> {
        self.dock.filter(|_| self.tab == Some(Tab::Clip))
    }

    pub fn device_controls(&self) -> Vec<(String, String, bool)> {
        let Some(track) = self.current_track() else {
            return Vec::new();
        };
        let project = self.studio.project();
        let Some(found) = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            return Vec::new();
        };
        let index = self
            .devices
            .active_index(project, track)
            .unwrap_or_default();
        let Some(device) = found.devices.get(index) else {
            return Vec::new();
        };
        devices::control_addrs(&self.studio, device)
            .into_iter()
            .map(|(addr, label)| match addr {
                Some(addr) => {
                    let view = devices::control_view(&self.studio, &addr, &label);
                    (view.label, view.display, view.available)
                }
                None => (label, String::new(), false),
            })
            .collect()
    }

    pub fn device_cells(&self) -> Option<(u16, Vec<(u16, u16)>)> {
        let track = self.current_track()?;
        let project = self.studio.project();
        let found = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)?;
        let index = self
            .devices
            .active_index(project, track)
            .unwrap_or_default();
        devices::panel_cells(found.devices.get(index)?)
    }

    pub fn layout_view(&self) -> Option<LayoutView<'_>> {
        self.devices.layout_view()
    }

    pub fn graph_nodes(&self) -> Vec<purloom_ui::views::NodeView> {
        self.devices.nodes()
    }

    pub fn graph_pan(&self) -> Point {
        self.shell.devices.graph.pan
    }

    pub fn graph_epoch(&self) -> Option<u64> {
        self.devices.model().map(|model| model.epoch)
    }

    pub fn graph_inspector(&self) -> Option<purloom_ui::views::Inspector> {
        self.devices.model().map(|model| model.inspector.clone())
    }

    pub fn graph_catalogue(&self) -> Vec<String> {
        self.devices.model().map_or_else(Vec::new, |model| {
            model
                .catalogue
                .iter()
                .map(|item| item.label.clone())
                .collect()
        })
    }

    pub fn device_action(&mut self, action: DeviceAction) {
        let layout = self.last.as_ref().map(|frame| frame.layout);
        self.devices_action(action, layout);
    }

    pub fn devices_open(&self) -> bool {
        self.tab == Some(Tab::Devices)
    }

    pub fn mixer_strips(&self) -> Vec<MixStrip> {
        mixer::strips(
            &self.studio,
            &self.studio.editor().selection().tracks,
            &self.feedback.tracks,
        )
    }

    pub fn mixer_open(&self) -> bool {
        self.page == Page::Mixer
    }

    pub fn launcher_open(&self) -> bool {
        self.page == Page::Launcher
    }

    fn launcher_action(&mut self, action: LauncherAction) {
        let grid = launcher::Grid::build(&self.studio);
        self.touched += 1;
        match action {
            LauncherAction::Menu { track, scene, at } => {
                self.open_slot_menu(&grid, (track, scene), at);
            }
            other => {
                let applied = launcher::act(&mut self.studio, &grid, other);
                self.after(applied);
            }
        }
    }

    pub fn launcher_rows(&self) -> Vec<u32> {
        let grid = launcher::Grid::build(&self.studio);
        grid.rows.iter().map(|row| row.scene).collect()
    }

    pub fn launcher_scroll(&self) -> (f32, f32) {
        let state = &self.shell.launcher;
        (state.horizontal.offset, state.vertical.offset)
    }

    fn open_slot_menu(&mut self, grid: &launcher::Grid, (track, scene): (u64, u32), at: Point) {
        let Some(slot) = grid.slot(track, scene) else {
            return;
        };
        let occupied = self.studio.project().launcher_slots().contains_key(&slot);
        let selected = self.single_selected_clip();
        let item = |label: &str, enabled: bool| MenuItem {
            label: label.to_owned(),
            shortcut: None,
            enabled,
            checked: None,
            separator_after: false,
        };
        let items = vec![
            item("Copy selected clip here", selected.is_some()),
            item("Copy to arranger at the start marker", occupied),
            item("Clear slot", occupied),
        ];
        let picks = vec![
            Pick::Slot(launcher::SlotPick::CopyIn(
                slot,
                selected.unwrap_or(ClipId(0)),
            )),
            Pick::Slot(launcher::SlotPick::ToArranger(slot)),
            Pick::Slot(launcher::SlotPick::Clear(slot)),
        ];
        let state = MenuState {
            open: true,
            anchor: Rect::new(at.x, at.y, 0.0, 0.0),
            highlighted: None,
        };
        self.context = Some(ContextMenu {
            state,
            items,
            picks,
            keep_open: false,
        });
    }

    fn slot_pick(&mut self, pick: launcher::SlotPick) {
        let start = self.studio.editor().play_start();
        let applied = launcher::pick(&mut self.studio, pick, start);
        self.touched += 1;
        self.after(applied);
    }

    fn mixer_action(&mut self, action: MixerAction, width: f64) {
        match action {
            MixerAction::Arm(row) => {
                let Some(track) = mixer::track_at(self.studio.project(), row) else {
                    return;
                };
                let next = (self.studio.armed_midi_track() != Some(track)).then_some(track);
                let applied = self.studio.arm_midi(next);
                self.touched += 1;
                self.after(applied);
            }
            MixerAction::Devices(row) => {
                let Some(track) = mixer::track_at(self.studio.project(), row) else {
                    return;
                };
                if self.single_selected_track() != Some(track) {
                    self.note_clips.clear();
                }
                self.select_track(track, width);
                self.tab = Some(Tab::Devices);
                self.page = Page::Arrange;
                self.touched += 1;
            }
            other => {
                if let Some(action) = mixer::arrangement_action(other) {
                    self.arrange(action, width);
                }
            }
        }
    }

    pub fn run_menu_item(&mut self, menu: &str, item: &str) -> bool {
        let Some(command) = menus::find(menu, item) else {
            return false;
        };
        let width = self
            .last
            .as_ref()
            .and_then(|frame| frame.arrangement.as_ref())
            .map_or(800.0, |found| f64::from(found.layout.rows.width));
        self.run_menu(command, width);
        true
    }

    pub fn device_gesture_active(&self) -> bool {
        self.devices.holding() || self.shell.devices.holding()
    }

    pub fn toast_count(&self) -> usize {
        self.feedback.toasts.len()
    }

    pub fn status_message(&self) -> Option<String> {
        let audio = self.audio_text();
        visible_note(self.feedback.current_note(self.now), audio.as_ref())
            .map(|(text, _)| text.to_owned())
    }

    pub fn selected_note_clips(&self) -> Vec<ClipId> {
        self.note_clips.selection.iter().copied().collect()
    }

    pub fn selected_notes(&self) -> Vec<purloom_core::NoteId> {
        self.note_editor.selection.iter().copied().collect()
    }

    pub fn notes_gesture_active(&self) -> bool {
        self.note_editor.holding()
    }

    pub fn notes_scroll(&self) -> f32 {
        self.shell.notes.scroll.offset
    }

    pub fn notes_viewport(&self) -> purloom_ui::timeline::Viewport {
        self.note_editor.viewport
    }

    pub fn browser_entries(&self) -> &[crate::studio::BrowserEntry] {
        self.browser.entries()
    }

    pub fn shown_preview(&self) -> Option<(AssetId, PreviewState)> {
        self.shown_preview
    }

    pub fn export_summary(&self) -> Option<&str> {
        self.overlays
            .iter()
            .rev()
            .find_map(|overlay| match overlay {
                Overlay::Export(draft) => Some(draft.summary()),
                _ => None,
            })
    }

    pub fn export_problem(&self) -> Option<&str> {
        self.overlays
            .iter()
            .rev()
            .find_map(|overlay| match overlay {
                Overlay::Export(draft) => draft.problem.as_deref(),
                _ => None,
            })
    }

    pub fn report(&self) -> Option<(&str, &[String])> {
        match self.overlays.last() {
            Some(Overlay::Report(report) | Overlay::ReplacementReport { report, .. }) => {
                Some((&report.title, &report.lines))
            }
            _ => None,
        }
    }

    pub fn title(&self) -> String {
        if !self.studio.is_open() {
            return WAITING_TITLE.to_owned();
        }
        let base = window_title(self.studio.folder());
        if self.studio.is_dirty() {
            format!("{base} *")
        } else {
            base
        }
    }

    pub fn animating(&self) -> bool {
        !self.feedback.toasts.is_empty()
            || self.feedback.meter.moving()
            || (self.mixer_visible() && self.feedback.tracks.active())
            || self.hovering > 0
            || !self.backlog.is_empty()
            || self.noted_until.is_some_and(|until| self.now >= until)
            || self.chip_owed()
            || self.studio.jobs().opening
            || self.studio.preview() != self.shown_preview
            || self.pending_note_tool.is_some()
            || (self.dock_is_notes() && self.note_editor.tool != self.shown_note_tool)
    }

    fn chip_owed(&self) -> bool {
        match (&self.shown_chip, self.audio_text()) {
            (Some(shown), Some(now)) => *shown != now,
            _ => false,
        }
    }

    fn mixer_visible(&self) -> bool {
        self.studio.is_open() && self.page == Page::Mixer && !(self.tab.is_some() && self.full)
    }

    fn metering(&self) -> bool {
        self.mixer_visible()
            && self
                .studio
                .audio()
                .is_some_and(|status| status.state == PlaybackState::Running)
    }

    fn meter_wake(&mut self, now: f64) -> Option<f64> {
        if !self.metering() {
            self.feedback.tracks.clear();
            return None;
        }
        let studio = &self.studio;
        Some(self.feedback.tracks.watch(now, || studio.track_peaks()))
    }

    fn feed_track_meters(&mut self) {
        if !self.mixer_visible() {
            self.feedback.tracks.clear();
            return;
        }
        let readings = self.studio.track_peaks();
        self.feedback.tracks.feed(self.now, &readings);
    }

    fn settled(&mut self, applied: Applied) -> Applied {
        self.follow();
        self.touched += 1;
        applied
    }

    pub fn apply(&mut self, action: ArrangementAction, ctx: ViewContext) -> Applied {
        let notes = &mut self.note_clips.selection;
        let applied = self.studio.apply_with_note_clips(action, ctx, notes);
        self.settled(applied)
    }

    pub fn perform(&mut self, action: AppAction, ctx: ViewContext) -> Applied {
        if let AppAction::SetNotesTool(tool) = action {
            if self.focus_dock
                && self.dock_is_notes()
                && self.dialog() == Dialog::None
                && self.context.is_none()
                && tool != self.pending_note_tool.unwrap_or(self.note_editor.tool)
            {
                if self.notes_have_capture || self.pending_note_tool.is_some() {
                    self.pending_note_tool = Some(tool);
                } else {
                    self.note_editor.tool = tool;
                }
                self.touched += 1;
            }
            return Applied::default();
        }
        if action.view_level() {
            let meter = left_meter(self.studio.project(), self.view.viewport);
            self.view
                .apply_key(action, meter, self.content, ctx.width_px);
            self.touched += 1;
            return Applied::default();
        }
        let notes = &mut self.note_clips.selection;
        let applied = self.studio.perform_with_note_clips(action, ctx, notes);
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

    pub fn recording_input_choices(&mut self) -> RecordingInputChoices {
        self.studio.recording_input_choices()
    }

    pub fn start_recording(
        &mut self,
        generation: Generation,
        track: TrackId,
        route: InputRoute,
    ) -> Result<(), RecordingError> {
        self.touched += 1;
        self.studio.start_recording(generation, track, route)
    }

    pub fn stop_recording(&mut self) -> Result<(), RecordingError> {
        self.touched += 1;
        self.studio.stop_recording()
    }

    pub fn cancel_recording(&mut self) -> bool {
        self.touched += 1;
        self.studio.cancel_recording()
    }

    pub fn poll(&mut self, now: f64) -> Polled {
        self.now = now;
        let mut polled = self.studio.poll(now);
        if self.advance_gate() {
            polled = self.studio.poll(now);
        }
        self.sync_after_poll();
        self.save_due_preferences(now);
        if polled.exit {
            self.flush_preferences();
        }
        let wake_at = self
            .meter_wake(now)
            .into_iter()
            .chain(polled.wake_at)
            .chain(self.noted_until.filter(|until| *until > now))
            .chain(self.preference_deadline())
            .reduce(f64::min);
        Polled {
            wants_frame: polled.wants_frame || self.animating(),
            wake_at,
            ..polled
        }
    }

    fn sync_after_poll(&mut self) {
        self.follow();
        self.pump();
        if !self.studio.jobs().opening {
            self.opening = None;
        }
    }

    pub fn request(&mut self, request: Request) -> Applied {
        let lifecycle = matches!(
            request,
            Request::New { .. } | Request::Open { .. } | Request::Close
        );
        if lifecycle && self.recording_blocks(record::Then::Request(request.clone())) {
            return Applied::default();
        }
        let applied = self.studio.request(request);
        self.follow();
        self.touched += 1;
        self.pump();
        applied
    }

    pub fn answer(&mut self, choice: Choice) -> Applied {
        let applied = self.studio.answer(choice);
        self.follow();
        self.touched += 1;
        self.pump();
        applied
    }

    pub fn take_events(&mut self) -> Vec<StudioEvent> {
        self.pump();
        std::mem::take(&mut self.handed)
    }

    pub fn cancel_export(&mut self) {
        self.studio.cancel_export();
        self.touched += 1;
    }

    pub fn open_in_background(&mut self, folder: PathBuf) {
        self.opening = Some(folder_name(&folder));
        self.remember(&folder);
        self.request(Request::Open { folder });
    }

    pub fn request_close(&mut self) -> bool {
        if self.studio.question().is_some() || self.recording_blocks(record::Then::Close) {
            return false;
        }
        self.overlays.clear();
        self.sample_request = None;
        self.context = None;
        self.request(Request::Close);
        let exit = self.studio.poll(self.now).exit;
        self.sync_after_poll();
        if exit {
            self.flush_preferences();
        }
        exit
    }

    fn follow(&mut self) {
        let seen = (self.studio.generation(), self.studio.edits());
        if seen == self.seen {
            return;
        }
        if seen.0 != self.seen.0 {
            self.drop_capture = true;
            self.command_bar.invalidate();
            self.hovering = 0;
            self.lost_file_drop |= crate::shell_events::InputQueue::Backlog
                .retain_after_replacement(&mut self.backlog);
            self.view = ViewState::default();
            self.cache.clear();
            self.dock = None;
            self.tab = None;
            self.page = Page::default();
            self.shell.mixer = purloom_ui::views::MixerState::default();
            self.shell.launcher = purloom_ui::views::LauncherState::default();
            self.release_automation();
            self.automation.reset();
            self.release_devices();
            self.devices.reset();
            self.last_track = None;
            self.full = false;
            self.context = None;
            self.note_clips = note_clips::NoteClips::default();
            self.note_editor.reset_project();
            self.release_notes_capture();
            self.audio = audio::AudioEditor::new();
            self.shell.audio = AudioState::default();
            self.feedback.meter.clear();
            self.input.clear();
            self.recording_failure = None;
            self.gate = None;
            self.overlays.retain(|overlay| {
                !matches!(
                    overlay,
                    Overlay::Recording
                        | Overlay::ReplacementReport { .. }
                        | Overlay::ProjectSettings(_)
                )
            });
        }
        self.seen = seen;
        self.content = content_of(self.studio.project());
    }

    pub(crate) fn discard_shell_input(&mut self, events: &mut Vec<Event>) {
        if crate::shell_events::InputQueue::Shell.retain_after_replacement(events) {
            self.lost_file_drop = true;
            self.pump();
        }
    }

    pub(crate) fn discard_frame_input(&mut self, events: &[Event]) -> Vec<Event> {
        let mut kept = events.to_vec();
        if crate::shell_events::InputQueue::Backlog.retain_after_replacement(&mut kept) {
            self.lost_file_drop = true;
            self.pump();
        }
        kept
    }

    fn pump(&mut self) {
        let events = self.studio.take_events();
        if events.is_empty() && !self.lost_file_drop {
            return;
        }
        self.recording_events(&events);
        for event in &events {
            if let StudioEvent::SuiteInsertFinished {
                target: SuiteInsertTarget::Track { .. },
                result: Ok(id),
                ..
            } = event
            {
                self.devices.active = Some(*id);
            }
        }
        self.handed.extend(events.iter().cloned());
        let surplus = self.handed.len().saturating_sub(EVENT_LIMIT);
        self.handed.drain(..surplus);
        for report in self.feedback.absorb(events, self.now) {
            self.overlays.push(Overlay::Report(report));
        }
        if std::mem::take(&mut self.lost_file_drop) {
            self.feedback.note(
                "The project changed, so the dropped file was not imported. Drop it again.",
                Tone::Warning,
                self.now,
            );
        }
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

    fn remember(&mut self, folder: &Path) {
        if let Some(parent) = folder.parent().filter(|p| p.is_dir()) {
            self.last_dir = Some(parent.to_path_buf());
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) -> ArrangementOutput {
        self.now = ui.now();
        self.studio.poll_waveforms();
        self.follow();
        let rows = arrangement_layout(area).rows;
        let width = f64::from(rows.width);
        self.view.fit(self.content, width);
        self.reveal(rows.height);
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
        self.note_clips.overlay(&mut view);
        view.playhead = self.playhead();
        let output = ui.arrangement(area, &view, &mut self.view.state);
        for action in &output.actions {
            self.arrange(*action, width);
        }
        self.route_dock_focus(ui, events);
        self.route_keys(ui, events, width);
        self.pump();
        output
    }

    fn reveal(&mut self, rows_height: f32) {
        if let Some(track) = self.studio.take_reveal() {
            let row = self
                .studio
                .project()
                .tracks()
                .iter()
                .position(|t| t.id == track);
            if let Some(row) = row {
                self.view.reveal_row(row, rows_height);
            }
        }
    }

    fn playhead(&self) -> Option<i64> {
        let status = self.studio.audio().filter(|status| status.playing)?;
        Some(status.position.0)
    }

    fn arrange(&mut self, action: ArrangementAction, width: f64) {
        let ctx = self.context(width);
        self.view.apply(action, self.content, width);
        if let Some(handled) = self.note_clips.handle(&mut self.studio, action, &ctx) {
            self.touched += 1;
            if let Some(track) = handled.track {
                self.select_track(track, width);
            }
            if let Some((clip, at)) = handled.menu {
                self.open_context(ContextTarget::Clip(clip.0), at);
            }
            self.after(handled.applied);
            return;
        }
        if replaces_selection(&action, ctx.mac) || self.context_replaces_note_selection(&action) {
            self.note_clips.clear();
        }
        let applied = self.apply(action, ctx);
        if let ArrangementAction::Marquee {
            tick_from,
            tick_to,
            row_from,
            row_to,
            modifiers,
        } = action
        {
            let additive = modifiers.shift || modifiers.primary_for(ctx.mac);
            self.note_clips.marquee(
                &mut self.studio,
                (tick_from, tick_to),
                (row_from, row_to),
                additive,
            );
        }
        self.after(applied);
        if let Some((target, at)) = self.studio.take_context_menu() {
            self.open_context(target, at);
        }
    }

    fn after(&mut self, applied: Applied) {
        if let Some(message) = applied.message.as_deref() {
            self.feedback
                .note(display_text(message), Tone::Warning, self.now);
        }
        let Some(need) = applied.deferred.and_then(Studio::needs) else {
            return;
        };
        self.begin(need);
    }

    fn begin(&mut self, need: Need) {
        if matches!(need, Need::Folder(_)) && self.recording_blocks(record::Then::Need(need)) {
            return;
        }
        let folder = self.studio.folder().map(Path::to_path_buf);
        let start = |last: &Option<PathBuf>, fallback: Option<&Path>| {
            start_directory(last.as_deref().or(fallback))
        };
        match need {
            Need::Folder(FolderUse::New) => {
                let dir = start(&self.last_dir, None);
                self.push_chooser(Purpose::NewProject, &dir, "");
            }
            Need::Folder(FolderUse::Open) => {
                let dir = start(&self.last_dir, None);
                self.push_chooser(Purpose::OpenProject, &dir, "");
            }
            Need::AudioFiles => {
                let dir = start(&self.last_dir, folder.as_deref());
                self.push_chooser(Purpose::ImportAudio, &dir, "");
            }
            Need::ExportTarget => self.begin_export(),
        }
    }

    fn push_chooser(&mut self, purpose: Purpose, dir: &Path, name: &str) {
        self.overlays
            .push(Overlay::Chooser(Box::new(Chooser::new(purpose, dir, name))));
    }

    fn begin_project_media(&mut self) {
        self.touched += 1;
        if let Some(message) = menus::project_media_blocked(&self.studio) {
            self.feedback.note(message, Tone::Warning, self.now);
            return;
        }
        let generation = self.studio.generation();
        let dir = start_directory(self.last_dir.as_deref().or(self.studio.folder()));
        self.push_chooser(Purpose::ProjectMedia(generation), &dir, "");
    }

    fn begin_export(&mut self) {
        let Some(folder) = self.studio.folder().map(Path::to_path_buf) else {
            return;
        };
        let project = self.studio.project();
        let rate = self.studio.audio().and_then(|status| status.rate);
        let end = export_end(project);
        let seconds = rate.and_then(|rate| {
            let map = project.tempo_map().at_rate(rate).ok()?;
            let frames = map.frame_at(end?);
            Some(frames as f64 / f64::from(rate))
        });
        let tempo = format_tempo(project.tempo_map().tempo_at(Tick(0)).bpm());
        let draft = ExportDraft::new(&folder, rate, seconds, end.is_none(), &tempo, project);
        self.overlays.push(Overlay::Export(Box::new(draft)));
    }

    fn open_context(&mut self, target: ContextTarget, at: Point) {
        let notes = matches!(target, ContextTarget::Clip(id)
            if note_clips::NoteClips::owns(self.studio.project(), id));
        let (items, picks) = menus::context_items(
            &self.studio,
            &self.keymap,
            target,
            cfg!(target_os = "macos"),
            notes,
        );
        let state = MenuState {
            open: true,
            anchor: Rect::new(at.x, at.y, 0.0, 0.0),
            highlighted: None,
        };
        self.context = Some(ContextMenu {
            state,
            items,
            picks,
            keep_open: false,
        });
    }

    fn run(&mut self, action: AppAction, width: f64) {
        match action {
            AppAction::OpenCommandBar => {
                self.open_command_bar();
                return;
            }
            AppAction::ProjectSettings => {
                self.begin_project_settings();
                return;
            }
            AppAction::KeyboardShortcuts => {
                let message = crate::editor::shortcut_path().map_or_else(
                    || "The shortcuts.json configuration path is unavailable.".to_owned(),
                    |path| {
                        format!(
                            "Keyboard shortcuts: {}",
                            display_text(&path.to_string_lossy())
                        )
                    },
                );
                self.feedback.note(message, Tone::Info, self.now);
                self.touched += 1;
                return;
            }
            _ => {}
        }
        if let Some(applied) = self
            .audio_keys(action)
            .or_else(|| self.note_keys(action, width))
        {
            self.touched += 1;
            self.after(applied);
            return;
        }
        let ctx = self.context(width);
        let applied = self.perform(action, ctx);
        self.after(applied);
    }

    fn add_note_clip(&mut self, track: Option<TrackId>, start: i64, width: f64) {
        let project = self.studio.project();
        let instrument = project
            .tracks()
            .iter()
            .find(|candidate| notes::has_instrument(project, candidate.id))
            .map(|found| found.id);
        let first = project.tracks().first().map(|found| found.id);
        let chosen = track
            .or_else(|| self.current_track())
            .or(instrument)
            .or(first);
        let Some(track) = chosen else {
            self.feedback.note(
                "Add a track before adding a note clip.",
                Tone::Warning,
                self.now,
            );
            return;
        };
        let env = self.note_env();
        let at = Tick(start.clamp(0, MAX_TIME));
        let meter = project.meter_map().meter_at(at);
        let step = env
            .grid
            .effective(meter.beat().0, meter.bar().0, self.view.viewport.scale);
        let begin = purloom_ui::timeline::snap(at.0, step, &[], env.snap, false).clamp(0, MAX_TIME);
        let length = Tick(meter.bar().0.max(1).min(MAX_TIME - begin).max(1));
        let applied = self.studio.commit(Command::AddNoteClip {
            track,
            start: Tick(begin),
            length,
        });
        self.touched += 1;
        let created = applied
            .changes
            .created
            .first()
            .copied()
            .filter(|_| applied.changed);
        self.after(applied);
        let Some(id) = created.map(ClipId) else {
            return;
        };
        self.select_track(track, width);
        self.note_clips.selection = std::collections::BTreeSet::from([id]);
        self.studio.anchor_on(id);
        self.dock = Some(id);
        self.tab = Some(Tab::Clip);
        self.open_subject();
    }

    fn note_env(&self) -> notes::Env {
        notes::Env {
            snap: self.studio.editor().snap,
            grid: self.view.grid,
            mac: cfg!(target_os = "macos"),
            width: self.notes_width,
        }
    }

    fn dock_is_notes(&self) -> bool {
        self.notes_clip().is_some()
    }

    fn notes_clip(&self) -> Option<ClipId> {
        self.detail()
            .filter(|id| self.studio.project().note_clip(*id).is_some())
    }

    fn release_notes_capture(&mut self) {
        self.drop_capture |= self.notes_have_capture;
        self.focus_dock = false;
        self.pending_note_tool = None;
        self.notes_have_capture = false;
        self.note_editor.cancel_gesture();
        self.reset_notes_view();
    }

    fn reset_notes_view(&mut self) {
        let scroll = self.shell.notes.scroll.offset;
        self.shell.notes = purloom_ui::views::NotesState::default();
        self.shell.notes.scroll.offset = scroll;
    }

    fn current_track(&self) -> Option<TrackId> {
        let project = self.studio.project();
        let exists = |id: TrackId| project.tracks().iter().any(|track| track.id == id);
        if let Some(track) = self.single_selected_track() {
            return Some(track);
        }
        let clip = self
            .single_selected_clip()
            .or(self.dock.filter(|_| self.tab == Some(Tab::Clip)));
        let of_clip = clip.and_then(|id| {
            let audio = project.clips().get(&id).map(|found| found.track);
            audio.or_else(|| project.note_clip(id).map(|found| found.track))
        });
        of_clip.or(self.last_track).filter(|id| exists(*id))
    }

    fn devices_action(&mut self, action: DeviceAction, layout: Option<ShellLayout>) {
        if let DeviceAction::ChipMenu { rack, device, at } = action {
            if let Some(layout) = layout {
                self.open_replacement_menu(rack, DeviceId(device), at, layout);
            }
            return;
        }
        let track = self.current_track();
        if matches!(action, DeviceAction::Select(_) | DeviceAction::Mode(_)) {
            self.release_devices();
        }
        let applied = self.devices.act(&mut self.studio, track, action);
        let flushed = self.devices.flush(&mut self.studio);
        self.touched += 1;
        if let Some(request) = self.devices.take_request() {
            self.begin_suite(request);
        }
        if let Some(target) = self.devices.take_sample() {
            self.begin_sample(target);
        }
        self.after(applied);
        self.after(flushed);
    }

    fn import_sample(&mut self, token: DeviceAssetImport, files: Vec<PathBuf>) {
        let Some(file) = files.into_iter().next() else {
            return;
        };
        let applied = self.studio.import_device_asset(token, file);
        self.after(applied);
    }

    fn use_sample(&mut self) {
        self.touched += 1;
        let Some(asset) = self.browser.chosen_asset() else {
            self.feedback
                .note("Pick a project audio file first.", Tone::Warning, self.now);
            return;
        };
        let Some((id, slot)) = self.devices.sample_target() else {
            self.feedback.note(
                "Select a sampler module in the graph first.",
                Tone::Warning,
                self.now,
            );
            return;
        };
        let applied = self.studio.commit(Command::SetDeviceAsset {
            id,
            slot,
            asset: Some(asset),
        });
        self.after(applied);
    }

    fn begin_sample(&mut self, target: (DeviceId, purloom_core::ParamKey)) {
        let (device, slot) = target;
        let generation = self.studio.generation();
        let token = match self
            .studio
            .begin_device_asset_import(generation, device, slot)
        {
            Ok(token) => token,
            Err(text) => {
                self.feedback
                    .note(display_text(&text), Tone::Warning, self.now);
                return;
            }
        };
        let folder = self.studio.folder().map(Path::to_path_buf);
        let dir = start_directory(self.last_dir.as_deref().or(folder.as_deref()));
        self.sample_request = Some(token);
        self.push_chooser(Purpose::ImportAudio, &dir, "");
    }

    fn begin_suite(&mut self, request: devices::SuiteRequest) {
        let folder = self.studio.folder().map(Path::to_path_buf);
        let dir = start_directory(self.last_dir.as_deref().or(folder.as_deref()));
        let (purpose, name) = match request {
            devices::SuiteRequest::Save(id) => {
                let device = self.studio.project().device(id);
                let title = device.map(devices::device_name).unwrap_or_default();
                let slug: String = title
                    .to_lowercase()
                    .chars()
                    .map(|c| if c.is_alphanumeric() { c } else { '-' })
                    .collect();
                (
                    Purpose::SaveSuite,
                    format!("{slug}.{}", chooser::SUITE_EXTENSION),
                )
            }
            _ => (Purpose::OpenSuite, String::new()),
        };
        self.suite_request = Some(request);
        self.push_chooser(purpose, &dir, &name);
    }

    fn note_keys(&mut self, action: AppAction, width: f64) -> Option<Applied> {
        if action == AppAction::Escape {
            let dragging = self.automation.holding() || self.shell.automation.holding();
            self.release_devices();
            if dragging {
                self.release_automation();
                return Some(Applied::default());
            }
        }
        if self.focus_dock
            && self.tab == Some(Tab::Automation)
            && action == AppAction::DeleteSelection
        {
            let track = self.current_track();
            if let Some(applied) = self.automation.key_delete(&mut self.studio, track) {
                return Some(applied);
            }
        }
        if self.focus_dock && self.dock_is_notes() {
            let env = self.note_env();
            if let Some(applied) = self.note_editor.key(&mut self.studio, action, &env) {
                return Some(applied);
            }
        }
        if action == AppAction::DeleteSelection && self.focus_dock && self.tab.is_some() {
            return Some(Applied::default());
        }
        let ctx = self.context(width);
        self.note_clips.perform(&mut self.studio, action, &ctx)
    }

    fn shown_tools(&self) -> NotesToolSet {
        let hidden = self.preferences().notes_tools_hidden().unwrap_or_default();
        NotesTool::ALL
            .into_iter()
            .fold(NotesToolSet::NONE, |shown, tool| {
                let hide = tool_id(tool).is_some_and(|id| hidden.iter().any(|found| found == id));
                shown.with(tool, !hide)
            })
    }

    fn toggle_tool_shown(&mut self, tool: NotesTool) {
        let shown = self.shown_tools();
        let next = shown.with(tool, !shown.contains(tool));
        if next.count() == 0 {
            return;
        }
        let known = |id: &str| {
            NotesTool::ALL
                .into_iter()
                .any(|tool| tool_id(tool) == Some(id))
        };
        let unknown = self
            .preferences()
            .notes_tools_hidden()
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !known(id));
        let ids: Vec<String> = NotesTool::ALL
            .into_iter()
            .filter(|tool| !next.contains(*tool))
            .filter_map(tool_id)
            .map(str::to_owned)
            .chain(unknown)
            .collect();
        self.edit_preferences(|preferences| preferences.set_notes_tools_hidden(&ids));
        self.touched += 1;
    }

    fn open_tool_menu(&mut self, anchor: Rect) {
        let mac = cfg!(target_os = "macos");
        let (items, picks) = menus::tool_items(&self.keymap, self.shown_tools(), mac);
        self.context = Some(ContextMenu {
            state: MenuState {
                open: true,
                anchor,
                highlighted: None,
            },
            items,
            picks,
            keep_open: true,
        });
        self.touched += 1;
    }

    fn notes_action(&mut self, action: NoteAction) {
        if let NoteAction::CustomizeTools { anchor } = action {
            self.open_tool_menu(anchor);
            return;
        }
        if matches!(
            action,
            NoteAction::Erase {
                phase: ControlPhase::Instant,
                ..
            }
        ) {
            self.focus_dock = true;
        }
        match action {
            NoteAction::Draw { phase, .. } | NoteAction::Erase { phase, .. }
                if !self.focus_dock && phase != ControlPhase::Cancel =>
            {
                return;
            }
            NoteAction::DrawMarquee { .. } if !self.focus_dock => return,
            _ => {}
        }
        let env = self.note_env();
        let applied = self.note_editor.act(&mut self.studio, action, &env);
        self.touched += 1;
        self.after(applied);
    }

    fn open_subject(&mut self) {
        match self.dock {
            Some(id) if self.studio.project().note_clip(id).is_some() => {
                self.note_editor.open(self.studio.project(), id);
            }
            _ => self.note_editor.close(),
        }
    }

    fn run_menu(&mut self, command: Menu, width: f64) {
        match command {
            Menu::AddProjectMedia => self.begin_project_media(),
            Menu::App(action) => self.run(action, width),
            Menu::AddNoteClip => {
                let start = self.studio.editor().play_start().0;
                self.add_note_clip(None, start, width);
            }
            Menu::Quit => {
                let _ = self.request_close();
            }
            Menu::ToggleFollow => {
                self.follow = !self.follow;
                self.touched += 1;
            }
            Menu::ToggleBrowser => {
                self.browser.open = !self.browser.open;
                self.touched += 1;
            }
            Menu::ToggleInspector => {
                self.inspector_open = !self.inspector_open;
                self.touched += 1;
            }
            Menu::RestartAudio => {
                let applied = self.studio.restart_audio();
                self.touched += 1;
                self.after(applied);
            }
            Menu::Tempo => self.focus_tempo(),
            Menu::CustomizeTools => {
                let strip = self
                    .last
                    .as_ref()
                    .and_then(|frame| frame.notes.as_ref())
                    .map(|notes| notes.tools_strip)
                    .filter(|strip| strip.width > 0.0 && strip.height > 0.0);
                if let Some(anchor) = strip.filter(|_| self.dock_is_notes()) {
                    self.open_tool_menu(anchor);
                }
            }
        }
    }

    fn transport(&mut self, action: TransportAction, width: f64) {
        match action {
            TransportAction::Undo => self.run(AppAction::Undo, width),
            TransportAction::Redo => self.run(AppAction::Redo, width),
            TransportAction::PlayStop => self.run(AppAction::PlayStop, width),
            TransportAction::Stop => self.run(AppAction::StopOrHome, width),
            TransportAction::Record => self.toggle_recording(),
            TransportAction::DiscardRecording => self.discard_recording(),
            TransportAction::ToggleLoop => self.run(AppAction::ToggleLoop, width),
            TransportAction::ToggleFollow => self.run_menu(Menu::ToggleFollow, width),
            TransportAction::ToggleSnap => self.run(AppAction::ToggleSnap, width),
            TransportAction::GridFiner => self.run(AppAction::GridFiner, width),
            TransportAction::GridCoarser => self.run(AppAction::GridCoarser, width),
            TransportAction::ToggleAdaptiveGrid => {
                self.run(AppAction::ToggleAdaptiveGrid, width);
            }
            TransportAction::SetTempo {
                text,
                project_generation,
            } => self.set_tempo(&text, Generation(project_generation)),
            TransportAction::SetSignature {
                text,
                project_generation,
            } => self.set_signature(&text, Generation(project_generation)),
        }
    }

    pub fn set_tempo(&mut self, text: &str, generation: Generation) {
        const BAD: &str = "Tempo must be a number from 10 to 999.";
        const STALE: &str = "The project changed, so the tempo was not applied.";
        if !self.studio.is_open() || generation != self.studio.generation() {
            self.feedback.note(STALE, Tone::Warning, self.now);
            return;
        }
        let parsed = text.trim().replace(',', ".").parse::<f64>().ok();
        let milli = parsed
            .filter(|bpm| bpm.is_finite())
            .map(|bpm| (bpm * 1_000.0).round());
        let Some(tempo) = milli
            .filter(|milli| (10_000.0..=999_000.0).contains(milli))
            .and_then(|milli| Tempo::from_milli_bpm(milli as u32).ok())
        else {
            self.feedback.note(BAD, Tone::Warning, self.now);
            return;
        };
        let current = self.studio.project().tempo_map();
        if current.tempo_at(Tick(0)) == tempo {
            return;
        }
        let later: Vec<(Tick, Tempo)> = current.changes().skip(1).collect();
        let Ok(tempo_map) = TempoMap::new(tempo, &later) else {
            self.feedback.note(BAD, Tone::Warning, self.now);
            return;
        };
        let applied = self.commit(Command::SetTempoMap { tempo_map });
        self.after(applied);
    }

    pub fn set_signature(&mut self, text: &str, generation: Generation) {
        const BAD: &str =
            "Time signature needs 1 to 255 beats over 1, 2, 4, 8, 16 or 32, like 3/4.";
        const STALE: &str = "The project changed, so the time signature was not applied.";
        const SEVERAL: &str =
            "This project has several time signatures and keeps them as they are.";
        if !self.studio.is_open() || generation != self.studio.generation() {
            self.feedback.note(STALE, Tone::Warning, self.now);
            return;
        }
        let Some(current) = single_meter(self.studio.project().meter_map()) else {
            self.feedback.note(SEVERAL, Tone::Warning, self.now);
            return;
        };
        let Some(wanted) = parse_signature(text) else {
            self.feedback.note(BAD, Tone::Warning, self.now);
            return;
        };
        if wanted == current {
            return;
        }
        let Ok(meter_map) = MeterMap::new(&[(Tick::ZERO, wanted)]) else {
            self.feedback.note(BAD, Tone::Warning, self.now);
            return;
        };
        let applied = self.commit(Command::SetMeterMap { meter_map });
        if applied.changed {
            let done = format!(
                "Time signature set to {}/{}.",
                wanted.numerator(),
                wanted.denominator()
            );
            self.feedback.note(done, Tone::Info, self.now);
        }
        self.after(applied);
    }

    fn shell_action(&mut self, action: ShellAction, width: f64, layout: ShellLayout) {
        match action {
            ShellAction::Menu { menu, item } => {
                if let Some(command) = menus::command_at(menu, item) {
                    self.run_menu(command, width);
                }
            }
            ShellAction::Transport(action) => self.transport(action, width),
            ShellAction::Arrangement(action) => self.arrange(action, width),
            ShellAction::OpenClip(clip) => {
                let id = ClipId(clip);
                let project = self.studio.project();
                if project.clips().contains_key(&id) || project.note_clip(id).is_some() {
                    self.dock = Some(id);
                    self.tab = Some(Tab::Clip);
                    self.open_subject();
                    self.touched += 1;
                }
            }
            ShellAction::Start(StartAction::New) => self.run(AppAction::NewProject, width),
            ShellAction::Start(StartAction::Open) => self.run(AppAction::OpenProject, width),
            ShellAction::Pages(action) => self.pages(action),
            ShellAction::Inspector(action) => self.inspector_action(action),
            ShellAction::Browser(action) => self.browse(action, width),
            ShellAction::Dock(DockAction::Close) => {
                self.dock = None;
                self.tab = None;
                self.full = false;
                self.note_editor.close();
                self.touched += 1;
            }
            ShellAction::Mixer(action) => self.mixer_action(action, width),
            ShellAction::Launcher(action) => self.launcher_action(action),
            ShellAction::Dock(DockAction::Audio(action)) => self.audio_action(action),
            ShellAction::Dock(DockAction::Notes(action)) => self.notes_action(action),
            ShellAction::Dock(DockAction::Automation(action)) => self.automation_action(action),
            ShellAction::Dock(DockAction::Devices(action)) => {
                self.devices_action(action, Some(layout))
            }
            ShellAction::Dock(DockAction::Expand) => {
                self.full = !self.full;
                self.touched += 1;
            }
            ShellAction::Status(StatusAction::CancelJob) => self.cancel_export(),
            ShellAction::Pin(_) => {}
        }
    }

    fn pages(&mut self, action: PagesAction) {
        match action {
            PagesAction::Page(index) => {
                self.page = match index {
                    1 => Page::Mixer,
                    2 => Page::Launcher,
                    _ => Page::Arrange,
                };
                self.touched += 1;
            }
            PagesAction::Detail(index) => {
                let wanted = match index {
                    0 => Tab::Clip,
                    1 => Tab::Devices,
                    _ => Tab::Automation,
                };
                if self.tab == Some(wanted) {
                    self.tab = None;
                    self.full = false;
                    if wanted == Tab::Clip {
                        self.dock = None;
                        self.note_editor.close();
                    }
                } else if wanted == Tab::Clip {
                    let clip = self.dock.or_else(|| self.single_selected_clip());
                    if clip.is_some() {
                        self.dock = clip;
                        self.tab = Some(Tab::Clip);
                        self.open_subject();
                    }
                } else if self.current_track().is_some() {
                    self.tab = Some(wanted);
                }
                self.touched += 1;
            }
            PagesAction::Browser => {
                self.browser.open = !self.browser.open;
                self.touched += 1;
            }
        }
    }

    fn browse(&mut self, action: purloom_ui::views::BrowserAction, width: f64) {
        if let purloom_ui::views::BrowserAction::Ask {
            query,
            previous_focus,
        } = action
        {
            if self.studio.is_open() && !query.is_empty() {
                self.open_ask(ask::Ask::BrowserSearch { question: query }, previous_focus);
            }
            return;
        }
        if action == purloom_ui::views::BrowserAction::SuiteFile {
            self.touched += 1;
            match self.single_selected_track() {
                Some(track) => {
                    let count = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|candidate| candidate.id == track)
                        .map_or(0, |found| found.devices.len());
                    self.begin_suite(devices::SuiteRequest::Insert(track, count));
                }
                None => {
                    let text = "Select a track to put the suite on.";
                    self.feedback.note(text, Tone::Warning, self.now);
                }
            }
            return;
        }
        if let purloom_ui::views::BrowserAction::UseSample(index) = action {
            self.browser.act(
                purloom_ui::views::BrowserAction::UseSample(index),
                &mut self.studio,
            );
            self.use_sample();
            return;
        }
        if let purloom_ui::views::BrowserAction::Preview(index) = action {
            self.touched += 1;
            let entry = self
                .browser
                .entries()
                .get(index)
                .map(|entry| entry.id.clone());
            let applied = match entry {
                Some(BrowserId::Asset(asset)) => self.studio.preview_asset(asset),
                _ => Applied {
                    message: Some("The browser entry no longer exists.".to_owned()),
                    ..Applied::default()
                },
            };
            self.after(applied);
            return;
        }
        if action == purloom_ui::views::BrowserAction::StopPreview {
            self.touched += 1;
            self.studio.stop_preview();
            return;
        }
        let Some(index) = self.browser.act(action, &mut self.studio) else {
            self.touched += 1;
            return;
        };
        let track = self.single_selected_track();
        let start = self.studio.editor().play_start();
        let inserted = self.browser.insert(&mut self.studio, index, track, start);
        self.touched += 1;
        if let Some(created) = inserted.track {
            self.note_clips.clear();
            self.select_track(created, width);
        }
        self.after(inserted.applied);
    }

    fn single_selected_track(&self) -> Option<TrackId> {
        let tracks = &self.studio.editor().selection().tracks;
        if tracks.len() == 1 {
            tracks.iter().next().copied()
        } else {
            None
        }
    }

    fn single_selected_clip(&self) -> Option<ClipId> {
        let project = self.studio.project();
        let audio = self
            .studio
            .editor()
            .selection()
            .clips
            .iter()
            .copied()
            .filter(|id| project.clips().contains_key(id));
        let notes = self
            .note_clips
            .selection
            .iter()
            .copied()
            .filter(|id| project.note_clip(*id).is_some());
        let mut chosen = audio.chain(notes);
        let only = chosen.next()?;
        chosen.next().is_none().then_some(only)
    }

    fn select_track(&mut self, track: TrackId, width: f64) {
        let row = self
            .studio
            .project()
            .tracks()
            .iter()
            .position(|candidate| candidate.id == track);
        if let Some(track) = row {
            let ctx = self.context(width);
            let click = ArrangementAction::ClickTrack {
                track,
                modifiers: purloom_ui::Modifiers::default(),
            };
            self.apply(click, ctx);
        }
    }

    fn dock_height(&self) -> f32 {
        if self.dock_is_notes()
            || self.audio_open()
            || matches!(self.tab, Some(Tab::Devices | Tab::Automation))
        {
            DOCK_TALL
        } else {
            DOCK_HEIGHT
        }
    }

    fn shell_parts(&self, open: bool, dock: bool) -> ShellParts {
        ShellParts {
            transport: open,
            pages: open,
            inspector: open && self.inspector_open,
            browser: open && self.browser.open,
            dock: dock.then(|| self.dock_height()),
            full: dock && self.full,
        }
    }

    fn in_dock(&self, at: Point) -> bool {
        let Some(frame) = &self.last else {
            return false;
        };
        let layout = frame.layout;
        layout.dock.contains(at) || (self.full && self.tab.is_some() && layout.page.contains(at))
    }

    fn route_dock_focus(&mut self, ui: &Ui, events: &[Event]) {
        if self.dialog() != Dialog::None || self.context.is_some() || self.command_bar.is_open() {
            return;
        }
        for event in events {
            match event {
                Event::PointerPressed { at, .. }
                | Event::ButtonPressed {
                    button: Button::Primary,
                    at,
                    ..
                } if !ui.keeps_focus_at(*at) => {
                    self.focus_dock = self.in_dock(*at);
                }
                _ => {}
            }
        }
    }

    fn route_keys(&mut self, ui: &Ui, events: &[Event], width: f64) {
        if self.dialog() != Dialog::None || self.context.is_some() || self.command_bar.is_open() {
            return;
        }
        for (index, event) in events.iter().enumerate() {
            let blocked = !ui.keyboard_free_at(index);
            if let Some(action) = self.keymap.action_for_event(event, blocked) {
                let usable = self.studio.is_open() || action.works_without_project();
                if usable {
                    self.run(action, width);
                    if action == AppAction::OpenCommandBar
                        && self.command_bar.is_open()
                        && opening_key_can_type(event)
                    {
                        self.command_bar.pair_text();
                    }
                }
            }
        }
    }

    fn release_devices(&mut self) {
        if self.devices.holding() || self.shell.devices.holding() {
            self.drop_capture = true;
        }
        self.devices.abandon();
        self.shell.devices.release();
    }

    fn release_automation(&mut self) {
        if self.automation.holding() || self.shell.automation.holding() {
            self.drop_capture = true;
        }
        self.automation.release();
        self.shell.automation.release();
    }

    fn guard_devices(&mut self, open: bool, layout: &purloom_ui::views::ShellLayout) {
        let drawn = if self.full && self.tab.is_some() {
            layout.page
        } else {
            layout.dock
        };
        let room = drawn.width > 0.0 && drawn.height > 0.0;
        if !(open && room && self.tab == Some(Tab::Devices)) {
            self.release_devices();
        }
        if !(open && room && self.tab == Some(Tab::Automation)) {
            self.release_automation();
        }
        let flushed = self.devices.flush(&mut self.studio);
        if flushed.changed {
            self.touched += 1;
        }
        self.after(flushed);
    }

    fn drops(&mut self, events: &[Event]) {
        for event in events {
            if self.dialog() != Dialog::None {
                break;
            }
            match event {
                Event::FilesHovered(paths) => self.hovering = paths.len(),
                Event::FilesCancelled => self.hovering = 0,
                Event::FilesDropped(paths) => {
                    self.hovering = 0;
                    self.drop_files(paths);
                }
                _ => {}
            }
        }
        if self.dialog() != Dialog::None {
            self.hovering = 0;
        }
    }

    pub fn drop_files(&mut self, paths: &[PathBuf]) {
        match paths {
            [] => {}
            [folder] if folder.join(PROJECT_FILE).is_file() => {
                self.open_in_background(folder.clone());
            }
            files => {
                self.request(Request::Import {
                    files: files.to_vec(),
                });
            }
        }
    }

    pub fn frame(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) -> FrameOutput {
        self.now = ui.now();
        self.show_preference_notices();
        let modal = self.command_bar.begin_frame();
        let before = self.touched;
        self.studio.poll_waveforms();
        self.follow();
        if self.context.as_ref().is_some_and(|menu| menu.keep_open) && !self.dock_is_notes() {
            self.context = None;
        }
        let open = self.studio.is_open();
        let dock_clip = self
            .dock
            .filter(|_| self.tab == Some(Tab::Clip))
            .filter(|id| {
                let project = self.studio.project();
                project.clips().contains_key(id) || project.note_clip(*id).is_some()
            });
        if self.tab == Some(Tab::Clip) && dock_clip.is_none() {
            if self
                .last
                .as_ref()
                .is_some_and(|frame| frame.notes.is_some())
            {
                self.release_notes_capture();
            }
            self.dock = None;
            self.tab = None;
            self.full = false;
            self.note_editor.close();
        }
        if let Some(track) = self.current_track() {
            self.last_track = Some(track);
        }
        self.note_clips.prune(self.studio.project());
        self.note_editor.prune(self.studio.project());
        if open && self.browser.open {
            self.browser.refresh(&self.studio);
        }
        self.end_unreachable_preview(open);
        let layout = shell_layout_for(area, self.shell_parts(open, self.tab.is_some()));
        self.inspector_reach = self.reach_of(area, open);
        self.guard_devices(open, &layout);
        self.guard_audio(open, &layout);
        let width = f64::from(arrangement_layout(layout.page).rows.width);
        self.view.fit(self.content, width);
        self.hold_playhead(width);
        self.reveal(arrangement_layout(layout.page).rows.height);
        if self.studio.audio().is_some() {
            let peaks = self.studio.take_peaks();
            self.feedback.meter.feed(self.now, peaks);
        }
        self.feed_track_meters();
        let finishing_tool_change = self.pending_note_tool.is_some();
        let output = self.paint(ui, area, dock_clip, open, width);
        self.shown_note_tool = self.note_editor.tool;
        let arrangement = output.arrangement.clone();
        let notes = output.notes.clone();
        let shown_clip = dock_clip.filter(|_| notes.is_some());
        if !modal {
            self.route_dock_focus(ui, events);
        }
        self.notes_have_capture = shown_clip.is_some() && ui.notes_grid_or_lane_has_capture();
        let mut button_tool = None;
        for action in output.actions {
            if let ShellAction::Dock(DockAction::Notes(note_action)) = action {
                if shown_clip != self.notes_clip()
                    || (finishing_tool_change && !during_notes_tool_change(note_action))
                {
                    continue;
                }
                if let NoteAction::SetTool { tool } = note_action {
                    button_tool = Some(tool);
                    continue;
                }
            }
            self.shell_action(action, width, layout);
        }
        if shown_clip.is_some() && shown_clip != self.notes_clip() {
            self.release_notes_capture();
        } else if let Some(tool) = button_tool {
            self.perform(AppAction::SetNotesTool(tool), self.context(width));
        }
        if modal {
            self.command_bar_pass(ui, layout.transport.bottom(), events, width);
        } else {
            self.drops(events);
        }
        self.overlay_pass(ui, layout, width, modal);
        if !modal {
            self.route_keys(ui, events, width);
        }
        self.pump();
        if finishing_tool_change {
            if let Some(tool) = self.pending_note_tool.take() {
                self.note_editor.tool = tool;
                self.touched += 1;
            }
        } else if self.pending_note_tool.is_some() {
            ui.cancel_capture();
        }
        if std::mem::take(&mut self.drop_capture) {
            ui.cancel_capture();
        }
        self.sync_preferences();
        let frame = FrameOutput {
            changed: self.touched != before,
            arrangement,
            notes,
            layout,
        };
        self.last = Some(frame.clone());
        frame
    }

    fn end_unreachable_preview(&mut self, open: bool) {
        let Some((asset, _)) = self.studio.preview() else {
            return;
        };
        let listed = open
            && self.browser.open
            && self
                .browser
                .entries()
                .iter()
                .any(|entry| entry.id == BrowserId::Asset(asset));
        if !listed {
            self.studio.stop_preview();
            self.touched += 1;
        }
    }

    fn hold_playhead(&mut self, width: f64) {
        if !self.follow {
            return;
        }
        if let Some(status) = self.studio.audio().filter(|status| status.playing) {
            let tick = status.position.0 as f64;
            self.view.viewport = self.view.viewport.follow(tick, width);
        }
    }

    fn command_toggles(&self) -> menus::Toggles {
        menus::Toggles {
            adaptive_grid: self.view.grid.adaptive,
            snap: self.studio.editor().snap.enabled,
            follow: self.follow,
            looping: self.studio.editor().loop_enabled(),
            browser: self.browser.open,
            inspector: self.inspector_open,
            notes_selected: !self.note_clips.is_clear(),
            notes_tools: self.focus_dock && self.dock_is_notes(),
            notes_dock: self.dock_is_notes(),
        }
    }

    fn paint(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        dock_clip: Option<ClipId>,
        open: bool,
        width: f64,
    ) -> purloom_ui::views::ShellOutput {
        let mac = cfg!(target_os = "macos");
        let key_texts: Vec<Option<String>> = NotesTool::ALL
            .into_iter()
            .map(|tool| menus::shortcut_text(&self.keymap, AppAction::SetNotesTool(tool), mac))
            .collect();
        let tool_keys: Vec<Option<&str>> = key_texts.iter().map(Option::as_deref).collect();
        let inspector = self.inspector_data(open);
        let activity = self.studio.recording_activity();
        let record_elapsed = match activity {
            RecordingActivity::Active(status) => {
                record::elapsed_text(status.frames, status.sample_rate)
            }
            _ => String::new(),
        };
        let toggles = self.command_toggles();
        let menus = menus::build(&self.studio, &self.keymap, toggles, mac);
        let project_name = if open {
            folder_name(self.studio.folder().unwrap_or(Path::new("")))
        } else {
            String::new()
        };
        let layout = shell_layout_for(area, self.shell_parts(open, self.tab.is_some()));
        let full = open && self.tab.is_some() && self.full;
        let content = self.content;
        let note_dock = dock_clip
            .filter(|id| self.studio.project().note_clip(*id).is_some())
            .and_then(|id| self.note_dock(id, &layout, full));
        let device_dock = (self.tab == Some(Tab::Devices)).then(|| self.device_dock());
        let automation_dock =
            (self.tab == Some(Tab::Automation)).then(|| self.automation_dock(&layout, full));
        let dock = self.audio_dock(dock_clip, &layout, full);
        let mut arrangement = {
            let mut waves = Waves {
                studio: &self.studio,
                cache: &mut self.cache,
            };
            arrangement_view(
                self.studio.project(),
                self.studio.statuses(),
                &self.view,
                content,
                width,
                &mut waves,
            )
        };
        self.studio.editor().overlay(&mut arrangement);
        self.note_clips.overlay(&mut arrangement);
        arrangement.playhead = self.playhead();
        let audio_preview = self.audio_preview(&arrangement);
        let texts = self.transport_texts(&arrangement);
        let jobs = self.studio.jobs();
        let busy = self.busy_text(jobs);
        let audio = self.audio_text();
        let note = visible_note(self.feedback.current_note(self.now), audio.as_ref());
        self.noted_until = note.and(self.feedback.note_deadline());
        let primary = if mac { "Cmd" } else { "Ctrl" };
        let opening = self.opening.as_deref().filter(|_| jobs.opening);
        let details = [
            DetailTab {
                label: "Clip",
                active: self.tab == Some(Tab::Clip),
                enabled: self.dock.is_some() || self.single_selected_clip().is_some(),
            },
            DetailTab {
                label: "Devices",
                active: self.tab == Some(Tab::Devices),
                enabled: self.current_track().is_some(),
            },
            DetailTab {
                label: "Automation",
                active: self.tab == Some(Tab::Automation),
                enabled: self.current_track().is_some(),
            },
        ];
        let selected_track = self.single_selected_track();
        let track_name = selected_track.and_then(|id| {
            let tracks = self.studio.project().tracks();
            tracks
                .iter()
                .find(|track| track.id == id)
                .map(|track| names::track_name(&track.name))
        });
        self.shown_preview = self.studio.preview();
        let start_notice = self.studio.take_preview_start_notice(self.now);
        let browser_rows = self.browser.rows(
            self.shown_preview,
            self.studio.generation(),
            self.studio.preview_request(),
        );
        let browser_target = self
            .browser
            .target_text(selected_track.zip(track_name.as_deref()));
        let dock_view = match (&dock, &note_dock) {
            (Some(data), _) => Some(DockView {
                title: &data.data.title,
                color: data.data.color,
                body: DockBody::Audio(data.view(&audio_preview)),
                height: DOCK_TALL,
                expanded: full,
            }),
            (None, Some(data)) => Some(DockView {
                title: &data.title,
                color: data.color,
                body: DockBody::Notes(NotesView {
                    notes: &data.looks,
                    clip: data.clip,
                    viewport: self.note_editor.viewport,
                    content_ticks: data.content,
                    meters: &data.meters,
                    grid_step: data.step,
                    playhead: data.playhead,
                    color: data.color,
                    hint: data.hint,
                    tools: self
                        .note_editor
                        .view_tools(self.studio.editor().snap.enabled, self.shown_tools()),
                    tool_keys: &tool_keys,
                }),
                height: DOCK_TALL,
                expanded: full,
            }),
            (None, None) => device_dock
                .as_ref()
                .map(|data| DockView {
                    title: &data.title,
                    color: data.color,
                    body: DockBody::Devices(DevicesView {
                        mode: data.shown.mode,
                        graph: data.shown.graph.as_ref().map(|model| GraphView {
                            nodes: &model.nodes,
                            wires: &model.wires,
                            inspector: &model.inspector,
                            catalogue: &model.catalogue,
                            assets: &model.assets,
                            epoch: model.epoch,
                        }),
                        layout: data.shown.layout.as_ref().map(|model| LayoutView {
                            slots: &model.slots,
                            spare: &model.spare,
                            has_panel: model.has_panel,
                            columns: model.columns,
                            editable: model.editable,
                        }),
                        grid: data.shown.grid.as_ref().map(|(columns, cells)| PanelGrid {
                            columns: *columns,
                            cells,
                        }),
                        can_edit: data.shown.can_edit,
                        color: data.color,
                        rack: data.rack,
                        chain: &data.shown.chain,
                        name: &data.shown.name,
                        enabled: data.shown.enabled,
                        position: data.shown.position,
                        controls: &data.shown.controls,
                        presets: &data.shown.presets,
                        empty: data.shown.empty.as_deref(),
                    }),
                    height: DOCK_TALL,
                    expanded: full,
                })
                .or_else(|| {
                    automation_dock.as_ref().map(|data| DockView {
                        title: &data.title,
                        color: data.color,
                        body: DockBody::Automation(AutomationView {
                            targets: &data.shown.targets,
                            lane: data.shown.lane.then_some(LaneLook {
                                points: &data.shown.points,
                                base_unit: data.shown.base_unit,
                                base_text: &data.shown.base_text,
                                top: &data.shown.top,
                                bottom: &data.shown.bottom,
                            }),
                            viewport: self.automation.viewport,
                            content_ticks: data.content,
                            meters: &data.meters,
                            grid_step: data.step,
                            playhead: self.playhead(),
                            color: data.color,
                        }),
                        height: DOCK_TALL,
                        expanded: full,
                    })
                }),
        };
        let strips = self.mixer_strips();
        let mixer_view = MixerView {
            strips: &strips,
            master: self.studio.audio().map(|_| self.feedback.meter.levels()),
        };
        let grid =
            (open && self.page == Page::Launcher).then(|| launcher::Grid::build(&self.studio));
        let hint = self
            .studio
            .audio()
            .is_none()
            .then_some("Audio is not running, so clips cannot be launched.");
        let launcher_view = grid.as_ref().map(|grid| LauncherView {
            tracks: &grid.tracks,
            rows: &grid.rows,
            hint,
        });
        let view = ShellView {
            strip: StripView {
                menus: &menus,
                project: &project_name,
                dirty: self.studio.is_dirty(),
                pins: &[],
            },
            page: if let (true, Some(detail)) = (full, dock_view.as_ref()) {
                PageView::Detail(detail)
            } else if open && self.page == Page::Mixer {
                PageView::Mixer(&mixer_view)
            } else if let (true, Some(launcher_view)) =
                (open && self.page == Page::Launcher, launcher_view.as_ref())
            {
                PageView::Launcher(launcher_view)
            } else if open {
                PageView::Arrangement(&arrangement)
            } else {
                PageView::Start(StartView {
                    opening,
                    primary_key: primary,
                })
            },
            transport: open.then(|| TransportView {
                playing: self.studio.audio().is_some_and(|status| status.playing),
                can_play: self.studio.can(AppAction::PlayStop),
                looping: self.studio.editor().loop_enabled(),
                follow: self.follow,
                snap: self.studio.editor().snap.enabled,
                position: &texts.position,
                tempo: &texts.tempo,
                signature: &texts.signature,
                signature_editable: texts.signature_editable,
                project_generation: self.studio.generation().0,
                grid: &texts.grid,
                grid_auto: self.view.grid.adaptive,
                can_undo: self.studio.can(AppAction::Undo),
                can_redo: self.studio.can(AppAction::Redo),
                level_db: self.studio.audio().map(|_| self.feedback.meter.levels()),
                record: RecordView {
                    phase: record::phase_of(activity),
                    elapsed: &record_elapsed,
                },
            }),
            pages: open.then_some(PagesView {
                pages: &["Arrange", "Mixer", "Launcher"],
                current: match self.page {
                    Page::Arrange => 0,
                    Page::Mixer => 1,
                    Page::Launcher => 2,
                },
                details: &details,
                browser: self.browser.open,
            }),
            inspector: inspector.as_ref().map(record::InspectorData::view),
            browser: (open && self.browser.open).then(|| BrowserView {
                rows: &browser_rows,
                target: &browser_target,
                can_insert: self.browser.can_insert(selected_track),
                can_sample: self.browser.chosen_asset().is_some()
                    && self.devices.sample_target().is_some(),
                earlier: self.browser.has_earlier(),
                later: self.browser.has_later(),
                message: self.studio.preview_volume_notice().or(start_notice),
                volume: browser::preview_volume(&self.studio),
            }),
            dock: dock_view.filter(|_| !full),
            status: StatusView {
                project: if open {
                    &project_name
                } else {
                    "No project open"
                },
                busy: busy.as_ref().map(|(text, _, _)| text.as_str()),
                progress: busy.as_ref().and_then(|(_, progress, _)| *progress),
                cancelable: busy.as_ref().is_some_and(|(_, _, cancelable)| *cancelable),
                message: note,
                audio: audio
                    .as_ref()
                    .map(|(text, tone)| AudioChip { text, tone: *tone }),
            },
        };
        let covered = !self.overlays.is_empty()
            || self.context.is_some()
            || self.shell.strip.open.is_some()
            || self.command_bar.is_open();
        ui.gate_wheel(!covered);
        self.shell.browser.ask = Some(if open {
            purloom_ui::views::BrowserAsk::NotConfigured
        } else {
            purloom_ui::views::BrowserAsk::NoProject
        });
        let output = ui.shell(area, &view, &mut self.shell, &mut self.view.state);
        self.shown_chip.clone_from(&audio);
        if let Some(arranged) = &output.arrangement {
            self.draw_rename(ui, arranged);
        }
        output
    }

    fn device_dock(&mut self) -> DeviceDock {
        let track = self.current_track();
        let (title, color) = track
            .and_then(|id| {
                let found = self
                    .studio
                    .project()
                    .tracks()
                    .iter()
                    .find(|candidate| candidate.id == id)?;
                Some((
                    format!("Devices - {}", names::track_name(&found.name)),
                    track_color(id),
                ))
            })
            .unwrap_or_else(|| ("Devices".to_owned(), purloom_ui::theme::TRACK_MASTER));
        DeviceDock {
            title,
            color,
            rack: track.map_or(WidgetId::new("devices.empty-rack"), |track| {
                devices::rack_id(self.studio.generation(), track)
            }),
            shown: self.devices.shown(&self.studio, track),
        }
    }

    fn automation_dock(&mut self, layout: &ShellLayout, full: bool) -> AutomationDock {
        let room = if full { layout.page } else { layout.dock };
        let canvas = purloom_ui::views::automation_layout(dock_body(room)).canvas;
        self.automation_width = f64::from(canvas.width);
        let track = self.current_track();
        self.automation.sync(&self.studio, track);
        let far = automation::Automation::far_tick(&self.studio, track);
        let project = self.studio.project();
        let content = automation::Automation::content(project, far);
        self.automation.fit(content, self.automation_width);
        let (title, color) = track
            .and_then(|id| {
                let found = project
                    .tracks()
                    .iter()
                    .find(|candidate| candidate.id == id)?;
                Some((
                    format!("Automation - {}", names::track_name(&found.name)),
                    track_color(id),
                ))
            })
            .unwrap_or_else(|| ("Automation".to_owned(), purloom_ui::theme::TRACK_MASTER));
        let meter = left_meter(project, self.automation.viewport);
        let step = self.view.grid.effective(
            meter.beat().0,
            meter.bar().0,
            self.automation.viewport.scale,
        );
        AutomationDock {
            title,
            color,
            shown: self.automation.shown(&self.studio, track),
            meters: meters_for_ui(project.meter_map()),
            step,
            content,
        }
    }

    fn automation_env(&self) -> automation::Env {
        automation::Env {
            snap: self.studio.editor().snap,
            grid: self.view.grid,
            width: self.automation_width,
            content: automation::Automation::content(
                self.studio.project(),
                automation::Automation::far_tick(&self.studio, self.current_track()),
            ),
        }
    }

    fn automation_action(&mut self, action: AutomationAction) {
        let env = self.automation_env();
        let track = self.current_track();
        let applied = self.automation.act(&mut self.studio, track, action, &env);
        self.touched += 1;
        self.after(applied);
    }

    pub fn automation_pick(&mut self, index: usize) {
        self.automation_action(AutomationAction::Target(index));
    }

    pub fn automation_content(&self) -> f64 {
        let far = automation::Automation::far_tick(&self.studio, self.current_track());
        automation::Automation::content(self.studio.project(), far)
    }

    pub fn automation_viewport(&self) -> purloom_ui::timeline::Viewport {
        self.automation.viewport
    }

    pub fn automation_open(&self) -> bool {
        self.tab == Some(Tab::Automation)
    }

    pub fn automation_points(&self) -> Vec<(i64, f32)> {
        let shown = self.automation.shown(&self.studio, self.current_track());
        shown
            .points
            .iter()
            .map(|point| (point.tick, point.unit))
            .collect()
    }

    pub fn automation_targets(&self) -> Vec<(String, bool, bool)> {
        let shown = self.automation.shown(&self.studio, self.current_track());
        shown
            .targets
            .iter()
            .map(|target| (target.name.clone(), target.automated, target.selected))
            .collect()
    }

    fn note_dock(&mut self, id: ClipId, layout: &ShellLayout, full: bool) -> Option<NoteDock> {
        let room = if full { layout.page } else { layout.dock };
        let grid = notes_layout(dock_body(room)).grid;
        self.notes_width = f64::from(grid.width);
        let project = self.studio.project();
        self.note_editor.open(project, id);
        self.note_editor.fit(project, self.notes_width);
        if let Some(key) = self.note_editor.take_center() {
            let offset = f32::from(127 - key) * purloom_ui::views::KEY_ROW - grid.height / 2.0;
            self.shell.notes.scroll.offset = offset.max(0.0);
        }
        let env = self.note_env();
        let project = self.studio.project();
        let clip = project.note_clip(id)?;
        let track = project
            .tracks()
            .iter()
            .find(|found| found.id == clip.track)?;
        let name = names::track_name(&track.name);
        Some(NoteDock {
            title: format!("Notes - {name}"),
            color: track_color(track.id),
            looks: self.note_editor.looks(clip),
            clip: (clip.start.0, clip.start.0.saturating_add(clip.length.0)),
            meters: meters_for_ui(project.meter_map()),
            step: self.note_editor.step(project, &env, clip.start.0),
            playhead: self.playhead(),
            hint: notes::NoteEditor::hint(project, clip),
            content: self.note_editor.content(project),
        })
    }

    fn transport_texts(&self, view: &purloom_ui::views::ArrangementView) -> TransportTexts {
        let project = self.studio.project();
        let meters = meters_for_ui(project.meter_map());
        let tick = self
            .studio
            .audio()
            .filter(|status| status.playing)
            .map_or_else(|| self.studio.editor().play_start().0, |s| s.position.0);
        let beat_bar = left_meter(project, self.view.viewport);
        let step = view.grid_step;
        TransportTexts {
            position: position_text(tick, &meters),
            tempo: format_tempo(project.tempo_map().tempo_at(Tick(0)).bpm()),
            signature: signature_text(project.meter_map()),
            signature_editable: single_meter(project.meter_map()).is_some(),
            grid: grid_label(step, beat_bar.bar().0),
        }
    }

    fn busy_text(&self, jobs: crate::studio::Jobs) -> Option<(String, Option<Option<f32>>, bool)> {
        if let Some(progress) = jobs.export {
            let fraction = progress
                .total
                .filter(|total| *total > 0)
                .map(|total| (progress.written as f64 / total as f64) as f32);
            let text = match fraction {
                Some(done) => format!("Exporting {:.0}%", done.clamp(0.0, 1.0) * 100.0),
                None => "Exporting".to_owned(),
            };
            return Some((text, Some(fraction), true));
        }
        if jobs.opening {
            return Some(("Opening".to_owned(), Some(None), false));
        }
        if jobs.saving {
            return Some(("Saving".to_owned(), Some(None), false));
        }
        (jobs.importing > 0).then(|| {
            let files = plural(jobs.importing as usize, "import");
            (format!("Importing, {files} running"), Some(None), false)
        })
    }

    fn audio_text(&self) -> Option<(String, Tone)> {
        let status = self.studio.audio()?;
        if let Some(banner) = status.banner.as_deref() {
            return Some((display_text(banner), Tone::Error));
        }
        let rate = status.rate.map_or_else(String::new, format_khz);
        if status.deadline_misses > 0 {
            let late = plural(status.deadline_misses as usize, "late callback");
            return Some((format!("{rate}, {late}"), Tone::Warning));
        }
        Some((format!("Audio {rate}").trim().to_owned(), Tone::Info))
    }

    fn draw_rename(&mut self, ui: &mut Ui, output: &ArrangementOutput) {
        let Some(track) = self.studio.editor().renaming() else {
            self.rename = TextField::default();
            return;
        };
        let row = self
            .studio
            .project()
            .tracks()
            .iter()
            .position(|candidate| candidate.id == track);
        let cell = row.and_then(|row| output.headers.iter().find(|(index, _)| *index == row));
        let Some((_, cell)) = cell else {
            return;
        };
        if !ui.has_focus(RENAME) && self.rename.edit.text().is_empty() {
            let name = self
                .studio
                .project()
                .tracks()
                .get(row.unwrap_or_default())
                .map(|track| track.name.clone())
                .unwrap_or_default();
            self.rename.edit.set_text(&name);
            self.rename.edit.select_all();
            ui.focus(RENAME);
        }
        let reply = ui.text_field(RENAME, header_name_rect(*cell), &mut self.rename);
        let text = self.rename.edit.text().to_owned();
        if reply.submitted {
            ui.blur();
            self.finish_rename(Some(text));
        } else if reply.cancelled {
            ui.blur();
            self.finish_rename(None);
        } else if !reply.focused && !ui.has_focus(RENAME) && !text.is_empty() {
            self.finish_rename(Some(text));
        }
    }

    fn finish_rename(&mut self, name: Option<String>) {
        self.rename = TextField::default();
        let applied = match name {
            Some(name) => self.commit_rename(name),
            None => {
                self.cancel_rename();
                Applied::default()
            }
        };
        self.after(applied);
    }

    fn overlay_pass(&mut self, ui: &mut Ui, layout: ShellLayout, width: f64, reserved: bool) {
        self.context_pass(ui, width, layout);
        let page = layout.page;
        if let Some(question) = self.studio.question() {
            self.question_pass(ui, question);
        } else {
            self.dialog_pass(ui, reserved);
        }
        let open = self.dialog() != Dialog::None;
        if self.had_dialog && !open {
            ui.blur();
        }
        self.had_dialog = open;
        if self.hovering > 0 && self.studio.is_open() {
            ui.drop_hint(page, "Drop audio files or a project folder");
        } else if self.hovering > 0 {
            ui.drop_hint(page, "Create or open a project first");
        }
        ui.toasts_to(&mut self.feedback.toasts, page.right());
    }

    fn context_pass(&mut self, ui: &mut Ui, width: f64, layout: ShellLayout) {
        let Some(mut menu) = self.context.take() else {
            ui.menu(CONTEXT, &[], &mut MenuState::default());
            return;
        };
        let options = MenuOptions {
            keep_open: menu.keep_open,
        };
        let reply = ui.menu_with(CONTEXT, &menu.items, &mut menu.state, options);
        if let Some(chosen) = reply.chosen {
            match menu.picks.get(chosen) {
                Some(Pick::Command(command)) => self.run_context_command(*command, width),
                Some(Pick::Rename(row)) => {
                    self.arrange(ArrangementAction::RenameTrack { track: *row }, width);
                }
                Some(Pick::DeleteTracks) => self.delete_menu_tracks(width),
                Some(Pick::Slot(slot)) => self.slot_pick(*slot),
                Some(Pick::ReplaceDevice(request)) => self.replace_device(request, layout),
                Some(Pick::Ask(target)) => self.open_ask(ask::Ask::ContextTarget(*target), None),
                Some(Pick::NoteClipAt { track, tick }) => {
                    let row = track.and_then(|row| self.studio.project().tracks().get(row));
                    let track = row.map(|found| found.id);
                    self.add_note_clip(track, *tick, width);
                }
                Some(Pick::ToolShown(tool)) => {
                    self.toggle_tool_shown(*tool);
                    let mac = cfg!(target_os = "macos");
                    menu.items = menus::tool_items(&self.keymap, self.shown_tools(), mac).0;
                }
                None => {}
            }
            if !menu.keep_open {
                return;
            }
        }
        if !reply.dismissed && menu.state.open {
            self.context = Some(menu);
        }
    }

    fn question_pass(&mut self, ui: &mut Ui, question: Question) {
        let Question::SaveChanges { then } = question;
        let (title, body) = match then {
            Intent::New => (
                "Save changes?",
                "The project has changes that are not saved. Save them before you start a new project?",
            ),
            Intent::Open => (
                "Save changes?",
                "The project has changes that are not saved. Save them before you open another project?",
            ),
            Intent::Close => (
                "Save changes?",
                "The project has changes that are not saved. Save them before Purloom closes?",
            ),
        };
        let buttons = [
            ConfirmButton {
                label: "Save",
                kind: ButtonKind::Primary,
            },
            ConfirmButton {
                label: "Don't save",
                kind: ButtonKind::Plain,
            },
            ConfirmButton {
                label: "Cancel",
                kind: ButtonKind::Plain,
            },
        ];
        let view = ConfirmView {
            title,
            body,
            buttons: &buttons,
            default: 0,
            cancel: 2,
        };
        let Some(chosen) = ui.confirm(QUESTION, &view) else {
            return;
        };
        let choice = match chosen {
            0 => Choice::Save,
            1 => Choice::Discard,
            _ => Choice::Cancel,
        };
        self.answer(choice);
    }

    fn dialog_pass(&mut self, ui: &mut Ui, reserved: bool) {
        let Some(overlay) = self.overlays.pop() else {
            return;
        };
        match overlay {
            Overlay::Chooser(mut chooser) => {
                let action = {
                    let (view, state) = chooser.parts();
                    ui.file_chooser(DIALOG, &view, state)
                };
                match action.map(|action| chooser.handle(action)) {
                    None | Some(Outcome::Stay) => self.overlays.push(Overlay::Chooser(chooser)),
                    Some(Outcome::Cancel(purpose)) => {
                        if matches!(purpose, Purpose::ProjectMedia(_)) {
                            self.feedback.note(
                                "Project media import cancelled.",
                                Tone::Info,
                                self.now,
                            );
                        } else {
                            self.suite_request = None;
                            self.sample_request = None;
                        }
                        self.touched += 1;
                    }
                    Some(Outcome::Done(chosen)) => {
                        self.touched += 1;
                        let dir = chooser.directory().to_path_buf();
                        self.chosen(chosen, &dir);
                    }
                }
            }
            Overlay::Export(mut draft) => {
                let action = {
                    let (view, state) = draft.parts();
                    ui.export_dialog(DIALOG, &view, state)
                };
                self.export_action(action, draft);
            }
            Overlay::Recording => self.recording_prompt(ui),
            Overlay::ProjectSettings(draft) if reserved => {
                self.overlays.push(Overlay::ProjectSettings(draft));
            }
            Overlay::ProjectSettings(draft) => self.project_settings_pass(ui, draft),
            Overlay::ReplacementReport { report, mut scroll } => {
                if ui.device_replacement_report(
                    DEVICE_REPORT,
                    &report.title,
                    &report.lines.join("\n"),
                    &mut scroll,
                ) {
                    self.touched += 1;
                } else {
                    self.overlays
                        .push(Overlay::ReplacementReport { report, scroll });
                }
            }
            Overlay::Report(report) => {
                let buttons = [ConfirmButton {
                    label: "OK",
                    kind: ButtonKind::Primary,
                }];
                let body = report.lines.join("\n");
                let view = ConfirmView {
                    title: &report.title,
                    body: &body,
                    buttons: &buttons,
                    default: 0,
                    cancel: 0,
                };
                if ui.confirm(DIALOG, &view).is_some() {
                    self.touched += 1;
                } else {
                    self.overlays.push(Overlay::Report(report));
                }
            }
        }
    }

    fn chosen(&mut self, chosen: Chosen, dir: &Path) {
        self.last_dir = Some(dir.to_path_buf());
        match chosen {
            Chosen::NewProject(folder) => {
                self.remember(&folder);
                self.request(Request::New { folder });
            }
            Chosen::OpenProject(folder) => self.open_in_background(folder),
            Chosen::Files(files) => match self.sample_request.take() {
                Some(token) => self.import_sample(token, files),
                None => {
                    self.request(Request::Import { files });
                }
            },
            Chosen::ProjectMedia { generation, files } => {
                let applied = self.studio.import_project_audio(generation, files);
                self.after(applied);
            }
            Chosen::Target(path) => {
                if let Some(Overlay::Export(draft)) = self.overlays.last_mut() {
                    draft.set_path(&path);
                }
            }
            Chosen::SuiteTarget(path) => {
                if let Some(devices::SuiteRequest::Save(source)) = self.suite_request.take() {
                    let applied = self.studio.save_suite(source, path);
                    self.after(applied);
                }
            }
            Chosen::SuiteFile(path) => {
                let target = match self.suite_request.take() {
                    Some(devices::SuiteRequest::Nest(owner)) => {
                        Some(SuiteInsertTarget::Suite { owner })
                    }
                    Some(devices::SuiteRequest::Insert(track, position)) => {
                        Some(SuiteInsertTarget::Track { track, position })
                    }
                    _ => None,
                };
                if let Some(target) = target {
                    let applied = self.studio.insert_suite(target, path);
                    self.after(applied);
                }
            }
        }
    }

    fn export_action(&mut self, action: Option<ExportAction>, mut draft: Box<ExportDraft>) {
        match action {
            None => {}
            Some(ExportAction::Range(index)) => draft.choose_range(index),
            Some(ExportAction::Rate(index)) => draft.choose_rate(index),
            Some(ExportAction::Depth(index)) => draft.choose_depth(index),
            Some(ExportAction::Dither(on)) => draft.set_dither(on),
            Some(ExportAction::Browse) => {
                let path = draft.path();
                let dir = start_directory(path.parent().or(self.last_dir.as_deref()));
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.overlays.push(Overlay::Export(draft));
                self.push_chooser(Purpose::ExportTarget, &dir, &name);
                self.touched += 1;
                return;
            }
            Some(ExportAction::Cancel) => {
                self.touched += 1;
                return;
            }
            Some(ExportAction::Submit) => match draft.request(self.studio.project().loop_range()) {
                Ok(mut request) => {
                    let rewritten = request.output.extension().is_some_and(|extension| {
                        !extension.is_empty()
                            && !extension.eq_ignore_ascii_case("wav")
                            && request
                                .output
                                .as_os_str()
                                .as_encoded_bytes()
                                .ends_with(extension.as_encoded_bytes())
                    });
                    let applied = if rewritten {
                        request.output.set_extension("wav");
                        self.studio.start_new_export(request)
                    } else {
                        self.studio.start_export(request)
                    };
                    match applied.message {
                        None => {
                            if rewritten {
                                let message = "Only WAV export is available.";
                                self.feedback.note(message, Tone::Warning, self.now);
                                self.feedback
                                    .toast(message, purloom_ui::ToastKind::Info, self.now);
                            }
                            self.touched += 1;
                            return;
                        }
                        Some(message)
                            if rewritten && message == crate::export::REWRITTEN_WAV_EXISTS =>
                        {
                            self.feedback.note(message, Tone::Warning, self.now);
                            draft.problem = Some(
                                "The .wav file already exists. Choose another name.".to_owned(),
                            );
                            self.touched += 1;
                        }
                        Some(message) => draft.problem = Some(display_text(&message)),
                    }
                }
                Err(message) => draft.problem = Some(message),
            },
        }
        self.overlays.push(Overlay::Export(draft));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Clip,
    Devices,
    Automation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Arrange,
    Mixer,
    Launcher,
}

struct DeviceDock {
    title: String,
    color: purloom_gfx::Color,
    rack: WidgetId,
    shown: devices::Shown,
}

struct AutomationDock {
    title: String,
    color: purloom_gfx::Color,
    shown: automation::Shown,
    meters: Vec<purloom_ui::timeline::MeterEntry>,
    step: i64,
    content: f64,
}

struct NoteDock {
    title: String,
    color: purloom_gfx::Color,
    looks: Vec<purloom_ui::views::NoteLook>,
    clip: (i64, i64),
    meters: Vec<purloom_ui::timeline::MeterEntry>,
    step: i64,
    playhead: Option<i64>,
    hint: Option<&'static str>,
    content: f64,
}

struct TransportTexts {
    position: String,
    tempo: String,
    signature: String,
    signature_editable: bool,
    grid: String,
}

fn replaces_selection(action: &ArrangementAction, mac: bool) -> bool {
    let modifiers = match action {
        ArrangementAction::ClickClip { modifiers, .. }
        | ArrangementAction::ClickEmpty { modifiers, .. }
        | ArrangementAction::Marquee { modifiers, .. }
        | ArrangementAction::ClickTrack { modifiers, .. } => modifiers,
        _ => return false,
    };
    !(modifiers.shift || modifiers.primary_for(mac))
}
