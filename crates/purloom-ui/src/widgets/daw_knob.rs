use std::f32::consts::PI;
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, Scene, StrokeStyle,
};

use super::{
    adjust, dial_angle, snapped, Align, Response, FINE_WHEEL_STEP, KNOB_DRAG_PIXELS, WHEEL_STEP,
};
use crate::layout::{split_bottom, split_top, tidy};
use crate::theme::{ControlCraft, Theme, MIN_HIT_SLOP, TEXT_10, TEXT_11};
use crate::{Button, Event, Key, SlotId, TelemetrySlotKind, Ui, WidgetId};

const DIAL_START: f32 = 0.75 * PI;
const DIAL_SWEEP: f32 = 1.5 * PI;
const MAX_VISIBLE_ROUTES: usize = 3;
const REARM_CHILD: u64 = u64::MAX - 16;
const MICRO_TICK_COUNT: usize = 11;

fn arc_path(center: Point, radius: f32, start: f32, sweep: f32) -> PathData {
    let mut path = PathData::new();
    let steps = ((sweep.abs() / (PI / 18.0)).ceil() as usize).clamp(4, 36);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start + sweep * t;
        let pt = Point::new(center.x + a.cos() * radius, center.y + a.sin() * radius);
        if i == 0 {
            path.move_to(pt);
        } else {
            path.line_to(pt);
        }
    }
    path
}

