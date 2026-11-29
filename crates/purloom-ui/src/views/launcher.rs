use std::collections::HashMap;

use purloom_gfx::{Color, Command, Point, Rect};

use crate::icons::draw_icon;
use crate::layout::{inset, split_right, tidy};
use crate::paint::dashed_rect;
use crate::theme::{
    best_text_on, composite_over, ClipAlphas, CLIP_INSET, LAUNCHER_SCENE_WIDTH, MIN_HIT_SLOP,
    RADIUS_CONTROL, RADIUS_PILL, TEXT_10,
};
use crate::{Align, Axis, Button, Event, Icon, Key, Scroll, Ui, WidgetId, SCROLL_LINE_PIXELS};

use super::arrangement::{
    draw_global_restore_cue, draw_quantize_ring, ClipLinkBadge, ShareView, TrackBands, TrackKey,
};

const DOCKED: WidgetId = WidgetId::new("docked_launcher");
const DOCKED_GRID: WidgetId = DOCKED.child(1);
const DOCKED_HBAR: WidgetId = DOCKED.child(2);
const DOCKED_SCENE_ROOT: WidgetId = DOCKED.child(10);
const DOCKED_CELL_ROOT: WidgetId = DOCKED.child(20);
const DOCKED_PLAY_ROOT: WidgetId = DOCKED.child(21);
const DOCKED_STOP_ROOT: WidgetId = DOCKED.child(30);
const DOCKED_STOP_ALL: WidgetId = DOCKED.child(31);
const DOCKED_RESTORE_ALL: WidgetId = DOCKED.child(32);

/// Canonical Bitwig-style scene column width (R2 §3.3, Blueprint §2.1).
#[allow(dead_code)]
pub const DOCKED_SCENE_WIDTH: f32 = LAUNCHER_SCENE_WIDTH;
#[allow(dead_code)]
pub const DOCKED_STOP_WIDTH: f32 = 34.0;
#[allow(dead_code)]
pub const DOCKED_SPLITTER_WIDTH: f32 = 6.0;
#[allow(dead_code)]
pub const DOCKED_DEFAULT_WIDTH: f32 = 220.0;
#[allow(dead_code)]
pub const DOCKED_CELL_INSET_X: f32 = 2.0;
#[allow(dead_code)]
pub const DOCKED_CELL_INSET_Y: f32 = CLIP_INSET;

#[derive(Clone, Debug, PartialEq)]
pub struct LaunchTrack {
    pub id: u64,
    pub name: String,
    pub color: Color,
    pub on_clip: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellState {
    Idle,
    Queued,
    Playing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LaunchCell {
    pub name: String,
    pub notes: bool,
    pub state: CellState,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneRow {
    pub scene: u32,
    pub cells: Vec<(u64, LaunchCell)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LauncherAction {
    Launch { track: u64, scene: u32 },
    Scene(u32),
    Stop(u64),
    Arranger(u64),
    Menu { track: u64, scene: u32, at: Point },
}

/// Stable keyed widget ID for a docked `(track_id, scene)` cell.
#[allow(dead_code)]
pub const fn docked_cell_widget_id(track_id: u64, scene: u32) -> WidgetId {
    DOCKED_CELL_ROOT.keyed_pair(track_id, scene as u64)
}

/// Fact 1 of `TrackPlaybackArbitration`: which source currently owns audible playback.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PlaybackOwner {
    #[default]
    Arranger,
    Launcher {
        scene: u32,
    },
    Stopped,
}

/// Kind of queued quantized launcher transition.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PendingKind {
    Launch { scene: u32 },
    Stop,
    ReturnToArranger,
}

/// Fact 2 of `TrackPlaybackArbitration`: pending quantized transition with countdown progress.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingLaunchView {
    pub kind: PendingKind,
    /// Quantize countdown progress in `0.0..=1.0` toward `target_tick`.
    pub progress: f32,
    pub target_tick: Option<i64>,
}

impl PendingLaunchView {
    #[allow(dead_code)]
    pub fn new(kind: PendingKind, progress: f32, target_tick: Option<i64>) -> Self {
        Self {
            kind,
            progress: if progress.is_finite() {
                progress.clamp(0.0, 1.0)
            } else {
                0.0
            },
            target_tick,
        }
    }
}

/// Explicit 3-fact per-track playback arbitration (M2 §4.2, M2b §2.2, Blueprint §2.1):
/// 1. `owner`: active audible source (`Arranger`, `Launcher { scene }`, or `Stopped`).
/// 2. `pending`: optional queued transition (`Launch`, `Stop`, `ReturnToArranger`) with quantize ring progress.
/// 3. `overridden`: whether the arranger lane is overridden by the launcher (drives header `↵ Arranger` pill,
///    35% arranger lane dim scrim, ghosted lane playhead, and global `Restore arrangement (n)` cue).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TrackPlaybackArbitration {
    pub owner: PlaybackOwner,
    pub pending: Option<PendingLaunchView>,
    pub overridden: bool,
}

#[allow(dead_code)]
impl TrackPlaybackArbitration {
    pub const fn arranger() -> Self {
        Self {
            owner: PlaybackOwner::Arranger,
            pending: None,
            overridden: false,
        }
    }

    pub const fn launcher(scene: u32) -> Self {
        Self {
            owner: PlaybackOwner::Launcher { scene },
            pending: None,
            overridden: true,
        }
    }

    pub const fn stopped() -> Self {
        Self {
            owner: PlaybackOwner::Stopped,
            pending: None,
            overridden: true,
        }
    }

    pub const fn is_overridden(&self) -> bool {
        self.overridden || !matches!(self.owner, PlaybackOwner::Arranger)
    }

    pub fn pending_return_progress(&self) -> Option<f32> {
        match self.pending {
            Some(PendingLaunchView {
                kind: PendingKind::ReturnToArranger,
                progress,
                ..
            }) => Some(if progress.is_finite() {
                progress.clamp(0.0, 1.0)
            } else {
                0.0
            }),
            _ => None,
        }
    }

    /// Replaces `pending` with a queued launch WITHOUT disturbing currently sounding `owner` (M2b Invariant 2).
    pub fn queue_launch(&mut self, scene: u32, target_tick: Option<i64>) {
        self.pending = Some(PendingLaunchView::new(
            PendingKind::Launch { scene },
            0.0,
            target_tick,
        ));
    }

    /// Replaces `pending` with a queued stop WITHOUT disturbing currently sounding `owner`.
    pub fn queue_stop(&mut self, target_tick: Option<i64>) {
        self.pending = Some(PendingLaunchView::new(PendingKind::Stop, 0.0, target_tick));
    }

    /// Replaces `pending` with a queued return-to-arranger WITHOUT disturbing currently sounding `owner`.
    pub fn queue_return_to_arranger(&mut self, target_tick: Option<i64>) {
        self.pending = Some(PendingLaunchView::new(
            PendingKind::ReturnToArranger,
            0.0,
            target_tick,
        ));
    }

