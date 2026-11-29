use purloom_gfx::{Color, Command, Point, Rect};

use super::dock_tree::{
    DockLayout, DockNodeId, DockOp, DockTree, DropTarget, PaneId, PaneKind, SolvedLeaf,
    SplitterHandle,
};
use super::page_stack::{BreadcrumbAction, CrumbView, PageCrumb, PageStack};
use super::peek::{PeekCardAction, PeekCardState, PeekId, PeekStack};
use super::status::{StatusAction, Tone};
use super::strip::{PinAction, StripState, StripView};
use super::toolbar_fit::{footer_fit_ids, footer_toolbar_fit, ViewportBreakpoint};
use super::transport::{TransportAction, TransportState, TransportView};
use super::ShellLayout;
use crate::backdrop::draw_shell_backdrop;
use crate::icons::draw_icon;
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::paint::{floating_island, tactile_pill};
use crate::theme::{
    ControlCraft, Theme, CONTROL_COMPACT, HOVER_SECONDS, ISLAND_GAP, ISLAND_RADIUS,
    MENU_STRIP_HEIGHT, PAGES_HEIGHT, RADIUS_CONTROL, RADIUS_PILL, SPACE_1, SPACE_2, SPACE_3,
    STATUS_HEIGHT, TEXT_10, TEXT_11, TEXT_12, TRANSPORT_HEIGHT,
};
use crate::{Align, Axis, CursorIcon, Icon, Ui, WidgetId};

const SHELL: WidgetId = WidgetId::new("shell");
const BREADCRUMBS_ID: WidgetId = SHELL.child(1);
const FOOTER_ID: WidgetId = SHELL.child(2);
const PANES_ID: WidgetId = SHELL.child(3);
const SPLITTERS_ID: WidgetId = SHELL.child(4);
const PEEKS_ID: WidgetId = SHELL.child(5);

const PANE_HEADER_HEIGHT: f32 = 28.0;
const TAB_MIN_WIDTH: f32 = 72.0;
const TAB_MAX_WIDTH: f32 = 144.0;
const FOOTER_TOGGLE_H: f32 = 19.0;
const FOOTER_TOGGLE_MIN_W: f32 = 24.0;
const FOOTER_TOGGLE_PAD_X: f32 = 12.0;
const FOOTER_ICON_SIDE: f32 = 12.0;
const FOOTER_ICON_GAP: f32 = 4.0;
const HOVER_CHANNEL: u8 = 0;

fn island_rect(rect: Rect) -> Rect {
    let half_gap = ISLAND_GAP * 0.5;
    if rect.width > ISLAND_GAP + 8.0 && rect.height > ISLAND_GAP + 8.0 {
        inset(rect, half_gap, half_gap)
    } else {
        rect
    }
}

fn tactile_pill_ink(theme: &Theme, active: bool) -> Color {
    let p = &theme.palette;
    if active {
        match theme.craft {
            ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => p.text_on_primary,
            ControlCraft::SeaGlass => p.accent_primary,
            ControlCraft::MoonlitGlass | ControlCraft::AnodizedAluminum => p.text_primary,
        }
    } else {
        p.text_secondary
    }
}

/// Stable multi-window identifier (`R2-F02` / `WindowShell` isolation).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub u64);

impl WindowId {
    pub const PRIMARY: Self = Self(0);

    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    pub const fn is_primary(self) -> bool {
        self.0 == 0
    }
}

/// Header metadata supplied by `PaneHost` for each docked pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneHeader<'a> {
    pub title: &'a str,
    /// Optional color swatch paired with a mandatory text label (Addendum §1).
    pub swatch: Option<(Color, &'a str)>,
    pub badge: Option<&'a str>,
    pub closable: bool,
    /// Optional expand/dock toggle state (`Some(false)` = show Expand, `Some(true)` = show Dock).
    pub expand: Option<bool>,
    /// False lets empty panes (e.g. Detail dock per D12) collapse without losing placement.
    pub has_content: bool,
}

impl<'a> PaneHeader<'a> {
    pub const fn new(title: &'a str) -> Self {
        Self {
            title,
            swatch: None,
            badge: None,
            closable: true,
            expand: None,
            has_content: true,
        }
    }

    pub const fn empty(title: &'a str) -> Self {
        Self {
            title,
            swatch: None,
            badge: None,
            closable: true,
            expand: None,
            has_content: false,
        }
    }

    pub const fn with_swatch(mut self, color: Color, label: &'a str) -> Self {
        self.swatch = Some((color, label));
        self
    }

    pub const fn with_badge(mut self, badge: &'a str) -> Self {
        self.badge = Some(badge);
        self
    }

    pub const fn with_closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    pub const fn with_expand(mut self, expanded: bool) -> Self {
        self.expand = Some(expanded);
        self
    }
}

/// Decoupled host interface allowing `Ui::shell` to draw panes, pages, and Peeks
/// without coupling the shell module to every editor's internal state.
pub trait PaneHost {
    fn header(&self, pane: PaneId) -> PaneHeader<'_>;

    fn crumb_view(&self, crumb: &PageCrumb) -> CrumbView<'_> {
        CrumbView::new(crumb.default_label())
    }

    fn peek_title(&self, card: &PeekCardState) -> &str {
        card.target.kind_label()
    }

    fn draw_pane(&mut self, ui: &mut Ui, pane: PaneId, rect: Rect);
    fn draw_page(&mut self, ui: &mut Ui, crumb: &PageCrumb, rect: Rect);
    fn draw_peek(&mut self, ui: &mut Ui, card: &PeekCardState, rect: Rect);
}

/// Grouped left / bottom / right panel toggle state shown in the footer (Addendum §3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FooterPanelToggles {
    pub left_open: bool,
    pub bottom_open: bool,
    pub right_open: bool,
    pub edit_layout: bool,
}

/// Extension mini-widget slot rendered in the footer (Addendum §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FooterExtensionSlot<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub value: &'a str,
    pub active: bool,
}

/// Real engine telemetry summary shown at the right edge of the footer (Addendum §3).
/// Never fabricates load percentages: when `load_pct` is `None`, only real rate/buffer text is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EngineInfoView<'a> {
    pub sample_rate: &'a str,
    pub buffer_size: &'a str,
    pub load_pct: Option<f32>,
    pub tone: Tone,
}

/// Bitwig-inspired structured footer bar view model (Addendum §3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FooterView<'a> {
    pub view_word: &'a str,
    pub panels: FooterPanelToggles,
    /// Explicit hint override; when `None`, falls back to `Ui::current_hint()`.
    pub hint: Option<&'a str>,
    pub extensions: &'a [FooterExtensionSlot<'a>],
    pub engine: Option<EngineInfoView<'a>>,
}

