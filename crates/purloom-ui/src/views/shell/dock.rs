use purloom_gfx::{Color, Command, Point, Rect};

use crate::layout::{column, inset, split_left, split_right, tidy, Size};
use crate::paint::{pixel_loader, pixel_loader_size};
use crate::theme::{
    BASELINE_ALPHA, BORDER_SUBTLE, RADIUS_CONTROL, SHELL_INSET, SPACE_2, SPACE_3, SURFACE_PANEL,
    TEXT_11, TEXT_12, TEXT_13, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WAVE_MIX,
};
use crate::views::WaveLook;
use crate::{Align, Icon, Ui, WidgetId};

const DOCK: WidgetId = WidgetId::new("shell.dock");
const CLOSE: WidgetId = DOCK.child(1);
const SWATCH: Rect = Rect::new(0.0, 0.0, 6.0, 16.0);
const CLOSE_SIDE: f32 = 24.0;
const FACT_GAP: f32 = 22.0;
const LABEL_GAP: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockView<'a> {
    pub title: &'a str,
    pub color: Color,
    /// Pairs of a label and its value, left to right.
    pub facts: &'a [(String, String)],
    /// Columns count from the left edge of the waveform well.
    pub wave: &'a WaveLook,
    pub missing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockAction {
    Close,
}

fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    }
}

impl Ui {
    pub(super) fn dock(&mut self, rect: Rect, view: &DockView) -> Option<DockAction> {
        let rect = tidy(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: SURFACE_PANEL,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, 1.0),
            radius: 0.0,
            color: BORDER_SUBTLE,
        });
        self.push_clip(rect);
        let body = inset(rect, SPACE_3, SPACE_2);
        let lines = column(
            body,
            &[
                Size::Fixed(CLOSE_SIDE),
                Size::Fixed(TEXT_12.line_height),
                Size::Fill(1.0),
            ],
            SPACE_2,
        );
        let action = self.dock_header(lines[0], view);
        self.dock_facts(lines[1], view.facts);
        self.dock_wave(lines[2], view);
        self.pop_clip();
        action
    }

    fn dock_header(&mut self, line: Rect, view: &DockView) -> Option<DockAction> {
        let (rest, close) = split_right(line, CLOSE_SIDE);
        let swatch = Rect::new(
            line.x,
            (line.center().y - SWATCH.height / 2.0).round(),
            SWATCH.width,
            SWATCH.height,
        );
        self.scene().push(Command::Rect {
            rect: swatch,
            radius: 2.0,
            color: view.color,
        });
        let (_, title) = split_left(rest, SWATCH.width + SPACE_2);
        self.label(
            title,
            view.title,
            TEXT_13.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        self.icon_button(CLOSE, close, Icon::Close)
            .clicked
            .then_some(DockAction::Close)
    }

    fn dock_facts(&mut self, line: Rect, facts: &[(String, String)]) {
        let mut x = line.x;
        for (label, value) in facts {
            let text = self.text();
            let label_width = text.layout(label, TEXT_11, None).width();
            let value_width = text.layout(value, TEXT_12.mono(), None).width();
            let width = label_width + LABEL_GAP + value_width;
            if x + width > line.right() {
                break;
            }
            let first = Rect::new(x, line.y, label_width, line.height);
            self.label(first, label, TEXT_11, TEXT_MUTED, Align::Start);
            let second = Rect::new(
                x + label_width + LABEL_GAP,
                line.y,
                value_width,
                line.height,
            );
            self.label(second, value, TEXT_12.mono(), TEXT_SECONDARY, Align::Start);
            x += width + FACT_GAP;
        }
    }

    fn dock_wave(&mut self, well: Rect, view: &DockView) {
        if well.width <= 0.0 || well.height <= 0.0 {
            return;
        }
        self.scene().push(Command::Rect {
            rect: well,
            radius: RADIUS_CONTROL,
            color: SHELL_INSET,
        });
        let ink = view.color.mix(TEXT_PRIMARY, WAVE_MIX);
        let mid = well.y + well.height / 2.0;
        if view.missing {
            self.label(
                well,
                "The audio file is missing",
                TEXT_12,
                TEXT_MUTED,
                Align::Center,
            );
            return;
        }
        match view.wave {
            WaveLook::Absent => {
                self.label(well, "No waveform", TEXT_12, TEXT_MUTED, Align::Center);
            }
            WaveLook::Loading => {
                let baseline = Rect::new(well.x, mid.round(), well.width, 1.0);
                self.scene().push(Command::Rect {
                    rect: baseline,
                    radius: 0.0,
                    color: ink.with_alpha(BASELINE_ALPHA),
                });
                let side = pixel_loader_size();
                let seconds = self.now();
                let at = Point::new(
                    (well.center().x - side / 2.0).round(),
                    (mid - side / 2.0).round(),
                );
                pixel_loader(self.scene(), at, seconds);
            }
            WaveLook::Columns { first, values } => {
                let half = (well.height - 2.0 * SPACE_2) / 2.0;
                let scene = self.scene();
                scene.push(Command::Rect {
                    rect: Rect::new(well.x, mid.round(), well.width, 1.0),
                    radius: 0.0,
                    color: ink.with_alpha(BASELINE_ALPHA * 0.5),
                });
                for (offset, value) in values.iter().enumerate() {
                    let column = i64::from(*first) + offset as i64;
                    let Some((min, max)) = value else { continue };
                    if column < 0 || column as f32 >= well.width {
                        continue;
                    }
                    let (low, high) = (unit(*min).min(unit(*max)), unit(*min).max(unit(*max)));
                    let top = (mid - high * half).round();
                    let bottom = (mid - low * half).round().max(top + 1.0);
                    scene.push(Command::Rect {
                        rect: Rect::new(well.x + column as f32, top, 1.0, bottom - top),
                        radius: 0.0,
                        color: ink,
                    });
                }
            }
        }
    }
}
