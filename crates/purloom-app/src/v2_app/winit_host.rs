use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purloom_features::V2Action;
use purloom_gfx::{
    hash_scene, rasterize, FrameScene, GpuContext, GpuFrameTimings, GpuRenderer, GpuSurface, Point,
    WgpuPowerPreference, WgpuPresentMode,
};
use purloom_ui_core::{CursorIcon, InputEvent, Key, Modifiers, PointerButton};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::window::{CursorIcon as WinitCursor, Window, WindowId};

use crate::legacy_domain::{blit_image_full, xrgb};
use crate::lifecycle::NativeV2Dialogs;
use crate::studio::{Services, Studio};
use crate::window::WindowArgs;

use super::actions_settings::{PluginFolderReply, PluginFolderTicket};
use super::{create_session_dir, V2Controller};

const WINDOW_WIDTH: u32 = 1_440;
const WINDOW_HEIGHT: u32 = 900;
const MIN_WIDTH: u32 = 960;
const MIN_HEIGHT: u32 = 600;

#[derive(Clone, Copy, Debug)]
enum V2UserEvent {
    Wake,
}

fn frame_static_signature(frame: &FrameScene, theme_epoch: u64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |acc: &mut u64, v: u64| {
        *acc ^= v;
        *acc = acc.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(&mut h, theme_epoch);
    mix(&mut h, hash_scene(&frame.base));
    mix(&mut h, frame.layers.len() as u64);
    for layer in &frame.layers {
        mix(&mut h, layer.id.raw());
        mix(&mut h, layer.content_hash);
        mix(&mut h, u64::from(layer.bounds.x.to_bits()));
        mix(&mut h, u64::from(layer.bounds.y.to_bits()));
        mix(&mut h, u64::from(layer.bounds.width.to_bits()));
        mix(&mut h, u64::from(layer.bounds.height.to_bits()));
    }
    mix(&mut h, frame.overlay_occluders.len() as u64);
    for rect in &frame.overlay_occluders {
        for coord in [rect.x, rect.y, rect.width, rect.height] {
            mix(&mut h, u64::from(coord.to_bits()));
        }
    }
    h
}

pub fn select_v2_services(wake: Arc<dyn Fn() + Send + Sync>) -> Services {
    match std::env::var("PURLOOM_AUDIO") {
        Ok(val)
            if val.trim().eq_ignore_ascii_case("null")
                || val.trim().eq_ignore_ascii_case("silent") =>
        {
            Services::null(wake)
        }
        Ok(val)
            if val.trim().eq_ignore_ascii_case("headless")
                || val.trim().eq_ignore_ascii_case("none") =>
        {
            Services::headless()
        }
        _ => Services::real(wake),
    }
}

enum V2Target {
    Gpu {
        surface: GpuSurface,
        renderer: GpuRenderer,
        last_static_sig: Option<u64>,
        last_size: (u32, u32),
        last_scale_bits: u32,
    },
    Software {
        _context: softbuffer::Context<Arc<Window>>,
        surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
        buf_size: (u32, u32),
    },
}

enum DialogResponse {
    Action(V2Action),
    PluginFolder(PluginFolderReply),
    Cancelled,
    Failed(String),
}

impl DialogResponse {
    fn dispatch(self, controller: &mut V2Controller) {
        match self {
            Self::Action(act) => controller.dispatch_actions(&[act]),
            Self::PluginFolder(reply) => controller.finish_plugin_folder(reply),
            Self::Failed(message) => controller.record_error(message),
            Self::Cancelled => {}
        }
    }

    fn picked_path(
        result: Result<Option<PathBuf>, String>,
        action: impl FnOnce(PathBuf) -> V2Action,
    ) -> Self {
        match result {
            Ok(Some(path)) => Self::Action(action(path)),
            Ok(None) => Self::Cancelled,
            Err(err) => Self::Failed(err),
        }
    }
}

struct V2App {
    controller: V2Controller,
    window: Option<Arc<Window>>,
    window_project_title: String,
    ime_enabled: bool,
    target: Option<V2Target>,
    gpu_ctx: Option<Arc<GpuContext>>,
    events: Vec<InputEvent>,
    mods: Modifiers,
    pointer_logical: Point,
    cursor: CursorIcon,
    started: Instant,
    last_frame: Instant,
    frames_left: u32,
    exit_when_done: bool,
    drawn: u32,
    dirty: bool,
    error: Option<String>,
    wake: Arc<dyn Fn() + Send + Sync>,
    dialog_tx: Sender<DialogResponse>,
    dialog_rx: Receiver<DialogResponse>,
    dialog_in_flight: Option<(crate::lifecycle::Generation, Option<super::PendingProject>)>,
    close_after_frame: bool,
    next_wake_at: Option<f64>,
}

impl V2App {
    fn new(
        studio: Studio,
        owned_starter_dir: Option<PathBuf>,
        args: &WindowArgs,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let controller =
            V2Controller::new(studio, owned_starter_dir, false, Box::new(NativeV2Dialogs));
        let (dialog_tx, dialog_rx) = mpsc::channel();
        let now = Instant::now();
        Self {
            window_project_title: controller.vm().project_title.clone(),
            ime_enabled: false,
            controller,
            window: None,
            target: None,
            gpu_ctx: None,
            events: Vec::new(),
            mods: Modifiers::default(),
            pointer_logical: Point::new(0.0, 0.0),
            cursor: CursorIcon::Default,
            started: now,
            last_frame: now,
            frames_left: args.frames.unwrap_or(0),
            exit_when_done: args.exit,
            drawn: 0,
            dirty: true,
            error: None,
            wake,
            dialog_tx,
            dialog_rx,
            dialog_in_flight: None,
            close_after_frame: false,
            next_wake_at: None,
        }
    }

    fn drain_dialog_responses(&mut self) {
        while let Ok(resp) = self.dialog_rx.try_recv() {
            let Some((generation, pending)) = self.dialog_in_flight.take() else {
                continue;
            };
            self.events.clear();
            self.dirty = true;
            if self.controller.studio().generation() != generation
                || self.controller.pending_project != pending
            {
                continue;
            }
            resp.dispatch(&mut self.controller);
        }
    }

    fn spawn_dialog_for_action(&mut self, action: &V2Action) -> bool {
        enum DialogKind {
            NewProject,
            OpenProject,
            SaveAs,
            ImportAudio,
            ImportMidi,
            ImportDawproject,
            ExportWav,
            ExportMidi,
            ExportDawproject,
            ImportTheme,
            BackdropImage,
            PluginFolder(PluginFolderTicket),
        }
        let kind = match action {
            V2Action::NewProject { folder: None } => DialogKind::NewProject,
            V2Action::OpenProject { folder: None } => DialogKind::OpenProject,
            V2Action::SaveAs { folder: None } => DialogKind::SaveAs,
            V2Action::Save if self.controller.needs_project_destination() => DialogKind::SaveAs,
            V2Action::ImportAudio { files } if files.is_empty() => DialogKind::ImportAudio,
            V2Action::ImportMidi { path: None } => DialogKind::ImportMidi,
            V2Action::ImportDawproject { path: None } => DialogKind::ImportDawproject,
            V2Action::Export | V2Action::ExportWav { path: None } => DialogKind::ExportWav,
            V2Action::ExportMidi { path: None } => DialogKind::ExportMidi,
            V2Action::ExportDawproject { path: None } => DialogKind::ExportDawproject,
            V2Action::AddPluginSearchPath => {
                if self.dialog_in_flight.is_some() {
                    return true;
                }
                let Some(ticket) = self.controller.begin_plugin_folder() else {
                    return true;
                };
                DialogKind::PluginFolder(ticket)
            }
            V2Action::ImportCustomTheme { path: None } => DialogKind::ImportTheme,
            V2Action::SetCustomBackdropImage { path: None } => DialogKind::BackdropImage,
            _ => return false,
        };
        if self.dialog_in_flight.is_some() {
            return true;
        }
        if matches!(kind, DialogKind::ExportWav)
            && self.controller.first_disconnected_insert().is_some()
        {
            return false;
        }
        if !matches!(
            kind,
            DialogKind::ImportTheme | DialogKind::BackdropImage | DialogKind::PluginFolder(_)
        ) && !self.controller.prepare_recording_for_project_io()
        {
            self.dirty = true;
            return true;
        }
        if matches!(kind, DialogKind::ImportDawproject) && !self.controller.allow_archive_import() {
            return true;
        }
        self.dialog_in_flight = Some((
            self.controller.studio().generation(),
            self.controller.pending_project.clone(),
        ));
        let tx = self.dialog_tx.clone();
        let wake = Arc::clone(&self.wake);
        let spawned = std::thread::Builder::new()
            .name("purloom-v2-dialog".to_owned())
            .spawn(move || {
                let resp = match kind {
                    DialogKind::NewProject => DialogResponse::picked_path(
                        NativeV2Dialogs::new_project_folder(),
                        |folder| V2Action::NewProject {
                            folder: Some(folder),
                        },
                    ),
                    DialogKind::OpenProject => DialogResponse::picked_path(
                        NativeV2Dialogs::open_project_folder(),
                        |folder| V2Action::OpenProject {
                            folder: Some(folder),
                        },
                    ),
                    DialogKind::SaveAs => {
                        DialogResponse::picked_path(NativeV2Dialogs::save_as_folder(), |folder| {
                            V2Action::SaveAs {
                                folder: Some(folder),
                            }
                        })
                    }
                    DialogKind::ImportAudio => match NativeV2Dialogs::import_audio_files() {
                        Ok(files) if files.is_empty() => DialogResponse::Cancelled,
                        Ok(files) => DialogResponse::Action(V2Action::ImportAudio { files }),
                        Err(err) => DialogResponse::Failed(err),
                    },
                    DialogKind::ImportMidi => {
                        DialogResponse::picked_path(NativeV2Dialogs::import_midi_file(), |p| {
                            V2Action::ImportMidi { path: Some(p) }
                        })
                    }
                    DialogKind::ImportDawproject => DialogResponse::picked_path(
                        NativeV2Dialogs::import_dawproject_file(),
                        |p| V2Action::ImportDawproject { path: Some(p) },
                    ),
                    DialogKind::ExportWav => {
                        DialogResponse::picked_path(NativeV2Dialogs::export_wav_path(), |p| {
                            V2Action::ExportWav { path: Some(p) }
                        })
                    }
                    DialogKind::ExportMidi => {
                        DialogResponse::picked_path(NativeV2Dialogs::export_midi_path(), |p| {
                            V2Action::ExportMidi { path: Some(p) }
                        })
                    }
                    DialogKind::ExportDawproject => DialogResponse::picked_path(
                        NativeV2Dialogs::export_dawproject_path(),
                        |p| V2Action::ExportDawproject { path: Some(p) },
                    ),
                    DialogKind::PluginFolder(ticket) => DialogResponse::PluginFolder(
                        ticket.resolve(NativeV2Dialogs::plugin_folder()),
                    ),
                    DialogKind::ImportTheme => pick_open_file_dialog(
                        "导入主题 JSON",
                        "Theme JSON (*.json)|*.json|All Files (*.*)|*.*",
                    )
                    .map_or(DialogResponse::Cancelled, |p| {
                        DialogResponse::Action(V2Action::ImportCustomTheme { path: Some(p) })
                    }),
                    DialogKind::BackdropImage => pick_open_file_dialog(
                        "选择背景图像",
                        "Images (*.png;*.webp)|*.png;*.webp|All Files (*.*)|*.*",
                    )
                    .map_or(DialogResponse::Cancelled, |p| {
                        DialogResponse::Action(V2Action::SetCustomBackdropImage { path: Some(p) })
                    }),
                };
                let _ = tx.send(resp);
                wake();
            });
        if let Err(err) = spawned {
            self.dialog_in_flight = None;
            self.controller
                .record_error(format!("无法打开选择对话框：{err}"));
            self.dirty = true;
        }
        true
    }

    fn redraw(&mut self) {
        self.drain_dialog_responses();
        let Some(window) = self.window.clone() else {
            return;
        };
        let phys = window.inner_size();
        let (Some(pw), Some(ph)) = (NonZeroU32::new(phys.width), NonZeroU32::new(phys.height))
        else {
            return;
        };
        let scale = window.scale_factor().max(0.5) as f32;
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        let now_s = self.started.elapsed().as_secs_f64();

        let mut polled = self.controller.poll_and_sync(now_s);
        if self.dialog_in_flight.is_some() {
            self.events.clear();
        }
        let events = std::mem::take(&mut self.events);
        let compose_start = Instant::now();
        let mut out =
            self.controller
                .workbench_mut()
                .frame_physical(pw.get(), ph.get(), scale, dt, &events);

        let mut immediate_dispatched = false;
        if std::mem::take(&mut self.close_after_frame)
            && self.dialog_in_flight.is_none()
            && self.controller.pending_project.is_none()
            && !out.actions.contains(&V2Action::CloseWindow)
        {
            out.actions.push(V2Action::CloseWindow);
        }
        if !out.actions.is_empty() {
            let mut immediate = Vec::new();
            for act in &out.actions {
                if self.spawn_dialog_for_action(act) {
                    // A blocked action can post a notice instead of opening a picker.
                    immediate_dispatched = true;
                    break;
                }
                immediate.push(act.clone());
            }
            if !immediate.is_empty() {
                let prev_ghosts = out.frame.overlay.drag_ghosts.clone();
                let prev_wants_redraw = out.wants_redraw;
                self.controller.dispatch_actions(&immediate);
                polled = self.controller.poll_and_sync(now_s);
                let mut recomposed = self.controller.workbench_mut().frame_physical(
                    pw.get(),
                    ph.get(),
                    scale,
                    0.0,
                    &[],
                );
                if recomposed.frame.overlay.drag_ghosts.is_empty() && !prev_ghosts.is_empty() {
                    recomposed.frame.overlay.drag_ghosts = prev_ghosts;
                }
                recomposed.wants_redraw |= prev_wants_redraw;
                out = recomposed;
                immediate_dispatched = true;
            }
        }
        let compose_us = compose_start.elapsed().as_micros() as u64;
        self.next_wake_at = polled.wake_at;

        let editing = self.controller.workbench().text_input_active();
        if editing != self.ime_enabled {
            window.set_ime_allowed(editing);
            self.ime_enabled = editing;
        }
        let title = &self.controller.vm().project_title;
        if title != &self.window_project_title {
            window.set_title(&format!("Purloom Studio — {title}"));
            self.window_project_title.clone_from(title);
        }
        if self.controller.minimize_requested {
            self.controller.minimize_requested = false;
            window.set_minimized(true);
        }
        if let Some(max) = self.controller.maximize_toggled.take() {
            window.set_maximized(max);
        }

        if out.cursor != self.cursor {
            window.set_cursor(map_cursor(out.cursor));
            self.cursor = out.cursor;
        }

        let frame_start = Instant::now();
        let mut gpu_failed = false;
        match self.target.as_mut() {
            Some(V2Target::Gpu {
                surface,
                renderer,
                last_static_sig,
                last_size,
                last_scale_bits,
            }) => {
                let sig = frame_static_signature(&out.frame, out.theme_epoch);
                let cur_size = (out.frame.width(), out.frame.height());
                let cur_scale_bits = out.frame.scale().to_bits();
                let use_overlay_fast_path = *last_static_sig == Some(sig)
                    && *last_size == cur_size
                    && *last_scale_bits == cur_scale_bits;
                let render_result = if use_overlay_fast_path {
                    let overlay = out.frame.overlay.to_overlay_scene(out.playhead_color);
                    renderer.render_overlay_and_backdrop_to_surface(
                        surface,
                        &overlay,
                        out.frame.scale(),
                        out.frame.backdrop_time_sec,
                    )
                } else {
                    let res = renderer.render_to_surface(
                        surface,
                        &out.frame,
                        out.theme_epoch,
                        out.playhead_color,
                    );
                    if res.is_ok() {
                        *last_static_sig = Some(sig);
                        *last_size = cur_size;
                        *last_scale_bits = cur_scale_bits;
                    }
                    res
                };
                match render_result {
                    Ok(_) if surface.needs_redraw() => {
                        window.request_redraw();
                        return;
                    }
                    Ok(timings) => {
                        log_v2_gpu_csv(
                            self.drawn,
                            compose_us,
                            timings,
                            frame_start.elapsed().as_micros() as u64,
                        );
                    }
                    Err(e) => {
                        *last_static_sig = None;
                        eprintln!("purloom v2 gpu present failed ({e}); falling back to CPU");
                        gpu_failed = true;
                    }
                }
            }
            Some(V2Target::Software { .. }) | None => {}
        }
        if gpu_failed {
            if let Ok(context) = softbuffer::Context::new(window.clone()) {
                if let Ok(surface) = softbuffer::Surface::new(&context, window.clone()) {
                    self.target = Some(V2Target::Software {
                        _context: context,
                        surface,
                        buf_size: (0, 0),
                    });
                } else {
                    self.error = Some("failed to create software fallback surface".to_owned());
                    return;
                }
            } else {
                self.error = Some("failed to create software fallback context".to_owned());
                return;
            }
        }
        if let Some(V2Target::Software {
            surface, buf_size, ..
        }) = self.target.as_mut()
        {
            let flat = out.frame.flatten(out.playhead_color);
            match rasterize(&flat) {
                Ok(img) => {
                    if *buf_size != (pw.get(), ph.get()) {
                        let _ = surface.resize(pw, ph);
                        *buf_size = (pw.get(), ph.get());
                    }
                    if let Ok(mut buffer) = surface.buffer_mut() {
                        let bg = xrgb(flat.background());
                        blit_image_full(&img, &mut buffer, (pw.get(), ph.get()), bg);
                        let _ = buffer.present();
                    }
                }
                Err(e) => {
                    self.error = Some(e.to_string());
                    return;
                }
            }
        }

        self.drawn = self.drawn.saturating_add(1);
        self.frames_left = self.frames_left.saturating_sub(1);
        self.dirty = out.wants_redraw || polled.wants_frame || immediate_dispatched;
    }
}

impl ApplicationHandler<V2UserEvent> for V2App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(format!("Purloom Studio — {}", self.window_project_title))
            .with_inner_size(LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT))
            .with_min_inner_size(LogicalSize::new(MIN_WIDTH, MIN_HEIGHT));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.error = Some(e.to_string());
                event_loop.exit();
                return;
            }
        };

        let force_cpu = std::env::var("PURLOOM_CPU_RENDER")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let mut target = None;
        if !force_cpu {
            if self.gpu_ctx.is_none() {
                if let Ok(ctx) = GpuContext::new(WgpuPowerPreference::HighPerformance)
                    .or_else(|_| GpuContext::new(WgpuPowerPreference::LowPower))
                {
                    self.gpu_ctx = Some(Arc::new(ctx));
                }
            }
            if let Some(ctx) = self.gpu_ctx.clone() {
                let sz = window.inner_size();
                let mode = if std::env::var("PURLOOM_PRESENT_IMMEDIATE")
                    .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                {
                    WgpuPresentMode::Immediate
                } else {
                    WgpuPresentMode::Fifo
                };
                if let Ok(surface) = ctx.create_surface(window.clone(), sz.width, sz.height, mode) {
                    target = Some(V2Target::Gpu {
                        surface,
                        renderer: GpuRenderer::new(ctx),
                        last_static_sig: None,
                        last_size: (0, 0),
                        last_scale_bits: 0,
                    });
                }
            }
        }
        if target.is_none() {
            if let Ok(context) = softbuffer::Context::new(window.clone()) {
                if let Ok(surface) = softbuffer::Surface::new(&context, window.clone()) {
                    target = Some(V2Target::Software {
                        _context: context,
                        surface,
                        buf_size: (0, 0),
                    });
                }
            }
        }
        window.request_redraw();
        self.window = Some(window);
        self.target = target;
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.target = None;
        self.gpu_ctx = None;
        self.window = None;
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _event: V2UserEvent) {
        self.drain_dialog_responses();
        let polled = self
            .controller
            .poll_and_sync(self.started.elapsed().as_secs_f64());
        self.next_wake_at = polled.wake_at;
        self.dirty = true;
        if self.controller.should_close() {
            event_loop.exit();
            return;
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor()) as f32;
        let t = self.started.elapsed().as_secs_f64();
        match event {
            WindowEvent::CloseRequested => {
                if self.dialog_in_flight.is_none() && self.controller.pending_project.is_none() {
                    self.close_after_frame = true;
                    self.dirty = true;
                }
            }
            WindowEvent::Resized(sz) => {
                if let Some(V2Target::Gpu {
                    surface,
                    last_static_sig,
                    ..
                }) = self.target.as_mut()
                {
                    *last_static_sig = None;
                    if let Some(ctx) = &self.gpu_ctx {
                        surface.resize(ctx, sz.width.max(1), sz.height.max(1));
                    }
                }
                self.dirty = true;
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(V2Target::Gpu {
                    last_static_sig, ..
                }) = self.target.as_mut()
                {
                    *last_static_sig = None;
                }
                self.dirty = true;
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::Focused(true) | WindowEvent::Occluded(false) => {
                self.dirty = true;
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                let next = Modifiers {
                    shift: s.shift_key(),
                    ctrl: s.control_key(),
                    alt: s.alt_key(),
                    meta: s.super_key(),
                };
                self.mods = next;
                self.events.push(InputEvent::ModifiersChanged(next));
                self.dirty = true;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let pt = Point::new(position.x as f32 / scale, position.y as f32 / scale);
                self.pointer_logical = pt;
                self.events
                    .push(InputEvent::PointerMove { pos: pt, time: t });
                self.dirty = true;
            }
            WindowEvent::CursorLeft { .. } => {
                self.events.push(InputEvent::PointerLeave);
                self.dirty = true;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let btn = match button {
                    MouseButton::Left => PointerButton::Primary,
                    MouseButton::Right => PointerButton::Secondary,
                    MouseButton::Middle => PointerButton::Middle,
                    _ => return,
                };
                match state {
                    ElementState::Pressed => self.events.push(InputEvent::PointerDown {
                        pos: self.pointer_logical,
                        button: btn,
                        mods: self.mods,
                        time: t,
                    }),
                    ElementState::Released => self.events.push(InputEvent::PointerUp {
                        pos: self.pointer_logical,
                        button: btn,
                        time: t,
                    }),
                }
                self.dirty = true;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(x, y) => Point::new(x * 24.0, y * 24.0),
                    MouseScrollDelta::PixelDelta(p) => {
                        Point::new(p.x as f32 / scale, p.y as f32 / scale)
                    }
                };
                self.events.push(InputEvent::Wheel {
                    pos: self.pointer_logical,
                    delta: d,
                    mods: self.mods,
                });
                self.dirty = true;
            }
            WindowEvent::Ime(winit::event::Ime::Commit(text)) if self.ime_enabled => {
                self.events
                    .extend(
                        text.chars()
                            .filter(|c| !c.is_control())
                            .map(|c| InputEvent::Key {
                                key: Key::Char(c),
                                mods: Modifiers::default(),
                            }),
                    );
                self.dirty = true;
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(key) = map_key(&event.logical_key) {
                    self.events.push(InputEvent::Key {
                        key,
                        mods: self.mods,
                    });
                    self.dirty = true;
                }
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
                if self.error.is_some()
                    || self.controller.should_close()
                    || (self.exit_when_done && self.frames_left == 0)
                {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.drain_dialog_responses();
        let now_s = self.started.elapsed().as_secs_f64();
        let polled = self.controller.poll_and_sync(now_s);
        self.next_wake_at = polled.wake_at;
        if polled.wants_frame {
            self.dirty = true;
        }
        if self.error.is_some()
            || self.controller.should_close()
            || (self.exit_when_done && self.frames_left == 0)
        {
            event_loop.exit();
            return;
        }
        if self.dirty || self.frames_left > 0 {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(8),
            ));
        } else if let Some(wake_s) = self.next_wake_at {
            let delay = (wake_s - now_s).clamp(0.005, 0.25);
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_secs_f64(delay),
            ));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

pub(crate) fn run_v2_window(args: &WindowArgs) -> Result<u32, String> {
    let event_loop = EventLoop::<V2UserEvent>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let proxy = Mutex::new(event_loop.create_proxy());
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Ok(p) = proxy.lock() {
            let _ = p.send_event(V2UserEvent::Wake);
        }
    });
    let services = select_v2_services(Arc::clone(&wake));
    let (studio, owned_starter_dir) = match args.folder.as_deref() {
        Some(folder) => (
            Studio::open_folder(folder, services).map_err(|e| e.to_string())?,
            None,
        ),
        None => {
            let root_dir = create_session_dir("reference")?;
            let proj_dir = root_dir.join("Solstice Drift");
            let studio = match Studio::create_reference(proj_dir, services) {
                Ok(s) => s,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&root_dir);
                    return Err(e.to_string());
                }
            };
            (studio, Some(root_dir))
        }
    };
    let mut app = V2App::new(studio, owned_starter_dir, args, wake);
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    app.error.map_or(Ok(app.drawn), Err)
}

