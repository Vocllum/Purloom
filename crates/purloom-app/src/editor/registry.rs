#![allow(dead_code)]

use std::borrow::{Borrow, Cow};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use purloom_ui::views::NotesTool;
use purloom_ui::{Event, Key, Modifiers};
use serde::{Deserialize, Serialize};

use super::keymap::{Binding, Keymap, Shortcut, BINDINGS, SHORTCUT_COMMANDS};
use super::AppAction;

/// Stable identifier for any built-in or extension action.
///
/// Built-ins use borrowed `&'static str` IDs (including all 45 legacy `SHORTCUT_COMMANDS` IDs
/// for 100% `shortcuts.json` compatibility). UI extensions use owned `"ext.<ext_id>.<command>"` IDs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ActionId(pub Cow<'static, str>);

impl ActionId {
    pub const fn builtin(id: &'static str) -> Self {
        Self(Cow::Borrowed(id))
    }

    pub fn owned(id: impl Into<String>) -> Self {
        Self(Cow::Owned(id.into()))
    }

    pub fn extension(ext_id: &str, command: &str) -> Self {
        Self(Cow::Owned(format!("ext.{ext_id}.{command}")))
    }

    pub fn from_app_action(action: AppAction) -> Option<Self> {
        action.shortcut_id().map(Self::builtin)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_ref()
    }

    pub fn is_extension(&self) -> bool {
        self.extension_id().is_some()
    }

    pub fn extension_id(&self) -> Option<&str> {
        let rest = self.0.strip_prefix("ext.")?;
        let (ext_id, command) = rest.split_once('.')?;
        (!ext_id.is_empty() && !command.is_empty()).then_some(ext_id)
    }
}

impl fmt::Display for ActionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl AsRef<str> for ActionId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for ActionId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<&'static str> for ActionId {
    fn from(id: &'static str) -> Self {
        Self::builtin(id)
    }
}

impl From<String> for ActionId {
    fn from(id: String) -> Self {
        Self::owned(id)
    }
}

/// Logical focus scope in which an action's shortcut triggers participate.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ActionScope {
    #[default]
    Global,
    Arrangement,
    Launcher,
    Mixer,
    PianoRoll,
    Graph,
    Automation,
    Audio,
    Modal,
}

impl ActionScope {
    pub const ALL: [Self; 9] = [
        Self::Global,
        Self::Arrangement,
        Self::Launcher,
        Self::Mixer,
        Self::PianoRoll,
        Self::Graph,
        Self::Automation,
        Self::Audio,
        Self::Modal,
    ];

    /// Higher rank means narrower / higher-precedence scope.
    pub const fn precedence(self) -> u8 {
        match self {
            Self::Modal => 3,
            Self::Arrangement
            | Self::Launcher
            | Self::Mixer
            | Self::PianoRoll
            | Self::Graph
            | Self::Automation
            | Self::Audio => 2,
            Self::Global => 1,
        }
    }

    /// Default active scope chain for a single focused scope (most specific first).
    pub fn scope_chain(focused: Self) -> Vec<Self> {
        match focused {
            Self::Modal => vec![Self::Modal],
            Self::Global => vec![Self::Global],
            other => vec![other, Self::Global],
        }
    }

    /// Active scope chain when a detail editor (e.g. `PianoRoll`) is focused inside a page
    /// container (e.g. `Arrangement`).
    pub fn nested_scope_chain(focused: Self, container: Self) -> Vec<Self> {
        if focused == Self::Modal {
            return vec![Self::Modal];
        }
        let mut chain = vec![focused];
        if container != focused && container != Self::Modal {
            chain.push(container);
        }
        if !chain.contains(&Self::Global) {
            chain.push(Self::Global);
        }
        chain
    }
}

/// Ordered Escape-key handling contract (G2 resolution).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EscapeStep {
    CancelGesture,
    CloseMenuOrPeek,
    ClearSelection,
    PopPage,
}

impl EscapeStep {
    pub const ORDER: [Self; 4] = [
        Self::CancelGesture,
        Self::CloseMenuOrPeek,
        Self::ClearSelection,
        Self::PopPage,
    ];
}

/// R2 Arrangement editing tool set (Bitwig-style 1..5 in `Arrangement` scope).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArrangementTool {
    #[default]
    Pointer,
    Range,
    Draw,
    Erase,
    Slice,
}

impl ArrangementTool {
    pub const ALL: [Self; 5] = [
        Self::Pointer,
        Self::Range,
        Self::Draw,
        Self::Erase,
        Self::Slice,
    ];

    pub const fn action_id(self) -> ActionId {
        match self {
            Self::Pointer => ActionId::builtin("tool_pointer"),
            Self::Range => ActionId::builtin("tool_range"),
            Self::Draw => ActionId::builtin("tool_draw"),
            Self::Erase => ActionId::builtin("tool_erase"),
            Self::Slice => ActionId::builtin("tool_slice"),
        }
    }
}

/// Normalized keyboard keys supported by `ActionRegistry`, including R2 navigation keys
/// (`BracketLeft`, `BracketRight`, `Backquote`, `Insert`, `F1..F12`) decoupled from `purloom_ui::Key`
/// evolution during parallel waves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ActionKey {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Space,
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Insert,
    Comma,
    Period,
    Slash,
    Plus,
    Minus,
    BracketLeft,
    BracketRight,
    Backquote,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
}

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

const NAMED_ACTION_KEYS: &[(ActionKey, &str, &str)] = &[
    (ActionKey::Left, "Left", "Left"),
    (ActionKey::Right, "Right", "Right"),
    (ActionKey::Up, "Up", "Up"),
    (ActionKey::Down, "Down", "Down"),
    (ActionKey::Home, "Home", "Home"),
    (ActionKey::End, "End", "End"),
    (ActionKey::PageUp, "PageUp", "Page Up"),
    (ActionKey::PageDown, "PageDown", "Page Down"),
    (ActionKey::Space, "Space", "Space"),
    (ActionKey::Enter, "Enter", "Enter"),
    (ActionKey::Escape, "Escape", "Esc"),
    (ActionKey::Tab, "Tab", "Tab"),
    (ActionKey::Backspace, "Backspace", "Backspace"),
    (ActionKey::Delete, "Delete", "Del"),
    (ActionKey::Insert, "Insert", "Ins"),
    (ActionKey::Comma, "Comma", ","),
    (ActionKey::Period, "Period", "."),
    (ActionKey::Slash, "Slash", "/"),
    (ActionKey::Plus, "Plus", "+"),
    (ActionKey::Minus, "Minus", "-"),
    (ActionKey::BracketLeft, "BracketLeft", "["),
    (ActionKey::BracketRight, "BracketRight", "]"),
    (ActionKey::Backquote, "Backquote", "`"),
    (ActionKey::F1, "F1", "F1"),
    (ActionKey::F2, "F2", "F2"),
    (ActionKey::F3, "F3", "F3"),
    (ActionKey::F4, "F4", "F4"),
    (ActionKey::F5, "F5", "F5"),
    (ActionKey::F6, "F6", "F6"),
    (ActionKey::F7, "F7", "F7"),
    (ActionKey::F8, "F8", "F8"),
    (ActionKey::F9, "F9", "F9"),
    (ActionKey::F10, "F10", "F10"),
    (ActionKey::F11, "F11", "F11"),
    (ActionKey::F12, "F12", "F12"),
];

impl ActionKey {
    pub fn from_ui_key(key: Key) -> Option<Self> {
        match key {
            Key::A => Some(Self::A),
            Key::B => Some(Self::B),
            Key::C => Some(Self::C),
            Key::D => Some(Self::D),
            Key::E => Some(Self::E),
            Key::F => Some(Self::F),
            Key::G => Some(Self::G),
            Key::H => Some(Self::H),
            Key::I => Some(Self::I),
            Key::J => Some(Self::J),
            Key::K => Some(Self::K),
            Key::L => Some(Self::L),
            Key::M => Some(Self::M),
            Key::N => Some(Self::N),
            Key::O => Some(Self::O),
            Key::P => Some(Self::P),
            Key::Q => Some(Self::Q),
            Key::R => Some(Self::R),
            Key::S => Some(Self::S),
            Key::T => Some(Self::T),
            Key::U => Some(Self::U),
            Key::V => Some(Self::V),
            Key::W => Some(Self::W),
            Key::X => Some(Self::X),
            Key::Y => Some(Self::Y),
            Key::Z => Some(Self::Z),
            Key::Digit0 => Some(Self::Digit0),
            Key::Digit1 => Some(Self::Digit1),
            Key::Digit2 => Some(Self::Digit2),
            Key::Digit3 => Some(Self::Digit3),
            Key::Digit4 => Some(Self::Digit4),
            Key::Digit5 => Some(Self::Digit5),
            Key::Digit6 => Some(Self::Digit6),
            Key::Digit7 => Some(Self::Digit7),
            Key::Digit8 => Some(Self::Digit8),
            Key::Digit9 => Some(Self::Digit9),
            Key::Left => Some(Self::Left),
            Key::Right => Some(Self::Right),
            Key::Up => Some(Self::Up),
            Key::Down => Some(Self::Down),
            Key::Home => Some(Self::Home),
            Key::End => Some(Self::End),
            Key::PageUp => Some(Self::PageUp),
            Key::PageDown => Some(Self::PageDown),
            Key::Space => Some(Self::Space),
            Key::Enter => Some(Self::Enter),
            Key::Escape => Some(Self::Escape),
            Key::Tab => Some(Self::Tab),
            Key::Backspace => Some(Self::Backspace),
            Key::Delete => Some(Self::Delete),
            Key::Comma => Some(Self::Comma),
            Key::Period => Some(Self::Period),
            Key::Slash => Some(Self::Slash),
            Key::Plus => Some(Self::Plus),
            Key::Minus => Some(Self::Minus),
            _ => None,
        }
    }

    pub fn to_ui_key(self) -> Option<Key> {
        match self {
            Self::A => Some(Key::A),
            Self::B => Some(Key::B),
            Self::C => Some(Key::C),
            Self::D => Some(Key::D),
            Self::E => Some(Key::E),
            Self::F => Some(Key::F),
            Self::G => Some(Key::G),
            Self::H => Some(Key::H),
            Self::I => Some(Key::I),
            Self::J => Some(Key::J),
            Self::K => Some(Key::K),
            Self::L => Some(Key::L),
            Self::M => Some(Key::M),
            Self::N => Some(Key::N),
            Self::O => Some(Key::O),
            Self::P => Some(Key::P),
            Self::Q => Some(Key::Q),
            Self::R => Some(Key::R),
            Self::S => Some(Key::S),
            Self::T => Some(Key::T),
            Self::U => Some(Key::U),
            Self::V => Some(Key::V),
            Self::W => Some(Key::W),
            Self::X => Some(Key::X),
            Self::Y => Some(Key::Y),
            Self::Z => Some(Key::Z),
            Self::Digit0 => Some(Key::Digit0),
            Self::Digit1 => Some(Key::Digit1),
            Self::Digit2 => Some(Key::Digit2),
            Self::Digit3 => Some(Key::Digit3),
            Self::Digit4 => Some(Key::Digit4),
            Self::Digit5 => Some(Key::Digit5),
            Self::Digit6 => Some(Key::Digit6),
            Self::Digit7 => Some(Key::Digit7),
            Self::Digit8 => Some(Key::Digit8),
            Self::Digit9 => Some(Key::Digit9),
            Self::Left => Some(Key::Left),
            Self::Right => Some(Key::Right),
            Self::Up => Some(Key::Up),
            Self::Down => Some(Key::Down),
            Self::Home => Some(Key::Home),
            Self::End => Some(Key::End),
            Self::PageUp => Some(Key::PageUp),
            Self::PageDown => Some(Key::PageDown),
            Self::Space => Some(Key::Space),
            Self::Enter => Some(Key::Enter),
            Self::Escape => Some(Key::Escape),
            Self::Tab => Some(Key::Tab),
            Self::Backspace => Some(Key::Backspace),
            Self::Delete => Some(Key::Delete),
            Self::Comma => Some(Key::Comma),
            Self::Period => Some(Key::Period),
            Self::Slash => Some(Key::Slash),
            Self::Plus => Some(Key::Plus),
            Self::Minus => Some(Key::Minus),
            Self::Insert
            | Self::BracketLeft
            | Self::BracketRight
            | Self::Backquote
            | Self::F1
            | Self::F2
            | Self::F3
            | Self::F4
            | Self::F5
            | Self::F6
            | Self::F7
            | Self::F8
            | Self::F9
            | Self::F10
            | Self::F11
            | Self::F12 => None,
        }
    }

