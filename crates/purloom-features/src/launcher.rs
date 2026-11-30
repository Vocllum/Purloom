//! Bitwig-style Docked Hybrid Clip Launcher (`Scene = Column` beside Arranger headers/timeline).
//!
//! Shares 1:1 track row geometry, group folding, inline automation lane spacing, and vertical
//! scroll offset (`vm.arranger_scroll_y`) with [`crate::arranger`] so each Launcher row stays
//! locked to its Arranger track lane.

use std::f32::consts::{FRAC_PI_2, TAU};

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    clip_tint, radius, type_scale, ClipHue, CursorIcon, Elevation, HitRegion, HitStack,
    InputState, Sense, TextAlign, WidgetId, ZLayer,
};
use purloom_widgets::{
    draw_icon, draw_pill_button, draw_select_chip, Icon, PaintCtx, PillVariant, WidgetState,
};

use crate::snapshot::{StudioViewModel, TrackKindVm, TrackVm};

pub const LAUNCHER_DEFAULT_W: f32 = 296.0;
pub const LAUNCHER_MIN_W: f32 = 160.0;
pub const LAUNCHER_SCENE_COL_W: f32 = 82.0;
pub const LAUNCHER_STOP_COL_W: f32 = 44.0;

// Kept 1:1 with `arranger.rs` vertical geometry so Launcher rows lock seamlessly with Arranger.
pub const LAUNCHER_TOOLBAR_H: f32 = 36.0;
pub const LAUNCHER_RULER_H: f32 = 42.0;
pub const LAUNCHER_MASTER_H: f32 = 34.0;
pub const LAUNCHER_MINIMAP_H: f32 = 26.0;
pub const LAUNCHER_GROUP_ROW_H: f32 = 28.0;
pub const LAUNCHER_TRACK_ROW_H: f32 = 52.0;
pub const LAUNCHER_AUTO_ROW_H: f32 = 58.0;

pub const ID_LAUNCHER_BODY: WidgetId = WidgetId::named("launcher.body");
pub const ID_LAUNCHER_QUANTIZE: WidgetId = WidgetId::named("launcher.quantize");
pub const ID_LAUNCHER_FOLLOW_ACTION: WidgetId = WidgetId::named("launcher.follow_action");
pub const ID_LAUNCHER_STOP_ALL: WidgetId = WidgetId::named("launcher.stop_all");
pub const ID_LAUNCHER_RETURN_ALL: WidgetId = WidgetId::named("launcher.return_all");
pub const ID_LAUNCHER_ADD_SCENE: WidgetId = WidgetId::named("launcher.add_scene");
pub const ID_LAUNCHER_SCENE_BASE: WidgetId = WidgetId::named("launcher.scene");
pub const ID_LAUNCHER_SLOT_BASE: WidgetId = WidgetId::named("launcher.slot");
pub const ID_LAUNCHER_TRACK_STOP_BASE: WidgetId = WidgetId::named("launcher.track_stop");
pub const ID_LAUNCHER_RETURN_TRACK_BASE: WidgetId = WidgetId::named("launcher.return_track");

/// Deterministic widget ID for a docked `(track_id, scene)` clip slot.
pub const fn slot_widget_id(track_id: u64, scene: u32) -> WidgetId {
    ID_LAUNCHER_SLOT_BASE.child(track_id).child(scene as u64)
}

/// Visual playback state of a Clip Launcher slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LauncherSlotState {
    #[default]
    Empty,
    Stopped,
    Queued,
    Playing,
    Recording,
}

/// Playback arbitration owner for a single track between Arranger and Clip Launcher.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LauncherOwnerVm {
    #[default]
    Arranger,
    Launcher {
        scene: u32,
    },
    Stopped,
}

/// Launch quantization grid for clip & scene triggers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LauncherQuantizeVm {
    Global,
    Off,
    Eighth,
    Quarter,
    Half,
    #[default]
    Bar,
    TwoBars,
    FourBars,
    EightBars,
}

impl LauncherQuantizeVm {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Global => "全局",
            Self::Off => "即时",
            Self::Eighth => "1/8",
            Self::Quarter => "1/4",
            Self::Half => "1/2",
            Self::Bar => "1 小节",
            Self::TwoBars => "2 小节",
            Self::FourBars => "4 小节",
            Self::EightBars => "8 小节",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Global => "Q:全局",
            Self::Off => "Q:即时",
            Self::Eighth => "Q:1/8",
            Self::Quarter => "Q:1/4",
            Self::Half => "Q:1/2",
            Self::Bar => "Q:1Bar",
            Self::TwoBars => "Q:2Bar",
            Self::FourBars => "Q:4Bar",
            Self::EightBars => "Q:8Bar",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Global => Self::Off,
            Self::Off => Self::Eighth,
            Self::Eighth => Self::Quarter,
            Self::Quarter => Self::Half,
            Self::Half => Self::Bar,
            Self::Bar => Self::TwoBars,
            Self::TwoBars => Self::FourBars,
            Self::FourBars => Self::EightBars,
            Self::EightBars => Self::Off,
        }
    }
}

/// Bitwig-style Clip Launcher Follow Action target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LauncherFollowActionKind {
    #[default]
    None,
    Stop,
    PlayAgain,
    Next,
    Previous,
    First,
    Last,
    Any,
    Other,
}

impl LauncherFollowActionKind {
    pub const fn badge(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Stop => "■",
            Self::PlayAgain => "↻",
            Self::Next => "→",
            Self::Previous => "←",
            Self::First => "⇤",
            Self::Last => "⇥",
            Self::Any => "?",
            Self::Other => "⇄",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "关",
            Self::Stop => "停止",
            Self::PlayAgain => "重播",
            Self::Next => "下一",
            Self::Previous => "上一",
            Self::First => "首个",
            Self::Last => "末个",
            Self::Any => "任意",
            Self::Other => "其他",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::Next,
            Self::Next => Self::Previous,
            Self::Previous => Self::PlayAgain,
            Self::PlayAgain => Self::First,
            Self::First => Self::Last,
            Self::Last => Self::Any,
            Self::Any => Self::Other,
            Self::Other => Self::Stop,
            Self::Stop => Self::None,
        }
    }
}

/// Follow Action configuration shown on a launcher clip slot or global inspector pill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LauncherFollowActionVm {
    pub enabled: bool,
    pub action_a: LauncherFollowActionKind,
    pub action_b: LauncherFollowActionKind,
    pub chance_a_pct: u8,
    pub after_bars: f32,
}

impl Default for LauncherFollowActionVm {
    fn default() -> Self {
        Self {
            enabled: false,
            action_a: LauncherFollowActionKind::Next,
            action_b: LauncherFollowActionKind::None,
            chance_a_pct: 100,
            after_bars: 1.0,
        }
    }
}

