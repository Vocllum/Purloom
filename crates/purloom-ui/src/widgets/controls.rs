use purloom_gfx::{Color, Command, Point, Rect};

use super::{meter_fraction, snapped, Align, Response};
use crate::layout::{inset, row, tidy, Size};
use crate::paint::tactile_pill;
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
        let padding = if rect.width < 72.0 || rect.height <= 22.0 {
            4.0
        } else {
            10.0
        };
        self.action_button_with_padding(id, rect, label, kind, enabled, padding)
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
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r_ctrl = theme.radius(theme.radii.control);
        if !enabled || kind == ButtonKind::Muted {
            let shape = snapped(rect);
            let scene = self.scene();
            scene.push(Command::Rect {
                rect: shape,
                radius: r_ctrl,
                color: p.surface_panel.with_alpha(if dark { 0.72 } else { 0.85 }),
            });
            scene.push(Command::Outline {
                rect: shape,
                radius: r_ctrl,
                width: 1.0,
                color: p.border_subtle.with_alpha(0.55),
            });
            let style = if rect.width < 72.0 || rect.height <= 22.0 {
                crate::theme::TEXT_11.medium()
            } else {
                TEXT_12.medium()
            };
            self.label(
                inset(shape, padding, 0.0),
                label,
                style,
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

        let ink = match kind {
            ButtonKind::Plain | ButtonKind::Muted => {
                tactile_pill(
                    self.scene(),
                    shape,
                    r_ctrl,
                    false,
                    (hover + press * 0.35).min(1.0),
                    &theme,
                );
                if press > 0.15 {
                    self.scene().push(Command::Rect {
                        rect: shape,
                        radius: r_ctrl,
                        color: p
                            .shadow
                            .with_alpha(if dark { 0.16 * press } else { 0.06 * press }),
                    });
                }
                p.text_primary
            }
            ButtonKind::Primary | ButtonKind::Selected => {
                let (accent, text_ink) = if kind == ButtonKind::Primary {
                    (p.accent_primary, p.text_on_primary)
                } else {
                    (p.accent_selection, p.text_on_selection)
                };
                let lit = |color: Color| {
                    color
                        .mix(p.highlight, 0.14 * hover)
                        .mix(p.shadow, 0.20 * press)
                };
                let top = lit(accent.mix(p.highlight, 0.12));
                let bottom = lit(accent);
                let scene = self.scene();
                scene.push(Command::Shadow {
                    rect: shape,
                    radius: r_ctrl,
                    blur: if dark { 6.0 } else { 4.0 },
                    spread: 0.0,
                    offset: Point::new(0.0, 1.5),
                    color: if dark {
                        accent.with_alpha(0.24)
                    } else {
                        p.shadow.with_alpha(0.12)
                    },
                });
                scene.push(Command::Gradient {
                    rect: shape,
                    radius: r_ctrl,
                    top,
                    bottom,
                });
                if shape.width > r_ctrl * 2.0 + 2.0 {
                    scene.push(Command::Rect {
                        rect: Rect::new(
                            shape.x + r_ctrl,
                            shape.y + 0.5,
                            shape.width - r_ctrl * 2.0,
                            1.0,
                        ),
                        radius: 0.0,
                        color: p.highlight.with_alpha(if dark { 0.22 } else { 0.28 }),
                    });
                }
                scene.push(Command::Outline {
                    rect: shape,
                    radius: r_ctrl,
                    width: 1.0,
                    color: accent.mix(p.shadow, if dark { 0.18 } else { 0.12 }),
                });
                text_ink
            }
        };

        let content = Rect::new(shape.x, shape.y + press.round(), shape.width, shape.height);
        let style = if rect.width < 72.0 || rect.height <= 22.0 {
            crate::theme::TEXT_11.medium()
        } else {
            TEXT_12.medium()
        };
        self.label(
            inset(content, padding, 0.0),
            label,
            style,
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
        let theme = self.theme().clone();
        let p = theme.palette;
        let r_ctrl = theme.radius(theme.radii.control);
        let track = snapped(rect);
        {
            let scene = self.scene();
            scene.push(Command::Rect {
                rect: track,
                radius: r_ctrl,
                color: p.shell_inset,
            });
            scene.push(Command::Outline {
                rect: track,
                radius: r_ctrl,
                width: 1.0,
                color: p.border_subtle.with_alpha(0.50),
            });
        }
        let cells = row(track, &vec![Size::Fill(1.0); labels.len()], 0.0);
        let mut chosen = None;
        for (index, (cell, label)) in cells.iter().zip(labels).enumerate() {
            let hit = self.interact(id.child(index as u64), *cell);
            if hit.clicked && index != selected {
                chosen = Some(index);
            }
            let shown = index == selected;
            let face = inset(*cell, 2.0, 2.0);
            let inner_r = (r_ctrl - 1.5).max(2.0);
            if shown {
                tactile_pill(self.scene(), face, inner_r, false, 0.0, &theme);
            } else if hit.hovered {
                self.scene().push(Command::Rect {
                    rect: face,
                    radius: inner_r,
                    color: p.surface_hover.with_alpha(0.65),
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
            scene.push(Command::Gradient {
                rect: Rect::new(track.x + left, track.y, right - left, track.height),
                radius: r_mark,
                top: p.accent_selection.mix(p.highlight, 0.14),
                bottom: p.accent_selection,
            });
        }
    }

    pub fn hmeter(&mut self, rect: Rect, levels_db: [f32; 2]) {
        let rect = snapped(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let theme = self.theme().clone();
        let p = theme.palette;
        let c = theme.components;
        let dark = theme.is_dark();
        let bar = ((rect.height - 2.0) / 2.0).floor().max(1.0);
        let mid_frac = meter_fraction(-6.0);
        let high_frac = meter_fraction(0.0);
        let well_fill = if dark {
            p.shell_inset.mix(p.shadow, 0.38)
        } else {
            p.shell_inset.mix(p.text_primary, 0.08)
        };
        let cell_len = 2.5_f32;
        let cell_gap = 1.0_f32;
        let step = cell_len + cell_gap;
        let scene = self.scene();
        for (channel, level) in levels_db.into_iter().enumerate() {
            let y = rect.y + channel as f32 * (bar + 2.0);
            let h = bar.min((rect.bottom() - y).max(0.0));
            if h <= 0.0 {
                continue;
            }
            let track = Rect::new(rect.x, y, rect.width, h);
            scene.push(Command::Rect {
                rect: track,
                radius: 1.5,
                color: well_fill,
            });
            let peak = meter_fraction(level);
            if peak <= 0.0 || track.width < 1.0 {
                continue;
            }
            let count = ((track.width + cell_gap) / step).floor().max(1.0) as usize;
            for idx in 0..count {
                let offset = idx as f32 * step;
                let cell_start = offset / track.width;
                if cell_start >= peak {
                    break;
                }
                let w = cell_len.min((track.width - offset).max(0.0));
                if w < 0.75 {
                    break;
                }
                let frac = ((offset + w * 0.5) / track.width).clamp(0.0, 1.0);
                let color = if frac < mid_frac {
                    c.meter_low
                } else if frac < high_frac {
                    c.meter_mid
                } else {
                    c.meter_high
                };
                scene.push(Command::Rect {
                    rect: Rect::new(track.x + offset, track.y, w, track.height),
                    radius: 0.75,
                    color,
                });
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