    pub fn parse_token(name: &str) -> Option<Self> {
        match name.as_bytes() {
            [letter @ b'A'..=b'Z'] => Some(ACTION_LETTERS[usize::from(letter - b'A')]),
            [digit @ b'0'..=b'9'] => Some(ACTION_DIGITS[usize::from(digit - b'0')]),
            _ => match name {
                "[" => Some(Self::BracketLeft),
                "]" => Some(Self::BracketRight),
                "`" => Some(Self::Backquote),
                _ => NAMED_ACTION_KEYS
                    .iter()
                    .find_map(|&(key, token, _)| (token == name).then_some(key)),
            },
        }
    }

    pub fn token(self) -> &'static str {
        if let Some(index) = ACTION_LETTERS.iter().position(|letter| *letter == self) {
            return &ALPHABET_STR[index..=index];
        }
        if let Some(index) = ACTION_DIGITS.iter().position(|digit| *digit == self) {
            return &DIGITS_STR[index..=index];
        }
        NAMED_ACTION_KEYS
            .iter()
            .find_map(|&(key, token, _)| (key == self).then_some(token))
            .unwrap_or("Unknown")
    }

    pub fn display_label(self) -> &'static str {
        if let Some(index) = ACTION_LETTERS.iter().position(|letter| *letter == self) {
            return &ALPHABET_STR[index..=index];
        }
        if let Some(index) = ACTION_DIGITS.iter().position(|digit| *digit == self) {
            return &DIGITS_STR[index..=index];
        }
        NAMED_ACTION_KEYS
            .iter()
            .find_map(|&(key, _, label)| (key == self).then_some(label))
            .unwrap_or("?")
    }
}

const ALPHABET_STR: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS_STR: &str = "0123456789";

/// Mouse navigation buttons supported as triggers (G2 `PageStack` back/forward).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Back,
    Forward,
}

impl MouseButton {
    pub const fn token(self) -> &'static str {
        match self {
            Self::Back => "MouseBack",
            Self::Forward => "MouseForward",
        }
    }

    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Back => "Mouse Back",
            Self::Forward => "Mouse Forward",
        }
    }
}

/// Keyboard chord with optional shift-wildcard and platform filtering (`off_mac`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ActionChord {
    pub key: ActionKey,
    pub primary: bool,
    pub shift: Option<bool>,
    pub alt: bool,
    pub off_mac: bool,
}

impl ActionChord {
    pub const fn exact(key: ActionKey, primary: bool, shift: bool, alt: bool) -> Self {
        Self {
            key,
            primary,
            shift: Some(shift),
            alt,
            off_mac: false,
        }
    }

    pub const fn any_shift(key: ActionKey, primary: bool, alt: bool) -> Self {
        Self {
            key,
            primary,
            shift: None,
            alt,
            off_mac: false,
        }
    }

    pub const fn off_mac(key: ActionKey, primary: bool, shift: bool, alt: bool) -> Self {
        Self {
            key,
            primary,
            shift: Some(shift),
            alt,
            off_mac: true,
        }
    }

    pub fn from_shortcut(shortcut: Shortcut) -> Option<Self> {
        Some(Self {
            key: ActionKey::from_ui_key(shortcut.key)?,
            primary: shortcut.primary,
            shift: Some(shortcut.shift),
            alt: shortcut.alt,
            off_mac: false,
        })
    }

    pub fn from_binding(binding: Binding) -> Option<Self> {
        Some(Self {
            key: ActionKey::from_ui_key(binding.key)?,
            primary: binding.primary,
            shift: binding.shift,
            alt: binding.alt,
            off_mac: binding.off_mac,
        })
    }

    pub fn to_shortcut(self) -> Option<Shortcut> {
        Some(Shortcut {
            key: self.key.to_ui_key()?,
            primary: self.primary,
            shift: self.shift == Some(true),
            alt: self.alt,
        })
    }

    pub fn matches(&self, key: ActionKey, mac: bool, modifiers: Modifiers) -> bool {
        self.key == key
            && !(self.off_mac && mac)
            && !modifiers.primary_for(!mac)
            && modifiers.primary_for(mac) == self.primary
            && modifiers.alt == self.alt
            && self.shift.is_none_or(|shift| shift == modifiers.shift)
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.key == other.key
            && self.primary == other.primary
            && self.alt == other.alt
            && self.shift.zip(other.shift).is_none_or(|(a, b)| a == b)
    }

    pub fn label(&self, mac: bool) -> String {
        let primary = if mac { "Cmd" } else { "Ctrl" };
        let alt = if mac { "Opt" } else { "Alt" };
        format_modifiers(
            self.primary,
            self.alt,
            self.shift == Some(true),
            primary,
            alt,
            self.key.display_label(),
        )
    }
}

impl fmt::Display for ActionChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&format_modifiers(
            self.primary,
            self.alt,
            self.shift == Some(true),
            "Primary",
            "Alt",
            self.key.token(),
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerParseError;

impl fmt::Display for TriggerParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "expected a supported key or mouse trigger preceded by optional Primary+, Alt+ or Shift+",
        )
    }
}

impl std::error::Error for TriggerParseError {}

impl FromStr for ActionChord {
    type Err = TriggerParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (primary, alt, shift, leaf) = split_trigger_modifiers(text)?;
        let key = ActionKey::parse_token(leaf).ok_or(TriggerParseError)?;
        Ok(Self::exact(key, primary, shift, alt))
    }
}

/// Input trigger bound to an action (keyboard chord or mouse navigation button).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionTrigger {
    Key(ActionChord),
    Mouse {
        button: MouseButton,
        primary: bool,
        shift: bool,
        alt: bool,
    },
}

impl ActionTrigger {
    pub const fn key(chord: ActionChord) -> Self {
        Self::Key(chord)
    }

    pub const fn mouse(button: MouseButton) -> Self {
        Self::Mouse {
            button,
            primary: false,
            shift: false,
            alt: false,
        }
    }

    pub const fn mouse_with(button: MouseButton, primary: bool, shift: bool, alt: bool) -> Self {
        Self::Mouse {
            button,
            primary,
            shift,
            alt,
        }
    }

    pub fn from_shortcut(shortcut: Shortcut) -> Option<Self> {
        ActionChord::from_shortcut(shortcut).map(Self::Key)
    }

    pub fn matches_key(&self, key: ActionKey, mac: bool, modifiers: Modifiers) -> bool {
        matches!(self, Self::Key(chord) if chord.matches(key, mac, modifiers))
    }

    pub fn matches_mouse(&self, button: MouseButton, mac: bool, modifiers: Modifiers) -> bool {
        match *self {
            Self::Mouse {
                button: expected,
                primary,
                shift,
                alt,
            } => {
                expected == button
                    && !modifiers.primary_for(!mac)
                    && modifiers.primary_for(mac) == primary
                    && modifiers.shift == shift
                    && modifiers.alt == alt
            }
            Self::Key(_) => false,
        }
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Key(a), Self::Key(b)) => a.overlaps(b),
            (
                Self::Mouse {
                    button: ba,
                    primary: pa,
                    shift: sa,
                    alt: aa,
                },
                Self::Mouse {
                    button: bb,
                    primary: pb,
                    shift: sb,
                    alt: ab,
                },
            ) => ba == bb && pa == pb && sa == sb && aa == ab,
            _ => false,
        }
    }

    pub fn visible_on(&self, mac: bool) -> bool {
        match self {
            Self::Key(chord) => !(chord.off_mac && mac),
            Self::Mouse { .. } => true,
        }
    }

    pub fn label(&self, mac: bool) -> String {
        match *self {
            Self::Key(chord) => chord.label(mac),
            Self::Mouse {
                button,
                primary,
                shift,
                alt,
            } => {
                let primary_name = if mac { "Cmd" } else { "Ctrl" };
                let alt_name = if mac { "Opt" } else { "Alt" };
                format_modifiers(
                    primary,
                    alt,
                    shift,
                    primary_name,
                    alt_name,
                    button.display_label(),
                )
            }
        }
    }
}

impl fmt::Display for ActionTrigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Key(chord) => chord.fmt(f),
            Self::Mouse {
                button,
                primary,
                shift,
                alt,
            } => f.write_str(&format_modifiers(
                primary,
                alt,
                shift,
                "Primary",
                "Alt",
                button.token(),
            )),
        }
    }
}

impl FromStr for ActionTrigger {
    type Err = TriggerParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (primary, alt, shift, leaf) = split_trigger_modifiers(text)?;
        match leaf {
            "MouseBack" => Ok(Self::mouse_with(MouseButton::Back, primary, shift, alt)),
            "MouseForward" => Ok(Self::mouse_with(MouseButton::Forward, primary, shift, alt)),
            _ => {
                let key = ActionKey::parse_token(leaf).ok_or(TriggerParseError)?;
                Ok(Self::Key(ActionChord::exact(key, primary, shift, alt)))
            }
        }
    }
}

fn format_modifiers(
    primary: bool,
    alt: bool,
    shift: bool,
    primary_name: &str,
    alt_name: &str,
    leaf: &str,
) -> String {
    let mut text = String::new();
    for (held, name) in [(primary, primary_name), (alt, alt_name), (shift, "Shift")] {
        if held {
            text.push_str(name);
            text.push('+');
        }
    }
    text.push_str(leaf);
    text
}

fn split_trigger_modifiers(text: &str) -> Result<(bool, bool, bool, &str), TriggerParseError> {
    let mut parts = text.split('+');
    let leaf = parts.next_back().ok_or(TriggerParseError)?;
    let (mut primary, mut alt, mut shift) = (false, false, false);
    for part in parts {
        let held = match part {
            "Primary" => &mut primary,
            "Alt" => &mut alt,
            "Shift" => &mut shift,
            _ => return Err(TriggerParseError),
        };
        if std::mem::replace(held, true) {
            return Err(TriggerParseError);
        }
    }
    Ok((primary, alt, shift, leaf))
}

/// Built-in workbench/shell commands outside `AppAction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkbenchAction {
    AddProjectMedia,
    AddNoteClip,
    Quit,
    ToggleFollow,
    ToggleBrowser,
    ToggleInspector,
    RestartAudio,
    Tempo,
    CustomizeTools,
    PageBack,
    PageForward,
    TogglePeek,
    SelectToolPointer,
    SelectToolRange,
    SelectToolDraw,
    SelectToolErase,
    SelectToolSlice,
    LauncherReturnToArranger,
    ToggleEditLayout,
    OpenPreferences,
    OpenThemeSettings,
    OpenExtensions,
}

/// Dispatch target ownership for an action in `ActionRegistry`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionHandlerKind {
    App(AppAction),
    Workbench(WorkbenchAction),
    Extension {
        extension_id: String,
        command: String,
    },
}

/// Menu placement metadata for top-level or submenu items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuPath {
    pub menu: Cow<'static, str>,
    pub submenu: Option<Cow<'static, str>>,
    pub order: u32,
    pub separator_after: bool,
}

