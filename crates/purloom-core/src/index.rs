use std::cmp::Ordering;

use crate::{Clip, ClipId};

const NIL: u32 = u32::MAX;
const DEPTH_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) clip: Clip,
    pub(crate) end: i64,
}

impl Placed {
    pub(crate) fn key(&self) -> (i64, u64) {
        (self.clip.start.0, self.clip.id.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Work {
    pub(crate) steps: u64,
    pub(crate) rotations: u64,
}

#[derive(Clone, Debug)]
struct Node {
    placed: Placed,
    max_end: i64,
    left: u32,
    right: u32,
    height: u8,
}

#[derive(Clone, Debug)]
pub(crate) struct TrackIndex {
    nodes: Vec<Node>,
    root: u32,
    free: u32,
    len: usize,
}

impl Default for TrackIndex {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            root: NIL,
            free: NIL,
            len: 0,
        }
    }
}

fn slot(position: usize) -> u32 {
    u32::try_from(position)
        .ok()
        .filter(|slot| *slot != NIL)
        .expect("a track index holds fewer than 2^32 - 1 entries")
}

impl TrackIndex {
    pub(crate) fn from_sorted(entries: Vec<Placed>) -> Self {
        let len = entries.len();
        let nodes = entries
            .into_iter()
            .map(|placed| Node {
                placed,
                max_end: placed.end,
                left: NIL,
                right: NIL,
                height: 1,
            })
            .collect();
        let mut index = Self {
            nodes,
            root: NIL,
            free: NIL,
            len,
        };
        index.root = index.link(0, len);
        index
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn height(&self) -> usize {
        usize::from(self.height_of(self.root))
    }

    pub(crate) fn entries(&self) -> Entries<'_> {
        let mut entries = Entries {
            index: self,
            stack: Vec::new(),
        };
        entries.descend(self.root);
        entries
    }

    pub(crate) fn clips(&self) -> impl Iterator<Item = &Clip> {
        self.entries().map(|placed| &placed.clip)
    }

    pub(crate) fn get(&self, start: i64, id: ClipId) -> Option<&Placed> {
        let key = (start, id.0);
        let mut at = self.root;
        while at != NIL {
            let node = self.node(at);
            match key.cmp(&node.placed.key()) {
                Ordering::Less => at = node.left,
                Ordering::Greater => at = node.right,
                Ordering::Equal => return Some(&node.placed),
            }
        }
        None
    }

    pub(crate) fn end_of(&self, clip: &Clip) -> Option<i64> {
        self.get(clip.start.0, clip.id).map(|placed| placed.end)
    }

    pub(crate) fn insert(&mut self, placed: Placed) -> (Option<Placed>, Work) {
        let mut work = Work::default();
        let mut replaced = None;
        self.root = self.insert_at(self.root, placed, &mut replaced, &mut work);
        (replaced, work)
    }

    pub(crate) fn remove(&mut self, start: i64, id: ClipId) -> (Option<Placed>, Work) {
        let mut work = Work::default();
        let mut removed = None;
        self.root = self.remove_at(self.root, (start, id.0), &mut removed, &mut work);
        (removed, work)
    }

    pub(crate) fn visible(&self, t0: i64, t1: i64) -> (Vec<&Clip>, Work) {
        let mut found = Vec::new();
        let mut work = Work::default();
        if t0 < t1 {
            self.collect(self.root, t0, t1, &mut found, &mut work);
        }
        (found, work)
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        let mut seen = vec![false; self.nodes.len()];
        let mut reached = 0;
        self.verify(self.root, None, None, 1, &mut seen, &mut reached)?;
        if reached != self.len {
            return Err(format!(
                "length {} but {reached} entries are reachable",
                self.len
            ));
        }
        if (self.root == NIL) != (self.len == 0) {
            return Err(format!("root {} with length {}", self.root, self.len));
        }
        let mut freed = 0;
        let mut at = self.free;
        while at != NIL {
            let position = at as usize;
            if position >= self.nodes.len() || seen[position] {
                return Err(format!(
                    "free list visits slot {at} twice or outside the arena"
                ));
            }
            seen[position] = true;
            freed += 1;
            at = self.nodes[position].left;
        }
        if reached + freed != self.nodes.len() {
            return Err(format!(
                "arena of {} slots holds {reached} entries and {freed} free slots",
                self.nodes.len()
            ));
        }
        Ok(())
    }

