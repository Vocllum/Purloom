use std::borrow::Cow;
use std::f32::consts::PI;

use purloom_gfx::{Color, Command, Point, Rect};

use crate::layout::{extent, inset, split_bottom, split_top, tidy};
use crate::paint::{
    loop_arrow, raised_styled, redo_arrow, soft_shadow_colored, speaker, undo_arrow,
};
use crate::theme::{
    HOVER_SECONDS, ICON_SIZE, ICON_STROKE, PRESS_SECONDS, SLIDER_SLOT, SLIDER_THUMB_BREADTH,
    SLIDER_THUMB_LENGTH, TEXT_11, TEXT_12, TEXT_15,
};
use crate::{Interaction, TextStyle, Ui, WidgetId};

mod chrome;
mod controls;
mod daw_knob;
mod db_fader;
mod level_meter;
mod menu;
mod menu_bar;
mod modal;
mod scrollbar;
mod text_field;
mod timeline_paint;
mod toast;

pub use chrome::{
    Badge, BadgeKind, ClipShareBadge, PanelHeader, PanelHeaderResponse, ScrubResponse, ScrubSpec,
    SplitterResponse, SplitterState, TabItem, TabStripResponse, ToggleKeyKind,
};
pub use controls::ButtonKind;
pub use daw_knob::{knob_modulation_range, AutoState, KnobResponse, KnobSpec, ModRoute};
pub use db_fader::{
    db_to_fader_unit, fader_unit_to_db, fader_unit_to_linear_gain, format_db_readout,
    linear_gain_to_fader_unit, FaderResponse, FaderSpec, FADER_MAX_DB, FADER_MIN_DB,
    FADER_SEGMENTS, FADER_ZERO_DB_UNIT,
};
pub use level_meter::{
    ChannelMeterReading, LevelMeterResponse, LevelMeterSpec, MeterOrientation, MeterReading,
};
pub use menu::{place_popup, MenuItem, MenuOptions, MenuResponse, MenuState, MAX_MENU_ITEMS};
pub use modal::Backdrop;
pub(crate) use modal::Dismissal;
pub use scrollbar::{offset_at, thumb_span, wheel_offset, Axis, Scroll, SCROLL_LINE_PIXELS};
pub use text_field::{FieldResponse, TextField};
pub use toast::{ToastKind, Toasts};

