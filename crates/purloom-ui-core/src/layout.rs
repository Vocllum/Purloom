//! Layout: an ergonomic `taffy 0.9` wrapper solving to absolute `purloom_gfx::Rect`s, plus the
//! musical `CanvasViewport` (tick ↔ px, pitch ↔ px, anchored zoom, adaptive grid, snapping).

use std::collections::HashMap;

use purloom_gfx::Rect;
pub use taffy;
use taffy::prelude::{
    AlignItems, AvailableSpace, Dimension, Display, FlexDirection, JustifyContent,
    LengthPercentage, LengthPercentageAuto, NodeId, Position, Size, Style, TaffyTree,
};

/// Opaque handle to a node in a [`LayoutTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeKey(NodeId);

#[derive(Debug)]
pub enum LayoutError {
    Taffy(taffy::TaffyError),
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Taffy(e) => write!(f, "layout failed: {e}"),
        }
    }
}

impl std::error::Error for LayoutError {}

impl From<taffy::TaffyError> for LayoutError {
    fn from(e: taffy::TaffyError) -> Self {
        Self::Taffy(e)
    }
}

/// Flexbox / grid tree. Rebuild or restyle per frame; `compute` resolves absolute rects.
#[derive(Debug, Default)]
pub struct LayoutTree {
    taffy: TaffyTree<()>,
    rects: HashMap<NodeId, Rect>,
}

impl LayoutTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            taffy: TaffyTree::with_capacity(capacity),
            rects: HashMap::with_capacity(capacity),
        }
    }

    pub fn leaf(&mut self, style: Style) -> Result<NodeKey, LayoutError> {
        Ok(NodeKey(self.taffy.new_leaf(style)?))
    }

    pub fn node(&mut self, style: Style, children: &[NodeKey]) -> Result<NodeKey, LayoutError> {
        if children.is_empty() {
            return Ok(NodeKey(self.taffy.new_with_children(style, &[])?));
        }
        if children.len() <= 16 {
            let mut buf = [children[0].0; 16];
            for (dst, src) in buf.iter_mut().zip(children.iter()) {
                *dst = src.0;
            }
            return Ok(NodeKey(
                self.taffy
                    .new_with_children(style, &buf[..children.len()])?,
            ));
        }
        let ids: Vec<NodeId> = children.iter().map(|c| c.0).collect();
        Ok(NodeKey(self.taffy.new_with_children(style, &ids)?))
    }

    pub fn set_style(&mut self, node: NodeKey, style: Style) -> Result<(), LayoutError> {
        Ok(self.taffy.set_style(node.0, style)?)
    }

    pub fn set_children(&mut self, node: NodeKey, children: &[NodeKey]) -> Result<(), LayoutError> {
        if children.is_empty() {
            return Ok(self.taffy.set_children(node.0, &[])?);
        }
        if children.len() <= 16 {
            let mut buf = [children[0].0; 16];
            for (dst, src) in buf.iter_mut().zip(children.iter()) {
                *dst = src.0;
            }
            return Ok(self.taffy.set_children(node.0, &buf[..children.len()])?);
        }
        let ids: Vec<NodeId> = children.iter().map(|c| c.0).collect();
        Ok(self.taffy.set_children(node.0, &ids)?)
    }

    /// Solves the tree rooted at `root` filling `bounds` exactly and caches absolute rects.
    pub fn compute(&mut self, root: NodeKey, bounds: Rect) -> Result<(), LayoutError> {
        let mut style = self.taffy.style(root.0)?.clone();
        style.size = Size {
            width: Dimension::length(bounds.width),
            height: Dimension::length(bounds.height),
        };
        self.taffy.set_style(root.0, style)?;
        self.taffy.compute_layout(
            root.0,
            Size {
                width: AvailableSpace::Definite(bounds.width),
                height: AvailableSpace::Definite(bounds.height),
            },
        )?;
        self.rects.clear();
        self.collect(root.0, bounds.x, bounds.y)?;
        Ok(())
    }

    fn collect(&mut self, node: NodeId, ox: f32, oy: f32) -> Result<(), LayoutError> {
        let l = self.taffy.layout(node)?;
        let rect = Rect::new(
            ox + l.location.x,
            oy + l.location.y,
            l.size.width,
            l.size.height,
        );
        self.rects.insert(node, rect);
        for child in self.taffy.children(node)? {
            self.collect(child, rect.x, rect.y)?;
        }
        Ok(())
    }

    /// Absolute rect of `node` from the last `compute`.
    pub fn rect(&self, node: NodeKey) -> Rect {
        self.rects
            .get(&node.0)
            .copied()
            .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
    }

    pub fn clear(&mut self) {
        self.taffy.clear();
        self.rects.clear();
    }
}

/// Terse style builders so shell code reads like the Figma auto-layout panel.
pub mod sty {
    use super::*;