/// Interactions emitted by `Ui::footer_bar`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterAction {
    ToggleLeft,
    ToggleBottom,
    ToggleRight,
    ToggleEditLayout,
    ExtensionSlot(usize),
    EngineInfo,
}

/// Chrome bands rendered outside `DockTree` by `Ui::shell`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellChrome<'a> {
    pub strip: StripView<'a>,
    pub transport: Option<TransportView<'a>>,
    pub show_breadcrumbs: bool,
    pub footer: Option<FooterView<'a>>,
}

/// Per-window navigation, dock topology, and floating Peek state (`fe-shell-blueprint.md` §4.1).
#[derive(Clone, Debug, PartialEq)]
pub struct ShellNavState {
    pub window: WindowId,
    pub dock: DockTree,
    pub pages: PageStack,
    pub peeks: PeekStack,
    /// When `false`, dock split resize handles remain hidden (Addendum §2).
    pub edit_layout: bool,
    pub strip: StripState,
    pub transport: TransportState,
}

impl Default for ShellNavState {
    fn default() -> Self {
        Self::new(WindowId::PRIMARY)
    }
}

impl ShellNavState {
    pub fn new(window: WindowId) -> Self {
        Self {
            window,
            dock: DockTree::traditional_default(),
            pages: PageStack::default(),
            peeks: PeekStack::new(),
            edit_layout: false,
            strip: StripState::default(),
            transport: TransportState::default(),
        }
    }

    /// Applies a `NavAction` to this window's dock tree, page stack, or peek stack.
    pub fn apply_nav(&mut self, action: &NavAction, viewport: Rect) {
        match action {
            NavAction::Dock(op) => {
                let _ = self.dock.apply(op.clone());
            }
            NavAction::ToggleEditLayout => {
                self.edit_layout = !self.edit_layout;
            }
            NavAction::ToggleLeftPane => {
                self.toggle_pane_kind(PaneKind::Inspector);
            }
            NavAction::ToggleBottomPane => {
                self.toggle_pane_kind(PaneKind::Detail);
            }
            NavAction::ToggleRightPane => {
                self.toggle_pane_kind(PaneKind::Library);
            }
            NavAction::PagePush(crumb) => {
                self.pages.push(crumb.clone());
            }
            NavAction::PageBack => {
                let _ = self.pages.back();
            }
            NavAction::PageForward => {
                let _ = self.pages.forward();
            }
            NavAction::PagePop => {
                let _ = self.pages.pop();
            }
            NavAction::PageJumpTo(idx) => {
                let _ = self.pages.pop_to(*idx);
            }
            NavAction::Peek(peek_action) => match *peek_action {
                PeekCardAction::Focus(id) => {
                    self.peeks.bring_to_front(id);
                }
                PeekCardAction::TogglePin(id) => {
                    let _ = self.peeks.toggle_pin(id);
                }
                PeekCardAction::DockToEdge { id, edge } => {
                    let _ = self.peeks.dock_to_edge(id, &mut self.dock, edge);
                }
                PeekCardAction::ExpandToPage(id) => {
                    if let Some((target, false)) = self.peeks.target_of(id) {
                        let crumb = match target {
                            super::peek::PeekTarget::Device(d) => PageCrumb::DeviceGraph {
                                device: d,
                                suite_path: Vec::new(),
                            },
                            super::peek::PeekTarget::Clip(c) => PageCrumb::ClipDetail(c),
                            super::peek::PeekTarget::Track(_) => PageCrumb::Mixer,
                        };
                        self.pages.push(crumb);
                        self.peeks.close(id, Some(&mut self.dock));
                    }
                }
                PeekCardAction::Close(id) => {
                    self.peeks.close(id, Some(&mut self.dock));
                }
                PeekCardAction::MoveBy { id, delta } => {
                    let _ = self.peeks.move_by(id, delta, viewport);
                }
                PeekCardAction::ResizeBy { id, delta } => {
                    let _ = self.peeks.resize_by(id, delta, viewport);
                }
            },
            NavAction::PeekDock { id, target } => {
                let _ = self.peeks.dock_into(*id, &mut self.dock, *target);
            }
            NavAction::PeekUndock { id, rect } => {
                let _ = self.peeks.undock_from(*id, &mut self.dock, *rect, viewport);
            }
            NavAction::ToggleDetailExpand => {}
        }
    }

    fn toggle_pane_kind(&mut self, kind: PaneKind) {
        if let Some(leaf) = self.dock.find_pane_kind_leaf(kind) {
            let _ = self.dock.apply(DockOp::ToggleCollapsed { leaf });
        }
    }
}

/// Shell navigation and docking actions emitted by `Ui::shell`.
#[derive(Clone, Debug, PartialEq)]
pub enum NavAction {
    Dock(DockOp),
    ToggleEditLayout,
    ToggleLeftPane,
    ToggleBottomPane,
    ToggleRightPane,
    ToggleDetailExpand,
    PagePush(PageCrumb),
    PageBack,
    PageForward,
    PagePop,
    PageJumpTo(usize),
    Peek(PeekCardAction),
    PeekDock { id: PeekId, target: DropTarget },
    PeekUndock { id: PeekId, rect: Rect },
}

/// Chrome-level actions emitted by `Ui::shell`.
#[derive(Clone, Debug, PartialEq)]
pub enum ChromeAction {
    Menu { menu: usize, item: usize },
    Pin(PinAction),
    Transport(TransportAction),
    Footer(FooterAction),
    Status(StatusAction),
}

/// Solved shell layout for a frame, with a `to_shell_layout()` projection onto `ShellLayout`.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellFrameLayout {
    pub area: Rect,
    pub strip: Rect,
    pub transport: Rect,
    pub breadcrumbs: Rect,
    pub dock_area: Rect,
    pub dock: DockLayout,
    pub footer: Rect,
    pub breakpoint: ViewportBreakpoint,
}

impl ShellFrameLayout {
    /// Projects solved `DockTree` + chrome geometry onto `ShellLayout`.
    pub fn to_shell_layout(&self) -> ShellLayout {
        let zero = Rect::new(0.0, 0.0, 0.0, 0.0);
        ShellLayout {
            strip: self.strip,
            transport: self.transport,
            pages: self.breadcrumbs,
            inspector: self
                .dock
                .pane_kind_rect(PaneKind::Inspector)
                .unwrap_or(zero),
            browser: self.dock.pane_kind_rect(PaneKind::Library).unwrap_or(zero),
            page: self.dock.center,
            dock: self.dock.pane_kind_rect(PaneKind::Detail).unwrap_or(zero),
            status: self.footer,
        }
    }
}

/// Output returned by `Ui::shell`.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellNavOutput {
    pub nav: Vec<NavAction>,
    pub chrome: Vec<ChromeAction>,
    pub layout: ShellFrameLayout,
}

