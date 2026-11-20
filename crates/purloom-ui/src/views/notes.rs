use purloom_gfx::{Color, Command, Point, Rect};

use super::touch::{finite, Pad, Stroke};
use super::{ClipEdge, ControlPhase, DragPhase};
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    ACCENT_PLAYHEAD, ACCENT_SELECTION, BORDER_STRONG, BORDER_SUBTLE, GRID_BAR_LINE, GRID_LINE,
    HIGHLIGHT, MARQUEE_BORDER, MARQUEE_FILL, RULER_BACKGROUND, SHELL_BASE, SHELL_INSET,
    SURFACE_PANEL, SURFACE_RAISED, TEXT_10, TEXT_11, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::timeline::{ruler, MeterEntry, RulerLevel, Viewport};
use crate::{Align, Axis, CursorIcon, Modifiers, Scroll, Ui, WidgetId};

const ROOT: WidgetId = WidgetId::new("notes");
const GRID: WidgetId = ROOT.child(1);
const STEMS: WidgetId = ROOT.child(2);
const VBAR: WidgetId = ROOT.child(3);
const HBAR: WidgetId = ROOT.child(4);

pub const KEY_ROW: f32 = 14.0;
pub const KEY_COUNT: i32 = 128;
const KEYS_WIDTH: f32 = 52.0;
const RULER_HEIGHT: f32 = 22.0;
const LANE_HEIGHT: f32 = 44.0;
const BAR: f32 = 12.0;
const HANDLE_PX: f32 = 6.0;
const MIN_HANDLED_PX: f32 = 12.0;
const STEM_WIDTH: f32 = 6.0;
const STEM_REACH: f32 = 3.0;
const WHEEL_ZOOM: f64 = 1.2;
const LIMIT: f64 = 1.0e12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteLook {
    pub id: u64,
    pub start: i64,
    pub end: i64,
    pub key: u8,
    pub velocity: u8,
    pub selected: bool,
    pub ghost: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotesView<'a> {
    pub notes: &'a [NoteLook],
    pub clip: (i64, i64),
    pub viewport: Viewport,
    pub content_ticks: f64,
    pub meters: &'a [MeterEntry],
    pub grid_step: i64,
    pub playhead: Option<i64>,
    pub color: Color,
    pub hint: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteAction {
    Tap {
        note: Option<u64>,
        modifiers: Modifiers,
    },
    Create {
        tick: f64,
        key: u8,
    },
    Move {
        note: u64,
        phase: DragPhase,
        delta_ticks: f64,
        delta_keys: i32,
        modifiers: Modifiers,
    },
    Resize {
        note: u64,
        edge: ClipEdge,
        phase: DragPhase,
        tick: f64,
        modifiers: Modifiers,
    },
    Marquee {
        tick_from: f64,
        tick_to: f64,
        key_from: u8,
        key_to: u8,
        modifiers: Modifiers,
    },
    Velocity {
        note: u64,
        velocity: u8,
        phase: ControlPhase,
    },
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ScrollTimeline {
        left_ticks: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotesLayout {
    pub corner: Rect,
    pub keys: Rect,
    pub label: Rect,
    pub ruler: Rect,
    pub grid: Rect,
    pub lane: Rect,
    pub vbar: Rect,
    pub hbar: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Body(u64),
    Edge(u64, ClipEdge),
    Empty,
    Stem(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    id: u64,
    rect: Rect,
    visible: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NotesState {
    pub scroll: Scroll,
    horizontal: Scroll,
    pad: Pad,
    lane: Pad,
    grab: Option<Grab>,
    shown: Vec<Shown>,
    stems: Vec<Shown>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotesOutput {
    pub actions: Vec<NoteAction>,
    pub layout: NotesLayout,
    pub notes: Vec<(u64, Rect)>,
}

pub fn notes_layout(rect: Rect) -> NotesLayout {
    let rect = tidy(rect);
    let (side, main) = split_left(rect, KEYS_WIDTH.min((rect.width / 3.0).floor()));
    let (ruler_row, main) = split_top(main, RULER_HEIGHT);
    let (hbar_row, main) = split_bottom(main, BAR);
    let (lane_row, main) = split_bottom(main, LANE_HEIGHT.min((main.height / 3.0).floor()));
    let (vbar, grid) = split_right(main, BAR);
    let (corner, below) = split_top(side, RULER_HEIGHT);
    let (keys, _) = split_top(below, grid.height);
    NotesLayout {
        corner,
        keys,
        label: Rect::new(side.x, lane_row.y, side.width, lane_row.height),
        ruler: Rect::new(ruler_row.x, ruler_row.y, grid.width, ruler_row.height),
        grid,
        lane: Rect::new(lane_row.x, lane_row.y, grid.width, lane_row.height),
        vbar,
        hbar: Rect::new(hbar_row.x, hbar_row.y, grid.width, hbar_row.height),
    }
}

pub fn key_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(key % 12)],
        i32::from(key / 12) - 2
    )
}

fn is_black(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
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

fn outline(ui: &mut Ui, rect: Rect, width: f32, color: Color) {
    let edges = [
        Rect::new(rect.x, rect.y, rect.width, width),
        Rect::new(rect.x, rect.bottom() - width, rect.width, width),
        Rect::new(rect.x, rect.y, width, rect.height),
        Rect::new(rect.right() - width, rect.y, width, rect.height),
    ];
    for edge in edges {
        fill(ui, edge, color);
    }
}

fn sane(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-LIMIT, LIMIT)
    }
}

struct Frame<'a> {
    view: &'a NotesView<'a>,
    layout: NotesLayout,
    scroll: f32,
}

impl Frame<'_> {
    fn x(&self, tick: i64) -> f32 {
        self.layout.grid.x + self.view.viewport.tick_to_px(tick as f64)
    }

    fn row_top(&self, key: u8) -> f32 {
        self.layout.grid.y + f32::from(127 - key) * KEY_ROW - self.scroll
    }

    fn tick_at(&self, x: f32) -> f64 {
        self.view
            .viewport
            .px_to_tick(f64::from(x) - f64::from(self.layout.grid.x))
    }

    fn key_at(&self, y: f32) -> i32 {
        let row = ((f64::from(y) - f64::from(self.layout.grid.y) + f64::from(self.scroll))
            / f64::from(KEY_ROW))
        .floor();
        (127.0 - sane(row)) as i32
    }

    fn visible_keys(&self) -> std::ops::RangeInclusive<u8> {
        let grid = self.layout.grid;
        let high = self.key_at(grid.y).clamp(0, 127) as u8;
        let low = self.key_at(grid.bottom()).clamp(0, 127) as u8;
        low..=high
    }

    fn note_rect(&self, note: &NoteLook) -> Rect {
        let left = self.x(note.start).round();
        let right = self.x(note.end).round();
        Rect::new(
            left,
            self.row_top(note.key.min(127)) + 1.0,
            (right - left).max(2.0),
            KEY_ROW - 2.0,
        )
    }

    fn velocity_of(&self, y: f32) -> u8 {
        let lane = inset(self.layout.lane, 0.0, 4.0);
        let fraction = f64::from(lane.bottom() - y) / f64::from(lane.height.max(1.0));
        (sane(fraction) * 127.0).round().clamp(1.0, 127.0) as u8
    }
}

