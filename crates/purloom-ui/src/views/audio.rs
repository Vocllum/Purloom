use purloom_gfx::{Color, Command, Point, Rect};

use super::touch::{finite, Pad, Stroke};
use super::{ClipEdge, DragPhase, WaveLook, ZOOM_STEP};
use crate::layout::{split_bottom, split_right, split_top, tidy};
use crate::paint::{pixel_loader, pixel_loader_size};
use crate::theme::{
    ACCENT_PLAYHEAD, ACCENT_SELECTION, BASELINE_ALPHA, BORDER_STRONG, BORDER_SUBTLE, DIMMED_ALPHA,
    GHOST_BORDER_ALPHA, GHOST_FILL_ALPHA, GRID_BAR_LINE, GRID_LINE, GUIDE_LINE, HIGHLIGHT,
    PLAYHEAD_GLOW, PLAY_START_MARK, RADIUS_MARK, RULER_BACKGROUND, SHELL_INSET, SPACE_2,
    SURFACE_PANEL, SURFACE_RAISED, TEXT_10, TEXT_11, TEXT_12, TEXT_DISABLED, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, WAVE_MIX,
};
use crate::timeline::{ruler, MeterEntry, RulerLevel, RulerMark, Viewport};
use crate::{Align, Axis, ButtonKind, CursorIcon, Icon, Modifiers, Scroll, Ui, WidgetId};

const ROOT: WidgetId = WidgetId::new("audio.editor");
const WAVE: WidgetId = ROOT.child(1);
const HBAR: WidgetId = ROOT.child(2);
const SPLIT: WidgetId = ROOT.child(3);
const FIT: WidgetId = ROOT.child(4);
const ZOOM_OUT: WidgetId = ROOT.child(5);
const ZOOM_IN: WidgetId = ROOT.child(6);

const TOOLS_HEIGHT: f32 = 28.0;
const RULER_ROW: f32 = 22.0;
const BAR: f32 = 12.0;
const BUTTON_GAP: f32 = 4.0;
const SPLIT_WIDTH: f32 = 72.0;
const FIT_WIDTH: f32 = 44.0;
const ZOOM_SIDE: f32 = 28.0;
const MIN_BUTTON_PX: f32 = 8.0;
const HANDLE_REACH: f32 = 6.0;
const EDGE_BAR: f32 = 2.0;
const EDGE_MARGIN: f32 = 12.0;
const GRIP_WIDTH: f32 = 8.0;
const GRIP_HEIGHT: f32 = 22.0;
const FACT_GAP: f32 = 22.0;
const LABEL_GAP: f32 = 6.0;
const MIN_GRID_PX: f64 = 12.0;
const GRID_LINES: i64 = 4_096;
const WHEEL_ZOOM: f64 = 1.2;
const LIMIT: f64 = 1.0e12;
const PLAY_START_GLYPH: &str = "\u{25BC}";
const MISSING_TEXT: &str = "The audio file is missing";
const NO_WAVE_TEXT: &str = "No waveform";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioView<'a> {
    pub facts: &'a [(String, String)],
    pub wave: &'a WaveLook,
    pub lead: &'a WaveLook,
    pub tail: &'a WaveLook,
    pub missing: bool,
    pub clip: (i64, i64),
    pub preview: Option<(i64, i64)>,
    pub guide: Option<i64>,
    pub viewport: Viewport,
    pub content_ticks: f64,
    pub meters: &'a [MeterEntry],
    pub grid_step: i64,
    pub play_start: i64,
    pub playhead: Option<i64>,
    pub color: Color,
    pub can_split: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AudioAction {
    Trim {
        edge: ClipEdge,
        phase: DragPhase,
        tick: f64,
        modifiers: Modifiers,
    },
    SetPlayStart {
        tick: f64,
    },
    Split,
    Fit,
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ScrollTimeline {
        left_ticks: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioLayout {
    pub facts: Rect,
    pub split: Rect,
    pub fit: Rect,
    pub zoom_out: Rect,
    pub zoom_in: Rect,
    pub ruler: Rect,
    pub wave: Rect,
    pub hbar: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    horizontal: Scroll,
    pad: Pad,
    grab: Option<ClipEdge>,
}

impl AudioState {
    pub fn grab(&self) -> Option<ClipEdge> {
        self.grab
    }
}

pub fn audio_layout(rect: Rect) -> AudioLayout {
    let rect = tidy(rect);
    let (tools, rest) = split_top(rect, TOOLS_HEIGHT);
    let (ruler_row, rest) = split_top(rest, RULER_ROW);
    let (hbar_row, wave) = split_bottom(rest, BAR);
    let mut left = tools;
    let mut take = |width: f32| {
        let (cell, rest) = split_right(left, width);
        let (_, rest) = split_right(rest, BUTTON_GAP);
        left = rest;
        cell
    };
    let split = take(SPLIT_WIDTH);
    let zoom_in = take(ZOOM_SIDE);
    let zoom_out = take(ZOOM_SIDE);
    let fit = take(FIT_WIDTH);
    AudioLayout {
        facts: left,
        split,
        fit,
        zoom_out,
        zoom_in,
        ruler: Rect::new(ruler_row.x, ruler_row.y, wave.width, ruler_row.height),
        wave,
        hbar: Rect::new(hbar_row.x, hbar_row.y, wave.width, hbar_row.height),
    }
}

fn fill(ui: &mut Ui, rect: Rect, color: Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        ui.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color,
        });
    }
}

fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    }
}

struct Frame<'a> {
    view: &'a AudioView<'a>,
    layout: AudioLayout,
}

impl Frame<'_> {
    fn x(&self, tick: i64) -> f32 {
        self.layout.wave.x + self.view.viewport.tick_to_px(tick as f64)
    }

    fn shows(&self, x: f32) -> bool {
        let well = self.layout.wave;
        x.is_finite() && x >= well.x - EDGE_MARGIN && x <= well.right() + EDGE_MARGIN
    }

    fn tick_at(&self, x: f32) -> f64 {
        self.view
            .viewport
            .px_to_tick(f64::from(x) - f64::from(self.layout.wave.x))
    }

    fn pick(&self, at: Point) -> Option<ClipEdge> {
        let start = self.x(self.view.clip.0);
        let end = self.x(self.view.clip.1);
        let near = |edge: f32| (at.x - edge).abs() <= HANDLE_REACH;
        match (near(start), near(end)) {
            (true, true) => Some(if (at.x - start).abs() < (at.x - end).abs() {
                ClipEdge::Start
            } else {
                ClipEdge::End
            }),
            (true, false) => Some(ClipEdge::Start),
            (false, true) => Some(ClipEdge::End),
            (false, false) => None,
        }
    }
}

impl Ui {
    pub fn audio_editor(
        &mut self,
        rect: Rect,
        view: &AudioView,
        state: &mut AudioState,
    ) -> Vec<AudioAction> {
        let layout = audio_layout(rect);
        let frame = Frame { view, layout };
        let marks = ruler(view.viewport, f64::from(layout.wave.width), view.meters);
        let mut actions = Vec::new();
        self.audio_tools(&frame, &mut actions);
        self.audio_ruler(&frame, &marks);
        self.audio_wave(&frame, &marks);
        self.audio_marks(&frame);
        self.audio_navigation(&frame, state, &mut actions);
        self.audio_input(&frame, state, &mut actions);
        actions
    }

    fn audio_tools(&mut self, f: &Frame, actions: &mut Vec<AudioAction>) {
        let l = f.layout;
        self.audio_facts(l.facts, f.view.facts);
        let roomy = |rect: Rect| rect.width >= MIN_BUTTON_PX;
        if roomy(l.fit) && self.button(FIT, l.fit, "Fit").clicked {
            actions.push(AudioAction::Fit);
        }
        let anchor_px = l.wave.width / 2.0;
        if roomy(l.zoom_out) && self.icon_button(ZOOM_OUT, l.zoom_out, Icon::Minus).clicked {
            actions.push(AudioAction::Zoom {
                anchor_px,
                factor: 1.0 / ZOOM_STEP,
            });
        }
        if roomy(l.zoom_in) && self.icon_button(ZOOM_IN, l.zoom_in, Icon::Plus).clicked {
            actions.push(AudioAction::Zoom {
                anchor_px,
                factor: ZOOM_STEP,
            });
        }
        if roomy(l.split) {
            let enabled = f.view.can_split;
            let split = self.action_button(SPLIT, l.split, "Split", ButtonKind::Primary, enabled);
            if split.clicked {
                actions.push(AudioAction::Split);
            }
        }
    }

