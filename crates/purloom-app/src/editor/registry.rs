use std::borrow::{Borrow, Cow};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};

use purloom_features::ShortcutEntryVm;

use crate::legacy_domain::views::NotesTool;
use crate::legacy_domain::{Event, Key, Modifiers};
use serde::{Deserialize, Serialize};

use super::AppAction;
use crate::studio::AutoWriteMode;

#[cfg(test)]
#[allow(dead_code)]
pub(crate) const LETTERS: [Key; 26] = {
    use Key::*;
    [
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    ]
};

#[cfg(test)]
#[allow(dead_code)]
pub(crate) const DIGITS: [Key; 10] = {
    use Key::*;
    [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ]
};

/// Stable identifier for any built-in or extension action.
///
/// Built-ins use borrowed `&'static str` IDs (including all 45 built-in `AppAction` IDs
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

/// R2 Arrangement editing tool set (keys 1..5 in `Arrangement` scope).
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
/// (`BracketLeft`, `BracketRight`, `Backquote`, `Insert`, `F1..F12`) decoupled from `crate::legacy_domain::Key`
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
    ScanClapPlugins,
    OpenPluginPreferences,
    SaveDevicePreset,
    LoadDevicePreset,
    OpenDeviceChooser,
    ToggleTakeLaneLoopRecording,
    ToggleAuditionNextTakeLane,
    FlattenCompToClips,
    ToggleFreezeTrack,
    BounceRangeInPlace,
    MidiQuantize,
    MidiHumanize,
    MidiScaleLockTranspose,
    MidiLegato,
    MidiVelocityRamp,
    MidiArpeggiate,
    SliceTransientsToMidi,
    CycleAutoWriteMode,
    SetAutoWriteOff,
    SetAutoWriteRead,
    SetAutoWriteTouch,
    SetAutoWriteLatch,
    SetAutoWriteWrite,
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
    pub take_lane_loop_recording: bool,
    pub selected_track_frozen: bool,
    pub auto_write_mode: AutoWriteMode,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplacedDefault {
    pub action_id: ActionId,
    pub trigger: ActionTrigger,
}

/// Unified registry driving menus, keyboard/mouse shortcuts, command bar search, toolbar pins,
/// UI extensions, and MCP action dispatch.
#[derive(Clone, Debug)]
pub struct ActionRegistry {
    entries: BTreeMap<ActionId, ActionDescriptor>,
    order: Vec<ActionId>,
    user_overrides: BTreeMap<ActionId, Vec<ActionTrigger>>,
    explicit_overrides: BTreeSet<ActionId>,
    displaced_defaults: Vec<DisplacedDefault>,
    deferred_ext_overrides: BTreeMap<ActionId, Vec<ActionTrigger>>,
    extension_index: BTreeMap<String, Vec<ActionId>>,
    settings_shortcut_rows: OnceLock<Arc<[ShortcutEntryVm]>>,
}

impl Default for ActionRegistry {
    fn default() -> Self {
        Self::builtins()
    }
}

