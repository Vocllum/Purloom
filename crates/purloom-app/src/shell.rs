use std::fmt;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purloom_gfx::{rasterize, Scene};
use purloom_ui::{CursorIcon, Event, TextSystem, Ui};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::content::{open_content_with, Content};
use crate::ime_sync::{ImeCall, ImeSync};
use crate::lifecycle::Generation;
use crate::preferences::Preferences;
use crate::shell_events::{blit, cursor_icon, logical_size, pace, poll_instant, xrgb};
use crate::shell_events::{KeyInput, Translator};
use crate::studio::{Polled, Services};
use crate::window::WindowArgs;
use crate::Keymap;

const ANIMATION_WINDOW: Duration = Duration::from_millis(300);
const WINDOW_WIDTH: u32 = 1_280;
const WINDOW_HEIGHT: u32 = 720;
const MIN_WIDTH: u32 = 640;
const MIN_HEIGHT: u32 = 400;

#[derive(Debug)]
pub(crate) struct ShellError(String);

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ShellError {}

fn failure(error: impl fmt::Display) -> ShellError {
    ShellError(error.to_string())
}

#[derive(Clone, Copy, Debug)]
enum UserEvent {
    Wake,
}

fn apply_ime(window: &Window, call: ImeCall) {
    match call {
        ImeCall::Allow(allowed) => window.set_ime_allowed(allowed),
        ImeCall::Area { x, y, w, h } => {
            window.set_ime_cursor_area(PhysicalPosition::new(x, y), PhysicalSize::new(w, h));
        }
    }
}

struct Surface {
    window: Rc<Window>,
    _context: softbuffer::Context<Rc<Window>>,
    target: softbuffer::Surface<Rc<Window>, Rc<Window>>,
}

struct Geometry {
    physical: PhysicalSize<u32>,
    scale: f64,
    logical: (u32, u32),
}

impl Surface {
    fn geometry(&self) -> Option<Geometry> {
        let physical = self.window.inner_size();
        let scale = self.window.scale_factor();
        let logical = logical_size((physical.width, physical.height), scale);
        (logical.0 > 0 && logical.1 > 0).then_some(Geometry {
            physical,
            scale,
            logical,
        })
    }
}

struct Shell {
    surface: Option<Surface>,
    ui: Ui,
    content: Content,
    translator: Translator,
    ime: ImeSync,
    events: Vec<Event>,
    image: Vec<u32>,
    image_size: (u32, u32),
    fill: u32,
    buffer_size: (u32, u32),
    cursor: CursorIcon,
    title: String,
    dirty: bool,
    started: Instant,
    last_input: Instant,
    next_frame: Instant,
    frames_left: u32,
    drawn: u32,
    exit_when_done: bool,
    error: Option<ShellError>,
}

impl Shell {
    fn new(content: Content, ui: Ui, args: &WindowArgs) -> Self {
        Self {
            surface: None,
            ui,
            content,
            translator: Translator::new(),
            ime: ImeSync::default(),
            events: Vec::new(),
            image: Vec::new(),
            image_size: (0, 0),
            fill: 0,
            buffer_size: (0, 0),
            cursor: CursorIcon::Default,
            title: String::new(),
            dirty: true,
            started: Instant::now(),
            last_input: Instant::now(),
            next_frame: Instant::now(),
            frames_left: args.frames.unwrap_or(0),
            drawn: 0,
            exit_when_done: args.exit,
            error: None,
        }
    }

    fn pull_input(&mut self) {
        let queued = self.events.len();
        self.translator.flush(&mut self.events);
        if self.events.len() > queued {
            self.last_input = Instant::now();
            self.dirty = true;
        }
    }

    fn poll_content(&mut self) -> Polled {
        self.pull_input();
        let generation = self.project_generation();
        let polled = self.content.poll(self.started.elapsed().as_secs_f64());
        self.discard_replaced_input(generation);
        polled
    }

    fn close_content(&mut self) -> bool {
        let generation = self.project_generation();
        let exit = self.content.close_requested();
        self.discard_replaced_input(generation);
        exit
    }

    fn project_generation(&self) -> Option<Generation> {
        match &self.content {
            Content::Workbench(workbench) => Some(workbench.studio().generation()),
            Content::DeviceChain(_) => None,
        }
    }

    fn discard_replaced_input(&mut self, previous: Option<Generation>) {
        if self.project_generation() == previous {
            return;
        }
        self.pull_input();
        if let Content::Workbench(workbench) = &mut self.content {
            workbench.discard_shell_input(&mut self.events);
        }
        self.dirty = true;
    }

    fn wants_frame(&self) -> bool {
        self.dirty
            || self.frames_left > 0
            || self.ui.needs_frame()
            || self.content.wants_frame()
            || self.last_input.elapsed() < ANIMATION_WINDOW
    }

    fn compose(&mut self, geometry: &Geometry) -> Scene {
        let events = std::mem::take(&mut self.events);
        let now = self.started.elapsed().as_secs_f64();
        self.content.frame(
            &mut self.ui,
            geometry.logical,
            geometry.scale as f32,
            now,
            &events,
        )
    }

    fn render(&mut self, geometry: &Geometry) -> Result<(), ShellError> {
        let scene = self.compose(geometry);
        let calls = self.ime.step(self.ui.ime_request(), geometry.scale);
        if let Some(surface) = &self.surface {
            calls
                .into_iter()
                .for_each(|call| apply_ime(&surface.window, call));
        }
        self.fill = xrgb(scene.background());
        let image = rasterize(&scene).map_err(failure)?;
        self.image_size = (image.width(), image.height());
        self.image
            .resize(image.width() as usize * image.height() as usize, 0);
        image.write_xrgb(&mut self.image);
        self.dirty = false;
        let icon = self.ui.cursor();
        if icon != self.cursor {
            if let Some(surface) = &self.surface {
                surface.window.set_cursor(cursor_icon(icon));
            }
            self.cursor = icon;
        }
        Ok(())
    }

