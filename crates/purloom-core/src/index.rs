use std::cmp::Reverse;

use crate::Clip;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) clip: Clip,
    pub(crate) end: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TrackIndex {
    entries: Vec<Placed>,
    root: Option<Box<IntervalNode>>,
}

impl TrackIndex {
    pub(crate) fn new(mut entries: Vec<Placed>) -> Self {
        entries.sort_unstable_by_key(|entry| (entry.clip.start, entry.clip.id));
        let root = IntervalNode::build(&entries, (0..entries.len()).collect());
        Self { entries, root }
    }

    pub(crate) fn clips(&self) -> impl Iterator<Item = &Clip> {
        self.entries.iter().map(|entry| &entry.clip)
    }

    pub(crate) fn end_of(&self, clip: &Clip) -> Option<i64> {
        self.entries
            .binary_search_by_key(&(clip.start, clip.id), |entry| {
                (entry.clip.start, entry.clip.id)
            })
            .ok()
            .map(|position| self.entries[position].end)
    }

    pub(crate) fn visible(&self, t0: i64, t1: i64) -> Vec<&Clip> {
        let mut result = Vec::new();
        if t0 < t1 {
            if let Some(root) = &self.root {
                root.collect(&self.entries, t0, t1, &mut result);
            }
        }
        result
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IntervalNode {
    center: i64,
    by_start: Vec<usize>,
    by_end: Vec<usize>,
    left: Option<Box<Self>>,
    right: Option<Box<Self>>,
}

impl IntervalNode {
    fn build(placed: &[Placed], entries: Vec<usize>) -> Option<Box<Self>> {
        if entries.is_empty() {
            return None;
        }
        let center = placed[entries[entries.len() / 2]].clip.start.0;
        let mut left = Vec::new();
        let mut right = Vec::new();
        let mut by_start = Vec::new();
        for entry in entries {
            let item = &placed[entry];
            if item.end <= center {
                left.push(entry);
            } else if item.clip.start.0 > center {
                right.push(entry);
            } else {
                by_start.push(entry);
            }
        }
        let mut by_end = by_start.clone();
        by_end.sort_unstable_by_key(|entry| Reverse((placed[*entry].end, placed[*entry].clip.id)));
        Some(Box::new(Self {
            center,
            by_start,
            by_end,
            left: Self::build(placed, left),
            right: Self::build(placed, right),
        }))
    }

    fn collect<'a>(&self, placed: &'a [Placed], t0: i64, t1: i64, result: &mut Vec<&'a Clip>) {
        if t1 <= self.center {
            for entry in &self.by_start {
                let item = &placed[*entry];
                if item.clip.start.0 >= t1 {
                    break;
                }
                result.push(&item.clip);
            }
            if let Some(left) = &self.left {
                left.collect(placed, t0, t1, result);
            }
        } else if t0 >= self.center {
            for entry in &self.by_end {
                let item = &placed[*entry];
                if item.end <= t0 {
                    break;
                }
                result.push(&item.clip);
            }
            if let Some(right) = &self.right {
                right.collect(placed, t0, t1, result);
            }
        } else {
            result.extend(self.by_start.iter().map(|entry| &placed[*entry].clip));
            if let Some(left) = &self.left {
                left.collect(placed, t0, t1, result);
            }
            if let Some(right) = &self.right {
                right.collect(placed, t0, t1, result);
            }
        }
    }
}
