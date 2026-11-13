use std::io::Write;

use purloom_engine::{negotiate, BufferChoice, Choice, DeviceCaps, DeviceFormat, Preference};

pub const NO_DEVICES_MESSAGE: &str = "no output devices";
pub const NOT_BUILT_MESSAGE: &str =
    "audio backend not built into this binary (enable the linux-audio feature)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceReport {
    pub id: String,
    pub description: String,
    pub is_default: bool,
    pub default_config: Option<String>,
    pub caps: Result<DeviceCaps, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceListing {
    NotBuilt,
    Unavailable(String),
    Devices(Vec<DeviceReport>),
}

pub fn format_listing(listing: &DeviceListing) -> String {
    match listing {
        DeviceListing::NotBuilt => format!("{NOT_BUILT_MESSAGE}\n"),
        DeviceListing::Unavailable(reason) => {
            format!("audio system unavailable: {}\n", one_line(reason))
        }
        DeviceListing::Devices(devices) if devices.is_empty() => format!("{NO_DEVICES_MESSAGE}\n"),
        DeviceListing::Devices(devices) => {
            let mut ordered: Vec<&DeviceReport> = devices.iter().collect();
            ordered.sort_by_key(|device| list_rank(&device.id));
            let mut text = String::new();
            for device in ordered {
                text.push_str(&device_line(device));
                text.push('\n');
            }
            text
        }
    }
}

/// Sound-server bridges first, then ALSA's `default`, then `plughw:`, then the rest in the order the host gave.
fn list_rank(id: &str) -> u8 {
    match id.strip_prefix("alsa:") {
        Some(device) if device.starts_with("pipewire") || device.starts_with("pulse") => 0,
        Some("default") => 1,
        Some(device) if device.starts_with("plughw:") => 2,
        _ => 3,
    }
}

/// Writes the listing and returns the exit code: 0, or 1 when `out` cannot be written.
pub fn write_listing(listing: &DeviceListing, out: &mut dyn Write) -> u8 {
    let written = out
        .write_all(format_listing(listing).as_bytes())
        .and_then(|()| out.flush());
    u8::from(written.is_err())
}

/// Runs `purloom devices`: lists the default host's output devices without opening a stream.
pub fn devices_command(out: &mut dyn Write) -> u8 {
    write_listing(&enumerate_output_devices(), out)
}

#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
pub fn enumerate_output_devices() -> DeviceListing {
    super::cpal_backend::list_output_devices()
}

#[cfg(not(any(windows, target_os = "macos", feature = "linux-audio")))]
pub fn enumerate_output_devices() -> DeviceListing {
    DeviceListing::NotBuilt
}

fn device_line(device: &DeviceReport) -> String {
    let marker = if device.is_default { '*' } else { ' ' };
    let default = device
        .default_config
        .as_deref()
        .map_or_else(|| "none".to_owned(), one_line);
    let choice = match &device.caps {
        Ok(caps) => match negotiate(caps, &Preference::default()) {
            Ok(choice) => format!("choice {}", describe_choice(&choice)),
            Err(error) => format!("no choice: {error}"),
        },
        Err(reason) => format!("unavailable: {}", one_line(reason)),
    };
    format!(
        "{marker} {} | {} | default {default} | {choice}",
        one_line(&device.id),
        one_line(&device.description)
    )
}

fn describe_choice(choice: &Choice) -> String {
    let format = match choice.format {
        DeviceFormat::F32 => "f32",
        DeviceFormat::I32 => "i32",
        DeviceFormat::I16 => "i16",
    };
    let buffer = match choice.buffer {
        BufferChoice::Default => "default".to_owned(),
        BufferChoice::Fixed(frames) => frames.to_string(),
    };
    format!(
        "{} Hz {} ch {format} buffer {buffer}",
        choice.rate, choice.channels
    )
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