impl MenuPath {
    pub const fn top(menu: &'static str, order: u32, separator_after: bool) -> Self {
        Self {
            menu: Cow::Borrowed(menu),
            submenu: None,
            order,
            separator_after,
        }
    }

    pub const fn sub(
        menu: &'static str,
        submenu: &'static str,
        order: u32,
        separator_after: bool,
    ) -> Self {
        Self {
            menu: Cow::Borrowed(menu),
            submenu: Some(Cow::Borrowed(submenu)),
            order,
            separator_after,
        }
    }
}

/// Computed availability of an action in a given `ActionContext`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionAvailability {
    Enabled,
    Disabled { reason: Cow<'static, str> },
    Hidden,
}

impl ActionAvailability {
    pub const fn disabled(reason: &'static str) -> Self {
        Self::Disabled {
            reason: Cow::Borrowed(reason),
        }
    }

    pub fn is_enabled(&self) -> bool {
        matches!(self, Self::Enabled)
    }

    pub fn is_visible(&self) -> bool {
        !matches!(self, Self::Hidden)
    }

    pub fn disabled_reason(&self) -> Option<&str> {
        match self {
            Self::Disabled { reason } => Some(reason.as_ref()),
            _ => None,
        }
    }
}

/// Complete declarative metadata for a single registered action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionDescriptor {
    pub id: ActionId,
    pub label: Cow<'static, str>,
    pub group: Cow<'static, str>,
    pub scope: ActionScope,
    pub handler: ActionHandlerKind,
    pub default_triggers: Vec<ActionTrigger>,
    pub menu_path: Option<MenuPath>,
    pub search_keywords: Vec<Cow<'static, str>>,
    pub capability: Option<Cow<'static, str>>,
    pub repeatable: bool,
    pub pinnable: bool,
    pub toggle: bool,
    pub works_without_project: bool,
    pub works_while_typing: bool,
}

impl ActionDescriptor {
    /// Construct a descriptor for a 3-tier UI extension command.
    pub fn extension(
        ext_id: &str,
        command: &str,
        label: impl Into<String>,
        group: impl Into<String>,
        scope: ActionScope,
    ) -> Self {
        Self {
            id: ActionId::extension(ext_id, command),
            label: Cow::Owned(label.into()),
            group: Cow::Owned(group.into()),
            scope,
            handler: ActionHandlerKind::Extension {
                extension_id: ext_id.to_owned(),
                command: command.to_owned(),
            },
            default_triggers: Vec::new(),
            menu_path: None,
            search_keywords: Vec::new(),
            capability: None,
            repeatable: false,
            pinnable: true,
            toggle: false,
            works_without_project: true,
            works_while_typing: false,
        }
    }

    pub fn with_capability(mut self, capability: impl Into<String>) -> Self {
        self.capability = Some(Cow::Owned(capability.into()));
        self
    }

    pub fn with_works_without_project(mut self, works_without_project: bool) -> Self {
        self.works_without_project = works_without_project;
        self
    }

    pub fn with_search_keywords(mut self, keywords: Vec<Cow<'static, str>>) -> Self {
        self.search_keywords = keywords;
        self
    }
}

/// Snapshot of runtime UI/project state used to evaluate action availability and toggle checks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionContext {
    pub project_open: bool,
    pub focused_scope: ActionScope,
    pub modal_open: bool,
    pub recording_active: bool,
    pub job_busy: bool,
    pub export_busy: bool,
    pub editor_busy: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub has_clips: bool,
    pub has_note_clips: bool,
    pub has_clip_selection: bool,
    pub has_track_selection: bool,
    pub has_note_selection: bool,
    pub can_split: bool,
    pub can_move_track_up: bool,
    pub can_move_track_down: bool,
    pub audio_running: bool,
    pub can_restart_audio: bool,
    pub notes_dock_open: bool,
    pub notes_tools_active: bool,
    pub can_page_back: bool,
    pub can_page_forward: bool,
    pub has_peek_target: bool,
    pub launcher_has_active_clips: bool,
    pub adaptive_grid: bool,
    pub snap: bool,
    pub follow: bool,
    pub looping: bool,
    pub browser_open: bool,
    pub inspector_open: bool,
    pub edit_layout: bool,
    pub peek_open: bool,
    pub active_arrangement_tool: Option<ArrangementTool>,
    pub active_notes_tool: Option<NotesTool>,
    pub enabled_extensions: BTreeSet<String>,
}

/// Resolved query result for an action, ready for menus, command bar, toolbar pins, and MCP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionQuery {
    pub id: ActionId,
    pub availability: ActionAvailability,
    pub checked: Option<bool>,
    pub menu_path: Option<MenuPath>,
    pub search_keywords: Vec<Cow<'static, str>>,
}

/// Describes two actions in the same scope whose effective triggers overlap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerConflict {
    pub scope: ActionScope,
    pub first: ActionId,
    pub second: ActionId,
    pub trigger: ActionTrigger,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    InvalidExtensionId(String),
    InvalidActionId(String),
    HandlerExtensionMismatch { expected: String, found: String },
    DuplicateAction(ActionId),
    UnknownAction(ActionId),
    TriggerConflict(TriggerConflict),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidExtensionId(ext_id) => write!(f, "invalid extension id {ext_id:?}"),
            Self::InvalidActionId(id) => write!(f, "invalid action id {id:?}"),
            Self::HandlerExtensionMismatch { expected, found } => write!(
                f,
                "extension handler mismatch: expected {expected:?}, found {found:?}"
            ),
            Self::DuplicateAction(id) => write!(f, "duplicate action id {id}"),
            Self::UnknownAction(id) => write!(f, "unknown action id {id}"),
            Self::TriggerConflict(conflict) => write!(
                f,
                "trigger {} conflicts in scope {:?} between {} and {}",
                conflict.trigger, conflict.scope, conflict.first, conflict.second
            ),
        }
    }
}

impl std::error::Error for RegistryError {}

/// Unified registry driving menus, keyboard/mouse shortcuts, command bar search, toolbar pins,
/// UI extensions, and MCP action dispatch.
#[derive(Clone, Debug)]
pub struct ActionRegistry {
    entries: BTreeMap<ActionId, ActionDescriptor>,
    order: Vec<ActionId>,
    user_overrides: BTreeMap<ActionId, Vec<ActionTrigger>>,
    extension_index: BTreeMap<String, Vec<ActionId>>,
}

impl Default for ActionRegistry {
    fn default() -> Self {
        Self::builtins()
    }
}

impl ActionRegistry {
    pub fn builtins() -> Self {
        let mut registry = Self {
            entries: BTreeMap::new(),
            order: Vec::new(),
            user_overrides: BTreeMap::new(),
            extension_index: BTreeMap::new(),
        };
        for descriptor in build_builtin_descriptors() {
            registry.insert_builtin(descriptor);
        }
        registry
    }

    fn insert_builtin(&mut self, descriptor: ActionDescriptor) {
        let id = descriptor.id.clone();
        debug_assert!(!self.entries.contains_key(&id), "duplicate builtin id {id}");
        self.order.push(id.clone());
        self.entries.insert(id, descriptor);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: &ActionId) -> Option<&ActionDescriptor> {
        self.entries.get(id)
    }

    pub fn get_str(&self, id: &str) -> Option<&ActionDescriptor> {
        self.entries.get(id)
    }

    pub fn get_by_app_action(&self, action: AppAction) -> Option<&ActionDescriptor> {
        let id = action.shortcut_id()?;
        self.entries.get(id)
    }

    pub fn all(&self) -> impl Iterator<Item = &ActionDescriptor> {
        self.order.iter().filter_map(|id| self.entries.get(id))
    }

    pub fn in_scope(&self, scope: ActionScope) -> impl Iterator<Item = &ActionDescriptor> {
        self.all().filter(move |desc| desc.scope == scope)
    }

    pub fn effective_triggers(&self, id: &ActionId) -> &[ActionTrigger] {
        if let Some(custom) = self.user_overrides.get(id) {
            return custom;
        }
        self.entries
            .get(id)
            .map_or(&[], |desc| desc.default_triggers.as_slice())
    }

    pub fn trigger_labels(&self, id: &ActionId, mac: bool) -> Vec<String> {
        self.effective_triggers(id)
            .iter()
            .filter(|trigger| trigger.visible_on(mac))
            .map(|trigger| trigger.label(mac))
            .collect()
    }

    pub fn primary_shortcut_label(&self, id: &ActionId, mac: bool) -> Option<String> {
        self.effective_triggers(id)
            .iter()
            .find(|trigger| trigger.visible_on(mac))
            .map(|trigger| trigger.label(mac))
    }

    /// Assign user-customized triggers to an action after verifying no same-scope collision.
    pub fn set_user_triggers(
        &mut self,
        id: &ActionId,
        triggers: Vec<ActionTrigger>,
    ) -> Result<(), RegistryError> {
        let Some(target) = self.entries.get(id) else {
            return Err(RegistryError::UnknownAction(id.clone()));
        };
        let scope = target.scope;
        validate_trigger_list_unique(scope, id, &triggers)?;
        for other in self.in_scope(scope) {
            if &other.id == id {
                continue;
            }
            for trigger in &triggers {
                if self
                    .effective_triggers(&other.id)
                    .iter()
                    .any(|existing| existing.overlaps(trigger))
                {
                    return Err(RegistryError::TriggerConflict(TriggerConflict {
                        scope,
                        first: other.id.clone(),
                        second: id.clone(),
                        trigger: *trigger,
                    }));
                }
            }
        }
        self.user_overrides.insert(id.clone(), triggers);
        Ok(())
    }

    pub fn reset_user_triggers(&mut self, id: &ActionId) {
        self.user_overrides.remove(id);
    }

    pub fn reset_all_user_triggers(&mut self) {
        self.user_overrides.clear();
    }

    /// Import overrides from a legacy `Keymap` (`shortcuts.json` v1) atomically.
    pub fn apply_legacy_keymap(&mut self, keymap: &Keymap) -> Result<(), RegistryError> {
        let mut next_overrides = self.user_overrides.clone();
        for displaced in keymap.displaced_defaults() {
            let Some(id) = ActionId::from_app_action(displaced.action) else {
                continue;
            };
            let Some(displaced_chord) = ActionChord::from_binding(*displaced) else {
                continue;
            };
            let displaced_trigger = ActionTrigger::Key(displaced_chord);
            let remaining: Vec<ActionTrigger> = next_overrides
                .get(&id)
                .map(Vec::as_slice)
                .or_else(|| {
                    self.entries
                        .get(&id)
                        .map(|desc| desc.default_triggers.as_slice())
                })
                .unwrap_or(&[])
                .iter()
                .copied()
                .filter(|trigger| !trigger.overlaps(&displaced_trigger))
                .collect();
            next_overrides.insert(id, remaining);
        }
        for (action, shortcuts) in keymap.overrides() {
            let Some(id) = ActionId::from_app_action(*action) else {
                return Err(RegistryError::UnknownAction(ActionId::owned(format!(
                    "{action:?}"
                ))));
            };
            let triggers: Vec<ActionTrigger> = shortcuts
                .iter()
                .filter_map(|shortcut| ActionTrigger::from_shortcut(*shortcut))
                .collect();
            next_overrides.insert(id, triggers);
        }

        let conflicts = detect_conflicts_with(&self.entries, &self.order, &next_overrides);
        if let Some(conflict) = conflicts.into_iter().next() {
            return Err(RegistryError::TriggerConflict(conflict));
        }
        self.user_overrides = next_overrides;
        Ok(())
    }

    /// Detect any same-scope trigger collisions across all registered actions.
    pub fn detect_conflicts(&self) -> Vec<TriggerConflict> {
        detect_conflicts_with(&self.entries, &self.order, &self.user_overrides)
    }

