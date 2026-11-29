use std::collections::HashSet;

use purloom_gfx::Rect;

use super::peek::PeekId;
use super::toolbar_fit::{
    ResponsiveShellPlan, ViewportBreakpoint, INSPECTOR_DEFAULT_WIDTH, INSPECTOR_STANDARD_WIDTH,
    LIBRARY_DEFAULT_WIDTH, SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH,
};
use super::ShellParts;
use crate::layout::{split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{BROWSER_WIDTH, DOCK_HEIGHT, INSPECTOR_WIDTH, MIN_PAGE_WIDTH};
use crate::Axis;

const DEFAULT_MIN_RATIO: f32 = 0.15;
const DEFAULT_MAX_RATIO: f32 = 0.85;
const DETAIL_MIN_HEIGHT: f32 = 120.0;
const DETAIL_MAX_HEIGHT: f32 = 640.0;
const DETAIL_MAX_SHARE: f32 = 0.6;
const MIN_CENTER_HEIGHT: f32 = 120.0;
const MIN_LEAF_EXTENT: f32 = 120.0;
const SPLITTER_HIT_PX: f32 = 6.0;
const SPLITTER_VISUAL_PX: f32 = 2.0;

/// Stable node identifier inside a `DockTree` for tracking split drags and drop targets (`G14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DockNodeId(pub u32);

/// Semantic kind of a dockable pane.
///
/// Note (`G18`): the docked Session Launcher lives inside the Arrangement page sharing track rows;
/// `LauncherDetached` is only for full/detached launcher placement.
/// Note (`G14`): a docked Peek card is represented solely as `PaneKind::Peek(PeekId)` inside a
/// `DockTree` leaf — never duplicated on `PeekAnchor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PaneKind {
    Inspector,
    /// Display name is `"Library"` per `PANE-1` (`D21` keeps display vocabulary decoupled).
    Library,
    Assistant,
    Detail,
    LauncherDetached,
    MixerDock,
    Peek(PeekId),
    Extension(u32),
}

impl PaneKind {
    pub const fn default_label(self) -> &'static str {
        match self {
            Self::Inspector => "Inspector",
            Self::Library => "Library",
            Self::Assistant => "Assistant",
            Self::Detail => "Detail",
            Self::LauncherDetached => "Launcher",
            Self::MixerDock => "Mixer",
            Self::Peek(_) => "Peek",
            Self::Extension(_) => "Extension",
        }
    }
}

/// Stable pane placement identity (`PANE-1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PaneId {
    pub kind: PaneKind,
    pub instance: u16,
}

impl PaneId {
    pub const fn new(kind: PaneKind) -> Self {
        Self { kind, instance: 0 }
    }

    pub const fn with_instance(kind: PaneKind, instance: u16) -> Self {
        Self { kind, instance }
    }

    pub const fn inspector() -> Self {
        Self::new(PaneKind::Inspector)
    }

    pub const fn library() -> Self {
        Self::new(PaneKind::Library)
    }

    pub const fn assistant() -> Self {
        Self::new(PaneKind::Assistant)
    }

    pub const fn detail() -> Self {
        Self::new(PaneKind::Detail)
    }

    pub const fn launcher_detached() -> Self {
        Self::new(PaneKind::LauncherDetached)
    }

    pub const fn mixer_dock() -> Self {
        Self::new(PaneKind::MixerDock)
    }

    pub const fn peek(id: PeekId) -> Self {
        Self::new(PaneKind::Peek(id))
    }

    pub const fn extension(id: u32) -> Self {
        Self::new(PaneKind::Extension(id))
    }

    pub const fn default_label(self) -> &'static str {
        self.kind.default_label()
    }
}

/// Edge of a leaf or center node for docking/splitting (`G14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DockEdge {
    Left,
    Right,
    Top,
    Bottom,
}

impl DockEdge {
    pub const fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Horizontal,
            Self::Top | Self::Bottom => Axis::Vertical,
        }
    }

    pub const fn is_first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

/// Target for moving/docking a pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DropTarget {
    /// Insert as a tab inside an existing leaf node.
    Tab { leaf: DockNodeId, index: usize },
    /// Split an existing leaf or center node along `edge`.
    Edge { node: DockNodeId, edge: DockEdge },
    /// Undock from the tree into floating space (caller manages floating rect).
    Float(Rect),
}

/// Sizing policy of a `DockNode::Split`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SplitSize {
    /// First child holds a fixed logical pixel extent (e.g. left Inspector sidebar).
    FixedFirst(f32),
    /// Second child holds a fixed logical pixel extent (e.g. right Library sidebar or bottom Detail dock).
    FixedSecond(f32),
    /// Fractional share `(0..1)` allocated to the first child.
    Ratio(f32),
}

/// Recursive dock tree node (`fe-shell-blueprint.md` §4.2, `G14`).
#[derive(Clone, Debug, PartialEq)]
pub enum DockNode {
    Leaf {
        id: DockNodeId,
        tabs: Vec<PaneId>,
        active: usize,
        min: (f32, f32),
        collapsed: bool,
    },
    Split {
        id: DockNodeId,
        axis: Axis,
        size: SplitSize,
        min_ratio: f32,
        max_ratio: f32,
        first: Box<DockNode>,
        second: Box<DockNode>,
    },
    /// Exactly one center workspace node per tree; hosts `PageStack`.
    Center { id: DockNodeId },
}

impl DockNode {
    pub fn id(&self) -> DockNodeId {
        match self {
            Self::Leaf { id, .. } | Self::Split { id, .. } | Self::Center { id } => *id,
        }
    }

    pub fn contains_center(&self) -> bool {
        match self {
            Self::Center { .. } => true,
            Self::Leaf { .. } => false,
            Self::Split { first, second, .. } => {
                first.contains_center() || second.contains_center()
            }
        }
    }

    pub fn contains_pane(&self, pane: PaneId) -> bool {
        match self {
            Self::Center { .. } => false,
            Self::Leaf { tabs, .. } => tabs.contains(&pane),
            Self::Split { first, second, .. } => {
                first.contains_pane(pane) || second.contains_pane(pane)
            }
        }
    }

    fn collect_panes(&self, out: &mut Vec<PaneId>) {
        match self {
            Self::Center { .. } => {}
            Self::Leaf { tabs, .. } => out.extend(tabs.iter().copied()),
            Self::Split { first, second, .. } => {
                first.collect_panes(out);
                second.collect_panes(out);
            }
        }
    }

    fn has_any_visible_content(&self, has_content: &impl Fn(PaneId) -> bool) -> bool {
        match self {
            Self::Center { .. } => true,
            Self::Leaf {
                tabs, collapsed, ..
            } => !collapsed && tabs.iter().any(|&pane| has_content(pane)),
            Self::Split { first, second, .. } => {
                first.has_any_visible_content(has_content)
                    || second.has_any_visible_content(has_content)
            }
        }
    }

    fn has_visible_non_center(&self, has_content: &impl Fn(PaneId) -> bool) -> bool {
        match self {
            Self::Center { .. } => false,
            Self::Leaf {
                tabs, collapsed, ..
            } => !collapsed && tabs.iter().any(|&pane| has_content(pane)),
            Self::Split { first, second, .. } => {
                first.has_visible_non_center(has_content)
                    || second.has_visible_non_center(has_content)
            }
        }
    }

    fn min_extent(&self, axis: Axis, has_content: &impl Fn(PaneId) -> bool) -> f32 {
        match self {
            Self::Center { .. } => match axis {
                Axis::Horizontal => MIN_PAGE_WIDTH,
                Axis::Vertical => MIN_CENTER_HEIGHT,
            },
            Self::Leaf {
                tabs,
                min,
                collapsed,
                ..
            } => {
                if *collapsed || !tabs.iter().any(|&pane| has_content(pane)) {
                    0.0
                } else {
                    match axis {
                        Axis::Horizontal => min.0.max(0.0),
                        Axis::Vertical => min.1.max(0.0),
                    }
                }
            }
            Self::Split {
                axis: split_axis,
                first,
                second,
                ..
            } => {
                let a = first.min_extent(axis, has_content);
                let b = second.min_extent(axis, has_content);
                if *split_axis == axis {
                    a + b
                } else {
                    a.max(b)
                }
            }
        }
    }
}

