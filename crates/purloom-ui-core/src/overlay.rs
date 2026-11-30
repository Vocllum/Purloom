//! Unified overlay z-stack: docks, floating Peeks, popovers, modals, tooltips, toasts.
//! One stack owns Esc dismissal, click-outside, modal floors and anchored placement.

use purloom_gfx::{Point, Rect};

/// Z layers, bottom to top. Ordering is the paint and hit order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ZLayer {
    #[default]
    Base,
    Dock,
    FloatPeek,
    Popover,
    Modal,
    Tooltip,
    Toast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OverlayId(pub u64);

/// Side of the anchor a popover prefers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Side {
    #[default]
    Below,
    Above,
    Right,
    Left,
}

impl Side {
    const fn opposite(self) -> Self {
        match self {
            Self::Below => Self::Above,
            Self::Above => Self::Below,
            Self::Right => Self::Left,
            Self::Left => Self::Right,
        }
    }
}

/// Result of anchored placement. `origin` is where enter/exit motion should scale from
/// (the trigger), so the card visibly grows out of what was clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub rect: Rect,
    pub side: Side,
    pub origin: Point,
}

/// Places a `size` card next to `anchor`, flipping when the preferred side overflows and
/// clamping inside `viewport` minus `margin`.
pub fn place_popover(
    anchor: Rect,
    size: (f32, f32),
    viewport: Rect,
    preferred: Side,
    gap: f32,
    margin: f32,
) -> Placement {
    let (w, h) = size;
    let inner = Rect::new(
        viewport.x + margin,
        viewport.y + margin,
        (viewport.width - margin * 2.0).max(0.0),
        (viewport.height - margin * 2.0).max(0.0),
    );
    let at = |side: Side| -> Rect {
        match side {
            Side::Below => Rect::new(anchor.x, anchor.bottom() + gap, w, h),
            Side::Above => Rect::new(anchor.x, anchor.y - gap - h, w, h),
            Side::Right => Rect::new(anchor.right() + gap, anchor.y, w, h),
            Side::Left => Rect::new(anchor.x - gap - w, anchor.y, w, h),
        }
    };
    let fits = |r: Rect| match preferred {
        Side::Below | Side::Above => r.y >= inner.y && r.bottom() <= inner.bottom(),
        Side::Right | Side::Left => r.x >= inner.x && r.right() <= inner.right(),
    };
    let first = at(preferred);
    let (side, raw) = if fits(first) {
        (preferred, first)
    } else {
        let flipped = at(preferred.opposite());
        if fits(flipped) {
            (preferred.opposite(), flipped)
        } else {
            (preferred, first)
        }
    };
    let clamp = |v: f32, lo: f32, hi: f32| if hi < lo { lo } else { v.clamp(lo, hi) };
    let rect = Rect::new(
        clamp(raw.x, inner.x, inner.right() - w),
        clamp(raw.y, inner.y, inner.bottom() - h),
        w,
        h,
    );
    let origin = match side {
        Side::Below => Point::new(anchor.center().x, rect.y),
        Side::Above => Point::new(anchor.center().x, rect.bottom()),
        Side::Right => Point::new(rect.x, anchor.center().y),
        Side::Left => Point::new(rect.right(), anchor.center().y),
    };
    Placement { rect, side, origin }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Dismiss {
    pub on_escape: bool,
    pub on_click_outside: bool,
}

impl Dismiss {
    pub const TRANSIENT: Self = Self {
        on_escape: true,
        on_click_outside: true,
    };
    pub const ESC_ONLY: Self = Self {
        on_escape: true,
        on_click_outside: false,
    };
    pub const PINNED: Self = Self {
        on_escape: false,
        on_click_outside: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayEntry {
    pub id: OverlayId,
    pub layer: ZLayer,
    pub rect: Rect,
    /// Trigger rect; clicks on it do not count as "outside" (so the toggle can close it).
    pub anchor: Option<Rect>,
    pub dismiss: Dismiss,
}

impl OverlayEntry {
    pub fn new(id: OverlayId, layer: ZLayer, rect: Rect) -> Self {
        let dismiss = match layer {
            ZLayer::Base | ZLayer::Dock | ZLayer::Toast | ZLayer::Tooltip => Dismiss::PINNED,
            ZLayer::FloatPeek | ZLayer::Popover => Dismiss::TRANSIENT,
            ZLayer::Modal => Dismiss::ESC_ONLY,
        };
        Self {
            id,
            layer,
            rect,
            anchor: None,
            dismiss,
        }
    }

    pub fn anchored(mut self, anchor: Rect) -> Self {
        self.anchor = Some(anchor);
        self
    }

    pub fn dismiss(mut self, dismiss: Dismiss) -> Self {
        self.dismiss = dismiss;
        self
    }
}

/// Open overlays in z order (layer, then open order).
#[derive(Clone, Debug, Default)]
pub struct OverlayStack {
    entries: Vec<OverlayEntry>,
}

impl OverlayStack {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens or replaces (same id) an overlay, raising it to the top of its layer.
    pub fn open(&mut self, entry: OverlayEntry) {
        self.entries.retain(|e| e.id != entry.id);
        let pos = self
            .entries
            .iter()
            .rposition(|e| e.layer <= entry.layer)
            .map_or(0, |i| i + 1);
        self.entries.insert(pos, entry);
    }

    pub fn close(&mut self, id: OverlayId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        before != self.entries.len()
    }

    pub fn is_open(&self, id: OverlayId) -> bool {
        self.entries.iter().any(|e| e.id == id)
    }

    pub fn update_rect(&mut self, id: OverlayId, rect: Rect) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.rect = rect;
        }
    }

    /// Bottom-to-top paint order.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &OverlayEntry> {
        self.entries.iter()
    }

    pub fn top(&self) -> Option<&OverlayEntry> {
        self.entries.last()
    }

    /// Highest open modal; everything below it is inert (feed to `HitStack::set_floor`).
    pub fn modal_floor(&self) -> Option<ZLayer> {
        self.entries
            .iter()
            .any(|e| e.layer == ZLayer::Modal)
            .then_some(ZLayer::Modal)
    }

    /// Returns `true` if any active entry occupies `layer`.
    pub fn has_layer(&self, layer: ZLayer) -> bool {
        self.entries.iter().any(|e| e.layer == layer)
    }

    /// Returns `true` if a floating glass overlay (`FloatPeek` or above) is active below `layer`.
    /// Used so popovers and modals opened over a translucent Peek render opaque.
    pub fn has_glass_below(&self, layer: ZLayer) -> bool {
        self.entries
            .iter()
            .any(|e| e.layer >= ZLayer::FloatPeek && e.layer < layer)
    }

    /// Geometric check: returns `true` if `rect` overlaps any active glass entry below `layer`
    /// (or an earlier entry on the same `layer` other than `id`).
    pub fn intersects_glass_below(&self, id: OverlayId, layer: ZLayer, rect: Rect) -> bool {
        if rect.is_empty() {
            return false;
        }
        let my_pos = self.entries.iter().position(|e| e.id == id);
        self.entries.iter().enumerate().any(|(idx, e)| {
            e.id != id
                && e.layer >= ZLayer::FloatPeek
                && (e.layer < layer || (e.layer == layer && my_pos.is_none_or(|p| idx < p)))
                && !e.rect.intersect(rect).is_empty()
        })
    }

    /// Esc closes only the topmost Esc-dismissable overlay (one layer per press).
    pub fn escape(&mut self) -> Option<OverlayId> {
        let idx = self.entries.iter().rposition(|e| e.dismiss.on_escape)?;
        Some(self.entries.remove(idx).id)
    }

    /// Topmost overlay containing `p`.
    pub fn hit(&self, p: Point) -> Option<&OverlayEntry> {
        self.entries.iter().rev().find(|e| e.rect.contains(p))
    }

    /// Pointer-down at `p`: closes transient overlays above the hit one that do not contain
    /// `p` or their anchor. A modal stops the sweep (clicks never fall through it).
    pub fn click_outside(&mut self, p: Point) -> Vec<OverlayId> {
        let mut closed = Vec::new();
        let mut i = self.entries.len();
        while i > 0 {
            i -= 1;
            let e = self.entries[i];
            if e.rect.contains(p)
                || e.anchor.is_some_and(|a| a.contains(p))
                || e.layer == ZLayer::Modal
            {
                break;
            }
            if e.dismiss.on_click_outside {
                closed.push(self.entries.remove(i).id);
            }
        }
        closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_pops_topmost_dismissable_only() {
        let mut s = OverlayStack::new();
        let r = Rect::new(0.0, 0.0, 10.0, 10.0);
        s.open(OverlayEntry::new(OverlayId(1), ZLayer::FloatPeek, r));
        s.open(OverlayEntry::new(OverlayId(2), ZLayer::Popover, r));
        s.open(OverlayEntry::new(OverlayId(3), ZLayer::Toast, r));
        s.open(OverlayEntry::new(OverlayId(4), ZLayer::FloatPeek, r).dismiss(Dismiss::PINNED));
        assert_eq!(s.top().unwrap().id, OverlayId(3));
        assert_eq!(s.escape(), Some(OverlayId(2)));
        assert_eq!(s.escape(), Some(OverlayId(1)));
        assert_eq!(s.escape(), None, "pinned peek and toast survive Esc");
        assert!(s.is_open(OverlayId(4)) && s.is_open(OverlayId(3)));
    }

    #[test]
    fn click_outside_respects_anchor_and_modal() {
        let mut s = OverlayStack::new();
        let anchor = Rect::new(100.0, 10.0, 40.0, 20.0);
        s.open(
            OverlayEntry::new(
                OverlayId(1),
                ZLayer::Popover,
                Rect::new(100.0, 34.0, 200.0, 100.0),
            )
            .anchored(anchor),
        );
        assert!(s.click_outside(Point::new(110.0, 15.0)).is_empty());
        assert_eq!(
            s.click_outside(Point::new(900.0, 900.0)),
            vec![OverlayId(1)]
        );
        s.open(OverlayEntry::new(
            OverlayId(2),
            ZLayer::Modal,
            Rect::new(500.0, 300.0, 400.0, 300.0),
        ));
        assert!(s.click_outside(Point::new(5.0, 5.0)).is_empty());
        assert_eq!(s.modal_floor(), Some(ZLayer::Modal));
    }

    #[test]
    fn popover_flips_and_stays_in_viewport() {
        let vp = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let anchor = Rect::new(1800.0, 1040.0, 60.0, 24.0);
        let p = place_popover(anchor, (320.0, 240.0), vp, Side::Below, 6.0, 8.0);
        assert_eq!(p.side, Side::Above);
        assert!(p.rect.right() <= 1912.0 && p.rect.bottom() <= 1040.0 - 6.0 + 0.01);
        assert!(p.rect.x >= 8.0 && p.rect.y >= 8.0);
    }

    #[test]
    fn glass_stacking_queries_detect_layers_and_overlap() {
        let mut s = OverlayStack::new();
        let peek_r = Rect::new(400.0, 200.0, 320.0, 220.0);
        s.open(OverlayEntry::new(OverlayId(1), ZLayer::FloatPeek, peek_r));
        assert!(s.has_layer(ZLayer::FloatPeek));
        assert!(!s.has_layer(ZLayer::Popover));
        assert!(s.has_glass_below(ZLayer::Popover));
        assert!(!s.has_glass_below(ZLayer::FloatPeek));
        assert!(!s.intersects_glass_below(
            OverlayId(2),
            ZLayer::Popover,
            Rect::new(10.0, 10.0, 120.0, 100.0),
        ));
        assert!(s.intersects_glass_below(
            OverlayId(2),
            ZLayer::Popover,
            Rect::new(500.0, 250.0, 120.0, 100.0),
        ));
        // Second Peek on same layer overlapping earlier Peek sees glass below; earlier Peek does not.
        s.open(OverlayEntry::new(
            OverlayId(3),
            ZLayer::FloatPeek,
            Rect::new(500.0, 250.0, 120.0, 100.0),
        ));
        assert!(!s.intersects_glass_below(OverlayId(1), ZLayer::FloatPeek, peek_r));
        assert!(s.intersects_glass_below(
            OverlayId(3),
            ZLayer::FloatPeek,
            Rect::new(500.0, 250.0, 120.0, 100.0),
        ));
    }
}