    /// Register a single action contributed by UI extension `ext_id`.
    pub fn register_extension_action(
        &mut self,
        ext_id: &str,
        descriptor: ActionDescriptor,
    ) -> Result<(), RegistryError> {
        self.validate_extension_descriptor(ext_id, &descriptor)?;
        for existing in self.in_scope(descriptor.scope) {
            for trigger in &descriptor.default_triggers {
                if self
                    .effective_triggers(&existing.id)
                    .iter()
                    .any(|bound| bound.overlaps(trigger))
                {
                    return Err(RegistryError::TriggerConflict(TriggerConflict {
                        scope: descriptor.scope,
                        first: existing.id.clone(),
                        second: descriptor.id.clone(),
                        trigger: *trigger,
                    }));
                }
            }
        }
        let id = descriptor.id.clone();
        self.order.push(id.clone());
        self.entries.insert(id.clone(), descriptor);
        self.extension_index
            .entry(ext_id.to_owned())
            .or_default()
            .push(id);
        Ok(())
    }

    /// Atomically register a batch of actions contributed by UI extension `ext_id`.
    pub fn register_extension_actions(
        &mut self,
        ext_id: &str,
        descriptors: Vec<ActionDescriptor>,
    ) -> Result<(), RegistryError> {
        validate_extension_id(ext_id)?;
        let mut seen_ids = BTreeSet::new();
        for (index, descriptor) in descriptors.iter().enumerate() {
            self.validate_extension_descriptor(ext_id, descriptor)?;
            if !seen_ids.insert(descriptor.id.clone()) {
                return Err(RegistryError::DuplicateAction(descriptor.id.clone()));
            }
            for existing in self.in_scope(descriptor.scope) {
                for trigger in &descriptor.default_triggers {
                    if self
                        .effective_triggers(&existing.id)
                        .iter()
                        .any(|bound| bound.overlaps(trigger))
                    {
                        return Err(RegistryError::TriggerConflict(TriggerConflict {
                            scope: descriptor.scope,
                            first: existing.id.clone(),
                            second: descriptor.id.clone(),
                            trigger: *trigger,
                        }));
                    }
                }
            }
            for earlier in &descriptors[..index] {
                if earlier.scope != descriptor.scope {
                    continue;
                }
                for trigger in &descriptor.default_triggers {
                    if earlier
                        .default_triggers
                        .iter()
                        .any(|bound| bound.overlaps(trigger))
                    {
                        return Err(RegistryError::TriggerConflict(TriggerConflict {
                            scope: descriptor.scope,
                            first: earlier.id.clone(),
                            second: descriptor.id.clone(),
                            trigger: *trigger,
                        }));
                    }
                }
            }
        }
        for descriptor in descriptors {
            let id = descriptor.id.clone();
            self.order.push(id.clone());
            self.entries.insert(id.clone(), descriptor);
            self.extension_index
                .entry(ext_id.to_owned())
                .or_default()
                .push(id);
        }
        Ok(())
    }

    /// Immediately remove every action (and any user overrides) belonging to extension `ext_id`.
    pub fn unregister_extension_actions(&mut self, ext_id: &str) -> usize {
        let Some(ids) = self.extension_index.remove(ext_id) else {
            return 0;
        };
        let removed: BTreeSet<ActionId> = ids.into_iter().collect();
        for id in &removed {
            self.entries.remove(id);
            self.user_overrides.remove(id);
        }
        self.order.retain(|id| !removed.contains(id));
        removed.len()
    }

    pub fn extension_actions(&self, ext_id: &str) -> Vec<&ActionDescriptor> {
        self.extension_index
            .get(ext_id)
            .map(|ids| ids.iter().filter_map(|id| self.entries.get(id)).collect())
            .unwrap_or_default()
    }

    fn validate_extension_descriptor(
        &self,
        ext_id: &str,
        descriptor: &ActionDescriptor,
    ) -> Result<(), RegistryError> {
        validate_extension_id(ext_id)?;
        let expected_prefix = format!("ext.{ext_id}.");
        let suffix = descriptor
            .id
            .as_str()
            .strip_prefix(&expected_prefix)
            .filter(|suffix| is_valid_command_segment(suffix))
            .ok_or_else(|| RegistryError::InvalidActionId(descriptor.id.as_str().to_owned()))?;
        match &descriptor.handler {
            ActionHandlerKind::Extension {
                extension_id,
                command,
            } => {
                if extension_id != ext_id {
                    return Err(RegistryError::HandlerExtensionMismatch {
                        expected: ext_id.to_owned(),
                        found: extension_id.clone(),
                    });
                }
                if command != suffix {
                    return Err(RegistryError::InvalidActionId(
                        descriptor.id.as_str().to_owned(),
                    ));
                }
            }
            _ => {
                return Err(RegistryError::HandlerExtensionMismatch {
                    expected: ext_id.to_owned(),
                    found: "builtin".to_owned(),
                });
            }
        }
        if self.entries.contains_key(&descriptor.id) {
            return Err(RegistryError::DuplicateAction(descriptor.id.clone()));
        }
        validate_trigger_list_unique(
            descriptor.scope,
            &descriptor.id,
            &descriptor.default_triggers,
        )
    }

    /// Resolve a keyboard press against an ordered slice of active scopes (highest precedence first).
    pub fn resolve_key(
        &self,
        key: ActionKey,
        modifiers: Modifiers,
        active_scopes: &[ActionScope],
        mac: bool,
        text_focus: bool,
    ) -> Option<&ActionId> {
        for &scope in active_scopes {
            for desc in self.in_scope(scope) {
                if text_focus && !desc.works_while_typing {
                    continue;
                }
                if self
                    .effective_triggers(&desc.id)
                    .iter()
                    .any(|trigger| trigger.matches_key(key, mac, modifiers))
                {
                    return Some(&desc.id);
                }
            }
        }
        None
    }

    /// Resolve a mouse navigation button click against an ordered slice of active scopes.
    pub fn resolve_mouse(
        &self,
        button: MouseButton,
        modifiers: Modifiers,
        active_scopes: &[ActionScope],
        mac: bool,
        text_focus: bool,
    ) -> Option<&ActionId> {
        for &scope in active_scopes {
            for desc in self.in_scope(scope) {
                if text_focus && !desc.works_while_typing {
                    continue;
                }
                if self
                    .effective_triggers(&desc.id)
                    .iter()
                    .any(|trigger| trigger.matches_mouse(button, mac, modifiers))
                {
                    return Some(&desc.id);
                }
            }
        }
        None
    }

    /// Resolve a normalized `ActionTrigger` directly against active scopes.
    pub fn resolve_trigger(
        &self,
        trigger: &ActionTrigger,
        active_scopes: &[ActionScope],
        mac: bool,
        text_focus: bool,
    ) -> Option<&ActionId> {
        match *trigger {
            ActionTrigger::Key(chord) => {
                let modifiers = Modifiers {
                    shift: chord.shift == Some(true),
                    control: !mac && chord.primary,
                    alt: chord.alt,
                    meta: mac && chord.primary,
                };
                self.resolve_key(chord.key, modifiers, active_scopes, mac, text_focus)
            }
            ActionTrigger::Mouse {
                button,
                primary,
                shift,
                alt,
            } => {
                let modifiers = Modifiers {
                    shift,
                    control: !mac && primary,
                    alt,
                    meta: mac && primary,
                };
                self.resolve_mouse(button, modifiers, active_scopes, mac, text_focus)
            }
        }
    }

    /// Resolve a `purloom_ui::Event` respecting repeat and text-focus rules.
    pub fn resolve_event(
        &self,
        event: &Event,
        active_scopes: &[ActionScope],
        mac: bool,
        text_focus: bool,
    ) -> Option<&ActionId> {
        match *event {
            Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
            } => {
                let action_key = ActionKey::from_ui_key(key)?;
                let id = self.resolve_key(action_key, modifiers, active_scopes, mac, text_focus)?;
                let desc = self.entries.get(id)?;
                (!repeat || desc.repeatable).then_some(id)
            }
            _ => None,
        }
    }

    pub fn availability(&self, id: &ActionId, ctx: &ActionContext) -> ActionAvailability {
        let Some(desc) = self.entries.get(id) else {
            return ActionAvailability::Hidden;
        };
        evaluate_availability(desc, ctx)
    }

    pub fn checked(&self, id: &ActionId, ctx: &ActionContext) -> Option<bool> {
        let desc = self.entries.get(id)?;
        evaluate_checked(desc, ctx)
    }

    pub fn menu_path(&self, id: &ActionId) -> Option<&MenuPath> {
        self.entries.get(id)?.menu_path.as_ref()
    }

    pub fn search_keywords(&self, id: &ActionId) -> Option<&[Cow<'static, str>]> {
        Some(self.entries.get(id)?.search_keywords.as_slice())
    }

    pub fn query(&self, id: &ActionId, ctx: &ActionContext) -> Option<ActionQuery> {
        let desc = self.entries.get(id)?;
        Some(ActionQuery {
            id: desc.id.clone(),
            availability: evaluate_availability(desc, ctx),
            checked: evaluate_checked(desc, ctx),
            menu_path: desc.menu_path.clone(),
            search_keywords: desc.search_keywords.clone(),
        })
    }

    /// Return all actions registered under a top-level menu, ordered by `MenuPath::order`.
    pub fn menu_items(&self, menu_name: &str) -> Vec<&ActionDescriptor> {
        let mut items: Vec<(u32, usize, &ActionDescriptor)> = self
            .all()
            .enumerate()
            .filter_map(|(pos, desc)| {
                let path = desc.menu_path.as_ref()?;
                (path.menu.as_ref() == menu_name).then_some((path.order, pos, desc))
            })
            .collect();
        items.sort_by_key(|&(order, pos, _)| (order, pos));
        items.into_iter().map(|(_, _, desc)| desc).collect()
    }

    /// Return distinct top-level menu names in registration order.
    pub fn menu_names(&self) -> Vec<&str> {
        let mut names = Vec::new();
        for desc in self.all() {
            if let Some(path) = &desc.menu_path {
                let name = path.menu.as_ref();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }

    /// Fuzzy/ranked command-bar search over label, stable ID, group, and `search_keywords`.
    /// Lower rank is a better match (`0` = exact label match).
    pub fn search(&self, query: &str) -> Vec<(&ActionDescriptor, u8)> {
        let normalized = query.trim().to_lowercase().replace('_', " ");
        if normalized.is_empty() {
            return self.all().map(|desc| (desc, 0)).collect();
        }
        let mut ranked: Vec<(u8, usize, &ActionDescriptor)> = self
            .all()
            .enumerate()
            .filter_map(|(pos, desc)| {
                let rank = search_rank(&normalized, desc)?;
                Some((rank, pos, desc))
            })
            .collect();
        ranked.sort_by_key(|&(rank, pos, _)| (rank, pos));
        ranked
            .into_iter()
            .map(|(rank, _, desc)| (desc, rank))
            .collect()
    }
}

fn validate_extension_id(ext_id: &str) -> Result<(), RegistryError> {
    if ext_id.is_empty()
        || !ext_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(RegistryError::InvalidExtensionId(ext_id.to_owned()));
    }
    Ok(())
}

fn is_valid_command_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        && !segment.starts_with('.')
        && !segment.ends_with('.')
        && !segment.contains("..")
}

fn validate_trigger_list_unique(
    scope: ActionScope,
    id: &ActionId,
    triggers: &[ActionTrigger],
) -> Result<(), RegistryError> {
    for (index, trigger) in triggers.iter().enumerate() {
        if triggers[..index]
            .iter()
            .any(|earlier| earlier.overlaps(trigger))
        {
            return Err(RegistryError::TriggerConflict(TriggerConflict {
                scope,
                first: id.clone(),
                second: id.clone(),
                trigger: *trigger,
            }));
        }
    }
    Ok(())
}