/// Structural operation applied to a `DockTree`.
#[derive(Clone, Debug, PartialEq)]
pub enum DockOp {
    Resize {
        split: DockNodeId,
        size: SplitSize,
    },
    ResizeByDelta {
        split: DockNodeId,
        delta_px: f32,
        container_extent: f32,
    },
    /// Double-clicking a splitter resets that split to its canonical default (`PANE-2`).
    ResetSplit {
        split: DockNodeId,
    },
    Move {
        pane: PaneId,
        to: DropTarget,
    },
    Swap {
        first: PaneId,
        second: PaneId,
    },
    Close {
        pane: PaneId,
    },
    SetCollapsed {
        leaf: DockNodeId,
        collapsed: bool,
    },
    ToggleCollapsed {
        leaf: DockNodeId,
    },
    ActivateTab {
        leaf: DockNodeId,
        index: usize,
    },
    /// Activates `pane` (and expands its leaf if collapsed).
    ActivatePane {
        pane: PaneId,
    },
    /// Shows `pane` if already in the tree, or splits it onto `edge` of the center workspace.
    EnsurePane {
        pane: PaneId,
        edge: DockEdge,
    },
}

/// Validation or mutation failure on a `DockTree`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockError {
    MissingCenter,
    MultipleCenters,
    DuplicateNodeId(DockNodeId),
    DuplicatePane(PaneId),
    EmptyLeaf(DockNodeId),
    InvalidActiveTab(DockNodeId),
    InvalidRatioBounds(DockNodeId),
    NonFiniteSplitSize(DockNodeId),
    NodeNotFound(DockNodeId),
    NotASplit(DockNodeId),
    NotALeaf(DockNodeId),
    PaneNotFound(PaneId),
    TabIndexOutOfBounds { leaf: DockNodeId, index: usize },
}

/// Solved rectangle for a visible leaf pane.
#[derive(Clone, Debug, PartialEq)]
pub struct SolvedLeaf {
    pub leaf_id: DockNodeId,
    pub tabs: Vec<PaneId>,
    pub active: usize,
    pub active_pane: PaneId,
    pub rect: Rect,
}

/// Interactive resize handle emitted for an active split boundary.
/// Per Addendum §2, `visible` is `true` ONLY when `edit_layout` mode is active.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitterHandle {
    pub split: DockNodeId,
    pub axis: Axis,
    pub hit_rect: Rect,
    pub visual_rect: Rect,
    pub visible: bool,
    pub container_extent: f32,
}

/// Complete solved geometry of a `DockTree` for a single frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DockLayout {
    pub area: Rect,
    pub center_id: DockNodeId,
    pub center: Rect,
    pub leaves: Vec<SolvedLeaf>,
    pub splitters: Vec<SplitterHandle>,
    /// Panes temporarily hidden because of viewport width/height constraints (`PANE-2`).
    /// Their placements remain intact in `DockTree` and restore when space returns.
    pub space_hidden: Vec<PaneId>,
    pub breakpoint: ViewportBreakpoint,
}

impl DockLayout {
    pub fn pane_rect(&self, pane: PaneId) -> Option<Rect> {
        self.leaves
            .iter()
            .find(|leaf| leaf.active_pane == pane)
            .map(|leaf| leaf.rect)
    }

    pub fn pane_kind_rect(&self, kind: PaneKind) -> Option<Rect> {
        self.leaves
            .iter()
            .find(|leaf| leaf.active_pane.kind == kind)
            .map(|leaf| leaf.rect)
    }

    pub fn leaf_for(&self, leaf_id: DockNodeId) -> Option<&SolvedLeaf> {
        self.leaves.iter().find(|leaf| leaf.leaf_id == leaf_id)
    }

    pub fn is_space_hidden(&self, pane: PaneId) -> bool {
        self.space_hidden.contains(&pane)
    }

    /// True if any splitter handle is visible (i.e. `edit_layout` was enabled).
    pub fn any_splitter_visible(&self) -> bool {
        self.splitters.iter().any(|handle| handle.visible)
    }
}

/// Plain-data serializable snapshot of a `DockTree` (parsed/persisted by `purloom-app`).
#[derive(Clone, Debug, PartialEq)]
pub struct DockSnapshot {
    pub version: u32,
    pub root: DockNodeSnapshot,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DockNodeSnapshot {
    Leaf {
        id: u32,
        tabs: Vec<PaneId>,
        active: usize,
        min: (f32, f32),
        collapsed: bool,
    },
    Split {
        id: u32,
        axis: Axis,
        size: SplitSize,
        min_ratio: f32,
        max_ratio: f32,
        first: Box<DockNodeSnapshot>,
        second: Box<DockNodeSnapshot>,
    },
    Center {
        id: u32,
    },
}

/// Recursive dock layout tree owning pane placements, split ratios, and collapse state.
#[derive(Clone, Debug, PartialEq)]
pub struct DockTree {
    root: DockNode,
    next: u32,
}

impl Default for DockTree {
    fn default() -> Self {
        Self::traditional_default()
    }
}

impl DockTree {
    /// Traditional DAW default layout aligned with D34, D27, D28, `PANE-1`, `PANE-2`, and `ASK-1`:
    /// - Left sidebar (`272 px`, clamped `240..=420`): `Inspector`
    /// - Center workspace (min `480 px`): `Center` (`PageStack`: Arrangement + docked Launcher, etc.)
    ///   over collapsible bottom `Detail` dock (`188 px`, collapses when empty per D12)
    /// - Right sidebar (`300 px`, clamped `240..=420`): `Library` over `Assistant` (collapsed by default per D28 / `ASK-1`)
    pub fn traditional_default() -> Self {
        let inspector = DockNode::Leaf {
            id: DockNodeId(2),
            tabs: vec![PaneId::inspector()],
            active: 0,
            min: (SIDEBAR_MIN_WIDTH, MIN_LEAF_EXTENT),
            collapsed: false,
        };
        let center = DockNode::Center { id: DockNodeId(5) };
        let detail = DockNode::Leaf {
            id: DockNodeId(6),
            tabs: vec![PaneId::detail()],
            active: 0,
            min: (MIN_PAGE_WIDTH, DETAIL_MIN_HEIGHT),
            collapsed: false,
        };
        let center_column = DockNode::Split {
            id: DockNodeId(4),
            axis: Axis::Vertical,
            size: SplitSize::FixedSecond(DOCK_HEIGHT),
            min_ratio: 0.2,
            max_ratio: 0.85,
            first: Box::new(center),
            second: Box::new(detail),
        };
        let library = DockNode::Leaf {
            id: DockNodeId(8),
            tabs: vec![PaneId::library()],
            active: 0,
            min: (SIDEBAR_MIN_WIDTH, MIN_LEAF_EXTENT),
            collapsed: false,
        };
        let assistant = DockNode::Leaf {
            id: DockNodeId(9),
            tabs: vec![PaneId::assistant()],
            active: 0,
            min: (SIDEBAR_MIN_WIDTH, MIN_LEAF_EXTENT),
            // D28 & ASK-1: Assistant starts closed in the lower-right sidebar slot.
            collapsed: true,
        };
        let right_sidebar = DockNode::Split {
            id: DockNodeId(7),
            axis: Axis::Vertical,
            size: SplitSize::Ratio(0.6),
            min_ratio: 0.25,
            max_ratio: 0.8,
            first: Box::new(library),
            second: Box::new(assistant),
        };
        let center_and_right = DockNode::Split {
            id: DockNodeId(3),
            axis: Axis::Horizontal,
            size: SplitSize::FixedSecond(LIBRARY_DEFAULT_WIDTH),
            min_ratio: DEFAULT_MIN_RATIO,
            max_ratio: DEFAULT_MAX_RATIO,
            first: Box::new(center_column),
            second: Box::new(right_sidebar),
        };
        let root = DockNode::Split {
            id: DockNodeId(1),
            axis: Axis::Horizontal,
            size: SplitSize::FixedFirst(INSPECTOR_DEFAULT_WIDTH),
            min_ratio: DEFAULT_MIN_RATIO,
            max_ratio: DEFAULT_MAX_RATIO,
            first: Box::new(inspector),
            second: Box::new(center_and_right),
        };
        Self { root, next: 10 }
    }

    pub fn classic() -> Self {
        Self::from_parts(ShellParts {
            transport: true,
            pages: true,
            inspector: true,
            browser: true,
            dock: Some(DOCK_HEIGHT),
            full: false,
        })
    }