impl Ui {
    /// Renders the Bitwig-style structured Footer bar (Addendum §3):
    /// View word · Left/Bottom/Right panel toggles · Contextual hint bar (`ui.hint()`) ·
    /// Extension mini-widget slots · Engine info.
    pub fn footer_bar(&mut self, rect: Rect, view: &FooterView<'_>) -> Vec<FooterAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let theme = self.theme().clone();
        let footer = theme.components;
        let palette = theme.palette;
        let dark = theme.is_dark();
        let footer_fill = if dark {
            footer.footer_bg.with_alpha(0.86)
        } else {
            footer.footer_bg.with_alpha(0.94)
        };
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: footer_fill,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, 1.0),
            radius: 0.0,
            color: footer
                .footer_divider
                .with_alpha(if dark { 0.48 } else { 0.65 }),
        });

        self.push_clip(rect);
        let inner = inset(
            Rect::new(
                rect.x,
                rect.y + 1.0,
                rect.width,
                (rect.height - 1.0).max(0.0),
            ),
            SPACE_3,
            0.0,
        );
        let fit = footer_toolbar_fit(inner.width, view.extensions.len(), view.engine.is_some());
        let mut free = inner;

        if fit.is_visible(footer_fit_ids::VIEW_WORD) {
            let w = fit.width_of(footer_fit_ids::VIEW_WORD).min(free.width);
            let (slot, rest) = split_left(free, w);
            self.label(
                slot,
                view.view_word,
                TEXT_12.medium(),
                footer.footer_text,
                Align::Start,
            );
            free = advance_left_with_divider(
                self,
                rest,
                footer
                    .footer_divider
                    .with_alpha(if dark { 0.45 } else { 0.65 }),
            );
        }

        if fit.is_visible(footer_fit_ids::PANEL_TOGGLES) && free.width >= FOOTER_TOGGLE_MIN_W {
            let toggle_y = (free.y + (free.height - FOOTER_TOGGLE_H) * 0.5).round();
            let full_specs = [
                (
                    1u64,
                    Icon::PanelLeft,
                    "Inspector",
                    "L",
                    view.panels.left_open,
                    "Toggle left sidebar (Inspector)",
                    FooterAction::ToggleLeft,
                ),
                (
                    2u64,
                    Icon::PanelBottom,
                    "Detail",
                    "B",
                    view.panels.bottom_open,
                    "Toggle bottom dock (Detail)",
                    FooterAction::ToggleBottom,
                ),
                (
                    3u64,
                    Icon::PanelRight,
                    "Library",
                    "R",
                    view.panels.right_open,
                    "Toggle right sidebar (Library)",
                    FooterAction::ToggleRight,
                ),
                (
                    4u64,
                    Icon::Sliders,
                    "Edit",
                    "Edit",
                    view.panels.edit_layout,
                    "Toggle Edit Layout mode (show dock resize handles)",
                    FooterAction::ToggleEditLayout,
                ),
            ];
            let measure_pill = |ui: &mut Ui, text: &str, with_icon: bool| {
                let icon_w = if with_icon {
                    FOOTER_ICON_SIDE + FOOTER_ICON_GAP
                } else {
                    0.0
                };
                (ui.text()
                    .layout(text, TEXT_11.medium(), None)
                    .width()
                    .ceil()
                    + icon_w
                    + FOOTER_TOGGLE_PAD_X)
                    .max(FOOTER_TOGGLE_MIN_W)
            };
            let full_widths: [f32; 4] =
                full_specs.map(|(_, _, long_lbl, _, _, _, _)| measure_pill(self, long_lbl, true));
            let full_total: f32 =
                full_widths.iter().sum::<f32>() + SPACE_1 * (full_widths.len() as f32 - 1.0);
            // Use readable icon + panel names when width permits (e.g. 1280+); fall back cleanly when tight.
            let use_long = free.width >= full_total + 120.0;
            for ((child_id, icon, long_lbl, short_lbl, on, hint_text, act), full_w) in
                full_specs.into_iter().zip(full_widths)
            {
                let label = if use_long { long_lbl } else { short_lbl };
                let width = if use_long {
                    full_w
                } else {
                    measure_pill(self, short_lbl, false)
                };
                if free.width < width {
                    break;
                }
                let (slot, rest) = split_left(free, width);
                let btn = Rect::new(slot.x, toggle_y, width, FOOTER_TOGGLE_H);
                let reply = self.draw_footer_toggle_pill(
                    FOOTER_ID.child(child_id),
                    btn,
                    use_long.then_some(icon),
                    label,
                    on,
                );
                if reply.hovered {
                    self.hint(hint_text);
                }
                if reply.clicked {
                    actions.push(act);
                }
                let (_, after_gap) = split_left(rest, SPACE_1);
                free = after_gap;
            }
            free = advance_left_with_divider(
                self,
                free,
                footer
                    .footer_divider
                    .with_alpha(if dark { 0.45 } else { 0.65 }),
            );
        }

        if fit.is_visible(footer_fit_ids::ENGINE_INFO) {
            if let Some(engine) = view.engine {
                let w = fit.width_of(footer_fit_ids::ENGINE_INFO).min(free.width);
                let (slot, rest) = split_right(free, w);
                let text = format_engine_info(engine);
                let ink = engine_info_ink(engine, &palette);
                let badge_rect = Rect::new(
                    slot.x,
                    (slot.y + (slot.height - FOOTER_TOGGLE_H) * 0.5).round(),
                    slot.width,
                    FOOTER_TOGGLE_H,
                );
                let hit = self.interact(FOOTER_ID.child(20), badge_rect);
                if hit.hovered {
                    self.hint("Audio engine status");
                }
                if hit.clicked {
                    actions.push(FooterAction::EngineInfo);
                }
                let pill_bg = if hit.hovered {
                    palette.surface_hover
                } else {
                    palette
                        .shell_inset
                        .with_alpha(if dark { 0.72 } else { 0.65 })
                };
                self.scene().push(Command::Rect {
                    rect: badge_rect,
                    radius: RADIUS_PILL,
                    color: pill_bg,
                });
                self.scene().push(Command::Outline {
                    rect: badge_rect,
                    radius: RADIUS_PILL,
                    width: 1.0,
                    color: footer
                        .footer_divider
                        .with_alpha(if dark { 0.50 } else { 0.65 }),
                });
                let dot_color = match engine.tone {
                    Tone::Info
                        if engine.buffer_size != "Idle" && engine.sample_rate != "Audio Off" =>
                    {
                        palette.accent_run
                    }
                    Tone::Info => palette.text_muted,
                    Tone::Warning => palette.load_warn,
                    Tone::Error => palette.load_crit,
                };
                if badge_rect.width >= 32.0 {
                    self.scene().push(Command::Circle {
                        center: Point::new(badge_rect.x + 8.0, badge_rect.center().y),
                        radius: 2.8,
                        color: dot_color,
                    });
                }
                let text_rect = Rect::new(
                    badge_rect.x + 14.0,
                    badge_rect.y,
                    (badge_rect.width - 20.0).max(0.0),
                    badge_rect.height,
                );
                self.label(text_rect, &text, TEXT_11.mono().tabular(), ink, Align::End);
                free = shrink_right(rest, SPACE_3);
            }
        }

        if fit.is_visible(footer_fit_ids::EXTENSIONS) && !view.extensions.is_empty() {
            let budget = fit.width_of(footer_fit_ids::EXTENSIONS).min(free.width);
            let (ext_area, rest) = split_right(free, budget);
            let mut ext_cursor = ext_area;
            for (idx, ext) in view.extensions.iter().enumerate().rev() {
                let label = if ext.value.is_empty() {
                    ext.label.to_owned()
                } else {
                    format!("{} {}", ext.label, ext.value)
                };
                let needed = (self.text().layout(&label, TEXT_10, None).width().ceil() + 12.0)
                    .clamp(28.0, 96.0);
                if ext_cursor.width < needed {
                    break;
                }
                let (slot, rem) = split_right(ext_cursor, needed);
                let chip = Rect::new(
                    slot.x,
                    (slot.y + (slot.height - FOOTER_TOGGLE_H) * 0.5).round(),
                    slot.width,
                    FOOTER_TOGGLE_H,
                );
                let hit = self.interact(FOOTER_ID.child(100 + idx as u64), chip);
                let bg = if ext.active {
                    palette.surface_active
                } else if hit.hovered {
                    palette.surface_hover
                } else {
                    palette.surface_raised
                };
                self.scene().push(Command::Rect {
                    rect: chip,
                    radius: RADIUS_CONTROL,
                    color: bg,
                });
                self.scene().push(Command::Outline {
                    rect: chip,
                    radius: RADIUS_CONTROL,
                    width: 1.0,
                    color: footer.footer_divider,
                });
                self.label(
                    inset(chip, 4.0, 0.0),
                    &label,
                    TEXT_10,
                    footer.footer_text,
                    Align::Center,
                );
                if hit.hovered {
                    self.hint(ext.label);
                }
                if hit.clicked {
                    actions.push(FooterAction::ExtensionSlot(idx));
                }
                ext_cursor = shrink_right(rem, SPACE_1);
            }
            free = shrink_right(rest, SPACE_3);
        }

        if fit.is_visible(footer_fit_ids::HINT_BAR) && free.width > 8.0 {
            let hint_owned = view
                .hint
                .map(str::to_owned)
                .or_else(|| self.current_hint().map(str::to_owned));
            if let Some(hint_text) = hint_owned {
                self.label(free, &hint_text, TEXT_11, footer.footer_hint, Align::Start);
            }
        }

        self.pop_clip();
        actions
    }

    /// Decoupled R2 shell frame entry point (`fe-shell-blueprint.md` §4.1):
    /// renders chrome outside `DockTree`, solves recursive `DockTree`, draws panes and active
    /// `PageStack` page through `host`, renders `edit_layout` splitters, and renders floating Peeks.
    pub fn shell(
        &mut self,
        area: Rect,
        chrome: &ShellChrome<'_>,
        nav: &mut ShellNavState,
        host: &mut dyn PaneHost,
    ) -> ShellNavOutput {
        let area = tidy(area);
        let theme = self.theme().clone();
        let time_sec = self.frame_time();
        let reduced_motion = self.reduced_motion();
        let editing_focus = self.is_dragging() || self.wants_keyboard();
        draw_shell_backdrop(
            self.scene(),
            area,
            &theme,
            time_sec,
            reduced_motion,
            editing_focus,
        );

        let (strip, rest) = split_top(area, MENU_STRIP_HEIGHT);
        let (transport, rest) = split_top(
            rest,
            if chrome.transport.is_some() {
                TRANSPORT_HEIGHT
            } else {
                0.0
            },
        );
        let (breadcrumbs, rest) = split_top(
            rest,
            if chrome.show_breadcrumbs {
                PAGES_HEIGHT
            } else {
                0.0
            },
        );
        let (footer_rect, dock_area) = split_bottom(
            rest,
            if chrome.footer.is_some() {
                STATUS_HEIGHT
            } else {
                0.0
            },
        );

        let dock_layout = nav.dock.solve(
            dock_area,
            |pane| {
                if let PaneKind::Peek(peek_id) = pane.kind {
                    nav.peeks.target_of(peek_id).is_some()
                } else {
                    host.header(pane).has_content
                }
            },
            nav.edit_layout,
        );

        let mut nav_actions = Vec::new();
        let mut chrome_actions = Vec::new();

        let current_crumb = nav.pages.current().clone();
        if dock_layout.center.width > 0.0 && dock_layout.center.height > 0.0 {
            let center_island = island_rect(dock_layout.center);
            let clip_radius = theme.radius(ISLAND_RADIUS);
            floating_island(self.scene(), center_island, ISLAND_RADIUS, &theme);
            self.push_rounded_clip(center_island, clip_radius);
            host.draw_page(self, &current_crumb, center_island);
            self.pop_clip();
        }

        for leaf in &dock_layout.leaves {
            self.draw_dock_leaf(leaf, &nav.peeks, host, &mut nav_actions);
        }

        // 3. Splitter handles — ONLY rendered and interactive when `edit_layout` is enabled (Addendum §2).
        if nav.edit_layout {
            for handle in &dock_layout.splitters {
                self.draw_dock_splitter(handle, &mut nav_actions);
            }
        }

        if chrome.show_breadcrumbs && breadcrumbs.height > 0.0 {
            let trail = nav.pages.crumbs();
            let crumb_views: Vec<CrumbView<'_>> =
                trail.iter().map(|crumb| host.crumb_view(crumb)).collect();
            if let Some(act) = self.breadcrumbs(
                BREADCRUMBS_ID,
                breadcrumbs,
                &crumb_views,
                nav.pages.can_go_back(),
                nav.pages.can_go_forward(),
            ) {
                match act {
                    BreadcrumbAction::Back => nav_actions.push(NavAction::PageBack),
                    BreadcrumbAction::Forward => nav_actions.push(NavAction::PageForward),
                    BreadcrumbAction::JumpTo(index) => {
                        nav_actions.push(NavAction::PageJumpTo(index));
                    }
                }
            }
        }

        if let Some(transport_view) = &chrome.transport {
            let moves = self.transport_bar(transport, transport_view, &mut nav.transport);
            chrome_actions.extend(moves.into_iter().map(ChromeAction::Transport));
        }

        if !nav.peeks.cards().is_empty() {
            let cards: Vec<PeekCardState> = nav.peeks.cards().to_vec();
            self.begin_overlay();
            for card in &cards {
                let title = host.peek_title(card).to_owned();
                let card_id = PEEKS_ID.keyed(card.id.0);
                let actions = self.peek_card(card_id, card, &title, |ui, body_rect| {
                    host.draw_peek(ui, card, body_rect);
                });
                nav_actions.extend(actions.into_iter().map(NavAction::Peek));
            }
            self.end_overlay();
        }

        // 7. Footer status bar (drawn after workspace so `self.current_hint()` is populated).
        if let Some(footer_view) = &chrome.footer {
            let moves = self.footer_bar(footer_rect, footer_view);
            for act in moves {
                match act {
                    FooterAction::ToggleLeft => nav_actions.push(NavAction::ToggleLeftPane),
                    FooterAction::ToggleBottom => nav_actions.push(NavAction::ToggleBottomPane),
                    FooterAction::ToggleRight => nav_actions.push(NavAction::ToggleRightPane),
                    FooterAction::ToggleEditLayout => nav_actions.push(NavAction::ToggleEditLayout),
                    FooterAction::ExtensionSlot(_) | FooterAction::EngineInfo => {}
                }
                chrome_actions.push(ChromeAction::Footer(act));
            }
        }

        // 8. Top menu strip last so popups layer above floating Peek cards.
        let (chosen, pins) = self.menu_strip(strip, &chrome.strip, &mut nav.strip);
        chrome_actions.extend(chosen.map(|(menu, item)| ChromeAction::Menu { menu, item }));
        chrome_actions.extend(pins.into_iter().map(ChromeAction::Pin));

        let breakpoint = dock_layout.breakpoint;
        ShellNavOutput {
            nav: nav_actions,
            chrome: chrome_actions,
            layout: ShellFrameLayout {
                area,
                strip,
                transport,
                breadcrumbs,
                dock_area,
                dock: dock_layout,
                footer: footer_rect,
                breakpoint,
            },
        }
    }

    fn draw_dock_leaf(
        &mut self,
        leaf: &SolvedLeaf,
        peeks: &PeekStack,
        host: &mut dyn PaneHost,
        nav_actions: &mut Vec<NavAction>,
    ) {
        let rect = tidy(leaf.rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let island = island_rect(rect);
        let theme = self.theme().clone();
        let palette = theme.palette;
        let dark = theme.is_dark();
        let clip_radius = theme.radius(ISLAND_RADIUS);

        floating_island(self.scene(), island, ISLAND_RADIUS, &theme);
        self.push_rounded_clip(island, clip_radius);

        let top_pad = (island.y - rect.y).max(0.0);
        let header_h = (PANE_HEADER_HEIGHT - top_pad).max(20.0);
        let (header_rect, body_rect) = split_top(island, header_h);
        let sep_pad = SPACE_2.min(header_rect.width * 0.2);
        self.scene().push(Command::Rect {
            rect: Rect::new(
                header_rect.x + sep_pad,
                header_rect.bottom() - 1.0,
                (header_rect.width - sep_pad * 2.0).max(0.0),
                1.0,
            ),
            radius: 0.0,
            color: palette
                .border_subtle
                .with_alpha(if dark { 0.45 } else { 0.55 }),
        });

        let active_header = host.header(leaf.active_pane);
        let header_inner = inset(header_rect, SPACE_2, 0.0);
        let leaf_widget = PANES_ID.keyed(u64::from(leaf.leaf_id.0));

        let mut title_area = if active_header.closable {
            let (close_slot, rest) = split_right(header_inner, CONTROL_COMPACT);
            let close_rect = Rect::new(
                close_slot.x,
                (close_slot.y + (close_slot.height - CONTROL_COMPACT) * 0.5).round(),
                CONTROL_COMPACT,
                CONTROL_COMPACT,
            );
            let reply = self.draw_quiet_header_icon(leaf_widget.child(1), close_rect, Icon::Close);
            if reply.hovered {
                self.hint("Close pane");
            }
            if reply.clicked {
                if let PaneKind::Peek(peek_id) = leaf.active_pane.kind {
                    nav_actions.push(NavAction::Peek(PeekCardAction::Close(peek_id)));
                } else {
                    nav_actions.push(NavAction::Dock(DockOp::SetCollapsed {
                        leaf: leaf.leaf_id,
                        collapsed: true,
                    }));
                }
            }
            rest
        } else {
            header_inner
        };
        if let Some(expanded) = active_header.expand {
            let gap = if active_header.closable { SPACE_1 } else { 0.0 };
            let (slot, rest) = split_right(title_area, CONTROL_COMPACT + gap);
            let expand_rect = Rect::new(
                slot.x,
                (slot.y + (slot.height - CONTROL_COMPACT) * 0.5).round(),
                CONTROL_COMPACT,
                CONTROL_COMPACT,
            );
            let icon = if expanded {
                Icon::Collapse
            } else {
                Icon::Expand
            };
            let reply = self.draw_quiet_header_icon(leaf_widget.child(2), expand_rect, icon);
            if reply.hovered {
                self.hint("Toggle full-page detail editor");
            }
            if reply.clicked {
                nav_actions.push(NavAction::ToggleDetailExpand);
            }
            title_area = rest;
        }

        if leaf.tabs.len() > 1 {
            let tab_w =
                (title_area.width / leaf.tabs.len() as f32).clamp(TAB_MIN_WIDTH, TAB_MAX_WIDTH);
            let mut x = title_area.x;
            for (idx, &pane) in leaf.tabs.iter().enumerate() {
                let w = tab_w.min((title_area.right() - x).max(0.0));
                if w <= 8.0 {
                    break;
                }
                let tab_rect = Rect::new(
                    x,
                    title_area.y + 4.0,
                    (w - 4.0).max(4.0),
                    (title_area.height - 8.0).max(0.0),
                );
                let is_active = idx == leaf.active;
                let tab_id = leaf_widget.child(10 + idx as u64);
                let hit = self.interact(tab_id, tab_rect);
                if hit.clicked && !is_active {
                    nav_actions.push(NavAction::Dock(DockOp::ActivateTab {
                        leaf: leaf.leaf_id,
                        index: idx,
                    }));
                }
                let hover = self.ease(
                    tab_id,
                    HOVER_CHANNEL,
                    if hit.hovered { 1.0 } else { 0.0 },
                    HOVER_SECONDS,
                );
                if is_active {
                    tactile_pill(self.scene(), tab_rect, RADIUS_CONTROL, true, hover, &theme);
                } else if hover > 0.01 {
                    self.scene().push(Command::Rect {
                        rect: tab_rect,
                        radius: theme.radius(RADIUS_CONTROL),
                        color: palette.surface_hover.with_alpha(hover * 0.85),
                    });
                }
                let tab_title = host.header(pane).title.to_owned();
                let ink = tactile_pill_ink(&theme, is_active);
                self.label(
                    inset(tab_rect, SPACE_2, 0.0),
                    &tab_title,
                    TEXT_11.medium(),
                    ink,
                    Align::Start,
                );
                x += tab_w;
            }
        } else {
            let mut cursor = title_area;
            if let Some((swatch_color, swatch_label)) = active_header.swatch {
                let bar = Rect::new(
                    cursor.x,
                    cursor.y + 7.0,
                    4.0,
                    (cursor.height - 14.0).max(4.0),
                );
                self.scene().push(Command::Rect {
                    rect: bar,
                    radius: 2.0,
                    color: swatch_color,
                });
                let (_, rest) = split_left(cursor, 4.0 + SPACE_1);
                let label_w = self
                    .text()
                    .layout(swatch_label, TEXT_10, None)
                    .width()
                    .ceil()
                    + SPACE_2;
                let (tag_rect, rest) = split_left(rest, label_w.min(rest.width));
                self.label(
                    tag_rect,
                    swatch_label,
                    TEXT_10,
                    palette.text_muted,
                    Align::Start,
                );
                cursor = rest;
            }
            if let Some(badge) = active_header.badge {
                let badge_w = (self
                    .text()
                    .layout(badge, TEXT_10.medium(), None)
                    .width()
                    .ceil()
                    + 10.0)
                    .min(cursor.width * 0.45);
                if badge_w >= 20.0 {
                    let (badge_slot, rest) = split_right(cursor, badge_w + SPACE_1);
                    let badge_rect = Rect::new(
                        badge_slot.x + SPACE_1,
                        (badge_slot.y + (badge_slot.height - 16.0) * 0.5).round(),
                        badge_w,
                        16.0,
                    );
                    self.scene().push(Command::Rect {
                        rect: badge_rect,
                        radius: RADIUS_PILL,
                        color: palette.shell_inset,
                    });
                    self.label(
                        inset(badge_rect, 4.0, 0.0),
                        badge,
                        TEXT_10.medium(),
                        palette.text_secondary,
                        Align::Center,
                    );
                    cursor = rest;
                }
            }
            let title_text = active_header.title.to_owned();
            self.label(
                cursor,
                &title_text,
                TEXT_12.medium(),
                palette.text_primary,
                Align::Start,
            );
        }

        // Body: guard stale docked Peeks so editors never read deleted targets.
        if let PaneKind::Peek(peek_id) = leaf.active_pane.kind {
            if let Some((target, true)) = peeks.target_of(peek_id) {
                let msg = format!(
                    "Target removed ({} #{}) — Peek will not retarget.",
                    target.kind_label(),
                    target.entity_id()
                );
                self.label(
                    inset(body_rect, SPACE_3, SPACE_2),
                    &msg,
                    TEXT_12,
                    palette.accent_record,
                    Align::Start,
                );
                self.pop_clip();
                return;
            }
        }
        host.draw_pane(self, leaf.active_pane, body_rect);
        self.pop_clip();
    }

    fn draw_quiet_header_icon(
        &mut self,
        id: WidgetId,
        rect: Rect,
        icon: Icon,
    ) -> crate::Interaction {
        let hit = self.interact(id, rect);
        let hover = self.ease(
            id,
            HOVER_CHANNEL,
            if hit.hovered || hit.active { 1.0 } else { 0.0 },
            HOVER_SECONDS,
        );
        let theme = self.theme().clone();
        let p = theme.palette;
        let shape = Rect::new(
            rect.x.round(),
            rect.y.round(),
            rect.width.round(),
            rect.height.round(),
        );
        if hover > 0.01 {
            let fill = if hit.active {
                p.surface_active
            } else {
                p.surface_hover.with_alpha(hover)
            };
            self.scene().push(Command::Rect {
                rect: inset(shape, 1.0, 1.0),
                radius: theme.radius(RADIUS_CONTROL),
                color: fill,
            });
        }
        let icon_side = 12.0_f32.min(shape.width - 4.0).min(shape.height - 4.0);
        let icon_box = Rect::new(
            (shape.center().x - icon_side * 0.5).round(),
            (shape.center().y - icon_side * 0.5).round(),
            icon_side,
            icon_side,
        );
        let ink = if hit.hovered || hit.active {
            p.text_primary
        } else {
            p.text_secondary
        };
        draw_icon(self.scene(), icon, icon_box, ink);
        hit
    }

    fn draw_footer_toggle_pill(
        &mut self,
        id: WidgetId,
        rect: Rect,
        icon: Option<Icon>,
        label: &str,
        on: bool,
    ) -> crate::Interaction {
        let hit = self.interact(id, rect);
        let hover = self.ease(
            id,
            HOVER_CHANNEL,
            if hit.hovered { 1.0 } else { 0.0 },
            HOVER_SECONDS,
        );
        let theme = self.theme().clone();
        let shape = Rect::new(
            rect.x.round(),
            rect.y.round(),
            rect.width.round(),
            rect.height.round(),
        );
        tactile_pill(self.scene(), shape, RADIUS_CONTROL, on, hover, &theme);
        let ink = tactile_pill_ink(&theme, on);
        if let Some(icon) = icon {
            let inner = inset(shape, 5.0, 0.0);
            let icon_rect = Rect::new(
                inner.x,
                (inner.center().y - FOOTER_ICON_SIDE * 0.5).round(),
                FOOTER_ICON_SIDE,
                FOOTER_ICON_SIDE,
            );
            draw_icon(self.scene(), icon, icon_rect, ink);
            let (_, text_slot) = split_left(inner, FOOTER_ICON_SIDE + FOOTER_ICON_GAP);
            self.label(text_slot, label, TEXT_11.medium(), ink, Align::Start);
        } else {
            self.label(
                inset(shape, 3.0, 0.0),
                label,
                TEXT_11.medium(),
                ink,
                Align::Center,
            );
        }
        hit
    }

    fn draw_dock_splitter(&mut self, handle: &SplitterHandle, nav_actions: &mut Vec<NavAction>) {
        if !handle.visible {
            return;
        }
        let palette = self.theme().palette;
        let id = SPLITTERS_ID.keyed(u64::from(handle.split.0));
        let hit = self.interact(id, handle.hit_rect);
        if hit.hovered || hit.active {
            self.request_cursor(CursorIcon::ResizeHorizontal);
            self.hint("Drag to resize pane · Double-click to reset default");
        }
        let active_or_hot = hit.active || hit.hovered;
        let color = if active_or_hot {
            palette.accent_selection
        } else {
            palette.border_strong.with_alpha(0.75)
        };
        let pill = match handle.axis {
            Axis::Horizontal => {
                let pill_h = (handle.visual_rect.height * 0.18)
                    .clamp(28.0, 64.0)
                    .min(handle.visual_rect.height);
                Rect::new(
                    handle.visual_rect.center().x - 1.5,
                    (handle.visual_rect.center().y - pill_h * 0.5).round(),
                    3.0,
                    pill_h,
                )
            }
            Axis::Vertical => {
                let pill_w = (handle.visual_rect.width * 0.18)
                    .clamp(28.0, 64.0)
                    .min(handle.visual_rect.width);
                Rect::new(
                    (handle.visual_rect.center().x - pill_w * 0.5).round(),
                    handle.visual_rect.center().y - 1.5,
                    pill_w,
                    3.0,
                )
            }
        };
        if active_or_hot {
            self.scene().push(Command::Rect {
                rect: handle.visual_rect,
                radius: 1.0,
                color: palette.accent_selection.with_alpha(0.35),
            });
        }
        self.scene().push(Command::Rect {
            rect: pill,
            radius: 1.5,
            color,
        });
        if hit.double_clicked {
            nav_actions.push(NavAction::Dock(DockOp::ResetSplit {
                split: handle.split,
            }));
        } else if hit.active || hit.released {
            let delta = match handle.axis {
                Axis::Horizontal => hit.drag.x,
                Axis::Vertical => hit.drag.y,
            };
            if delta != 0.0 {
                nav_actions.push(NavAction::Dock(DockOp::ResizeByDelta {
                    split: handle.split,
                    delta_px: delta,
                    container_extent: handle.container_extent,
                }));
            }
        }
    }
}

