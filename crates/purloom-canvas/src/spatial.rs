use std::collections::HashMap;
use std::hash::Hash;

use purloom_core::Tick;

use crate::stroke::{NoteEvent, Stroke, StrokeId};
use crate::viewport::{CanvasPoint, CanvasRect, CanvasSize, CanvasViewport};

const LEAF_CAPACITY: usize = 8;
const MIN_REBUILD_PENDING: usize = 64;

/// Stable host-assigned identifier for an item placed on a DAW canvas (clip, note, node, marker).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CanvasItemId(pub u64);

/// World-space bounding entry stored in `SpatialIndex`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialEntry<T = CanvasItemId> {
    pub id: T,
    pub bounds: CanvasRect,
    pub z_order: i32,
}

impl<T> SpatialEntry<T> {
    pub const fn new(id: T, bounds: CanvasRect, z_order: i32) -> Self {
        Self {
            id,
            bounds,
            z_order,
        }
    }
}

/// Selection semantics for marquee queries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarqueeMode {
    /// Any item whose bounds intersect the marquee rectangle.
    #[default]
    Intersecting,
    /// Only items completely enclosed by the marquee rectangle.
    FullyContained,
}

/// Traversal telemetry returned by spatial queries for performance diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueryStats {
    pub visited_nodes: usize,
    pub tested_entries: usize,
    pub hits: usize,
}

#[derive(Clone, Copy, Debug)]
struct IndexedEntry<T> {
    entry: SpatialEntry<T>,
    seq: u64,
    alive: bool,
}

#[derive(Clone, Copy, Debug)]
enum BvhNodeKind {
    Leaf { start: usize, len: usize },
    Internal { left: usize, right: usize },
}

#[derive(Clone, Copy, Debug)]
struct BvhNode {
    bounds: CanvasRect,
    kind: BvhNodeKind,
}

#[derive(Clone, Copy, Debug)]
enum SlotRef {
    Bvh(usize),
    Pending(usize),
}

/// Cache-friendly flat 2D BVH spatial index with incremental dynamic staging for large DAW
/// canvases (1,000–50,000+ clips, MIDI notes, automation nodes, modular graph nodes, or strokes).
///
/// Guarantees exact results identical to brute-force scans with zero false negatives, deterministic
/// painter's-order hit-testing (`z_order` descending, then insertion order descending), and
/// strictly bounded `O(log N)` tree depth even when all items share identical coordinates.
#[derive(Clone, Debug)]
pub struct SpatialIndex<T = CanvasItemId>
where
    T: Copy + Eq + Hash,
{
    items: Vec<IndexedEntry<T>>,
    nodes: Vec<BvhNode>,
    pending: Vec<IndexedEntry<T>>,
    slots: HashMap<T, SlotRef>,
    next_seq: u64,
    live_count: usize,
    tombstones: usize,
}

impl<T> Default for SpatialIndex<T>
where
    T: Copy + Eq + Hash,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SpatialIndex<T>
