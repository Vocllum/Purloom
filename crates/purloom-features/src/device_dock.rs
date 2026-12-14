//! Bottom Dock (`设备 | 片段 | 混音台` tabs): Horizontal Device Chain cards or Night Mixer.

#[path = "device_cards.rs"]
mod cards;

pub use cards::{
    apply_eq_band_double_click, apply_eq_band_drag, apply_eq_band_wheel, clamp_eq_freq_hz,
    clamp_eq_gain_db, clamp_eq_q, eq_display_rect, eq_freq_hz_to_x, eq_gain_db_to_y,
    eq_node_center_for_device, eq_plot_rect, eq_x_to_freq_hz, eq_y_to_gain_db,
    parallel_chain_row_rects, EqBandTarget, EqCurveInteractiveState, EqDragSession, EQ_FREQ_MAX_HZ,
    EQ_FREQ_MIN_HZ, EQ_GAIN_MAX_DB, EQ_GAIN_MIN_DB, EQ_Q_MAX, EQ_Q_MIN,
};

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, HighFreqOverlay, LineCapStyle, PathData, Point, Rect, StrokeStyle,
};
use purloom_ui_core::{
    radius, type_scale, BottomTab, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign,
    WidgetId, Workspace, ZLayer, PPQ, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_icon, draw_knob, draw_layout_edit_outline, draw_pill_button, draw_scrub_field,
    draw_segmented_control, draw_select_chip, draw_sheet, draw_waveform_columns, draw_well, Icon,
    KnobSpec, KnobStyle, PaintCtx, PillVariant, SegmentItem, WidgetState,
};

use crate::mixer::{layout_mixer, paint_mixer_with_overlay, register_mixer_hits, MixerLayout};
use crate::snapshot::{ClipKindVm, DeviceKindVm, DeviceVm, StudioViewModel};

pub const ID_TAB_DEVICES: WidgetId = WidgetId::named("dock.tab.devices");
pub const ID_TAB_CLIP: WidgetId = WidgetId::named("dock.tab.clip");
pub const ID_TAB_MIXER: WidgetId = WidgetId::named("dock.tab.mixer");
pub const ID_DEV_CARD_BASE: WidgetId = WidgetId::named("dock.dev.card");
pub const ID_DEV_BYPASS_BASE: WidgetId = WidgetId::named("dock.dev.bypass");
pub const ID_DEV_PARAM_BASE: WidgetId = WidgetId::named("dock.dev.param");
pub const ID_DEV_PRESET_BASE: WidgetId = WidgetId::named("dock.dev.preset");
pub const ID_DEV_MOD_TOGGLE_BASE: WidgetId = WidgetId::named("dock.dev.mod_toggle");
pub const ID_DEV_GRAPH_TOGGLE_BASE: WidgetId = WidgetId::named("dock.dev.graph_toggle");
pub const ID_DEV_ALL_PARAMS_BASE: WidgetId = WidgetId::named("dock.dev.all_params");
pub const ID_DEV_CHAIN_INSERT_BASE: WidgetId = WidgetId::named("dock.dev.chain_insert");
pub const ID_DEV_WRAP_CONTAINER_BASE: WidgetId = WidgetId::named("dock.dev.wrap_container");
pub const ID_CONTAINER_CELL_BASE: WidgetId = WidgetId::named("dock.container.cell");
pub const ID_CONTAINER_ADD_STAGE_BASE: WidgetId = WidgetId::named("dock.container.add_stage");
pub const ID_CONTAINER_ADD_LAYER_BASE: WidgetId = WidgetId::named("dock.container.add_layer");
pub const ID_CONTAINER_PREV_LAYERS_BASE: WidgetId = WidgetId::named("dock.container.prev_layers");
pub const ID_CONTAINER_NEXT_LAYERS_BASE: WidgetId = WidgetId::named("dock.container.next_layers");
pub const ID_CONTAINER_PREV_STAGES_BASE: WidgetId = WidgetId::named("dock.container.prev_stages");
pub const ID_CONTAINER_NEXT_STAGES_BASE: WidgetId = WidgetId::named("dock.container.next_stages");
pub const ID_CONTAINER_LAYER_GAIN_BASE: WidgetId = WidgetId::named("dock.container.layer_gain");
pub const ID_CONTAINER_LAYER_FX_BASE: WidgetId = WidgetId::named("dock.container.layer_fx");
pub const ID_DOCK_LANES_TOGGLE: WidgetId = WidgetId::named("dock.lanes_toggle");
pub const ID_DOCK_ADD_PARALLEL_LANE: WidgetId = WidgetId::named("dock.lanes.add_parallel");
pub const ID_DOCK_SCROLL_AREA: WidgetId = WidgetId::named("dock.scroll_area");
pub const ID_DOCK_SCROLLBAR: WidgetId = WidgetId::named("dock.scrollbar");
pub const ID_MOD_DOCK_TOGGLE: WidgetId = WidgetId::named("dock.mod.header_toggle");

pub const GRID_CELL_W: f32 = 108.0;
pub const DOCK_CHAIN_GAP: f32 = 18.0;
pub const DOCK_CHAIN_TRAILING_W: f32 = 24.0;
pub const DOCK_SCROLL_EDGE: f32 = 12.0;
const DOCK_SCROLLBAR_H: f32 = 5.0;
const DOCK_SCROLLBAR_MIN_THUMB: f32 = 18.0;
pub const GRID_LANE_H: f32 = 214.0;
pub const MULTI_LANE_BODY_MIN_H: f32 = 304.0;

pub fn device_grid_cols(dev: &DeviceVm) -> usize {
    if let Some(cont) = &dev.container {
        let max_stages = cont.layers.iter().map(|l| l.cells.len()).max().unwrap_or(1);
        return (3 + max_stages.saturating_sub(1)).clamp(4, 5);
    }
    let vis_count = displayed_param_ids(dev).len();
    match &dev.kind {
        DeviceKindVm::ParallelRack => 4,
        DeviceKindVm::PolySynth
        | DeviceKindVm::WavetableSynth
        | DeviceKindVm::BasicSynth
        | DeviceKindVm::FmSynth
        | DeviceKindVm::AudioRateFm
        | DeviceKindVm::ModMatrixVoice
        | DeviceKindVm::Ladder24
        | DeviceKindVm::DrumKit
        | DeviceKindVm::DrumMachine
        | DeviceKindVm::Reverb
        | DeviceKindVm::Chorus => 3,
        DeviceKindVm::PeakEq
        | DeviceKindVm::TiltEq
        | DeviceKindVm::Compressor
        | DeviceKindVm::Delay
        | DeviceKindVm::FeedbackEcho => 2,
        DeviceKindVm::Gain => 1,
        DeviceKindVm::Generic { suite_id, .. } => {
            if suite_id.contains("gain") || suite_id.contains("utility") {
                1
            } else if vis_count >= 5
                || suite_id.contains("synth")
                || suite_id.contains("voice")
                || suite_id.contains("chorus")
                || suite_id.contains("reverb")
                || suite_id.contains("drum")
            {
                3
            } else if vis_count <= 2 {
                1
            } else {
                2
            }
        }
    }
}
pub const ID_MOD_ADD_BTN_BASE: WidgetId = WidgetId::named("dock.mod.add");
pub const ID_MOD_CHIP_BASE: WidgetId = WidgetId::named("dock.mod.chip");
pub const ID_MOD_MAP_BTN_BASE: WidgetId = WidgetId::named("dock.mod.map");
pub const ID_MOD_REMOVE_BTN_BASE: WidgetId = WidgetId::named("dock.mod.remove");
pub const ID_MOD_DEPTH_BASE: WidgetId = WidgetId::named("dock.mod.depth");
pub const ID_WAVE_BASE: WidgetId = WidgetId::named("dock.wave");
pub const ID_FILTER_BASE: WidgetId = WidgetId::named("dock.filter");
pub const ID_EQ_CURVE_BASE: WidgetId = WidgetId::named("dock.eq.curve");
pub const ID_EQ_NODE_BASE: WidgetId = WidgetId::named("dock.eq.node");
pub const ID_MIX_TOGGLE_IO: WidgetId = WidgetId::named("dock.mix.io");
pub const ID_MIX_TOGGLE_SENDS: WidgetId = WidgetId::named("dock.mix.sends");
pub const ID_MIX_TOGGLE_INSERTS: WidgetId = WidgetId::named("dock.mix.inserts");
pub const ID_CLIP_DOCK_GAIN: WidgetId = WidgetId::named("dock.clip.gain");
pub const ID_CLIP_DOCK_TRANSPOSE: WidgetId = WidgetId::named("dock.clip.transpose");
pub const ID_CLIP_DOCK_PITCH_FINE: WidgetId = WidgetId::named("dock.clip.pitch_fine");
pub const ID_CLIP_DOCK_FADE_IN: WidgetId = WidgetId::named("dock.clip.fade_in");
pub const ID_CLIP_DOCK_FADE_OUT: WidgetId = WidgetId::named("dock.clip.fade_out");
pub const ID_CLIP_DOCK_LOOP: WidgetId = WidgetId::named("dock.clip.loop");
pub const ID_CLIP_DOCK_OPEN_EDIT: WidgetId = WidgetId::named("dock.clip.open_edit");
pub const ID_CLIP_DOCK_WARP_MODE: WidgetId = WidgetId::named("dock.clip.warp_mode");
pub const ID_CLIP_DOCK_STRETCH_RATIO: WidgetId = WidgetId::named("dock.clip.stretch_ratio");
pub const ID_CLIP_DOCK_WARP_RATIO_CHIP_BASE: WidgetId =
    WidgetId::named("dock.clip.warp_ratio_chip");
pub const ID_CLIP_DOCK_COMP_LANE_BASE: WidgetId = WidgetId::named("dock.clip.comp_lane");
pub const ID_CLIP_DOCK_LOOP_START: WidgetId = WidgetId::named("dock.clip.loop_start");
pub const ID_CLIP_DOCK_LOOP_LEN: WidgetId = WidgetId::named("dock.clip.loop_len");
pub const ID_CLIP_DOCK_FOLLOW_ACTION: WidgetId = WidgetId::named("dock.clip.follow_action");
pub const ID_CLIP_DOCK_ENV_LINK: WidgetId = WidgetId::named("dock.clip.env_link");
pub const ID_CLIP_DOCK_MUTE: WidgetId = WidgetId::named("dock.clip.mute");
pub const ID_CLIP_DOCK_PREVIEW_STRIP: WidgetId = WidgetId::named("dock.clip.preview_strip");

pub const MOD_STRIP_H: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModulatorSlotKind {
    Lfo,
    EnvFollower,
    Macro,
    Random,
}

