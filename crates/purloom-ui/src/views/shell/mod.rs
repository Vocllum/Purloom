mod dock;
mod start;
mod status;
mod strip;
mod transport;

use purloom_gfx::Rect;

use crate::layout::{split_bottom, split_top, tidy};
use crate::theme::{DOCK_HEIGHT, MENU_STRIP_HEIGHT, STATUS_HEIGHT, TRANSPORT_HEIGHT};
use crate::views::{ArrangementAction, ArrangementOutput, ArrangementState, ArrangementView};
use crate::Ui;

pub use dock::{DockAction, DockView};
pub use start::{StartAction, StartView};
pub use status::{AudioChip, StatusAction, StatusView, Tone};
pub use strip::{MenuTitle, StripState, StripView};
pub use transport::{TransportAction, TransportState, TransportView};

const DOCK_SHARE: f32 = 0.45;
const MIN_DOCK_PAGE: f32 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageView<'a> {
    Start(StartView<'a>),
    Arrangement(&'a ArrangementView),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellView<'a> {
    pub strip: StripView<'a>,
    pub page: PageView<'a>,
    pub transport: Option<TransportView<'a>>,
    pub dock: Option<DockView<'a>>,
    pub status: StatusView<'a>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellState {
    pub strip: StripState,
    pub transport: TransportState,
    pub arrangement: ArrangementState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShellAction {
    Menu { menu: usize, item: usize },
    Transport(TransportAction),
    Arrangement(ArrangementAction),
    Start(StartAction),
    Dock(DockAction),
    Status(StatusAction),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellLayout {
    pub strip: Rect,
    pub transport: Rect,
    pub page: Rect,
    pub dock: Rect,
    pub status: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShellOutput {
    pub actions: Vec<ShellAction>,
    pub arrangement: Option<ArrangementOutput>,
    pub layout: ShellLayout,
}

/// Every region is a clamped slice of `area`, so any size, down to nothing, gives a valid layout.
pub fn shell_layout(area: Rect, transport: bool, dock: bool) -> ShellLayout {
    let area = tidy(area);
    let (strip, rest) = split_top(area, MENU_STRIP_HEIGHT);
    let (transport, rest) = split_top(rest, if transport { TRANSPORT_HEIGHT } else { 0.0 });
    let (status, rest) = split_bottom(rest, STATUS_HEIGHT);
    let room = (rest.height - MIN_DOCK_PAGE).max(0.0);
    let height = if dock {
        DOCK_HEIGHT
            .min((rest.height * DOCK_SHARE).floor())
            .min(room)
    } else {
        0.0
    };
    let (dock, page) = split_bottom(rest, height);
    ShellLayout {
        strip,
        transport,
        page,
        dock,
        status,
    }
}

impl Ui {
    /// Draws the whole window frame over `area`; dialogs and toasts are drawn by the caller afterwards.
    pub fn shell(&mut self, area: Rect, view: &ShellView, state: &mut ShellState) -> ShellOutput {
        let layout = shell_layout(area, view.transport.is_some(), view.dock.is_some());
        let mut actions = Vec::new();
        let mut arrangement = None;
        match view.page {
            PageView::Start(start) => {
                let started = self.start_page(layout.page, &start);
                actions.extend(started.map(ShellAction::Start));
            }
            PageView::Arrangement(page) => {
                let output = self.arrangement(layout.page, page, &mut state.arrangement);
                let picked = output.actions.iter().copied();
                actions.extend(picked.map(ShellAction::Arrangement));
                arrangement = Some(output);
            }
        }
        if let Some(dock) = &view.dock {
            actions.extend(self.dock(layout.dock, dock).map(ShellAction::Dock));
        }
        if let Some(transport) = &view.transport {
            let moves = self.transport_bar(layout.transport, transport, &mut state.transport);
            actions.extend(moves.into_iter().map(ShellAction::Transport));
        }
        actions.extend(
            self.status_bar(layout.status, &view.status)
                .map(ShellAction::Status),
        );
        let chosen = self.menu_strip(layout.strip, &view.strip, &mut state.strip);
        actions.extend(chosen.map(|(menu, item)| ShellAction::Menu { menu, item }));
        ShellOutput {
            actions,
            arrangement,
            layout,
        }
    }
}
