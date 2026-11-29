use purloom_gfx::{Color, Command, Point, Rect};

use crate::layout::{inset, split_left, split_right, tidy};
use crate::paint::{pixel_loader_colored, pixel_loader_size};
use crate::theme::{SemanticPalette, SPACE_2, SPACE_3, SPACE_4, TEXT_11, TEXT_12};
use crate::{Align, ButtonKind, Ui, WidgetId};

const STATUS: WidgetId = WidgetId::new("shell.status");
const CANCEL: WidgetId = STATUS.child(1);
const CHIP_MAX: f32 = 260.0;
const CHIP_ROOM: f32 = 0.7;
const PROGRESS_WIDTH: f32 = 120.0;
const CANCEL_WIDTH: f32 = 56.0;
const CANCEL_HEIGHT: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warning,
    Error,
}

impl Tone {
    pub(super) fn ink(self, palette: &SemanticPalette) -> Color {
        match self {
            Self::Info => palette.text_secondary,
            Self::Warning => palette.accent_playhead,
            Self::Error => palette.accent_record,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioChip<'a> {
    pub text: &'a str,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusView<'a> {
    pub project: &'a str,
    pub busy: Option<&'a str>,
    pub progress: Option<Option<f32>>,
    pub cancelable: bool,
    pub message: Option<(&'a str, Tone)>,
    pub audio: Option<AudioChip<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusAction {
    CancelJob,
}

impl Ui {
    pub(super) fn status_bar(&mut self, rect: Rect, view: &StatusView) -> Option<StatusAction> {
        let rect = tidy(rect);
        let p = self.theme().palette;
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        self.push_clip(rect);
        let inner = inset(rect, SPACE_3, 0.0);
        let mut action = None;
        let mut free = inner;
        if let Some(chip) = view.audio {
            let roomy = view.busy.is_none() && view.message.is_none();
            let cap = if roomy {
                (inner.width * CHIP_ROOM).floor()
            } else {
                CHIP_MAX
            };
            let width = self
                .text()
                .layout(chip.text, TEXT_11.mono(), None)
                .width()
                .ceil()
                .min(cap)
                + 2.0;
            let (right, rest) = split_right(free, width);
            self.label(
                right,
                chip.text,
                TEXT_11.mono(),
                chip.tone.ink(&p),
                Align::End,
            );
            free = Rect::new(rest.x, rest.y, (rest.width - SPACE_4).max(0.0), rest.height);
        }
        let name_width = (free.width * 0.3).floor();
        let (name, rest) = split_left(free, name_width);
        self.label(
            name,
            view.project,
            TEXT_12.medium(),
            p.text_primary,
            Align::Start,
        );
        let rest = Rect::new(
            rest.x + SPACE_4,
            rest.y,
            (rest.width - SPACE_4).max(0.0),
            rest.height,
        );
        if let Some(job) = view.busy {
            action = self.job_row(rest, job, view);
        } else if let Some((text, tone)) = view.message {
            self.label(rest, text, TEXT_12, tone.ink(&p), Align::Start);
        }
        self.pop_clip();
        action
    }

    fn job_row(&mut self, rect: Rect, job: &str, view: &StatusView) -> Option<StatusAction> {
        let p = self.theme().palette;
        let side = pixel_loader_size();
        let seconds = self.now();
        let origin = Point::new(rect.x, (rect.center().y - side / 2.0).round());
        if rect.width >= side {
            pixel_loader_colored(self.scene(), origin, seconds, p.pixel_on, p.pixel_off);
        }
        let mut free = Rect::new(
            rect.x + side + SPACE_2,
            rect.y,
            (rect.width - side - SPACE_2).max(0.0),
            rect.height,
        );
        let mut action = None;
        if view.cancelable && free.width >= CANCEL_WIDTH {
            let (right, rest) = split_right(free, CANCEL_WIDTH);
            let button = Rect::new(
                right.x,
                (right.center().y - CANCEL_HEIGHT / 2.0).round(),
                right.width,
                CANCEL_HEIGHT,
            );
            if self
                .action_button(CANCEL, button, "Cancel", ButtonKind::Plain, true)
                .clicked
            {
                action = Some(StatusAction::CancelJob);
            }
            free = Rect::new(rest.x, rest.y, (rest.width - SPACE_2).max(0.0), rest.height);
        }
        if let Some(fraction) = view.progress {
            if free.width >= PROGRESS_WIDTH + SPACE_4 {
                let bar = Rect::new(
                    free.right() - PROGRESS_WIDTH,
                    (free.center().y - 3.0).round(),
                    PROGRESS_WIDTH,
                    6.0,
                );
                self.progress_bar(bar, fraction);
                free = Rect::new(
                    free.x,
                    free.y,
                    (free.width - PROGRESS_WIDTH - SPACE_3).max(0.0),
                    free.height,
                );
            }
        }
        self.label(
            free,
            job,
            TEXT_12,
            p.accent_run.mix(p.text_primary, 0.5),
            Align::Start,
        );
        action
    }
}
