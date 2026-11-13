use std::io::{self, Write};
use std::process::Command;

use purloom_app::{
    format_listing, write_listing, DeviceListing, DeviceReport, NOT_BUILT_MESSAGE,
    NO_DEVICES_MESSAGE,
};
use purloom_engine::{BufferCaps, CapRange, DeviceCaps, DeviceFormat};

fn caps(default_rate: Option<u32>, ranges: &[CapRange]) -> DeviceCaps {
    DeviceCaps {
        default_rate,
        ranges: ranges.to_vec(),
    }
}

fn range(
    channels: u16,
    rate_min: u32,
    rate_max: u32,
    format: Option<DeviceFormat>,
    buffer: BufferCaps,
) -> CapRange {
    CapRange {
        channels,
        rate_min,
        rate_max,
        format,
        buffer,
    }
}

fn report(
    id: &str,
    description: &str,
    is_default: bool,
    default_config: Option<&str>,
    caps: Result<DeviceCaps, &str>,
) -> DeviceReport {
    DeviceReport {
        id: id.to_owned(),
        description: description.to_owned(),
        is_default,
        default_config: default_config.map(str::to_owned),
        caps: caps.map_err(str::to_owned),
    }
}

fn six_devices() -> DeviceListing {
    let wide = BufferCaps::Range { min: 64, max: 4096 };
    DeviceListing::Devices(vec![
        report(
            "alsa:default",
            "Default Audio Device",
            true,
            Some("48000 Hz 2 ch f32"),
            Ok(caps(
                Some(48_000),
                &[range(2, 44_100, 96_000, Some(DeviceFormat::F32), wide)],
            )),
        ),
        report(
            "alsa:plughw:CARD=PCH,DEV=0",
            "HDA Intel PCH, ALC3220 Analog\nHardware device",
            false,
            Some("44100 Hz 2 ch i16"),
            Ok(caps(
                Some(44_100),
                &[range(
                    2,
                    44_100,
                    44_100,
                    Some(DeviceFormat::I16),
                    BufferCaps::Unknown,
                )],
            )),
        ),
        report(
            "alsa:hw:CARD=Z,DEV=0",
            "Six channel card",
            false,
            None,
            Ok(caps(
                None,
                &[range(
                    6,
                    48_000,
                    48_000,
                    Some(DeviceFormat::I32),
                    BufferCaps::Range { min: 0, max: 0 },
                )],
            )),
        ),
        report(
            "alsa:hw:CARD=U,DEV=0",
            "Unsigned only",
            false,
            Some("48000 Hz 2 ch u16"),
            Ok(caps(
                Some(48_000),
                &[range(2, 48_000, 48_000, None, BufferCaps::Unknown)],
            )),
        ),
        report(
            "alsa:dmix:CARD=PCH,DEV=0",
            "Busy mixer",
            false,
            Some("48000 Hz 2 ch f32"),
            Err("the output device is busy"),
        ),
        report(
            "alsa:pipewire",
            "PipeWire Sound Server",
            false,
            Some("48000 Hz 2 ch f32"),
            Ok(caps(
                Some(48_000),
                &[range(2, 48_000, 48_000, Some(DeviceFormat::F32), wide)],
            )),
        ),
    ])
}

const SIX_DEVICES: &str = "  alsa:pipewire | PipeWire Sound Server | default 48000 Hz 2 ch f32 | choice 48000 Hz 2 ch f32 buffer 512
* alsa:default | Default Audio Device | default 48000 Hz 2 ch f32 | choice 48000 Hz 2 ch f32 buffer 512
  alsa:plughw:CARD=PCH,DEV=0 | HDA Intel PCH, ALC3220 Analog Hardware device | default 44100 Hz 2 ch i16 | choice 44100 Hz 2 ch i16 buffer default
  alsa:hw:CARD=Z,DEV=0 | Six channel card | default none | choice 48000 Hz 6 ch i32 buffer default
  alsa:hw:CARD=U,DEV=0 | Unsigned only | default 48000 Hz 2 ch u16 | no choice: the device offers no f32, i32 or i16 output
  alsa:dmix:CARD=PCH,DEV=0 | Busy mixer | default 48000 Hz 2 ch f32 | unavailable: the output device is busy
";

#[test]
fn each_device_is_one_line_with_its_negotiated_choice_and_bridges_come_first() {
    assert_eq!(format_listing(&six_devices()), SIX_DEVICES);
}

