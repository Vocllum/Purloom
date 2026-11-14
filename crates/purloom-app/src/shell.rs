use std::fmt;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};

use purloom_gfx::{rasterize, Point, Rect};
use purloom_ui::views::DeviceChainView;
use purloom_ui::{Event, Modifiers, TextSystem, Ui};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::{apply_chain_action, sample_chain, SNAPSHOT_HEIGHT, SNAPSHOT_WIDTH};

const ANIMATION_WINDOW: Duration = Duration::from_millis(300);
const FRAME: Duration = Duration::from_millis(16);
const PIXELS_PER_LINE: f32 = 40.0;

#[derive(Debug)]
pub struct ShellError(String);

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ShellError {}

fn failure(error: impl fmt::Display) -> ShellError {
    ShellError(error.to_string())
}

struct Surface {
    window: Rc<Window>,
    _context: softbuffer::Context<Rc<Window>>,
    target: softbuffer::Surface<Rc<Window>, Rc<Window>>,
}

struct Shell {
    surface: Option<Surface>,
    ui: Ui,
    view: DeviceChainView,
    events: Vec<Event>,
    pointer: Point,
    modifiers: Modifiers,
    started: Instant,
    last_input: Instant,
    error: Option<ShellError>,
}

impl Shell {
    fn logical(&self, x: f64, y: f64) -> Point {
        let scale = self
            .surface
            .as_ref()
            .map_or(1.0, |surface| surface.window.scale_factor());
        Point::new((x / scale) as f32, (y / scale) as f32)
    }

    fn redraw(&mut self) -> Result<(), ShellError> {
        let Some(surface) = self.surface.as_mut() else {
            return Ok(());
        };
        let size = surface.window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        surface.target.resize(width, height).map_err(failure)?;
        let scale = surface.window.scale_factor() as f32;
        self.ui.set_scale(scale);
        let events = std::mem::take(&mut self.events);
        self.ui.begin_frame(
            (size.width as f32 / scale).floor() as u32,
            (size.height as f32 / scale).floor() as u32,
            self.started.elapsed().as_secs_f64(),
            &events,
        );
        let area = Rect::new(
            0.0,
            0.0,
            size.width as f32 / scale,
            size.height as f32 / scale,
        );
        let output = self.ui.device_chain(area, &self.view);
        for action in output.actions {
            apply_chain_action(&mut self.view, action);
        }
        let image = rasterize(&self.ui.end_frame()).map_err(failure)?;
        let mut buffer = surface.target.buffer_mut().map_err(failure)?;
        let mut pixels = vec![0; image.width() as usize * image.height() as usize];
        image.write_xrgb(&mut pixels);
        let base = 0x000D_0E10;
        for y in 0..size.height as usize {
            for x in 0..size.width as usize {
                let inside = x < image.width() as usize && y < image.height() as usize;
                buffer[y * size.width as usize + x] = if inside {
                    pixels[y * image.width() as usize + x]
                } else {
                    base
                };
            }
        }
        buffer.present().map_err(failure)
    }
}

impl ApplicationHandler for Shell {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.surface.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("Purloom Studio")
            .with_inner_size(LogicalSize::new(SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT));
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
            Ok(surface) => self.surface = Some(surface),
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let input = match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
                None
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.redraw() {
                    self.error = Some(error);
                    event_loop.exit();
                }
                None
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = self.logical(position.x, position.y);
                Some(Event::PointerMoved(self.pointer))
            }
            WindowEvent::CursorLeft { .. } => Some(Event::PointerLeft),
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => Some(match state {
                ElementState::Pressed => Event::PointerPressed {
                    at: self.pointer,
                    modifiers: self.modifiers,
                },
                ElementState::Released => Event::PointerReleased { at: self.pointer },
            }),
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pixels) => pixels.y as f32 / PIXELS_PER_LINE,
                };
                Some(Event::Wheel {
                    at: self.pointer,
                    dx: 0.0,
                    dy: lines,
                    modifiers: self.modifiers,
                })
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.modifiers = Modifiers {
                    shift: state.shift_key(),
                    control: state.control_key(),
                    alt: state.alt_key(),
                    meta: state.super_key(),
                };
                Some(Event::ModifiersChanged(self.modifiers))
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.last_input = Instant::now();
                None
            }
            _ => None,
        };
        if let Some(input) = input {
            self.events.push(input);
            self.last_input = Instant::now();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(surface) = &self.surface else { return };
        if self.last_input.elapsed() < ANIMATION_WINDOW || self.ui.needs_frame() {
            surface.window.request_redraw();
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + FRAME));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

/// Opens the device chain view in a native window and blocks until it closes.
pub fn run_window() -> Result<(), ShellError> {
    let event_loop = EventLoop::new().map_err(failure)?;
    let mut shell = Shell {
        surface: None,
        ui: Ui::new(TextSystem::with_system_fonts()),
        view: sample_chain(),
        events: Vec::new(),
        pointer: Point::default(),
        modifiers: Modifiers::default(),
        started: Instant::now(),
        last_input: Instant::now(),
        error: None,
    };
    event_loop.run_app(&mut shell).map_err(failure)?;
    shell.error.map_or(Ok(()), Err)
}