pub const KNOB_DRAG_PIXELS: f32 = 200.0;
pub const WHEEL_STEP: f32 = 0.01;
pub const FINE_WHEEL_STEP: f32 = 0.001;
pub const METER_FLOOR_DB: f32 = -60.0;
pub const METER_CEILING_DB: f32 = 6.0;
const DIAL_START: f32 = 0.75 * PI;
const DIAL_SWEEP: f32 = 1.5 * PI;
const GLYPH_REACH: f32 = 1.0e6;
const TOGGLE_MARGIN: f32 = 12.0;
const HOVER_CHANNEL: u8 = 0;
const PRESS_CHANNEL: u8 = 1;
const PIN_VIEW: f32 = 12.0;
const PIN_STROKE: f32 = 1.3;
const PIN_HEAD: [(f32, f32); 6] = [
    (4.4, 1.8),
    (7.6, 1.8),
    (7.1, 4.7),
    (8.6, 6.2),
    (3.4, 6.2),
    (4.9, 4.7),
];
const PIN_NEEDLE: [(f32, f32); 2] = [(6.0, 6.4), (6.0, 10.4)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    Recessed,
    Base,
    Raised,
    Floating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Response {
    pub hovered: bool,
    pub active: bool,
    pub clicked: bool,
    /// Pointer press; the caller can begin an undo group.
    pub drag_started: bool,
    /// Pointer release after a press; the caller can end its undo group.
    pub drag_ended: bool,
    /// Press abandoned by lost focus or pointer capture; the caller can end or roll back its undo group.
    pub drag_cancelled: bool,
    pub double_clicked: bool,
    /// New value: normalized 0..=1 for dials, faders and sliders, pixels for a scrollbar offset.
    pub changed: Option<f32>,
}

impl Response {
    fn from(interaction: Interaction) -> Self {
        Self {
            hovered: interaction.hovered,
            active: interaction.active,
            clicked: interaction.clicked,
            drag_started: interaction.pressed,
            drag_ended: interaction.released,
            drag_cancelled: interaction.cancelled,
            double_clicked: interaction.double_clicked,
            changed: None,
        }
    }
}

/// A continuous parameter shown as a dial; values are normalized to 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knob<'a> {
    pub label: &'a str,
    pub value: f32,
    pub default: f32,
    /// Draws the value arc from the centre, for pan-like parameters.
    pub bipolar: bool,
    /// Normalized range the modulated value sweeps.
    pub modulation: Option<(f32, f32)>,
    pub display: &'a str,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fader<'a> {
    pub value: f32,
    pub default: f32,
    pub display: &'a str,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slider {
    pub value: f32,
    pub default: f32,
    /// Fills from the centre, for pan-like parameters.
    pub bipolar: bool,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Stop,
    Record,
    Plus,
    Minus,
    Close,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Loop,
    Undo,
    Redo,
    Speaker,
    SpeakerMuted,
    Pointer,
    Pencil,
    Eraser,
    More,
    Pin,
    PinFilled,
    Save,
    Import,
    AddTrack,
    ZoomFit,
}

pub fn dial_angle(value: f32) -> f32 {
    DIAL_START + value.clamp(0.0, 1.0) * DIAL_SWEEP
}

pub fn meter_fraction(level_db: f32) -> f32 {
    if level_db.is_nan() {
        return 0.0;
    }
    ((level_db - METER_FLOOR_DB) / (METER_CEILING_DB - METER_FLOOR_DB)).clamp(0.0, 1.0)
}

pub(crate) fn fader_track(rect: Rect) -> Rect {
    let (_, track) = split_bottom(rect, TEXT_11.line_height + 4.0);
    inset(track, 0.0, 6.0)
}

fn meter_bars(rect: Rect) -> [Rect; 2] {
    let rect = snapped(rect);
    let width = ((rect.width - 2.0) / 2.0).floor().max(1.0);
    [0.0, 1.0]
        .map(|channel| Rect::new(rect.x + channel * (width + 2.0), rect.y, width, rect.height))
}

fn snapped(rect: Rect) -> Rect {
    let (x, y) = (rect.x.round(), rect.y.round());
    Rect::new(
        x,
        y,
        (rect.right().round() - x).max(0.0),
        (rect.bottom().round() - y).max(0.0),
    )
}

fn reach(value: f32) -> f32 {
    value.round().clamp(-GLYPH_REACH, GLYPH_REACH)
}

fn one_line(text: &str) -> Cow<'_, str> {
    let separator = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    if !text.contains(separator) {
        return Cow::Borrowed(text);
    }
    let words: Vec<_> = text
        .split(separator)
        .filter(|part| !part.is_empty())
        .collect();
    Cow::Owned(words.join(" "))
}

fn window_rect(ui: &Ui) -> Rect {
    let (width, height) = ui.size();
    Rect::new(
        0.0,
        0.0,
        (width as f32).min(GLYPH_REACH),
        (height as f32).min(GLYPH_REACH),
    )
}