#[test]
fn only_alsa_ids_are_reordered_and_equal_ranks_keep_the_order_of_the_host() {
    let plain = |id: &str| report(id, "d", false, None, Ok(caps(None, &[])));
    let listing = DeviceListing::Devices(vec![
        plain("wasapi:b"),
        plain("alsa:hw:CARD=B,DEV=0"),
        plain("alsa:plughw:CARD=A,DEV=0"),
        plain("alsa:pulse"),
        plain("coreaudio:a"),
        plain("alsa:default"),
        plain("alsa:pipewire:extra"),
        plain("alsa:hw:CARD=A,DEV=0"),
        plain("jack:default"),
    ]);
    let order: Vec<String> = format_listing(&listing)
        .lines()
        .map(|line| line[2..].split(" | ").next().unwrap().to_owned())
        .collect();
    assert_eq!(
        order,
        [
            "alsa:pulse",
            "alsa:pipewire:extra",
            "alsa:default",
            "alsa:plughw:CARD=A,DEV=0",
            "wasapi:b",
            "alsa:hw:CARD=B,DEV=0",
            "coreaudio:a",
            "alsa:hw:CARD=A,DEV=0",
            "jack:default",
        ]
    );
}

#[test]
fn a_device_without_ranges_reports_that_it_has_no_choice() {
    let listing = DeviceListing::Devices(vec![report(
        "alsa:null",
        "Discard all samples",
        false,
        None,
        Ok(caps(None, &[])),
    )]);
    assert_eq!(
        format_listing(&listing),
        "  alsa:null | Discard all samples | default none | no choice: the device reports no output configurations\n"
    );
}

#[test]
fn no_devices_is_said_in_one_line() {
    assert_eq!(
        format_listing(&DeviceListing::Devices(Vec::new())),
        "no output devices\n"
    );
    assert_eq!(NO_DEVICES_MESSAGE, "no output devices");
}

#[test]
fn a_binary_without_the_audio_backend_says_so_in_one_line() {
    assert_eq!(
        format_listing(&DeviceListing::NotBuilt),
        "audio backend not built into this binary (enable the linux-audio feature)\n"
    );
    assert_eq!(
        NOT_BUILT_MESSAGE,
        "audio backend not built into this binary (enable the linux-audio feature)"
    );
}

#[test]
fn an_unavailable_audio_system_is_said_in_one_line() {
    assert_eq!(
        format_listing(&DeviceListing::Unavailable(
            "ALSA is not available:\nno card".into()
        )),
        "audio system unavailable: ALSA is not available: no card\n"
    );
}

struct Sink(Vec<u8>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Closed;

impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn every_listing_exits_zero_whatever_it_holds() {
    for (listing, text) in [
        (DeviceListing::Devices(Vec::new()), "no output devices\n"),
        (DeviceListing::NotBuilt, "audio backend not built"),
        (DeviceListing::Unavailable("x".into()), "unavailable: x"),
        (six_devices(), "alsa:default"),
    ] {
        let mut sink = Sink(Vec::new());
        assert_eq!(write_listing(&listing, &mut sink), 0, "{listing:?}");
        let written = String::from_utf8(sink.0).unwrap();
        assert!(written.contains(text), "{written}");
        assert!(written.ends_with('\n'));
    }
}

#[test]
fn a_closed_output_is_the_only_way_to_a_nonzero_exit() {
    assert_eq!(write_listing(&six_devices(), &mut Closed), 1);
    assert_eq!(
        write_listing(&DeviceListing::Devices(Vec::new()), &mut Closed),
        1
    );
}

#[test]
fn the_binary_lists_devices_and_exits_zero_without_opening_a_stream() {
    let output = Command::new(env!("CARGO_BIN_EXE_purloom"))
        .arg("devices")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.trim().is_empty());
    assert!(stdout.ends_with('\n'), "{stdout:?}");
}

#[cfg(not(any(windows, target_os = "macos", feature = "linux-audio")))]
#[test]
fn a_default_build_prints_the_unbuilt_message_and_exits_zero() {
    let output = Command::new(env!("CARGO_BIN_EXE_purloom"))
        .arg("devices")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{NOT_BUILT_MESSAGE}\n")
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn the_usage_line_names_the_devices_command_and_extra_arguments_are_a_usage_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_purloom"))
        .args(["devices", "extra"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let usage = String::from_utf8_lossy(&output.stderr);
    assert!(usage.contains("| devices |"), "{usage}");
}