impl ModulatorSlotKind {
    pub const ALL: [Self; 4] = [Self::Lfo, Self::EnvFollower, Self::Macro, Self::Random];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lfo => "LFO",
            Self::EnvFollower => "Env Follower",
            Self::Macro => "Macro",
            Self::Random => "Random",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Lfo => "LFO",
            Self::EnvFollower => "Env",
            Self::Macro => "Macro",
            Self::Random => "Rnd",
        }
    }

    pub const fn suite_kind(self) -> &'static str {
        match self {
            Self::Lfo => "purloom.lfo",
            Self::EnvFollower => "purloom.follower",
            Self::Macro => "purloom.macro",
            Self::Random => "purloom.random",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModulatorAssignmentVm {
    pub device_id: u64,
    pub param_id: u64,
    pub param_key: String,
    pub param_label: String,
    pub depth: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModulatorSlotVm {
    pub slot_id: u64,
    pub source_device_id: u64,
    pub kind: ModulatorSlotKind,
    pub name: String,
    pub phase: f32,
    pub live_value: f32,
    pub targets: Vec<ModulatorAssignmentVm>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModulatorDockState {
    pub container_pages: std::collections::BTreeMap<(u64, Option<usize>), usize>,
    pub expanded_devices: Vec<u64>,
    pub slots: Vec<ModulatorSlotVm>,
    /// Active `(source_device_id, slot_id)` when in Modulate-Map mode.
    pub mapping_slot: Option<(u64, u64)>,
    pub selected_slot: Option<(u64, u64)>,
    pub next_slot_id: u64,
}

impl ModulatorDockState {
    pub fn is_expanded(&self, device_id: u64) -> bool {
        self.expanded_devices.contains(&device_id)
    }

    pub fn toggle_expand(&mut self, device_id: u64) {
        if let Some(pos) = self.expanded_devices.iter().position(|&id| id == device_id) {
            self.expanded_devices.remove(pos);
            if self.mapping_slot.is_some_and(|(did, _)| did == device_id) {
                self.mapping_slot = None;
            }
        } else {
            self.expanded_devices.push(device_id);
        }
    }

    pub fn ensure_expanded(&mut self, device_id: u64) {
        if !self.expanded_devices.contains(&device_id) {
            self.expanded_devices.push(device_id);
        }
    }

    pub fn slots_for_device(&self, device_id: u64) -> impl Iterator<Item = &ModulatorSlotVm> {
        self.slots
            .iter()
            .filter(move |s| s.source_device_id == device_id)
    }

    pub fn active_mapping_slot(&self) -> Option<&ModulatorSlotVm> {
        let (did, sid) = self.mapping_slot?;
        self.slots
            .iter()
            .find(|s| s.source_device_id == did && s.slot_id == sid)
    }

    pub fn add_slot(&mut self, device_id: u64, kind: ModulatorSlotKind) -> u64 {
        self.next_slot_id = self.next_slot_id.max(100) + 1;
        let slot_id = self.next_slot_id;
        let same_count = self
            .slots
            .iter()
            .filter(|s| s.source_device_id == device_id && s.kind == kind)
            .count();
        let name = if same_count == 0 {
            kind.short_label().to_owned()
        } else {
            format!("{} {}", kind.short_label(), same_count + 1)
        };
        self.slots.push(ModulatorSlotVm {
            slot_id,
            source_device_id: device_id,
            kind,
            name,
            phase: 0.25,
            live_value: 0.5,
            targets: Vec::new(),
        });
        self.ensure_expanded(device_id);
        self.selected_slot = Some((device_id, slot_id));
        slot_id
    }

    pub fn remove_slot(&mut self, slot_id: u64) -> Vec<ModulatorAssignmentVm> {
        let Some(pos) = self.slots.iter().position(|s| s.slot_id == slot_id) else {
            return Vec::new();
        };
        let removed = self.slots.remove(pos);
        if self.mapping_slot.is_some_and(|(_, sid)| sid == slot_id) {
            self.mapping_slot = None;
        }
        if self.selected_slot.is_some_and(|(_, sid)| sid == slot_id) {
            self.selected_slot = None;
        }
        removed.targets
    }

    pub fn toggle_mapping(&mut self, device_id: u64, slot_id: u64) -> bool {
        if self.mapping_slot == Some((device_id, slot_id)) {
            self.mapping_slot = None;
            false
        } else {
            self.mapping_slot = Some((device_id, slot_id));
            self.selected_slot = Some((device_id, slot_id));
            self.ensure_expanded(device_id);
            true
        }
    }

    pub fn assign_target(
        &mut self,
        slot_id: u64,
        device_id: u64,
        param_id: u64,
        param_key: String,
        param_label: String,
        depth: f32,
    ) {
        let Some(slot) = self.slots.iter_mut().find(|s| s.slot_id == slot_id) else {
            return;
        };
        let clamped = depth.clamp(-1.0, 1.0);
        if let Some(existing) = slot
            .targets
            .iter_mut()
            .find(|t| t.device_id == device_id && t.param_id == param_id)
        {
            existing.depth = clamped;
        } else {
            slot.targets.push(ModulatorAssignmentVm {
                device_id,
                param_id,
                param_key,
                param_label,
                depth: clamped,
            });
        }
    }

    pub fn sync_from_vm(&mut self, vm: &StudioViewModel) {
        self.container_pages.retain(|&(owner, layer), _| {
            vm.devices
                .iter()
                .find(|d| d.id == owner)
                .and_then(|d| d.container.as_ref())
                .is_some_and(|c| layer.is_none_or(|i| i < c.layers.len()))
        });
        for dev in &vm.devices {
            for p in &dev.params {
                if let Some(depth) = p.mod_range {
                    let already_mapped = self.slots.iter().any(|s| {
                        s.targets
                            .iter()
                            .any(|t| t.device_id == dev.id && t.param_id == p.id)
                    });
                    if !already_mapped {
                        self.next_slot_id = self.next_slot_id.max(100) + 1;
                        let sid = self.next_slot_id;
                        self.slots.push(ModulatorSlotVm {
                            slot_id: sid,
                            source_device_id: dev.id,
                            kind: ModulatorSlotKind::Lfo,
                            name: "LFO".to_owned(),
                            phase: 0.35,
                            live_value: (0.5 + depth).clamp(0.0, 1.0),
                            targets: vec![ModulatorAssignmentVm {
                                device_id: dev.id,
                                param_id: p.id,
                                param_key: p.key.clone(),
                                param_label: p.label.clone(),
                                depth,
                            }],
                        });
                    }
                }
            }
        }
    }

    pub fn device_has_mod_activity(&self, dev: &DeviceVm) -> bool {
        self.slots.iter().any(|s| s.source_device_id == dev.id)
            || dev.params.iter().any(|p| p.mod_range.is_some())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipFollowAction {
    #[default]
    None,
    Next,
    Prev,
    First,
    Last,
    Any,
    PlayAgain,
    Stop,
}

impl ClipFollowAction {
    pub const fn cycle(self) -> Self {
        match self {
            Self::None => Self::Next,
            Self::Next => Self::Prev,
            Self::Prev => Self::First,
            Self::First => Self::Last,
            Self::Last => Self::Any,
            Self::Any => Self::PlayAgain,
            Self::PlayAgain => Self::Stop,
            Self::Stop => Self::None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "后续: 无",
            Self::Next => "后续: 下一",
            Self::Prev => "后续: 上一",
            Self::First => "后续: 首个",
            Self::Last => "后续: 末个",
            Self::Any => "后续: 随机",
            Self::PlayAgain => "后续: 重播",
            Self::Stop => "后续: 停止",
        }
    }
}

pub const CLIP_WARP_MODES: &[&str] = &["关闭", "Repitch", "Stretch", "Beats", "Tones", "Texture"];

#[derive(Clone, Debug, PartialEq)]
pub struct ClipEditorExtras {
    pub fine_pitch_cents: i32,
    pub warp_mode: String,
    pub stretch_ratio: f32,
    pub loop_start_bars: f32,
    pub follow_action: ClipFollowAction,
    pub follow_bars: f32,
    pub envelope_linked: bool,
}

impl Default for ClipEditorExtras {
    fn default() -> Self {
        Self {
            fine_pitch_cents: 0,
            warp_mode: "Stretch".to_owned(),
            stretch_ratio: 1.0,
            loop_start_bars: 0.0,
            follow_action: ClipFollowAction::None,
            follow_bars: 4.0,
            envelope_linked: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipDockState {
    pub per_clip: Vec<(u64, ClipEditorExtras)>,
}

impl ClipDockState {
    pub fn sync_from_vm(&mut self, vm: &StudioViewModel) {
        for c in &vm.clips {
            if !self.per_clip.iter().any(|(id, _)| *id == c.id) {
                let mut ex = ClipEditorExtras::default();
                if !c.stretch_mode.trim().is_empty() {
                    ex.warp_mode = c.stretch_mode.clone();
                } else if c.kind == ClipKindVm::Midi {
                    ex.warp_mode = "关闭".to_owned();
                }
                ex.follow_bars = c.loop_bars.max(1.0);
                self.per_clip.push((c.id, ex));
            }
        }
    }

    pub fn extras(&self, clip_id: u64) -> ClipEditorExtras {
        self.per_clip
            .iter()
            .find(|(id, _)| *id == clip_id)
            .map(|(_, e)| e.clone())
            .unwrap_or_default()
    }

    pub fn extras_mut(&mut self, clip_id: u64) -> &mut ClipEditorExtras {
        if let Some(pos) = self.per_clip.iter().position(|(id, _)| *id == clip_id) {
            &mut self.per_clip[pos].1
        } else {
            self.per_clip.push((clip_id, ClipEditorExtras::default()));
            let last = self.per_clip.len() - 1;
            &mut self.per_clip[last].1
        }
    }
}

#[derive(Clone, Debug)]
pub struct ModStripSlotLayout {
    pub slot_id: u64,
    pub chip_rect: Rect,
    pub map_btn: Rect,
    pub remove_btn: Rect,
    pub depth_rect: Rect,
}

#[derive(Clone, Debug)]
pub struct ModStripLayout {
    pub device_id: u64,
    pub rect: Rect,
    pub add_btn: Rect,
    pub slots: Vec<ModStripSlotLayout>,
}

#[derive(Clone, Debug)]
pub struct ContainerCellLayout {
    pub node_id: u64,
    pub rect: Rect,
    pub layer_index: usize,
    pub stage_index: usize,
}

#[derive(Clone, Debug)]
pub struct ContainerLayerRowLayout {
    pub layer_index: usize,
    pub row_rect: Rect,
    pub badge_rect: Rect,
    pub effect_menu: Option<(WidgetId, u64)>,
    pub empty_slot_rect: Option<Rect>,
    pub add_stage_btn: Rect,
    pub gain_knob: Option<(u64, Rect)>,
}

#[derive(Clone, Debug)]
pub struct ContainerPager {
    pub layer: Option<usize>,
    pub last_start: usize,
    pub buttons: [(WidgetId, Rect, Icon, Option<usize>); 2],
    pub label_rect: Rect,
    pub label: String,
}

fn container_page(
    owner: u64,
    layer: Option<usize>,
    count: usize,
    capacity: usize,
    area: &mut Rect,
    state: &ModulatorDockState,
    pagers: &mut Vec<ContainerPager>,
) -> std::ops::Range<usize> {
    if count <= capacity {
        return 0..count;
    }
    let last = count - capacity;
    let first = state
        .container_pages
        .get(&(owner, layer))
        .copied()
        .unwrap_or(0)
        .min(last);
    let (prev, next, back, forward) = if let Some(li) = layer {
        let key = (owner << 8) | li as u64;
        (
            ID_CONTAINER_PREV_STAGES_BASE.child(key),
            ID_CONTAINER_NEXT_STAGES_BASE.child(key),
            Icon::ChevronLeft,
            Icon::Expand,
        )
    } else {
        (
            ID_CONTAINER_PREV_LAYERS_BASE.child(owner),
            ID_CONTAINER_NEXT_LAYERS_BASE.child(owner),
            Icon::ChevronUp,
            Icon::Collapse,
        )
    };
    let y = area.center().y - 11.0;
    let pager_width = if layer.is_some() && area.width < MIN_STAGE_W + CONTAINER_PAGER_W + 4.0 {
        COMPACT_PAGER_W
    } else {
        CONTAINER_PAGER_W
    };
    let x = area.right() - pager_width;
    let end = first + capacity;
    pagers.push(ContainerPager {
        layer,
        last_start: last,
        buttons: [
            (
                prev,
                Rect::new(x, y, 22.0, 22.0),
                back,
                (first > 0).then_some(first.saturating_sub(capacity)),
            ),
            (
                next,
                Rect::new(area.right() - 22.0, y, 22.0, 22.0),
                forward,
                (first < last).then_some(end.min(last)),
            ),
        ],
        label_rect: Rect::new(x + 22.0, y, pager_width - COMPACT_PAGER_W, 22.0),
        label: if capacity == 1 {
            format!("{end} / {count}")
        } else {
            format!("{}–{} / {count}", first + 1, end)
        },
    });
    area.width -= pager_width + 4.0;
    first..end
}

const MIN_STAGE_W: f32 = 60.0;
const COMPACT_PAGER_W: f32 = 44.0;
const CONTAINER_PAGER_W: f32 = 100.0;

#[derive(Clone, Debug)]
pub struct ContainerMatrixLayout {
    pub pagers: Vec<ContainerPager>,
    pub well_rect: Rect,
    pub rows: Vec<ContainerLayerRowLayout>,
    pub cells: Vec<ContainerCellLayout>,
    pub add_stage_btns: Vec<(usize, Rect)>,
    pub add_layer_btn: Rect,
    pub voice_target: Option<crate::snapshot::InstrumentVoiceTarget>,
}

#[derive(Clone, Debug)]
pub struct DeviceCardLayout {
    pub device_id: u64,
    pub rect: Rect,
    pub bypass_dot: Rect,
    pub preset_rect: Rect,
    pub all_params_rect: Rect,
    pub mod_toggle_rect: Rect,
    pub wrap_container_rect: Rect,
    pub graph_toggle_rect: Rect,
    pub mod_strip: Option<ModStripLayout>,
    pub viewport_rect: Option<Rect>,
    pub container_matrix: Option<ContainerMatrixLayout>,
    pub knob_rects: Vec<(u64, Rect)>,
    pub mode_rects: Vec<(u8, Rect)>,
    pub eq_curve_rect: Option<Rect>,
    pub eq_node_rects: Vec<(usize, Rect)>,
    pub is_poly_synth: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ClipDockLayout {
    pub clip_id: u64,
    pub header_rect: Rect,
    pub mute_btn: Rect,
    pub gain_knob: Rect,
    pub transpose_knob: Rect,
    pub pitch_fine_knob: Rect,
    pub fade_in_knob: Rect,
    pub fade_out_knob: Rect,
    pub warp_mode_btn: Rect,
    pub stretch_ratio_field: Rect,
    pub warp_ratio_chips: [(f32, Rect); 3],
    pub comp_lane_chips: Vec<(u64, Rect)>,
    pub loop_start_field: Rect,
    pub loop_len_field: Rect,
    pub follow_action_btn: Rect,
    pub env_link_btn: Rect,
    pub preview_rect: Rect,
    pub docked_piano_roll: Option<crate::piano_roll::PianoRollLayout>,
    pub loop_btn: Rect,
    pub open_edit_btn: Rect,
}

/// Shared column geometry for `ParallelRack` (`(macro_x, macro_w, chains_x, chains_w)`).
/// Guarantees `macro_x + macro_w + 6.0 <= chains_x` and `chains_x + chains_w <= card_r.right() - 8.0`
/// (when `card_r.width >= 22.0`), with zero overflow across widths.
pub fn parallel_columns(card_r: Rect) -> (f32, f32, f32, f32) {
    let pad = 8.0_f32.min((card_r.width * 0.25).max(0.0));
    let macro_x = card_r.x + pad;
    let inner_w = (card_r.width - pad * 2.0).max(0.0);
    let col_gap = 6.0;
    if inner_w <= col_gap {
        let chains_x = (macro_x + inner_w).min(card_r.right());
        return (macro_x, inner_w, chains_x, 0.0);
    }
    let avail = inner_w - col_gap;
    let macro_w = if avail >= 168.0 {
        let max_macro_w = (avail - 96.0).max(72.0);
        (card_r.width * 0.30).clamp(72.0, max_macro_w)
    } else if inner_w >= 100.0 {
        (card_r.width * 0.34).clamp(32.0_f32.min(avail * 0.45), avail * 0.45)
    } else {
        avail * 0.42
    };
    let chains_x = macro_x + macro_w + col_gap;
    let chains_w = (avail - macro_w).max(0.0);
    (macro_x, macro_w, chains_x, chains_w)
}

#[derive(Clone, Debug, Default)]
pub struct DockLayout {
    pub header: Rect,
    pub tab_bar: Rect,
    pub tab_rects: [Rect; 3],
    pub lanes_toggle_btn: Rect,
    pub mod_header_btn: Rect,
    pub collapsed_add_btn: Rect,
    pub body: Rect,
    pub parallel_lane: Option<Rect>,
    pub parallel_add_btn: Rect,
    pub cards: Vec<DeviceCardLayout>,
    pub chain_insert_slots: Vec<(usize, Rect)>,
    pub modular_graph: Option<crate::modular_graph::ModularGraphLayout>,
    pub mixer: Option<MixerLayout>,
    pub mixer_toggles: [Rect; 3],
    pub clip_editor: Option<ClipDockLayout>,
    pub scroll_x: f32,
    pub max_scroll_x: f32,
    pub content_w: f32,
    pub scrollbar: Option<DockScrollbar>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DockScrollbar {
    pub track: Rect,
    pub thumb: Rect,
    pub hit: Rect,
}

fn container_gain_rect(card: &DeviceCardLayout, id: WidgetId) -> Option<Rect> {
    card.container_matrix
        .as_ref()?
        .rows
        .iter()
        .filter_map(|r| r.gain_knob)
        .find(|(gid, _)| id == ID_CONTAINER_LAYER_GAIN_BASE.child((card.device_id << 24) ^ gid))
        .map(|(_, rect)| rect)
}

pub fn dock_owns_wheel(layout: &DockLayout, id: WidgetId) -> bool {
    id == ID_DOCK_SCROLL_AREA
        || id == ID_DOCK_SCROLLBAR
        || layout.cards.iter().any(|card| {
            card.knob_rects
                .iter()
                .any(|&(pid, _)| id == ID_DEV_PARAM_BASE.child(pid))
                || container_gain_rect(card, id).is_some()
                || id == ID_EQ_CURVE_BASE.child(card.device_id)
                || card.eq_node_rects.iter().any(|&(band, _)| {
                    id == ID_EQ_NODE_BASE.child(card.device_id * 16 + band as u64)
                })
                || card.mod_strip.as_ref().is_some_and(|strip| {
                    strip.slots.iter().any(|slot| {
                        id == ID_MOD_CHIP_BASE.child(slot.slot_id)
                            || id == ID_MOD_DEPTH_BASE.child(slot.slot_id)
                    })
                })
        })
}

pub(crate) fn dock_tab(id: WidgetId) -> Option<BottomTab> {
    match id {
        ID_TAB_DEVICES => Some(BottomTab::Devices),
        ID_TAB_CLIP => Some(BottomTab::Clip),
        ID_TAB_MIXER => Some(BottomTab::Mixer),
        _ => None,
    }
}

pub fn dock_focus_target(layout: &DockLayout, id: WidgetId) -> Option<(Rect, Rect)> {
    layout.cards.iter().find_map(|card| {
        let control = card
            .knob_rects
            .iter()
            .find(|&&(pid, _)| id == ID_DEV_PARAM_BASE.child(pid))
            .map(|&(_, rect)| rect)
            .or_else(|| container_gain_rect(card, id))
            .or_else(|| {
                let matrix = card.container_matrix.as_ref()?;
                if matrix.voice_target.is_some()
                    && id == ID_CONTAINER_ADD_LAYER_BASE.child(card.device_id)
                {
                    return Some(matrix.add_layer_btn);
                }
                matrix
                    .cells
                    .iter()
                    .find(|c| {
                        id == ID_CONTAINER_CELL_BASE.child((card.device_id << 24) ^ c.node_id)
                    })
                    .map(|c| c.rect)
                    .or_else(|| {
                        matrix
                            .rows
                            .iter()
                            .find(|r| r.effect_menu.is_some_and(|(badge, _)| badge == id))
                            .map(|r| r.badge_rect)
                    })
            })
            .or_else(|| {
                card.container_matrix
                    .as_ref()?
                    .pagers
                    .iter()
                    .flat_map(|page| &page.buttons)
                    .find(|(button, _, _, target)| *button == id && target.is_some())
                    .map(|&(_, rect, _, _)| rect)
            })
            .or_else(|| {
                card.eq_curve_rect
                    .filter(|_| id == ID_EQ_CURVE_BASE.child(card.device_id))
            })
            .or_else(|| {
                card.eq_node_rects
                    .iter()
                    .find(|&&(band, _)| {
                        id == ID_EQ_NODE_BASE.child(card.device_id * 16 + band as u64)
                    })
                    .map(|&(_, rect)| rect)
            })?;
        Some((card.rect, control))
    })
}

pub fn dock_scroll_to_reveal(layout: &DockLayout, rect: Rect) -> Option<f32> {
    let body = layout.body;
    if rect.x >= body.x && rect.right() <= body.right() {
        return None;
    }
    let right_margin = if layout
        .cards
        .last()
        .is_some_and(|card| card.rect.right() == rect.right())
    {
        DOCK_CHAIN_TRAILING_W
    } else {
        DOCK_SCROLL_EDGE
    };
    let wanted = if rect.width + 2.0 * DOCK_SCROLL_EDGE > body.width {
        rect.x - body.x
    } else if rect.x < body.x {
        rect.x - (body.x + DOCK_SCROLL_EDGE)
    } else {
        rect.right() + right_margin - body.right()
    };
    Some((layout.scroll_x + wanted).clamp(0.0, layout.max_scroll_x))
}

fn add_focusable(hits: &mut HitStack, region: HitRegion, body: Rect, anchors: &mut usize) {
    if region.rect.intersect(body).is_empty() {
        let rows = body.height.max(1.0) as usize;
        let dx = (*anchors / rows) as f32;
        let dy = (*anchors % rows) as f32;
        *anchors += 1;
        let x = if region.rect.x < body.x {
            body.x + dx
        } else {
            body.right() - 1.0 - dx
        };
        hits.add(
            HitRegion::new(region.id, Rect::new(x, body.y + dy, 1.0, 1.0), Sense::FOCUS)
                .layer(region.layer),
        );
    } else {
        hits.add(region);
    }
}

pub(crate) fn displayed_param_ids(dev: &DeviceVm) -> Vec<u64> {
    if !dev.show_all_params {
        if let Some(surface) = &dev.surface {
            let ids: Vec<u64> = surface
                .controls
                .iter()
                .filter_map(|ctrl| {
                    ctrl.target_param_id.or_else(|| {
                        ctrl.target_param_key.as_ref().and_then(|key| {
                            dev.params
                                .iter()
                                .find(|p| &p.key == key)
                                .or_else(|| {
                                    dev.params
                                        .iter()
                                        .find(|p| p.key.rsplit('.').next() == Some(key.as_str()))
                                })
                                .map(|p| p.id)
                        })
                    })
                })
                .collect();
            if !ids.is_empty() {
                return ids;
            }
        }
    }
    dev.params.iter().map(|p| p.id).collect()
}

pub(crate) fn has_hidden_surface_params(dev: &DeviceVm) -> bool {
    let Some(surface) = &dev.surface else {
        return false;
    };
    let curated_count = surface
        .controls
        .iter()
        .filter(|c| c.target_param_id.is_some() || c.target_param_key.is_some())
        .count();
    curated_count > 0 && dev.params.len() > curated_count
}

pub(crate) fn card_header_right_bound(card: &DeviceCardLayout) -> f32 {
    [
        card.preset_rect,
        card.all_params_rect,
        card.graph_toggle_rect,
        card.wrap_container_rect,
        card.mod_toggle_rect,
    ]
    .iter()
    .filter(|r| r.width > 0.0)
    .map(|r| r.x)
    .fold(card.rect.right(), f32::min)
}

fn layout_clip_dock(body: Rect, vm: &StudioViewModel) -> Option<ClipDockLayout> {
    let clip = vm.clip_edit_target()?;
    let pad = 8.0;
    let header_rect = Rect::new(
        body.x + pad,
        body.y + 4.0,
        (body.width - pad * 2.0).max(0.0),
        28.0,
    );
    let btn_y = header_rect.y + 3.0;
    let open_edit_w = 88.0_f32.min((header_rect.width * 0.25).max(48.0));
    let open_edit_btn = Rect::new(
        (header_rect.right() - open_edit_w).max(header_rect.x),
        btn_y,
        open_edit_w,
        22.0,
    );
    let content = Rect::new(
        body.x + pad,
        header_rect.bottom() + 4.0,
        (body.width - pad * 2.0).max(0.0),
        (body.bottom() - header_rect.bottom() - 8.0).max(0.0),
    );
    if clip.kind == ClipKindVm::Midi {
        let summary_w = (content.width * 0.36)
            .clamp(240.0, 360.0)
            .min((content.width - 270.0).max(76.0));
        let transpose_knob = Rect::new(
            content.x,
            content.y,
            content.width.min(76.0),
            content.height.min(78.0),
        );
        let preview_rect = Rect::new(
            content.x + summary_w + 10.0,
            content.y,
            (content.width - summary_w - 10.0).max(0.0),
            content.height,
        );
        let docked_piano_roll = (preview_rect.width >= 260.0 && preview_rect.height >= 84.0)
            .then(|| crate::piano_roll::layout_piano_roll(preview_rect, vm));
        return Some(ClipDockLayout {
            clip_id: clip.id,
            header_rect,
            open_edit_btn,
            transpose_knob,
            preview_rect,
            docked_piano_roll,
            ..ClipDockLayout::default()
        });
    }
    let loop_w = 64.0_f32.min((open_edit_btn.x - header_rect.x - 6.0).max(0.0));
    let loop_btn = if loop_w >= 28.0 {
        Rect::new(open_edit_btn.x - 6.0 - loop_w, btn_y, loop_w, 22.0)
    } else {
        Rect::ZERO
    };
    let mute_x_end = if loop_btn.width > 0.0 {
        loop_btn.x - 6.0
    } else {
        open_edit_btn.x - 6.0
    };
    let mute_w = 44.0_f32.min((mute_x_end - header_rect.x - 120.0).max(0.0));
    let mute_btn = if mute_w >= 28.0 {
        Rect::new(mute_x_end - mute_w, btn_y, mute_w, 22.0)
    } else {
        Rect::ZERO
    };

    let (left_w, preview_rect) = if content.width >= 440.0 {
        let lw = (content.width * 0.48).clamp(260.0, 440.0);
        let gap = 10.0;
        let pr = Rect::new(
            content.x + lw + gap,
            content.y,
            (content.width - lw - gap).max(0.0),
            content.height,
        );
        (lw, pr)
    } else {
        (content.width, Rect::ZERO)
    };

    let knob_gap = 6.0;
    let kw = ((left_w - knob_gap * 4.0).max(20.0) / 5.0).clamp(32.0, 76.0);
    let two_rows = content.height >= 124.0;
    let kh = if two_rows {
        (content.height - 62.0).clamp(44.0, 78.0)
    } else {
        (content.height - 28.0).clamp(34.0, 66.0)
    };
    let ky = content.y + 2.0;

    let gain_knob = Rect::new(content.x, ky, kw, kh);
    let transpose_knob = Rect::new(content.x + (kw + knob_gap), ky, kw, kh);
    let pitch_fine_knob = Rect::new(content.x + (kw + knob_gap) * 2.0, ky, kw, kh);
    let fade_in_knob = Rect::new(content.x + (kw + knob_gap) * 3.0, ky, kw, kh);
    let fade_out_knob = Rect::new(content.x + (kw + knob_gap) * 4.0, ky, kw, kh);

    let row1_y = ky + kh + 6.0;
    let row_h = 22.0;
    let col3_gap = 6.0;
    let col3_w = ((left_w - col3_gap * 2.0).max(0.0) / 3.0).max(0.0);
    let (warp_mode_btn, stretch_ratio_field, env_link_btn) =
        if row1_y + row_h <= content.bottom() + 0.01 && col3_w >= 24.0 {
            (
                Rect::new(content.x, row1_y, col3_w, row_h),
                Rect::new(content.x + col3_w + col3_gap, row1_y, col3_w, row_h),
                Rect::new(content.x + (col3_w + col3_gap) * 2.0, row1_y, col3_w, row_h),
            )
        } else {
            (Rect::ZERO, Rect::ZERO, Rect::ZERO)
        };

    let row2_y = row1_y + row_h + 5.0;
    let (loop_start_field, loop_len_field, follow_action_btn) =
        if two_rows && row2_y + row_h <= content.bottom() + 0.01 && col3_w >= 24.0 {
            (
                Rect::new(content.x, row2_y, col3_w, row_h),
                Rect::new(content.x + col3_w + col3_gap, row2_y, col3_w, row_h),
                Rect::new(content.x + (col3_w + col3_gap) * 2.0, row2_y, col3_w, row_h),
            )
        } else {
            (Rect::ZERO, Rect::ZERO, Rect::ZERO)
        };

    let row3_y = row2_y + row_h + 5.0;
    let mut warp_ratio_chips = [
        (0.5_f32, Rect::ZERO),
        (1.0_f32, Rect::ZERO),
        (2.0_f32, Rect::ZERO),
    ];
    let mut comp_lane_chips = Vec::new();
    if row3_y + 20.0 <= content.bottom() + 0.01 && left_w >= 180.0 {
        let chip_w = 42.0;
        for (i, ratio) in [0.5_f32, 1.0, 2.0].into_iter().enumerate() {
            warp_ratio_chips[i] = (
                ratio,
                Rect::new(content.x + i as f32 * (chip_w + 4.0), row3_y, chip_w, 20.0),
            );
        }
        let mut cx = content.x + 3.0 * (chip_w + 4.0) + 6.0;
        for take in vm.comp_takes.iter().take(4) {
            let tw = 48.0;
            if cx + tw <= content.x + left_w {
                comp_lane_chips.push((take.id, Rect::new(cx, row3_y, tw, 20.0)));
                cx += tw + 4.0;
            }
        }
    }

    Some(ClipDockLayout {
        clip_id: clip.id,
        header_rect,
        mute_btn,
        gain_knob,
        transpose_knob,
        pitch_fine_knob,
        fade_in_knob,
        fade_out_knob,
        warp_mode_btn,
        stretch_ratio_field,
        warp_ratio_chips,
        comp_lane_chips,
        loop_start_field,
        loop_len_field,
        follow_action_btn,
        env_link_btn,
        preview_rect,
        docked_piano_roll: None,
        loop_btn,
        open_edit_btn,
    })
}

fn layout_mod_strip(
    device_id: u64,
    strip_rect: Rect,
    mod_state: &ModulatorDockState,
) -> ModStripLayout {
    let add_btn = Rect::new(strip_rect.x + 4.0, strip_rect.y + 4.0, 18.0, 18.0);
    let mut slots = Vec::new();
    let mut cx = add_btn.right() + 5.0;
    let avail_right = strip_rect.right() - 4.0;
    for slot in mod_state.slots_for_device(device_id) {
        let rem = avail_right - cx;
        if rem < 44.0 {
            break;
        }
        let has_targets = !slot.targets.is_empty();
        let ideal_w: f32 = if has_targets { 86.0 } else { 64.0 };
        let cw = ideal_w.min(rem);
        let chip_rect = Rect::new(cx, strip_rect.y + 3.0, cw, 20.0);
        let remove_btn = Rect::new(chip_rect.right() - 15.0, chip_rect.y + 3.0, 13.0, 14.0);
        let map_btn = Rect::new(remove_btn.x - 17.0, chip_rect.y + 2.0, 15.0, 16.0);
        let depth_rect = if has_targets && cw >= 74.0 {
            Rect::new(map_btn.x - 28.0, chip_rect.y + 2.0, 26.0, 16.0)
        } else {
            Rect::ZERO
        };
        slots.push(ModStripSlotLayout {
            slot_id: slot.slot_id,
            chip_rect,
            map_btn,
            remove_btn,
            depth_rect,
        });
        cx = chip_rect.right() + 4.0;
    }
    ModStripLayout {
        device_id,
        rect: strip_rect,
        add_btn,
        slots,
    }
}

pub fn layout_dock(rect: Rect, vm: &StudioViewModel, ws: &Workspace) -> DockLayout {
    layout_dock_with_state(rect, vm, ws, &ModulatorDockState::default())
}

pub fn layout_dock_with_state(
    rect: Rect,
    vm: &StudioViewModel,
    ws: &Workspace,
    mod_state: &ModulatorDockState,
) -> DockLayout {
    if rect.height <= 36.0 {
        let btn_w = 88.0_f32.min((rect.width * 0.25).max(60.0));
        let collapsed_add_btn = if ws.bottom_tab == BottomTab::Devices && rect.width >= 120.0 {
            Rect::new(
                rect.right() - btn_w - 10.0,
                rect.center().y - 10.0,
                btn_w,
                20.0,
            )
        } else {
            Rect::ZERO
        };
        return DockLayout {
            header: rect,
            collapsed_add_btn,
            ..DockLayout::default()
        };
    }

    let header = Rect::new(rect.x, rect.y, rect.width, 34.0);
    let tab_bar = Rect::new(header.x + 10.0, header.y + 5.0, 156.0, 24.0);
    let tw = (tab_bar.width - 4.0) / 3.0;
    let tab_rects = [
        Rect::new(tab_bar.x + 2.0, tab_bar.y + 2.0, tw, 20.0),
        Rect::new(tab_bar.x + 2.0 + tw, tab_bar.y + 2.0, tw, 20.0),
        Rect::new(tab_bar.x + 2.0 + tw * 2.0, tab_bar.y + 2.0, tw, 20.0),
    ];
    let body = Rect::new(
        rect.x + 8.0,
        header.bottom() + 4.0,
        (rect.width - 16.0).max(0.0),
        (rect.height - header.height - 12.0).max(0.0),
    );

    if ws.bottom_tab == BottomTab::Mixer {
        let mut tx = header.right() - 12.0;
        let hy = header.y + 6.0;
        let mut mixer_toggles = [Rect::ZERO; 3];
        for (idx, w) in [76.0_f32, 46.0, 46.0].into_iter().enumerate() {
            tx -= w + 4.0;
            mixer_toggles[idx] = Rect::new(tx, hy, w, 22.0);
        }
        return DockLayout {
            header,
            tab_bar,
            tab_rects,
            body,
            mixer: Some(layout_mixer(body, vm)),
            mixer_toggles,
            ..DockLayout::default()
        };
    }

    if ws.bottom_tab == BottomTab::Clip {
        return DockLayout {
            header,
            tab_bar,
            tab_rects,
            body,
            clip_editor: layout_clip_dock(body, vm),
            ..DockLayout::default()
        };
    }

    if let Some(open_graph_id) = vm.open_device_graph_id {
        if let Some(graph) = vm.device_graph(open_graph_id) {
            return DockLayout {
                header,
                tab_bar,
                tab_rects,
                body,
                modular_graph: Some(crate::modular_graph::layout_modular_graph(body, graph)),
                ..DockLayout::default()
            };
        }
    }

    let mod_header_btn = if header.width >= 380.0 && !vm.devices.is_empty() {
        Rect::new(header.right() - 102.0, header.y + 6.0, 92.0, 22.0)
    } else {
        Rect::ZERO
    };
    let lanes_toggle_btn = if header.width >= 500.0 {
        let right_x = if !mod_header_btn.is_empty() {
            mod_header_btn.x - 6.0
        } else {
            header.right() - 10.0
        };
        Rect::new(right_x - 86.0, header.y + 6.0, 86.0, 22.0)
    } else if header.width >= 260.0 {
        let right_x = if !mod_header_btn.is_empty() {
            mod_header_btn.x - 6.0
        } else {
            header.right() - 10.0
        };
        if right_x - 28.0 >= tab_bar.right() + 8.0 {
            Rect::new(right_x - 28.0, header.y + 6.0, 28.0, 22.0)
        } else {
            Rect::ZERO
        }
    } else {
        Rect::ZERO
    };

    let multi_lane = body.height >= MULTI_LANE_BODY_MIN_H;
    let lane1_h = body.height.min(GRID_LANE_H);
    let lane1_cy = body.y + lane1_h * 0.5;

    let show_chain_slots = body.width >= 120.0 && lane1_h >= 40.0;
    let between_step = if show_chain_slots {
        DOCK_CHAIN_GAP
    } else {
        8.0
    };
    let trailing_reserve = if show_chain_slots && !vm.devices.is_empty() {
        DOCK_CHAIN_TRAILING_W
    } else {
        0.0
    };
    let between_count = vm.devices.len().saturating_sub(1);
    let raw_cols: Vec<usize> = vm.devices.iter().map(device_grid_cols).collect();
    let total_cols: usize = raw_cols.iter().sum();
    let content_w =
        total_cols as f32 * GRID_CELL_W + between_step * between_count as f32 + trailing_reserve;
    let max_scroll_x = (content_w - body.width).max(0.0);
    let scroll_x = if vm.dock_scroll_x.is_finite() {
        vm.dock_scroll_x.clamp(0.0, max_scroll_x)
    } else {
        0.0
    };

    let mut x = body.x - scroll_x;
    let mut cards_out = Vec::with_capacity(vm.devices.len());
    let mut chain_insert_slots = Vec::new();
    if vm.devices.is_empty() && show_chain_slots {
        chain_insert_slots.push((0usize, Rect::new(body.x + 8.0, lane1_cy - 13.0, 26.0, 26.0)));
    }
    for (idx, dev) in vm.devices.iter().enumerate() {
        let card_x = x;
        let card_w = raw_cols[idx] as f32 * GRID_CELL_W;
        let target_card_h = if dev.container.is_some() && multi_lane {
            body.height
        } else {
            lane1_h
        };
        let expanded = mod_state.is_expanded(dev.id) && target_card_h >= 150.0 && card_w >= 84.0;
        let (mod_strip, outer_card) = if expanded {
            let strip_r = Rect::new(card_x, body.y, card_w, MOD_STRIP_H);
            let cr = Rect::new(
                card_x,
                body.y + MOD_STRIP_H + 2.0,
                card_w,
                (target_card_h - MOD_STRIP_H - 2.0).max(0.0),
            );
            (Some(layout_mod_strip(dev.id, strip_r, mod_state)), cr)
        } else {
            (None, Rect::new(card_x, body.y, card_w, target_card_h))
        };
        let card_r = if outer_card.width > body.width
            && dev
                .container
                .as_ref()
                .is_some_and(|c| c.layers.iter().any(|l| l.gain_node_id.is_some()))
        {
            let width = (body.width - DOCK_CHAIN_TRAILING_W)
                .max(330.0)
                .min(outer_card.width);
            let x = body
                .x
                .max(outer_card.x)
                .min((outer_card.right() - width).max(outer_card.x));
            Rect::new(x, outer_card.y, width, outer_card.height)
        } else {
            outer_card
        };
        let bypass_dot = Rect::new(
            (card_r.x + 10.0).min(card_r.right()),
            card_r.y + 9.0,
            14.0_f32.min((card_r.width - 10.0).max(0.0)),
            14.0_f32.min((card_r.height - 9.0).max(0.0)),
        );
        let mod_toggle_rect = if card_r.width >= 165.0 && card_r.height >= 30.0 {
            Rect::new(card_r.right() - 24.0, card_r.y + 7.0, 18.0, 18.0)
        } else {
            Rect::ZERO
        };
        let has_suite_graph = vm.device_graph(dev.id).is_some();
        let audio_leaf = matches!(dev.kind, DeviceKindVm::Gain | DeviceKindVm::PeakEq)
            || matches!(&dev.kind,DeviceKindVm::Generic{suite_id,..} if suite_id=="purloom.lowpass");
        let wrap_container_rect = if audio_leaf
            && !has_suite_graph
            && dev.container.is_none()
            && card_r.width >= 104.0
            && card_r.height >= 30.0
        {
            let right_edge = if mod_toggle_rect.width > 0.0 {
                mod_toggle_rect.x - 4.0
            } else {
                card_r.right() - 6.0
            };
            if right_edge - 18.0 >= card_r.x + 76.0 {
                Rect::new(right_edge - 18.0, card_r.y + 7.0, 18.0, 18.0)
            } else {
                Rect::ZERO
            }
        } else {
            Rect::ZERO
        };
        let graph_toggle_rect = if has_suite_graph && card_r.width >= 110.0 && card_r.height >= 30.0
        {
            let right_edge = [mod_toggle_rect, wrap_container_rect]
                .iter()
                .filter(|r| r.width > 0.0)
                .map(|r| r.x - 4.0)
                .fold(card_r.right() - 6.0, f32::min);
            let gw = if card_r.width >= 198.0 {
                if dev.container.is_some() {
                    64.0
                } else {
                    56.0
                }
            } else {
                26.0
            };
            if right_edge - gw >= card_r.x + 36.0 {
                Rect::new(right_edge - gw, card_r.y + 7.0, gw, 18.0)
            } else {
                Rect::ZERO
            }
        } else {
            Rect::ZERO
        };
        let all_params_rect = if dev.container.is_none()
            && has_hidden_surface_params(dev)
            && card_r.width >= 135.0
            && card_r.height >= 30.0
        {
            let right_edge = [mod_toggle_rect, wrap_container_rect, graph_toggle_rect]
                .iter()
                .filter(|r| r.width > 0.0)
                .map(|r| r.x - 4.0)
                .fold(card_r.right() - 6.0, f32::min);
            let aw = 40.0;
            if right_edge - aw >= card_r.x + 56.0 {
                Rect::new(right_edge - aw, card_r.y + 7.0, aw, 18.0)
            } else {
                Rect::ZERO
            }
        } else {
            Rect::ZERO
        };
        let preset_rect = if card_r.width >= 90.0 {
            let right_lim = [
                mod_toggle_rect,
                wrap_container_rect,
                graph_toggle_rect,
                all_params_rect,
            ]
            .iter()
            .filter(|r| r.width > 0.0)
            .map(|r| r.x - 4.0)
            .fold(card_r.right() - 6.0, f32::min);
            let has_extra_btns = graph_toggle_rect.width > 0.0 || all_params_rect.width > 0.0;
            let min_px = if all_params_rect.width > 0.0 {
                (card_r.x + card_r.width * 0.44).max(card_r.x + 114.0)
            } else if has_extra_btns {
                (card_r.x + card_r.width * 0.42).max(card_r.x + 86.0)
            } else {
                card_r.center().x + SMALL_TARGET_SLOP + 2.0
            };
            let px = if card_r.width < 135.0 && !wrap_container_rect.is_empty() {
                right_lim - 18.0
            } else if has_extra_btns {
                (right_lim - 56.0).max(min_px)
            } else {
                (card_r.x + card_r.width * 0.58).max(min_px)
            };
            let pw = (right_lim - px).max(0.0);
            let min_pw = if has_extra_btns {
                34.0
            } else if !wrap_container_rect.is_empty() {
                18.0
            } else {
                22.0
            };
            if pw >= min_pw {
                Rect::new(px, card_r.y + 5.0, pw, 22.0)
            } else {
                Rect::ZERO
            }
        } else {
            Rect::ZERO
        };

        let viewport_rect = if dev.container.is_some() {
            None
        } else {
            cards::device_viewport_rect(card_r, &dev.kind)
        };
        let mut container_matrix = None;
        let mut knob_rects = Vec::new();
        let mut mode_rects = Vec::new();
        let is_poly_synth = dev.kind == DeviceKindVm::PolySynth;
        let display_ids = displayed_param_ids(dev);

        if let Some(cont) = &dev.container {
            let body_top = card_r.y + 30.0;
            let body_h = (card_r.bottom() - body_top - 8.0).max(24.0);
            let has_inline_layer_gains = cont.layers.iter().any(|l| l.gain_node_id.is_some());
            let has_macros = (!has_inline_layer_gains || cont.voice_target.is_some())
                && !display_ids.is_empty()
                && card_r.width >= 240.0;
            let macro_w = if has_macros {
                let min_stage_area = MIN_STAGE_W + COMPACT_PAGER_W + 4.0;
                let row_controls_and_padding = 148.0;
                let max_macro =
                    (card_r.width - min_stage_area - row_controls_and_padding).clamp(68.0, 94.0);
                (card_r.width * 0.25).clamp(68.0, max_macro)
            } else {
                0.0
            };
            if has_macros {
                let shown = display_ids.len().min(3);
                let kh = ((body_h - 4.0 * shown.saturating_sub(1) as f32) / shown as f32)
                    .clamp(24.0, 68.0);
                for (pi, &pid) in display_ids.iter().take(shown).enumerate() {
                    let ky = body_top + pi as f32 * (kh + 4.0);
                    if ky + kh <= card_r.bottom() - 4.0 {
                        knob_rects.push((pid, Rect::new(card_r.x + 6.0, ky, macro_w - 6.0, kh)));
                    }
                }
            }
            let well_x = card_r.x + if has_macros { macro_w + 6.0 } else { 8.0 };
            let well_w = (card_r.right() - 8.0 - well_x).max(60.0);
            let well_rect = Rect::new(well_x, body_top, well_w, body_h);
            let add_layer_h = 22.0;
            let mut add_layer_btn = Rect::new(
                well_rect.x + 6.0,
                well_rect.bottom() - add_layer_h - 5.0,
                (well_rect.width - 12.0).max(24.0),
                add_layer_h,
            );
            let rows_top = well_rect.y + 6.0;
            let rows_avail_h = (add_layer_btn.y - rows_top - 6.0).max(16.0);
            let row_gap = if card_r.height >= 300.0 { 7.0 } else { 4.0 };
            let row_capacity = ((rows_avail_h + row_gap) / (22.0 + row_gap))
                .floor()
                .max(1.0) as usize;
            let mut pagers = Vec::new();
            let visible = container_page(
                dev.id,
                None,
                cont.layers.len(),
                row_capacity,
                &mut add_layer_btn,
                mod_state,
                &mut pagers,
            );
            let vis_layers = visible.len().max(1);
            let max_row_h = if card_r.height >= 300.0 { 68.0 } else { 42.0 };
            let row_h = ((rows_avail_h - row_gap * vis_layers.saturating_sub(1) as f32)
                / vis_layers as f32)
                .clamp(22.0, max_row_h);
            let mut rows = Vec::with_capacity(vis_layers);
            let mut cells = Vec::new();
            let mut add_stage_btns = Vec::new();
            for (row_index, li) in visible.enumerate() {
                let layer = &cont.layers[li];
                let ry = rows_top + row_index as f32 * (row_h + row_gap);
                if ry + row_h > add_layer_btn.y - 2.0 {
                    break;
                }
                let row_rect = Rect::new(
                    well_rect.x + 4.0,
                    ry,
                    (well_rect.width - 8.0).max(24.0),
                    row_h,
                );
                let effect_menu = layer
                    .effect_target
                    .map(|gid| (ID_CONTAINER_LAYER_FX_BASE.child((dev.id << 24) ^ gid), gid));
                let (badge_w, badge_h) = if effect_menu.is_some() {
                    (40.0, 22.0)
                } else {
                    (24.0, 18.0)
                };
                let badge_rect = Rect::new(
                    well_rect.x + 6.0,
                    ry + (row_h - badge_h).max(0.0) * 0.5,
                    badge_w,
                    badge_h,
                );
                let gain_w = if layer.gain_node_id.is_some() && well_rect.width >= 160.0 {
                    62.0
                } else {
                    0.0
                };
                let gain_knob = layer.gain_node_id.filter(|_| gain_w > 0.0).map(|gid| {
                    let gh = row_h.clamp(20.0, 26.0);
                    let gy = ry + (row_h - gh).max(0.0) * 0.5;
                    (
                        gid,
                        Rect::new(well_rect.right() - 6.0 - gain_w, gy, gain_w, gh),
                    )
                });
                let plus_w = 22.0;
                let right_before_gain = if let Some((_, gr)) = gain_knob {
                    gr.x - 4.0
                } else {
                    well_rect.right() - 6.0
                };
                let inner_x = badge_rect.right() + 4.0;
                let plus_x = (right_before_gain - plus_w).max(inner_x + 24.0);
                let stage_area_w = (plus_x - 6.0 - inner_x).max(24.0);
                let empty_slot_rect = if layer.cells.is_empty() {
                    Some(Rect::new(inner_x, ry, stage_area_w, row_h))
                } else {
                    let arrow_gap = 10.0;
                    let mut area = Rect::new(inner_x, ry, stage_area_w, row_h);
                    let cell_capacity = |width: f32| {
                        ((width + arrow_gap) / (MIN_STAGE_W + arrow_gap))
                            .floor()
                            .max(1.0) as usize
                    };
                    let capacity = if layer.cells.len() > cell_capacity(area.width) {
                        cell_capacity(area.width - CONTAINER_PAGER_W - 4.0)
                    } else {
                        layer.cells.len()
                    };
                    let stages = container_page(
                        dev.id,
                        Some(li),
                        layer.cells.len(),
                        capacity,
                        &mut area,
                        mod_state,
                        &mut pagers,
                    );
                    let stage_count = stages.len();
                    let cell_w = (area.width - arrow_gap * stage_count.saturating_sub(1) as f32)
                        / stage_count as f32;
                    for (column, si) in stages.enumerate() {
                        let cell = &layer.cells[si];
                        let cx = inner_x + column as f32 * (cell_w + arrow_gap);
                        cells.push(ContainerCellLayout {
                            node_id: cell.node_id,
                            rect: Rect::new(cx, ry, cell_w, row_h),
                            layer_index: li,
                            stage_index: si,
                        });
                    }
                    None
                };
                let add_stage_btn = Rect::new(
                    plus_x,
                    ry + (row_h - plus_w).max(0.0) * 0.5,
                    plus_w,
                    plus_w.min(row_h),
                );
                add_stage_btns.push((li, add_stage_btn));
                rows.push(ContainerLayerRowLayout {
                    layer_index: li,
                    row_rect,
                    badge_rect,
                    effect_menu,
                    empty_slot_rect,
                    add_stage_btn,
                    gain_knob,
                });
            }
            container_matrix = Some(ContainerMatrixLayout {
                pagers,
                well_rect,
                rows,
                cells,
                add_stage_btns,
                add_layer_btn: if cont.is_instrument && cont.voice_target.is_none() {
                    Rect::ZERO
                } else {
                    add_layer_btn
                },
                voice_target: cont.voice_target,
            });
        } else {
            match &dev.kind {
                DeviceKindVm::PolySynth | DeviceKindVm::Ladder24 => {
                    let mode_y = card_r.y + card_r.height * 0.52;
                    let (mode_pad, mode_gap, max_mw) = if dev.kind == DeviceKindVm::Ladder24 {
                        (6.0, 3.0, 54.0)
                    } else {
                        (8.0, 3.0, 26.0)
                    };
                    let mw = ((card_r.width - mode_pad * 2.0 - mode_gap * 3.0).max(0.0) / 4.0)
                        .min(max_mw);
                    if mw >= 4.0 && mode_y + 20.0 <= card_r.bottom() {
                        for m in 0..4u8 {
                            mode_rects.push((
                                m,
                                Rect::new(
                                    card_r.x + mode_pad + m as f32 * (mw + mode_gap),
                                    mode_y,
                                    mw,
                                    20.0,
                                ),
                            ));
                        }
                    }
                    let knob_y = mode_y + 24.0;
                    let knob_h = (card_r.bottom() - knob_y - 4.0).clamp(0.0, 76.0);
                    let pad_x = if card_r.width < 48.0 { 2.0 } else { 4.0 };
                    let inner_w = (card_r.width - pad_x * 2.0).max(0.0);
                    let kw = inner_w / display_ids.len().max(1) as f32;
                    if inner_w >= 8.0 && knob_h >= 12.0 && kw >= 2.0 {
                        for (pi, &pid) in display_ids.iter().enumerate() {
                            knob_rects.push((
                                pid,
                                Rect::new(card_r.x + pad_x + pi as f32 * kw, knob_y, kw, knob_h),
                            ));
                        }
                    }
                }
                DeviceKindVm::ParallelRack => {
                    let (macro_x, macro_w, _, _) = parallel_columns(card_r);
                    if !dev.show_all_params {
                        let cell_w = macro_w * 0.5;
                        let row_gap = 10.0;
                        let avail_h = (card_r.height - 52.0 - row_gap).max(0.0);
                        let cell_h = (avail_h * 0.5).min(66.0);
                        if cell_h >= 12.0 && cell_w >= 8.0 {
                            for (pi, &pid) in display_ids.iter().take(4).enumerate() {
                                let row = (pi / 2) as f32;
                                let ky = card_r.y + 44.0 + row * (cell_h + row_gap);
                                if ky + cell_h <= card_r.bottom() + 0.01 {
                                    knob_rects.push((
                                        pid,
                                        Rect::new(
                                            macro_x + (pi % 2) as f32 * cell_w,
                                            ky,
                                            cell_w,
                                            cell_h,
                                        ),
                                    ));
                                }
                            }
                        }
                    } else if !display_ids.is_empty() && macro_w >= 8.0 {
                        let count = display_ids.len();
                        let top_y = card_r.y + 44.0;
                        let inner_h = (card_r.bottom() - top_y - 4.0).max(0.0);
                        let max_cols = if count > 12 {
                            ((macro_w / 18.0).floor() as usize).clamp(2, 6)
                        } else {
                            ((macro_w / 24.0).floor() as usize).clamp(2, 4)
                        };
                        let cols = if count <= 4 {
                            2.min(count)
                        } else {
                            max_cols.min(count)
                        };
                        let rows = count.div_ceil(cols).max(1);
                        let row_gap = if rows > 4 {
                            0.0
                        } else if inner_h < 40.0 || rows > 2 {
                            2.0
                        } else {
                            8.0
                        };
                        let avail_h = (inner_h - row_gap * rows.saturating_sub(1) as f32).max(0.0);
                        let cell_h = (avail_h / rows as f32).min(66.0);
                        let cell_w = macro_w / cols as f32;
                        if cell_h >= 1.0 && cell_w >= 2.0 {
                            for (pi, &pid) in display_ids.iter().enumerate() {
                                let row = (pi / cols) as f32;
                                let col = (pi % cols) as f32;
                                knob_rects.push((
                                    pid,
                                    Rect::new(
                                        macro_x + col * cell_w,
                                        top_y + row * (cell_h + row_gap),
                                        cell_w,
                                        cell_h,
                                    ),
                                ));
                            }
                        }
                    }
                }
                DeviceKindVm::TiltEq => {
                    let mode_y = card_r.y + card_r.height * 0.52;
                    let mode_pad = 6.0;
                    let mode_gap = 4.0;
                    let bw = ((card_r.width - mode_pad * 2.0 - mode_gap).max(0.0) / 2.0).min(64.0);
                    if bw >= 4.0 && mode_y + 20.0 <= card_r.bottom() {
                        mode_rects.push((0, Rect::new(card_r.x + mode_pad, mode_y, bw, 20.0)));
                        mode_rects.push((
                            1,
                            Rect::new(card_r.x + mode_pad + bw + mode_gap, mode_y, bw, 20.0),
                        ));
                    }
                    let knob_y = mode_y + 24.0;
                    let knob_h = (card_r.bottom() - knob_y - 4.0).clamp(0.0, 76.0);
                    let pad_x = if card_r.width < 48.0 { 2.0 } else { 4.0 };
                    let inner_w = (card_r.width - pad_x * 2.0).max(0.0);
                    let kw = inner_w / display_ids.len().max(1) as f32;
                    if inner_w >= 8.0 && knob_h >= 12.0 && kw >= 2.0 {
                        for (pi, &pid) in display_ids.iter().enumerate() {
                            knob_rects.push((
                                pid,
                                Rect::new(card_r.x + pad_x + pi as f32 * kw, knob_y, kw, knob_h),
                            ));
                        }
                    }
                }
                DeviceKindVm::BasicSynth
                | DeviceKindVm::FmSynth
                | DeviceKindVm::WavetableSynth
                | DeviceKindVm::AudioRateFm
                | DeviceKindVm::ModMatrixVoice
                | DeviceKindVm::DrumKit
                | DeviceKindVm::DrumMachine
                | DeviceKindVm::PeakEq
                | DeviceKindVm::Compressor
                | DeviceKindVm::Chorus
                | DeviceKindVm::Delay
                | DeviceKindVm::FeedbackEcho
                | DeviceKindVm::Reverb
                | DeviceKindVm::Gain
                | DeviceKindVm::Generic { .. } => {
                    let count = display_ids.len();
                    if count > 0 {
                        let pad_x = if card_r.width < 64.0 { 4.0 } else { 8.0 };
                        let inner_w = (card_r.width - pad_x * 2.0).max(0.0);
                        let knob_top = if let Some(vr) = viewport_rect {
                            vr.bottom() + 6.0
                        } else {
                            card_r.y + 30.0
                        };
                        let inner_h = (card_r.bottom() - knob_top - 4.0).max(0.0);
                        let single_row = count == 1
                            || (count <= 4 && inner_w >= count as f32 * 40.0)
                            || (count <= 6 && inner_w >= count as f32 * 58.0 && inner_h < 108.0);
                        if inner_w >= 8.0 && inner_h >= 14.0 {
                            if single_row {
                                let kw = inner_w / count as f32;
                                let knob_h = inner_h.min(88.0);
                                if kw >= 2.0 {
                                    for (pi, &pid) in display_ids.iter().enumerate() {
                                        knob_rects.push((
                                            pid,
                                            Rect::new(
                                                card_r.x + pad_x + pi as f32 * kw,
                                                knob_top,
                                                kw,
                                                knob_h,
                                            ),
                                        ));
                                    }
                                }
                            } else {
                                let max_cols = if count > 16 {
                                    ((inner_w / 18.0).floor() as usize).clamp(4, 10)
                                } else {
                                    ((inner_w / 32.0).floor() as usize).clamp(2, 6)
                                };
                                let cols = if count <= 6 {
                                    count.div_ceil(2).max(2)
                                } else if count <= 8 {
                                    count.div_ceil(2).max(1)
                                } else {
                                    max_cols.min(count)
                                };
                                let rows = count.div_ceil(cols).max(1);
                                let row_gap = if rows > 4 {
                                    0.0
                                } else if inner_h < 40.0 || rows > 2 {
                                    2.0
                                } else {
                                    6.0
                                };
                                let avail_h =
                                    (inner_h - row_gap * rows.saturating_sub(1) as f32).max(0.0);
                                let row_h = (avail_h / rows as f32).min(72.0);
                                let kw = inner_w / cols as f32;
                                if row_h >= 1.0 && kw >= 2.0 {
                                    for (pi, &pid) in display_ids.iter().enumerate() {
                                        let row = (pi / cols) as f32;
                                        let col = (pi % cols) as f32;
                                        knob_rects.push((
                                            pid,
                                            Rect::new(
                                                card_r.x + pad_x + col * kw,
                                                knob_top + row * (row_h + row_gap),
                                                kw,
                                                row_h,
                                            ),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let eq_curve_rect = if dev.container.is_some() {
            None
        } else {
            cards::eq_display_rect(card_r, &dev.kind)
        };
        let eq_node_rects = if let Some(eq_r) = eq_curve_rect {
            let c = cards::eq_node_center_for_device(dev, eq_r);
            let half = 8.0_f32.min(eq_r.width * 0.45).min(eq_r.height * 0.45);
            let nx = (c.x - half).clamp(eq_r.x, (eq_r.right() - half * 2.0).max(eq_r.x));
            let ny = (c.y - half).clamp(eq_r.y, (eq_r.bottom() - half * 2.0).max(eq_r.y));
            vec![(0usize, Rect::new(nx, ny, half * 2.0, half * 2.0))]
        } else {
            Vec::new()
        };
        cards_out.push(DeviceCardLayout {
            device_id: dev.id,
            rect: outer_card,
            bypass_dot,
            preset_rect,
            all_params_rect,
            mod_toggle_rect,
            wrap_container_rect,
            graph_toggle_rect,
            mod_strip,
            viewport_rect,
            container_matrix,
            knob_rects,
            mode_rects,
            eq_curve_rect,
            eq_node_rects,
            is_poly_synth,
        });
        if show_chain_slots {
            if idx + 1 < vm.devices.len() {
                let slot_x = outer_card.right() + 2.0;
                chain_insert_slots.push((idx + 1, Rect::new(slot_x, lane1_cy - 13.0, 14.0, 26.0)));
            } else {
                let slot_x = outer_card.right() + 3.0;
                chain_insert_slots.push((
                    vm.devices.len(),
                    Rect::new(slot_x, lane1_cy - 13.0, 19.0, 26.0),
                ));
            }
        }
        x += card_w + between_step;
    }

    let has_container_card = vm.devices.iter().any(|d| d.container.is_some());
    let (parallel_lane, parallel_add_btn) =
        if multi_lane && !has_container_card && body.width >= 240.0 {
            let lane2_y = body.y + lane1_h + 10.0;
            let lane2_h = (body.bottom() - lane2_y).max(60.0);
            let lane2_r = Rect::new(
                body.x - scroll_x,
                lane2_y,
                content_w.max(body.width),
                lane2_h,
            );
            let add_w = 248.0_f32.min((lane2_r.width - 80.0).max(110.0));
            let add_btn = Rect::new(lane2_r.x + 62.0, lane2_r.center().y - 15.0, add_w, 30.0);
            (Some(lane2_r), add_btn)
        } else {
            (None, Rect::ZERO)
        };

    DockLayout {
        header,
        tab_bar,
        tab_rects,
        lanes_toggle_btn,
        mod_header_btn,
        collapsed_add_btn: Rect::ZERO,
        body,
        parallel_lane,
        parallel_add_btn,
        cards: cards_out,
        chain_insert_slots,
        modular_graph: None,
        mixer: None,
        mixer_toggles: [Rect::ZERO; 3],
        clip_editor: None,
        scroll_x,
        max_scroll_x,
        content_w,
        scrollbar: (max_scroll_x > 0.0).then(|| {
            let track = Rect::new(body.x, body.bottom() + 1.5, body.width, DOCK_SCROLLBAR_H);
            let thumb_w = (track.width * body.width / content_w)
                .clamp(DOCK_SCROLLBAR_MIN_THUMB.min(track.width), track.width);
            let thumb_x = track.x + (track.width - thumb_w) * scroll_x / max_scroll_x;
            DockScrollbar {
                track,
                thumb: Rect::new(thumb_x, track.y, thumb_w, track.height),
                hit: Rect::new(track.x, body.bottom(), track.width, 8.0),
            }
        }),
    }
}

pub fn register_dock_hits(layout: &DockLayout, hits: &mut HitStack) {
    if !layout.collapsed_add_btn.is_empty() {
        hits.add(
            HitRegion::new(
                crate::inspector::ID_ADD_DEVICE,
                layout.collapsed_add_btn,
                Sense::CLICK,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
        );
        return;
    }
    for (id, r) in [
        (ID_TAB_DEVICES, layout.tab_rects[0]),
        (ID_TAB_CLIP, layout.tab_rects[1]),
        (ID_TAB_MIXER, layout.tab_rects[2]),
    ] {
        if r.is_empty() {
            continue;
        }
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    if !layout.lanes_toggle_btn.is_empty() {
        hits.add(
            HitRegion::new(ID_DOCK_LANES_TOGGLE, layout.lanes_toggle_btn, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    if !layout.mod_header_btn.is_empty() {
        hits.add(
            HitRegion::new(ID_MOD_DOCK_TOGGLE, layout.mod_header_btn, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    if let Some(mixer) = &layout.mixer {
        for (id, r) in [
            (ID_MIX_TOGGLE_IO, layout.mixer_toggles[0]),
            (ID_MIX_TOGGLE_SENDS, layout.mixer_toggles[1]),
            (ID_MIX_TOGGLE_INSERTS, layout.mixer_toggles[2]),
        ] {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
        register_mixer_hits(mixer, hits);
        return;
    }
    if let Some(graph_l) = &layout.modular_graph {
        crate::modular_graph::register_modular_graph_hits(graph_l, hits);
        return;
    }
    if let Some(clip) = &layout.clip_editor {
        for (id, r) in [
            (ID_CLIP_DOCK_GAIN, clip.gain_knob),
            (ID_CLIP_DOCK_TRANSPOSE, clip.transpose_knob),
            (ID_CLIP_DOCK_PITCH_FINE, clip.pitch_fine_knob),
            (ID_CLIP_DOCK_FADE_IN, clip.fade_in_knob),
            (ID_CLIP_DOCK_FADE_OUT, clip.fade_out_knob),
            (ID_CLIP_DOCK_STRETCH_RATIO, clip.stretch_ratio_field),
            (ID_CLIP_DOCK_LOOP_START, clip.loop_start_field),
            (ID_CLIP_DOCK_LOOP_LEN, clip.loop_len_field),
        ] {
            if !r.is_empty() {
                hits.add(
                    HitRegion::new(
                        id,
                        r,
                        Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::ResizeNs)
                    .auto_slop(),
                );
            }
        }
        for (id, r) in [
            (ID_CLIP_DOCK_MUTE, clip.mute_btn),
            (ID_CLIP_DOCK_LOOP, clip.loop_btn),
            (ID_CLIP_DOCK_OPEN_EDIT, clip.open_edit_btn),
            (ID_CLIP_DOCK_WARP_MODE, clip.warp_mode_btn),
            (ID_CLIP_DOCK_FOLLOW_ACTION, clip.follow_action_btn),
            (ID_CLIP_DOCK_ENV_LINK, clip.env_link_btn),
        ] {
            if !r.is_empty() {
                hits.add(
                    HitRegion::new(id, r, Sense::CLICK)
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::Pointer),
                );
            }
        }
        for (idx, &(_, r)) in clip.warp_ratio_chips.iter().enumerate() {
            if !r.is_empty() {
                hits.add(
                    HitRegion::new(
                        ID_CLIP_DOCK_WARP_RATIO_CHIP_BASE.child(idx as u64),
                        r,
                        Sense::CLICK,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
                );
            }
        }
        for &(take_id, r) in &clip.comp_lane_chips {
            if !r.is_empty() {
                hits.add(
                    HitRegion::new(ID_CLIP_DOCK_COMP_LANE_BASE.child(take_id), r, Sense::CLICK)
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::Pointer),
                );
            }
        }
        if let Some(dpr) = &clip.docked_piano_roll {
            hits.push_clip(clip.preview_rect);
            crate::piano_roll::register_piano_roll_hits(dpr, hits);
            hits.pop_clip();
        } else if !clip.preview_rect.is_empty() {
            hits.add(
                HitRegion::new(
                    ID_CLIP_DOCK_PREVIEW_STRIP,
                    clip.preview_rect,
                    Sense::CLICK | Sense::DRAG,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
            );
        }
        return;
    }
    if layout.max_scroll_x > 0.0 {
        hits.add(
            HitRegion::new(ID_DOCK_SCROLL_AREA, layout.body, Sense::SCROLL).layer(ZLayer::Base),
        );
    }
    hits.push_clip(layout.body);
    let mut anchors = 0usize;
    if !layout.parallel_add_btn.is_empty() {
        hits.add(
            HitRegion::new(
                ID_DOCK_ADD_PARALLEL_LANE,
                layout.parallel_add_btn,
                Sense::CLICK,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
        );
    }
    for card in &layout.cards {
        if let Some(strip) = &card.mod_strip {
            hits.add(
                HitRegion::new(
                    ID_MOD_ADD_BTN_BASE.child(strip.device_id),
                    strip.add_btn,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
            for slot in &strip.slots {
                hits.add(
                    HitRegion::new(
                        ID_MOD_CHIP_BASE.child(slot.slot_id),
                        slot.chip_rect,
                        Sense::CLICK | Sense::SCROLL,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
                );
                if !slot.depth_rect.is_empty() {
                    hits.add(
                        HitRegion::new(
                            ID_MOD_DEPTH_BASE.child(slot.slot_id),
                            slot.depth_rect,
                            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
                        )
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::ResizeNs),
                    );
                }
                hits.add(
                    HitRegion::new(
                        ID_MOD_MAP_BTN_BASE.child(slot.slot_id),
                        slot.map_btn,
                        Sense::CLICK,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
                );
                hits.add(
                    HitRegion::new(
                        ID_MOD_REMOVE_BTN_BASE.child(slot.slot_id),
                        slot.remove_btn,
                        Sense::CLICK,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
                );
            }
        }
        // Carve bypass_dot, preset_rect, mod_toggle_rect, and knob_rects (+ slop) out of
        // ID_DEV_CARD_BASE so small-target slop hits are never shadowed by exact card hits.
        let knobs_top = card
            .knob_rects
            .iter()
            .map(|(_, r)| r.y)
            .fold(card.rect.bottom(), f32::min);
        let body_h = (knobs_top - SMALL_TARGET_SLOP - (card.rect.y + 30.0)).max(0.0);
        if body_h > 4.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_CARD_BASE.child(card.device_id),
                    Rect::new(card.rect.x, card.rect.y + 30.0, card.rect.width, body_h),
                    Sense::CLICK,
                )
                .layer(ZLayer::Base),
            );
        }
        let header_x = (card.bypass_dot.right() + SMALL_TARGET_SLOP).min(card.rect.right());
        let right_bound = card_header_right_bound(card);
        let header_right = if right_bound < card.rect.right() {
            right_bound - SMALL_TARGET_SLOP
        } else {
            card.rect.right()
        };
        if header_right > header_x + 2.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_CARD_BASE.child(card.device_id),
                    Rect::new(header_x, card.rect.y, header_right - header_x, 28.0),
                    Sense::CLICK,
                )
                .layer(ZLayer::Base),
            );
        }
        if card.all_params_rect.width > 0.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_ALL_PARAMS_BASE.child(card.device_id),
                    card.all_params_rect,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
        }
        if card.mod_toggle_rect.width > 0.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_MOD_TOGGLE_BASE.child(card.device_id),
                    card.mod_toggle_rect,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
        }
        if let Some(eq_r) = card.eq_curve_rect {
            add_focusable(
                hits,
                HitRegion::new(
                    ID_EQ_CURVE_BASE.child(card.device_id),
                    eq_r,
                    Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Crosshair),
                layout.body,
                &mut anchors,
            );
            for &(band_idx, nr) in &card.eq_node_rects {
                add_focusable(
                    hits,
                    HitRegion::new(
                        ID_EQ_NODE_BASE.child(card.device_id * 16 + band_idx as u64),
                        nr,
                        Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Grab)
                    .slop(SMALL_TARGET_SLOP),
                    layout.body,
                    &mut anchors,
                );
            }
        }
        hits.add(
            HitRegion::new(
                ID_DEV_BYPASS_BASE.child(card.device_id),
                card.bypass_dot,
                Sense::CLICK,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .slop(SMALL_TARGET_SLOP),
        );
        if card.preset_rect.width > 0.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_PRESET_BASE.child(card.device_id),
                    card.preset_rect,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
        }
        if card.wrap_container_rect.width > 0.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_WRAP_CONTAINER_BASE.child(card.device_id),
                    card.wrap_container_rect,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
        }
        if let Some(cm) = &card.container_matrix {
            for page in &cm.pagers {
                for &(id, rect, _, target) in &page.buttons {
                    if target.is_some() {
                        add_focusable(
                            hits,
                            HitRegion::new(id, rect, Sense::CLICK | Sense::FOCUS)
                                .layer(ZLayer::Base)
                                .cursor(CursorIcon::Pointer),
                            layout.body,
                            &mut anchors,
                        );
                    } else {
                        hits.add(
                            HitRegion::new(id.child(0), rect, Sense::CLICK).layer(ZLayer::Base),
                        );
                    }
                }
            }
            for cell in &cm.cells {
                let id = ID_CONTAINER_CELL_BASE.child((card.device_id << 24) ^ cell.node_id);
                let has_menu = cm
                    .rows
                    .iter()
                    .any(|r| r.layer_index == cell.layer_index && r.effect_menu.is_some());
                let region = |sense| {
                    HitRegion::new(id, cell.rect, sense)
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::Pointer)
                };
                if has_menu {
                    add_focusable(
                        hits,
                        region(Sense::CLICK | Sense::FOCUS),
                        layout.body,
                        &mut anchors,
                    );
                } else {
                    hits.add(region(Sense::CLICK));
                }
            }
            for &(li, sr) in &cm.add_stage_btns {
                hits.add(
                    HitRegion::new(
                        ID_CONTAINER_ADD_STAGE_BASE.child((card.device_id << 8) | li as u64),
                        sr,
                        Sense::CLICK,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
                );
            }
            for row in &cm.rows {
                if let Some((id, _)) = row.effect_menu {
                    add_focusable(
                        hits,
                        HitRegion::new(id, row.badge_rect, Sense::CLICK | Sense::FOCUS)
                            .layer(ZLayer::Base)
                            .cursor(CursorIcon::Pointer),
                        layout.body,
                        &mut anchors,
                    );
                }
                if let Some((gid, gr)) = row.gain_knob {
                    add_focusable(
                        hits,
                        HitRegion::new(
                            ID_CONTAINER_LAYER_GAIN_BASE.child((card.device_id << 24) ^ gid),
                            gr,
                            Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                        )
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::ResizeNs)
                        .auto_slop(),
                        layout.body,
                        &mut anchors,
                    );
                }
            }
            if !cm.add_layer_btn.is_empty() {
                let id = ID_CONTAINER_ADD_LAYER_BASE.child(card.device_id);
                let region = |sense| {
                    HitRegion::new(id, cm.add_layer_btn, sense)
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::Pointer)
                };
                if cm.voice_target.is_some() {
                    add_focusable(
                        hits,
                        region(Sense::CLICK | Sense::FOCUS),
                        layout.body,
                        &mut anchors,
                    );
                } else {
                    hits.add(region(Sense::CLICK));
                }
            }
        }
        if card.graph_toggle_rect.width > 0.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_GRAPH_TOGGLE_BASE.child(card.device_id),
                    card.graph_toggle_rect,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
        }
        for &(pid, kr) in &card.knob_rects {
            add_focusable(
                hits,
                HitRegion::new(
                    ID_DEV_PARAM_BASE.child(pid),
                    kr,
                    Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeNs)
                .auto_slop(),
                layout.body,
                &mut anchors,
            );
        }
        for &(m, mr) in &card.mode_rects {
            let id = if card.is_poly_synth {
                ID_WAVE_BASE.child(card.device_id * 16 + u64::from(m))
            } else {
                ID_FILTER_BASE.child(card.device_id * 16 + u64::from(m))
            };
            hits.add(
                HitRegion::new(id, mr, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }
    for &(slot_pos, slot_r) in &layout.chain_insert_slots {
        if !slot_r.is_empty() {
            hits.add(
                HitRegion::new(
                    ID_DEV_CHAIN_INSERT_BASE.child(slot_pos as u64),
                    slot_r,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
        }
    }
    hits.pop_clip();
    if let Some(bar) = &layout.scrollbar {
        hits.add(
            HitRegion::new(
                ID_DOCK_SCROLLBAR,
                bar.hit,
                Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
        );
    }
}

pub fn paint_dock(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &DockLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    paint_dock_with_overlay(ctx, rect, layout, vm, ws, input, None);
}

pub(crate) fn paint_dock_with_overlay(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &DockLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
    overlay: Option<&mut HighFreqOverlay>,
) {
    let default_mod = ModulatorDockState::default();
    let default_clip = ClipDockState::default();
    paint_dock_with_state(
        ctx,
        rect,
        layout,
        vm,
        ws,
        input,
        &default_mod,
        &default_clip,
        overlay,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_dock_with_state(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &DockLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
    mod_state: &ModulatorDockState,
    clip_state: &ClipDockState,
    overlay: Option<&mut HighFreqOverlay>,
) {
    let default_graph = crate::modular_graph::ModularGraphInteraction::default();
    paint_dock_full(
        ctx,
        rect,
        layout,
        vm,
        ws,
        input,
        mod_state,
        clip_state,
        &default_graph,
        overlay,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_dock_full(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &DockLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
    mod_state: &ModulatorDockState,
    clip_state: &ClipDockState,
    graph_interaction: &crate::modular_graph::ModularGraphInteraction,
    mut overlay: Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    draw_sheet(rect, radius::SHEET, None, pal, ctx.craft, ctx.cmds);
    if ws.layout_edit_mode {
        draw_layout_edit_outline(
            rect.inflate(-3.0),
            (radius::SHEET - 2.0).max(0.0),
            pal,
            ctx.cmds,
        );
    }
    ctx.cmds.push(Command::PushRoundedClip {
        rect,
        radius: radius::SHEET,
    });

    // D12 Dynamic Empty Bottom Dock: compact 30px quiet prompt strip when no devices/clip selected
    if rect.height <= 36.0 {
        let prompt = match ws.bottom_tab {
            BottomTab::Devices => "+ 添加乐器 / 音频效果器（从右侧浏览器拖入，或点击右侧添加按钮）",
            BottomTab::Clip => "双击编排片段以在下方展开编辑",
            BottomTab::Mixer => "混音台",
        };
        let btn_w = 88.0_f32.min((rect.width * 0.25).max(60.0));
        let prompt_r = Rect::new(
            rect.x + 12.0,
            rect.y,
            (rect.width - btn_w - 28.0).max(20.0),
            rect.height,
        );
        ctx.text.draw_label(
            prompt,
            &type_scale::SMALL_10_5,
            prompt_r,
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        if ws.bottom_tab == BottomTab::Devices && !layout.collapsed_add_btn.is_empty() {
            draw_pill_button(
                ctx,
                layout.collapsed_add_btn,
                Some("+ 添加设备"),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(crate::inspector::ID_ADD_DEVICE, input),
            );
        }
        ctx.cmds.push(Command::PopClip);
        return;
    }

    let active_tab = match ws.bottom_tab {
        BottomTab::Devices => 0,
        BottomTab::Clip => 1,
        BottomTab::Mixer => 2,
    };
    let hovered = [ID_TAB_DEVICES, ID_TAB_CLIP, ID_TAB_MIXER]
        .iter()
        .position(|&id| input.hovered() == Some(id));
    let pressed = [ID_TAB_DEVICES, ID_TAB_CLIP, ID_TAB_MIXER]
        .iter()
        .position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        layout.tab_bar,
        &[
            SegmentItem::text("设备"),
            SegmentItem::text("片段"),
            SegmentItem::text("混音台"),
        ],
        active_tab,
        hovered,
        pressed,
        false,
    );

    let track_color = vm.track_color(vm.selected_track_id, ctx.theme);
    if ws.bottom_tab == BottomTab::Mixer {
        let toggles = [
            (ID_MIX_TOGGLE_IO, "输入/输出", vm.mixer_show_io),
            (ID_MIX_TOGGLE_SENDS, "发送", vm.mixer_show_sends),
            (ID_MIX_TOGGLE_INSERTS, "插入", vm.mixer_show_inserts),
        ];
        for (idx, (wid, lbl, active)) in toggles.into_iter().enumerate() {
            draw_pill_button(
                ctx,
                layout.mixer_toggles[idx],
                Some(lbl),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(wid, input).active(active),
            );
        }
    } else if ws.bottom_tab == BottomTab::Clip {
        let dot_x = layout.tab_bar.right() + 14.0;
        ctx.cmds.push(Command::Circle {
            center: Point::new(dot_x, layout.header.center().y),
            radius: 3.0,
            color: track_color,
        });
        let clip_name = vm
            .clip_edit_target()
            .map_or("未选择片段", |c| c.title.as_str());
        ctx.text.draw_label(
            clip_name,
            &type_scale::LABEL_12,
            Rect::new(dot_x + 8.0, layout.header.y, 180.0, layout.header.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    } else {
        let right_bound = [layout.lanes_toggle_btn, layout.mod_header_btn]
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| r.x - 8.0)
            .fold(layout.header.right() - 10.0, f32::min);
        let dot_x = layout.tab_bar.right() + 10.0;
        let name_x = dot_x + 8.0;
        let max_title_w = (right_bound - name_x).max(0.0);
        if max_title_w >= 20.0 {
            ctx.cmds.push(Command::Circle {
                center: Point::new(dot_x, layout.header.center().y),
                radius: 3.0,
                color: track_color,
            });
            let tr_name = vm
                .selected_track()
                .map_or("未选择轨道", |t| t.name.as_str());
            let name_w = ctx
                .text
                .measure(tr_name, &type_scale::LABEL_12)
                .0
                .ceil()
                .clamp(24.0, 140.0)
                .min(max_title_w);
            ctx.text.draw_label(
                tr_name,
                &type_scale::LABEL_12,
                Rect::new(name_x, layout.header.y, name_w, layout.header.height),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            let mode_x = name_x + name_w + 8.0;
            let mode_avail = (right_bound - mode_x).max(0.0);
            if mode_avail >= 48.0 {
                let grid_mode_lbl = if layout.body.height >= MULTI_LANE_BODY_MIN_H {
                    format!("{} 个模块 · 2× 并行流", vm.devices.len())
                } else {
                    format!("{} 个模块 · 固定网格", vm.devices.len())
                };
                ctx.text.draw_label(
                    &grid_mode_lbl,
                    &type_scale::SMALL_10_5,
                    Rect::new(
                        mode_x,
                        layout.header.y,
                        mode_avail.min(136.0),
                        layout.header.height,
                    ),
                    TextAlign::Start,
                    pal.muted,
                    ctx.cmds,
                );
            }
        }
        if !layout.lanes_toggle_btn.is_empty() {
            let multi_active = layout.body.height >= MULTI_LANE_BODY_MIN_H;
            let variant = if multi_active {
                PillVariant::Tinted(track_color)
            } else {
                PillVariant::Ghost
            };
            let state = WidgetState::from_input(ID_DOCK_LANES_TOGGLE, input).active(multi_active);
            if layout.lanes_toggle_btn.width < 48.0 {
                draw_pill_button(
                    ctx,
                    layout.lanes_toggle_btn,
                    None,
                    Some(Icon::Layers),
                    variant,
                    state,
                );
            } else {
                let lanes_lbl = if multi_active {
                    "⇕ 2× 并行流"
                } else {
                    "⇕ 展开并行"
                };
                draw_pill_button(
                    ctx,
                    layout.lanes_toggle_btn,
                    Some(lanes_lbl),
                    None,
                    variant,
                    state,
                );
            }
        }
        if !layout.mod_header_btn.is_empty() {
            let sel_dev_id = vm
                .selected_device()
                .map(|d| d.id)
                .or_else(|| vm.devices.first().map(|d| d.id))
                .unwrap_or(0);
            let any_expanded =
                mod_state.is_expanded(sel_dev_id) || !mod_state.expanded_devices.is_empty();
            let mod_count = mod_state.slots.len();
            let lbl = if mod_state.mapping_slot.is_some() {
                "映射中...".to_owned()
            } else if mod_count > 0 {
                format!("调制器 ({mod_count})")
            } else {
                "调制器".to_owned()
            };
            draw_pill_button(
                ctx,
                layout.mod_header_btn,
                Some(&lbl),
                None,
                if mod_state.mapping_slot.is_some() {
                    PillVariant::Tinted(pal.playhead)
                } else {
                    PillVariant::Neutral
                },
                WidgetState::from_input(ID_MOD_DOCK_TOGGLE, input)
                    .active(any_expanded || mod_state.mapping_slot.is_some()),
            );
        }
    }

    if let Some(mixer) = &layout.mixer {
        paint_mixer_with_overlay(ctx, layout.body, mixer, vm, input, overlay.as_deref_mut());
        if mod_state.mapping_slot.is_some() {
            paint_mixer_mod_map_targets(ctx, mixer, input);
        }
    } else if let Some(graph_l) = &layout.modular_graph {
        if let Some(graph) = vm.device_graph(graph_l.owner_device_id) {
            crate::modular_graph::paint_modular_graph(
                ctx,
                graph_l,
                graph,
                graph_interaction,
                input,
            );
        }
    } else if let Some(clip_ed) = &layout.clip_editor {
        paint_clip_dock_editor(
            ctx,
            layout.body,
            clip_ed,
            vm,
            ws,
            clip_state,
            track_color,
            input,
            overlay.as_deref_mut(),
        );
    } else {
        ctx.cmds.push(Command::PushClip(layout.body));
        paint_grid_rack_chassis(ctx, layout, track_color, input);
        for card in &layout.cards {
            let exposed = card.rect.x >= layout.body.x - 0.01
                && card.rect.right() <= layout.body.right() + 0.01;
            if let Some(dev) = vm.devices.iter().find(|d| d.id == card.device_id) {
                if let Some(strip) = &card.mod_strip {
                    paint_mod_strip(ctx, strip, mod_state, track_color, input);
                }
                let ov_ref = if exposed {
                    overlay.as_deref_mut()
                } else {
                    None
                };
                cards::paint_device_card_with_overlay(
                    ctx,
                    card,
                    dev,
                    vm,
                    track_color,
                    input,
                    ov_ref,
                );
                if let Some(ov) = overlay.as_deref_mut().filter(|_| exposed) {
                    let telem = vm.device_telemetry.iter().find(|t| t.device_id == dev.id);
                    let spec = telem
                        .filter(|t| !t.spectrum_db.is_empty())
                        .map(|t| t.spectrum_db.as_slice());
                    let gr = telem.and_then(|t| t.gr_db);
                    let mod_vals = telem.map_or(&[][..], |t| t.mod_live_values.as_slice());
                    cards::emit_device_card_live_overlay(
                        card,
                        dev,
                        spec,
                        gr,
                        mod_vals,
                        track_color,
                        pal,
                        ov,
                    );
                }
                if !card.all_params_rect.is_empty() {
                    let lbl = if dev.show_all_params {
                        "精选"
                    } else {
                        "全部"
                    };
                    draw_pill_button(
                        ctx,
                        card.all_params_rect,
                        Some(lbl),
                        None,
                        if dev.show_all_params {
                            PillVariant::Tinted(track_color)
                        } else {
                            PillVariant::Neutral
                        },
                        WidgetState::from_input(ID_DEV_ALL_PARAMS_BASE.child(dev.id), input)
                            .active(dev.show_all_params),
                    );
                }
                if !card.graph_toggle_rect.is_empty() {
                    let wide = card.graph_toggle_rect.width >= 48.0;
                    let lbl = if dev.container.is_some() {
                        if wide {
                            "自由模组"
                        } else {
                            "模"
                        }
                    } else if wide {
                        "模块图"
                    } else {
                        "图"
                    };
                    draw_pill_button(
                        ctx,
                        card.graph_toggle_rect,
                        Some(lbl),
                        None,
                        if dev.container.is_some() {
                            PillVariant::Tinted(track_color)
                        } else {
                            PillVariant::Neutral
                        },
                        WidgetState::from_input(ID_DEV_GRAPH_TOGGLE_BASE.child(dev.id), input),
                    );
                }
                if !card.wrap_container_rect.is_empty() {
                    draw_pill_button(
                        ctx,
                        card.wrap_container_rect,
                        None,
                        Some(Icon::Layers),
                        PillVariant::Ghost,
                        WidgetState::from_input(ID_DEV_WRAP_CONTAINER_BASE.child(dev.id), input),
                    );
                }
                if !card.mod_toggle_rect.is_empty() {
                    paint_card_mod_toggle(ctx, card, dev, mod_state, input);
                }
                if mod_state.mapping_slot.is_some() {
                    paint_card_mod_map_targets(ctx, card, dev, mod_state, input);
                }
            }
        }
        for &(slot_pos, slot_r) in &layout.chain_insert_slots {
            if !slot_r.is_empty() {
                let wid = ID_DEV_CHAIN_INSERT_BASE.child(slot_pos as u64);
                let state = WidgetState::from_input(wid, input);
                let cy = slot_r.center().y;
                if slot_pos > 0 && slot_pos < layout.cards.len() {
                    ctx.cmds.push(Command::Line {
                        from: Point::new(slot_r.x - 2.0, cy),
                        to: Point::new(slot_r.right() + 2.0, cy),
                        width: 1.0,
                        color: pal.line.with_alpha(0.55),
                    });
                } else if slot_pos == layout.cards.len() && !layout.cards.is_empty() {
                    ctx.cmds.push(Command::Line {
                        from: Point::new(slot_r.x - 3.0, cy),
                        to: Point::new(slot_r.x, cy),
                        width: 1.0,
                        color: pal.line.with_alpha(0.55),
                    });
                }
                draw_well(
                    slot_r,
                    radius::CHIP,
                    Some(if state.hovered {
                        pal.raised
                    } else {
                        pal.sheet_2
                    }),
                    pal,
                    ctx.cmds,
                );
                draw_pill_button(
                    ctx,
                    slot_r,
                    None,
                    Some(Icon::Plus),
                    PillVariant::Neutral,
                    state,
                );
            }
        }
        ctx.cmds.push(Command::PopClip);
        if let Some(bar) = &layout.scrollbar {
            let state = WidgetState::from_input(ID_DOCK_SCROLLBAR, input);
            let thumb_alpha = if state.hovered || state.pressed {
                1.0
            } else {
                0.85
            };
            ctx.cmds.push(Command::Rect {
                rect: bar.track,
                radius: DOCK_SCROLLBAR_H * 0.5,
                color: pal.line.with_alpha(0.45),
            });
            ctx.cmds.push(Command::Rect {
                rect: bar.thumb,
                radius: DOCK_SCROLLBAR_H * 0.5,
                color: pal.line_strong.with_alpha(thumb_alpha),
            });
        }
    }
    ctx.cmds.push(Command::PopClip);
}

fn paint_grid_rack_chassis(
    ctx: &mut PaintCtx<'_>,
    layout: &DockLayout,
    track_color: Color,
    input: &InputState,
) {
    if layout.body.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let lane1_h = layout.body.height.min(GRID_LANE_H);
    let lane1_cy = layout.body.y + lane1_h * 0.5;
    let cards_right = layout
        .cards
        .last()
        .map_or(layout.body.x, |c| c.rect.right());
    let open_start_x = layout
        .chain_insert_slots
        .last()
        .map_or(cards_right, |(_, r)| r.right())
        + 8.0;

    let mut gx = layout.body.x - layout.scroll_x + GRID_CELL_W;
    while gx < layout.body.right() - 8.0 {
        if gx >= open_start_x {
            ctx.cmds.push(Command::Line {
                from: Point::new(gx, layout.body.y + 4.0),
                to: Point::new(gx, layout.body.y + lane1_h - 4.0),
                width: 1.0,
                color: pal.line.with_alpha(0.22),
            });
            ctx.cmds.push(Command::Circle {
                center: Point::new(gx, lane1_cy),
                radius: 1.5,
                color: pal.muted.with_alpha(0.28),
            });
        }
        gx += GRID_CELL_W;
    }

    for pair in layout.cards.windows(2) {
        let x0 = pair[0].rect.right();
        let x1 = pair[1].rect.x;
        if x1 > x0 + 1.0 {
            ctx.cmds.push(Command::Line {
                from: Point::new(x0, lane1_cy),
                to: Point::new(x1, lane1_cy),
                width: 1.5,
                color: track_color.with_alpha(0.38),
            });
        }
    }

    let Some(lane2_r) = layout.parallel_lane else {
        return;
    };

    ctx.cmds.push(Command::RoundedRect {
        rect: lane2_r,
        radii: [radius::CARD; 4],
        fill: pal.well.with_alpha(0.34),
        border_width: 1.0,
        border_color: track_color.with_alpha(0.26),
    });

    let mut lgx = lane2_r.x + GRID_CELL_W;
    while lgx < lane2_r.right() - 8.0 {
        ctx.cmds.push(Command::Line {
            from: Point::new(lgx, lane2_r.y + 5.0),
            to: Point::new(lgx, lane2_r.bottom() - 5.0),
            width: 1.0,
            color: pal.line.with_alpha(0.18),
        });
        lgx += GRID_CELL_W;
    }

    let lane2_cy = lane2_r.center().y;
    let split_x = (lane2_r.x + 8.0).min(lane2_r.right());
    let sum_x = (lane2_r.right() - 10.0).max(split_x + 12.0);
    let bus_col = track_color.with_alpha(0.52);

    ctx.cmds.push(Command::Line {
        from: Point::new(split_x, lane1_cy),
        to: Point::new(split_x, lane2_cy),
        width: 1.5,
        color: bus_col,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(split_x, lane2_cy),
        to: Point::new((lane2_r.x + 15.0).min(sum_x), lane2_cy),
        width: 1.5,
        color: bus_col,
    });
    ctx.cmds.push(Command::Circle {
        center: Point::new(split_x, lane1_cy),
        radius: 2.6,
        color: track_color.with_alpha(0.84),
    });
    ctx.cmds.push(Command::Circle {
        center: Point::new(split_x, lane2_cy),
        radius: 2.6,
        color: track_color.with_alpha(0.84),
    });

    if sum_x > open_start_x + 4.0 {
        ctx.cmds.push(Command::Line {
            from: Point::new(open_start_x, lane1_cy),
            to: Point::new(sum_x, lane1_cy),
            width: 1.25,
            color: track_color.with_alpha(0.24),
        });
    }
    ctx.cmds.push(Command::Line {
        from: Point::new(sum_x, lane2_cy),
        to: Point::new(sum_x, lane1_cy),
        width: 1.5,
        color: track_color.with_alpha(0.42),
    });
    ctx.cmds.push(Command::Circle {
        center: Point::new(sum_x, lane1_cy),
        radius: 2.6,
        color: track_color.with_alpha(0.76),
    });
    ctx.cmds.push(Command::Circle {
        center: Point::new(sum_x, lane2_cy),
        radius: 2.6,
        color: track_color.with_alpha(0.76),
    });

    let badge_r = Rect::new(lane2_r.x + 16.0, lane2_cy - 10.0, 40.0, 20.0);
    if badge_r.right() + 4.0 <= layout.parallel_add_btn.x {
        ctx.cmds.push(Command::RoundedRect {
            rect: badge_r,
            radii: [radius::CHIP; 4],
            fill: track_color.with_alpha(0.16),
            border_width: 0.75,
            border_color: track_color.with_alpha(0.36),
        });
        ctx.text.draw_label(
            "路线 B",
            &type_scale::CAPTION_10,
            badge_r,
            TextAlign::Center,
            pal.sub,
            ctx.cmds,
        );
    }

    if !layout.parallel_add_btn.is_empty() {
        let lbl = if layout.parallel_add_btn.width >= 196.0 {
            "并行插入模块 · 建立并行流"
        } else {
            "并行插入模块"
        };
        draw_pill_button(
            ctx,
            layout.parallel_add_btn,
            Some(lbl),
            Some(Icon::Plus),
            PillVariant::Tinted(track_color),
            WidgetState::from_input(ID_DOCK_ADD_PARALLEL_LANE, input),
        );

        let lane_x0 = layout.parallel_add_btn.right() + 8.0;
        if sum_x > lane_x0 + 6.0 {
            ctx.cmds.push(Command::Line {
                from: Point::new(lane_x0, lane2_cy),
                to: Point::new(sum_x, lane2_cy),
                width: 1.5,
                color: track_color.with_alpha(0.32),
            });
        }
        let hint_x = layout.parallel_add_btn.right() + 16.0;
        let hint_w = sum_x - 14.0 - hint_x;
        if hint_w >= 210.0 && lane2_r.height >= 64.0 {
            let hint_r = Rect::new(hint_x, lane2_cy - 20.0, hint_w, 16.0);
            ctx.text.draw_label(
                "固定 1×1 · 2×1 · 3×1 模块网格 · 并行信号汇入主线",
                &type_scale::CAPTION_10,
                hint_r,
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
    }
}

fn paint_card_mod_toggle(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    mod_state: &ModulatorDockState,
    input: &InputState,
) {
    let pal = ctx.palette;
    let r = card.mod_toggle_rect;
    let wid = ID_DEV_MOD_TOGGLE_BASE.child(dev.id);
    let hovered = input.hovered() == Some(wid);
    let expanded = mod_state.is_expanded(dev.id);
    let active_mods = mod_state.slots_for_device(dev.id).count();
    let has_activity = active_mods > 0 || mod_state.device_has_mod_activity(dev);
    let fill = if expanded {
        pal.playhead.with_alpha(0.22)
    } else if hovered {
        pal.sheet_3
    } else if has_activity {
        pal.playhead.with_alpha(0.12)
    } else {
        pal.sheet_2
    };
    ctx.cmds.push(Command::RoundedRect {
        rect: r,
        radii: [radius::CHIP; 4],
        fill,
        border_width: if expanded || has_activity { 1.0 } else { 0.0 },
        border_color: if expanded || has_activity {
            pal.playhead.with_alpha(0.60)
        } else {
            Color::TRANSPARENT
        },
    });
    if active_mods > 0 {
        let lbl = format!("{active_mods}");
        ctx.text.draw_label(
            &lbl,
            &type_scale::CAPTION_10,
            r,
            TextAlign::Center,
            if expanded { pal.ink } else { pal.playhead },
            ctx.cmds,
        );
    } else {
        draw_icon(
            Icon::Automation,
            r.inflate(-3.0),
            if expanded || has_activity {
                pal.playhead
            } else if hovered {
                pal.ink
            } else {
                pal.muted
            },
            ctx.cmds,
        );
    }
}

fn paint_mod_strip(
    ctx: &mut PaintCtx<'_>,
    strip: &ModStripLayout,
    mod_state: &ModulatorDockState,
    track_color: Color,
    input: &InputState,
) {
    let pal = ctx.palette;
    draw_well(strip.rect, radius::CONTROL, Some(pal.well), pal, ctx.cmds);
    let add_wid = ID_MOD_ADD_BTN_BASE.child(strip.device_id);
    draw_pill_button(
        ctx,
        strip.add_btn,
        None,
        Some(Icon::Plus),
        PillVariant::Neutral,
        WidgetState::from_input(add_wid, input),
    );
    if strip.slots.is_empty() {
        let hint_r = Rect::new(
            strip.add_btn.right() + 6.0,
            strip.rect.y,
            (strip.rect.right() - strip.add_btn.right() - 10.0).max(0.0),
            strip.rect.height,
        );
        if hint_r.width >= 36.0 {
            ctx.text.draw_label(
                "+ 添加调制器 (LFO / Env / Macro)",
                &type_scale::CAPTION_10,
                hint_r,
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
        return;
    }

    for slot_l in &strip.slots {
        let Some(slot) = mod_state.slots.iter().find(|s| s.slot_id == slot_l.slot_id) else {
            continue;
        };
        let is_mapping = mod_state.mapping_slot == Some((strip.device_id, slot.slot_id));
        let is_selected = mod_state.selected_slot == Some((strip.device_id, slot.slot_id));
        let chip_wid = ID_MOD_CHIP_BASE.child(slot.slot_id);
        let chip_hov = input.hovered() == Some(chip_wid);

        ctx.cmds.push(Command::RoundedRect {
            rect: slot_l.chip_rect,
            radii: [radius::CHIP; 4],
            fill: if is_mapping {
                pal.playhead.with_alpha(0.22)
            } else if is_selected {
                pal.raised
            } else if chip_hov {
                pal.sheet_3
            } else {
                pal.sheet_2
            },
            border_width: if is_mapping || is_selected { 1.25 } else { 0.0 },
            border_color: if is_mapping {
                pal.playhead
            } else if is_selected {
                pal.select
            } else {
                Color::TRANSPARENT
            },
        });

        // Live phase / value indicator dot
        let dot_x = slot_l.chip_rect.x + 7.0;
        let dot_y = slot_l.chip_rect.center().y + (0.5 - slot.live_value.clamp(0.0, 1.0)) * 5.0;
        let dot_r = 2.4 + slot.phase.clamp(0.0, 1.0) * 1.1;
        ctx.cmds.push(Command::Circle {
            center: Point::new(dot_x, dot_y),
            radius: dot_r,
            color: if is_mapping {
                pal.playhead
            } else {
                track_color
            },
        });

        // Slot name
        let name_x = dot_x + 6.0;
        let name_end = if !slot_l.depth_rect.is_empty() {
            slot_l.depth_rect.x - 2.0
        } else {
            slot_l.map_btn.x - 2.0
        };
        let name_w = (name_end - name_x).max(0.0);
        if name_w >= 12.0 {
            ctx.text.draw_label(
                &slot.name,
                &type_scale::CAPTION_10,
                Rect::new(name_x, slot_l.chip_rect.y, name_w, slot_l.chip_rect.height),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
        }

        // Depth badge
        if !slot_l.depth_rect.is_empty() {
            let depth = slot.targets.first().map_or(0.0, |t| t.depth);
            let badge = format!("{:+.0}%", depth * 100.0);
            let depth_wid = ID_MOD_DEPTH_BASE.child(slot.slot_id);
            let depth_hov = input.hovered() == Some(depth_wid);
            ctx.cmds.push(Command::RoundedRect {
                rect: slot_l.depth_rect,
                radii: [3.0; 4],
                fill: if depth_hov {
                    pal.playhead.with_alpha(0.24)
                } else {
                    pal.playhead.with_alpha(0.12)
                },
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
            ctx.text.draw_label(
                &badge,
                &type_scale::CAPTION_10,
                slot_l.depth_rect,
                TextAlign::Center,
                pal.playhead,
                ctx.cmds,
            );
        }

        // `->` Modulate-Map button
        let map_wid = ID_MOD_MAP_BTN_BASE.child(slot.slot_id);
        let map_hov = input.hovered() == Some(map_wid);
        ctx.cmds.push(Command::RoundedRect {
            rect: slot_l.map_btn,
            radii: [3.0; 4],
            fill: if is_mapping {
                pal.playhead
            } else if map_hov {
                pal.playhead.with_alpha(0.20)
            } else {
                pal.sheet
            },
            border_width: 0.75,
            border_color: if is_mapping { pal.playhead } else { pal.line },
        });
        ctx.text.draw_label(
            "→",
            &type_scale::CAPTION_10,
            slot_l.map_btn,
            TextAlign::Center,
            if is_mapping { pal.on_primary } else { pal.ink },
            ctx.cmds,
        );

        // Remove / clear `×` button
        let rem_wid = ID_MOD_REMOVE_BTN_BASE.child(slot.slot_id);
        let rem_hov = input.hovered() == Some(rem_wid);
        draw_icon(
            Icon::Close,
            slot_l.remove_btn.inflate(-2.0),
            if rem_hov { pal.record } else { pal.muted },
            ctx.cmds,
        );
    }
}

fn paint_card_mod_map_targets(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    mod_state: &ModulatorDockState,
    input: &InputState,
) {
    let pal = ctx.palette;
    let active_slot = mod_state.active_mapping_slot();
    for &(pid, kr) in &card.knob_rects {
        let wid = ID_DEV_PARAM_BASE.child(pid);
        let hovered = input.hovered() == Some(wid);
        let mapped_depth = active_slot.and_then(|slot| {
            slot.targets
                .iter()
                .find(|t| t.device_id == dev.id && t.param_id == pid)
                .map(|t| t.depth)
        });
        let ring_r = kr.inflate(-1.0);
        let fill = if hovered {
            pal.select.with_alpha(0.20)
        } else if mapped_depth.is_some() {
            pal.select.with_alpha(0.14)
        } else {
            pal.select.with_alpha(0.06)
        };
        ctx.cmds.push(Command::RoundedRect {
            rect: ring_r,
            radii: [radius::CONTROL; 4],
            fill,
            border_width: if hovered || mapped_depth.is_some() {
                1.5
            } else {
                1.0
            },
            border_color: if hovered || mapped_depth.is_some() {
                pal.select
            } else {
                pal.select.with_alpha(0.55)
            },
        });
        if let Some(depth) = mapped_depth {
            let badge = format!("{:+.0}%", depth * 100.0);
            let br = Rect::new(
                (ring_r.right() - 32.0).max(ring_r.x),
                ring_r.y + 1.0,
                31.0_f32.min(ring_r.width),
                12.0,
            );
            ctx.cmds.push(Command::RoundedRect {
                rect: br,
                radii: [3.0; 4],
                fill: pal.select,
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
            ctx.text.draw_label(
                &badge,
                &type_scale::CAPTION_10,
                br,
                TextAlign::Center,
                pal.on_primary,
                ctx.cmds,
            );
        }
    }
}

fn paint_mixer_mod_map_targets(ctx: &mut PaintCtx<'_>, mixer: &MixerLayout, input: &InputState) {
    let pal = ctx.palette;
    for st in &mixer.strips {
        for (wid, r) in [
            (
                crate::mixer::ID_MIX_PAN_BASE.child(st.track_id),
                Some(st.pan_rect),
            ),
            (crate::mixer::ID_MIX_FX_BASE.child(st.track_id), st.fx_rect),
            (
                crate::mixer::ID_MIX_ROOM_BASE.child(st.track_id),
                st.room_rect,
            ),
            (
                crate::mixer::ID_MIX_FADER_BASE.child(st.track_id),
                Some(st.fader_rect),
            ),
        ] {
            if let Some(target_r) = r.filter(|rect| !rect.is_empty()) {
                let hovered = input.hovered() == Some(wid);
                ctx.cmds.push(Command::RoundedRect {
                    rect: target_r,
                    radii: [radius::CHIP; 4],
                    fill: pal.select.with_alpha(if hovered { 0.22 } else { 0.08 }),
                    border_width: if hovered { 1.5 } else { 1.0 },
                    border_color: pal.select.with_alpha(if hovered { 1.0 } else { 0.55 }),
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_clip_dock_editor(
    ctx: &mut PaintCtx<'_>,
    body: Rect,
    clip_ed: &ClipDockLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    clip_state: &ClipDockState,
    track_color: Color,
    input: &InputState,
    mut overlay: Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    draw_well(body, radius::CARD, Some(pal.raised), pal, ctx.cmds);
    let Some(clip) = vm.clips.iter().find(|c| c.id == clip_ed.clip_id) else {
        ctx.text.draw_label(
            "未选择片段 — 请在编排视图点击音频或 MIDI 片段",
            &type_scale::BODY_12,
            body,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
        return;
    };

    let extras = clip_state.extras(clip.id);
    let is_midi = clip.kind == ClipKindVm::Midi;
    let bar_ticks = vm.bar_ticks().max(1.0);
    let start_bar = (clip.start_tick / bar_ticks) + 1.0;
    let length_bars = clip.length_ticks / bar_ticks;
    let fade_in_beats = (clip.fade_in_ticks / PPQ) as f32;
    let fade_out_beats = (clip.fade_out_ticks / PPQ) as f32;
    let ph_rel_beats = ((vm.playhead_tick - clip.start_tick) / PPQ).max(0.0);

    // 1. Overview Header Bar
    let hdr = clip_ed.header_rect;
    ctx.cmds.push(Command::Rect {
        rect: Rect::new(hdr.x + 2.0, hdr.y + 4.0, 3.0, (hdr.height - 8.0).max(4.0)),
        radius: 1.5,
        color: track_color,
    });
    let hdr_right_lim = [clip_ed.mute_btn, clip_ed.loop_btn, clip_ed.open_edit_btn]
        .iter()
        .filter(|r| !r.is_empty())
        .map(|r| r.x)
        .fold(hdr.right(), f32::min);
    let title_w = (hdr_right_lim - (hdr.x + 12.0) - 6.0).max(0.0);
    if title_w >= 24.0 {
        let title = format!(
            "{} · {}  起 {:.1} 小节  长 {:.1} 小节  播放头 +{:.1} 拍",
            clip.title,
            if is_midi {
                "MIDI 片段"
            } else {
                "音频片段"
            },
            start_bar,
            length_bars,
            ph_rel_beats
        );
        ctx.text.draw_label(
            &title,
            &type_scale::LABEL_12,
            Rect::new(hdr.x + 12.0, hdr.y, title_w, hdr.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }

    if !clip_ed.mute_btn.is_empty() {
        draw_pill_button(
            ctx,
            clip_ed.mute_btn,
            Some(if clip.muted { "已静音" } else { "静音" }),
            None,
            if clip.muted {
                PillVariant::Tinted(pal.record)
            } else {
                PillVariant::Neutral
            },
            WidgetState::from_input(ID_CLIP_DOCK_MUTE, input).active(clip.muted),
        );
    }
    if !clip_ed.loop_btn.is_empty() {
        draw_pill_button(
            ctx,
            clip_ed.loop_btn,
            Some(if clip.loop_enabled {
                "循环 开"
            } else {
                "循环 关"
            }),
            None,
            if clip.loop_enabled {
                PillVariant::Tinted(pal.playhead)
            } else {
                PillVariant::Neutral
            },
            WidgetState::from_input(ID_CLIP_DOCK_LOOP, input).active(clip.loop_enabled),
        );
    }
    draw_pill_button(
        ctx,
        clip_ed.open_edit_btn,
        Some(if is_midi {
            "钢琴卷帘"
        } else {
            "拼接视图"
        }),
        None,
        PillVariant::Primary,
        WidgetState::from_input(ID_CLIP_DOCK_OPEN_EDIT, input),
    );

    // 2. Knobs: Gain / Transpose / Fine Pitch / Fade In / Fade Out
    let gain_n = ((clip.gain_db + 24.0) / 36.0).clamp(0.0, 1.0);
    let gain_txt = format!("{:+.1} dB", clip.gain_db);
    let trans_n = ((clip.transpose as f32 + 24.0) / 48.0).clamp(0.0, 1.0);
    let trans_txt = format!("{:+} st", clip.transpose);
    let fine_n = ((extras.fine_pitch_cents as f32 + 50.0) / 100.0).clamp(0.0, 1.0);
    let fine_txt = format!("{:+} ct", extras.fine_pitch_cents);
    let fi_n = (fade_in_beats / 4.0).clamp(0.0, 1.0);
    let fi_txt = format!("{:.2} b", fade_in_beats);
    let fo_n = (fade_out_beats / 4.0).clamp(0.0, 1.0);
    let fo_txt = format!("{:.2} b", fade_out_beats);

    let knob_style = if clip_ed.transpose_knob.width < 52.0 || clip_ed.transpose_knob.height < 54.0
    {
        KnobStyle::Mini
    } else {
        KnobStyle::Standard
    };
    for (wid, rect, val, def, bip, lbl, ro) in [
        (
            ID_CLIP_DOCK_GAIN,
            clip_ed.gain_knob,
            gain_n,
            24.0 / 36.0,
            true,
            "增益",
            gain_txt.as_str(),
        ),
        (
            ID_CLIP_DOCK_TRANSPOSE,
            clip_ed.transpose_knob,
            trans_n,
            0.5,
            true,
            "移调",
            trans_txt.as_str(),
        ),
        (
            ID_CLIP_DOCK_PITCH_FINE,
            clip_ed.pitch_fine_knob,
            fine_n,
            0.5,
            true,
            "微调",
            fine_txt.as_str(),
        ),
        (
            ID_CLIP_DOCK_FADE_IN,
            clip_ed.fade_in_knob,
            fi_n,
            0.0,
            false,
            "淡入",
            fi_txt.as_str(),
        ),
        (
            ID_CLIP_DOCK_FADE_OUT,
            clip_ed.fade_out_knob,
            fo_n,
            0.0,
            false,
            "淡出",
            fo_txt.as_str(),
        ),
    ] {
        if !rect.is_empty() {
            let _ = draw_knob(
                ctx,
                rect,
                &KnobSpec::new(val, track_color)
                    .default_value(def)
                    .bipolar(bip)
                    .style(knob_style)
                    .label(lbl)
                    .readout(ro),
                WidgetState::from_input(wid, input),
            );
        }
    }

    if is_midi && clip.id == vm.selected_clip_id {
        let x = clip_ed.transpose_knob.right() + 10.0;
        let width = clip_ed.preview_rect.x - x - 8.0;
        let y = clip_ed.transpose_knob.y;
        if width >= 90.0 && clip_ed.transpose_knob.height >= 54.0 {
            ctx.text.draw_label(
                &format!("{} 个音符", vm.midi_notes.len()),
                &type_scale::LABEL_12,
                Rect::new(x, y + 2.0, width, 16.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            if let Some(first) = vm.midi_notes.first() {
                let (mut lo, mut hi) = (first.pitch, first.pitch);
                let (mut soft, mut loud) = (first.velocity, first.velocity);
                for note in &vm.midi_notes {
                    lo = lo.min(note.pitch);
                    hi = hi.max(note.pitch);
                    soft = soft.min(note.velocity);
                    loud = loud.max(note.velocity);
                }
                let name = |p| crate::piano_roll::pitch_label(p).unwrap_or_default();
                for (i, text) in [
                    format!("音域  {} – {}", name(lo), name(hi)),
                    format!("力度  {soft} – {loud}"),
                ]
                .iter()
                .enumerate()
                {
                    ctx.text.draw_label(
                        text,
                        &type_scale::CAPTION_10,
                        Rect::new(x, y + 20.0 + i as f32 * 16.0, width, 15.0),
                        TextAlign::Start,
                        pal.sub,
                        ctx.cmds,
                    );
                }
            }
        }
    }

    // 3. Secondary Clip Controls: Warp Mode / Stretch Ratio / Linked Envelope / Loop Start-Len / Follow Action
    if !clip_ed.warp_mode_btn.is_empty() {
        let warp_lbl = format!("Warp: {}", extras.warp_mode);
        draw_select_chip(
            ctx,
            clip_ed.warp_mode_btn,
            &warp_lbl,
            WidgetState::from_input(ID_CLIP_DOCK_WARP_MODE, input)
                .active(extras.warp_mode != "关闭"),
        );
    }
    if !clip_ed.stretch_ratio_field.is_empty() {
        let stretch_lbl = format!("比例 {:.2}×", extras.stretch_ratio);
        draw_scrub_field(
            ctx,
            clip_ed.stretch_ratio_field,
            &stretch_lbl,
            None,
            TextAlign::Center,
            WidgetState::from_input(ID_CLIP_DOCK_STRETCH_RATIO, input),
        );
    }
    if !clip_ed.env_link_btn.is_empty() {
        draw_pill_button(
            ctx,
            clip_ed.env_link_btn,
            Some(if extras.envelope_linked {
                "包络 关联"
            } else {
                "包络 独立"
            }),
            Some(Icon::Link),
            PillVariant::Neutral,
            WidgetState::from_input(ID_CLIP_DOCK_ENV_LINK, input).active(extras.envelope_linked),
        );
    }
    if !clip_ed.loop_start_field.is_empty() {
        let ls_lbl = format!("起 {:.2} 小节", extras.loop_start_bars + 1.0);
        draw_scrub_field(
            ctx,
            clip_ed.loop_start_field,
            &ls_lbl,
            None,
            TextAlign::Center,
            WidgetState::from_input(ID_CLIP_DOCK_LOOP_START, input),
        );
    }
    if !clip_ed.loop_len_field.is_empty() {
        let ll_lbl = format!("长 {:.2} 小节", clip.loop_bars.max(0.25));
        draw_scrub_field(
            ctx,
            clip_ed.loop_len_field,
            &ll_lbl,
            None,
            TextAlign::Center,
            WidgetState::from_input(ID_CLIP_DOCK_LOOP_LEN, input),
        );
    }
    if !clip_ed.follow_action_btn.is_empty() {
        draw_select_chip(
            ctx,
            clip_ed.follow_action_btn,
            extras.follow_action.label(),
            WidgetState::from_input(ID_CLIP_DOCK_FOLLOW_ACTION, input)
                .active(extras.follow_action != ClipFollowAction::None),
        );
    }
    let active_ratio = vm
        .clip_warp(clip.id)
        .map_or(extras.stretch_ratio, |w| w.ratio);
    for (idx, &(ratio, r)) in clip_ed.warp_ratio_chips.iter().enumerate() {
        if !r.is_empty() {
            let lbl = format!("{ratio:.1}x");
            let active = (active_ratio - ratio).abs() < 0.04;
            draw_pill_button(
                ctx,
                r,
                Some(&lbl),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_CLIP_DOCK_WARP_RATIO_CHIP_BASE.child(idx as u64), input)
                    .active(active),
            );
        }
    }
    for (idx, &(take_id, r)) in clip_ed.comp_lane_chips.iter().enumerate() {
        if !r.is_empty() {
            let lbl = format!("T{}", idx + 1);
            let solo = vm
                .comp_takes
                .iter()
                .find(|t| t.id == take_id)
                .is_some_and(|t| t.solo);
            draw_pill_button(
                ctx,
                r,
                Some(&lbl),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_CLIP_DOCK_COMP_LANE_BASE.child(take_id), input)
                    .active(solo),
            );
        }
    }

    // 4. Right Embedded Docked PianoRoll (MIDI, per D13) or Audio Waveform / Warp Preview
    let pr = clip_ed.preview_rect;
    if let Some(dpr) = &clip_ed.docked_piano_roll {
        ctx.cmds.push(Command::PushClip(pr));
        crate::piano_roll::paint_piano_roll_with_overlay(
            ctx,
            dpr,
            vm,
            ws,
            input,
            None,
            overlay.as_deref_mut(),
        );
        ctx.cmds.push(Command::PopClip);
        return;
    }
    if !pr.is_empty() && pr.width >= 60.0 && pr.height >= 40.0 {
        draw_well(pr, radius::CONTROL, Some(pal.canvas), pal, ctx.cmds);
        ctx.cmds.push(Command::PushRoundedClip {
            rect: pr,
            radius: radius::CONTROL,
        });

        let ruler_h = 18.0;
        let ruler_r = Rect::new(pr.x, pr.y, pr.width, ruler_h);
        ctx.cmds.push(Command::Rect {
            rect: ruler_r,
            radius: 0.0,
            color: pal.sheet_2.with_alpha(0.65),
        });
        let total_bars = length_bars.ceil().max(1.0) as u32;
        let bar_w = pr.width / length_bars.max(0.25) as f32;
        for b in 0..=total_bars {
            let bx = pr.x + b as f32 * bar_w;
            if bx > pr.right() {
                break;
            }
            ctx.cmds.push(Command::Line {
                from: Point::new(bx, pr.y),
                to: Point::new(bx, pr.bottom()),
                width: 0.75,
                color: pal.line.with_alpha(0.5),
            });
            if b < total_bars && bar_w >= 18.0 {
                let lbl = format!("{}", (start_bar.floor() as u32) + b);
                ctx.text.draw_label(
                    &lbl,
                    &type_scale::CAPTION_10,
                    Rect::new(bx + 3.0, ruler_r.y, 24.0, ruler_h),
                    TextAlign::Start,
                    pal.muted,
                    ctx.cmds,
                );
            }
        }

        if !is_midi && clip.loop_enabled && length_bars > 0.0 {
            let ls_frac = (extras.loop_start_bars / length_bars as f32).clamp(0.0, 0.95);
            let ll_frac =
                (clip.loop_bars.max(0.25) / length_bars as f32).clamp(0.05, 1.0 - ls_frac);
            let lx = pr.x + ls_frac * pr.width;
            let lw = (ll_frac * pr.width).max(6.0);
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(lx, ruler_r.y + 2.0, lw, 4.0),
                radius: 2.0,
                color: pal.playhead,
            });
        }

        if !is_midi {
            let env_tag = if extras.envelope_linked {
                "关联包络"
            } else {
                "独立包络"
            };
            ctx.text.draw_label(
                env_tag,
                &type_scale::CAPTION_10,
                Rect::new(pr.x + 6.0, ruler_r.y, (pr.width - 12.0).max(0.0), ruler_h),
                TextAlign::End,
                if extras.envelope_linked {
                    pal.select
                } else {
                    pal.playhead
                },
                ctx.cmds,
            );
        }

        let wave_r = Rect::new(
            pr.x + 4.0,
            ruler_r.bottom() + 4.0,
            (pr.width - 8.0).max(4.0),
            (pr.bottom() - ruler_r.bottom() - 8.0).max(8.0),
        );
        if is_midi {
            let note_bounds = |start: f32, len: f32| {
                if start >= 1.0 {
                    return None;
                }
                let x = (wave_r.x + start.max(0.0) * wave_r.width).min(wave_r.right() - 2.0);
                let width = (len * wave_r.width).max(2.0).min(wave_r.right() - x);
                Some((x, width))
            };
            if clip.id == vm.selected_clip_id && !vm.midi_notes.is_empty() {
                let p_lo = vm.midi_notes.iter().map(|n| n.pitch).min().unwrap_or(48);
                let p_hi = vm
                    .midi_notes
                    .iter()
                    .map(|n| n.pitch)
                    .max()
                    .unwrap_or(72)
                    .max(p_lo + 1);
                let span_b = (clip.length_ticks / PPQ).max(1.0) as f32;
                let span_p = (p_hi - p_lo + 1).max(1) as f32;
                let note_h = (wave_r.height / span_p).clamp(2.5, 6.0);
                for n in &vm.midi_notes {
                    let Some((nx, nw)) = note_bounds(n.start_beat / span_b, n.len_beats / span_b)
                    else {
                        continue;
                    };
                    let ny = wave_r.y
                        + ((p_hi - n.pitch) as f32 / span_p) * (wave_r.height - note_h).max(0.0);
                    ctx.cmds.push(Command::Rect {
                        rect: Rect::new(nx, ny, nw, note_h),
                        radius: 1.5,
                        color: track_color.with_alpha(if n.selected { 1.0 } else { 0.82 }),
                    });
                }
            } else if !clip.mini_notes.is_empty() {
                for n in &clip.mini_notes {
                    let Some((nx, nw)) = note_bounds(n.start_norm, n.len_norm) else {
                        continue;
                    };
                    let ny = wave_r.y
                        + (1.0 - n.pitch_norm.clamp(0.0, 1.0)) * (wave_r.height - 4.0).max(0.0);
                    ctx.cmds.push(Command::Rect {
                        rect: Rect::new(nx, ny, nw, 3.5),
                        radius: 1.5,
                        color: track_color.with_alpha(0.85),
                    });
                }
            } else {
                ctx.text.draw_label(
                    "空 MIDI 片段",
                    &type_scale::CAPTION_10,
                    wave_r,
                    TextAlign::Center,
                    pal.muted,
                    ctx.cmds,
                );
            }
        } else if !clip.peaks.is_empty() {
            draw_waveform_columns(wave_r, &clip.peaks, track_color.with_alpha(0.80), ctx.cmds);
            // Fade-in / Fade-out envelope shading
            let len_t = clip.length_ticks.max(1.0);
            let fi_w = ((clip.fade_in_ticks / len_t) as f32 * wave_r.width)
                .clamp(0.0, wave_r.width * 0.45);
            let fo_w = ((clip.fade_out_ticks / len_t) as f32 * wave_r.width)
                .clamp(0.0, wave_r.width * 0.45);
            if fi_w > 1.0 {
                ctx.cmds.push(Command::Line {
                    from: Point::new(wave_r.x, wave_r.bottom()),
                    to: Point::new(wave_r.x + fi_w, wave_r.y),
                    width: 1.5,
                    color: pal.ink.with_alpha(0.65),
                });
            }
            if fo_w > 1.0 {
                ctx.cmds.push(Command::Line {
                    from: Point::new(wave_r.right() - fo_w, wave_r.y),
                    to: Point::new(wave_r.right(), wave_r.bottom()),
                    width: 1.5,
                    color: pal.ink.with_alpha(0.65),
                });
            }
        } else {
            ctx.text.draw_label(
                "暂无音频波形预览",
                &type_scale::CAPTION_10,
                wave_r,
                TextAlign::Center,
                pal.muted,
                ctx.cmds,
            );
        }

        if !is_midi {
            // Linked vs Unlinked Clip Envelope preview curve
            let mut env_path = PathData::new();
            let env_pts: &[(f32, f32)] = if extras.envelope_linked {
                &[(0.0, 0.38), (0.25, 0.25), (0.65, 0.30), (1.0, 0.22)]
            } else {
                &[(0.0, 0.60), (0.35, 0.20), (0.70, 0.55), (1.0, 0.32)]
            };
            for (i, &(tx, ty)) in env_pts.iter().enumerate() {
                let pt = Point::new(wave_r.x + tx * wave_r.width, wave_r.y + ty * wave_r.height);
                if i == 0 {
                    env_path.move_to(pt);
                } else {
                    env_path.line_to(pt);
                }
            }
            let mut env_st = StrokeStyle::new(
                1.25,
                if extras.envelope_linked {
                    pal.select.with_alpha(0.75)
                } else {
                    pal.playhead.with_alpha(0.85)
                },
            );
            env_st.cap = LineCapStyle::Round;
            ctx.cmds.push(Command::Path {
                path: Arc::new(env_path),
                fill: None,
                stroke: Some(env_st),
            });
        }

        // Live Playhead vertical marker inside preview strip
        let ph_norm = (vm.playhead_tick - clip.start_tick) / clip.length_ticks.max(1.0);
        if (0.0..=1.0).contains(&ph_norm) {
            let ph_x = pr.x + ph_norm as f32 * pr.width;
            let ph_r = Rect::new(
                ph_x - 0.75,
                ruler_r.bottom(),
                1.5,
                (pr.bottom() - ruler_r.bottom()).max(0.0),
            );
            if let Some(ov) = overlay.as_mut() {
                ov.push_playhead(ph_r);
            } else {
                ctx.cmds.push(Command::Line {
                    from: Point::new(ph_x, ruler_r.bottom()),
                    to: Point::new(ph_x, pr.bottom()),
                    width: 1.5,
                    color: pal.playhead,
                });
            }
        }

        ctx.cmds.push(Command::PopClip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{ControlPhase, DeviceParamVm, DeviceVm, V2Action};
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};
    use purloom_widgets::{FilterMode, OscWave};

    #[test]
    fn fixture_ladder_modes_and_knob_readouts_never_truncate_at_1440_and_1280_hidpi() {
        let vm = crate::snapshot::test_fixture_vm();
        let ws = Workspace::default();
        let mut text = TextEngine::bundled_only();
        text.set_scale(1.5);
        let craft = ThemeCraft::for_theme(ThemeId::Night);
        let input = InputState::new();

        for (win_w, win_h) in [(1440.0_f32, 900.0_f32), (1280.0_f32, 720.0_f32)] {
            let left_w = ws.left_width.min(win_w * 0.28);
            let right_w = ws.right_width.min(win_w * 0.28);
            let mid_w = win_w - 16.0 - 16.0 - left_w - right_w;
            let dock_r = Rect::new(
                8.0 + left_w + 8.0,
                win_h - 32.0 - ws.bottom_height,
                mid_w,
                ws.bottom_height,
            );
            let dock_l = layout_dock(dock_r, &vm, &ws);
            assert_eq!(dock_l.cards.len(), 4);

            let ladder = dock_l
                .cards
                .iter()
                .find(|c| c.device_id == 2)
                .expect("Ladder 24 card");
            assert_eq!(ladder.mode_rects.len(), 4);
            for (i, lbl) in ["LP 24", "LP 12", "BP 12", "HP 24"].iter().enumerate() {
                let mr = ladder.mode_rects[i].1;
                let inner_w = (mr.width - 2.0 * (2.0_f32.min(mr.width * 0.1))).max(0.0);
                let style = cards::fitted_mode_label_style(&mut text, lbl, inner_w);
                let shaped = text.shape_line(lbl, &style, Some(inner_w));
                assert!(
                    !shaped.truncated,
                    "Ladder mode {lbl:?} truncated at {win_w}x{win_h}@1.5x (mr={mr:?}, inner_w={inner_w})"
                );
            }

            let tilt = dock_l
                .cards
                .iter()
                .find(|c| c.device_id == 4)
                .expect("Tilt EQ card");
            for (i, lbl) in ["Linear", "Natural"].iter().enumerate() {
                let mr = tilt.mode_rects[i].1;
                let inner_w = (mr.width - 2.0 * (2.0_f32.min(mr.width * 0.1))).max(0.0);
                let style = cards::fitted_mode_label_style(&mut text, lbl, inner_w);
                let shaped = text.shape_line(lbl, &style, Some(inner_w));
                assert!(
                    !shaped.truncated,
                    "Tilt mode {lbl:?} truncated at {win_w}x{win_h}@1.5x (mr={mr:?})"
                );
            }

            for card in &dock_l.cards {
                let dev = vm.devices.iter().find(|d| d.id == card.device_id).unwrap();
                for &(pid, kr) in &card.knob_rects {
                    let p = dev.params.iter().find(|p| p.id == pid).unwrap();
                    let ro_w = (kr.width - 2.0).max(0.0);
                    let style = cards::fitted_readout_style(&mut text, &p.readout, ro_w);
                    let shaped = text.shape_line(&p.readout, &style, Some(ro_w));
                    assert!(
                        !shaped.truncated,
                        "Knob readout {:?} on {} truncated at {win_w}x{win_h}@1.5x (kr={kr:?})",
                        p.readout, dev.name
                    );
                }
                if let Some(eq_r) = card.eq_curve_rect {
                    assert!(
                        eq_r.x >= card.rect.x - 0.01
                            && eq_r.right() <= card.rect.right() + 0.01
                            && eq_r.y >= card.rect.y - 0.01
                            && eq_r.bottom() <= card.rect.bottom() + 0.01
                    );
                    for &(_, nr) in &card.eq_node_rects {
                        assert!(
                            nr.x >= eq_r.x - 0.01
                                && nr.right() <= eq_r.right() + 0.01
                                && nr.y >= eq_r.y - 0.01
                                && nr.bottom() <= eq_r.bottom() + 0.01
                        );
                    }
                }
            }

            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(ThemeId::Night, &craft, &mut text, &mut cmds);
            paint_dock(&mut ctx, dock_r, &dock_l, &vm, &ws, &input);
            assert!(!cmds.is_empty());
        }
    }

    #[test]
    fn interactive_eq_band_node_hit_drag_wheel_and_double_click_clamps_domains() {
        let mut dev = DeviceVm {
            id: 77,
            name: "Peak EQ".into(),
            preset: "Init".into(),
            subtitle: "1.00 kHz · 0.0 dB".into(),
            kind: DeviceKindVm::PeakEq,
            enabled: true,
            osc_wave: OscWave::Sine,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params: vec![
                DeviceParamVm {
                    id: 77_000,
                    key: "freq".into(),
                    label: "Frequency".into(),
                    unit: "Hz".into(),
                    min: 20.0,
                    max: 20_000.0,
                    default: 0.5663233,
                    value: 0.5663233,
                    bipolar: false,
                    mod_range: None,
                    readout: "1.00 kHz".into(),
                },
                DeviceParamVm {
                    id: 77_001,
                    key: "q".into(),
                    label: "Q".into(),
                    unit: String::new(),
                    min: 0.1,
                    max: 40.0,
                    default: 0.3264411,
                    value: 0.3264411,
                    bipolar: false,
                    mod_range: None,
                    readout: "0.71".into(),
                },
                DeviceParamVm {
                    id: 77_002,
                    key: "gain_db".into(),
                    label: "Gain".into(),
                    unit: "dB".into(),
                    min: -24.0,
                    max: 24.0,
                    default: 0.5,
                    value: 0.5,
                    bipolar: true,
                    mod_range: None,
                    readout: "0.0 dB".into(),
                },
            ],
            presets: Vec::new(),
            active_param_page: 0,
            surface: None,
            show_all_params: false,
            container: None,
        };
        let mut vm = StudioViewModel::empty(Some("EQ Test"));
        vm.devices.push(dev.clone());
        let ws = Workspace::default();
        let dock_r = Rect::new(0.0, 0.0, 420.0, 260.0);
        let dock_l = layout_dock(dock_r, &vm, &ws);
        let card = &dock_l.cards[0];
        let eq_r = card.eq_curve_rect.expect("PeakEq curve rect");
        let node_r = card.eq_node_rects[0].1;

        let mut hits = HitStack::new();
        register_dock_hits(&dock_l, &mut hits);
        let hit_node = hits.hit(node_r.center(), Sense::DRAG).expect("EQ node hit");
        assert_eq!(hit_node.id, ID_EQ_NODE_BASE.child(77 * 16));

        let mut state = EqCurveInteractiveState::default();
        assert_eq!(
            EqCurveInteractiveState::hit_test_band(card, node_r.center()),
            Some(0)
        );
        let sess = state
            .begin_drag(card, &dev, node_r.center())
            .expect("begin drag");

        // Drag far past top-right corner -> clamped to 20 kHz and +24 dB
        let far_top_right = Point::new(sess.plot_rect.right() + 50.0, sess.plot_rect.y - 50.0);
        let upd = state.update_drag(&mut dev, far_top_right, false);
        assert!(upd.iter().any(|a| matches!(
            a,
            V2Action::SetDeviceParam {
                param_key,
                value,
                phase: ControlPhase::Update,
                ..
            } if param_key == "freq" && (*value - 1.0).abs() < 1e-4
        )));
        assert!(upd.iter().any(|a| matches!(
            a,
            V2Action::SetDeviceParam {
                param_key,
                value,
                phase: ControlPhase::Update,
                ..
            } if param_key == "gain_db" && (*value - 1.0).abs() < 1e-4
        )));

        // Drag far past bottom-left corner -> clamped to 20 Hz and -24 dB
        let far_bot_left = Point::new(sess.plot_rect.x - 50.0, sess.plot_rect.bottom() + 50.0);
        let _ = state.update_drag(&mut dev, far_bot_left, false);
        assert!(dev.params[0].value.abs() < 1e-4);
        assert!(dev.params[2].value.abs() < 1e-4);
        let end = state.end_drag(&dev);
        assert!(end.iter().all(|a| matches!(
            a,
            V2Action::SetDeviceParam {
                phase: ControlPhase::End,
                ..
            }
        )));

        // Wheel up repeatedly -> Q clamps strictly <= 18.0 (norm < 1.0 because max is 40.0)
        for _ in 0..40 {
            let w_acts = apply_eq_band_wheel(&mut dev, 5.0, false);
            assert_eq!(w_acts.len(), 1);
        }
        let max_q_norm = (18.0_f32 / 0.1).ln() / (40.0_f32 / 0.1).ln();
        assert!(
            (dev.params[1].value - max_q_norm).abs() < 1e-4,
            "Q exceeded 18.0 clamp: norm={}",
            dev.params[1].value
        );

        // Wheel down repeatedly -> Q clamps >= 0.1
        for _ in 0..40 {
            let _ = apply_eq_band_wheel(&mut dev, -5.0, false);
        }
        assert!(dev.params[1].value.abs() < 1e-4);

        // Double-click -> resets freq, Q, gain_db to defaults
        let rst = apply_eq_band_double_click(&mut dev);
        assert_eq!(rst.len(), 3);
        assert!((dev.params[0].value - dev.params[0].default).abs() < 1e-5);
        assert!((dev.params[1].value - dev.params[1].default).abs() < 1e-5);
        assert!((dev.params[2].value - dev.params[2].default).abs() < 1e-5);
        assert!(eq_r.width > 0.0);
    }

    #[test]
    fn modulator_slot_strip_expand_add_map_and_remove_stay_within_card_bounds() {
        let vm = crate::snapshot::test_fixture_vm();
        let ws = Workspace::default();
        let dock_r = Rect::new(280.0, 560.0, 844.0, 300.0);
        let mut mod_state = ModulatorDockState::default();
        mod_state.sync_from_vm(&vm);

        let track_devs: Vec<&DeviceVm> = vm.devices.iter().collect();
        let dev1 = track_devs.first().expect("selected track device").id;
        let dev2 = track_devs.last().copied().unwrap_or(track_devs[0]);
        let target_param = dev2.params.first().expect("device param");

        let lfo_id = mod_state.add_slot(dev1, ModulatorSlotKind::Lfo);
        let env_id = mod_state.add_slot(dev1, ModulatorSlotKind::EnvFollower);
        mod_state.toggle_mapping(dev1, lfo_id);
        mod_state.assign_target(
            lfo_id,
            dev2.id,
            target_param.id,
            target_param.key.clone(),
            target_param.label.clone(),
            0.25,
        );

        let dock_l = layout_dock_with_state(dock_r, &vm, &ws, &mod_state);
        assert_eq!(dock_l.cards.len(), track_devs.len());
        let card1 = dock_l.cards.iter().find(|c| c.device_id == dev1).unwrap();
        let strip = card1
            .mod_strip
            .as_ref()
            .expect("expanded mod strip on dev1");
        assert!(strip.rect.y >= dock_l.body.y - 0.01);
        assert!(strip.rect.bottom() <= card1.rect.y + 0.01);
        assert_eq!(strip.slots.len(), 2);

        let mut hits = HitStack::new();
        register_dock_hits(&dock_l, &mut hits);
        assert!(hits.hit(strip.add_btn.center(), Sense::CLICK).is_some());
        assert!(hits
            .hit(strip.slots[0].map_btn.center(), Sense::CLICK)
            .is_some());
        assert!(hits
            .hit(strip.slots[0].remove_btn.center(), Sense::CLICK)
            .is_some());

        let mut text = TextEngine::bundled_only();
        let craft = ThemeCraft::for_theme(ThemeId::Night);
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(ThemeId::Night, &craft, &mut text, &mut cmds);
        paint_dock_with_state(
            &mut ctx,
            dock_r,
            &dock_l,
            &vm,
            &ws,
            &InputState::new(),
            &mod_state,
            &ClipDockState::default(),
            None,
        );
        assert!(!cmds.is_empty());

        let removed = mod_state.remove_slot(env_id);
        assert!(removed.is_empty());
        assert_eq!(mod_state.slots_for_device(dev1).count(), 1);
    }

    #[test]
    fn bottom_tab_clip_editor_compact_midi_preserves_last_tick() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let clip = vm
            .clips
            .iter()
            .find(|c| c.kind == ClipKindVm::Midi)
            .unwrap();
        vm.selected_clip_id = clip.id;
        vm.midi_notes = vec![crate::snapshot::MidiNoteVm {
            start_beat: ((clip.length_ticks - 1.0) / PPQ) as f32,
            len_beats: (1.0 / PPQ) as f32,
            ..Default::default()
        }];
        let ws = Workspace {
            bottom_tab: BottomTab::Clip,
            ..Workspace::default()
        };
        let rect = Rect::new(280.0, 400.0, 520.0, 156.0);
        let layout = layout_dock(rect, &vm, &ws);
        let editor = layout.clip_editor.as_ref().unwrap();
        assert!(editor.docked_piano_roll.is_none());
        let right = editor.preview_rect.right() - 4.0;
        let mut text = TextEngine::bundled_only();
        let craft = ThemeCraft::for_theme(ThemeId::Night);
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(ThemeId::Night, &craft, &mut text, &mut cmds);
        paint_dock(&mut ctx, rect, &layout, &vm, &ws, &InputState::new());
        assert!(cmds.iter().any(|cmd| matches!(
            cmd,
            Command::Rect { rect, .. }
                if (rect.right() - right).abs() < 0.01 && rect.width > 0.0 && rect.width <= 2.0
        )));
    }

    #[test]
    fn bottom_tab_clip_editor_renders_audio_and_midi_across_all_five_themes() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let ws = Workspace {
            bottom_tab: BottomTab::Clip,
            ..Workspace::default()
        };
        let mut clip_state = ClipDockState::default();
        clip_state.sync_from_vm(&vm);

        let midi_id = vm
            .clips
            .iter()
            .find(|c| c.kind == ClipKindVm::Midi)
            .expect("midi clip")
            .id;
        let audio_id = vm
            .clips
            .iter()
            .find(|c| c.kind == ClipKindVm::Audio)
            .expect("audio clip")
            .id;

        let dock_r = Rect::new(280.0, 560.0, 844.0, 300.0);
        let mut text = TextEngine::bundled_only();
        let input = InputState::new();

        for clip_id in [midi_id, audio_id] {
            vm.selected_clip_id = clip_id;
            let dock_l = layout_dock(dock_r, &vm, &ws);
            let clip_ed = dock_l.clip_editor.as_ref().expect("clip editor layout");
            assert!(!clip_ed.preview_rect.is_empty());
            let audio = clip_id == audio_id;
            assert_eq!(!clip_ed.warp_mode_btn.is_empty(), audio);
            assert_eq!(!clip_ed.follow_action_btn.is_empty(), audio);
            assert_eq!(!clip_ed.env_link_btn.is_empty(), audio);
            assert_eq!(clip_ed.docked_piano_roll.is_some(), !audio);
            assert!(!clip_ed.transpose_knob.is_empty());
            for r in [
                clip_ed.gain_knob,
                clip_ed.transpose_knob,
                clip_ed.pitch_fine_knob,
                clip_ed.fade_in_knob,
                clip_ed.fade_out_knob,
                clip_ed.warp_mode_btn,
                clip_ed.stretch_ratio_field,
                clip_ed.loop_start_field,
                clip_ed.loop_len_field,
                clip_ed.follow_action_btn,
                clip_ed.env_link_btn,
                clip_ed.preview_rect,
            ] {
                if !audio && r.is_empty() {
                    continue;
                }
                assert!(
                    r.x >= dock_l.body.x - 0.01
                        && r.right() <= dock_l.body.right() + 0.01
                        && r.y >= dock_l.body.y - 0.01
                        && r.bottom() <= dock_l.body.bottom() + 0.01,
                    "clip editor rect {r:?} overflowed dock body {:?}",
                    dock_l.body
                );
            }

            let mut hits = HitStack::new();
            register_dock_hits(&dock_l, &mut hits);
            assert_eq!(hits.get(ID_CLIP_DOCK_WARP_MODE).is_some(), audio);
            assert_eq!(hits.get(ID_CLIP_DOCK_ENV_LINK).is_some(), audio);
            if audio {
                assert_eq!(
                    hits.hit(clip_ed.warp_mode_btn.center(), Sense::CLICK)
                        .unwrap()
                        .id,
                    ID_CLIP_DOCK_WARP_MODE
                );
                assert_eq!(
                    hits.hit(clip_ed.env_link_btn.center(), Sense::CLICK)
                        .unwrap()
                        .id,
                    ID_CLIP_DOCK_ENV_LINK
                );
            }
            assert!(hits
                .hit(clip_ed.preview_rect.center(), Sense::CLICK)
                .is_some());

            for theme in ThemeId::ALL {
                let craft = ThemeCraft::for_theme(theme);
                let mut cmds = Vec::new();
                let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
                let mut ov = HighFreqOverlay::default();
                paint_dock_with_state(
                    &mut ctx,
                    dock_r,
                    &dock_l,
                    &vm,
                    &ws,
                    &input,
                    &ModulatorDockState::default(),
                    &clip_state,
                    Some(&mut ov),
                );
                assert!(!cmds.is_empty());
            }
        }
    }

    #[test]
    fn curated_surface_limits_knobs_carves_graph_toggle_and_registers_chain_plus_slots() {
        use crate::snapshot::{
            DeviceGraphVm, DeviceSurfaceVm, DeviceViewportKind, SurfaceControlVm,
            SurfaceWidgetKindVm,
        };

        let mut params = Vec::new();
        for i in 0..18_u64 {
            params.push(DeviceParamVm {
                id: 90_000 + i,
                key: if i == 0 {
                    "morph".into()
                } else {
                    format!("leaf_{i}")
                },
                label: if i == 0 {
                    "Morph".into()
                } else {
                    format!("P{i}")
                },
                unit: "%".into(),
                min: 0.0,
                max: 1.0,
                default: 0.5,
                value: 0.4,
                bipolar: false,
                mod_range: None,
                readout: "40%".into(),
            });
        }
        let controls: Vec<SurfaceControlVm> = params
            .iter()
            .take(6)
            .enumerate()
            .map(|(idx, p)| SurfaceControlVm {
                kind: SurfaceWidgetKindVm::Knob,
                col: (idx % 3) as u16,
                row: (idx / 3) as u16,
                col_span: 1,
                row_span: 1,
                target_param_key: Some(p.key.clone()),
                target_param_id: Some(p.id),
                label: p.label.clone(),
            })
            .collect();
        let wt_dev = DeviceVm {
            id: 90,
            name: "Wavetable Synth".into(),
            preset: "Init".into(),
            subtitle: "Synth".into(),
            kind: DeviceKindVm::WavetableSynth,
            enabled: true,
            osc_wave: OscWave::Saw,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params,
            presets: Vec::new(),
            active_param_page: 0,
            surface: Some(DeviceSurfaceVm {
                columns: 3,
                rows: 2,
                controls,
                viewport: DeviceViewportKind::OscillatorAdsr,
            }),
            show_all_params: false,
            container: None,
        };
        let eq_dev = DeviceVm {
            id: 91,
            name: "Peak EQ".into(),
            preset: "Flat".into(),
            subtitle: "1.0 kHz".into(),
            kind: DeviceKindVm::PeakEq,
            enabled: true,
            osc_wave: OscWave::Sine,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params: vec![DeviceParamVm {
                id: 91_000,
                key: "freq".into(),
                label: "Freq".into(),
                unit: "Hz".into(),
                min: 20.0,
                max: 20_000.0,
                default: 0.5,
                value: 0.5,
                bipolar: false,
                mod_range: None,
                readout: "1.0 kHz".into(),
            }],
            presets: Vec::new(),
            active_param_page: 0,
            surface: None,
            show_all_params: false,
            container: None,
        };

        let mut vm = StudioViewModel::empty(Some("Curated"));
        vm.devices = vec![wt_dev, eq_dev];
        vm.device_graphs.push(DeviceGraphVm {
            owner_device_id: 90,
            name: "Wavetable Synth".into(),
            ..DeviceGraphVm::default()
        });
        vm.device_graphs.push(DeviceGraphVm {
            owner_device_id: 91,
            name: "Peak EQ".into(),
            ..DeviceGraphVm::default()
        });

        let ws = Workspace::default();
        let dock_r = Rect::new(0.0, 0.0, 640.0, 300.0);
        let dock_l = layout_dock(dock_r, &vm, &ws);
        assert_eq!(dock_l.cards.len(), 2);
        assert_eq!(dock_l.max_scroll_x, 0.0);
        assert_eq!(dock_l.cards[0].knob_rects.len(), 6);
        assert_eq!(dock_l.cards[0].knob_rects[0].0, 90_000);
        assert!(!dock_l.cards[0].all_params_rect.is_empty());
        assert!(!dock_l.cards[0].graph_toggle_rect.is_empty());
        assert!(dock_l.cards[1].all_params_rect.is_empty());

        let vp_r = dock_l.cards[0]
            .viewport_rect
            .expect("Wavetable viewport rect");
        assert!(
            (64.0..=84.0).contains(&vp_r.height),
            "expected 64..84px viewport height, got {}",
            vp_r.height
        );

        assert_eq!(dock_l.chain_insert_slots.len(), 2);
        assert_eq!(dock_l.chain_insert_slots[0].0, 1);
        assert_eq!(dock_l.chain_insert_slots[1].0, 2);

        let mut hits = HitStack::new();
        register_dock_hits(&dock_l, &mut hits);
        assert!(hits.get(ID_DEV_CHAIN_INSERT_BASE.child(1)).is_some());
        assert!(hits.get(ID_DEV_CHAIN_INSERT_BASE.child(2)).is_some());
        assert!(hits.get(ID_DEV_ALL_PARAMS_BASE.child(90)).is_some());

        let eq_card = &dock_l.cards[1];
        assert!(!eq_card.preset_rect.intersects(eq_card.graph_toggle_rect));
        assert!(!eq_card.graph_toggle_rect.is_empty());
        let eq_hdr_hit = hits
            .get(ID_DEV_CARD_BASE.child(91))
            .expect("header hit for EQ card");
        assert!(
            !eq_hdr_hit.rect.intersects(eq_card.graph_toggle_rect),
            "header hit {:?} must not overlap graph_toggle_rect {:?}",
            eq_hdr_hit.rect,
            eq_card.graph_toggle_rect
        );

        vm.devices[0].show_all_params = true;
        let all_dock = layout_dock(dock_r, &vm, &ws);
        assert_eq!(all_dock.cards[0].knob_rects.len(), 18);
    }

    #[test]
    fn parallel_rack_show_all_params_exposes_all_knobs_inside_macro_column() {
        use crate::snapshot::{
            DeviceSurfaceVm, DeviceViewportKind, SurfaceControlVm, SurfaceWidgetKindVm,
        };
        let params: Vec<DeviceParamVm> = (0..8)
            .map(|p| DeviceParamVm {
                id: 30_000 + p,
                key: format!("p{p}"),
                label: format!("P{p}"),
                unit: "%".into(),
                min: 0.0,
                max: 1.0,
                default: 0.5,
                value: 0.5,
                bipolar: false,
                mod_range: None,
                readout: "50%".into(),
            })
            .collect();
        let mut dev = DeviceVm {
            id: 30,
            name: "Parallel Rack".into(),
            preset: "Init".into(),
            subtitle: "2 Chains".into(),
            kind: DeviceKindVm::ParallelRack,
            enabled: true,
            osc_wave: OscWave::Sine,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params,
            presets: Vec::new(),
            active_param_page: 0,
            surface: Some(DeviceSurfaceVm {
                columns: 2,
                rows: 2,
                controls: (0..4)
                    .map(|idx| SurfaceControlVm {
                        kind: SurfaceWidgetKindVm::Knob,
                        col: (idx % 2) as u16,
                        row: (idx / 2) as u16,
                        col_span: 1,
                        row_span: 1,
                        target_param_key: Some(format!("p{idx}")),
                        target_param_id: Some(30_000 + idx),
                        label: format!("P{idx}"),
                    })
                    .collect(),
                viewport: DeviceViewportKind::Summary,
            }),
            show_all_params: false,
            container: None,
        };

        let ws = Workspace::default();
        let dock_r = Rect::new(0.0, 0.0, 420.0, 260.0);
        let mut vm = StudioViewModel::empty(Some("ParallelTest"));
        vm.devices = vec![dev.clone()];
        let curated_dock = layout_dock(dock_r, &vm, &ws);
        assert_eq!(curated_dock.cards[0].knob_rects.len(), 4);

        dev.show_all_params = true;
        vm.devices = vec![dev];
        let all_dock = layout_dock(dock_r, &vm, &ws);
        let card = &all_dock.cards[0];
        assert_eq!(card.knob_rects.len(), 8);
        let (macro_x, macro_w, chains_x, _) = parallel_columns(card.rect);
        for &(_, kr) in &card.knob_rects {
            assert!(
                kr.x >= macro_x - 0.01
                    && kr.right() <= macro_x + macro_w + 0.01
                    && kr.right() <= chains_x + 0.01
                    && kr.bottom() <= card.rect.bottom() + 0.01,
                "ParallelRack expanded knob overflowed macro column: {kr:?}"
            );
        }
    }

    #[test]
    fn a_card_that_hangs_out_of_the_dock_emits_no_live_overlay() {
        use crate::snapshot::DeviceTelemetryVm;

        let mut vm = crate::snapshot::test_fixture_vm();
        let mut compressor = vm
            .devices
            .iter()
            .find(|d| d.kind == DeviceKindVm::TiltEq)
            .expect("a tilt EQ in the fixture")
            .clone();
        compressor.id = 77;
        compressor.kind = DeviceKindVm::Compressor;
        compressor.name = "Compressor".into();
        vm.devices.push(compressor);
        vm.device_telemetry = vm
            .devices
            .iter()
            .map(|dev| DeviceTelemetryVm {
                device_id: dev.id,
                pdc_frames: 0,
                pdc_ms: 0.0,
                gr_db: Some(-9.0),
                spectrum_db: vec![-30.0; 64],
                mod_live_values: Vec::new(),
            })
            .collect();
        let ws = Workspace::default();
        let dock_r = Rect::new(0.0, 0.0, 700.0, 300.0);
        let input = InputState::new();
        let mut text = TextEngine::bundled_only();
        let craft = ThemeCraft::for_theme(ThemeId::Day);
        let mut emitted_somewhere = false;
        let mut hung_somewhere = false;

        for step in 0..16 {
            vm.dock_scroll_x = step as f32 * 40.0;
            let dock_l = layout_dock(dock_r, &vm, &ws);
            let body = dock_l.body;
            hung_somewhere |= dock_l.cards.iter().any(|card| {
                (card.rect.x < body.x && card.rect.right() > body.x)
                    || (card.rect.x < body.right() && card.rect.right() > body.right())
            });
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(ThemeId::Day, &craft, &mut text, &mut cmds);
            let mut overlay = HighFreqOverlay::default();
            paint_dock_with_state(
                &mut ctx,
                dock_r,
                &dock_l,
                &vm,
                &ws,
                &input,
                &ModulatorDockState::default(),
                &ClipDockState::default(),
                Some(&mut overlay),
            );
            emitted_somewhere |= !overlay.is_empty();
            let inside = |r: Rect| r.x >= body.x - 0.5 && r.right() <= body.right() + 0.5;
            for &(rect, _) in &overlay.meter_bars {
                assert!(
                    inside(rect),
                    "a meter bar {rect:?} reaches out of the dock body {body:?} at {} px",
                    vm.dock_scroll_x
                );
            }
            for command in &overlay.drag_ghosts {
                if let Some(bounds) = command.bounds(1.0) {
                    assert!(
                        inside(bounds),
                        "{command:?} reaches out of the dock body {body:?} at {} px",
                        vm.dock_scroll_x
                    );
                }
            }
        }
        assert!(hung_somewhere, "no card hangs over an edge of the dock");
        assert!(emitted_somewhere, "no card emitted a live overlay");
    }
}