impl LauncherFollowActionVm {
    pub fn summary_badge(&self) -> String {
        if !self.enabled || self.action_a == LauncherFollowActionKind::None {
            return "FA:关".to_owned();
        }
        if self.action_b != LauncherFollowActionKind::None && self.chance_a_pct < 100 {
            format!(
                "FA:{}{}%/{}",
                self.action_a.badge(),
                self.chance_a_pct,
                self.action_b.badge()
            )
        } else {
            format!("FA:{}", self.action_a.label())
        }
    }
}

/// View-model for a single cell in the Clip Launcher matrix.
#[derive(Clone, Debug, PartialEq)]
pub struct LauncherSlotVm {
    pub track_id: u64,
    pub scene: u32,
    pub clip_id: Option<u64>,
    pub title: String,
    pub is_midi: bool,
    pub hue: ClipHue,
    pub custom_color: Option<Color>,
    pub state: LauncherSlotState,
    /// Loop cycle progress (`Playing`/`Recording`) or launch countdown (`Queued`) in `0.0..=1.0`.
    pub progress: f32,
    pub follow_action: Option<LauncherFollowActionVm>,
    pub launch_quantize: Option<LauncherQuantizeVm>,
}

impl LauncherSlotVm {
    pub fn empty(track_id: u64, scene: u32, hue: ClipHue) -> Self {
        Self {
            track_id,
            scene,
            clip_id: None,
            title: String::new(),
            is_midi: false,
            hue,
            custom_color: None,
            state: LauncherSlotState::Empty,
            progress: 0.0,
            follow_action: None,
            launch_quantize: None,
        }
    }

    pub fn color(&self, theme: purloom_ui_core::ThemeId) -> Color {
        self.custom_color.unwrap_or_else(|| self.hue.color(theme))
    }
}

/// View-model for a Bitwig `Scene = Column` header.
#[derive(Clone, Debug, PartialEq)]
pub struct LauncherSceneVm {
    pub scene: u32,
    pub name: String,
    pub color: Option<Color>,
    pub playing: bool,
    pub queued: bool,
}

/// Per-track arbitration snapshot surfaced in the Launcher Stop / Back-to-Arranger column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LauncherTrackStateVm {
    pub track_id: u64,
    pub owner: LauncherOwnerVm,
    pub pending_stop: bool,
    pub pending_return: bool,
    pub overridden: bool,
}

/// Complete view-model for the docked Hybrid Clip Launcher panel.
#[derive(Clone, Debug, PartialEq)]
pub struct LauncherPanelVm {
    pub open: bool,
    pub width: f32,
    pub scroll_x: f32,
    pub quantize: LauncherQuantizeVm,
    pub scenes: Vec<LauncherSceneVm>,
    pub slots: Vec<LauncherSlotVm>,
    pub track_states: Vec<LauncherTrackStateVm>,
    pub selected_slot: Option<(u64, u32)>,
}

impl Default for LauncherPanelVm {
    fn default() -> Self {
        Self {
            open: false,
            width: LAUNCHER_DEFAULT_W,
            scroll_x: 0.0,
            quantize: LauncherQuantizeVm::Bar,
            scenes: (0..4)
                .map(|scene| LauncherSceneVm {
                    scene,
                    name: format!("S{}", scene + 1),
                    color: None,
                    playing: false,
                    queued: false,
                })
                .collect(),
            slots: Vec::new(),
            track_states: Vec::new(),
            selected_slot: None,
        }
    }
}

impl LauncherPanelVm {
    /// Builds an empty launcher grid matching all visible tracks in `vm`.
    pub fn from_tracks(vm: &StudioViewModel) -> Self {
        let track_states = vm
            .tracks
            .iter()
            .filter(|t| !matches!(t.kind, TrackKindVm::Return | TrackKindVm::Master))
            .map(|t| LauncherTrackStateVm {
                track_id: t.id,
                ..LauncherTrackStateVm::default()
            })
            .collect();
        Self {
            track_states,
            ..Self::default()
        }
    }

