//! Top-level `V2Workbench` composing all 4 regions + Taffy layout + same-frame hit/input
//! dispatch + `OverlayStack` + `HighFreqOverlay` (playhead & live meters) -> `FrameScene`.

#[path = "shell_clicks.rs"]
mod clicks;
#[path = "shell_dispatch.rs"]
mod dispatch;

use std::sync::Arc;

use purloom_gfx::{Color, Command, FrameScene, HighFreqOverlay, Mask, Point, Rect, Scene};
use purloom_ui_core::layout::sty::{self, StyleExt};
use purloom_ui_core::{
    paper_grain_mask, place_popover, radius, type_scale, AmbientClock, ClayBudget, ClipHue,
    CursorIcon, Dismiss, HitRegion, HitStack, InputEvent, InputState, LayoutTree, OverlayEntry,
    OverlayId, OverlayStack, PeekState, PeekTarget, Sense, Side, SpringClock, TextAlign,
    TextEngine, ThemeCraft, ThemeId, TransportMood, WidgetId, Workspace, WorkspaceMsg, ZLayer,
};
use purloom_widgets::{
    clip_picker_palette, draw_color_picker_popover, draw_desk_backdrop, draw_float_glass,
    draw_splitter, FloatGlassOptions, Orientation, PaintCtx,
};

use crate::arranger;
use crate::comping;
use crate::device_dock;
use crate::footer::{self, FOOTER_H};
use crate::inspector::{self, InspectorHits};
use crate::peek::{self, PeekLayout};
use crate::piano_roll;
use crate::sidebar;
use crate::snapshot::{StudioViewModel, V2Action, ViewMode};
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

const OVL_FILE_MENU: OverlayId = OverlayId(1_000_001);
const OVL_EXPORT_MENU: OverlayId = OverlayId(1_000_002);
const OVL_ADD_TRACK_MENU: OverlayId = OverlayId(1_000_003);
const OVL_ADD_DEVICE_MENU: OverlayId = OverlayId(1_000_004);
const OVL_COLOR_PICKER: OverlayId = OverlayId(1_000_005);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ActivePopover {
    #[default]
    None,
    FileMenu,
    ExportMenu,
    AddTrackMenu,
    AddDeviceMenu,
}

#[derive(Clone, Debug)]
pub(crate) struct PopoverLayout {
    pub overlay_id: OverlayId,
    pub rect: Rect,
    pub anchor: Rect,
    pub items: Vec<(Rect, &'static str, &'static str)>,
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
    pub(crate) text: TextEngine,
    pub(crate) hits: HitStack,
    pub(crate) input: InputState,
    pub(crate) springs: SpringClock,
    pub(crate) ambient: AmbientClock,
    pub(crate) overlays: OverlayStack,
    pub(crate) clay_budget: ClayBudget,
    pub(crate) grain: Arc<Mask>,
    pub(crate) theme_epoch: u64,
    pub(crate) next_peek_id: u64,
    pub(crate) drag: Option<ActiveDrag>,
    pub(crate) drag_active: bool,
    pub(crate) last_press_pos: Option<Point>,
    pub(crate) popover: ActivePopover,
}

impl V2Workbench {
    pub fn new(vm: StudioViewModel) -> Self {
        Self::with_text(vm, TextEngine::new())
    }

    pub fn bundled_for_tests(vm: StudioViewModel) -> Self {
        Self::with_text(vm, TextEngine::bundled_only())
    }

    fn with_text(vm: StudioViewModel, text: TextEngine) -> Self {
        Self {
            workspace: Workspace::default(),
            vm,
            text,
            hits: HitStack::new(),
            input: InputState::new(),
            springs: SpringClock::new(),
            ambient: AmbientClock::default(),
            overlays: OverlayStack::new(),
            clay_budget: ClayBudget::new(),
            grain: paper_grain_mask(96, 0x5055_524C),
            theme_epoch: 1,
            next_peek_id: 1,
            drag: None,
            drag_active: false,
            last_press_pos: None,
            popover: ActivePopover::None,
        }
    }