    pub fn row() -> Style {
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Row,
            align_items: Some(AlignItems::Stretch),
            ..Style::default()
        }
    }

    pub fn column() -> Style {
        Style {
            flex_direction: FlexDirection::Column,
            ..row()
        }
    }

    /// Fixed-size box.
    pub fn fixed(width: f32, height: f32) -> Style {
        Style {
            size: Size {
                width: Dimension::length(width),
                height: Dimension::length(height),
            },
            flex_shrink: 0.0,
            ..Style::default()
        }
    }

    /// Fixed main-axis length, stretch on cross axis.
    pub fn basis(px: f32) -> Style {
        Style {
            flex_basis: Dimension::length(px),
            flex_shrink: 0.0,
            ..Style::default()
        }
    }

    /// Takes remaining space.
    pub fn grow() -> Style {
        Style {
            flex_grow: 1.0,
            flex_basis: Dimension::length(0.0),
            min_size: Size {
                width: Dimension::length(0.0),
                height: Dimension::length(0.0),
            },
            ..Style::default()
        }
    }

    /// Absolutely positioned overlay inside its parent.
    pub fn absolute(x: f32, y: f32, width: f32, height: f32) -> Style {
        Style {
            position: Position::Absolute,
            inset: taffy::Rect {
                left: LengthPercentageAuto::length(x),
                top: LengthPercentageAuto::length(y),
                right: LengthPercentageAuto::auto(),
                bottom: LengthPercentageAuto::auto(),
            },
            ..fixed(width, height)
        }
    }

    pub trait StyleExt: Sized {
        fn gap(self, px: f32) -> Self;
        fn pad(self, px: f32) -> Self;
        fn pad_xy(self, x: f32, y: f32) -> Self;
        fn center(self) -> Self;
        fn justify_between(self) -> Self;
    }

    impl StyleExt for Style {
        fn gap(mut self, px: f32) -> Self {
            self.gap = Size {
                width: LengthPercentage::length(px),
                height: LengthPercentage::length(px),
            };
            self
        }

        fn pad(self, px: f32) -> Self {
            self.pad_xy(px, px)
        }

        fn pad_xy(mut self, x: f32, y: f32) -> Self {
            self.padding = taffy::Rect {
                left: LengthPercentage::length(x),
                right: LengthPercentage::length(x),
                top: LengthPercentage::length(y),
                bottom: LengthPercentage::length(y),
            };
            self
        }

        fn center(mut self) -> Self {
            self.align_items = Some(AlignItems::Center);
            self.justify_content = Some(JustifyContent::Center);
            self
        }

        fn justify_between(mut self) -> Self {
            self.justify_content = Some(JustifyContent::SpaceBetween);
            self
        }
    }
}

/// Ticks per quarter note used across the UI (matches the engine's PPQ).
pub const PPQ: f64 = 960.0;

/// Maps musical time/pitch to pixels for arranger, piano roll, automation and comp lanes.
/// X: `tick = origin_tick + (x - bounds.x) / px_per_tick`. Y (piano roll): pitch 127 at top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasViewport {
    pub bounds: Rect,
    pub origin_tick: f64,
    pub px_per_tick: f64,
    /// Pitch shown at the top edge (fractional when scrolled mid-row).
    pub top_pitch: f32,
    pub px_per_semitone: f32,
    pub min_px_per_tick: f64,
    pub max_px_per_tick: f64,
}

impl CanvasViewport {
    pub fn new(bounds: Rect) -> Self {
        Self {
            bounds,
            origin_tick: 0.0,
            // One bar (4/4) ≈ 180 px, like the Figma arranger.
            px_per_tick: 180.0 / (PPQ * 4.0),
            top_pitch: 86.0,
            px_per_semitone: 37.0,
            min_px_per_tick: 0.5 / PPQ,
            max_px_per_tick: 2000.0 / PPQ,
        }
    }

    pub fn tick_to_x(&self, tick: f64) -> f32 {
        (f64::from(self.bounds.x) + (tick - self.origin_tick) * self.px_per_tick) as f32
    }

    pub fn x_to_tick(&self, x: f32) -> f64 {
        self.origin_tick + f64::from(x - self.bounds.x) / self.px_per_tick
    }

    /// Top edge of the row for integer `pitch`.
    pub fn pitch_to_y(&self, pitch: f32) -> f32 {
        self.bounds.y + (self.top_pitch - pitch) * self.px_per_semitone
    }

    /// Integer pitch whose row contains `y`.
    pub fn y_to_pitch(&self, y: f32) -> i32 {
        (self.top_pitch - (y - self.bounds.y) / self.px_per_semitone).ceil() as i32
    }

    pub fn visible_ticks(&self) -> (f64, f64) {
        (self.origin_tick, self.x_to_tick(self.bounds.right()))
    }