where
    T: Copy + Eq + Hash,
{
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            nodes: Vec::new(),
            pending: Vec::new(),
            slots: HashMap::new(),
            next_seq: 0,
            live_count: 0,
            tombstones: 0,
        }
    }

    /// Bulk-builds a tightly packed BVH from an iterator of entries (skipping empty/non-finite
    /// bounds; later duplicates of the same `id` replace earlier ones).
    pub fn build(entries: impl IntoIterator<Item = SpatialEntry<T>>) -> Self {
        let mut index = Self::new();
        let mut dedup: HashMap<T, usize> = HashMap::new();
        for raw in entries {
            if raw.bounds.is_empty() {
                continue;
            }
            let sanitized = SpatialEntry::new(raw.id, raw.bounds.sanitized(), raw.z_order);
            let seq = index.alloc_seq();
            if let Some(&slot) = dedup.get(&sanitized.id) {
                index.items[slot] = IndexedEntry {
                    entry: sanitized,
                    seq,
                    alive: true,
                };
            } else {
                let slot = index.items.len();
                dedup.insert(sanitized.id, slot);
                index.items.push(IndexedEntry {
                    entry: sanitized,
                    seq,
                    alive: true,
                });
            }
        }
        index.live_count = index.items.len();
        index.rebuild();
        index
    }

    pub fn len(&self) -> usize {
        self.live_count
    }

    pub fn is_empty(&self) -> bool {
        self.live_count == 0
    }

    pub fn bvh_node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn pending_count(&self) -> usize {
        self.pending.iter().filter(|e| e.alive).count()
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.nodes.clear();
        self.pending.clear();
        self.slots.clear();
        self.live_count = 0;
        self.tombstones = 0;
    }

    pub fn get(&self, id: T) -> Option<&SpatialEntry<T>> {
        match *self.slots.get(&id)? {
            SlotRef::Bvh(idx) => self.items.get(idx).filter(|e| e.alive).map(|e| &e.entry),
            SlotRef::Pending(idx) => self.pending.get(idx).filter(|e| e.alive).map(|e| &e.entry),
        }
    }

    /// Inserts or replaces an item by `entry.id`. Returns `false` if `entry.bounds` is empty or
    /// non-finite (in which case any existing item with the same `id` is removed).
    pub fn insert(&mut self, entry: SpatialEntry<T>) -> bool {
        if entry.bounds.is_empty() {
            self.remove(entry.id);
            return false;
        }
        let sanitized = SpatialEntry::new(entry.id, entry.bounds.sanitized(), entry.z_order);
        let seq = self.alloc_seq();
        if let Some(existing) = self.slots.get(&sanitized.id).copied() {
            match existing {
                SlotRef::Bvh(idx) => {
                    if self.items[idx].alive {
                        self.items[idx].alive = false;
                        self.tombstones += 1;
                    }
                    let slot = self.pending.len();
                    self.pending.push(IndexedEntry {
                        entry: sanitized,
                        seq,
                        alive: true,
                    });
                    self.slots.insert(sanitized.id, SlotRef::Pending(slot));
                }
                SlotRef::Pending(idx) => {
                    self.pending[idx] = IndexedEntry {
                        entry: sanitized,
                        seq,
                        alive: true,
                    };
                }
            }
        } else {
            let slot = self.pending.len();
            self.pending.push(IndexedEntry {
                entry: sanitized,
                seq,
                alive: true,
            });
            self.slots.insert(sanitized.id, SlotRef::Pending(slot));
            self.live_count += 1;
        }
        self.maybe_auto_rebuild();
        true
    }

    pub fn remove(&mut self, id: T) -> bool {
        let Some(slot) = self.slots.remove(&id) else {
            return false;
        };
        let removed = match slot {
            SlotRef::Bvh(idx) => {
                if self.items[idx].alive {
                    self.items[idx].alive = false;
                    self.tombstones += 1;
                    true
                } else {
                    false
                }
            }
            SlotRef::Pending(idx) => {
                if self.pending[idx].alive {
                    self.pending[idx].alive = false;
                    self.tombstones += 1;
                    true
                } else {
                    false
                }
            }
        };
        if removed {
            self.live_count = self.live_count.saturating_sub(1);
            self.maybe_auto_rebuild();
        }
        removed
    }

    /// Rebuilds the packed BVH from all live items, flushing tombstones and pending edits.
    pub fn rebuild(&mut self) {
        let mut live = Vec::with_capacity(self.live_count);
        for item in self.items.drain(..) {
            if item.alive {
                live.push(item);
            }
        }
        for item in self.pending.drain(..) {
            if item.alive {
                live.push(item);
            }
        }
        self.items = live;
        self.nodes.clear();
        self.slots.clear();
        self.tombstones = 0;
        self.live_count = self.items.len();

        if !self.items.is_empty() {
            self.nodes
                .reserve((self.items.len() / LEAF_CAPACITY + 1) * 2);
            let len = self.items.len();
            build_bvh_recursive(&mut self.items, &mut self.nodes, 0, len);
            for (idx, item) in self.items.iter().enumerate() {
                self.slots.insert(item.entry.id, SlotRef::Bvh(idx));
            }
        }
    }

    /// Bounding box enclosing all live entries, or `None` when empty.
    pub fn total_bounds(&self) -> Option<CanvasRect> {
        let mut acc = self
            .nodes
            .first()
            .filter(|_| self.tombstones == 0)
            .map(|n| n.bounds)
            .unwrap_or(CanvasRect::ZERO);
        if self.tombstones > 0 {
            for item in &self.items {
                if item.alive {
                    acc = acc.union(item.entry.bounds);
                }
            }
        }
        for item in &self.pending {
            if item.alive {
                acc = acc.union(item.entry.bounds);
            }
        }
        (!acc.is_empty()).then_some(acc)
    }

    /// Appends every item intersecting `query` into `out` and returns traversal statistics.
    pub fn query_rect(&self, query: CanvasRect, out: &mut Vec<SpatialEntry<T>>) -> QueryStats {
        let mut stats = QueryStats::default();
        if query.is_empty() || self.live_count == 0 {
            return stats;
        }
        let query = query.sanitized();
        if !self.nodes.is_empty() {
            let mut stack = Vec::with_capacity(32);
            stack.push(0_usize);
            while let Some(node_idx) = stack.pop() {
                stats.visited_nodes += 1;
                let node = &self.nodes[node_idx];
                if !node.bounds.intersects(query) {
                    continue;
                }
                match node.kind {
                    BvhNodeKind::Leaf { start, len } => {
                        for item in &self.items[start..start + len] {
                            if !item.alive {
                                continue;
                            }
                            stats.tested_entries += 1;
                            if item.entry.bounds.intersects(query) {
                                out.push(item.entry);
                                stats.hits += 1;
                            }
                        }
                    }
                    BvhNodeKind::Internal { left, right } => {
                        stack.push(right);
                        stack.push(left);
                    }
                }
            }
        }
        for item in &self.pending {
            if !item.alive {
                continue;
            }
            stats.tested_entries += 1;
            if item.entry.bounds.intersects(query) {
                out.push(item.entry);
                stats.hits += 1;
            }
        }
        stats
    }

    /// Culls items visible within `viewport`, optionally inflated by `overscan_px` logical pixels.
    pub fn cull_visible(
        &self,
        viewport: &CanvasViewport,
        overscan_px: f64,
        out: &mut Vec<SpatialEntry<T>>,
    ) -> QueryStats {
        if viewport.is_empty() || self.live_count == 0 {
            return QueryStats::default();
        }
        let pad = if overscan_px.is_finite() && overscan_px > 0.0 {
            overscan_px
        } else {
            0.0
        };
        let screen = viewport.screen_bounds().inflate(pad);
        let world = viewport.screen_rect_to_world(screen);
        self.query_rect(world, out)
    }

    /// Marquee selection query in world coordinates.
    pub fn query_marquee(
        &self,
        marquee: CanvasRect,
        mode: MarqueeMode,
        out: &mut Vec<SpatialEntry<T>>,
    ) -> QueryStats {
        match mode {
            MarqueeMode::Intersecting => self.query_rect(marquee, out),
            MarqueeMode::FullyContained => {
                let mut stats = QueryStats::default();
                if marquee.is_empty() || self.live_count == 0 {
                    return stats;
                }
                let marquee = marquee.sanitized();
                if !self.nodes.is_empty() {
                    let mut stack = Vec::with_capacity(32);
                    stack.push(0_usize);
                    while let Some(node_idx) = stack.pop() {
                        stats.visited_nodes += 1;
                        let node = &self.nodes[node_idx];
                        if !node.bounds.intersects(marquee) {
                            continue;
                        }
                        match node.kind {
                            BvhNodeKind::Leaf { start, len } => {
                                for item in &self.items[start..start + len] {
                                    if !item.alive {
                                        continue;
                                    }
                                    stats.tested_entries += 1;
                                    if marquee.contains_rect(item.entry.bounds) {
                                        out.push(item.entry);
                                        stats.hits += 1;
                                    }
                                }
                            }
                            BvhNodeKind::Internal { left, right } => {
                                stack.push(right);
                                stack.push(left);
                            }
                        }
                    }
                }
                for item in &self.pending {
                    if !item.alive {
                        continue;
                    }
                    stats.tested_entries += 1;
                    if marquee.contains_rect(item.entry.bounds) {
                        out.push(item.entry);
                        stats.hits += 1;
                    }
                }
                stats
            }
        }
    }

    /// Marquee selection query from two logical screen-space corner points.
    pub fn query_marquee_screen(
        &self,
        viewport: &CanvasViewport,
        screen_a: CanvasPoint,
        screen_b: CanvasPoint,
        mode: MarqueeMode,
        out: &mut Vec<SpatialEntry<T>>,
    ) -> QueryStats {
        if viewport.is_empty() || !screen_a.is_finite() || !screen_b.is_finite() {
            return QueryStats::default();
        }
        let world_a = viewport.screen_to_world(screen_a);
        let world_b = viewport.screen_to_world(screen_b);
        let marquee = CanvasRect::from_points(world_a, world_b);
        self.query_marquee(marquee, mode, out)
    }

    /// Returns the front-most item hitting `world_point` within optional world-space `slop`.
    ///
    /// Front-most order is highest `z_order`, breaking ties by most recent insertion order.
    pub fn hit_test_point(
        &self,
        world_point: CanvasPoint,
        slop_world: CanvasSize,
    ) -> Option<SpatialEntry<T>> {
        if !world_point.is_finite() || self.live_count == 0 {
            return None;
        }
        let sx = if slop_world.width.is_finite() && slop_world.width > 0.0 {
            slop_world.width
        } else {
            0.0
        };
        let sy = if slop_world.height.is_finite() && slop_world.height > 0.0 {
            slop_world.height
        } else {
            0.0
        };
        let mut best: Option<(i32, u64, SpatialEntry<T>)> = None;
        let consider = |item: &IndexedEntry<T>, best: &mut Option<(i32, u64, SpatialEntry<T>)>| {
            if !item.alive {
                return;
            }
            if entry_hits_point(item.entry.bounds, world_point, sx, sy) {
                let rank = (item.entry.z_order, item.seq);
                if best.as_ref().is_none_or(|b| rank > (b.0, b.1)) {
                    *best = Some((item.entry.z_order, item.seq, item.entry));
                }
            }
        };
        if !self.nodes.is_empty() {
            let mut stack = Vec::with_capacity(32);
            stack.push(0_usize);
            while let Some(node_idx) = stack.pop() {
                let node = &self.nodes[node_idx];
                if !node_bounds_may_hit_point(node.bounds, world_point, sx, sy) {
                    continue;
                }
                match node.kind {
                    BvhNodeKind::Leaf { start, len } => {
                        for item in &self.items[start..start + len] {
                            consider(item, &mut best);
                        }
                    }
                    BvhNodeKind::Internal { left, right } => {
                        stack.push(right);
                        stack.push(left);
                    }
                }
            }
        }
        for item in &self.pending {
            consider(item, &mut best);
        }
        best.map(|(_, _, entry)| entry)
    }

    /// Returns all items hitting `world_point` within optional world-space `slop`, sorted front-to-back.
    pub fn hit_test_all_point(
        &self,
        world_point: CanvasPoint,
        slop_world: CanvasSize,
    ) -> Vec<SpatialEntry<T>> {
        if !world_point.is_finite() || self.live_count == 0 {
            return Vec::new();
        }
        let sx = if slop_world.width.is_finite() && slop_world.width > 0.0 {
            slop_world.width
        } else {
            0.0
        };
        let sy = if slop_world.height.is_finite() && slop_world.height > 0.0 {
            slop_world.height
        } else {
            0.0
        };
        let mut matches: Vec<(i32, u64, SpatialEntry<T>)> = Vec::new();
        if !self.nodes.is_empty() {
            let mut stack = Vec::with_capacity(32);
            stack.push(0_usize);
            while let Some(node_idx) = stack.pop() {
                let node = &self.nodes[node_idx];
                if !node_bounds_may_hit_point(node.bounds, world_point, sx, sy) {
                    continue;
                }
                match node.kind {
                    BvhNodeKind::Leaf { start, len } => {
                        for item in &self.items[start..start + len] {
                            if item.alive
                                && entry_hits_point(item.entry.bounds, world_point, sx, sy)
                            {
                                matches.push((item.entry.z_order, item.seq, item.entry));
                            }
                        }
                    }
                    BvhNodeKind::Internal { left, right } => {
                        stack.push(right);
                        stack.push(left);
                    }
                }
            }
        }
        for item in &self.pending {
            if item.alive && entry_hits_point(item.entry.bounds, world_point, sx, sy) {
                matches.push((item.entry.z_order, item.seq, item.entry));
            }
        }
        matches.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
        matches.into_iter().map(|(_, _, entry)| entry).collect()
    }

    /// Screen-space front-most hit test converting `slop_px` into world units via `viewport`.
    pub fn hit_test_screen(
        &self,
        viewport: &CanvasViewport,
        screen_point: CanvasPoint,
        slop_px: f64,
    ) -> Option<SpatialEntry<T>> {
        if viewport.is_empty() || !screen_point.is_finite() {
            return None;
        }
        let world_point = viewport.screen_to_world(screen_point);
        let slop = screen_slop_to_world(viewport, slop_px);
        self.hit_test_point(world_point, slop)
    }

    /// Screen-space hit test returning all overlapping hits ordered front-to-back.
    pub fn hit_test_all_screen(
        &self,
        viewport: &CanvasViewport,
        screen_point: CanvasPoint,
        slop_px: f64,
    ) -> Vec<SpatialEntry<T>> {
        if viewport.is_empty() || !screen_point.is_finite() {
            return Vec::new();
        }
        let world_point = viewport.screen_to_world(screen_point);
        let slop = screen_slop_to_world(viewport, slop_px);
        self.hit_test_all_point(world_point, slop)
    }

    /// Branch-and-bound nearest-neighbor query in world space within `max_distance` (`>= 0`).
    ///
    /// Returns `(entry, distance)`. Items containing `world_point` have distance `0.0` and break
    /// ties in front-most painter's order.
    pub fn nearest(
        &self,
        world_point: CanvasPoint,
        max_distance: f64,
    ) -> Option<(SpatialEntry<T>, f64)> {
        if !world_point.is_finite()
            || !max_distance.is_finite()
            || max_distance < 0.0
            || self.live_count == 0
        {
            return None;
        }
        let mut best_dist_sq = max_distance * max_distance;
        let mut best: Option<(f64, i32, u64, SpatialEntry<T>)> = None;

        let consider =
            |item: &IndexedEntry<T>,
             best_dist_sq: &mut f64,
             best: &mut Option<(f64, i32, u64, SpatialEntry<T>)>| {
                if !item.alive {
                    return;
                }
                let d2 = item.entry.bounds.distance_sq_to_point(world_point);
                if d2 > *best_dist_sq {
                    return;
                }
                let better = match best {
                    None => true,
                    Some((prev_d2, prev_z, prev_seq, _)) => {
                        d2 < *prev_d2
                            || (d2 == *prev_d2
                                && (item.entry.z_order, item.seq) > (*prev_z, *prev_seq))
                    }
                };
                if better {
                    *best_dist_sq = d2;
                    *best = Some((d2, item.entry.z_order, item.seq, item.entry));
                }
            };

        if !self.nodes.is_empty() {
            let mut stack = Vec::with_capacity(32);
            let root_d2 = self.nodes[0].bounds.distance_sq_to_point(world_point);
            if root_d2 <= best_dist_sq {
                stack.push((0_usize, root_d2));
            }
            while let Some((node_idx, node_d2)) = stack.pop() {
                if node_d2 > best_dist_sq {
                    continue;
                }
                match self.nodes[node_idx].kind {
                    BvhNodeKind::Leaf { start, len } => {
                        for item in &self.items[start..start + len] {
                            consider(item, &mut best_dist_sq, &mut best);
                        }
                    }
                    BvhNodeKind::Internal { left, right } => {
                        let ld2 = self.nodes[left].bounds.distance_sq_to_point(world_point);
                        let rd2 = self.nodes[right].bounds.distance_sq_to_point(world_point);
                        // Push farther child first so nearer child is explored first and tightens bound.
                        if ld2 <= rd2 {
                            if rd2 <= best_dist_sq {
                                stack.push((right, rd2));
                            }
                            if ld2 <= best_dist_sq {
                                stack.push((left, ld2));
                            }
                        } else {
                            if ld2 <= best_dist_sq {
                                stack.push((left, ld2));
                            }
                            if rd2 <= best_dist_sq {
                                stack.push((right, rd2));
                            }
                        }
                    }
                }
            }
        }
        for item in &self.pending {
            consider(item, &mut best_dist_sq, &mut best);
        }
        best.map(|(d2, _, _, entry)| (entry, d2.sqrt()))
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        seq
    }

    fn maybe_auto_rebuild(&mut self) {
        let dirty = self.pending.len().saturating_add(self.tombstones);
        let threshold = MIN_REBUILD_PENDING.max(self.live_count / 8);
        if dirty >= threshold {
            self.rebuild();
        }
    }
}

