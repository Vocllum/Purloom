use purloom_gfx::{Color, Command, Point, Rect};

use super::super::grip::grip_steps;
use super::super::pan_text;
use super::layout::{channel_strip_layout, ChannelStripLayout, InsertSlotLayout, SendRowLayout};
use super::model::{
    ChannelStripView, ConsoleControl, InsertSlotView, MeterTelemetry, MixerConsoleAction,
    MixerConsoleState, MixerTrackKey, SectionVisibility, SendSlotView, SendTap, StripDensity,
};
use super::taper::{
    format_gain_db_short, format_gain_db_tabular, format_pdc_badge, format_pdc_detail,
    format_stereo_width, segmented_db_to_unit, segmented_gain_to_unit, segmented_unit_to_gain,
    FADER_MIN_DB, FADER_SCALE_MARKS_DB, FADER_UNITY_UNIT,
};
use crate::layout::inset;
use crate::paint::tactile_pill;
use crate::theme::{best_text_on, ControlCraft, MIN_HIT_SLOP, TEXT_10, TEXT_11, TEXT_12};
use crate::ui::{SlotId, TelemetrySlotKind};
use crate::{Align, Interaction, Modifiers, Response, Ui, WidgetId, FINE_WHEEL_STEP, WHEEL_STEP};

pub(super) const CONSOLE: WidgetId = WidgetId::new("mixer_console");
const ROLE_SELECT: u64 = 1;
const ROLE_FOLD: u64 = 2;
const ROLE_MUTE: u64 = 3;
const ROLE_SOLO: u64 = 4;
const ROLE_ARM: u64 = 5;
const ROLE_MONITOR: u64 = 6;
const ROLE_CUE_LISTEN: u64 = 7;
const ROLE_PAN: u64 = 8;
const ROLE_WIDTH: u64 = 9;
const ROLE_FADER: u64 = 10;
const ROLE_CLIP_LED: u64 = 11;
const ROLE_ADD_INSERT: u64 = 12;
const ROLE_ADD_SEND: u64 = 13;
const ROLE_INSERT_SLOT: u64 = 14;
const ROLE_INSERT_BYPASS: u64 = 15;
const ROLE_SEND_TAP: u64 = 16;
const ROLE_SEND_LEVEL: u64 = 17;
const ROLE_SEND_ENABLE: u64 = 18;
const ROLE_PDC: u64 = 19;

pub(super) fn snapped_rect(rect: Rect) -> Rect {
    let x = rect.x.round();
    let y = rect.y.round();
    Rect::new(
        x,
        y,
        (rect.right().round() - x).max(0.0),
        (rect.bottom().round() - y).max(0.0),
    )
}

pub(super) fn adjust_unit(
    value: f32,
    interaction: &Interaction,
    delta: f32,
    travel: f32,
    default: f32,
) -> Option<f32> {
    let mut next = if interaction.double_clicked {
        default
    } else {
        value + delta / travel.max(1.0)
    };
    next += interaction.wheel
        * if interaction.modifiers.shift {
            FINE_WHEEL_STEP
        } else {
            WHEEL_STEP
        };
    let next = next.clamp(0.0, 1.0);
    (next != value).then_some(next)
}

pub(super) fn response_from_interaction(
    interaction: Interaction,
    changed: Option<f32>,
) -> Response {
    Response {
        hovered: interaction.hovered,
        active: interaction.active,
        clicked: interaction.clicked,
        drag_started: interaction.pressed,
        drag_ended: interaction.released,
        drag_cancelled: interaction.cancelled,
        double_clicked: interaction.double_clicked,
        changed,
    }
}

pub(super) fn latest_press_modifiers(ui: &Ui) -> Modifiers {
    ui.events()
        .iter()
        .rev()
        .find_map(|event| match event {
            crate::Event::PointerPressed { modifiers, .. }
            | crate::Event::ButtonPressed { modifiers, .. } => Some(*modifiers),
            _ => None,
        })
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug)]
pub(super) struct StripShellStyle {
    pub bg_top: Color,
    pub bg_bottom: Color,
    pub border: Color,
    pub left_group_stripe: Option<Color>,
}

/// Draws a Dia-inspired floating mixer strip card (10px radius, ambient shadow, top specular catch,
/// and 3px rounded pill track-color accent bar).
pub(super) fn draw_strip_shell(
    ui: &mut Ui,
    outer: Rect,
    color_bar: Rect,
    strip_color: Color,
    selected: bool,
    style: StripShellStyle,
) {
    let theme = ui.theme().clone();
    let p = theme.palette;
    let dark = theme.is_dark();
    let radius = theme.radius(10.0);
    let shape = snapped_rect(outer);
    let scene = ui.scene();

    // Soft floating card drop shadow.
    scene.push(Command::Shadow {
        rect: shape,
        radius,
        blur: if dark { 12.0 } else { 8.0 },
        spread: 0.0,
        offset: Point::new(0.0, if dark { 3.0 } else { 2.0 }),
        color: p.shadow.with_alpha(if dark { 0.42 } else { 0.07 }),
    });
    if selected {
        scene.push(Command::Shadow {
            rect: shape,
            radius,
            blur: 6.0,
            spread: 1.0,
            offset: Point::new(0.0, 0.0),
            color: p
                .accent_selection
                .with_alpha(if dark { 0.30 } else { 0.16 }),
        });
    }

    let (top, bottom) = match theme.craft {
        ControlCraft::SeaGlass => (
            style.bg_top.with_alpha(0.92),
            style.bg_bottom.with_alpha(0.90),
        ),
        ControlCraft::MoonlitGlass => (
            style.bg_top.with_alpha(0.96),
            style.bg_bottom.with_alpha(0.95),
        ),
        _ => (style.bg_top, style.bg_bottom),
    };
    scene.push(Command::Gradient {
        rect: shape,
        radius,
        top,
        bottom,
    });

    // Subtle top rim specular light catch.
    if shape.width > radius * 2.0 + 4.0 {
        scene.push(Command::Rect {
            rect: Rect::new(
                shape.x + radius,
                shape.y + 0.5,
                shape.width - radius * 2.0,
                1.0,
            ),
            radius: 0.0,
            color: p.highlight.with_alpha(if dark { 0.10 } else { 0.72 }),
        });
    }

    // Sleek 3px tall rounded pill track-color bar nestled cleanly inside top edge.
    let pill_h = color_bar.height.max(3.0);
    let pill_inset = (radius * 0.85).min(shape.width * 0.22);
    let pill_w = (shape.width - pill_inset * 2.0).max(4.0);
    scene.push(Command::Rect {
        rect: Rect::new(shape.x + pill_inset, shape.y + 2.0, pill_w, pill_h),
        radius: pill_h * 0.5,
        color: strip_color,
    });

    if let Some(stripe_color) = style.left_group_stripe {
        let stripe_h = (shape.height - radius * 2.0).max(4.0);
        scene.push(Command::Rect {
            rect: Rect::new(shape.x + 1.0, shape.y + radius, 2.0, stripe_h),
            radius: 1.0,
            color: stripe_color.with_alpha(0.75),
        });
    }

    let outline_color = if selected {
        p.accent_selection
    } else {
        style.border.with_alpha(if dark { 0.52 } else { 0.65 })
    };
    let outline_width = if selected { 1.5 } else { 1.0 };
    scene.push(Command::Outline {
        rect: shape,
        radius,
        width: outline_width,
        color: outline_color,
    });
}

