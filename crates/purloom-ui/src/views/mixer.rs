use purloom_gfx::{Color, Command, Rect};

use super::grip::{grip_steps, Held};
use super::{gain_text, pan_text, ControlPhase};
use crate::layout::{inset, split_bottom, split_left, split_top, tidy};
use crate::theme::{
    ACCENT_RECORD, ACCENT_SELECTION, SHELL_BASE, SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_11,
    TEXT_12, TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TRACK_MASTER,
};
use crate::widgets::fader_track;
use crate::{Align, Axis, Fader, Material, Modifiers, Scroll, Slider, Ui, WidgetId};

const MIXER: WidgetId = WidgetId::new("mixer");
const BAR: WidgetId = MIXER.child(1);
const SELECT: u64 = 100;
const MUTE: u64 = 200;
const SOLO: u64 = 300;
const ARM: u64 = 400;
const PAN: u64 = 500;
const FADER: u64 = 600;
const DEVICES: u64 = 700;
const MAX_GAIN: f32 = 4.0;
const STRIP_WIDTH: f32 = 116.0;
const MASTER_WIDTH: f32 = 96.0;
const BAR_HEIGHT: f32 = 12.0;
const HEADER: f32 = 24.0;
const TOGGLE: f32 = 26.0;
const SLIDER: f32 = 24.0;
const DEVICE_ROW: f32 = 16.0;
const MAX_DEVICE_ROWS: usize = 3;
const METER_WIDTH: f32 = 14.0;

pub fn fader_unit(gain: f32) -> f32 {
    if gain.is_nan() {
        return 0.0;
    }
    (gain.clamp(0.0, MAX_GAIN) / MAX_GAIN).cbrt()
}

pub fn fader_gain(unit: f32) -> f32 {
    if unit.is_nan() {
        return 0.0;
    }
    MAX_GAIN * unit.clamp(0.0, 1.0).powi(3)
}