fn map_cursor(c: CursorIcon) -> WinitCursor {
    match c {
        CursorIcon::Default => WinitCursor::Default,
        CursorIcon::Pointer => WinitCursor::Pointer,
        CursorIcon::Grab => WinitCursor::Grab,
        CursorIcon::Grabbing => WinitCursor::Grabbing,
        CursorIcon::ResizeEw => WinitCursor::EwResize,
        CursorIcon::ResizeNs => WinitCursor::NsResize,
        CursorIcon::Text => WinitCursor::Text,
        CursorIcon::Crosshair => WinitCursor::Crosshair,
        CursorIcon::Move => WinitCursor::Move,
        CursorIcon::NotAllowed => WinitCursor::NotAllowed,
    }
}

fn map_key(k: &WinitKey) -> Option<Key> {
    match k {
        WinitKey::Named(NamedKey::Escape) => Some(Key::Escape),
        WinitKey::Named(NamedKey::Tab) => Some(Key::Tab),
        WinitKey::Named(NamedKey::Enter) => Some(Key::Enter),
        WinitKey::Named(NamedKey::Space) => Some(Key::Space),
        WinitKey::Named(NamedKey::ArrowLeft) => Some(Key::Left),
        WinitKey::Named(NamedKey::ArrowRight) => Some(Key::Right),
        WinitKey::Named(NamedKey::ArrowUp) => Some(Key::Up),
        WinitKey::Named(NamedKey::ArrowDown) => Some(Key::Down),
        WinitKey::Named(NamedKey::Delete | NamedKey::Backspace) => Some(Key::Delete),
        WinitKey::Named(NamedKey::F1) => Some(Key::F1),
        WinitKey::Character(s) => s.chars().next().map(Key::Char),
        _ => None,
    }
}

