use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use purloom_core::{ClipId, DeviceId, TrackId};
use purloom_gfx::{Point, Rect};
use purloom_ui::layout::{split_bottom, split_top};
use purloom_ui::theme::{MENU_STRIP_HEIGHT, PAGES_HEIGHT, STATUS_HEIGHT, TRANSPORT_HEIGHT};
use purloom_ui::views::{
    should_open_peek, ArrangeTool, DesignerMode, DeviceMode, DeviceRackState, DockNodeId, DockOp,
    DockTree, GraphState, KeyFoldMode, LauncherDockMode, MixerConsoleState, NavAction, PageCrumb,
    PaneKind, PeekError, PeekId, PeekTarget, PeekTriggerInput, RangeSelection, ScaleSpec,
    ShellFrameLayout, ShellLayout, ShellNavState, ShellParts, SplitSize, StripDensity,
    SurfaceDesignerState, ViewportBreakpoint, PEEK_DEFAULT_HEIGHT, PEEK_DEFAULT_WIDTH,
};
use purloom_ui::{Button, Event, Ui};

use super::command_bar::opening_key_can_type;
use super::preferences_modal::action_key_from_ui_key;
use super::{record, Dialog, Workbench, PROJECT_FILE};
use crate::editor::{ActionHandlerKind, ActionScope, AppAction, ArrangementTool};
use crate::lifecycle::Generation;
use crate::studio::{GraphCompileSummary, GraphStageSession, ProposalId, Request};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Clip,
    Devices,
    Automation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    Arrange,
    Mixer,
    Launcher,
}

pub(super) struct WorkspaceState {
    pub(super) mixer: MixerConsoleState,
    pub(super) device_rack: DeviceRackState,
    pub(super) graph: GraphState,
    pub(super) surface: SurfaceDesignerState,
    pub(super) surface_mode: DesignerMode,
    pub(super) range_selection: Option<RangeSelection>,
    pub(super) track_heights: BTreeMap<TrackId, f32>,
    pub(super) folded_groups: BTreeSet<TrackId>,
    pub(super) collapsed_devices: BTreeSet<DeviceId>,
    pub(super) collapsed_auto_lanes: BTreeSet<u64>,
    pub(super) bypassed_auto_lanes: BTreeSet<u64>,
    pub(super) hidden_note_layers: BTreeSet<u64>,
    pub(super) locked_note_layers: BTreeSet<u64>,
    pub(super) graph_stages: BTreeMap<DeviceId, GraphStageSession>,
    pub(super) graph_errors: BTreeMap<DeviceId, String>,
    pub(super) last_swap_tick: BTreeMap<DeviceId, i64>,
    pub(super) active_proposal_id: Option<ProposalId>,
    pub(super) proposal_audition: Option<(ProposalId, bool, f32, f32)>,
    pub(super) proposal_status: Option<String>,
    pub(super) cached_compile_summary:
        Option<(Generation, u64, Result<GraphCompileSummary, String>)>,
    pub(super) piano_fold: KeyFoldMode,
    pub(super) piano_scale: Option<ScaleSpec>,
    pub(super) piano_follow_selection: bool,
    pub(super) master_gain: f32,
    pub(super) master_mute: bool,
    pub(super) master_dim: bool,
    pub(super) master_mono: bool,
    pub(super) cue_gain: f32,
    pub(super) cue_mute: bool,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            mixer: MixerConsoleState::default(),
            device_rack: DeviceRackState::default(),
            graph: GraphState::default(),
            surface: SurfaceDesignerState::default(),
            surface_mode: DesignerMode::Edit,
            range_selection: None,
            track_heights: BTreeMap::new(),
            folded_groups: BTreeSet::new(),
            collapsed_devices: BTreeSet::new(),
            collapsed_auto_lanes: BTreeSet::new(),
            bypassed_auto_lanes: BTreeSet::new(),
            hidden_note_layers: BTreeSet::new(),
            locked_note_layers: BTreeSet::new(),
            graph_stages: BTreeMap::new(),
            graph_errors: BTreeMap::new(),
            last_swap_tick: BTreeMap::new(),
            active_proposal_id: None,
            proposal_audition: None,
            proposal_status: None,
            cached_compile_summary: None,
            piano_fold: KeyFoldMode::None,
            piano_scale: None,
            piano_follow_selection: true,
            master_gain: 1.0,
            master_mute: false,
            master_dim: false,
            master_mono: false,
            cue_gain: 1.0,
            cue_mute: false,
        }
    }
}

