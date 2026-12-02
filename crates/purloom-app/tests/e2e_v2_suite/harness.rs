#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Once};
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::studio::Services;
use purloom_app::{QueuedV2Dialogs, V2FrameStep, V2HeadlessApp};
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_features::{
    arranger, comping, device_dock, footer, inspector, peek, piano_roll, sidebar, topbar,
    V2Action, V2Workbench, ViewMode,
};
use purloom_gfx::{Color, Command as GfxCommand, FrameScene, Point, Rect};
use purloom_ui_core::layout::sty::{self, StyleExt};
use purloom_ui_core::{
    place_popover, type_scale, CursorIcon, HitRegion, HitStack, InputEvent, InputState, Key,
    LayoutTree, Modifiers, PointerButton, Sense, Side, TextAlign, TextEngine, ThemeCraft,
    WidgetId, Workspace, ZLayer,
};
use purloom_widgets::PaintCtx;

pub const DEFAULT_W: u32 = 1440;
pub const DEFAULT_H: u32 = 900;
pub const DEFAULT_SCALE: f32 = 1.0;
pub const DEFAULT_DT: f32 = 1.0 / 60.0;

pub fn ensure_silent_audio_env() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        std::env::set_var("PURLOOM_AUDIO", "null");
    });
}

pub fn null_services() -> Services {
    ensure_silent_audio_env();
    Services::null(Arc::new(|| {}))
}

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "purloom-e2e-v2-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { path: dir }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn child(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ShellRegions {
    pub topbar: Rect,
    pub left: Option<Rect>,
    pub center: Rect,
    pub bottom: Option<Rect>,
    pub right: Option<Rect>,
    pub footer: Rect,
    pub split_left: Option<Rect>,
    pub split_right: Option<Rect>,
    pub split_bottom: Option<Rect>,
}

