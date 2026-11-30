//! Top-level `V2Workbench` composing all 4 regions + Taffy layout + same-frame hit/input
//! dispatch + `OverlayStack` + `HighFreqOverlay` (playhead & live meters) -> `FrameScene`.

#[path = "shell_clicks/mod.rs"]
mod clicks;
#[path = "shell_dispatch/mod.rs"]
mod dispatch;

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, FrameScene, HighFreqOverlay, Mask, MotionPolicy, Point, Rect, Scene, SpringSpec,
};
use purloom_ui_core::layout::sty::{self, StyleExt};
use purloom_ui_core::{
    paper_grain_mask, place_popover, radius, springs, type_scale, AmbientClock, AmbientMode,
    AnimKey, ClayBudget, ClipHue, CursorIcon, Dismiss, HitRegion, HitStack, InputEvent, InputState,
    LayoutTree, OverlayEntry, OverlayId, OverlayStack, Palette, PeekState, PeekTarget, Sense, Side,
    SpringClock, TextAlign, TextEngine, ThemeCraft, ThemeId, TransportMood, WidgetId, Workspace,
    WorkspaceMsg, ZLayer,
};
use purloom_widgets::{
    clip_picker_palette, draw_color_picker_popover, draw_float_glass, draw_icon, draw_splitter,
    FloatGlassOptions, Icon, Orientation, PaintCtx,
};

use crate::arranger;
use crate::comping;
use crate::device_dock::{self, DockLayout};
use crate::footer::{self, FooterLayout, FOOTER_H};
use crate::inspector::{self, InspectorHits};
use crate::peek::{self, PeekLayout};
use crate::piano_roll;
use crate::sidebar;
use crate::snapshot::{ClipKindVm, StudioViewModel, TrackKindVm, V2Action, ViewMode};
use crate::topbar::{self, TopBarLayout, TOPBAR_H};
use dispatch::ActiveDrag;

pub(crate) const ID_SPLIT_LEFT: WidgetId = WidgetId::named("shell.split.left");
pub(crate) const ID_SPLIT_RIGHT: WidgetId = WidgetId::named("shell.split.right");
pub(crate) const ID_SPLIT_BOTTOM: WidgetId = WidgetId::named("shell.split.bottom");
pub(crate) const ID_POPOVER_BG: WidgetId = WidgetId::named("shell.popover.bg");
pub(crate) const ID_MENU_ITEM_BASE: WidgetId = WidgetId::named("shell.popover.item");
pub(crate) const ID_COLOR_SWATCH_BASE: WidgetId = WidgetId::named("shell.color.swatch");
pub(crate) const ID_COLOR_APPLY_TRACK: WidgetId = WidgetId::named("shell.color.apply_track");
pub(crate) const ID_COLOR_DEFAULT: WidgetId = WidgetId::named("shell.color.default");
pub(crate) const ID_TOAST_DISMISS: WidgetId = WidgetId::named("shell.toast.dismiss");
pub(crate) const ID_PEEK_XFADE_LEN: WidgetId = WidgetId::named("peek.xfade.len");

pub(crate) const ANIM_THEME_LERP: AnimKey = AnimKey(0x5448_454D_4501);
pub(crate) const ANIM_PRESS: AnimKey = AnimKey(0x5052_4553_5301);
pub(crate) const ANIM_ARR_OVERSCROLL: AnimKey = AnimKey(0x4F56_4552_5301);
pub(crate) const ANIM_TOAST: AnimKey = AnimKey(0x544F_4153_5401);
pub(crate) const ANIM_PEEK_BASE: u64 = 0x5045_454B_0000_0000;

const OVL_FILE_MENU: OverlayId = OverlayId(1_000_001);
const OVL_EXPORT_MENU: OverlayId = OverlayId(1_000_002);
const OVL_ADD_TRACK_MENU: OverlayId = OverlayId(1_000_003);
const OVL_ADD_DEVICE_MENU: OverlayId = OverlayId(1_000_004);
const OVL_COLOR_PICKER: OverlayId = OverlayId(1_000_005);
const OVL_THEME_MENU: OverlayId = OverlayId(1_000_006);
const OVL_ENGINE_MENU: OverlayId = OverlayId(1_000_007);
const OVL_DEVICE_PRESET_MENU: OverlayId = OverlayId(1_000_008);
const OVL_TOAST: OverlayId = OverlayId(1_000_009);

pub(crate) const ENGINE_SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 88_200, 96_000];
pub(crate) const ENGINE_BUFFER_SIZES: [u32; 5] = [64, 128, 256, 512, 1024];

/// Transient toast notice rendered on `ZLayer::Toast`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastNotice {
    pub message: String,
    pub is_error: bool,
    pub remaining_sec: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ActivePopover {
    #[default]
    None,
    FileMenu,
    ExportMenu,
    AddTrackMenu,
    AddDeviceMenu,
    ThemeMenu,
    EngineMenu,
    DevicePresetMenu(u64),
}

#[derive(Clone, Debug)]
pub(crate) struct PopoverLayout {
    pub overlay_id: OverlayId,
    pub rect: Rect,
    pub anchor: Rect,
    pub items: Vec<(Rect, String, String, bool)>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorPickerLayout {
    pub rect: Rect,
    pub anchor: Rect,
    pub swatches: [Rect; 16],
    pub apply_to_track: Rect,
    pub default_btn: Rect,
}

pub(crate) const FILE_MENU_ITEMS: &[(&str, &str)] = &[
    ("新建工程", "Ctrl+N"),
    ("打开工程...", "Ctrl+O"),
    ("保存", "Ctrl+S"),
    ("另存为...", "Ctrl+Shift+S"),
    ("导入音频...", ""),
    ("导入 MIDI...", ""),
    ("导入 DAWproject...", ""),
    ("撤销", "Ctrl+Z"),
    ("重做", "Ctrl+Shift+Z"),
];

pub(crate) const EXPORT_MENU_ITEMS: &[(&str, &str)] = &[
    ("导出 WAV 音频...", ""),
    ("导出 MIDI (.mid)...", ""),
    ("导出 DAWproject...", ""),
];

pub(crate) const ADD_TRACK_MENU_ITEMS: &[(&str, &str)] = &[
    ("MIDI / 乐器轨", ""),
    ("音频轨", ""),
    ("编组轨", ""),
    ("返回轨", ""),
];

pub(crate) const ADD_DEVICE_MENU_ITEMS: &[(&str, &str)] = &[
    ("Basic Synth", "purloom.basic-synth"),
    ("Wavetable Synth", "purloom.wavetable-synth"),
    ("FM Synth", "purloom.fm-synth"),
    ("Drum Kit", "purloom.drum-kit"),
    ("Peak EQ", "purloom.peak-eq"),
    ("Compressor", "purloom.compressor"),
    ("Reverb", "purloom.reverb"),
    ("Feedback Echo", "purloom.feedback-echo"),
    ("Delay", "purloom.delay"),
    ("Chorus", "purloom.chorus"),
];

pub(crate) const THEME_MENU_ITEMS: &[(ThemeId, &str, &str)] = &[
    (ThemeId::Day, "Day", "棉纸亮色"),
    (ThemeId::Night, "Night", "月夜深灰"),
    (ThemeId::Meadow, "Meadow", "草甸柔光"),
    (ThemeId::Tide, "Tide", "潮汐海玻"),
    (ThemeId::Aluminum, "Aluminum", "阳极氧化铝"),
];

/// Output of one `V2Workbench::frame` tick.
pub struct V2FrameOutput {
    pub frame: FrameScene,
    pub playhead_color: Color,
    pub theme_epoch: u64,
    pub cursor: CursorIcon,
    pub actions: Vec<V2Action>,
    pub wants_redraw: bool,
}

/// Complete Purloom Studio v2 GPU workbench state.
pub struct V2Workbench {
    pub workspace: Workspace,
    pub vm: StudioViewModel,
    pub toast: Option<ToastNotice>,
    pub(crate) text: TextEngine,
    pub(crate) layout_tree: LayoutTree,
    pub(crate) hits: HitStack,
    pub(crate) input: InputState,
    pub(crate) springs: SpringClock,
    pub(crate) ambient: AmbientClock,
    pub(crate) overlays: OverlayStack,
    pub(crate) clay_budget: ClayBudget,
    pub(crate) grain: Arc<Mask>,
    pub(crate) theme_epoch: u64,
    pub(crate) last_theme: ThemeId,
    pub(crate) theme_from: Option<Palette>,
    pub(crate) last_palette: Palette,
    pub(crate) next_peek_id: u64,
    pub(crate) known_peeks: Vec<u64>,
    pub(crate) drag: Option<ActiveDrag>,
    pub(crate) drag_active: bool,
    pub(crate) last_press_pos: Option<Point>,
    pub(crate) popover: ActivePopover,
    pub(crate) context_menu: Option<clicks::popover::ContextMenuState>,
    pub(crate) param_clipboard: Option<f32>,
    pub(crate) inline_edit: Option<clicks::popover::InlineNumericSession>,
    pub(crate) eq_interactive: device_dock::EqCurveInteractiveState,
    pub(crate) frame_mod_ring: Option<(Rect, f32)>,
    pub(crate) frame_drag_ghost: Option<Rect>,
    pub(crate) auditioning_browser_item: Option<u64>,
    pub(crate) last_frame_layout_passes: usize,
}

impl V2Workbench {
    pub fn new(vm: StudioViewModel) -> Self {
        Self::with_text(vm, TextEngine::new())
    }