fn log_v2_gpu_csv(frame_idx: u32, compose_us: u64, t: GpuFrameTimings, wall_us: u64) {
    let Ok(path) = std::env::var("PURLOOM_FRAME_CSV") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    use std::io::Write;
    let exists = Path::new(&path).exists();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        if !exists {
            let _ = writeln!(
                file,
                "frame,backend,compose_us,encode_us,submit_us,gpu_total_us,wall_us,draw_calls,sdf_instances,atlas_instances,path_vertices,blur_passes,atlas_uploads,static_hit"
            );
        }
        let _ = writeln!(
            file,
            "{frame_idx},wgpu_v2,{compose_us},{},{},{},{wall_us},{},{},{},{},{},{},{}",
            t.encode_us,
            t.submit_us,
            t.total_us,
            t.draw_calls,
            t.sdf_instances,
            t.atlas_instances,
            t.path_vertices,
            t.blur_passes,
            t.atlas_uploads,
            u8::from(t.static_cache_hit),
        );
    }
}

fn pick_open_file_dialog(title: &str, filter: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let title_esc = title.replace('\'', "''");
        let filter_esc = filter.replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Title = '{title_esc}'; \
             $d.Filter = '{filter_esc}'; \
             $d.Multiselect = $false; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.WriteLine($d.FileName) }}"
        );
        let out = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-STA",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, filter);
        None
    }
}

