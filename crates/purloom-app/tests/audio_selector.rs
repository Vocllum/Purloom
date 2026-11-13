use purloom_app::{DeviceSelector, SelectorError};

fn id(text: &str) -> DeviceSelector {
    DeviceSelector::Id(text.to_owned())
}

#[test]
fn the_keyword_and_ids_with_a_host_prefix_are_accepted() {
    let accepted = [
        ("default", DeviceSelector::Default),
        ("alsa:default", id("alsa:default")),
        ("alsa:hw:CARD=PCH,DEV=0", id("alsa:hw:CARD=PCH,DEV=0")),
        (
            "wasapi:{0.0.0.00000000}.{8b9d1a7e-1111-2222-3333-444455556666}",
            id("wasapi:{0.0.0.00000000}.{8b9d1a7e-1111-2222-3333-444455556666}"),
        ),
        (
            "coreaudio:BuiltInSpeakerDevice",
            id("coreaudio:BuiltInSpeakerDevice"),
        ),
        ("jack:system", id("jack:system")),
        (
            "pipewire:alsa_output.pci-0000_00_1f.3.analog-stereo",
            id("pipewire:alsa_output.pci-0000_00_1f.3.analog-stereo"),
        ),
        ("pulseaudio:sink0", id("pulseaudio:sink0")),
        ("asio:Focusrite USB ASIO", id("asio:Focusrite USB ASIO")),
        ("null:null", id("null:null")),
        ("aaudio:1", id("aaudio:1")),
        ("audioworklet:default", id("audioworklet:default")),
        ("custom:x", id("custom:x")),
        ("webaudio:default", id("webaudio:default")),
    ];
    for (text, expected) in accepted {
        assert_eq!(text.parse::<DeviceSelector>(), Ok(expected), "{text}");
    }
}

#[test]
fn device_names_and_malformed_ids_are_refused() {
    let names = [
        "Speakers (Realtek High Definition Audio)",
        "MacBook Pro Speakers",
        "HDA Intel PCH, ALC3220 Analog",
        "Built-in Output",
        "Headphones",
        "USB Audio Device",
        "Default",
        "DEFAULT",
        "default ",
        " default",
        "alsa",
        "alsa:",
        ":default",
        "ALSA:default",
        "Wasapi:default",
        "oss:dsp",
        "hw:0,0",
        "alsa :default",
        "alsa:default ",
        " alsa:default",
        "alsa:de\nfault",
        "alsa:de\tfault",
        "alsa:default\0",
    ];
    for text in names {
        assert_eq!(
            text.parse::<DeviceSelector>(),
            Err(SelectorError::NotAnId(text.to_owned())),
            "{text:?}"
        );
    }
    assert_eq!("".parse::<DeviceSelector>(), Err(SelectorError::Empty));
}

#[test]
fn display_prints_what_parse_reads() {
    assert_eq!(DeviceSelector::Default.to_string(), "default");
    for text in [
        "default",
        "alsa:default",
        "alsa:hw:CARD=PCH,DEV=0",
        "wasapi:{0.0.0.00000000}.{8b9d1a7e}",
        "coreaudio:BuiltInSpeakerDevice",
        "asio:Focusrite USB ASIO",
    ] {
        let selector: DeviceSelector = text.parse().unwrap();
        assert_eq!(selector.to_string(), text);
        assert_eq!(selector.to_string().parse(), Ok(selector));
    }
}

#[test]
fn the_error_texts_name_the_problem() {
    let empty = SelectorError::Empty.to_string();
    assert!(empty.contains("empty"), "{empty}");
    let name = SelectorError::NotAnId("Speakers".to_owned()).to_string();
    assert!(name.contains("\"Speakers\""), "{name}");
    assert!(name.contains("purloom devices"), "{name}");
    let boxed: Box<dyn std::error::Error> = Box::new(SelectorError::Empty);
    assert_eq!(boxed.to_string(), empty);
}
