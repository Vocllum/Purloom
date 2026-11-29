use std::f32::consts::PI;

use purloom_gfx::{Color, Command, Point, Rect};

use super::{
    adjust, dial_angle, snapped, Align, Response, FINE_WHEEL_STEP, KNOB_DRAG_PIXELS, WHEEL_STEP,
};
use crate::layout::{split_bottom, split_top, tidy};
use crate::theme::{ControlStyle, MIN_HIT_SLOP, TEXT_10, TEXT_11};
use crate::{Button, Event, Key, SlotId, TelemetrySlotKind, Ui, WidgetId};

const DIAL_START: f32 = 0.75 * PI;
const DIAL_SWEEP: f32 = 1.5 * PI;
const MAX_VISIBLE_ROUTES: usize = 3;
const REARM_CHILD: u64 = u64::MAX - 16;

/// Automation state for a continuous parameter control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoState {
    #[default]
    None,
    /// Parameter is actively driven by an automation lane.
    Automated,
    /// User manually overrode an automated parameter; shows play accent + re-arm indicator.
    Overridden,
}

/// Modulation route ring rendered around a `knob2` dial.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModRoute {
    pub id: u64,
    /// Signed modulation depth in `-1.0..=1.0`.
    pub depth: f32,
    /// When true, sweeps `base - |depth| .. base + |depth|`; when false, sweeps `base .. base + depth`.
    pub bipolar: bool,
    pub enabled: bool,
    pub selected: bool,
    pub color: Color,
}

/// Commercial-grade rotary knob specification (270 deg arc, bipolar/unipolar, routes, latch, live dot).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KnobSpec<'a> {
    pub label: &'a str,
    pub value: f32,
    pub default: f32,
    pub bipolar: bool,
    pub routes: &'a [ModRoute],
    /// Optional live effective normalized value (`0.0..=1.0`) from real engine telemetry.
    pub effective_value: Option<f32>,
    /// Optional telemetry slot registered for high-frequency overlay dot updates.
    pub telemetry_slot: Option<SlotId>,
    pub automation: AutoState,
    pub display: &'a str,
    pub color: Color,
    pub hint: Option<&'a str>,
}

/// Rich response from `Ui::knob2`, separating base parameter edits from modulation-depth edits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KnobResponse {
    pub base: Response,
    /// Updated base value (`0.0..=1.0`) when not editing a modulation route depth.
    pub value: Option<f32>,
    /// Updated `(route_id, new_depth)` in `-1.0..=1.0` when Alt-dragging or editing a selected route.
    pub depth: Option<(u64, f32)>,
    /// True when the user clicked the automation override re-arm (`↺`) chip.
    pub rearm: bool,
    /// True when the user requested inline numeric type-in (Ctrl/Cmd+click or Enter while focused).
    pub edit_requested: bool,
    /// Pointer position when the user right-clicked the knob.
    pub context_menu: Option<Point>,
}

/// Computes the clamped `(low, high)` normalized modulation sweep on `0.0..=1.0`.
pub fn knob_modulation_range(base: f32, depth: f32, bipolar: bool) -> (f32, f32) {
    let base = sanitize_unit(base);
    let depth = if depth.is_finite() {
        depth.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    if bipolar {
        let span = depth.abs();
        ((base - span).clamp(0.0, 1.0), (base + span).clamp(0.0, 1.0))
    } else {
        let end = (base + depth).clamp(0.0, 1.0);
        (base.min(end), base.max(end))
    }
}

fn sanitize_unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn keyboard_knob_step(ui: &Ui, value: f32, default: f32) -> (Option<f32>, bool) {
    let mut next = value;
    let mut changed = false;
    let mut edit_requested = false;
    for event in ui.events() {
        let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            continue;
        };
        if modifiers.control || modifiers.alt || modifiers.meta {
            continue;
        }
        let step = if modifiers.shift {
            FINE_WHEEL_STEP
        } else {
            WHEEL_STEP
        };
        match key {
            Key::Up | Key::Right => {
                next = (next + step).clamp(0.0, 1.0);
                changed = true;
            }
            Key::Down | Key::Left => {
                next = (next - step).clamp(0.0, 1.0);
                changed = true;
            }
            Key::PageUp => {
                next = (next + 0.1).clamp(0.0, 1.0);
                changed = true;
            }
            Key::PageDown => {
                next = (next - 0.1).clamp(0.0, 1.0);
                changed = true;
            }
            Key::Home => {
                next = 0.0;
                changed = true;
            }
            Key::End => {
                next = 1.0;
                changed = true;
            }
            Key::Delete | Key::Backspace => {
                next = default;
                changed = true;
            }
            Key::Enter => {
                edit_requested = true;
            }
            _ => {}
        }
    }
    (
        (changed && (next - value).abs() > 1.0e-7).then_some(next),
        edit_requested,
    )
}