    /// Clears only the pending transition, keeping `owner` and `overridden` untouched.
    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }

    /// Advances quantize countdown progress (`0.0..=1.0`) on the current pending transition.
    pub fn set_pending_progress(&mut self, progress: f32) {
        if let Some(pending) = &mut self.pending {
            pending.progress = if progress.is_finite() {
                progress.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
    }

    /// Commits the pending transition when the quantized boundary (`target_tick`) is reached.
    pub fn commit_pending(&mut self) -> bool {
        let Some(pending) = self.pending.take() else {
            return false;
        };
        match pending.kind {
            PendingKind::Launch { scene } => {
                self.owner = PlaybackOwner::Launcher { scene };
                self.overridden = true;
            }
            PendingKind::Stop => {
                self.owner = PlaybackOwner::Stopped;
                self.overridden = true;
            }
            PendingKind::ReturnToArranger => {
                self.owner = PlaybackOwner::Arranger;
                self.overridden = false;
            }
        }
        true
    }

    /// Immediate unquantized transition.
    pub fn set_immediate(&mut self, owner: PlaybackOwner) {
        self.owner = owner;
        self.pending = None;
        self.overridden = !matches!(owner, PlaybackOwner::Arranger);
    }

    /// Single-snapshot projection from `(owner, pending)` to atomic `CellVisualState` (M2b Invariant 5).
    pub fn cell_state_for_scene(
        &self,
        scene: u32,
        occupied: bool,
        armed: bool,
        recording: bool,
    ) -> CellVisualState {
        let is_playing_here =
            matches!(self.owner, PlaybackOwner::Launcher { scene: s } if s == scene);
        if !occupied {
            if let Some(pending) = self.pending {
                if matches!(pending.kind, PendingKind::Launch { scene: s } if s == scene) && armed {
                    return CellVisualState::QueuedRecord;
                }
            }
            return if armed {
                CellVisualState::EmptyArmed
            } else {
                CellVisualState::Empty
            };
        }
        if is_playing_here {
            if recording {
                return CellVisualState::Recording;
            }
            if let Some(pending) = self.pending {
                match pending.kind {
                    PendingKind::Stop | PendingKind::ReturnToArranger => {
                        return CellVisualState::QueuedStop;
                    }
                    PendingKind::Launch { scene: next } if next != scene => {
                        return CellVisualState::Stopping;
                    }
                    PendingKind::Launch { .. } => {}
                }
            }
            return CellVisualState::Playing;
        }
        if let Some(pending) = self.pending {
            if matches!(pending.kind, PendingKind::Launch { scene: s } if s == scene) {
                return if armed && recording {
                    CellVisualState::QueuedRecord
                } else {
                    CellVisualState::QueuedPlay
                };
            }
        }
        CellVisualState::Idle
    }

    /// Counts how many tracks are currently overridden by the Clip Launcher.
    pub fn overridden_track_count(tracks: &[Self]) -> usize {
        tracks.iter().filter(|t| t.is_overridden()).count()
    }
}

/// Atomic single-snapshot cell visual state (M2b §2.2 Invariant 5).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CellVisualState {
    #[default]
    Empty,
    EmptyArmed,
    Idle,
    QueuedPlay,
    Playing,
    QueuedStop,
    QueuedRecord,
    Recording,
    Stopping,
}

/// Rich Clip Launcher cell view model surfacing clip color (D31), sharing mode (`LINK`/`COPY`/`UNIQUE`),
/// loop/quantize progress, and clip identity.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct DockedLaunchCell {
    pub clip_id: u64,
    pub name: String,
    pub color: Color,
    /// Mandatory text label accompanying user clip color (D31).
    pub color_label: String,
    pub notes: bool,
    pub state: CellVisualState,
    pub share: ShareView,
    pub length_ticks: i64,
    /// Loop sweep progress (`Playing`) or quantize countdown progress (`Queued*`) in `0.0..=1.0`.
    pub progress: f32,
}

#[allow(dead_code)]
impl DockedLaunchCell {
    pub fn from_launch_cell(
        clip_id: u64,
        cell: &LaunchCell,
        color: Color,
        color_label: impl Into<String>,
    ) -> Self {
        let state = match cell.state {
            CellState::Idle => CellVisualState::Idle,
            CellState::Queued => CellVisualState::QueuedPlay,
            CellState::Playing => CellVisualState::Playing,
        };
        Self {
            clip_id,
            name: cell.name.clone(),
            color,
            color_label: color_label.into(),
            notes: cell.notes,
            state,
            share: ShareView::Independent,
            length_ticks: 0,
            progress: 0.0,
        }
    }
}

/// Bitwig-style `Scene = Column` (R2 §3.3, Blueprint §3.2).
/// `cells` aligns with `TrackBands` row order for O(1) indexed lookup (no linear `find()`).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct SceneColumn {
    pub scene: u32,
    pub name: String,
    pub color: Option<Color>,
    pub width: f32,
    pub cells: Vec<(u64, Option<DockedLaunchCell>)>,
}

#[allow(dead_code)]
impl SceneColumn {
    pub fn new(
        scene: u32,
        name: impl Into<String>,
        cells: Vec<(u64, Option<DockedLaunchCell>)>,
    ) -> Self {
        Self {
            scene,
            name: name.into(),
            color: None,
            width: DOCKED_SCENE_WIDTH,
            cells,
        }
    }

    pub fn effective_width(&self) -> f32 {
        if self.width.is_finite() && self.width >= 36.0 {
            self.width.clamp(36.0, 200.0).round()
        } else {
            DOCKED_SCENE_WIDTH
        }
    }

    /// Builds an O(1) track-ID lookup index for rows when tracks have been filtered/folded.
    pub fn cell_index(&self) -> HashMap<u64, usize> {
        let mut map = HashMap::with_capacity(self.cells.len());
        for (idx, (track_id, _)) in self.cells.iter().enumerate() {
            map.insert(*track_id, idx);
        }
        map
    }

    /// O(1) cell lookup: fast-paths direct band-index hit, falling back to `index` map.
    pub fn cell_for_track<'a>(
        &'a self,
        band_index: usize,
        track_id: u64,
        index: &HashMap<u64, usize>,
    ) -> Option<&'a DockedLaunchCell> {
        if let Some((id, cell)) = self.cells.get(band_index) {
            if *id == track_id {
                return cell.as_ref();
            }
        }
        let &pos = index.get(&track_id)?;
        self.cells.get(pos).and_then(|(_, cell)| cell.as_ref())
    }
}

/// Per-track metadata consumed by `DockedLauncherView`.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct DockedTrackInfo {
    pub id: u64,
    pub name: String,
    pub color: Color,
    pub color_label: String,
    pub armed: bool,
    pub arbitration: TrackPlaybackArbitration,
}

impl DockedTrackInfo {
    #[allow(dead_code)]
    pub fn new(
        id: u64,
        name: impl Into<String>,
        color: Color,
        color_label: impl Into<String>,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            color,
            color_label: color_label.into(),
            armed: false,
            arbitration: TrackPlaybackArbitration::arranger(),
        }
    }
}

/// Width / presentation mode of the docked Clip Launcher inside Arrangement (Blueprint §2.1).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LauncherDockMode {
    Hidden,
    Compact,
    Columns(u16),
    FullPage,
}

impl Default for LauncherDockMode {
    fn default() -> Self {
        Self::Columns(3)
    }
}

#[allow(dead_code)]
impl LauncherDockMode {
    pub fn ideal_width(self, scene_width: f32) -> f32 {
        let col_w = if scene_width.is_finite() && scene_width >= 36.0 {
            scene_width
        } else {
            DOCKED_SCENE_WIDTH
        };
        match self {
            Self::Hidden => 0.0,
            Self::Compact => col_w + DOCKED_STOP_WIDTH,
            Self::Columns(n) => f32::from(n.max(1)) * col_w + DOCKED_STOP_WIDTH,
            Self::FullPage => 4.0 * col_w + DOCKED_STOP_WIDTH,
        }
    }
}

/// Borrowed view model for the Bitwig-style docked `Scene = Column` launcher (R2 §3.3).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockedLauncherView<'a> {
    pub tracks: &'a [DockedTrackInfo],
    pub scenes: &'a [SceneColumn],
    /// Shared `TrackBands` identical 1:1 with Arrangement headers and timeline.
    pub bands: &'a TrackBands,
    /// Locked 1:1 to `ArrangementState::scroll_rows()`.
    pub vertical_offset: f32,
    /// Locked 1:1 to `RULER_HEIGHT + LOOP_BAR_HEIGHT` (38.0).
    pub header_height: f32,
    /// Active pool ID when a linked clip is selected/hovered (draws alias highlights in launcher too).
    pub highlighted_pool: Option<u64>,
    pub hint: Option<&'a str>,
}

/// Persistent UI state for the docked Clip Launcher (held inside `ArrangementState`).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct DockedLauncherState {
    pub mode: LauncherDockMode,
    pub dock_width: f32,
    pub horizontal: Scroll,
    /// Roving keyboard focus `(track_id, scene)` without hijacking `Tab`.
    pub focused_cell: Option<(u64, u32)>,
}

impl Default for DockedLauncherState {
    fn default() -> Self {
        Self {
            mode: LauncherDockMode::Columns(3),
            dock_width: DOCKED_DEFAULT_WIDTH,
            horizontal: Scroll::default(),
            focused_cell: None,
        }
    }
}