    pub fn from_parts(parts: ShellParts) -> Self {
        let inspector = DockNode::Leaf {
            id: DockNodeId(2),
            tabs: vec![PaneId::inspector()],
            active: 0,
            min: (SIDEBAR_MIN_WIDTH, MIN_LEAF_EXTENT),
            collapsed: !parts.inspector,
        };
        let center = DockNode::Center { id: DockNodeId(5) };
        let detail_height = parts.dock.unwrap_or(DOCK_HEIGHT);
        let detail = DockNode::Leaf {
            id: DockNodeId(6),
            tabs: vec![PaneId::detail()],
            active: 0,
            min: (MIN_PAGE_WIDTH, DETAIL_MIN_HEIGHT),
            collapsed: parts.full || parts.dock.is_none(),
        };
        let center_column = DockNode::Split {
            id: DockNodeId(4),
            axis: Axis::Vertical,
            size: SplitSize::FixedSecond(detail_height.clamp(DETAIL_MIN_HEIGHT, DETAIL_MAX_HEIGHT)),
            min_ratio: 0.2,
            max_ratio: 0.85,
            first: Box::new(center),
            second: Box::new(detail),
        };
        let library = DockNode::Leaf {
            id: DockNodeId(7),
            tabs: vec![PaneId::library()],
            active: 0,
            min: (SIDEBAR_MIN_WIDTH, MIN_LEAF_EXTENT),
            collapsed: !parts.browser,
        };
        let center_and_right = DockNode::Split {
            id: DockNodeId(3),
            axis: Axis::Horizontal,
            size: SplitSize::FixedSecond(BROWSER_WIDTH),
            min_ratio: DEFAULT_MIN_RATIO,
            max_ratio: DEFAULT_MAX_RATIO,
            first: Box::new(center_column),
            second: Box::new(library),
        };
        let root = DockNode::Split {
            id: DockNodeId(1),
            axis: Axis::Horizontal,
            size: SplitSize::FixedFirst(INSPECTOR_WIDTH),
            min_ratio: DEFAULT_MIN_RATIO,
            max_ratio: DEFAULT_MAX_RATIO,
            first: Box::new(inspector),
            second: Box::new(center_and_right),
        };
        Self { root, next: 8 }
    }

    pub fn root(&self) -> &DockNode {
        &self.root
    }

    pub fn center_id(&self) -> DockNodeId {
        find_center_id(&self.root).unwrap_or(DockNodeId(0))
    }

    pub fn find_pane_leaf(&self, pane: PaneId) -> Option<DockNodeId> {
        find_pane_leaf(&self.root, pane)
    }

    pub fn find_pane_kind_leaf(&self, kind: PaneKind) -> Option<DockNodeId> {
        find_pane_kind_leaf(&self.root, kind)
    }

    pub fn is_pane_open(&self, pane: PaneId) -> bool {
        is_pane_open(&self.root, pane)
    }

    pub fn split_size(&self, split_id: DockNodeId) -> Option<SplitSize> {
        find_node(&self.root, split_id).and_then(|node| match node {
            DockNode::Split { size, .. } => Some(*size),
            _ => None,
        })
    }

    fn alloc_id(&mut self) -> DockNodeId {
        let id = DockNodeId(self.next);
        self.next = self.next.saturating_add(1);
        id
    }

    /// Validates all structural invariants: one Center, unique node IDs, unique panes, non-empty leaves,
    /// in-range active tabs, valid split ratio clamps, and finite sizes.
    pub fn validate(&self) -> Result<(), DockError> {
        let mut seen_nodes = HashSet::new();
        let mut seen_panes = HashSet::new();
        let mut centers = 0usize;
        validate_node(&self.root, &mut seen_nodes, &mut seen_panes, &mut centers)?;
        match centers {
            0 => Err(DockError::MissingCenter),
            1 => Ok(()),
            _ => Err(DockError::MultipleCenters),
        }
    }

    /// Solves concrete rectangles for all visible leaves, center workspace, and splitter handles.
    ///
    /// - Empty/collapsed panes occupy zero space without mutating the saved tree (`D12`).
    /// - Responsive viewport rules hide left sidebar first, then right sidebar when width runs out
    ///   (`PANE-2`), recording hidden panes in `DockLayout::space_hidden` while preserving placements.
    /// - Splitter handles have `visible = edit_layout` (Addendum §2).
    pub fn solve(
        &self,
        area: Rect,
        has_content: impl Fn(PaneId) -> bool,
        edit_layout: bool,
    ) -> DockLayout {
        let area = tidy(area);
        let plan = ResponsiveShellPlan::for_viewport(area.width, area.height);
        let mut leaves = Vec::new();
        let mut splitters = Vec::new();
        let mut space_hidden = Vec::new();
        let mut center = Rect::new(area.x, area.y, 0.0, 0.0);
        let center_id = self.center_id();

        let mut ctx = SolveCtx {
            plan,
            edit_layout,
            has_content: &has_content,
            leaves: &mut leaves,
            splitters: &mut splitters,
            space_hidden: &mut space_hidden,
            center: &mut center,
        };
        solve_node(&self.root, area, &mut ctx);

        DockLayout {
            area,
            center_id,
            center,
            leaves,
            splitters,
            space_hidden,
            breakpoint: plan.breakpoint,
        }
    }

    /// Applies a structural or sizing operation to the tree.
    pub fn apply(&mut self, op: DockOp) -> Result<(), DockError> {
        match op {
            DockOp::Resize { split, size } => {
                let node =
                    find_node_mut(&mut self.root, split).ok_or(DockError::NodeNotFound(split))?;
                match node {
                    DockNode::Split {
                        axis,
                        size: slot,
                        min_ratio,
                        max_ratio,
                        first,
                        second,
                        ..
                    } => {
                        let is_sidebar = *axis == Axis::Horizontal
                            && (first.contains_center() ^ second.contains_center());
                        *slot = clamp_split_size(size, *axis, is_sidebar, *min_ratio, *max_ratio);
                        Ok(())
                    }
                    _ => Err(DockError::NotASplit(split)),
                }
            }
            DockOp::ResizeByDelta {
                split,
                delta_px,
                container_extent,
            } => {
                let delta = if delta_px.is_finite() { delta_px } else { 0.0 };
                let extent = if container_extent.is_finite() {
                    container_extent.max(1.0)
                } else {
                    1.0
                };
                let node =
                    find_node_mut(&mut self.root, split).ok_or(DockError::NodeNotFound(split))?;
                match node {
                    DockNode::Split {
                        axis,
                        size,
                        min_ratio,
                        max_ratio,
                        first,
                        second,
                        ..
                    } => {
                        let is_sidebar = *axis == Axis::Horizontal
                            && (first.contains_center() ^ second.contains_center());
                        let next = match *size {
                            SplitSize::FixedFirst(px) => SplitSize::FixedFirst(px + delta),
                            SplitSize::FixedSecond(px) => SplitSize::FixedSecond(px - delta),
                            SplitSize::Ratio(r) => SplitSize::Ratio(r + delta / extent),
                        };
                        *size = clamp_split_size(next, *axis, is_sidebar, *min_ratio, *max_ratio);
                        Ok(())
                    }
                    _ => Err(DockError::NotASplit(split)),
                }
            }
            DockOp::ResetSplit { split } => {
                let node =
                    find_node_mut(&mut self.root, split).ok_or(DockError::NodeNotFound(split))?;
                match node {
                    DockNode::Split {
                        axis,
                        size,
                        first,
                        second,
                        ..
                    } => {
                        *size = match (*axis, *size) {
                            (Axis::Horizontal, SplitSize::FixedFirst(_)) => {
                                let w = if first.contains_pane(PaneId::library()) {
                                    LIBRARY_DEFAULT_WIDTH
                                } else {
                                    INSPECTOR_DEFAULT_WIDTH
                                };
                                SplitSize::FixedFirst(w)
                            }
                            (Axis::Horizontal, SplitSize::FixedSecond(_)) => {
                                let w = if second.contains_pane(PaneId::inspector()) {
                                    INSPECTOR_DEFAULT_WIDTH
                                } else {
                                    LIBRARY_DEFAULT_WIDTH
                                };
                                SplitSize::FixedSecond(w)
                            }
                            (Axis::Vertical, SplitSize::FixedSecond(_)) => {
                                SplitSize::FixedSecond(DOCK_HEIGHT)
                            }
                            (Axis::Vertical, SplitSize::FixedFirst(_)) => {
                                SplitSize::FixedFirst(DOCK_HEIGHT)
                            }
                            (_, SplitSize::Ratio(_)) => SplitSize::Ratio(0.5),
                        };
                        Ok(())
                    }
                    _ => Err(DockError::NotASplit(split)),
                }
            }
            DockOp::SetCollapsed { leaf, collapsed } => {
                let node =
                    find_node_mut(&mut self.root, leaf).ok_or(DockError::NodeNotFound(leaf))?;
                match node {
                    DockNode::Leaf { collapsed: c, .. } => {
                        *c = collapsed;
                        Ok(())
                    }
                    _ => Err(DockError::NotALeaf(leaf)),
                }
            }
            DockOp::ToggleCollapsed { leaf } => {
                let node =
                    find_node_mut(&mut self.root, leaf).ok_or(DockError::NodeNotFound(leaf))?;
                match node {
                    DockNode::Leaf { collapsed, .. } => {
                        *collapsed = !*collapsed;
                        Ok(())
                    }
                    _ => Err(DockError::NotALeaf(leaf)),
                }
            }
            DockOp::ActivateTab { leaf, index } => {
                let node =
                    find_node_mut(&mut self.root, leaf).ok_or(DockError::NodeNotFound(leaf))?;
                match node {
                    DockNode::Leaf {
                        tabs,
                        active,
                        collapsed,
                        ..
                    } => {
                        if index >= tabs.len() {
                            return Err(DockError::TabIndexOutOfBounds { leaf, index });
                        }
                        *active = index;
                        *collapsed = false;
                        Ok(())
                    }
                    _ => Err(DockError::NotALeaf(leaf)),
                }
            }
            DockOp::ActivatePane { pane } => {
                let Some(leaf_id) = self.find_pane_leaf(pane) else {
                    return Err(DockError::PaneNotFound(pane));
                };
                if let Some(DockNode::Leaf {
                    tabs,
                    active,
                    collapsed,
                    ..
                }) = find_node_mut(&mut self.root, leaf_id)
                {
                    if let Some(idx) = tabs.iter().position(|&p| p == pane) {
                        *active = idx;
                        *collapsed = false;
                    }
                }
                Ok(())
            }
            DockOp::Close { pane } => {
                if !self.root.contains_pane(pane) {
                    return Err(DockError::PaneNotFound(pane));
                }
                self.remove_pane(pane);
                Ok(())
            }
            DockOp::Swap { first, second } => {
                if first == second {
                    return Ok(());
                }
                let leaf_a = self
                    .find_pane_leaf(first)
                    .ok_or(DockError::PaneNotFound(first))?;
                let leaf_b = self
                    .find_pane_leaf(second)
                    .ok_or(DockError::PaneNotFound(second))?;
                if leaf_a == leaf_b {
                    if let Some(DockNode::Leaf { tabs, .. }) = find_node_mut(&mut self.root, leaf_a)
                    {
                        if let (Some(ia), Some(ib)) = (
                            tabs.iter().position(|&p| p == first),
                            tabs.iter().position(|&p| p == second),
                        ) {
                            tabs.swap(ia, ib);
                        }
                    }
                    return Ok(());
                }
                replace_pane_in_leaf(&mut self.root, leaf_a, first, second);
                replace_pane_in_leaf(&mut self.root, leaf_b, second, first);
                Ok(())
            }
            DockOp::Move { pane, to } => self.move_pane(pane, to),
            DockOp::EnsurePane { pane, edge } => {
                if self.find_pane_leaf(pane).is_some() {
                    return self.apply(DockOp::ActivatePane { pane });
                }
                let center_id = self.center_id();
                self.move_pane(
                    pane,
                    DropTarget::Edge {
                        node: center_id,
                        edge,
                    },
                )
            }
        }
    }