pub fn compute_shell_regions(win: Rect, ws: &Workspace) -> ShellRegions {
    let mut tree = LayoutTree::new();
    let topbar_n = tree.leaf(sty::basis(topbar::TOPBAR_H)).expect("topbar leaf");
    let footer_n = tree.leaf(sty::basis(footer::FOOTER_H)).expect("footer leaf");
    let left_n = ws.left_open.then(|| {
        tree.leaf(sty::basis(ws.left_width.min(win.width * 0.28)))
            .expect("left leaf")
    });
    let right_n = ws.right_open.then(|| {
        tree.leaf(sty::basis(ws.right_width.min(win.width * 0.28)))
            .expect("right leaf")
    });
    let center_top_n = tree.leaf(sty::grow()).expect("center leaf");
    let bottom_n = ws.bottom_open.then(|| {
        tree.leaf(sty::basis(ws.bottom_height.min(win.height * 0.56)))
            .expect("bottom leaf")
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

pub fn logical_win_size(width: u32, height: u32, scale: f32) -> (f32, f32) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let phys_w = (width.max(1) as f32 * s).round().max(1.0) as u32;
    let phys_h = (height.max(1) as f32 * s).round().max(1.0) as u32;
    ((phys_w as f32 / s).max(320.0), (phys_h as f32 / s).max(240.0))
}

pub fn probe_hit_stack(wb: &V2Workbench, width: u32, height: u32) -> HitStack {
    probe_hit_stack_scaled(wb, width, height, 1.0)
}

pub fn probe_hit_stack_scaled(wb: &V2Workbench, width: u32, height: u32, scale: f32) -> HitStack {
    let (lw, lh) = logical_win_size(width, height, scale);
    let win = Rect::new(0.0, 0.0, lw, lh);
    let r = compute_shell_regions(win, &wb.workspace);
    let top_l = topbar::layout_topbar(r.topbar);
    let foot_l = footer::layout_footer(r.footer, wb.vm.view_mode == ViewMode::Comp);
    let insp_l = r.left.map(|lr| inspector::layout_inspector(lr, &wb.vm));
    let side_l = r.right.map(|rr| sidebar::layout_sidebar(rr, &wb.vm));
    let dock_l = r
        .bottom
        .map(|br| device_dock::layout_dock(br, &wb.vm, &wb.workspace));
    let arr_l = matches!(wb.vm.view_mode, ViewMode::Arrange | ViewMode::Mix)
        .then(|| arranger::layout_arranger(r.center, &wb.vm));
    let pr_l = (wb.vm.view_mode == ViewMode::Edit)
        .then(|| piano_roll::layout_piano_roll(r.center, &wb.vm));
    let comp_l = (wb.vm.view_mode == ViewMode::Comp)
        .then(|| comping::layout_comping(r.center, &wb.vm));
    let peek_ls: Vec<peek::PeekLayout> = wb
        .workspace
        .peeks
        .iter()
        .map(|p| peek::layout_peek(p, win, &wb.vm))
        .collect();

    let mut hits = HitStack::new();
    hits.begin_frame();
    topbar::register_topbar_hits(&top_l, &mut hits);
    if let Some(l) = &insp_l {
        inspector::register_inspector_hits(l, &mut hits);
    }
    if let Some(l) = &arr_l {
        arranger::register_arranger_hits(l, &mut hits);
    }
    if let Some(l) = &pr_l {
        piano_roll::register_piano_roll_hits(l, &mut hits);
    }
    if let Some(l) = &comp_l {
        comping::register_comping_hits(l, &mut hits);
    }
    if let Some(l) = &dock_l {
        device_dock::register_dock_hits(l, &mut hits);
    }
    if let Some(l) = &side_l {
        sidebar::register_sidebar_hits(l, &wb.workspace, &mut hits);
    }
    footer::register_footer_hits(&foot_l, &mut hits);
    if let Some(sr) = r.split_left {
        hits.add(
            HitRegion::new(WidgetId::named("shell.split.left"), sr, Sense::DRAG | Sense::HOVER)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeEw),
        );
    }
    if let Some(sr) = r.split_right {
        hits.add(
            HitRegion::new(WidgetId::named("shell.split.right"), sr, Sense::DRAG | Sense::HOVER)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeEw),
        );
    }
    if let Some(sr) = r.split_bottom {
        hits.add(
            HitRegion::new(WidgetId::named("shell.split.bottom"), sr, Sense::DRAG | Sense::HOVER)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeNs),
        );
    }
    for pl in &peek_ls {
        peek::register_peek_hits(pl, &mut hits);
    }
    if wb.vm.color_picker_open {
        if let Some(il) = &insp_l {
            let (rect, swatches, apply_to_track, default_btn) =
                compute_color_picker_rects(il.swatch_rect, win);
            hits.add(
                HitRegion::new(WidgetId::named("shell.popover.bg"), rect, Sense::CLICK)
                    .layer(ZLayer::Popover),
            );
            let sw_base = WidgetId::named("shell.color.swatch");
            for (idx, &sr) in swatches.iter().enumerate() {
                hits.add(
                    HitRegion::new(sw_base.child(idx as u64), sr, Sense::CLICK)
                        .layer(ZLayer::Popover),
                );
            }
            hits.add(
                HitRegion::new(
                    WidgetId::named("shell.color.apply_track"),
                    apply_to_track,
                    Sense::CLICK,
                )
                .layer(ZLayer::Popover),
            );
            hits.add(
                HitRegion::new(
                    WidgetId::named("shell.color.default"),
                    default_btn,
                    Sense::CLICK,
                )
                .layer(ZLayer::Popover),
            );
        }
    }
    hits
}

pub fn compute_color_picker_rects(anchor: Rect, win: Rect) -> (Rect, [Rect; 16], Rect, Rect) {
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
    (rect, swatches, apply_to_track, default_btn)
}

pub fn popover_item_center(
    anchor: Rect,
    width: f32,
    item_count: usize,
    side: Side,
    idx: usize,
    win: Rect,
) -> Point {
    let row_h = 26.0;
    let pad = 6.0;
    let h = pad * 2.0 + item_count as f32 * row_h;
    let placed = place_popover(anchor, (width, h), win, side, 6.0, 8.0);
    let ir = Rect::new(
        placed.rect.x + pad,
        placed.rect.y + pad + idx as f32 * row_h,
        placed.rect.width - pad * 2.0,
        row_h,
    );
    ir.center()
}

