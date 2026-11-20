use std::ops::Range;

use purloom_gfx::{Color, Command, Rect};

use crate::layout::coordinate;
use crate::theme::TRACK_ROW_HEIGHT;
use crate::timeline::{Viewport, MAX_SCALE, MIN_SCALE};
use crate::Ui;

use super::layout::ArrangementLayout;
use super::model::ArrangementView;

pub(super) const MAX_DRAWN_PX: f32 = 16_384.0;
const TEXT_REACH: f32 = 1.0e8;
const MAX_NAME_CHARS: usize = 256;
const PARAGRAPH_SEPARATOR: char = '\u{2029}';

pub(super) struct Frame<'a> {
    pub view: &'a ArrangementView,
    pub layout: ArrangementLayout,
    pub scale: f64,
    pub top: f32,
    pub tracks: Range<usize>,
    pub area: Rect,
    pub text: bool,
}

pub(super) fn sane_scale(viewport: Viewport) -> f64 {
    if viewport.scale.is_nan() {
        MAX_SCALE
    } else {
        viewport.scale.clamp(MIN_SCALE, MAX_SCALE)
    }
}

pub(super) fn pixels(value: f64) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0e12) as f32
    }
}

pub(super) fn content_height(tracks: usize) -> f32 {
    (tracks as f64 * f64::from(TRACK_ROW_HEIGHT)) as f32
}

pub(super) fn bottom_line(rect: Rect) -> Rect {
    Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0).intersect(rect)
}

pub(super) fn right_line(rect: Rect) -> Rect {
    Rect::new(rect.right() - 1.0, rect.y, 1.0, rect.height).intersect(rect)
}

pub(super) fn fill(ui: &mut Ui, rect: Rect, color: Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        ui.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color,
        });
    }
}

pub(super) fn one_line(text: &str) -> String {
    text.chars()
        .take(MAX_NAME_CHARS)
        .map(|c| {
            if c.is_control() || c == PARAGRAPH_SEPARATOR {
                ' '
            } else {
                c
            }
        })
        .collect()
}

impl<'a> Frame<'a> {
    pub fn new(view: &'a ArrangementView, layout: ArrangementLayout, top: f32) -> Self {
        let top = top.round();
        let rows = layout.rows;
        let area = Rect::new(
            rows.x,
            rows.y,
            rows.width.min(MAX_DRAWN_PX),
            rows.height.min(MAX_DRAWN_PX),
        );
        let row = f64::from(TRACK_ROW_HEIGHT);
        let first = (f64::from(top) / row).floor().max(0.0) as usize;
        let end = ((f64::from(top) + f64::from(area.height)) / row).ceil() as usize;
        let tracks = first.min(view.tracks.len())..end.min(view.tracks.len());
        Self {
            view,
            layout,
            scale: sane_scale(view.viewport),
            top,
            tracks,
            area,
            text: layout.headers.x.abs() <= TEXT_REACH && layout.ruler.y.abs() <= TEXT_REACH,
        }
    }

    pub fn area_with_ruler(&self) -> Rect {
        let top = self.layout.ruler.y;
        Rect::new(self.area.x, top, self.area.width, self.area.bottom() - top)
    }

    pub fn row_top(&self, index: usize) -> f32 {
        let offset = index as f64 * f64::from(TRACK_ROW_HEIGHT) - f64::from(self.top);
        coordinate(self.area.y + offset as f32)
    }

    pub fn x(&self, tick: i64) -> f32 {
        self.layout.rows.x + self.view.viewport.tick_to_px(tick as f64)
    }

    pub fn column(&self, x: f32) -> Option<f32> {
        let column = x.round();
        (column >= self.area.x && column + 1.0 <= self.area.right()).then_some(column)
    }
}