impl WorkspaceState {
    pub(super) fn reset_for_project(&mut self) {
        let density = self.mixer.density();
        let sections = self.mixer.sections;
        *self = Self::default();
        self.mixer.set_density(density);
        self.mixer.sections = sections;
    }
}

pub(super) struct NavState {
    pub(super) workspace: WorkspaceState,
    pub(super) dock: Option<ClipId>,
    pub(super) tab: Option<Tab>,
    pub(super) page: Page,
    pub(super) last_track: Option<TrackId>,
    pub(super) full: bool,
    pub(super) focus_dock: bool,
    pub(super) follow: bool,
    pub(super) inspector_open: bool,
    pub(super) inspector_reach: record::Reach,
    pub(super) shell_nav: ShellNavState,
    pub(super) arrangement_tool: ArrangementTool,
    pub(super) alt_press_origin: Option<Point>,
}

impl Default for NavState {
    fn default() -> Self {
        Self {
            workspace: WorkspaceState::default(),
            dock: None,
            tab: None,
            page: Page::default(),
            last_track: None,
            full: false,
            focus_dock: false,
            follow: true,
            inspector_open: true,
            inspector_reach: record::Reach::default(),
            shell_nav: ShellNavState {
                dock: DockTree::from_parts(ShellParts {
                    transport: true,
                    pages: true,
                    inspector: true,
                    browser: true,
                    dock: Some(224.0),
                    full: false,
                }),
                ..ShellNavState::default()
            },
            arrangement_tool: ArrangementTool::default(),
            alt_press_origin: None,
        }
    }
}

impl Workbench {
    pub fn mixer_density(&self) -> StripDensity {
        self.nav.workspace.mixer.density()
    }

    pub fn set_mixer_density(&mut self, density: StripDensity) {
        if self.nav.workspace.mixer.density() != density {
            self.nav.workspace.mixer.set_density(density);
            self.frame_state.touched += 1;
        }
    }

    pub fn launcher_dock_mode(&self) -> LauncherDockMode {
        self.view.state.launcher().mode
    }

    pub fn set_launcher_dock_mode(&mut self, mode: LauncherDockMode) {
        if self.view.state.launcher().mode != mode {
            self.view.state.launcher_mut().mode = mode;
            self.frame_state.touched += 1;
        }
    }

    pub fn open_page_arrange(&mut self) {
        self.nav.page = Page::Arrange;
        self.nav.full = false;
        self.nav.shell_nav.pages.push(PageCrumb::Arrangement);
        self.frame_state.touched += 1;
    }

    pub fn open_page_mixer(&mut self) {
        self.nav.page = Page::Mixer;
        self.nav.full = false;
        self.nav.shell_nav.pages.push(PageCrumb::Mixer);
        self.frame_state.touched += 1;
    }

    pub fn open_page_launcher(&mut self) {
        self.nav.page = Page::Launcher;
        self.nav.full = false;
        self.nav.shell_nav.pages.push(PageCrumb::LauncherFull);
        self.frame_state.touched += 1;
    }

    pub(super) fn set_default_detail_height(&mut self, height: f32) {
        let split = DockNodeId(4);
        if let Some(SplitSize::FixedSecond(current)) = self.nav.shell_nav.dock.split_size(split) {
            if (current - 224.0).abs() < 0.5 || (current - 300.0).abs() < 0.5 {
                let _ = self.nav.shell_nav.dock.apply(DockOp::Resize {
                    split,
                    size: SplitSize::FixedSecond(height),
                });
            }
        }
    }

    pub fn open_detail_devices(&mut self) {
        if self.current_track().is_none() {
            if let Some(first) = self.studio.project().tracks().first().map(|t| t.id) {
                self.nav.last_track = Some(first);
            }
        }
        self.nav.tab = Some(Tab::Devices);
        self.set_default_detail_height(224.0);
        self.sync_dock_from_flags();
        self.frame_state.touched += 1;
    }