    pub fn bundled_for_tests(vm: StudioViewModel) -> Self {
        Self::with_text(vm, TextEngine::bundled_only())
    }

    fn with_text(vm: StudioViewModel, text: TextEngine) -> Self {
        let workspace = Workspace::default();
        let initial_theme = workspace.theme;
        Self {
            workspace,
            vm,
            toast: None,
            text,
            layout_tree: LayoutTree::with_capacity(16),
            hits: HitStack::new(),
            input: InputState::new(),
            springs: SpringClock::new(),
            ambient: AmbientClock::default(),
            overlays: OverlayStack::new(),
            clay_budget: ClayBudget::new(),
            grain: paper_grain_mask(96, 0x5055_524C),
            theme_epoch: 1,
            last_theme: initial_theme,
            theme_from: None,
            last_palette: *initial_theme.palette(),
            next_peek_id: 1,
            known_peeks: Vec::new(),
            drag: None,
            drag_active: false,
            last_press_pos: None,
            popover: ActivePopover::None,
            context_menu: None,
            param_clipboard: None,
            inline_edit: None,
            eq_interactive: device_dock::EqCurveInteractiveState::default(),
            frame_mod_ring: None,
            frame_drag_ghost: None,
            auditioning_browser_item: None,
            last_frame_layout_passes: 0,
        }
    }

    pub fn show_notice(&mut self, message: impl Into<String>, is_error: bool) {
        let msg = message.into();
        if msg.is_empty() {
            return;
        }
        self.toast = Some(ToastNotice {
            message: msg,
            is_error,
            remaining_sec: if is_error { 5.0 } else { 3.0 },
        });
        if self.workspace.reduced_motion {
            self.springs.set(ANIM_TOAST, 1.0);
        } else {
            self.springs.set(ANIM_TOAST, 0.0);
            self.springs.animate_to(ANIM_TOAST, 1.0, springs::panel());
        }
    }

    pub fn clear_notice(&mut self) {
        self.toast = None;
        self.springs.remove(ANIM_TOAST);
    }

    pub fn active_toast(&self) -> Option<&ToastNotice> {
        self.toast.as_ref()
    }

    pub fn hit_stack(&self) -> &HitStack {
        &self.hits
    }

    pub fn set_theme(&mut self, theme: ThemeId) {
        if self.workspace.update(WorkspaceMsg::SetTheme(theme)) {
            self.last_theme = theme;
            self.theme_epoch = self.theme_epoch.wrapping_add(1);
            self.theme_from = None;
            self.last_palette = *theme.palette();
            self.springs.set(ANIM_THEME_LERP, 1.0);
        }
    }

    pub(crate) fn switch_theme_animated(&mut self, theme: ThemeId) {
        if self.workspace.update(WorkspaceMsg::SetTheme(theme)) {
            self.begin_theme_transition(theme);
        }
    }

    pub(crate) fn begin_theme_transition(&mut self, theme: ThemeId) {
        self.last_theme = theme;
        self.theme_epoch = self.theme_epoch.wrapping_add(1);
        if self.workspace.reduced_motion {
            self.theme_from = None;
            self.last_palette = *theme.palette();
            self.springs.set(ANIM_THEME_LERP, 1.0);
        } else {
            self.theme_from = Some(self.last_palette);
            self.springs.set(ANIM_THEME_LERP, 0.0);
            self.springs.animate_to(
                ANIM_THEME_LERP,
                1.0,
                SpringSpec::new(0.24, 1.0).with_rest_epsilons(0.002, 0.01),
            );
        }
    }

    pub(crate) fn open_peek_with_anchor(&mut self, target: PeekTarget, anchor: Rect) -> u64 {
        let pid = self.next_peek_id;
        self.next_peek_id += 1;
        let anchor_arr = [anchor.x, anchor.y, anchor.width, anchor.height];
        self.workspace
            .update(WorkspaceMsg::OpenPeek(PeekState::new(pid, target, anchor_arr)));
        self.known_peeks.push(pid);
        let key = AnimKey(ANIM_PEEK_BASE ^ pid);
        if self.workspace.reduced_motion {
            self.springs.set(key, 1.0);
        } else {
            self.springs.set(key, 0.0);
            self.springs.animate_to(key, 1.0, springs::peek());
        }
        pid
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        self.popover = ActivePopover::None;
        self.vm.view_mode = mode;
        self.workspace
            .update(WorkspaceMsg::SetPreset(mode.to_preset()));
        if matches!(mode, ViewMode::Comp | ViewMode::Edit) {
            self.workspace.bottom_open = false;
        }
        if self.vm.project_title == "Quiet Hours" {
            let showcase_tid = match mode {
                ViewMode::Comp => Some(8),
                ViewMode::Edit => Some(6),
                _ => None,
            };
            if let Some(tid) = showcase_tid {
                if self.vm.tracks.iter().any(|t| t.id == tid) {
                    self.vm.selected_track_id = tid;
                }
            }
        } else if self.vm.selected_track().is_none() {
            self.vm.selected_track_id = self
                .vm
                .tracks
                .iter()
                .find(|t| t.kind != TrackKindVm::Master)
                .or_else(|| self.vm.tracks.first())
                .map_or(0, |t| t.id);
        }
        if mode == ViewMode::Edit {
            let has_midi_sel = self
                .vm
                .selected_clip()
                .is_some_and(|c| c.kind == ClipKindVm::Midi);
            if !has_midi_sel {
                if let Some(mc) = self
                    .vm
                    .clips
                    .iter()
                    .find(|c| c.kind == ClipKindVm::Midi && c.track_id == self.vm.selected_track_id)
                    .or_else(|| self.vm.clips.iter().find(|c| c.kind == ClipKindVm::Midi))
                {
                    self.vm.selected_clip_id = mc.id;
                    self.vm.selected_track_id = mc.track_id;
                }
            }
        }
    }

