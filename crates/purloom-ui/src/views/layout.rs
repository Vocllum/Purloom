use purloom_gfx::{Color, Command, Point, Rect};

use super::device_chain::{
    AutoLatch, ModAction, ModAssignMode, ModDepthDrag, ModKnobSpec, ModRingView, ParamKeyView,
    TelemetrySlot,
};
use super::grip::{grip_steps, Held};
use super::touch::{finite, Pad, Stroke};
use super::ControlPhase;
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    RADIUS_CONTROL, RADIUS_MARK, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_11,
    TEXT_12, TEXT_13,
};
use crate::ui::{SlotId, TelemetrySlotKind};
use crate::{wheel_offset, Align, ButtonKind, Fader, Icon, Scroll, Ui, WidgetId};

const LAYOUT: WidgetId = WidgetId::new("panel-layout");
const CREATE: WidgetId = LAYOUT.child(1);
const CANVAS: WidgetId = LAYOUT.child(2);
const LEFT: WidgetId = LAYOUT.child(3);
const RIGHT: WidgetId = LAYOUT.child(4);
const UP: WidgetId = LAYOUT.child(5);
const DOWN: WidgetId = LAYOUT.child(6);
const REMOVE: WidgetId = LAYOUT.child(7);
const ADD: u64 = 3_000;

const SURFACE: WidgetId = WidgetId::new("surface-designer");
const SURFACE_CREATE: WidgetId = SURFACE.child(1);
const SURFACE_CANVAS: WidgetId = SURFACE.child(2);
const SURFACE_TRAY: WidgetId = SURFACE.child(3);
const SURFACE_MODE: WidgetId = SURFACE.child(4);
const SURFACE_KIND_BASE: u64 = 100;
const SURFACE_SPAN_W_DEC: WidgetId = SURFACE.child(10);
const SURFACE_SPAN_W_INC: WidgetId = SURFACE.child(11);
const SURFACE_SPAN_H_DEC: WidgetId = SURFACE.child(12);
const SURFACE_SPAN_H_INC: WidgetId = SURFACE.child(13);
const SURFACE_REMOVE: WidgetId = SURFACE.child(14);
const SURFACE_CTRL_BASE: u64 = 5_000;