/// Draws a vector fold chevron (`down` = expanded, `right` = collapsed) with zero font dependencies.
fn draw_fold_chevron(ui: &mut Ui, rect: Rect, folded: bool, color: Color) {
    let c = rect.center();
    let r = 3.2;
    let points = if folded {
        vec![
            Point::new(c.x - r * 0.5, c.y - r),
            Point::new(c.x + r * 0.9, c.y),
            Point::new(c.x - r * 0.5, c.y + r),
        ]
    } else {
        vec![
            Point::new(c.x - r, c.y - r * 0.5),
            Point::new(c.x + r, c.y - r * 0.5),
            Point::new(c.x, c.y + r * 0.9),
        ]
    };
    ui.scene().push(Command::Polygon { points, color });
}

/// Draws a crisp text-labeled badge pill (mandatory text label alongside color per D31).
pub(super) fn draw_kind_badge(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    fill: Color,
    text_color: Color,
) {
    if rect.width < 8.0 || rect.height < 8.0 {
        return;
    }
    let radius = ui.theme().material.scaled_radius(ui.theme().radii.mark);
    ui.scene().push(Command::Rect {
        rect: snapped_rect(rect),
        radius,
        color: fill,
    });
    ui.label(
        inset(rect, 2.0, 0.0),
        label,
        TEXT_10.medium(),
        text_color,
        Align::Center,
    );
}

/// Draws a PDC latency chip (`ms` / `smp`) in tabular mono, amber-tinted when constrained.
pub(super) fn draw_pdc_chip(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    latency: &super::model::PdcLatency,
    compact: bool,
) {
    let Some(text) = format_pdc_badge(latency, compact) else {
        return;
    };
    let hit = ui.interact(id, rect);
    let theme = ui.theme().clone();
    let p = theme.palette;
    let radius = theme.radius(4.0);
    let (bg, ink) = if latency.constrained {
        (p.latency_warn.with_alpha(0.20), p.latency_warn)
    } else {
        (p.shell_inset, p.latency_ok)
    };
    ui.scene().push(Command::Rect {
        rect: snapped_rect(rect),
        radius,
        color: bg,
    });
    ui.label(
        inset(rect, 2.0, 0.0),
        &text,
        TEXT_10.mono().tabular(),
        ink,
        Align::End,
    );
    if hit.hovered {
        ui.hint(&format_pdc_detail(latency));
    }
}

/// Draws a sculpted tactile rounded toggle pill button (Mute/Solo/Arm/Monitor/Cue/Dim/Mono).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_pill_toggle(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    label: &str,
    on: bool,
    enabled: bool,
    active_fill: Color,
    use_slop: bool,
) -> Interaction {
    let theme = ui.theme().clone();
    let p = theme.palette;
    let dark = theme.is_dark();
    let radius = theme.radius(5.0);
    let shape = snapped_rect(rect);

    if !enabled {
        ui.scene().push(Command::Rect {
            rect: shape,
            radius,
            color: p.surface_panel.with_alpha(if dark { 0.62 } else { 0.72 }),
        });
        ui.scene().push(Command::Outline {
            rect: shape,
            radius,
            width: 1.0,
            color: p.border_subtle.with_alpha(0.45),
        });
        ui.label(shape, label, TEXT_10, p.text_disabled, Align::Center);
        return Interaction::default();
    }

    let hit = if use_slop {
        ui.interact_with_slop(id, rect, MIN_HIT_SLOP)
    } else {
        ui.interact(id, rect)
    };
    let ink = if on {
        let hovered_fill = if hit.hovered {
            active_fill.mix(p.highlight, 0.14)
        } else {
            active_fill
        };
        let ink = best_text_on(
            hovered_fill,
            Color::rgb(0xFF, 0xFF, 0xFF),
            Color::rgb(0x0E, 0x12, 0x18),
        );
        let scene = ui.scene();
        scene.push(Command::Shadow {
            rect: shape,
            radius,
            blur: if dark { 6.0 } else { 4.0 },
            spread: 0.0,
            offset: Point::new(0.0, 0.0),
            color: active_fill.with_alpha(if dark { 0.36 } else { 0.20 }),
        });
        scene.push(Command::Gradient {
            rect: shape,
            radius,
            top: hovered_fill.mix(p.highlight, 0.15),
            bottom: hovered_fill.mix(p.shadow, 0.08),
        });
        if shape.width > radius * 2.0 + 2.0 {
            scene.push(Command::Rect {
                rect: Rect::new(
                    shape.x + radius,
                    shape.y + 0.5,
                    shape.width - radius * 2.0,
                    1.0,
                ),
                radius: 0.0,
                color: p.highlight.with_alpha(if dark { 0.25 } else { 0.34 }),
            });
        }
        scene.push(Command::Outline {
            rect: shape,
            radius,
            width: 1.0,
            color: hovered_fill.mix(p.shadow, if dark { 0.22 } else { 0.16 }),
        });
        ink
    } else {
        let hover_amt = if hit.active {
            0.9
        } else if hit.hovered {
            0.6
        } else {
            0.0
        };
        tactile_pill(ui.scene(), shape, radius, false, hover_amt, &theme);
        if hit.hovered || hit.active {
            p.text_primary
        } else {
            p.text_secondary
        }
    };
    ui.label(
        inset(shape, 2.0, 0.0),
        label,
        TEXT_11.medium(),
        ink,
        Align::Center,
    );
    hit
}