impl SpatialIndex<CanvasItemId> {
    /// Builds a 2D spatial index from musical `NoteEvent`s where `X = tick` and `Y = MIDI pitch`.
    pub fn from_note_events(notes: &[NoteEvent]) -> Self {
        Self::build(notes.iter().enumerate().map(|(idx, note)| {
            let width = note.length.0.max(1) as f64;
            SpatialEntry::new(
                CanvasItemId(idx as u64),
                CanvasRect::new(note.start.0 as f64, f64::from(note.pitch), width, 1.0),
                0,
            )
        }))
    }
}

impl SpatialIndex<StrokeId> {
    /// Builds a 2D spatial index from `Stroke`s where `X = tick` and `Y = pitch`.
    pub fn from_strokes(strokes: &[Stroke]) -> Self {
        Self::build(strokes.iter().enumerate().map(|(idx, stroke)| {
            let (start, end) = stroke.tick_span();
            let (low_pitch, high_pitch) = stroke.pitch_range();
            let width = (end.0.saturating_sub(start.0)).max(1) as f64;
            let pitch_span = f64::from(high_pitch - low_pitch);
            let (y, height) = if pitch_span < 1.0 {
                (f64::from(low_pitch) - 0.5, 1.0)
            } else {
                (f64::from(low_pitch), pitch_span)
            };
            SpatialEntry::new(
                stroke.id(),
                CanvasRect::new(start.0 as f64, y, width, height),
                idx as i32,
            )
        }))
    }
}