fn detect_conflicts_with(
    entries: &BTreeMap<ActionId, ActionDescriptor>,
    order: &[ActionId],
    overrides: &BTreeMap<ActionId, Vec<ActionTrigger>>,
) -> Vec<TriggerConflict> {
    let mut conflicts = Vec::new();
    for scope in ActionScope::ALL {
        let scoped: Vec<&ActionDescriptor> = order
            .iter()
            .filter_map(|id| entries.get(id))
            .filter(|desc| desc.scope == scope)
            .collect();
        for (i, first) in scoped.iter().enumerate() {
            let first_triggers = overrides
                .get(&first.id)
                .map_or(first.default_triggers.as_slice(), Vec::as_slice);
            for (t_idx, a) in first_triggers.iter().enumerate() {
                if first_triggers[..t_idx].iter().any(|prev| prev.overlaps(a)) {
                    conflicts.push(TriggerConflict {
                        scope,
                        first: first.id.clone(),
                        second: first.id.clone(),
                        trigger: *a,
                    });
                }
            }
            for second in &scoped[i + 1..] {
                let second_triggers = overrides
                    .get(&second.id)
                    .map_or(second.default_triggers.as_slice(), Vec::as_slice);
                for b in second_triggers {
                    if first_triggers.iter().any(|a| a.overlaps(b)) {
                        conflicts.push(TriggerConflict {
                            scope,
                            first: first.id.clone(),
                            second: second.id.clone(),
                            trigger: *b,
                        });
                    }
                }
            }
        }
    }
    conflicts
}

fn match_rank(query: &str, candidate: &str) -> Option<u8> {
    if candidate == query {
        return Some(0);
    }
    if candidate.starts_with(query) {
        return Some(1);
    }
    if candidate.contains(query) {
        return Some(2);
    }
    if query
        .split_whitespace()
        .all(|word| candidate.contains(word))
    {
        return Some(3);
    }
    let mut chars = candidate.chars();
    query
        .chars()
        .filter(|c| !c.is_whitespace())
        .all(|wanted| chars.any(|letter| letter == wanted))
        .then_some(4)
}

fn search_rank(query: &str, desc: &ActionDescriptor) -> Option<u8> {
    let label = match_rank(query, &desc.label.to_lowercase());
    let id = match_rank(query, &desc.id.as_str().replace(['_', '.'], " "))
        .map(|rank| rank.saturating_add(1));
    let keywords = desc.search_keywords.iter().filter_map(|keyword| {
        match_rank(query, &keyword.to_lowercase()).map(|rank| rank.saturating_add(1))
    });
    let group = match_rank(query, &desc.group.to_lowercase()).map(|rank| rank.saturating_add(2));
    label
        .into_iter()
        .chain(id)
        .chain(keywords)
        .chain(group)
        .min()
}

fn evaluate_availability(desc: &ActionDescriptor, ctx: &ActionContext) -> ActionAvailability {
    if let ActionHandlerKind::Extension { extension_id, .. } = &desc.handler {
        if !ctx.enabled_extensions.contains(extension_id) {
            return ActionAvailability::Hidden;
        }
    }
    if !desc.works_without_project && !ctx.project_open {
        return ActionAvailability::disabled("Open a project to use this command.");
    }
    match &desc.handler {
        ActionHandlerKind::App(action) => evaluate_app_availability(*action, ctx),
        ActionHandlerKind::Workbench(wb) => evaluate_workbench_availability(*wb, ctx),
        ActionHandlerKind::Extension { .. } => {
            if ctx.modal_open && desc.scope != ActionScope::Modal {
                ActionAvailability::disabled("Close the active dialog first.")
            } else {
                ActionAvailability::Enabled
            }
        }
    }
}

fn evaluate_app_availability(action: AppAction, ctx: &ActionContext) -> ActionAvailability {
    use AppAction as A;
    if matches!(action, A::OpenCommandBar | A::KeyboardShortcuts) {
        return ActionAvailability::Enabled;
    }
    if matches!(action, A::SetNotesTool(_)) {
        return if ctx.notes_tools_active {
            ActionAvailability::Enabled
        } else {
            ActionAvailability::disabled("Focus the piano roll to use this command.")
        };
    }
    if ctx.recording_active && !matches!(action, A::PlayStop | A::StopOrHome | A::ToggleLoop) {
        return ActionAvailability::disabled("Stop recording to use this command.");
    }
    if ctx.job_busy
        && !matches!(
            action,
            A::ZoomIn
                | A::ZoomOut
                | A::ZoomFit
                | A::GridFiner
                | A::GridCoarser
                | A::ToggleAdaptiveGrid
                | A::ToggleSnap
                | A::ToggleLoop
                | A::PreviewVolumeUp
                | A::PreviewVolumeDown
                | A::ResetPreviewVolume
                | A::MutePreview
        )
    {
        return ActionAvailability::disabled("Another project operation is in progress.");
    }
    match action {
        A::Undo => {
            if ctx.editor_busy {
                ActionAvailability::disabled("Finish the active drag first.")
            } else if ctx.can_undo {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Nothing to undo.")
            }
        }
        A::Redo => {
            if ctx.editor_busy {
                ActionAvailability::disabled("Finish the active drag first.")
            } else if ctx.can_redo {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Nothing to redo.")
            }
        }
        A::SelectAll => {
            if ctx.has_track_selection || ctx.has_clips || ctx.has_note_clips {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Nothing to select.")
            }
        }
        A::Escape => {
            if ctx.editor_busy
                || ctx.modal_open
                || ctx.peek_open
                || ctx.has_clip_selection
                || ctx.has_track_selection
                || ctx.has_note_selection
                || ctx.can_page_back
            {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Nothing to cancel or clear.")
            }
        }
        A::SelectClipPrev { .. }
        | A::SelectClipNext { .. }
        | A::SelectTrackAbove
        | A::SelectTrackBelow => {
            if ctx.has_clips {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("No clips in project.")
            }
        }
        A::DeleteSelection => {
            if ctx.editor_busy {
                ActionAvailability::disabled("Finish the active drag first.")
            } else if ctx.has_clip_selection || ctx.has_track_selection || ctx.has_note_selection {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Select something to edit first.")
            }
        }
        A::DuplicateSelection => {
            if ctx.editor_busy {
                ActionAvailability::disabled("Finish the active drag first.")
            } else if ctx.has_clip_selection || ctx.has_note_selection {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Select something to edit first.")
            }
        }
        A::SplitAtPlayStart => {
            if ctx.editor_busy {
                ActionAvailability::disabled("Finish the active drag first.")
            } else if ctx.can_split {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Place the start marker inside a selected clip.")
            }
        }
        A::NudgeLeft { .. } | A::NudgeRight { .. } => {
            if ctx.editor_busy {
                ActionAvailability::disabled("Finish the active drag first.")
            } else if ctx.has_clip_selection || ctx.has_note_selection {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Select something to edit first.")
            }
        }
        A::AddAudioTrack => {
            if ctx.editor_busy {
                ActionAvailability::disabled("Finish the active drag first.")
            } else {
                ActionAvailability::Enabled
            }
        }
        A::MoveTrackUp => {
            if !ctx.editor_busy && ctx.can_move_track_up {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Cannot move the selected track up.")
            }
        }
        A::MoveTrackDown => {
            if !ctx.editor_busy && ctx.can_move_track_down {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Cannot move the selected track down.")
            }
        }
        A::PlayStop | A::StopOrHome => {
            if ctx.audio_running {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Audio is not running.")
            }
        }
        A::ExportAudio => {
            if ctx.export_busy {
                ActionAvailability::disabled("An export is in progress.")
            } else {
                ActionAvailability::Enabled
            }
        }
        A::ToggleLoop
        | A::ZoomIn
        | A::ZoomOut
        | A::ZoomFit
        | A::GridFiner
        | A::GridCoarser
        | A::ToggleAdaptiveGrid
        | A::ToggleSnap
        | A::NewProject
        | A::OpenProject
        | A::SaveProject
        | A::ImportAudio
        | A::ProjectSettings
        | A::PreviewVolumeUp
        | A::PreviewVolumeDown
        | A::ResetPreviewVolume
        | A::MutePreview
        | A::SetNotesTool(_)
        | A::OpenCommandBar
        | A::KeyboardShortcuts => ActionAvailability::Enabled,
    }
}

fn evaluate_workbench_availability(wb: WorkbenchAction, ctx: &ActionContext) -> ActionAvailability {
    use WorkbenchAction as W;
    match wb {
        W::AddProjectMedia => {
            if ctx.job_busy {
                ActionAvailability::disabled("Another project operation is in progress.")
            } else {
                ActionAvailability::Enabled
            }
        }
        W::CustomizeTools => {
            if ctx.notes_dock_open {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Open a note clip to customize its tools.")
            }
        }
        W::RestartAudio => {
            if ctx.can_restart_audio {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Audio output cannot be restarted right now.")
            }
        }
        W::PageBack => {
            if ctx.can_page_back {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("No previous page in navigation history.")
            }
        }
        W::PageForward => {
            if ctx.can_page_forward {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("No forward page in navigation history.")
            }
        }
        W::TogglePeek => {
            if ctx.peek_open || ctx.has_peek_target {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("Select a clip, track, or device to peek.")
            }
        }
        W::LauncherReturnToArranger => {
            if ctx.launcher_has_active_clips {
                ActionAvailability::Enabled
            } else {
                ActionAvailability::disabled("All tracks are already following the arranger.")
            }
        }
        W::AddNoteClip
        | W::Quit
        | W::ToggleFollow
        | W::ToggleBrowser
        | W::ToggleInspector
        | W::Tempo
        | W::SelectToolPointer
        | W::SelectToolRange
        | W::SelectToolDraw
        | W::SelectToolErase
        | W::SelectToolSlice
        | W::ToggleEditLayout
        | W::OpenPreferences
        | W::OpenThemeSettings
        | W::OpenExtensions => ActionAvailability::Enabled,
    }
}

fn evaluate_checked(desc: &ActionDescriptor, ctx: &ActionContext) -> Option<bool> {
    if !desc.toggle {
        return None;
    }
    match &desc.handler {
        ActionHandlerKind::App(AppAction::ToggleAdaptiveGrid) => Some(ctx.adaptive_grid),
        ActionHandlerKind::App(AppAction::ToggleSnap) => Some(ctx.snap),
        ActionHandlerKind::App(AppAction::ToggleLoop) => Some(ctx.looping),
        ActionHandlerKind::App(AppAction::SetNotesTool(tool)) => {
            ctx.active_notes_tool.map(|active| active == *tool)
        }
        ActionHandlerKind::Workbench(WorkbenchAction::ToggleFollow) => Some(ctx.follow),
        ActionHandlerKind::Workbench(WorkbenchAction::ToggleBrowser) => Some(ctx.browser_open),
        ActionHandlerKind::Workbench(WorkbenchAction::ToggleInspector) => Some(ctx.inspector_open),
        ActionHandlerKind::Workbench(WorkbenchAction::ToggleEditLayout) => Some(ctx.edit_layout),
        ActionHandlerKind::Workbench(WorkbenchAction::TogglePeek) => Some(ctx.peek_open),
        ActionHandlerKind::Workbench(WorkbenchAction::SelectToolPointer) => ctx
            .active_arrangement_tool
            .map(|t| t == ArrangementTool::Pointer),
        ActionHandlerKind::Workbench(WorkbenchAction::SelectToolRange) => ctx
            .active_arrangement_tool
            .map(|t| t == ArrangementTool::Range),
        ActionHandlerKind::Workbench(WorkbenchAction::SelectToolDraw) => ctx
            .active_arrangement_tool
            .map(|t| t == ArrangementTool::Draw),
        ActionHandlerKind::Workbench(WorkbenchAction::SelectToolErase) => ctx
            .active_arrangement_tool
            .map(|t| t == ArrangementTool::Erase),
        ActionHandlerKind::Workbench(WorkbenchAction::SelectToolSlice) => ctx
            .active_arrangement_tool
            .map(|t| t == ArrangementTool::Slice),
        _ => None,
    }
}