/// Draws the Inserts rack for a channel or master strip (bypass dot, bypass strikethrough, `+` add).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_insert_rack(
    ui: &mut Ui,
    strip_id: WidgetId,
    track: MixerTrackKey,
    section: Rect,
    slots: &[InsertSlotLayout],
    add_rect: Option<Rect>,
    inserts: &[InsertSlotView],
    compact: bool,
    actions: &mut Vec<MixerConsoleAction>,
) {
    if section.width <= 0.0 || section.height <= 0.0 {
        return;
    }
    let theme = ui.theme().clone();
    let p = theme.palette;
    let dark = theme.is_dark();
    let radius = theme.radius(5.0);

    if inserts.is_empty() {
        let empty_h = add_rect.map_or(section.height, |a| (a.y - section.y).max(0.0));
        if empty_h >= 12.0 {
            ui.label(
                Rect::new(section.x, section.y, section.width, empty_h),
                if compact { "No ins" } else { "No inserts" },
                TEXT_10,
                p.text_disabled,
                Align::Center,
            );
        }
    }

    let overflow = inserts.len().saturating_sub(slots.len());
    for (idx, (slot_layout, insert)) in slots.iter().zip(inserts.iter()).enumerate() {
        let row_shape = snapped_rect(slot_layout.row);
        let bypass_id = strip_id.child(ROLE_INSERT_BYPASS).keyed(insert.device.0);
        let slot_id = strip_id.child(ROLE_INSERT_SLOT).keyed(insert.device.0);

        let bypass_hit = ui.interact(bypass_id, slot_layout.bypass);
        let slot_hit = ui.interact(slot_id, slot_layout.label);

        if bypass_hit.clicked {
            actions.push(MixerConsoleAction::ToggleInsertBypass {
                track,
                device: insert.device,
            });
        } else if slot_hit.clicked {
            if slot_hit.modifiers.alt {
                actions.push(MixerConsoleAction::ToggleInsertBypass {
                    track,
                    device: insert.device,
                });
            } else {
                actions.push(MixerConsoleAction::OpenInsert {
                    track,
                    device: insert.device,
                });
            }
        }

        let well_bg = if insert.bypassed {
            p.shell_inset.mix(p.surface_panel, 0.50)
        } else if slot_hit.hovered || bypass_hit.hovered {
            p.surface_hover
        } else {
            p.shell_inset.with_alpha(if dark { 0.82 } else { 0.88 })
        };
        let border = if insert.active {
            p.accent_selection
        } else {
            p.border_subtle.with_alpha(0.60)
        };
        ui.scene().push(Command::Rect {
            rect: row_shape,
            radius,
            color: well_bg,
        });
        ui.scene().push(Command::Outline {
            rect: row_shape,
            radius,
            width: 1.0,
            color: border,
        });

        let dot_center = slot_layout.bypass.center();
        if insert.bypassed {
            ui.scene().push(Command::Outline {
                rect: Rect::new(dot_center.x - 2.5, dot_center.y - 2.5, 5.0, 5.0),
                radius: 2.5,
                width: 1.0,
                color: p.text_disabled,
            });
        } else {
            ui.scene().push(Command::Shadow {
                rect: Rect::new(dot_center.x - 2.5, dot_center.y - 2.5, 5.0, 5.0),
                radius: 2.5,
                blur: 4.0,
                spread: 0.5,
                offset: Point::new(0.0, 0.0),
                color: p.accent_run.with_alpha(if dark { 0.58 } else { 0.35 }),
            });
            ui.scene().push(Command::Circle {
                center: dot_center,
                radius: 2.5,
                color: p.accent_run,
            });
        }

        let is_last = idx + 1 == slots.len();
        let text = if is_last && overflow > 0 {
            format!("{} +{}", insert.name, overflow)
        } else if !compact {
            if let Some(lat) = insert
                .latency
                .as_ref()
                .and_then(|l| format_pdc_badge(l, true))
            {
                format!("{} {lat}", insert.name)
            } else {
                insert.name.clone()
            }
        } else {
            insert.name.clone()
        };

        let ink = if insert.bypassed {
            p.text_muted
        } else {
            p.text_primary
        };
        let label_rect = inset(slot_layout.label, 2.0, 0.0);
        ui.label(label_rect, &text, TEXT_10, ink, Align::Start);

        if insert.bypassed && label_rect.width >= 4.0 {
            let strike_y = label_rect.center().y.round();
            ui.scene().push(Command::Line {
                from: Point::new(label_rect.x, strike_y),
                to: Point::new(label_rect.right(), strike_y),
                width: 1.0,
                color: p.text_muted,
            });
        }

        if slot_hit.hovered || bypass_hit.hovered {
            let state_word = if insert.bypassed {
                "Bypassed"
            } else {
                "Active"
            };
            ui.hint(&format!(
                "Insert: {} ({state_word}) - Click to open, Alt+Click or dot to bypass",
                insert.name
            ));
        }
    }

    if let Some(add) = add_rect {
        let add_id = strip_id.child(ROLE_ADD_INSERT);
        let hit = ui.interact(add_id, add);
        if hit.clicked {
            actions.push(MixerConsoleAction::AddInsert { track });
        }
        let shape = snapped_rect(add);
        let fill = if hit.hovered {
            p.surface_hover
        } else {
            p.surface_panel
        };
        ui.scene().push(Command::Rect {
            rect: shape,
            radius,
            color: fill,
        });
        ui.scene().push(Command::Outline {
            rect: shape,
            radius,
            width: 1.0,
            color: p.border_subtle,
        });
        let label = if overflow > 0 {
            format!("+ ({} more)", overflow)
        } else if compact {
            "+".to_owned()
        } else {
            "+ Insert".to_owned()
        };
        ui.label(shape, &label, TEXT_10, p.text_secondary, Align::Center);
    }
}

