use purloom_gfx::{Color, Command, Point, Rect};

use super::device_chain::{
    AutoLatch, ChainOwner, DeviceKey, ModAction, ModAssignMode, ModDepthDrag, ModKnobSpec,
    ModRingView, ModSourceKey, ModSourceSlot, ParamKeyView, TelemetrySlot,
};
use super::grip::{grip_steps, Held};
use super::layout::{KNOB_CELL_HEIGHT, KNOB_CELL_WIDTH};
use super::{
    ControlPhase, GraphAction, GraphState, GraphView, LayoutAction, LayoutState, LayoutView,
};
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    RADIUS_CONTROL, RADIUS_MARK, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_11,
    TEXT_12, TEXT_13,
};
use crate::{
    wheel_offset, Align, Axis, Button, ButtonKind, Event, Icon, Key, Knob, Scroll, Ui, WidgetId,
};

const DEVICES: WidgetId = WidgetId::new("devices");
const BYPASS: WidgetId = DEVICES.child(1);
const LEFT: WidgetId = DEVICES.child(2);
const RIGHT: WidgetId = DEVICES.child(3);
const DUPLICATE: WidgetId = DEVICES.child(4);
const REMOVE: WidgetId = DEVICES.child(5);
const MODE: WidgetId = DEVICES.child(6);
const SAVE: WidgetId = DEVICES.child(7);
const KNOB: u64 = 2_000;
const PRESET: u64 = 3_000;

const ROW: f32 = 28.0;
const CHIP_MAX: f32 = 150.0;
const CHIP_MIN: f32 = 64.0;
const SMALL: f32 = 26.0;
const MODE_WIDTH: f32 = 216.0;
const CARD_HEADER: f32 = 32.0;
const CARD_META_ROW: f32 = 22.0;
const RACK_MOD_LANE: f32 = 68.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipView {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlView {
    pub label: String,
    pub value: f32,
    pub default: f32,
    pub display: String,
    pub bipolar: bool,
    pub available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceMode {
    Panel,
    Graph,
    Layout,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelGrid<'a> {
    pub columns: u16,
    pub cells: &'a [(u16, u16)],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DevicesView<'a> {
    pub mode: DeviceMode,
    pub graph: Option<GraphView<'a>>,
    pub layout: Option<LayoutView<'a>>,
    pub grid: Option<PanelGrid<'a>>,
    pub can_edit: bool,
    pub color: Color,
    pub rack: WidgetId,
    pub chain: &'a [ChipView],
    pub name: &'a str,
    pub enabled: bool,
    pub position: (usize, usize),
    pub controls: &'a [ControlView],
    pub presets: &'a [String],
    pub empty: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeviceAction {
    Select(usize),
    ChipMenu {
        rack: WidgetId,
        device: u64,
        at: Point,
    },
    Bypass,
    Duplicate,
    Remove,
    MoveLeft,
    MoveRight,
    SaveSuite,
    Preset(usize),
    Mode(DeviceMode),
    Graph(GraphAction),
    Layout(LayoutAction),
    Param {
        control: usize,
        phase: ControlPhase,
        value: f32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginStatusView {
    Active,
    Bypassed,
    Missing { name: String },
    Crashed { reason: String },
    Suspended,
}

impl PluginStatusView {
    pub fn badge_label(&self) -> &'static str {
        match self {
            Self::Active => "CLAP",
            Self::Bypassed => "Bypassed",
            Self::Missing { .. } => "Missing",
            Self::Crashed { .. } => "Crashed",
            Self::Suspended => "Suspended",
        }
    }

    pub fn is_alert(&self) -> bool {
        matches!(self, Self::Missing { .. } | Self::Crashed { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceKindView {
    Builtin,
    Suite,
    Rack,
    Plugin(PluginStatusView),
}

impl DeviceKindView {
    pub fn badge_label(&self) -> &'static str {
        match self {
            Self::Builtin => "Device",
            Self::Suite => "Suite",
            Self::Rack => "Rack",
            Self::Plugin(status) => status.badge_label(),
        }
    }
}

/// Three-part latency view separating intrinsic lookahead from PDC alignment (M2b §3.5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LatencyView {
    pub intrinsic_samples: u32,
    pub pdc_align_samples: u32,
    pub sample_rate: u32,
    /// True when this branch exceeds the session ceiling or compensation is constrained.
    pub constrained: bool,
    pub worst_contributor: Option<String>,
}

impl LatencyView {
    pub fn total_samples(&self) -> u32 {
        self.intrinsic_samples
            .saturating_add(self.pdc_align_samples)
    }

    pub fn is_nonzero(&self) -> bool {
        self.total_samples() > 0
    }

    pub fn intrinsic_ms(&self) -> f32 {
        samples_to_ms(self.intrinsic_samples, self.sample_rate)
    }

    pub fn pdc_align_ms(&self) -> f32 {
        samples_to_ms(self.pdc_align_samples, self.sample_rate)
    }

    pub fn total_ms(&self) -> f32 {
        samples_to_ms(self.total_samples(), self.sample_rate)
    }

    pub fn chip_label(&self) -> String {
        if self.intrinsic_samples > 0 && self.pdc_align_samples > 0 {
            format!(
                "PDC {:.1}+{:.1}ms",
                self.intrinsic_ms(),
                self.pdc_align_ms()
            )
        } else if self.sample_rate > 0 {
            format!("PDC {:.1}ms", self.total_ms())
        } else {
            format!("PDC {}smp", self.total_samples())
        }
    }
}

fn samples_to_ms(samples: u32, sample_rate: u32) -> f32 {
    if sample_rate == 0 {
        0.0
    } else {
        samples as f32 * 1000.0 / sample_rate as f32
    }
}

/// Compile / hot-swap pipeline status for D26 generation badges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CompileStateView {
    #[default]
    Idle,
    Requested,
    Compiled,
    Playing,
    Failed,
}

impl CompileStateView {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Requested => "Compiling",
            Self::Compiled => "Ready",
            Self::Playing => "Playing",
            Self::Failed => "Failed",
        }
    }
}

/// D26 `Playing rev / Editing rev` generation indicator badge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RevChip {
    pub editing_rev: u64,
    pub playing_rev: u64,
    pub state: CompileStateView,
}

impl RevChip {
    pub fn is_dirty(self) -> bool {
        self.editing_rev != self.playing_rev
    }

    pub fn badge_text(self) -> String {
        if self.state == CompileStateView::Failed {
            format!(
                "Play r{} / Edit r{} (!)",
                self.playing_rev, self.editing_rev
            )
        } else if self.is_dirty() {
            format!("Play r{} / Edit r{}", self.playing_rev, self.editing_rev)
        } else {
            format!("r{} {}", self.playing_rev, self.state.label())
        }
    }
}

/// Per-device horizontal width class (168 / 230 / 250 / 270 / 300 px per blueprint §4.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WidthClass {
    Compact,
    #[default]
    Standard,
    Medium,
    Wide,
    ExtraWide,
}

impl WidthClass {
    pub const fn pixels(self) -> f32 {
        match self {
            Self::Compact => 168.0,
            Self::Standard => 230.0,
            Self::Medium => 250.0,
            Self::Wide => 270.0,
            Self::ExtraWide => 300.0,
        }
    }
}

/// Per-parameter control descriptor with modulation rings, telemetry, and automation latch.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamControlView {
    pub key: ParamKeyView,
    pub label: String,
    pub value: f32,
    pub default: f32,
    pub display: String,
    pub bipolar: bool,
    pub available: bool,
    pub routes: Vec<ModRingView>,
    pub live_effective: Option<f32>,
    pub telemetry_slot: Option<TelemetrySlot>,
    pub automation: AutoLatch,
}

/// One device card inside `DeviceRackView`.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceCardView {
    pub key: DeviceKey,
    pub name: String,
    pub kind: DeviceKindView,
    pub enabled: bool,
    pub selected: bool,
    pub collapsed: bool,
    pub can_edit: bool,
    pub width: WidthClass,
    pub mode: DeviceMode,
    pub controls: Vec<ParamControlView>,
    pub latency: Option<LatencyView>,
    pub rev: Option<RevChip>,
    pub presets: Vec<String>,
}