    pub fn open_showcase_peek(&mut self) {
        let target = match self.vm.view_mode {
            ViewMode::Arrange => PeekTarget::Clip(self.vm.selected_clip_id),
            ViewMode::Mix => PeekTarget::Device(self.vm.selected_device_id),
            ViewMode::Comp => PeekTarget::Crossfade(1),
            ViewMode::Edit => return,
        };
        self.open_peek_with_anchor(target, Rect::ZERO);
    }

    fn panel_geom_signature(&self) -> (bool, u32, bool, u32, bool, u32) {
        (
            self.workspace.left_open,
            self.workspace.left_width.to_bits(),
            self.workspace.bottom_open,
            self.workspace.bottom_height.to_bits(),
            self.workspace.right_open,
            self.workspace.right_width.to_bits(),
        )
    }

    fn sync_peek_springs(&mut self) {
        let reduced = self.workspace.reduced_motion;
        for p in &self.workspace.peeks {
            if !self.known_peeks.contains(&p.id) {
                self.known_peeks.push(p.id);
                let key = AnimKey(ANIM_PEEK_BASE ^ p.id);
                if reduced {
                    self.springs.set(key, 1.0);
                } else {
                    self.springs.set(key, 0.0);
                    self.springs.animate_to(key, 1.0, springs::peek());
                }
            }
        }
        self.known_peeks.retain(|&pid| {
            let alive = self.workspace.peeks.iter().any(|p| p.id == pid);
            if !alive {
                self.springs.remove(AnimKey(ANIM_PEEK_BASE ^ pid));
            }
            alive
        });
    }

    /// Composes one frame from logical dimensions `(width, height)` at DPI `scale`.
    pub fn frame(
        &mut self,
        width: u32,
        height: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
    ) -> V2FrameOutput {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let phys_w = (width.max(1) as f32 * s).round().max(1.0) as u32;
        let phys_h = (height.max(1) as f32 * s).round().max(1.0) as u32;
        self.frame_physical(phys_w, phys_h, s, dt, events)
    }

