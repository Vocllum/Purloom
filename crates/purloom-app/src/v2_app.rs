//! Live winit + wgpu `GpuRenderer` window host for Purloom Studio v2 (`V2Workbench` + `Studio`).

use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purloom_core::{Command as CoreCommand, LoopRange, Tempo, TempoMap, Tick, TrackId};
use purloom_features::{StudioViewModel, V2Action, V2Workbench};
use purloom_gfx::{
    rasterize, GpuContext, GpuFrameTimings, GpuRenderer, GpuSurface, Point, WgpuPowerPreference,
    WgpuPresentMode,
};
use purloom_ui_core::{CursorIcon, InputEvent, Key, Modifiers, PointerButton, PPQ};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::window::{CursorIcon as WinitCursor, Window, WindowId};

use crate::shell_events::{blit_image_full, xrgb};
use crate::studio::{Request, Services, Studio};
use crate::window::WindowArgs;

const WINDOW_WIDTH: u32 = 1_440;
const WINDOW_HEIGHT: u32 = 900;
const MIN_WIDTH: u32 = 960;
const MIN_HEIGHT: u32 = 600;

#[derive(Clone, Copy, Debug)]
enum V2UserEvent {
    Wake,
}

enum V2Target {
    Gpu {
        surface: GpuSurface,
        renderer: GpuRenderer,
    },
    Software {
        _context: softbuffer::Context<Arc<Window>>,
        surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
        buf_size: (u32, u32),
    },
}

struct V2App {
    studio: Studio,
    workbench: V2Workbench,
    window: Option<Arc<Window>>,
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
}

impl V2App {
    fn new(studio: Studio, args: &WindowArgs) -> Self {
        let title = studio
            .folder()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let vm = StudioViewModel::from_project(studio.project(), title.as_deref());
        let now = Instant::now();
        Self {
            studio,
            workbench: V2Workbench::new(vm),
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
        }
    }