    fn audio_facts(&mut self, line: Rect, facts: &[(String, String)]) {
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

    fn audio_ruler(&mut self, f: &Frame, marks: &[RulerMark]) {
        let l = f.layout;
        fill(self, l.ruler, RULER_BACKGROUND);
        fill(
            self,
            Rect::new(l.ruler.x, l.ruler.bottom() - 1.0, l.ruler.width, 1.0),
            BORDER_SUBTLE,
        );
        self.push_clip(l.ruler);
        for mark in marks {
            let x = f.x(mark.tick).round();
            let (height, color) = match mark.level {
                RulerLevel::Bar => (l.ruler.height, TEXT_DISABLED),
                RulerLevel::Beat => ((l.ruler.height / 2.0).floor(), BORDER_STRONG),
                RulerLevel::Tick => ((l.ruler.height / 3.0).floor(), BORDER_STRONG),
            };
            fill(
                self,
                Rect::new(x, l.ruler.bottom() - height, 1.0, height),
                color,
            );
            if let Some(text) = &mark.label {
                self.label(
                    Rect::new(x + 3.0, l.ruler.y + 1.0, 80.0, 14.0),
                    text,
                    TEXT_10,
                    TEXT_SECONDARY,
                    Align::Start,
                );
            }
        }
        self.pop_clip();
    }

    fn audio_wave(&mut self, f: &Frame, marks: &[RulerMark]) {
        let view = f.view;
        let well = f.layout.wave;
        if well.width <= 0.0 || well.height <= 0.0 {
            return;
        }
        self.push_clip(well);
        fill(self, well, SHELL_INSET);
        let (x0, x1) = (f.x(view.clip.0).round(), f.x(view.clip.1).round());
        let inside = Rect::new(
            x0.max(well.x),
            well.y,
            (x1.min(well.right()) - x0.max(well.x)).max(0.0),
            well.height,
        );
        fill(self, inside, SURFACE_RAISED);
        self.audio_grid(f, marks);
        let ink = view.color.mix(TEXT_PRIMARY, WAVE_MIX);
        let mid = well.y + (well.height / 2.0).floor();
        fill(
            self,
            Rect::new(well.x, mid, well.width, 1.0),
            ink.with_alpha(BASELINE_ALPHA * 0.5),
        );
        let half = (well.height / 2.0 - SPACE_2).max(1.0);
        let dim = ink.with_alpha(DIMMED_ALPHA);
        self.audio_columns(well, view.lead, dim, (mid, half));
        self.audio_columns(well, view.tail, dim, (mid, half));
        self.audio_columns(well, view.wave, ink, (mid, half));
        self.audio_notice(f);
        self.audio_preview(f);
        self.audio_handles(f, (x0, x1));
        self.pop_clip();
    }

    fn audio_grid(&mut self, f: &Frame, marks: &[RulerMark]) {
        let view = f.view;
        let well = f.layout.wave;
        for mark in marks {
            let color = if mark.level == RulerLevel::Bar {
                GRID_BAR_LINE
            } else {
                GRID_LINE
            };
            let x = f.x(mark.tick).round();
            fill(self, Rect::new(x, well.y, 1.0, well.height), color);
        }
        let step = view.grid_step;
        if step > 0 && step as f64 * view.viewport.scale >= MIN_GRID_PX {
            let left = view.viewport.px_to_tick(0.0);
            let right = view.viewport.px_to_tick(f64::from(well.width));
            let first = (left / step as f64).ceil() as i64;
            let last = (right / step as f64).floor() as i64;
            for index in first..=last.min(first.saturating_add(GRID_LINES)) {
                let x = f.x(index.saturating_mul(step)).round();
                fill(
                    self,
                    Rect::new(x, well.y, 1.0, well.height),
                    GRID_LINE.with_alpha(0.4),
                );
            }
        }
    }

    fn audio_columns(&mut self, well: Rect, look: &WaveLook, ink: Color, (mid, half): (f32, f32)) {
        let WaveLook::Columns { first, values } = look else {
            return;
        };
        let scene = self.scene();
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

    fn audio_notice(&mut self, f: &Frame) {
        let well = f.layout.wave;
        let view = f.view;
        let text = if view.missing {
            MISSING_TEXT
        } else {
            match view.wave {
                WaveLook::Absent | WaveLook::Notes(_) => NO_WAVE_TEXT,
                WaveLook::Loading => {
                    let side = pixel_loader_size();
                    let seconds = self.now();
                    let at = Point::new(
                        (well.center().x - side / 2.0).round(),
                        (well.center().y - side / 2.0).round(),
                    );
                    pixel_loader(self.scene(), at, seconds);
                    return;
                }
                WaveLook::Columns { .. } => return,
            }
        };
        let width = self.text().layout(text, TEXT_12, None).width();
        let plate = Rect::new(
            (well.center().x - width / 2.0 - 10.0).round(),
            (well.center().y - 12.0).round(),
            width + 20.0,
            24.0,
        );
        self.scene().push(Command::Rect {
            rect: plate,
            radius: RADIUS_MARK,
            color: SURFACE_PANEL.with_alpha(0.94),
        });
        self.scene().push(Command::Outline {
            rect: plate,
            radius: RADIUS_MARK,
            width: 1.0,
            color: BORDER_STRONG,
        });
        self.label(plate, text, TEXT_12, TEXT_MUTED, Align::Center);
    }

    fn audio_preview(&mut self, f: &Frame) {
        let well = f.layout.wave;
        if let Some((start, end)) = f.view.preview {
            let (x0, x1) = (f.x(start).round(), f.x(end).round());
            let span = Rect::new(x0, well.y, (x1 - x0).max(1.0), well.height);
            fill(
                self,
                span.intersect(well),
                ACCENT_SELECTION.with_alpha(GHOST_FILL_ALPHA),
            );
            let edge = ACCENT_SELECTION.with_alpha(GHOST_BORDER_ALPHA.max(0.8));
            if f.shows(x0) {
                fill(self, Rect::new(x0, well.y, EDGE_BAR, well.height), edge);
            }
            if f.shows(x1) {
                fill(
                    self,
                    Rect::new(x1 - EDGE_BAR, well.y, EDGE_BAR, well.height),
                    edge,
                );
            }
        }
        if let Some(tick) = f.view.guide {
            let x = f.x(tick).round();
            if f.shows(x) {
                fill(self, Rect::new(x, well.y, 1.0, well.height), GUIDE_LINE);
            }
        }
    }

    fn audio_handles(&mut self, f: &Frame, (x0, x1): (f32, f32)) {
        let well = f.layout.wave;
        let bars = Rect::new(
            well.x,
            f.layout.ruler.y,
            well.width,
            f.layout.ruler.height + well.height,
        );
        self.push_clip(bars);
        let mid = well.y + (well.height / 2.0).floor();
        for x in [x0, x1 - EDGE_BAR].into_iter().filter(|x| f.shows(*x)) {
            fill(
                self,
                Rect::new(x, bars.y, EDGE_BAR, bars.height),
                f.view.color,
            );
        }
        for x in [x0, x1].into_iter().filter(|x| f.shows(*x)) {
            let grip = Rect::new(
                (x - GRIP_WIDTH / 2.0).round(),
                (mid - GRIP_HEIGHT / 2.0).round(),
                GRIP_WIDTH,
                GRIP_HEIGHT,
            );
            self.scene().push(Command::Rect {
                rect: grip,
                radius: RADIUS_MARK,
                color: f.view.color,
            });
            fill(
                self,
                Rect::new(
                    grip.center().x.floor(),
                    grip.y + 4.0,
                    1.0,
                    grip.height - 8.0,
                ),
                HIGHLIGHT.with_alpha(0.6),
            );
        }
        self.pop_clip();
    }

    fn audio_marks(&mut self, f: &Frame) {
        let l = f.layout;
        let band = Rect::new(
            l.wave.x,
            l.ruler.y,
            l.wave.width,
            l.ruler.height + l.wave.height,
        );
        self.push_clip(band);
        let x = f.x(f.view.play_start).round();
        if f.shows(x) {
            fill(
                self,
                Rect::new(x, l.ruler.y, 1.0, band.height),
                PLAY_START_MARK,
            );
            let (scene, system) = self.parts();
            let glyph = system.layout(PLAY_START_GLYPH, TEXT_11, None);
            let at = Point::new(
                (x + 0.5 - glyph.width() / 2.0).round(),
                l.ruler.bottom() - glyph.height() + 1.0,
            );
            system.draw(scene, &glyph, at, PLAY_START_MARK);
        }
        let head = f.view.playhead.map(|tick| f.x(tick).round());
        if let Some(x) = head.filter(|x| f.shows(*x)) {
            fill(
                self,
                Rect::new(x - 1.0, l.ruler.y, 3.0, band.height),
                PLAYHEAD_GLOW,
            );
            fill(
                self,
                Rect::new(x, l.ruler.y, 1.0, band.height),
                ACCENT_PLAYHEAD,
            );
            self.scene().push(Command::Polygon {
                points: vec![
                    Point::new(x - 5.0, l.ruler.y),
                    Point::new(x + 6.0, l.ruler.y),
                    Point::new(x + 0.5, l.ruler.y + 8.0),
                ],
                color: ACCENT_PLAYHEAD,
            });
        }
        self.pop_clip();
    }

    fn audio_navigation(
        &mut self,
        f: &Frame,
        state: &mut AudioState,
        actions: &mut Vec<AudioAction>,
    ) {
        let l = f.layout;
        let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
        let content_px = (f.view.content_ticks.max(0.0) * scale).min(LIMIT) as f32;
        state.horizontal.offset =
            (f.view.viewport.px_to_tick(0.0) * scale).clamp(0.0, LIMIT) as f32;
        let moved = self.scrollbar(
            HBAR,
            l.hbar,
            Axis::Horizontal,
            content_px,
            l.wave.width,
            &mut state.horizontal,
        );
        if let Some(offset) = moved.changed {
            actions.push(AudioAction::ScrollTimeline {
                left_ticks: f64::from(offset) / scale,
            });
        }
    }

    fn audio_input(&mut self, f: &Frame, state: &mut AudioState, actions: &mut Vec<AudioAction>) {
        let l = f.layout;
        let strokes = state.pad.run(self, WAVE, l.wave);
        let wheel = state.pad.wheel();
        let held = state.pad.modifiers();
        if wheel.x != 0.0 || wheel.y != 0.0 {
            let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
            if held.control && held.alt {
                let anchor_px = self
                    .pointer()
                    .map_or(l.wave.width / 2.0, |at| (at.x - l.wave.x).max(0.0));
                let factor = WHEEL_ZOOM.powf(f64::from(wheel.y).clamp(-8.0, 8.0));
                actions.push(AudioAction::Zoom { anchor_px, factor });
            } else {
                let line = f64::from(crate::SCROLL_LINE_PIXELS);
                let pan = f64::from(wheel.x) + f64::from(wheel.y);
                let left = f.view.viewport.px_to_tick(0.0) - pan * line / scale;
                actions.push(AudioAction::ScrollTimeline {
                    left_ticks: left.clamp(0.0, LIMIT),
                });
            }
        }
        for stroke in strokes {
            audio_stroke(f, state, stroke, actions);
        }
        let pointer = self.pointer().and_then(finite);
        let idle = !self.is_dragging();
        let over = pointer.filter(|at| l.wave.contains(*at) && idle);
        let reaches = match (state.grab, over) {
            (Some(_), _) => true,
            (None, Some(at)) => f.pick(at).is_some(),
            _ => false,
        };
        if reaches {
            self.request_cursor(CursorIcon::ResizeHorizontal);
        }
    }
}

fn audio_stroke(f: &Frame, state: &mut AudioState, stroke: Stroke, actions: &mut Vec<AudioAction>) {
    let trim = |edge: ClipEdge, phase: DragPhase, x: f32, modifiers: Modifiers| AudioAction::Trim {
        edge,
        phase,
        tick: f.tick_at(x),
        modifiers,
    };
    match stroke {
        Stroke::Tap { at, .. } => actions.push(AudioAction::SetPlayStart {
            tick: f.tick_at(at.x),
        }),
        Stroke::Begin {
            from,
            at,
            modifiers,
        } => {
            state.grab = f.pick(from);
            if let Some(edge) = state.grab {
                actions.push(trim(edge, DragPhase::Begin, at.x, modifiers));
            }
        }
        Stroke::Update { at, modifiers, .. } => {
            if let Some(edge) = state.grab {
                actions.push(trim(edge, DragPhase::Update, at.x, modifiers));
            }
        }
        Stroke::End { at, modifiers, .. } => {
            if let Some(edge) = state.grab.take() {
                actions.push(trim(edge, DragPhase::End, at.x, modifiers));
            }
        }
        Stroke::Cancel { from } => {
            if let Some(edge) = state.grab.take() {
                actions.push(trim(edge, DragPhase::Cancel, from.x, Modifiers::default()));
            }
        }
        Stroke::Menu { .. } => {}
    }
}