    /// Composes one frame sized to exact physical surface pixels `(phys_width, phys_height)` at
    /// DPI `scale` so live swapchains (`wgpu::Surface`) never mismatch Win32 HWND extents on HiDPI.
    pub fn frame_physical(
        &mut self,
        phys_width: u32,
        phys_height: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
    ) -> V2FrameOutput {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let safe_dt = if dt.is_finite() && dt > 0.0 {
            dt.min(0.1)
        } else {
            0.0
        };
        let phys_w = phys_width.max(1);
        let phys_h = phys_height.max(1);
        let w = (phys_w as f32 / scale).max(320.0);
        let h = (phys_h as f32 / scale).max(240.0);
        let win = Rect::new(0.0, 0.0, w, h);
        self.text.set_scale(scale);

        self.last_frame_layout_passes = 0;
        self.frame_mod_ring = None;
        self.frame_drag_ghost = None;

        if self.workspace.theme != self.last_theme {
            self.begin_theme_transition(self.workspace.theme);
        }
        self.sync_peek_springs();

        let geom_before = self.panel_geom_signature();
        let mut regions = compute_shell_regions(&mut self.layout_tree, win, &self.workspace);
        self.last_frame_layout_passes += 1;

        let mut top_l = topbar::layout_topbar(regions.topbar);
        let mut foot_l = footer::layout_footer(regions.footer, self.vm.view_mode == ViewMode::Comp);
        let mut insp_l = regions
            .left
            .map(|r| inspector::layout_inspector_for(r, &self.vm, &self.workspace));
        let mut side_l = regions.right.map(|r| sidebar::layout_sidebar(r, &self.vm));
        let mut dock_l = regions
            .bottom
            .map(|r| device_dock::layout_dock(r, &self.vm, &self.workspace));
        let mut arr_l = matches!(self.vm.view_mode, ViewMode::Arrange | ViewMode::Mix)
            .then(|| arranger::layout_arranger(regions.center, &self.vm));
        let mut pr_l = (self.vm.view_mode == ViewMode::Edit)
            .then(|| piano_roll::layout_piano_roll(regions.center, &self.vm));
        let mut comp_l = (self.vm.view_mode == ViewMode::Comp)
            .then(|| comping::layout_comping(regions.center, &self.vm));
        let mut peek_ls: Vec<PeekLayout> = self
            .workspace
            .peeks
            .iter()
            .map(|p| {
                let st = self.springs.get(AnimKey(ANIM_PEEK_BASE ^ p.id)).unwrap_or(1.0);
                let bounds = peek_safe_bounds(&regions, p.target, &self.workspace);
                peek::layout_peek_scaled(p, bounds, &self.vm, st)
            })
            .collect();
        let mut pop_l = layout_active_popover(
            self.popover,
            win,
            &top_l,
            &foot_l,
            &arr_l,
            &insp_l,
            &dock_l,
            &self.vm,
            &self.workspace,
        );
        let mut color_l = self
            .vm
            .color_picker_open
            .then(|| insp_l.as_ref().map(|il| layout_color_picker(il.swatch_rect, win)))
            .flatten();
        let mut ctx_l = self
            .context_menu
            .as_ref()
            .map(|cm| clicks::popover::layout_context_menu(cm, win));
        let mut toast_rect = self
            .toast
            .as_ref()
            .map(|t| layout_toast_rect(win, regions.footer, &t.message, &mut self.text, 1.0));

        self.sync_overlays(&peek_ls, &pop_l, &ctx_l, &color_l, toast_rect);
        self.rebuild_hits(&ShellFrameLayouts {
            regions: &regions,
            top_l: &top_l,
            foot_l: &foot_l,
            insp_l: &insp_l,
            arr_l: &arr_l,
            pr_l: &pr_l,
            comp_l: &comp_l,
            dock_l: &dock_l,
            side_l: &side_l,
            peek_ls: &peek_ls,
            pop_l: &pop_l,
            ctx_l: &ctx_l,
            color_l: &color_l,
            toast_rect,
        });

        let mut actions = Vec::new();
        let mut ui_events = Vec::new();
        for &ev in events {
            if let InputEvent::PointerDown { pos, .. } = ev {
                if self
                    .inline_edit
                    .as_ref()
                    .is_some_and(|edit| !edit.rect.contains(pos))
                {
                    self.inline_edit = None;
                }
                for closed in self.overlays.click_outside(pos) {
                    if matches!(
                        closed,
                        OVL_FILE_MENU
                            | OVL_EXPORT_MENU
                            | OVL_ADD_TRACK_MENU
                            | OVL_ADD_DEVICE_MENU
                            | OVL_THEME_MENU
                            | OVL_ENGINE_MENU
                            | OVL_DEVICE_PRESET_MENU
                    ) {
                        self.popover = ActivePopover::None;
                    } else if closed == clicks::popover::OVL_CONTEXT_MENU {
                        self.context_menu = None;
                    } else if closed == OVL_COLOR_PICKER {
                        self.vm.color_picker_open = false;
                    } else if closed != OVL_TOAST {
                        self.workspace.update(WorkspaceMsg::ClosePeek(closed.0));
                    }
                }
            }
            ui_events.extend(self.input.handle(ev, &self.hits));
        }
        self.input.refresh_hover(&self.hits, &mut ui_events);
        self.dispatch_ui_events(
            &ui_events,
            &arr_l,
            &pr_l,
            &comp_l,
            &dock_l,
            &side_l,
            &peek_ls,
            &mut actions,
        );

        // Tick springs & accessibility motion policy
        self.springs.policy = if self.workspace.reduced_motion {
            MotionPolicy::Instant
        } else {
            MotionPolicy::Spring
        };
        if self.workspace.theme != self.last_theme {
            self.begin_theme_transition(self.workspace.theme);
        }
        self.sync_peek_springs();
        let springs_active = self.springs.tick(safe_dt);

        // Recover rubber-banded arranger horizontal overscroll smoothly back to 0.
        if let Some(ov_tick) = self.springs.get(ANIM_ARR_OVERSCROLL) {
            if ov_tick.abs() < 0.25 && !springs_active {
                self.vm.arranger_overscroll_tick = 0.0;
                self.springs.remove(ANIM_ARR_OVERSCROLL);
            } else {
                self.vm.arranger_overscroll_tick = f64::from(ov_tick);
            }
        }

        // Tick transient toast TTL
        if let Some(toast) = self.toast.as_mut() {
            toast.remaining_sec -= safe_dt;
            if toast.remaining_sec <= 0.0 {
                self.toast = None;
                self.springs.remove(ANIM_TOAST);
            }
        }

        // Only re-run Taffy layout if event dispatch actually changed panel geometry!
        let panel_geom_changed = self.panel_geom_signature() != geom_before;
        if panel_geom_changed {
            regions = compute_shell_regions(&mut self.layout_tree, win, &self.workspace);
            self.last_frame_layout_passes += 1;
        }
        if panel_geom_changed || !events.is_empty() || springs_active {
            top_l = topbar::layout_topbar(regions.topbar);
            foot_l = footer::layout_footer(regions.footer, self.vm.view_mode == ViewMode::Comp);
            insp_l = regions
                .left
                .map(|r| inspector::layout_inspector_for(r, &self.vm, &self.workspace));
            side_l = regions.right.map(|r| sidebar::layout_sidebar(r, &self.vm));
            dock_l = regions
                .bottom
                .map(|r| device_dock::layout_dock(r, &self.vm, &self.workspace));
            arr_l = matches!(self.vm.view_mode, ViewMode::Arrange | ViewMode::Mix)
                .then(|| arranger::layout_arranger(regions.center, &self.vm));
            pr_l = (self.vm.view_mode == ViewMode::Edit)
                .then(|| piano_roll::layout_piano_roll(regions.center, &self.vm));
            comp_l = (self.vm.view_mode == ViewMode::Comp)
                .then(|| comping::layout_comping(regions.center, &self.vm));
            peek_ls = self
                .workspace
                .peeks
                .iter()
                .map(|p| {
                    let st = self.springs.get(AnimKey(ANIM_PEEK_BASE ^ p.id)).unwrap_or(1.0);
                    let bounds = peek_safe_bounds(&regions, p.target, &self.workspace);
                    peek::layout_peek_scaled(p, bounds, &self.vm, st)
                })
                .collect();
            pop_l = layout_active_popover(
                self.popover,
                win,
                &top_l,
                &foot_l,
                &arr_l,
                &insp_l,
                &dock_l,
                &self.vm,
                &self.workspace,
            );
            color_l = self
                .vm
                .color_picker_open
                .then(|| insp_l.as_ref().map(|il| layout_color_picker(il.swatch_rect, win)))
                .flatten();
            ctx_l = self
                .context_menu
                .as_ref()
                .map(|cm| clicks::popover::layout_context_menu(cm, win));
            let toast_t = self.springs.get(ANIM_TOAST).unwrap_or(1.0);
            toast_rect = self
                .toast
                .as_ref()
                .map(|t| layout_toast_rect(win, regions.footer, &t.message, &mut self.text, toast_t));
            self.sync_overlays(&peek_ls, &pop_l, &ctx_l, &color_l, toast_rect);
            self.rebuild_hits(&ShellFrameLayouts {
                regions: &regions,
                top_l: &top_l,
                foot_l: &foot_l,
                insp_l: &insp_l,
                arr_l: &arr_l,
                pr_l: &pr_l,
                comp_l: &comp_l,
                dock_l: &dock_l,
                side_l: &side_l,
                peek_ls: &peek_ls,
                pop_l: &pop_l,
                ctx_l: &ctx_l,
                color_l: &color_l,
                toast_rect,
            });
        }

        let mood = if self.vm.recording {
            TransportMood::Recording
        } else if self.vm.playing {
            TransportMood::Playing
        } else {
            TransportMood::Idle
        };
        let theme = self.workspace.theme;
        let target_pal = *theme.palette();
        let effective_pal = if let Some(from_pal) = self.theme_from {
            let t = self.springs.get(ANIM_THEME_LERP).unwrap_or(1.0);
            if self.workspace.reduced_motion || t >= 0.999 || !self.springs.is_animating() {
                self.theme_from = None;
                target_pal
            } else {
                Palette::lerp(&from_pal, &target_pal, t)
            }
        } else {
            target_pal
        };
        self.last_palette = effective_pal;

        let craft = ThemeCraft::for_theme(theme)
            .with_reduce_transparency(self.workspace.reduce_transparency);
        let backdrop_time_sec = self.ambient.advance_with_mode(
            &craft,
            self.workspace.ambient_mode,
            safe_dt,
            self.vm.bpm as f32,
            mood,
            self.workspace.reduced_motion,
        );

        self.clay_budget.reset();

        let mut cmds = Vec::with_capacity(2048);
        // Pin desk backdrop shader time to 0.0 inside static Scene commands so GPU static caches
        // stay hot while `FrameScene.backdrop_time_sec` drives live ocean wave animation.
        cmds.extend(craft.desk_commands_with_mode(
            win,
            &effective_pal,
            0.0,
            self.workspace.ambient_mode,
            Some(&self.grain),
        ));

        let mut overlay = HighFreqOverlay::default();
        let popover_opaque_over_glass = self.overlays.has_glass_below(ZLayer::Popover);
        let toast_opaque_over_glass = self.overlays.has_glass_below(ZLayer::Toast);
        let track_color = self.vm.track_color(self.vm.selected_track_id, theme);
        let draw_preview = self.active_note_draw_preview();

        {
            let mut ctx = PaintCtx::with_palette(
                theme,
                &effective_pal,
                &craft,
                &mut self.text,
                &mut cmds,
            )
            .with_reduce_transparency(self.workspace.reduce_transparency);

            topbar::paint_topbar(
                &mut ctx,
                regions.topbar,
                &top_l,
                &self.vm,
                &self.workspace,
                &self.input,
            );
            if let (Some(r), Some(l)) = (regions.left, &insp_l) {
                inspector::paint_inspector(&mut ctx, r, l, &self.vm, &self.workspace, &self.input);
            }
            if let Some(l) = &arr_l {
                if let Some(ph) = arranger::paint_arranger(
                    &mut ctx,
                    regions.center,
                    l,
                    &self.vm,
                    &self.workspace,
                    &self.input,
                ) {
                    overlay.push_playhead(ph);
                }
            } else if let Some(l) = &pr_l {
                piano_roll::paint_piano_roll_with_overlay(
                    &mut ctx,
                    l,
                    &self.vm,
                    &self.workspace,
                    &self.input,
                    draw_preview,
                    Some(&mut overlay),
                );
            } else if let Some(l) = &comp_l {
                comping::paint_comping_with_overlay(
                    &mut ctx,
                    l,
                    &self.vm,
                    &self.workspace,
                    &mut self.clay_budget,
                    &self.input,
                    Some(&mut overlay),
                );
            }
            if let (Some(r), Some(l)) = (regions.bottom, &dock_l) {
                device_dock::paint_dock_with_overlay(
                    &mut ctx,
                    r,
                    l,
                    &self.vm,
                    &self.workspace,
                    &self.input,
                    Some(&mut overlay),
                );
            }
            if let (Some(r), Some(l)) = (regions.right, &side_l) {
                sidebar::paint_sidebar(&mut ctx, r, l, &self.vm, &self.workspace, &self.input);
            }
            footer::paint_footer(
                &mut ctx,
                regions.footer,
                &foot_l,
                &self.vm,
                &self.workspace,
                &self.input,
            );
            paint_splitters(&regions, &self.workspace, &self.input, &effective_pal, ctx.cmds);

            for (p, pl) in self.workspace.peeks.iter().zip(peek_ls.iter()) {
                peek::paint_peek(&mut ctx, pl, p, &self.vm, &self.input);
            }
            if let Some(cl) = &color_l {
                let cur = self
                    .vm
                    .selected_clip()
                    .map(|c| c.color(theme))
                    .unwrap_or_else(|| self.vm.track_color(self.vm.selected_track_id, theme));
                let hovered_sw = (0..16).find(|&i| {
                    self.input.hovered() == Some(ID_COLOR_SWATCH_BASE.child(i as u64))
                });
                let _ = draw_color_picker_popover(
                    &mut ctx,
                    cl.rect,
                    cur,
                    self.vm.color_apply_to_track,
                    hovered_sw,
                    popover_opaque_over_glass,
                );
            }
            if let Some(pl) = &pop_l {
                paint_popover_menu(&mut ctx, pl, &self.input, popover_opaque_over_glass);
            }
            if let Some(cl) = &ctx_l {
                clicks::popover::paint_context_menu(
                    &mut ctx,
                    cl,
                    &self.input,
                    popover_opaque_over_glass,
                );
            }
            if let Some(edit) = &self.inline_edit {
                clicks::popover::paint_inline_numeric_session(&mut ctx, edit);
            }
            if let (Some(toast), Some(tr)) = (&self.toast, toast_rect) {
                paint_toast_pill(&mut ctx, tr, toast, &self.input, toast_opaque_over_glass);
            }
        }

        if let Some((ring_r, frac)) = self.frame_mod_ring {
            overlay.push_ring(ring_r, frac, 2.0, track_color);
        }
        if let Some(ghost_r) = self.frame_drag_ghost {
            overlay.push_highlight(ghost_r, radius::CONTROL, effective_pal.select.with_alpha(0.24));
        }

        let mut overlay_occluders = Vec::with_capacity(peek_ls.len() + 5);
        for pl in &peek_ls {
            if !pl.rect.is_empty() {
                overlay_occluders.push(pl.rect);
            }
        }
        if let Some(cl) = &color_l {
            if !cl.rect.is_empty() {
                overlay_occluders.push(cl.rect);
            }
        }
        if let Some(pl) = &pop_l {
            if !pl.rect.is_empty() {
                overlay_occluders.push(pl.rect);
            }
        }
        if let Some(cl) = &ctx_l {
            if !cl.rect.is_empty() {
                overlay_occluders.push(cl.rect);
            }
        }
        if self.toast.is_some() {
            if let Some(tr) = toast_rect {
                if !tr.is_empty() {
                    overlay_occluders.push(tr);
                }
            }
        }
        for entry in self.overlays.iter() {
            if entry.layer >= ZLayer::FloatPeek
                && entry.id != OVL_TOAST
                && !entry.rect.is_empty()
                && !overlay_occluders.contains(&entry.rect)
            {
                overlay_occluders.push(entry.rect);
            }
        }

        let mut scene = Scene::with_scale(phys_w, phys_h, scale, effective_pal.desk);
        for cmd in cmds {
            scene.push(cmd);
        }
        let mut frame = FrameScene::new(scene);
        frame.overlay = overlay;
        frame.overlay_occluders = overlay_occluders;
        frame.backdrop_time_sec = backdrop_time_sec;

        let ambient_animating = craft.is_animated()
            && self.workspace.ambient_mode == AmbientMode::Calm
            && !self.workspace.reduced_motion
            && !self.vm.recording;
        let toast_active = self.toast.is_some();

        V2FrameOutput {
            frame,
            playhead_color: effective_pal.playhead,
            theme_epoch: self.theme_epoch,
            cursor: self.input.cursor(&self.hits),
            actions,
            wants_redraw: springs_active
                || self.vm.playing
                || self.vm.recording
                || ambient_animating
                || toast_active,
        }
    }

