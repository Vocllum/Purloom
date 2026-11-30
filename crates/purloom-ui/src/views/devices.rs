use purloom_gfx::{Color, Command, Point, Rect};

use super::device_chain::{
    AutoLatch, ChainOwner, DeviceKey, ModAction, ModAssignMode, ModDepthDrag, ModKnobSpec,
    ModRingView, ModSourceKey, ModSourceSlot, ParamKeyView, TelemetrySlot,
};
use super::grip::Held;
use super::layout::{KNOB_CELL_HEIGHT, KNOB_CELL_WIDTH};
use super::{ControlPhase, DeviceGraphAction, LayoutAction};
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::paint::{frosted_surface, tactile_pill};
use crate::theme::{
    ControlCraft, RADIUS_MARK, SPACE_1, SPACE_2, TEXT_10, TEXT_11, TEXT_12, TEXT_13,
};
use crate::{wheel_offset, Align, Axis, Button, ButtonKind, Event, Key, Scroll, Ui, WidgetId};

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
    Graph(DeviceGraphAction),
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
    pub grid: Option<(u16, Vec<(u16, u16)>)>,
}

/// Host-projected device rack view with stable keys, modulation rings, PDC, and D26 rev badges.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceChooserEntry<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub kind_label: &'a str,
    pub detail: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceChooserAction {
    Close,
    Pick(usize),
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
    SavePreset {
        device: DeviceKey,
        epoch: u64,
    },
    LoadPreset {
        device: DeviceKey,
        epoch: u64,
    },
    OpenChooser,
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
    pub chooser_open: bool,
    pub chooser_query: crate::TextField,
    pub chooser_scroll: Scroll,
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
            let (msg_r, btn_r) = split_top(rect, (rect.height * 0.55).max(24.0));
            self.label(msg_r, text, TEXT_12, palette.text_muted, Align::Center);
            let add_w = 124.0_f32.min(btn_r.width);
            if add_w >= 64.0 && btn_r.height >= 24.0 {
                let add_rect = Rect::new(
                    (btn_r.center().x - add_w * 0.5).round(),
                    btn_r.y,
                    add_w,
                    26.0_f32.min(btn_r.height),
                );
                if self
                    .action_button(
                        view.rack.child(0xADD0),
                        add_rect,
                        "+ Add Device",
                        ButtonKind::Primary,
                        true,
                    )
                    .clicked
                {
                    out.actions.push(DeviceRackAction::OpenChooser);
                }
            }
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
        if cards_area.height >= 28.0 {
            let add_slot = Rect::new(
                cursor_x,
                cards_area.y + 4.0,
                38.0,
                (cards_area.height - 8.0).min(72.0),
            );
            if add_slot.x < cards_area.right()
                && self
                    .action_button(
                        view.rack.child(0xADD0),
                        add_slot,
                        "+",
                        ButtonKind::Plain,
                        true,
                    )
                    .clicked
            {
                out.actions.push(DeviceRackAction::OpenChooser);
            }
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
        let theme = self.theme().clone();
        let palette = theme.palette;
        let dark = theme.is_dark();
        let card_r = theme.radius(10.0);
        let pill_r = theme.radius(4.5);
        let card_id = view.rack.keyed(card.key.0);
        let is_alert = matches!(card.kind, DeviceKindView::Plugin(ref s) if s.is_alert());

        let category_accent = match &card.kind {
            DeviceKindView::Plugin(PluginStatusView::Crashed { .. }) => palette.accent_record,
            DeviceKindView::Plugin(PluginStatusView::Missing { .. }) => palette.state_warn,
            DeviceKindView::Plugin(_) => palette.accent_info,
            DeviceKindView::Rack => palette.accent_modulation,
            DeviceKindView::Suite => view.color.mix(palette.accent_selection, 0.25),
            DeviceKindView::Builtin => view.color,
        };
        let accent_bar_color = if card.enabled {
            category_accent
        } else {
            category_accent.with_alpha(0.32)
        };
        let border = if card.selected {
            palette.accent_selection
        } else if is_alert {
            palette.accent_record
        } else {
            palette
                .border_subtle
                .with_alpha(if dark { 0.58 } else { 0.72 })
        };

        // Sleek floating hardware module card (10px radius, ambient shadow, craft-aware surface).
        {
            let scene = self.scene();
            scene.push(Command::Shadow {
                rect,
                radius: card_r,
                blur: if dark { 14.0 } else { 10.0 },
                spread: 0.0,
                offset: Point::new(0.0, if dark { 3.0 } else { 2.0 }),
                color: palette.shadow.with_alpha(if dark { 0.44 } else { 0.08 }),
            });
            if card.selected || is_alert {
                let halo = if is_alert {
                    palette.accent_record
                } else {
                    palette.accent_selection
                };
                scene.push(Command::Shadow {
                    rect,
                    radius: card_r,
                    blur: 6.0,
                    spread: 0.5,
                    offset: Point::new(0.0, 0.0),
                    color: halo.with_alpha(if dark { 0.28 } else { 0.14 }),
                });
            }
            let (surf_top, surf_bot) = match theme.craft {
                ControlCraft::SeaGlass => (
                    palette.surface_panel.with_alpha(0.93),
                    palette
                        .surface_panel
                        .mix(palette.shell_inset, 0.14)
                        .with_alpha(0.91),
                ),
                ControlCraft::MoonlitGlass => (
                    palette.surface_panel.with_alpha(0.97),
                    palette
                        .surface_panel
                        .mix(palette.shell_inset, 0.18)
                        .with_alpha(0.95),
                ),
                _ => (
                    palette.surface_panel,
                    palette.surface_panel.mix(palette.shell_inset, 0.10),
                ),
            };
            scene.push(Command::Gradient {
                rect,
                radius: card_r,
                top: surf_top,
                bottom: surf_bot,
            });
            if rect.width > card_r * 2.0 + 4.0 {
                scene.push(Command::Rect {
                    rect: Rect::new(
                        rect.x + card_r,
                        rect.y + 0.5,
                        rect.width - card_r * 2.0,
                        1.0,
                    ),
                    radius: 0.0,
                    color: palette.highlight.with_alpha(if dark { 0.10 } else { 0.72 }),
                });
            }
        }

        let compact_card = rect.height < 180.0;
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

        // Subtle tinted header band + 2.5px category-colored top edge bar.
        {
            let scene = self.scene();
            let head_bg = if card.selected {
                palette
                    .surface_raised
                    .mix(category_accent, if dark { 0.08 } else { 0.05 })
            } else {
                palette
                    .shell_inset
                    .with_alpha(if dark { 0.55 } else { 0.45 })
            };
            scene.push(Command::Rect {
                rect: Rect::new(
                    header.x + 1.0,
                    header.y + 1.0,
                    (header.width - 2.0).max(0.0),
                    (header.height - 1.0).max(0.0),
                ),
                radius: (card_r - 1.0).max(2.0),
                color: head_bg,
            });
            let bar_inset = (card_r * 0.85).min(rect.width * 0.16);
            let bar_w = (rect.width - bar_inset * 2.0).max(6.0);
            scene.push(Command::Rect {
                rect: Rect::new(rect.x + bar_inset, rect.y + 1.5, bar_w, 2.5),
                radius: 1.25,
                color: accent_bar_color,
            });
            scene.push(Command::Rect {
                rect: Rect::new(
                    rect.x + 1.0,
                    header.bottom() - 1.0,
                    (rect.width - 2.0).max(0.0),
                    1.0,
                ),
                radius: 0.0,
                color: palette.border_subtle.with_alpha(0.55),
            });

            // Tactile power bypass LED switch (recessed socket + glowing emerald core).
            let led_c = power_rect.center();
            scene.push(Command::Circle {
                center: led_c,
                radius: 5.5,
                color: palette
                    .shell_inset
                    .mix(palette.shadow, if dark { 0.35 } else { 0.08 }),
            });
            scene.push(Command::Outline {
                rect: Rect::new(led_c.x - 5.5, led_c.y - 5.5, 11.0, 11.0),
                radius: 5.5,
                width: 1.0,
                color: palette.border_subtle.with_alpha(0.65),
            });
            if card.enabled {
                scene.push(Command::Shadow {
                    rect: Rect::new(led_c.x - 3.5, led_c.y - 3.5, 7.0, 7.0),
                    radius: 3.5,
                    blur: 5.0,
                    spread: 0.5,
                    offset: Point::new(0.0, 0.0),
                    color: palette
                        .accent_run
                        .with_alpha(if dark { 0.62 } else { 0.38 }),
                });
                scene.push(Command::Circle {
                    center: led_c,
                    radius: 3.5,
                    color: palette.accent_run,
                });
                scene.push(Command::Circle {
                    center: Point::new(led_c.x - 0.8, led_c.y - 0.9),
                    radius: 1.1,
                    color: palette.highlight.with_alpha(0.65),
                });
            } else {
                scene.push(Command::Circle {
                    center: led_c,
                    radius: 3.2,
                    color: palette.text_disabled.with_alpha(0.55),
                });
            }
        }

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
        tactile_pill(
            self.scene(),
            peek_pill,
            pill_r,
            false,
            if peek_hit.hovered { 0.75 } else { 0.0 },
            &theme,
        );
        self.label(
            peek_pill,
            "Peek",
            TEXT_10.medium(),
            if peek_hit.hovered {
                palette.text_primary
            } else {
                palette.text_secondary
            },
            Align::Center,
        );

        // Card outer border drawn after header fill for crisp rounded rim.
        self.scene().push(Command::Outline {
            rect,
            radius: card_r,
            width: if card.selected { 1.5 } else { 1.0 },
            color: border,
        });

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
        let mut right_edge = meta.right();
        if let Some(rev) = card.rev {
            let text = rev.badge_text();
            let w = (self.text().layout(&text, TEXT_10.mono(), None).width() + 8.0).max(44.0);
            let avail = (right_edge - meta_x).max(0.0);
            if avail >= 32.0 {
                let badge = Rect::new(right_edge - w.min(avail), meta.y, w.min(avail), meta.height);
                right_edge = (badge.x - SPACE_1).max(meta_x);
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
                    radius: pill_r,
                    color: rev_color.with_alpha(0.14),
                });
                self.scene().push(Command::Outline {
                    rect: badge,
                    radius: pill_r,
                    width: 1.0,
                    color: rev_color.with_alpha(0.65),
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
        let preset_avail = (right_edge - meta_x).max(0.0);
        if preset_avail >= 72.0 {
            let load_r = Rect::new(right_edge - 34.0, meta.y, 34.0, meta.height);
            let save_r = Rect::new(load_r.x - 37.0, meta.y, 34.0, meta.height);
            let save_hit = self.interact(card_id.child(6), save_r);
            tactile_pill(
                self.scene(),
                save_r,
                pill_r,
                false,
                if save_hit.hovered { 0.75 } else { 0.0 },
                &theme,
            );
            self.label(
                inset(save_r, 2.0, 0.0),
                "Save",
                TEXT_10.medium(),
                if save_hit.hovered {
                    palette.text_primary
                } else {
                    palette.text_secondary
                },
                Align::Center,
            );
            if save_hit.clicked {
                actions.push(DeviceRackAction::SavePreset {
                    device: card.key,
                    epoch: view.epoch,
                });
            }
            let load_hit = self.interact(card_id.child(7), load_r);
            tactile_pill(
                self.scene(),
                load_r,
                pill_r,
                false,
                if load_hit.hovered { 0.75 } else { 0.0 },
                &theme,
            );
            self.label(
                inset(load_r, 2.0, 0.0),
                "Load",
                TEXT_10.medium(),
                if load_hit.hovered {
                    palette.text_primary
                } else {
                    palette.text_secondary
                },
                Align::Center,
            );
            if load_hit.clicked {
                actions.push(DeviceRackAction::LoadPreset {
                    device: card.key,
                    epoch: view.epoch,
                });
            }
        }

        let controls_well = inset(
            controls_area,
            (SPACE_2 - 2.0).max(2.0),
            if compact_card { 1.0 } else { 3.0 },
        );
        if controls_well.width >= 20.0 && controls_well.height >= 20.0 {
            let well_r = theme.radius(7.0);
            let scene = self.scene();
            scene.push(Command::Gradient {
                rect: controls_well,
                radius: well_r,
                top: palette
                    .shell_inset
                    .mix(palette.shadow, if dark { 0.22 } else { 0.03 }),
                bottom: palette
                    .shell_inset
                    .with_alpha(if dark { 0.72 } else { 0.65 }),
            });
            scene.push(Command::Outline {
                rect: controls_well,
                radius: well_r,
                width: 1.0,
                color: palette
                    .border_subtle
                    .with_alpha(if dark { 0.42 } else { 0.52 }),
            });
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
        let cell_h = if compact_card {
            56.0
        } else if controls_body.height < KNOB_CELL_HEIGHT * 2.0 {
            (controls_body.height / 2.0)
                .floor()
                .clamp(56.0, KNOB_CELL_HEIGHT)
        } else {
            KNOB_CELL_HEIGHT
        };
        let fitted_grid = card.grid.as_ref().filter(|(cols, cells)| {
            let used_cols = cells.iter().map(|(x, _)| *x + 1).max().unwrap_or(*cols);
            cells.len() == card.controls.len()
                && used_cols > 0
                && f32::from(used_cols) * KNOB_CELL_WIDTH <= controls_body.width + 0.5
        });
        for (index, control) in card.controls.iter().enumerate() {
            let (col, row) = match fitted_grid {
                Some((_, cells)) => {
                    let (x, y) = cells[index];
                    (usize::from(x), usize::from(y))
                }
                None => (index % per_row, index / per_row),
            };
            let cell = Rect::new(
                controls_body.x + col as f32 * KNOB_CELL_WIDTH,
                controls_body.y + row as f32 * cell_h,
                KNOB_CELL_WIDTH,
                cell_h,
            );
            if cell.y > controls_body.bottom()
                || (row > 0 && cell.bottom() > controls_body.bottom() + 1.0)
            {
                continue;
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

    pub fn device_chooser(
        &mut self,
        area: Rect,
        entries: &[DeviceChooserEntry<'_>],
        state: &mut DeviceRackState,
    ) -> Option<DeviceChooserAction> {
        let rect = tidy(area);
        if rect.width <= 40.0 || rect.height <= 40.0 {
            return None;
        }
        let theme = self.theme().clone();
        let palette = theme.palette;
        let panel_w = 340.0_f32.min(rect.width - 16.0).max(160.0);
        let panel_h = (rect.height - 12.0).max(100.0);
        let panel = Rect::new(
            (rect.right() - panel_w - 8.0).max(rect.x),
            rect.y + 6.0,
            panel_w,
            panel_h,
        );
        frosted_surface(self.scene(), panel, theme.radius(12.0), &theme, false);

        let root = WidgetId::new("devices.chooser");
        let inner = inset(panel, SPACE_2, SPACE_2);
        let (hdr, rest) = split_top(inner, 24.0);
        let (close_r, title_r) = split_right(hdr, 54.0);
        self.label(
            title_r,
            "Add Device / Plugin / Preset",
            TEXT_12.medium(),
            palette.text_primary,
            Align::Start,
        );
        if self
            .action_button(root.child(1), close_r, "Close", ButtonKind::Plain, true)
            .clicked
        {
            return Some(DeviceChooserAction::Close);
        }

        let (_, rest) = split_top(rest, SPACE_1);
        let (search_r, rest) = split_top(rest, 26.0);
        let reply = self.text_field(root.child(2), search_r, &mut state.chooser_query);
        if state.chooser_query.edit.text().is_empty() && !reply.focused {
            self.label(
                inset(search_r, SPACE_2, 0.0),
                "Filter 14 templates, CLAP plugins, presets...",
                TEXT_11,
                palette.text_muted,
                Align::Start,
            );
        }
        let query = state.chooser_query.edit.text().trim().to_lowercase();
        let filtered: Vec<(usize, &DeviceChooserEntry<'_>)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                query.is_empty()
                    || e.name.to_lowercase().contains(&query)
                    || e.kind_label.to_lowercase().contains(&query)
                    || e.detail.to_lowercase().contains(&query)
            })
            .collect();

        let (_, list_r) = split_top(rest, SPACE_1);
        let row_h = 26.0_f32;
        let extent = filtered.len() as f32 * row_h;
        let wheel = self.wheel_over(list_r);
        if wheel != 0.0 {
            state.chooser_scroll.offset =
                wheel_offset(extent, list_r.height, state.chooser_scroll.offset, wheel);
        }
        state.chooser_scroll.offset = state
            .chooser_scroll
            .offset
            .clamp(0.0, (extent - list_r.height).max(0.0));

        self.push_clip(list_r);
        let mut picked = None;
        for (vis_idx, (orig_idx, entry)) in filtered.into_iter().enumerate() {
            let y = list_r.y + vis_idx as f32 * row_h - state.chooser_scroll.offset;
            if y + row_h < list_r.y || y > list_r.bottom() {
                continue;
            }
            let row_rect = Rect::new(list_r.x, y, list_r.width, row_h - 2.0);
            let hit = self.interact(root.child(100 + vis_idx as u64), row_rect);
            if hit.hovered {
                self.scene().push(Command::Rect {
                    rect: row_rect,
                    radius: RADIUS_MARK,
                    color: palette.surface_hover,
                });
            }
            let (kind_r, name_r) = split_right(inset(row_rect, SPACE_1, 0.0), 76.0);
            self.label(
                name_r,
                entry.name,
                TEXT_11,
                palette.text_primary,
                Align::Start,
            );
            self.label(
                kind_r,
                entry.kind_label,
                TEXT_10,
                palette.text_secondary,
                Align::End,
            );
            if hit.clicked {
                picked = Some(DeviceChooserAction::Pick(orig_idx));
            }
        }
        self.pop_clip();
        picked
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
            grid: None,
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