    pub fn set_theme(&mut self, theme: ThemeId) {
        if self.workspace.update(WorkspaceMsg::SetTheme(theme)) {
            self.theme_epoch = self.theme_epoch.wrapping_add(1);
        }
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
                .find(|t| t.kind != crate::snapshot::TrackKindVm::Master)
                .or_else(|| self.vm.tracks.first())
                .map_or(0, |t| t.id);
        }
    }

    pub fn open_showcase_peek(&mut self) {
        let target = match self.vm.view_mode {
            ViewMode::Arrange => PeekTarget::Clip(self.vm.selected_clip_id),
            ViewMode::Mix => PeekTarget::Device(self.vm.selected_device_id),
            ViewMode::Comp => PeekTarget::Crossfade(1),
            ViewMode::Edit => return,
        };
        let id = self.next_peek_id;
        self.next_peek_id += 1;
        self.workspace
            .update(WorkspaceMsg::OpenPeek(PeekState::new(id, target, [0.0; 4])));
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
        let phys_w = phys_width.max(1);
        let phys_h = phys_height.max(1);
        let w = (phys_w as f32 / scale).max(320.0);
        let h = (phys_h as f32 / scale).max(240.0);
        let win = Rect::new(0.0, 0.0, w, h);
        self.text.set_scale(scale);

        let regions = compute_shell_regions(win, &self.workspace);
        let top_l = topbar::layout_topbar(regions.topbar);
        let foot_l = footer::layout_footer(regions.footer, self.vm.view_mode == ViewMode::Comp);
        let insp_l = regions
            .left
            .map(|r| inspector::layout_inspector(r, &self.vm));
        let side_l = regions.right.map(|r| sidebar::layout_sidebar(r, &self.vm));
        let dock_l = regions
            .bottom
            .map(|r| device_dock::layout_dock(r, &self.vm, &self.workspace));
        let arr_l = matches!(self.vm.view_mode, ViewMode::Arrange | ViewMode::Mix)
            .then(|| arranger::layout_arranger(regions.center, &self.vm));
        let pr_l = (self.vm.view_mode == ViewMode::Edit)
            .then(|| piano_roll::layout_piano_roll(regions.center, &self.vm));
        let comp_l = (self.vm.view_mode == ViewMode::Comp)
            .then(|| comping::layout_comping(regions.center, &self.vm));
        let peek_ls: Vec<PeekLayout> = self
            .workspace
            .peeks
            .iter()
            .map(|p| peek::layout_peek(p, win, &self.vm))
            .collect();
        let pop_l = layout_active_popover(
            self.popover,
            win,
            &top_l,
            &arr_l,
            &insp_l,
        );
        let color_l = self
            .vm
            .color_picker_open
            .then(|| insp_l.as_ref().map(|il| layout_color_picker(il.swatch_rect, win)))
            .flatten();

        self.sync_overlays(&peek_ls, &pop_l, &color_l);

        self.hits.begin_frame();
        if let Some(floor) = self.overlays.modal_floor() {
            self.hits.set_floor(floor);
        }
        topbar::register_topbar_hits(&top_l, &mut self.hits);
        if let Some(l) = &insp_l {
            inspector::register_inspector_hits(l, &mut self.hits);
        }
        if let Some(l) = &arr_l {
            arranger::register_arranger_hits(l, &mut self.hits);
        }
        if let Some(l) = &pr_l {
            piano_roll::register_piano_roll_hits(l, &mut self.hits);
        }
        if let Some(l) = &comp_l {
            comping::register_comping_hits(l, &mut self.hits);
        }
        if let Some(l) = &dock_l {
            device_dock::register_dock_hits(l, &mut self.hits);
        }
        if let Some(l) = &side_l {
            sidebar::register_sidebar_hits(l, &self.workspace, &mut self.hits);
        }
        footer::register_footer_hits(&foot_l, &mut self.hits);
        register_splitter_hits(&regions, &mut self.hits);
        for pl in &peek_ls {
            peek::register_peek_hits(pl, &mut self.hits);
        }
        if let Some(pl) = &pop_l {
            register_popover_hits(pl, &mut self.hits);
        }
        if let Some(cl) = &color_l {
            register_color_picker_hits(cl, &mut self.hits);
        }

        let mut actions = Vec::new();
        let mut ui_events = Vec::new();
        for &ev in events {
            if let InputEvent::PointerDown { pos, .. } = ev {
                for closed in self.overlays.click_outside(pos) {
                    if matches!(
                        closed,
                        OVL_FILE_MENU | OVL_EXPORT_MENU | OVL_ADD_TRACK_MENU | OVL_ADD_DEVICE_MENU
                    ) {
                        self.popover = ActivePopover::None;
                    } else if closed == OVL_COLOR_PICKER {
                        self.vm.color_picker_open = false;
                    } else {
                        self.workspace.update(WorkspaceMsg::ClosePeek(closed.0));
                    }
                }
            }
            ui_events.extend(self.input.handle(ev, &self.hits));
        }
        self.input.refresh_hover(&self.hits, &mut ui_events);
        self.dispatch_ui_events(&ui_events, &arr_l, &pr_l, &dock_l, &peek_ls, &mut actions);

        let springs_active = self.springs.tick(dt);
        let mood = if self.vm.recording {
            TransportMood::Recording
        } else if self.vm.playing {
            TransportMood::Playing
        } else {
            TransportMood::Idle
        };
        let theme = self.workspace.theme;
        let pal = theme.palette();
        let craft = ThemeCraft::for_theme(theme);
        let shader_t = self
            .ambient
            .advance_for(&craft, dt, self.vm.bpm as f32, mood, false);

        let regions = compute_shell_regions(win, &self.workspace);
        self.clay_budget.reset();

        let mut cmds = Vec::with_capacity(2048);
        draw_desk_backdrop(win, theme, &craft, shader_t, Some(&self.grain), &mut cmds);

        let mut overlay = HighFreqOverlay::default();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut self.text, &mut cmds);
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
                    if self.workspace.peeks.is_empty() {
                        overlay.push_playhead(ph);
                    } else {
                        ctx.cmds.push(Command::Rect {
                            rect: ph,
                            radius: 0.0,
                            color: pal.playhead,
                        });
                    }
                }
            } else if let Some(l) = &pr_l {
                piano_roll::paint_piano_roll(&mut ctx, l, &self.vm, &self.workspace, &self.input);
            } else if let Some(l) = &comp_l {
                comping::paint_comping(
                    &mut ctx,
                    l,
                    &self.vm,
                    &self.workspace,
                    &mut self.clay_budget,
                    &self.input,
                );
            }
            if let (Some(r), Some(l)) = (regions.bottom, &dock_l) {
                device_dock::paint_dock(&mut ctx, r, l, &self.vm, &self.workspace, &self.input);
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
            paint_splitters(&regions, &self.workspace, &self.input, pal, ctx.cmds);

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
                    false,
                );
            }
            if let Some(pl) = &pop_l {
                paint_popover_menu(&mut ctx, pl, &self.input);
            }
        }

        let mut scene = Scene::with_scale(phys_w, phys_h, scale, pal.desk);
        for cmd in cmds {
            scene.push(cmd);
        }
        let mut frame = FrameScene::new(scene);
        frame.overlay = overlay;

        V2FrameOutput {
            frame,
            playhead_color: pal.playhead,
            theme_epoch: self.theme_epoch,
            cursor: self.input.cursor(&self.hits),
            actions,
            wants_redraw: springs_active || self.vm.playing || craft.is_animated(),
        }
    }

    fn sync_overlays(
        &mut self,
        peeks: &[PeekLayout],
        popover: &Option<PopoverLayout>,
        color_picker: &Option<ColorPickerLayout>,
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
    }
}

