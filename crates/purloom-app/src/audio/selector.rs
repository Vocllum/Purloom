use std::fmt;
use std::str::FromStr;

const HOSTS: [&str; 12] = [
    "aaudio",
    "alsa",
    "asio",
    "audioworklet",
    "coreaudio",
    "custom",
    "jack",
    "null",
    "pipewire",
    "pulseaudio",
    "wasapi",
    "webaudio",
];

/// Which output device to use: the system default or one device id as `purloom devices` prints it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceSelector {
    Default,
    Id(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectorError {
    Empty,
    NotAnId(String),
}

impl fmt::Display for SelectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the device selector is empty"),
            Self::NotAnId(text) => write!(
                f,
                "{text:?} is not a device id; use \"default\" or an id from `purloom devices`, which starts with the audio host and a colon"
            ),
        }
    }
}

impl std::error::Error for SelectorError {}

impl fmt::Display for DeviceSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => f.write_str("default"),
            Self::Id(id) => f.write_str(id),
        }
    }
}

impl FromStr for DeviceSelector {
    type Err = SelectorError;

    fn from_str(text: &str) -> Result<Self, SelectorError> {
        if text.is_empty() {
            return Err(SelectorError::Empty);
        }
        if text == "default" {
            return Ok(Self::Default);
        }
        let has_host = text
            .split_once(':')
            .is_some_and(|(host, device)| HOSTS.contains(&host) && !device.is_empty());
        if has_host && text.trim() == text && !text.chars().any(char::is_control) {
            Ok(Self::Id(text.to_owned()))
        } else {
            Err(SelectorError::NotAnId(text.to_owned()))
        }
    }
}
