use crate::{Error, InvariantViolation, Result};

const MAX_COMPONENT_BYTES: usize = 255;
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
        && !path
            .chars()
            .any(|character| character < '\u{20}' || FORBIDDEN_CHARACTERS.contains(&character))
        && path.split('/').all(is_valid_component);
    if valid {
        Ok(())
    } else {
        Err(Error::InvariantViolation(InvariantViolation::AssetPath))
    }
}

pub(crate) fn path_key(path: &str) -> String {
    path.to_lowercase()
}

fn is_valid_component(component: &str) -> bool {
    !matches!(component, "" | "." | "..")
        && component.len() <= MAX_COMPONENT_BYTES
        && !component.ends_with(['.', ' '])
        && !is_reserved_device(component)
}

fn is_reserved_device(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    RESERVED_DEVICES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(stem))
}
