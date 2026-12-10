use crate::{Error, InvariantViolation, Result};

pub const MAX_COMPONENT_BYTES: usize = 255;
const MAX_PATH_BYTES: usize = 1_024;
const FORBIDDEN_CHARACTERS: [char; 8] = ['\\', ':', '"', '*', '<', '>', '?', '|'];
const RESERVED_DEVICES: [&str; 30] = [
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM0",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "LPT0",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

pub(crate) fn validate_rel_path(path: &str) -> Result<()> {
    let valid = !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.chars().any(is_forbidden_character)
        && path.split('/').all(is_valid_component);
    if valid {
        Ok(())
    } else {
        Err(Error::InvariantViolation(InvariantViolation::AssetPath))
    }
}

/// The form under which two asset paths count as the same file on a case-insensitive disk.
pub fn path_key(path: &str) -> String {
    path.to_lowercase()
}

/// Control characters (C0, DEL, C1) and the Windows-forbidden `\ : " * < > ? |`.
pub fn is_forbidden_character(character: char) -> bool {
    character.is_control() || FORBIDDEN_CHARACTERS.contains(&character)
}

/// Rejects Windows reserved device stems (CON, PRN, AUX, NUL, COM0-9/¹-³, LPT0-9/¹-³) before the first dot, trimming trailing spaces.
pub fn is_reserved_device_name(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    RESERVED_DEVICES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(stem))
}

fn is_valid_component(component: &str) -> bool {
    !matches!(component, "" | "." | "..")
        && component.len() <= MAX_COMPONENT_BYTES
        && !component.ends_with(['.', ' '])
        && !is_reserved_device_name(component)
}
