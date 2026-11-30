use purloom_gfx::{Color, Command, Point, Rect};

use super::daw_knob::AutoState;
use super::{adjust, fader_track, snapped, Align, Response, FINE_WHEEL_STEP, WHEEL_STEP};
use crate::layout::{inset, split_bottom, tidy};
use crate::theme::{best_text_on, ControlCraft, MIN_HIT_SLOP, TEXT_10, TEXT_11};
use crate::{Event, Key, Ui, WidgetId};

/// Minimum represented dB on the segmented DAW fader (below/at this floor maps to silence).
pub const FADER_MIN_DB: f32 = -60.0;
/// Maximum represented dB on the segmented DAW fader.
pub const FADER_MAX_DB: f32 = 6.0;
/// Normalized position of unity gain (`0.0 dB`) along the segmented fader travel.
pub const FADER_ZERO_DB_UNIT: f32 = 0.78;

/// Commercial DAW piecewise-linear dB taper breakpoints: `(dB, normalized_unit)`.
pub const FADER_SEGMENTS: [(f32, f32); 5] = [
    (-60.0, 0.0),
    (-24.0, 0.25),
    (-6.0, 0.60),
    (0.0, 0.78),
    (6.0, 1.0),
];

const REARM_CHILD: u64 = u64::MAX - 17;

/// Maps a decibel value (`-60.0..=+6.0 dB`) to normalized fader travel (`0.0..=1.0`).
/// `NaN` or values `<= -60.0 dB` map cleanly to `0.0`; values `>= +6.0 dB` map to `1.0`.
pub fn db_to_fader_unit(db: f32) -> f32 {
    if db.is_nan() || db <= FADER_MIN_DB {
        return 0.0;
    }
    if db >= FADER_MAX_DB {
        return 1.0;
    }
    for pair in FADER_SEGMENTS.windows(2) {
        let (db0, u0) = pair[0];
        let (db1, u1) = pair[1];
        if db <= db1 {
            let t = (db - db0) / (db1 - db0);
            return (u0 + t * (u1 - u0)).clamp(0.0, 1.0);
        }
    }
    1.0
}

/// Inverse of `db_to_fader_unit`: maps normalized travel (`0.0..=1.0`) to `-60.0..=+6.0 dB`.
pub fn fader_unit_to_db(unit: f32) -> f32 {
    if unit.is_nan() || unit <= 0.0 {
        return FADER_MIN_DB;
    }
    if unit >= 1.0 {
        return FADER_MAX_DB;
    }
    for pair in FADER_SEGMENTS.windows(2) {
        let (db0, u0) = pair[0];
        let (db1, u1) = pair[1];
        if unit <= u1 {
            let t = (unit - u0) / (u1 - u0);
            return (db0 + t * (db1 - db0)).clamp(FADER_MIN_DB, FADER_MAX_DB);
        }
    }
    FADER_MAX_DB
}

/// Converts normalized fader travel (`0.0..=1.0`) to linear amplitude gain (`0.0` at floor, `1.0` at `0 dB`).
pub fn fader_unit_to_linear_gain(unit: f32) -> f32 {
    if unit.is_nan() || unit <= 0.0 {
        return 0.0;
    }
    let db = fader_unit_to_db(unit);
    if (db).abs() <= 1.0e-6 {
        1.0
    } else {
        10.0_f32.powf(db / 20.0)
    }
}

/// Converts linear amplitude gain (`>= 0.0`) to normalized segmented fader travel (`0.0..=1.0`).
pub fn linear_gain_to_fader_unit(gain: f32) -> f32 {
    if gain.is_nan() || gain <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * gain.log10();
    db_to_fader_unit(db)
}