    /// Populates showcase scenes and slots matching `StudioViewModel::showcase()` tracks.
    pub fn showcase(vm: &StudioViewModel) -> Self {
        let scenes = vec![
            LauncherSceneVm {
                scene: 0,
                name: "Intro".to_owned(),
                color: None,
                playing: false,
                queued: false,
            },
            LauncherSceneVm {
                scene: 1,
                name: "Verse".to_owned(),
                color: None,
                playing: true,
                queued: false,
            },
            LauncherSceneVm {
                scene: 2,
                name: "Chorus".to_owned(),
                color: None,
                playing: false,
                queued: true,
            },
            LauncherSceneVm {
                scene: 3,
                name: "Outro".to_owned(),
                color: None,
                playing: false,
                queued: false,
            },
        ];
        let mut slots = Vec::new();
        let mut track_states = Vec::new();
        for tr in &vm.tracks {
            if matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master) {
                continue;
            }
            if tr.kind == TrackKindVm::Group {
                track_states.push(LauncherTrackStateVm {
                    track_id: tr.id,
                    ..LauncherTrackStateVm::default()
                });
                continue;
            }
            let is_keys = tr.name == "Keys";
            let is_drums = tr.name.contains("Drum") || tr.name.contains("Kick");
            let is_midi = tr.kind == TrackKindVm::Midi;
            let overridden = is_keys;
            track_states.push(LauncherTrackStateVm {
                track_id: tr.id,
                owner: if is_keys {
                    LauncherOwnerVm::Launcher { scene: 1 }
                } else {
                    LauncherOwnerVm::Arranger
                },
                pending_stop: false,
                pending_return: false,
                overridden,
            });
            for scene in 0..3_u32 {
                let state = if is_keys && scene == 1 {
                    LauncherSlotState::Playing
                } else if is_drums && scene == 2 {
                    LauncherSlotState::Queued
                } else {
                    LauncherSlotState::Stopped
                };
                let follow_action = (is_keys && scene == 1).then_some(LauncherFollowActionVm {
                    enabled: true,
                    action_a: LauncherFollowActionKind::Next,
                    action_b: LauncherFollowActionKind::None,
                    chance_a_pct: 100,
                    after_bars: 4.0,
                });
                slots.push(LauncherSlotVm {
                    track_id: tr.id,
                    scene,
                    clip_id: Some(tr.id * 100 + u64::from(scene) + 1),
                    title: format!("{} {}", tr.name, scene + 1),
                    is_midi,
                    hue: tr.hue,
                    custom_color: tr.custom_color,
                    state,
                    progress: match state {
                        LauncherSlotState::Playing => 0.62,
                        LauncherSlotState::Queued => 0.38,
                        _ => 0.0,
                    },
                    follow_action,
                    launch_quantize: None,
                });
            }
        }
        Self {
            open: true,
            width: LAUNCHER_DEFAULT_W,
            scroll_x: 0.0,
            quantize: LauncherQuantizeVm::Bar,
            scenes,
            slots,
            track_states,
            selected_slot: vm.tracks.first().map(|t| (t.id, 1)),
        }
    }

    pub fn slot(&self, track_id: u64, scene: u32) -> Option<&LauncherSlotVm> {
        self.slots
            .iter()
            .find(|s| s.track_id == track_id && s.scene == scene)
    }

    pub fn track_state(&self, track_id: u64) -> LauncherTrackStateVm {
        self.track_states
            .iter()
            .find(|t| t.track_id == track_id)
            .copied()
            .unwrap_or(LauncherTrackStateVm {
                track_id,
                ..LauncherTrackStateVm::default()
            })
    }

    pub fn overridden_count(&self) -> usize {
        self.track_states.iter().filter(|t| t.overridden).count()
    }

    pub fn selected_follow_action(&self) -> LauncherFollowActionVm {
        self.selected_slot
            .and_then(|(tid, sc)| self.slot(tid, sc))
            .and_then(|s| s.follow_action)
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
pub struct LauncherSceneHeaderLayout {
    pub scene: u32,
    pub rect: Rect,
    pub play_btn: Rect,
    pub label_rect: Rect,
}

#[derive(Clone, Debug)]
pub struct LauncherRowLayout {
    pub track_id: u64,
    pub is_group: bool,
    pub is_auto_lane: bool,
    pub row_rect: Rect,
    pub stop_btn: Option<Rect>,
    pub return_btn: Option<Rect>,
}

#[derive(Clone, Debug)]
pub struct LauncherCellLayout {
    pub track_id: u64,
    pub scene: u32,
    pub rect: Rect,
    pub slot_index: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct LauncherLayout {
    pub rect: Rect,
    pub toolbar: Rect,
    pub quantize_btn: Rect,
    pub follow_action_btn: Rect,
    pub stop_all_btn: Rect,
    pub return_all_btn: Rect,
    pub scene_header_band: Rect,
    pub add_scene_btn: Rect,
    pub stop_col_header: Rect,
    pub grid_rect: Rect,
    pub stop_col_rect: Rect,
    pub body_rect: Rect,
    pub master_rect: Rect,
    pub footer_rect: Rect,
    pub scene_col_width: f32,
    pub scenes: Vec<LauncherSceneHeaderLayout>,
    pub rows: Vec<LauncherRowLayout>,
    pub cells: Vec<LauncherCellLayout>,
}

/// Typed hit-test result returned by [`hit_launcher`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LauncherHit {
    LaunchQuantize(Rect),
    FollowAction(Rect),
    StopAll(Rect),
    ReturnAllToArranger(Rect),
    AddScene(Rect),
    ScenePlay {
        scene: u32,
        rect: Rect,
    },
    TrackStop {
        track_id: u64,
        rect: Rect,
    },
    ReturnToArranger {
        track_id: u64,
        rect: Rect,
    },
    Slot {
        track_id: u64,
        scene: u32,
        rect: Rect,
    },
}

fn scene_column_width(grid_w: f32, scene_count: usize) -> f32 {
    if scene_count == 0 || grid_w <= 0.0 {
        return LAUNCHER_SCENE_COL_W;
    }
    let fitted = (grid_w / scene_count as f32).floor();
    if scene_count <= 4 && fitted >= 58.0 {
        fitted.clamp(58.0, 112.0)
    } else {
        LAUNCHER_SCENE_COL_W.clamp(56.0, 112.0)
    }
}

pub fn layout_launcher(rect: Rect, vm: &StudioViewModel, panel: &LauncherPanelVm) -> LauncherLayout {
    let toolbar = Rect::new(rect.x, rect.y, rect.width, LAUNCHER_TOOLBAR_H);
    let bh = 22.0;
    let by = toolbar.center().y - bh * 0.5;
    let pad = 6.0;

    // Right-aligned global Stop All & Back to Arranger pills; left-aligned Quantize & Follow Action.
    let return_w = if rect.width >= 260.0 { 66.0 } else { 32.0 };
    let stop_all_w = 24.0;
    let return_all_btn = Rect::new(
        (toolbar.right() - pad - return_w).max(toolbar.x + pad),
        by,
        return_w.min((toolbar.width - pad * 2.0).max(0.0)),
        bh,
    );
    let stop_all_btn = Rect::new(
        (return_all_btn.x - 4.0 - stop_all_w).max(toolbar.x + pad),
        by,
        stop_all_w,
        bh,
    );
    let left_avail = (stop_all_btn.x - (toolbar.x + pad) - 6.0).max(0.0);
    let quantize_w = (left_avail * 0.50).clamp(42.0, 68.0).min(left_avail);
    let quantize_btn = Rect::new(toolbar.x + pad, by, quantize_w, bh);
    let fa_x = quantize_btn.right() + 4.0;
    let fa_w = (stop_all_btn.x - 6.0 - fa_x).max(0.0);
    let follow_action_btn = Rect::new(fa_x, by, fa_w, bh);

    let ruler_y = toolbar.bottom();
    let stop_w = LAUNCHER_STOP_COL_W.min((rect.width * 0.30).max(28.0));
    let grid_w = (rect.width - stop_w).max(1.0);
    let scene_header_band = Rect::new(rect.x, ruler_y, grid_w, LAUNCHER_RULER_H);
    let stop_col_header = Rect::new(scene_header_band.right(), ruler_y, stop_w, LAUNCHER_RULER_H);

    let footer_rect = Rect::new(
        rect.x,
        (rect.bottom() - LAUNCHER_MINIMAP_H).max(ruler_y + LAUNCHER_RULER_H),
        rect.width,
        LAUNCHER_MINIMAP_H,
    );
    let master_rect = Rect::new(
        rect.x,
        (footer_rect.y - LAUNCHER_MASTER_H).max(ruler_y + LAUNCHER_RULER_H),
        rect.width,
        LAUNCHER_MASTER_H,
    );
    let body_top = scene_header_band.bottom();
    let body_h = (master_rect.y - body_top).max(0.0);
    let body_rect = Rect::new(rect.x, body_top, rect.width, body_h);
    let grid_rect = Rect::new(rect.x, body_top, grid_w, body_h);
    let stop_col_rect = Rect::new(grid_rect.right(), body_top, stop_w, body_h);

    let col_w = scene_column_width(grid_w, panel.scenes.len());
    let scroll_x = panel.scroll_x.max(0.0);
    let mut scenes = Vec::with_capacity(panel.scenes.len());
    let mut sx = scene_header_band.x - scroll_x;
    for sc in &panel.scenes {
        let col_rect = Rect::new(sx, scene_header_band.y, col_w, LAUNCHER_RULER_H);
        let play_btn = Rect::new(col_rect.x + 5.0, col_rect.y + 11.0, 20.0, 20.0);
        let label_rect = Rect::new(
            play_btn.right() + 4.0,
            col_rect.y + 8.0,
            (col_rect.right() - 4.0 - (play_btn.right() + 4.0)).max(8.0),
            26.0,
        );
        scenes.push(LauncherSceneHeaderLayout {
            scene: sc.scene,
            rect: col_rect,
            play_btn,
            label_rect,
        });
        sx += col_w;
    }

    let add_x = sx.min(scene_header_band.right() - 24.0).max(scene_header_band.x);
    let add_scene_btn = Rect::new(add_x + 2.0, scene_header_band.y + 11.0, 20.0, 20.0);

    // 1:1 row layout matching `arranger::layout_arranger` exactly.
    let mut rows = Vec::new();
    let mut cells = Vec::new();
    let mut y = body_top - vm.arranger_scroll_y.max(0.0);
    let mut folded = Vec::new();
    for tr in &vm.tracks {
        if matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master) {
            continue;
        }
        if tr.kind == TrackKindVm::Group && tr.folded {
            folded.push(tr.id);
        }
        if tr.parent_group.is_some_and(|g| folded.contains(&g)) {
            continue;
        }
        let is_group = tr.kind == TrackKindVm::Group;
        let h = if is_group {
            LAUNCHER_GROUP_ROW_H
        } else {
            LAUNCHER_TRACK_ROW_H
        };
        let row_rect = Rect::new(rect.x, y, rect.width, h);
        let (stop_btn, return_btn) = if is_group {
            let s = 16.0;
            let cy = y + (h - s) * 0.5;
            let stop_b = Rect::new(stop_col_rect.x + 5.0, cy, s, s);
            let ret_b = Rect::new(stop_b.right() + 4.0, cy, s, s);
            (Some(stop_b), Some(ret_b))
        } else {
            let stop_b = Rect::new(stop_col_rect.center().x - 10.0, y + 6.0, 20.0, 18.0);
            let ret_b = Rect::new(stop_col_rect.center().x - 14.0, y + 28.0, 28.0, 18.0);
            (Some(stop_b), Some(ret_b))
        };
        rows.push(LauncherRowLayout {
            track_id: tr.id,
            is_group,
            is_auto_lane: false,
            row_rect,
            stop_btn,
            return_btn,
        });

        let cell_pad_x = 3.0;
        let cell_pad_y = if is_group { 3.0 } else { 5.0 };
        for sc_hdr in &scenes {
            let cell_r = Rect::new(
                sc_hdr.rect.x + cell_pad_x,
                y + cell_pad_y,
                (sc_hdr.rect.width - cell_pad_x * 2.0).max(8.0),
                (h - cell_pad_y * 2.0).max(8.0),
            );
            let slot_index = panel
                .slots
                .iter()
                .position(|s| s.track_id == tr.id && s.scene == sc_hdr.scene);
            cells.push(LauncherCellLayout {
                track_id: tr.id,
                scene: sc_hdr.scene,
                rect: cell_r,
                slot_index,
            });
        }

        y += h;
        if tr.auto_open {
            rows.push(LauncherRowLayout {
                track_id: tr.id,
                is_group: false,
                is_auto_lane: true,
                row_rect: Rect::new(rect.x, y, rect.width, LAUNCHER_AUTO_ROW_H),
                stop_btn: None,
                return_btn: None,
            });
            y += LAUNCHER_AUTO_ROW_H;
        }
    }

    LauncherLayout {
        rect,
        toolbar,
        quantize_btn,
        follow_action_btn,
        stop_all_btn,
        return_all_btn,
        scene_header_band,
        add_scene_btn,
        stop_col_header,
        grid_rect,
        stop_col_rect,
        body_rect,
        master_rect,
        footer_rect,
        scene_col_width: col_w,
        scenes,
        rows,
        cells,
    }
}