/// Actions emitted by the Bitwig-style docked `Scene = Column` launcher.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DockedLauncherAction {
    Launch {
        track: u64,
        scene: u32,
    },
    LaunchScene(u32),
    StopTrack(u64),
    StopAll,
    ReturnToArranger(u64),
    ReturnAllToArranger,
    RenameScene {
        scene: u32,
    },
    SceneMenu {
        scene: u32,
        at: Point,
    },
    CellMenu {
        track: u64,
        scene: u32,
        at: Point,
    },
    /// Single-click selects cell for Inspector without hijacking open `DetailDock` clip (M2b §2.3).
    SelectCell {
        track: u64,
        scene: u32,
    },
    /// Double-click opens clip in `DetailDock` (D13).
    OpenCell {
        track: u64,
        scene: u32,
    },
    Focus {
        track: u64,
        scene: u32,
    },
    /// Vertical wheel over launcher propagates directly into shared `ArrangementState::vertical`.
    ScrollVertical {
        delta_px: f32,
    },
    DropClip {
        track: u64,
        scene: u32,
        clip_id: u64,
        share: ShareView,
    },
}

/// Geometry & interaction output returned by `Ui::docked_launcher`.
#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DockedLauncherOutput {
    pub actions: Vec<DockedLauncherAction>,
    pub cell_rects: Vec<(u64, u32, Rect)>,
    pub scene_header_rects: Vec<(u32, Rect)>,
    pub stop_rects: Vec<(u64, Rect)>,
    pub restore_all_rect: Option<Rect>,
    pub progress_ring_slots: Vec<(u64, u32, Rect, f32)>,
    pub overridden_count: usize,
}

/// Computes the exact rectangle of a docked launcher cell for `band_index` at column `(col_x, col_w)`.
/// Vertical `y` and `height` derive strictly from `TrackBands::band_rect` so rows stay locked 1:1
/// with track headers and arrangement timeline lanes at any mix of variable heights and sub-lanes.
#[allow(dead_code)]
pub fn docked_launcher_cell_rect(
    bands: &TrackBands,
    band_index: usize,
    col_x: f32,
    col_w: f32,
    scroll_y: f32,
    rows_top: f32,
) -> Rect {
    let band = bands.band_rect(band_index, col_x, col_w, scroll_y, rows_top);
    let inner_w = (band.width - 2.0 * DOCKED_CELL_INSET_X).max(4.0);
    let inner_h = (band.height - 2.0 * DOCKED_CELL_INSET_Y).max(16.0);
    Rect::new(
        (band.x + DOCKED_CELL_INSET_X).round(),
        (band.y + DOCKED_CELL_INSET_Y).round(),
        inner_w.round(),
        inner_h.round(),
    )
}

/// Computes total scrollable horizontal width of all scene columns (excluding the fixed stop column).
#[allow(dead_code)]
pub fn docked_launcher_content_width(scenes: &[SceneColumn]) -> f32 {
    scenes.iter().map(SceneColumn::effective_width).sum()
}

/// Computes the X coordinate of scene column `col_index` inside the scrolled scene grid.
#[allow(dead_code)]
pub fn docked_scene_column_x(
    scenes: &[SceneColumn],
    col_index: usize,
    grid_x: f32,
    scroll_x: f32,
) -> f32 {
    let before: f32 = scenes
        .iter()
        .take(col_index)
        .map(SceneColumn::effective_width)
        .sum();
    (grid_x + before - scroll_x).round()
}

/// Moves roving keyboard focus inside the docked launcher grid without hijacking `Tab`.
#[allow(dead_code)]
pub fn step_launcher_focus(
    current: Option<(u64, u32)>,
    bands: &TrackBands,
    scenes: &[SceneColumn],
    d_row: isize,
    d_col: isize,
) -> Option<(u64, u32)> {
    if bands.is_empty() || scenes.is_empty() {
        return None;
    }
    let (cur_row, cur_col) = match current {
        Some((tid, scene)) => {
            let r = bands.index_of(TrackKey(tid)).unwrap_or(0);
            let c = scenes.iter().position(|s| s.scene == scene).unwrap_or(0);
            (r, c)
        }
        None => (0, 0),
    };
    let next_row =
        (cur_row as isize + d_row).clamp(0, bands.len().saturating_sub(1) as isize) as usize;
    let next_col =
        (cur_col as isize + d_col).clamp(0, scenes.len().saturating_sub(1) as isize) as usize;
    let next_track = bands.metrics_at(next_row)?.track_id.0;
    let next_scene = scenes[next_col].scene;
    Some((next_track, next_scene))
}