    fn rebuild_hits(&mut self, l: &ShellFrameLayouts<'_>) {
        self.hits.begin_frame();
        if let Some(floor) = self.overlays.modal_floor() {
            self.hits.set_floor(floor);
        }
        topbar::register_topbar_hits(l.top_l, &mut self.hits);
        if let Some(insp) = l.insp_l {
            inspector::register_inspector_hits(insp, &mut self.hits);
        }
        if let Some(arr) = l.arr_l {
            arranger::register_arranger_hits(arr, &mut self.hits);
        }
        if let Some(pr) = l.pr_l {
            piano_roll::register_piano_roll_hits(pr, &mut self.hits);
        }
        if let Some(comp) = l.comp_l {
            comping::register_comping_hits(comp, &mut self.hits);
        }
        if let Some(dock) = l.dock_l {
            device_dock::register_dock_hits(dock, &mut self.hits);
        }
        if let Some(side) = l.side_l {
            sidebar::register_sidebar_hits(side, &self.workspace, &mut self.hits);
        }
        footer::register_footer_hits(l.foot_l, &mut self.hits);
        register_splitter_hits(l.regions, &mut self.hits);
        for pl in l.peek_ls {
            peek::register_peek_hits(pl, &mut self.hits);
            register_peek_extra_hits(pl, &mut self.hits);
        }
        if let Some(pl) = l.pop_l {
            register_popover_hits(pl, &mut self.hits);
        }
        if let Some(cl) = l.ctx_l {
            clicks::popover::register_context_menu_hits(cl, &mut self.hits);
        }
        if let Some(edit) = &self.inline_edit {
            clicks::popover::register_inline_numeric_hits(edit, &mut self.hits);
        }
        if let Some(cl) = l.color_l {
            register_color_picker_hits(cl, &mut self.hits);
        }
        if let Some(tr) = l.toast_rect {
            self.hits.add(
                HitRegion::new(ID_TOAST_DISMISS, tr, Sense::CLICK)
                    .layer(ZLayer::Toast)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }

    fn sync_overlays(
        &mut self,
        peeks: &[PeekLayout],
        popover: &Option<PopoverLayout>,
        context_menu: &Option<clicks::popover::ContextMenuLayout>,
        color_picker: &Option<ColorPickerLayout>,
        toast_rect: Option<Rect>,
    ) {
        self.overlays = OverlayStack::new();
        for pl in peeks {
            let pinned = self
                .workspace
                .peeks
                .iter()
                .find(|p| p.id == pl.id)
                .is_some_and(|p| p.pinned);
            let mut entry = OverlayEntry::new(OverlayId(pl.id), ZLayer::FloatPeek, pl.rect);
            if pinned {
                entry = entry.dismiss(Dismiss::PINNED);
            }
            self.overlays.open(entry);
        }
        if let Some(cl) = color_picker {
            self.overlays.open(
                OverlayEntry::new(OVL_COLOR_PICKER, ZLayer::Popover, cl.rect)
                    .anchored(cl.anchor)
                    .dismiss(Dismiss::TRANSIENT),
            );
        }
        if let Some(pl) = popover {
            self.overlays.open(
                OverlayEntry::new(pl.overlay_id, ZLayer::Popover, pl.rect)
                    .anchored(pl.anchor)
                    .dismiss(Dismiss::TRANSIENT),
            );
        }
        if let Some(cl) = context_menu {
            self.overlays.open(
                OverlayEntry::new(cl.overlay_id, ZLayer::Popover, cl.rect)
                    .anchored(cl.anchor)
                    .dismiss(Dismiss::TRANSIENT),
            );
        }
        if let Some(tr) = toast_rect {
            self.overlays.open(
                OverlayEntry::new(OVL_TOAST, ZLayer::Toast, tr).dismiss(Dismiss::PINNED),
            );
        }
    }
}

struct ShellFrameLayouts<'a> {
    regions: &'a ShellRegions,
    top_l: &'a TopBarLayout,
    foot_l: &'a FooterLayout,
    insp_l: &'a Option<InspectorHits>,
    arr_l: &'a Option<arranger::ArrangerLayout>,
    pr_l: &'a Option<piano_roll::PianoRollLayout>,
    comp_l: &'a Option<comping::CompLayout>,
    dock_l: &'a Option<DockLayout>,
    side_l: &'a Option<sidebar::SidebarHits>,
    peek_ls: &'a [PeekLayout],
    pop_l: &'a Option<PopoverLayout>,
    ctx_l: &'a Option<clicks::popover::ContextMenuLayout>,
    color_l: &'a Option<ColorPickerLayout>,
    toast_rect: Option<Rect>,
}

#[allow(clippy::too_many_arguments)]
fn layout_active_popover(
    popover: ActivePopover,
    win: Rect,
    top_l: &TopBarLayout,
    foot_l: &FooterLayout,
    arr_l: &Option<arranger::ArrangerLayout>,
    insp_l: &Option<InspectorHits>,
    dock_l: &Option<DockLayout>,
    vm: &StudioViewModel,
    ws: &Workspace,
) -> Option<PopoverLayout> {
    let (overlay_id, anchor, raw_items, width, side) = match popover {
        ActivePopover::None => return None,
        ActivePopover::FileMenu => (
            OVL_FILE_MENU,
            top_l.menu,
            FILE_MENU_ITEMS
                .iter()
                .map(|&(l, s)| (l.to_owned(), s.to_owned(), false))
                .collect(),
            214.0_f32,
            Side::Below,
        ),
        ActivePopover::ExportMenu => (
            OVL_EXPORT_MENU,
            top_l.export,
            EXPORT_MENU_ITEMS
                .iter()
                .map(|&(l, s)| (l.to_owned(), s.to_owned(), false))
                .collect(),
            196.0_f32,
            Side::Below,
        ),
        ActivePopover::AddTrackMenu => {
            let anchor = arr_l.as_ref().map(|a| a.add_track)?;
            (
                OVL_ADD_TRACK_MENU,
                anchor,
                ADD_TRACK_MENU_ITEMS
                    .iter()
                    .map(|&(l, s)| (l.to_owned(), s.to_owned(), false))
                    .collect(),
                168.0_f32,
                Side::Below,
            )
        }
        ActivePopover::AddDeviceMenu => {
            let anchor = insp_l.as_ref().map(|i| i.add_device)?;
            (
                OVL_ADD_DEVICE_MENU,
                anchor,
                ADD_DEVICE_MENU_ITEMS
                    .iter()
                    .map(|&(l, s)| (l.to_owned(), s.to_owned(), false))
                    .collect(),
                216.0_f32,
                Side::Right,
            )
        }
        ActivePopover::ThemeMenu => (
            OVL_THEME_MENU,
            top_l.preset_btn,
            THEME_MENU_ITEMS
                .iter()
                .map(|&(tid, l, s)| (l.to_owned(), s.to_owned(), ws.theme == tid))
                .collect(),
            188.0_f32,
            Side::Below,
        ),
        ActivePopover::EngineMenu => {
            let cur_sr = vm.audio_summary.sample_rate;
            let cur_buf = vm.buffer_frames.unwrap_or(vm.audio_summary.buffer_size);
            let mut items = Vec::with_capacity(12);
            for sr in ENGINE_SAMPLE_RATES {
                let lbl = format!("采样率 {:.1} kHz", sr as f32 / 1000.0);
                let active = cur_sr == sr;
                items.push((lbl, if active { "当前".to_owned() } else { String::new() }, active));
            }
            for buf in ENGINE_BUFFER_SIZES {
                let lbl = format!("缓冲区 {buf} smp");
                let active = cur_buf == buf;
                items.push((lbl, if active { "当前".to_owned() } else { String::new() }, active));
            }
            let amb_sub = match ws.ambient_mode {
                AmbientMode::Off => "关闭",
                AmbientMode::Static => "静态",
                AmbientMode::Calm => "平静",
            };
            items.push((
                "背景环境动画".to_owned(),
                amb_sub.to_owned(),
                ws.ambient_mode != AmbientMode::Off,
            ));
            items.push((
                "减少动态效果".to_owned(),
                if ws.reduced_motion { "开" } else { "关" }.to_owned(),
                ws.reduced_motion,
            ));
            items.push((
                "降低透明度".to_owned(),
                if ws.reduce_transparency { "开" } else { "关" }.to_owned(),
                ws.reduce_transparency,
            ));
            (
                OVL_ENGINE_MENU,
                foot_l.engine_rect,
                items,
                228.0_f32,
                Side::Above,
            )
        }
        ActivePopover::DevicePresetMenu(dev_id) => {
            let card = dock_l
                .as_ref()?
                .cards
                .iter()
                .find(|c| c.device_id == dev_id)?;
            let dev = vm.devices.iter().find(|d| d.id == dev_id)?;
            let items = if dev.presets.is_empty() {
                vec![(dev.preset.clone(), "默认".to_owned(), true)]
            } else {
                dev.presets
                    .iter()
                    .map(|p| {
                        let active = p.name == dev.preset;
                        let sub = if p.is_user {
                            "用户".to_owned()
                        } else {
                            p.category.clone()
                        };
                        (p.name.clone(), sub, active)
                    })
                    .collect()
            };
            (
                OVL_DEVICE_PRESET_MENU,
                card.preset_rect,
                items,
                192.0_f32,
                Side::Above,
            )
        }
    };
    let row_h = 26.0;
    let pad = 6.0;
    let h = pad * 2.0 + raw_items.len() as f32 * row_h;
    let placed = place_popover(anchor, (width, h), win, side, 6.0, 8.0);
    let mut items = Vec::with_capacity(raw_items.len());
    for (idx, (lbl, sub, active)) in raw_items.into_iter().enumerate() {
        let ir = Rect::new(
            placed.rect.x + pad,
            placed.rect.y + pad + idx as f32 * row_h,
            placed.rect.width - pad * 2.0,
            row_h,
        );
        items.push((ir, lbl, sub, active));
    }
    Some(PopoverLayout {
        overlay_id,
        rect: placed.rect,
        anchor,
        items,
    })
}

fn layout_toast_rect(
    win: Rect,
    footer: Rect,
    message: &str,
    text: &mut TextEngine,
    anim_t: f32,
) -> Rect {
    let text_w = text.measure(message, &type_scale::BODY_12).0.ceil();
    let w = (text_w + 54.0).clamp(160.0, (win.width - 32.0).clamp(160.0, 440.0));
    let h = 30.0;
    let x = win.center().x - w * 0.5;
    let slide = (1.0 - anim_t.clamp(0.0, 1.0)) * 12.0;
    let y = (footer.y - h - 10.0 + slide).clamp(win.y + 8.0, (win.bottom() - h - 8.0).max(win.y + 8.0));
    Rect::new(x, y, w, h)
}

fn layout_color_picker(anchor: Rect, win: Rect) -> ColorPickerLayout {
    let placed = place_popover(anchor, (232.0, 174.0), win, Side::Right, 8.0, 8.0);
    let rect = placed.rect;
    let pad = 12.0;
    let header_r = Rect::new(rect.x + pad, rect.y + pad, rect.width - pad * 2.0, 18.0);
    let default_btn = Rect::new(header_r.right() - 52.0, header_r.y, 52.0, header_r.height);
    let grid_y = header_r.bottom() + 8.0;
    let gap = 5.0;
    let cell = (((rect.width - pad * 2.0) - gap * 7.0) / 8.0).clamp(14.0, 26.0);
    let mut swatches = [Rect::ZERO; 16];
    for (idx, sw) in swatches.iter_mut().enumerate() {
        let row = idx / 8;
        let c = idx % 8;
        *sw = Rect::new(
            rect.x + pad + c as f32 * (cell + gap),
            grid_y + row as f32 * (cell + gap),
            cell,
            cell,
        );
    }
    let custom_y = grid_y + cell * 2.0 + gap + 10.0;
    let apply_to_track = Rect::new(
        rect.x + pad,
        custom_y + 24.0 + 8.0,
        rect.width - pad * 2.0,
        18.0,
    );
    ColorPickerLayout {
        rect,
        anchor,
        swatches,
        apply_to_track,
        default_btn,
    }
}

fn register_popover_hits(layout: &PopoverLayout, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_POPOVER_BG, layout.rect, Sense::CLICK).layer(ZLayer::Popover));
    for (idx, (ir, _, _, _)) in layout.items.iter().enumerate() {
        hits.add(
            HitRegion::new(
                ID_MENU_ITEM_BASE.child(idx as u64),
                *ir,
                Sense::CLICK | Sense::FOCUS,
            )
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
        );
    }
}