pub struct SilentE2eApp {
    app: V2HeadlessApp,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    time_s: f64,
    _owned_dir: Option<TempDir>,
}

impl SilentE2eApp {
    pub fn new() -> Self {
        ensure_silent_audio_env();
        let app = V2HeadlessApp::new_starter(null_services()).expect("new_starter");
        let mut s = Self {
            app,
            width: DEFAULT_W,
            height: DEFAULT_H,
            scale: DEFAULT_SCALE,
            time_s: 0.0,
            _owned_dir: None,
        };
        s.app.controller_mut().studio_mut().wait_waveforms();
        s.tick();
        s
    }

    pub fn new_with_dialogs(dialogs: QueuedV2Dialogs) -> Self {
        ensure_silent_audio_env();
        let app = V2HeadlessApp::new_starter(null_services())
            .expect("new_starter")
            .with_queued_dialogs(dialogs);
        let mut s = Self {
            app,
            width: DEFAULT_W,
            height: DEFAULT_H,
            scale: DEFAULT_SCALE,
            time_s: 0.0,
            _owned_dir: None,
        };
        s.app.controller_mut().studio_mut().wait_waveforms();
        s.tick();
        s
    }

    pub fn new_in(dir: PathBuf, dialogs: Option<QueuedV2Dialogs>) -> Self {
        ensure_silent_audio_env();
        let mut app = V2HeadlessApp::new_starter_in(dir, null_services()).expect("new_starter_in");
        if let Some(d) = dialogs {
            app = app.with_queued_dialogs(d);
        }
        let mut s = Self {
            app,
            width: DEFAULT_W,
            height: DEFAULT_H,
            scale: DEFAULT_SCALE,
            time_s: 0.0,
            _owned_dir: None,
        };
        s.app.controller_mut().studio_mut().wait_waveforms();
        s.tick();
        s
    }

    pub fn open_folder(dir: &Path) -> Result<Self, String> {
        ensure_silent_audio_env();
        let app = V2HeadlessApp::open_folder(dir, null_services())?;
        let mut s = Self {
            app,
            width: DEFAULT_W,
            height: DEFAULT_H,
            scale: DEFAULT_SCALE,
            time_s: 0.0,
            _owned_dir: None,
        };
        s.app.controller_mut().studio_mut().wait_waveforms();
        s.tick();
        Ok(s)
    }

    pub fn set_viewport(&mut self, width: u32, height: u32, scale: f32) {
        self.width = width;
        self.height = height;
        self.scale = scale;
        self.tick();
    }

    pub fn tick(&mut self) -> V2FrameStep {
        self.tick_events(&[])
    }

    pub fn tick_dt(&mut self, dt: f32) -> V2FrameStep {
        self.time_s += f64::from(dt.max(0.0));
        self.app
            .tick(self.width, self.height, self.scale, dt, &[], self.time_s)
    }

    pub fn tick_events(&mut self, events: &[InputEvent]) -> V2FrameStep {
        self.time_s += f64::from(DEFAULT_DT);
        self.app.tick(
            self.width,
            self.height,
            self.scale,
            DEFAULT_DT,
            events,
            self.time_s,
        )
    }

    pub fn tick_physical(&mut self, pw: u32, ph: u32, scale: f32, dt: f32) -> V2FrameStep {
        self.time_s += f64::from(dt.max(0.0));
        self.app
            .controller_mut()
            .step(pw, ph, scale, dt, &[], self.time_s)
    }

    pub fn win_rect(&self) -> Rect {
        let (lw, lh) = logical_win_size(self.width, self.height, self.scale);
        Rect::new(0.0, 0.0, lw, lh)
    }

    pub fn shell_regions(&self) -> ShellRegions {
        compute_shell_regions(self.win_rect(), &self.app.workbench().workspace)
    }

    pub fn hit_stack(&self) -> HitStack {
        let live = self.app.workbench().hit_stack();
        if !live.regions().is_empty() {
            live.clone()
        } else {
            probe_hit_stack_scaled(self.app.workbench(), self.width, self.height, self.scale)
        }
    }

