use purloom_gfx::{Command, Point, Rect};

use super::Align;
use crate::layout::tidy;
use crate::theme::TEXT_10;
use crate::timeline::{RulerLevel, RulerMark, Viewport};
use crate::Ui;

/// Shared theme-aware timeline ruler, grid, loop-band, and playhead painters.
/// Eliminates ruler/grid duplication across Arrangement, Notes, Automation, and Audio views.
impl Ui {
    /// Paints a horizontal musical-time ruler using `marks` from `timeline::ruler`.
    pub fn paint_timeline_ruler(&mut self, rect: Rect, marks: &[RulerMark], viewport: Viewport) {
        let rect = tidy(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let p = self.theme().palette;
        self.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.ruler_background,
        });
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        self.push_clip(rect);
        for mark in marks {
            let x = (rect.x + viewport.tick_to_px(mark.tick as f64)).round();
            if x < rect.x - 1.0 || x > rect.right() + 1.0 {
                continue;
            }
            let (height, color) = match mark.level {
                RulerLevel::Bar => (rect.height, p.text_disabled),
                RulerLevel::Beat => ((rect.height * 0.5).floor(), p.border_strong),
                RulerLevel::Tick => ((rect.height / 3.0).floor(), p.border_strong),
            };
            self.scene().push(Command::Rect {
                rect: Rect::new(x, rect.bottom() - height, 1.0, height),
                radius: 0.0,
                color,
            });
            if let Some(label) = &mark.label {
                self.label(
                    Rect::new(x + 3.0, rect.y + 1.0, 80.0, 14.0),
                    label,
                    TEXT_10.tabular(),
                    p.text_secondary,
                    Align::Start,
                );
            }
        }
        self.pop_clip();
    }

    /// Paints vertical bar/beat/tick grid lines across `rect`.
    pub fn paint_timeline_grid(&mut self, rect: Rect, marks: &[RulerMark], viewport: Viewport) {
        let rect = tidy(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let p = self.theme().palette;
        self.push_clip(rect);
        let scene = self.scene();
        for mark in marks {
            let x = (rect.x + viewport.tick_to_px(mark.tick as f64)).round();
            if x < rect.x - 1.0 || x > rect.right() + 1.0 {
                continue;
            }
            let color = match mark.level {
                RulerLevel::Bar => p.grid_bar_line,
                RulerLevel::Beat | RulerLevel::Tick => p.grid_line,
            };
            scene.push(Command::Rect {
                rect: Rect::new(x, rect.y, 1.0, rect.height),
                radius: 0.0,
                color,
            });
        }
        self.pop_clip();
    }

    /// Paints the loop-brace bar in `rect` for an optional `(start_tick, end_tick)` range.
    pub fn paint_timeline_loop_band(
        &mut self,
        rect: Rect,
        loop_range: Option<(i64, i64)>,
        enabled: bool,
        viewport: Viewport,
    ) {
        let rect = tidy(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let Some((start, end)) = loop_range.filter(|(s, e)| e > s) else {
            return;
        };
        let p = self.theme().palette;
        let x0 = (rect.x + viewport.tick_to_px(start as f64)).max(rect.x);
        let x1 = (rect.x + viewport.tick_to_px(end as f64)).min(rect.right());
        if x1 <= x0 {
            return;
        }
        let (fill, edge) = if enabled {
            (p.loop_fill, p.loop_edge)
        } else {
            (p.loop_fill_off, p.loop_edge_off)
        };
        let band = Rect::new(x0, rect.y, x1 - x0, rect.height);
        let scene = self.scene();
        scene.push(Command::Rect {
            rect: band,
            radius: 0.0,
            color: fill,
        });
        scene.push(Command::Rect {
            rect: Rect::new(band.x, band.y, 2.0_f32.min(band.width), band.height),
            radius: 0.0,
            color: edge,
        });
        scene.push(Command::Rect {
            rect: Rect::new(
                (band.right() - 2.0).max(band.x),
                band.y,
                2.0_f32.min(band.width),
                band.height,
            ),
            radius: 0.0,
            color: edge,
        });
    }

    /// Paints play-start and active playhead lines across `rect`.
    pub fn paint_timeline_playhead(
        &mut self,
        rect: Rect,
        playhead: Option<i64>,
        play_start: Option<i64>,
        viewport: Viewport,
    ) {
        let rect = tidy(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let p = self.theme().palette;
        self.push_clip(rect);
        let scene = self.scene();
        if let Some(tick) = play_start {
            let x = (rect.x + viewport.tick_to_px(tick as f64)).round();
            if x >= rect.x && x <= rect.right() {
                scene.push(Command::Rect {
                    rect: Rect::new(x, rect.y, 1.0, rect.height),
                    radius: 0.0,
                    color: p.play_start_mark.with_alpha(0.55),
                });
            }
        }
        if let Some(tick) = playhead {
            let x = (rect.x + viewport.tick_to_px(tick as f64)).round();
            if x >= rect.x - 4.0 && x <= rect.right() + 4.0 {
                scene.push(Command::Rect {
                    rect: Rect::new(x - 2.0, rect.y, 5.0, rect.height),
                    radius: 0.0,
                    color: p.playhead_glow,
                });
                scene.push(Command::Line {
                    from: Point::new(x + 0.5, rect.y),
                    to: Point::new(x + 0.5, rect.bottom()),
                    width: 1.5,
                    color: p.accent_playhead,
                });
            }
        }
        self.pop_clip();
    }
}