impl ActionRegistry {
    pub fn default_builtins() -> &'static Self {
        static BUILTINS: OnceLock<ActionRegistry> = OnceLock::new();
        BUILTINS.get_or_init(Self::builtins)
    }

    pub fn builtins() -> Self {
        let mut registry = Self {
            entries: BTreeMap::new(),
            order: Vec::new(),
            user_overrides: BTreeMap::new(),
            explicit_overrides: BTreeSet::new(),
            displaced_defaults: Vec::new(),
            deferred_ext_overrides: BTreeMap::new(),
            extension_index: BTreeMap::new(),
            settings_shortcut_rows: OnceLock::new(),
        };
        for descriptor in build_builtin_descriptors() {
            registry.insert_builtin(descriptor);
        }
        registry
    }

    pub fn with_shortcut_overrides(
        overrides: Vec<(ActionId, Vec<ActionTrigger>)>,
    ) -> Result<Self, RegistryError> {
        let mut registry = Self::builtins();
        registry.apply_shortcut_overrides(overrides)?;
        Ok(registry)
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

    /// Assign user-customized triggers to an action using the same conflict and displacement
    /// rules as `apply_shortcut_overrides`, rolling back atomically on error.
    pub fn set_user_triggers(
        &mut self,
        id: &ActionId,
        triggers: Vec<ActionTrigger>,
    ) -> Result<(), RegistryError> {
        if !self.entries.contains_key(id) {
            return Err(RegistryError::UnknownAction(id.clone()));
        }
        let mut overrides = self.collect_explicit_overrides_without(Some(id));
        overrides.push((id.clone(), triggers));
        self.apply_shortcut_overrides(overrides)
    }

    /// Try to reset user-customized triggers for `id`, returning `Err(TriggerConflict)`
    /// without mutating state if restoring the default would collide with another binding.
    pub fn try_reset_user_triggers(&mut self, id: &ActionId) -> Result<(), RegistryError> {
        if self.explicit_overrides.contains(id) {
            let overrides = self.collect_explicit_overrides_without(Some(id));
            self.apply_shortcut_overrides(overrides)?;
        }
        self.deferred_ext_overrides.remove(id);
        Ok(())
    }

    pub fn reset_user_triggers(&mut self, id: &ActionId) {
        let _ = self.try_reset_user_triggers(id);
    }

    pub fn has_explicit_override(&self, id: &ActionId) -> bool {
        self.explicit_overrides.contains(id)
    }

    pub fn reset_all_user_triggers(&mut self) {
        self.settings_shortcut_rows.take();
        self.user_overrides.clear();
        self.explicit_overrides.clear();
        self.displaced_defaults.clear();
        self.deferred_ext_overrides.clear();
    }

    pub fn overrides(&self) -> impl Iterator<Item = (&ActionId, &[ActionTrigger])> {
        self.explicit_overrides
            .iter()
            .filter_map(|id| Some((id, self.user_overrides.get(id)?.as_slice())))
    }

    pub(crate) fn explicit_override_ids(&self) -> impl Iterator<Item = &ActionId> {
        self.order
            .iter()
            .filter(|id| self.explicit_overrides.contains(*id))
    }

    pub(crate) fn deferred_extension_overrides(
        &self,
    ) -> impl Iterator<Item = (&ActionId, &[ActionTrigger])> {
        self.deferred_ext_overrides
            .iter()
            .map(|(id, triggers)| (id, triggers.as_slice()))
    }

    pub(crate) fn set_deferred_extension_overrides(
        &mut self,
        deferred: BTreeMap<ActionId, Vec<ActionTrigger>>,
    ) {
        self.deferred_ext_overrides = deferred;
    }

    fn collect_explicit_overrides_without(
        &self,
        excluded: Option<&ActionId>,
    ) -> Vec<(ActionId, Vec<ActionTrigger>)> {
        self.order
            .iter()
            .filter(|id| excluded != Some(*id) && self.explicit_overrides.contains(*id))
            .filter_map(|id| {
                self.user_overrides
                    .get(id)
                    .map(|triggers| (id.clone(), triggers.clone()))
            })
            .collect()
    }

    pub fn displaced_defaults(&self) -> &[DisplacedDefault] {
        &self.displaced_defaults
    }

    /// Apply shortcut overrides (from `shortcuts.json` or programmatic config) atomically.
    /// Non-yielding default triggers that collide with an override fail with `TriggerConflict`;
    /// yieldable defaults are cleanly displaced and recorded in `displaced_defaults()`.
    pub fn apply_shortcut_overrides(
        &mut self,
        overrides: Vec<(ActionId, Vec<ActionTrigger>)>,
    ) -> Result<(), RegistryError> {
        let mut next_overrides = BTreeMap::new();
        let mut next_explicit = BTreeSet::new();
        let mut next_displaced = Vec::new();

        for (index, (id, triggers)) in overrides.iter().enumerate() {
            let Some(desc) = self.entries.get(id) else {
                return Err(RegistryError::UnknownAction(id.clone()));
            };
            if overrides[..index].iter().any(|(earlier, _)| earlier == id) {
                return Err(RegistryError::DuplicateAction(id.clone()));
            }
            validate_trigger_list_unique(desc.scope, id, triggers)?;
            next_explicit.insert(id.clone());
            next_overrides.insert(id.clone(), triggers.clone());
        }

        let assigned: Vec<(ActionScope, ActionId, Vec<ActionTrigger>)> = overrides
            .iter()
            .filter_map(|(id, triggers)| {
                let scope = self.entries.get(id)?.scope;
                Some((scope, id.clone(), triggers.clone()))
            })
            .collect();

        for id in &self.order {
            if next_explicit.contains(id) {
                continue;
            }
            let Some(desc) = self.entries.get(id) else {
                continue;
            };
            let scope_assigned: Vec<(ActionScope, &ActionId, &ActionTrigger)> = assigned
                .iter()
                .filter(|(scope, _, _)| {
                    *scope == desc.scope
                        || (*scope == ActionScope::Global && desc.scope != ActionScope::Modal)
                })
                .flat_map(|(scope, other_id, triggers)| {
                    triggers
                        .iter()
                        .map(move |trigger| (*scope, other_id, trigger))
                })
                .collect();
            if scope_assigned.is_empty() {
                continue;
            }
            let mut remaining = Vec::with_capacity(desc.default_triggers.len());
            let mut displaced_any = false;
            for trigger in &desc.default_triggers {
                if let Some(&(culprit_scope, culprit, _)) = scope_assigned
                    .iter()
                    .find(|(_, _, assigned_trigger)| trigger.overlaps(assigned_trigger))
                {
                    if is_yieldable_default(id, trigger) {
                        displaced_any = true;
                        next_displaced.push(DisplacedDefault {
                            action_id: id.clone(),
                            trigger: *trigger,
                        });
                    } else if culprit_scope == desc.scope {
                        return Err(RegistryError::TriggerConflict(TriggerConflict {
                            scope: desc.scope,
                            first: id.clone(),
                            second: culprit.clone(),
                            trigger: *trigger,
                        }));
                    } else {
                        displaced_any = true;
                    }
                } else {
                    remaining.push(*trigger);
                }
            }
            if displaced_any {
                next_overrides.insert(id.clone(), remaining);
            }
        }

        let conflicts = detect_conflicts_with(&self.entries, &self.order, &next_overrides);
        if let Some(conflict) = conflicts.into_iter().next() {
            return Err(RegistryError::TriggerConflict(conflict));
        }

        self.user_overrides = next_overrides;
        self.explicit_overrides = next_explicit;
        self.displaced_defaults = next_displaced;
        self.settings_shortcut_rows.take();
        Ok(())
    }

    pub(crate) fn settings_shortcut_rows(
        &self,
        build: impl FnOnce(&Self) -> Arc<[ShortcutEntryVm]>,
    ) -> Arc<[ShortcutEntryVm]> {
        Arc::clone(self.settings_shortcut_rows.get_or_init(|| build(self)))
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
        self.register_extension_actions(ext_id, vec![descriptor])
    }

    /// Atomically register a batch of actions contributed by UI extension `ext_id`.
    pub fn register_extension_actions(
        &mut self,
        ext_id: &str,
        descriptors: Vec<ActionDescriptor>,
    ) -> Result<(), RegistryError> {
        validate_extension_id(ext_id)?;
        let mut seen_ids = BTreeSet::new();
        for descriptor in &descriptors {
            self.validate_extension_descriptor(ext_id, descriptor)?;
            if !seen_ids.insert(descriptor.id.clone()) {
                return Err(RegistryError::DuplicateAction(descriptor.id.clone()));
            }
        }
        if descriptors.is_empty() {
            return Ok(());
        }

        let prev_order_len = self.order.len();
        let prev_ext_len = self.extension_index.get(ext_id).map_or(0, Vec::len);
        let mut overrides = self.collect_explicit_overrides_without(None);
        let mut consumed_deferred = Vec::new();
        let mut inserted_ids = Vec::with_capacity(descriptors.len());

        for descriptor in descriptors {
            let id = descriptor.id.clone();
            if let Some(deferred) = self.deferred_ext_overrides.get(&id) {
                overrides.push((id.clone(), deferred.clone()));
                consumed_deferred.push(id.clone());
            }
            self.order.push(id.clone());
            self.entries.insert(id.clone(), descriptor);
            self.extension_index
                .entry(ext_id.to_owned())
                .or_default()
                .push(id.clone());
            inserted_ids.push(id);
        }

        if let Err(err) = self.apply_shortcut_overrides(overrides) {
            for id in &inserted_ids {
                self.entries.remove(id);
            }
            self.order.truncate(prev_order_len);
            if prev_ext_len == 0 {
                self.extension_index.remove(ext_id);
            } else if let Some(list) = self.extension_index.get_mut(ext_id) {
                list.truncate(prev_ext_len);
            }
            return Err(err);
        }

        for id in consumed_deferred {
            self.deferred_ext_overrides.remove(&id);
        }
        Ok(())
    }

    /// Immediately remove every action (and any user overrides, including deferred overrides)
    /// belonging to extension `ext_id`.
    pub fn unregister_extension_actions(&mut self, ext_id: &str) -> usize {
        self.unregister_extension_actions_inner(ext_id, false)
    }

    /// Unregister every action belonging to extension `ext_id` while stashing any active
    /// `explicit_overrides` back into `deferred_ext_overrides` so temporary disable/reload
    /// preserves user-customized extension shortcuts.
    pub fn unregister_extension_actions_preserving_overrides(&mut self, ext_id: &str) -> usize {
        self.unregister_extension_actions_inner(ext_id, true)
    }

    fn unregister_extension_actions_inner(
        &mut self,
        ext_id: &str,
        preserve_overrides: bool,
    ) -> usize {
        if !preserve_overrides && validate_extension_id(ext_id).is_ok() {
            let prefix = format!("ext.{ext_id}.");
            self.deferred_ext_overrides
                .retain(|id, _| !id.as_str().starts_with(&prefix));
        }
        let Some(ids) = self.extension_index.remove(ext_id) else {
            return 0;
        };
        let removed: BTreeSet<ActionId> = ids.into_iter().collect();
        let mut had_explicit = false;
        for id in &removed {
            self.entries.remove(id);
            let override_triggers = self.user_overrides.remove(id);
            if self.explicit_overrides.remove(id) {
                had_explicit = true;
                if preserve_overrides {
                    if let Some(triggers) = override_triggers {
                        self.deferred_ext_overrides.insert(id.clone(), triggers);
                    }
                }
            }
            if !preserve_overrides {
                self.deferred_ext_overrides.remove(id);
            }
        }
        self.order.retain(|id| !removed.contains(id));
        self.settings_shortcut_rows.take();
        if had_explicit {
            let overrides = self.collect_explicit_overrides_without(None);
            let _ = self.apply_shortcut_overrides(overrides);
        }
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
    /// Explicit user overrides take precedence across active scopes before untouched defaults.
    pub fn resolve_key(
        &self,
        key: ActionKey,
        modifiers: Modifiers,
        active_scopes: &[ActionScope],
        mac: bool,
        text_focus: bool,
    ) -> Option<&ActionId> {
        for override_only in [true, false] {
            for &scope in active_scopes {
                for desc in self.in_scope(scope) {
                    if self.user_overrides.contains_key(&desc.id) != override_only {
                        continue;
                    }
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
        for override_only in [true, false] {
            for &scope in active_scopes {
                for desc in self.in_scope(scope) {
                    if self.user_overrides.contains_key(&desc.id) != override_only {
                        continue;
                    }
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
        }
        None
    }

    pub fn app_shortcut_label(&self, action: AppAction, mac: bool) -> Option<String> {
        ActionId::from_app_action(action).and_then(|id| self.primary_shortcut_label(&id, mac))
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

    /// Resolve a `crate::legacy_domain::Event` respecting repeat and text-focus rules.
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

    pub fn resolve_app_for(
        &self,
        mac: bool,
        key: Key,
        modifiers: Modifiers,
        text_focus: bool,
    ) -> Option<AppAction> {
        let action_key = ActionKey::from_ui_key(key)?;
        const APP_SCOPES: [ActionScope; 3] = [
            ActionScope::PianoRoll,
            ActionScope::Arrangement,
            ActionScope::Global,
        ];
        for override_only in [true, false] {
            for scope in APP_SCOPES {
                for desc in self.in_scope(scope) {
                    let ActionHandlerKind::App(action) = desc.handler else {
                        continue;
                    };
                    if self.user_overrides.contains_key(&desc.id) != override_only {
                        continue;
                    }
                    if text_focus && !desc.works_while_typing {
                        continue;
                    }
                    if self
                        .effective_triggers(&desc.id)
                        .iter()
                        .any(|trigger| trigger.matches_key(action_key, mac, modifiers))
                    {
                        return Some(action);
                    }
                }
            }
        }
        None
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

    /// Return distinct top-level menu names in canonical order (`File`, `Edit`, `Add`, `View`)
    /// followed by any extension-defined menu names in registration order.
    pub fn menu_names(&self) -> Vec<&str> {
        const CANONICAL: [&str; 4] = ["File", "Edit", "Add", "View"];
        let mut present = Vec::new();
        for desc in self.all() {
            if let Some(path) = &desc.menu_path {
                let name = path.menu.as_ref();
                if !present.contains(&name) {
                    present.push(name);
                }
            }
        }
        let mut ordered = Vec::with_capacity(present.len());
        for canonical in CANONICAL {
            if present.contains(&canonical) {
                ordered.push(canonical);
            }
        }
        for name in present {
            if !ordered.contains(&name) {
                ordered.push(name);
            }
        }
        ordered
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

pub(crate) fn is_valid_extension_action_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("ext.") else {
        return false;
    };
    let Some((ext_id, command)) = rest.split_once('.') else {
        return false;
    };
    validate_extension_id(ext_id).is_ok() && is_valid_command_segment(command)
}

pub(crate) fn validate_trigger_list_unique(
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
        if matches!(
            desc.handler,
            ActionHandlerKind::App(AppAction::ProjectSettings)
        ) {
            return ActionAvailability::disabled(
                "Open a project before changing project settings.",
            );
        }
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
        | W::OpenExtensions
        | W::ScanClapPlugins
        | W::OpenPluginPreferences
        | W::SaveDevicePreset
        | W::LoadDevicePreset
        | W::OpenDeviceChooser
        | W::ToggleTakeLaneLoopRecording
        | W::ToggleAuditionNextTakeLane
        | W::FlattenCompToClips
        | W::ToggleFreezeTrack
        | W::BounceRangeInPlace
        | W::MidiQuantize
        | W::MidiHumanize
        | W::MidiScaleLockTranspose
        | W::MidiLegato
        | W::MidiVelocityRamp
        | W::MidiArpeggiate
        | W::SliceTransientsToMidi
        | W::CycleAutoWriteMode
        | W::SetAutoWriteOff
        | W::SetAutoWriteRead
        | W::SetAutoWriteTouch
        | W::SetAutoWriteLatch
        | W::SetAutoWriteWrite => ActionAvailability::Enabled,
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
        ActionHandlerKind::Workbench(WorkbenchAction::ToggleTakeLaneLoopRecording) => {
            Some(ctx.take_lane_loop_recording)
        }
        ActionHandlerKind::Workbench(WorkbenchAction::ToggleFreezeTrack) => {
            Some(ctx.selected_track_frozen)
        }
        ActionHandlerKind::Workbench(WorkbenchAction::SetAutoWriteOff) => {
            Some(ctx.auto_write_mode == AutoWriteMode::Off)
        }
        ActionHandlerKind::Workbench(WorkbenchAction::SetAutoWriteRead) => {
            Some(ctx.auto_write_mode == AutoWriteMode::Read)
        }
        ActionHandlerKind::Workbench(WorkbenchAction::SetAutoWriteTouch) => {
            Some(ctx.auto_write_mode == AutoWriteMode::Touch)
        }
        ActionHandlerKind::Workbench(WorkbenchAction::SetAutoWriteLatch) => {
            Some(ctx.auto_write_mode == AutoWriteMode::Latch)
        }
        ActionHandlerKind::Workbench(WorkbenchAction::SetAutoWriteWrite) => {
            Some(ctx.auto_write_mode == AutoWriteMode::Write)
        }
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

fn is_yieldable_default(id: &ActionId, trigger: &ActionTrigger) -> bool {
    let expected = match id.as_str() {
        "notes_tool_select" => ActionChord::exact(ActionKey::Digit1, false, false, false),
        "notes_tool_draw" => ActionChord::exact(ActionKey::Digit2, false, false, false),
        "notes_tool_erase" => ActionChord::exact(ActionKey::Digit3, false, false, false),
        "open_command_bar" => ActionChord::exact(ActionKey::K, true, false, false),
        "open_preferences" => ActionChord::exact(ActionKey::Comma, true, false, false),
        _ => return false,
    };
    trigger.overlaps(&ActionTrigger::Key(expected))
}

pub fn resolve_for(
    mac: bool,
    key: Key,
    modifiers: Modifiers,
    text_focus: bool,
) -> Option<AppAction> {
    ActionRegistry::default_builtins().resolve_app_for(mac, key, modifiers, text_focus)
}

pub fn resolve(key: Key, modifiers: Modifiers, text_focus: bool) -> Option<AppAction> {
    resolve_for(cfg!(target_os = "macos"), key, modifiers, text_focus)
}

pub fn key_actions(events: &[Event], text_focus: bool) -> impl Iterator<Item = AppAction> + '_ {
    events.iter().filter_map(move |event| match *event {
        Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
        } => resolve(key, modifiers, text_focus).filter(|action| !repeat || action.repeats()),
        _ => None,
    })
}

const fn key_trigger(key: ActionKey, primary: bool, shift: bool, alt: bool) -> ActionTrigger {
    ActionTrigger::Key(ActionChord::exact(key, primary, shift, alt))
}

const fn any_shift_trigger(key: ActionKey, primary: bool, alt: bool) -> ActionTrigger {
    ActionTrigger::Key(ActionChord::any_shift(key, primary, alt))
}

const fn off_mac_trigger(key: ActionKey, primary: bool, shift: bool, alt: bool) -> ActionTrigger {
    ActionTrigger::Key(ActionChord::off_mac(key, primary, shift, alt))
}

struct AppSpec {
    action: AppAction,
    label: &'static str,
    group: &'static str,
    scope: ActionScope,
    triggers: Vec<ActionTrigger>,
    menu_path: Option<MenuPath>,
    keywords: &'static [&'static str],
    toggle: bool,
}

impl AppSpec {
    fn into_descriptor(self) -> ActionDescriptor {
        ActionDescriptor {
            id: ActionId::builtin(self.action.id()),
            label: Cow::Borrowed(self.label),
            group: Cow::Borrowed(self.group),
            scope: self.scope,
            handler: ActionHandlerKind::App(self.action),
            default_triggers: self.triggers,
            menu_path: self.menu_path,
            search_keywords: self.keywords.iter().copied().map(Cow::Borrowed).collect(),
            capability: None,
            repeatable: self.action.repeats(),
            pinnable: true,
            toggle: self.toggle,
            works_without_project: self.action.works_without_project() || self.action.view_level(),
            works_while_typing: self.action.works_while_typing(),
        }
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
    use AppAction as A;
    let app_specs = [
        AppSpec {
            action: A::Undo,
            label: "Undo",
            group: "Edit",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::Z, true, false, false)],
            menu_path: Some(MenuPath::top("Edit", 10, false)),
            keywords: &["revert", "history"],
            toggle: false,
        },
        AppSpec {
            action: A::Redo,
            label: "Redo",
            group: "Edit",
            scope: ActionScope::Global,
            triggers: vec![
                key_trigger(ActionKey::Z, true, true, false),
                off_mac_trigger(ActionKey::Y, true, false, false),
            ],
            menu_path: Some(MenuPath::top("Edit", 20, true)),
            keywords: &["history"],
            toggle: false,
        },
        AppSpec {
            action: A::SelectAll,
            label: "Select all",
            group: "Edit",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::A, true, false, false)],
            menu_path: Some(MenuPath::top("Edit", 30, false)),
            keywords: &["selection"],
            toggle: false,
        },
        AppSpec {
            action: A::Escape,
            label: "Clear selection or cancel edit",
            group: "Edit",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::Escape, false, false, false)],
            menu_path: None,
            keywords: &["cancel", "dismiss", "deselect", "pop"],
            toggle: false,
        },
        AppSpec {
            action: A::SelectClipPrev { extend: false },
            label: "Select previous clip",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Left, false, false, false)],
            menu_path: None,
            keywords: &["navigate"],
            toggle: false,
        },
        AppSpec {
            action: A::SelectClipPrev { extend: true },
            label: "Extend selection to previous clip",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Left, false, true, false)],
            menu_path: None,
            keywords: &["navigate", "range"],
            toggle: false,
        },
        AppSpec {
            action: A::SelectClipNext { extend: false },
            label: "Select next clip",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Right, false, false, false)],
            menu_path: None,
            keywords: &["navigate"],
            toggle: false,
        },
        AppSpec {
            action: A::SelectClipNext { extend: true },
            label: "Extend selection to next clip",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Right, false, true, false)],
            menu_path: None,
            keywords: &["navigate", "range"],
            toggle: false,
        },
        AppSpec {
            action: A::SelectTrackAbove,
            label: "Select track above",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Up, false, false, false)],
            menu_path: None,
            keywords: &["navigate"],
            toggle: false,
        },
        AppSpec {
            action: A::SelectTrackBelow,
            label: "Select track below",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Down, false, false, false)],
            menu_path: None,
            keywords: &["navigate"],
            toggle: false,
        },
        AppSpec {
            action: A::DeleteSelection,
            label: "Delete",
            group: "Edit",
            scope: ActionScope::Global,
            triggers: vec![
                key_trigger(ActionKey::Delete, false, false, false),
                key_trigger(ActionKey::Backspace, false, false, false),
            ],
            menu_path: Some(MenuPath::top("Edit", 60, true)),
            keywords: &["remove", "erase"],
            toggle: false,
        },
        AppSpec {
            action: A::DuplicateSelection,
            label: "Duplicate",
            group: "Edit",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::D, true, false, false)],
            menu_path: Some(MenuPath::top("Edit", 40, false)),
            keywords: &["copy", "clone"],
            toggle: false,
        },
        AppSpec {
            action: A::SplitAtPlayStart,
            label: "Split at start marker",
            group: "Edit",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::E, true, false, false)],
            menu_path: Some(MenuPath::top("Edit", 50, false)),
            keywords: &["slice", "cut"],
            toggle: false,
        },
        AppSpec {
            action: A::NudgeLeft { fine: false },
            label: "Nudge left",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Left, false, false, true)],
            menu_path: None,
            keywords: &["move", "shift"],
            toggle: false,
        },
        AppSpec {
            action: A::NudgeLeft { fine: true },
            label: "Nudge left (fine)",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Left, false, true, true)],
            menu_path: None,
            keywords: &["move", "shift", "micro"],
            toggle: false,
        },
        AppSpec {
            action: A::NudgeRight { fine: false },
            label: "Nudge right",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Right, false, false, true)],
            menu_path: None,
            keywords: &["move", "shift"],
            toggle: false,
        },
        AppSpec {
            action: A::NudgeRight { fine: true },
            label: "Nudge right (fine)",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: vec![key_trigger(ActionKey::Right, false, true, true)],
            menu_path: None,
            keywords: &["move", "shift", "micro"],
            toggle: false,
        },
        AppSpec {
            action: A::AddAudioTrack,
            label: "Audio track",
            group: "Add",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Add", 10, false)),
            keywords: &["new track", "create track"],
            toggle: false,
        },
        AppSpec {
            action: A::MoveTrackUp,
            label: "Move track up",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 70, false)),
            keywords: &["reorder"],
            toggle: false,
        },
        AppSpec {
            action: A::MoveTrackDown,
            label: "Move track down",
            group: "Edit",
            scope: ActionScope::Arrangement,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 80, false)),
            keywords: &["reorder"],
            toggle: false,
        },
        AppSpec {
            action: A::PlayStop,
            label: "Play / Stop",
            group: "Transport",
            scope: ActionScope::Global,
            triggers: vec![
                key_trigger(ActionKey::Space, false, false, false),
                key_trigger(ActionKey::P, false, false, false),
            ],
            menu_path: None,
            keywords: &["playback", "transport", "start", "pause"],
            toggle: false,
        },
        AppSpec {
            action: A::StopOrHome,
            label: "Stop or return to start",
            group: "Transport",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::Home, false, false, false)],
            menu_path: None,
            keywords: &["rewind", "home", "transport"],
            toggle: false,
        },
        AppSpec {
            action: A::ToggleLoop,
            label: "Loop",
            group: "View",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("View", 100, true)),
            keywords: &["cycle", "repeat", "transport"],
            toggle: true,
        },
        AppSpec {
            action: A::ZoomIn,
            label: "Zoom in",
            group: "View",
            scope: ActionScope::Global,
            triggers: vec![any_shift_trigger(ActionKey::Plus, false, false)],
            menu_path: Some(MenuPath::top("View", 20, false)),
            keywords: &["magnify", "timeline"],
            toggle: false,
        },
        AppSpec {
            action: A::ZoomOut,
            label: "Zoom out",
            group: "View",
            scope: ActionScope::Global,
            triggers: vec![any_shift_trigger(ActionKey::Minus, false, false)],
            menu_path: Some(MenuPath::top("View", 30, false)),
            keywords: &["shrink", "timeline"],
            toggle: false,
        },
        AppSpec {
            action: A::ZoomFit,
            label: "Zoom to fit",
            group: "View",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("View", 40, true)),
            keywords: &["fit", "overview", "timeline"],
            toggle: false,
        },
        AppSpec {
            action: A::GridFiner,
            label: "Finer grid",
            group: "View",
            scope: ActionScope::Global,
            triggers: vec![any_shift_trigger(ActionKey::Comma, false, false)],
            menu_path: Some(MenuPath::top("View", 50, false)),
            keywords: &["snap", "division"],
            toggle: false,
        },
        AppSpec {
            action: A::GridCoarser,
            label: "Coarser grid",
            group: "View",
            scope: ActionScope::Global,
            triggers: vec![any_shift_trigger(ActionKey::Period, false, false)],
            menu_path: Some(MenuPath::top("View", 60, false)),
            keywords: &["snap", "division"],
            toggle: false,
        },
        AppSpec {
            action: A::ToggleAdaptiveGrid,
            label: "Adaptive grid",
            group: "View",
            scope: ActionScope::Global,
            triggers: vec![any_shift_trigger(ActionKey::Slash, false, false)],
            menu_path: Some(MenuPath::top("View", 70, true)),
            keywords: &["grid", "auto"],
            toggle: true,
        },
        AppSpec {
            action: A::ToggleSnap,
            label: "Snap to grid",
            group: "View",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("View", 80, false)),
            keywords: &["quantize", "magnet"],
            toggle: true,
        },
        AppSpec {
            action: A::NewProject,
            label: "New project\u{2026}",
            group: "File",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::N, true, false, false)],
            menu_path: Some(MenuPath::top("File", 10, false)),
            keywords: &["create"],
            toggle: false,
        },
        AppSpec {
            action: A::OpenProject,
            label: "Open project\u{2026}",
            group: "File",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::O, true, false, false)],
            menu_path: Some(MenuPath::top("File", 20, true)),
            keywords: &["load"],
            toggle: false,
        },
        AppSpec {
            action: A::SaveProject,
            label: "Save",
            group: "File",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::S, true, false, false)],
            menu_path: Some(MenuPath::top("File", 30, true)),
            keywords: &["write", "persist"],
            toggle: false,
        },
        AppSpec {
            action: A::ImportAudio,
            label: "Import audio\u{2026}",
            group: "File",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("File", 40, false)),
            keywords: &["wav", "sample"],
            toggle: false,
        },
        AppSpec {
            action: A::ExportAudio,
            label: "Export audio\u{2026}",
            group: "File",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("File", 50, false)),
            keywords: &["bounce", "render", "mixdown"],
            toggle: false,
        },
        AppSpec {
            action: A::ProjectSettings,
            label: "Project Settings\u{2026}",
            group: "File",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("File", 70, true)),
            keywords: &["fade", "fades", "edge fade"],
            toggle: false,
        },
        AppSpec {
            action: A::PreviewVolumeUp,
            label: "Preview Volume Up",
            group: "Browser",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["audition", "louder"],
            toggle: false,
        },
        AppSpec {
            action: A::PreviewVolumeDown,
            label: "Preview Volume Down",
            group: "Browser",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["audition", "quieter"],
            toggle: false,
        },
        AppSpec {
            action: A::ResetPreviewVolume,
            label: "Reset Preview Volume",
            group: "Browser",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["audition", "unity"],
            toggle: false,
        },
        AppSpec {
            action: A::MutePreview,
            label: "Mute Preview",
            group: "Browser",
            scope: ActionScope::Global,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["audition", "silence"],
            toggle: false,
        },
        AppSpec {
            action: A::SetNotesTool(NotesTool::Select),
            label: "Tool: Select",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            triggers: vec![key_trigger(ActionKey::Digit1, false, false, false)],
            menu_path: None,
            keywords: &["notes", "pointer"],
            toggle: true,
        },
        AppSpec {
            action: A::SetNotesTool(NotesTool::Draw),
            label: "Tool: Draw",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            triggers: vec![key_trigger(ActionKey::Digit2, false, false, false)],
            menu_path: None,
            keywords: &["notes", "pencil", "pen"],
            toggle: true,
        },
        AppSpec {
            action: A::SetNotesTool(NotesTool::Erase),
            label: "Tool: Erase",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            triggers: vec![key_trigger(ActionKey::Digit3, false, false, false)],
            menu_path: None,
            keywords: &["notes", "eraser"],
            toggle: true,
        },
        AppSpec {
            action: A::OpenCommandBar,
            label: "Command Bar\u{2026}",
            group: "View",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::K, true, false, false)],
            menu_path: Some(MenuPath::top("View", 10, true)),
            keywords: &["palette", "search", "commands"],
            toggle: false,
        },
        AppSpec {
            action: A::KeyboardShortcuts,
            label: "Keyboard Shortcuts\u{2026}",
            group: "View",
            scope: ActionScope::Global,
            triggers: vec![key_trigger(ActionKey::K, true, true, false)],
            menu_path: Some(MenuPath::top("View", 142, false)),
            keywords: &["shortcuts", "keybindings", "hotkeys", "keymap"],
            toggle: false,
        },
    ];

    let mut list = Vec::with_capacity(app_specs.len() + 24);
    list.extend(app_specs.into_iter().map(AppSpec::into_descriptor));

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
        WorkbenchSpec {
            id: "scan_clap_plugins",
            label: "Scan CLAP Plugins",
            group: "Browser",
            scope: ActionScope::Global,
            action: WorkbenchAction::ScanClapPlugins,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Add", 56, false)),
            keywords: &["clap", "scan", "plugins", "vst3", "external"],
            toggle: false,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "open_plugin_preferences",
            label: "Plugin Preferences\u{2026}",
            group: "Edit",
            scope: ActionScope::Global,
            action: WorkbenchAction::OpenPluginPreferences,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 64, false)),
            keywords: &["plugins", "clap", "vst3", "paths", "preferences"],
            toggle: false,
            works_without_project: true,
        },
        WorkbenchSpec {
            id: "save_device_preset",
            label: "Save Device Preset\u{2026}",
            group: "Devices",
            scope: ActionScope::Global,
            action: WorkbenchAction::SaveDevicePreset,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 65, false)),
            keywords: &["preset", "save", "device", "purloom-preset"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "load_device_preset",
            label: "Load Device Preset\u{2026}",
            group: "Devices",
            scope: ActionScope::Global,
            action: WorkbenchAction::LoadDevicePreset,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 66, false)),
            keywords: &["preset", "load", "apply", "device", "purloom-preset"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "open_device_chooser",
            label: "Add Device to Track\u{2026}",
            group: "Devices",
            scope: ActionScope::Global,
            action: WorkbenchAction::OpenDeviceChooser,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Add", 55, false)),
            keywords: &[
                "device",
                "chooser",
                "instrument",
                "effect",
                "plugin",
                "template",
            ],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "toggle_take_lane_loop_recording",
            label: "Take-Lane Loop Recording",
            group: "Recording",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::ToggleTakeLaneLoopRecording,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 68, false)),
            keywords: &["take", "lane", "loop", "recording", "comping"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "audition_next_take_lane",
            label: "Audition Next Take Lane",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::ToggleAuditionNextTakeLane,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 69, false)),
            keywords: &["take", "audition", "lane", "comping"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "flatten_comp_to_clips",
            label: "Flatten Comp to Clips",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::FlattenCompToClips,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 70, false)),
            keywords: &["flatten", "comp", "take", "lane", "clips"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "toggle_freeze_track",
            label: "Freeze / Unfreeze Track",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::ToggleFreezeTrack,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 72, false)),
            keywords: &["freeze", "unfreeze", "track", "render"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "bounce_range_in_place",
            label: "Bounce Range in Place",
            group: "Arrangement",
            scope: ActionScope::Arrangement,
            action: WorkbenchAction::BounceRangeInPlace,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 73, false)),
            keywords: &["bounce", "range", "in place", "render"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "midi_quantize",
            label: "MIDI: Quantize Notes",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            action: WorkbenchAction::MidiQuantize,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 80, false)),
            keywords: &["midi", "quantize", "grid", "swing", "notes"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "midi_humanize",
            label: "MIDI: Humanize Notes",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            action: WorkbenchAction::MidiHumanize,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 81, false)),
            keywords: &["midi", "humanize", "jitter", "velocity", "notes"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "midi_scale_lock_transpose",
            label: "MIDI: Scale-Lock & Transpose",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            action: WorkbenchAction::MidiScaleLockTranspose,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 82, false)),
            keywords: &["midi", "scale", "lock", "transpose", "notes"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "midi_legato",
            label: "MIDI: Legato Notes",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            action: WorkbenchAction::MidiLegato,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 83, false)),
            keywords: &["midi", "legato", "extend", "notes"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "midi_velocity_ramp",
            label: "MIDI: Velocity Ramp",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            action: WorkbenchAction::MidiVelocityRamp,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 84, false)),
            keywords: &["midi", "velocity", "ramp", "dynamics", "notes"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "midi_arpeggiate",
            label: "MIDI: Arpeggiate Notes",
            group: "Piano Roll",
            scope: ActionScope::PianoRoll,
            action: WorkbenchAction::MidiArpeggiate,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 85, false)),
            keywords: &["midi", "arpeggiate", "arp", "chords", "notes"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "slice_transients_to_midi",
            label: "Audio: Slice Transients to MIDI",
            group: "Audio",
            scope: ActionScope::Audio,
            action: WorkbenchAction::SliceTransientsToMidi,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 86, false)),
            keywords: &["slice", "transients", "midi", "drum", "onset", "audio"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "cycle_auto_write_mode",
            label: "Cycle Automation Write Mode",
            group: "Automation",
            scope: ActionScope::Global,
            action: WorkbenchAction::CycleAutoWriteMode,
            triggers: Vec::new(),
            menu_path: Some(MenuPath::top("Edit", 90, false)),
            keywords: &["automation", "write", "touch", "latch", "read", "record"],
            toggle: false,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "auto_write_off",
            label: "Automation Mode: Off",
            group: "Automation",
            scope: ActionScope::Global,
            action: WorkbenchAction::SetAutoWriteOff,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["automation", "off"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "auto_write_read",
            label: "Automation Mode: Read",
            group: "Automation",
            scope: ActionScope::Global,
            action: WorkbenchAction::SetAutoWriteRead,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["automation", "read"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "auto_write_touch",
            label: "Automation Mode: Touch",
            group: "Automation",
            scope: ActionScope::Global,
            action: WorkbenchAction::SetAutoWriteTouch,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["automation", "touch"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "auto_write_latch",
            label: "Automation Mode: Latch",
            group: "Automation",
            scope: ActionScope::Global,
            action: WorkbenchAction::SetAutoWriteLatch,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["automation", "latch"],
            toggle: true,
            works_without_project: false,
        },
        WorkbenchSpec {
            id: "auto_write_write",
            label: "Automation Mode: Write",
            group: "Automation",
            scope: ActionScope::Global,
            action: WorkbenchAction::SetAutoWriteWrite,
            triggers: Vec::new(),
            menu_path: None,
            keywords: &["automation", "write"],
            toggle: true,
            works_without_project: false,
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
    fn preserves_all_45_builtin_app_command_ids_and_round_trips_shortcuts() {
        let registry = ActionRegistry::builtins();
        let app_entries: Vec<&ActionDescriptor> = registry
            .all()
            .filter(|desc| matches!(desc.handler, ActionHandlerKind::App(_)))
            .collect();
        assert_eq!(app_entries.len(), 45);
        for desc in app_entries {
            let ActionHandlerKind::App(app_action) = desc.handler else {
                unreachable!();
            };
            let canonical_id = app_action.id();
            assert_eq!(desc.id.as_str(), canonical_id);
            assert_eq!(
                registry
                    .get_by_app_action(app_action)
                    .map(|d| d.id.as_str()),
                Some(canonical_id)
            );
            assert!(!desc.label.is_empty());
            assert!(!desc.group.is_empty());

            for trigger in &desc.default_triggers {
                let text = trigger.to_string();
                let parsed: ActionTrigger = text
                    .parse()
                    .unwrap_or_else(|_| panic!("failed to parse {text} for {canonical_id}"));
                assert!(
                    trigger.overlaps(&parsed),
                    "trigger {trigger:?} failed round-trip via {text:?}"
                );
            }
        }
    }

    #[test]
    fn shortcut_overrides_apply_cleanly_to_registry() {
        let registry = ActionRegistry::with_shortcut_overrides(vec![
            (
                ActionId::builtin("play_stop"),
                vec!["J".parse().unwrap(), "Primary+Shift+J".parse().unwrap()],
            ),
            (ActionId::builtin("undo"), vec![]),
        ])
        .unwrap();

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

    #[test]
    fn reset_and_rebind_restore_displaced_and_shadowed_defaults() {
        let play_stop = ActionId::builtin("play_stop");
        let notes_sel = ActionId::builtin("notes_tool_select");
        let tool_ptr = ActionId::builtin("tool_pointer");
        let piano_nested =
            ActionScope::nested_scope_chain(ActionScope::PianoRoll, ActionScope::Arrangement);
        let arrange_scopes = ActionScope::scope_chain(ActionScope::Arrangement);
        let plain = Modifiers::default();

        // Probe A: apply_shortcut_overrides displaces notes_tool_select & shadows tool_pointer,
        // then reset_user_triggers(play_stop) must restore both cleanly.
        let mut registry = ActionRegistry::with_shortcut_overrides(vec![(
            play_stop.clone(),
            vec!["1".parse().unwrap()],
        )])
        .unwrap();
        assert!(registry.effective_triggers(&notes_sel).is_empty());
        assert!(registry.effective_triggers(&tool_ptr).is_empty());
        assert_eq!(registry.displaced_defaults().len(), 1);
        assert_eq!(
            registry.resolve_key(ActionKey::Digit1, plain, &piano_nested, false, false),
            Some(&play_stop)
        );

        registry.reset_user_triggers(&play_stop);
        assert!(registry.displaced_defaults().is_empty());
        assert_eq!(registry.effective_triggers(&notes_sel).len(), 1);
        assert_eq!(registry.effective_triggers(&tool_ptr).len(), 1);
        assert_eq!(
            registry.resolve_key(ActionKey::Digit1, plain, &piano_nested, false, false),
            Some(&notes_sel)
        );
        assert_eq!(
            registry.resolve_key(ActionKey::Digit1, plain, &arrange_scopes, false, false),
            Some(&tool_ptr)
        );

        // Same restoration when play_stop is rebound away from 1 via set_user_triggers.
        registry
            .set_user_triggers(&play_stop, vec!["1".parse().unwrap()])
            .unwrap();
        assert!(registry.effective_triggers(&notes_sel).is_empty());
        assert!(registry.effective_triggers(&tool_ptr).is_empty());
        registry
            .set_user_triggers(&play_stop, vec!["J".parse().unwrap()])
            .unwrap();
        assert!(registry.displaced_defaults().is_empty());
        assert_eq!(registry.effective_triggers(&notes_sel).len(), 1);
        assert_eq!(registry.effective_triggers(&tool_ptr).len(), 1);
        assert_eq!(
            registry.resolve_key(ActionKey::Digit1, plain, &piano_nested, false, false),
            Some(&notes_sel)
        );
    }

    #[test]
    fn set_user_triggers_aligns_with_apply_shortcut_overrides_and_shadows_stolen_labels() {
        let open_cmd = ActionId::builtin("open_command_bar");
        let open_prefs = ActionId::builtin("open_preferences");
        let toggle_loop = ActionId::builtin("toggle_loop");
        let notes_sel = ActionId::builtin("notes_tool_select");
        let tool_ptr = ActionId::builtin("tool_pointer");
        let tool_erase = ActionId::builtin("tool_erase");
        let redo = ActionId::builtin("redo");

        // Probe B2/B3: same-scope yieldable displacement works identically in set_user_triggers.
        let mut via_set = ActionRegistry::builtins();
        via_set
            .set_user_triggers(&open_cmd, vec!["Primary+Comma".parse().unwrap()])
            .unwrap();
        let via_apply = ActionRegistry::with_shortcut_overrides(vec![(
            open_cmd.clone(),
            vec!["Primary+Comma".parse().unwrap()],
        )])
        .unwrap();
        assert_eq!(via_set.displaced_defaults(), via_apply.displaced_defaults());
        assert!(via_set.effective_triggers(&open_prefs).is_empty());
        assert_eq!(via_set.primary_shortcut_label(&open_prefs, false), None);

        // Failed set_user_triggers rolls back atomically without clobbering existing displacement.
        assert!(matches!(
            via_set.set_user_triggers(&redo, vec!["Primary+Comma".parse().unwrap()]),
            Err(RegistryError::TriggerConflict(_))
        ));
        assert!(via_set.effective_triggers(&open_prefs).is_empty());
        assert_eq!(via_set.displaced_defaults().len(), 1);

        // Probe B1 & D1: Global override to "1" or "4" suppresses stolen UI labels on editor tools.
        let arrange_scopes = ActionScope::scope_chain(ActionScope::Arrangement);
        let piano_nested =
            ActionScope::nested_scope_chain(ActionScope::PianoRoll, ActionScope::Arrangement);
        let plain = Modifiers::default();

        let mut reg = ActionRegistry::builtins();
        reg.set_user_triggers(&toggle_loop, vec!["1".parse().unwrap()])
            .unwrap();
        assert_eq!(reg.primary_shortcut_label(&notes_sel, false), None);
        assert_eq!(reg.primary_shortcut_label(&tool_ptr, false), None);
        assert_eq!(
            reg.resolve_key(ActionKey::Digit1, plain, &piano_nested, false, false),
            Some(&toggle_loop)
        );
        assert_eq!(
            reg.resolve_key(ActionKey::Digit1, plain, &arrange_scopes, false, false),
            Some(&toggle_loop)
        );

        reg.set_user_triggers(&toggle_loop, vec!["4".parse().unwrap()])
            .unwrap();
        assert_eq!(
            reg.primary_shortcut_label(&notes_sel, false).as_deref(),
            Some("1")
        );
        assert_eq!(
            reg.primary_shortcut_label(&tool_ptr, false).as_deref(),
            Some("1")
        );
        assert_eq!(reg.primary_shortcut_label(&tool_erase, false), None);
        assert_eq!(
            reg.resolve_key(ActionKey::Digit4, plain, &arrange_scopes, false, false),
            Some(&toggle_loop)
        );

        reg.reset_user_triggers(&toggle_loop);
        assert_eq!(
            reg.primary_shortcut_label(&tool_erase, false).as_deref(),
            Some("4")
        );
    }

    #[test]
    fn unregister_preserving_overrides_stashes_restores_and_permanent_unregister_purges() {
        let mut reg = ActionRegistry::builtins();
        let reset_id = ActionId::extension("acme_meters", "reset_peaks");
        let hold_id = ActionId::extension("acme_meters", "peak_hold");
        let notes_sel = ActionId::builtin("notes_tool_select");
        let tool_ptr = ActionId::builtin("tool_pointer");

        let mut reset_desc = ActionDescriptor::extension(
            "acme_meters",
            "reset_peaks",
            "Reset Peaks",
            "Meters",
            ActionScope::Global,
        );
        reset_desc.default_triggers = vec!["Alt+R".parse().unwrap()];
        let mut hold_desc = ActionDescriptor::extension(
            "acme_meters",
            "peak_hold",
            "Peak Hold",
            "Meters",
            ActionScope::Mixer,
        );
        hold_desc.default_triggers = vec!["Alt+H".parse().unwrap()];

        reg.register_extension_actions("acme_meters", vec![reset_desc.clone(), hold_desc.clone()])
            .unwrap();
        reg.set_user_triggers(&reset_id, vec!["1".parse().unwrap()])
            .unwrap();
        assert!(reg.has_explicit_override(&reset_id));
        assert!(!reg.has_explicit_override(&hold_id));
        assert!(!reg.has_explicit_override(&notes_sel));
        assert!(!reg.has_explicit_override(&tool_ptr));
        assert_eq!(reg.primary_shortcut_label(&notes_sel, false), None);
        assert_eq!(reg.primary_shortcut_label(&tool_ptr, false), None);

        assert_eq!(
            reg.unregister_extension_actions_preserving_overrides("acme_meters"),
            2
        );
        assert!(reg.get(&reset_id).is_none());
        assert_eq!(
            reg.primary_shortcut_label(&notes_sel, false).as_deref(),
            Some("1")
        );
        assert_eq!(
            reg.primary_shortcut_label(&tool_ptr, false).as_deref(),
            Some("1")
        );
        let deferred: Vec<&ActionId> = reg
            .deferred_extension_overrides()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(deferred, vec![&reset_id]);

        reg.register_extension_actions("acme_meters", vec![reset_desc, hold_desc])
            .unwrap();
        assert!(reg.has_explicit_override(&reset_id));
        assert_eq!(
            reg.primary_shortcut_label(&reset_id, false).as_deref(),
            Some("1")
        );
        assert_eq!(reg.primary_shortcut_label(&notes_sel, false), None);
        assert_eq!(reg.deferred_extension_overrides().count(), 0);

        assert_eq!(
            reg.unregister_extension_actions_preserving_overrides("acme_meters"),
            2
        );
        assert_eq!(reg.deferred_extension_overrides().count(), 1);
        assert_eq!(reg.unregister_extension_actions("acme_meters"), 0);
        assert_eq!(reg.deferred_extension_overrides().count(), 0);
    }

    #[test]
    fn try_reset_user_triggers_surfaces_conflict_without_mutating_state() {
        let mut reg = ActionRegistry::builtins();
        let play_stop = ActionId::builtin("play_stop");
        let toggle_loop = ActionId::builtin("toggle_loop");
        reg.set_user_triggers(&play_stop, vec!["J".parse().unwrap()])
            .unwrap();
        reg.set_user_triggers(&toggle_loop, vec!["Space".parse().unwrap()])
            .unwrap();

        assert!(matches!(
            reg.try_reset_user_triggers(&play_stop),
            Err(RegistryError::TriggerConflict(_))
        ));
        assert!(reg.has_explicit_override(&play_stop));
        assert_eq!(
            reg.primary_shortcut_label(&play_stop, false).as_deref(),
            Some("J")
        );

        reg.reset_user_triggers(&play_stop);
        assert_eq!(
            reg.primary_shortcut_label(&play_stop, false).as_deref(),
            Some("J")
        );
    }
}