/// Host-projected device rack view (v2) with stable keys, modulation rings, PDC, and D26 rev badges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeviceRackView<'a> {
    pub owner: &'a ChainOwner,
    pub epoch: u64,
    pub color: Color,
    pub rack: WidgetId,
    pub cards: &'a [DeviceCardView],
    pub modulators: &'a [ModSourceSlot],
    pub insert_caret: Option<usize>,
    pub empty: Option<&'a str>,
}

/// Key-based, epoch-fenced actions emitted by `Ui::device_rack`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeviceRackAction {
    SelectDevice {
        device: DeviceKey,
        epoch: u64,
    },
    /// Emitted on double-click or Alt+Click on a chain device card header, or the Peek button.
    /// Scoped strictly to Peek (separate from `GraphView` Suite/Rack `EnterNestedGraph`).
    PeekDevice {
        device: DeviceKey,
        epoch: u64,
    },
    ToggleBypass {
        device: DeviceKey,
        epoch: u64,
    },
    ToggleCollapse {
        device: DeviceKey,
        epoch: u64,
    },
    DuplicateDevice {
        device: DeviceKey,
        epoch: u64,
    },
    RemoveDevice {
        device: DeviceKey,
        epoch: u64,
    },
    ReorderDevice {
        device: DeviceKey,
        to_index: usize,
        epoch: u64,
    },
    SetMode {
        device: DeviceKey,
        mode: DeviceMode,
        epoch: u64,
    },
    SaveSuite {
        device: DeviceKey,
        epoch: u64,
    },
    ApplySwapRevision {
        device: DeviceKey,
        target_rev: u64,
        epoch: u64,
    },
    SelectPreset {
        device: DeviceKey,
        preset: usize,
        epoch: u64,
    },
    Param {
        device: DeviceKey,
        param: ParamKeyView,
        phase: ControlPhase,
        value: f32,
        epoch: u64,
    },
    RestoreAutomation {
        device: DeviceKey,
        param: ParamKeyView,
        epoch: u64,
    },
    Mod(ModAction),
    CardMenu {
        device: DeviceKey,
        at: Point,
        epoch: u64,
    },
    ParamMenu {
        device: DeviceKey,
        param: ParamKeyView,
        at: Point,
        epoch: u64,
    },
}

/// Geometry recorded for each rendered device card in `DeviceRackOutput`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeviceCardRects {
    pub key: DeviceKey,
    pub card: Rect,
    pub header: Rect,
    pub power: Rect,
    pub peek: Rect,
    pub rev_badge: Option<Rect>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceRackOutput {
    pub actions: Vec<DeviceRackAction>,
    pub cards: Vec<DeviceCardRects>,
    pub modulators: Vec<(ModSourceKey, Rect)>,
}

/// Interactive state for `Ui::device_rack`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceRackState {
    grip: Option<Held<(DeviceKey, ParamKeyView)>>,
    pub depth_drag: Option<ModDepthDrag>,
    pub assign_mode: ModAssignMode,
    pub selected_modulator: Option<ModSourceKey>,
    pub scroll_x: Scroll,
    epoch: u64,
}

impl DeviceRackState {
    pub fn release(&mut self) {
        self.grip = None;
        self.depth_drag = None;
    }

