//! Top-level `V2Workbench` composing all 4 regions + Taffy layout + same-frame hit/input
//! dispatch + `OverlayStack` + `HighFreqOverlay` (playhead & live meters) -> `FrameScene`.

#[path = "shell_clicks.rs"]
mod clicks;
#[path = "shell_dispatch.rs"]
mod dispatch;

use std::sync::Arc;

use purloom_gfx::{Color, Command, FrameScene, HighFreqOverlay, Mask, Rect, Scene};
use purloom_ui_core::layout::sty::{self, StyleExt};
use purloom_ui_core::{
    paper_grain_mask, AmbientClock, ClayBudget, CursorIcon, HitRegion, HitStack, InputEvent,
    InputState, LayoutTree, OverlayEntry, OverlayId, OverlayStack, PeekState, PeekTarget, Sense,
    SpringClock, TextEngine, ThemeCraft, ThemeId, TransportMood, WidgetId, Workspace, WorkspaceMsg,
    ZLayer,
};
use purloom_widgets::{
    draw_color_picker_popover, draw_desk_backdrop, draw_splitter, Orientation, PaintCtx,
};

use crate::arranger;
use crate::comping;
use crate::device_dock;
use crate::footer::{self, FOOTER_H};
use crate::inspector;
use crate::peek::{self, PeekLayout};
use crate::piano_roll;
use crate::sidebar;
use crate::snapshot::{StudioViewModel, V2Action, ViewMode};
use crate::topbar::{self, TOPBAR_H};
use dispatch::ActiveDrag;

pub(crate) const ID_SPLIT_LEFT: WidgetId = WidgetId::named("shell.split.left");
pub(crate) const ID_SPLIT_RIGHT: WidgetId = WidgetId::named("shell.split.right");
pub(crate) const ID_SPLIT_BOTTOM: WidgetId = WidgetId::named("shell.split.bottom");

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
        }
    }

    pub fn set_theme(&mut self, theme: ThemeId) {
        if self.workspace.update(WorkspaceMsg::SetTheme(theme)) {
            self.theme_epoch = self.theme_epoch.wrapping_add(1);
        }
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        self.vm.view_mode = mode;
        self.workspace
            .update(WorkspaceMsg::SetPreset(mode.to_preset()));
        if mode == ViewMode::Comp {
            self.workspace.bottom_open = false;
            self.vm.selected_track_id = 8;
        } else if mode == ViewMode::Edit {
            self.workspace.bottom_open = false;
            self.vm.selected_track_id = 6;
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

        self.sync_overlays(&peek_ls);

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

        let mut actions = Vec::new();
        let mut ui_events = Vec::new();
        for &ev in events {
            if let InputEvent::PointerDown { pos, .. } = ev {
                for closed in self.overlays.click_outside(pos) {
                    self.workspace.update(WorkspaceMsg::ClosePeek(closed.0));
                }
            }
            ui_events.extend(self.input.handle(ev, &self.hits));
        }
        self.input.refresh_hover(&self.hits, &mut ui_events);
        self.dispatch_ui_events(&ui_events, &arr_l, &dock_l, &peek_ls, &mut actions);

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
            if self.vm.color_picker_open {
                if let Some(l) = &insp_l {
                    let pop = Rect::new(l.swatch_rect.right() + 8.0, l.swatch_rect.y, 232.0, 174.0);
                    let cur = self.vm.track_color(self.vm.selected_track_id, theme);
                    let _ = draw_color_picker_popover(
                        &mut ctx,
                        pop,
                        cur,
                        self.vm.color_apply_to_track,
                        None,
                        false,
                    );
                }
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

    fn sync_overlays(&mut self, peeks: &[PeekLayout]) {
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
                entry = entry.dismiss(purloom_ui_core::Dismiss::PINNED);
            }
            self.overlays.open(entry);
        }
    }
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
