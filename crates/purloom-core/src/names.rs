use std::fmt;

use crate::{Error, InvariantViolation, Result};

const MAX_NAME_BYTES: usize = 128;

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