/// Draws the dynamic N-Sends section (pre/post tap toggle, draggable level bar, enable toggle, `+`).
#[allow(clippy::too_many_arguments)]
fn draw_sends_rack(
    ui: &mut Ui,
    strip_id: WidgetId,
    track: MixerTrackKey,
    section: Rect,
    rows: &[SendRowLayout],
    add_rect: Option<Rect>,
    sends: &[SendSlotView],
    compact: bool,
    state: &mut MixerConsoleState,
    actions: &mut Vec<MixerConsoleAction>,
) {
    if section.width <= 0.0 || section.height <= 0.0 {
        return;
    }
    let theme = ui.theme().clone();
    let p = theme.palette;
    let dark = theme.is_dark();
    let radius = theme.radius(5.0);

    // Allow paging through N sends via wheel when sends.len() exceeds visible slots.
    let max_offset = sends.len().saturating_sub(rows.len());
    let mut offset = state.send_offset(track).min(max_offset);
    if max_offset > 0 {
        let wheel = ui.wheel_over(section);
        if wheel < 0.0 {
            offset = (offset + 1).min(max_offset);
            state.set_send_offset(track, offset);
        } else if wheel > 0.0 {
            offset = offset.saturating_sub(1);
            state.set_send_offset(track, offset);
        }
    }

    for (row_layout, send) in rows.iter().zip(sends.iter().skip(offset)) {
        let tap_id = strip_id.child(ROLE_SEND_TAP).keyed(send.target.0);
        let level_id = strip_id.child(ROLE_SEND_LEVEL).keyed(send.target.0);
        let enable_id = strip_id.child(ROLE_SEND_ENABLE).keyed(send.target.0);

        let tap_hit = ui.interact(tap_id, row_layout.tap);
        if tap_hit.clicked {
            actions.push(MixerConsoleAction::ToggleSendTap {
                track,
                target: send.target,
            });
        }
        let (tap_bg, tap_ink) = match send.tap {
            SendTap::PreFader => {
                let bg = p.accent_info;
                let ink = best_text_on(
                    bg,
                    Color::rgb(0xFF, 0xFF, 0xFF),
                    Color::rgb(0x0E, 0x12, 0x18),
                );
                (bg, ink)
            }
            SendTap::PostFader => (
                if tap_hit.hovered {
                    p.surface_hover
                } else {
                    p.surface_active
                },
                p.text_secondary,
            ),
        };
        ui.scene().push(Command::Rect {
            rect: snapped_rect(row_layout.tap),
            radius,
            color: tap_bg,
        });
        ui.label(
            row_layout.tap,
            if compact {
                send.tap.short_label()
            } else {
                send.tap.label()
            },
            TEXT_10.medium(),
            tap_ink,
            Align::Center,
        );

        let current_unit = segmented_gain_to_unit(send.gain);
        let level_hit = ui.interact(level_id, row_layout.level);
        if level_hit.clicked && level_hit.modifiers.alt {
            actions.push(MixerConsoleAction::ToggleSendTap {
                track,
                target: send.target,
            });
        }
        let delta = if level_hit.drag.x.abs() >= level_hit.drag.y.abs() {
            level_hit.drag.x
        } else {
            -level_hit.drag.y
        };
        let changed = if level_hit.modifiers.alt && level_hit.clicked {
            None
        } else {
            adjust_unit(
                current_unit,
                &level_hit,
                delta,
                row_layout.level.width.max(48.0),
                0.0,
            )
        };
        let reply = response_from_interaction(level_hit, changed);
        for (phase, unit) in grip_steps(
            &mut state.held,
            ConsoleControl::Send(track, send.target),
            current_unit,
            &reply,
        ) {
            actions.push(MixerConsoleAction::SetSendGain {
                track,
                target: send.target,
                gain: segmented_unit_to_gain(unit),
                phase,
            });
        }
        let shown_unit = changed.unwrap_or(current_unit);
        let shown_gain = segmented_unit_to_gain(shown_unit);

        let bar_rect = snapped_rect(row_layout.level);
        ui.scene().push(Command::Rect {
            rect: bar_rect,
            radius,
            color: p.shell_inset,
        });
        let fill_w = (shown_unit * bar_rect.width).clamp(0.0, bar_rect.width);
        if fill_w > 0.5 {
            let fill_alpha = if send.enabled { 0.42 } else { 0.16 };
            ui.scene().push(Command::Rect {
                rect: Rect::new(bar_rect.x, bar_rect.y, fill_w, bar_rect.height),
                radius,
                color: send.target_color.with_alpha(fill_alpha),
            });
            ui.scene().push(Command::Rect {
                rect: Rect::new(
                    (bar_rect.x + fill_w - 2.0).max(bar_rect.x),
                    bar_rect.y,
                    2.0_f32.min(fill_w),
                    bar_rect.height,
                ),
                radius: 0.0,
                color: if send.enabled {
                    send.target_color
                } else {
                    p.text_disabled
                },
            });
        }
        ui.scene().push(Command::Outline {
            rect: bar_rect,
            radius,
            width: 1.0,
            color: if level_hit.hovered || level_hit.active {
                p.border_strong
            } else {
                p.border_subtle
            },
        });
        let label_ink = if send.enabled {
            p.text_primary
        } else {
            p.text_disabled
        };
        let text_area = inset(bar_rect, 3.0, 0.0);
        if level_hit.active || level_hit.hovered {
            ui.label(
                text_area,
                &format_gain_db_short(shown_gain),
                TEXT_10.mono().tabular(),
                label_ink,
                Align::Center,
            );
            ui.hint(&format!(
                "Send -> {} ({}, {}) - Drag level, Double-click reset, Alt+Click Pre/Post",
                send.target_name,
                send.tap.label(),
                format_gain_db_tabular(shown_gain),
            ));
        } else {
            ui.label(
                text_area,
                &send.target_name,
                TEXT_10,
                label_ink,
                Align::Start,
            );
        }

        let en_hit = ui.interact(enable_id, row_layout.enable);
        if en_hit.clicked {
            actions.push(MixerConsoleAction::ToggleSendEnabled {
                track,
                target: send.target,
            });
        }
        let dot_c = row_layout.enable.center();
        if send.enabled {
            ui.scene().push(Command::Shadow {
                rect: Rect::new(dot_c.x - 2.5, dot_c.y - 2.5, 5.0, 5.0),
                radius: 2.5,
                blur: 4.0,
                spread: 0.5,
                offset: Point::new(0.0, 0.0),
                color: send.target_color.with_alpha(if dark { 0.55 } else { 0.30 }),
            });
            ui.scene().push(Command::Circle {
                center: dot_c,
                radius: 2.5,
                color: send.target_color,
            });
        } else {
            ui.scene().push(Command::Outline {
                rect: Rect::new(dot_c.x - 2.5, dot_c.y - 2.5, 5.0, 5.0),
                radius: 2.5,
                width: 1.0,
                color: p.text_disabled,
            });
        }
    }

    if let Some(add) = add_rect {
        let add_id = strip_id.child(ROLE_ADD_SEND);
        let hit = ui.interact(add_id, add);
        if hit.clicked {
            actions.push(MixerConsoleAction::AddSend { track });
        }
        let shape = snapped_rect(add);
        ui.scene().push(Command::Rect {
            rect: shape,
            radius,
            color: if hit.hovered {
                p.surface_hover
            } else {
                p.surface_panel
            },
        });
        ui.scene().push(Command::Outline {
            rect: shape,
            radius,
            width: 1.0,
            color: p.border_subtle,
        });
        let label = if max_offset > 0 {
            format!("+ Send ({}/{})", offset + rows.len(), sends.len())
        } else if compact {
            "+ Snd".to_owned()
        } else {
            "+ Send".to_owned()
        };
        ui.label(shape, &label, TEXT_10, p.text_secondary, Align::Center);
    }
}