    fn node(&self, at: u32) -> &Node {
        &self.nodes[at as usize]
    }

    fn node_mut(&mut self, at: u32) -> &mut Node {
        &mut self.nodes[at as usize]
    }

    fn height_of(&self, at: u32) -> u8 {
        if at == NIL {
            0
        } else {
            self.node(at).height
        }
    }

    fn max_end_of(&self, at: u32) -> i64 {
        if at == NIL {
            i64::MIN
        } else {
            self.node(at).max_end
        }
    }

    fn lean(&self, at: u32) -> i16 {
        let node = self.node(at);
        i16::from(self.height_of(node.left)) - i16::from(self.height_of(node.right))
    }

    fn refresh(&mut self, at: u32) {
        let (left, right) = (self.node(at).left, self.node(at).right);
        let height = 1 + self.height_of(left).max(self.height_of(right));
        let max_end = self
            .node(at)
            .placed
            .end
            .max(self.max_end_of(left))
            .max(self.max_end_of(right));
        let node = self.node_mut(at);
        node.height = height;
        node.max_end = max_end;
    }

    fn link(&mut self, low: usize, high: usize) -> u32 {
        if low == high {
            return NIL;
        }
        let middle = low + (high - low) / 2;
        let left = self.link(low, middle);
        let right = self.link(middle + 1, high);
        let at = slot(middle);
        let node = self.node_mut(at);
        node.left = left;
        node.right = right;
        self.refresh(at);
        at
    }

    fn allocate(&mut self, placed: Placed) -> u32 {
        self.len += 1;
        let node = Node {
            placed,
            max_end: placed.end,
            left: NIL,
            right: NIL,
            height: 1,
        };
        if self.free == NIL {
            let at = slot(self.nodes.len());
            self.nodes.push(node);
            at
        } else {
            let at = self.free;
            self.free = self.node(at).left;
            *self.node_mut(at) = node;
            at
        }
    }

    fn release(&mut self, at: u32) {
        self.len -= 1;
        let free = self.free;
        let node = self.node_mut(at);
        node.left = free;
        node.right = NIL;
        node.height = 0;
        self.free = at;
    }

    fn rotate_right(&mut self, at: u32, work: &mut Work) -> u32 {
        work.rotations += 1;
        let pivot = self.node(at).left;
        let inner = self.node(pivot).right;
        self.node_mut(at).left = inner;
        self.node_mut(pivot).right = at;
        self.refresh(at);
        self.refresh(pivot);
        pivot
    }

    fn rotate_left(&mut self, at: u32, work: &mut Work) -> u32 {
        work.rotations += 1;
        let pivot = self.node(at).right;
        let inner = self.node(pivot).left;
        self.node_mut(at).right = inner;
        self.node_mut(pivot).left = at;
        self.refresh(at);
        self.refresh(pivot);
        pivot
    }

    fn rebalance(&mut self, at: u32, work: &mut Work) -> u32 {
        self.refresh(at);
        let lean = self.lean(at);
        if lean > 1 {
            let left = self.node(at).left;
            if self.lean(left) < 0 {
                let rotated = self.rotate_left(left, work);
                self.node_mut(at).left = rotated;
            }
            self.rotate_right(at, work)
        } else if lean < -1 {
            let right = self.node(at).right;
            if self.lean(right) > 0 {
                let rotated = self.rotate_right(right, work);
                self.node_mut(at).right = rotated;
            }
            self.rotate_left(at, work)
        } else {
            at
        }
    }

    fn insert_at(
        &mut self,
        at: u32,
        placed: Placed,
        replaced: &mut Option<Placed>,
        work: &mut Work,
    ) -> u32 {
        if at == NIL {
            return self.allocate(placed);
        }
        work.steps += 1;
        match placed.key().cmp(&self.node(at).placed.key()) {
            Ordering::Less => {
                let child = self.insert_at(self.node(at).left, placed, replaced, work);
                self.node_mut(at).left = child;
            }
            Ordering::Greater => {
                let child = self.insert_at(self.node(at).right, placed, replaced, work);
                self.node_mut(at).right = child;
            }
            Ordering::Equal => {
                *replaced = Some(std::mem::replace(&mut self.node_mut(at).placed, placed));
            }
        }
        self.rebalance(at, work)
    }

