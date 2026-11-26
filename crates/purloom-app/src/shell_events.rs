use std::path::Path;
use std::time::{Duration, Instant};

use purloom_gfx::{Color, Point};
use purloom_ui::{Button, CursorIcon, Event, ImeEvent, Key, Modifiers};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key as WinitKey, KeyCode, ModifiersState, NamedKey, PhysicalKey, SmolStr};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::platform::scancode::PhysicalKeyExtScancode;

use crate::editor::{DIGITS, LETTERS};

const PIXELS_PER_LINE: f32 = 40.0;
const NO_SCANCODE: u32 = u32::MAX;
const EXACT_QUOTIENT_SLACK: f64 = 1e-6;
const FRAME: Duration = Duration::from_millis(16);

const LETTER_CODES: [KeyCode; 26] = {
    use KeyCode::*;
    [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ]
};
const DIGIT_CODES: [KeyCode; 10] = {
    use KeyCode::*;
    [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ]
};

pub struct KeyInput {
    pub logical: WinitKey,
    pub unmodified: WinitKey,
    pub physical: PhysicalKey,
    pub text: Option<SmolStr>,
    pub pressed: bool,
    pub repeat: bool,
}

impl From<&KeyEvent> for KeyInput {
    fn from(event: &KeyEvent) -> Self {
        Self {
            logical: event.logical_key.clone(),
            unmodified: event.key_without_modifiers(),
            physical: event.physical_key,
            text: event.text.clone(),
            pressed: event.state == ElementState::Pressed,
            repeat: event.repeat,
        }
    }
}

fn named(key: &WinitKey) -> Option<Key> {
    let WinitKey::Named(name) = key else {
        return None;
    };
    Some(match name {
        NamedKey::ArrowLeft => Key::Left,
        NamedKey::ArrowRight => Key::Right,
        NamedKey::ArrowUp => Key::Up,
        NamedKey::ArrowDown => Key::Down,
        NamedKey::Home => Key::Home,
        NamedKey::End => Key::End,
        NamedKey::PageUp => Key::PageUp,
        NamedKey::PageDown => Key::PageDown,
        NamedKey::Space => Key::Space,
        NamedKey::Enter => Key::Enter,
        NamedKey::Escape => Key::Escape,
        NamedKey::Tab => Key::Tab,
        NamedKey::Backspace => Key::Backspace,
        NamedKey::Delete => Key::Delete,
        _ => return None,
    })
}

fn character(key: &WinitKey) -> Option<Key> {
    let WinitKey::Character(text) = key else {
        return None;
    };
    let mut chars = text.chars();
    let (Some(only), None) = (chars.next(), chars.next()) else {
        return None;
    };
    match only.to_ascii_lowercase() {
        letter @ 'a'..='z' => Some(LETTERS[usize::from(letter as u8 - b'a')]),
        digit @ '0'..='9' => Some(DIGITS[usize::from(digit as u8 - b'0')]),
        ',' => Some(Key::Comma),
        '.' => Some(Key::Period),
        '/' => Some(Key::Slash),
        '+' | '=' => Some(Key::Plus),
        '-' => Some(Key::Minus),
        _ => None,
    }
}

fn positional(key: PhysicalKey) -> Option<Key> {
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    if let Some(index) = LETTER_CODES.iter().position(|letter| *letter == code) {
        return Some(LETTERS[index]);
    }
    let index = DIGIT_CODES.iter().position(|digit| *digit == code)?;
    Some(DIGITS[index])
}

fn map_key(input: &KeyInput) -> Key {
    named(&input.logical)
        .or_else(|| character(&input.unmodified))
        .or_else(|| character(&input.logical))
        .or_else(|| positional(input.physical))
        .unwrap_or_else(|| Key::Other(input.physical.to_scancode().unwrap_or(NO_SCANCODE)))
}

fn modifiers_of(state: ModifiersState) -> Modifiers {
    Modifiers {
        shift: state.shift_key(),
        control: state.control_key(),
        alt: state.alt_key(),
        meta: state.super_key(),
    }
}

pub struct Translator {
    scale: f64,
    pointer: Point,
    modifiers: Modifiers,
    held: [bool; 3],
    left_while_held: bool,
    composing: bool,
    events: Vec<Event>,
}

impl Default for Translator {
    fn default() -> Self {
        Self::new()
    }
}