pub const KNOB_CELL_WIDTH: f32 = 84.0;
pub const KNOB_CELL_HEIGHT: f32 = 100.0;
pub const MAX_COLUMNS: u16 = 12;
pub const MAX_ROWS: u16 = 32;
const TILE_HEIGHT: f32 = 52.0;
const TILE_MIN_WIDTH: f32 = 36.0;
const SURFACE_CELL_MIN_W: f32 = 68.0;
const SURFACE_CELL_HEIGHT: f32 = 88.0;
const TOOLBAR: f32 = 28.0;
const BUTTON: f32 = 26.0;
const SPARE_HEIGHT: f32 = 30.0;
const LABEL_WIDTH: f32 = 200.0;
const REMOVE_WIDTH: f32 = 72.0;
const RESIZE_HANDLE_PX: f32 = 12.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotView {
    pub label: String,
    pub target: String,
    pub available: bool,
    pub cell: Option<(u16, u16)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpareView {
    pub label: String,
    pub target: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutView<'a> {
    pub slots: &'a [SlotView],
    pub spare: &'a [SpareView],
    pub has_panel: bool,
    pub columns: u16,
    pub editable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutAction {
    Place {
        slot: usize,
        x: u16,
        y: u16,
        columns: u16,
    },
    Step {
        slot: usize,
        dx: i8,
        dy: i8,
        columns: u16,
    },
    Remove(usize),
    Add(usize),
    Create,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarButton {
    Left,
    Right,
    Up,
    Down,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutGeometry {
    pub toolbar: Rect,
    pub grid: Rect,
    pub spares: Rect,
    pub columns: u16,
    pub rows: u16,
    pub tile: (f32, f32),
}

impl LayoutGeometry {
    pub fn cell(&self, x: u16, y: u16) -> Rect {
        Rect::new(
            self.grid.x + f32::from(x) * self.tile.0,
            self.grid.y + f32::from(y) * self.tile.1,
            self.tile.0,
            self.tile.1,
        )
    }

    pub fn cell_at(&self, point: Point) -> Option<(u16, u16)> {
        let point = finite(point)?;
        if !self.grid.contains(point) {
            return None;
        }
        let x = ((point.x - self.grid.x) / self.tile.0).floor().max(0.0) as u16;
        let y = ((point.y - self.grid.y) / self.tile.1).floor().max(0.0) as u16;
        (x < self.columns && y < self.rows).then_some((x, y))
    }

    pub fn toolbar_button(&self, which: ToolbarButton) -> Rect {
        let first = self.toolbar.x + LABEL_WIDTH.min(self.toolbar.width * 0.4) + SPACE_2;
        let slot = |index: f32| {
            Rect::new(
                first + index * (BUTTON + SPACE_1),
                self.toolbar.y + 1.0,
                BUTTON,
                self.toolbar.height - 2.0,
            )
        };
        match which {
            ToolbarButton::Left => slot(0.0),
            ToolbarButton::Right => slot(1.0),
            ToolbarButton::Up => slot(2.0),
            ToolbarButton::Down => slot(3.0),
            ToolbarButton::Remove => Rect::new(
                first + 4.0 * (BUTTON + SPACE_1) + SPACE_2,
                self.toolbar.y + 1.0,
                REMOVE_WIDTH,
                self.toolbar.height - 2.0,
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfaceCellKey(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DesignerMode {
    #[default]
    Edit,
    Use,
}

/// Rich declarative Surface Designer widget kinds replacing uniform 1×1 text tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SurfaceWidgetKind {
    #[default]
    Knob,
    BipolarKnob,
    VerticalFader,
    Toggle,
    SteppedSelector,
    XyPad {
        y_param: Option<ParamKeyView>,
    },
    Meter,
    Label,
    Divider,
}

impl SurfaceWidgetKind {
    pub const fn default_span(self) -> (u16, u16) {
        match self {
            Self::Knob | Self::BipolarKnob | Self::Toggle => (1, 1),
            Self::VerticalFader | Self::Meter => (1, 2),
            Self::SteppedSelector | Self::Label | Self::Divider => (2, 1),
            Self::XyPad { .. } => (2, 2),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Knob => "Knob",
            Self::BipolarKnob => "Bipolar",
            Self::VerticalFader => "Fader",
            Self::Toggle => "Toggle",
            Self::SteppedSelector => "Steps",
            Self::XyPad { .. } => "XY Pad",
            Self::Meter => "Meter",
            Self::Label => "Label",
            Self::Divider => "Divider",
        }
    }

    pub const fn all_presets() -> [Self; 9] {
        [
            Self::Knob,
            Self::BipolarKnob,
            Self::VerticalFader,
            Self::Toggle,
            Self::SteppedSelector,
            Self::XyPad { y_param: None },
            Self::Meter,
            Self::Label,
            Self::Divider,
        ]
    }
}

/// Grid occupancy rectangle `(col, row, col_span, row_span)` in Surface grid coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellSpan {
    pub col: u16,
    pub row: u16,
    pub col_span: u16,
    pub row_span: u16,
}

impl CellSpan {
    pub fn new(col: u16, row: u16, col_span: u16, row_span: u16) -> Self {
        Self {
            col,
            row,
            col_span: col_span.max(1),
            row_span: row_span.max(1),
        }
    }

    pub fn normalized(self) -> Self {
        Self::new(self.col, self.row, self.col_span, self.row_span)
    }

    pub fn right_col(self) -> u16 {
        self.col.saturating_add(self.col_span.max(1))
    }

    pub fn bottom_row(self) -> u16 {
        self.row.saturating_add(self.row_span.max(1))
    }

    pub fn fits_in(self, columns: u16, rows: u16) -> bool {
        let s = self.normalized();
        s.col < columns && s.row < rows && s.right_col() <= columns && s.bottom_row() <= rows
    }

    pub fn intersects(self, other: Self) -> bool {
        let a = self.normalized();
        let b = other.normalized();
        a.col < b.right_col()
            && b.col < a.right_col()
            && a.row < b.bottom_row()
            && b.row < a.bottom_row()
    }

    pub fn contains_cell(self, col: u16, row: u16) -> bool {
        let s = self.normalized();
        col >= s.col && col < s.right_col() && row >= s.row && row < s.bottom_row()
    }
}

/// Live value, modulation rings, and telemetry state bound to a Surface slot by stable `ParamKeyView`.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceTelemetry {
    pub base: f32,
    pub default: f32,
    pub y_base: f32,
    pub y_default: f32,
    pub display: String,
    pub steps: Vec<String>,
    pub meter_db: [f32; 2],
    pub routes: Vec<ModRingView>,
    pub live_effective: Option<f32>,
    pub telemetry_slot: Option<TelemetrySlot>,
    pub automation: AutoLatch,
}

impl Default for SurfaceTelemetry {
    fn default() -> Self {
        Self {
            base: 0.5,
            default: 0.5,
            y_base: 0.5,
            y_default: 0.5,
            display: String::new(),
            steps: Vec::new(),
            meter_db: [-60.0, -60.0],
            routes: Vec::new(),
            live_effective: None,
            telemetry_slot: None,
            automation: AutoLatch::None,
        }
    }
}

/// Visual Surface widget bound to a host parameter by key (never holds canonical project truth).
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceSlot {
    pub key: SurfaceCellKey,
    pub param: Option<ParamKeyView>,
    pub label: String,
    pub target: String,
    pub available: bool,
    pub kind: SurfaceWidgetKind,
    pub span: CellSpan,
    pub telemetry: SurfaceTelemetry,
}

/// Exposed parameter sitting in the Surface Designer tray, ready to drag onto the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExposeTrayItem {
    pub param: ParamKeyView,
    pub label: String,
    pub target: String,
    pub suggested_kind: SurfaceWidgetKind,
    pub bipolar: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfacePlacementCheck {
    Ok,
    OutOfBounds,
    Collides(Vec<SurfaceCellKey>),
}

impl SurfacePlacementCheck {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok)
    }
}

/// Checks whether `candidate` fits inside `(columns, rows)` without colliding with any other slot.
pub fn surface_collision(
    slots: &[SurfaceSlot],
    candidate: CellSpan,
    ignore: Option<SurfaceCellKey>,
    columns: u16,
    rows: u16,
) -> SurfacePlacementCheck {
    let candidate = candidate.normalized();
    if !candidate.fits_in(columns, rows) {
        return SurfacePlacementCheck::OutOfBounds;
    }
    let hits: Vec<SurfaceCellKey> = slots
        .iter()
        .filter(|slot| Some(slot.key) != ignore && slot.span.intersects(candidate))
        .map(|slot| slot.key)
        .collect();
    if hits.is_empty() {
        SurfacePlacementCheck::Ok
    } else {
        SurfacePlacementCheck::Collides(hits)
    }
}

/// Finds the first row-major `(col, row)` where a widget of size `span` fits without collision.
pub fn find_first_fit(
    slots: &[SurfaceSlot],
    span: (u16, u16),
    columns: u16,
    rows: u16,
) -> Option<(u16, u16)> {
    let w = span.0.max(1);
    let h = span.1.max(1);
    if w > columns || h > rows {
        return None;
    }
    for row in 0..=(rows - h) {
        for col in 0..=(columns - w) {
            let candidate = CellSpan::new(col, row, w, h);
            if surface_collision(slots, candidate, None, columns, rows).is_ok() {
                return Some((col, row));
            }
        }
    }
    None
}

/// Clamps a desired resize `(col_span, row_span)` for `key` to the largest valid non-colliding span.
pub fn clamp_resize_span(
    slots: &[SurfaceSlot],
    key: SurfaceCellKey,
    desired: (u16, u16),
    columns: u16,
    rows: u16,
) -> (u16, u16) {
    let Some(slot) = slots.iter().find(|s| s.key == key) else {
        return (desired.0.max(1), desired.1.max(1));
    };
    let max_w = columns.saturating_sub(slot.span.col).max(1);
    let max_h = rows.saturating_sub(slot.span.row).max(1);
    let want_w = desired.0.clamp(1, max_w);
    let want_h = desired.1.clamp(1, max_h);
    let full = CellSpan::new(slot.span.col, slot.span.row, want_w, want_h);
    if surface_collision(slots, full, Some(key), columns, rows).is_ok() {
        return (want_w, want_h);
    }
    // Search downward from desired span for the largest collision-free area containing the origin.
    let mut best = (slot.span.col_span.max(1), slot.span.row_span.max(1));
    let mut best_area = 0_u32;
    for w in 1..=want_w {
        for h in 1..=want_h {
            let cand = CellSpan::new(slot.span.col, slot.span.row, w, h);
            if surface_collision(slots, cand, Some(key), columns, rows).is_ok() {
                let area = u32::from(w) * u32::from(h);
                if area > best_area {
                    best_area = area;
                    best = (w, h);
                }
            }
        }
    }
    best
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceGeometry {
    pub toolbar: Rect,
    pub grid: Rect,
    pub tray: Rect,
    pub columns: u16,
    pub rows: u16,
    pub cell_size: (f32, f32),
}

impl SurfaceGeometry {
    pub fn span_rect(&self, span: CellSpan) -> Rect {
        let s = span.normalized();
        Rect::new(
            self.grid.x + f32::from(s.col) * self.cell_size.0,
            self.grid.y + f32::from(s.row) * self.cell_size.1,
            f32::from(s.col_span) * self.cell_size.0,
            f32::from(s.row_span) * self.cell_size.1,
        )
    }

    pub fn cell_at(&self, point: Point) -> Option<(u16, u16)> {
        let point = finite(point)?;
        if !self.grid.contains(point) {
            return None;
        }
        let col = ((point.x - self.grid.x) / self.cell_size.0)
            .floor()
            .max(0.0) as u16;
        let row = ((point.y - self.grid.y) / self.cell_size.1)
            .floor()
            .max(0.0) as u16;
        (col < self.columns && row < self.rows).then_some((col, row))
    }

    pub fn slot_at(&self, slots: &[SurfaceSlot], point: Point) -> Option<SurfaceCellKey> {
        let (col, row) = self.cell_at(point)?;
        slots
            .iter()
            .rev()
            .find(|slot| slot.span.contains_cell(col, row))
            .map(|slot| slot.key)
    }

    pub fn resize_handle_rect(&self, span: CellSpan) -> Rect {
        let r = inset(self.span_rect(span), 3.0, 3.0);
        Rect::new(
            r.right() - RESIZE_HANDLE_PX,
            r.bottom() - RESIZE_HANDLE_PX,
            RESIZE_HANDLE_PX,
            RESIZE_HANDLE_PX,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceDesignerView<'a> {
    pub epoch: u64,
    pub mode: DesignerMode,
    pub columns: u16,
    pub rows: u16,
    pub editable: bool,
    pub has_panel: bool,
    pub accent: Color,
    pub slots: &'a [SurfaceSlot],
    pub tray: &'a [ExposeTrayItem],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SurfaceAction {
    CreatePanel,
    SetMode(DesignerMode),
    PlaceFromTray {
        param: ParamKeyView,
        col: u16,
        row: u16,
        col_span: u16,
        row_span: u16,
        kind: SurfaceWidgetKind,
        epoch: u64,
    },
    MoveSlot {
        cell: SurfaceCellKey,
        col: u16,
        row: u16,
        epoch: u64,
    },
    ResizeSlot {
        cell: SurfaceCellKey,
        col_span: u16,
        row_span: u16,
        epoch: u64,
    },
    SetWidgetKind {
        cell: SurfaceCellKey,
        kind: SurfaceWidgetKind,
        epoch: u64,
    },
    /// Removes the visual binding slot only — never deletes underlying DSP modules or wires (C01).
    RemoveSlot {
        cell: SurfaceCellKey,
        epoch: u64,
    },
    Param {
        param: ParamKeyView,
        phase: ControlPhase,
        value: f32,
        epoch: u64,
    },
    XyParam {
        x_param: ParamKeyView,
        y_param: Option<ParamKeyView>,
        phase: ControlPhase,
        x: f32,
        y: f32,
        epoch: u64,
    },
    RestoreAutomation {
        param: ParamKeyView,
        epoch: u64,
    },
    Mod(ModAction),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SurfaceDrag {
    MoveSlot {
        cell: SurfaceCellKey,
        grab_col_off: u16,
        grab_row_off: u16,
    },
    ResizeSlot {
        cell: SurfaceCellKey,
    },
    PlaceFromTray {
        param: ParamKeyView,
        kind: SurfaceWidgetKind,
        span: (u16, u16),
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfaceDesignerState {
    pub selected: Option<SurfaceCellKey>,
    drag: Option<SurfaceDrag>,
    ghost_at: Option<Point>,
    pad: Pad,
    tray_pad: Pad,
    tray_rects: Vec<(ParamKeyView, SurfaceWidgetKind, Rect)>,
    pub tray_scroll: Scroll,
    grip: Option<Held<ParamKeyView>>,
    pub depth_drag: Option<ModDepthDrag>,
    pub assign_mode: ModAssignMode,
    xy_active: Option<(SurfaceCellKey, f32, f32)>,
    epoch: u64,
}

impl SurfaceDesignerState {
    pub fn release(&mut self) {
        self.drag = None;
        self.ghost_at = None;
        self.grip = None;
        self.depth_drag = None;
        self.xy_active = None;
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn holding(&self) -> bool {
        self.drag.is_some()
            || self.grip.is_some()
            || self.depth_drag.is_some()
            || self.xy_active.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceDesignerOutput {
    pub actions: Vec<SurfaceAction>,
    pub geometry: SurfaceGeometry,
    pub tray_rects: Vec<(ParamKeyView, Rect)>,
    pub drop_preview: Option<(CellSpan, bool)>,
}

pub fn surface_geometry(rect: Rect, view: &SurfaceDesignerView<'_>) -> SurfaceGeometry {
    let rect = tidy(rect);
    let (toolbar, rest) = split_top(rect, TOOLBAR);
    let (grid_area, tray) = if view.tray.is_empty() {
        (rest, Rect::new(rest.x, rest.bottom(), rest.width, 0.0))
    } else {
        let (tray, grid) = split_bottom(rest, SPARE_HEIGHT + TEXT_11.line_height + SPACE_2);
        (grid, tray)
    };
    let columns = if view.columns > 0 {
        view.columns.min(MAX_COLUMNS)
    } else {
        auto_columns(rect.width)
    };
    let deepest = view
        .slots
        .iter()
        .map(|s| s.span.bottom_row())
        .max()
        .unwrap_or(0);
    let wanted_rows = view.rows.max(deepest.saturating_add(1)).clamp(2, MAX_ROWS);
    let fit_rows = ((grid_area.height / SURFACE_CELL_HEIGHT).floor() as u16).max(1);
    let rows = wanted_rows
        .min(fit_rows.max(view.rows.min(MAX_ROWS)))
        .max(1);
    let cell_w =
        (rect.width / f32::from(columns)).clamp(SURFACE_CELL_MIN_W, KNOB_CELL_WIDTH * 1.25);
    let cell_h = (grid_area.height / f32::from(rows)).clamp(TILE_HEIGHT, SURFACE_CELL_HEIGHT);
    let grid = Rect::new(
        grid_area.x,
        grid_area.y + SPACE_1,
        cell_w * f32::from(columns),
        cell_h * f32::from(rows),
    );
    SurfaceGeometry {
        toolbar,
        grid,
        tray,
        columns,
        rows,
        cell_size: (cell_w, cell_h),
    }
}

pub fn auto_columns(width: f32) -> u16 {
    if !width.is_finite() {
        return 1;
    }
    ((width / KNOB_CELL_WIDTH).floor() as u16).clamp(1, MAX_COLUMNS)
}

fn columns_of(view: &LayoutView, width: f32) -> u16 {
    if view.columns > 0 {
        view.columns.min(MAX_COLUMNS)
    } else {
        auto_columns(width)
    }
}

fn cell_of(view: &LayoutView, columns: u16, index: usize) -> (u16, u16) {
    view.slots[index].cell.unwrap_or_else(|| {
        let columns = usize::from(columns.max(1));
        (
            (index % columns) as u16,
            (index / columns).min(usize::from(MAX_ROWS) - 1) as u16,
        )
    })
}

pub fn layout_geometry(rect: Rect, view: &LayoutView) -> LayoutGeometry {
    let rect = tidy(rect);
    let (toolbar, rest) = split_top(rect, TOOLBAR);
    let (grid_area, spares) = if view.spare.is_empty() {
        (rest, Rect::new(rest.x, rest.bottom(), rest.width, 0.0))
    } else {
        let (spares, grid) = split_bottom(rest, SPARE_HEIGHT + TEXT_11.line_height + SPACE_1);
        (grid, spares)
    };
    let columns = columns_of(view, rect.width);
    let deepest = (0..view.slots.len())
        .map(|index| cell_of(view, columns, index).1)
        .max()
        .map_or(0, |row| row.saturating_add(1));
    let wanted = deepest.saturating_add(1).clamp(2, MAX_ROWS);
    let fit = ((grid_area.height / TILE_HEIGHT).floor() as u16).max(1);
    let rows = wanted.min(fit).max(1);
    let width = (rect.width / f32::from(columns)).clamp(TILE_MIN_WIDTH, KNOB_CELL_WIDTH);
    let grid = Rect::new(
        grid_area.x,
        grid_area.y + SPACE_1,
        width * f32::from(columns),
        f32::from(rows) * TILE_HEIGHT,
    );
    LayoutGeometry {
        toolbar,
        grid,
        spares,
        columns,
        rows,
        tile: (width, TILE_HEIGHT),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutState {
    pub selected: Option<usize>,
    pad: Pad,
    grab: Option<usize>,
    ghost: Option<Point>,
}

impl LayoutState {
    pub fn release(&mut self) {
        self.grab = None;
        self.ghost = None;
    }

    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }
}

fn fill(ui: &mut Ui, rect: Rect, radius: f32, color: Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        ui.scene().push(Command::Rect {
            rect,
            radius,
            color,
        });
    }
}

fn outline(ui: &mut Ui, rect: Rect, width: f32, color: Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        ui.scene().push(Command::Outline {
            rect,
            radius: RADIUS_PANEL,
            width,
            color,
        });
    }
}

impl Ui {
    pub fn surface_designer(
        &mut self,
        rect: Rect,
        view: &SurfaceDesignerView<'_>,
        state: &mut SurfaceDesignerState,
    ) -> SurfaceDesignerOutput {
        let rect = tidy(rect);
        let geometry = surface_geometry(rect, view);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return SurfaceDesignerOutput {
                actions,
                geometry,
                tray_rects: Vec::new(),
                drop_preview: None,
            };
        }
        if state.epoch != view.epoch {
            state.release();
            state.epoch = view.epoch;
        }
        let palette = self.theme().palette;
        if !view.has_panel {
            state.release();
            state.selected = None;
            let (text, rest) = split_top(rect, TEXT_13.line_height + SPACE_2);
            self.label(
                text,
                "This device has no surface panel yet",
                TEXT_13,
                palette.text_muted,
                Align::Start,
            );
            let button = Rect::new(rect.x, rest.y, 168.0, 28.0);
            if self
                .action_button(
                    SURFACE_CREATE,
                    button,
                    "Create surface",
                    ButtonKind::Primary,
                    true,
                )
                .clicked
            {
                actions.push(SurfaceAction::CreatePanel);
            }
            return SurfaceDesignerOutput {
                actions,
                geometry,
                tray_rects: Vec::new(),
                drop_preview: None,
            };
        }

        if let Some(sel) = state.selected {
            if !view.slots.iter().any(|s| s.key == sel) {
                state.selected = None;
            }
        }

        self.push_clip(rect);
        self.surface_toolbar(&geometry, view, state, &mut actions);
        let tray_rects = self.surface_tray(&geometry, view, state, &mut actions);
        let drop_preview = self.surface_grid(&geometry, view, state, &mut actions);
        self.pop_clip();

        SurfaceDesignerOutput {
            actions,
            geometry,
            tray_rects,
            drop_preview,
        }
    }

    fn surface_toolbar(
        &mut self,
        geometry: &SurfaceGeometry,
        view: &SurfaceDesignerView<'_>,
        state: &mut SurfaceDesignerState,
        actions: &mut Vec<SurfaceAction>,
    ) {
        let palette = self.theme().palette;
        let bar = geometry.toolbar;
        let (mode_rect, rest) = split_left(bar, 108.0);
        let mode_idx = match view.mode {
            DesignerMode::Edit => 0,
            DesignerMode::Use => 1,
        };
        if let Some(chosen) = self.segmented(
            SURFACE_MODE,
            inset(mode_rect, 0.0, 1.0),
            &["Edit", "Use"],
            mode_idx,
        ) {
            actions.push(SurfaceAction::SetMode(if chosen == 0 {
                DesignerMode::Edit
            } else {
                DesignerMode::Use
            }));
        }

        let rest = Rect::new(
            rest.x + SPACE_2,
            rest.y,
            (rest.width - SPACE_2).max(0.0),
            rest.height,
        );
        let selected_slot = state
            .selected
            .and_then(|key| view.slots.iter().find(|s| s.key == key));

        let Some(slot) = selected_slot else {
            let prompt = if view.mode == DesignerMode::Use {
                "Perform controls directly (switch to Edit to rearrange)"
            } else if view.editable {
                "Drag widgets from the Expose tray or select a tile to resize"
            } else {
                "Surface layout is read-only"
            };
            self.label(rest, prompt, TEXT_11, palette.text_muted, Align::Start);
            return;
        };

        let (remove_rect, rest) = split_right(rest, REMOVE_WIDTH);
        if self
            .action_button(
                SURFACE_REMOVE,
                inset(remove_rect, 0.0, 1.0),
                "Unbind",
                ButtonKind::Plain,
                view.editable && view.mode == DesignerMode::Edit,
            )
            .clicked
        {
            actions.push(SurfaceAction::RemoveSlot {
                cell: slot.key,
                epoch: view.epoch,
            });
            state.selected = None;
            return;
        }

        let (span_area, kinds_area) = split_right(rest, 120.0);
        let can_edit = view.editable && view.mode == DesignerMode::Edit;
        let span_btns = [
            (
                SURFACE_SPAN_W_DEC,
                "-W",
                (slot.span.col_span.saturating_sub(1), slot.span.row_span),
                slot.span.col_span > 1,
            ),
            (
                SURFACE_SPAN_W_INC,
                "+W",
                (slot.span.col_span.saturating_add(1), slot.span.row_span),
                slot.span.right_col() < geometry.columns,
            ),
            (
                SURFACE_SPAN_H_DEC,
                "-H",
                (slot.span.col_span, slot.span.row_span.saturating_sub(1)),
                slot.span.row_span > 1,
            ),
            (
                SURFACE_SPAN_H_INC,
                "+H",
                (slot.span.col_span, slot.span.row_span.saturating_add(1)),
                slot.span.bottom_row() < geometry.rows,
            ),
        ];
        let btn_w = ((span_area.width - 3.0 * SPACE_1) / 4.0).floor().max(24.0);
        for (i, (id, label, target_span, room)) in span_btns.into_iter().enumerate() {
            let r = Rect::new(
                span_area.x + i as f32 * (btn_w + SPACE_1),
                span_area.y + 1.0,
                btn_w,
                span_area.height - 2.0,
            );
            let allowed = can_edit
                && room
                && surface_collision(
                    view.slots,
                    CellSpan::new(slot.span.col, slot.span.row, target_span.0, target_span.1),
                    Some(slot.key),
                    geometry.columns,
                    geometry.rows,
                )
                .is_ok();
            if self
                .action_button(id, r, label, ButtonKind::Plain, allowed)
                .clicked
            {
                actions.push(SurfaceAction::ResizeSlot {
                    cell: slot.key,
                    col_span: target_span.0.max(1),
                    row_span: target_span.1.max(1),
                    epoch: view.epoch,
                });
            }
        }

        let mut kx = kinds_area.x;
        for (i, kind) in SurfaceWidgetKind::all_presets().into_iter().enumerate() {
            let text = kind.label();
            let w = (self.text().layout(text, TEXT_10, None).width() + 12.0).max(40.0);
            if kx + w > kinds_area.right() - SPACE_1 {
                break;
            }
            let r = Rect::new(kx, kinds_area.y + 2.0, w, kinds_area.height - 4.0);
            kx += w + SPACE_1;
            let active = std::mem::discriminant(&slot.kind) == std::mem::discriminant(&kind);
            if self
                .action_button(
                    SURFACE.child(SURFACE_KIND_BASE + i as u64),
                    r,
                    text,
                    if active {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Plain
                    },
                    can_edit,
                )
                .clicked
            {
                actions.push(SurfaceAction::SetWidgetKind {
                    cell: slot.key,
                    kind,
                    epoch: view.epoch,
                });
            }
        }
    }

    fn surface_grid(
        &mut self,
        geometry: &SurfaceGeometry,
        view: &SurfaceDesignerView<'_>,
        state: &mut SurfaceDesignerState,
        actions: &mut Vec<SurfaceAction>,
    ) -> Option<(CellSpan, bool)> {
        let palette = self.theme().palette;
        let grid = geometry.grid;

        if view.mode == DesignerMode::Edit {
            for r in 0..geometry.rows {
                for c in 0..geometry.columns {
                    let cell = inset(geometry.span_rect(CellSpan::new(c, r, 1, 1)), 2.0, 2.0);
                    outline(self, cell, 1.0, palette.border_subtle.with_alpha(0.45));
                }
            }
        }

        if view.mode == DesignerMode::Edit {
            let strokes = state.pad.run(self, SURFACE_CANVAS, grid);
            for stroke in strokes {
                match stroke {
                    Stroke::Tap { at, .. } => match geometry.slot_at(view.slots, at) {
                        Some(key) => state.selected = Some(key),
                        None => match (state.selected, geometry.cell_at(at)) {
                            (Some(key), Some((col, row))) if view.editable => {
                                if let Some(slot) = view.slots.iter().find(|s| s.key == key) {
                                    let cand = CellSpan::new(
                                        col,
                                        row,
                                        slot.span.col_span,
                                        slot.span.row_span,
                                    );
                                    if surface_collision(
                                        view.slots,
                                        cand,
                                        Some(key),
                                        geometry.columns,
                                        geometry.rows,
                                    )
                                    .is_ok()
                                    {
                                        actions.push(SurfaceAction::MoveSlot {
                                            cell: key,
                                            col,
                                            row,
                                            epoch: view.epoch,
                                        });
                                    }
                                }
                            }
                            _ => state.selected = None,
                        },
                    },
                    Stroke::Begin { from, at, .. } => {
                        if !view.editable {
                            continue;
                        }
                        let resizing = view
                            .slots
                            .iter()
                            .rev()
                            .find(|s| geometry.resize_handle_rect(s.span).contains(from))
                            .map(|s| s.key);
                        if let Some(cell) = resizing {
                            state.selected = Some(cell);
                            state.drag = Some(SurfaceDrag::ResizeSlot { cell });
                            state.ghost_at = Some(at);
                        } else if let Some(cell) = geometry.slot_at(view.slots, from) {
                            let (grab_c, grab_r) = geometry.cell_at(from).unwrap_or((0, 0));
                            let slot = view.slots.iter().find(|s| s.key == cell).unwrap();
                            state.selected = Some(cell);
                            state.drag = Some(SurfaceDrag::MoveSlot {
                                cell,
                                grab_col_off: grab_c.saturating_sub(slot.span.col),
                                grab_row_off: grab_r.saturating_sub(slot.span.row),
                            });
                            state.ghost_at = Some(at);
                        }
                    }
                    Stroke::Update { at, .. } => {
                        if matches!(
                            state.drag,
                            Some(SurfaceDrag::MoveSlot { .. } | SurfaceDrag::ResizeSlot { .. })
                        ) {
                            state.ghost_at = Some(at);
                        }
                    }
                    Stroke::End { at, .. } => match state.drag {
                        Some(SurfaceDrag::MoveSlot {
                            cell,
                            grab_col_off,
                            grab_row_off,
                        }) => {
                            if let (Some(slot), Some((c, r))) = (
                                view.slots.iter().find(|s| s.key == cell),
                                geometry.cell_at(at),
                            ) {
                                let dest_c = c.saturating_sub(grab_col_off);
                                let dest_r = r.saturating_sub(grab_row_off);
                                let cand = CellSpan::new(
                                    dest_c,
                                    dest_r,
                                    slot.span.col_span,
                                    slot.span.row_span,
                                );
                                if (dest_c, dest_r) != (slot.span.col, slot.span.row)
                                    && surface_collision(
                                        view.slots,
                                        cand,
                                        Some(cell),
                                        geometry.columns,
                                        geometry.rows,
                                    )
                                    .is_ok()
                                {
                                    actions.push(SurfaceAction::MoveSlot {
                                        cell,
                                        col: dest_c,
                                        row: dest_r,
                                        epoch: view.epoch,
                                    });
                                }
                            }
                            state.drag = None;
                            state.ghost_at = None;
                        }
                        Some(SurfaceDrag::ResizeSlot { cell }) => {
                            if let (Some(slot), Some((c, r))) = (
                                view.slots.iter().find(|s| s.key == cell),
                                geometry.cell_at(at),
                            ) {
                                let raw_w = c.saturating_sub(slot.span.col) + 1;
                                let raw_h = r.saturating_sub(slot.span.row) + 1;
                                let (w, h) = clamp_resize_span(
                                    view.slots,
                                    cell,
                                    (raw_w, raw_h),
                                    geometry.columns,
                                    geometry.rows,
                                );
                                if (w, h) != (slot.span.col_span, slot.span.row_span) {
                                    actions.push(SurfaceAction::ResizeSlot {
                                        cell,
                                        col_span: w,
                                        row_span: h,
                                        epoch: view.epoch,
                                    });
                                }
                            }
                            state.drag = None;
                            state.ghost_at = None;
                        }
                        _ => {}
                    },
                    Stroke::Cancel { .. } => {
                        if matches!(
                            state.drag,
                            Some(SurfaceDrag::MoveSlot { .. } | SurfaceDrag::ResizeSlot { .. })
                        ) {
                            state.drag = None;
                            state.ghost_at = None;
                        }
                    }
                    Stroke::Menu { .. } => {}
                }
            }
        }

        let drop_preview = self.compute_drop_preview(geometry, view, state);
        if let Some((span, valid)) = drop_preview {
            let preview_rect = inset(geometry.span_rect(span), 2.0, 2.0);
            let tint = if valid {
                palette.accent_selection
            } else {
                palette.accent_record
            };
            fill(self, preview_rect, RADIUS_PANEL, tint.with_alpha(0.20));
            outline(self, preview_rect, 1.5, tint);
        }

        for slot in view.slots {
            if !slot.span.fits_in(geometry.columns, geometry.rows) {
                continue;
            }
            let tile = inset(geometry.span_rect(slot.span), 3.0, 3.0);
            let selected = state.selected == Some(slot.key);
            let lifted = matches!(
                state.drag,
                Some(SurfaceDrag::MoveSlot { cell, .. }) if cell == slot.key
            );
            self.draw_surface_slot(tile, slot, view, state, selected, lifted, actions);
            if view.mode == DesignerMode::Edit && view.editable {
                let handle = geometry.resize_handle_rect(slot.span);
                fill(
                    self,
                    handle,
                    RADIUS_MARK,
                    if selected {
                        palette.accent_selection
                    } else {
                        palette.border_strong
                    },
                );
            }
        }
        drop_preview
    }

    fn compute_drop_preview(
        &self,
        geometry: &SurfaceGeometry,
        view: &SurfaceDesignerView<'_>,
        state: &SurfaceDesignerState,
    ) -> Option<(CellSpan, bool)> {
        let at = state.ghost_at?;
        let (c, r) = geometry.cell_at(at)?;
        match state.drag? {
            SurfaceDrag::MoveSlot {
                cell,
                grab_col_off,
                grab_row_off,
            } => {
                let slot = view.slots.iter().find(|s| s.key == cell)?;
                let cand = CellSpan::new(
                    c.saturating_sub(grab_col_off),
                    r.saturating_sub(grab_row_off),
                    slot.span.col_span,
                    slot.span.row_span,
                );
                let ok = surface_collision(
                    view.slots,
                    cand,
                    Some(cell),
                    geometry.columns,
                    geometry.rows,
                )
                .is_ok();
                Some((cand, ok))
            }
            SurfaceDrag::ResizeSlot { cell } => {
                let slot = view.slots.iter().find(|s| s.key == cell)?;
                let raw_w = c.saturating_sub(slot.span.col) + 1;
                let raw_h = r.saturating_sub(slot.span.row) + 1;
                let cand = CellSpan::new(slot.span.col, slot.span.row, raw_w, raw_h);
                let ok = surface_collision(
                    view.slots,
                    cand,
                    Some(cell),
                    geometry.columns,
                    geometry.rows,
                )
                .is_ok();
                Some((cand, ok))
            }
            SurfaceDrag::PlaceFromTray { span, .. } => {
                let cand = CellSpan::new(c, r, span.0, span.1);
                let ok = surface_collision(view.slots, cand, None, geometry.columns, geometry.rows)
                    .is_ok();
                Some((cand, ok))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_surface_slot(
        &mut self,
        tile: Rect,
        slot: &SurfaceSlot,
        view: &SurfaceDesignerView<'_>,
        state: &mut SurfaceDesignerState,
        selected: bool,
        lifted: bool,
        actions: &mut Vec<SurfaceAction>,
    ) {
        let palette = self.theme().palette;
        let face = if lifted {
            palette.surface_raised.with_alpha(0.5)
        } else {
            palette.surface_raised
        };
        fill(self, tile, RADIUS_PANEL, face);
        let edge = if selected && view.mode == DesignerMode::Edit {
            palette.accent_selection
        } else if slot.available {
            palette.border_subtle
        } else {
            palette.accent_record
        };
        outline(
            self,
            tile,
            if selected && view.mode == DesignerMode::Edit {
                2.0
            } else {
                1.0
            },
            edge,
        );

        self.push_clip(tile);
        let inner = inset(tile, SPACE_1, SPACE_1);
        let interactive = view.mode == DesignerMode::Use && slot.available;
        let ctrl_id = SURFACE.child(SURFACE_CTRL_BASE).keyed(slot.key.0);

        if !slot.available
            && !matches!(
                slot.kind,
                SurfaceWidgetKind::Label | SurfaceWidgetKind::Divider
            )
        {
            self.label(
                inner,
                &format!("{} (missing)", slot.label),
                TEXT_11,
                palette.text_disabled,
                Align::Center,
            );
            self.pop_clip();
            return;
        }

        match slot.kind {
            SurfaceWidgetKind::Knob | SurfaceWidgetKind::BipolarKnob => {
                let bipolar = matches!(slot.kind, SurfaceWidgetKind::BipolarKnob);
                if interactive {
                    if let Some(param) = slot.param {
                        let reply = self.mod_knob(
                            ctrl_id,
                            inner,
                            &ModKnobSpec {
                                param,
                                label: &slot.label,
                                base: slot.telemetry.base,
                                default: slot.telemetry.default,
                                bipolar,
                                display: &slot.telemetry.display,
                                color: view.accent,
                                routes: &slot.telemetry.routes,
                                live_effective: slot.telemetry.live_effective,
                                telemetry_slot: slot.telemetry.telemetry_slot,
                                latch: slot.telemetry.automation,
                                assign_source: state.assign_mode.armed_source(),
                                selected_route: state.assign_mode.selected_route(),
                            },
                            &mut state.grip,
                            param,
                            &mut state.depth_drag,
                        );
                        for (phase, value) in reply.base_steps {
                            actions.push(SurfaceAction::Param {
                                param,
                                phase,
                                value,
                                epoch: view.epoch,
                            });
                        }
                        if reply.restore_automation {
                            actions.push(SurfaceAction::RestoreAutomation {
                                param,
                                epoch: view.epoch,
                            });
                        }
                        actions.extend(reply.mod_actions.into_iter().map(SurfaceAction::Mod));
                    }
                } else {
                    self.draw_static_knob_preview(inner, slot, bipolar, view.accent);
                }
            }
            SurfaceWidgetKind::VerticalFader => {
                let (title, body) = split_top(inner, TEXT_11.line_height);
                self.label(
                    title,
                    &slot.label,
                    TEXT_11,
                    palette.text_secondary,
                    Align::Center,
                );
                if interactive {
                    if let Some(param) = slot.param {
                        let reply = self.fader(
                            ctrl_id,
                            body,
                            &Fader {
                                value: slot.telemetry.base.clamp(0.0, 1.0),
                                default: slot.telemetry.default.clamp(0.0, 1.0),
                                display: &slot.telemetry.display,
                                color: view.accent,
                            },
                        );
                        for (phase, value) in
                            grip_steps(&mut state.grip, param, slot.telemetry.base, &reply)
                        {
                            actions.push(SurfaceAction::Param {
                                param,
                                phase,
                                value,
                                epoch: view.epoch,
                            });
                        }
                    }
                } else {
                    // Static preview fader in Edit mode so the canvas pad stays unobstructed.
                    let slot_rect = Rect::new(
                        body.center().x - 2.0,
                        body.y + 6.0,
                        4.0,
                        (body.height - 20.0).max(4.0),
                    );
                    let level_y =
                        slot_rect.bottom() - slot.telemetry.base.clamp(0.0, 1.0) * slot_rect.height;
                    fill(self, slot_rect, 2.0, palette.shell_inset);
                    fill(
                        self,
                        Rect::new(
                            slot_rect.x,
                            level_y,
                            slot_rect.width,
                            slot_rect.bottom() - level_y,
                        ),
                        2.0,
                        view.accent,
                    );
                    fill(
                        self,
                        Rect::new(body.center().x - 10.0, level_y - 4.0, 20.0, 8.0),
                        2.0,
                        palette.surface_panel,
                    );
                }
            }
            SurfaceWidgetKind::Toggle => {
                let on = slot.telemetry.base >= 0.5;
                let btn = inset(inner, 4.0, (inner.height - 28.0).max(0.0) * 0.5);
                if interactive {
                    if let Some(param) = slot.param {
                        if self.toggle(ctrl_id, btn, &slot.label, on).clicked {
                            actions.push(SurfaceAction::Param {
                                param,
                                phase: ControlPhase::Instant,
                                value: if on { 0.0 } else { 1.0 },
                                epoch: view.epoch,
                            });
                        }
                    }
                } else {
                    fill(
                        self,
                        btn,
                        RADIUS_CONTROL,
                        if on {
                            palette.surface_active
                        } else {
                            palette.shell_inset
                        },
                    );
                    self.label(
                        btn,
                        &slot.label,
                        TEXT_12.medium(),
                        palette.text_primary,
                        Align::Center,
                    );
                }
            }
            SurfaceWidgetKind::SteppedSelector => {
                let (title, body) = split_top(inner, TEXT_11.line_height);
                self.label(
                    title,
                    &slot.label,
                    TEXT_11,
                    palette.text_secondary,
                    Align::Start,
                );
                let defaults = ["Off", "A", "B"];
                let labels: Vec<&str> = if slot.telemetry.steps.is_empty() {
                    defaults.to_vec()
                } else {
                    slot.telemetry.steps.iter().map(String::as_str).collect()
                };
                let count = labels.len().max(1);
                let cur = ((slot.telemetry.base.clamp(0.0, 1.0) * (count.saturating_sub(1)) as f32)
                    .round() as usize)
                    .min(count - 1);
                let seg_rect = inset(body, 0.0, ((body.height - 26.0).max(0.0)) * 0.5);
                if interactive {
                    if let Some(param) = slot.param {
                        if let Some(chosen) = self.segmented(ctrl_id, seg_rect, &labels, cur) {
                            let val = if count <= 1 {
                                0.0
                            } else {
                                chosen as f32 / (count - 1) as f32
                            };
                            actions.push(SurfaceAction::Param {
                                param,
                                phase: ControlPhase::Instant,
                                value: val,
                                epoch: view.epoch,
                            });
                        }
                    }
                } else {
                    fill(self, seg_rect, RADIUS_CONTROL, palette.shell_inset);
                    self.label(
                        seg_rect,
                        labels[cur],
                        TEXT_11.medium(),
                        palette.text_primary,
                        Align::Center,
                    );
                }
            }
            SurfaceWidgetKind::XyPad { y_param } => {
                let (title, pad_area) = split_top(inner, TEXT_11.line_height);
                self.label(
                    title,
                    &slot.label,
                    TEXT_11,
                    palette.text_secondary,
                    Align::Start,
                );
                let pad_rect = inset(pad_area, 2.0, 2.0);
                fill(self, pad_rect, RADIUS_CONTROL, palette.shell_inset);
                outline(self, pad_rect, 1.0, palette.border_subtle);
                let mut x_val = slot.telemetry.base.clamp(0.0, 1.0);
                let mut y_val = slot.telemetry.y_base.clamp(0.0, 1.0);

                if interactive {
                    if let Some(x_param) = slot.param {
                        let hit = self.interact(ctrl_id, pad_rect);
                        let map_pt = |pt: Point| -> (f32, f32) {
                            let nx =
                                ((pt.x - pad_rect.x) / pad_rect.width.max(1.0)).clamp(0.0, 1.0);
                            let ny = (1.0 - (pt.y - pad_rect.y) / pad_rect.height.max(1.0))
                                .clamp(0.0, 1.0);
                            (nx, ny)
                        };
                        if hit.pressed {
                            let (nx, ny) = self.pointer().map_or((x_val, y_val), map_pt);
                            x_val = nx;
                            y_val = ny;
                            actions.push(SurfaceAction::XyParam {
                                x_param,
                                y_param,
                                phase: ControlPhase::Begin,
                                x: x_val,
                                y: y_val,
                                epoch: view.epoch,
                            });
                            if hit.released {
                                actions.push(SurfaceAction::XyParam {
                                    x_param,
                                    y_param,
                                    phase: ControlPhase::End,
                                    x: x_val,
                                    y: y_val,
                                    epoch: view.epoch,
                                });
                            } else {
                                state.xy_active = Some((slot.key, x_val, y_val));
                            }
                        } else if let Some((active_key, last_x, last_y)) = state.xy_active {
                            if active_key == slot.key {
                                if hit.cancelled || (!hit.active && !hit.released) {
                                    actions.push(SurfaceAction::XyParam {
                                        x_param,
                                        y_param,
                                        phase: ControlPhase::Cancel,
                                        x: last_x,
                                        y: last_y,
                                        epoch: view.epoch,
                                    });
                                    state.xy_active = None;
                                } else {
                                    let (nx, ny) = self.pointer().map_or((last_x, last_y), map_pt);
                                    x_val = nx;
                                    y_val = ny;
                                    if hit.released {
                                        actions.push(SurfaceAction::XyParam {
                                            x_param,
                                            y_param,
                                            phase: ControlPhase::End,
                                            x: x_val,
                                            y: y_val,
                                            epoch: view.epoch,
                                        });
                                        state.xy_active = None;
                                    } else if (x_val - last_x).abs() > 1e-4
                                        || (y_val - last_y).abs() > 1e-4
                                    {
                                        state.xy_active = Some((slot.key, x_val, y_val));
                                        actions.push(SurfaceAction::XyParam {
                                            x_param,
                                            y_param,
                                            phase: ControlPhase::Update,
                                            x: x_val,
                                            y: y_val,
                                            epoch: view.epoch,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                let px = pad_rect.x + x_val * pad_rect.width;
                let py = pad_rect.bottom() - y_val * pad_rect.height;
                let scene = self.scene();
                scene.push(Command::Line {
                    from: Point::new(pad_rect.x, py),
                    to: Point::new(pad_rect.right(), py),
                    width: 1.0,
                    color: view.accent.with_alpha(0.35),
                });
                scene.push(Command::Line {
                    from: Point::new(px, pad_rect.y),
                    to: Point::new(px, pad_rect.bottom()),
                    width: 1.0,
                    color: view.accent.with_alpha(0.35),
                });
                scene.push(Command::Circle {
                    center: Point::new(px, py),
                    radius: 5.0,
                    color: view.accent,
                });
            }
            SurfaceWidgetKind::Meter => {
                let (title, body) = split_top(inner, TEXT_11.line_height);
                self.label(
                    title,
                    &slot.label,
                    TEXT_11,
                    palette.text_secondary,
                    Align::Center,
                );
                let meter_rect = Rect::new(
                    body.center().x - 8.0,
                    body.y + 4.0,
                    16.0,
                    (body.height - 8.0).max(4.0),
                );
                if let Some(ts) = slot.telemetry.telemetry_slot {
                    self.register_telemetry_slot(
                        SlotId::new(ts.0),
                        meter_rect,
                        TelemetrySlotKind::MeterVertical,
                    );
                }
                self.meter(meter_rect, slot.telemetry.meter_db);
            }
            SurfaceWidgetKind::Label => {
                self.label(
                    inset(inner, SPACE_1, 0.0),
                    &slot.label,
                    TEXT_13.medium(),
                    palette.text_primary,
                    Align::Start,
                );
            }
            SurfaceWidgetKind::Divider => {
                let mid_y = inner.center().y;
                self.scene().push(Command::Line {
                    from: Point::new(inner.x + SPACE_1, mid_y),
                    to: Point::new(inner.right() - SPACE_1, mid_y),
                    width: 1.0,
                    color: palette.border_strong,
                });
                if !slot.label.is_empty() {
                    let text_w = self.text().layout(&slot.label, TEXT_10, None).width() + 8.0;
                    let badge =
                        Rect::new(inner.center().x - text_w * 0.5, mid_y - 7.0, text_w, 14.0);
                    fill(self, badge, 2.0, palette.surface_raised);
                    self.label(
                        badge,
                        &slot.label,
                        TEXT_10,
                        palette.text_muted,
                        Align::Center,
                    );
                }
            }
        }
        self.pop_clip();
    }

    fn draw_static_knob_preview(
        &mut self,
        rect: Rect,
        slot: &SurfaceSlot,
        bipolar: bool,
        accent: Color,
    ) {
        let palette = self.theme().palette;
        let line = TEXT_11.line_height;
        let (text, dial_area) = split_bottom(rect, 2.0 * line);
        let diameter = dial_area.width.min(dial_area.height).max(0.0);
        let center = Point::new(
            dial_area.center().x.round(),
            (dial_area.y + diameter / 2.0).round(),
        );
        let radius = (diameter / 2.0 - 6.0).max(2.0);
        let base = slot.telemetry.base.clamp(0.0, 1.0);
        let (rings, _) = super::device_chain::visible_mod_rings(base, &slot.telemetry.routes);
        let scene = self.scene();
        for (i, span) in rings.iter().enumerate() {
            let start = crate::dial_angle(span.low);
            let sweep = crate::dial_angle(span.high) - start;
            if sweep.abs() > 1e-4 {
                scene.push(Command::Arc {
                    center,
                    radius: radius + 2.5 + i as f32 * 2.0,
                    start,
                    sweep,
                    width: 1.5,
                    color: span.color,
                });
            }
        }
        scene.push(Command::Arc {
            center,
            radius,
            start: 0.75 * std::f32::consts::PI,
            sweep: 1.5 * std::f32::consts::PI,
            width: 3.0,
            color: palette.border_strong,
        });
        let origin = if bipolar { 0.5 } else { 0.0 };
        scene.push(Command::Arc {
            center,
            radius,
            start: crate::dial_angle(origin),
            sweep: crate::dial_angle(base) - crate::dial_angle(origin),
            width: 3.0,
            color: accent,
        });
        let (label_row, val_row) = split_top(text, line);
        self.label(
            label_row,
            &slot.label,
            TEXT_11,
            palette.text_secondary,
            Align::Center,
        );
        let sub = if slot.telemetry.display.is_empty() {
            slot.target.as_str()
        } else {
            slot.telemetry.display.as_str()
        };
        self.label(
            val_row,
            sub,
            TEXT_10.mono(),
            palette.text_muted,
            Align::Center,
        );
    }

    fn surface_tray(
        &mut self,
        geometry: &SurfaceGeometry,
        view: &SurfaceDesignerView<'_>,
        state: &mut SurfaceDesignerState,
        actions: &mut Vec<SurfaceAction>,
    ) -> Vec<(ParamKeyView, Rect)> {
        let palette = self.theme().palette;
        if view.tray.is_empty() {
            state.tray_rects.clear();
            return Vec::new();
        }
        let (caption, row_area) = split_top(geometry.tray, TEXT_11.line_height + SPACE_1);
        self.label(
            caption,
            &format!(
                "Expose tray ({}) — drag onto grid or click to place",
                view.tray.len()
            ),
            TEXT_11,
            palette.text_muted,
            Align::Start,
        );

        // Scrollable horizontal tray (never silently truncates!).
        let widths: Vec<f32> = view
            .tray
            .iter()
            .map(|item| {
                let text = format!("+ {}", item.label);
                (self.text().layout(&text, TEXT_12, None).width() + 2.0 * SPACE_3).max(56.0)
            })
            .collect();
        let total_w: f32 =
            widths.iter().sum::<f32>() + widths.len().saturating_sub(1) as f32 * SPACE_2;
        let wheel = self.wheel_over(row_area);
        if wheel != 0.0 && total_w > row_area.width {
            state.tray_scroll.offset =
                wheel_offset(total_w, row_area.width, state.tray_scroll.offset, wheel);
        }
        state.tray_scroll.offset = state
            .tray_scroll
            .offset
            .clamp(0.0, (total_w - row_area.width).max(0.0));

        // Process tray drag-to-grid gestures against previous frame's tray chip rects.
        if view.mode == DesignerMode::Edit && view.editable {
            let strokes = state.tray_pad.run(self, SURFACE_TRAY, row_area);
            let item_at = |at: Point| -> Option<(ParamKeyView, SurfaceWidgetKind)> {
                state
                    .tray_rects
                    .iter()
                    .find(|(_, _, r)| r.contains(at))
                    .map(|(p, k, _)| (*p, *k))
            };
            for stroke in strokes {
                match stroke {
                    Stroke::Tap { at, .. } => {
                        if let Some((param, kind)) = item_at(at) {
                            let span = kind.default_span();
                            if let Some((col, row)) =
                                find_first_fit(view.slots, span, geometry.columns, geometry.rows)
                            {
                                actions.push(SurfaceAction::PlaceFromTray {
                                    param,
                                    col,
                                    row,
                                    col_span: span.0,
                                    row_span: span.1,
                                    kind,
                                    epoch: view.epoch,
                                });
                            }
                        }
                    }
                    Stroke::Begin { from, at, .. } => {
                        if let Some((param, kind)) = item_at(from) {
                            state.drag = Some(SurfaceDrag::PlaceFromTray {
                                param,
                                kind,
                                span: kind.default_span(),
                            });
                            state.ghost_at = Some(at);
                        }
                    }
                    Stroke::Update { at, .. } => {
                        if matches!(state.drag, Some(SurfaceDrag::PlaceFromTray { .. })) {
                            state.ghost_at = Some(at);
                        }
                    }
                    Stroke::End { at, .. } => {
                        if let Some(SurfaceDrag::PlaceFromTray { param, kind, span }) = state.drag {
                            if let Some((col, row)) = geometry.cell_at(at) {
                                let cand = CellSpan::new(col, row, span.0, span.1);
                                if surface_collision(
                                    view.slots,
                                    cand,
                                    None,
                                    geometry.columns,
                                    geometry.rows,
                                )
                                .is_ok()
                                {
                                    actions.push(SurfaceAction::PlaceFromTray {
                                        param,
                                        col,
                                        row,
                                        col_span: span.0,
                                        row_span: span.1,
                                        kind,
                                        epoch: view.epoch,
                                    });
                                }
                            }
                            state.drag = None;
                            state.ghost_at = None;
                        }
                    }
                    Stroke::Cancel { .. } => {
                        if matches!(state.drag, Some(SurfaceDrag::PlaceFromTray { .. })) {
                            state.drag = None;
                            state.ghost_at = None;
                        }
                    }
                    Stroke::Menu { .. } => {}
                }
            }
        }

        self.push_clip(row_area);
        let mut x = row_area.x - state.tray_scroll.offset;
        let mut next_rects = Vec::with_capacity(view.tray.len());
        let mut out_rects = Vec::with_capacity(view.tray.len());
        for (item, width) in view.tray.iter().zip(widths) {
            let cell = Rect::new(x, row_area.y, width, 26.0);
            x += width + SPACE_2;
            let visible = cell.intersect(row_area);
            if visible.width > 0.0 {
                let kind = if item.bipolar && item.suggested_kind == SurfaceWidgetKind::Knob {
                    SurfaceWidgetKind::BipolarKnob
                } else {
                    item.suggested_kind
                };
                next_rects.push((item.param, kind, visible));
                out_rects.push((item.param, visible));
                fill(self, cell, RADIUS_CONTROL, palette.surface_raised);
                outline(self, cell, 1.0, palette.border_subtle);
                let text = format!("+ {}", item.label);
                self.label(
                    inset(cell, SPACE_2, 0.0),
                    &text,
                    TEXT_12,
                    palette.text_primary,
                    Align::Center,
                );
            }
        }
        self.pop_clip();
        state.tray_rects = next_rects;
        out_rects
    }

    pub fn panel_layout(
        &mut self,
        rect: Rect,
        view: &LayoutView,
        state: &mut LayoutState,
    ) -> Vec<LayoutAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let palette = self.theme().palette;
        if !view.has_panel {
            state.release();
            state.selected = None;
            let (text, rest) = split_top(rect, TEXT_13.line_height + SPACE_2);
            self.label(
                text,
                "This device has no panel yet",
                TEXT_13,
                palette.text_muted,
                Align::Start,
            );
            let button = Rect::new(rect.x, rest.y, 168.0, 28.0);
            if self
                .action_button(CREATE, button, "Create panel", ButtonKind::Primary, true)
                .clicked
            {
                actions.push(LayoutAction::Create);
            }
            return actions;
        }
        if state.selected.is_some_and(|slot| slot >= view.slots.len()) {
            state.selected = None;
        }
        if state.grab.is_some_and(|slot| slot >= view.slots.len()) {
            state.release();
        }
        let geometry = layout_geometry(rect, view);
        let holds = view.slots.len() <= usize::from(geometry.columns) * usize::from(MAX_ROWS);
        let view = &LayoutView {
            editable: view.editable && holds,
            ..*view
        };
        self.push_clip(rect);
        self.layout_toolbar(&geometry, view, state, &mut actions);
        self.layout_grid(&geometry, view, state, &mut actions);
        self.layout_spares(&geometry, view, &mut actions);
        self.pop_clip();
        actions
    }

    fn layout_toolbar(
        &mut self,
        geometry: &LayoutGeometry,
        view: &LayoutView,
        state: &mut LayoutState,
        actions: &mut Vec<LayoutAction>,
    ) {
        let palette = self.theme().palette;
        let bar = geometry.toolbar;
        let (label, _) = split_left(bar, LABEL_WIDTH.min(bar.width * 0.4));
        let chosen = state.selected.map(|slot| &view.slots[slot]);
        let text = match (chosen, view.editable) {
            (_, false) => "Positions are read-only for this panel",
            (Some(slot), true) => slot.label.as_str(),
            (None, true) => "Select a control, then drag it or use the arrows",
        };
        self.label(label, text, TEXT_12, palette.text_muted, Align::Start);
        let Some(slot) = state.selected else {
            for (button, icon) in [
                (ToolbarButton::Left, Icon::ArrowLeft),
                (ToolbarButton::Right, Icon::ArrowRight),
                (ToolbarButton::Up, Icon::ArrowUp),
                (ToolbarButton::Down, Icon::ArrowDown),
            ] {
                self.icon_disabled(geometry.toolbar_button(button), icon);
            }
            self.disabled_remove(geometry);
            return;
        };
        let (x, y) = cell_of(view, geometry.columns, slot);
        let moves = [
            (
                ToolbarButton::Left,
                Icon::ArrowLeft,
                LEFT,
                -1_i8,
                0_i8,
                x > 0,
            ),
            (
                ToolbarButton::Right,
                Icon::ArrowRight,
                RIGHT,
                1,
                0,
                x.saturating_add(1) < geometry.columns,
            ),
            (ToolbarButton::Up, Icon::ArrowUp, UP, 0, -1, y > 0),
            (
                ToolbarButton::Down,
                Icon::ArrowDown,
                DOWN,
                0,
                1,
                y.saturating_add(1) < MAX_ROWS,
            ),
        ];
        for (button, icon, id, dx, dy, room) in moves {
            let area = geometry.toolbar_button(button);
            if room && view.editable {
                if self.icon_button(id, area, icon).clicked {
                    actions.push(LayoutAction::Step {
                        slot,
                        dx,
                        dy,
                        columns: geometry.columns,
                    });
                }
            } else {
                self.icon_disabled(area, icon);
            }
        }
        let remove = geometry.toolbar_button(ToolbarButton::Remove);
        if self
            .action_button(REMOVE, remove, "Remove", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(LayoutAction::Remove(slot));
            state.selected = None;
        }
    }

    fn disabled_remove(&mut self, geometry: &LayoutGeometry) {
        let remove = geometry.toolbar_button(ToolbarButton::Remove);
        self.action_button(REMOVE, remove, "Remove", ButtonKind::Plain, false);
    }

    fn layout_grid(
        &mut self,
        geometry: &LayoutGeometry,
        view: &LayoutView,
        state: &mut LayoutState,
        actions: &mut Vec<LayoutAction>,
    ) {
        let palette = self.theme().palette;
        let grid = geometry.grid;
        let strokes = state.pad.run(self, CANVAS, grid);
        let tile_at = |point: Point| {
            let target = geometry.cell_at(point)?;
            (0..view.slots.len()).find(|index| cell_of(view, geometry.columns, *index) == target)
        };
        for stroke in strokes {
            match stroke {
                Stroke::Tap { at, .. } => match tile_at(at) {
                    Some(slot) => state.selected = Some(slot),
                    None => match (state.selected, geometry.cell_at(at)) {
                        (Some(slot), Some((x, y))) if view.editable => {
                            actions.push(LayoutAction::Place {
                                slot,
                                x,
                                y,
                                columns: geometry.columns,
                            });
                        }
                        _ => state.selected = None,
                    },
                },
                Stroke::Begin { from, at, .. } => {
                    state.grab = tile_at(from).filter(|_| view.editable);
                    if let Some(slot) = state.grab {
                        state.selected = Some(slot);
                        state.ghost = Some(at);
                    }
                }
                Stroke::Update { at, .. } => {
                    if state.grab.is_some() {
                        state.ghost = Some(at);
                    }
                }
                Stroke::End { at, .. } => {
                    if let (Some(slot), Some((x, y))) = (state.grab, geometry.cell_at(at)) {
                        if (x, y) != cell_of(view, geometry.columns, slot) {
                            actions.push(LayoutAction::Place {
                                slot,
                                x,
                                y,
                                columns: geometry.columns,
                            });
                        }
                    }
                    state.release();
                }
                Stroke::Cancel { .. } => state.release(),
                Stroke::Menu { .. } => {}
            }
        }
        let target = state
            .ghost
            .filter(|_| state.grab.is_some())
            .and_then(|at| geometry.cell_at(at));
        for y in 0..geometry.rows {
            for x in 0..geometry.columns {
                let cell = inset(geometry.cell(x, y), 2.0, 2.0);
                outline(self, cell, 1.0, palette.border_subtle.with_alpha(0.45));
            }
        }
        if let Some((x, y)) = target {
            let cell = inset(geometry.cell(x, y), 2.0, 2.0);
            fill(
                self,
                cell,
                RADIUS_PANEL,
                palette.accent_selection.with_alpha(0.18),
            );
            outline(self, cell, 1.5, palette.accent_selection);
        }
        for (index, slot) in view.slots.iter().enumerate() {
            let (x, y) = cell_of(view, geometry.columns, index);
            if x >= geometry.columns || y >= geometry.rows {
                continue;
            }
            let tile = inset(geometry.cell(x, y), 3.0, 3.0);
            self.layout_tile(
                tile,
                slot,
                state.selected == Some(index),
                state.grab == Some(index),
            );
        }
    }

    fn layout_tile(&mut self, tile: Rect, slot: &SlotView, selected: bool, lifted: bool) {
        let palette = self.theme().palette;
        let face = if lifted {
            palette.surface_raised.with_alpha(0.5)
        } else {
            palette.surface_raised
        };
        fill(self, tile, RADIUS_PANEL, face);
        let edge = if selected {
            palette.accent_selection
        } else if slot.available {
            palette.border_subtle
        } else {
            palette.accent_record
        };
        outline(self, tile, if selected { 2.0 } else { 1.0 }, edge);
        let body = inset(tile, SPACE_2, SPACE_1);
        let (title, rest) = split_top(body, TEXT_12.line_height);
        let ink = if slot.available {
            palette.text_primary
        } else {
            palette.text_disabled
        };
        self.push_clip(tile);
        self.label(title, &slot.label, TEXT_12.medium(), ink, Align::Start);
        let note = if slot.available {
            slot.target.as_str()
        } else {
            "target missing"
        };
        self.label(rest, note, TEXT_10, palette.text_muted, Align::Start);
        self.pop_clip();
    }

    fn layout_spares(
        &mut self,
        geometry: &LayoutGeometry,
        view: &LayoutView,
        actions: &mut Vec<LayoutAction>,
    ) {
        let palette = self.theme().palette;
        if view.spare.is_empty() {
            return;
        }
        let (caption, row) = split_top(geometry.spares, TEXT_11.line_height + SPACE_1);
        self.label(
            caption,
            "Not on the panel",
            TEXT_11,
            palette.text_muted,
            Align::Start,
        );
        let mut x = row.x;
        for (index, spare) in view.spare.iter().enumerate() {
            let text = format!("+ {}", spare.label);
            let width = self.text().layout(&text, TEXT_12, None).width() + 2.0 * SPACE_3;
            let cell = Rect::new(x, row.y, width, 26.0);
            x += width + SPACE_2;
            if cell.right() > row.right() {
                break;
            }
            if self
                .action_button(
                    LAYOUT.child(ADD + index as u64),
                    cell,
                    &text,
                    ButtonKind::Plain,
                    true,
                )
                .clicked
            {
                actions.push(LayoutAction::Add(index));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Event, Modifiers, TextSystem};

    fn make_slot(
        key: u64,
        param: u64,
        kind: SurfaceWidgetKind,
        col: u16,
        row: u16,
        w: u16,
        h: u16,
    ) -> SurfaceSlot {
        SurfaceSlot {
            key: SurfaceCellKey(key),
            param: Some(ParamKeyView(param)),
            label: format!("Ctrl {key}"),
            target: format!("Filter / P{param}"),
            available: true,
            kind,
            span: CellSpan::new(col, row, w, h),
            telemetry: SurfaceTelemetry::default(),
        }
    }

    #[test]
    fn multi_span_collision_first_fit_and_resize_clamping() {
        let slots = vec![
            make_slot(
                1,
                10,
                SurfaceWidgetKind::XyPad {
                    y_param: Some(ParamKeyView(11)),
                },
                0,
                0,
                2,
                2,
            ),
            make_slot(2, 20, SurfaceWidgetKind::VerticalFader, 3, 0, 1, 2),
        ];

        assert_eq!(
            surface_collision(&slots, CellSpan::new(1, 1, 1, 1), None, 6, 4),
            SurfacePlacementCheck::Collides(vec![SurfaceCellKey(1)])
        );
        assert_eq!(
            surface_collision(&slots, CellSpan::new(5, 0, 2, 1), None, 6, 4),
            SurfacePlacementCheck::OutOfBounds
        );
        assert_eq!(
            surface_collision(&slots, CellSpan::new(2, 0, 1, 2), None, 6, 4),
            SurfacePlacementCheck::Ok
        );
        assert_eq!(find_first_fit(&slots, (2, 2), 6, 4), Some((4, 0)));
        assert_eq!(find_first_fit(&slots, (1, 1), 6, 4), Some((2, 0)));
        // Clamping resize of slot 1 (at 0,0) toward width 4 stops at width 3 before hitting slot 2 at col 3!
        assert_eq!(
            clamp_resize_span(&slots, SurfaceCellKey(1), (4, 2), 6, 4),
            (3, 2)
        );
    }

    #[test]
    fn expose_tray_drag_to_grid_places_multi_span_widget_and_rejects_collision() {
        let mut ui = Ui::new(TextSystem::bundled());
        let slots = vec![make_slot(
            1,
            10,
            SurfaceWidgetKind::XyPad {
                y_param: Some(ParamKeyView(11)),
            },
            0,
            0,
            2,
            2,
        )];
        let tray = vec![ExposeTrayItem {
            param: ParamKeyView(99),
            label: "Volume".to_owned(),
            target: "Amp / Gain".to_owned(),
            suggested_kind: SurfaceWidgetKind::VerticalFader,
            bipolar: false,
        }];
        let view = SurfaceDesignerView {
            epoch: 2,
            mode: DesignerMode::Edit,
            columns: 6,
            rows: 3,
            editable: true,
            has_panel: true,
            accent: Color::rgb(0x2C, 0x6A, 0x82),
            slots: &slots,
            tray: &tray,
        };
        let mut state = SurfaceDesignerState::default();
        let area = Rect::new(0.0, 0.0, 720.0, 360.0);

        ui.begin_frame(720, 360, 0.0, &[]);
        let first = ui.surface_designer(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(first.tray_rects.len(), 1);

        let tray_pt = first.tray_rects[0].1.center();
        let valid_cell = first.geometry.span_rect(CellSpan::new(3, 0, 1, 1)).center();

        // Drag from Expose tray to open cell (3, 0) -> places 1x2 VerticalFader!
        ui.begin_frame(
            720,
            360,
            0.1,
            &[
                Event::PointerMoved(tray_pt),
                Event::PointerPressed {
                    at: tray_pt,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.surface_designer(area, &view, &mut state);
        ui.end_frame();

        ui.begin_frame(720, 360, 0.2, &[Event::PointerMoved(valid_cell)]);
        let mid = ui.surface_designer(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(mid.drop_preview, Some((CellSpan::new(3, 0, 1, 2), true)));

        ui.begin_frame(720, 360, 0.3, &[Event::PointerReleased { at: valid_cell }]);
        let dropped = ui.surface_designer(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            dropped.actions,
            vec![SurfaceAction::PlaceFromTray {
                param: ParamKeyView(99),
                col: 3,
                row: 0,
                col_span: 1,
                row_span: 2,
                kind: SurfaceWidgetKind::VerticalFader,
                epoch: 2,
            }]
        );

        // Dragging onto occupied XyPad cell (1, 0) previews invalid collision and commits nothing!
        let blocked_cell = first.geometry.span_rect(CellSpan::new(1, 0, 1, 1)).center();
        ui.begin_frame(
            720,
            360,
            0.4,
            &[
                Event::PointerMoved(tray_pt),
                Event::PointerPressed {
                    at: tray_pt,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.surface_designer(area, &view, &mut state);
        ui.end_frame();
        ui.begin_frame(720, 360, 0.5, &[Event::PointerMoved(blocked_cell)]);
        let blocked_mid = ui.surface_designer(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            blocked_mid.drop_preview,
            Some((CellSpan::new(1, 0, 1, 2), false))
        );
        ui.begin_frame(
            720,
            360,
            0.6,
            &[Event::PointerReleased { at: blocked_cell }],
        );
        let blocked_drop = ui.surface_designer(area, &view, &mut state);
        ui.end_frame();
        assert!(blocked_drop.actions.is_empty());
    }

    #[test]
    fn surface_use_mode_drives_controls_via_grip_steps_and_renders_all_widget_kinds() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut stepped = make_slot(5, 50, SurfaceWidgetKind::SteppedSelector, 2, 0, 2, 1);
        stepped.telemetry.steps = vec!["LP".to_owned(), "BP".to_owned(), "HP".to_owned()];
        let slots = vec![
            make_slot(1, 10, SurfaceWidgetKind::Knob, 0, 0, 1, 1),
            make_slot(2, 20, SurfaceWidgetKind::BipolarKnob, 1, 0, 1, 1),
            stepped,
            make_slot(3, 30, SurfaceWidgetKind::Toggle, 4, 0, 1, 1),
            make_slot(4, 40, SurfaceWidgetKind::Meter, 5, 0, 1, 2),
            make_slot(6, 60, SurfaceWidgetKind::VerticalFader, 0, 1, 1, 2),
            make_slot(
                7,
                70,
                SurfaceWidgetKind::XyPad {
                    y_param: Some(ParamKeyView(71)),
                },
                1,
                1,
                2,
                2,
            ),
            make_slot(8, 80, SurfaceWidgetKind::Label, 3, 1, 2, 1),
            make_slot(9, 90, SurfaceWidgetKind::Divider, 3, 2, 2, 1),
        ];
        let view = SurfaceDesignerView {
            epoch: 5,
            mode: DesignerMode::Use,
            columns: 6,
            rows: 3,
            editable: true,
            has_panel: true,
            accent: Color::rgb(0x2C, 0x6A, 0x82),
            slots: &slots,
            tray: &[],
        };
        let mut state = SurfaceDesignerState::default();
        let area = Rect::new(0.0, 0.0, 720.0, 360.0);

        ui.begin_frame(720, 360, 0.0, &[]);
        let first = ui.surface_designer(area, &view, &mut state);
        ui.end_frame();

        // Click Toggle at (4, 0) -> flips 0.5 (>=0.5) to 0.0
        let toggle_pt = first.geometry.span_rect(CellSpan::new(4, 0, 1, 1)).center();
        ui.begin_frame(
            720,
            360,
            0.1,
            &[
                Event::PointerMoved(toggle_pt),
                Event::PointerPressed {
                    at: toggle_pt,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: toggle_pt },
            ],
        );
        let toggled = ui.surface_designer(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            toggled.actions,
            vec![SurfaceAction::Param {
                param: ParamKeyView(30),
                phase: ControlPhase::Instant,
                value: 0.0,
                epoch: 5,
            }]
        );
    }

    #[test]
    fn surface_toolbar_max_u16_span_does_not_overflow() {
        let mut ui = Ui::new(TextSystem::bundled());
        let slot = make_slot(1, 10, SurfaceWidgetKind::Knob, 0, 0, u16::MAX, u16::MAX);
        let slots = vec![slot];
        let view = SurfaceDesignerView {
            epoch: 1,
            mode: DesignerMode::Edit,
            columns: 6,
            rows: 3,
            editable: true,
            has_panel: true,
            accent: Color::rgb(0x2C, 0x6A, 0x82),
            slots: &slots,
            tray: &[],
        };
        let mut state = SurfaceDesignerState {
            selected: Some(SurfaceCellKey(1)),
            ..SurfaceDesignerState::default()
        };
        let area = Rect::new(0.0, 0.0, 720.0, 360.0);
        ui.begin_frame(720, 360, 0.0, &[]);
        let _ = ui.surface_designer(area, &view, &mut state);
        ui.end_frame();
    }
}