    /// Zooms horizontally keeping the tick under `anchor_x` fixed on screen.
    pub fn zoom_x_around(&mut self, anchor_x: f32, factor: f64) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let anchor_tick = self.x_to_tick(anchor_x);
        self.px_per_tick =
            (self.px_per_tick * factor).clamp(self.min_px_per_tick, self.max_px_per_tick);
        self.origin_tick = anchor_tick - f64::from(anchor_x - self.bounds.x) / self.px_per_tick;
    }

    /// Zooms vertically keeping the pitch under `anchor_y` fixed on screen.
    pub fn zoom_y_around(&mut self, anchor_y: f32, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let anchor_pitch = self.top_pitch - (anchor_y - self.bounds.y) / self.px_per_semitone;
        self.px_per_semitone = (self.px_per_semitone * factor).clamp(6.0, 64.0);
        self.top_pitch = anchor_pitch + (anchor_y - self.bounds.y) / self.px_per_semitone;
    }

    pub fn scroll_px(&mut self, dx: f32, dy: f32) {
        self.origin_tick += f64::from(dx) / self.px_per_tick;
        self.top_pitch = (self.top_pitch - dy / self.px_per_semitone).clamp(0.0, 128.0);
    }

    /// Bitwig-style adaptive grid: the finest power-of-two subdivision of a bar whose lines
    /// are at least `min_px` apart.
    pub fn adaptive_grid_ticks(&self, min_px: f32) -> f64 {
        let mut grid = PPQ * 4.0 * 64.0;
        while grid / 2.0 * self.px_per_tick >= f64::from(min_px) && grid > PPQ / 16.0 {
            grid /= 2.0;
        }
        grid
    }

    /// Snaps `tick` to `grid` only when within `magnet_px` on screen (magnetic snap), so fine
    /// placement between lines stays possible without a modifier.
    pub fn snap_tick(&self, tick: f64, grid: f64, magnet_px: Option<f32>) -> f64 {
        if !(grid.is_finite() && grid > 0.0) {
            return tick;
        }
        let snapped = (tick / grid).round() * grid;
        match magnet_px {
            Some(px) if ((snapped - tick) * self.px_per_tick).abs() > f64::from(px) => tick,
            _ => snapped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sty::{self, StyleExt};
    use super::*;

    #[test]
    fn taffy_solves_three_column_shell() {
        let mut t = LayoutTree::new();
        let left = t.leaf(sty::basis(272.0)).unwrap();
        let center = t.leaf(sty::grow()).unwrap();
        let right = t.leaf(sty::basis(292.0)).unwrap();
        let root = t
            .node(sty::row().gap(8.0).pad(8.0), &[left, center, right])
            .unwrap();
        t.compute(root, Rect::new(0.0, 54.0, 1920.0, 990.0))
            .unwrap();
        assert_eq!(t.rect(left), Rect::new(8.0, 62.0, 272.0, 974.0));
        assert_eq!(t.rect(center).x, 288.0);
        assert_eq!(t.rect(center).width, 1920.0 - 16.0 - 272.0 - 292.0 - 16.0);
        assert_eq!(t.rect(right).right(), 1912.0);
    }

    #[test]
    fn viewport_round_trips_and_zooms_around_anchor() {
        let mut v = CanvasViewport::new(Rect::new(100.0, 0.0, 1000.0, 600.0));
        let tick = v.x_to_tick(640.0);
        assert!((v.tick_to_x(tick) - 640.0).abs() < 1e-3);
        v.zoom_x_around(640.0, 3.0);
        assert!((v.tick_to_x(tick) - 640.0).abs() < 1e-3);
        let p = v.y_to_pitch(v.pitch_to_y(60.0) + 1.0);
        assert_eq!(p, 60);
        v.zoom_y_around(300.0, 1.5);
        let grid = v.adaptive_grid_ticks(12.0);
        assert!(grid * v.px_per_tick >= 12.0);
        let snapped = v.snap_tick(PPQ * 1.02, PPQ, Some(8.0));
        assert_eq!(snapped, PPQ);
    }

    #[test]
    fn layout_tree_clear_reuses_and_handles_many_children() {
        let mut t = LayoutTree::with_capacity(32);
        let bounds = Rect::new(0.0, 0.0, 1280.0, 720.0);
        let mut first_rects = Vec::new();
        for pass in 0..3 {
            t.clear();
            let mut kids = Vec::with_capacity(20);
            for _ in 0..20 {
                kids.push(t.leaf(sty::fixed(40.0, 20.0)).unwrap());
            }
            let root = t.node(sty::row().gap(4.0), &kids).unwrap();
            t.compute(root, bounds).unwrap();
            let pass_rects: Vec<Rect> = kids.iter().map(|&k| t.rect(k)).collect();
            if pass == 0 {
                first_rects = pass_rects;
            } else {
                assert_eq!(pass_rects, first_rects);
            }
        }
    }
}
