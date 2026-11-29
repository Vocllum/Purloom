use purloom_gfx::{Point, Rect};

use super::graph::{NodeKind, NodeView, NODE_WIDTH, PAD, PAN_LIMIT};

pub const POSITION_LIMIT: f32 = 1_048_576.0;
pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 2.0;
pub const CAMERA_PAN_LIMIT: f32 = POSITION_LIMIT * MAX_ZOOM + PAN_LIMIT;
pub const ZOOM_STEP_FACTOR: f32 = 1.12;
pub const NODE_SNAP_PX: f32 = 8.0;

/// Semantic level of detail derived from `GraphCamera::zoom`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphLod {
    /// `zoom >= 0.50`: full nodes, port labels, badges, wire depth pills.
    Full,
    /// `0.35 <= zoom < 0.50`: hide port labels to preserve readability.
    Compact,
    /// `zoom < 0.35`: collapse nodes to compact title chips.
    ChipOnly,
}

/// Cursor-anchored 2D camera for modular graph pan & zoom (`zoom in [0.25, 2.0]`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphCamera {
    pub pan: Point,
    pub zoom: f32,
}

impl Default for GraphCamera {
    fn default() -> Self {
        Self {
            pan: Point::new(0.0, 0.0),
            zoom: 1.0,
        }
    }
}

impl GraphCamera {
    pub fn clamped_zoom(zoom: f32) -> f32 {
        if !zoom.is_finite() || zoom <= 0.0 {
            1.0
        } else {
            zoom.clamp(MIN_ZOOM, MAX_ZOOM)
        }
    }

    pub fn clamp_pan(pan: Point) -> Point {
        Point::new(
            if pan.x.is_finite() {
                pan.x.clamp(-CAMERA_PAN_LIMIT, CAMERA_PAN_LIMIT)
            } else {
                0.0
            },
            if pan.y.is_finite() {
                pan.y.clamp(-CAMERA_PAN_LIMIT, CAMERA_PAN_LIMIT)
            } else {
                0.0
            },
        )
    }

    pub fn new(pan: Point, zoom: f32) -> Self {
        Self {
            pan: Self::clamp_pan(pan),
            zoom: Self::clamped_zoom(zoom),
        }
    }

    pub fn origin(self, canvas: Rect) -> Point {
        Point::new(canvas.x + PAD + self.pan.x, canvas.y + PAD + self.pan.y)
    }

    pub fn world_to_screen(self, canvas: Rect, world: Point) -> Point {
        let z = Self::clamped_zoom(self.zoom);
        let origin = self.origin(canvas);
        Point::new(origin.x + world.x * z, origin.y + world.y * z)
    }

    pub fn screen_to_world(self, canvas: Rect, screen: Point) -> Point {
        let z = Self::clamped_zoom(self.zoom);
        let origin = self.origin(canvas);
        Point::new((screen.x - origin.x) / z, (screen.y - origin.y) / z)
    }

    pub fn world_rect_to_screen(self, canvas: Rect, world: Rect) -> Rect {
        let z = Self::clamped_zoom(self.zoom);
        let tl = self.world_to_screen(canvas, Point::new(world.x, world.y));
        Rect::new(tl.x, tl.y, world.width * z, world.height * z)
    }

    pub fn screen_rect_to_world(self, canvas: Rect, screen: Rect) -> Rect {
        let z = Self::clamped_zoom(self.zoom);
        let tl = self.screen_to_world(canvas, Point::new(screen.x, screen.y));
        Rect::new(tl.x, tl.y, screen.width / z, screen.height / z)
    }

    /// Smoothly zooms around `anchor_screen`, keeping the world point under the cursor fixed.
    pub fn zoom_at(&mut self, canvas: Rect, anchor_screen: Point, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let anchor = if anchor_screen.x.is_finite() && anchor_screen.y.is_finite() {
            anchor_screen
        } else {
            canvas.center()
        };
        let world_anchor = self.screen_to_world(canvas, anchor);
        let next_zoom = Self::clamped_zoom(Self::clamped_zoom(self.zoom) * factor);
        self.zoom = next_zoom;
        self.pan = Self::clamp_pan(Point::new(
            anchor.x - canvas.x - PAD - world_anchor.x * next_zoom,
            anchor.y - canvas.y - PAD - world_anchor.y * next_zoom,
        ));
    }