fn build_bvh_recursive<T>(
    items: &mut [IndexedEntry<T>],
    nodes: &mut Vec<BvhNode>,
    start: usize,
    len: usize,
) -> usize {
    let slice = &mut items[start..start + len];
    let mut bounds = CanvasRect::ZERO;
    let mut min_cx = f64::INFINITY;
    let mut max_cx = f64::NEG_INFINITY;
    let mut min_cy = f64::INFINITY;
    let mut max_cy = f64::NEG_INFINITY;

    for item in slice.iter() {
        bounds = bounds.union(item.entry.bounds);
        let c = item.entry.bounds.center();
        min_cx = min_cx.min(c.x);
        max_cx = max_cx.max(c.x);
        min_cy = min_cy.min(c.y);
        max_cy = max_cy.max(c.y);
    }

    let node_idx = nodes.len();
    nodes.push(BvhNode {
        bounds,
        kind: BvhNodeKind::Leaf { start, len },
    });

    if len <= LEAF_CAPACITY {
        return node_idx;
    }

    let split_x = (max_cx - min_cx) >= (max_cy - min_cy);
    let mid = len / 2;
    slice.select_nth_unstable_by(mid, |a, b| {
        let ca = a.entry.bounds.center();
        let cb = b.entry.bounds.center();
        let primary = if split_x {
            ca.x.total_cmp(&cb.x)
        } else {
            ca.y.total_cmp(&cb.y)
        };
        primary.then_with(|| a.seq.cmp(&b.seq))
    });

    let left = build_bvh_recursive(items, nodes, start, mid);
    let right = build_bvh_recursive(items, nodes, start + mid, len - mid);
    nodes[node_idx].kind = BvhNodeKind::Internal { left, right };
    node_idx
}