impl Ui {
    /// Theme-aware commercial DAW rotary knob with 270 deg arc, bipolar/unipolar fill,
    /// fine Shift drag, double-click reset, automation override latch + re-arm chip,
    /// up to 3 modulation route rings, and optional live effective-value telemetry marker.
    pub fn knob2(&mut self, id: WidgetId, rect: Rect, spec: &KnobSpec) -> KnobResponse {
        let rect = tidy(rect);
        self.focusable(id);

        let interaction = self.interact(id, rect);
        let secondary = self.interact_button(id, rect, Button::Secondary);
        let rearm_rect = if spec.automation == AutoState::Overridden
            && rect.width >= 20.0
            && rect.height >= 20.0
        {
            let chip_w = 18.0_f32
                .min((rect.width * 0.45).floor())
                .max(12.0)
                .min(rect.width);
            let chip_h = 16.0_f32
                .min((rect.height * 0.45).floor())
                .max(12.0)
                .min(rect.height);
            Some(Rect::new(
                (rect.right() - chip_w).max(rect.x),
                rect.y,
                chip_w,
                chip_h,
            ))
        } else {
            None
        };
        let mut rearm = false;
        if let Some(chip) = rearm_rect {
            let slop = if rect.width >= 64.0 && rect.height >= 64.0 {
                MIN_HIT_SLOP
            } else {
                0.0
            };
            let hit = self.interact_with_slop(id.child(REARM_CHILD), chip, slop);
            if hit.clicked {
                rearm = true;
            }
        }
        if interaction.pressed {
            self.focus(id);
        }
        let (hover, _) = self.feedback(id, &interaction);
        let mut base = Response::from(interaction);

        let cur_value = sanitize_unit(spec.value);
        let default_value = sanitize_unit(spec.default);
        let selected_route = spec
            .routes
            .iter()
            .find(|r| r.selected && r.enabled)
            .or_else(|| {
                interaction
                    .modifiers
                    .alt
                    .then(|| spec.routes.iter().find(|r| r.enabled))
                    .flatten()
            })
            .copied();
        let editing_depth = selected_route.is_some()
            && (interaction.modifiers.alt || selected_route.is_some_and(|r| r.selected));

        let mut value_change = None;
        let mut depth_change = None;
        let mut edit_requested = interaction.clicked && interaction.modifiers.primary();

        if editing_depth {
            if let Some(route) = selected_route {
                let start = if route.depth.is_finite() {
                    route.depth.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                let mut next = if interaction.double_clicked {
                    0.0
                } else {
                    start + (-interaction.drag.y) / KNOB_DRAG_PIXELS
                };
                next += interaction.wheel
                    * if interaction.modifiers.shift {
                        FINE_WHEEL_STEP
                    } else {
                        WHEEL_STEP
                    };
                let next = next.clamp(-1.0, 1.0);
                if (next - start).abs() > 1.0e-7 {
                    depth_change = Some((route.id, next));
                }
            }
        } else {
            value_change = adjust(
                cur_value,
                &interaction,
                -interaction.drag.y,
                KNOB_DRAG_PIXELS,
                default_value,
            );
            if value_change.is_none() && self.has_focus(id) {
                let (kbd_val, kbd_edit) = keyboard_knob_step(self, cur_value, default_value);
                value_change = kbd_val;
                edit_requested |= kbd_edit;
            }
            base.changed = value_change;
        }

        let context_menu = secondary.pressed.then(|| self.pointer()).flatten();
        if (interaction.hovered || interaction.active) && spec.hint.is_some() {
            if let Some(text) = spec.hint {
                self.hint(text);
            }
        }

        let shown_value = value_change.unwrap_or(cur_value);
        let p = self.theme().palette;
        let c = self.theme().components;
        let style = self.theme().control_style;
        let focus_ring = self.focus_visible(id);

        let line = TEXT_11.line_height;
        let (text_area, dial_area) = split_bottom(rect, (2.0 * line).min(rect.height));
        let diameter = dial_area.width.min(dial_area.height).max(0.0);
        let center = Point::new(
            dial_area.center().x.round(),
            (dial_area.y + diameter * 0.5).round(),
        );
        let has_routes = spec.routes.iter().any(|r| r.enabled) || spec.effective_value.is_some();
        let outer_pad = if has_routes { 7.5 } else { 4.0 };
        let radius = (diameter * 0.5 - outer_pad).max(0.0);

        if let Some(slot_id) = spec.telemetry_slot {
            self.register_telemetry_slot(slot_id, dial_area, TelemetrySlotKind::ModDot);
        }

        let arc_color = match spec.automation {
            AutoState::Overridden => p.accent_automation_override,
            AutoState::Automated => p.accent_playhead,
            AutoState::None => spec.color,
        };

        {
            let scene = self.scene();

            if focus_ring && radius > 1.0 {
                scene.push(Command::Arc {
                    center,
                    radius: radius + 4.5,
                    start: 0.0,
                    sweep: 2.0 * PI,
                    width: 1.5,
                    color: p.border_focus,
                });
            }

            // Base 270 deg track
            if radius > 0.5 {
                scene.push(Command::Arc {
                    center,
                    radius,
                    start: DIAL_START,
                    sweep: DIAL_SWEEP,
                    width: 3.0,
                    color: p.border_strong,
                });

                // Bipolar center detent tick at 12 o'clock
                if spec.bipolar {
                    let top_angle = dial_angle(0.5);
                    scene.push(Command::Line {
                        from: Point::new(
                            center.x + top_angle.cos() * (radius - 2.5),
                            center.y + top_angle.sin() * (radius - 2.5),
                        ),
                        to: Point::new(
                            center.x + top_angle.cos() * (radius + 2.5),
                            center.y + top_angle.sin() * (radius + 2.5),
                        ),
                        width: 1.5,
                        color: p.text_muted,
                    });
                }

                // Active value arc (unipolar from 0.0, bipolar from 0.5)
                let origin = if spec.bipolar { 0.5 } else { 0.0 };
                let sweep = dial_angle(shown_value) - dial_angle(origin);
                if sweep.abs() > 1.0e-4 {
                    scene.push(Command::Arc {
                        center,
                        radius,
                        start: dial_angle(origin),
                        sweep,
                        width: 3.0,
                        color: arc_color,
                    });
                }

                // Up to 3 modulation route rings stacked cleanly outside the value arc
                for (visible_index, route) in spec
                    .routes
                    .iter()
                    .filter(|r| r.enabled)
                    .take(MAX_VISIBLE_ROUTES)
                    .enumerate()
                {
                    let depth = depth_change
                        .filter(|(rid, _)| *rid == route.id)
                        .map_or(route.depth, |(_, d)| d);
                    let (low, high) = knob_modulation_range(shown_value, depth, route.bipolar);
                    if (high - low).abs() > 1.0e-4 {
                        let ring_r = radius + 3.0 + (visible_index as f32) * 2.0;
                        let width = if route.selected { 2.0 } else { 1.5 };
                        let alpha = if route.selected { 0.95 } else { 0.72 };
                        scene.push(Command::Arc {
                            center,
                            radius: ring_r,
                            start: dial_angle(low),
                            sweep: dial_angle(high) - dial_angle(low),
                            width,
                            color: route.color.with_alpha(alpha),
                        });
                    }
                }

                // Live effective telemetry marker dot (real telemetry only)
                if let Some(effective) = spec.effective_value.filter(|v| v.is_finite()) {
                    let eff_angle = dial_angle(effective.clamp(0.0, 1.0));
                    let dot_r = radius + 3.0;
                    let dot_pos = Point::new(
                        center.x + eff_angle.cos() * dot_r,
                        center.y + eff_angle.sin() * dot_r,
                    );
                    scene.push(Command::Circle {
                        center: dot_pos,
                        radius: 2.5,
                        color: p.accent_modulation,
                    });
                }

                // Cap styled per theme ControlStyle
                let body = (radius - 4.5).max(0.0);
                if body > 0.5 {
                    let rim_color = match style {
                        ControlStyle::Paper => c.control_border.mix(p.border_strong, hover),
                        ControlStyle::Moonlit => p.border_strong.mix(p.highlight, 0.25 * hover),
                        ControlStyle::Meadow => p.border_subtle.mix(p.accent_run, 0.35 * hover),
                        ControlStyle::Tide => p.border_strong.mix(p.accent_selection, 0.45 * hover),
                    };
                    let face_color = c.control_fill.mix(c.control_fill_hover, hover);
                    scene.push(Command::Circle {
                        center,
                        radius: body,
                        color: rim_color,
                    });
                    scene.push(Command::Circle {
                        center,
                        radius: (body - 1.0).max(0.0),
                        color: face_color,
                    });
                    let angle = dial_angle(shown_value);
                    let reach = (body - 2.5).max(0.0);
                    scene.push(Command::Line {
                        from: Point::new(
                            center.x + angle.cos() * reach * 0.32,
                            center.y + angle.sin() * reach * 0.32,
                        ),
                        to: Point::new(
                            center.x + angle.cos() * reach,
                            center.y + angle.sin() * reach,
                        ),
                        width: 2.0,
                        color: c.control_ink,
                    });
                }
            }
        }

        // Route overflow badge (+n)
        let active_routes = spec.routes.iter().filter(|r| r.enabled).count();
        if active_routes > MAX_VISIBLE_ROUTES && rect.width >= 32.0 {
            let overflow = format!("+{}", active_routes - MAX_VISIBLE_ROUTES);
            let chip = Rect::new(rect.x, rect.y, 20.0, 14.0);
            let r_mark = self.theme().radius(self.theme().radii.mark);
            self.scene().push(Command::Rect {
                rect: snapped(chip),
                radius: r_mark,
                color: p.surface_active,
            });
            self.label(
                chip,
                &overflow,
                TEXT_10.mono(),
                p.text_primary,
                Align::Center,
            );
        }

        // Automation override re-arm chip (↺A)
        if let Some(chip) = rearm_rect {
            let chip = snapped(chip);
            let r = self.theme().radius(self.theme().radii.mark);
            let chip_bg = p.accent_automation_override;
            let chip_ink = crate::theme::best_text_on(
                chip_bg,
                Color::rgb(0xFF, 0xFF, 0xFF),
                Color::rgb(0x11, 0x14, 0x18),
            );
            self.scene().push(Command::Rect {
                rect: chip,
                radius: r,
                color: chip_bg,
            });
            self.label(chip, "R", TEXT_10.medium(), chip_ink, Align::Center);
        }

        if text_area.height >= line {
            let (label_row, value_row) = split_top(text_area, line);
            let emphasis = if base.hovered || base.active {
                p.text_primary
            } else {
                p.text_secondary
            };
            self.label(
                label_row,
                spec.label,
                TEXT_11,
                p.text_secondary,
                Align::Center,
            );
            if value_row.height >= 1.0 {
                self.label(
                    value_row,
                    spec.display,
                    TEXT_11.mono().tabular(),
                    emphasis,
                    Align::Center,
                );
            }
        }

        KnobResponse {
            base,
            value: value_change,
            depth: depth_change,
            rearm,
            edit_requested,
            context_menu,
        }
    }
}