    pub fn hit_rect(&self, id: WidgetId) -> Option<Rect> {
        self.hit_stack().get(id).map(|r| r.rect)
    }

    pub fn require_hit(&self, id: WidgetId) -> Rect {
        self.hit_rect(id)
            .unwrap_or_else(|| panic!("expected HitRegion for {id:?}"))
    }

    pub fn click_point(&mut self, pos: Point) -> V2FrameStep {
        self.click_point_mods(pos, Modifiers::default())
    }

    pub fn click_point_mods(&mut self, pos: Point, mods: Modifiers) -> V2FrameStep {
        let t0 = self.time_s + 0.01;
        let evs = [
            InputEvent::PointerMove { pos, time: t0 },
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods,
                time: t0 + 0.01,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: t0 + 0.03,
            },
        ];
        self.time_s = t0 + 0.04;
        self.app
            .tick(self.width, self.height, self.scale, DEFAULT_DT, &evs, self.time_s)
    }

    pub fn dblclick_point(&mut self, pos: Point) -> V2FrameStep {
        let t0 = self.time_s + 0.01;
        let evs = [
            InputEvent::PointerMove { pos, time: t0 },
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: t0 + 0.01,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: t0 + 0.03,
            },
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: t0 + 0.08,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: t0 + 0.10,
            },
        ];
        self.time_s = t0 + 0.11;
        self.app
            .tick(self.width, self.height, self.scale, DEFAULT_DT, &evs, self.time_s)
    }

    pub fn click_widget(&mut self, id: WidgetId) -> V2FrameStep {
        let pt = self.require_hit(id).center();
        self.click_point(pt)
    }

    pub fn click_widget_mods(&mut self, id: WidgetId, mods: Modifiers) -> V2FrameStep {
        let pt = self.require_hit(id).center();
        self.click_point_mods(pt, mods)
    }

    pub fn dblclick_widget(&mut self, id: WidgetId) -> V2FrameStep {
        let pt = self.require_hit(id).center();
        self.dblclick_point(pt)
    }

    pub fn hover_point(&mut self, pos: Point) -> V2FrameStep {
        let t0 = self.time_s + 0.01;
        let evs = [InputEvent::PointerMove { pos, time: t0 }];
        self.time_s = t0 + 0.02;
        self.app
            .tick(self.width, self.height, self.scale, DEFAULT_DT, &evs, self.time_s)
    }

    pub fn hover_widget(&mut self, id: WidgetId) -> V2FrameStep {
        let pt = self.require_hit(id).center();
        self.hover_point(pt)
    }

    pub fn drag_from_to(&mut self, from: Point, to: Point, mods: Modifiers) -> V2FrameStep {
        let mid = Point::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
        let t0 = self.time_s + 0.01;
        let evs = [
            InputEvent::PointerMove { pos: from, time: t0 },
            InputEvent::PointerDown {
                pos: from,
                button: PointerButton::Primary,
                mods,
                time: t0 + 0.01,
            },
            InputEvent::PointerMove {
                pos: mid,
                time: t0 + 0.03,
            },
            InputEvent::PointerMove {
                pos: to,
                time: t0 + 0.05,
            },
            InputEvent::PointerUp {
                pos: to,
                button: PointerButton::Primary,
                time: t0 + 0.07,
            },
        ];
        self.time_s = t0 + 0.08;
        self.app
            .tick(self.width, self.height, self.scale, DEFAULT_DT, &evs, self.time_s)
    }

    pub fn drag_widget(&mut self, id: WidgetId, dx: f32, dy: f32) -> V2FrameStep {
        let from = self.require_hit(id).center();
        let to = Point::new(from.x + dx, from.y + dy);
        self.drag_from_to(from, to, Modifiers::default())
    }

    pub fn wheel_at(&mut self, pos: Point, dx: f32, dy: f32) -> V2FrameStep {
        let evs = [InputEvent::Wheel {
            pos,
            delta: Point::new(dx, dy),
            mods: Modifiers::default(),
        }];
        self.tick_events(&evs)
    }

    pub fn press_key(&mut self, key: Key, mods: Modifiers) -> V2FrameStep {
        self.tick_events(&[InputEvent::Key { key, mods }])
    }

    pub fn type_text(&mut self, text: &str) -> V2FrameStep {
        let evs: Vec<InputEvent> = text
            .chars()
            .map(|c| InputEvent::Key {
                key: Key::Char(c),
                mods: Modifiers::default(),
            })
            .collect();
        self.tick_events(&evs)
    }

    pub fn dispatch(&mut self, actions: &[V2Action]) {
        self.app.dispatch_actions(actions);
        self.tick();
    }

    pub fn pump_until(
        &mut self,
        timeout: Duration,
        mut pred: impl FnMut(&mut Self) -> bool,
    ) -> bool {
        let start = Instant::now();
        let deadline = start + timeout;
        while Instant::now() < deadline {
            self.app.poll_and_sync(start.elapsed().as_secs_f64());
            if pred(self) {
                return true;
            }
            thread::sleep(Duration::from_millis(15));
        }
        false
    }

    pub fn app(&self) -> &V2HeadlessApp {
        &self.app
    }

    pub fn app_mut(&mut self) -> &mut V2HeadlessApp {
        &mut self.app
    }

    pub fn studio(&self) -> &purloom_app::studio::Studio {
        self.app.studio()
    }

    pub fn studio_mut(&mut self) -> &mut purloom_app::studio::Studio {
        self.app.studio_mut()
    }

    pub fn vm(&self) -> &purloom_features::StudioViewModel {
        self.app.vm()
    }

    pub fn workbench(&self) -> &V2Workbench {
        self.app.workbench()
    }

    pub fn workbench_mut(&mut self) -> &mut V2Workbench {
        self.app.workbench_mut()
    }
}

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