#[derive(Clone, Debug, PartialEq)]
pub struct MixStrip {
    pub name: String,
    pub color: Color,
    pub selected: bool,
    pub gain: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub armed: bool,
    pub can_arm: bool,
    pub arm_note: Option<String>,
    pub devices: Vec<String>,
    pub level_db: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixerView<'a> {
    pub strips: &'a [MixStrip],
    pub master: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MixerAction {
    Select {
        track: usize,
        modifiers: Modifiers,
    },
    Gain {
        track: usize,
        gain: f32,
        phase: ControlPhase,
    },
    Pan {
        track: usize,
        pan: f32,
        phase: ControlPhase,
    },
    Mute(usize),
    Solo {
        track: usize,
        modifiers: Modifiers,
    },
    Arm(usize),
    Devices(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Control {
    Gain(usize),
    Pan(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixerState {
    held: Option<Held<Control>>,
    pub scroll: Scroll,
}

pub fn mixer_strip_rect(area: Rect, index: usize, scroll: f32) -> Rect {
    let area = tidy(area);
    let body = Rect::new(
        area.x,
        area.y,
        area.width,
        (area.height - BAR_HEIGHT).max(0.0),
    );
    Rect::new(
        body.x + SPACE_2 + index as f32 * (STRIP_WIDTH + SPACE_2) - scroll,
        body.y + SPACE_2,
        STRIP_WIDTH,
        (body.height - 2.0 * SPACE_2).max(0.0),
    )
}

pub fn page_strip_rect(area: Rect, index: usize, scroll: f32) -> Rect {
    let area = tidy(area);
    let (_, body) = split_bottom(area, BAR_HEIGHT);
    let (_, strips) = crate::layout::split_right(body, MASTER_WIDTH + SPACE_2);
    mixer_strip_rect(
        Rect::new(strips.x, strips.y, strips.width, strips.height + BAR_HEIGHT),
        index,
        scroll,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripGeometry {
    pub name: Rect,
    pub mute: Rect,
    pub solo: Rect,
    pub arm: Rect,
    pub note: Rect,
    pub pan: Rect,
    pub pan_text: Rect,
    pub devices: Rect,
    pub fader: Rect,
    pub meter: Rect,
}

fn strip_meter(fader: Rect) -> Rect {
    let track = fader_track(fader);
    Rect::new(
        fader.right() - METER_WIDTH,
        track.y,
        METER_WIDTH,
        track.height,
    )
}

pub fn strip_geometry(rect: Rect, devices: usize) -> StripGeometry {
    let inner = inset(rect, SPACE_2, SPACE_2);
    let (head, rest) = split_top(inner, HEADER);
    let (_, name) = split_left(head, 6.0);
    let name = Rect::new(
        name.x + SPACE_2,
        name.y,
        (name.width - SPACE_2).max(0.0),
        name.height,
    );
    let (toggles, rest) = split_top(inset(rest, 0.0, SPACE_1), TOGGLE);
    let cell = |index: f32| {
        Rect::new(
            toggles.x + index * (TOGGLE + SPACE_1),
            toggles.y,
            TOGGLE,
            TOGGLE,
        )
    };
    let (note, rest) = split_top(rest, TEXT_10.line_height + 2.0);
    let (pan, rest) = split_top(inset(rest, 0.0, SPACE_1), SLIDER);
    let (pan_text, rest) = split_top(rest, TEXT_11.line_height);
    let rows = devices.clamp(1, MAX_DEVICE_ROWS) as f32;
    let (list, fader_area) = split_bottom(rest, rows * DEVICE_ROW + SPACE_1);
    let fader = inset(fader_area, SPACE_3, 0.0);
    StripGeometry {
        name,
        mute: cell(0.0),
        solo: cell(1.0),
        arm: cell(2.0),
        note,
        pan,
        pan_text,
        devices: list,
        fader,
        meter: strip_meter(fader),
    }
}

impl Ui {
    pub fn mixer_page(
        &mut self,
        area: Rect,
        view: &MixerView,
        state: &mut MixerState,
    ) -> Vec<MixerAction> {
        let area = tidy(area);
        let mut actions = Vec::new();
        if area.width <= 0.0 || area.height <= 0.0 {
            return actions;
        }
        self.scene().push(Command::Rect {
            rect: area,
            radius: 0.0,
            color: SHELL_BASE,
        });
        let (bar, body) = split_bottom(area, BAR_HEIGHT);
        let (master_area, strips_area) = {
            let (master, rest) = crate::layout::split_right(body, MASTER_WIDTH + SPACE_2);
            (master, rest)
        };
        let content = view.strips.len() as f32 * (STRIP_WIDTH + SPACE_2) + SPACE_2;
        let wheel = self.wheel_over(strips_area);
        if wheel != 0.0 {
            state.scroll.offset =
                crate::wheel_offset(content, strips_area.width, state.scroll.offset, wheel);
        }
        self.scrollbar(
            BAR,
            Rect::new(strips_area.x, bar.y, strips_area.width, BAR_HEIGHT),
            Axis::Horizontal,
            content,
            strips_area.width,
            &mut state.scroll,
        );
        self.push_clip(strips_area);
        for (index, strip) in view.strips.iter().enumerate() {
            let rect = mixer_strip_rect(
                Rect::new(
                    strips_area.x,
                    strips_area.y,
                    strips_area.width,
                    strips_area.height + BAR_HEIGHT,
                ),
                index,
                state.scroll.offset,
            );
            if rect.right() < strips_area.x || rect.x > strips_area.right() {
                continue;
            }
            self.mixer_strip(rect, index, strip, state, &mut actions);
        }
        if view.strips.is_empty() {
            self.label(
                strips_area,
                "Add a track to see its channel strip",
                TEXT_12,
                TEXT_MUTED,
                Align::Center,
            );
        }
        self.pop_clip();
        if let Some(levels) = view.master {
            self.master_strip(master_area, levels);
        }
        actions
    }

    fn mixer_strip(
        &mut self,
        rect: Rect,
        index: usize,
        strip: &MixStrip,
        state: &mut MixerState,
        actions: &mut Vec<MixerAction>,
    ) {
        let id = |base: u64| MIXER.child(base + index as u64);
        self.panel(rect, Material::Raised);
        if strip.selected {
            self.scene().push(Command::Outline {
                rect,
                radius: crate::theme::RADIUS_PANEL,
                width: 2.0,
                color: ACCENT_SELECTION,
            });
        }
        let g = strip_geometry(rect, strip.devices.len());
        let inner = inset(rect, SPACE_2, SPACE_2);
        let (head, _) = split_top(inner, HEADER);
        self.scene().push(Command::Rect {
            rect: Rect::new(head.x, head.y + 3.0, 6.0, head.height - 6.0),
            radius: 2.0,
            color: strip.color,
        });
        let hit = self.interact(id(SELECT), g.name);
        self.label(
            g.name,
            &strip.name,
            TEXT_13.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        if hit.clicked {
            actions.push(MixerAction::Select {
                track: index,
                modifiers: hit.modifiers,
            });
        }
        let mute = self.toggle(id(MUTE), g.mute, "M", strip.mute);
        let solo = self.toggle(id(SOLO), g.solo, "S", strip.solo);
        if mute.clicked {
            actions.push(MixerAction::Mute(index));
        }
        if solo.clicked {
            actions.push(MixerAction::Solo {
                track: index,
                modifiers: solo_modifiers(&*self),
            });
        }
        if strip.can_arm {
            let arm = self.toggle(id(ARM), g.arm, "R", strip.armed);
            if arm.clicked {
                actions.push(MixerAction::Arm(index));
            }
        } else {
            self.label(g.arm, "R", TEXT_11, TEXT_DISABLED, Align::Center);
        }
        if let Some(text) = &strip.arm_note {
            let ink = if strip.armed {
                ACCENT_RECORD
            } else {
                TEXT_MUTED
            };
            self.label(g.note, text, TEXT_10, ink, Align::Start);
        }
        let shown_pan = strip.pan.clamp(-1.0, 1.0);
        let pan = self.slider(
            id(PAN),
            g.pan,
            &Slider {
                value: (shown_pan + 1.0) / 2.0,
                default: 0.5,
                bipolar: true,
                color: strip.color,
            },
        );
        for (phase, unit) in grip_steps(
            &mut state.held,
            Control::Pan(index),
            (shown_pan + 1.0) / 2.0,
            &pan,
        ) {
            actions.push(MixerAction::Pan {
                track: index,
                pan: unit * 2.0 - 1.0,
                phase,
            });
        }
        let shown = pan.changed.map_or(shown_pan, |unit| unit * 2.0 - 1.0);
        self.label(
            g.pan_text,
            &pan_text(shown),
            TEXT_11.mono(),
            TEXT_SECONDARY,
            Align::Center,
        );
        let unit = fader_unit(strip.gain);
        let fader = self.fader(
            id(FADER),
            g.fader,
            &Fader {
                value: unit,
                default: fader_unit(1.0),
                display: &gain_text(strip.gain),
                color: strip.color,
            },
        );
        for (phase, value) in grip_steps(&mut state.held, Control::Gain(index), unit, &fader) {
            actions.push(MixerAction::Gain {
                track: index,
                gain: fader_gain(value),
                phase,
            });
        }
        if g.meter.height >= 1.0 {
            match strip.level_db {
                Some(levels) => self.meter(g.meter, levels),
                None => self.meter_idle(g.meter),
            }
        }
        self.device_list(g.devices, index, strip, actions);
    }

    fn device_list(
        &mut self,
        list: Rect,
        index: usize,
        strip: &MixStrip,
        actions: &mut Vec<MixerAction>,
    ) {
        if strip.devices.is_empty() {
            self.label(list, "No devices", TEXT_10, TEXT_DISABLED, Align::Start);
            return;
        }
        let hit = self.interact(MIXER.child(DEVICES + index as u64), list);
        if hit.clicked {
            actions.push(MixerAction::Devices(index));
        }
        for (row, name) in strip.devices.iter().take(MAX_DEVICE_ROWS).enumerate() {
            let line = Rect::new(
                list.x,
                list.y + row as f32 * DEVICE_ROW,
                list.width,
                DEVICE_ROW,
            );
            let more = row + 1 == MAX_DEVICE_ROWS && strip.devices.len() > MAX_DEVICE_ROWS;
            let text = if more {
                format!("{name} +{}", strip.devices.len() - MAX_DEVICE_ROWS)
            } else {
                name.clone()
            };
            self.label(line, &text, TEXT_10, TEXT_SECONDARY, Align::Start);
        }
    }

    fn master_strip(&mut self, area: Rect, levels: [f32; 2]) {
        let rect = Rect::new(
            area.x + SPACE_2,
            area.y + SPACE_2,
            (area.width - SPACE_2).max(0.0),
            (area.height - 2.0 * SPACE_2).max(0.0),
        );
        self.panel(rect, Material::Raised);
        let inner = inset(rect, SPACE_2, SPACE_2);
        let (head, rest) = split_top(inner, HEADER);
        self.scene().push(Command::Rect {
            rect: Rect::new(head.x, head.y + 3.0, 6.0, head.height - 6.0),
            radius: 2.0,
            color: TRACK_MASTER,
        });
        let title = Rect::new(head.x + 14.0, head.y, head.width - 14.0, head.height);
        self.label(
            title,
            "Master",
            TEXT_13.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        let (text, meter) = split_bottom(rest, TEXT_11.line_height + SPACE_2);
        self.meter(inset(meter, 26.0, SPACE_1), levels);
        let peak = levels[0].max(levels[1]);
        let shown = if peak.is_nan() || peak <= -60.0 {
            "-inf".to_owned()
        } else {
            format!("{peak:.1} dB")
        };
        self.label(text, &shown, TEXT_11.mono(), TEXT_SECONDARY, Align::Center);
    }
}

fn solo_modifiers(ui: &Ui) -> Modifiers {
    ui.events()
        .iter()
        .rev()
        .find_map(|event| match event {
            crate::Event::PointerPressed { modifiers, .. } => Some(*modifiers),
            crate::Event::ButtonPressed { modifiers, .. } => Some(*modifiers),
            _ => None,
        })
        .unwrap_or_default()
}
