use purloom_gfx::{Point, Rect};

use super::graph::{NodeKind, NodeView, NODE_WIDTH, PAD, PAN_LIMIT};

const POSITION_LIMIT: f32 = 1_048_576.0;

pub(super) fn movable(node: &NodeView) -> bool {
    matches!(node.kind, NodeKind::Module | NodeKind::Suite)
}

pub(super) fn stored(node: &NodeView) -> Option<Point> {
    let at = node.position.filter(|_| movable(node))?;
    (at.x.is_finite() && at.y.is_finite()).then(|| {
        Point::new(
            at.x.clamp(-POSITION_LIMIT, POSITION_LIMIT),
            at.y.clamp(-POSITION_LIMIT, POSITION_LIMIT),
        )
    })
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
