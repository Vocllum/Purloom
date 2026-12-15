//! Keep clip labels in a single readable run of their own layer.
use std::collections::BTreeSet;

use purloom_gfx::Rect;
use purloom_widgets::clip::MIN_CLIP_TITLE_WIDTH;

#[derive(Clone, Copy)]
struct Boundary {
    row: f32,
    x: f32,
    layer: usize,
    start: bool,
}

pub(super) fn label_runs(rects: &[(u64, Rect)], viewport: Rect) -> Vec<Rect> {
    let mut labels = vec![Rect::ZERO; rects.len()];
    let mut events = Vec::new();
    for (layer, &(_, rect)) in rects.iter().enumerate() {
        let visible = rect.intersect(viewport);
        if rect.is_empty() || visible.is_empty() || visible.right() <= visible.x {
            continue;
        }
        for (x, start) in [(visible.x, true), (visible.right(), false)] {
            events.push(Boundary {
                row: rect.y,
                x,
                layer,
                start,
            });
        }
    }
    events.sort_unstable_by(|a, b| a.row.total_cmp(&b.row).then_with(|| a.x.total_cmp(&b.x)));
    let mut active = BTreeSet::new();
    let mut front: Option<(usize, f32)> = None;
    let mut boundaries = events.iter().peekable();
    while let Some(first) = boundaries.peek().copied() {
        while let Some(edge) = boundaries.next_if(|e| e.row == first.row && e.x == first.x) {
            if edge.start {
                active.insert(edge.layer);
            } else {
                active.remove(&edge.layer);
            }
        }
        let top = active.last().copied();
        if top != front.map(|(layer, _)| layer) {
            if let Some((layer, left)) = front {
                let width = first.x - left;
                if width >= MIN_CLIP_TITLE_WIDTH && labels[layer].is_empty() {
                    let rect = rects[layer].1;
                    labels[layer] = Rect::new(left, rect.y, width, rect.height);
                }
            }
            front = top.map(|layer| (layer, first.x));
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmost_runs_survive_coincident_edges_nested_clips_and_pan() {
        let viewport = Rect::new(20., 0., 320., 140.);
        let regions = [
            (3, Rect::new(0., 0., 300., 48.)),
            (5, Rect::new(35., 0., 65., 48.)),
            (4, Rect::new(100., 0., 25., 48.)),
            (2, Rect::new(37., 0., 15., 48.)),
            (6, Rect::new(35., 54., 160., 48.)),
            (7, Rect::new(35., 54., 160., 48.)),
            (8, Rect::new(300., 54., 440., 48.)),
        ];
        let result = label_runs(&regions, viewport);
        assert_eq!(result[0], Rect::new(125., 0., 175., 48.));
        assert_eq!(result[1], Rect::new(52., 0., 48., 48.));
        assert_eq!(result[2], Rect::ZERO);
        assert_eq!(result[3], Rect::ZERO);
        assert_eq!(result[4], Rect::ZERO);
        assert_eq!(result[5], regions[5].1);
        assert_eq!(result[6], Rect::new(300., 54., 40., 48.));
    }

    #[test]
    fn later_titles_never_take_the_space_of_an_earlier_readable_run() {
        let regions = [
            (1, Rect::new(0., 10., 410., 48.)),
            (2, Rect::new(20., 10., 20., 48.)),
            (3, Rect::new(55., 10., 15., 48.)),
            (4, Rect::new(0., 10., 140., 48.)),
            (5, Rect::new(230., 10., 20., 48.)),
        ];
        let runs = label_runs(&regions, Rect::new(0., 0., 500., 120.));
        assert_eq!(runs[0], Rect::new(140., 10., 90., 48.));
        assert_eq!(runs[3], regions[3].1);
    }
}