    /// Applies wheel zoom notches (`+dy` zooms in, `-dy` zooms out) anchored at `anchor_screen`.
    pub fn zoom_wheel(&mut self, canvas: Rect, anchor_screen: Point, wheel_lines: f32) {
        if !wheel_lines.is_finite() || wheel_lines == 0.0 {
            return;
        }
        let factor = ZOOM_STEP_FACTOR.powf(wheel_lines.clamp(-12.0, 12.0));
        self.zoom_at(canvas, anchor_screen, factor);
    }

    pub fn semantic_lod(self) -> GraphLod {
        let z = Self::clamped_zoom(self.zoom);
        if z < 0.35 {
            GraphLod::ChipOnly
        } else if z < 0.50 {
            GraphLod::Compact
        } else {
            GraphLod::Full
        }
    }

    /// Frames `world_bounds` inside `canvas` (used by `F` frame-selection / fit graph).
    pub fn frame_world_bounds(&mut self, canvas: Rect, world_bounds: Rect) {
        if canvas.width <= 2.0 * PAD || canvas.height <= 2.0 * PAD {
            return;
        }
        if world_bounds.width <= 0.0 || world_bounds.height <= 0.0 {
            return;
        }
        let avail_w = (canvas.width - 2.0 * PAD).max(1.0);
        let avail_h = (canvas.height - 2.0 * PAD).max(1.0);
        let fit_z =
            Self::clamped_zoom((avail_w / world_bounds.width).min(avail_h / world_bounds.height));
        self.zoom = fit_z;
        let scaled_w = world_bounds.width * fit_z;
        let scaled_h = world_bounds.height * fit_z;
        let extra_x = (avail_w - scaled_w) * 0.5;
        let extra_y = (avail_h - scaled_h) * 0.5;
        self.pan = Self::clamp_pan(Point::new(
            extra_x - world_bounds.x * fit_z,
            extra_y - world_bounds.y * fit_z,
        ));
    }
}

pub fn sanitize_position(at: Point) -> Option<Point> {
    (at.x.is_finite() && at.y.is_finite()).then(|| {
        Point::new(
            at.x.clamp(-POSITION_LIMIT, POSITION_LIMIT),
            at.y.clamp(-POSITION_LIMIT, POSITION_LIMIT),
        )
    })
}

pub fn snap_world_point(point: Point, snap: bool) -> Point {
    let clamped = Point::new(
        if point.x.is_finite() {
            point.x.clamp(-POSITION_LIMIT, POSITION_LIMIT)
        } else {
            0.0
        },
        if point.y.is_finite() {
            point.y.clamp(-POSITION_LIMIT, POSITION_LIMIT)
        } else {
            0.0
        },
    );
    if !snap {
        return clamped;
    }
    Point::new(
        (clamped.x / NODE_SNAP_PX).round() * NODE_SNAP_PX,
        (clamped.y / NODE_SNAP_PX).round() * NODE_SNAP_PX,
    )
}

/// Screen-space marquee rectangle for multi-node selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarqueeRect {
    pub from: Point,
    pub to: Point,
}

impl MarqueeRect {
    pub fn new(from: Point, to: Point) -> Self {
        Self { from, to }
    }

    pub fn normalized(self) -> Rect {
        let min_x = self.from.x.min(self.to.x);
        let min_y = self.from.y.min(self.to.y);
        let max_x = self.from.x.max(self.to.x);
        let max_y = self.from.y.max(self.to.y);
        Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }

    pub fn intersects(self, rect: Rect) -> bool {
        let m = self.normalized();
        let hit = m.intersect(rect);
        hit.width > 0.0 && hit.height > 0.0
    }

    pub fn hit_keys<K: Copy>(self, rects: &[(K, Rect)]) -> Vec<K> {
        rects
            .iter()
            .filter(|(_, rect)| self.intersects(*rect))
            .map(|(key, _)| *key)
            .collect()
    }
}

/// Single node participating in a multi-node drag transaction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MultiCarryEntry {
    pub key: u64,
    pub index: usize,
    pub stored: Option<Point>,
    pub start: Point,
}

/// Zoom-aware, snap-capable multi-node drag reducer preserving relative node spacing.
#[derive(Clone, Debug, PartialEq)]
pub struct MultiCarry {
    entries: Vec<MultiCarryEntry>,
    primary_index: usize,
    press_world: Point,
    current_screen: Point,
    snap: bool,
}