impl Ui {
    /// Renders the Bitwig-style docked `Scene = Column` Clip Launcher inside the Arrangement layout:
    /// `[headers | scene columns (62px col) + stop col | splitter | timeline]`.
    ///
    /// Shares `view.bands` and `view.vertical_offset` (`ArrangementState::scroll_rows()`) 1:1
    /// with track headers and timeline rows; horizontal scroll over scenes is independent.
    #[allow(dead_code)]
    pub fn docked_launcher(
        &mut self,
        header_area: Rect,
        rows_area: Rect,
        hbar_area: Option<Rect>,
        view: &DockedLauncherView,
        state: &mut DockedLauncherState,
    ) -> DockedLauncherOutput {
        let header_area = tidy(header_area);
        let rows_area = tidy(rows_area);
        let mut output = DockedLauncherOutput::default();
        if rows_area.width <= 0.0 || rows_area.height <= 0.0 {
            return output;
        }

        let palette = self.theme().palette;
        let dark = self.theme().is_dark();
        let stop_w = DOCKED_STOP_WIDTH.min(rows_area.width);
        let (stop_header, scenes_header) = split_right(header_area, stop_w);
        let (stop_rows, scenes_rows) = split_right(rows_area, stop_w);

        self.scene().push(Command::Rect {
            rect: header_area,
            radius: 0.0,
            color: palette.ruler_background,
        });
        self.scene().push(Command::Rect {
            rect: rows_area,
            radius: 0.0,
            color: palette
                .surface_canvas
                .mix(palette.shell_inset, if dark { 0.48 } else { 0.42 }),
        });
        self.scene().push(Command::Rect {
            rect: stop_rows,
            radius: 0.0,
            color: palette
                .surface_panel
                .with_alpha(if dark { 0.84 } else { 0.90 }),
        });
        self.scene().push(Command::Rect {
            rect: Rect::new(
                header_area.x,
                (header_area.bottom() - 1.0).max(header_area.y),
                header_area.width,
                1.0,
            ),
            radius: 0.0,
            color: palette
                .border_subtle
                .with_alpha(if dark { 0.65 } else { 0.85 }),
        });

        let overridden_count = view
            .tracks
            .iter()
            .filter(|t| t.arbitration.is_overridden())
            .count();
        output.overridden_count = overridden_count;

        let content_w = docked_launcher_content_width(view.scenes);
        if let Some(hbar) = hbar_area {
            let hbar = tidy(hbar);
            if hbar.width > 0.0 && hbar.height > 0.0 {
                self.scrollbar(
                    DOCKED_HBAR,
                    hbar,
                    Axis::Horizontal,
                    content_w,
                    scenes_rows.width,
                    &mut state.horizontal,
                );
            }
        }
        let max_scroll_x = (content_w - scenes_rows.width).max(0.0);
        if !state.horizontal.offset.is_finite() {
            state.horizontal.offset = 0.0;
        } else {
            state.horizontal.offset = state.horizontal.offset.clamp(0.0, max_scroll_x);
        }

        // Handle wheel anywhere over the launcher area (cells, empty slots, stop col):
        // vertical wheel propagates directly to shared Arrangement vertical scroll!
        let _grid_hit = self.interact(DOCKED_GRID, rows_area);
        let (mut wheel_dx, mut wheel_dy, mut wheel_shift) = (0.0_f32, 0.0_f32, false);
        if self.wheel_gate_open() && !self.is_dragging() {
            for ev in self.events() {
                if let Event::Wheel {
                    at,
                    dx,
                    dy,
                    modifiers,
                } = ev
                {
                    if rows_area.contains(*at) {
                        if dx.is_finite() {
                            wheel_dx += *dx;
                        }
                        if dy.is_finite() {
                            wheel_dy += *dy;
                        }
                        wheel_shift |= modifiers.shift;
                    }
                }
            }
        }
        if wheel_dx != 0.0 {
            state.horizontal.offset = crate::wheel_offset(
                content_w,
                scenes_rows.width,
                state.horizontal.offset,
                wheel_dx,
            );
        }
        if wheel_dy != 0.0 {
            if wheel_shift {
                state.horizontal.offset = crate::wheel_offset(
                    content_w,
                    scenes_rows.width,
                    state.horizontal.offset,
                    wheel_dy,
                );
            } else {
                output.actions.push(DockedLauncherAction::ScrollVertical {
                    delta_px: -wheel_dy * SCROLL_LINE_PIXELS,
                });
            }
        }

        // Register grid as keyboard-focusable and process roving Arrow/Enter/Backspace navigation
        // without ever hijacking Tab.
        self.focusable(DOCKED_GRID);
        if self.has_focus(DOCKED_GRID) {
            self.process_docked_keyboard(view, state, &mut output.actions);
        }

        // Stop column corner header: global "Restore arrangement (n)" when n > 0, else Stop All ■.
        if stop_header.width > 0.0 && stop_header.height > 0.0 {
            if overridden_count > 0 {
                let cue_rect = inset(stop_header, 2.0, 5.0);
                if let Some(resp) =
                    draw_global_restore_cue(self, DOCKED_RESTORE_ALL, cue_rect, overridden_count)
                {
                    output.restore_all_rect = Some(cue_rect);
                    if resp.clicked {
                        output
                            .actions
                            .push(DockedLauncherAction::ReturnAllToArranger);
                    }
                }
            } else {
                let btn_rect = inset(stop_header, 4.0, 6.0);
                let hit = self.interact(DOCKED_STOP_ALL, expand_min_hit(btn_rect));
                let radius = self.theme().radius(RADIUS_CONTROL);
                let bg = if hit.hovered {
                    palette.surface_hover
                } else {
                    palette
                        .surface_raised
                        .with_alpha(if dark { 0.78 } else { 0.90 })
                };
                self.scene().push(Command::Rect {
                    rect: btn_rect,
                    radius,
                    color: bg,
                });
                self.scene().push(Command::Outline {
                    rect: btn_rect,
                    radius,
                    width: 1.0,
                    color: palette
                        .border_subtle
                        .with_alpha(if hit.hovered { 0.90 } else { 0.65 }),
                });
                let icon_rect = Rect::new(
                    btn_rect.center().x - 5.0,
                    btn_rect.center().y - 5.0,
                    10.0,
                    10.0,
                );
                draw_icon(
                    self.scene(),
                    Icon::Stop,
                    icon_rect,
                    if hit.hovered {
                        palette.text_primary
                    } else {
                        palette.text_secondary
                    },
                );
                if hit.clicked {
                    output.actions.push(DockedLauncherAction::StopAll);
                }
            }
        }

        // Build O(1) track info lookup by TrackId so folded/reordered tracks never linearly scan.
        let track_by_id: HashMap<u64, &DockedTrackInfo> =
            view.tracks.iter().map(|t| (t.id, t)).collect();
        let visible_bands = view.bands.visible(view.vertical_offset, rows_area.height);
        let scroll_x = state.horizontal.offset;

        if scenes_header.width > 0.0 && scenes_header.height > 0.0 {
            self.push_clip(scenes_header);
            let mut col_x = scenes_header.x - scroll_x;
            for scene in view.scenes {
                let col_w = scene.effective_width();
                let rect = Rect::new(col_x.round(), scenes_header.y, col_w, scenes_header.height);
                col_x += col_w;
                if rect.right() < scenes_header.x || rect.x > scenes_header.right() {
                    continue;
                }
                output.scene_header_rects.push((scene.scene, rect));
                self.draw_docked_scene_header(rect, scene, &mut output.actions);
            }
            self.pop_clip();
        }

        if scenes_rows.width > 0.0 && scenes_rows.height > 0.0 {
            self.push_clip(scenes_rows);
            let row_sep = palette
                .border_subtle
                .with_alpha(if dark { 0.36 } else { 0.48 });

            for band_idx in visible_bands.clone() {
                let band_rect = view.bands.band_total_rect(
                    band_idx,
                    scenes_rows.x,
                    scenes_rows.width,
                    view.vertical_offset,
                    scenes_rows.y,
                );
                self.scene().push(Command::Rect {
                    rect: Rect::new(
                        band_rect.x,
                        (band_rect.bottom() - 1.0).max(band_rect.y),
                        band_rect.width,
                        1.0,
                    ),
                    radius: 0.0,
                    color: row_sep,
                });
            }

            let mut col_x = scenes_rows.x - scroll_x;
            for scene in view.scenes {
                let col_w = scene.effective_width();
                let x = col_x.round();
                col_x += col_w;
                if x + col_w < scenes_rows.x || x > scenes_rows.right() {
                    continue;
                }
                let cell_index = scene.cell_index();
                for band_idx in visible_bands.clone() {
                    let Some(metric) = view.bands.metrics_at(band_idx) else {
                        continue;
                    };
                    let track_id = metric.track_id.0;
                    let track_info = track_by_id.get(&track_id).copied();
                    let cell_rect = docked_launcher_cell_rect(
                        view.bands,
                        band_idx,
                        x,
                        col_w,
                        view.vertical_offset,
                        scenes_rows.y,
                    );
                    output.cell_rects.push((track_id, scene.scene, cell_rect));
                    let cell = scene.cell_for_track(band_idx, track_id, &cell_index);
                    let focused = state.focused_cell == Some((track_id, scene.scene))
                        && self.focus_visible(DOCKED_GRID);
                    self.draw_docked_cell(
                        cell_rect,
                        track_id,
                        scene.scene,
                        track_info,
                        cell,
                        view.highlighted_pool,
                        focused,
                        &mut output,
                    );
                }
            }
            self.pop_clip();
        }

        if stop_rows.width > 0.0 && stop_rows.height > 0.0 {
            self.push_clip(stop_rows);
            let row_sep = palette
                .border_subtle
                .with_alpha(if dark { 0.36 } else { 0.48 });
            self.scene().push(Command::Rect {
                rect: Rect::new(stop_rows.x, stop_rows.y, 1.0, stop_rows.height),
                radius: 0.0,
                color: palette
                    .border_subtle
                    .with_alpha(if dark { 0.50 } else { 0.65 }),
            });
            for band_idx in visible_bands {
                let Some(metric) = view.bands.metrics_at(band_idx) else {
                    continue;
                };
                let track_id = metric.track_id.0;
                let band_rect = view.bands.band_rect(
                    band_idx,
                    stop_rows.x,
                    stop_rows.width,
                    view.vertical_offset,
                    stop_rows.y,
                );
                let total_rect = view.bands.band_total_rect(
                    band_idx,
                    stop_rows.x,
                    stop_rows.width,
                    view.vertical_offset,
                    stop_rows.y,
                );
                self.scene().push(Command::Rect {
                    rect: Rect::new(
                        total_rect.x,
                        (total_rect.bottom() - 1.0).max(total_rect.y),
                        total_rect.width,
                        1.0,
                    ),
                    radius: 0.0,
                    color: row_sep,
                });
                let stop_btn = Rect::new(
                    (band_rect.center().x - 10.0).round(),
                    (band_rect.center().y - 10.0).round(),
                    20.0,
                    20.0,
                );
                output.stop_rects.push((track_id, stop_btn));
                let overridden = track_by_id
                    .get(&track_id)
                    .is_some_and(|t| t.arbitration.is_overridden());
                let stop_id = DOCKED_STOP_ROOT.keyed(track_id);
                let hit = self.interact(stop_id, expand_min_hit(stop_btn));
                let stop_r = self.theme().radius(RADIUS_CONTROL);
                let bg = if hit.hovered {
                    palette.surface_hover
                } else if overridden {
                    palette.surface_active
                } else {
                    palette
                        .surface_raised
                        .with_alpha(if dark { 0.45 } else { 0.72 })
                };
                self.scene().push(Command::Rect {
                    rect: stop_btn,
                    radius: stop_r,
                    color: bg,
                });
                if hit.hovered || overridden {
                    self.scene().push(Command::Outline {
                        rect: stop_btn,
                        radius: stop_r,
                        width: 1.0,
                        color: if overridden {
                            palette.border_strong.with_alpha(0.65)
                        } else {
                            palette.border_subtle
                        },
                    });
                }
                let icon_rect = Rect::new(
                    stop_btn.center().x - 4.5,
                    stop_btn.center().y - 4.5,
                    9.0,
                    9.0,
                );
                let ink = if overridden || hit.hovered {
                    palette.text_primary
                } else {
                    palette.text_muted
                };
                draw_icon(self.scene(), Icon::Stop, icon_rect, ink);
                if hit.clicked {
                    output
                        .actions
                        .push(DockedLauncherAction::StopTrack(track_id));
                }
            }
            self.pop_clip();
        }

        output
    }