    pub fn open_detail_automation(&mut self) {
        if self.current_track().is_none() {
            if let Some(first) = self.studio.project().tracks().first().map(|t| t.id) {
                self.nav.last_track = Some(first);
            }
        }
        self.nav.tab = Some(Tab::Automation);
        self.set_default_detail_height(300.0);
        self.sync_dock_from_flags();
        self.frame_state.touched += 1;
    }

    pub fn open_detail_clip(&mut self, clip: ClipId) {
        let project = self.studio.project();
        if project.clips().contains_key(&clip) || project.note_clip(clip).is_some() {
            self.nav.dock = Some(clip);
            self.nav.tab = Some(Tab::Clip);
            self.open_subject();
            self.set_default_detail_height(300.0);
            self.sync_dock_from_flags();
            self.frame_state.touched += 1;
        }
    }

    pub fn set_device_mode(&mut self, mode: DeviceMode) {
        if self.detail.devices.mode != mode {
            self.release_devices();
            self.detail.devices.mode = mode;
            self.frame_state.touched += 1;
        }
    }

    pub fn set_detail_expanded(&mut self, expanded: bool) {
        if self.nav.full != expanded {
            self.nav.full = expanded;
            self.frame_state.touched += 1;
        }
    }
    pub(super) fn focused_scope(&self) -> ActionScope {
        if self.dialog() != Dialog::None {
            return ActionScope::Modal;
        }
        if self.nav.focus_dock {
            return match self.nav.tab {
                Some(Tab::Clip) if self.dock_is_notes() => ActionScope::PianoRoll,
                Some(Tab::Clip) => ActionScope::Audio,
                Some(Tab::Devices) => ActionScope::Graph,
                Some(Tab::Automation) => ActionScope::Automation,
                None => self.page_scope(),
            };
        }
        self.page_scope()
    }

    fn page_scope(&self) -> ActionScope {
        match self.nav.page {
            Page::Arrange => ActionScope::Arrangement,
            Page::Mixer => ActionScope::Mixer,
            Page::Launcher => ActionScope::Launcher,
        }
    }

    pub(super) fn active_scopes(&self) -> Vec<ActionScope> {
        let focused = self.focused_scope();
        if self.nav.focus_dock && self.dialog() == Dialog::None {
            ActionScope::nested_scope_chain(focused, self.page_scope())
        } else {
            ActionScope::scope_chain(focused)
        }
    }

    pub(super) fn sync_dock_from_flags(&mut self) {
        for (kind, open) in [
            (PaneKind::Inspector, self.nav.inspector_open),
            (PaneKind::Library, self.browser.open),
            (PaneKind::Detail, self.nav.tab.is_some()),
        ] {
            if let Some(leaf) = self.nav.shell_nav.dock.find_pane_kind_leaf(kind) {
                let _ = self.nav.shell_nav.dock.apply(DockOp::SetCollapsed {
                    leaf,
                    collapsed: !open,
                });
            }
        }
    }

    pub(super) fn sync_flags_from_dock(&mut self) {
        let probe =
            self.nav
                .shell_nav
                .dock
                .solve(Rect::new(0.0, 0.0, 1_920.0, 1_080.0), |_| true, false);
        if self
            .nav
            .shell_nav
            .dock
            .find_pane_kind_leaf(PaneKind::Inspector)
            .is_some()
        {
            self.nav.inspector_open = probe.pane_kind_rect(PaneKind::Inspector).is_some();
        }
        if self
            .nav
            .shell_nav
            .dock
            .find_pane_kind_leaf(PaneKind::Library)
            .is_some()
        {
            self.browser.open = probe.pane_kind_rect(PaneKind::Library).is_some();
        }
        if !self.nav.full
            && self
                .nav
                .shell_nav
                .dock
                .find_pane_kind_leaf(PaneKind::Detail)
                .is_some()
            && probe.pane_kind_rect(PaneKind::Detail).is_none()
        {
            self.nav.tab = None;
            self.nav.dock = None;
        }
    }