impl MultiCarry {
    pub fn new(
        entries: Vec<MultiCarryEntry>,
        primary_key: u64,
        press_world: Point,
        press_screen: Point,
        snap: bool,
    ) -> Self {
        let primary_index = entries
            .iter()
            .position(|entry| entry.key == primary_key)
            .unwrap_or(0);
        Self {
            entries,
            primary_index,
            press_world,
            current_screen: press_screen,
            snap,
        }
    }

    pub fn update(&mut self, screen: Point, snap: bool) {
        if screen.x.is_finite() && screen.y.is_finite() {
            self.current_screen = screen;
        }
        self.snap = snap;
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[allow(dead_code)]
    pub fn entries(&self) -> &[MultiCarryEntry] {
        &self.entries
    }

    #[allow(dead_code)]
    pub fn contains_key(&self, key: u64) -> bool {
        self.entries.iter().any(|entry| entry.key == key)
    }

    /// Computes updated world positions for every carried node.
    /// Snapping snaps the primary node's destination and applies the same delta to all peers
    /// so relative spacing stays exact.
    pub fn targets(
        &self,
        canvas: Rect,
        camera: GraphCamera,
    ) -> Vec<(u64, usize, Option<Point>, Point)> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        let cur_world = camera.screen_to_world(canvas, self.current_screen);
        let raw_dx = cur_world.x - self.press_world.x;
        let raw_dy = cur_world.y - self.press_world.y;
        let primary = self.entries[self.primary_index.min(self.entries.len() - 1)];
        let primary_raw = Point::new(primary.start.x + raw_dx, primary.start.y + raw_dy);
        let primary_dest = snap_world_point(primary_raw, self.snap);
        let applied_dx = primary_dest.x - primary.start.x;
        let applied_dy = primary_dest.y - primary.start.y;

        self.entries
            .iter()
            .map(|entry| {
                let target = Point::new(
                    (entry.start.x + applied_dx).clamp(-POSITION_LIMIT, POSITION_LIMIT),
                    (entry.start.y + applied_dy).clamp(-POSITION_LIMIT, POSITION_LIMIT),
                );
                (entry.key, entry.index, entry.stored, target)
            })
            .collect()
    }
}

pub(super) fn movable(node: &NodeView) -> bool {
    matches!(node.kind, NodeKind::Module | NodeKind::Suite)
}

pub(super) fn stored(node: &NodeView) -> Option<Point> {
    let at = node.position.filter(|_| movable(node))?;
    sanitize_position(at)
}

pub(super) fn pan_range(nodes: &[NodeView]) -> (Point, Point) {
    let mut low = Point::new(-PAN_LIMIT, -PAN_LIMIT);
    let mut high = Point::new(0.0, 0.0);
    for at in nodes.iter().filter_map(stored) {
        low = Point::new(low.x.min(-at.x), low.y.min(-at.y));
        high = Point::new(high.x.max(-at.x), high.y.max(-at.y));
    }
    (low, high)
}

pub(super) fn limit_pan(pan: Point, (low, high): (Point, Point)) -> Point {
    Point::new(pan.x.min(high.x).max(low.x), pan.y.min(high.y).max(low.y))
}