    fn process_docked_keyboard(
        &mut self,
        view: &DockedLauncherView,
        state: &mut DockedLauncherState,
        actions: &mut Vec<DockedLauncherAction>,
    ) {
        let events: Vec<(Key, bool)> = self
            .events()
            .iter()
            .filter_map(|ev| match ev {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*key, modifiers.primary())),
                _ => None,
            })
            .collect();
        for (key, primary) in events {
            match key {
                Key::Up | Key::Down | Key::Left | Key::Right => {
                    let (dr, dc) = match key {
                        Key::Up => (-1, 0),
                        Key::Down => (1, 0),
                        Key::Left => (0, -1),
                        Key::Right => (0, 1),
                        _ => (0, 0),
                    };
                    if let Some((track, scene)) =
                        step_launcher_focus(state.focused_cell, view.bands, view.scenes, dr, dc)
                    {
                        state.focused_cell = Some((track, scene));
                        actions.push(DockedLauncherAction::Focus { track, scene });
                    }
                }
                Key::Enter => {
                    if let Some((track, scene)) = state.focused_cell {
                        if primary {
                            actions.push(DockedLauncherAction::LaunchScene(scene));
                        } else {
                            actions.push(DockedLauncherAction::Launch { track, scene });
                        }
                    }
                }
                Key::Backspace => {
                    if let Some((track, _)) = state.focused_cell {
                        actions.push(DockedLauncherAction::StopTrack(track));
                    }
                }
                _ => {}
            }
        }
    }

    fn draw_docked_scene_header(
        &mut self,
        rect: Rect,
        scene: &SceneColumn,
        actions: &mut Vec<DockedLauncherAction>,
    ) {
        let palette = self.theme().palette;
        let dark = self.theme().is_dark();
        let id = DOCKED_SCENE_ROOT.keyed(u64::from(scene.scene));
        let hit = self.interact(id, rect);
        let menu = self.interact_button(id, rect, Button::Secondary);

        let bg = if hit.hovered {
            palette.surface_hover
        } else {
            palette.ruler_background
        };
        self.scene().push(Command::Rect {
            rect: Rect::new(
                rect.x,
                rect.y,
                (rect.width - 1.0).max(0.0),
                (rect.height - 1.0).max(0.0),
            ),
            radius: 0.0,
            color: bg,
        });
        self.scene().push(Command::Rect {
            rect: Rect::new(
                rect.right() - 1.0,
                rect.y + 4.0,
                1.0,
                (rect.height - 8.0).max(0.0),
            ),
            radius: 0.0,
            color: palette
                .border_subtle
                .with_alpha(if dark { 0.45 } else { 0.65 }),
        });
        if let Some(color) = scene.color {
            self.scene().push(Command::Rect {
                rect: Rect::new(rect.x + 3.0, rect.y + 2.0, (rect.width - 7.0).max(0.0), 3.0),
                radius: 1.5,
                color,
            });
        }

        let play_rect = Rect::new(rect.x + 5.0, rect.center().y - 4.5, 10.0, 10.0);
        draw_icon(
            self.scene(),
            Icon::Play,
            play_rect,
            if hit.hovered {
                palette.state_run
            } else {
                palette.text_secondary
            },
        );
        let name_rect = Rect::new(
            rect.x + 18.0,
            rect.y + 3.0,
            (rect.width - 21.0).max(0.0),
            (rect.height - 6.0).max(0.0),
        );
        let label = if scene.name.is_empty() {
            format!("S{}", u64::from(scene.scene) + 1)
        } else {
            scene.name.clone()
        };
        self.label(
            name_rect,
            &label,
            TEXT_10.medium(),
            palette.text_primary,
            Align::Start,
        );

        if menu.pressed {
            let at = self.pointer().unwrap_or_else(|| rect.center());
            actions.push(DockedLauncherAction::SceneMenu {
                scene: scene.scene,
                at,
            });
        } else if self.double_click_released(id) {
            actions.push(DockedLauncherAction::RenameScene { scene: scene.scene });
        } else if hit.clicked {
            actions.push(DockedLauncherAction::LaunchScene(scene.scene));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_docked_cell(
        &mut self,
        rect: Rect,
        track_id: u64,
        scene: u32,
        track_info: Option<&DockedTrackInfo>,
        cell: Option<&DockedLaunchCell>,
        highlighted_pool: Option<u64>,
        focused: bool,
        output: &mut DockedLauncherOutput,
    ) {
        let palette = self.theme().palette;
        let dark = self.theme().is_dark();
        let id = docked_cell_widget_id(track_id, scene);
        let hit = self.interact(id, rect);
        let menu = self.interact_button(id, rect, Button::Secondary);

        if menu.pressed {
            let at = self.pointer().unwrap_or_else(|| rect.center());
            output.actions.push(DockedLauncherAction::CellMenu {
                track: track_id,
                scene,
                at,
            });
        }

        let cell_r = self
            .theme()
            .radius(8.0)
            .min(rect.width * 0.5)
            .min(rect.height * 0.5);

        let Some(cell) = cell else {
            // Whisper-subtle translucent empty slot with crisp dashed outline; hover reveals Plus / Record cue.
            let armed = track_info.is_some_and(|t| t.armed);
            let bg = if hit.hovered {
                palette
                    .surface_hover
                    .with_alpha(if dark { 0.72 } else { 0.88 })
            } else {
                palette
                    .surface_panel
                    .with_alpha(if dark { 0.24 } else { 0.42 })
            };
            self.scene().push(Command::Rect {
                rect,
                radius: cell_r,
                color: bg,
            });
            dashed_rect(
                self.scene(),
                inset(rect, 1.5, 1.5),
                4.0,
                3.5,
                1.0,
                if hit.hovered {
                    palette.border_strong.with_alpha(0.92)
                } else {
                    palette
                        .border_subtle
                        .with_alpha(if dark { 0.58 } else { 0.76 })
                },
            );
            if hit.hovered {
                let c = rect.center();
                if armed {
                    self.scene().push(Command::Circle {
                        center: c,
                        radius: 6.5,
                        color: palette.state_rec.with_alpha(0.22),
                    });
                    self.scene().push(Command::Circle {
                        center: c,
                        radius: 4.0,
                        color: palette.state_rec,
                    });
                } else {
                    let plus_rect = Rect::new(c.x - 5.0, c.y - 5.0, 10.0, 10.0);
                    draw_icon(self.scene(), Icon::Plus, plus_rect, palette.text_secondary);
                }
            }
            if focused {
                self.scene().push(Command::Outline {
                    rect,
                    radius: cell_r,
                    width: 2.0,
                    color: palette.border_focus,
                });
            }
            if hit.clicked {
                output.actions.push(DockedLauncherAction::SelectCell {
                    track: track_id,
                    scene,
                });
            }
            return;
        };

        // Occupied cell: soft 8px rounded translucent card with glowing emerald active ring when playing.
        let panel_back = palette
            .surface_panel
            .with_alpha(if dark { 0.72 } else { 0.84 });
        let body_tint = cell.color.with_alpha(if dark {
            ClipAlphas::STANDARD.body + 0.04
        } else {
            ClipAlphas::STANDARD.body
        });
        let (state_wash, border_color, border_w, glow_color) = match cell.state {
            CellVisualState::Playing => (
                Some(palette.state_run.with_alpha(if dark { 0.16 } else { 0.12 })),
                palette.state_run,
                2.0,
                Some(palette.state_run.with_alpha(if dark { 0.42 } else { 0.28 })),
            ),
            CellVisualState::QueuedPlay => (
                Some(
                    palette
                        .state_queued
                        .with_alpha(if dark { 0.16 } else { 0.12 }),
                ),
                palette.state_queued,
                1.5,
                Some(
                    palette
                        .state_queued
                        .with_alpha(if dark { 0.28 } else { 0.20 }),
                ),
            ),
            CellVisualState::QueuedStop | CellVisualState::Stopping => (
                Some(palette.state_warn.with_alpha(0.14)),
                palette.state_warn,
                1.5,
                None,
            ),
            CellVisualState::Recording | CellVisualState::QueuedRecord => (
                Some(palette.state_rec.with_alpha(if dark { 0.22 } else { 0.16 })),
                palette.state_rec,
                2.0,
                Some(palette.state_rec.with_alpha(if dark { 0.38 } else { 0.26 })),
            ),
            CellVisualState::Idle | CellVisualState::Empty | CellVisualState::EmptyArmed => (
                None,
                cell.color.with_alpha(if hit.hovered {
                    0.72
                } else {
                    ClipAlphas::STANDARD.border * 0.85
                }),
                1.0,
                None,
            ),
        };

        if let Some(glow) = glow_color {
            self.scene().push(Command::Shadow {
                rect,
                radius: cell_r,
                offset: Point::new(0.0, 0.0),
                blur: 8.0,
                spread: 0.5,
                color: glow,
            });
        } else {
            self.scene().push(Command::Shadow {
                rect,
                radius: cell_r,
                offset: Point::new(0.0, 1.0),
                blur: 3.0,
                spread: 0.0,
                color: palette.shadow.with_alpha(if dark { 0.24 } else { 0.06 }),
            });
        }

        self.scene().push(Command::PushRoundedClip {
            rect,
            radius: cell_r,
        });
        self.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color: panel_back,
        });
        self.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color: body_tint,
        });
        if let Some(wash) = state_wash {
            self.scene().push(Command::Rect {
                rect,
                radius: 0.0,
                color: wash,
            });
        }
        if hit.hovered {
            self.scene().push(Command::Rect {
                rect,
                radius: 0.0,
                color: palette.highlight.with_alpha(if dark { 0.06 } else { 0.24 }),
            });
        }
        // Crisp 3px left track-color accent strip inside the rounded cell.
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, 3.0, rect.height),
            radius: 0.0,
            color: cell.color.with_alpha(0.92),
        });
        // Subtle top specular glint.
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.y + 0.5, rect.width, 1.0),
            radius: 0.0,
            color: palette.highlight.with_alpha(if dark { 0.14 } else { 0.52 }),
        });

        // LINK 2px top stripe + rounded compact tag pill.
        if let ShareView::Linked { pool, index, count } = cell.share {
            self.scene().push(Command::Rect {
                rect: Rect::new(rect.x + 3.0, rect.y, (rect.width - 3.0).max(0.0), 2.0),
                radius: 0.0,
                color: cell.color,
            });
            if rect.height >= 34.0 {
                let badge = ClipLinkBadge::linked(pool, index, count, Some(cell.color));
                if let Some(tag) = badge.compact_badge_text() {
                    let tag_w = (rect.width - 10.0).clamp(0.0, 42.0);
                    if tag_w >= 24.0 {
                        let tag_rect = Rect::new(
                            rect.right() - tag_w - 4.0,
                            rect.bottom() - 15.0,
                            tag_w,
                            11.5,
                        );
                        self.scene().push(Command::Rect {
                            rect: tag_rect,
                            radius: RADIUS_PILL,
                            color: palette
                                .surface_panel
                                .with_alpha(if dark { 0.65 } else { 0.78 }),
                        });
                        self.label(
                            tag_rect,
                            &tag,
                            TEXT_10,
                            palette.text_secondary,
                            Align::Center,
                        );
                    }
                }
            }
        }

        if cell.state == CellVisualState::Playing {
            let frac = if cell.progress.is_finite() {
                cell.progress.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let track_r = Rect::new(
                rect.x + 5.0,
                rect.bottom() - 4.5,
                (rect.width - 10.0).max(0.0),
                2.5,
            );
            self.scene().push(Command::Rect {
                rect: track_r,
                radius: 1.25,
                color: palette.shell_inset.with_alpha(0.65),
            });
            let sweep_w = track_r.width * frac;
            if sweep_w > 0.5 {
                self.scene().push(Command::Rect {
                    rect: Rect::new(track_r.x, track_r.y, sweep_w, track_r.height),
                    radius: 1.25,
                    color: palette.state_run,
                });
            }
        }

        self.scene().push(Command::PopClip);

        // Dashed alias highlight around sibling linked cells when pool is active.
        if let ShareView::Linked { pool, .. } = cell.share {
            if highlighted_pool == Some(pool) {
                dashed_rect(
                    self.scene(),
                    Rect::new(
                        rect.x - 1.0,
                        rect.y - 1.0,
                        rect.width + 2.0,
                        rect.height + 2.0,
                    ),
                    3.0,
                    2.0,
                    1.5,
                    palette.alias_highlight,
                );
            }
        }

        // Play/status glyph zone on the left side of the cell (dedicated launch click target).
        let play_zone = Rect::new(
            rect.x + 4.0,
            rect.y + 2.0,
            18.0,
            (rect.height - 4.0).max(12.0),
        );
        let play_id = DOCKED_PLAY_ROOT.keyed_pair(track_id, u64::from(scene));
        let play_hit = self.interact(play_id, expand_min_hit(play_zone).intersect(rect));
        let glyph_c = play_zone.center();
        let resolved_face = composite_over(
            body_tint,
            composite_over(panel_back, palette.surface_canvas),
        );

        match cell.state {
            CellVisualState::QueuedPlay | CellVisualState::QueuedRecord => {
                let ring_color = if cell.state == CellVisualState::QueuedRecord {
                    palette.state_rec
                } else {
                    palette.state_queued
                };
                let ring_rect = Rect::new(glyph_c.x - 7.0, glyph_c.y - 7.0, 14.0, 14.0);
                draw_quantize_ring(self, glyph_c, 6.0, cell.progress, ring_color);
                output
                    .progress_ring_slots
                    .push((track_id, scene, ring_rect, cell.progress));
                self.register_telemetry_slot(
                    crate::ui::SlotId::new(track_id.wrapping_mul(31) ^ u64::from(scene)),
                    ring_rect,
                    crate::ui::TelemetrySlotKind::ProgressRing,
                );
            }
            CellVisualState::QueuedStop | CellVisualState::Stopping => {
                let icon_rect = Rect::new(glyph_c.x - 4.5, glyph_c.y - 4.5, 9.0, 9.0);
                draw_icon(self.scene(), Icon::Stop, icon_rect, palette.state_warn);
            }
            CellVisualState::Recording => {
                self.scene().push(Command::Circle {
                    center: glyph_c,
                    radius: 6.5,
                    color: palette.state_rec.with_alpha(0.24),
                });
                self.scene().push(Command::Circle {
                    center: glyph_c,
                    radius: 4.0,
                    color: palette.state_rec,
                });
            }
            CellVisualState::Playing => {
                self.scene().push(Command::Circle {
                    center: glyph_c,
                    radius: 7.5,
                    color: palette.state_run.with_alpha(if dark { 0.22 } else { 0.16 }),
                });
                let icon_rect = Rect::new(glyph_c.x - 5.0, glyph_c.y - 5.0, 10.0, 10.0);
                draw_icon(self.scene(), Icon::Play, icon_rect, palette.state_run);
            }
            _ => {
                let ink = if play_hit.hovered {
                    cell.color.mix(palette.text_primary, 0.35)
                } else {
                    best_text_on(
                        resolved_face,
                        palette.text_primary,
                        Color::rgb(0x11, 0x14, 0x18),
                    )
                    .with_alpha(0.84)
                };
                let icon_rect = Rect::new(glyph_c.x - 5.0, glyph_c.y - 5.0, 10.0, 10.0);
                draw_icon(self.scene(), Icon::Play, icon_rect, ink);
            }
        }

        // Mandatory text label (D31: never rely on color alone).
        let text_rect = Rect::new(
            rect.x + 22.0,
            rect.y + 3.0,
            (rect.width - 25.0).max(0.0),
            (rect.height - 8.0).max(12.0),
        );
        let text_ink = best_text_on(
            resolved_face,
            palette.text_primary,
            Color::rgb(0x11, 0x14, 0x18),
        );
        self.label(
            text_rect,
            &cell.name,
            TEXT_10.medium(),
            text_ink,
            Align::Start,
        );

        self.scene().push(Command::Outline {
            rect,
            radius: cell_r,
            width: border_w,
            color: border_color,
        });
        if focused {
            self.scene().push(Command::Outline {
                rect: Rect::new(
                    rect.x - 1.0,
                    rect.y - 1.0,
                    rect.width + 2.0,
                    rect.height + 2.0,
                ),
                radius: cell_r + 1.0,
                width: 2.0,
                color: palette.border_focus,
            });
        }

        if play_hit.clicked {
            output.actions.push(DockedLauncherAction::Launch {
                track: track_id,
                scene,
            });
        } else if self.double_click_released(id) {
            output.actions.push(DockedLauncherAction::OpenCell {
                track: track_id,
                scene,
            });
        } else if hit.clicked {
            output.actions.push(DockedLauncherAction::SelectCell {
                track: track_id,
                scene,
            });
        }
    }
}

