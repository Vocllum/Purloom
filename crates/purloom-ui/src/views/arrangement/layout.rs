use purloom_gfx::Rect;

use crate::layout::{split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{ARRANGEMENT_BAR, LOOP_BAR_HEIGHT, RULER_HEIGHT, TRACK_HEADER_WIDTH};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArrangementLayout {
    pub headers: Rect,
    pub ruler: Rect,
    pub loop_bar: Rect,
    pub rows: Rect,
    pub hbar: Rect,
    pub vbar: Rect,
    pub corner: Rect,
}

pub fn arrangement_layout(rect: Rect) -> ArrangementLayout {
    let rect = tidy(rect);
    let (headers, body) = split_left(rect, TRACK_HEADER_WIDTH.min((rect.width / 3.0).floor()));
    let (top, below) = split_top(body, RULER_HEIGHT + LOOP_BAR_HEIGHT);
    let (ruler, loop_bar) = split_top(top, RULER_HEIGHT);
    let (bottom, middle) = split_bottom(below, ARRANGEMENT_BAR);
    let (vbar, rows) = split_right(middle, ARRANGEMENT_BAR);
    let (corner, hbar) = split_right(bottom, ARRANGEMENT_BAR);
    ArrangementLayout {
        headers,
        ruler,
        loop_bar,
        rows,
        hbar,
        vbar,
        corner,
    }
}
