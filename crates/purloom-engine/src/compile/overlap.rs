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

    pub(super) fn has_room(&mut self, start: i64) -> bool {
        while self.ends.peek().is_some_and(|ended| ended.0 <= start) {
            self.ends.pop();
        }
        self.ends.len() < MAX_OVERLAP
    }

    pub(super) fn admit(&mut self, start: i64, end: i64) -> bool {
        if !self.has_room(start) {
            return false;
        }
        self.ends.push(Reverse(end));
        true
    }
}

/// Saturation guaranteed even if optional picks are refused or their seam handles shrink.
pub(super) fn certain_saturation(
    mut runs: Vec<(i64, i64)>,
    mut possible_picks: Vec<(i64, i64)>,
) -> Vec<(i64, i64)> {
    let keep_latest = |ends: &mut BinaryHeap<Reverse<i64>>, end| {
        if ends.len() < MAX_OVERLAP {
            ends.push(Reverse(end));
        } else if let Some(mut earliest) = ends.peek_mut().filter(|earliest| end > earliest.0) {
            *earliest = Reverse(end);
        }
    };
    runs.sort_by_key(|&(start, _)| start);
    possible_picks.sort_unstable_by_key(|&(start, _)| start);
    let mut possible_picks = possible_picks.into_iter().peekable();
    let mut possible = BinaryHeap::<Reverse<i64>>::new();
    let mut certain = BinaryHeap::<Reverse<i64>>::new();
    let mut full = Vec::<(i64, i64)>::new();
    for (start, end) in runs {
        while possible.peek().is_some_and(|until| until.0 <= start) {
            possible.pop();
        }
        while let Some((_, until)) = possible_picks.next_if(|&(earliest, _)| earliest < start) {
            if until > start {
                keep_latest(&mut possible, until);
            }
        }
        let can_always_enter = possible.len() < MAX_OVERLAP;
        keep_latest(&mut possible, end);
        if !can_always_enter {
            continue;
        }
        while certain.peek().is_some_and(|until| until.0 <= start) {
            certain.pop();
        }
        certain.push(Reverse(end));
        if certain.len() == MAX_OVERLAP {
            let until = certain.peek().expect("a full set has an end").0;
            if let Some(previous) = full.last_mut().filter(|span| span.1 >= start) {
                previous.1 = previous.1.max(until);
            } else {
                full.push((start, until));
            }
        }
    }
    full
}
