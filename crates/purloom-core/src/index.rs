use std::cmp::Reverse;

use crate::Clip;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TrackIndex {
    clips: Vec<Clip>,
    root: Option<Box<IntervalNode>>,
}

impl TrackIndex {
    pub(crate) fn new(mut clips: Vec<Clip>) -> Self {
        clips.sort_unstable_by_key(|clip| (clip.start, clip.id));
        let root = IntervalNode::build(&clips, (0..clips.len()).collect());
        Self { clips, root }
    }

    pub(crate) fn clips(&self) -> &[Clip] {
        &self.clips
    }

    pub(crate) fn visible(&self, t0: i64, t1: i64) -> Vec<&Clip> {
        let mut result = Vec::new();
        if t0 < t1 {
            if let Some(root) = &self.root {
                root.collect(&self.clips, t0, t1, &mut result);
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
    fn build(clips: &[Clip], entries: Vec<usize>) -> Option<Box<Self>> {
        if entries.is_empty() {
            return None;
        }
        let center = clips[entries[entries.len() / 2]].start;
        let mut left = Vec::new();
        let mut right = Vec::new();
        let mut by_start = Vec::new();
        for entry in entries {
            let clip = &clips[entry];
            if end(clip) <= i128::from(center) {
                left.push(entry);
            } else if clip.start > center {
                right.push(entry);
            } else {
                by_start.push(entry);
            }
        }
        let mut by_end = by_start.clone();
        by_end.sort_unstable_by_key(|entry| Reverse((end(&clips[*entry]), clips[*entry].id)));
        Some(Box::new(Self {
            center,
            by_start,
            by_end,
            left: Self::build(clips, left),
            right: Self::build(clips, right),
        }))
    }

    fn collect<'a>(&self, clips: &'a [Clip], t0: i64, t1: i64, result: &mut Vec<&'a Clip>) {
        if t1 <= self.center {
            for entry in &self.by_start {
                let clip = &clips[*entry];
                if clip.start >= t1 {
                    break;
                }
                result.push(clip);
            }
            if let Some(left) = &self.left {
                left.collect(clips, t0, t1, result);
            }
        } else if t0 >= self.center {
            for entry in &self.by_end {
                let clip = &clips[*entry];
                if end(clip) <= i128::from(t0) {
                    break;
                }
                result.push(clip);
            }
            if let Some(right) = &self.right {
                right.collect(clips, t0, t1, result);
            }
        } else {
            result.extend(self.by_start.iter().map(|entry| &clips[*entry]));
            if let Some(left) = &self.left {
                left.collect(clips, t0, t1, result);
            }
            if let Some(right) = &self.right {
                right.collect(clips, t0, t1, result);
            }
        }
    }
}

fn end(clip: &Clip) -> i128 {
    i128::from(clip.start) + i128::from(clip.length)
}