fn pick(shown: &[Shown], at: Point) -> Grab {
    let Some(note) = shown.iter().rev().find(|note| note.visible.contains(at)) else {
        return Grab::Empty;
    };
    let reach = if note.rect.width < MIN_HANDLED_PX {
        0.0
    } else {
        HANDLE_PX.min(((note.rect.width - 2.0) / 2.0).floor())
    };
    if at.x < note.rect.x + reach {
        Grab::Edge(note.id, ClipEdge::Start)
    } else if at.x >= note.rect.right() - reach {
        Grab::Edge(note.id, ClipEdge::End)
    } else {
        Grab::Body(note.id)
    }
}

fn pick_stem(stems: &[Shown], at: Point) -> Option<u64> {
    stems
        .iter()
        .rev()
        .find(|stem| stem.visible.contains(at))
        .map(|stem| stem.id)
}

impl Ui {
    pub fn notes_editor(
        &mut self,
        rect: Rect,
        view: &NotesView,
        state: &mut NotesState,
    ) -> NotesOutput {
        let layout = notes_layout(rect);
        let content_rows = KEY_COUNT as f32 * KEY_ROW;
        state.scroll.offset = state
            .scroll
            .offset
            .clamp(0.0, (content_rows - layout.grid.height).max(0.0));
        let frame = Frame {
            view,
            layout,
            scroll: state.scroll.offset,
        };
        let mut actions = Vec::new();
        self.notes_backdrop(&frame);
        let mut shown = Vec::new();
        let mut stems = Vec::new();
        self.notes_draw(&frame, &mut shown, &mut stems);
        self.notes_navigation(&frame, state, &mut actions);
        self.notes_input(&frame, state, &mut actions);
        self.notes_overlay(&frame, state);
        let listed = shown.iter().map(|note| (note.id, note.rect)).collect();
        state.shown = shown;
        state.stems = stems;
        NotesOutput {
            actions,
            layout,
            notes: listed,
        }
    }