/// Draws a commercial segmented-dB vertical hardware fader (`-60/-24/-6/0/+6 dB`, double-click 0 dB reset).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_segmented_fader(
    ui: &mut Ui,
    id: WidgetId,
    fader_rect: Rect,
    track_rect: Rect,
    readout_rect: Rect,
    gain: f32,
    accent: Color,
    compact: bool,
) -> (Response, f32) {
    let theme = ui.theme().clone();
    let p = theme.palette;
    let dark = theme.is_dark();
    let unit = segmented_gain_to_unit(gain);
    let hit = ui.interact(id, fader_rect);
    let changed = adjust_unit(
        unit,
        &hit,
        -hit.drag.y,
        track_rect.height.max(1.0),
        FADER_UNITY_UNIT,
    );
    let reply = response_from_interaction(hit, changed);
    let shown_unit = changed.unwrap_or(unit);
    let shown_gain = segmented_unit_to_gain(shown_unit);

    if track_rect.height >= 8.0 && track_rect.width >= 10.0 {
        const SCALE_GUTTER: f32 = 20.0;
        const SCALE_GAP: f32 = 6.0;
        let cap_w: f32 =
            (if compact { 18.0_f32 } else { 22.0_f32 }).min(fader_rect.width.max(12.0));
        let cap_h: f32 = 12.0_f32.min((track_rect.height * 0.25).max(10.0));
        let half_cap = cap_w * 0.5;
        let show_labels = !compact && track_rect.width >= SCALE_GUTTER + SCALE_GAP + cap_w;
        let center_x = if show_labels {
            let min_cx = track_rect.x + SCALE_GUTTER + SCALE_GAP + half_cap;
            let max_cx = (track_rect.right() - half_cap).max(min_cx);
            let ideal = track_rect.x
                + SCALE_GUTTER
                + SCALE_GAP
                + (track_rect.width - SCALE_GUTTER - SCALE_GAP) * 0.5;
            ideal.clamp(min_cx, max_cx).round()
        } else {
            track_rect.center().x.round()
        };
        let thumb_left = (center_x - half_cap).round();

        // Crisp scale marks + highlighted 0 dB unity detent notch.
        for &mark_db in &FADER_SCALE_MARKS_DB {
            let mark_u = segmented_db_to_unit(mark_db);
            let y = (track_rect.bottom() - mark_u * track_rect.height).round();
            let is_unity = mark_db.abs() < 0.01;
            let tick_half = if is_unity {
                half_cap
            } else {
                (half_cap - 2.5).max(5.0)
            };
            let tick_color = if is_unity {
                p.accent_selection.mix(p.text_primary, 0.35)
            } else {
                p.border_strong.with_alpha(if dark { 0.65 } else { 0.72 })
            };
            ui.scene().push(Command::Line {
                from: Point::new((center_x - tick_half).max(track_rect.x), y),
                to: Point::new((center_x + tick_half).min(track_rect.right()), y),
                width: if is_unity { 1.5 } else { 1.0 },
                color: tick_color,
            });
            if show_labels && matches!(mark_db as i32, -24 | -6 | 0 | 6) {
                let lbl = match mark_db as i32 {
                    6 => "+6",
                    0 => "0",
                    -6 => "-6",
                    -24 => "-24",
                    _ => "",
                };
                let lbl_w = (thumb_left - SCALE_GAP - track_rect.x).max(0.0);
                let lbl_y =
                    (y - 6.0).clamp(fader_rect.y, (fader_rect.bottom() - 12.0).max(fader_rect.y));
                let lbl_rect = Rect::new(track_rect.x, lbl_y, lbl_w, 12.0);
                if lbl_rect.width >= 16.0 {
                    ui.label(
                        lbl_rect,
                        lbl,
                        TEXT_10.mono().tabular(),
                        if is_unity {
                            p.text_primary
                        } else {
                            p.text_muted
                        },
                        Align::End,
                    );
                }
            }
        }

        // Deep recessed dark/inset beveled fader groove.
        let slot = snapped_rect(Rect::new(
            center_x - 2.0,
            track_rect.y,
            4.0,
            track_rect.height,
        ));
        let level_y = track_rect.bottom() - shown_unit * track_rect.height;
        let groove_top = if dark {
            p.shell_inset.mix(p.shadow, 0.52)
        } else {
            p.shell_inset.mix(p.text_primary, 0.14)
        };
        let groove_bot = if dark {
            p.shell_inset.mix(p.shadow, 0.22)
        } else {
            p.shell_inset.mix(p.text_primary, 0.05)
        };
        let scene = ui.scene();
        scene.push(Command::Gradient {
            rect: slot,
            radius: 2.0,
            top: groove_top,
            bottom: groove_bot,
        });
        scene.push(Command::Outline {
            rect: slot,
            radius: 2.0,
            width: 1.0,
            color: if dark {
                p.shadow.with_alpha(0.75)
            } else {
                p.border_strong.with_alpha(0.55)
            },
        });
        if slot.bottom() > level_y + 1.0 {
            scene.push(Command::Gradient {
                rect: Rect::new(
                    slot.x + 0.5,
                    level_y,
                    (slot.width - 1.0).max(1.0),
                    (slot.bottom() - level_y - 0.5).max(0.0),
                ),
                radius: 1.5,
                top: accent.mix(p.highlight, if dark { 0.22 } else { 0.14 }),
                bottom: accent.with_alpha(0.84),
            });
        }

        // Sculpted 3D hardware fader cap adapted to theme.craft.
        let thumb = snapped_rect(Rect::new(
            center_x - half_cap,
            level_y - cap_h * 0.5,
            cap_w,
            cap_h,
        ));
        let cap_r = theme.radius(3.5).min(4.0);
        scene.push(Command::Shadow {
            rect: thumb,
            radius: cap_r,
            blur: if dark { 7.0 } else { 5.0 },
            spread: 0.0,
            offset: Point::new(0.0, 2.0),
            color: p.shadow.with_alpha(if dark { 0.58 } else { 0.22 }),
        });
        let hover_mix = if hit.active {
            0.55
        } else if hit.hovered {
            0.35
        } else {
            0.0
        };
        let (cap_top, cap_bot, cap_rim, cap_border) = match theme.craft {
            ControlCraft::ArchitecturalPaper => (
                p.raised_top
                    .mix(p.highlight, 0.28)
                    .mix(p.surface_hover, hover_mix),
                p.raised_bottom
                    .mix(p.border_subtle, 0.22)
                    .mix(p.surface_hover, hover_mix * 0.7),
                p.highlight.with_alpha(0.92),
                p.border_strong.with_alpha(0.65),
            ),
            ControlCraft::MoonlitGlass => (
                p.raised_top
                    .mix(p.highlight, 0.14)
                    .mix(p.accent_selection, hover_mix * 0.22),
                p.raised_bottom.mix(p.shadow, 0.28),
                p.highlight.with_alpha(0.22),
                p.border_strong.with_alpha(0.75),
            ),
            ControlCraft::OrganicBotanical => (
                p.raised_top
                    .mix(p.highlight, 0.22)
                    .mix(p.surface_hover, hover_mix),
                p.raised_bottom.mix(p.border_subtle, 0.28),
                p.highlight.with_alpha(0.78),
                p.border_strong.with_alpha(0.62),
            ),
            ControlCraft::SeaGlass => (
                p.raised_top
                    .mix(p.highlight, 0.18)
                    .mix(p.accent_selection, hover_mix * 0.22),
                p.raised_bottom.mix(p.shadow, 0.22),
                p.highlight.with_alpha(0.26),
                p.border_strong.with_alpha(0.72),
            ),
            ControlCraft::AnodizedAluminum => (
                p.raised_top
                    .mix(p.highlight, 0.32)
                    .mix(p.surface_hover, hover_mix * 0.6),
                p.raised_bottom.mix(p.shadow, 0.26),
                p.highlight.with_alpha(0.45),
                p.border_strong.with_alpha(0.85),
            ),
        };
        scene.push(Command::Gradient {
            rect: thumb,
            radius: cap_r,
            top: cap_top,
            bottom: cap_bot,
        });
        if thumb.width > cap_r * 2.0 + 2.0 {
            scene.push(Command::Rect {
                rect: Rect::new(
                    thumb.x + cap_r,
                    thumb.y + 0.5,
                    thumb.width - cap_r * 2.0,
                    1.0,
                ),
                radius: 0.0,
                color: cap_rim,
            });
            scene.push(Command::Rect {
                rect: Rect::new(
                    thumb.x + cap_r,
                    thumb.bottom() - 1.5,
                    thumb.width - cap_r * 2.0,
                    1.0,
                ),
                radius: 0.0,
                color: p.shadow.with_alpha(if dark { 0.45 } else { 0.14 }),
            });
        }
        if thumb.width >= 14.0 && thumb.height >= 11.0 {
            let ridge_color = if dark {
                p.shadow.with_alpha(0.48)
            } else {
                p.border_strong.with_alpha(0.32)
            };
            for ry in [thumb.y + 2.5, thumb.bottom() - 3.5] {
                scene.push(Command::Rect {
                    rect: Rect::new(thumb.x + 4.0, ry, thumb.width - 8.0, 1.0),
                    radius: 0.0,
                    color: ridge_color,
                });
            }
        }
        scene.push(Command::Rect {
            rect: Rect::new(
                thumb.x + 3.0,
                thumb.center().y - 0.75,
                (thumb.width - 6.0).max(0.0),
                1.5,
            ),
            radius: 0.5,
            color: if hit.active {
                accent
            } else {
                p.text_primary.with_alpha(0.88)
            },
        });
        scene.push(Command::Outline {
            rect: thumb,
            radius: cap_r,
            width: 1.0,
            color: if hit.active {
                p.accent_selection
            } else {
                cap_border
            },
        });
    }

    if readout_rect.height >= 10.0 {
        let capsule = snapped_rect(inset(readout_rect, 1.0, 1.0));
        if capsule.width >= 24.0 && capsule.height >= 11.0 {
            let r_cap = theme.radius(3.5);
            let scene = ui.scene();
            scene.push(Command::Rect {
                rect: capsule,
                radius: r_cap,
                color: p.shell_inset.with_alpha(if dark { 0.72 } else { 0.78 }),
            });
            scene.push(Command::Outline {
                rect: capsule,
                radius: r_cap,
                width: 1.0,
                color: if hit.active || hit.hovered {
                    p.accent_selection.with_alpha(0.55)
                } else {
                    p.border_subtle.with_alpha(0.50)
                },
            });
        }
        let readout = if compact {
            format_gain_db_short(shown_gain)
        } else {
            format_gain_db_tabular(shown_gain)
        };
        let ink = if hit.active || hit.hovered {
            p.text_primary
        } else {
            p.text_secondary
        };
        ui.label(
            readout_rect,
            &readout,
            TEXT_10.mono().tabular(),
            ink,
            Align::Center,
        );
    }

    if hit.hovered || hit.active {
        ui.hint(&format!(
            "Level: {} (Double-click resets to 0.0 dB, Shift for fine)",
            format_gain_db_tabular(shown_gain)
        ));
    }

    (reply, shown_gain)
}

