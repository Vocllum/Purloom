mod ask;
mod browser;
mod command_bar;
mod dock;
#[allow(dead_code)]
mod dock_tree;
mod inspector;
#[allow(dead_code)]
mod page_stack;
mod pages;
#[allow(dead_code)]
mod peek;
mod start;
mod status;
mod strip;
#[allow(dead_code)]
mod toolbar_fit;
mod transport;
#[allow(dead_code)]
mod window;

use purloom_gfx::{Command, Rect};

use crate::layout::{split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    BROWSER_WIDTH, DOCK_HEIGHT, INSPECTOR_WIDTH, MENU_STRIP_HEIGHT, MIN_PAGE_WIDTH, PAGES_HEIGHT,
    SPACE_3, STATUS_HEIGHT, TEXT_15, TRANSPORT_HEIGHT,
};
use crate::views::{
    ArrangementAction, ArrangementOutput, ArrangementState, ArrangementView, AudioState,
    AutomationState, DevicesState, LauncherAction, LauncherState, LauncherView, MixerAction,
    MixerState, MixerView, NotesOutput, NotesState,
};
use crate::{Align, Ui};

pub use ask::{AskQuestion, AskUnavailable, AskView};
pub use browser::BrowserAsk;
pub use browser::{
    browser_preview_rect, browser_volume_rect, preview_volume_db, preview_volume_position,
    preview_volume_text, BrowserAction, BrowserRow, BrowserState, BrowserView, PreviewButton,
    PreviewMark, PreviewVolume, RowKind, PREVIEW_VOLUME_FLOOR_DB,
};
pub use command_bar::{
    CommandAvailability, CommandBarResponse, CommandBarSelection, CommandBarState, CommandBarView,
    CommandListMode, CommandListView, CommandSuggestion,
};
pub use dock::{dock_body, DockAction, DockBody, DockView};
pub use inspector::{
    InputView, InspectorPanelAction, InspectorPanelState, InspectorPanelView, SelectionView,
};
pub use pages::{DetailTab, PagesAction, PagesView};
pub use start::{StartAction, StartView};
pub use status::{AudioChip, StatusAction, StatusView, Tone};
pub use strip::{pin_capacity, MenuTitle, PinAction, PinButton, PinGlyph, StripState, StripView};
pub use transport::{RecordPhase, RecordView, TransportAction, TransportState, TransportView};

#[allow(unused_imports)]
pub use dock_tree::{
    DockEdge, DockError, DockLayout, DockNode, DockNodeId, DockNodeSnapshot, DockOp, DockSnapshot,
    DockTree, DropTarget, PaneId, PaneKind, SolvedLeaf, SplitSize, SplitterHandle,
};
#[allow(unused_imports)]
pub use page_stack::{
    plan_breadcrumb_slots, resolve_page_nav, resolve_page_nav_event, BreadcrumbAction,
    BreadcrumbSlot, CrumbView, NavMouseButton, PageCrumb, PageNavCommand, PageNavKey,
    PageNavTrigger, PageStack, MAX_PAGE_HISTORY,
};
#[allow(unused_imports)]
pub use peek::{
    clamp_peek_rect, should_open_peek, should_open_peek_from_event, DockedPeekRecord, PeekAnchor,
    PeekCard, PeekCardAction, PeekCardState, PeekError, PeekId, PeekStack, PeekTarget,
    PeekTriggerInput, MAX_FLOATING_PEEKS, PEEK_ALT_CLICK_MAX_TRAVEL, PEEK_DEFAULT_HEIGHT,
    PEEK_DEFAULT_WIDTH, PEEK_HEADER_HEIGHT, PEEK_MIN_HEIGHT, PEEK_MIN_WIDTH,
};
#[allow(unused_imports)]
pub use toolbar_fit::{
    footer_fit_ids, footer_toolbar_fit, strip_pins_fit, transport_fit_ids, transport_toolbar_fit,
    FittedItem, ResponsiveShellPlan, ToolbarFit, ToolbarFitResult, ToolbarItem, ViewportBreakpoint,
    BREAKPOINT_COMPACT, BREAKPOINT_STANDARD, BREAKPOINT_WIDE, INSPECTOR_DEFAULT_WIDTH,
    INSPECTOR_STANDARD_WIDTH, LIBRARY_DEFAULT_WIDTH, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
    SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH,
};
#[allow(unused_imports)]
pub use window::{
    dock_node_widget_id, ChromeAction, EngineInfoView, FooterAction, FooterExtensionSlot,
    FooterPanelToggles, FooterView, NavAction, PaneHeader, PaneHost, ShellChrome, ShellFrameLayout,
    ShellNavOutput, ShellNavState, WindowId,
};