    fn redraw(&mut self) -> Result<(), ShellError> {
        self.pull_input();
        let Some(geometry) = self.surface.as_ref().and_then(Surface::geometry) else {
            return Ok(());
        };
        let physical = (geometry.physical.width, geometry.physical.height);
        let (Some(width), Some(height)) =
            (NonZeroU32::new(physical.0), NonZeroU32::new(physical.1))
        else {
            return Ok(());
        };
        if self.wants_frame() {
            self.render(&geometry)?;
        }
        let Some(surface) = self.surface.as_mut() else {
            return Ok(());
        };
        if self.buffer_size != physical {
            surface.target.resize(width, height).map_err(failure)?;
            self.buffer_size = physical;
        }
        let mut buffer = surface.target.buffer_mut().map_err(failure)?;
        blit(
            &mut buffer,
            physical,
            &self.image,
            self.image_size,
            self.fill,
        );
        buffer.present().map_err(failure)?;
        self.drawn = self.drawn.saturating_add(1);
        self.frames_left = self.frames_left.saturating_sub(1);
        Ok(())
    }
}

impl ApplicationHandler<UserEvent> for Shell {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.surface.is_some() {
            return;
        }
        self.title = self.content.title();
        let attributes = Window::default_attributes()
            .with_title(self.title.clone())
            .with_inner_size(LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT))
            .with_min_inner_size(LogicalSize::new(MIN_WIDTH, MIN_HEIGHT));
        let created = event_loop
            .create_window(attributes)
            .map_err(failure)
            .and_then(|window| {
                let window = Rc::new(window);
                let context = softbuffer::Context::new(window.clone()).map_err(failure)?;
                let target = softbuffer::Surface::new(&context, window.clone()).map_err(failure)?;
                Ok(Surface {
                    window,
                    _context: context,
                    target,
                })
            });
        match created {
            Ok(surface) => {
                self.translator.set_scale(surface.window.scale_factor());
                surface.window.request_redraw();
                self.surface = Some(surface);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake => {
                self.dirty = true;
                if let Some(surface) = &self.surface {
                    surface.window.request_redraw();
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match &event {
            WindowEvent::CloseRequested => {
                if self.close_content() {
                    event_loop.exit();
                }
                self.dirty = true;
            }
            WindowEvent::RedrawRequested => match self.redraw() {
                Ok(()) if self.exit_when_done && self.frames_left == 0 => event_loop.exit(),
                Ok(()) => {}
                Err(error) => {
                    self.error = Some(error);
                    event_loop.exit();
                }
            },
            WindowEvent::Resized(_) => self.dirty = true,
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.translator.set_scale(*scale_factor);
                self.dirty = true;
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => self.translator.key(&KeyInput::from(event), *is_synthetic),
            other => self.translator.window_event(other),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let polled = self.poll_content();
        if polled.exit {
            event_loop.exit();
            return;
        }
        let title = self.content.title();
        if title != self.title {
            if let Some(surface) = &self.surface {
                surface.window.set_title(&title);
            }
            self.title = title;
            self.dirty = true;
        }
        let usable = self
            .surface
            .as_ref()
            .is_some_and(|surface| surface.geometry().is_some());
        let polling = poll_instant(self.started, polled.wake_at);
        let now = Instant::now();
        let pacing = pace(now, self.next_frame, self.wants_frame(), usable, polling);
        self.next_frame = pacing.next_frame;
        if let Some(surface) = self.surface.as_ref().filter(|_| pacing.redraw) {
            surface.window.request_redraw();
        }
        event_loop.set_control_flow(
            pacing
                .wake_at
                .map_or(ControlFlow::Wait, ControlFlow::WaitUntil),
        );
    }
}

fn create_event_loop() -> Result<EventLoop<UserEvent>, ShellError> {
    let build = || EventLoop::<UserEvent>::with_user_event().build();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(build))
        .map_err(|_| failure("the window system could not be started"))?
        .map_err(failure)
}

fn wake_of(event_loop: &EventLoop<UserEvent>) -> Arc<dyn Fn() + Send + Sync> {
    let proxy = Mutex::new(event_loop.create_proxy());
    Arc::new(move || {
        if let Ok(proxy) = proxy.lock() {
            let _ = proxy.send_event(UserEvent::Wake);
        }
    })
}

pub(crate) fn run_window(
    args: &WindowArgs,
    keymap: Keymap,
    preferences_file: Option<PathBuf>,
    preferences: Preferences,
    notices: Vec<String>,
) -> Result<u32, ShellError> {
    let looped = create_event_loop();
    let services = || match &looped {
        Ok(event_loop) => Services::real(wake_of(event_loop)),
        Err(_) => Services::headless(),
    };
    let mut content = open_content_with(args, services).map_err(failure)?;
    if let Content::Workbench(workbench) = &mut content {
        workbench.set_keymap(keymap);
        workbench.set_preferences(preferences_file, preferences, notices);
    }
    let event_loop = looped?;
    let mut shell = Shell::new(content, Ui::new(TextSystem::with_system_fonts()), args);
    event_loop.run_app(&mut shell).map_err(failure)?;
    shell.error.map_or(Ok(shell.drawn), Err)
}

#[cfg(test)]
#[path = "../tests/shell_input_buffer/mod.rs"]
mod tests;
