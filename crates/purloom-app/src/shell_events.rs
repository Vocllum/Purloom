use std::num::NonZeroU32;
use std::path::Path;
use std::time::{Duration, Instant};

use purloom_gfx::{Color, DeviceDamage, Image, Point};
use purloom_ui::{Button, CursorIcon, Event, ImeEvent, Key, Modifiers};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key as WinitKey, KeyCode, ModifiersState, NamedKey, PhysicalKey, SmolStr};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::platform::scancode::PhysicalKeyExtScancode;

use crate::editor::{ActionKey, MouseButton as RegistryMouseButton, DIGITS, LETTERS};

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
const ACTION_LETTERS: [ActionKey; 26] = {
    use ActionKey::*;
    [
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    ]
};
const ACTION_DIGITS: [ActionKey; 10] = {
    use ActionKey::*;
    [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ]
};
const FUNCTION_CODES: [(KeyCode, ActionKey); 12] = {
    use KeyCode as C;
    [
        (C::F1, ActionKey::F1),
        (C::F2, ActionKey::F2),
        (C::F3, ActionKey::F3),
        (C::F4, ActionKey::F4),
        (C::F5, ActionKey::F5),
        (C::F6, ActionKey::F6),
        (C::F7, ActionKey::F7),
        (C::F8, ActionKey::F8),
        (C::F9, ActionKey::F9),
        (C::F10, ActionKey::F10),
        (C::F11, ActionKey::F11),
        (C::F12, ActionKey::F12),
    ]
};

/// Distinguishes discrete mouse-wheel detents from high-resolution trackpad/pixel scrolls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WheelSource {
    Line,
    Pixel,
}

/// High-resolution wheel event preserving both logical pixel deltas and line-normalized deltas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WheelMotion {
    pub at: Point,
    pub dx_lines: f32,
    pub dy_lines: f32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub source: WheelSource,
    pub modifiers: Modifiers,
}

/// Hardware mouse navigation buttons used for `PageStack` back/forward history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavButton {
    Back,
    Forward,
}

impl NavButton {
    pub(crate) const fn to_registry_button(self) -> RegistryMouseButton {
        match self {
            Self::Back => RegistryMouseButton::Back,
            Self::Forward => RegistryMouseButton::Forward,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Back => "MouseBack",
            Self::Forward => "MouseForward",
        }
    }
}

/// Rich shell input events captured alongside `purloom_ui::Event` so R2 navigation keys
/// (`BracketLeft`, `BracketRight`, `Backquote`, `Insert`, `F1..F12`), mouse Back/Forward buttons,
/// and high-resolution pixel vs line wheel deltas are preserved without breaking `purloom_ui::Event`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExtendedEvent {
    Key {
        key: ActionKey,
        pressed: bool,
        repeat: bool,
        modifiers: Modifiers,
    },
    NavButton {
        button: NavButton,
        pressed: bool,
        at: Point,
        modifiers: Modifiers,
    },
    Wheel(WheelMotion),
}