const DOCK_SHARE: f32 = 0.6;
const MIN_DOCK_PAGE: f32 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageView<'a> {
    Start(StartView<'a>),
    Arrangement(&'a ArrangementView),
    Mixer(&'a MixerView<'a>),
    Launcher(&'a LauncherView<'a>),
    Detail(&'a DockView<'a>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellView<'a> {
    pub strip: StripView<'a>,
    pub page: PageView<'a>,
    pub pages: Option<PagesView<'a>>,
    pub inspector: Option<InspectorPanelView<'a>>,
    pub browser: Option<BrowserView<'a>>,
    pub transport: Option<TransportView<'a>>,
    pub dock: Option<DockView<'a>>,
    pub status: StatusView<'a>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellState {
    pub strip: StripState,
    pub transport: TransportState,
    pub inspector: InspectorPanelState,
    pub browser: BrowserState,
    pub audio: AudioState,
    pub notes: NotesState,
    pub devices: DevicesState,
    pub automation: AutomationState,
    pub mixer: MixerState,
    pub launcher: LauncherState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShellAction {
    Menu { menu: usize, item: usize },
    Transport(TransportAction),
    Arrangement(ArrangementAction),
    OpenClip(u64),
    Start(StartAction),
    Pages(PagesAction),
    Inspector(InspectorPanelAction),
    Browser(BrowserAction),
    Dock(DockAction),
    Mixer(MixerAction),
    Launcher(LauncherAction),
    Status(StatusAction),
    Pin(PinAction),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellLayout {
    pub strip: Rect,
    pub transport: Rect,
    pub pages: Rect,
    pub inspector: Rect,
    pub browser: Rect,
    pub page: Rect,
    pub dock: Rect,
    pub status: Rect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShellParts {
    pub transport: bool,
    pub pages: bool,
    pub inspector: bool,
    pub browser: bool,
    pub dock: Option<f32>,
    pub full: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShellOutput {
    pub actions: Vec<ShellAction>,
    pub arrangement: Option<ArrangementOutput>,
    pub notes: Option<NotesOutput>,
    pub layout: ShellLayout,
}

pub fn shell_layout(area: Rect, transport: bool, dock: bool) -> ShellLayout {
    let parts = ShellParts {
        transport,
        dock: dock.then_some(DOCK_HEIGHT),
        ..ShellParts::default()
    };
    shell_layout_for(area, parts)
}

pub fn shell_layout_for(area: Rect, parts: ShellParts) -> ShellLayout {
    let area = tidy(area);
    let (strip, rest) = split_top(area, MENU_STRIP_HEIGHT);
    let (transport, rest) = split_top(
        rest,
        if parts.transport {
            TRANSPORT_HEIGHT
        } else {
            0.0
        },
    );
    let (pages, rest) = split_top(rest, if parts.pages { PAGES_HEIGHT } else { 0.0 });
    let (status, rest) = split_bottom(rest, STATUS_HEIGHT);
    let browser_width = if parts.browser {
        BROWSER_WIDTH.min((rest.width / 2.0).floor())
    } else {
        0.0
    };
    let spare = rest.width - browser_width - MIN_PAGE_WIDTH;
    let inspector_width = if parts.inspector && spare >= INSPECTOR_WIDTH {
        INSPECTOR_WIDTH
    } else {
        0.0
    };
    let (inspector, rest) = split_left(rest, inspector_width);
    let (browser, rest) = split_right(rest, browser_width);
    let room = (rest.height - MIN_DOCK_PAGE).max(0.0);
    let height = parts.dock.filter(|_| !parts.full).map_or(0.0, |wanted| {
        wanted.min((rest.height * DOCK_SHARE).floor()).min(room)
    });
    let (dock, page) = split_bottom(rest, height);
    ShellLayout {
        strip,
        transport,
        pages,
        inspector,
        browser,
        page,
        dock,
        status,
    }
}

impl Ui {
    pub fn shell(
        &mut self,
        area: Rect,
        view: &ShellView,
        state: &mut ShellState,
        arrangement: &mut ArrangementState,
    ) -> ShellOutput {
        let parts = ShellParts {
            transport: view.transport.is_some(),
            pages: view.pages.is_some(),
            inspector: view.inspector.is_some(),
            browser: view.browser.is_some(),
            dock: view.dock.as_ref().map(|dock| dock.height),
            full: matches!(view.page, PageView::Detail(_)),
        };
        let layout = shell_layout_for(area, parts);
        let mut actions = Vec::new();
        let mut page_output = None;
        let mut notes_output = None;
        match view.page {
            PageView::Start(start) => {
                let started = self.start_page(layout.page, &start);
                actions.extend(started.map(ShellAction::Start));
            }
            PageView::Arrangement(page) => {
                let output = self.arrangement(layout.page, page, arrangement);
                let picked = output.actions.iter().copied();
                actions.extend(picked.map(ShellAction::Arrangement));
                actions.extend(
                    output
                        .opened
                        .iter()
                        .map(|&clip| ShellAction::OpenClip(clip)),
                );
                page_output = Some(output);
            }
            PageView::Mixer(mixer) => {
                let moves = self.mixer_page(layout.page, mixer, &mut state.mixer);
                actions.extend(moves.into_iter().map(ShellAction::Mixer));
            }
            PageView::Launcher(launcher) => {
                let moves = self.launcher_page(layout.page, launcher, &mut state.launcher);
                actions.extend(moves.into_iter().map(ShellAction::Launcher));
            }
            PageView::Detail(detail) => {
                let (moves, shown) = self.dock(
                    layout.page,
                    detail,
                    &mut state.notes,
                    &mut state.devices,
                    &mut state.audio,
                    &mut state.automation,
                );
                actions.extend(moves.into_iter().map(ShellAction::Dock));
                notes_output = shown;
            }
        }
        if let (Some(dock), false) = (&view.dock, parts.full) {
            let (moves, shown) = self.dock(
                layout.dock,
                dock,
                &mut state.notes,
                &mut state.devices,
                &mut state.audio,
                &mut state.automation,
            );
            actions.extend(moves.into_iter().map(ShellAction::Dock));
            notes_output = shown;
        }
        if let Some(inspector) = &view.inspector {
            let moves = self.inspector_panel(layout.inspector, inspector, &mut state.inspector);
            actions.extend(moves.into_iter().map(ShellAction::Inspector));
        }
        if let Some(browser) = &view.browser {
            let moves = self.browser_panel(layout.browser, browser, &mut state.browser);
            actions.extend(moves.into_iter().map(ShellAction::Browser));
        }
        if let Some(pages) = &view.pages {
            let moves = self.page_strip(layout.pages, pages);
            actions.extend(moves.into_iter().map(ShellAction::Pages));
        }
        if let Some(transport) = &view.transport {
            let moves = self.transport_bar(layout.transport, transport, &mut state.transport);
            actions.extend(moves.into_iter().map(ShellAction::Transport));
        }
        actions.extend(
            self.status_bar(layout.status, &view.status)
                .map(ShellAction::Status),
        );
        let (chosen, pins) = self.menu_strip(layout.strip, &view.strip, &mut state.strip);
        actions.extend(chosen.map(|(menu, item)| ShellAction::Menu { menu, item }));
        actions.extend(pins.into_iter().map(ShellAction::Pin));
        ShellOutput {
            actions,
            arrangement: page_output,
            notes: notes_output,
            layout,
        }
    }

    pub fn drop_hint(&mut self, area: Rect, text: &str) {
        let area = tidy(area);
        if area.width <= 0.0 || area.height <= 0.0 {
            return;
        }
        self.begin_overlay();
        let accent = self.theme().palette.accent_selection;
        let frame = crate::layout::inset(area, SPACE_3, SPACE_3);
        let scene = self.scene();
        scene.push(Command::Rect {
            rect: area,
            radius: 0.0,
            color: accent.with_alpha(0.10),
        });
        crate::paint::stitch(scene, frame, area, accent);
        self.label(area, text, TEXT_15.medium(), accent, Align::Center);
        self.end_overlay();
    }
}