pub(super) fn room(canvas: Rect, pan: Point, height: f32) -> (Point, Point) {
    let low = Point::new(-pan.x, -pan.y);
    let high = Point::new(
        (canvas.width - 2.0 * PAD - NODE_WIDTH - pan.x).max(low.x),
        (canvas.height - 2.0 * PAD - height - pan.y).max(low.y),
    );
    (low, high)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Carry {
    pub(super) node: usize,
    pub(super) stored: Option<Point>,
    pub(super) start: Point,
    press: Point,
    pan: Point,
    at: Point,
}

impl Carry {
    pub(super) fn new(
        node: usize,
        view: &NodeView,
        start: Point,
        press: Point,
        pan: Point,
    ) -> Self {
        Self {
            node,
            stored: stored(view),
            start,
            press,
            pan,
            at: press,
        }
    }

    pub(super) fn to(self, at: Point) -> Self {
        Self { at, ..self }
    }

    pub(super) fn holds(&self, nodes: &[NodeView]) -> bool {
        nodes
            .get(self.node)
            .is_some_and(|node| movable(node) && stored(node) == self.stored)
    }

    pub(super) fn target(&self, pan: Point, (low, high): (Point, Point)) -> Point {
        let fit = |raw: f32, start: f32, low: f32, high: f32| {
            raw.min(high.max(start)).max(low.min(start))
        };
        let dx = self.at.x - self.press.x - (pan.x - self.pan.x);
        let dy = self.at.y - self.press.y - (pan.y - self.pan.y);
        Point::new(
            fit(self.start.x + dx, self.start.x, low.x, high.x),
            fit(self.start.y + dy, self.start.y, low.y, high.y),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: Rect = Rect::new(20.0, 10.0, 800.0, 400.0);

    #[test]
    fn camera_world_screen_roundtrip_and_cursor_anchored_zoom() {
        let mut cam = GraphCamera::new(Point::new(-40.0, 15.0), 1.0);
        let anchor = Point::new(340.0, 210.0);
        let world_before = cam.screen_to_world(CANVAS, anchor);
        let screen_roundtrip = cam.world_to_screen(CANVAS, world_before);
        assert!((screen_roundtrip.x - anchor.x).abs() < 1e-4);
        assert!((screen_roundtrip.y - anchor.y).abs() < 1e-4);

        // Zoom in 1.5x anchored at cursor -> world point under cursor stays invariant!
        cam.zoom_at(CANVAS, anchor, 1.5);
        assert!((cam.zoom - 1.5).abs() < 1e-6);
        let screen_after = cam.world_to_screen(CANVAS, world_before);
        assert!(
            (screen_after.x - anchor.x).abs() < 1e-3 && (screen_after.y - anchor.y).abs() < 1e-3,
            "world point drifted from cursor: before={anchor:?}, after={screen_after:?}"
        );

        // Zoom clamping & semantic LOD thresholds
        cam.zoom_at(CANVAS, anchor, 100.0);
        assert_eq!(cam.zoom, MAX_ZOOM);
        assert_eq!(cam.semantic_lod(), GraphLod::Full);

        cam.zoom_at(CANVAS, anchor, 0.22);
        assert_eq!(cam.semantic_lod(), GraphLod::Compact);

        cam.zoom_at(CANVAS, anchor, 0.01);
        assert_eq!(cam.zoom, MIN_ZOOM);
        assert_eq!(cam.semantic_lod(), GraphLod::ChipOnly);
    }

    #[test]
    fn marquee_select_and_multi_node_drag_preserve_relative_offsets_under_zoom() {
        let rects = vec![
            (1_u64, Rect::new(100.0, 100.0, 150.0, 64.0)),
            (2_u64, Rect::new(300.0, 120.0, 150.0, 64.0)),
            (3_u64, Rect::new(600.0, 300.0, 150.0, 64.0)),
        ];
        // Reverse-dragged marquee (bottom-right to top-left)
        let marquee = MarqueeRect::new(Point::new(350.0, 160.0), Point::new(90.0, 90.0));
        assert_eq!(marquee.hit_keys(&rects), vec![1, 2]);

        // Multi-node drag at 0.5x zoom with 8px grid snap
        let cam = GraphCamera::new(Point::new(0.0, 0.0), 0.5);
        let press_screen = cam.world_to_screen(CANVAS, Point::new(120.0, 80.0));
        let mut carry = MultiCarry::new(
            vec![
                MultiCarryEntry {
                    key: 1,
                    index: 1,
                    stored: Some(Point::new(100.0, 60.0)),
                    start: Point::new(100.0, 60.0),
                },
                MultiCarryEntry {
                    key: 2,
                    index: 2,
                    stored: None,
                    start: Point::new(300.0, 140.0),
                },
            ],
            1,
            cam.screen_to_world(CANVAS, press_screen),
            press_screen,
            true,
        );
        // Moving +20 screen px at 0.5x zoom = +40 world px
        carry.update(
            Point::new(press_screen.x + 20.0, press_screen.y + 10.0),
            true,
        );
        let targets = carry.targets(CANVAS, cam);
        assert_eq!(targets.len(), 2);
        // Primary: 100 + 40 = 140 -> snaps to 144 (multiple of 8); y: 60 + 20 = 80 (multiple of 8)
        assert_eq!(targets[0].3, Point::new(144.0, 80.0));
        // Secondary preserves exact relative offset (+200, +80)
        assert_eq!(targets[1].3, Point::new(344.0, 160.0));

        // Shift bypasses snapping (exact world delta +40, +20)
        carry.update(
            Point::new(press_screen.x + 20.0, press_screen.y + 10.0),
            false,
        );
        let unsnapped = carry.targets(CANVAS, cam);
        assert_eq!(unsnapped[0].3, Point::new(140.0, 80.0));
        assert_eq!(unsnapped[1].3, Point::new(340.0, 160.0));
    }
}