/// Direct hit-testing helper for the docked Clip Launcher.
pub fn hit_launcher(layout: &LauncherLayout, pos: Point) -> Option<LauncherHit> {
    if !layout.rect.contains(pos) {
        return None;
    }
    if layout.quantize_btn.contains(pos) {
        return Some(LauncherHit::LaunchQuantize(layout.quantize_btn));
    }
    if !layout.follow_action_btn.is_empty() && layout.follow_action_btn.contains(pos) {
        return Some(LauncherHit::FollowAction(layout.follow_action_btn));
    }
    if layout.stop_all_btn.contains(pos) {
        return Some(LauncherHit::StopAll(layout.stop_all_btn));
    }
    if layout.return_all_btn.contains(pos) {
        return Some(LauncherHit::ReturnAllToArranger(layout.return_all_btn));
    }
    if layout.scene_header_band.contains(pos) {
        if layout.add_scene_btn.contains(pos) {
            return Some(LauncherHit::AddScene(layout.add_scene_btn));
        }
        for sc in &layout.scenes {
            if sc.rect.intersects(layout.scene_header_band) && sc.rect.contains(pos) {
                return Some(LauncherHit::ScenePlay {
                    scene: sc.scene,
                    rect: sc.play_btn,
                });
            }
        }
    }
    if layout.stop_col_rect.contains(pos) {
        for row in &layout.rows {
            if !row.row_rect.intersects(layout.body_rect) {
                continue;
            }
            if let Some(sb) = row.stop_btn {
                if sb.contains(pos) {
                    return Some(LauncherHit::TrackStop {
                        track_id: row.track_id,
                        rect: sb,
                    });
                }
            }
            if let Some(rb) = row.return_btn {
                if rb.contains(pos) {
                    return Some(LauncherHit::ReturnToArranger {
                        track_id: row.track_id,
                        rect: rb,
                    });
                }
            }
        }
    }
    if layout.grid_rect.contains(pos) {
        for cell in &layout.cells {
            if cell.rect.intersects(layout.grid_rect) && cell.rect.contains(pos) {
                return Some(LauncherHit::Slot {
                    track_id: cell.track_id,
                    scene: cell.scene,
                    rect: cell.rect,
                });
            }
        }
    }
    None
}