/// Draws a real-telemetry Segmented Gradient Studio LED Meter (ZERO fake random levels).
/// Also registers a high-frequency `TelemetrySlotKind::MeterVertical` slot with `Ui`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_console_meter(
    ui: &mut Ui,
    clip_id: WidgetId,
    track: MixerTrackKey,
    meter_rect: Rect,
    clip_led_rect: Rect,
    telemetry: Option<MeterTelemetry>,
    state: &mut MixerConsoleState,
    actions: &mut Vec<MixerConsoleAction>,
) {
    if meter_rect.width < 2.0 || meter_rect.height < 4.0 {
        return;
    }
    ui.register_telemetry_slot(
        SlotId::new(track.0),
        meter_rect,
        TelemetrySlotKind::MeterVertical,
    );

    let theme = ui.theme().clone();
    let p = theme.palette;
    let c = theme.components;
    let dark = theme.is_dark();
    let snapped = snapped_rect(meter_rect);
    let gap = if snapped.width >= 10.0 { 2.0 } else { 1.0 };
    let bar_w = ((snapped.width - gap) * 0.5).floor().max(1.0);
    let bars = [
        Rect::new(snapped.x, snapped.y, bar_w, snapped.height),
        Rect::new(snapped.x + bar_w + gap, snapped.y, bar_w, snapped.height),
    ];

    let well_fill = if dark {
        p.shell_inset.mix(p.shadow, 0.42)
    } else {
        p.shell_inset.mix(p.text_primary, 0.08)
    };
    let well_rim = p.border_subtle.with_alpha(if dark { 0.58 } else { 0.65 });

    if clip_led_rect.height >= 3.0 && clip_led_rect.width >= 4.0 {
        let clip_hit = ui.interact(clip_id, clip_led_rect);
        if clip_hit.clicked {
            state.clear_peak_hold(track);
            actions.push(MixerConsoleAction::ClearClip(track));
        }
        let led_snap = snapped_rect(clip_led_rect);
        let led_w = ((led_snap.width - gap) * 0.5).floor().max(1.0);
        for ch in 0..2 {
            let led = Rect::new(
                led_snap.x + ch as f32 * (led_w + gap),
                led_snap.y,
                led_w,
                led_snap.height,
            );
            let lit = telemetry.is_some_and(|m| m.channel_clipped(ch));
            if telemetry.is_some() {
                if lit {
                    ui.scene().push(Command::Shadow {
                        rect: led,
                        radius: 2.0,
                        blur: 5.0,
                        spread: 0.5,
                        offset: Point::new(0.0, 0.0),
                        color: c.meter_clip.with_alpha(0.55),
                    });
                    ui.scene().push(Command::Rect {
                        rect: led,
                        radius: 2.0,
                        color: c.meter_clip,
                    });
                } else {
                    ui.scene().push(Command::Rect {
                        rect: led,
                        radius: 2.0,
                        color: well_fill,
                    });
                    ui.scene().push(Command::Outline {
                        rect: led,
                        radius: 2.0,
                        width: 1.0,
                        color: well_rim,
                    });
                }
            } else {
                // Strictly Outline-only when no telemetry is present.
                ui.scene().push(Command::Outline {
                    rect: led,
                    radius: 2.0,
                    width: 1.0,
                    color: p.border_subtle.with_alpha(0.85),
                });
            }
        }
    }

    // No telemetry: draw outlined empty wells (silent/no telemetry, NEVER fabricated!)
    let Some(m) = telemetry else {
        for bar in bars {
            ui.scene().push(Command::Outline {
                rect: bar,
                radius: 2.0,
                width: 1.0,
                color: p.border_subtle.with_alpha(0.85),
            });
        }
        return;
    };

    let now = ui.now();
    let hold_db = state.resolve_peak_hold(track, &m, now);
    let mid_u = segmented_db_to_unit(-6.0);
    let high_u = segmented_db_to_unit(0.0);
    let unlit_led = if dark {
        p.border_subtle.with_alpha(0.22)
    } else {
        p.border_strong.with_alpha(0.18)
    };
    const CELL_H: f32 = 2.5;
    const CELL_GAP: f32 = 1.0;
    const CELL_STEP: f32 = CELL_H + CELL_GAP;

    for (ch, bar) in bars.into_iter().enumerate() {
        let scene = ui.scene();
        scene.push(Command::Rect {
            rect: bar,
            radius: 2.0,
            color: well_fill,
        });
        scene.push(Command::Outline {
            rect: bar,
            radius: 2.0,
            width: 1.0,
            color: well_rim,
        });

        let peak_db = m.peak_db[ch];
        let peak_u = if peak_db.is_finite() && peak_db > FADER_MIN_DB {
            segmented_db_to_unit(peak_db)
        } else {
            0.0
        };
        let rms_u = m.rms_db.and_then(|rms| {
            let v = rms[ch];
            (v.is_finite() && v > FADER_MIN_DB).then(|| segmented_db_to_unit(v))
        });
        let has_rms = rms_u.is_some();

        let span = (bar.height - 2.0).max(0.0);
        let pad_x = if bar.width >= 4.0 { 1.0 } else { 0.0 };
        let cell_w = (bar.width - pad_x * 2.0).max(1.0);
        if span >= 2.0 {
            let count = ((span + CELL_GAP) / CELL_STEP).floor().max(1.0) as usize;
            for idx in 0..count {
                let offset = idx as f32 * CELL_STEP;
                let h = CELL_H.min((span - offset).max(0.0));
                if h < 0.75 {
                    break;
                }
                let start_u = offset / span;
                let mid_cell = ((offset + h * 0.5) / span).clamp(0.0, 1.0);
                let cell_rect =
                    Rect::new(bar.x + pad_x, bar.bottom() - 1.0 - offset - h, cell_w, h);
                let color = if rms_u.is_some_and(|ru| start_u < ru) {
                    console_led_color(
                        mid_cell,
                        mid_u,
                        high_u,
                        c.meter_low,
                        c.meter_mid,
                        c.meter_high,
                    )
                } else if start_u < peak_u {
                    let base = console_led_color(
                        mid_cell,
                        mid_u,
                        high_u,
                        c.meter_low,
                        c.meter_mid,
                        c.meter_high,
                    );
                    if has_rms {
                        base.with_alpha(0.55)
                    } else {
                        base
                    }
                } else {
                    unlit_led
                };
                scene.push(Command::Rect {
                    rect: cell_rect,
                    radius: 0.75,
                    color,
                });
            }
        }

        let hold = hold_db[ch];
        if hold.is_finite() && hold > FADER_MIN_DB {
            let hold_u = segmented_db_to_unit(hold);
            let y = (bar.bottom() - hold_u * bar.height).clamp(bar.y, bar.bottom() - 2.0);
            let tick_color = if hold > 0.0 {
                c.meter_clip
            } else if hold > -6.0 {
                c.meter_mid
            } else {
                c.meter_low.mix(p.highlight, if dark { 0.45 } else { 0.20 })
            };
            scene.push(Command::Rect {
                rect: Rect::new(bar.x + pad_x, y.round(), cell_w, 2.0_f32.min(bar.height)),
                radius: 0.5,
                color: tick_color,
            });
        }
    }
}