fn expand_min_hit(rect: Rect) -> Rect {
    let w = rect.width.max(MIN_HIT_SLOP);
    let h = rect.height.max(MIN_HIT_SLOP);
    Rect::new(rect.center().x - w * 0.5, rect.center().y - h * 0.5, w, h)
}

#[cfg(test)]
mod tests {
    use purloom_gfx::{Color, Point, Rect};

    use super::*;
    use crate::theme::{TRACK_DRUMS, TRACK_GREEN, TRACK_GUITAR, TRACK_VOCAL};
    use crate::views::arrangement::{LaneKind, TrackBand, TrackBands, TrackKindView};
    use crate::{Event, Modifiers, TextSystem, Ui};

    fn sample_bands() -> TrackBands {
        TrackBands::from_hierarchy(&[
            TrackBand::group(10, 0, false).with_height(48.0),
            TrackBand::standard(11)
                .with_depth(1)
                .with_height(72.0)
                .with_lanes(vec![(LaneKind::Automation(1), 40.0)]),
            TrackBand::standard(12).with_depth(1).with_height(96.0),
            TrackBand::group(20, 0, true).with_height(56.0),
            TrackBand::standard(21).with_depth(1).with_height(72.0), // hidden by folded group 20
            TrackBand::standard(30).with_height(64.0),
        ])
    }