    fn notes_backdrop(&mut self, f: &Frame) {
        let l = f.layout;
        fill(self, l.grid, SURFACE_RAISED);
        fill(self, l.ruler, RULER_BACKGROUND);
        fill(self, l.corner, RULER_BACKGROUND);
        fill(self, l.keys, SURFACE_PANEL);
        fill(self, l.label, SURFACE_PANEL);
        fill(self, l.lane, SHELL_INSET);
        fill(self, l.vbar, SHELL_BASE);
        fill(self, l.hbar, SHELL_BASE);
        fill(
            self,
            Rect::new(l.ruler.x, l.ruler.bottom() - 1.0, l.grid.width, 1.0),
            BORDER_SUBTLE,
        );
        fill(
            self,
            Rect::new(l.keys.right() - 1.0, l.keys.y, 1.0, l.keys.height),
            BORDER_SUBTLE,
        );
        self.label(
            inset(l.label, 8.0, 0.0),
            "Velocity",
            TEXT_11,
            TEXT_MUTED,
            Align::Start,
        );
        self.push_clip(l.keys);
        for key in f.visible_keys() {
            let row = Rect::new(l.keys.x, f.row_top(key), l.keys.width - 1.0, KEY_ROW);
            if is_black(key) {
                let short = Rect::new(
                    row.x,
                    row.y + 1.0,
                    (row.width * 0.62).round(),
                    KEY_ROW - 2.0,
                );
                fill(self, short, TEXT_PRIMARY.mix(SURFACE_PANEL, 0.12));
            }
            fill(
                self,
                Rect::new(row.x, row.bottom() - 1.0, row.width, 1.0),
                BORDER_SUBTLE,
            );
            if key % 12 == 0 {
                self.label(
                    Rect::new(row.x + row.width * 0.64, row.y, row.width * 0.36, KEY_ROW),
                    &key_name(key),
                    TEXT_10,
                    TEXT_SECONDARY,
                    Align::Start,
                );
            }
        }
        self.pop_clip();
        self.push_clip(l.grid);
        for key in f.visible_keys() {
            let row = Rect::new(l.grid.x, f.row_top(key), l.grid.width, KEY_ROW);
            if is_black(key) {
                fill(self, row, SHELL_BASE.with_alpha(0.55));
            }
            let line = if key % 12 == 0 {
                GRID_BAR_LINE
            } else {
                GRID_LINE
            };
            fill(self, Rect::new(row.x, row.y - 1.0, row.width, 1.0), line);
        }
        self.pop_clip();
    }

