use std::collections::BTreeSet;

use purloom_gfx::{Color, Command, Point, Rect};

use super::touch::{finite, OrderedStroke, Pad, Stroke, TapPress};
use super::{ClipEdge, ControlPhase, DragPhase};
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    ACCENT_PLAYHEAD, ACCENT_RECORD, ACCENT_SELECTION, BORDER_STRONG, BORDER_SUBTLE, GRID_BAR_LINE,
    GRID_LINE, HIGHLIGHT, MARQUEE_BORDER, MARQUEE_FILL, MISSING_FILL, RULER_BACKGROUND, SHELL_BASE,
    SHELL_INSET, SPACE_1, SPACE_2, SPACE_3, SURFACE_PANEL, SURFACE_RAISED, TEXT_10, TEXT_11,
    TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::timeline::{ruler, snap, MeterEntry, RulerLevel, SnapSettings, Viewport};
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
const NEW_NOTE_VELOCITY: u8 = 100;
const DRAW_DOUBLE_CLICK_SECONDS: f64 = 0.4;
const DRAW_DOUBLE_CLICK_DISTANCE: f32 = 4.0;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotesTool {
    Select,
    #[default]
    Draw,
    Erase,
}

impl NotesTool {
    pub const ALL: [NotesTool; 3] = [NotesTool::Select, NotesTool::Draw, NotesTool::Erase];