    #[test]
    fn arbitration_three_state_transitions_and_non_disruptive_queue_replacement() {
        let mut arb = TrackPlaybackArbitration::arranger();
        assert!(!arb.is_overridden());
        assert_eq!(arb.owner, PlaybackOwner::Arranger);
        assert!(arb.pending.is_none());

        // Queueing a launch does NOT disturb current Arranger owner yet.
        arb.queue_launch(2, Some(3840));
        assert_eq!(arb.owner, PlaybackOwner::Arranger);
        assert!(!arb.is_overridden());
        assert_eq!(
            arb.cell_state_for_scene(2, true, false, false),
            CellVisualState::QueuedPlay
        );

        // Replacing queued launch with scene 4 preserves active owner cleanly.
        arb.queue_launch(4, Some(3840));
        assert_eq!(
            arb.cell_state_for_scene(2, true, false, false),
            CellVisualState::Idle
        );
        assert_eq!(
            arb.cell_state_for_scene(4, true, false, false),
            CellVisualState::QueuedPlay
        );

        // Committing transitions owner to Launcher{4} and sets overridden = true.
        assert!(arb.commit_pending());
        assert_eq!(arb.owner, PlaybackOwner::Launcher { scene: 4 });
        assert!(arb.is_overridden());
        assert_eq!(
            arb.cell_state_for_scene(4, true, false, false),
            CellVisualState::Playing
        );

        // Queueing return-to-arranger keeps scene 4 playing while marking it QueuedStop + countdown.
        arb.queue_return_to_arranger(Some(7680));
        arb.set_pending_progress(0.625);
        assert_eq!(arb.pending_return_progress(), Some(0.625));
        assert_eq!(arb.owner, PlaybackOwner::Launcher { scene: 4 });
        assert_eq!(
            arb.cell_state_for_scene(4, true, false, false),
            CellVisualState::QueuedStop
        );

        // Cancel pending restores Playing state without dropping audio.
        arb.cancel_pending();
        assert!(arb.pending.is_none());
        assert_eq!(
            arb.cell_state_for_scene(4, true, false, false),
            CellVisualState::Playing
        );

        // Queue and commit ReturnToArranger clears override cleanly.
        arb.queue_return_to_arranger(Some(7680));
        assert!(arb.commit_pending());
        assert_eq!(arb.owner, PlaybackOwner::Arranger);
        assert!(!arb.is_overridden());

        // Global count counts only overridden tracks.
        let all = [
            TrackPlaybackArbitration::arranger(),
            TrackPlaybackArbitration::launcher(0),
            TrackPlaybackArbitration::stopped(),
        ];
        assert_eq!(TrackPlaybackArbitration::overridden_track_count(&all), 2);
    }

    #[test]
    fn docked_launcher_rows_align_1_to_1_with_variable_height_track_bands() {
        let bands = sample_bands();
        // Band 21 is hidden by folded group 20 -> 5 visible bands.
        assert_eq!(bands.len(), 5);
        let tracks = vec![
            DockedTrackInfo::new(10, "Drums", TRACK_DRUMS, "Cobalt"),
            DockedTrackInfo::new(11, "Kick", TRACK_GUITAR, "Ochre"),
            DockedTrackInfo::new(12, "Snare", TRACK_VOCAL, "Terracotta"),
            DockedTrackInfo::new(20, "Synths", TRACK_GREEN, "Emerald"),
            DockedTrackInfo::new(30, "Bass", TRACK_DRUMS, "Cobalt"),
        ];
        let scenes = vec![
            SceneColumn::new(
                0,
                "Intro",
                vec![
                    (
                        11,
                        Some(DockedLaunchCell {
                            clip_id: 501,
                            name: "Kick A".into(),
                            color: TRACK_GUITAR,
                            color_label: "Ochre".into(),
                            notes: true,
                            state: CellVisualState::Playing,
                            share: ShareView::Linked {
                                pool: 77,
                                index: 1,
                                count: 2,
                            },
                            length_ticks: 3840,
                            progress: 0.4,
                        }),
                    ),
                    (
                        12,
                        Some(DockedLaunchCell {
                            clip_id: 502,
                            name: "Snare A".into(),
                            color: TRACK_VOCAL,
                            color_label: "Terracotta".into(),
                            notes: false,
                            state: CellVisualState::QueuedPlay,
                            share: ShareView::Independent,
                            length_ticks: 3840,
                            progress: 0.75,
                        }),
                    ),
                ],
            ),
            SceneColumn::new(1, "Chorus", vec![]),
        ];

        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = DockedLauncherState::default();
        let header_area = Rect::new(236.0, 0.0, 204.0, 38.0);
        let rows_area = Rect::new(236.0, 38.0, 204.0, 600.0);
        let scroll_y = 14.0;

        ui.begin_frame(1280, 720, 1.0, &[]);
        let view = DockedLauncherView {
            tracks: &tracks,
            scenes: &scenes,
            bands: &bands,
            vertical_offset: scroll_y,
            header_height: 38.0,
            highlighted_pool: Some(77),
            hint: None,
        };
        let out = ui.docked_launcher(header_area, rows_area, None, &view, &mut state);
        let _scene = ui.end_frame();

        assert_eq!(out.progress_ring_slots.len(), 1);
        assert_eq!(out.progress_ring_slots[0].0, 12);

        // Verify EVERY launcher cell aligns 1:1 with TrackBands::band_rect!
        for (band_idx, metric) in bands.metrics().iter().enumerate() {
            let expected_band = bands.band_rect(band_idx, 0.0, 100.0, scroll_y, rows_area.y);
            let cell = out
                .cell_rects
                .iter()
                .find(|(tid, sc, _)| *tid == metric.track_id.0 && *sc == 0)
                .expect("scene 0 cell drawn for visible band");
            assert_eq!(cell.2.y, (expected_band.y + DOCKED_CELL_INSET_Y).round());
            assert_eq!(
                cell.2.height,
                (expected_band.height - 2.0 * DOCKED_CELL_INSET_Y).round()
            );
        }
    }