#[test]
fn overlay_occluders_refresh_the_presenter_but_live_readings_do_not() {
    use purloom_gfx::{Color, Command, Rect, Scene};

    let mut frame = FrameScene::new(Scene::with_scale(180, 120, 1.0, Color::rgb(1, 2, 3)));
    let badge = Rect::new(128.0, 90.0, 40.0, 18.0);
    let initial = frame_static_signature(&frame, 0);
    frame.overlay.telemetry.push(Command::Rect {
        rect: badge,
        radius: 1.0,
        color: Color::rgb(220, 10, 10),
    });
    assert_eq!(frame_static_signature(&frame, 0), initial);
    frame.overlay_occluders.push(badge);
    let covered = frame_static_signature(&frame, 0);
    assert_ne!(covered, initial);
    frame.overlay_occluders[0].x -= 52.0;
    assert_ne!(frame_static_signature(&frame, 0), covered);
    frame.overlay_occluders.clear();
    assert_eq!(frame_static_signature(&frame, 0), initial);
}

#[test]
fn plugin_folder_responses_obey_current_settings_and_do_not_start_a_scan() {
    use purloom_features::dialogs_settings::SettingsTab;
    let mut app = super::V2HeadlessApp::new_starter(Services::headless()).unwrap();
    let ctrl = app.controller_mut();
    ctrl.settings_runtime.profile.include_default_clap_paths = false;
    let directory = ctrl
        .owned_starter_dir
        .as_ref()
        .unwrap()
        .join("CLAP 与 VST3");
    std::fs::create_dir(&directory).unwrap();
    let revision = ctrl.studio().revision();
    let picked = |ticket: PluginFolderTicket| {
        DialogResponse::PluginFolder(ticket.resolve(Ok(Some(directory.clone()))))
    };
    ctrl.workbench.open_preferences_tab(SettingsTab::Extensions);
    let old = ctrl.begin_plugin_folder().unwrap();
    let error = ctrl.begin_plugin_folder().unwrap();
    let current = ctrl.begin_plugin_folder().unwrap();
    let previous = ctrl.last_error().map(str::to_owned);
    picked(old).dispatch(ctrl);
    DialogResponse::PluginFolder(error.resolve(Err("old".to_owned()))).dispatch(ctrl);
    assert_eq!(ctrl.last_error(), previous.as_deref());
    let epoch = ctrl.workbench.settings_state.plugin_picker_epoch;
    DialogResponse::PluginFolder(current.resolve(Ok(None))).dispatch(ctrl);
    assert_ne!(ctrl.workbench.settings_state.plugin_picker_epoch, epoch);
    assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
    let ticket = ctrl.begin_plugin_folder().unwrap();
    ctrl.workbench.close_dialog();
    picked(ticket).dispatch(ctrl);
    assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
    ctrl.workbench.open_preferences_tab(SettingsTab::Extensions);
    let ticket = ctrl.begin_plugin_folder().unwrap();
    picked(ticket).dispatch(ctrl);
    assert_eq!(
        ctrl.settings_runtime.profile.clap_search_paths,
        vec![directory]
    );
    assert!(ctrl.plugin_scan.is_none());
    assert!(ctrl.settings_runtime.last_scan_report.is_none());
    assert_eq!(ctrl.studio().revision(), revision);
}