    pub fn name(self) -> &'static str {
        match self {
            NotesTool::Select => "Select",
            NotesTool::Draw => "Draw",
            NotesTool::Erase => "Erase",
        }
    }

    fn bit(self) -> u32 {
        1 << (self as u32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotesToolSet(u32);

impl NotesToolSet {
    pub const ALL: Self = Self((1 << NotesTool::ALL.len()) - 1);
    pub const NONE: Self = Self(0);

    pub fn contains(self, tool: NotesTool) -> bool {
        self.0 & tool.bit() != 0
    }

    pub fn with(self, tool: NotesTool, shown: bool) -> Self {
        if shown {
            Self(self.0 | tool.bit())
        } else {
            Self(self.0 & !tool.bit())
        }
    }

    pub fn count(self) -> usize {
        self.0.count_ones() as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotesTools {
    pub tool: NotesTool,
    pub snap_enabled: bool,
    pub default_length: Option<i64>,
    pub shown: NotesToolSet,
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
    pub tools: NotesTools,
    pub tool_keys: &'a [Option<&'a str>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotePlacement {
    pub start: i64,
    pub length: i64,
    pub key: u8,
    pub velocity: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteAction {
    SetTool {
        tool: NotesTool,
    },
    Tap {
        note: Option<u64>,
        modifiers: Modifiers,
    },
    Create {
        tick: f64,
        key: u8,
    },
    Draw {
        phase: ControlPhase,
        placement: Option<NotePlacement>,
    },
    Erase {
        phase: ControlPhase,
        note: Option<u64>,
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
    DrawMarquee {
        tick_from: f64,
        tick_to: f64,
        key_from: u8,
        key_to: u8,
        additive: bool,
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
    CustomizeTools {
        anchor: Rect,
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
}

impl Grab {
    fn note(self) -> u64 {
        match self {
            Self::Body(note) | Self::Edge(note, _) => note,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Drag {
    Note(Grab),
    Marquee { draw: bool },
    Draw,
    Erase(EraseTrail),
    Velocity(u64),
}

#[derive(Clone, Debug, PartialEq)]
struct EraseTrail {
    last: Point,
    hits: BTreeSet<u64>,
}

impl EraseTrail {
    fn start(from: Point) -> Self {
        Self {
            last: from,
            hits: BTreeSet::new(),
        }
    }

    fn advance(&mut self, shown: &[Shown], at: Point, mut hit: impl FnMut(u64)) {
        if self.last == at {
            return;
        }
        for note in shown.iter().rev() {
            if crossed(note.visible, self.last, at) && self.hits.insert(note.id) {
                hit(note.id);
            }
        }
        self.last = at;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    id: u64,
    rect: Rect,
    visible: Rect,
}

#[derive(Clone, Debug, PartialEq)]
struct DrawClick {
    press: TapPress,
    placement: NotePlacement,
    prior_ids: BTreeSet<u64>,
}

impl DrawClick {
    fn repeated_note(
        &self,
        press: TapPress,
        next: NotePlacement,
        notes: &[NoteLook],
    ) -> Option<u64> {
        let placed = self.placement;
        let elapsed = press.time - self.press.time;
        let distance = (press.at.x - self.press.at.x).hypot(press.at.y - self.press.at.y);
        if !(0.0..=DRAW_DOUBLE_CLICK_SECONDS).contains(&elapsed)
            || distance > DRAW_DOUBLE_CLICK_DISTANCE
            || (next.start, next.key) != (placed.start, placed.key)
        {
            return None;
        }

        let mut added = notes.iter().filter(|note| {
            !note.ghost
                && note.key == placed.key
                && note.start == placed.start
                && note.end == placed.start.saturating_add(placed.length)
                && !self.prior_ids.contains(&note.id)
        });
        let note = added.next()?;
        added.next().is_none().then_some(note.id)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NotesState {
    pub scroll: Scroll,
    horizontal: Scroll,
    pad: Pad,
    lane: Pad,
    drag: Option<Drag>,
    draw_click: Option<DrawClick>,
    erase_pending: Option<EraseTrail>,
    velocity_note: Option<u64>,
    shown: Vec<Shown>,
    stems: Vec<Shown>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotesOutput {
    pub actions: Vec<NoteAction>,
    pub layout: NotesLayout,
    pub notes: Vec<(u64, Rect)>,
    pub tools_strip: Rect,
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

    fn note_rect(&self, start: i64, end: i64, key: u8) -> Rect {
        let left = self.x(start).round();
        let right = self.x(end).round();
        Rect::new(
            left,
            self.row_top(key.min(127)) + 1.0,
            (right - left).max(2.0),
            KEY_ROW - 2.0,
        )
    }

    fn placement(&self, at: Point, modifiers: Modifiers) -> (NotePlacement, bool) {
        let tick = self.tick_at(at.x).round() as i64;
        let (clip_start, clip_end) = self.view.clip;
        let step = self.view.grid_step.max(1);
        let tools = self.view.tools;
        let settings = SnapSettings {
            enabled: tools.snap_enabled,
            to_edges: false,
        };
        let start = snap(tick, step, &[], settings, modifiers.shift);
        let clip = clip_start..clip_end;
        let allowed =
            self.layout.grid.contains(at) && clip.contains(&tick) && clip.contains(&start);
        let length = tools
            .default_length
            .filter(|length| *length > 0)
            .unwrap_or(step);
        let length = if allowed {
            length.min(clip_end.saturating_sub(start))
        } else {
            length
        };
        let note = NotePlacement {
            start,
            length,
            key: self.key_at(at.y).clamp(0, 127) as u8,
            velocity: NEW_NOTE_VELOCITY,
        };
        (note, allowed)
    }

    fn velocity_of(&self, y: f32) -> u8 {
        let lane = inset(self.layout.lane, 0.0, 4.0);
        let fraction = f64::from(lane.bottom() - y) / f64::from(lane.height.max(1.0));
        (sane(fraction) * 127.0).round().clamp(1.0, 127.0) as u8
    }
}

fn pick(shown: &[Shown], at: Point) -> Option<Grab> {
    let note = shown.iter().rev().find(|note| note.visible.contains(at))?;
    let reach = if note.rect.width < MIN_HANDLED_PX {
        0.0
    } else {
        HANDLE_PX.min(((note.rect.width - 2.0) / 2.0).floor())
    };
    Some(if at.x < note.rect.x + reach {
        Grab::Edge(note.id, ClipEdge::Start)
    } else if at.x >= note.rect.right() - reach {
        Grab::Edge(note.id, ClipEdge::End)
    } else {
        Grab::Body(note.id)
    })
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
        self.notes_input(&frame, state, &shown, &mut actions);
        self.notes_overlay(&frame, state, &shown);
        let listed = shown.iter().map(|note| (note.id, note.rect)).collect();
        state.shown = shown;
        state.stems = stems;
        NotesOutput {
            actions,
            layout,
            notes: listed,
            tools_strip: Rect::new(0.0, 0.0, 0.0, 0.0),
        }
    }

    pub fn notes_grid_or_lane_has_capture(&self) -> bool {
        self.has_capture(GRID) || self.has_capture(STEMS)
    }

    /// True while the pointer capture belongs to the notes Dock: its editor, its scrollbars, or a header control of a Notes Dock drawn this frame.
    pub fn notes_dock_has_capture(&self) -> bool {
        self.notes_grid_or_lane_has_capture()
            || self.scrollbar_has_capture(VBAR)
            || self.scrollbar_has_capture(HBAR)
            || (self.notes_dock_drawn() && self.dock_header_has_capture())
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
            "Vel.",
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
            let rect = f.note_rect(note.start, note.end, note.key);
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

    pub(super) fn notes_tool_hint(&mut self, layout: NotesLayout, tool: NotesTool) {
        let grid = layout.grid;
        let text = match tool {
            NotesTool::Draw => {
                "Draw: click to add a note, drag to move it, right-click a note to erase it."
            }
            NotesTool::Select => "Select: drag to select notes. Double-click to add one.",
            NotesTool::Erase => "Erase: click or drag over notes to erase them.",
        };
        let width = grid.width - 2.0 * (SPACE_3 + SPACE_2);
        if width <= 0.0 {
            return;
        }
        let help = self.text().layout(text, TEXT_11, Some(width));
        let snap_help = (tool != NotesTool::Erase).then(|| {
            self.text()
                .layout("Hold Shift to invert snapping.", TEXT_11, Some(width))
        });
        let width = help
            .width()
            .max(snap_help.as_ref().map_or(0.0, |line| line.width()));
        let height =
            help.height() + snap_help.as_ref().map_or(0.0, |line| line.height()) + 2.0 * SPACE_1;
        let area = if height + SPACE_3 <= grid.height {
            grid
        } else {
            Rect::new(grid.x, grid.y, grid.width, layout.lane.bottom() - grid.y)
        };
        if height > area.height {
            return;
        }
        let plate = Rect::new(
            area.x + SPACE_3,
            (area.bottom() - height - SPACE_3).max(area.y),
            width + 2.0 * SPACE_2,
            height,
        );
        self.push_clip(area);
        fill(self, plate, SURFACE_PANEL.with_alpha(0.94));
        outline(self, plate, 1.0, BORDER_STRONG);
        let origin = Point::new(plate.x + SPACE_2, plate.y + SPACE_1);
        let (scene, system) = self.parts();
        system.draw(scene, &help, origin, TEXT_PRIMARY);
        if let Some(line) = &snap_help {
            let origin = Point::new(origin.x, origin.y + help.height());
            system.draw(scene, line, origin, TEXT_SECONDARY);
        }
        self.pop_clip();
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

    fn notes_input(
        &mut self,
        f: &Frame,
        state: &mut NotesState,
        shown: &[Shown],
        actions: &mut Vec<NoteAction>,
    ) {
        let l = f.layout;
        let tool = f.view.tools.tool;
        if tool != NotesTool::Erase {
            state.erase_pending = None;
        }
        if tool != NotesTool::Draw {
            state.draw_click = None;
        }
        let (strokes, ordered) = match tool {
            NotesTool::Select => (state.pad.run(self, GRID, l.grid), Vec::new()),
            NotesTool::Draw | NotesTool::Erase => {
                (Vec::new(), state.pad.run_ordered(self, GRID, l.grid))
            }
        };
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
            grid_stroke(f, state, shown, stroke, actions);
        }
        for stroke in ordered {
            match stroke {
                OrderedStroke::Stroke(stroke) => grid_stroke(f, state, shown, stroke, actions),
                OrderedStroke::Tap {
                    at,
                    press,
                    modifiers,
                } if tool == NotesTool::Draw => {
                    actions.extend(draw_tap(
                        f,
                        &mut state.draw_click,
                        shown,
                        at,
                        press,
                        modifiers,
                    ));
                }
                OrderedStroke::Tap { at, .. } => {
                    state.erase_pending = None;
                    if let Some(hit) = pick(shown, at) {
                        erase_note(hit.note(), actions);
                    }
                }
                OrderedStroke::ResetTapSequence => state.draw_click = None,
                OrderedStroke::BeforeDrag { from, at } if tool == NotesTool::Erase => {
                    let trail = state
                        .erase_pending
                        .get_or_insert_with(|| EraseTrail::start(from));
                    trail.advance(shown, at, |_| {});
                }
                OrderedStroke::BeforeDrag { .. } => {}
            }
        }
        let lane = state.lane.run(self, STEMS, l.lane);
        for stroke in lane {
            lane_stroke(f, state, stroke, actions);
        }
        let pointer = self.pointer().and_then(finite);
        let idle = !self.is_dragging();
        let over = pointer.filter(|at| l.grid.contains(*at) && idle);
        let hit = match state.drag {
            Some(Drag::Note(grab)) => Some(grab),
            None if tool == NotesTool::Select => over.and_then(|at| pick(&state.shown, at)),
            None if tool == NotesTool::Draw => over.and_then(|at| pick(shown, at)),
            _ => None,
        };
        match hit {
            Some(Grab::Body(_)) if state.drag.is_some() => {
                self.request_cursor(CursorIcon::Grabbing)
            }
            Some(Grab::Body(_)) => self.request_cursor(CursorIcon::Grab),
            Some(Grab::Edge(..)) => self.request_cursor(CursorIcon::ResizeHorizontal),
            None => {}
        }
    }

    fn notes_overlay(&mut self, f: &Frame, state: &NotesState, shown: &[Shown]) {
        let Some(pointer) = self.pointer().and_then(finite) else {
            return;
        };
        let origin = state.pad.origin();
        if matches!(state.drag, Some(Drag::Marquee { .. })) {
            if let Some(from) = origin {
                let area = Rect::new(
                    from.x.min(pointer.x),
                    from.y.min(pointer.y),
                    (from.x - pointer.x).abs(),
                    (from.y - pointer.y).abs(),
                );
                self.push_clip(f.layout.grid);
                fill(self, area, MARQUEE_FILL);
                outline(self, area, 1.0, MARQUEE_BORDER);
                self.pop_clip();
            }
            return;
        }
        let modifiers = state.pad.modifiers();
        let at = match state.drag {
            Some(Drag::Draw) => pointer,
            None if f.view.tools.tool == NotesTool::Draw
                && state.pad.hovered()
                && !modifiers.primary()
                && (!self.is_dragging() || origin.is_some()) =>
            {
                let from = origin.unwrap_or(pointer);
                if !f.layout.grid.contains(from) || pick(shown, from).is_some() {
                    return;
                }
                pointer
            }
            _ => return,
        };
        let (note, allowed) = f.placement(at, modifiers);
        let mut rect = f.note_rect(note.start, note.start.saturating_add(note.length), note.key);
        let grid = f.layout.grid;
        if rect.right() <= grid.x || rect.x >= grid.right() {
            rect.width = rect.width.min(grid.width);
            rect.x = rect
                .x
                .clamp(grid.x, (grid.right() - rect.width).max(grid.x));
        }
        let (face, border) = if allowed {
            (
                f.view.color.with_alpha(0.45),
                f.view.color.mix(TEXT_PRIMARY, 0.6).with_alpha(0.45),
            )
        } else {
            (MISSING_FILL, ACCENT_RECORD.with_alpha(0.62))
        };
        self.push_clip(grid);
        fill(self, rect, face);
        outline(self, rect, 1.0, border);
        self.pop_clip();
    }
}

fn grid_stroke(
    f: &Frame,
    state: &mut NotesState,
    shown: &[Shown],
    stroke: Stroke,
    actions: &mut Vec<NoteAction>,
) {
    let tool = f.view.tools.tool;
    let shown = if tool == NotesTool::Select {
        &state.shown
    } else {
        shown
    };
    match stroke {
        Stroke::Tap {
            at,
            double,
            modifiers,
        } => match pick(shown, at) {
            Some(hit) => actions.push(NoteAction::Tap {
                note: Some(hit.note()),
                modifiers,
            }),
            None if double => actions.push(NoteAction::Create {
                tick: f.tick_at(at.x),
                key: f.key_at(at.y).clamp(0, 127) as u8,
            }),
            None => actions.push(NoteAction::Tap {
                note: None,
                modifiers,
            }),
        },
        Stroke::Begin {
            from,
            at,
            modifiers,
        } => {
            state.draw_click = None;
            state.drag = Some(match tool {
                NotesTool::Erase => Drag::Erase(
                    state
                        .erase_pending
                        .take()
                        .unwrap_or_else(|| EraseTrail::start(from)),
                ),
                NotesTool::Draw | NotesTool::Select => match pick(shown, from) {
                    Some(grab) => Drag::Note(grab),
                    None if tool == NotesTool::Draw && !modifiers.primary() => Drag::Draw,
                    None => Drag::Marquee {
                        draw: tool == NotesTool::Draw,
                    },
                },
            });
            push_drag(
                f,
                &mut state.drag,
                shown,
                (from, at, modifiers),
                DragPhase::Begin,
                actions,
            );
        }
        Stroke::Update {
            from,
            at,
            modifiers,
        } => {
            push_drag(
                f,
                &mut state.drag,
                shown,
                (from, at, modifiers),
                DragPhase::Update,
                actions,
            );
        }
        Stroke::End {
            from,
            at,
            modifiers,
        } => {
            push_drag(
                f,
                &mut state.drag,
                shown,
                (from, at, modifiers),
                DragPhase::End,
                actions,
            );
            state.drag = None;
        }
        Stroke::Cancel { from } => {
            push_drag(
                f,
                &mut state.drag,
                shown,
                (from, from, Modifiers::default()),
                DragPhase::Cancel,
                actions,
            );
            state.drag = None;
            state.erase_pending = None;
            state.draw_click = None;
        }
        Stroke::Menu { at } => {
            if tool != NotesTool::Select {
                if let Some(grab) = pick(shown, at) {
                    erase_note(grab.note(), actions);
                }
            }
        }
    }
}

fn draw_tap(
    f: &Frame,
    last_click: &mut Option<DrawClick>,
    shown: &[Shown],
    at: Point,
    press: TapPress,
    modifiers: Modifiers,
) -> Option<NoteAction> {
    let previous = last_click.take();
    if let Some(hit) = pick(shown, at) {
        return Some(NoteAction::Tap {
            note: Some(hit.note()),
            modifiers,
        });
    }
    if modifiers.primary() {
        return None;
    }

    let (candidate, allowed) = f.placement(at, modifiers);
    let placement = allowed.then_some(candidate);
    let repeated =
        previous.and_then(|previous| previous.repeated_note(press, placement?, f.view.notes));
    if let Some(note) = repeated {
        return Some(NoteAction::Tap {
            note: Some(note),
            modifiers,
        });
    }
    *last_click = placement.map(|placement| DrawClick {
        press,
        placement,
        prior_ids: f
            .view
            .notes
            .iter()
            .filter(|note| !note.ghost)
            .map(|note| note.id)
            .collect(),
    });
    Some(NoteAction::Draw {
        phase: ControlPhase::Instant,
        placement,
    })
}

fn draw_note_at(
    f: &Frame,
    at: Point,
    modifiers: Modifiers,
    phase: ControlPhase,
    actions: &mut Vec<NoteAction>,
) {
    let placement = if phase == ControlPhase::Cancel {
        None
    } else {
        let (note, allowed) = f.placement(at, modifiers);
        allowed.then_some(note)
    };
    actions.push(NoteAction::Draw { phase, placement });
}

fn erase_note(note: u64, actions: &mut Vec<NoteAction>) {
    actions.push(NoteAction::Erase {
        phase: ControlPhase::Instant,
        note: Some(note),
    });
}

fn crossed(rect: Rect, from: Point, to: Point) -> bool {
    let mut enter: f64 = 0.0;
    let mut exit: f64 = 1.0;
    let mut include_enter = true;
    let mut include_exit = true;
    for (from, to, lo, hi) in [
        (from.x, to.x, rect.x, rect.right()),
        (from.y, to.y, rect.y, rect.bottom()),
    ] {
        let delta = f64::from(to) - f64::from(from);
        if delta == 0.0 {
            if from < lo || from >= hi {
                return false;
            }
            continue;
        }
        let a = (f64::from(lo) - f64::from(from)) / delta;
        let b = (f64::from(hi) - f64::from(from)) / delta;
        let entry = a.min(b);
        if entry >= enter {
            include_enter = (entry > enter || include_enter) && delta > 0.0;
            enter = entry;
        }
        let leaving = a.max(b);
        if leaving <= exit {
            include_exit = (leaving < exit || include_exit) && delta < 0.0;
            exit = leaving;
        }
    }
    enter < exit || (enter == exit && include_enter && include_exit)
}

fn control_phase(phase: DragPhase) -> ControlPhase {
    match phase {
        DragPhase::Begin => ControlPhase::Begin,
        DragPhase::Update => ControlPhase::Update,
        DragPhase::End => ControlPhase::End,
        DragPhase::Cancel => ControlPhase::Cancel,
    }
}

fn push_drag(
    f: &Frame,
    drag: &mut Option<Drag>,
    shown: &[Shown],
    (from, at, modifiers): (Point, Point, Modifiers),
    phase: DragPhase,
    actions: &mut Vec<NoteAction>,
) {
    match drag {
        Some(Drag::Note(Grab::Body(note))) => actions.push(NoteAction::Move {
            note: *note,
            phase,
            delta_ticks: f.tick_at(at.x) - f.tick_at(from.x),
            delta_keys: f.key_at(at.y) - f.key_at(from.y),
            modifiers,
        }),
        Some(Drag::Note(Grab::Edge(note, edge))) => actions.push(NoteAction::Resize {
            note: *note,
            edge: *edge,
            phase,
            tick: f.tick_at(at.x),
            modifiers,
        }),
        Some(Drag::Marquee { draw }) if phase == DragPhase::End => {
            let (a, b) = (f.tick_at(from.x), f.tick_at(at.x));
            let (ka, kb) = (f.key_at(from.y), f.key_at(at.y));
            let (tick_from, tick_to) = (a.min(b), a.max(b));
            let (key_from, key_to) = (
                ka.min(kb).clamp(0, 127) as u8,
                ka.max(kb).clamp(0, 127) as u8,
            );
            actions.push(if *draw {
                NoteAction::DrawMarquee {
                    tick_from,
                    tick_to,
                    key_from,
                    key_to,
                    additive: modifiers.shift,
                }
            } else {
                NoteAction::Marquee {
                    tick_from,
                    tick_to,
                    key_from,
                    key_to,
                    modifiers,
                }
            });
        }
        Some(Drag::Draw) => draw_note_at(f, at, modifiers, control_phase(phase), actions),
        Some(Drag::Erase(trail)) => {
            let erase = |note| NoteAction::Erase {
                phase: ControlPhase::Update,
                note: Some(note),
            };
            if phase == DragPhase::Begin {
                actions.push(NoteAction::Erase {
                    phase: ControlPhase::Begin,
                    note: None,
                });
                actions.extend(trail.hits.iter().copied().map(erase));
            }
            if phase != DragPhase::Cancel {
                trail.advance(shown, at, |note| actions.push(erase(note)));
            }
            if matches!(phase, DragPhase::End | DragPhase::Cancel) {
                actions.push(NoteAction::Erase {
                    phase: control_phase(phase),
                    note: None,
                });
            }
        }
        _ => {}
    }
}

fn lane_stroke(f: &Frame, state: &mut NotesState, stroke: Stroke, actions: &mut Vec<NoteAction>) {
    let select = f.view.tools.tool == NotesTool::Select;
    let (phase, at) = match stroke {
        Stroke::Tap { at, .. } => {
            if let Some(note) = pick_stem(&state.stems, at) {
                actions.push(NoteAction::Velocity {
                    note,
                    velocity: f.velocity_of(at.y),
                    phase: ControlPhase::Instant,
                });
            }
            return;
        }
        Stroke::Begin { from, at, .. } => {
            let note = pick_stem(&state.stems, from);
            if select {
                state.drag = note.map(Drag::Velocity);
            } else {
                state.velocity_note = note;
            }
            (ControlPhase::Begin, Some(at))
        }
        Stroke::Update { at, .. } => (ControlPhase::Update, Some(at)),
        Stroke::End { at, .. } => (ControlPhase::End, Some(at)),
        Stroke::Cancel { .. } => (ControlPhase::Cancel, None),
        Stroke::Menu { .. } => return,
    };
    let closing = matches!(phase, ControlPhase::End | ControlPhase::Cancel);
    let note = if select {
        let note = match state.drag {
            Some(Drag::Velocity(note)) => Some(note),
            _ => None,
        };
        if closing {
            state.drag = None;
        }
        note
    } else if closing {
        state.velocity_note.take()
    } else {
        state.velocity_note
    };
    if let Some(note) = note {
        actions.push(NoteAction::Velocity {
            note,
            velocity: at.map_or(64, |at| f.velocity_of(at.y)),
            phase,
        });
    }
}