fn node_bounds_may_hit_point(bounds: CanvasRect, pt: CanvasPoint, sx: f64, sy: f64) -> bool {
    !bounds.is_empty()
        && pt.x >= bounds.x - sx
        && pt.x <= bounds.right() + sx
        && pt.y >= bounds.y - sy
        && pt.y <= bounds.bottom() + sy
}

fn entry_hits_point(bounds: CanvasRect, pt: CanvasPoint, sx: f64, sy: f64) -> bool {
    if sx <= 0.0 && sy <= 0.0 {
        bounds.contains(pt)
    } else {
        bounds.inflate_xy(sx, sy).contains(pt)
    }
}

fn screen_slop_to_world(viewport: &CanvasViewport, slop_px: f64) -> CanvasSize {
    if !slop_px.is_finite() || slop_px <= 0.0 {
        CanvasSize::ZERO
    } else {
        CanvasSize::new(slop_px / viewport.zoom_x(), slop_px / viewport.zoom_y())
    }
}

/// Half-open 1D musical tick interval `[start, end)` stored in `IntervalIndex`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntervalEntry<T = CanvasItemId> {
    pub id: T,
    pub start: Tick,
    pub end: Tick,
}

impl<T> IntervalEntry<T> {
    pub const fn new(id: T, start: Tick, end: Tick) -> Self {
        Self { id, start, end }
    }

