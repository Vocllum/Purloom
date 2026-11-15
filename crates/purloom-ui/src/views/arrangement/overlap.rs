use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::model::ClipView;

pub(super) struct Overlaps {
    pub pairs: usize,
    pub spans: Vec<(usize, i64, i64)>,
}

pub(super) fn is_drawn(clip: &ClipView, tracks: usize) -> bool {
    clip.track < tracks && clip.start < clip.end
}

pub(super) fn sweep(clips: &[ClipView], tracks: usize) -> Overlaps {
    let mut order: Vec<(usize, i64, i64)> = clips
        .iter()
        .filter(|clip| is_drawn(clip, tracks))
        .map(|clip| (clip.track, clip.start, clip.end))
        .collect();
    order.sort_unstable();
    let mut pairs = 0_u64;
    let mut spans: Vec<(usize, i64, i64)> = Vec::new();
    let mut ends = BinaryHeap::new();
    let mut longest = i64::MIN;
    let mut track = usize::MAX;
    for (clip_track, start, end) in order {
        if clip_track != track {
            (track, longest) = (clip_track, i64::MIN);
            ends.clear();
        }
        while ends.peek().is_some_and(|&Reverse(over)| over <= start) {
            ends.pop();
        }
        pairs = pairs.saturating_add(ends.len() as u64);
        if longest > start {
            let to = longest.min(end);
            match spans.last_mut() {
                Some(last) if last.0 == track && last.2 >= start => last.2 = last.2.max(to),
                _ => spans.push((track, start, to)),
            }
        }
        ends.push(Reverse(end));
        longest = longest.max(end);
    }
    Overlaps {
        pairs: usize::try_from(pairs).unwrap_or(usize::MAX),
        spans,
    }
}