    fn remove_at(
        &mut self,
        at: u32,
        key: (i64, u64),
        removed: &mut Option<Placed>,
        work: &mut Work,
    ) -> u32 {
        if at == NIL {
            return NIL;
        }
        work.steps += 1;
        match key.cmp(&self.node(at).placed.key()) {
            Ordering::Less => {
                let child = self.remove_at(self.node(at).left, key, removed, work);
                self.node_mut(at).left = child;
            }
            Ordering::Greater => {
                let child = self.remove_at(self.node(at).right, key, removed, work);
                self.node_mut(at).right = child;
            }
            Ordering::Equal => {
                *removed = Some(self.node(at).placed);
                let (left, right) = (self.node(at).left, self.node(at).right);
                if left == NIL || right == NIL {
                    self.release(at);
                    return if left == NIL { right } else { left };
                }
                let mut successor = None;
                let right = self.remove_first(right, &mut successor, work);
                let node = self.node_mut(at);
                node.right = right;
                node.placed = successor.expect("a non-empty subtree has a first entry");
            }
        }
        self.rebalance(at, work)
    }

    fn remove_first(&mut self, at: u32, first: &mut Option<Placed>, work: &mut Work) -> u32 {
        work.steps += 1;
        let left = self.node(at).left;
        if left == NIL {
            *first = Some(self.node(at).placed);
            let right = self.node(at).right;
            self.release(at);
            return right;
        }
        let child = self.remove_first(left, first, work);
        self.node_mut(at).left = child;
        self.rebalance(at, work)
    }

    fn collect<'a>(
        &'a self,
        at: u32,
        t0: i64,
        t1: i64,
        found: &mut Vec<&'a Clip>,
        work: &mut Work,
    ) {
        if at == NIL {
            return;
        }
        work.steps += 1;
        let node = self.node(at);
        if node.max_end <= t0 {
            return;
        }
        self.collect(node.left, t0, t1, found, work);
        if node.placed.clip.start.0 >= t1 {
            return;
        }
        if node.placed.end > t0 {
            found.push(&node.placed.clip);
        }
        self.collect(node.right, t0, t1, found, work);
    }

    fn verify(
        &self,
        at: u32,
        low: Option<(i64, u64)>,
        high: Option<(i64, u64)>,
        depth: usize,
        seen: &mut [bool],
        reached: &mut usize,
    ) -> Result<(u8, i64), String> {
        if at == NIL {
            return Ok((0, i64::MIN));
        }
        if depth > DEPTH_LIMIT {
            return Err(format!("depth exceeds {DEPTH_LIMIT} levels"));
        }
        let position = at as usize;
        if position >= self.nodes.len() {
            return Err(format!(
                "link to slot {at} outside the arena of {}",
                self.nodes.len()
            ));
        }
        if std::mem::replace(&mut seen[position], true) {
            return Err(format!("slot {at} is reachable twice"));
        }
        *reached += 1;
        let node = &self.nodes[position];
        let key = node.placed.key();
        if low.is_some_and(|low| key <= low) || high.is_some_and(|high| key >= high) {
            return Err(format!("key {key:?} is out of order"));
        }
        let (left_height, left_end) =
            self.verify(node.left, low, Some(key), depth + 1, seen, reached)?;
        let (right_height, right_end) =
            self.verify(node.right, Some(key), high, depth + 1, seen, reached)?;
        if left_height.abs_diff(right_height) > 1 {
            return Err(format!(
                "key {key:?} leans {left_height} against {right_height}"
            ));
        }
        let height = 1 + left_height.max(right_height);
        if node.height != height {
            return Err(format!(
                "key {key:?} stores height {} but has {height}",
                node.height
            ));
        }
        let max_end = node.placed.end.max(left_end).max(right_end);
        if node.max_end != max_end {
            return Err(format!(
                "key {key:?} stores maximum end {} but has {max_end}",
                node.max_end
            ));
        }
        Ok((height, max_end))
    }
}

pub(crate) struct Entries<'a> {
    index: &'a TrackIndex,
    stack: Vec<u32>,
}

impl Entries<'_> {
    fn descend(&mut self, mut at: u32) {
        while at != NIL {
            self.stack.push(at);
            at = self.index.node(at).left;
        }
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = &'a Placed;

    fn next(&mut self) -> Option<Self::Item> {
        let at = self.stack.pop()?;
        let node = self.index.node(at);
        self.descend(node.right);
        Some(&node.placed)
    }
}

#[cfg(test)]
mod tests;
