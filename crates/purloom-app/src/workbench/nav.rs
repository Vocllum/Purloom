use std::path::PathBuf;

use purloom_core::{ClipId, DeviceId, TrackId};
use purloom_gfx::{Point, Rect};
use purloom_ui::theme::{DOCK_HEIGHT, DOCK_TALL};
use purloom_ui::views::{
    should_open_peek, ArrangeTool, DockOp, NavAction, PageCrumb, PaneKind, PeekError, PeekId,
    PeekTarget, PeekTriggerInput, ShellLayout, ShellNavState, ShellParts, PEEK_DEFAULT_HEIGHT,
    PEEK_DEFAULT_WIDTH,
};
use purloom_ui::{Button, Event, Ui};

use super::command_bar::opening_key_can_type;
use super::preferences_modal::action_key_from_ui_key;
use super::{record, Dialog, Workbench, PROJECT_FILE};
use crate::editor::{ActionHandlerKind, ActionScope, AppAction, ArrangementTool};
use crate::studio::Request;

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

pub(super) struct NavState {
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
            dock: None,
            tab: None,
            page: Page::default(),
            last_track: None,
            full: false,
            focus_dock: false,
            follow: true,
            inspector_open: true,
            inspector_reach: record::Reach::default(),
            shell_nav: ShellNavState::default(),
            arrangement_tool: ArrangementTool::default(),
            alt_press_origin: None,
        }
    }
}

impl Workbench {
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
        ActionScope::scope_chain(self.focused_scope())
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
        let scroll = self.shell.notes.scroll.offset;
        self.shell.notes = purloom_ui::views::NotesState::default();
        self.shell.notes.scroll.offset = scroll;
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

    fn dock_height(&self) -> f32 {
        if self.dock_is_notes()
            || self.audio_open()
            || matches!(self.nav.tab, Some(Tab::Devices | Tab::Automation))
        {
            DOCK_TALL
        } else {
            DOCK_HEIGHT
        }
    }

    pub(super) fn shell_parts(&self, open: bool, dock: bool) -> ShellParts {
        ShellParts {
            transport: open,
            pages: open,
            inspector: open && self.nav.inspector_open,
            browser: open && self.browser.open,
            dock: dock.then(|| self.dock_height()),
            full: dock && self.nav.full,
        }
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
            // Honor explicit user overrides in legacy Keymap (`shortcuts.json`) first so
            // displaced global overrides (e.g., binding `1` to `toggle_snap`) always win.
            let legacy_override = self
                .keymap
                .action_for_event(event, blocked)
                .filter(|action| {
                    self.keymap
                        .overrides()
                        .iter()
                        .any(|(candidate, _)| candidate == action)
                });
            if let Some(action) = legacy_override {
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
                continue;
            }
            let scopes = self.active_scopes();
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
                            continue;
                        }
                    }
                }
            }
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

    pub(super) fn release_devices(&mut self) {
        if self.detail.devices.holding() || self.shell.devices.holding() {
            self.input_gate.drop_capture = true;
        }
        self.detail.devices.abandon();
        self.shell.devices.release();
    }

    pub(super) fn release_automation(&mut self) {
        if self.detail.automation.holding() || self.shell.automation.holding() {
            self.input_gate.drop_capture = true;
        }
        self.detail.automation.release();
        self.shell.automation.release();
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