fn console_led_color(
    frac: f32,
    mid_u: f32,
    high_u: f32,
    low: Color,
    mid: Color,
    high: Color,
) -> Color {
    let low_end = (mid_u * 0.80).max(0.0);
    let mid_end = (mid_u + (high_u - mid_u) * 0.55).min(high_u);
    if frac <= low_end {
        low
    } else if frac < mid_u {
        let t = ((frac - low_end) / (mid_u - low_end).max(1.0e-4)).clamp(0.0, 1.0);
        low.mix(mid, t)
    } else if frac <= mid_end {
        mid
    } else if frac < high_u {
        let t = ((frac - mid_end) / (high_u - mid_end).max(1.0e-4)).clamp(0.0, 1.0);
        mid.mix(high, t)
    } else {
        high
    }
}

/// Draws a theme-aware horizontal bipolar/unipolar scrubber bar (used for Pan, Stereo Width, Cue level).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_inline_bar_control(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    unit: f32,
    default_unit: f32,
    bipolar: bool,
    accent: Color,
    inline_text: Option<&str>,
) -> (Response, f32) {
    let theme = ui.theme().clone();
    let p = theme.palette;
    let dark = theme.is_dark();
    let radius = theme.radius(5.0);
    let hit = ui.interact(id, rect);
    let changed = adjust_unit(
        unit.clamp(0.0, 1.0),
        &hit,
        hit.drag.x,
        rect.width.max(40.0),
        default_unit,
    );
    let reply = response_from_interaction(hit, changed);
    let shown = changed.unwrap_or(unit).clamp(0.0, 1.0);
    let shape = snapped_rect(rect);
    let scene = ui.scene();
    scene.push(Command::Gradient {
        rect: shape,
        radius,
        top: p.shell_inset.mix(p.shadow, if dark { 0.20 } else { 0.05 }),
        bottom: p.shell_inset,
    });
    let origin_x = if bipolar {
        shape.x + shape.width * 0.5
    } else {
        shape.x
    };
    let level_x = shape.x + shown * shape.width;
    let fill_left = origin_x.min(level_x);
    let fill_w = (level_x - origin_x).abs();
    if fill_w > 0.5 {
        scene.push(Command::Gradient {
            rect: Rect::new(fill_left, shape.y, fill_w, shape.height),
            radius,
            top: accent.with_alpha(if dark { 0.52 } else { 0.44 }),
            bottom: accent.with_alpha(if dark { 0.34 } else { 0.30 }),
        });
    }
    let ref_x = (shape.x + default_unit * shape.width).round();
    scene.push(Command::Line {
        from: Point::new(ref_x, shape.y + 1.5),
        to: Point::new(ref_x, shape.bottom() - 1.5),
        width: 1.0,
        color: p.border_strong.with_alpha(0.75),
    });
    scene.push(Command::Rect {
        rect: Rect::new(
            (level_x - 1.5).clamp(shape.x + 0.5, shape.right() - 3.5),
            shape.y + 1.5,
            3.0,
            (shape.height - 3.0).max(0.0),
        ),
        radius: 1.5,
        color: accent.mix(p.highlight, if hit.active { 0.25 } else { 0.10 }),
    });
    scene.push(Command::Outline {
        rect: shape,
        radius,
        width: 1.0,
        color: if hit.active {
            p.accent_selection
        } else if hit.hovered {
            p.border_strong.with_alpha(0.80)
        } else {
            p.border_subtle.with_alpha(0.60)
        },
    });
    if let Some(text) = inline_text {
        ui.label(
            inset(shape, 3.0, 0.0),
            text,
            TEXT_10.mono().tabular(),
            if hit.hovered || hit.active {
                p.text_primary
            } else {
                p.text_secondary
            },
            Align::Center,
        );
    }
    (reply, shown)
}