fn adjust(
    value: f32,
    interaction: &Interaction,
    increase: f32,
    drag_pixels: f32,
    default: f32,
) -> Option<f32> {
    let mut next = if interaction.double_clicked {
        default
    } else {
        value + increase / drag_pixels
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

impl Ui {
    pub fn panel(&mut self, rect: Rect, material: Material) {
        let rect = snapped(rect);
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let r_panel = self.theme().radius(self.theme().radii.panel);
        let scene = self.scene();
        match material {
            Material::Recessed => {
                scene.push(Command::Rect {
                    rect,
                    radius: r_ctrl,
                    color: p.shell_inset,
                });
                let (top, _) = split_top(rect, 1.0);
                let (bottom, _) = split_bottom(rect, 1.0);
                scene.push(Command::Rect {
                    rect: inset(top, r_ctrl, 0.0),
                    radius: 0.0,
                    color: p.shadow.with_alpha(0.16),
                });
                scene.push(Command::Rect {
                    rect: inset(bottom, r_ctrl, 0.0),
                    radius: 0.0,
                    color: p.highlight.with_alpha(0.7),
                });
            }
            Material::Base => {
                scene.push(Command::Rect {
                    rect,
                    radius: r_panel,
                    color: p.surface_panel,
                });
                scene.push(Command::Outline {
                    rect,
                    radius: r_panel,
                    width: 1.0,
                    color: p.border_subtle,
                });
            }
            Material::Raised => raised_styled(
                scene,
                rect,
                r_ctrl,
                p.raised_top,
                p.raised_bottom,
                p.highlight,
                p.border_subtle,
                p.shadow,
            ),
            Material::Floating => {
                soft_shadow_colored(scene, rect, r_panel, 14.0, 8, 0.30, p.shadow);
                scene.push(Command::Rect {
                    rect,
                    radius: r_panel,
                    color: p.surface_floating,
                });
                scene.push(Command::Outline {
                    rect,
                    radius: r_panel,
                    width: 1.0,
                    color: p.border_strong,
                });
            }
        }
    }

    /// One line, cut with an ellipsis to the rect width and centred vertically.
    pub fn label(&mut self, rect: Rect, text: &str, style: TextStyle, color: Color, align: Align) {
        let (scene, system) = self.parts();
        let layout = system.truncated(text, style, rect.width.max(0.0));
        let x = match align {
            Align::Start => rect.x,
            Align::Center => rect.x + (rect.width - layout.width()) / 2.0,
            Align::End => rect.right() - layout.width(),
        };
        let y = rect.y + (rect.height - layout.height()) / 2.0;
        system.draw(scene, &layout, Point::new(x.round(), y.round()), color);
    }

    pub fn button(&mut self, id: WidgetId, rect: Rect, label: &str) -> Response {
        let interaction = self.interact(id, rect);
        let (hover, press) = self.feedback(id, &interaction);
        let rect = snapped(rect);
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let top = p
            .raised_top
            .mix(p.surface_hover, hover)
            .mix(p.surface_active, 0.7 * press);
        let bottom = p
            .raised_bottom
            .mix(p.surface_hover, hover)
            .mix(p.surface_active, 0.7 * press);
        raised_styled(
            self.scene(),
            rect,
            r_ctrl,
            top,
            bottom,
            p.highlight,
            p.border_subtle,
            p.shadow,
        );
        let content = Rect::new(rect.x, rect.y + press.round(), rect.width, rect.height);
        self.label(
            inset(content, 8.0, 0.0),
            label,
            TEXT_12.medium(),
            p.text_primary,
            Align::Center,
        );
        Response::from(interaction)
    }

    pub fn icon_button(&mut self, id: WidgetId, rect: Rect, icon: Icon) -> Response {
        self.icon_toggle(id, rect, icon, false)
    }

    /// Like `icon_toggle`, but pressing it neither takes nor clears the keyboard focus.
    pub fn icon_toggle_keeping_focus(
        &mut self,
        id: WidgetId,
        rect: Rect,
        icon: Icon,
        on: bool,
    ) -> Response {
        self.keep_focus(id);
        self.icon_toggle(id, rect, icon, on)
    }

    pub fn icon_toggle(&mut self, id: WidgetId, rect: Rect, icon: Icon, on: bool) -> Response {
        let rect = tidy(rect);
        let interaction = self.interact(id, rect);
        let (hover, press) = self.feedback(id, &interaction);
        let rect = snapped(rect);
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let recording = icon == Icon::Record;
        let accent = if recording {
            p.accent_record
        } else {
            p.accent_selection
        };
        let (top, bottom, ink) = if on {
            let lit = |color: Color| {
                color
                    .mix(p.highlight, 0.14 * hover)
                    .mix(p.text_primary, 0.2 * press)
            };
            let on_ink = if recording {
                p.highlight
            } else {
                p.text_on_selection
            };
            (lit(accent.mix(p.highlight, 0.14)), lit(accent), on_ink)
        } else {
            let shade = |color: Color| {
                color
                    .mix(p.surface_hover, hover)
                    .mix(p.surface_active, 0.7 * press)
            };
            let ink = if recording {
                p.accent_record
            } else {
                p.text_primary
            };
            (shade(p.raised_top), shade(p.raised_bottom), ink)
        };
        raised_styled(
            self.scene(),
            rect,
            r_ctrl,
            top,
            bottom,
            p.highlight,
            p.border_subtle,
            p.shadow,
        );
        let side = ICON_SIZE.min(rect.width).min(rect.height);
        let sink = press.round().min(rect.height - side);
        let square = Rect::new(
            (rect.x + (rect.width - side) / 2.0).floor(),
            (rect.y + (rect.height - side) / 2.0).floor() + sink,
            side,
            side,
        );
        self.draw_icon(icon, square, ink);
        Response::from(interaction)
    }

    pub fn toggle(&mut self, id: WidgetId, rect: Rect, label: &str, on: bool) -> Response {
        let interaction = self.interact(id, rect);
        let (hover, press) = self.feedback(id, &interaction);
        let rect = snapped(rect);
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let base = if on {
            p.surface_active
        } else {
            p.raised_bottom
        };
        let fill = base
            .mix(p.surface_hover, hover)
            .mix(p.shell_inset, 0.25 * press);
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: r_ctrl,
            color: fill,
        });
        scene.push(Command::Outline {
            rect,
            radius: r_ctrl,
            width: 1.0,
            color: p.border_subtle,
        });
        if on {
            scene.push(Command::Rect {
                rect: Rect::new(
                    rect.x + 4.0,
                    rect.y + 6.0,
                    3.0,
                    (rect.height - 12.0).max(0.0),
                ),
                radius: 1.5,
                color: p.accent_selection,
            });
        }
        let color = if on { p.text_primary } else { p.text_secondary };
        let margin = TOGGLE_MARGIN.min(rect.width / 4.0);
        self.label(
            inset(rect, margin, 0.0),
            label,
            TEXT_12.medium(),
            color,
            Align::Center,
        );
        Response::from(interaction)
    }

    pub fn knob(&mut self, id: WidgetId, rect: Rect, knob: &Knob) -> Response {
        let interaction = self.interact(id, rect);
        let (hover, _) = self.feedback(id, &interaction);
        let mut response = Response::from(interaction);
        response.changed = adjust(
            knob.value,
            &interaction,
            -interaction.drag.y,
            KNOB_DRAG_PIXELS,
            knob.default,
        );
        let value = response.changed.unwrap_or(knob.value);
        let p = self.theme().palette;
        let c = self.theme().components;

        let line = TEXT_11.line_height;
        let (text, dial_area) = split_bottom(rect, 2.0 * line);
        let diameter = dial_area.width.min(dial_area.height).max(0.0);
        let center = Point::new(
            (dial_area.center().x).round(),
            (dial_area.y + diameter / 2.0).round(),
        );
        let radius = (diameter / 2.0 - 4.0).max(0.0);
        let scene = self.scene();
        scene.push(Command::Arc {
            center,
            radius,
            start: DIAL_START,
            sweep: DIAL_SWEEP,
            width: 3.0,
            color: p.border_strong,
        });
        let origin = if knob.bipolar { 0.5 } else { 0.0 };
        scene.push(Command::Arc {
            center,
            radius,
            start: dial_angle(origin),
            sweep: dial_angle(value) - dial_angle(origin),
            width: 3.0,
            color: knob.color,
        });
        if let Some((low, high)) = knob.modulation {
            scene.push(Command::Arc {
                center,
                radius: radius + 3.5,
                start: dial_angle(low),
                sweep: dial_angle(high) - dial_angle(low),
                width: 1.5,
                color: knob.color.with_alpha(0.6),
            });
        }
        let body = (radius - 5.0).max(0.0);
        scene.push(Command::Circle {
            center,
            radius: body,
            color: c.control_border.mix(p.border_strong, hover),
        });
        scene.push(Command::Circle {
            center,
            radius: (body - 1.0).max(0.0),
            color: c.control_fill.mix(c.control_fill_hover, hover),
        });
        let angle = dial_angle(value);
        let reach = (body - 3.0).max(0.0);
        scene.push(Command::Line {
            from: Point::new(
                center.x + angle.cos() * reach * 0.35,
                center.y + angle.sin() * reach * 0.35,
            ),
            to: Point::new(
                center.x + angle.cos() * reach,
                center.y + angle.sin() * reach,
            ),
            width: 2.0,
            color: c.control_ink,
        });

        let (label_row, value_row) = split_top(text, line);
        let emphasis = if response.hovered || response.active {
            p.text_primary
        } else {
            p.text_secondary
        };
        self.label(
            label_row,
            knob.label,
            TEXT_11,
            p.text_secondary,
            Align::Center,
        );
        self.label(
            value_row,
            knob.display,
            TEXT_11.mono(),
            emphasis,
            Align::Center,
        );
        response
    }

    pub fn fader(&mut self, id: WidgetId, rect: Rect, fader: &Fader) -> Response {
        let interaction = self.interact(id, rect);
        let (hover, _) = self.feedback(id, &interaction);
        let (value_row, _) = split_bottom(rect, TEXT_11.line_height + 4.0);
        let track_area = fader_track(rect);
        let mut response = Response::from(interaction);
        response.changed = adjust(
            fader.value,
            &interaction,
            -interaction.drag.y,
            track_area.height.max(1.0),
            fader.default,
        );
        let value = response.changed.unwrap_or(fader.value);
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let slot = snapped(Rect::new(
            track_area.center().x - 2.0,
            track_area.y,
            4.0,
            track_area.height,
        ));
        let level_y = track_area.bottom() - value * track_area.height;
        let scene = self.scene();
        scene.push(Command::Rect {
            rect: slot,
            radius: 2.0,
            color: p.shell_inset,
        });
        scene.push(Command::Rect {
            rect: Rect::new(slot.x, level_y, slot.width, slot.bottom() - level_y),
            radius: 2.0,
            color: fader.color,
        });
        let thumb = snapped(Rect::new(
            track_area.center().x - 11.0,
            level_y - 5.0,
            22.0,
            10.0,
        ));
        raised_styled(
            scene,
            thumb,
            r_ctrl,
            p.raised_top.mix(p.surface_hover, hover),
            p.raised_bottom.mix(p.surface_hover, hover),
            p.highlight,
            p.border_subtle,
            p.shadow,
        );
        scene.push(Command::Rect {
            rect: Rect::new(
                thumb.x + 5.0,
                thumb.center().y - 0.5,
                thumb.width - 10.0,
                1.0,
            ),
            radius: 0.0,
            color: p.text_secondary,
        });
        self.label(
            value_row,
            fader.display,
            TEXT_11.mono(),
            p.text_secondary,
            Align::Center,
        );
        response
    }

    pub fn slider(&mut self, id: WidgetId, rect: Rect, slider: &Slider) -> Response {
        let rect = tidy(rect);
        let interaction = self.interact(id, rect);
        let (hover, _) = self.feedback(id, &interaction);
        let thumb_length = SLIDER_THUMB_LENGTH.min(rect.width);
        let track = inset(rect, thumb_length / 2.0, 0.0);
        let slot_height = SLIDER_SLOT.min(rect.height);
        let slot = snapped(Rect::new(
            track.x,
            track.center().y - slot_height / 2.0,
            track.width,
            slot_height,
        ));
        let value = extent(slider.value).min(1.0);
        let drag = Some(interaction.drag.x).filter(|x| x.is_finite());
        let (drag, travel) = (drag.unwrap_or(0.0), slot.width.max(1.0));
        let step = adjust(value, &interaction, drag, travel, slider.default);
        let mut response = Response::from(interaction);
        response.changed = step.filter(|next| !next.is_nan());
        let shown = response.changed.unwrap_or(value);
        let level = slot.x + shown * slot.width;
        let origin = slot.x + f32::from(slider.bipolar) * slot.width / 2.0;
        let p = self.theme().palette;
        let r_mark = self.theme().radius(self.theme().radii.mark);
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let scene = self.scene();
        scene.push(Command::Rect {
            rect: slot,
            radius: r_mark,
            color: p.shell_inset,
        });
        scene.push(Command::Rect {
            rect: Rect::new(
                origin.min(level),
                slot.y,
                (level - origin).abs(),
                slot.height,
            ),
            radius: r_mark,
            color: slider.color,
        });
        let breadth = SLIDER_THUMB_BREADTH.min(rect.height);
        let thumb = snapped(Rect::new(
            level - thumb_length / 2.0,
            rect.center().y - breadth / 2.0,
            thumb_length,
            breadth,
        ));
        raised_styled(
            scene,
            thumb,
            r_ctrl,
            p.raised_top.mix(p.surface_hover, hover),
            p.raised_bottom.mix(p.surface_hover, hover),
            p.highlight,
            p.border_subtle,
            p.shadow,
        );
        scene.push(Command::Rect {
            rect: Rect::new(
                thumb.center().x - 0.5,
                thumb.y + thumb.width / 2.0,
                1.0,
                (thumb.height - thumb.width).max(0.0),
            ),
            radius: 0.0,
            color: p.text_secondary,
        });
        response
    }

    pub fn slider_keeping_focus(&mut self, id: WidgetId, rect: Rect, slider: &Slider) -> Response {
        self.keep_focus(id);
        self.slider(id, rect, slider)
    }

    /// Stereo peak meter; levels in dBFS.
    pub fn meter(&mut self, rect: Rect, levels_db: [f32; 2]) {
        let p = self.theme().palette;
        let c = self.theme().components;
        let scene = self.scene();
        for (bar, level) in meter_bars(rect).into_iter().zip(levels_db) {
            scene.push(Command::Rect {
                rect: bar,
                radius: 1.0,
                color: p.shell_inset,
            });
            let mut drawn = 0.0;
            for (until_db, color) in [
                (-6.0, c.meter_low),
                (0.0, c.meter_mid),
                (METER_CEILING_DB, c.meter_high),
            ] {
                let top = meter_fraction(level.min(until_db));
                if top > drawn {
                    let from = bar.bottom() - top * bar.height;
                    let to = bar.bottom() - drawn * bar.height;
                    scene.push(Command::Rect {
                        rect: Rect::new(bar.x, from, bar.width, to - from),
                        radius: 0.0,
                        color,
                    });
                    drawn = top;
                }
            }
        }
    }

    /// Two outlined empty slots where a meter would be: there is no reading, which is not silence.
    pub fn meter_idle(&mut self, rect: Rect) {
        let border = self.theme().palette.border_subtle;
        let scene = self.scene();
        for bar in meter_bars(rect) {
            scene.push(Command::Outline {
                rect: bar,
                radius: 1.0,
                width: 1.0,
                color: border,
            });
        }
    }

    pub(crate) fn draw_icon(&mut self, icon: Icon, square: Rect, ink: Color) {
        let side = square.width;
        let center = square.center();
        let width = ICON_STROKE.min(side);
        let reach = (side - width) / 2.0;
        match icon {
            Icon::Play => self.glyph_icon(center, "\u{25B6}", ink),
            Icon::ArrowUp => self.glyph_icon(center, "\u{2191}", ink),
            Icon::ArrowDown => self.glyph_icon(center, "\u{2193}", ink),
            Icon::ArrowLeft => self.glyph_icon(center, "\u{2190}", ink),
            Icon::ArrowRight => self.glyph_icon(center, "\u{2192}", ink),
            Icon::Stop => {
                let r_mark = self.theme().radius(self.theme().radii.mark);
                self.scene().push(Command::Rect {
                    rect: square,
                    radius: r_mark,
                    color: ink,
                });
            }
            Icon::Record => self.scene().push(Command::Circle {
                center,
                radius: side / 2.0,
                color: ink,
            }),
            Icon::Loop => loop_arrow(self.scene(), center, side, width, ink),
            Icon::Undo => undo_arrow(self.scene(), center, side, width, ink),
            Icon::Redo => redo_arrow(self.scene(), center, side, width, ink),
            Icon::Speaker => speaker(self.scene(), center, side, ink, false),
            Icon::SpeakerMuted => speaker(self.scene(), center, side, ink, true),
            Icon::Pointer | Icon::Pencil => {
                let points: &[(f32, f32)] = if icon == Icon::Pointer {
                    &[
                        (-0.4, -0.5),
                        (0.4, 0.09),
                        (0.01, 0.11),
                        (0.16, 0.43),
                        (-0.01, 0.5),
                        (-0.16, 0.18),
                        (-0.4, 0.45),
                    ]
                } else {
                    &[
                        (-0.47, 0.47),
                        (-0.37, 0.09),
                        (0.23, -0.5),
                        (0.5, -0.23),
                        (-0.09, 0.37),
                    ]
                };
                self.scene().push(Command::Polygon {
                    points: points
                        .iter()
                        .map(|&(x, y)| Point::new(center.x + x * side, center.y + y * side))
                        .collect(),
                    color: ink,
                });
            }
            Icon::Eraser => {
                let q = reach / 2.0;
                let outline = [
                    (-reach, q),
                    (q, -reach),
                    (reach, -q),
                    (0.0, reach),
                    (-q, reach),
                ];
                let scene = self.scene();
                for (from, to) in outline.into_iter().zip(outline.into_iter().cycle().skip(1)) {
                    scene.push(stroke(center, width, from, to, ink));
                }
                scene.push(stroke(center, width, (-q, 0.0), (q, reach / 4.0), ink));
            }
            Icon::Pin => {
                for command in pin_commands(center, side, ink, false) {
                    self.scene().push(command);
                }
            }
            Icon::PinFilled => {
                for command in pin_commands(center, side, ink, true) {
                    self.scene().push(command);
                }
            }
            Icon::Plus => {
                let scene = self.scene();
                scene.push(stroke(center, width, (-reach, 0.0), (reach, 0.0), ink));
                scene.push(stroke(center, width, (0.0, -reach), (0.0, reach), ink));
            }
            Icon::Minus => {
                let line = stroke(center, width, (-reach, 0.0), (reach, 0.0), ink);
                self.scene().push(line);
            }
            Icon::Close => {
                let scene = self.scene();
                scene.push(stroke(center, width, (-reach, -reach), (reach, reach), ink));
                scene.push(stroke(center, width, (-reach, reach), (reach, -reach), ink));
            }
            Icon::More => self.glyph_icon(center, "\u{2026}", ink),
            Icon::Save => {
                let unit = side / ICON_SIZE;
                let scene = self.scene();
                scene.push(Command::Outline {
                    rect: Rect::new(
                        center.x - 5.0 * unit,
                        center.y - 5.0 * unit,
                        10.0 * unit,
                        10.0 * unit,
                    ),
                    radius: unit,
                    width: unit,
                    color: ink,
                });
                scene.push(block(center, unit, [-3.0, -5.0, 2.0, -2.0], ink));
                scene.push(block(center, unit, [-3.0, 1.0, 3.0, 5.0], ink));
            }
            Icon::Import => {
                let unit = side / ICON_SIZE;
                let scene = self.scene();
                for bar in [
                    [-5.0, 1.0, -3.0, 6.0],
                    [3.0, 1.0, 5.0, 6.0],
                    [-5.0, 4.0, 5.0, 6.0],
                    [-1.0, -6.0, 1.0, 0.0],
                ] {
                    scene.push(block(center, unit, bar, ink));
                }
                scene.push(Command::Polygon {
                    points: [(-3.5, -1.0), (3.5, -1.0), (0.0, 3.5)]
                        .map(|(x, y)| Point::new(center.x + x * unit, center.y + y * unit))
                        .to_vec(),
                    color: ink,
                });
            }
            Icon::AddTrack => {
                let unit = side / ICON_SIZE;
                let scene = self.scene();
                for bar in [
                    [-6.0, -6.0, 6.0, -4.0],
                    [-6.0, -3.0, 6.0, -1.0],
                    [-1.0, 2.0, 5.0, 4.0],
                    [1.0, 0.0, 3.0, 6.0],
                ] {
                    scene.push(block(center, unit, bar, ink));
                }
            }
            Icon::ZoomFit => {
                let unit = side / ICON_SIZE;
                let scene = self.scene();
                for bar in [
                    [-6.0, -6.0, -2.0, -4.0],
                    [-6.0, -6.0, -4.0, -2.0],
                    [2.0, -6.0, 6.0, -4.0],
                    [4.0, -6.0, 6.0, -2.0],
                    [-6.0, 4.0, -2.0, 6.0],
                    [-6.0, 2.0, -4.0, 6.0],
                    [2.0, 4.0, 6.0, 6.0],
                    [4.0, 2.0, 6.0, 6.0],
                ] {
                    scene.push(block(center, unit, bar, ink));
                }
            }
        }
    }

    pub fn icon_disabled(&mut self, rect: Rect, icon: Icon) {
        let rect = snapped(tidy(rect));
        let p = self.theme().palette;
        let r_ctrl = self.theme().radius(self.theme().radii.control);
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: r_ctrl,
            color: p.surface_panel,
        });
        scene.push(Command::Outline {
            rect,
            radius: r_ctrl,
            width: 1.0,
            color: p.border_subtle,
        });
        let side = ICON_SIZE.min(rect.width).min(rect.height);
        let square = Rect::new(
            (rect.x + (rect.width - side) / 2.0).floor(),
            (rect.y + (rect.height - side) / 2.0).floor(),
            side,
            side,
        );
        self.draw_icon(icon, square, p.text_disabled);
    }

    fn glyph_icon(&mut self, center: Point, glyph: &str, ink: Color) {
        let (scene, system) = self.parts();
        let layout = system.layout(glyph, TEXT_15, None);
        let origin = Point::new(
            reach(center.x - layout.width() / 2.0),
            reach(center.y - layout.height() / 2.0),
        );
        system.draw(scene, &layout, origin, ink);
    }

    fn feedback(&mut self, id: WidgetId, interaction: &Interaction) -> (f32, f32) {
        let hover_target = if interaction.hovered { 1.0 } else { 0.0 };
        let press_target = if interaction.active { 1.0 } else { 0.0 };
        (
            self.ease(id, HOVER_CHANNEL, hover_target, HOVER_SECONDS),
            self.ease(id, PRESS_CHANNEL, press_target, PRESS_SECONDS),
        )
    }
}