fn register_color_picker_hits(layout: &ColorPickerLayout, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_POPOVER_BG, layout.rect, Sense::CLICK).layer(ZLayer::Popover));
    for (idx, &sr) in layout.swatches.iter().enumerate() {
        hits.add(
            HitRegion::new(ID_COLOR_SWATCH_BASE.child(idx as u64), sr, Sense::CLICK)
                .layer(ZLayer::Popover)
                .cursor(CursorIcon::Pointer),
        );
    }
    hits.add(
        HitRegion::new(ID_COLOR_APPLY_TRACK, layout.apply_to_track, Sense::CLICK)
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(ID_COLOR_DEFAULT, layout.default_btn, Sense::CLICK)
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
    );
}

fn register_peek_extra_hits(layout: &PeekLayout, hits: &mut HitStack) {
    if matches!(layout.target, PeekTarget::Crossfade(_)) {
        let len_r = Rect::new(layout.rect.right() - 68.0, layout.rect.y + 100.0, 56.0, 20.0);
        hits.add(
            HitRegion::new(ID_PEEK_XFADE_LEN, len_r, Sense::CLICK | Sense::DRAG)
                .layer(ZLayer::FloatPeek)
                .cursor(CursorIcon::ResizeNs),
        );
    }
}

fn paint_popover_menu(
    ctx: &mut PaintCtx<'_>,
    layout: &PopoverLayout,
    input: &InputState,
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        opaque_over_glass,
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(layout.rect, opts, pal, ctx.craft, ctx.cmds);
    for (idx, (ir, lbl, sub, active)) in layout.items.iter().enumerate() {
        let wid = ID_MENU_ITEM_BASE.child(idx as u64);
        let hovered = input.hovered() == Some(wid);
        let pressed = input.is_pressed(wid);
        if hovered || pressed || *active {
            ctx.cmds.push(Command::RoundedRect {
                rect: *ir,
                radii: [radius::CONTROL; 4],
                fill: if pressed {
                    pal.sheet_3
                } else if hovered {
                    pal.select.with_alpha(0.16)
                } else {
                    pal.select.with_alpha(0.10)
                },
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
        }
        let text_w = if sub.is_empty() {
            ir.width - 16.0
        } else {
            (ir.width * 0.62).max(40.0)
        };
        ctx.text.draw_label(
            lbl,
            if *active {
                &type_scale::LABEL_12
            } else {
                &type_scale::BODY_12
            },
            Rect::new(ir.x + 8.0, ir.y, text_w, ir.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        if !sub.is_empty() {
            ctx.text.draw_label(
                sub,
                &type_scale::CAPTION_10,
                Rect::new(
                    ir.x + 8.0 + text_w,
                    ir.y,
                    (ir.width - 16.0 - text_w).max(0.0),
                    ir.height,
                ),
                TextAlign::End,
                if *active { pal.select } else { pal.muted },
                ctx.cmds,
            );
        }
    }
}

fn paint_toast_pill(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    toast: &ToastNotice,
    input: &InputState,
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    let accent = if toast.is_error { pal.record } else { pal.select };
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        border_color: Some(accent.with_alpha(0.75)),
        opaque_over_glass,
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(rect, opts, pal, ctx.craft, ctx.cmds);
    ctx.cmds.push(Command::Circle {
        center: Point::new(rect.x + 14.0, rect.center().y),
        radius: 3.5,
        color: accent,
    });
    let text_r = Rect::new(rect.x + 24.0, rect.y, (rect.width - 48.0).max(20.0), rect.height);
    ctx.text.draw_label(
        &toast.message,
        &type_scale::BODY_12,
        text_r,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let close_r = Rect::new(rect.right() - 20.0, rect.center().y - 6.0, 12.0, 12.0);
    let hovered = input.hovered() == Some(ID_TOAST_DISMISS);
    draw_icon(
        Icon::Close,
        close_r,
        if hovered { pal.ink } else { pal.muted },
        ctx.cmds,
    );
}

pub(crate) fn color_picker_swatch_color(theme: ThemeId, idx: usize) -> (Color, ClipHue) {
    let palette = clip_picker_palette(theme);
    let col = palette.get(idx).copied().unwrap_or(ClipHue::Ochre.color(theme));
    let hue = ClipHue::ALL.get(idx % 8).copied().unwrap_or(ClipHue::Ochre);
    (col, hue)
}

#[derive(Clone, Copy, Debug)]
struct ShellRegions {
    topbar: Rect,
    left: Option<Rect>,
    center: Rect,
    bottom: Option<Rect>,
    right: Option<Rect>,
    footer: Rect,
    split_left: Option<Rect>,
    split_right: Option<Rect>,
    split_bottom: Option<Rect>,
}

fn peek_safe_bounds(regions: &ShellRegions, target: PeekTarget, ws: &Workspace) -> Rect {
    if matches!(target, PeekTarget::Device(_))
        && ws.bottom_tab == purloom_ui_core::BottomTab::Mixer
        && regions.center.height < 318.0
    {
        if let Some(bottom) = regions.bottom {
            return regions.center.union(bottom);
        }
    }
    regions.center
}

fn compute_shell_regions(tree: &mut LayoutTree, win: Rect, ws: &Workspace) -> ShellRegions {
    tree.clear();
    let topbar_n = tree.leaf(sty::basis(TOPBAR_H)).expect("taffy leaf");
    let footer_n = tree.leaf(sty::basis(FOOTER_H)).expect("taffy leaf");
    let left_n = ws.left_open.then(|| {
        tree.leaf(sty::basis(ws.left_width.min(win.width * 0.28)))
            .expect("left")
    });
    let right_n = ws.right_open.then(|| {
        tree.leaf(sty::basis(ws.right_width.min(win.width * 0.28)))
            .expect("right")
    });
    let center_top_n = tree.leaf(sty::grow()).expect("center");
    let bottom_n = ws.bottom_open.then(|| {
        tree.leaf(sty::basis(ws.bottom_height.min(win.height * 0.56)))
            .expect("bottom")
    });

    let mut mid_children = [center_top_n; 2];
    let mid_len = if let Some(bn) = bottom_n {
        mid_children[1] = bn;
        2
    } else {
        1
    };
    let mut mid_style = sty::column().gap(8.0);
    mid_style.flex_grow = 1.0;
    mid_style.flex_basis = purloom_ui_core::layout::taffy::prelude::Dimension::length(0.0);
    let mid_col_n = tree
        .node(mid_style, &mid_children[..mid_len])
        .expect("mid_col");

    let mut body_children = [mid_col_n; 3];
    let mut body_len = 0;
    if let Some(ln) = left_n {
        body_children[body_len] = ln;
        body_len += 1;
    }
    body_children[body_len] = mid_col_n;
    body_len += 1;
    if let Some(rn) = right_n {
        body_children[body_len] = rn;
        body_len += 1;
    }
    let mut body_style = sty::row().gap(8.0).pad(8.0);
    body_style.flex_grow = 1.0;
    body_style.flex_basis = purloom_ui_core::layout::taffy::prelude::Dimension::length(0.0);
    let body_n = tree
        .node(body_style, &body_children[..body_len])
        .expect("body");

    let root = tree
        .node(sty::column(), &[topbar_n, body_n, footer_n])
        .expect("root");
    let _ = tree.compute(root, win);

    let left = left_n.map(|n| tree.rect(n));
    let center = tree.rect(center_top_n);
    let bottom = bottom_n.map(|n| tree.rect(n));
    let right = right_n.map(|n| tree.rect(n));

    ShellRegions {
        topbar: tree.rect(topbar_n),
        left,
        center,
        bottom,
        right,
        footer: tree.rect(footer_n),
        split_left: left.map(|l| Rect::new(l.right(), l.y, 8.0, l.height)),
        split_right: right.map(|r| Rect::new(r.x - 8.0, r.y, 8.0, r.height)),
        split_bottom: bottom.map(|b| Rect::new(b.x, b.y - 8.0, b.width, 8.0)),
    }
}

fn register_splitter_hits(r: &ShellRegions, hits: &mut HitStack) {
    if let Some(sr) = r.split_left {
        hits.add(
            HitRegion::new(ID_SPLIT_LEFT, sr, Sense::DRAG | Sense::HOVER)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeEw),
        );
    }
    if let Some(sr) = r.split_right {
        hits.add(
            HitRegion::new(ID_SPLIT_RIGHT, sr, Sense::DRAG | Sense::HOVER)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeEw),
        );
    }
    if let Some(sr) = r.split_bottom {
        hits.add(
            HitRegion::new(ID_SPLIT_BOTTOM, sr, Sense::DRAG | Sense::HOVER)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeNs),
        );
    }
}

fn paint_splitters(
    r: &ShellRegions,
    ws: &Workspace,
    input: &InputState,
    pal: &Palette,
    cmds: &mut Vec<Command>,
) {
    if let Some(sr) = r.split_left {
        draw_splitter(
            sr,
            Orientation::Vertical,
            input.hovered() == Some(ID_SPLIT_LEFT),
            input.is_dragging(ID_SPLIT_LEFT),
            ws.layout_edit_mode,
            pal,
            cmds,
        );
    }
    if let Some(sr) = r.split_right {
        draw_splitter(
            sr,
            Orientation::Vertical,
            input.hovered() == Some(ID_SPLIT_RIGHT),
            input.is_dragging(ID_SPLIT_RIGHT),
            ws.layout_edit_mode,
            pal,
            cmds,
        );
    }
    if let Some(sr) = r.split_bottom {
        draw_splitter(
            sr,
            Orientation::Horizontal,
            input.hovered() == Some(ID_SPLIT_BOTTOM),
            input.is_dragging(ID_SPLIT_BOTTOM),
            ws.layout_edit_mode,
            pal,
            cmds,
        );
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;

#[cfg(test)]
mod w1_2_tests {
    use super::*;

    #[test]
    fn frame_physical_collects_all_overlay_occluders_and_clamps_peek_inside_center() {
        for (w, h, scale) in [(1440_u32, 900_u32, 1.5_f32), (1280, 720, 1.0)] {
            let mut wb = V2Workbench::bundled_for_tests(StudioViewModel::showcase());
            wb.workspace.reduced_motion = true;
            wb.set_view_mode(ViewMode::Arrange);
            wb.open_showcase_peek();
            let out = wb.frame(w, h, scale, 1.0 / 60.0, &[]);

            let win = Rect::new(0.0, 0.0, w as f32, h as f32);
            let regions = compute_shell_regions(&mut wb.layout_tree, win, &wb.workspace);
            let peek_rect = wb
                .overlays
                .iter()
                .find(|e| e.layer == ZLayer::FloatPeek)
                .expect("showcase peek overlay")
                .rect;
            assert!(
                out.frame.overlay_occluders.contains(&peek_rect),
                "peek rect must be in FrameScene::overlay_occluders"
            );
            assert!(
                peek_rect.x >= regions.center.x + 12.0 - 0.01
                    && peek_rect.right() <= regions.center.right() - 12.0 + 0.01
                    && peek_rect.y >= regions.center.y + 12.0 - 0.01
                    && peek_rect.bottom() <= regions.center.bottom() - 12.0 + 0.01,
                "Clip peek {peek_rect:?} escaped center {:?} at {w}x{h}@{scale}x",
                regions.center
            );
            if let Some(right_r) = regions.right {
                assert!(peek_rect.intersect(right_r).is_empty());
            }
            if let Some(bottom_r) = regions.bottom {
                assert!(peek_rect.intersect(bottom_r).is_empty());
            }

            // Also verify Night Mix Device Peek (Ladder 24) occludes playhead and fits center at 1440x900
            if w == 1440 {
                wb.workspace.peeks.clear();
                wb.set_theme(ThemeId::Night);
                wb.set_view_mode(ViewMode::Mix);
                wb.open_showcase_peek();
                wb.popover = ActivePopover::FileMenu;
                wb.vm.color_picker_open = true;
                wb.show_notice("测试提示", false);
                let out_all = wb.frame(w, h, scale, 1.0 / 60.0, &[]);
                assert_eq!(
                    out_all.frame.overlay_occluders.len(),
                    4,
                    "expected peek + color_picker + popover + toast in overlay_occluders: {:?}",
                    out_all.frame.overlay_occluders
                );
            }
        }
    }
}