    fn move_pane(&mut self, pane: PaneId, to: DropTarget) -> Result<(), DockError> {
        match to {
            DropTarget::Float(_) => {
                // Removing from tree puts placement solely in the caller's floating PeekStack/window.
                self.remove_pane(pane);
                Ok(())
            }
            DropTarget::Tab { leaf, index } => {
                // Validate target exists and is a Leaf before mutating.
                match find_node(&self.root, leaf) {
                    Some(DockNode::Leaf { .. }) => {}
                    Some(_) => return Err(DockError::NotALeaf(leaf)),
                    None => return Err(DockError::NodeNotFound(leaf)),
                }

                // Reordering within the same leaf keeps the leaf intact.
                if self.find_pane_leaf(pane) == Some(leaf) {
                    if let Some(DockNode::Leaf {
                        tabs,
                        active,
                        collapsed,
                        ..
                    }) = find_node_mut(&mut self.root, leaf)
                    {
                        if let Some(old_idx) = tabs.iter().position(|&p| p == pane) {
                            tabs.remove(old_idx);
                            let dest = index.min(tabs.len());
                            tabs.insert(dest, pane);
                            *active = dest;
                            *collapsed = false;
                        }
                    }
                    return Ok(());
                }

                self.remove_pane(pane);
                if let Some(DockNode::Leaf {
                    tabs,
                    active,
                    collapsed,
                    ..
                }) = find_node_mut(&mut self.root, leaf)
                {
                    let dest = index.min(tabs.len());
                    tabs.insert(dest, pane);
                    *active = dest;
                    *collapsed = false;
                }
                Ok(())
            }
            DropTarget::Edge {
                node: target_id,
                edge,
            } => {
                let target_node =
                    find_node(&self.root, target_id).ok_or(DockError::NodeNotFound(target_id))?;

                // Splitting a single-tab leaf against itself is a no-op.
                if let DockNode::Leaf { tabs, .. } = target_node {
                    if tabs.len() == 1 && tabs[0] == pane {
                        return Ok(());
                    }
                }

                // If `target_id` is a Split whose direct child is `pane`'s sole leaf,
                // removing `pane` collapses `target_id` into its surviving sibling.
                // Remap to that sibling so the split succeeds instead of dropping `pane`.
                let effective_target = match target_node {
                    DockNode::Split { first, second, .. } => {
                        let is_sole_pane_leaf = |n: &DockNode| matches!(n, DockNode::Leaf { tabs, .. } if tabs.len() == 1 && tabs[0] == pane);
                        if is_sole_pane_leaf(first) {
                            second.id()
                        } else if is_sole_pane_leaf(second) {
                            first.id()
                        } else {
                            target_id
                        }
                    }
                    _ => target_id,
                };

                let prev_root = self.root.clone();
                let prev_next = self.next;

                self.remove_pane(pane);
                if find_node(&self.root, effective_target).is_none() {
                    self.root = prev_root;
                    self.next = prev_next;
                    return Err(DockError::NodeNotFound(target_id));
                }

                let leaf_id = self.alloc_id();
                let split_id = self.alloc_id();
                let new_leaf = DockNode::Leaf {
                    id: leaf_id,
                    tabs: vec![pane],
                    active: 0,
                    min: default_min_for(pane),
                    collapsed: false,
                };
                let split_size = default_split_size_for(pane, edge);

                let replaced = split_target_node(
                    &mut self.root,
                    effective_target,
                    split_id,
                    edge,
                    split_size,
                    new_leaf,
                );
                if replaced {
                    Ok(())
                } else {
                    self.root = prev_root;
                    self.next = prev_next;
                    Err(DockError::NodeNotFound(target_id))
                }
            }
        }
    }

    fn remove_pane(&mut self, pane: PaneId) -> bool {
        let placeholder = DockNode::Center { id: DockNodeId(0) };
        let root = std::mem::replace(&mut self.root, placeholder);
        let (next, removed) = remove_pane_from_node(root, pane);
        self.root = next.expect("DockTree always retains its Center node");
        removed
    }

    /// Captures a serializable snapshot of the tree.
    pub fn snapshot(&self) -> DockSnapshot {
        DockSnapshot {
            version: 1,
            root: snapshot_node(&self.root),
        }
    }