    fn apply_actions(&mut self, actions: &[V2Action]) {
        for action in actions {
            match *action {
                V2Action::TogglePlay => {
                    if self.studio.is_open() {
                        let _ = self
                            .studio
                            .perform(crate::AppAction::PlayStop, default_view_ctx());
                    }
                }
                V2Action::Stop => {
                    if self.studio.is_open() {
                        let _ = self
                            .studio
                            .perform(crate::AppAction::StopOrHome, default_view_ctx());
                    }
                }
                V2Action::ToggleLoop => {
                    if self.studio.is_open() {
                        let lr = self.workbench.vm.loop_enabled.then(|| LoopRange {
                            start: Tick(self.workbench.vm.loop_start_tick.round() as i64),
                            end: Tick(self.workbench.vm.loop_end_tick.round() as i64),
                        });
                        let _ = self.studio.commit(CoreCommand::SetLoopRange(lr));
                    }
                }
                V2Action::SetPlayheadTick(tick) => {
                    self.studio.set_play_start(tick);
                }
                V2Action::SetBpm(bpm) => {
                    if self.studio.is_open() {
                        if let Ok(tempo) = Tempo::from_bpm(bpm.round().clamp(20.0, 400.0) as u32) {
                            let _ = self.studio.commit(CoreCommand::SetTempoMap {
                                tempo_map: TempoMap::constant(tempo),
                            });
                        }
                    }
                }
                V2Action::Undo => {
                    let _ = self.studio.undo();
                }
                V2Action::Redo => {
                    let _ = self.studio.redo();
                }
                V2Action::Save => {
                    let _ = self.studio.request(Request::Save);
                }
                V2Action::ToggleTrackMute(id) => {
                    if let Some(tr) = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|t| t.id == TrackId(id))
                    {
                        let mut mix = tr.mix;
                        mix.mute = !mix.mute;
                        let _ = self.studio.commit(CoreCommand::SetTrackMix {
                            id: TrackId(id),
                            mix,
                        });
                    }
                }
                V2Action::ToggleTrackSolo(id) => {
                    if let Some(tr) = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|t| t.id == TrackId(id))
                    {
                        let mut mix = tr.mix;
                        mix.solo = !mix.solo;
                        let _ = self.studio.commit(CoreCommand::SetTrackMix {
                            id: TrackId(id),
                            mix,
                        });
                    }
                }
                V2Action::SetTrackGainDb { track_id, db } => {
                    if let Some(tr) = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|t| t.id == TrackId(track_id))
                    {
                        let mut mix = tr.mix;
                        mix.gain = if db <= -59.5 {
                            0.0
                        } else {
                            10.0_f32.powf(db / 20.0).clamp(0.0, 4.0)
                        };
                        let _ = self.studio.commit(CoreCommand::SetTrackMix {
                            id: TrackId(track_id),
                            mix,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn redraw(&mut self) {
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
        let dt = now
            .duration_since(self.last_frame)
            .as_secs_f32()
            .clamp(0.001, 0.1);
        self.last_frame = now;

        if self.workbench.vm.playing {
            let ticks_per_sec = (self.workbench.vm.bpm / 60.0) * PPQ;
            self.workbench.vm.playhead_tick += ticks_per_sec * f64::from(dt);
            if self.workbench.vm.loop_enabled
                && self.workbench.vm.playhead_tick >= self.workbench.vm.loop_end_tick
            {
                self.workbench.vm.playhead_tick = self.workbench.vm.loop_start_tick;
            }
        }

        let frame_start = Instant::now();
        let events = std::mem::take(&mut self.events);
        let compose_start = Instant::now();
        let out = self
            .workbench
            .frame_physical(pw.get(), ph.get(), scale, dt, &events);
        let compose_us = compose_start.elapsed().as_micros() as u64;

        if !out.actions.is_empty() {
            self.apply_actions(&out.actions);
        }
        if out.cursor != self.cursor {
            window.set_cursor(map_cursor(out.cursor));
            self.cursor = out.cursor;
        }

        let mut gpu_failed = false;
        match self.target.as_mut() {
            Some(V2Target::Gpu { surface, renderer }) => {
                match renderer.render_to_surface(
                    surface,
                    &out.frame,
                    out.theme_epoch,
                    out.playhead_color,
                ) {
                    Ok(timings) => {
                        log_v2_gpu_csv(
                            self.drawn,
                            compose_us,
                            timings,
                            frame_start.elapsed().as_micros() as u64,
                        );
                    }
                    Err(e) => {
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
        self.dirty = out.wants_redraw;
    }
}

impl ApplicationHandler<V2UserEvent> for V2App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(format!(
                "Purloom Studio — {}",
                self.workbench.vm.project_title
            ))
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

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: V2UserEvent) {
        self.dirty = true;
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor()) as f32;
        let t = self.started.elapsed().as_secs_f64();
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(sz) => {
                if let Some(V2Target::Gpu { surface, .. }) = self.target.as_mut() {
                    if let Some(ctx) = &self.gpu_ctx {
                        surface.resize(ctx, sz.width.max(1), sz.height.max(1));
                    }
                }
                self.dirty = true;
            }
            WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Focused(true)
            | WindowEvent::Occluded(false) => {
                self.dirty = true;
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                self.mods = Modifiers {
                    shift: s.shift_key(),
                    ctrl: s.control_key(),
                    alt: s.alt_key(),
                    meta: s.super_key(),
                };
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
                if self.error.is_some() || (self.exit_when_done && self.frames_left == 0) {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.error.is_some() || (self.exit_when_done && self.frames_left == 0) {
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
    let services = Services::real(wake);
    let studio = match args.folder.as_deref() {
        Some(folder) => Studio::open_folder(folder, services).map_err(|e| e.to_string())?,
        None => Studio::empty(services),
    };
    let mut app = V2App::new(studio, args);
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

fn default_view_ctx() -> crate::ViewContext {
    crate::ViewContext {
        viewport: purloom_ui::timeline::Viewport {
            left: 0.0,
            scale: 0.05,
        },
        width_px: 1200.0,
        grid: purloom_ui::timeline::GridMode {
            adaptive: true,
            step: 960,
        },
        mac: cfg!(target_os = "macos"),
    }
}