pub fn dist_exe_path() -> Option<PathBuf> {
    let root = repo_root();
    let parent_dist = root
        .parent()
        .map(|p| p.join("dist").join("purloom-studio-win64").join("purloom.exe"));
    parent_dist.filter(|p| p.is_file())
}

pub fn purloom_exe() -> PathBuf {
    if let Ok(explicit) = std::env::var("PURLOOM_E2E_EXE") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return p;
        }
    }
    let root = repo_root();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(cargo_bin) = option_env!("CARGO_BIN_EXE_purloom") {
        candidates.push(PathBuf::from(cargo_bin));
    }
    candidates.push(root.join("target/release/purloom.exe"));
    candidates.push(root.join("target/debug/purloom.exe"));
    if let Some(dist) = dist_exe_path() {
        candidates.push(dist);
    }
    candidates
        .into_iter()
        .filter(|p| p.is_file())
        .max_by_key(|p| {
            fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
        })
        .unwrap_or_else(|| {
            panic!("could not locate purloom.exe (checked PURLOOM_E2E_EXE, CARGO_BIN_EXE_purloom, target/*, dist/)")
        })
}

pub fn run_purloom_cli(exe: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = ProcessCommand::new(exe);
    cmd.args(args);
    cmd.env("PURLOOM_AUDIO", "null");
    for &(k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", exe.display()))
}

#[derive(Clone, Debug)]
pub struct CsvFrameRow {
    pub frame: u64,
    pub backend: String,
    pub compose_us: u64,
    pub encode_us: u64,
    pub submit_us: u64,
    pub gpu_total_us: u64,
    pub wall_us: u64,
    pub draw_calls: u64,
    pub sdf_instances: u64,
    pub atlas_instances: u64,
    pub path_vertices: u64,
    pub blur_passes: u64,
    pub atlas_uploads: u64,
    pub static_hit: u64,
}

pub fn parse_frame_csv(path: &Path) -> (String, Vec<CsvFrameRow>) {
    let raw = fs::read_to_string(path).expect("read PURLOOM_FRAME_CSV");
    let mut lines = raw.lines().filter(|l| !l.trim().is_empty());
    let header = lines.next().expect("CSV header").trim().to_owned();
    let mut rows = Vec::new();
    for line in lines {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() != 14 {
            continue;
        }
        rows.push(CsvFrameRow {
            frame: cols[0].parse().unwrap_or(0),
            backend: cols[1].to_owned(),
            compose_us: cols[2].parse().unwrap_or(0),
            encode_us: cols[3].parse().unwrap_or(0),
            submit_us: cols[4].parse().unwrap_or(0),
            gpu_total_us: cols[5].parse().unwrap_or(0),
            wall_us: cols[6].parse().unwrap_or(0),
            draw_calls: cols[7].parse().unwrap_or(0),
            sdf_instances: cols[8].parse().unwrap_or(0),
            atlas_instances: cols[9].parse().unwrap_or(0),
            path_vertices: cols[10].parse().unwrap_or(0),
            blur_passes: cols[11].parse().unwrap_or(0),
            atlas_uploads: cols[12].parse().unwrap_or(0),
            static_hit: cols[13].parse().unwrap_or(0),
        });
    }
    (header, rows)
}

pub fn read_png_dimensions(path: &Path) -> Option<(u32, u32)> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 33 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if ihdr_len != 13 {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w == 0 || h == 0 {
        return None;
    }
    let mut pos = 8usize;
    let mut saw_ihdr = false;
    let mut saw_idat = false;
    let mut saw_iend = false;
    while pos + 12 <= bytes.len() {
        let len =
            u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let next = pos.checked_add(12)?.checked_add(len)?;
        if next > bytes.len() {
            return None;
        }
        if kind == b"IHDR" {
            saw_ihdr = true;
        } else if kind == b"IDAT" && len > 0 {
            saw_idat = true;
        } else if kind == b"IEND" {
            saw_iend = true;
            break;
        }
        pos = next;
    }
    (saw_ihdr && saw_idat && saw_iend).then_some((w, h))
}

pub fn write_test_wav(path: &Path, freq_hz: f32, amp: f32, secs: f32) {
    let rate = 48_000_u32;
    let frames = (rate as f32 * secs).round().max(128.0) as usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let s = (t * freq_hz * std::f32::consts::TAU).sin() * amp;
        samples.push(s);
        samples.push(s);
    }
    let bytes = encode_wav(&samples, 2, rate, OutputFormat::Pcm16, Dither::None).unwrap();
    fs::write(path, bytes).unwrap();
}

