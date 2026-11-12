use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::plan::MAX_OVERLAP;

pub(super) struct Layers {
    ends: BinaryHeap<Reverse<i64>>,
}

impl Layers {
    pub(super) fn new() -> Self {
        Self {
            ends: BinaryHeap::new(),
        }
    }

    pub(super) fn admit(&mut self, start: i64, end: i64) -> bool {
        while self.ends.peek().is_some_and(|ended| ended.0 <= start) {
            self.ends.pop();
        }
        if self.ends.len() >= MAX_OVERLAP {
            return false;
        }
        self.ends.push(Reverse(end));
        true
    }
}