/// Registers every Clip Launcher control and cell into `HitStack` for same-frame dispatch.
pub fn register_launcher_hits(layout: &LauncherLayout, hits: &mut HitStack) {
    if layout.rect.is_empty() {
        return;
    }
    hits.push_clip(layout.rect);
    for (id, r) in [
        (ID_LAUNCHER_QUANTIZE, layout.quantize_btn),
        (ID_LAUNCHER_FOLLOW_ACTION, layout.follow_action_btn),
        (ID_LAUNCHER_STOP_ALL, layout.stop_all_btn),
        (ID_LAUNCHER_RETURN_ALL, layout.return_all_btn),
    ] {
        if !r.is_empty() {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }

    hits.push_clip(layout.scene_header_band);
    for sc in &layout.scenes {
        hits.add(
            HitRegion::new(
                ID_LAUNCHER_SCENE_BASE.child(u64::from(sc.scene)),
                sc.play_btn,
                Sense::CLICK | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .auto_slop(),
        );
    }
    if !layout.add_scene_btn.is_empty() {
        hits.add(
            HitRegion::new(ID_LAUNCHER_ADD_SCENE, layout.add_scene_btn, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
        );
    }
    hits.pop_clip();

    hits.push_clip(layout.body_rect);
    hits.add(HitRegion::new(ID_LAUNCHER_BODY, layout.body_rect, Sense::SCROLL).layer(ZLayer::Base));

    hits.push_clip(layout.grid_rect);
    for cell in &layout.cells {
        hits.add(
            HitRegion::new(
                slot_widget_id(cell.track_id, cell.scene),
                cell.rect,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
        );
    }
    hits.pop_clip();

    hits.push_clip(layout.stop_col_rect);
    for row in &layout.rows {
        if let Some(sb) = row.stop_btn {
            hits.add(
                HitRegion::new(ID_LAUNCHER_TRACK_STOP_BASE.child(row.track_id), sb, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
            );
        }
        if let Some(rb) = row.return_btn {
            hits.add(
                HitRegion::new(
                    ID_LAUNCHER_RETURN_TRACK_BASE.child(row.track_id),
                    rb,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
        }
    }
    hits.pop_clip();
    hits.pop_clip();
    hits.pop_clip();
}

pub fn paint_launcher(
    ctx: &mut PaintCtx<'_>,
    layout: &LauncherLayout,
    vm: &StudioViewModel,
    panel: &LauncherPanelVm,
    input: &InputState,
) {
    if layout.rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    ctx.cmds.push(Command::PushClip(layout.rect));
    ctx.cmds.push(Command::Rect {
        rect: layout.rect,
        radius: 0.0,
        color: pal.canvas,
    });

    paint_toolbar(ctx, layout, panel, input);
    paint_scene_headers(ctx, layout, panel, input);
    paint_grid_and_rows(ctx, layout, vm, panel, input);
    paint_bottom_bars(ctx, layout, panel);

    // Crisp right divider separating Launcher from Arranger timeline.
    ctx.cmds.push(Command::Line {
        from: Point::new(layout.rect.right() - 0.5, layout.rect.y),
        to: Point::new(layout.rect.right() - 0.5, layout.rect.bottom()),
        width: 1.0,
        color: pal.line_strong,
    });
    ctx.cmds.push(Command::PopClip);
}

fn paint_toolbar(
    ctx: &mut PaintCtx<'_>,
    layout: &LauncherLayout,
    panel: &LauncherPanelVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    let tb = layout.toolbar;
    ctx.cmds.push(Command::Rect {
        rect: tb,
        radius: 0.0,
        color: pal.sheet,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(tb.x, tb.bottom() - 0.5),
        to: Point::new(tb.right(), tb.bottom() - 0.5),
        width: 1.0,
        color: pal.line,
    });

    draw_select_chip(
        ctx,
        layout.quantize_btn,
        panel.quantize.short_label(),
        WidgetState::from_input(ID_LAUNCHER_QUANTIZE, input),
    );

    if !layout.follow_action_btn.is_empty() {
        let fa = panel.selected_follow_action();
        let fa_lbl = fa.summary_badge();
        draw_pill_button(
            ctx,
            layout.follow_action_btn,
            Some(&fa_lbl),
            None,
            if fa.enabled {
                PillVariant::Tinted(pal.select)
            } else {
                PillVariant::Neutral
            },
            WidgetState::from_input(ID_LAUNCHER_FOLLOW_ACTION, input).active(fa.enabled),
        );
    }

    draw_pill_button(
        ctx,
        layout.stop_all_btn,
        None,
        Some(Icon::Stop),
        PillVariant::Neutral,
        WidgetState::from_input(ID_LAUNCHER_STOP_ALL, input),
    );

    let overridden = panel.overridden_count();
    let ret_lbl = if layout.return_all_btn.width >= 54.0 {
        if overridden > 0 {
            Some("回到编排")
        } else {
            Some("编排中")
        }
    } else {
        None
    };
    draw_pill_button(
        ctx,
        layout.return_all_btn,
        ret_lbl,
        if ret_lbl.is_none() {
            Some(Icon::ChevronLeft)
        } else {
            None
        },
        if overridden > 0 {
            PillVariant::Tinted(pal.playhead)
        } else {
            PillVariant::Ghost
        },
        WidgetState::from_input(ID_LAUNCHER_RETURN_ALL, input)
            .active(overridden > 0)
            .disabled(overridden == 0),
    );
}

fn paint_scene_headers(
    ctx: &mut PaintCtx<'_>,
    layout: &LauncherLayout,
    panel: &LauncherPanelVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::Rect {
        rect: layout.scene_header_band,
        radius: 0.0,
        color: pal.sheet_2,
    });
    ctx.cmds.push(Command::Rect {
        rect: layout.stop_col_header,
        radius: 0.0,
        color: pal.sheet_2,
    });

    ctx.cmds.push(Command::PushClip(layout.scene_header_band));
    for (sc_hdr, sc_vm) in layout.scenes.iter().zip(panel.scenes.iter()) {
        if let Some(accent) = sc_vm.color {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(sc_hdr.rect.x + 2.0, sc_hdr.rect.y, sc_hdr.rect.width - 4.0, 2.5),
                radius: 1.0,
                color: accent,
            });
        }
        let wid = ID_LAUNCHER_SCENE_BASE.child(u64::from(sc_hdr.scene));
        let hovered = input.hovered() == Some(wid);
        let pressed = input.is_pressed(wid);
        let (btn_bg, btn_fg, btn_bd) = if sc_vm.playing {
            (pal.run.with_alpha(0.22), pal.run, pal.run)
        } else if sc_vm.queued {
            (pal.playhead.with_alpha(0.22), pal.playhead, pal.playhead)
        } else if hovered || pressed {
            (pal.raised, pal.ink, pal.line_strong)
        } else {
            (pal.sheet, pal.sub, pal.line)
        };
        Elevation::E1Raised.emit(sc_hdr.play_btn, radius::CHIP, btn_bg, pal, ctx.cmds);
        ctx.cmds.push(Command::Outline {
            rect: sc_hdr.play_btn,
            radius: radius::CHIP,
            width: 1.0,
            color: btn_bd,
        });
        draw_icon(Icon::Play, sc_hdr.play_btn.inflate(-4.5), btn_fg, ctx.cmds);

        ctx.text.draw_label(
            &sc_vm.name,
            &type_scale::CAPTION_10,
            sc_hdr.label_rect,
            TextAlign::Start,
            if sc_vm.playing { pal.ink } else { pal.sub },
            ctx.cmds,
        );
        ctx.cmds.push(Command::Line {
            from: Point::new(sc_hdr.rect.right() - 0.5, sc_hdr.rect.y + 4.0),
            to: Point::new(sc_hdr.rect.right() - 0.5, sc_hdr.rect.bottom() - 4.0),
            width: 1.0,
            color: pal.line.with_alpha(0.6),
        });
    }
    if !layout.add_scene_btn.is_empty() {
        draw_pill_button(
            ctx,
            layout.add_scene_btn,
            None,
            Some(Icon::Plus),
            PillVariant::Ghost,
            WidgetState::from_input(ID_LAUNCHER_ADD_SCENE, input),
        );
    }
    ctx.cmds.push(Command::PopClip);

    ctx.text.draw_label(
        "停/编",
        &type_scale::CAPTION_10,
        layout.stop_col_header,
        TextAlign::Center,
        pal.muted,
        ctx.cmds,
    );
    ctx.cmds.push(Command::Line {
        from: Point::new(layout.stop_col_header.x + 0.5, layout.stop_col_header.y),
        to: Point::new(layout.stop_col_header.x + 0.5, layout.stop_col_header.bottom()),
        width: 1.0,
        color: pal.line,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(layout.rect.x, layout.scene_header_band.bottom() - 0.5),
        to: Point::new(layout.rect.right(), layout.scene_header_band.bottom() - 0.5),
        width: 1.0,
        color: pal.line_strong,
    });
}

fn paint_grid_and_rows(
    ctx: &mut PaintCtx<'_>,
    layout: &LauncherLayout,
    vm: &StudioViewModel,
    panel: &LauncherPanelVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::PushClip(layout.body_rect));

    // Vertical column guides inside the scene matrix.
    ctx.cmds.push(Command::PushClip(layout.grid_rect));
    for sc in &layout.scenes {
        ctx.cmds.push(Command::Line {
            from: Point::new(sc.rect.right() - 0.5, layout.grid_rect.y),
            to: Point::new(sc.rect.right() - 0.5, layout.grid_rect.bottom()),
            width: 1.0,
            color: pal.line.with_alpha(0.45),
        });
    }
    ctx.cmds.push(Command::PopClip);

    // Row backgrounds & horizontal dividers matching Arranger 1:1.
    for row in &layout.rows {
        let Some(tr) = vm.tracks.iter().find(|t| t.id == row.track_id) else {
            continue;
        };
        let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
        if row.is_auto_lane {
            ctx.cmds.push(Command::Rect {
                rect: row.row_rect,
                radius: 0.0,
                color: tcol.with_alpha(0.04),
            });
        } else if row.is_group {
            ctx.cmds.push(Command::Rect {
                rect: row.row_rect,
                radius: 0.0,
                color: pal.sheet_2.with_alpha(0.75),
            });
        } else if vm.selected_track_id == tr.id {
            ctx.cmds.push(Command::Rect {
                rect: row.row_rect,
                radius: 0.0,
                color: pal.select.with_alpha(0.05),
            });
        }
        ctx.cmds.push(Command::Line {
            from: Point::new(row.row_rect.x, row.row_rect.bottom() - 0.5),
            to: Point::new(row.row_rect.right(), row.row_rect.bottom() - 0.5),
            width: 1.0,
            color: pal.line,
        });
    }

    // Clip slot cells inside `grid_rect`.
    ctx.cmds.push(Command::PushClip(layout.grid_rect));
    for cell in &layout.cells {
        if !cell.rect.intersects(layout.grid_rect) {
            continue;
        }
        let tr = vm.tracks.iter().find(|t| t.id == cell.track_id);
        let slot = cell.slot_index.and_then(|idx| panel.slots.get(idx));
        paint_cell_slot(ctx, cell, tr, slot, panel, input);
    }
    ctx.cmds.push(Command::PopClip);

    // Per-track Stop + Back to Arranger arbitration column.
    ctx.cmds.push(Command::Rect {
        rect: layout.stop_col_rect,
        radius: 0.0,
        color: pal.sheet.with_alpha(0.65),
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(layout.stop_col_rect.x + 0.5, layout.stop_col_rect.y),
        to: Point::new(layout.stop_col_rect.x + 0.5, layout.stop_col_rect.bottom()),
        width: 1.0,
        color: pal.line,
    });
    ctx.cmds.push(Command::PushClip(layout.stop_col_rect));
    for row in &layout.rows {
        if row.is_auto_lane || !row.row_rect.intersects(layout.stop_col_rect) {
            continue;
        }
        let ts = panel.track_state(row.track_id);
        paint_track_arbitration_controls(ctx, row, ts, input);
    }
    ctx.cmds.push(Command::PopClip);
    ctx.cmds.push(Command::PopClip);
}

fn paint_cell_slot(
    ctx: &mut PaintCtx<'_>,
    cell: &LauncherCellLayout,
    track: Option<&TrackVm>,
    slot: Option<&LauncherSlotVm>,
    panel: &LauncherPanelVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    let wid = slot_widget_id(cell.track_id, cell.scene);
    let hovered = input.hovered() == Some(wid);
    let pressed = input.is_pressed(wid);
    let selected = panel.selected_slot == Some((cell.track_id, cell.scene));
    let armed = track.is_some_and(|t| t.arm);
    let r = cell.rect;

    let Some(slot) = slot.filter(|s| s.state != LauncherSlotState::Empty) else {
        // Empty cell slot: subtle recessed well + record-arm or hover play affordance.
        ctx.cmds.push(Command::RoundedRect {
            rect: r,
            radii: [radius::CHIP; 4],
            fill: if hovered {
                pal.well
            } else {
                pal.well.with_alpha(0.48)
            },
            border_width: if selected || hovered { 1.0 } else { 0.6 },
            border_color: if selected {
                pal.select
            } else if hovered {
                pal.line_strong
            } else {
                pal.line.with_alpha(0.65)
            },
        });
        if armed {
            let dot_r = Rect::new(r.center().x - 5.0, r.center().y - 5.0, 10.0, 10.0);
            draw_icon(
                Icon::Record,
                dot_r,
                if hovered {
                    pal.record
                } else {
                    pal.record.with_alpha(0.45)
                },
                ctx.cmds,
            );
        } else if hovered && r.height >= 20.0 {
            let plus_r = Rect::new(r.center().x - 5.0, r.center().y - 5.0, 10.0, 10.0);
            draw_icon(Icon::Plus, plus_r, pal.muted.with_alpha(0.75), ctx.cmds);
        }
        return;
    };

    let base_col = slot.color(ctx.theme);
    let tint = clip_tint(base_col);
    let (fill, border, border_w, status_col) = match slot.state {
        LauncherSlotState::Empty => unreachable!(),
        LauncherSlotState::Stopped => (
            if hovered || pressed {
                base_col.with_alpha(0.24)
            } else {
                tint.body
            },
            if selected { pal.select } else { tint.border },
            if selected { 1.5 } else { 1.0 },
            base_col,
        ),
        LauncherSlotState::Queued => (
            base_col.with_alpha(0.26),
            pal.playhead,
            1.6,
            pal.playhead,
        ),
        LauncherSlotState::Playing => (
            base_col.with_alpha(0.32),
            base_col,
            1.6,
            pal.run,
        ),
        LauncherSlotState::Recording => (
            pal.record.with_alpha(0.26),
            pal.record,
            1.6,
            pal.record,
        ),
    };

    ctx.cmds.push(Command::RoundedRect {
        rect: r,
        radii: [radius::CONTROL; 4],
        fill,
        border_width: border_w,
        border_color: border,
    });

    // Left D31 color swatch bar.
    let swatch_w = 3.5;
    ctx.cmds.push(Command::RoundedRect {
        rect: Rect::new(r.x + 1.5, r.y + 2.0, swatch_w, (r.height - 4.0).max(2.0)),
        radii: [2.0; 4],
        fill: base_col,
        border_width: 0.0,
        border_color: Color::TRANSPARENT,
    });

    // Right status / progress arc badge (`Play` / `Record` / `Queued` / `Stopped` on hover).
    let badge_s = (r.height - 8.0).clamp(11.0, 15.0);
    let badge_r = Rect::new(r.right() - badge_s - 4.0, r.y + 4.0, badge_s, badge_s);
    let center = badge_r.center();
    match slot.state {
        LauncherSlotState::Playing | LauncherSlotState::Queued | LauncherSlotState::Recording => {
            ctx.cmds.push(Command::Arc {
                center,
                radius: badge_s * 0.46,
                start: 0.0,
                sweep: TAU,
                width: 1.2,
                color: status_col.with_alpha(0.24),
            });
            let prog = slot.progress.clamp(0.0, 1.0);
            if prog > 0.01 {
                ctx.cmds.push(Command::Arc {
                    center,
                    radius: badge_s * 0.46,
                    start: -FRAC_PI_2,
                    sweep: prog * TAU,
                    width: 1.75,
                    color: status_col,
                });
            }
            let ic = if slot.state == LauncherSlotState::Recording {
                Icon::Record
            } else {
                Icon::Play
            };
            draw_icon(ic, badge_r.inflate(-3.2), status_col, ctx.cmds);
        }
        LauncherSlotState::Stopped => {
            if hovered {
                draw_icon(Icon::Play, badge_r.inflate(-2.5), pal.ink, ctx.cmds);
            } else {
                let ic = if slot.is_midi {
                    Icon::TrackMidi
                } else {
                    Icon::TrackAudio
                };
                draw_icon(ic, badge_r.inflate(-3.0), base_col.with_alpha(0.85), ctx.cmds);
            }
        }
        LauncherSlotState::Empty => {}
    }

    // Clip title inside remaining horizontal space.
    let title_x = r.x + swatch_w + 5.0;
    let title_w = (badge_r.x - 2.0 - title_x).max(8.0);
    let title_h = if r.height >= 34.0 { 16.0 } else { r.height - 4.0 };
    ctx.cmds.push(Command::PushClip(Rect::new(title_x, r.y, title_w, r.height)));
    ctx.text.draw_label(
        &slot.title,
        &type_scale::CAPTION_10,
        Rect::new(title_x, r.y + 3.0, title_w, title_h),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    // Bottom Follow Action / Launch Quantize micro-badge when cell is tall enough (>= 34px).
    if r.height >= 34.0 {
        let mut meta = String::new();
        if let Some(fa) = slot.follow_action.filter(|f| f.enabled && f.action_a != LauncherFollowActionKind::None) {
            meta.push_str(fa.action_a.badge());
            if fa.chance_a_pct < 100 {
                meta.push_str(&format!("{}%", fa.chance_a_pct));
            }
        }
        if let Some(q) = slot.launch_quantize {
            if !meta.is_empty() {
                meta.push(' ');
            }
            meta.push_str(q.label());
        }
        if !meta.is_empty() {
            ctx.text.draw_label(
                &meta,
                &type_scale::CAPTION_10,
                Rect::new(title_x, r.bottom() - 15.0, title_w + badge_s, 13.0),
                TextAlign::Start,
                pal.sub,
                ctx.cmds,
            );
        }
    }
    ctx.cmds.push(Command::PopClip);
}

fn paint_track_arbitration_controls(
    ctx: &mut PaintCtx<'_>,
    row: &LauncherRowLayout,
    ts: LauncherTrackStateVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    if ts.overridden {
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(
                row.row_rect.right() - LAUNCHER_STOP_COL_W,
                row.row_rect.y + 1.0,
                2.5,
                (row.row_rect.height - 2.0).max(2.0),
            ),
            radius: 1.0,
            color: match ts.owner {
                LauncherOwnerVm::Launcher { .. } => pal.run,
                LauncherOwnerVm::Stopped | LauncherOwnerVm::Arranger => pal.playhead,
            },
        });
    }

    if let Some(sb) = row.stop_btn {
        let wid = ID_LAUNCHER_TRACK_STOP_BASE.child(row.track_id);
        let active = ts.pending_stop || matches!(ts.owner, LauncherOwnerVm::Launcher { .. });
        let hov = input.hovered() == Some(wid);
        let prs = input.is_pressed(wid);
        let (bg, bd, fg) = if ts.pending_stop {
            (pal.playhead.with_alpha(0.24), pal.playhead, pal.playhead)
        } else if active {
            (pal.sheet_3, pal.line_strong, pal.ink)
        } else if hov || prs {
            (pal.raised, pal.line_strong, pal.ink)
        } else {
            (pal.sheet_2, pal.line, pal.muted)
        };
        Elevation::E1Raised.emit(sb, radius::CHIP, bg, pal, ctx.cmds);
        ctx.cmds.push(Command::Outline {
            rect: sb,
            radius: radius::CHIP,
            width: 1.0,
            color: bd,
        });
        draw_icon(Icon::Stop, sb.inflate(-4.0), fg, ctx.cmds);
    }

    if let Some(rb) = row.return_btn {
        let wid = ID_LAUNCHER_RETURN_TRACK_BASE.child(row.track_id);
        let hov = input.hovered() == Some(wid);
        let prs = input.is_pressed(wid);
        let lit = ts.overridden || ts.pending_return;
        let (bg, bd, fg) = if ts.pending_return {
            (pal.select.with_alpha(0.24), pal.select, pal.select)
        } else if lit {
            (pal.playhead.with_alpha(0.22), pal.playhead, pal.playhead)
        } else if hov || prs {
            (pal.sheet_3, pal.line_strong, pal.sub)
        } else {
            (pal.sheet_2, pal.line.with_alpha(0.65), pal.muted.with_alpha(0.5))
        };
        Elevation::E1Raised.emit(rb, radius::CHIP, bg, pal, ctx.cmds);
        ctx.cmds.push(Command::Outline {
            rect: rb,
            radius: radius::CHIP,
            width: 1.0,
            color: bd,
        });
        if rb.width >= 24.0 {
            ctx.text.draw_label(
                "↵",
                &type_scale::CAPTION_10,
                rb,
                TextAlign::Center,
                fg,
                ctx.cmds,
            );
        } else {
            draw_icon(Icon::ChevronLeft, rb.inflate(-3.0), fg, ctx.cmds);
        }
    }
}

fn paint_bottom_bars(ctx: &mut PaintCtx<'_>, layout: &LauncherLayout, panel: &LauncherPanelVm) {
    let pal = ctx.palette;
    let mr = layout.master_rect;
    ctx.cmds.push(Command::Rect {
        rect: mr,
        radius: 0.0,
        color: pal.sheet_2,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(mr.x, mr.y + 0.5),
        to: Point::new(mr.right(), mr.y + 0.5),
        width: 1.0,
        color: pal.line_strong,
    });
    let overridden = panel.overridden_count();
    let arb_txt = if overridden > 0 {
        format!("Launcher · {overridden} 轨")
    } else {
        "Arranger 控制中".to_owned()
    };
    ctx.text.draw_label(
        &arb_txt,
        &type_scale::CAPTION_10,
        mr.inflate_xy(-8.0, 0.0),
        TextAlign::Start,
        if overridden > 0 { pal.playhead } else { pal.muted },
        ctx.cmds,
    );

    let fr = layout.footer_rect;
    ctx.cmds.push(Command::Rect {
        rect: fr,
        radius: 0.0,
        color: pal.sheet,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(fr.x, fr.y + 0.5),
        to: Point::new(fr.right(), fr.y + 0.5),
        width: 1.0,
        color: pal.line,
    });
    let fa = panel.selected_follow_action();
    let summary = format!("{} · {}", panel.quantize.short_label(), fa.summary_badge());
    ctx.text.draw_label(
        &summary,
        &type_scale::MONO_10_5,
        fr.inflate_xy(-8.0, 0.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arranger::layout_arranger;
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};

    #[test]
    fn row_heights_and_scroll_stay_locked_one_to_one_with_arranger() {
        let mut vm = StudioViewModel::showcase();
        let panel = LauncherPanelVm::showcase(&vm);
        let arr_rect = Rect::new(300.0, 48.0, 820.0, 540.0);
        let lch_rect = Rect::new(4.0, 48.0, 296.0, 540.0);

        for scroll_y in [0.0_f32, 37.5, 92.0] {
            vm.arranger_scroll_y = scroll_y;
            let arr_l = layout_arranger(arr_rect, &vm);
            let lch_l = layout_launcher(lch_rect, &vm, &panel);
            assert_eq!(
                lch_l.rows.len(),
                arr_l.rows.len(),
                "row count mismatch at scroll_y={scroll_y}"
            );
            for (lr, ar) in lch_l.rows.iter().zip(arr_l.rows.iter()) {
                assert_eq!(lr.track_id, ar.track_id);
                assert_eq!(lr.is_auto_lane, ar.is_auto_lane);
                assert!(
                    (lr.row_rect.y - ar.header.y).abs() < 1e-3,
                    "row y mismatch: launcher {} vs arranger {}",
                    lr.row_rect.y,
                    ar.header.y
                );
                assert!(
                    (lr.row_rect.height - ar.header.height).abs() < 1e-3,
                    "row height mismatch: launcher {} vs arranger {}",
                    lr.row_rect.height,
                    ar.header.height
                );
            }
        }

        // Folding a group must hide the exact same child rows in Launcher and Arranger.
        if let Some(group) = vm.tracks.iter_mut().find(|t| t.kind == TrackKindVm::Group) {
            group.folded = true;
        }
        let arr_folded = layout_arranger(arr_rect, &vm);
        let lch_folded = layout_launcher(lch_rect, &vm, &panel);
        assert_eq!(lch_folded.rows.len(), arr_folded.rows.len());
    }

    #[test]
    fn hit_launcher_resolves_slots_scene_play_stop_return_and_toolbar_controls() {
        let vm = StudioViewModel::showcase();
        let panel = LauncherPanelVm::showcase(&vm);
        let rect = Rect::new(0.0, 0.0, 320.0, 560.0);
        let layout = layout_launcher(rect, &vm, &panel);

        assert_eq!(
            hit_launcher(&layout, layout.quantize_btn.center()),
            Some(LauncherHit::LaunchQuantize(layout.quantize_btn))
        );
        assert_eq!(
            hit_launcher(&layout, layout.follow_action_btn.center()),
            Some(LauncherHit::FollowAction(layout.follow_action_btn))
        );
        assert_eq!(
            hit_launcher(&layout, layout.stop_all_btn.center()),
            Some(LauncherHit::StopAll(layout.stop_all_btn))
        );
        assert_eq!(
            hit_launcher(&layout, layout.return_all_btn.center()),
            Some(LauncherHit::ReturnAllToArranger(layout.return_all_btn))
        );

        let first_scene = &layout.scenes[0];
        assert_eq!(
            hit_launcher(&layout, first_scene.play_btn.center()),
            Some(LauncherHit::ScenePlay {
                scene: first_scene.scene,
                rect: first_scene.play_btn,
            })
        );

        let cell = layout
            .cells
            .iter()
            .find(|c| c.slot_index.is_some() && c.rect.intersects(layout.grid_rect))
            .expect("visible launcher slot");
        assert_eq!(
            hit_launcher(&layout, cell.rect.center()),
            Some(LauncherHit::Slot {
                track_id: cell.track_id,
                scene: cell.scene,
                rect: cell.rect,
            })
        );

        let track_row = layout
            .rows
            .iter()
            .find(|r| !r.is_auto_lane && !r.is_group && r.row_rect.intersects(layout.body_rect))
            .expect("visible track row");
        let sb = track_row.stop_btn.unwrap();
        let rb = track_row.return_btn.unwrap();
        assert_eq!(
            hit_launcher(&layout, sb.center()),
            Some(LauncherHit::TrackStop {
                track_id: track_row.track_id,
                rect: sb,
            })
        );
        assert_eq!(
            hit_launcher(&layout, rb.center()),
            Some(LauncherHit::ReturnToArranger {
                track_id: track_row.track_id,
                rect: rb,
            })
        );

        // Verify HitStack registration covers slots, scenes, stop, and return buttons.
        let mut hits = HitStack::new();
        register_launcher_hits(&layout, &mut hits);
        assert_eq!(
            hits.hit(cell.rect.center(), Sense::CLICK).map(|r| r.id),
            Some(slot_widget_id(cell.track_id, cell.scene))
        );
        assert_eq!(
            hits.hit(sb.center(), Sense::CLICK).map(|r| r.id),
            Some(ID_LAUNCHER_TRACK_STOP_BASE.child(track_row.track_id))
        );
        assert_eq!(
            hits.hit(rb.center(), Sense::CLICK).map(|r| r.id),
            Some(ID_LAUNCHER_RETURN_TRACK_BASE.child(track_row.track_id))
        );
    }

    #[test]
    fn paint_launcher_renders_all_slot_states_and_five_themes_with_progress_arcs() {
        let vm = StudioViewModel::showcase();
        let mut panel = LauncherPanelVm::showcase(&vm);
        // Ensure a Recording slot is also exercised alongside Playing, Queued, Stopped, and Empty.
        if let Some(slot) = panel.slots.first_mut() {
            slot.state = LauncherSlotState::Recording;
            slot.progress = 0.5;
        }
        let rect = Rect::new(0.0, 0.0, 320.0, 560.0);
        let layout = layout_launcher(rect, &vm, &panel);
        let input = InputState::new();

        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            let mut te = TextEngine::bundled_only();
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut te, &mut cmds);
            paint_launcher(&mut ctx, &layout, &vm, &panel, &input);

            assert!(!cmds.is_empty(), "empty commands for theme {theme:?}");
            let arc_count = cmds
                .iter()
                .filter(|c| matches!(c, Command::Arc { .. }))
                .count();
            assert!(
                arc_count >= 2,
                "expected progress arcs for Playing/Queued/Recording slots in {theme:?}, got {arc_count}"
            );
        }
    }
}