/// Formats a dB reading for compact tabular display (`"-inf dB"`, `"0.0 dB"`, `"+3.2 dB"`, `"-12.4 dB"`).
pub fn format_db_readout(db: f32) -> String {
    if !db.is_finite() || db <= FADER_MIN_DB + 0.05 {
        return "-inf dB".to_owned();
    }
    let rounded = (db * 10.0).round() / 10.0;
    if rounded.abs() < 0.05 {
        "0.0 dB".to_owned()
    } else if rounded > 0.0 {
        format!("+{rounded:.1} dB")
    } else {
        format!("{rounded:.1} dB")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaderSpec<'a> {
    pub level_db: f32,
    pub default_db: f32,
    pub color: Color,
    pub show_ticks: bool,
    pub automation: AutoState,
    pub display_override: Option<&'a str>,
}

impl FaderSpec<'_> {
    pub fn new(level_db: f32, color: Color) -> Self {
        Self {
            level_db,
            default_db: 0.0,
            color,
            show_ticks: true,
            automation: AutoState::None,
            display_override: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaderResponse {
    pub base: Response,
    /// Updated fader level in dB (`-60.0..=+6.0`), `None` when unchanged.
    pub changed_db: Option<f32>,
    /// True when the automation override re-arm chip was clicked.
    pub rearm: bool,
    /// True when numeric edit was requested (Ctrl/Cmd+click or Enter when focused).
    pub edit_requested: bool,
}

fn keyboard_fader_step(ui: &Ui, unit: f32, default_unit: f32) -> (Option<f32>, bool) {
    let mut next = unit;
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
            Key::Up => {
                next = (next + step).clamp(0.0, 1.0);
                changed = true;
            }
            Key::Down => {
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
                next = default_unit;
                changed = true;
            }
            Key::Enter => {
                edit_requested = true;
            }
            _ => {}
        }
    }
    (
        (changed && (next - unit).abs() > 1.0e-7).then_some(next),
        edit_requested,
    )
}

impl Ui {
    /// Theme-aware segmented dB DAW fader (`-60 / -24 / -6 / 0 / +6 dB`),
    /// double-click resets to `default_db` (0 dB), with tabular dB readout and unity detent mark.
    pub fn fader(&mut self, id: WidgetId, rect: Rect, spec: &FaderSpec) -> FaderResponse {
        let rect = tidy(rect);
        self.focusable(id);

        let interaction = self.interact(id, rect);
        let rearm_rect = if spec.automation == AutoState::Overridden
            && rect.width >= 20.0
            && rect.height >= 20.0
        {
            let chip_w = 16.0_f32
                .min((rect.width * 0.45).floor())
                .max(12.0)
                .min(rect.width);
            let chip_h = 14.0_f32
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
            let slop = if rect.width >= 56.0 && rect.height >= 64.0 {
                MIN_HIT_SLOP
            } else {
                0.0
            };
            if self
                .interact_with_slop(id.child(REARM_CHILD), chip, slop)
                .clicked
            {
                rearm = true;
            }
        }
        if interaction.pressed {
            self.focus(id);
        }
        let (hover, _) = self.feedback(id, &interaction);
        let (value_row, _) = split_bottom(rect, TEXT_11.line_height + 4.0);
        let track_area = fader_track(rect);

        let current_unit = db_to_fader_unit(spec.level_db);
        let default_unit = db_to_fader_unit(spec.default_db);
        let mut unit_change = adjust(
            current_unit,
            &interaction,
            -interaction.drag.y,
            track_area.height.max(1.0),
            default_unit,
        );
        let mut edit_requested = interaction.clicked && interaction.modifiers.primary();
        if unit_change.is_none() && self.has_focus(id) {
            let (kbd_unit, kbd_edit) = keyboard_fader_step(self, current_unit, default_unit);
            unit_change = kbd_unit;
            edit_requested |= kbd_edit;
        }

        let mut base = Response::from(interaction);
        base.changed = unit_change;
        let changed_db = unit_change.map(fader_unit_to_db);
        let shown_unit = unit_change.unwrap_or(current_unit);
        let shown_db = changed_db.unwrap_or(spec.level_db);

        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r_mark = theme.radius(theme.radii.mark);
        let r_ctrl = theme.radius(theme.radii.control).min(4.0);
        let focus_ring = self.focus_visible(id);

        let fill_color = match spec.automation {
            AutoState::Overridden => p.accent_automation_override,
            AutoState::Automated => p.accent_playhead,
            AutoState::None => spec.color,
        };

        let slot = snapped(Rect::new(
            track_area.center().x - 2.0,
            track_area.y,
            4.0,
            track_area.height,
        ));
        let slot_r = 2.0_f32.min(slot.width * 0.5);
        let level_y = track_area.bottom() - shown_unit * track_area.height;

        {
            let scene = self.scene();

            // Crisp scale ticks + highlighted 0 dB unity detent notch.
            if spec.show_ticks && track_area.height >= 24.0 && track_area.width >= 26.0 {
                if track_area.height >= 56.0 {
                    for minor_db in [-36.0_f32, -12.0, -3.0, 3.0] {
                        let unit = db_to_fader_unit(minor_db);
                        let y = (track_area.bottom() - unit * track_area.height).round();
                        let tick_color = p.border_subtle.with_alpha(if dark { 0.65 } else { 0.85 });
                        scene.push(Command::Rect {
                            rect: Rect::new(slot.x - 5.0, y, 2.5, 1.0),
                            radius: 0.0,
                            color: tick_color,
                        });
                        scene.push(Command::Rect {
                            rect: Rect::new(slot.right() + 2.5, y, 2.5, 1.0),
                            radius: 0.0,
                            color: tick_color,
                        });
                    }
                }
                for &(db, unit) in &FADER_SEGMENTS {
                    let y = (track_area.bottom() - unit * track_area.height).round();
                    let is_unity = db.abs() < 0.01;
                    let tick_len = if is_unity { 7.0 } else { 4.5 };
                    let tick_h = if is_unity { 1.5 } else { 1.0 };
                    let color = if is_unity {
                        p.accent_selection.mix(p.text_primary, 0.35)
                    } else {
                        p.border_strong.with_alpha(if dark { 0.72 } else { 0.80 })
                    };
                    scene.push(Command::Rect {
                        rect: Rect::new(
                            slot.x - tick_len - 2.0,
                            y - tick_h * 0.5,
                            tick_len,
                            tick_h,
                        ),
                        radius: 0.5,
                        color,
                    });
                    scene.push(Command::Rect {
                        rect: Rect::new(slot.right() + 2.0, y - tick_h * 0.5, tick_len, tick_h),
                        radius: 0.5,
                        color,
                    });
                }
            }

            // Deep recessed dark/inset beveled fader groove.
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
            scene.push(Command::Gradient {
                rect: slot,
                radius: slot_r,
                top: groove_top,
                bottom: groove_bot,
            });
            scene.push(Command::Outline {
                rect: slot,
                radius: slot_r,
                width: 1.0,
                color: if dark {
                    p.shadow.with_alpha(0.75)
                } else {
                    p.border_strong.with_alpha(0.55)
                },
            });
            if slot.bottom() > level_y + 1.0 {
                let fill_rect = Rect::new(
                    slot.x + 0.5,
                    level_y,
                    (slot.width - 1.0).max(1.0),
                    (slot.bottom() - level_y - 0.5).max(0.0),
                );
                scene.push(Command::Gradient {
                    rect: fill_rect,
                    radius: 1.5,
                    top: fill_color.mix(p.highlight, if dark { 0.22 } else { 0.14 }),
                    bottom: fill_color.with_alpha(0.84),
                });
            }

            // Sculpted 3D hardware fader cap adapted to theme.craft.
            let cap_w = 24.0_f32.min(rect.width);
            let cap_h = 12.0_f32.min((track_area.height * 0.25).max(10.0));
            let thumb = snapped(Rect::new(
                track_area.center().x - cap_w * 0.5,
                level_y - cap_h * 0.5,
                cap_w,
                cap_h,
            ));
            let cap_r = r_ctrl.min(3.5);

            // Soft analytic drop shadow under the physical fader cap.
            scene.push(Command::Shadow {
                rect: thumb,
                radius: cap_r,
                blur: if dark { 7.0 } else { 5.0 },
                spread: 0.0,
                offset: Point::new(0.0, 2.0),
                color: p.shadow.with_alpha(if dark { 0.58 } else { 0.20 }),
            });
            if focus_ring {
                scene.push(Command::Shadow {
                    rect: thumb,
                    radius: cap_r,
                    blur: 4.0,
                    spread: 1.5,
                    offset: Point::new(0.0, 0.0),
                    color: p.border_focus.with_alpha(0.42),
                });
            }

            let hover_lift = if base.active { 0.9 } else { hover * 0.65 };
            let (cap_top, cap_bot, cap_rim, cap_border) = match theme.craft {
                ControlCraft::ArchitecturalPaper => (
                    p.raised_top
                        .mix(p.highlight, 0.28)
                        .mix(p.surface_hover, hover_lift * 0.35),
                    p.raised_bottom
                        .mix(p.border_subtle, 0.22)
                        .mix(p.surface_hover, hover_lift * 0.25),
                    p.highlight.with_alpha(0.92),
                    p.border_strong.with_alpha(0.65),
                ),
                ControlCraft::MoonlitGlass => (
                    p.raised_top
                        .mix(p.highlight, 0.14)
                        .mix(p.accent_selection, hover_lift * 0.14),
                    p.raised_bottom.mix(p.shadow, 0.28),
                    p.highlight.with_alpha(0.22),
                    p.border_strong.with_alpha(0.75),
                ),
                ControlCraft::OrganicBotanical => (
                    p.raised_top
                        .mix(p.highlight, 0.22)
                        .mix(p.surface_hover, hover_lift * 0.35),
                    p.raised_bottom.mix(p.border_subtle, 0.28),
                    p.highlight.with_alpha(0.78),
                    p.border_strong.with_alpha(0.62),
                ),
                ControlCraft::SeaGlass => (
                    p.raised_top
                        .mix(p.highlight, 0.18)
                        .mix(p.accent_selection, hover_lift * 0.16),
                    p.raised_bottom.mix(p.shadow, 0.22),
                    p.highlight.with_alpha(0.26),
                    p.border_strong.with_alpha(0.72),
                ),
                ControlCraft::AnodizedAluminum => (
                    p.raised_top
                        .mix(p.highlight, 0.32)
                        .mix(p.surface_hover, hover_lift * 0.25),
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
            // Top specular edge catch & subtle bottom shadow chamfer.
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
            // Subtle machined top/bottom grip ridges.
            if thumb.width >= 14.0 && thumb.height >= 11.0 {
                let ridge_color = if dark {
                    p.shadow.with_alpha(0.48)
                } else {
                    p.border_strong.with_alpha(0.32)
                };
                for ry in [thumb.y + 2.5, thumb.bottom() - 3.5] {
                    scene.push(Command::Rect {
                        rect: Rect::new(thumb.x + 5.0, ry, thumb.width - 10.0, 1.0),
                        radius: 0.0,
                        color: ridge_color,
                    });
                }
            }
            // Crisp high-contrast center pointer hairline.
            if thumb.width > 8.0 {
                let center_y = thumb.center().y;
                let indicator_color = if base.active || spec.automation != AutoState::None {
                    fill_color
                } else if dark {
                    p.text_primary.with_alpha(0.92)
                } else {
                    p.text_primary.with_alpha(0.82)
                };
                scene.push(Command::Rect {
                    rect: Rect::new(thumb.x + 3.0, center_y - 0.75, thumb.width - 6.0, 1.5),
                    radius: 0.5,
                    color: indicator_color,
                });
            }
            scene.push(Command::Outline {
                rect: thumb,
                radius: cap_r,
                width: 1.0,
                color: if focus_ring {
                    p.border_focus
                } else if base.active || base.hovered {
                    p.accent_selection.mix(cap_border, 0.35)
                } else {
                    cap_border
                },
            });
        }

        if let Some(chip) = rearm_rect {
            let chip = snapped(chip);
            let chip_bg = p.accent_automation_override;
            let chip_ink = best_text_on(
                chip_bg,
                Color::rgb(0xFF, 0xFF, 0xFF),
                Color::rgb(0x0E, 0x12, 0x18),
            );
            self.scene().push(Command::Rect {
                rect: chip,
                radius: r_mark,
                color: chip_bg,
            });
            self.label(chip, "R", TEXT_10.medium(), chip_ink, Align::Center);
        }

        let formatted;
        let readout = match spec.display_override {
            Some(text) => text,
            None => {
                formatted = format_db_readout(shown_db);
                &formatted
            }
        };
        let capsule = snapped(inset(value_row, 2.0, 1.0));
        if capsule.width >= 26.0 && capsule.height >= 12.0 {
            let scene = self.scene();
            scene.push(Command::Rect {
                rect: capsule,
                radius: r_mark.max(3.0),
                color: p.shell_inset.with_alpha(if dark { 0.72 } else { 0.78 }),
            });
            scene.push(Command::Outline {
                rect: capsule,
                radius: r_mark.max(3.0),
                width: 1.0,
                color: if base.active || base.hovered {
                    p.accent_selection.with_alpha(0.55)
                } else {
                    p.border_subtle.with_alpha(0.55)
                },
            });
        }
        let text_color = if base.hovered || base.active {
            p.text_primary
        } else {
            p.text_secondary
        };
        self.label(
            value_row,
            readout,
            TEXT_10.mono().tabular(),
            text_color,
            Align::Center,
        );

        FaderResponse {
            base,
            changed_db,
            rearm,
            edit_requested,
        }
    }
}
