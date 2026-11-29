use purloom_gfx::{Color, Command, Point, Rect};

use super::{meter_fraction, snapped, Align, Response, METER_CEILING_DB};
use crate::layout::{inset, row, tidy, Size};
use crate::paint::raised_styled;
use crate::theme::{SPACE_2, TEXT_12};
use crate::{TextStyle, Ui, WidgetId};

const INDETERMINATE_WIDTH: f32 = 0.28;
const INDETERMINATE_SECONDS: f64 = 1.4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Plain,
    Primary,
    Selected,
    Muted,
}

impl Ui {
    pub fn action_button(
        &mut self,
        id: WidgetId,
        rect: Rect,
        label: &str,
        kind: ButtonKind,
        enabled: bool,
    ) -> Response {
        self.action_button_with_padding(id, rect, label, kind, enabled, 10.0)
    }

    fn action_button_with_padding(
        &mut self,
        id: WidgetId,
        rect: Rect,
        label: &str,
        kind: ButtonKind,
        enabled: bool,
        padding: f32,
    ) -> Response {
        let rect = tidy(rect);
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        if !enabled || kind == ButtonKind::Muted {
            let shape = snapped(rect);
            let scene = self.scene();
            scene.push(Command::Rect {
                rect: shape,
                radius: r_ctrl,
                color: p.surface_panel,
            });
            scene.push(Command::Outline {
                rect: shape,
                radius: r_ctrl,
                width: 1.0,
                color: p.border_subtle,
            });
            self.label(
                inset(shape, padding, 0.0),
                label,
                TEXT_12.medium(),
                p.text_disabled,
                Align::Center,
            );
            return if enabled {
                Response::from(self.interact(id, rect))
            } else {
                Response::default()
            };
        }
        let interaction = self.interact(id, rect);
        let (hover, press) = self.feedback(id, &interaction);
        let shape = snapped(rect);
        let lit = |color: Color| {
            color
                .mix(p.highlight, 0.14 * hover)
                .mix(p.text_primary, 0.25 * press)
        };
        let (top, bottom, ink) = match kind {
            ButtonKind::Plain | ButtonKind::Muted => {
                let shade = |color: Color| {
                    color
                        .mix(p.surface_hover, hover)
                        .mix(p.surface_active, 0.7 * press)
                };
                (shade(p.raised_top), shade(p.raised_bottom), p.text_primary)
            }
            ButtonKind::Primary => (
                lit(p.accent_primary.mix(p.highlight, 0.10)),
                lit(p.accent_primary),
                p.text_on_primary,
            ),
            ButtonKind::Selected => (
                lit(p.accent_selection.mix(p.highlight, 0.10)),
                lit(p.accent_selection),
                p.text_on_selection,
            ),
        };
        raised_styled(
            self.scene(),
            shape,
            r_ctrl,
            top,
            bottom,
            p.highlight,
            p.border_subtle,
            p.shadow,
        );
        let content = Rect::new(shape.x, shape.y + press.round(), shape.width, shape.height);
        self.label(
            inset(content, padding, 0.0),
            label,
            TEXT_12.medium(),
            ink,
            Align::Center,
        );
        Response::from(interaction)
    }

    pub fn action_button_keeping_focus(
        &mut self,
        id: WidgetId,
        rect: Rect,
        label: &str,
        kind: ButtonKind,
        enabled: bool,
    ) -> Response {
        if enabled {
            self.keep_focus(id);
        }
        self.action_button_with_padding(id, rect, label, kind, enabled, SPACE_2)
    }