fn dot_rect(center: Point, radius: f32) -> Rect {
    Rect::new(
        center.x - radius,
        center.y - radius,
        radius * 2.0,
        radius * 2.0,
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_sculpted_dial(
    scene: &mut Scene,
    theme: &Theme,
    center: Point,
    radius: f32,
    shown_value: f32,
    bipolar: bool,
    arc_color: Color,
    hover: f32,
    focus_ring: bool,
    has_routes: bool,
    draw_routes_and_dot: impl FnOnce(&mut Scene),
) {
    let p = &theme.palette;
    let c = &theme.components;
    let dark = theme.is_dark();

    if focus_ring && radius > 1.0 {
        let focus_r = radius + 4.5;
        let focus_box = dot_rect(center, focus_r);
        scene.push(Command::Shadow {
            rect: focus_box,
            radius: focus_r,
            blur: 3.5,
            spread: 0.5,
            offset: Point::new(0.0, 0.0),
            color: p.border_focus.with_alpha(0.32),
        });
        scene.push(Command::Outline {
            rect: focus_box,
            radius: focus_r,
            width: 1.5,
            color: p.border_focus,
        });
    }

    if radius <= 0.5 {
        return;
    }

    // 11 crisp radial micro-tick dots around the 270-degree sweep with lit/subtle contrast.
    if radius >= 9.0 {
        let tick_r = if has_routes {
            radius + 3.4
        } else {
            radius + 3.3
        };
        let origin: f32 = if bipolar { 0.5 } else { 0.0 };
        let lo = origin.min(shown_value);
        let hi = origin.max(shown_value);
        for i in 0..MICRO_TICK_COUNT {
            let t = i as f32 / (MICRO_TICK_COUNT - 1) as f32;
            let a = dial_angle(t);
            let is_center = bipolar && i == MICRO_TICK_COUNT / 2;
            let lit = if bipolar {
                is_center || (t >= lo - 0.015 && t <= hi + 0.015 && (hi - lo) > 0.01)
            } else {
                shown_value > 0.008 && t <= shown_value + 0.015
            };
            let dot_r = if is_center {
                1.25
            } else if i == 0 || i + 1 == MICRO_TICK_COUNT {
                1.0
            } else {
                0.85
            };
            let tick_color = if lit {
                arc_color.with_alpha(if dark { 0.90 } else { 0.85 })
            } else if is_center {
                p.text_secondary.with_alpha(if dark { 0.55 } else { 0.52 })
            } else {
                p.text_muted.with_alpha(if dark { 0.34 } else { 0.32 })
            };
            let pt = Point::new(center.x + a.cos() * tick_r, center.y + a.sin() * tick_r);
            scene.push(Command::Rect {
                rect: dot_rect(pt, dot_r),
                radius: dot_r,
                color: tick_color,
            });
        }
    }

    // Recessed base 270-degree sweep track (Command::Arc #1).
    let track_color = match theme.craft {
        ControlCraft::ArchitecturalPaper => p.border_subtle.mix(p.border_strong, 0.45),
        ControlCraft::MoonlitGlass => p.shell_inset.mix(p.border_strong, 0.52),
        ControlCraft::OrganicBotanical => p.border_subtle.mix(p.border_strong, 0.42),
        ControlCraft::SeaGlass => p.shell_inset.mix(p.border_strong, 0.58),
        ControlCraft::AnodizedAluminum => p.shadow.with_alpha(if dark { 0.48 } else { 0.26 }),
    };
    scene.push(Command::Arc {
        center,
        radius,
        start: DIAL_START,
        sweep: DIAL_SWEEP,
        width: 2.5,
        color: track_color,
    });

    // Bipolar center detent tick at 12 o'clock.
    if bipolar {
        let top_angle = dial_angle(0.5);
        scene.push(Command::Line {
            from: Point::new(
                center.x + top_angle.cos() * (radius - 2.2),
                center.y + top_angle.sin() * (radius - 2.2),
            ),
            to: Point::new(
                center.x + top_angle.cos() * (radius + 2.2),
                center.y + top_angle.sin() * (radius + 2.2),
            ),
            width: 1.4,
            color: p.text_muted.with_alpha(0.75),
        });
    }

    // Soft low-alpha outer glow halo + crisp 2.5px value sweep arc (Command::Arc #2).
    let origin = if bipolar { 0.5 } else { 0.0 };
    let sweep = dial_angle(shown_value) - dial_angle(origin);
    if sweep.abs() > 1.0e-4 {
        let start_a = dial_angle(origin);
        let glow_alpha = match theme.craft {
            ControlCraft::MoonlitGlass | ControlCraft::SeaGlass => 0.22 + 0.08 * hover,
            ControlCraft::AnodizedAluminum => 0.18 + 0.07 * hover,
            ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => {
                0.13 + 0.06 * hover
            }
        };
        scene.push(Command::Path {
            path: Arc::new(arc_path(center, radius, start_a, sweep)),
            fill: None,
            stroke: Some(StrokeStyle {
                width: 5.5,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color: arc_color.with_alpha(glow_alpha),
            }),
        });
        scene.push(Command::Arc {
            center,
            radius,
            start: start_a,
            sweep,
            width: 2.5,
            color: arc_color,
        });
        // Crisp rounded end-caps on the value arc.
        for end_a in [start_a, start_a + sweep] {
            let cap_pt = Point::new(
                center.x + end_a.cos() * radius,
                center.y + end_a.sin() * radius,
            );
            scene.push(Command::Rect {
                rect: dot_rect(cap_pt, 1.25),
                radius: 1.25,
                color: arc_color,
            });
        }
    }

    // Modulation route rings and optional live effective telemetry dot.
    draw_routes_and_dot(scene);

    // Soft contact shadow + tactile sculpted dial cap adapting to ControlCraft.
    let body = (radius - 4.2).max(0.0);
    if body > 0.5 {
        let cap_outer = dot_rect(center, body);
        scene.push(Command::Shadow {
            rect: cap_outer,
            radius: body,
            blur: if dark { 5.2 } else { 3.8 },
            spread: 0.0,
            offset: Point::new(0.0, 1.5),
            color: p.shadow.with_alpha(if dark { 0.58 } else { 0.22 }),
        });

        let (rim_color, cap_top, cap_bottom, rim_catch_alpha) = match theme.craft {
            ControlCraft::ArchitecturalPaper => (
                p.border_subtle.mix(p.border_strong, 0.35 + 0.45 * hover),
                p.highlight
                    .mix(c.control_fill, 0.28)
                    .mix(p.surface_hover, 0.25 * hover),
                p.raised_bottom.mix(p.shell_inset, 0.36),
                0.85,
            ),
            ControlCraft::MoonlitGlass => (
                p.border_strong.mix(p.highlight, 0.14 + 0.20 * hover),
                p.raised_top
                    .mix(p.highlight, 0.08 + 0.07 * hover)
                    .mix(p.surface_hover, 0.35 * hover),
                p.shell_inset.mix(p.surface_panel, 0.42),
                0.24 + 0.10 * hover,
            ),
            ControlCraft::OrganicBotanical => (
                p.border_subtle.mix(p.accent_run, 0.25 + 0.35 * hover),
                p.highlight
                    .mix(p.surface_panel, 0.35)
                    .mix(p.surface_hover, 0.25 * hover),
                p.raised_bottom.mix(p.shell_base, 0.32),
                0.72,
            ),
            ControlCraft::SeaGlass => (
                p.border_strong.mix(p.accent_selection, 0.34 + 0.36 * hover),
                p.raised_top
                    .mix(p.accent_selection, 0.14 + 0.10 * hover)
                    .mix(p.highlight, 0.06),
                p.surface_canvas.mix(p.surface_panel, 0.48),
                0.30 + 0.12 * hover,
            ),
            ControlCraft::AnodizedAluminum => (
                p.border_strong.mix(p.highlight, 0.44 + 0.22 * hover),
                p.raised_top.mix(p.highlight, 0.30 + 0.10 * hover),
                p.border_strong.mix(p.raised_bottom, 0.52),
                0.48 + 0.12 * hover,
            ),
        };

        // Outer dial housing ring (Command::Circle #1 of cap)
        scene.push(Command::Circle {
            center,
            radius: body,
            color: rim_color,
        });
        let inner_r = (body - 1.0).max(0.0);
        // Inner cap base disc (Command::Circle #2 of cap)
        scene.push(Command::Circle {
            center,
            radius: inner_r,
            color: cap_top.mix(cap_bottom, 0.5),
        });
        // Vertical machined top-to-bottom gradient face
        if inner_r > 1.0 {
            scene.push(Command::Gradient {
                rect: dot_rect(center, inner_r),
                radius: inner_r,
                top: cap_top,
                bottom: cap_bottom,
            });
            // Subtle recessed center dimple / anodized chamfer ring
            if theme.craft == ControlCraft::AnodizedAluminum && inner_r >= 5.0 {
                let chamfer_r = inner_r - 2.2;
                scene.push(Command::Outline {
                    rect: dot_rect(center, chamfer_r),
                    radius: chamfer_r,
                    width: 1.0,
                    color: p.highlight.with_alpha(if dark { 0.24 } else { 0.55 }),
                });
            }
            // Delicate upper-rim specular catch highlight
            if inner_r >= 4.0 {
                let catch_r = (inner_r - 0.8).max(1.0);
                scene.push(Command::Path {
                    path: Arc::new(arc_path(center, catch_r, -0.82 * PI, 0.64 * PI)),
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 1.0,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: p.highlight.with_alpha(rim_catch_alpha),
                    }),
                });
            }
        }

        // Crisp center pointer needle (0.25*r to 0.82*r) with subtle shadow depth.
        let angle = dial_angle(shown_value);
        let r_start = body * 0.25;
        let r_end = body * 0.82;
        if r_end > r_start + 0.5 {
            let from = Point::new(
                center.x + angle.cos() * r_start,
                center.y + angle.sin() * r_start,
            );
            let to = Point::new(
                center.x + angle.cos() * r_end,
                center.y + angle.sin() * r_end,
            );
            let mut shadow_path = PathData::new();
            shadow_path.move_to(Point::new(from.x, from.y + 0.75));
            shadow_path.line_to(Point::new(to.x, to.y + 0.75));
            scene.push(Command::Path {
                path: Arc::new(shadow_path),
                fill: None,
                stroke: Some(StrokeStyle {
                    width: 2.2,
                    cap: LineCapStyle::Round,
                    join: LineJoinStyle::Round,
                    dash: None,
                    color: p.shadow.with_alpha(if dark { 0.45 } else { 0.16 }),
                }),
            });

            let needle_color = match theme.craft {
                ControlCraft::MoonlitGlass | ControlCraft::SeaGlass => {
                    p.highlight.mix(arc_color, 0.22 * hover)
                }
                _ => c.control_ink.mix(arc_color, 0.18 * hover),
            };
            let mut needle_path = PathData::new();
            needle_path.move_to(from);
            needle_path.line_to(to);
            scene.push(Command::Path {
                path: Arc::new(needle_path),
                fill: None,
                stroke: Some(StrokeStyle {
                    width: 2.0,
                    cap: LineCapStyle::Round,
                    join: LineJoinStyle::Round,
                    dash: None,
                    color: needle_color,
                }),
            });
        }
    }
}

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