    /// Restores and validates a `DockTree` from a persisted snapshot.
    pub fn restore(snapshot: &DockSnapshot) -> Result<Self, DockError> {
        let mut max_id = 0u32;
        let root = restore_node(&snapshot.root, &mut max_id);
        let tree = Self {
            root,
            next: max_id.saturating_add(1),
        };
        tree.validate()?;
        Ok(tree)
    }
}

fn default_min_for(pane: PaneId) -> (f32, f32) {
    match pane.kind {
        PaneKind::Detail => (MIN_PAGE_WIDTH, DETAIL_MIN_HEIGHT),
        PaneKind::Peek(_) => (super::peek::PEEK_MIN_WIDTH, super::peek::PEEK_MIN_HEIGHT),
        _ => (SIDEBAR_MIN_WIDTH, MIN_LEAF_EXTENT),
    }
}

fn default_split_size_for(pane: PaneId, edge: DockEdge) -> SplitSize {
    match edge {
        DockEdge::Left => {
            let w = match pane.kind {
                PaneKind::Library => LIBRARY_DEFAULT_WIDTH,
                PaneKind::Peek(_) => super::peek::PEEK_MIN_WIDTH,
                _ => INSPECTOR_DEFAULT_WIDTH,
            };
            SplitSize::FixedFirst(w)
        }
        DockEdge::Right => {
            let w = match pane.kind {
                PaneKind::Inspector => INSPECTOR_DEFAULT_WIDTH,
                PaneKind::Peek(_) => super::peek::PEEK_MIN_WIDTH,
                _ => LIBRARY_DEFAULT_WIDTH,
            };
            SplitSize::FixedSecond(w)
        }
        DockEdge::Top => SplitSize::FixedFirst(DOCK_HEIGHT),
        DockEdge::Bottom => SplitSize::FixedSecond(match pane.kind {
            PaneKind::Peek(_) => super::peek::PEEK_MIN_HEIGHT,
            _ => DOCK_HEIGHT,
        }),
    }
}

fn clamp_split_size(
    size: SplitSize,
    axis: Axis,
    is_sidebar: bool,
    min_ratio: f32,
    max_ratio: f32,
) -> SplitSize {
    let (min_px, max_px) = if is_sidebar {
        (SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
    } else if axis == Axis::Vertical {
        (DETAIL_MIN_HEIGHT, DETAIL_MAX_HEIGHT)
    } else {
        (SIDEBAR_MIN_WIDTH, 960.0)
    };
    match size {
        SplitSize::FixedFirst(px) => {
            let v = if px.is_finite() { px } else { min_px };
            SplitSize::FixedFirst(v.clamp(min_px, max_px))
        }
        SplitSize::FixedSecond(px) => {
            let v = if px.is_finite() { px } else { min_px };
            SplitSize::FixedSecond(v.clamp(min_px, max_px))
        }
        SplitSize::Ratio(r) => {
            let v = if r.is_finite() { r } else { 0.5 };
            SplitSize::Ratio(v.clamp(min_ratio, max_ratio))
        }
    }
}

struct SolveCtx<'a, F: Fn(PaneId) -> bool> {
    plan: ResponsiveShellPlan,
    edit_layout: bool,
    has_content: &'a F,
    leaves: &'a mut Vec<SolvedLeaf>,
    splitters: &'a mut Vec<SplitterHandle>,
    space_hidden: &'a mut Vec<PaneId>,
    center: &'a mut Rect,
}

fn solve_node<F: Fn(PaneId) -> bool>(node: &DockNode, area: Rect, ctx: &mut SolveCtx<'_, F>) {
    let area = tidy(area);
    match node {
        DockNode::Center { .. } => {
            *ctx.center = area;
        }
        DockNode::Leaf {
            id,
            tabs,
            active,
            collapsed,
            ..
        } => {
            if *collapsed || area.width <= 0.0 || area.height <= 0.0 || tabs.is_empty() {
                return;
            }
            let active_idx = (*active).min(tabs.len() - 1);
            let active_pane = if (ctx.has_content)(tabs[active_idx]) {
                tabs[active_idx]
            } else if let Some((idx, &pane)) = tabs
                .iter()
                .enumerate()
                .find(|(_, &pane)| (ctx.has_content)(pane))
            {
                let _ = idx;
                pane
            } else {
                return;
            };
            let resolved_active = tabs
                .iter()
                .position(|&p| p == active_pane)
                .unwrap_or(active_idx);
            ctx.leaves.push(SolvedLeaf {
                leaf_id: *id,
                tabs: tabs.clone(),
                active: resolved_active,
                active_pane,
                rect: area,
            });
        }
        DockNode::Split {
            id,
            axis,
            size,
            min_ratio,
            max_ratio,
            first,
            second,
        } => {
            let first_visible = first.has_any_visible_content(ctx.has_content);
            let second_visible = second.has_any_visible_content(ctx.has_content);

            if !first_visible && !second_visible {
                return;
            }
            if !first_visible {
                solve_node(second, area, ctx);
                return;
            }
            if !second_visible {
                solve_node(first, area, ctx);
                return;
            }

            let first_has_center = first.contains_center();
            let second_has_center = second.contains_center();

            // PANE-2 & Responsive breakpoints: hide left sidebar first, then right sidebar.
            if *axis == Axis::Horizontal && !first_has_center && second_has_center {
                let first_min = first
                    .min_extent(Axis::Horizontal, ctx.has_content)
                    .max(SIDEBAR_MIN_WIDTH);
                let second_min = second
                    .min_extent(Axis::Horizontal, ctx.has_content)
                    .max(MIN_PAGE_WIDTH);
                let right_sidebar_visible = second.has_visible_non_center(ctx.has_content);
                if (ctx.plan.inspector_collapsed_to_toggle && right_sidebar_visible)
                    || area.width < first_min + MIN_PAGE_WIDTH
                {
                    first.collect_panes(ctx.space_hidden);
                    solve_node(second, area, ctx);
                    return;
                }
                let raw_w = match *size {
                    SplitSize::FixedFirst(w) => w,
                    SplitSize::FixedSecond(w) => (area.width - w).max(0.0),
                    SplitSize::Ratio(r) => (area.width * r.clamp(*min_ratio, *max_ratio)).round(),
                };
                // Standard breakpoint (1280..1600): compact the untouched default Inspector width
                // (272 px) to 240 px, while honoring explicit user splitter resizes.
                let bp_capped = if ctx.plan.breakpoint == ViewportBreakpoint::Standard
                    && first.contains_pane(PaneId::inspector())
                    && (raw_w - INSPECTOR_DEFAULT_WIDTH).abs() < 0.5
                {
                    INSPECTOR_STANDARD_WIDTH
                } else {
                    raw_w
                };
                let max_for_center = (area.width - second_min.min(area.width)).max(0.0);
                if max_for_center < first_min {
                    // Hide left sidebar first so center + right sidebars remain healthy (PANE-2).
                    first.collect_panes(ctx.space_hidden);
                    solve_node(second, area, ctx);
                    return;
                }
                let allocated = bp_capped
                    .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
                    .min(max_for_center)
                    .floor();
                if allocated < SIDEBAR_MIN_WIDTH {
                    first.collect_panes(ctx.space_hidden);
                    solve_node(second, area, ctx);
                    return;
                }
                let (left_rect, right_rect) = split_left(area, allocated);
                push_splitter(ctx, *id, *axis, left_rect, area.width);
                solve_node(first, left_rect, ctx);
                solve_node(second, right_rect, ctx);
                return;
            }

            if *axis == Axis::Horizontal && first_has_center && !second_has_center {
                let second_min = second
                    .min_extent(Axis::Horizontal, ctx.has_content)
                    .max(SIDEBAR_MIN_WIDTH);
                if area.width < MIN_PAGE_WIDTH + second_min {
                    second.collect_panes(ctx.space_hidden);
                    solve_node(first, area, ctx);
                    return;
                }
                let raw_w = match *size {
                    SplitSize::FixedSecond(w) => w,
                    SplitSize::FixedFirst(w) => (area.width - w).max(0.0),
                    SplitSize::Ratio(r) => {
                        (area.width * (1.0 - r.clamp(*min_ratio, *max_ratio))).round()
                    }
                };
                let max_for_center = (area.width - MIN_PAGE_WIDTH).max(0.0);
                let allocated = raw_w
                    .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
                    .min(max_for_center)
                    .floor();
                if allocated < SIDEBAR_MIN_WIDTH {
                    second.collect_panes(ctx.space_hidden);
                    solve_node(first, area, ctx);
                    return;
                }
                let (right_rect, left_rect) = split_right(area, allocated);
                push_splitter(ctx, *id, *axis, left_rect, area.width);
                solve_node(first, left_rect, ctx);
                solve_node(second, right_rect, ctx);
                return;
            }

            // Vertical center + bottom Detail dock (D12 / PANE-2).
            if *axis == Axis::Vertical && first_has_center && !second_has_center {
                let room = (area.height - MIN_CENTER_HEIGHT).max(0.0);
                let wanted = match *size {
                    SplitSize::FixedSecond(h) => h,
                    SplitSize::FixedFirst(h) => (area.height - h).max(0.0),
                    SplitSize::Ratio(r) => {
                        (area.height * (1.0 - r.clamp(*min_ratio, *max_ratio))).round()
                    }
                };
                let max_share = (area.height * DETAIL_MAX_SHARE).floor();
                let height = wanted.min(max_share).min(room).max(0.0).floor();
                if height <= 0.0 {
                    second.collect_panes(ctx.space_hidden);
                    solve_node(first, area, ctx);
                    return;
                }
                let (bottom_rect, top_rect) = split_bottom(area, height);
                push_splitter(ctx, *id, *axis, top_rect, area.height);
                solve_node(first, top_rect, ctx);
                solve_node(second, bottom_rect, ctx);
                return;
            }

            // General recursive split (e.g., upper/lower sidebar slots or custom nested splits).
            let extent = match *axis {
                Axis::Horizontal => area.width,
                Axis::Vertical => area.height,
            };
            let min_first = first.min_extent(*axis, ctx.has_content);
            let min_second = second.min_extent(*axis, ctx.has_content);

            // PANE-2: insufficient vertical height in a sidebar hides the lower slot first.
            if *axis == Axis::Vertical
                && !first_has_center
                && !second_has_center
                && extent < min_first + min_second
            {
                second.collect_panes(ctx.space_hidden);
                solve_node(first, area, ctx);
                return;
            }

            let raw_first = match *size {
                SplitSize::FixedFirst(px) => px,
                SplitSize::FixedSecond(px) => (extent - px).max(0.0),
                SplitSize::Ratio(r) => (extent * r.clamp(*min_ratio, *max_ratio)).round(),
            };
            let hi = (extent - min_second).max(min_first.min(extent));
            let lo = min_first.min(hi);
            let first_len = raw_first.clamp(lo, hi).floor();

            let (first_rect, second_rect) = match *axis {
                Axis::Horizontal => split_left(area, first_len),
                Axis::Vertical => split_top(area, first_len),
            };
            push_splitter(ctx, *id, *axis, first_rect, extent);
            solve_node(first, first_rect, ctx);
            solve_node(second, second_rect, ctx);
        }
    }
}

fn push_splitter<F: Fn(PaneId) -> bool>(
    ctx: &mut SolveCtx<'_, F>,
    split: DockNodeId,
    axis: Axis,
    first_rect: Rect,
    container_extent: f32,
) {
    let (hit_rect, visual_rect) = match axis {
        Axis::Horizontal => {
            let seam = first_rect.right();
            (
                Rect::new(
                    seam - SPLITTER_HIT_PX * 0.5,
                    first_rect.y,
                    SPLITTER_HIT_PX,
                    first_rect.height,
                ),
                Rect::new(
                    seam - SPLITTER_VISUAL_PX * 0.5,
                    first_rect.y,
                    SPLITTER_VISUAL_PX,
                    first_rect.height,
                ),
            )
        }
        Axis::Vertical => {
            let seam = first_rect.bottom();
            (
                Rect::new(
                    first_rect.x,
                    seam - SPLITTER_HIT_PX * 0.5,
                    first_rect.width,
                    SPLITTER_HIT_PX,
                ),
                Rect::new(
                    first_rect.x,
                    seam - SPLITTER_VISUAL_PX * 0.5,
                    first_rect.width,
                    SPLITTER_VISUAL_PX,
                ),
            )
        }
    };
    ctx.splitters.push(SplitterHandle {
        split,
        axis,
        hit_rect,
        visual_rect,
        visible: ctx.edit_layout,
        container_extent,
    });
}

fn find_center_id(node: &DockNode) -> Option<DockNodeId> {
    match node {
        DockNode::Center { id } => Some(*id),
        DockNode::Leaf { .. } => None,
        DockNode::Split { first, second, .. } => {
            find_center_id(first).or_else(|| find_center_id(second))
        }
    }
}

fn find_node(node: &DockNode, id: DockNodeId) -> Option<&DockNode> {
    if node.id() == id {
        return Some(node);
    }
    match node {
        DockNode::Split { first, second, .. } => {
            find_node(first, id).or_else(|| find_node(second, id))
        }
        _ => None,
    }
}

fn find_node_mut(node: &mut DockNode, id: DockNodeId) -> Option<&mut DockNode> {
    if node.id() == id {
        return Some(node);
    }
    match node {
        DockNode::Split { first, second, .. } => {
            find_node_mut(first, id).or_else(|| find_node_mut(second, id))
        }
        _ => None,
    }
}

fn find_pane_leaf(node: &DockNode, pane: PaneId) -> Option<DockNodeId> {
    match node {
        DockNode::Center { .. } => None,
        DockNode::Leaf { id, tabs, .. } => tabs.contains(&pane).then_some(*id),
        DockNode::Split { first, second, .. } => {
            find_pane_leaf(first, pane).or_else(|| find_pane_leaf(second, pane))
        }
    }
}

fn find_pane_kind_leaf(node: &DockNode, kind: PaneKind) -> Option<DockNodeId> {
    match node {
        DockNode::Center { .. } => None,
        DockNode::Leaf { id, tabs, .. } => tabs.iter().any(|p| p.kind == kind).then_some(*id),
        DockNode::Split { first, second, .. } => {
            find_pane_kind_leaf(first, kind).or_else(|| find_pane_kind_leaf(second, kind))
        }
    }
}

fn is_pane_open(node: &DockNode, pane: PaneId) -> bool {
    match node {
        DockNode::Center { .. } => false,
        DockNode::Leaf {
            tabs, collapsed, ..
        } => !collapsed && tabs.contains(&pane),
        DockNode::Split { first, second, .. } => {
            is_pane_open(first, pane) || is_pane_open(second, pane)
        }
    }
}

fn replace_pane_in_leaf(
    node: &mut DockNode,
    leaf_id: DockNodeId,
    old: PaneId,
    replacement: PaneId,
) {
    if let Some(DockNode::Leaf { tabs, .. }) = find_node_mut(node, leaf_id) {
        if let Some(slot) = tabs.iter_mut().find(|p| **p == old) {
            *slot = replacement;
        }
    }
}

fn remove_pane_from_node(node: DockNode, pane: PaneId) -> (Option<DockNode>, bool) {
    match node {
        DockNode::Center { id } => (Some(DockNode::Center { id }), false),
        DockNode::Leaf {
            id,
            mut tabs,
            mut active,
            min,
            collapsed,
        } => {
            let Some(pos) = tabs.iter().position(|&p| p == pane) else {
                return (
                    Some(DockNode::Leaf {
                        id,
                        tabs,
                        active,
                        min,
                        collapsed,
                    }),
                    false,
                );
            };
            tabs.remove(pos);
            if tabs.is_empty() {
                (None, true)
            } else {
                if active >= tabs.len() {
                    active = tabs.len() - 1;
                }
                (
                    Some(DockNode::Leaf {
                        id,
                        tabs,
                        active,
                        min,
                        collapsed,
                    }),
                    true,
                )
            }
        }
        DockNode::Split {
            id,
            axis,
            size,
            min_ratio,
            max_ratio,
            first,
            second,
        } => {
            let (first_next, removed_first) = remove_pane_from_node(*first, pane);
            let (second_next, removed_second) = if removed_first {
                (Some(*second), false)
            } else {
                remove_pane_from_node(*second, pane)
            };
            let removed = removed_first || removed_second;
            match (first_next, second_next) {
                (Some(a), Some(b)) => (
                    Some(DockNode::Split {
                        id,
                        axis,
                        size,
                        min_ratio,
                        max_ratio,
                        first: Box::new(a),
                        second: Box::new(b),
                    }),
                    removed,
                ),
                (Some(a), None) => (Some(a), removed),
                (None, Some(b)) => (Some(b), removed),
                (None, None) => (None, removed),
            }
        }
    }
}

fn split_target_node(
    node: &mut DockNode,
    target_id: DockNodeId,
    split_id: DockNodeId,
    edge: DockEdge,
    size: SplitSize,
    new_leaf: DockNode,
) -> bool {
    if node.id() == target_id {
        let placeholder = DockNode::Center { id: DockNodeId(0) };
        let existing = std::mem::replace(node, placeholder);
        let (first, second) = if edge.is_first() {
            (new_leaf, existing)
        } else {
            (existing, new_leaf)
        };
        *node = DockNode::Split {
            id: split_id,
            axis: edge.axis(),
            size,
            min_ratio: DEFAULT_MIN_RATIO,
            max_ratio: DEFAULT_MAX_RATIO,
            first: Box::new(first),
            second: Box::new(second),
        };
        return true;
    }
    if let DockNode::Split { first, second, .. } = node {
        if first.id() == target_id || find_node(first, target_id).is_some() {
            return split_target_node(first, target_id, split_id, edge, size, new_leaf);
        }
        return split_target_node(second, target_id, split_id, edge, size, new_leaf);
    }
    false
}

fn validate_node(
    node: &DockNode,
    seen_nodes: &mut HashSet<DockNodeId>,
    seen_panes: &mut HashSet<PaneId>,
    centers: &mut usize,
) -> Result<(), DockError> {
    let id = node.id();
    if !seen_nodes.insert(id) {
        return Err(DockError::DuplicateNodeId(id));
    }
    match node {
        DockNode::Center { .. } => {
            *centers += 1;
            Ok(())
        }
        DockNode::Leaf { tabs, active, .. } => {
            if tabs.is_empty() {
                return Err(DockError::EmptyLeaf(id));
            }
            if *active >= tabs.len() {
                return Err(DockError::InvalidActiveTab(id));
            }
            for &pane in tabs {
                if !seen_panes.insert(pane) {
                    return Err(DockError::DuplicatePane(pane));
                }
            }
            Ok(())
        }
        DockNode::Split {
            size,
            min_ratio,
            max_ratio,
            first,
            second,
            ..
        } => {
            if !min_ratio.is_finite()
                || !max_ratio.is_finite()
                || *min_ratio <= 0.0
                || *max_ratio >= 1.0
                || *min_ratio > *max_ratio
            {
                return Err(DockError::InvalidRatioBounds(id));
            }
            let finite = match *size {
                SplitSize::FixedFirst(v) | SplitSize::FixedSecond(v) => v.is_finite() && v >= 0.0,
                SplitSize::Ratio(r) => r.is_finite() && r > 0.0 && r < 1.0,
            };
            if !finite {
                return Err(DockError::NonFiniteSplitSize(id));
            }
            validate_node(first, seen_nodes, seen_panes, centers)?;
            validate_node(second, seen_nodes, seen_panes, centers)
        }
    }
}

fn snapshot_node(node: &DockNode) -> DockNodeSnapshot {
    match node {
        DockNode::Center { id } => DockNodeSnapshot::Center { id: id.0 },
        DockNode::Leaf {
            id,
            tabs,
            active,
            min,
            collapsed,
        } => DockNodeSnapshot::Leaf {
            id: id.0,
            tabs: tabs.clone(),
            active: *active,
            min: *min,
            collapsed: *collapsed,
        },
        DockNode::Split {
            id,
            axis,
            size,
            min_ratio,
            max_ratio,
            first,
            second,
        } => DockNodeSnapshot::Split {
            id: id.0,
            axis: *axis,
            size: *size,
            min_ratio: *min_ratio,
            max_ratio: *max_ratio,
            first: Box::new(snapshot_node(first)),
            second: Box::new(snapshot_node(second)),
        },
    }
}

fn restore_node(snap: &DockNodeSnapshot, max_id: &mut u32) -> DockNode {
    match snap {
        DockNodeSnapshot::Center { id } => {
            *max_id = (*max_id).max(*id);
            DockNode::Center {
                id: DockNodeId(*id),
            }
        }
        DockNodeSnapshot::Leaf {
            id,
            tabs,
            active,
            min,
            collapsed,
        } => {
            *max_id = (*max_id).max(*id);
            DockNode::Leaf {
                id: DockNodeId(*id),
                tabs: tabs.clone(),
                active: *active,
                min: *min,
                collapsed: *collapsed,
            }
        }
        DockNodeSnapshot::Split {
            id,
            axis,
            size,
            min_ratio,
            max_ratio,
            first,
            second,
        } => {
            *max_id = (*max_id).max(*id);
            DockNode::Split {
                id: DockNodeId(*id),
                axis: *axis,
                size: *size,
                min_ratio: *min_ratio,
                max_ratio: *max_ratio,
                first: Box::new(restore_node(first, max_id)),
                second: Box::new(restore_node(second, max_id)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traditional_default_is_valid_and_obeys_d34_d12_d27_d28_pane2() {
        let tree = DockTree::traditional_default();
        assert_eq!(tree.validate(), Ok(()));

        // Assistant starts closed (D28 / ASK-1).
        assert!(!tree.is_pane_open(PaneId::assistant()));
        assert!(tree.is_pane_open(PaneId::inspector()));
        assert!(tree.is_pane_open(PaneId::library()));

        // Wide (1680x960) with Detail empty (D12): Inspector=272 left, Library=300 right, Detail collapses.
        let wide_no_detail = tree.solve(
            Rect::new(0.0, 0.0, 1680.0, 960.0),
            |p| p != PaneId::detail(),
            false,
        );
        assert_eq!(
            wide_no_detail.pane_rect(PaneId::inspector()),
            Some(Rect::new(0.0, 0.0, 272.0, 960.0))
        );
        assert_eq!(
            wide_no_detail.pane_rect(PaneId::library()),
            Some(Rect::new(1380.0, 0.0, 300.0, 960.0))
        );
        assert_eq!(wide_no_detail.pane_rect(PaneId::detail()), None);
        assert_eq!(wide_no_detail.center, Rect::new(272.0, 0.0, 1108.0, 960.0));
        assert!(!wide_no_detail.any_splitter_visible());

        // With Detail open and edit_layout = true: Detail gets 188px bottom, splitters become visible.
        let wide_with_detail = tree.solve(Rect::new(0.0, 0.0, 1680.0, 960.0), |_| true, true);
        assert_eq!(
            wide_with_detail.pane_rect(PaneId::detail()),
            Some(Rect::new(272.0, 772.0, 1108.0, 188.0))
        );
        assert_eq!(
            wide_with_detail.center,
            Rect::new(272.0, 0.0, 1108.0, 772.0)
        );
        assert!(wide_with_detail.any_splitter_visible());
    }

    #[test]
    fn responsive_breakpoints_hide_left_first_then_right_and_restore_on_widen() {
        let tree = DockTree::traditional_default();

        // Standard (1280x720): Inspector compacts to 240, Library 300, Center 740.
        let std_layout = tree.solve(Rect::new(0.0, 0.0, 1280.0, 720.0), |_| true, false);
        assert_eq!(
            std_layout.pane_rect(PaneId::inspector()).unwrap().width,
            240.0
        );
        assert_eq!(
            std_layout.pane_rect(PaneId::library()).unwrap().width,
            300.0
        );
        assert_eq!(std_layout.center.width, 740.0);

        // Compact (1024x720): Inspector collapses to toggle (space_hidden), Library stays 300.
        let compact = tree.solve(Rect::new(0.0, 0.0, 1024.0, 720.0), |_| true, false);
        assert!(compact.pane_rect(PaneId::inspector()).is_none());
        assert!(compact.is_space_hidden(PaneId::inspector()));
        assert_eq!(compact.pane_rect(PaneId::library()).unwrap().width, 300.0);
        assert!(compact.center.width >= MIN_PAGE_WIDTH);

        // Minimum window (640x400): both sidebars hidden, Center keeps full 640px (PANE-2).
        let min_win = tree.solve(Rect::new(0.0, 0.0, 640.0, 400.0), |_| true, false);
        assert!(min_win.pane_rect(PaneId::inspector()).is_none());
        assert!(min_win.pane_rect(PaneId::library()).is_none());
        assert!(min_win.is_space_hidden(PaneId::inspector()));
        assert!(min_win.is_space_hidden(PaneId::library()));
        assert_eq!(min_win.center.width, 640.0);

        // Widening back to 1680 restores both sidebars because solve() never mutated the tree.
        let restored = tree.solve(Rect::new(0.0, 0.0, 1680.0, 960.0), |_| true, false);
        assert_eq!(
            restored.pane_rect(PaneId::inspector()).unwrap().width,
            272.0
        );
        assert_eq!(restored.pane_rect(PaneId::library()).unwrap().width, 300.0);
    }

    #[test]
    fn split_resize_clamps_to_sidebar_bounds_and_reset_restores_defaults() {
        let mut tree = DockTree::traditional_default();
        // Split 1 is left Inspector sidebar; clamp to [240, 420].
        tree.apply(DockOp::Resize {
            split: DockNodeId(1),
            size: SplitSize::FixedFirst(900.0),
        })
        .unwrap();
        assert_eq!(
            tree.split_size(DockNodeId(1)),
            Some(SplitSize::FixedFirst(SIDEBAR_MAX_WIDTH))
        );

        tree.apply(DockOp::Resize {
            split: DockNodeId(1),
            size: SplitSize::FixedFirst(50.0),
        })
        .unwrap();
        assert_eq!(
            tree.split_size(DockNodeId(1)),
            Some(SplitSize::FixedFirst(SIDEBAR_MIN_WIDTH))
        );

        // NaN resize safely clamps instead of poisoning layout.
        tree.apply(DockOp::Resize {
            split: DockNodeId(1),
            size: SplitSize::FixedFirst(f32::NAN),
        })
        .unwrap();
        assert_eq!(
            tree.split_size(DockNodeId(1)),
            Some(SplitSize::FixedFirst(SIDEBAR_MIN_WIDTH))
        );

        // Double-click reset returns to 272.0.
        tree.apply(DockOp::ResetSplit {
            split: DockNodeId(1),
        })
        .unwrap();
        assert_eq!(
            tree.split_size(DockNodeId(1)),
            Some(SplitSize::FixedFirst(INSPECTOR_DEFAULT_WIDTH))
        );
    }

    #[test]
    fn dock_move_tab_edge_swap_close_and_snapshot_roundtrip() {
        let mut tree = DockTree::traditional_default();
        let peek = PaneId::peek(PeekId(42));
        let detail_leaf = tree.find_pane_leaf(PaneId::detail()).unwrap();

        // Dock a Peek card as a tab in the Detail dock leaf (G14: single representation in DockTree).
        tree.apply(DockOp::Move {
            pane: peek,
            to: DropTarget::Tab {
                leaf: detail_leaf,
                index: 1,
            },
        })
        .unwrap();
        assert_eq!(tree.validate(), Ok(()));
        assert_eq!(tree.find_pane_leaf(peek), Some(detail_leaf));

        // Move Peek to the right edge of Center as its own split leaf.
        let center_id = tree.center_id();
        tree.apply(DockOp::Move {
            pane: peek,
            to: DropTarget::Edge {
                node: center_id,
                edge: DockEdge::Right,
            },
        })
        .unwrap();
        assert_eq!(tree.validate(), Ok(()));
        assert_ne!(tree.find_pane_leaf(peek), Some(detail_leaf));

        // Swap Inspector and Library placements (PANE-1).
        tree.apply(DockOp::Swap {
            first: PaneId::inspector(),
            second: PaneId::library(),
        })
        .unwrap();
        assert_eq!(tree.validate(), Ok(()));

        // Snapshot round-trip preserves exact tree structure.
        let snap = tree.snapshot();
        let restored = DockTree::restore(&snap).unwrap();
        assert_eq!(restored.root(), tree.root());

        // Undock / close Peek removes it and collapses its empty split cleanly.
        tree.apply(DockOp::Close { pane: peek }).unwrap();
        assert_eq!(tree.validate(), Ok(()));
        assert!(tree.find_pane_leaf(peek).is_none());
    }

    #[test]
    fn classic_bridge_preserves_classic_dimensions() {
        let tree = DockTree::classic();
        assert_eq!(tree.validate(), Ok(()));
        let layout = tree.solve(Rect::new(0.0, 0.0, 1680.0, 900.0), |_| true, false);
        assert_eq!(layout.pane_rect(PaneId::inspector()).unwrap().width, 272.0);
        assert_eq!(layout.pane_rect(PaneId::library()).unwrap().width, 272.0);
        assert_eq!(layout.pane_rect(PaneId::detail()).unwrap().height, 188.0);
    }

    #[test]
    fn resize_by_delta_collapse_ensure_and_validation_errors() {
        let mut tree = DockTree::traditional_default();
        tree.apply(DockOp::ResizeByDelta {
            split: DockNodeId(1),
            delta_px: 28.0,
            container_extent: 1680.0,
        })
        .unwrap();
        assert_eq!(
            tree.split_size(DockNodeId(1)),
            Some(SplitSize::FixedFirst(300.0))
        );

        // Toggle Assistant open and collapsed cleanly.
        assert!(!tree.is_pane_open(PaneId::assistant()));
        tree.apply(DockOp::ActivatePane {
            pane: PaneId::assistant(),
        })
        .unwrap();
        assert!(tree.is_pane_open(PaneId::assistant()));

        // EnsurePane docks a brand-new Extension pane onto an edge.
        let ext = PaneId::extension(7);
        tree.apply(DockOp::EnsurePane {
            pane: ext,
            edge: DockEdge::Bottom,
        })
        .unwrap();
        assert!(tree.is_pane_open(ext));
        assert_eq!(tree.validate(), Ok(()));

        // Corrupt snapshot fails validation cleanly.
        let bad_snap = DockSnapshot {
            version: 1,
            root: DockNodeSnapshot::Leaf {
                id: 1,
                tabs: vec![PaneId::inspector()],
                active: 0,
                min: (240.0, 120.0),
                collapsed: false,
            },
        };
        assert_eq!(DockTree::restore(&bad_snap), Err(DockError::MissingCenter));

        let empty_leaf_snap = DockSnapshot {
            version: 1,
            root: DockNodeSnapshot::Split {
                id: 1,
                axis: Axis::Horizontal,
                size: SplitSize::Ratio(0.5),
                min_ratio: 0.1,
                max_ratio: 0.9,
                first: Box::new(DockNodeSnapshot::Center { id: 2 }),
                second: Box::new(DockNodeSnapshot::Leaf {
                    id: 3,
                    tabs: Vec::new(),
                    active: 0,
                    min: (240.0, 120.0),
                    collapsed: false,
                }),
            },
        };
        assert_eq!(
            DockTree::restore(&empty_leaf_snap),
            Err(DockError::EmptyLeaf(DockNodeId(3)))
        );
    }

    #[test]
    fn move_pane_to_parent_split_edge_preserves_pane_and_stays_valid() {
        let mut tree = DockTree::traditional_default();
        let root_split_id = tree.root().id();
        assert!(tree.root().contains_pane(PaneId::inspector()));

        tree.apply(DockOp::Move {
            pane: PaneId::inspector(),
            to: DropTarget::Edge {
                node: root_split_id,
                edge: DockEdge::Right,
            },
        })
        .expect("splitting parent split edge should remap to surviving sibling");

        assert_eq!(tree.validate(), Ok(()));
        assert!(
            tree.find_pane_leaf(PaneId::inspector()).is_some(),
            "inspector must not be lost after moving to its parent split edge"
        );
        let layout = tree.solve(Rect::new(0.0, 0.0, 1680.0, 960.0), |_| true, false);
        let insp = layout
            .pane_rect(PaneId::inspector())
            .expect("inspector remains visible");
        assert!(
            insp.x >= layout.center.right(),
            "inspector should now sit to the right of center: insp={insp:?}, center={:?}",
            layout.center
        );
    }

    #[test]
    fn standard_breakpoint_allows_inspector_widen_and_hides_left_first_for_second_min() {
        let mut tree = DockTree::traditional_default();
        let default_std = tree.solve(Rect::new(0.0, 0.0, 1440.0, 900.0), |_| true, false);
        assert_eq!(
            default_std.pane_rect(PaneId::inspector()).unwrap().width,
            INSPECTOR_STANDARD_WIDTH
        );

        tree.apply(DockOp::Resize {
            split: DockNodeId(1),
            size: SplitSize::FixedFirst(340.0),
        })
        .unwrap();
        let widened = tree.solve(Rect::new(0.0, 0.0, 1440.0, 900.0), |_| true, false);
        assert_eq!(
            widened.pane_rect(PaneId::inspector()).unwrap().width,
            340.0,
            "user splitter widen on 1280..1599 must not be hard-capped to 240 px"
        );

        let mut crowded = DockTree::traditional_default();
        let peek = PaneId::peek(PeekId(7));
        let lib_leaf = crowded.find_pane_leaf(PaneId::library()).unwrap();
        crowded
            .apply(DockOp::Move {
                pane: peek,
                to: DropTarget::Edge {
                    node: lib_leaf,
                    edge: DockEdge::Right,
                },
            })
            .unwrap();
        // second_min = Center(480) + Library(240) + Peek(360) = 1080 -> at 1280, max_for_center = 200 < 240.
        let solved = crowded.solve(Rect::new(0.0, 0.0, 1280.0, 720.0), |_| true, false);
        assert!(
            solved.pane_rect(PaneId::inspector()).is_none()
                && solved.is_space_hidden(PaneId::inspector()),
            "left sidebar must hide first when max_for_center < SIDEBAR_MIN_WIDTH"
        );
        assert!(
            solved.pane_rect(PaneId::library()).is_some(),
            "right Library should stay visible after left hides"
        );
        assert!(
            solved.pane_rect(peek).is_some(),
            "right Peek should stay visible after left hides"
        );
        assert!(solved.center.width >= MIN_PAGE_WIDTH);
    }
}