    pub fn holding(&self) -> bool {
        self.grip.is_some() || self.depth_drag.is_some()
    }

    pub fn arm_assign(
        &mut self,
        source: ModSourceKey,
        selected_route: Option<super::device_chain::ModRouteKey>,
    ) {
        self.assign_mode = ModAssignMode::Armed {
            source,
            selected_route,
        };
    }

    pub fn cancel_assign(&mut self) {
        self.assign_mode = ModAssignMode::Inactive;
    }
}

fn chip_rect(row: Rect, count: usize, index: usize) -> Rect {
    let count = count.max(1) as f32;
    let width = ((row.width - SPACE_1 * (count - 1.0)) / count).clamp(CHIP_MIN, CHIP_MAX);
    Rect::new(
        row.x + index as f32 * (width + SPACE_1),
        row.y,
        width,
        row.height,
    )
}

pub fn device_chip_visible(body: Rect, count: usize, index: usize) -> bool {
    let row = split_top(tidy(body), ROW).0;
    let visible = chip_rect(row, count, index).intersect(row);
    visible.width > 0.0 && visible.height > 0.0
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DevicesState {
    grip: Option<Held<usize>>,
    pub graph: GraphState,
    pub layout: LayoutState,
}

impl DevicesState {
    pub fn release(&mut self) {
        self.grip = None;
        self.graph.release();
        self.layout.release();
    }

    pub fn holding(&self) -> bool {
        self.grip.is_some() || self.graph.holding() || self.layout.dragging()
    }
}

pub fn panel_control_rect(
    body: Rect,
    grid: Option<&PanelGrid>,
    count: usize,
    index: usize,
) -> Rect {
    let fitted = grid.filter(|grid| {
        grid.cells.len() == count
            && grid.columns > 0
            && f32::from(grid.columns) * KNOB_CELL_WIDTH <= body.width
    });
    let (column, line) = match fitted {
        Some(grid) => {
            let (x, y) = grid.cells[index];
            (usize::from(x), usize::from(y))
        }
        None => {
            let per_row = ((body.width / KNOB_CELL_WIDTH).floor() as usize).max(1);
            (index % per_row, index / per_row)
        }
    };
    Rect::new(
        body.x + column as f32 * KNOB_CELL_WIDTH,
        body.y + line as f32 * KNOB_CELL_HEIGHT,
        KNOB_CELL_WIDTH,
        KNOB_CELL_HEIGHT,
    )
}

impl Ui {
    /// Renders the commercial-grade horizontal Device Rack with live modulation rings,
    /// automation override latches (`↺`), plugin status & PDC latency chips, D26
    /// `Playing rev / Editing rev` generation indicator, and double-click Peek cards.
    pub fn device_rack(
        &mut self,
        rect: Rect,
        view: &DeviceRackView<'_>,
        state: &mut DeviceRackState,
    ) -> DeviceRackOutput {
        let rect = tidy(rect);
        let mut out = DeviceRackOutput::default();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return out;
        }
        if state.epoch != view.epoch {
            state.release();
            state.epoch = view.epoch;
        }
        let palette = self.theme().palette;
        if let Some(text) = view.empty {
            self.label(rect, text, TEXT_12, palette.text_muted, Align::Center);
            return out;
        }

        let show_mod_lane = !view.modulators.is_empty() && rect.height >= 190.0;
        let (mod_area, cards_area) = if !show_mod_lane {
            (None, rect)
        } else {
            let (lane, top) = split_bottom(rect, RACK_MOD_LANE);
            (
                Some(lane),
                Rect::new(top.x, top.y, top.width, (top.height - SPACE_1).max(0.0)),
            )
        };

        let total_width: f32 = view
            .cards
            .iter()
            .map(|c| if c.collapsed { 112.0 } else { c.width.pixels() })
            .sum::<f32>()
            + view.cards.len().saturating_sub(1) as f32 * SPACE_2;
        let wheel_x = self.wheel_over(cards_area);
        if wheel_x != 0.0 && total_width > cards_area.width {
            state.scroll_x.offset = wheel_offset(
                total_width,
                cards_area.width,
                state.scroll_x.offset,
                wheel_x,
            );
        }
        let max_scroll = (total_width - cards_area.width).max(0.0);
        state.scroll_x.offset = state.scroll_x.offset.clamp(0.0, max_scroll);

        self.push_clip(cards_area);
        let mut cursor_x = cards_area.x - state.scroll_x.offset;
        for (index, card) in view.cards.iter().enumerate() {
            if view.insert_caret == Some(index) {
                self.scene().push(Command::Rect {
                    rect: Rect::new(
                        cursor_x - 3.0,
                        cards_area.y + 4.0,
                        3.0,
                        (cards_area.height - 8.0).max(0.0),
                    ),
                    radius: 1.5,
                    color: palette.accent_selection,
                });
            }
            let width = if card.collapsed {
                112.0
            } else {
                card.width.pixels()
            };
            let card_rect = Rect::new(cursor_x, cards_area.y, width, cards_area.height);
            cursor_x += width + SPACE_2;
            if card_rect.right() < cards_area.x || card_rect.x > cards_area.right() {
                continue;
            }
            let rects = self.draw_device_card(card_rect, view, card, state, &mut out.actions);
            out.cards.push(rects);
        }
        if view.insert_caret == Some(view.cards.len()) {
            self.scene().push(Command::Rect {
                rect: Rect::new(
                    cursor_x - 3.0,
                    cards_area.y + 4.0,
                    3.0,
                    (cards_area.height - 8.0).max(0.0),
                ),
                radius: 1.5,
                color: palette.accent_selection,
            });
        }
        self.pop_clip();

        if let Some(lane) = mod_area {
            let (mod_actions, clicked_mod) = self.modulator_rack(
                view.rack.child(0x4D4F_4453),
                lane,
                view.modulators,
                &mut state.assign_mode,
                state.selected_modulator,
                &mut out.modulators,
            );
            if let Some(key) = clicked_mod {
                state.selected_modulator = if state.selected_modulator == Some(key) {
                    None
                } else {
                    Some(key)
                };
            }
            out.actions
                .extend(mod_actions.into_iter().map(DeviceRackAction::Mod));
        }

        out
    }

    fn draw_device_card(
        &mut self,
        rect: Rect,
        view: &DeviceRackView<'_>,
        card: &DeviceCardView,
        state: &mut DeviceRackState,
        actions: &mut Vec<DeviceRackAction>,
    ) -> DeviceCardRects {
        let palette = self.theme().palette;
        let card_id = view.rack.keyed(card.key.0);
        let border = if card.selected {
            palette.accent_selection
        } else if matches!(card.kind, DeviceKindView::Plugin(ref s) if s.is_alert()) {
            palette.accent_record
        } else {
            palette.border_subtle
        };

        self.scene().push(Command::Rect {
            rect,
            radius: RADIUS_PANEL,
            color: palette.surface_panel,
        });
        self.scene().push(Command::Outline {
            rect,
            radius: RADIUS_PANEL,
            width: if card.selected { 1.5 } else { 1.0 },
            color: border,
        });

        let compact_card = rect.height < 164.0;
        let header_h = if compact_card { 24.0 } else { CARD_HEADER };
        let meta_h = if compact_card { 18.0 } else { CARD_META_ROW };
        let (header, body) = split_top(rect, header_h);
        let header_id = card_id.child(1);
        let power_id = card_id.child(2);
        let peek_id = card_id.child(3);
        let rev_id = card_id.child(4);

        // Register outer header hit first so power/peek/menu buttons sit topmost.
        let secondary = self.interact_button(header_id, header, Button::Secondary);
        let header_hit = self.interact(header_id, header);
        if secondary.pressed {
            actions.push(DeviceRackAction::CardMenu {
                device: card.key,
                at: self
                    .pointer()
                    .unwrap_or_else(|| Point::new(header.right(), header.y)),
                epoch: view.epoch,
            });
        }

        let inner_head = inset(header, SPACE_2, 0.0);
        let (power_rect, rest_head) = split_left(inner_head, 18.0);
        let (peek_rect, title_area) = split_right(rest_head, 36.0);

        let power_hit = self.interact_with_slop(power_id, power_rect, 24.0);
        let peek_hit = self.interact_with_slop(peek_id, peek_rect, 24.0);

        if power_hit.clicked {
            actions.push(DeviceRackAction::ToggleBypass {
                device: card.key,
                epoch: view.epoch,
            });
        } else if peek_hit.clicked {
            actions.push(DeviceRackAction::PeekDevice {
                device: card.key,
                epoch: view.epoch,
            });
        } else if self.double_click_released(header_id)
            || (header_hit.clicked && header_hit.modifiers.alt)
        {
            // Double-click on a chain device card emits PeekDevice (never EnterNestedGraph).
            actions.push(DeviceRackAction::PeekDevice {
                device: card.key,
                epoch: view.epoch,
            });
        } else if header_hit.clicked {
            actions.push(DeviceRackAction::SelectDevice {
                device: card.key,
                epoch: view.epoch,
            });
        }

        self.scene().push(Command::Rect {
            rect: header,
            radius: RADIUS_PANEL,
            color: if card.selected {
                palette.surface_raised
            } else {
                palette.shell_inset
            },
        });
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, header.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: palette.border_subtle,
        });

        self.scene().push(Command::Circle {
            center: power_rect.center(),
            radius: 4.0,
            color: if card.enabled {
                palette.accent_selection
            } else {
                palette.text_disabled
            },
        });

        self.label(
            title_area,
            &card.name,
            TEXT_12.medium(),
            if card.enabled {
                palette.text_primary
            } else {
                palette.text_disabled
            },
            Align::Start,
        );

        let peek_pill = inset(peek_rect, 1.0, if compact_card { 3.0 } else { 5.0 });
        self.scene().push(Command::Rect {
            rect: peek_pill,
            radius: RADIUS_MARK,
            color: if peek_hit.hovered {
                palette.surface_hover
            } else {
                palette.surface_panel
            },
        });
        self.scene().push(Command::Outline {
            rect: peek_pill,
            radius: RADIUS_MARK,
            width: 1.0,
            color: palette.border_subtle,
        });
        self.label(
            peek_pill,
            "Peek",
            TEXT_10,
            palette.text_secondary,
            Align::Center,
        );

        if card.collapsed {
            return DeviceCardRects {
                key: card.key,
                card: rect,
                header,
                power: power_rect,
                peek: peek_rect,
                rev_badge: None,
            };
        }

        let (meta_row, controls_area) = split_top(body, meta_h);
        let meta = inset(meta_row, SPACE_2, if compact_card { 1.0 } else { 2.0 });
        let mut meta_x = meta.x;

        let kind_text = card.kind.badge_label();
        let kind_w = (self.text().layout(kind_text, TEXT_10, None).width() + 8.0).max(34.0);
        let kind_rect = Rect::new(meta_x, meta.y, kind_w.min(meta.width), meta.height);
        meta_x += kind_rect.width + SPACE_1;
        let (kind_bg, kind_ink) = match &card.kind {
            DeviceKindView::Plugin(PluginStatusView::Crashed { .. }) => (
                palette.accent_record.with_alpha(0.18),
                palette.accent_record,
            ),
            DeviceKindView::Plugin(PluginStatusView::Missing { .. }) => {
                (palette.state_warn.with_alpha(0.18), palette.state_warn)
            }
            _ => (palette.shell_inset, palette.text_muted),
        };
        self.scene().push(Command::Rect {
            rect: kind_rect,
            radius: RADIUS_MARK,
            color: kind_bg,
        });
        self.label(kind_rect, kind_text, TEXT_10, kind_ink, Align::Center);

        if let Some(lat) = card.latency.as_ref().filter(|l| l.is_nonzero()) {
            let text = lat.chip_label();
            let w = (self.text().layout(&text, TEXT_10.mono(), None).width() + 8.0).max(40.0);
            let avail = (meta.right() - meta_x).max(0.0);
            if avail >= 28.0 {
                let lat_rect = Rect::new(meta_x, meta.y, w.min(avail), meta.height);
                meta_x += lat_rect.width + SPACE_1;
                let ink = if lat.constrained {
                    palette.latency_warn
                } else {
                    palette.latency_ok
                };
                self.scene().push(Command::Rect {
                    rect: lat_rect,
                    radius: RADIUS_MARK,
                    color: ink.with_alpha(0.14),
                });
                self.label(lat_rect, &text, TEXT_10.mono(), ink, Align::Center);
                let lat_hit = self.interact(card_id.child(5), lat_rect);
                if lat_hit.hovered {
                    let note = match &lat.worst_contributor {
                        Some(who) => format!(
                            "Latency {:.2} ms (intrinsic {:.2} + PDC {:.2}) · worst: {who}",
                            lat.total_ms(),
                            lat.intrinsic_ms(),
                            lat.pdc_align_ms()
                        ),
                        None => format!(
                            "Latency {:.2} ms (intrinsic {:.2} + PDC {:.2})",
                            lat.total_ms(),
                            lat.intrinsic_ms(),
                            lat.pdc_align_ms()
                        ),
                    };
                    self.hint(&note);
                }
            }
        }

        let mut rev_badge_rect = None;
        if let Some(rev) = card.rev {
            let text = rev.badge_text();
            let w = (self.text().layout(&text, TEXT_10.mono(), None).width() + 8.0).max(44.0);
            let avail = (meta.right() - meta_x).max(0.0);
            if avail >= 32.0 {
                let badge = Rect::new(
                    meta.right() - w.min(avail),
                    meta.y,
                    w.min(avail),
                    meta.height,
                );
                rev_badge_rect = Some(badge);
                let rev_color = if rev.state == CompileStateView::Failed {
                    palette.accent_record
                } else if rev.is_dirty() {
                    palette.state_warn
                } else {
                    palette.state_run
                };
                self.scene().push(Command::Rect {
                    rect: badge,
                    radius: RADIUS_MARK,
                    color: rev_color.with_alpha(0.16),
                });
                self.scene().push(Command::Outline {
                    rect: badge,
                    radius: RADIUS_MARK,
                    width: 1.0,
                    color: rev_color,
                });
                self.label(badge, &text, TEXT_10.mono(), rev_color, Align::Center);
                if rev.is_dirty() && self.interact(rev_id, badge).clicked {
                    actions.push(DeviceRackAction::ApplySwapRevision {
                        device: card.key,
                        target_rev: rev.editing_rev,
                        epoch: view.epoch,
                    });
                }
            }
        }

        let controls_body = inset(
            controls_area,
            SPACE_2,
            if compact_card { 2.0 } else { SPACE_1 },
        );
        self.push_clip(controls_body);
        let tint = if card.enabled {
            view.color
        } else {
            palette.text_disabled
        };
        let assign_source = state.assign_mode.armed_source();
        let selected_route = state.assign_mode.selected_route();
        let per_row = ((controls_body.width / KNOB_CELL_WIDTH).floor() as usize).max(1);
        let cell_h = KNOB_CELL_HEIGHT.min(controls_body.height).max(56.0);
        for (index, control) in card.controls.iter().enumerate() {
            let col = index % per_row;
            let row = index / per_row;
            let cell = Rect::new(
                controls_body.x + col as f32 * KNOB_CELL_WIDTH,
                controls_body.y + row as f32 * cell_h,
                KNOB_CELL_WIDTH,
                cell_h,
            );
            if cell.y > controls_body.bottom()
                || (row > 0 && cell.bottom() > controls_body.bottom() + 1.0)
            {
                break;
            }
            if control.available {
                let knob_id = card_id.child(100).keyed(control.key.0);
                let reply = self.mod_knob(
                    knob_id,
                    cell,
                    &ModKnobSpec {
                        param: control.key,
                        label: &control.label,
                        base: control.value,
                        default: control.default,
                        bipolar: control.bipolar,
                        display: &control.display,
                        color: tint,
                        routes: &control.routes,
                        live_effective: control.live_effective,
                        telemetry_slot: control.telemetry_slot,
                        latch: control.automation,
                        assign_source,
                        selected_route,
                    },
                    &mut state.grip,
                    (card.key, control.key),
                    &mut state.depth_drag,
                );
                for (phase, value) in reply.base_steps {
                    actions.push(DeviceRackAction::Param {
                        device: card.key,
                        param: control.key,
                        phase,
                        value,
                        epoch: view.epoch,
                    });
                }
                if reply.restore_automation {
                    actions.push(DeviceRackAction::RestoreAutomation {
                        device: card.key,
                        param: control.key,
                        epoch: view.epoch,
                    });
                }
                for action in reply.mod_actions {
                    actions.push(DeviceRackAction::Mod(action));
                }
                if let Some(at) = reply.menu_at {
                    actions.push(DeviceRackAction::ParamMenu {
                        device: card.key,
                        param: control.key,
                        at,
                        epoch: view.epoch,
                    });
                }
            } else {
                self.label(
                    inset(cell, 4.0, 0.0),
                    &control.label,
                    TEXT_12,
                    palette.text_disabled,
                    Align::Center,
                );
                let note = Rect::new(cell.x, cell.center().y, cell.width, TEXT_11.line_height);
                self.label(
                    note,
                    "target missing",
                    TEXT_11,
                    palette.text_muted,
                    Align::Center,
                );
            }
        }
        self.pop_clip();

        DeviceCardRects {
            key: card.key,
            card: rect,
            header,
            power: power_rect,
            peek: peek_rect,
            rev_badge: rev_badge_rect,
        }
    }

    pub fn devices_panel(
        &mut self,
        rect: Rect,
        view: &DevicesView,
        state: &mut DevicesState,
    ) -> Vec<DeviceAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let palette = self.theme().palette;
        if let Some(text) = view.empty {
            self.label(rect, text, TEXT_12, palette.text_muted, Align::Center);
            return actions;
        }
        let (chain_row, rest) = crate::layout::split_top(rect, ROW);
        let (tool_row, rest) = crate::layout::split_top(inset(rest, 0.0, SPACE_1), ROW);
        self.device_chain_row(chain_row, view, &mut actions);
        self.device_tools(tool_row, view, &mut actions);
        let body = inset(rest, 0.0, SPACE_2);
        self.push_clip(body);
        match (view.mode, view.graph.as_ref(), view.layout.as_ref()) {
            (DeviceMode::Graph, Some(graph), _) => {
                let moves = self.graph_editor(body, graph, &mut state.graph);
                actions.extend(moves.into_iter().map(DeviceAction::Graph));
            }
            (DeviceMode::Layout, _, Some(layout)) => {
                let moves = self.panel_layout(body, layout, &mut state.layout);
                actions.extend(moves.into_iter().map(DeviceAction::Layout));
            }
            _ => self.device_controls(body, view, state, &mut actions),
        }
        self.pop_clip();
        actions
    }

    fn device_chain_row(&mut self, row: Rect, view: &DevicesView, actions: &mut Vec<DeviceAction>) {
        let palette = self.theme().palette;
        self.push_clip(row);
        for (index, chip) in view.chain.iter().enumerate() {
            let cell = chip_rect(row, view.chain.len(), index);
            let id = view.rack.child(chip.id);
            let hit = self.interact(id, cell);
            if self.interact_button(id, cell, Button::Secondary).pressed {
                actions.push(DeviceAction::ChipMenu {
                    rack: view.rack,
                    device: chip.id,
                    at: Point::new(cell.right(), cell.y),
                });
            }
            let face = if chip.selected {
                palette.surface_raised
            } else if hit.hovered {
                palette.surface_hover
            } else {
                palette.shell_inset
            };
            self.scene().push(Command::Rect {
                rect: cell,
                radius: RADIUS_CONTROL,
                color: face,
            });
            if chip.selected {
                self.scene().push(Command::Outline {
                    rect: cell,
                    radius: RADIUS_CONTROL,
                    width: 1.5,
                    color: palette.accent_selection,
                });
            }
            let ink = if chip.enabled {
                palette.text_primary
            } else {
                palette.text_disabled
            };
            let (dot, label) = split_left(inset(cell, SPACE_2, 0.0), 12.0);
            self.scene().push(Command::Circle {
                center: dot.center(),
                radius: 3.0,
                color: if chip.enabled {
                    palette.accent_selection
                } else {
                    palette.border_subtle
                },
            });
            self.label(label, &chip.name, TEXT_12.medium(), ink, Align::Start);
            if hit.clicked {
                actions.push(DeviceAction::Select(index));
            }
        }
        self.pop_clip();
    }

    pub fn device_replacement_report(
        &mut self,
        id: WidgetId,
        title: &str,
        text: &str,
        scroll: &mut Scroll,
    ) -> bool {
        let palette = self.theme().palette;
        let entered = self.has_focus(id)
            && self.events().iter().any(|event| {
                matches!(
                    event,
                    Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            });
        let content = self.begin_modal(id, title, (560.0, 420.0));
        let (footer, body) = split_bottom(content, 36.0);
        let (bar, body) = split_right(body, 12.0);
        let viewport = inset(body, 0.0, SPACE_2);
        let extent = self.paragraph_height(viewport.width, text, TEXT_13);
        self.gate_wheel(true);
        let wheel = self.wheel_over(viewport);
        scroll.offset = wheel_offset(extent, viewport.height, scroll.offset, wheel);
        self.scrollbar(
            id.child(2),
            bar,
            Axis::Vertical,
            extent,
            viewport.height,
            scroll,
        );
        self.push_clip(viewport);
        let text_rect = Rect::new(
            viewport.x,
            viewport.y - scroll.offset,
            viewport.width,
            extent,
        );
        self.paragraph(text_rect, text, TEXT_13, palette.text_secondary);
        self.pop_clip();
        let button = split_right(footer, 100.0).0;
        let clicked = self
            .action_button(id.child(3), button, "OK", ButtonKind::Primary, true)
            .clicked;
        self.end_modal() || clicked || entered
    }

    fn device_tools(&mut self, row: Rect, view: &DevicesView, actions: &mut Vec<DeviceAction>) {
        let palette = self.theme().palette;
        let (modes, row) = if view.can_edit {
            let (modes, row) = split_right(row, MODE_WIDTH);
            (Some(modes), row)
        } else {
            (None, row)
        };
        if let Some(modes) = modes {
            let labels = ["Panel", "Graph", "Layout"];
            let selected = match view.mode {
                DeviceMode::Panel => 0,
                DeviceMode::Graph => 1,
                DeviceMode::Layout => 2,
            };
            let chosen = self.segmented(MODE, inset(modes, 0.0, 1.0), &labels, selected);
            actions.extend(chosen.map(|index| {
                DeviceAction::Mode(
                    [DeviceMode::Panel, DeviceMode::Graph, DeviceMode::Layout][index],
                )
            }));
        }
        let (name, rest) = split_left(row, (row.width * 0.28).clamp(120.0, 320.0));
        self.label(
            name,
            view.name,
            TEXT_13.medium(),
            palette.text_primary,
            Align::Start,
        );
        let mut x = name.right() + SPACE_2;
        let mut next = |width: f32| {
            let cell = Rect::new(x, row.y + 1.0, width, row.height - 2.0);
            x += width + SPACE_1;
            cell
        };
        let bypass = next(64.0);
        if self.toggle(BYPASS, bypass, "Active", view.enabled).clicked {
            actions.push(DeviceAction::Bypass);
        }
        let (index, count) = view.position;
        let left = next(SMALL);
        let right = next(SMALL);
        if index > 0 {
            if self.icon_button(LEFT, left, Icon::ArrowLeft).clicked {
                actions.push(DeviceAction::MoveLeft);
            }
        } else {
            self.icon_disabled(left, Icon::ArrowLeft);
        }
        if index + 1 < count {
            if self.icon_button(RIGHT, right, Icon::ArrowRight).clicked {
                actions.push(DeviceAction::MoveRight);
            }
        } else {
            self.icon_disabled(right, Icon::ArrowRight);
        }
        let duplicate = next(84.0);
        if self
            .action_button(DUPLICATE, duplicate, "Duplicate", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(DeviceAction::Duplicate);
        }
        let save = next(92.0);
        if self
            .action_button(SAVE, save, "Save suite", ButtonKind::Plain, view.can_edit)
            .clicked
        {
            actions.push(DeviceAction::SaveSuite);
        }
        let remove = next(72.0);
        if self
            .action_button(REMOVE, remove, "Remove", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(DeviceAction::Remove);
        }
        let presets = Rect::new(
            x + SPACE_3,
            row.y,
            (rest.right() - x - SPACE_3).max(0.0),
            row.height,
        );
        self.device_presets(presets, view, actions);
    }

    fn device_presets(&mut self, area: Rect, view: &DevicesView, actions: &mut Vec<DeviceAction>) {
        let palette = self.theme().palette;
        if view.presets.is_empty() || area.width < 60.0 {
            return;
        }
        let (label, mut rest) = split_left(area, 52.0);
        self.label(label, "Presets", TEXT_11, palette.text_muted, Align::Start);
        self.push_clip(area);
        for (index, name) in view.presets.iter().enumerate() {
            let width = (self.text().layout(name, TEXT_12, None).width() + 2.0 * SPACE_2).max(48.0);
            let (cell, remainder) = split_left(rest, width);
            rest = Rect::new(
                remainder.x + SPACE_1,
                remainder.y,
                (remainder.width - SPACE_1).max(0.0),
                remainder.height,
            );
            let cell = inset(cell, 0.0, 1.0);
            if self
                .action_button(
                    DEVICES.child(PRESET + index as u64),
                    cell,
                    name,
                    ButtonKind::Plain,
                    true,
                )
                .clicked
            {
                actions.push(DeviceAction::Preset(index));
            }
        }
        self.pop_clip();
    }

    fn device_controls(
        &mut self,
        body: Rect,
        view: &DevicesView,
        state: &mut DevicesState,
        actions: &mut Vec<DeviceAction>,
    ) {
        let palette = self.theme().palette;
        if view.controls.is_empty() {
            self.label(
                body,
                "This device has no panel controls",
                TEXT_12,
                palette.text_muted,
                Align::Center,
            );
            return;
        }
        let count = view.controls.len();
        for (index, control) in view.controls.iter().enumerate() {
            let cell = panel_control_rect(body, view.grid.as_ref(), count, index);
            if cell.y > body.bottom() {
                continue;
            }
            if control.available {
                let knob = Knob {
                    label: &control.label,
                    value: control.value.clamp(0.0, 1.0),
                    default: control.default.clamp(0.0, 1.0),
                    bipolar: control.bipolar,
                    modulation: None,
                    display: &control.display,
                    color: palette.accent_selection,
                };
                let reply = self.knob(DEVICES.child(KNOB + index as u64), cell, &knob);
                for (phase, value) in grip_steps(&mut state.grip, index, control.value, &reply) {
                    actions.push(DeviceAction::Param {
                        control: index,
                        phase,
                        value,
                    });
                }
            } else {
                self.label(
                    inset(cell, 4.0, 0.0),
                    &control.label,
                    TEXT_12,
                    palette.text_disabled,
                    Align::Center,
                );
                let note = Rect::new(cell.x, cell.center().y, cell.width, TEXT_11.line_height);
                self.label(
                    note,
                    "target missing",
                    TEXT_11,
                    palette.text_muted,
                    Align::Center,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::device_chain::{ModRingView, ModRouteKey, ModSourceKey};
    use crate::{Modifiers, TextSystem};

    fn sample_card(key: u64, name: &str) -> DeviceCardView {
        DeviceCardView {
            key: DeviceKey(key),
            name: name.to_owned(),
            kind: DeviceKindView::Suite,
            enabled: true,
            selected: key == 1,
            collapsed: false,
            can_edit: true,
            width: WidthClass::Standard,
            mode: DeviceMode::Panel,
            controls: vec![ParamControlView {
                key: ParamKeyView(100 + key),
                label: "Cutoff".to_owned(),
                value: 0.5,
                default: 0.5,
                display: "1.0 kHz".to_owned(),
                bipolar: false,
                available: true,
                routes: vec![ModRingView::new(
                    ModRouteKey(50),
                    ModSourceKey(9),
                    Color::rgb(0x1B, 0x7A, 0x78),
                    0.3,
                )],
                live_effective: Some(0.65),
                telemetry_slot: Some(TelemetrySlot(200 + key)),
                automation: AutoLatch::Overridden,
            }],
            latency: Some(LatencyView {
                intrinsic_samples: 128,
                pdc_align_samples: 64,
                sample_rate: 48_000,
                constrained: false,
                worst_contributor: Some("Linear EQ".to_owned()),
            }),
            rev: Some(RevChip {
                editing_rev: 5,
                playing_rev: 4,
                state: CompileStateView::Compiled,
            }),
            presets: Vec::new(),
        }
    }

    #[test]
    fn latency_and_rev_chip_formatting() {
        let lat = LatencyView {
            intrinsic_samples: 240,
            pdc_align_samples: 48,
            sample_rate: 48_000,
            constrained: true,
            worst_contributor: None,
        };
        assert!((lat.intrinsic_ms() - 5.0).abs() < 1e-4);
        assert!((lat.pdc_align_ms() - 1.0).abs() < 1e-4);
        assert!((lat.total_ms() - 6.0).abs() < 1e-4);
        assert!(lat.chip_label().contains("5.0+1.0ms"));

        let dirty = RevChip {
            editing_rev: 4,
            playing_rev: 3,
            state: CompileStateView::Compiled,
        };
        assert!(dirty.is_dirty());
        assert_eq!(dirty.badge_text(), "Play r3 / Edit r4");

        let synced = RevChip {
            editing_rev: 4,
            playing_rev: 4,
            state: CompileStateView::Playing,
        };
        assert!(!synced.is_dirty());
        assert_eq!(synced.badge_text(), "r4 Playing");
    }

    #[test]
    fn double_click_on_chain_device_card_emits_peek_not_nested_graph() {
        let mut ui = Ui::new(TextSystem::bundled());
        let owner = ChainOwner::Track(1);
        let cards = vec![sample_card(1, "Warm Pad"), sample_card(2, "Chorus")];
        let view = DeviceRackView {
            owner: &owner,
            epoch: 3,
            color: Color::rgb(0x2C, 0x6A, 0x82),
            rack: WidgetId::new("test-rack"),
            cards: &cards,
            modulators: &[],
            insert_caret: None,
            empty: None,
        };
        let mut state = DeviceRackState::default();
        let area = Rect::new(0.0, 0.0, 900.0, 260.0);

        ui.begin_frame(900, 260, 0.0, &[]);
        let first = ui.device_rack(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(first.cards.len(), 2);

        // Click on card 2 header title (middle of header, away from power & Peek buttons)
        let title_pt = first.cards[1].header.center();
        let tap = [
            Event::PointerMoved(title_pt),
            Event::PointerPressed {
                at: title_pt,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: title_pt },
        ];

        ui.begin_frame(900, 260, 0.1, &tap);
        let single = ui.device_rack(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            single.actions,
            vec![DeviceRackAction::SelectDevice {
                device: DeviceKey(2),
                epoch: 3
            }]
        );

        // Second click within double-click window -> emits PeekDevice!
        ui.begin_frame(900, 260, 0.25, &tap);
        let double = ui.device_rack(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            double.actions,
            vec![DeviceRackAction::PeekDevice {
                device: DeviceKey(2),
                epoch: 3
            }]
        );
    }

    #[test]
    fn dirty_rev_chip_click_emits_apply_swap_revision() {
        let mut ui = Ui::new(TextSystem::bundled());
        let owner = ChainOwner::Track(1);
        let cards = vec![sample_card(1, "Warm Pad")];
        let view = DeviceRackView {
            owner: &owner,
            epoch: 7,
            color: Color::rgb(0x2C, 0x6A, 0x82),
            rack: WidgetId::new("test-rack-rev"),
            cards: &cards,
            modulators: &[],
            insert_caret: None,
            empty: None,
        };
        let mut state = DeviceRackState::default();
        let area = Rect::new(0.0, 0.0, 900.0, 260.0);

        ui.begin_frame(900, 260, 0.0, &[]);
        let first = ui.device_rack(area, &view, &mut state);
        ui.end_frame();

        let rev_rect = first.cards[0].rev_badge.expect("rev badge should render");
        let pt = rev_rect.center();
        ui.begin_frame(
            900,
            260,
            0.1,
            &[
                Event::PointerMoved(pt),
                Event::PointerPressed {
                    at: pt,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: pt },
            ],
        );
        let reply = ui.device_rack(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            reply.actions,
            vec![DeviceRackAction::ApplySwapRevision {
                device: DeviceKey(1),
                target_rev: 5,
                epoch: 7,
            }]
        );
    }

    #[test]
    fn latency_chip_label_has_zero_missing_glyphs_in_bundled_geist() {
        let mut text = TextSystem::bundled();
        let samples = [
            LatencyView {
                intrinsic_samples: 240,
                pdc_align_samples: 48,
                sample_rate: 48_000,
                constrained: false,
                worst_contributor: None,
            }
            .chip_label(),
            LatencyView {
                intrinsic_samples: 240,
                pdc_align_samples: 0,
                sample_rate: 48_000,
                constrained: false,
                worst_contributor: None,
            }
            .chip_label(),
            LatencyView {
                intrinsic_samples: 128,
                pdc_align_samples: 0,
                sample_rate: 0,
                constrained: false,
                worst_contributor: None,
            }
            .chip_label(),
        ];
        for label in samples {
            for style in [TEXT_10, TEXT_10.mono()] {
                let layout = text.layout(&label, style, None);
                assert_eq!(
                    layout.missing_glyphs(),
                    0,
                    "missing glyph in latency chip label {label:?} under {style:?}"
                );
            }
        }
    }
}