impl ExtendedEvent {
    pub fn key_token(&self) -> Option<&'static str> {
        match self {
            Self::Key { key, .. } => Some(key.token()),
            _ => None,
        }
    }

    pub fn nav_button_name(&self) -> Option<&'static str> {
        match self {
            Self::NavButton { button, .. } => Some(button.name()),
            _ => None,
        }
    }

    pub fn is_pressed(&self) -> Option<bool> {
        match self {
            Self::Key { pressed, .. } | Self::NavButton { pressed, .. } => Some(*pressed),
            Self::Wheel(_) => None,
        }
    }

    pub fn is_repeat(&self) -> Option<bool> {
        match self {
            Self::Key { repeat, .. } => Some(*repeat),
            _ => None,
        }
    }

    pub fn modifiers(&self) -> Modifiers {
        match self {
            Self::Key { modifiers, .. }
            | Self::NavButton { modifiers, .. }
            | Self::Wheel(WheelMotion { modifiers, .. }) => *modifiers,
        }
    }

    pub fn pointer(&self) -> Option<Point> {
        match self {
            Self::NavButton { at, .. } | Self::Wheel(WheelMotion { at, .. }) => Some(*at),
            Self::Key { .. } => None,
        }
    }

    pub fn wheel_is_pixel(&self) -> Option<bool> {
        match self {
            Self::Wheel(motion) => Some(motion.source == WheelSource::Pixel),
            _ => None,
        }
    }

    pub fn wheel_px(&self) -> Option<(f32, f32)> {
        match self {
            Self::Wheel(motion) => Some((motion.dx_px, motion.dy_px)),
            _ => None,
        }
    }

    pub fn wheel_lines(&self) -> Option<(f32, f32)> {
        match self {
            Self::Wheel(motion) => Some((motion.dx_lines, motion.dy_lines)),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn action_key(&self) -> Option<ActionKey> {
        match self {
            Self::Key { key, .. } => Some(*key),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn registry_mouse_button(&self) -> Option<RegistryMouseButton> {
        match self {
            Self::NavButton { button, .. } => Some(button.to_registry_button()),
            _ => None,
        }
    }
}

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
        '[' => Some(Key::Other(u32::from(b'['))),
        ']' => Some(Key::Other(u32::from(b']'))),
        '`' => Some(Key::Other(u32::from(b'`'))),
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
    if let Some(index) = DIGIT_CODES.iter().position(|digit| *digit == code) {
        return Some(DIGITS[index]);
    }
    match code {
        KeyCode::BracketLeft => Some(Key::Other(u32::from(b'['))),
        KeyCode::BracketRight => Some(Key::Other(u32::from(b']'))),
        KeyCode::Backquote => Some(Key::Other(u32::from(b'`'))),
        _ => None,
    }
}

fn map_key(input: &KeyInput) -> Key {
    named(&input.logical)
        .or_else(|| character(&input.unmodified))
        .or_else(|| character(&input.logical))
        .or_else(|| positional(input.physical))
        .unwrap_or_else(|| Key::Other(input.physical.to_scancode().unwrap_or(NO_SCANCODE)))
}

fn named_action_key(key: &WinitKey) -> Option<ActionKey> {
    let WinitKey::Named(name) = key else {
        return None;
    };
    Some(match name {
        NamedKey::ArrowLeft => ActionKey::Left,
        NamedKey::ArrowRight => ActionKey::Right,
        NamedKey::ArrowUp => ActionKey::Up,
        NamedKey::ArrowDown => ActionKey::Down,
        NamedKey::Home => ActionKey::Home,
        NamedKey::End => ActionKey::End,
        NamedKey::PageUp => ActionKey::PageUp,
        NamedKey::PageDown => ActionKey::PageDown,
        NamedKey::Space => ActionKey::Space,
        NamedKey::Enter => ActionKey::Enter,
        NamedKey::Escape => ActionKey::Escape,
        NamedKey::Tab => ActionKey::Tab,
        NamedKey::Backspace => ActionKey::Backspace,
        NamedKey::Delete => ActionKey::Delete,
        NamedKey::Insert => ActionKey::Insert,
        NamedKey::F1 => ActionKey::F1,
        NamedKey::F2 => ActionKey::F2,
        NamedKey::F3 => ActionKey::F3,
        NamedKey::F4 => ActionKey::F4,
        NamedKey::F5 => ActionKey::F5,
        NamedKey::F6 => ActionKey::F6,
        NamedKey::F7 => ActionKey::F7,
        NamedKey::F8 => ActionKey::F8,
        NamedKey::F9 => ActionKey::F9,
        NamedKey::F10 => ActionKey::F10,
        NamedKey::F11 => ActionKey::F11,
        NamedKey::F12 => ActionKey::F12,
        _ => return None,
    })
}

fn character_action_key(key: &WinitKey) -> Option<ActionKey> {
    let WinitKey::Character(text) = key else {
        return None;
    };
    let mut chars = text.chars();
    let (Some(only), None) = (chars.next(), chars.next()) else {
        return None;
    };
    match only.to_ascii_lowercase() {
        letter @ 'a'..='z' => Some(ACTION_LETTERS[usize::from(letter as u8 - b'a')]),
        digit @ '0'..='9' => Some(ACTION_DIGITS[usize::from(digit as u8 - b'0')]),
        ',' => Some(ActionKey::Comma),
        '.' => Some(ActionKey::Period),
        '/' => Some(ActionKey::Slash),
        '+' | '=' => Some(ActionKey::Plus),
        '-' => Some(ActionKey::Minus),
        '[' => Some(ActionKey::BracketLeft),
        ']' => Some(ActionKey::BracketRight),
        '`' => Some(ActionKey::Backquote),
        _ => None,
    }
}

fn positional_action_key(key: PhysicalKey) -> Option<ActionKey> {
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    if let Some(index) = LETTER_CODES.iter().position(|letter| *letter == code) {
        return Some(ACTION_LETTERS[index]);
    }
    if let Some(index) = DIGIT_CODES.iter().position(|digit| *digit == code) {
        return Some(ACTION_DIGITS[index]);
    }
    if let Some(&(_, action_key)) = FUNCTION_CODES.iter().find(|&&(fn_code, _)| fn_code == code) {
        return Some(action_key);
    }
    match code {
        KeyCode::BracketLeft => Some(ActionKey::BracketLeft),
        KeyCode::BracketRight => Some(ActionKey::BracketRight),
        KeyCode::Backquote => Some(ActionKey::Backquote),
        KeyCode::Insert => Some(ActionKey::Insert),
        _ => None,
    }
}

pub(crate) fn translate_action_key(input: &KeyInput) -> Option<ActionKey> {
    named_action_key(&input.logical)
        .or_else(|| character_action_key(&input.unmodified))
        .or_else(|| character_action_key(&input.logical))
        .or_else(|| named_action_key(&input.unmodified))
        .or_else(|| positional_action_key(input.physical))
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
    extended: Vec<ExtendedEvent>,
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
            extended: Vec::new(),
        }
    }

    /// Maps a native `KeyInput` to its canonical `ActionKey` token (including `BracketLeft`,
    /// `BracketRight`, `Backquote`, `Insert`, and `F1..F12`).
    pub fn translate_key_token(input: &KeyInput) -> Option<&'static str> {
        translate_action_key(input).map(ActionKey::token)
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
        if let Some(key) = translate_action_key(input) {
            self.extended.push(ExtendedEvent::Key {
                key,
                pressed: input.pressed,
                repeat: input.repeat,
                modifiers: self.modifiers,
            });
        }
        if let Some(text) = self.typed(input) {
            self.events.push(Event::Text(text));
        }
    }

    pub fn flush(&mut self, out: &mut Vec<Event>) {
        out.append(&mut self.events);
    }

    pub fn flush_extended(&mut self, out: &mut Vec<ExtendedEvent>) {
        out.append(&mut self.extended);
    }

    pub fn take_extended(&mut self) -> Vec<ExtendedEvent> {
        std::mem::take(&mut self.extended)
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
        let pressed = state == ElementState::Pressed;
        let (at, modifiers) = (self.pointer, self.modifiers);
        let button = match button {
            MouseButton::Left => Button::Primary,
            MouseButton::Right => Button::Secondary,
            MouseButton::Middle => Button::Middle,
            MouseButton::Back => {
                self.extended.push(ExtendedEvent::NavButton {
                    button: NavButton::Back,
                    pressed,
                    at,
                    modifiers,
                });
                return;
            }
            MouseButton::Forward => {
                self.extended.push(ExtendedEvent::NavButton {
                    button: NavButton::Forward,
                    pressed,
                    at,
                    modifiers,
                });
                return;
            }
            _ => return,
        };
        if let Some(slot) = self.held.get_mut(button as usize) {
            *slot = pressed;
        }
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
        let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
        let (dx, dy, dx_px, dy_px, source) = match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                let lx = finite(x);
                let ly = finite(y);
                (
                    lx,
                    ly,
                    finite(lx * PIXELS_PER_LINE),
                    finite(ly * PIXELS_PER_LINE),
                    WheelSource::Line,
                )
            }
            MouseScrollDelta::PixelDelta(pixels) => {
                let px_x = finite((pixels.x / self.scale) as f32);
                let px_y = finite((pixels.y / self.scale) as f32);
                let lx = finite((pixels.x / self.scale) as f32 / PIXELS_PER_LINE);
                let ly = finite((pixels.y / self.scale) as f32 / PIXELS_PER_LINE);
                (lx, ly, px_x, px_y, WheelSource::Pixel)
            }
        };
        self.events.push(Event::Wheel {
            at: self.pointer,
            dx,
            dy,
            modifiers: self.modifiers,
        });
        self.extended.push(ExtendedEvent::Wheel(WheelMotion {
            at: self.pointer,
            dx_lines: dx,
            dy_lines: dy,
            dx_px,
            dy_px,
            source,
            modifiers: self.modifiers,
        }));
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

    pub(crate) fn discard_extended_after_replacement(self, events: &mut Vec<ExtendedEvent>) {
        let backlog = matches!(self, Self::Backlog);
        events.retain(|event| match event {
            ExtendedEvent::Key { pressed: false, .. }
            | ExtendedEvent::NavButton { pressed: false, .. } => backlog,
            ExtendedEvent::Key { pressed: true, .. }
            | ExtendedEvent::NavButton { pressed: true, .. }
            | ExtendedEvent::Wheel(_) => false,
        });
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

/// Writes the full rendered `image` directly into `dst` (row pitch `dst_size.0`) with zero
/// intermediate buffer allocation, filling any fractional-DPI margin strip with `fill`.
pub(crate) fn blit_image_full(image: &Image, dst: &mut [u32], dst_size: (u32, u32), fill: u32) {
    let (dst_width, dst_height) = dst_size;
    if dst_width == 0 || dst_height == 0 || dst.is_empty() {
        return;
    }
    let copy_width = image.width().min(dst_width);
    let copy_height = image.height().min(dst_height);
    if copy_width > 0 && copy_height > 0 {
        let mut full = DeviceDamage::new();
        full.mark_full((copy_width, copy_height));
        image.write_xrgb_dirty(&full, dst, dst_width as usize);
    }
    let stride = dst_width as usize;
    let copy_w = copy_width as usize;
    let copy_h = copy_height as usize;
    let dst_len = dst.len();
    if copy_w < stride {
        for y in 0..copy_h {
            let start = y.saturating_mul(stride).saturating_add(copy_w);
            let end = y.saturating_mul(stride).saturating_add(stride).min(dst_len);
            if start >= dst_len {
                break;
            }
            dst[start..end].fill(fill);
        }
    }
    if copy_h < dst_height as usize {
        let start = copy_h.saturating_mul(stride);
        let end = (dst_height as usize).saturating_mul(stride).min(dst_len);
        if start < dst_len {
            dst[start..end].fill(fill);
        }
    }
}

/// Writes only the coalesced `damage` regions from `image` directly into `dst` (row pitch
/// `dst_size.0`) and returns the clamped `softbuffer::Rect` list for `present_with_damage`.
pub(crate) fn blit_image_dirty(
    image: &Image,
    damage: &DeviceDamage,
    dst: &mut [u32],
    dst_size: (u32, u32),
) -> Vec<softbuffer::Rect> {
    let (dst_width, dst_height) = dst_size;
    if dst_width == 0 || dst_height == 0 || dst.is_empty() || damage.is_empty() {
        return Vec::new();
    }
    let bound_w = image.width().min(dst_width);
    let bound_h = image.height().min(dst_height);
    if bound_w == 0 || bound_h == 0 {
        return Vec::new();
    }
    let mut clamped = DeviceDamage::new();
    for &rect in damage.rects() {
        let clipped = rect.clamp_to_size(bound_w, bound_h);
        if !clipped.is_empty() {
            clamped.add(clipped);
        }
    }
    if clamped.is_empty() {
        return Vec::new();
    }
    image.write_xrgb_dirty(&clamped, dst, dst_width as usize);
    clamped
        .rects()
        .iter()
        .filter_map(|rect| {
            let x = u32::try_from(rect.x).ok()?;
            let y = u32::try_from(rect.y).ok()?;
            let width = NonZeroU32::new(rect.width)?;
            let height = NonZeroU32::new(rect.height)?;
            Some(softbuffer::Rect {
                x,
                y,
                width,
                height,
            })
        })
        .collect()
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