impl Translator {
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            pointer: Point::default(),
            modifiers: Modifiers::default(),
            held: [false; 3],
            left_while_held: false,
            composing: false,
            events: Vec::new(),
        }
    }

    pub fn set_scale(&mut self, scale: f64) {
        if scale.is_finite() && scale > 0.0 {
            self.scale = scale;
        }
    }

    pub fn window_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::CursorMoved { position, .. } => self.moved(position.x, position.y),
            WindowEvent::CursorEntered { .. } => {
                if std::mem::take(&mut self.left_while_held) && self.held.contains(&true) {
                    self.held = [false; 3];
                    self.events.push(Event::Focus(false));
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.left_while_held = self.held.contains(&true);
                self.events.push(Event::PointerLeft);
            }
            WindowEvent::MouseInput { state, button, .. } => self.button(*state, *button),
            WindowEvent::MouseWheel { delta, .. } => self.wheel(*delta),
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers_of(modifiers.state());
                self.events.push(Event::ModifiersChanged(self.modifiers));
            }
            WindowEvent::Ime(ime) => self.ime(ime),
            WindowEvent::HoveredFile(path) => self.files(path, false),
            WindowEvent::DroppedFile(path) => self.files(path, true),
            WindowEvent::HoveredFileCancelled => self.events.push(Event::FilesCancelled),
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.held = [false; 3];
                    self.left_while_held = false;
                    self.composing = false;
                }
                self.events.push(Event::Focus(*focused));
            }
            _ => {}
        }
    }

    pub fn key(&mut self, input: &KeyInput, is_synthetic: bool) {
        if is_synthetic {
            return;
        }
        self.events.push(Event::Key {
            key: map_key(input),
            pressed: input.pressed,
            repeat: input.repeat,
            modifiers: self.modifiers,
        });
        if let Some(text) = self.typed(input) {
            self.events.push(Event::Text(text));
        }
    }

    pub fn flush(&mut self, out: &mut Vec<Event>) {
        out.append(&mut self.events);
    }

    fn moved(&mut self, x: f64, y: f64) {
        self.left_while_held = false;
        let at = Point::new((x / self.scale) as f32, (y / self.scale) as f32);
        if at.x.is_finite() && at.y.is_finite() {
            self.pointer = at;
            self.events.push(Event::PointerMoved(at));
        }
    }

    fn button(&mut self, state: ElementState, button: MouseButton) {
        let button = match button {
            MouseButton::Left => Button::Primary,
            MouseButton::Right => Button::Secondary,
            MouseButton::Middle => Button::Middle,
            _ => return,
        };
        let pressed = state == ElementState::Pressed;
        if let Some(slot) = self.held.get_mut(button as usize) {
            *slot = pressed;
        }
        let (at, modifiers) = (self.pointer, self.modifiers);
        self.events.push(match (button, pressed) {
            (Button::Primary, true) => Event::PointerPressed { at, modifiers },
            (Button::Primary, false) => Event::PointerReleased { at },
            (button, true) => Event::ButtonPressed {
                button,
                at,
                modifiers,
            },
            (button, false) => Event::ButtonReleased { button, at },
        });
    }

    fn wheel(&mut self, delta: MouseScrollDelta) {
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x, y),
            MouseScrollDelta::PixelDelta(pixels) => (
                (pixels.x / self.scale) as f32 / PIXELS_PER_LINE,
                (pixels.y / self.scale) as f32 / PIXELS_PER_LINE,
            ),
        };
        let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
        self.events.push(Event::Wheel {
            at: self.pointer,
            dx: finite(dx),
            dy: finite(dy),
            modifiers: self.modifiers,
        });
    }

    fn ime(&mut self, ime: &Ime) {
        let event = match ime {
            Ime::Enabled => ImeEvent::Enabled,
            Ime::Preedit(text, cursor) => {
                self.composing = !text.is_empty();
                ImeEvent::Preedit {
                    text: text.clone(),
                    cursor: *cursor,
                }
            }
            Ime::Commit(text) => {
                self.composing = false;
                ImeEvent::Commit(text.clone())
            }
            Ime::Disabled => {
                self.composing = false;
                ImeEvent::Disabled
            }
        };
        self.events.push(Event::Ime(event));
    }

    fn files(&mut self, path: &Path, dropped: bool) {
        let path = path.to_path_buf();
        match self.events.last_mut() {
            Some(Event::FilesDropped(paths)) if dropped => paths.push(path),
            Some(Event::FilesHovered(paths)) if !dropped => paths.push(path),
            _ => self.events.push(if dropped {
                Event::FilesDropped(vec![path])
            } else {
                Event::FilesHovered(vec![path])
            }),
        }
    }

    fn typed(&self, input: &KeyInput) -> Option<String> {
        let text = input
            .text
            .as_deref()
            .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))?;
        let Modifiers {
            control, alt, meta, ..
        } = self.modifiers;
        let composed = match &input.unmodified {
            WinitKey::Character(base) => base.to_lowercase() != text.to_lowercase(),
            _ => false,
        };
        let allowed = !meta && (!control || alt) && (!alt || composed);
        (input.pressed && !self.composing && allowed).then(|| text.to_owned())
    }
}