    pub(super) fn sync_page_from_crumb(&mut self) {
        match self.nav.shell_nav.pages.current().clone() {
            PageCrumb::Arrangement | PageCrumb::ContainerClip(_) => {
                self.nav.page = Page::Arrange;
                self.nav.full = false;
            }
            PageCrumb::Mixer => {
                self.nav.page = Page::Mixer;
                self.nav.full = false;
            }
            PageCrumb::LauncherFull => {
                self.nav.page = Page::Launcher;
                self.nav.full = false;
            }
            PageCrumb::ClipDetail(id) | PageCrumb::AudioClip(id) | PageCrumb::NoteClip(id) => {
                let clip_id = ClipId(id);
                let project = self.studio.project();
                if project.clips().contains_key(&clip_id) || project.note_clip(clip_id).is_some() {
                    self.nav.dock = Some(clip_id);
                    self.nav.tab = Some(Tab::Clip);
                    self.nav.full = true;
                    self.open_subject();
                }
            }
            PageCrumb::DeviceGraph { device, .. } => {
                self.detail.devices.active = Some(DeviceId(device));
                self.nav.tab = Some(Tab::Devices);
                self.nav.full = true;
            }
        }
    }

    pub(super) fn page_back(&mut self) -> bool {
        if self.nav.shell_nav.pages.back().is_some() {
            self.sync_page_from_crumb();
            self.frame_state.touched += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn page_forward(&mut self) -> bool {
        if self.nav.shell_nav.pages.forward().is_some() {
            self.sync_page_from_crumb();
            self.frame_state.touched += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn page_pop(&mut self) -> bool {
        if self.nav.shell_nav.pages.pop().is_some() {
            self.sync_page_from_crumb();
            self.frame_state.touched += 1;
            true
        } else {
            false
        }
    }

    pub fn set_edit_layout(&mut self, enabled: bool) {
        if self.nav.shell_nav.edit_layout != enabled {
            self.nav.shell_nav.edit_layout = enabled;
            self.persist_dock_preferences();
            self.frame_state.touched += 1;
        }
    }

    pub fn set_arrange_tool(&mut self, tool: ArrangeTool) {
        let mapped = match tool {
            ArrangeTool::Pointer => ArrangementTool::Pointer,
            ArrangeTool::Range => ArrangementTool::Range,
            ArrangeTool::Draw => ArrangementTool::Draw,
            ArrangeTool::Erase => ArrangementTool::Erase,
            ArrangeTool::Slice => ArrangementTool::Slice,
        };
        if self.nav.arrangement_tool != mapped {
            self.nav.arrangement_tool = mapped;
            self.view.state.set_tool(tool);
            self.frame_state.touched += 1;
        }
    }

    pub(super) fn set_editor_arrange_tool(&mut self, tool: ArrangementTool) {
        let ui_tool = match tool {
            ArrangementTool::Pointer => ArrangeTool::Pointer,
            ArrangementTool::Range => ArrangeTool::Range,
            ArrangementTool::Draw => ArrangeTool::Draw,
            ArrangementTool::Erase => ArrangeTool::Erase,
            ArrangementTool::Slice => ArrangeTool::Slice,
        };
        self.set_arrange_tool(ui_tool);
    }

    pub fn apply_nav_action(&mut self, action: NavAction, viewport: Rect) {
        let is_dock_change = matches!(
            action,
            NavAction::Dock(_)
                | NavAction::ToggleEditLayout
                | NavAction::ToggleLeftPane
                | NavAction::ToggleBottomPane
                | NavAction::ToggleRightPane
                | NavAction::PeekDock { .. }
                | NavAction::PeekUndock { .. }
        );
        self.nav.shell_nav.apply_nav(&action, viewport);
        self.sync_page_from_crumb();
        if is_dock_change {
            self.sync_flags_from_dock();
            self.persist_dock_preferences();
        }
        self.frame_state.touched += 1;
    }

    pub fn open_peek(
        &mut self,
        target: PeekTarget,
        at: Point,
        viewport: Rect,
    ) -> Result<PeekId, PeekError> {
        let preferred = Rect::new(
            at.x - PEEK_DEFAULT_WIDTH * 0.5,
            at.y - PEEK_DEFAULT_HEIGHT * 0.5,
            PEEK_DEFAULT_WIDTH,
            PEEK_DEFAULT_HEIGHT,
        );
        let result = self.nav.shell_nav.peeks.open(target, preferred, viewport);
        if result.is_ok() {
            self.frame_state.touched += 1;
        }
        result
    }

    pub(super) fn peek_target_from_selection(&self) -> Option<PeekTarget> {
        if let Some(clip) = self.single_selected_clip() {
            return Some(PeekTarget::Clip(clip.0));
        }
        if let Some(device) = self.detail.devices.active {
            if self.studio.project().device(device).is_some() {
                return Some(PeekTarget::Device(device.0));
            }
        }
        self.current_track().map(|track| PeekTarget::Track(track.0))
    }

    pub(super) fn toggle_peek(&mut self) {
        if self.nav.shell_nav.peeks.close_top_unpinned().is_some() {
            self.frame_state.touched += 1;
            return;
        }
        let Some(target) = self.peek_target_from_selection() else {
            return;
        };
        let viewport = self.frame_state.last.as_ref().map_or_else(
            || Rect::new(0.0, 0.0, 1_280.0, 720.0),
            |frame| {
                Rect::new(
                    frame.layout.strip.x,
                    frame.layout.strip.y,
                    frame.layout.strip.width.max(640.0),
                    (frame.layout.status.bottom() - frame.layout.strip.y).max(400.0),
                )
            },
        );
        let _ = self.open_peek(target, viewport.center(), viewport);
    }

    fn crumb_valid(&self, crumb: &PageCrumb) -> bool {
        let project = self.studio.project();
        match crumb {
            PageCrumb::Arrangement | PageCrumb::Mixer | PageCrumb::LauncherFull => true,
            PageCrumb::ClipDetail(id) | PageCrumb::ContainerClip(id) => {
                let clip_id = ClipId(*id);
                project.clips().contains_key(&clip_id) || project.note_clip(clip_id).is_some()
            }
            PageCrumb::AudioClip(id) => project.clips().contains_key(&ClipId(*id)),
            PageCrumb::NoteClip(id) => project.note_clip(ClipId(*id)).is_some(),
            PageCrumb::DeviceGraph { device, .. } => project.device(DeviceId(*device)).is_some(),
        }
    }

    fn peek_target_valid(&self, target: PeekTarget) -> bool {
        let project = self.studio.project();
        match target {
            PeekTarget::Track(id) => project.tracks().iter().any(|t| t.id == TrackId(id)),
            PeekTarget::Clip(id) => {
                let clip_id = ClipId(id);
                project.clips().contains_key(&clip_id) || project.note_clip(clip_id).is_some()
            }
            PeekTarget::Device(id) => project.device(DeviceId(id)).is_some(),
        }
    }

    pub(super) fn prune_shell_nav(&mut self) {
        let valid_crumbs: Vec<PageCrumb> = self
            .nav
            .shell_nav
            .pages
            .back
            .iter()
            .chain(std::iter::once(self.nav.shell_nav.pages.current()))
            .chain(self.nav.shell_nav.pages.forward.iter())
            .filter(|crumb| self.crumb_valid(crumb))
            .cloned()
            .collect();
        let before = self.nav.shell_nav.pages.current().clone();
        self.nav
            .shell_nav
            .pages
            .retain_valid(|crumb| valid_crumbs.contains(crumb));
        if self.nav.shell_nav.pages.current() != &before {
            self.sync_page_from_crumb();
        }
        let valid_peeks: Vec<PeekTarget> = self
            .nav
            .shell_nav
            .peeks
            .cards()
            .iter()
            .map(|c| c.target)
            .chain(
                self.nav
                    .shell_nav
                    .peeks
                    .docked_records()
                    .iter()
                    .map(|r| r.target),
            )
            .filter(|target| self.peek_target_valid(*target))
            .collect();
        self.nav
            .shell_nav
            .peeks
            .mark_stale_unless(|target| valid_peeks.contains(&target));
    }

    pub(super) fn dock_is_notes(&self) -> bool {
        self.notes_clip().is_some()
    }

    pub(super) fn notes_clip(&self) -> Option<ClipId> {
        self.detail()
            .filter(|id| self.studio.project().note_clip(*id).is_some())
    }

    pub(super) fn release_notes_capture(&mut self) {
        self.input_gate.drop_capture |= self.detail.notes_have_capture;
        self.nav.focus_dock = false;
        self.detail.pending_note_tool = None;
        self.detail.notes_have_capture = false;
        self.detail.note_editor.cancel_gesture();
        self.reset_notes_view();
    }

    fn reset_notes_view(&mut self) {
        let scroll = self.workspace_ui.notes.scroll.offset;
        self.workspace_ui.notes = purloom_ui::views::NotesState::default();
        self.workspace_ui.notes.scroll.offset = scroll;
    }

    pub(super) fn current_track(&self) -> Option<TrackId> {
        let project = self.studio.project();
        let exists = |id: TrackId| project.tracks().iter().any(|track| track.id == id);
        if let Some(track) = self.single_selected_track() {
            return Some(track);
        }
        let clip = self
            .single_selected_clip()
            .or(self.nav.dock.filter(|_| self.nav.tab == Some(Tab::Clip)));
        let of_clip = clip.and_then(|id| {
            let audio = project.clips().get(&id).map(|found| found.track);
            audio.or_else(|| project.note_clip(id).map(|found| found.track))
        });
        of_clip.or(self.nav.last_track).filter(|id| exists(*id))
    }

    pub(super) fn open_subject(&mut self) {
        match self.nav.dock {
            Some(id) if self.studio.project().note_clip(id).is_some() => {
                self.detail.note_editor.open(self.studio.project(), id);
            }
            _ => self.detail.note_editor.close(),
        }
    }

    pub(super) fn solve_shell_layout_with(
        &self,
        area: Rect,
        open: bool,
        inspector: bool,
        browser: bool,
    ) -> ShellLayout {
        let area = Rect::new(
            area.x.round(),
            area.y.round(),
            area.width.max(0.0).round(),
            area.height.max(0.0).round(),
        );
        let (strip, rest) = split_top(area, MENU_STRIP_HEIGHT);
        let (transport, rest) = split_top(rest, if open { TRANSPORT_HEIGHT } else { 0.0 });
        let (breadcrumbs, rest) = split_top(rest, if open { PAGES_HEIGHT } else { 0.0 });
        let (footer, dock_area) = split_bottom(rest, STATUS_HEIGHT);
        let mut override_dock = None;
        if inspector != self.nav.inspector_open || browser != self.browser.open {
            let mut copy = self.nav.shell_nav.dock.clone();
            for (kind, wanted) in [
                (PaneKind::Inspector, open && inspector),
                (PaneKind::Library, open && browser),
            ] {
                if let Some(leaf) = copy.find_pane_kind_leaf(kind) {
                    let _ = copy.apply(DockOp::SetCollapsed {
                        leaf,
                        collapsed: !wanted,
                    });
                }
            }
            override_dock = Some(copy);
        }
        let dock_tree = override_dock.as_ref().unwrap_or(&self.nav.shell_nav.dock);
        let dock = dock_tree.solve(
            dock_area,
            |pane| match pane.kind {
                PaneKind::Inspector => open && inspector,
                PaneKind::Library => open && browser,
                PaneKind::Detail => open && !self.nav.full && self.nav.tab.is_some(),
                PaneKind::Assistant => !self.studio.pending_proposals().is_empty(),
                PaneKind::Extension(id) => self.extension_host.pane_header(id).has_content,
                PaneKind::Peek(id) => self.nav.shell_nav.peeks.target_of(id).is_some(),
                PaneKind::LauncherDetached | PaneKind::MixerDock => false,
            },
            self.nav.shell_nav.edit_layout,
        );
        ShellFrameLayout {
            area,
            strip,
            transport,
            breadcrumbs,
            dock_area,
            footer,
            dock,
            breakpoint: ViewportBreakpoint::from_width(area.width),
        }
        .to_shell_layout()
    }

    pub(super) fn solve_shell_layout(&self, area: Rect, open: bool) -> ShellLayout {
        self.solve_shell_layout_with(area, open, self.nav.inspector_open, self.browser.open)
    }

    fn in_dock(&self, at: Point) -> bool {
        let Some(frame) = &self.frame_state.last else {
            return false;
        };
        let layout = frame.layout;
        layout.dock.contains(at)
            || (self.nav.full && self.nav.tab.is_some() && layout.page.contains(at))
    }

    pub(super) fn route_dock_focus(&mut self, ui: &Ui, events: &[Event]) {
        if self.dialog() != Dialog::None
            || self.modals.context.is_some()
            || self.command_bar.is_open()
        {
            self.nav.alt_press_origin = None;
            return;
        }
        let viewport = self.frame_state.last.as_ref().map_or_else(
            || Rect::new(0.0, 0.0, 1_280.0, 720.0),
            |frame| {
                Rect::new(
                    frame.layout.strip.x,
                    frame.layout.strip.y,
                    frame.layout.strip.width.max(640.0),
                    (frame.layout.status.bottom() - frame.layout.strip.y).max(400.0),
                )
            },
        );
        for event in events {
            match *event {
                Event::PointerPressed { at, modifiers }
                | Event::ButtonPressed {
                    button: Button::Primary,
                    at,
                    modifiers,
                } => {
                    if !ui.keeps_focus_at(at) {
                        self.nav.focus_dock = self.in_dock(at);
                    }
                    if modifiers.alt && !modifiers.control && !modifiers.meta && !modifiers.shift {
                        self.nav.alt_press_origin = Some(at);
                    } else {
                        self.nav.alt_press_origin = None;
                    }
                }
                Event::PointerReleased { at }
                | Event::ButtonReleased {
                    button: Button::Primary,
                    at,
                } => {
                    if let Some(origin) = self.nav.alt_press_origin.take() {
                        let travel = (at.x - origin.x).hypot(at.y - origin.y);
                        let trigger = PeekTriggerInput::AltClick {
                            modifiers: purloom_ui::Modifiers {
                                alt: true,
                                ..purloom_ui::Modifiers::default()
                            },
                            travel_px: travel,
                        };
                        if should_open_peek(trigger) {
                            if let Some(target) = self.peek_target_from_selection() {
                                let _ = self.open_peek(target, at, viewport);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn route_keys(&mut self, ui: &Ui, events: &[Event], width: f64) {
        if self.dialog() != Dialog::None
            || self.modals.context.is_some()
            || self.command_bar.is_open()
        {
            return;
        }
        let mac = cfg!(target_os = "macos");
        let scopes = self.active_scopes();
        for (index, event) in events.iter().enumerate() {
            let blocked = !ui.keyboard_free_at(index);
            let Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
            } = *event
            else {
                continue;
            };
            if let Some(action_key) = action_key_from_ui_key(key) {
                if let Some(id) = self
                    .registry
                    .resolve_key(action_key, modifiers, &scopes, mac, blocked)
                    .cloned()
                {
                    if let Some(desc) = self.registry.get(&id).cloned() {
                        if (!repeat || desc.repeatable)
                            && (self.studio.is_open() || desc.works_without_project)
                        {
                            let is_open_bar = matches!(
                                desc.handler,
                                ActionHandlerKind::App(AppAction::OpenCommandBar)
                            );
                            self.run_action(&id, width);
                            if is_open_bar
                                && self.command_bar.is_open()
                                && opening_key_can_type(event)
                            {
                                self.command_bar.pair_text();
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn release_devices(&mut self) {
        if self.detail.devices.holding()
            || self.nav.workspace.graph.holding()
            || self.nav.workspace.surface.holding()
        {
            self.input_gate.drop_capture = true;
        }
        self.detail.devices.abandon();
        self.nav.workspace.graph.release();
        self.nav.workspace.surface.release();
    }

    pub(super) fn release_automation(&mut self) {
        if self.detail.automation.holding() || self.workspace_ui.automation.holding() {
            self.input_gate.drop_capture = true;
        }
        self.detail.automation.release();
        self.workspace_ui.automation.release();
    }

    pub(super) fn guard_devices(&mut self, open: bool, layout: &ShellLayout) {
        let drawn = if self.nav.full && self.nav.tab.is_some() {
            layout.page
        } else {
            layout.dock
        };
        let room = drawn.width > 0.0 && drawn.height > 0.0;
        if !(open && room && self.nav.tab == Some(Tab::Devices)) {
            self.release_devices();
        }
        if !(open && room && self.nav.tab == Some(Tab::Automation)) {
            self.release_automation();
        }
        let flushed = self.detail.devices.flush(&mut self.studio);
        if flushed.changed {
            self.frame_state.touched += 1;
        }
        self.after(flushed);
    }

    pub(super) fn drops(&mut self, events: &[Event]) {
        for event in events {
            if self.dialog() != Dialog::None {
                break;
            }
            match event {
                Event::FilesHovered(paths) => self.input_gate.hovering = paths.len(),
                Event::FilesCancelled => self.input_gate.hovering = 0,
                Event::FilesDropped(paths) => {
                    self.input_gate.hovering = 0;
                    self.drop_files(paths);
                }
                _ => {}
            }
        }
        if self.dialog() != Dialog::None {
            self.input_gate.hovering = 0;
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
}
