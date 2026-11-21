use std::{fmt, str::FromStr};

use purloom_ui::{Key, Modifiers};

pub(crate) const LETTERS: [Key; 26] = {
    use Key::*;
    [
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    ]
};
pub(crate) const DIGITS: [Key; 10] = {
    use Key::*;
    [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ]
};

const NAMED: &[(Key, &str, &str)] = &[
    (Key::Left, "Left", "Left"),
    (Key::Right, "Right", "Right"),
    (Key::Up, "Up", "Up"),
    (Key::Down, "Down", "Down"),
    (Key::Home, "Home", "Home"),
    (Key::End, "End", "End"),
    (Key::PageUp, "PageUp", "Page Up"),
    (Key::PageDown, "PageDown", "Page Down"),
    (Key::Space, "Space", "Space"),
    (Key::Enter, "Enter", "Enter"),
    (Key::Escape, "Escape", "Esc"),
    (Key::Tab, "Tab", "Tab"),
    (Key::Backspace, "Backspace", "Backspace"),
    (Key::Delete, "Delete", "Del"),
    (Key::Comma, "Comma", ","),
    (Key::Period, "Period", "."),
    (Key::Slash, "Slash", "/"),
    (Key::Plus, "Plus", "+"),
    (Key::Minus, "Minus", "-"),
];

fn key_from_name(name: &str) -> Option<Key> {
    match name.as_bytes() {
        [letter @ b'A'..=b'Z'] => Some(LETTERS[usize::from(letter - b'A')]),
        [digit @ b'0'..=b'9'] => Some(DIGITS[usize::from(digit - b'0')]),
        _ => NAMED
            .iter()
            .find_map(|&(key, token, _)| (token == name).then_some(key)),
    }
}

fn key_name(key: Key, label: bool) -> String {
    if let Some(index) = LETTERS.iter().position(|letter| *letter == key) {
        return char::from(b'A' + index as u8).to_string();
    }
    if let Some(index) = DIGITS.iter().position(|digit| *digit == key) {
        return char::from(b'0' + index as u8).to_string();
    }
    NAMED
        .iter()
        .find(|(named, _, _)| *named == key)
        .map_or_else(
            || format!("{key:?}"),
            |&(_, token, text)| if label { text } else { token }.to_owned(),
        )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub key: Key,
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Shortcut {
    pub fn capture(mac: bool, key: Key, modifiers: Modifiers) -> Option<Self> {
        if matches!(key, Key::Other(_)) || modifiers.primary_for(!mac) {
            return None;
        }
        Some(Self {
            key,
            primary: modifiers.primary_for(mac),
            shift: modifiers.shift,
            alt: modifiers.alt,
        })
    }

    pub(super) fn format(self, primary: &str, alt: &str, label: bool) -> String {
        let mut text = String::new();
        for (held, name) in [
            (self.primary, primary),
            (self.alt, alt),
            (self.shift, "Shift"),
        ] {
            if held {
                text.push_str(name);
                text.push('+');
            }
        }
        text.push_str(&key_name(self.key, label));
        text
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format("Primary", "Alt", false))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutParseError;

impl fmt::Display for ShortcutParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("expected a supported key preceded by optional Primary+, Alt+ or Shift+")
    }
}

impl std::error::Error for ShortcutParseError {}

impl FromStr for Shortcut {
    type Err = ShortcutParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut parts = text.split('+');
        let key = parts
            .next_back()
            .and_then(key_from_name)
            .ok_or(ShortcutParseError)?;
        let mut shortcut = Self {
            key,
            primary: false,
            shift: false,
            alt: false,
        };
        for part in parts {
            let held = match part {
                "Primary" => &mut shortcut.primary,
                "Alt" => &mut shortcut.alt,
                "Shift" => &mut shortcut.shift,
                _ => return Err(ShortcutParseError),
            };
            if std::mem::replace(held, true) {
                return Err(ShortcutParseError);
            }
        }
        Ok(shortcut)
    }
}