    pub const fn is_empty(&self) -> bool {
        self.end.0 <= self.start.0
    }
}

/// Segment-tree-augmented sorted 1D timeline interval index guaranteeing `O(log N + k log N)`
/// exact range culling even when song-length clips coexist with thousands of short notes.
#[derive(Clone, Debug)]
pub struct IntervalIndex<T = CanvasItemId> {
    entries: Vec<IntervalEntry<T>>,
    seg_max_end: Vec<i64>,
    leaf_base: usize,
}

impl<T> Default for IntervalIndex<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> IntervalIndex<T> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            seg_max_end: Vec::new(),
            leaf_base: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<T: Copy> IntervalIndex<T> {
    pub fn build(entries: impl IntoIterator<Item = IntervalEntry<T>>) -> Self {
        let mut sorted: Vec<IntervalEntry<T>> = entries
            .into_iter()
            .filter(|entry| !entry.is_empty())
            .collect();
        if sorted.is_empty() {
            return Self::new();
        }
        sorted.sort_by_key(|entry| (entry.start, entry.end));
        let leaf_base = sorted.len().next_power_of_two();
        let mut seg_max_end = vec![i64::MIN; leaf_base * 2];
        for (i, entry) in sorted.iter().enumerate() {
            seg_max_end[leaf_base + i] = entry.end.0;
        }
        for i in (1..leaf_base).rev() {
            seg_max_end[i] = seg_max_end[i * 2].max(seg_max_end[i * 2 + 1]);
        }
        Self {
            entries: sorted,
            seg_max_end,
            leaf_base,
        }
    }

    /// Appends every entry overlapping half-open `[start, end)` (`entry.start < end && entry.end > start`)
    /// into `out`, returning the number of tree nodes visited.
    pub fn query_range(&self, start: Tick, end: Tick, out: &mut Vec<IntervalEntry<T>>) -> usize {
        if self.entries.is_empty() || end <= start {
            return 0;
        }
        let limit = self.entries.partition_point(|entry| entry.start < end);
        if limit == 0 {
            return 0;
        }
        let mut visited = 0;
        self.query_node(1, 0, self.leaf_base, limit, start.0, out, &mut visited);
        visited
    }

    /// Appends every entry active at exact `tick` (`entry.start <= tick && tick < entry.end`).
    pub fn query_at(&self, tick: Tick, out: &mut Vec<IntervalEntry<T>>) -> usize {
        let Some(end) = tick.0.checked_add(1) else {
            return 0;
        };
        self.query_range(tick, Tick(end), out)
    }

    #[allow(clippy::too_many_arguments)]
    fn query_node(
        &self,
        node: usize,
        node_lo: usize,
        node_hi: usize,
        limit: usize,
        q_start: i64,
        out: &mut Vec<IntervalEntry<T>>,
        visited: &mut usize,
    ) {
        *visited += 1;
        if node_lo >= limit || self.seg_max_end[node] <= q_start {
            return;
        }
        if node >= self.leaf_base {
            let idx = node - self.leaf_base;
            if idx < limit {
                let entry = self.entries[idx];
                if entry.end.0 > q_start {
                    out.push(entry);
                }
            }
            return;
        }
        let mid = node_lo + (node_hi - node_lo) / 2;
        self.query_node(node * 2, node_lo, mid, limit, q_start, out, visited);
        if mid < limit {
            self.query_node(node * 2 + 1, mid, node_hi, limit, q_start, out, visited);
        }
    }
}

impl IntervalIndex<CanvasItemId> {
    /// Builds a 1D timeline interval index from `NoteEvent`s.
    pub fn from_note_events(notes: &[NoteEvent]) -> Self {
        Self::build(notes.iter().enumerate().map(|(idx, note)| {
            IntervalEntry::new(CanvasItemId(idx as u64), note.start, note.end())
        }))
    }
}