    pub fn segmented(
        &mut self,
        id: WidgetId,
        rect: Rect,
        labels: &[&str],
        selected: usize,
    ) -> Option<usize> {
        let rect = tidy(rect);
        if labels.is_empty() {
            return None;
        }
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let track = snapped(rect);
        self.scene().push(Command::Rect {
            rect: track,
            radius: r_ctrl,
            color: p.shell_inset,
        });
        let cells = row(track, &vec![Size::Fill(1.0); labels.len()], 0.0);
        let mut chosen = None;
        for (index, (cell, label)) in cells.iter().zip(labels).enumerate() {
            let hit = self.interact(id.child(index as u64), *cell);
            if hit.clicked && index != selected {
                chosen = Some(index);
            }
            let shown = index == selected;
            let face = inset(*cell, 2.0, 2.0);
            if shown {
                raised_styled(
                    self.scene(),
                    face,
                    r_ctrl,
                    p.raised_top,
                    p.raised_bottom,
                    p.highlight,
                    p.border_subtle,
                    p.shadow,
                );
            } else if hit.hovered {
                self.scene().push(Command::Rect {
                    rect: face,
                    radius: (r_ctrl - 1.0).max(0.0),
                    color: p.surface_hover.with_alpha(0.7),
                });
            }
            let (style, ink) = if shown {
                (TEXT_12.medium(), p.text_primary)
            } else {
                (TEXT_12, p.text_secondary)
            };
            self.label(inset(*cell, 6.0, 0.0), label, style, ink, Align::Center);
        }
        chosen
    }

    pub fn progress_bar(&mut self, rect: Rect, fraction: Option<f32>) {
        let track = snapped(rect);
        if track.width <= 0.0 || track.height <= 0.0 {
            return;
        }
        let p = self.theme().palette;
        let r_mark = self.theme().radius(self.theme().radii.mark);
        let seconds = self.now();
        let scene = self.scene();
        scene.push(Command::Rect {
            rect: track,
            radius: r_mark,
            color: p.shell_inset,
        });
        let (from, width) = match fraction {
            Some(done) => {
                let done = if done.is_nan() { 0.0 } else { done };
                (0.0, done.clamp(0.0, 1.0) * track.width)
            }
            None => {
                let block = INDETERMINATE_WIDTH * track.width;
                let phase = (seconds / INDETERMINATE_SECONDS).rem_euclid(1.0) as f32;
                (phase * (track.width + block) - block, block)
            }
        };
        let left = from.max(0.0);
        let right = (from + width).min(track.width);
        if right > left {
            scene.push(Command::Rect {
                rect: Rect::new(track.x + left, track.y, right - left, track.height),
                radius: r_mark,
                color: p.accent_selection,
            });
        }
    }

    pub fn hmeter(&mut self, rect: Rect, levels_db: [f32; 2]) {
        let rect = snapped(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let p = self.theme().palette;
        let c = self.theme().components;
        let bar = ((rect.height - 2.0) / 2.0).floor().max(1.0);
        let scene = self.scene();
        for (channel, level) in levels_db.into_iter().enumerate() {
            let y = rect.y + channel as f32 * (bar + 2.0);
            let track = Rect::new(rect.x, y, rect.width, bar);
            scene.push(Command::Rect {
                rect: track,
                radius: 1.0,
                color: p.shell_inset,
            });
            let mut drawn = 0.0;
            for (until_db, color) in [
                (-6.0, c.meter_low),
                (0.0, c.meter_mid),
                (METER_CEILING_DB, c.meter_high),
            ] {
                let reach = meter_fraction(level.min(until_db));
                if reach > drawn {
                    scene.push(Command::Rect {
                        rect: Rect::new(
                            track.x + drawn * track.width,
                            track.y,
                            (reach - drawn) * track.width,
                            track.height,
                        ),
                        radius: 0.0,
                        color,
                    });
                    drawn = reach;
                }
            }
        }
    }

    pub fn paragraph(&mut self, rect: Rect, text: &str, style: TextStyle, color: Color) {
        let rect = tidy(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        self.push_clip(rect);
        let (scene, system) = self.parts();
        let layout = system.layout(text, style, Some(rect.width));
        system.draw(
            scene,
            &layout,
            Point::new(rect.x.round(), rect.y.round()),
            color,
        );
        self.pop_clip();
    }

    pub fn paragraph_height(&mut self, width: f32, text: &str, style: TextStyle) -> f32 {
        self.text()
            .layout(text, style, Some(width.max(1.0)))
            .height()
    }
}