fn layout_active_popover(
    popover: ActivePopover,
    win: Rect,
    top_l: &TopBarLayout,
    arr_l: &Option<crate::arranger::ArrangerLayout>,
    insp_l: &Option<InspectorHits>,
) -> Option<PopoverLayout> {
    let (overlay_id, anchor, raw_items, width, side) = match popover {
        ActivePopover::None => return None,
        ActivePopover::FileMenu => (
            OVL_FILE_MENU,
            top_l.menu,
            FILE_MENU_ITEMS,
            214.0_f32,
            Side::Below,
        ),
        ActivePopover::ExportMenu => (
            OVL_EXPORT_MENU,
            top_l.export,
            EXPORT_MENU_ITEMS,
            196.0_f32,
            Side::Below,
        ),
        ActivePopover::AddTrackMenu => {
            let anchor = arr_l.as_ref().map(|a| a.add_track)?;
            (
                OVL_ADD_TRACK_MENU,
                anchor,
                ADD_TRACK_MENU_ITEMS,
                168.0_f32,
                Side::Below,
            )
        }
        ActivePopover::AddDeviceMenu => {
            let anchor = insp_l.as_ref().map(|i| i.add_device)?;
            (
                OVL_ADD_DEVICE_MENU,
                anchor,
                ADD_DEVICE_MENU_ITEMS,
                216.0_f32,
                Side::Right,
            )
        }
    };
    let row_h = 26.0;
    let pad = 6.0;
    let h = pad * 2.0 + raw_items.len() as f32 * row_h;
    let placed = place_popover(anchor, (width, h), win, side, 6.0, 8.0);
    let mut items = Vec::with_capacity(raw_items.len());
    for (idx, &(lbl, sub)) in raw_items.iter().enumerate() {
        let ir = Rect::new(
            placed.rect.x + pad,
            placed.rect.y + pad + idx as f32 * row_h,
            placed.rect.width - pad * 2.0,
            row_h,
        );
        items.push((ir, lbl, sub));
    }
    Some(PopoverLayout {
        overlay_id,
        rect: placed.rect,
        anchor,
        items,
    })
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
    for (idx, &(ir, _, _)) in layout.items.iter().enumerate() {
        hits.add(
            HitRegion::new(
                ID_MENU_ITEM_BASE.child(idx as u64),
                ir,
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

fn paint_popover_menu(ctx: &mut PaintCtx<'_>, layout: &PopoverLayout, input: &InputState) {
    let pal = ctx.palette;
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(layout.rect, opts, pal, ctx.craft, ctx.cmds);
    for (idx, &(ir, lbl, sub)) in layout.items.iter().enumerate() {
        let wid = ID_MENU_ITEM_BASE.child(idx as u64);
        let hovered = input.hovered() == Some(wid);
        let pressed = input.is_pressed(wid);
        if hovered || pressed {
            ctx.cmds.push(Command::RoundedRect {
                rect: ir,
                radii: [radius::CONTROL; 4],
                fill: if pressed { pal.sheet_3 } else { pal.select.with_alpha(0.16) },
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
            &type_scale::BODY_12,
            Rect::new(ir.x + 8.0, ir.y, text_w, ir.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        if !sub.is_empty() {
            ctx.text.draw_label(
                sub,
                &type_scale::CAPTION_10,
                Rect::new(ir.x + 8.0 + text_w, ir.y, (ir.width - 16.0 - text_w).max(0.0), ir.height),
                TextAlign::End,
                pal.muted,
                ctx.cmds,
            );
        }
    }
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

fn compute_shell_regions(win: Rect, ws: &Workspace) -> ShellRegions {
    let mut tree = LayoutTree::new();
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

    let mut mid_children = vec![center_top_n];
    if let Some(bn) = bottom_n {
        mid_children.push(bn);
    }
    let mut mid_style = sty::column().gap(8.0);
    mid_style.flex_grow = 1.0;
    mid_style.flex_basis = purloom_ui_core::layout::taffy::prelude::Dimension::length(0.0);
    let mid_col_n = tree.node(mid_style, &mid_children).expect("mid_col");

    let mut body_children = Vec::new();
    if let Some(ln) = left_n {
        body_children.push(ln);
    }
    body_children.push(mid_col_n);
    if let Some(rn) = right_n {
        body_children.push(rn);
    }
    let mut body_style = sty::row().gap(8.0).pad(8.0);
    body_style.flex_grow = 1.0;
    body_style.flex_basis = purloom_ui_core::layout::taffy::prelude::Dimension::length(0.0);
    let body_n = tree.node(body_style, &body_children).expect("body");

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
    pal: &purloom_ui_core::Palette,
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