fn block(center: Point, unit: f32, [left, top, right, bottom]: [f32; 4], color: Color) -> Command {
    Command::Rect {
        rect: Rect::new(
            center.x + left * unit,
            center.y + top * unit,
            (right - left) * unit,
            (bottom - top) * unit,
        ),
        radius: 0.0,
        color,
    }
}

fn pin_commands(center: Point, side: f32, ink: Color, filled: bool) -> Vec<Command> {
    let offset = |(x, y): (f32, f32)| ((x / PIN_VIEW - 0.5) * side, (y / PIN_VIEW - 0.5) * side);
    let width = PIN_STROKE * side / PIN_VIEW;
    let head = PIN_HEAD.map(offset);
    let mut commands = Vec::new();
    if filled {
        commands.push(Command::Polygon {
            points: head
                .iter()
                .map(|&(x, y)| Point::new(center.x + x, center.y + y))
                .collect(),
            color: ink,
        });
    }
    for (&from, &to) in head.iter().zip(head.iter().cycle().skip(1)) {
        commands.push(stroke(center, width, from, to, ink));
    }
    let [from, to] = PIN_NEEDLE.map(offset);
    commands.push(stroke(center, width, from, to, ink));
    commands
}

fn stroke(center: Point, width: f32, from: (f32, f32), to: (f32, f32), color: Color) -> Command {
    Command::Line {
        from: Point::new(center.x + from.0, center.y + from.1),
        to: Point::new(center.x + to.0, center.y + to.1),
        width,
        color,
    }
}