pub fn count_blur_layers(frame: &FrameScene) -> usize {
    frame
        .base
        .commands()
        .iter()
        .filter(|c| matches!(c, GfxCommand::PushLayer { backdrop: Some(_), .. }))
        .count()
}

pub fn backdrop_variant_and_time(frame: &FrameScene) -> Option<(u32, f32)> {
    frame.base.commands().iter().find_map(|c| match c {
        GfxCommand::BackdropShader {
            variant, time_sec, ..
        } => Some((*variant, *time_sec)),
        _ => None,
    })
}

pub fn cjk_text_engine() -> TextEngine {
    TextEngine::new()
}

pub fn body_commands_signature(frame: &FrameScene, body: Rect, scale: f32) -> Vec<String> {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    frame
        .base
        .commands()
        .iter()
        .filter_map(|cmd| {
            let inside = match cmd {
                GfxCommand::Rect { rect, .. }
                | GfxCommand::RoundedRect { rect, .. }
                | GfxCommand::Outline { rect, .. }
                | GfxCommand::Gradient { rect, .. }
                | GfxCommand::Shadow { rect, .. }
                | GfxCommand::LinearGradient { rect, .. }
                | GfxCommand::Tile { rect, .. } => {
                    rect.x >= body.x - 0.5
                        && rect.right() <= body.right() + 0.5
                        && rect.y >= body.y
                        && rect.bottom() <= body.bottom() + 0.5
                }
                GfxCommand::Line { from, to, .. } => {
                    body.contains(*from) && body.contains(*to)
                }
                GfxCommand::Circle { center, .. } | GfxCommand::Arc { center, .. } => {
                    body.contains(*center)
                }
                GfxCommand::Mask { x, y, mask, .. } => {
                    let mr = Rect::new(
                        *x as f32 / s,
                        *y as f32 / s,
                        mask.width() as f32 / s,
                        mask.height() as f32 / s,
                    );
                    mr.x >= body.x - 0.5
                        && mr.right() <= body.right() + 0.5
                        && mr.y >= body.y
                        && mr.bottom() <= body.bottom() + 0.5
                }
                _ => false,
            };
            inside.then(|| match cmd {
                GfxCommand::Mask { x, y, mask, color } => {
                    format!("Mask({x},{y},{}x{},{color:?})", mask.width(), mask.height())
                }
                other => format!("{other:?}"),
            })
        })
        .collect()
}

