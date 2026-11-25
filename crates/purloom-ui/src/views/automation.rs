use purloom_gfx::{Color, Command, Point, Rect};

use super::touch::{finite, Pad, Stroke};
use super::DragPhase;
use crate::layout::{inset, split_bottom, split_left, split_top, tidy};
use crate::theme::{
    ACCENT_PLAYHEAD, ACCENT_SELECTION, BORDER_STRONG, BORDER_SUBTLE, GRID_BAR_LINE, GRID_LINE,
    RULER_BACKGROUND, SHELL_INSET, SPACE_1, SPACE_2, SURFACE_ACTIVE, SURFACE_HOVER, SURFACE_PANEL,
    SURFACE_RAISED, TEXT_10, TEXT_11, TEXT_12, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::timeline::{ruler, MeterEntry, RulerLevel, Viewport};
use crate::{Align, Axis, ButtonKind, CursorIcon, Scroll, Ui, WidgetId};

const AUTO: WidgetId = WidgetId::new("automation");
const CANVAS: WidgetId = AUTO.child(2);
const HBAR: WidgetId = AUTO.child(3);
const CLEAR: WidgetId = AUTO.child(4);
const LIST_BAR: WidgetId = AUTO.child(5);
const HOLD: WidgetId = AUTO.child(6);
const TARGET: u64 = 1_000;

const LIST_WIDTH: f32 = 224.0;
pub const AUTOMATION_ROW: f32 = 26.0;
const RULER_HEIGHT: f32 = 22.0;
const BAR: f32 = 12.0;
const HOLD_WIDTH: f32 = 64.0;
const HOLD_MIN_WIDTH: f32 = 52.0;
const POINT_RADIUS: f32 = 5.0;
const PICK_RADIUS: f32 = 10.0;
const MARGIN: f32 = 12.0;
const WHEEL_ZOOM: f64 = 1.2;
const LIMIT: f64 = 1.0e12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetView {
    pub name: String,
    pub automated: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointView {
    pub tick: i64,
    pub unit: f32,
    pub hold: bool,
    pub selected: bool,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaneLook<'a> {
    pub points: &'a [PointView],
    pub base_unit: f32,
    pub base_text: &'a str,
    pub top: &'a str,
    pub bottom: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutomationView<'a> {
    pub targets: &'a [TargetView],
    pub lane: Option<LaneLook<'a>>,
    pub viewport: Viewport,
    pub content_ticks: f64,
    pub meters: &'a [MeterEntry],
    pub grid_step: i64,
    pub playhead: Option<i64>,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AutomationAction {
    Target(usize),
    Select(Option<usize>),
    Add {
        tick: f64,
        unit: f32,
    },
    Move {
        point: usize,
        origin: i64,
        phase: DragPhase,
        tick: f64,
        unit: f32,
    },
    Remove {
        point: usize,
        origin: i64,
    },
    ToggleHold {
        point: usize,
        origin: i64,
    },
    Clear,
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ScrollTimeline {
        left_ticks: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutomationLayout {
    pub list: Rect,
    pub ruler: Rect,
    pub canvas: Rect,
    pub hbar: Rect,
    pub hold: Rect,
    pub clear: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutomationState {
    pad: Pad,
    list: Scroll,
    horizontal: Scroll,
    grab: Option<(usize, i64)>,
    shown: Vec<(usize, Point, i64)>,
}

pub fn automation_point(canvas: Rect, viewport: Viewport, tick: i64, unit: f32) -> Point {
    let inner = inset(canvas, 0.0, MARGIN);
    let unit = if unit.is_nan() {
        0.0
    } else {
        unit.clamp(0.0, 1.0)
    };
    Point::new(
        canvas.x + viewport.tick_to_px(tick as f64),
        inner.bottom() - unit * inner.height,
    )
}

pub fn automation_layout(rect: Rect) -> AutomationLayout {
    let rect = tidy(rect);
    let (list, main) = split_left(rect, LIST_WIDTH.min((rect.width / 3.0).floor()));
    let main = Rect::new(
        main.x + SPACE_2,
        main.y,
        (main.width - SPACE_2).max(0.0),
        main.height,
    );
    let (bar_row, rest) = split_bottom(main, BAR);
    let (ruler_row, canvas) = split_top(rest, RULER_HEIGHT);
    let clear = Rect::new(
        (ruler_row.right() - 92.0).max(ruler_row.x),
        ruler_row.y,
        92.0_f32.min(ruler_row.width),
        RULER_HEIGHT,
    );
    let hold_right = (clear.x - SPACE_1).max(ruler_row.x);
    let room = hold_right - ruler_row.x;
    let hold_width = if room < HOLD_MIN_WIDTH {
        0.0
    } else {
        room.min(HOLD_WIDTH)
    };
    let hold = Rect::new(
        hold_right - hold_width,
        ruler_row.y,
        hold_width,
        RULER_HEIGHT,
    );
    AutomationLayout {
        list,
        ruler: ruler_row,
        canvas,
        hbar: bar_row,
        hold,
        clear,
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

fn sane(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-LIMIT, LIMIT)
    }
}

struct Frame<'a> {
    view: &'a AutomationView<'a>,
    layout: AutomationLayout,
}

impl Frame<'_> {
    fn x(&self, tick: i64) -> f32 {
        self.layout.canvas.x + self.view.viewport.tick_to_px(tick as f64)
    }

    fn y(&self, unit: f32) -> f32 {
        let inner = inset(self.layout.canvas, 0.0, MARGIN);
        let unit = if unit.is_nan() {
            0.0
        } else {
            unit.clamp(0.0, 1.0)
        };
        inner.bottom() - unit * inner.height
    }

    fn tick_at(&self, x: f32) -> f64 {
        self.view
            .viewport
            .px_to_tick(f64::from(x) - f64::from(self.layout.canvas.x))
    }

    fn unit_at(&self, y: f32) -> f32 {
        let inner = inset(self.layout.canvas, 0.0, MARGIN);
        let fraction = f64::from(inner.bottom() - y) / f64::from(inner.height.max(1.0));
        sane(fraction).clamp(0.0, 1.0) as f32
    }
}

impl Ui {
    pub fn automation_editor(
        &mut self,
        rect: Rect,
        view: &AutomationView,
        state: &mut AutomationState,
    ) -> Vec<AutomationAction> {
        let layout = automation_layout(rect);
        let frame = Frame { view, layout };
        let mut actions = Vec::new();
        self.automation_list(&frame, state, &mut actions);
        self.automation_backdrop(&frame);
        let mut shown = Vec::new();
        self.automation_lane(&frame, &mut shown);
        self.automation_navigation(&frame, state, &mut actions);
        self.automation_input(&frame, state, &mut actions);
        state.shown = shown;
        actions
    }

    fn automation_list(
        &mut self,
        f: &Frame,
        state: &mut AutomationState,
        actions: &mut Vec<AutomationAction>,
    ) {
        let list = f.layout.list;
        fill(self, list, SURFACE_PANEL);
        let (well, bar) = split_left(list, (list.width - BAR).max(0.0));
        let content = f.view.targets.len() as f32 * AUTOMATION_ROW;
        let wheel = self.wheel_over(well);
        if wheel != 0.0 {
            state.list.offset = crate::wheel_offset(content, well.height, state.list.offset, wheel);
        }
        state.list.offset = state
            .list
            .offset
            .clamp(0.0, (content - well.height).max(0.0));
        self.push_clip(well);
        for (index, target) in f.view.targets.iter().enumerate() {
            let row = Rect::new(
                well.x,
                well.y + index as f32 * AUTOMATION_ROW - state.list.offset,
                well.width,
                AUTOMATION_ROW,
            );
            if row.bottom() < well.y || row.y > well.bottom() {
                continue;
            }
            let hit = self.interact(AUTO.child(TARGET + index as u64), row);
            let face = if target.selected {
                SURFACE_ACTIVE
            } else if hit.hovered {
                SURFACE_HOVER
            } else {
                SURFACE_PANEL
            };
            fill(self, inset(row, SPACE_1, 1.0), face);
            if target.selected {
                fill(
                    self,
                    Rect::new(row.x + SPACE_1, row.y + 4.0, 3.0, row.height - 8.0),
                    ACCENT_SELECTION,
                );
            }
            if target.automated {
                self.scene().push(Command::Circle {
                    center: Point::new(row.x + 14.0, row.center().y),
                    radius: 3.5,
                    color: f.view.color,
                });
            }
            let label = Rect::new(row.x + 24.0, row.y, row.width - 30.0, row.height);
            let ink = if target.automated || target.selected {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            };
            self.label(label, &target.name, TEXT_12, ink, Align::Start);
            if hit.clicked {
                actions.push(AutomationAction::Target(index));
            }
        }
        self.pop_clip();
        if f.view.targets.is_empty() {
            self.label(
                well,
                "No automatable parameters",
                TEXT_11,
                TEXT_MUTED,
                Align::Center,
            );
        }
        self.scrollbar(
            LIST_BAR,
            bar,
            Axis::Vertical,
            content,
            well.height,
            &mut state.list,
        );
    }

    fn automation_backdrop(&mut self, f: &Frame) {
        let l = f.layout;
        fill(self, l.canvas, SURFACE_RAISED);
        fill(self, l.ruler, RULER_BACKGROUND);
        fill(
            self,
            Rect::new(l.ruler.x, l.ruler.bottom() - 1.0, l.ruler.width, 1.0),
            BORDER_SUBTLE,
        );
        fill(self, l.hbar, SHELL_INSET);
        let inner = inset(l.canvas, 0.0, MARGIN);
        for step in 0..=4 {
            let y = inner.y + inner.height * step as f32 / 4.0;
            fill(
                self,
                Rect::new(l.canvas.x, y.round(), l.canvas.width, 1.0),
                GRID_LINE,
            );
        }
    }

    fn automation_lane(&mut self, f: &Frame, shown: &mut Vec<(usize, Point, i64)>) {
        let l = f.layout;
        let view = f.view;
        let marks = ruler(view.viewport, f64::from(l.canvas.width), view.meters);
        self.push_clip(Rect::new(
            l.ruler.x,
            l.ruler.y,
            l.canvas.width + 400.0,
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
        self.push_clip(l.canvas);
        for mark in &marks {
            let x = f.x(mark.tick).round();
            let color = if mark.level == RulerLevel::Bar {
                GRID_BAR_LINE
            } else {
                GRID_LINE
            };
            fill(self, Rect::new(x, l.canvas.y, 1.0, l.canvas.height), color);
        }
        match view.lane {
            Some(lane) if !lane.points.is_empty() => self.draw_lane(f, lane, shown),
            Some(lane) => self.draw_base(f, lane.base_unit, lane.base_text),
            None => {}
        }
        if let Some(tick) = view.playhead {
            let x = f.x(tick).round();
            fill(
                self,
                Rect::new(x, l.canvas.y, 2.0, l.canvas.height),
                ACCENT_PLAYHEAD,
            );
        }
        self.pop_clip();
        if let Some(lane) = view.lane {
            self.label(
                Rect::new(l.canvas.x + 6.0, l.canvas.y + 1.0, 90.0, 14.0),
                lane.top,
                TEXT_10,
                TEXT_MUTED,
                Align::Start,
            );
            self.label(
                Rect::new(l.canvas.x + 6.0, l.canvas.bottom() - 15.0, 90.0, 14.0),
                lane.bottom,
                TEXT_10,
                TEXT_MUTED,
                Align::Start,
            );
        } else {
            self.label(
                l.canvas,
                "Pick a parameter on the left to automate it",
                TEXT_12,
                TEXT_MUTED,
                Align::Center,
            );
        }
    }

    fn draw_base(&mut self, f: &Frame, unit: f32, text: &str) {
        let l = f.layout;
        let y = f.y(unit).round();
        for step in 0..((l.canvas.width / 10.0) as usize) {
            fill(
                self,
                Rect::new(l.canvas.x + step as f32 * 10.0, y, 5.0, 1.0),
                f.view.color,
            );
        }
        self.label(
            Rect::new(l.canvas.x + 6.0, y - 16.0, 360.0, 14.0),
            &format!("{text} - click to add the first point"),
            TEXT_11,
            TEXT_SECONDARY,
            Align::Start,
        );
    }

    fn draw_lane(&mut self, f: &Frame, lane: LaneLook, shown: &mut Vec<(usize, Point, i64)>) {
        let l = f.layout;
        let color = f.view.color;
        let line = |ui: &mut Ui, from: Point, to: Point| {
            ui.scene().push(Command::Line {
                from,
                to,
                width: 2.0,
                color,
            });
        };
        let first = &lane.points[0];
        line(
            self,
            Point::new(l.canvas.x, f.y(first.unit)),
            Point::new(f.x(first.tick), f.y(first.unit)),
        );
        for pair in lane.points.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let from = Point::new(f.x(a.tick), f.y(a.unit));
            let to = Point::new(f.x(b.tick), f.y(b.unit));
            if a.hold {
                line(self, from, Point::new(to.x, from.y));
                line(self, Point::new(to.x, from.y), to);
            } else {
                line(self, from, to);
            }
        }
        if let Some(last) = lane.points.last() {
            line(
                self,
                Point::new(f.x(last.tick), f.y(last.unit)),
                Point::new(l.canvas.right(), f.y(last.unit)),
            );
        }
        for (index, point) in lane.points.iter().enumerate() {
            let center = Point::new(f.x(point.tick), f.y(point.unit));
            let radius = if point.selected {
                POINT_RADIUS + 1.5
            } else {
                POINT_RADIUS
            };
            self.scene().push(Command::Circle {
                center,
                radius: radius + 1.5,
                color: if point.selected {
                    ACCENT_SELECTION
                } else {
                    TEXT_PRIMARY
                },
            });
            self.scene().push(Command::Circle {
                center,
                radius,
                color: SURFACE_RAISED,
            });
            if point.selected {
                self.label(
                    Rect::new(center.x + 8.0, center.y - 20.0, 140.0, 14.0),
                    &point.text,
                    TEXT_11.mono(),
                    TEXT_PRIMARY,
                    Align::Start,
                );
            }
            shown.push((index, center, point.tick));
        }
    }

    fn automation_navigation(
        &mut self,
        f: &Frame,
        state: &mut AutomationState,
        actions: &mut Vec<AutomationAction>,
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
            l.canvas.width,
            &mut state.horizontal,
        );
        if let Some(offset) = moved.changed {
            actions.push(AutomationAction::ScrollTimeline {
                left_ticks: f64::from(offset) / scale,
            });
        }
        let chosen = f
            .view
            .lane
            .filter(|_| state.grab.is_none())
            .and_then(|lane| {
                let index = lane.points.iter().position(|point| point.selected)?;
                let point = &lane.points[index];
                (index + 1 < lane.points.len()).then_some((index, point.tick, point.hold))
            });
        if l.hold.width > 0.0 {
            let toggled = match chosen {
                Some((_, _, on)) => self.toggle(HOLD, l.hold, "Hold", on).clicked,
                None => {
                    self.action_button(HOLD, l.hold, "Hold", ButtonKind::Plain, false)
                        .clicked
                }
            };
            if let Some((point, origin, _)) = chosen.filter(|_| toggled) {
                actions.push(AutomationAction::ToggleHold { point, origin });
            }
        }
        let clear_enabled = f.view.lane.is_some_and(|lane| !lane.points.is_empty());
        if self
            .action_button(
                CLEAR,
                l.clear,
                "Clear lane",
                ButtonKind::Plain,
                clear_enabled,
            )
            .clicked
        {
            actions.push(AutomationAction::Clear);
        }
    }

    fn automation_input(
        &mut self,
        f: &Frame,
        state: &mut AutomationState,
        actions: &mut Vec<AutomationAction>,
    ) {
        let l = f.layout;
        let strokes = state.pad.run(self, CANVAS, l.canvas);
        let wheel = state.pad.wheel();
        let held = state.pad.modifiers();
        if (wheel.x != 0.0 || wheel.y != 0.0) && (held.control || held.shift || wheel.x != 0.0) {
            let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
            if held.control {
                let anchor = self
                    .pointer()
                    .map_or(l.canvas.width / 2.0, |at| (at.x - l.canvas.x).max(0.0));
                actions.push(AutomationAction::Zoom {
                    anchor_px: anchor,
                    factor: WHEEL_ZOOM.powf(f64::from(wheel.y).clamp(-8.0, 8.0)),
                });
            } else {
                let pan = f64::from(wheel.x) + f64::from(wheel.y);
                let left = f.view.viewport.px_to_tick(0.0)
                    - pan * f64::from(crate::SCROLL_LINE_PIXELS) / scale;
                actions.push(AutomationAction::ScrollTimeline {
                    left_ticks: left.clamp(0.0, LIMIT),
                });
            }
        }
        let pick = |at: Point| {
            state
                .shown
                .iter()
                .rev()
                .find(|(_, center, _)| {
                    f64::from(center.x - at.x).hypot(f64::from(center.y - at.y))
                        <= f64::from(PICK_RADIUS)
                })
                .map(|(index, _, tick)| (*index, *tick))
        };
        for stroke in strokes {
            match stroke {
                Stroke::Tap { at, double, .. } => match (pick(at), double) {
                    (Some((point, origin)), true) => {
                        actions.push(AutomationAction::Remove { point, origin });
                    }
                    (Some((index, _)), false) => {
                        actions.push(AutomationAction::Select(Some(index)));
                    }
                    (None, _) if f.view.lane.is_some() => actions.push(AutomationAction::Add {
                        tick: f.tick_at(at.x),
                        unit: f.unit_at(at.y),
                    }),
                    (None, _) => actions.push(AutomationAction::Select(None)),
                },
                Stroke::Begin { from, at, .. } => {
                    state.grab = pick(from);
                    if let Some((point, origin)) = state.grab {
                        actions.push(AutomationAction::Move {
                            point,
                            origin,
                            phase: DragPhase::Begin,
                            tick: f.tick_at(at.x),
                            unit: f.unit_at(at.y),
                        });
                    }
                }
                Stroke::Update { at, .. } => {
                    if let Some((point, origin)) = state.grab {
                        actions.push(AutomationAction::Move {
                            point,
                            origin,
                            phase: DragPhase::Update,
                            tick: f.tick_at(at.x),
                            unit: f.unit_at(at.y),
                        });
                    }
                }
                Stroke::End { at, .. } => {
                    if let Some((point, origin)) = state.grab.take() {
                        actions.push(AutomationAction::Move {
                            point,
                            origin,
                            phase: DragPhase::End,
                            tick: f.tick_at(at.x),
                            unit: f.unit_at(at.y),
                        });
                    }
                }
                Stroke::Cancel { from } => {
                    if let Some((point, origin)) = state.grab.take() {
                        actions.push(AutomationAction::Move {
                            point,
                            origin,
                            phase: DragPhase::Cancel,
                            tick: f.tick_at(from.x),
                            unit: f.unit_at(from.y),
                        });
                    }
                }
                Stroke::Menu { .. } => {}
            }
        }
        let over = self
            .pointer()
            .and_then(finite)
            .filter(|at| l.canvas.contains(*at));
        if state.grab.is_some() {
            self.request_cursor(CursorIcon::Grabbing);
        } else if over.is_some_and(|at| pick(at).is_some()) {
            self.request_cursor(CursorIcon::Grab);
        }
    }
}

impl AutomationState {
    pub fn release(&mut self) {
        self.grab = None;
    }

    pub fn holding(&self) -> bool {
        self.grab.is_some()
    }
}