fn advance_left_with_divider(ui: &mut Ui, rest: Rect, divider: Color) -> Rect {
    if rest.width <= SPACE_2 {
        return Rect::new(rest.right(), rest.y, 0.0, rest.height);
    }
    let (_, after_pad) = split_left(rest, SPACE_2);
    let line = Rect::new(
        after_pad.x,
        after_pad.y + 5.0,
        1.0,
        (after_pad.height - 10.0).max(0.0),
    );
    ui.scene().push(Command::Rect {
        rect: line,
        radius: 0.0,
        color: divider,
    });
    let (_, after_div) = split_left(after_pad, 1.0 + SPACE_2);
    after_div
}

fn shrink_right(rect: Rect, amount: f32) -> Rect {
    Rect::new(rect.x, rect.y, (rect.width - amount).max(0.0), rect.height)
}

fn format_engine_info(engine: EngineInfoView<'_>) -> String {
    match engine.load_pct.filter(|pct| pct.is_finite()) {
        Some(pct) => format!(
            "{} · {} · {:.0}%",
            engine.sample_rate,
            engine.buffer_size,
            pct.clamp(0.0, 999.0)
        ),
        None if !engine.buffer_size.is_empty() => {
            format!("{} · {}", engine.sample_rate, engine.buffer_size)
        }
        None => engine.sample_rate.to_owned(),
    }
}