    #[test]
    fn keyed_widget_ids_stay_invariant_under_track_reordering() {
        let id_before = docked_cell_widget_id(42, 3);
        let id_after = docked_cell_widget_id(42, 3);
        let other = docked_cell_widget_id(43, 3);
        assert_eq!(id_before, id_after);
        assert_ne!(id_before, other);

        let d_a = docked_cell_widget_id(42, 3);
        let d_b = docked_cell_widget_id(42, 4);
        assert_ne!(d_a, d_b);
    }

    #[test]
    fn docked_launcher_emits_global_restore_and_cell_menu() {
        let bands = TrackBands::new(vec![
            TrackBand::standard(1).with_kind(TrackKindView::Audio),
            TrackBand::standard(2).with_kind(TrackKindView::Instrument),
        ]);
        let mut t1 = DockedTrackInfo::new(1, "Audio 1", TRACK_DRUMS, "Cobalt");
        t1.arbitration = TrackPlaybackArbitration::launcher(0);
        let t2 = DockedTrackInfo::new(2, "Synth", TRACK_GREEN, "Emerald");
        let tracks = [t1, t2];
        let scenes = [SceneColumn::new(
            0,
            "Verse",
            vec![(
                1,
                Some(DockedLaunchCell {
                    clip_id: 9,
                    name: "Loop".into(),
                    color: Color::rgb(0x44, 0x8B, 0xCB),
                    color_label: "Cobalt".into(),
                    notes: false,
                    state: CellVisualState::Playing,
                    share: ShareView::Independent,
                    length_ticks: 3840,
                    progress: 0.5,
                }),
            )],
        )];

        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = DockedLauncherState::default();
        let header_area = Rect::new(236.0, 0.0, 160.0, 38.0);
        let rows_area = Rect::new(236.0, 38.0, 160.0, 300.0);
        let view = DockedLauncherView {
            tracks: &tracks,
            scenes: &scenes,
            bands: &bands,
            vertical_offset: 0.0,
            header_height: 38.0,
            highlighted_pool: None,
            hint: None,
        };

        ui.begin_frame(1280, 720, 0.0, &[]);
        let out1 = ui.docked_launcher(header_area, rows_area, None, &view, &mut state);
        ui.end_frame();
        assert_eq!(out1.overridden_count, 1);
        let restore_rect = out1.restore_all_rect.expect("restore cue shown when n > 0");
        let cell_rect = out1.cell_rects[0].2;

        // Frame 2: click global Restore arrangement cue.
        let click_restore = [
            Event::PointerPressed {
                at: restore_rect.center(),
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased {
                at: restore_rect.center(),
            },
        ];
        ui.begin_frame(1280, 720, 0.5, &click_restore);
        let out2 = ui.docked_launcher(header_area, rows_area, None, &view, &mut state);
        ui.end_frame();
        assert!(out2
            .actions
            .contains(&DockedLauncherAction::ReturnAllToArranger));

        // Frame 3: right-click cell emits CellMenu with track/scene/point.
        let menu_pt = Point::new(cell_rect.center().x + 8.0, cell_rect.center().y);
        let right_click = [Event::ButtonPressed {
            button: Button::Secondary,
            at: menu_pt,
            modifiers: Modifiers::default(),
        }];
        ui.begin_frame(1280, 720, 1.0, &right_click);
        let out3 = ui.docked_launcher(header_area, rows_area, None, &view, &mut state);
        ui.end_frame();
        assert!(out3.actions.iter().any(|a| matches!(
            a,
            DockedLauncherAction::CellMenu {
                track: 1,
                scene: 0,
                ..
            }
        )));
    }

    #[test]
    fn roving_focus_navigates_grid_and_clamps_bounds() {
        let bands = TrackBands::new(vec![
            TrackBand::standard(10),
            TrackBand::standard(20),
            TrackBand::standard(30),
        ]);
        let scenes = vec![
            SceneColumn::new(0, "S1", vec![]),
            SceneColumn::new(1, "S2", vec![]),
            SceneColumn::new(2, "S3", vec![]),
        ];
        let mut focus = step_launcher_focus(None, &bands, &scenes, 0, 0);
        assert_eq!(focus, Some((10, 0)));
        focus = step_launcher_focus(focus, &bands, &scenes, 1, 2);
        assert_eq!(focus, Some((20, 2)));
        focus = step_launcher_focus(focus, &bands, &scenes, 5, 5);
        assert_eq!(focus, Some((30, 2)));
        focus = step_launcher_focus(focus, &bands, &scenes, -10, -10);
        assert_eq!(focus, Some((10, 0)));
    }

    #[test]
    fn docked_launcher_double_click_scene_and_cell_do_not_misfire_single_click() {
        let bands = TrackBands::new(vec![TrackBand::standard(1).with_kind(TrackKindView::Audio)]);
        let tracks = [DockedTrackInfo::new(1, "Drums", TRACK_DRUMS, "Cobalt")];
        let scenes = [SceneColumn::new(
            0,
            "Verse",
            vec![(
                1,
                Some(DockedLaunchCell {
                    clip_id: 9,
                    name: "Beat".into(),
                    color: TRACK_DRUMS,
                    color_label: "Cobalt".into(),
                    notes: false,
                    state: CellVisualState::Idle,
                    share: ShareView::Independent,
                    length_ticks: 3840,
                    progress: 0.0,
                }),
            )],
        )];
        let view = DockedLauncherView {
            tracks: &tracks,
            scenes: &scenes,
            bands: &bands,
            vertical_offset: 0.0,
            header_height: 38.0,
            highlighted_pool: None,
            hint: None,
        };
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = DockedLauncherState::default();
        let header_area = Rect::new(236.0, 0.0, 160.0, 38.0);
        let rows_area = Rect::new(236.0, 38.0, 160.0, 200.0);

        ui.begin_frame(800, 300, 0.0, &[]);
        let out0 = ui.docked_launcher(header_area, rows_area, None, &view, &mut state);
        ui.end_frame();
        let scene_pt = out0.scene_header_rects[0].1.center();
        let cell_rect = out0.cell_rects[0].2;
        let cell_body_pt = Point::new(cell_rect.right() - 8.0, cell_rect.center().y);

        // Two-frame double-click on scene header: 2nd click MUST emit RenameScene and NEVER LaunchScene!
        let press_and_release =
            |ui: &mut Ui, state: &mut DockedLauncherState, pt: Point, t: f64| {
                ui.begin_frame(
                    800,
                    300,
                    t,
                    &[
                        Event::PointerMoved(pt),
                        Event::PointerPressed {
                            at: pt,
                            modifiers: Modifiers::default(),
                        },
                    ],
                );
                let p = ui.docked_launcher(header_area, rows_area, None, &view, state);
                ui.end_frame();
                ui.begin_frame(800, 300, t + 0.02, &[Event::PointerReleased { at: pt }]);
                let r = ui.docked_launcher(header_area, rows_area, None, &view, state);
                ui.end_frame();
                (p, r)
            };

        let _ = press_and_release(&mut ui, &mut state, scene_pt, 0.10);
        let (p2, r2) = press_and_release(&mut ui, &mut state, scene_pt, 0.22);
        assert!(
            p2.actions.is_empty(),
            "2nd press must not misfire: {:?}",
            p2.actions
        );
        assert_eq!(
            r2.actions,
            vec![DockedLauncherAction::RenameScene { scene: 0 }],
            "2nd release must ONLY RenameScene, never LaunchScene"
        );

        // Two-frame double-click on cell body: 2nd click MUST emit OpenCell and NEVER SelectCell!
        let _ = press_and_release(&mut ui, &mut state, cell_body_pt, 0.80);
        let (cp2, cr2) = press_and_release(&mut ui, &mut state, cell_body_pt, 0.92);
        assert!(
            cp2.actions.is_empty(),
            "2nd cell press must not misfire: {:?}",
            cp2.actions
        );
        assert_eq!(
            cr2.actions,
            vec![DockedLauncherAction::OpenCell { track: 1, scene: 0 }],
            "2nd cell release must ONLY OpenCell, never SelectCell"
        );
    }
}