/// Modulation route ring rendered around a `knob` dial.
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

/// Rich response from `Ui::knob`, separating base parameter edits from modulation-depth edits.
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
    pub fn knob(&mut self, id: WidgetId, rect: Rect, spec: &KnobSpec) -> KnobResponse {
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
        let theme = self.theme().clone();
        let p = theme.palette;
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
            paint_sculpted_dial(
                scene,
                &theme,
                center,
                radius,
                shown_value,
                spec.bipolar,
                arc_color,
                hover,
                focus_ring,
                has_routes,
                |scene| {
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
                            let alpha = if route.selected { 0.96 } else { 0.78 };
                            let start_a = dial_angle(low);
                            let sweep_a = dial_angle(high) - start_a;
                            if route.selected {
                                scene.push(Command::Path {
                                    path: Arc::new(arc_path(center, ring_r, start_a, sweep_a)),
                                    fill: None,
                                    stroke: Some(StrokeStyle {
                                        width: 4.0,
                                        cap: LineCapStyle::Round,
                                        join: LineJoinStyle::Round,
                                        dash: None,
                                        color: route.color.with_alpha(0.24),
                                    }),
                                });
                            }
                            scene.push(Command::Arc {
                                center,
                                radius: ring_r,
                                start: start_a,
                                sweep: sweep_a,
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
                        scene.push(Command::Rect {
                            rect: dot_rect(dot_pos, 3.8),
                            radius: 3.8,
                            color: p.accent_modulation.with_alpha(0.28),
                        });
                        scene.push(Command::Circle {
                            center: dot_pos,
                            radius: 2.4,
                            color: p.accent_modulation,
                        });
                    }
                },
            );
        }

        // Route overflow badge (+n)
        let active_routes = spec.routes.iter().filter(|r| r.enabled).count();
        if active_routes > MAX_VISIBLE_ROUTES && rect.width >= 32.0 {
            let overflow = format!("+{}", active_routes - MAX_VISIBLE_ROUTES);
            let chip = Rect::new(rect.x, rect.y, 20.0, 14.0);
            let r_mark = theme.radius(theme.radii.control);
            self.scene().push(Command::Rect {
                rect: snapped(chip),
                radius: r_mark,
                color: p.surface_active,
            });
            self.label(
                chip,
                &overflow,
                TEXT_10.mono().tabular(),
                p.text_primary,
                Align::Center,
            );
        }

        // Automation override re-arm chip
        if let Some(chip) = rearm_rect {
            let chip = snapped(chip);
            let r = theme.radius(theme.radii.mark);
            let chip_bg = p.accent_automation_override;
            let chip_ink = crate::theme::best_text_on(
                chip_bg,
                Color::rgb(0xFF, 0xFF, 0xFF),
                Color::rgb(0x0E, 0x12, 0x18),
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
            let label_ink = if base.hovered || base.active {
                p.text_primary
            } else {
                p.text_secondary
            };
            let value_ink = if base.hovered || base.active {
                p.text_primary
            } else {
                p.text_muted
            };
            self.label(
                label_row,
                spec.label,
                TEXT_11.medium(),
                label_ink,
                Align::Center,
            );
            if value_row.height >= 1.0 {
                self.label(
                    value_row,
                    spec.display,
                    TEXT_10.mono().tabular(),
                    value_ink,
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