/// Renders and handles all input for a single commercial channel strip.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_channel_strip(
    ui: &mut Ui,
    rect: Rect,
    strip: &ChannelStripView,
    density: StripDensity,
    sections: SectionVisibility,
    state: &mut MixerConsoleState,
    actions: &mut Vec<MixerConsoleAction>,
) -> ChannelStripLayout {
    let layout = channel_strip_layout(rect, strip, density, sections);
    let compact = density.is_compact();
    let strip_id = CONSOLE.keyed(strip.key.0);
    let p = ui.theme().palette;

    let (bg_top, bg_bottom, border, left_stripe) = if strip.kind.is_group() {
        let tinted = p.surface_panel.mix(strip.color, 0.08);
        (tinted, p.surface_panel, strip.color.with_alpha(0.50), None)
    } else if strip.kind.is_return_like() {
        (p.surface_panel, p.surface_canvas, p.border_strong, None)
    } else if strip.depth > 0 {
        let tint_color = strip.group_color.unwrap_or(strip.color);
        (
            p.raised_top.mix(tint_color, 0.055),
            p.raised_bottom.mix(tint_color, 0.055),
            p.border_subtle,
            Some(tint_color),
        )
    } else {
        (p.raised_top, p.raised_bottom, p.border_subtle, None)
    };

    draw_strip_shell(
        ui,
        layout.outer,
        layout.color_bar,
        strip.color,
        strip.selected,
        StripShellStyle {
            bg_top,
            bg_bottom,
            border,
            left_group_stripe: left_stripe,
        },
    );

    if let Some(fold_rect) = layout.fold_toggle {
        let fold_hit = ui.interact_with_slop(strip_id.child(ROLE_FOLD), fold_rect, MIN_HIT_SLOP);
        draw_fold_chevron(
            ui,
            fold_rect,
            strip.folded,
            if fold_hit.hovered {
                p.text_primary
            } else {
                p.text_secondary
            },
        );
        if fold_hit.clicked {
            actions.push(MixerConsoleAction::ToggleGroupFold(strip.key));
        }
        if fold_hit.hovered {
            let verb = if strip.folded { "Expand" } else { "Collapse" };
            ui.hint(&format!("{verb} group folder '{}'", strip.name));
        }
    }

    let select_hit = ui.interact(strip_id.child(ROLE_SELECT), layout.name);
    if select_hit.clicked {
        actions.push(MixerConsoleAction::Select {
            track: strip.key,
            modifiers: select_hit.modifiers,
        });
    }
    ui.label(
        layout.name,
        &strip.name,
        if compact {
            TEXT_11.medium()
        } else {
            TEXT_12.medium()
        },
        p.text_primary,
        Align::Start,
    );

    let badge_label = if strip.frozen {
        "FROZEN".to_owned()
    } else if strip.kind.is_group() && strip.folded && strip.child_count > 0 {
        format!("G+{}", strip.child_count)
    } else {
        strip.kind.badge().to_owned()
    };
    let (badge_fill, badge_ink) = if strip.frozen {
        (p.accent_info.with_alpha(0.24), p.accent_info)
    } else if strip.kind.is_group() {
        let fill = strip.color.with_alpha(0.24);
        (fill, p.text_primary)
    } else if strip.kind.is_return_like() {
        (p.accent_info.with_alpha(0.20), p.text_primary)
    } else {
        (p.shell_inset, p.text_secondary)
    };
    draw_kind_badge(ui, layout.kind_badge, &badge_label, badge_fill, badge_ink);

    if let (Some(pdc_rect), Some(latency)) = (layout.pdc_chip, strip.latency.as_ref()) {
        draw_pdc_chip(ui, strip_id.child(ROLE_PDC), pdc_rect, latency, compact);
    }

    draw_insert_rack(
        ui,
        strip_id,
        strip.key,
        layout.inserts_section,
        &layout.insert_slots,
        layout.add_insert,
        &strip.inserts,
        compact,
        actions,
    );

    draw_sends_rack(
        ui,
        strip_id,
        strip.key,
        layout.sends_section,
        &layout.send_rows,
        layout.add_send,
        &strip.sends,
        compact,
        state,
        actions,
    );

    if layout.pan.height >= 8.0 && layout.pan.width >= 16.0 {
        let shown_pan = strip.pan.clamp(-1.0, 1.0);
        let pan_unit = (shown_pan + 1.0) * 0.5;
        let inline_pan = if layout.pan_text.height < 8.0 {
            Some(pan_text(shown_pan))
        } else {
            None
        };
        let (pan_reply, next_unit) = draw_inline_bar_control(
            ui,
            strip_id.child(ROLE_PAN),
            layout.pan,
            pan_unit,
            0.5,
            true,
            strip.color,
            inline_pan.as_deref(),
        );
        for (phase, unit) in grip_steps(
            &mut state.held,
            ConsoleControl::Pan(strip.key),
            pan_unit,
            &pan_reply,
        ) {
            actions.push(MixerConsoleAction::SetPan {
                track: strip.key,
                pan: unit * 2.0 - 1.0,
                phase,
            });
        }
        if layout.pan_text.height >= 8.0 {
            ui.label(
                layout.pan_text,
                &pan_text(next_unit * 2.0 - 1.0),
                TEXT_10.mono().tabular(),
                p.text_secondary,
                Align::Center,
            );
        }
    }

    if layout.width.height >= 8.0 && layout.width.width >= 16.0 {
        let clamped_w = strip.stereo_width.clamp(0.0, 2.0);
        let width_unit = clamped_w * 0.5;
        let width_str = format_stereo_width(clamped_w);
        let (w_reply, next_unit) = draw_inline_bar_control(
            ui,
            strip_id.child(ROLE_WIDTH),
            layout.width,
            width_unit,
            0.5,
            false,
            p.accent_info,
            Some(&width_str),
        );
        for (phase, unit) in grip_steps(
            &mut state.held,
            ConsoleControl::Width(strip.key),
            width_unit,
            &w_reply,
        ) {
            actions.push(MixerConsoleAction::SetStereoWidth {
                track: strip.key,
                width: (unit * 2.0).clamp(0.0, 2.0),
                phase,
            });
        }
        if w_reply.hovered || w_reply.active {
            ui.hint(&format!(
                "Stereo Width: {} (Double-click resets to 100%)",
                format_stereo_width(next_unit * 2.0)
            ));
        }
    }

    let (fader_reply, _) = draw_segmented_fader(
        ui,
        strip_id.child(ROLE_FADER),
        layout.fader,
        layout.fader_track,
        layout.fader_readout,
        strip.gain,
        strip.color,
        compact,
    );
    let current_fader_unit = segmented_gain_to_unit(strip.gain);
    for (phase, unit) in grip_steps(
        &mut state.held,
        ConsoleControl::Gain(strip.key),
        current_fader_unit,
        &fader_reply,
    ) {
        actions.push(MixerConsoleAction::SetGain {
            track: strip.key,
            gain: segmented_unit_to_gain(unit),
            phase,
        });
    }

    draw_console_meter(
        ui,
        strip_id.child(ROLE_CLIP_LED),
        strip.key,
        layout.meter,
        layout.clip_led,
        strip.meter,
        state,
        actions,
    );

    let mute_hit = draw_pill_toggle(
        ui,
        strip_id.child(ROLE_MUTE),
        layout.mute,
        "M",
        strip.mute,
        true,
        p.state_warn,
        false,
    );
    if mute_hit.clicked {
        actions.push(MixerConsoleAction::ToggleMute(strip.key));
    }

    let solo_hit = draw_pill_toggle(
        ui,
        strip_id.child(ROLE_SOLO),
        layout.solo,
        "S",
        strip.solo,
        true,
        p.accent_selection,
        false,
    );
    if solo_hit.clicked {
        actions.push(MixerConsoleAction::ToggleSolo {
            track: strip.key,
            modifiers: latest_press_modifiers(ui),
        });
    }

    let arm_hit = draw_pill_toggle(
        ui,
        strip_id.child(ROLE_ARM),
        layout.arm,
        "R",
        strip.armed,
        strip.can_arm,
        p.accent_record,
        false,
    );
    if arm_hit.clicked && strip.can_arm {
        actions.push(MixerConsoleAction::ToggleArm(strip.key));
    }
    if arm_hit.hovered {
        if let Some(note) = &strip.arm_note {
            ui.hint(note);
        }
    }

    let mon_label = if compact {
        strip.monitor.short_label()
    } else {
        strip.monitor.label()
    };
    let mon_hit = draw_pill_toggle(
        ui,
        strip_id.child(ROLE_MONITOR),
        layout.monitor,
        mon_label,
        strip.monitor.is_active(),
        !strip.kind.is_return_like(),
        p.accent_info,
        false,
    );
    if mon_hit.clicked && !strip.kind.is_return_like() {
        actions.push(MixerConsoleAction::CycleMonitor(strip.key));
    }
    if mon_hit.hovered {
        ui.hint(&format!("Input Monitor: {}", strip.monitor.label()));
    }

    let cue_label = if compact { "Q" } else { "Cue" };
    let cue_hit = draw_pill_toggle(
        ui,
        strip_id.child(ROLE_CUE_LISTEN),
        layout.cue_listen,
        cue_label,
        strip.cue_listen,
        true,
        p.accent_modulation,
        false,
    );
    if cue_hit.clicked {
        actions.push(MixerConsoleAction::ToggleCueListen(strip.key));
    }
    if cue_hit.hovered {
        ui.hint("Cue / PFL Audition Listen (isolated from Master)");
    }

    layout
}