fn legacy_triggers_for(action: AppAction) -> Vec<ActionTrigger> {
    BINDINGS
        .iter()
        .filter(|binding| binding.action == action)
        .filter_map(|binding| ActionChord::from_binding(*binding).map(ActionTrigger::Key))
        .collect()
}

fn builtin_app_meta(
    action: AppAction,
) -> (
    &'static str,
    &'static str,
    ActionScope,
    Option<MenuPath>,
    &'static [&'static str],
    bool,
) {
    use AppAction as A;
    match action {
        A::Undo => (
            "Undo",
            "Edit",
            ActionScope::Global,
            Some(MenuPath::top("Edit", 10, false)),
            &["revert", "history"],
            false,
        ),
        A::Redo => (
            "Redo",
            "Edit",
            ActionScope::Global,
            Some(MenuPath::top("Edit", 20, true)),
            &["history"],
            false,
        ),
        A::SelectAll => (
            "Select all",
            "Edit",
            ActionScope::Global,
            Some(MenuPath::top("Edit", 30, false)),
            &["selection"],
            false,
        ),
        A::Escape => (
            "Clear selection or cancel edit",
            "Edit",
            ActionScope::Global,
            None,
            &["cancel", "dismiss", "deselect", "pop"],
            false,
        ),
        A::SelectClipPrev { extend: false } => (
            "Select previous clip",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["navigate"],
            false,
        ),
        A::SelectClipPrev { extend: true } => (
            "Extend selection to previous clip",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["navigate", "range"],
            false,
        ),
        A::SelectClipNext { extend: false } => (
            "Select next clip",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["navigate"],
            false,
        ),
        A::SelectClipNext { extend: true } => (
            "Extend selection to next clip",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["navigate", "range"],
            false,
        ),
        A::SelectTrackAbove => (
            "Select track above",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["navigate"],
            false,
        ),
        A::SelectTrackBelow => (
            "Select track below",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["navigate"],
            false,
        ),
        A::DeleteSelection => (
            "Delete",
            "Edit",
            ActionScope::Global,
            Some(MenuPath::top("Edit", 60, true)),
            &["remove", "erase"],
            false,
        ),
        A::DuplicateSelection => (
            "Duplicate",
            "Edit",
            ActionScope::Global,
            Some(MenuPath::top("Edit", 40, false)),
            &["copy", "clone"],
            false,
        ),
        A::SplitAtPlayStart => (
            "Split at start marker",
            "Edit",
            ActionScope::Arrangement,
            Some(MenuPath::top("Edit", 50, false)),
            &["slice", "cut"],
            false,
        ),
        A::NudgeLeft { fine: false } => (
            "Nudge left",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["move", "shift"],
            false,
        ),
        A::NudgeLeft { fine: true } => (
            "Nudge left (fine)",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["move", "shift", "micro"],
            false,
        ),
        A::NudgeRight { fine: false } => (
            "Nudge right",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["move", "shift"],
            false,
        ),
        A::NudgeRight { fine: true } => (
            "Nudge right (fine)",
            "Edit",
            ActionScope::Arrangement,
            None,
            &["move", "shift", "micro"],
            false,
        ),
        A::AddAudioTrack => (
            "Audio track",
            "Add",
            ActionScope::Global,
            Some(MenuPath::top("Add", 10, false)),
            &["new track", "create track"],
            false,
        ),
        A::MoveTrackUp => (
            "Move track up",
            "Edit",
            ActionScope::Arrangement,
            Some(MenuPath::top("Edit", 70, false)),
            &["reorder"],
            false,
        ),
        A::MoveTrackDown => (
            "Move track down",
            "Edit",
            ActionScope::Arrangement,
            Some(MenuPath::top("Edit", 80, false)),
            &["reorder"],
            false,
        ),
        A::PlayStop => (
            "Play / Stop",
            "Transport",
            ActionScope::Global,
            None,
            &["playback", "transport", "start", "pause"],
            false,
        ),
        A::StopOrHome => (
            "Stop or return to start",
            "Transport",
            ActionScope::Global,
            None,
            &["rewind", "home", "transport"],
            false,
        ),
        A::ToggleLoop => (
            "Loop",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 100, true)),
            &["cycle", "repeat", "transport"],
            true,
        ),
        A::ZoomIn => (
            "Zoom in",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 20, false)),
            &["magnify", "timeline"],
            false,
        ),
        A::ZoomOut => (
            "Zoom out",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 30, false)),
            &["shrink", "timeline"],
            false,
        ),
        A::ZoomFit => (
            "Zoom to fit",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 40, true)),
            &["fit", "overview", "timeline"],
            false,
        ),
        A::GridFiner => (
            "Finer grid",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 50, false)),
            &["snap", "division"],
            false,
        ),
        A::GridCoarser => (
            "Coarser grid",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 60, false)),
            &["snap", "division"],
            false,
        ),
        A::ToggleAdaptiveGrid => (
            "Adaptive grid",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 70, true)),
            &["grid", "auto"],
            true,
        ),
        A::ToggleSnap => (
            "Snap to grid",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 80, false)),
            &["quantize", "magnet"],
            true,
        ),
        A::NewProject => (
            "New project\u{2026}",
            "File",
            ActionScope::Global,
            Some(MenuPath::top("File", 10, false)),
            &["create"],
            false,
        ),
        A::OpenProject => (
            "Open project\u{2026}",
            "File",
            ActionScope::Global,
            Some(MenuPath::top("File", 20, true)),
            &["load"],
            false,
        ),
        A::SaveProject => (
            "Save",
            "File",
            ActionScope::Global,
            Some(MenuPath::top("File", 30, true)),
            &["write", "persist"],
            false,
        ),
        A::ImportAudio => (
            "Import audio\u{2026}",
            "File",
            ActionScope::Global,
            Some(MenuPath::top("File", 40, false)),
            &["wav", "sample"],
            false,
        ),
        A::ExportAudio => (
            "Export audio\u{2026}",
            "File",
            ActionScope::Global,
            Some(MenuPath::top("File", 50, false)),
            &["bounce", "render", "mixdown"],
            false,
        ),
        A::ProjectSettings => (
            "Project Settings\u{2026}",
            "File",
            ActionScope::Global,
            Some(MenuPath::top("File", 70, true)),
            &["fade", "fades", "edge fade"],
            false,
        ),
        A::PreviewVolumeUp => (
            "Preview Volume Up",
            "Browser",
            ActionScope::Global,
            None,
            &["audition", "louder"],
            false,
        ),
        A::PreviewVolumeDown => (
            "Preview Volume Down",
            "Browser",
            ActionScope::Global,
            None,
            &["audition", "quieter"],
            false,
        ),
        A::ResetPreviewVolume => (
            "Reset Preview Volume",
            "Browser",
            ActionScope::Global,
            None,
            &["audition", "unity"],
            false,
        ),
        A::MutePreview => (
            "Mute Preview",
            "Browser",
            ActionScope::Global,
            None,
            &["audition", "silence"],
            false,
        ),
        A::SetNotesTool(NotesTool::Select) => (
            "Tool: Select",
            "Piano Roll",
            ActionScope::PianoRoll,
            None,
            &["notes", "pointer"],
            true,
        ),
        A::SetNotesTool(NotesTool::Draw) => (
            "Tool: Draw",
            "Piano Roll",
            ActionScope::PianoRoll,
            None,
            &["notes", "pencil", "pen"],
            true,
        ),
        A::SetNotesTool(NotesTool::Erase) => (
            "Tool: Erase",
            "Piano Roll",
            ActionScope::PianoRoll,
            None,
            &["notes", "eraser"],
            true,
        ),
        A::OpenCommandBar => (
            "Command Bar\u{2026}",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 10, true)),
            &["palette", "search", "commands"],
            false,
        ),
        A::KeyboardShortcuts => (
            "Keyboard Shortcuts\u{2026}",
            "View",
            ActionScope::Global,
            Some(MenuPath::top("View", 142, false)),
            &["shortcuts", "keybindings", "hotkeys", "keymap"],
            false,
        ),
    }
}

struct WorkbenchSpec {
    id: &'static str,
    label: &'static str,
    group: &'static str,
    scope: ActionScope,
    action: WorkbenchAction,
    triggers: Vec<ActionTrigger>,
    menu_path: Option<MenuPath>,
    keywords: &'static [&'static str],
    toggle: bool,
    works_without_project: bool,
}

impl WorkbenchSpec {
    fn into_descriptor(self) -> ActionDescriptor {
        ActionDescriptor {
            id: ActionId::builtin(self.id),
            label: Cow::Borrowed(self.label),
            group: Cow::Borrowed(self.group),
            scope: self.scope,
            handler: ActionHandlerKind::Workbench(self.action),
            default_triggers: self.triggers,
            menu_path: self.menu_path,
            search_keywords: self.keywords.iter().copied().map(Cow::Borrowed).collect(),
            capability: None,
            repeatable: false,
            pinnable: true,
            toggle: self.toggle,
            works_without_project: self.works_without_project,
            works_while_typing: false,
        }
    }
}