pub fn assert_bpm_sublabel_no_trailing_space(app: &mut SilentE2eApp) {
    app.workbench_mut().vm.key_signature.clear();
    let step = app.tick();
    let r = app.shell_regions();
    let mut top_l = topbar::layout_topbar(r.topbar);
    assert!(top_l.bpm_field.width >= 100.0);
    assert!(app.vm().key_signature.is_empty());

    let mut te = TextEngine::bundled_only();
    te.set_scale(app.scale);
    let w_clean = te.measure("4/4", &type_scale::CAPTION_10).0;
    let w_space = te.measure("4/4 ", &type_scale::CAPTION_10).0;
    assert!(w_space > w_clean, "expected '4/4 ' ({w_space}) > '4/4' ({w_clean})");

    // Set bpm_field width strictly between "4/4" and "4/4 " inner width (+14px padding in draw_scrub_field)
    // so any trailing space triggers shape_truncated ("4/...") while exact "4/4" renders untruncated.
    top_l.bpm_field.width = 14.0 + (w_clean + w_space) * 0.5;
    let theme = app.workbench().workspace.theme;
    let craft = ThemeCraft::for_theme(theme);
    let input = InputState::default();
    let mut cmds = Vec::new();
    {
        let mut ctx = PaintCtx::new(theme, &craft, &mut te, &mut cmds);
        topbar::paint_topbar(
            &mut ctx,
            r.topbar,
            &top_l,
            app.vm(),
            &app.workbench().workspace,
            &input,
        );
    }

    let inner = top_l.bpm_field.inflate_xy(-7.0, -2.0);
    let top_h = (inner.height * 0.58).max(12.0);
    let bot = Rect::new(
        inner.x,
        inner.y + top_h,
        inner.width,
        (inner.height - top_h).max(10.0),
    );
    let extract_sub_masks = |list: &[GfxCommand], s: f32| -> Vec<(i32, i32, u32, u32)> {
        list.iter()
            .filter_map(|c| match c {
                GfxCommand::Mask { x, y, mask, .. } => {
                    let lx = *x as f32 / s;
                    let ly = *y as f32 / s;
                    (lx >= top_l.bpm_field.x - 1.0
                        && lx <= top_l.bpm_field.right() + 1.0
                        && ly >= bot.y - 2.0
                        && ly <= top_l.bpm_field.bottom() + 1.0)
                        .then_some((*x, *y, mask.width(), mask.height()))
                }
                _ => None,
            })
            .collect()
    };
    let rendered = extract_sub_masks(&cmds, app.scale);

    let mut ref_start_cmds = Vec::new();
    te.draw_label(
        "4/4",
        &type_scale::CAPTION_10,
        bot,
        TextAlign::Start,
        Color::rgb(255, 255, 255),
        &mut ref_start_cmds,
    );
    let expected_start = extract_sub_masks(&ref_start_cmds, app.scale);

    let mut ref_center_cmds = Vec::new();
    te.draw_label(
        "4/4",
        &type_scale::CAPTION_10,
        bot,
        TextAlign::Center,
        Color::rgb(255, 255, 255),
        &mut ref_center_cmds,
    );
    let expected_center = extract_sub_masks(&ref_center_cmds, app.scale);

    assert!(
        !rendered.is_empty() && (rendered == expected_start || rendered == expected_center),
        "topbar bpm_sub rendered truncated/trailing-space masks {rendered:?} instead of clean '4/4' ({expected_start:?}); live scene masks={}",
        extract_sub_masks(step.frame.frame.base.commands(), app.scale).len()
    );
}
