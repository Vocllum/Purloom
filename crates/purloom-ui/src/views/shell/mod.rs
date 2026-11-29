mod ask;
mod browser;
mod command_bar;
mod dock;
mod dock_tree;
mod page_stack;
mod peek;
mod start;
mod status;
mod strip;
mod toolbar_fit;
mod transport;
mod window;

use purloom_gfx::{Command, Rect};

use crate::layout::{inset, tidy};
use crate::theme::{SPACE_3, TEXT_15};
use crate::views::{ArrangementAction, LauncherAction, MixerAction};
use crate::{Align, Ui};

pub use ask::{AskQuestion, AskUnavailable, AskView};
pub use browser::BrowserAsk;
pub use browser::{
    browser_preview_rect, browser_volume_rect, preview_volume_db, preview_volume_position,
    preview_volume_text, BrowserAction, BrowserCategoryTab, BrowserRow, BrowserState, BrowserView,
    PreviewButton, PreviewMark, PreviewVolume, RowKind, PREVIEW_VOLUME_FLOOR_DB,
};
pub use command_bar::{
    CommandAvailability, CommandBarResponse, CommandBarSelection, CommandBarState, CommandBarView,
    CommandListMode, CommandListView, CommandSuggestion,
};
pub use dock::{dock_body, DockAction};
pub use start::{StartAction, StartView};
pub use status::{AudioChip, StatusAction, Tone};
pub use strip::{pin_capacity, MenuTitle, PinAction, PinButton, PinGlyph, StripState, StripView};
pub use transport::{RecordPhase, RecordView, TransportAction, TransportState, TransportView};

pub use dock_tree::{
    DockEdge, DockError, DockLayout, DockNode, DockNodeId, DockNodeSnapshot, DockOp, DockSnapshot,
    DockTree, DropTarget, PaneId, PaneKind, SolvedLeaf, SplitSize, SplitterHandle,
};
pub use page_stack::{
    plan_breadcrumb_slots, resolve_page_nav, resolve_page_nav_event, BreadcrumbAction,
    BreadcrumbSlot, CrumbView, NavMouseButton, PageCrumb, PageNavCommand, PageNavKey,
    PageNavTrigger, PageStack, MAX_PAGE_HISTORY,
};
pub use peek::{
    clamp_peek_rect, should_open_peek, should_open_peek_from_event, DockedPeekRecord, PeekAnchor,
    PeekCard, PeekCardAction, PeekCardState, PeekError, PeekId, PeekStack, PeekTarget,
    PeekTriggerInput, MAX_FLOATING_PEEKS, PEEK_ALT_CLICK_MAX_TRAVEL, PEEK_DEFAULT_HEIGHT,
    PEEK_DEFAULT_WIDTH, PEEK_HEADER_HEIGHT, PEEK_MIN_HEIGHT, PEEK_MIN_WIDTH,
};
pub use toolbar_fit::{
    footer_fit_ids, footer_toolbar_fit, strip_pins_fit, transport_fit_ids, transport_toolbar_fit,
    FittedItem, ResponsiveShellPlan, ToolbarFit, ToolbarFitResult, ToolbarItem, ViewportBreakpoint,
    BREAKPOINT_COMPACT, BREAKPOINT_STANDARD, BREAKPOINT_WIDE, INSPECTOR_DEFAULT_WIDTH,
    INSPECTOR_STANDARD_WIDTH, LIBRARY_DEFAULT_WIDTH, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
    SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH,
};
pub use window::{
    dock_node_widget_id, ChromeAction, EngineInfoView, FooterAction, FooterExtensionSlot,
    FooterPanelToggles, FooterView, NavAction, PaneHeader, PaneHost, ShellChrome, ShellFrameLayout,
    ShellNavOutput, ShellNavState, WindowId,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PagesAction {
    Page(usize),
    Detail(usize),
    Browser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorPanelAction {
    Close,
    Device(usize),
    Channels(usize),
    Refresh,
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

impl Ui {
    pub fn drop_hint(&mut self, area: Rect, text: &str) {
        let area = tidy(area);
        if area.width <= 0.0 || area.height <= 0.0 {
            return;
        }
        self.begin_overlay();
        let accent = self.theme().palette.accent_selection;
        let frame = inset(area, SPACE_3, SPACE_3);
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