pub(crate) enum InputQueue {
    Backlog,
    Shell,
}

impl InputQueue {
    pub(crate) fn retain_after_replacement(self, events: &mut Vec<Event>) -> bool {
        let backlog = matches!(self, Self::Backlog);
        let mut lost_file_drop = false;
        events.retain(|event| match event {
            Event::Ime(ImeEvent::Preedit { text, .. }) => text.is_empty(),
            Event::Text(_)
            | Event::Ime(ImeEvent::Commit(_))
            | Event::PointerPressed { .. }
            | Event::ButtonPressed { .. }
            | Event::FilesHovered(_)
            | Event::Wheel { .. } => false,
            Event::FilesDropped(files) => {
                lost_file_drop |= !files.is_empty();
                false
            }
            Event::Key {
                key, pressed: true, ..
            } => backlog && matches!(key, Key::Other(_)),
            Event::Key { pressed: false, .. }
            | Event::PointerMoved(_)
            | Event::PointerReleased { .. }
            | Event::ButtonReleased { .. }
            | Event::FilesCancelled => backlog,
            Event::Ime(ImeEvent::Enabled | ImeEvent::Disabled)
            | Event::Focus(_)
            | Event::ModifiersChanged(_)
            | Event::PointerLeft => true,
        });
        lost_file_drop
    }
}

pub fn logical_size(physical: (u32, u32), scale: f64) -> (u32, u32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let floor = |device: u32| (f64::from(device) / scale + EXACT_QUOTIENT_SLACK).floor() as u32;
    (floor(physical.0), floor(physical.1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pacing {
    pub redraw: bool,
    pub next_frame: Instant,
    pub wake_at: Option<Instant>,
}

pub fn pace(
    now: Instant,
    next_frame: Instant,
    wanted: bool,
    usable: bool,
    polling: Option<Instant>,
) -> Pacing {
    if !(wanted && usable) {
        return Pacing {
            redraw: false,
            next_frame,
            wake_at: polling,
        };
    }
    let redraw = now >= next_frame;
    let next_frame = if redraw { now + FRAME } else { next_frame };
    Pacing {
        redraw,
        next_frame,
        wake_at: Some(polling.map_or(next_frame, |poll| poll.min(next_frame))),
    }
}

pub fn poll_instant(started: Instant, at: Option<f64>) -> Option<Instant> {
    let after = Duration::try_from_secs_f64(at?).ok()?;
    started.checked_add(after)
}

pub fn blit(dst: &mut [u32], dst_size: (u32, u32), src: &[u32], src_size: (u32, u32), fill: u32) {
    let (dst_width, dst_height) = (dst_size.0 as usize, dst_size.1 as usize);
    let (src_width, src_height) = (src_size.0 as usize, src_size.1 as usize);
    if dst_width == 0 || dst_height == 0 {
        return;
    }
    let copied = src_width.min(dst_width);
    let mut source_rows = src.chunks(src_width.max(1)).take(src_height);
    for row in dst.chunks_mut(dst_width).take(dst_height) {
        let source_row = source_rows.next().unwrap_or_default();
        let head = copied.min(row.len()).min(source_row.len());
        row[..head].copy_from_slice(&source_row[..head]);
        row[head..].fill(fill);
    }
}

pub fn xrgb(color: Color) -> u32 {
    let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(color.r) << 16) | (byte(color.g) << 8) | byte(color.b)
}

pub fn cursor_icon(icon: CursorIcon) -> winit::window::CursorIcon {
    match icon {
        CursorIcon::Default => winit::window::CursorIcon::Default,
        CursorIcon::Text => winit::window::CursorIcon::Text,
        CursorIcon::ResizeHorizontal => winit::window::CursorIcon::EwResize,
        CursorIcon::Grab => winit::window::CursorIcon::Grab,
        CursorIcon::Grabbing => winit::window::CursorIcon::Grabbing,
    }
}