fn build_builtin_descriptors() -> Vec<ActionDescriptor> {
    let mut list = Vec::with_capacity(SHORTCUT_COMMANDS.len() + 24);

    for &(action, id) in SHORTCUT_COMMANDS {
        let (label, group, scope, menu_path, keywords, toggle) = builtin_app_meta(action);
        let mut default_triggers = legacy_triggers_for(action);
        if action == AppAction::KeyboardShortcuts && default_triggers.is_empty() {
            default_triggers.push(ActionTrigger::key(ActionChord::exact(
                ActionKey::K,
                true,
                true,
                false,
            )));
        }
        list.push(ActionDescriptor {
            id: ActionId::builtin(id),
            label: Cow::Borrowed(label),
            group: Cow::Borrowed(group),
            scope,
            handler: ActionHandlerKind::App(action),
            default_triggers,
            menu_path,
            search_keywords: keywords.iter().copied().map(Cow::Borrowed).collect(),
            capability: None,
            repeatable: action.repeats(),
            pinnable: true,
            toggle,
            works_without_project: action.works_without_project() || action.view_level(),
            works_while_typing: action.works_while_typing(),
        });
    }

    let workbench_specs = [
        WorkbenchSpec {
            id: "add_project_media",
            label: "Add Audio to Project Media\u{2026}",
            group: "File",
            scope: ActionScope::Global,
            action: WorkbenchAction::AddProjectMedia,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("File", 60, true)),
            keywords: &["media", "pool", "assets"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "add_note_clip",
            label: "Note clip",
            group: "Add",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::AddNoteClip,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Add", 20, false)),
            keywords: &["midi", "pattern", "phrase"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "quit",
            label: "Quit",
            group: "File",
            scope: ActionScope::Global,
            action: WorkbenchAction::Quit,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("File", 90, false)),
            keywords: &["exit", "close"],
            toggle: false,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "toggle_follow",
            label: "Follow playhead",
            group: "View",
            scope: ActionScope::Global,
            action: WorkbenchAction::ToggleFollow,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("View", 90, false)),
            keywords: &["scroll", "autoscroll", "playhead"],
            toggle: true,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "toggle_browser",
            label: "Browser",
            group: "View",
            scope: ActionScope::Global,
            action: WorkbenchAction::ToggleBrowser,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("View", 110, false)),
            keywords: &["library", "sidebar", "panel"],
            toggle: true,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "toggle_inspector",
            label: "Inspector",
            group: "View",
            scope: ActionScope::Global,
            action: WorkbenchAction::ToggleInspector,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("View", 120, true)),
            keywords: &["properties", "sidebar", "panel"],
            toggle: true,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "restart_audio",
            label: "Restart Audio Output",
            group: "View",
            scope: ActionScope::Global,
            action: WorkbenchAction::RestartAudio,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("View", 150, false)),
            keywords: &["audio", "engine", "device", "reset"],
            toggle: false,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "tempo",
            label: "Tempo",
            group: "Transport",
            scope: ActionScope::Global,
            action: WorkbenchAction::Tempo,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["bpm", "tempo", "speed"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "customize_tools",
            label: "Customize Tools\u{2026}",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            action: WorkbenchAction::CustomizeTools,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["toolbar", "notes"],
            toggle: false,
            works_without_project: true,
        },
        // PageStack back/forward: Ctrl/Cmd+[ & ] + mouse Back/Forward (leaves Alt+Left/Right for Nudge!)
        WorkbenchSpec {
            id: "page_back",
            label: "Navigate Back",
            group: "Navigation",
            scope: ActionScope::Global,
            action: WorkbenchAction::PageBack,
            triggers: vec![
                ActionTrigger::key(ActionChord::exact(
                    ActionKey::BracketLeft,
                    true,
                    false,
                    false,
                )),
                ActionTrigger::mouse(MouseButton::Back),
            ],
            menu_path: Some(MenuPath::top("View", 125, false)),
            keywords: &["back", "history", "page", "breadcrumb", "previous page"],
            toggle: false,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "page_forward",
            label: "Navigate Forward",
            group: "Navigation",
            scope: ActionScope::Global,
            action: WorkbenchAction::PageForward,
            triggers: vec![
                ActionTrigger::key(ActionChord::exact(
                    ActionKey::BracketRight,
                    true,
                    false,
                    false,
                )),
                ActionTrigger::mouse(MouseButton::Forward),
            ],
            menu_path: Some(MenuPath::top("View", 126, false)),
            keywords: &["forward", "history", "page", "breadcrumb", "next page"],
            toggle: false,
            works_without_project: true,
        },
        // Peek toggle: Alt+Enter (leaves P intact for PlayStop!)
        WorkbenchSpec {
            id: "toggle_peek",
            label: "Toggle Peek",
            group: "Navigation",
            scope: ActionScope::Global,
            action: WorkbenchAction::TogglePeek,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::Enter,
                false,
                false,
                true,
            ))],
            menu_path: Some(MenuPath::top("View", 127, true)),
            keywords: &["peek", "float", "quick view", "inspect"],
            toggle: true,
            works_without_project: false,
        },
        // Arrangement editing tools (1..5 in Arrangement scope; PianoRoll 1..3 remain in PianoRoll scope).
        WorkbenchSpec {
            id: "tool_pointer",
            label: "Tool: Pointer",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::SelectToolPointer,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::Digit1,
                false,
                false,
                false,
            ))],
            menu_path: None,
            keywords: &["pointer", "select", "arrow", "tool"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "tool_range",
            label: "Tool: Range",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::SelectToolRange,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::Digit2,
                false,
                false,
                false,
            ))],
            menu_path: None,
            keywords: &["range", "time selection", "marquee", "tool"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "tool_draw",
            label: "Tool: Draw",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::SelectToolDraw,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::Digit3,
                false,
                false,
                false,
            ))],
            menu_path: None,
            keywords: &["draw", "pen", "pencil", "tool"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "tool_erase",
            label: "Tool: Erase",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::SelectToolErase,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::Digit4,
                false,
                false,
                false,
            ))],
            menu_path: None,
            keywords: &["erase", "eraser", "delete", "tool"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "tool_slice",
            label: "Tool: Slice",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::SelectToolSlice,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::Digit5,
                false,
                false,
                false,
            ))],
            menu_path: None,
            keywords: &["slice", "knife", "cut", "split", "tool"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "launcher_return_to_arranger",
            label: "Return to Arranger",
            group: "Launcher",
            scope: ActionScope::Launcher,
            action: WorkbenchAction::LauncherReturnToArranger,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::A,
                true,
                true,
                false,
            ))],
            menu_path: None,
            keywords: &["back to arranger", "arranger", "launcher", "return"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "toggle_edit_layout",
            label: "Edit Layout",
            group: "View",
            scope: ActionScope::Global,
            action: WorkbenchAction::ToggleEditLayout,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::L,
                true,
                true,
                false,
            ))],
            menu_path: Some(MenuPath::top("View", 130, true)),
            keywords: &["layout", "dock", "handles", "panels", "customize"],
            toggle: true,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "open_preferences",
            label: "Preferences\u{2026}",
            group: "View",
            scope: ActionScope::Global,
            action: WorkbenchAction::OpenPreferences,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::Comma,
                true,
                false,
                false,
            ))],
            menu_path: Some(MenuPath::top("File", 75, true)),
            keywords: &[
                "settings",
                "preferences",
                "options",
                "config",
                "audio",
                "midi",
            ],
            toggle: false,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "open_theme_settings",
            label: "Theme & Appearance\u{2026}",
            group: "View",
            scope: ActionScope::Global,
            action: WorkbenchAction::OpenThemeSettings,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("View", 140, false)),
            keywords: &[
                "theme",
                "appearance",
                "colors",
                "day",
                "night",
                "meadow",
                "tide",
                "lch",
            ],
            toggle: false,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "open_extensions",
            label: "Extensions\u{2026}",
            group: "View",
            scope: ActionScope::Global,
            action: WorkbenchAction::OpenExtensions,
            triggers: vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::X,
                true,
                true,
                false,
            ))],
            menu_path: Some(MenuPath::top("View", 145, true)),
            keywords: &["extensions", "addons", "ui extensions", "sandbox", "themes"],
            toggle: false,
            works_without_project: true,
        },
    ];

    list.extend(
        workbench_specs
            .into_iter()
            .map(WorkbenchSpec::into_descriptor),
    );
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(primary: bool, shift: bool, alt: bool, mac: bool) -> Modifiers {
        Modifiers {
            shift,
            control: !mac && primary,
            alt,
            meta: mac && primary,
        }
    }

    #[test]
    fn preserves_all_45_legacy_shortcut_command_ids_and_round_trips_shortcuts() {
        let registry = ActionRegistry::builtins();
        assert_eq!(SHORTCUT_COMMANDS.len(), 45);
        for &(app_action, legacy_id) in SHORTCUT_COMMANDS {
            let id = ActionId::builtin(legacy_id);
            let desc = registry
                .get(&id)
                .unwrap_or_else(|| panic!("missing legacy shortcut command {legacy_id}"));
            assert_eq!(desc.id.as_str(), legacy_id);
            assert_eq!(desc.handler, ActionHandlerKind::App(app_action));
            assert_eq!(
                registry
                    .get_by_app_action(app_action)
                    .map(|d| d.id.as_str()),
                Some(legacy_id)
            );
            assert!(!desc.label.is_empty());
            assert!(!desc.group.is_empty());

            // Verify every default keyboard trigger round-trips via Display/FromStr.
            for trigger in &desc.default_triggers {
                let text = trigger.to_string();
                let parsed: ActionTrigger = text
                    .parse()
                    .unwrap_or_else(|_| panic!("failed to parse {text} for {legacy_id}"));
                assert!(
                    trigger.overlaps(&parsed),
                    "trigger {trigger:?} failed round-trip via {text:?}"
                );
            }
        }
    }

    #[test]
    fn legacy_keymap_overrides_apply_cleanly_to_registry() {
        let mut registry = ActionRegistry::builtins();
        let custom = Keymap::new(vec![
            (
                AppAction::PlayStop,
                vec!["J".parse().unwrap(), "Primary+Shift+J".parse().unwrap()],
            ),
            (AppAction::Undo, vec![]),
        ])
        .unwrap();

        registry.apply_legacy_keymap(&custom).unwrap();
        assert!(registry.detect_conflicts().is_empty());
        let scopes = [ActionScope::Arrangement, ActionScope::Global];
        assert_eq!(
            registry.resolve_key(
                ActionKey::J,
                mods(false, false, false, false),
                &scopes,
                false,
                false
            ),
            Some(&ActionId::builtin("play_stop"))
        );
        assert_eq!(
            registry.resolve_key(
                ActionKey::P,
                mods(false, false, false, false),
                &scopes,
                false,
                false
            ),
            None
        );
        assert_eq!(
            registry.resolve_key(
                ActionKey::Z,
                mods(true, false, false, false),
                &scopes,
                false,
                false
            ),
            None
        );
    }

    #[test]
    fn zero_shortcut_collisions_within_any_scope_and_g2_conflicts_resolved() {
        let registry = ActionRegistry::builtins();
        let conflicts = registry.detect_conflicts();
        assert!(
            conflicts.is_empty(),
            "unexpected builtin trigger conflicts: {conflicts:?}"
        );

        let arranger_scopes = ActionScope::scope_chain(ActionScope::Arrangement);
        for mac in [false, true] {
            // G2: P stays PlayStop, Alt+Left/Right stay Nudge.
            assert_eq!(
                registry.resolve_key(
                    ActionKey::P,
                    mods(false, false, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("play_stop"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::Space,
                    mods(false, false, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("play_stop"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::Left,
                    mods(false, false, true, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("nudge_left"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::Right,
                    mods(false, false, true, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("nudge_right"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::Left,
                    mods(false, true, true, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("nudge_left_fine"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::Right,
                    mods(false, true, true, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("nudge_right_fine"))
            );

            assert_eq!(
                registry.resolve_key(
                    ActionKey::BracketLeft,
                    mods(true, false, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("page_back"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::BracketRight,
                    mods(true, false, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("page_forward"))
            );
            assert_eq!(
                registry.resolve_mouse(
                    MouseButton::Back,
                    mods(false, false, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("page_back"))
            );
            assert_eq!(
                registry.resolve_mouse(
                    MouseButton::Forward,
                    mods(false, false, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("page_forward"))
            );

            assert_eq!(
                registry.resolve_key(
                    ActionKey::Enter,
                    mods(false, false, true, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("toggle_peek"))
            );

            assert_eq!(
                registry.resolve_key(
                    ActionKey::Comma,
                    mods(true, false, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("open_preferences"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::Comma,
                    mods(false, false, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("grid_finer"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::L,
                    mods(true, true, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("toggle_edit_layout"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::K,
                    mods(true, true, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("keyboard_shortcuts"))
            );
            assert_eq!(
                registry.resolve_key(
                    ActionKey::X,
                    mods(true, true, false, mac),
                    &arranger_scopes,
                    mac,
                    false
                ),
                Some(&ActionId::builtin("open_extensions"))
            );
        }

        assert_eq!(
            registry.primary_shortcut_label(&ActionId::builtin("page_back"), false),
            Some("Ctrl+[".to_owned())
        );
        assert_eq!(
            registry.primary_shortcut_label(&ActionId::builtin("page_back"), true),
            Some("Cmd+[".to_owned())
        );
        assert_eq!(
            registry.primary_shortcut_label(&ActionId::builtin("toggle_peek"), false),
            Some("Alt+Enter".to_owned())
        );
        assert_eq!(
            registry.primary_shortcut_label(&ActionId::builtin("toggle_peek"), true),
            Some("Opt+Enter".to_owned())
        );
    }

    #[test]
    fn scope_precedence_resolves_focused_editor_before_container_and_global() {
        let registry = ActionRegistry::builtins();
        let plain = mods(false, false, false, false);

        // Arrangement focused: 1..5 map to Pointer/Range/Draw/Erase/Slice.
        let arrangement = ActionScope::scope_chain(ActionScope::Arrangement);
        assert_eq!(
            registry.resolve_key(ActionKey::Digit1, plain, &arrangement, false, false),
            Some(&ActionId::builtin("tool_pointer"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Digit2, plain, &arrangement, false, false),
            Some(&ActionId::builtin("tool_range"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Digit3, plain, &arrangement, false, false),
            Some(&ActionId::builtin("tool_draw"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Digit4, plain, &arrangement, false, false),
            Some(&ActionId::builtin("tool_erase"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Digit5, plain, &arrangement, false, false),
            Some(&ActionId::builtin("tool_slice"))
        );

        // PianoRoll focused inside Arrangement: 1..3 resolve to PianoRoll tools, while 4..5 fall through to Arrangement, and Space falls through to Global.
        let nested =
            ActionScope::nested_scope_chain(ActionScope::PianoRoll, ActionScope::Arrangement);
        assert_eq!(
            registry.resolve_key(ActionKey::Digit1, plain, &nested, false, false),
            Some(&ActionId::builtin("notes_tool_select"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Digit2, plain, &nested, false, false),
            Some(&ActionId::builtin("notes_tool_draw"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Digit3, plain, &nested, false, false),
            Some(&ActionId::builtin("notes_tool_erase"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Digit4, plain, &nested, false, false),
            Some(&ActionId::builtin("tool_erase"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Space, plain, &nested, false, false),
            Some(&ActionId::builtin("play_stop"))
        );

        // Launcher scope: Primary+Shift+A resolves to launcher_return_to_arranger, Primary+A still resolves to Global select_all.
        let launcher = ActionScope::scope_chain(ActionScope::Launcher);
        assert_eq!(
            registry.resolve_key(
                ActionKey::A,
                mods(true, true, false, false),
                &launcher,
                false,
                false
            ),
            Some(&ActionId::builtin("launcher_return_to_arranger"))
        );
        assert_eq!(
            registry.resolve_key(
                ActionKey::A,
                mods(true, false, false, false),
                &launcher,
                false,
                false
            ),
            Some(&ActionId::builtin("select_all"))
        );

        // Text focus blocks everything except works_while_typing (open_command_bar).
        assert_eq!(
            registry.resolve_key(
                ActionKey::K,
                mods(true, false, false, false),
                &arrangement,
                false,
                true
            ),
            Some(&ActionId::builtin("open_command_bar"))
        );
        assert_eq!(
            registry.resolve_key(ActionKey::P, plain, &arrangement, false, true),
            None
        );
    }

    #[test]
    fn extension_register_and_unregister_lifecycle_is_clean_and_atomic() {
        let mut registry = ActionRegistry::builtins();
        let baseline = registry.len();

        let mut ext_action = ActionDescriptor::extension(
            "acme_meters",
            "reset_peaks",
            "Reset Meter Peaks",
            "Meters",
            ActionScope::Mixer,
        );
        ext_action.default_triggers = vec![ActionTrigger::key(ActionChord::exact(
            ActionKey::R,
            false,
            true,
            true,
        ))];
        ext_action.menu_path = Some(MenuPath::sub("View", "Extensions", 200, false));
        ext_action.search_keywords = vec![Cow::Borrowed("peaks"), Cow::Borrowed("meters")];

        registry
            .register_extension_action("acme_meters", ext_action.clone())
            .unwrap();
        assert_eq!(registry.len(), baseline + 1);
        assert_eq!(registry.extension_actions("acme_meters").len(), 1);

        let ext_id = ActionId::extension("acme_meters", "reset_peaks");
        assert!(ext_id.is_extension());
        assert_eq!(ext_id.extension_id(), Some("acme_meters"));

        // Searchable, menu-listed, and resolvable in Mixer scope.
        let hits = registry.search("peaks");
        assert!(hits.iter().any(|(desc, _)| desc.id == ext_id));
        assert!(registry
            .menu_items("View")
            .iter()
            .any(|desc| desc.id == ext_id));
        let mixer_scopes = ActionScope::scope_chain(ActionScope::Mixer);
        assert_eq!(
            registry.resolve_key(
                ActionKey::R,
                mods(false, true, true, false),
                &mixer_scopes,
                false,
                false
            ),
            Some(&ext_id)
        );

        assert!(matches!(
            registry.register_extension_action("acme_meters", ext_action),
            Err(RegistryError::DuplicateAction(_))
        ));

        let mut colliding = ActionDescriptor::extension(
            "other_ext",
            "steal_key",
            "Steal Key",
            "Other",
            ActionScope::Mixer,
        );
        colliding.default_triggers = vec![ActionTrigger::key(ActionChord::exact(
            ActionKey::R,
            false,
            true,
            true,
        ))];
        assert!(matches!(
            registry.register_extension_action("other_ext", colliding),
            Err(RegistryError::TriggerConflict(TriggerConflict {
                scope: ActionScope::Mixer,
                ..
            }))
        ));

        let bad = ActionDescriptor::extension("acme.bad", "cmd", "Bad", "Ext", ActionScope::Global);
        assert!(matches!(
            registry.register_extension_action("acme.bad", bad),
            Err(RegistryError::InvalidExtensionId(_))
        ));
        let wrong_owner =
            ActionDescriptor::extension("other_ext", "cmd", "Wrong", "Ext", ActionScope::Global);
        assert!(matches!(
            registry.register_extension_action("acme_meters", wrong_owner),
            Err(RegistryError::InvalidActionId(_))
        ));

        // Batch registration rolls back completely on intra-batch collision.
        let mut batch_a = ActionDescriptor::extension(
            "batch_ext",
            "first",
            "Batch First",
            "Batch",
            ActionScope::Graph,
        );
        batch_a.default_triggers = vec![ActionTrigger::key(ActionChord::exact(
            ActionKey::G,
            true,
            true,
            false,
        ))];
        let mut batch_b = ActionDescriptor::extension(
            "batch_ext",
            "second",
            "Batch Second",
            "Batch",
            ActionScope::Graph,
        );
        batch_b.default_triggers = batch_a.default_triggers.clone();
        assert!(matches!(
            registry.register_extension_actions("batch_ext", vec![batch_a, batch_b]),
            Err(RegistryError::TriggerConflict(_))
        ));
        assert!(registry.extension_actions("batch_ext").is_empty());

        // Custom user trigger override gets cleaned up on unregister too.
        registry
            .set_user_triggers(
                &ext_id,
                vec![ActionTrigger::key(ActionChord::exact(
                    ActionKey::M,
                    true,
                    true,
                    false,
                ))],
            )
            .unwrap();
        assert_eq!(registry.unregister_extension_actions("acme_meters"), 1);
        assert_eq!(registry.len(), baseline);
        assert!(registry.get(&ext_id).is_none());
        assert!(registry.extension_actions("acme_meters").is_empty());
        assert_eq!(
            registry.resolve_key(
                ActionKey::M,
                mods(true, true, false, false),
                &mixer_scopes,
                false,
                false
            ),
            None
        );
        assert_eq!(registry.unregister_extension_actions("acme_meters"), 0);
    }

    #[test]
    fn action_query_evaluates_availability_checked_menu_and_keywords() {
        let registry = ActionRegistry::builtins();
        let closed = ActionContext::default();

        // Project-scoped action disabled when no project open.
        let undo = registry.query(&ActionId::builtin("undo"), &closed).unwrap();
        assert!(!undo.availability.is_enabled());
        assert_eq!(
            undo.availability.disabled_reason(),
            Some("Open a project to use this command.")
        );
        assert_eq!(
            undo.menu_path.as_ref().map(|m| m.menu.as_ref()),
            Some("Edit")
        );

        // Window-level overlay action stays enabled even without a project.
        let prefs = registry
            .query(&ActionId::builtin("open_preferences"), &closed)
            .unwrap();
        assert!(prefs.availability.is_enabled());
        assert!(prefs.search_keywords.iter().any(|k| k == "settings"));

        // Toggle checked state reflects ActionContext.
        let open = ActionContext {
            project_open: true,
            edit_layout: true,
            can_page_back: true,
            active_arrangement_tool: Some(ArrangementTool::Range),
            ..ActionContext::default()
        };
        let edit_layout = registry
            .query(&ActionId::builtin("toggle_edit_layout"), &open)
            .unwrap();
        assert!(edit_layout.availability.is_enabled());
        assert_eq!(edit_layout.checked, Some(true));

        let range_tool = registry
            .query(&ActionId::builtin("tool_range"), &open)
            .unwrap();
        assert_eq!(range_tool.checked, Some(true));
        let pointer_tool = registry
            .query(&ActionId::builtin("tool_pointer"), &open)
            .unwrap();
        assert_eq!(pointer_tool.checked, Some(false));

        let page_back = registry
            .query(&ActionId::builtin("page_back"), &open)
            .unwrap();
        assert!(page_back.availability.is_enabled());
        let page_fwd = registry
            .query(&ActionId::builtin("page_forward"), &open)
            .unwrap();
        assert!(!page_fwd.availability.is_enabled());
    }

    #[test]
    fn resolve_event_respects_repeat_and_rejects_releases() {
        let registry = ActionRegistry::builtins();
        let scopes = ActionScope::scope_chain(ActionScope::Arrangement);

        let undo_repeat = Event::Key {
            key: Key::Z,
            pressed: true,
            repeat: true,
            modifiers: mods(true, false, false, false),
        };
        assert_eq!(
            registry.resolve_event(&undo_repeat, &scopes, false, false),
            Some(&ActionId::builtin("undo"))
        );

        let play_repeat = Event::Key {
            key: Key::P,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::default(),
        };
        assert_eq!(
            registry.resolve_event(&play_repeat, &scopes, false, false),
            None
        );

        let play_release = Event::Key {
            key: Key::P,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::default(),
        };
        assert_eq!(
            registry.resolve_event(&play_release, &scopes, false, false),
            None
        );
    }

    #[test]
    fn trigger_strings_round_trip_brackets_and_mouse_buttons() {
        for (input, canonical) in [
            ("Primary+BracketLeft", "Primary+BracketLeft"),
            ("Primary+[", "Primary+BracketLeft"),
            ("Primary+BracketRight", "Primary+BracketRight"),
            ("Primary+]", "Primary+BracketRight"),
            ("Alt+Enter", "Alt+Enter"),
            ("MouseBack", "MouseBack"),
            ("MouseForward", "MouseForward"),
            ("Primary+Shift+F12", "Primary+Shift+F12"),
        ] {
            let parsed: ActionTrigger = input.parse().unwrap();
            assert_eq!(parsed.to_string(), canonical);
            assert_eq!(canonical.parse::<ActionTrigger>().unwrap(), parsed);
        }
        assert!("Primary+Primary+A".parse::<ActionTrigger>().is_err());
        assert!("Other(123)".parse::<ActionTrigger>().is_err());
    }

    #[test]
    fn extension_availability_is_hidden_unless_enabled_extensions_contains_id() {
        let mut registry = ActionRegistry::builtins();
        let desc = ActionDescriptor::extension(
            "acme_meters",
            "reset_peaks",
            "Reset Peaks",
            "Meters",
            ActionScope::Global,
        )
        .with_capability("ui.meters");
        registry
            .register_extension_action("acme_meters", desc)
            .unwrap();
        let id = ActionId::extension("acme_meters", "reset_peaks");

        let empty_ctx = ActionContext::default();
        assert_eq!(
            registry.availability(&id, &empty_ctx),
            ActionAvailability::Hidden
        );

        let other_ctx = ActionContext {
            enabled_extensions: BTreeSet::from(["other_ext".to_owned()]),
            ..ActionContext::default()
        };
        assert_eq!(
            registry.availability(&id, &other_ctx),
            ActionAvailability::Hidden
        );

        let enabled_ctx = ActionContext {
            enabled_extensions: BTreeSet::from(["acme_meters".to_owned()]),
            ..ActionContext::default()
        };
        assert_eq!(
            registry.availability(&id, &enabled_ctx),
            ActionAvailability::Enabled
        );
    }
}