    fn notes_draw(&mut self, f: &Frame, shown: &mut Vec<Shown>, stems: &mut Vec<Shown>) {
        let l = f.layout;
        let view = f.view;
        let marks = ruler(view.viewport, f64::from(l.grid.width), view.meters);
        self.push_clip(Rect::new(
            l.ruler.x,
            l.ruler.y,
            l.grid.width,
            l.ruler.height,
        ));
        for mark in &marks {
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
        self.push_clip(Rect::new(
            l.grid.x,
            l.grid.y,
            l.grid.width,
            l.grid.height + l.lane.height,
        ));
        let span = Rect::new(l.grid.x, l.grid.y, l.grid.width, l.grid.height);
        for mark in &marks {
            let x = f.x(mark.tick).round();
            let color = if mark.level == RulerLevel::Bar {
                GRID_BAR_LINE
            } else {
                GRID_LINE
            };
            fill(self, Rect::new(x, span.y, 1.0, span.height), color);
            fill(self, Rect::new(x, l.lane.y, 1.0, l.lane.height), color);
        }
        let step = view.grid_step;
        if step > 0 && step as f64 * view.viewport.scale >= 12.0 {
            let left = view.viewport.px_to_tick(0.0);
            let right = view.viewport.px_to_tick(f64::from(l.grid.width));
            let first = (left / step as f64).ceil() as i64;
            let last = (right / step as f64).floor() as i64;
            for index in first..=last.min(first.saturating_add(4_096)) {
                let x = f.x(index.saturating_mul(step)).round();
                fill(
                    self,
                    Rect::new(x, span.y, 1.0, span.height),
                    GRID_LINE.with_alpha(0.4),
                );
            }
        }
        let (start, end) = view.clip;
        let (x0, x1) = (f.x(start).round(), f.x(end).round());
        let shade = SHELL_BASE.with_alpha(0.72);
        fill(
            self,
            Rect::new(
                l.grid.x,
                l.grid.y,
                (x0 - l.grid.x).max(0.0),
                l.grid.height + l.lane.height,
            ),
            shade,
        );
        fill(
            self,
            Rect::new(
                x1,
                l.grid.y,
                (l.grid.right() - x1).max(0.0),
                l.grid.height + l.lane.height,
            ),
            shade,
        );
        for x in [x0, x1 - 1.0] {
            fill(
                self,
                Rect::new(
                    x,
                    l.ruler.y,
                    2.0,
                    l.ruler.height + l.grid.height + l.lane.height,
                ),
                view.color,
            );
        }
        self.pop_clip();
        self.push_clip(l.grid);
        for note in view.notes {
            let rect = f.note_rect(note);
            let visible = rect.intersect(l.grid);
            if visible.width <= 0.0 || visible.height <= 0.0 {
                continue;
            }
            self.draw_note(view.color, note, rect);
            if !note.ghost {
                shown.push(Shown {
                    id: note.id,
                    rect,
                    visible,
                });
            }
        }
        self.pop_clip();
        self.push_clip(l.lane);
        let inner = inset(l.lane, 0.0, 4.0);
        for note in view.notes {
            let x = f.x(note.start).round();
            let top = inner.bottom() - f32::from(note.velocity.min(127)) / 127.0 * inner.height;
            let stem = Rect::new(
                x,
                top.round(),
                STEM_WIDTH,
                (inner.bottom() - top).round().max(1.0),
            );
            let color = match (note.selected, note.ghost) {
                (_, true) => view.color.with_alpha(0.4),
                (true, _) => ACCENT_SELECTION,
                _ => view.color.mix(TEXT_PRIMARY, 0.3),
            };
            fill(self, stem, color);
            if !note.ghost {
                let reach = Rect::new(
                    x - STEM_REACH,
                    inner.y,
                    STEM_WIDTH + 2.0 * STEM_REACH,
                    inner.height,
                );
                stems.push(Shown {
                    id: note.id,
                    rect: stem,
                    visible: reach.intersect(l.lane),
                });
            }
        }
        self.pop_clip();
        if let Some(tick) = view.playhead {
            let x = f.x(tick).round();
            let band = Rect::new(
                l.grid.x,
                l.ruler.y,
                l.grid.width,
                l.ruler.height + l.grid.height + l.lane.height,
            );
            self.push_clip(band);
            fill(
                self,
                Rect::new(x, band.y, 2.0, band.height),
                ACCENT_PLAYHEAD,
            );
            self.pop_clip();
        }
        if let Some(text) = view.hint {
            self.push_clip(l.grid);
            let width = self.text().layout(text, TEXT_11, None).width();
            let plate = Rect::new(
                l.grid.x + 12.0,
                l.grid.y + 10.0,
                width + 20.0,
                TEXT_11.line_height + 10.0,
            );
            fill(self, plate, SURFACE_PANEL.with_alpha(0.94));
            outline(self, plate, 1.0, BORDER_STRONG);
            self.label(
                inset(plate, 10.0, 0.0),
                text,
                TEXT_11,
                TEXT_PRIMARY,
                Align::Start,
            );
            self.pop_clip();
        }
    }

    fn draw_note(&mut self, color: Color, note: &NoteLook, rect: Rect) {
        let strength = f32::from(note.velocity.min(127)) / 127.0;
        let body = color
            .mix(TEXT_PRIMARY, 0.18)
            .mix(SURFACE_RAISED, 0.5 * (1.0 - strength));
        let (face, edge) = if note.selected {
            (ACCENT_SELECTION.mix(HIGHLIGHT, 0.12), TEXT_PRIMARY)
        } else {
            (body, color.mix(TEXT_PRIMARY, 0.6))
        };
        let alpha = if note.ghost { 0.45 } else { 1.0 };
        fill(self, rect, face.with_alpha(alpha));
        outline(self, rect, 1.0, edge.with_alpha(alpha));
    }

    fn notes_navigation(
        &mut self,
        f: &Frame,
        state: &mut NotesState,
        actions: &mut Vec<NoteAction>,
    ) {
        let l = f.layout;
        let content_rows = KEY_COUNT as f32 * KEY_ROW;
        self.scrollbar(
            VBAR,
            l.vbar,
            Axis::Vertical,
            content_rows,
            l.grid.height,
            &mut state.scroll,
        );
        let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
        let content_px = (f.view.content_ticks.max(0.0) * scale).min(LIMIT) as f32;
        state.horizontal.offset =
            (f.view.viewport.px_to_tick(0.0) * scale).clamp(0.0, LIMIT) as f32;
        let moved = self.scrollbar(
            HBAR,
            l.hbar,
            Axis::Horizontal,
            content_px,
            l.grid.width,
            &mut state.horizontal,
        );
        if let Some(offset) = moved.changed {
            actions.push(NoteAction::ScrollTimeline {
                left_ticks: f64::from(offset) / scale,
            });
        }
    }

    fn notes_input(&mut self, f: &Frame, state: &mut NotesState, actions: &mut Vec<NoteAction>) {
        let l = f.layout;
        let strokes = state.pad.run(self, GRID, l.grid);
        let wheel = state.pad.wheel();
        let held = state.pad.modifiers();
        if wheel.y != 0.0 || wheel.x != 0.0 {
            let line = f64::from(crate::SCROLL_LINE_PIXELS);
            if held.control && held.alt {
                let anchor = self
                    .pointer()
                    .map_or(l.grid.width / 2.0, |at| (at.x - l.grid.x).max(0.0));
                let factor = WHEEL_ZOOM.powf(f64::from(wheel.y).clamp(-8.0, 8.0));
                actions.push(NoteAction::Zoom {
                    anchor_px: anchor,
                    factor,
                });
            } else if held.shift || wheel.x != 0.0 {
                let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
                let pan = f64::from(wheel.x) + if held.shift { f64::from(wheel.y) } else { 0.0 };
                let left = f.view.viewport.px_to_tick(0.0) - pan * line / scale;
                actions.push(NoteAction::ScrollTimeline {
                    left_ticks: left.clamp(0.0, LIMIT),
                });
            } else {
                state.scroll.offset -= wheel.y * crate::SCROLL_LINE_PIXELS;
            }
        }
        for stroke in strokes {
            self.grid_stroke(f, state, stroke, actions);
        }
        let lane = state.lane.run(self, STEMS, l.lane);
        for stroke in lane {
            lane_stroke(f, state, stroke, actions);
        }
        let pointer = self.pointer().and_then(finite);
        let idle = !self.is_dragging();
        let over = pointer.filter(|at| l.grid.contains(*at) && idle);
        let icon = match (state.grab, over) {
            (Some(Grab::Body(_)), _) => Some(CursorIcon::Grabbing),
            (Some(Grab::Edge(..)), _) => Some(CursorIcon::ResizeHorizontal),
            (None, Some(at)) => match pick(&state.shown, at) {
                Grab::Body(_) => Some(CursorIcon::Grab),
                Grab::Edge(..) => Some(CursorIcon::ResizeHorizontal),
                _ => None,
            },
            _ => None,
        };
        if let Some(icon) = icon {
            self.request_cursor(icon);
        }
    }

    fn grid_stroke(
        &mut self,
        f: &Frame,
        state: &mut NotesState,
        stroke: Stroke,
        actions: &mut Vec<NoteAction>,
    ) {
        match stroke {
            Stroke::Tap {
                at,
                double,
                modifiers,
            } => match pick(&state.shown, at) {
                Grab::Body(id) | Grab::Edge(id, _) => actions.push(NoteAction::Tap {
                    note: Some(id),
                    modifiers,
                }),
                _ if double => actions.push(NoteAction::Create {
                    tick: f.tick_at(at.x),
                    key: f.key_at(at.y).clamp(0, 127) as u8,
                }),
                _ => actions.push(NoteAction::Tap {
                    note: None,
                    modifiers,
                }),
            },
            Stroke::Begin {
                from,
                at,
                modifiers,
            } => {
                state.grab = Some(pick(&state.shown, from));
                push_drag(f, state, (from, at, modifiers), DragPhase::Begin, actions);
            }
            Stroke::Update {
                from,
                at,
                modifiers,
            } => push_drag(f, state, (from, at, modifiers), DragPhase::Update, actions),
            Stroke::End {
                from,
                at,
                modifiers,
            } => {
                push_drag(f, state, (from, at, modifiers), DragPhase::End, actions);
                state.grab = None;
            }
            Stroke::Cancel { from } => {
                let at = from;
                let modifiers = Modifiers::default();
                push_drag(f, state, (from, at, modifiers), DragPhase::Cancel, actions);
                state.grab = None;
            }
            Stroke::Menu { .. } => {}
        }
    }

    fn notes_overlay(&mut self, f: &Frame, state: &NotesState) {
        let (Some(from), Some(Grab::Empty), true) =
            (state.pad.origin(), state.grab, state.pad.dragging())
        else {
            return;
        };
        let Some(to) = self.pointer().and_then(finite) else {
            return;
        };
        let (left, top) = (from.x.min(to.x), from.y.min(to.y));
        let area = Rect::new(left, top, from.x.max(to.x) - left, from.y.max(to.y) - top);
        self.push_clip(f.layout.grid);
        fill(self, area, MARQUEE_FILL);
        outline(self, area, 1.0, MARQUEE_BORDER);
        self.pop_clip();
    }
}

fn push_drag(
    f: &Frame,
    state: &NotesState,
    (from, at, modifiers): (Point, Point, Modifiers),
    phase: DragPhase,
    actions: &mut Vec<NoteAction>,
) {
    match state.grab {
        Some(Grab::Body(note)) => actions.push(NoteAction::Move {
            note,
            phase,
            delta_ticks: f.tick_at(at.x) - f.tick_at(from.x),
            delta_keys: f.key_at(at.y) - f.key_at(from.y),
            modifiers,
        }),
        Some(Grab::Edge(note, edge)) => actions.push(NoteAction::Resize {
            note,
            edge,
            phase,
            tick: f.tick_at(at.x),
            modifiers,
        }),
        Some(Grab::Empty) if phase == DragPhase::End => {
            let (a, b) = (f.tick_at(from.x), f.tick_at(at.x));
            let (ka, kb) = (f.key_at(from.y), f.key_at(at.y));
            actions.push(NoteAction::Marquee {
                tick_from: a.min(b),
                tick_to: a.max(b),
                key_from: ka.min(kb).clamp(0, 127) as u8,
                key_to: ka.max(kb).clamp(0, 127) as u8,
                modifiers,
            });
        }
        _ => {}
    }
}

fn lane_stroke(f: &Frame, state: &mut NotesState, stroke: Stroke, actions: &mut Vec<NoteAction>) {
    let phase = |phase: DragPhase| match phase {
        DragPhase::Begin => ControlPhase::Begin,
        DragPhase::Update => ControlPhase::Update,
        DragPhase::End => ControlPhase::End,
        DragPhase::Cancel => ControlPhase::Cancel,
    };
    match stroke {
        Stroke::Tap { at, .. } => {
            if let Some(note) = pick_stem(&state.stems, at) {
                actions.push(NoteAction::Velocity {
                    note,
                    velocity: f.velocity_of(at.y),
                    phase: ControlPhase::Instant,
                });
            }
        }
        Stroke::Begin { from, at, .. } => {
            state.grab = pick_stem(&state.stems, from).map(Grab::Stem);
            if let Some(Grab::Stem(note)) = state.grab {
                actions.push(NoteAction::Velocity {
                    note,
                    velocity: f.velocity_of(at.y),
                    phase: phase(DragPhase::Begin),
                });
            }
        }
        Stroke::Update { at, .. } | Stroke::End { at, .. } => {
            let closing = matches!(stroke, Stroke::End { .. });
            if let Some(Grab::Stem(note)) = state.grab {
                let step = if closing {
                    DragPhase::End
                } else {
                    DragPhase::Update
                };
                actions.push(NoteAction::Velocity {
                    note,
                    velocity: f.velocity_of(at.y),
                    phase: phase(step),
                });
            }
            if closing {
                state.grab = None;
            }
        }
        Stroke::Cancel { .. } => {
            if let Some(Grab::Stem(note)) = state.grab.take() {
                actions.push(NoteAction::Velocity {
                    note,
                    velocity: 64,
                    phase: ControlPhase::Cancel,
                });
            }
        }
        Stroke::Menu { .. } => {}
    }
}
