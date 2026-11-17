use std::fmt;

use crate::{Error, InvariantViolation, Result};

pub const MAX_NAME_BYTES: usize = 128;
const MAX_TRACK_NAME_SCALARS: usize = 128;

pub(crate) fn is_direction_or_zero_width(character: char) -> bool {
    matches!(
        character,
        '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// Accepts 1 to 128 scalar values with no control, direction or zero-width character and a visible one.
pub fn validate_track_name(name: &str) -> Result<()> {
    let mut scalars = 0;
    let mut visible = false;
    for character in name.chars() {
        scalars += 1;
        if scalars > MAX_TRACK_NAME_SCALARS
            || character.is_control()
            || is_direction_or_zero_width(character)
        {
            return Err(Error::InvariantViolation(InvariantViolation::TrackName));
        }
        visible |= !character.is_whitespace();
    }
    if visible {
        Ok(())
    } else {
        Err(Error::InvariantViolation(InvariantViolation::TrackName))
    }
}

fn is_valid(name: &str) -> bool {
    (1..=MAX_NAME_BYTES).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

macro_rules! name_type {
    ($name:ident, $violation:ident) => {
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Accepts 1 to 128 ASCII letters, digits, `.`, `_` and `-`.
            pub fn new(name: impl Into<String>) -> Result<Self> {
                let name = name.into();
                if is_valid(&name) {
                    Ok(Self(name))
                } else {
                    Err(Error::InvariantViolation(InvariantViolation::$violation))
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

name_type!(ModuleKind, ModuleKind);
name_type!(ParamKey, ParamKey);
