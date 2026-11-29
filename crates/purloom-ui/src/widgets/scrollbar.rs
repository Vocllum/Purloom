use purloom_gfx::{Command, Rect};

use super::{snapped, Response};
use crate::layout::{coordinate, extent, inset, tidy};
use crate::theme::{SCROLLBAR_INSET, SCROLLBAR_MIN_THUMB};
use crate::{Interaction, Ui, WidgetId};

pub const SCROLL_LINE_PIXELS: f32 = 40.0;
const BEFORE_THUMB: u64 = u64::MAX;
const AFTER_THUMB: u64 = u64::MAX - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

/// Keep one per bar across frames; a copy rebuilt from an offset forgets the drag in progress.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scroll {
    pub offset: f32,
    grab: Option<Grab>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Grab {
    offset: f32,
    thumb: f32,
}

fn range(content: f32, viewport: f32) -> f32 {
    (extent(content) - extent(viewport)).max(0.0)
}

fn thumb_length(content: f32, viewport: f32, track: f32) -> f32 {
    let (content, viewport, track) = (extent(content), extent(viewport), extent(track));
    if content <= viewport {
        track
    } else {
        (track * (viewport / content)).clamp(SCROLLBAR_MIN_THUMB.min(track), track)
    }
}

/// Start and length of the thumb along a track of `track` pixels.
pub fn thumb_span(content: f32, viewport: f32, offset: f32, track: f32) -> (f32, f32) {
    let length = thumb_length(content, viewport, track);
    let range = range(content, viewport);
    let along = if range > 0.0 {
        extent(offset).min(range) / range
    } else {
        0.0
    };
    ((extent(track) - length) * along, length)
}

/// Offset of a thumb whose leading edge is `thumb_start` pixels along the track.
pub fn offset_at(content: f32, viewport: f32, track: f32, thumb_start: f32) -> f32 {
    let travel = extent(track) - thumb_length(content, viewport, track);
    if travel > 0.0 {
        range(content, viewport) * (extent(thumb_start).min(travel) / travel)
    } else {
        0.0
    }
}

/// Positive `lines` move the content down or right, so the offset shrinks.
pub fn wheel_offset(content: f32, viewport: f32, offset: f32, lines: f32) -> f32 {
    let range = range(content, viewport);
    let step = if lines.is_nan() {
        0.0
    } else {
        lines * SCROLL_LINE_PIXELS
    };
    (extent(offset).min(range) - step).clamp(0.0, range)
}

impl Ui {
    pub(crate) fn scrollbar_has_capture(&self, id: WidgetId) -> bool {
        [id, id.child(BEFORE_THUMB), id.child(AFTER_THUMB)]
            .into_iter()
            .any(|part| self.has_capture(part))
    }

    /// Reserves `id.child(u64::MAX)` and `id.child(u64::MAX - 1)` for the track; the thumb is `id`.
    pub fn scrollbar(
        &mut self,
        id: WidgetId,
        rect: Rect,
        axis: Axis,
        content: f32,
        viewport: f32,
        scroll: &mut Scroll,
    ) -> Response {
        let rect = tidy(rect);
        let horizontal = axis == Axis::Horizontal;
        let track = if horizontal { rect.width } else { rect.height };
        let part = move |from: f32, length: f32| {
            if horizontal {
                Rect::new(rect.x + from, rect.y, length, rect.height)
            } else {
                Rect::new(rect.x, rect.y + from, rect.width, length)
            }
        };
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        self.scene().push(Command::Rect {
            rect: snapped(rect),
            radius: r_ctrl,
            color: p.shell_inset,
        });
        let limit = range(content, viewport);
        scroll.offset = extent(scroll.offset).min(limit);
        let (start, length) = thumb_span(content, viewport, scroll.offset, track);
        if length >= track {
            scroll.grab = None;
            return Response::default();
        }
        let end = start + length;
        let before = self.interact(id.child(BEFORE_THUMB), part(0.0, start));
        let thumb = self.interact(id, part(start, length));
        let after = self.interact(id.child(AFTER_THUMB), part(end, (track - end).max(0.0)));
        let began = scroll.offset;
        if thumb.cancelled {
            if let Some(grab) = scroll.grab.filter(|_| !thumb.pressed) {
                scroll.offset = grab.offset.min(limit);
            }
        } else {
            let gripped = thumb.active || thumb.released;
            if gripped && (thumb.pressed || scroll.grab.is_none()) {
                scroll.grab = Some(Grab {
                    offset: scroll.offset,
                    thumb: start,
                });
            }
            if let Some(grab) = scroll.grab.as_mut() {
                let moved = if horizontal {
                    thumb.drag.x
                } else {
                    thumb.drag.y
                };
                if moved.is_finite() && moved != 0.0 {
                    grab.thumb = coordinate(grab.thumb + moved);
                    scroll.offset = offset_at(content, viewport, track, grab.thumb);
                }
            }
        }
        if !thumb.active {
            scroll.grab = None;
            let pressed = |touch: &Interaction| f32::from(touch.pressed && !touch.cancelled);
            let pages = pressed(&after) - pressed(&before);
            let lines: f32 = [&before, &thumb, &after]
                .iter()
                .map(|touch| touch.wheel + if horizontal { touch.wheel_x } else { 0.0 })
                .sum();
            let paged = scroll.offset + pages * extent(viewport);
            scroll.offset = wheel_offset(content, viewport, paged, lines);
        }
        let (hover, press) = self.feedback(id, &thumb);
        let (start, length) = thumb_span(content, viewport, scroll.offset, track);
        let (x, y) = if horizontal {
            (0.0, SCROLLBAR_INSET)
        } else {
            (SCROLLBAR_INSET, 0.0)
        };
        self.scene().push(Command::Rect {
            rect: snapped(inset(part(start, length), x, y)),
            radius: r_ctrl,
            color: p
                .border_strong
                .mix(p.text_disabled, hover)
                .mix(p.text_muted, press),
        });
        let mut response = Response::from(thumb);
        response.hovered |= before.hovered || after.hovered;
        response.active |= before.active || after.active;
        response.clicked |= before.clicked || after.clicked;
        response.changed = (scroll.offset != began).then_some(scroll.offset);
        response
    }
}