fn engine_info_ink(engine: EngineInfoView<'_>, palette: &crate::theme::SemanticPalette) -> Color {
    if let Some(pct) = engine.load_pct.filter(|v| v.is_finite()) {
        if pct >= 85.0 {
            return palette.load_crit;
        } else if pct >= 60.0 {
            return palette.load_warn;
        }
    }
    match engine.tone {
        Tone::Info => palette.text_secondary,
        Tone::Warning => palette.load_warn,
        Tone::Error => palette.load_crit,
    }
}

/// Ensures `DockNodeId` is reachable from `window` tests and public callers.
pub fn dock_node_widget_id(node: DockNodeId) -> WidgetId {
    PANES_ID.keyed(u64::from(node.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::shell::peek::PeekTarget;
    use crate::TextSystem;

    struct DummyHost {
        detail_open: bool,
        drawn_panes: Vec<PaneId>,
        drawn_pages: Vec<PageCrumb>,
        drawn_peeks: Vec<PeekId>,
    }

    impl DummyHost {
        fn new(detail_open: bool) -> Self {
            Self {
                detail_open,
                drawn_panes: Vec::new(),
                drawn_pages: Vec::new(),
                drawn_peeks: Vec::new(),
            }
        }
    }

    impl PaneHost for DummyHost {
        fn header(&self, pane: PaneId) -> PaneHeader<'_> {
            match pane.kind {
                PaneKind::Detail if !self.detail_open => PaneHeader::empty("Detail"),
                _ => PaneHeader::new(pane.default_label()),
            }
        }

        fn draw_pane(&mut self, _ui: &mut Ui, pane: PaneId, _rect: Rect) {
            self.drawn_panes.push(pane);
        }

        fn draw_page(&mut self, ui: &mut Ui, crumb: &PageCrumb, _rect: Rect) {
            ui.hint("Arrangement ready");
            self.drawn_pages.push(crumb.clone());
        }

        fn draw_peek(&mut self, _ui: &mut Ui, card: &PeekCardState, _rect: Rect) {
            self.drawn_peeks.push(card.id);
        }
    }

    #[test]
    fn shell_draws_decoupled_host_layout_and_footer_hint() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut nav = ShellNavState::new(WindowId::PRIMARY);
        let mut host = DummyHost::new(true);
        let ext = [FooterExtensionSlot {
            id: "ext.meter",
            label: "LUFS",
            value: "-14.0",
            active: false,
        }];
        let chrome = ShellChrome {
            strip: StripView {
                menus: &[],
                project: "Lotus",
                dirty: false,
                pins: &[],
            },
            transport: None,
            show_breadcrumbs: true,
            footer: Some(FooterView {
                view_word: "Arrangement",
                panels: FooterPanelToggles {
                    left_open: true,
                    bottom_open: true,
                    right_open: true,
                    edit_layout: false,
                },
                hint: None,
                extensions: &ext,
                engine: Some(EngineInfoView {
                    sample_rate: "48 kHz",
                    buffer_size: "256",
                    load_pct: Some(18.0),
                    tone: Tone::Info,
                }),
            }),
        };

        let area = Rect::new(0.0, 0.0, 1680.0, 960.0);
        ui.begin_frame(1680, 960, 0.0, &[]);
        let output = ui.shell(area, &chrome, &mut nav, &mut host);
        let _scene = ui.end_frame();

        assert_eq!(host.drawn_pages, vec![PageCrumb::Arrangement]);
        assert!(host.drawn_panes.contains(&PaneId::inspector()));
        assert!(host.drawn_panes.contains(&PaneId::library()));
        assert!(host.drawn_panes.contains(&PaneId::detail()));
        assert!(!output.layout.dock.any_splitter_visible());

        let projected = output.layout.to_shell_layout();
        assert_eq!(projected.inspector.width, 272.0);
        assert_eq!(projected.browser.width, 300.0);
        assert_eq!(projected.dock.height, 188.0);
        assert_eq!(projected.page, output.layout.dock.center);
        assert_eq!(ui.current_hint(), Some("Arrangement ready"));
    }

    #[test]
    fn shell_renders_floating_peeks_and_skips_body_for_stale_target() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut nav = ShellNavState::new(WindowId(2));
        let area = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let live_id = nav
            .peeks
            .open(
                PeekTarget::Device(1),
                Rect::new(100.0, 100.0, 380.0, 240.0),
                area,
            )
            .unwrap();
        let stale_id = nav
            .peeks
            .open(
                PeekTarget::Clip(2),
                Rect::new(500.0, 100.0, 380.0, 240.0),
                area,
            )
            .unwrap();
        nav.peeks
            .mark_stale_unless(|target| target == PeekTarget::Device(1));

        let mut host = DummyHost::new(false);
        let chrome = ShellChrome {
            strip: StripView {
                menus: &[],
                project: "Lotus",
                dirty: false,
                pins: &[],
            },
            transport: None,
            show_breadcrumbs: false,
            footer: None,
        };

        ui.begin_frame(1600, 900, 0.0, &[]);
        let _output = ui.shell(area, &chrome, &mut nav, &mut host);
        let _scene = ui.end_frame();

        assert_eq!(host.drawn_peeks, vec![live_id]);
        assert!(!host.drawn_peeks.contains(&stale_id));
    }

    #[test]
    fn shell_nav_state_apply_nav_handles_toggle_page_and_peek_dock_roundtrip() {
        let mut nav = ShellNavState::new(WindowId::PRIMARY);
        let area = Rect::new(0.0, 0.0, 1600.0, 900.0);

        assert!(!nav.edit_layout);
        nav.apply_nav(&NavAction::ToggleEditLayout, area);
        assert!(nav.edit_layout);

        nav.apply_nav(&NavAction::PagePush(PageCrumb::NoteClip(55)), area);
        assert_eq!(nav.pages.current, PageCrumb::NoteClip(55));
        nav.apply_nav(&NavAction::PageBack, area);
        assert_eq!(nav.pages.current, PageCrumb::Arrangement);
        nav.apply_nav(&NavAction::PageForward, area);
        assert_eq!(nav.pages.current, PageCrumb::NoteClip(55));

        let peek_id = nav
            .peeks
            .open(
                PeekTarget::Device(9),
                Rect::new(40.0, 40.0, 360.0, 220.0),
                area,
            )
            .unwrap();
        nav.apply_nav(
            &NavAction::Peek(PeekCardAction::DockToEdge {
                id: peek_id,
                edge: crate::views::shell::dock_tree::DockEdge::Bottom,
            }),
            area,
        );
        assert_eq!(nav.peeks.floating_count(), 0);
        assert!(nav.dock.find_pane_leaf(PaneId::peek(peek_id)).is_some());
    }

    #[test]
    fn edit_layout_gates_splitter_visibility_and_drag_resize() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut nav = ShellNavState::new(WindowId::PRIMARY);
        let area = Rect::new(0.0, 0.0, 1680.0, 960.0);
        let chrome = ShellChrome {
            strip: StripView {
                menus: &[],
                project: "Lotus",
                dirty: false,
                pins: &[],
            },
            transport: None,
            show_breadcrumbs: false,
            footer: None,
        };

        let mut host = DummyHost::new(false);
        ui.begin_frame(1680, 960, 0.0, &[]);
        let out_locked = ui.shell(area, &chrome, &mut nav, &mut host);
        let _ = ui.end_frame();
        assert!(!out_locked.layout.dock.any_splitter_visible());

        let seam = purloom_gfx::Point::new(272.0, 300.0);
        let drag_to = purloom_gfx::Point::new(300.0, 300.0);
        ui.begin_frame(
            1680,
            960,
            0.1,
            &[
                crate::Event::PointerMoved(seam),
                crate::Event::PointerPressed {
                    at: seam,
                    modifiers: crate::Modifiers::default(),
                },
                crate::Event::PointerMoved(drag_to),
                crate::Event::PointerReleased { at: drag_to },
            ],
        );
        let out_locked_drag = ui.shell(area, &chrome, &mut nav, &mut host);
        let _ = ui.end_frame();
        assert!(out_locked_drag
            .nav
            .iter()
            .all(|a| !matches!(a, NavAction::Dock(DockOp::ResizeByDelta { .. }))));

        nav.edit_layout = true;
        ui.begin_frame(1680, 960, 0.2, &[]);
        let out_edit = ui.shell(area, &chrome, &mut nav, &mut host);
        let _ = ui.end_frame();
        assert!(out_edit.layout.dock.any_splitter_visible());

        ui.begin_frame(
            1680,
            960,
            0.3,
            &[
                crate::Event::PointerMoved(seam),
                crate::Event::PointerPressed {
                    at: seam,
                    modifiers: crate::Modifiers::default(),
                },
                crate::Event::PointerMoved(drag_to),
                crate::Event::PointerReleased { at: drag_to },
            ],
        );
        let out_edit_drag = ui.shell(area, &chrome, &mut nav, &mut host);
        let _ = ui.end_frame();
        assert!(out_edit_drag
            .nav
            .iter()
            .any(|a| matches!(a, NavAction::Dock(DockOp::ResizeByDelta { .. }))));
    }

    #[test]
    fn tide_shell_paints_ocean_backdrop_and_floating_rounded_islands() {
        let mut ui = Ui::new(TextSystem::bundled());
        ui.set_theme(Theme::tide());
        let mut nav = ShellNavState::new(WindowId::PRIMARY);
        let mut host = DummyHost::new(true);
        let area = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let chrome = ShellChrome {
            strip: StripView {
                menus: &[],
                project: "OceanSession",
                dirty: false,
                pins: &[],
            },
            transport: None,
            show_breadcrumbs: true,
            footer: None,
        };

        ui.begin_frame(1440, 900, 1.5, &[]);
        let _ = ui.shell(area, &chrome, &mut nav, &mut host);
        let scene = ui.end_frame();

        let has_ocean_wave_paths = scene
            .commands()
            .iter()
            .any(|cmd| matches!(cmd, Command::Path { .. }));
        assert!(
            has_ocean_wave_paths,
            "Tide shell backdrop must paint layered OceanWaves cubic-Bezier paths"
        );
        let rounded_clips = scene
            .commands()
            .iter()
            .filter(|cmd| {
                matches!(cmd, Command::PushRoundedClip { radius, .. } if (*radius - ISLAND_RADIUS).abs() < 0.01)
            })
            .count();
        assert!(
            rounded_clips >= 4,
            "center + inspector + detail + library must render inside rounded floating islands, got {rounded_clips}"
        );
    }
}
