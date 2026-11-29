use purloom_gfx::Rect;

use crate::theme::{
    GHOST_BORDER_ALPHA, GHOST_FILL_ALPHA, GHOST_PLUS_ARM, GHOST_PLUS_STROKE, SPACE_3,
};
use crate::Ui;

use super::clips::{border, span};
use super::frame::{fill, Frame};
use super::model::Ghost;

fn plus(ui: &mut Ui, rect: Rect, visible: Rect) {
    let color = ui.theme().palette.text_primary;
    let (x, y) = (rect.x + SPACE_3, rect.y + SPACE_3);
    let (arm, stroke) = (GHOST_PLUS_ARM, GHOST_PLUS_STROKE);
    for bar in [
        Rect::new(x - arm, y - stroke / 2.0, 2.0 * arm, stroke),
        Rect::new(x - stroke / 2.0, y - arm, stroke, 2.0 * arm),
    ] {
        fill(ui, bar.intersect(visible), color);
    }
}

fn draw_ghost(ui: &mut Ui, f: &Frame, ghost: &Ghost) {
    if ghost.start >= ghost.end || !f.tracks.contains(&ghost.track) {
        return;
    }
    let color = f.view.tracks[ghost.track].color;
    let rect = span(f, ghost.track, ghost.start, ghost.end);
    let visible = rect.intersect(f.area);
    if visible.width <= 0.0 || visible.height <= 0.0 {
        return;
    }
    fill(ui, visible, color.with_alpha(GHOST_FILL_ALPHA));
    border(ui, rect, f.area, 1.0, color.with_alpha(GHOST_BORDER_ALPHA));
    if ghost.copy {
        plus(ui, rect, visible);
    }
}

pub(super) fn draw(ui: &mut Ui, f: &Frame, marquee: Option<Rect>) {
    let p = ui.theme().palette;
    for ghost in &f.view.ghosts {
        draw_ghost(ui, f, ghost);
    }
    if let Some(tick) = f.view.guide {
        let line = Rect::new(f.x(tick).round(), f.area.y, 1.0, f.area.height);
        fill(ui, line.intersect(f.area), p.guide_line);
    }
    if let Some(rect) = marquee {
        fill(ui, rect.intersect(f.area), p.marquee_fill);
        border(ui, rect, f.area, 1.0, p.marquee_border);
    }
}
