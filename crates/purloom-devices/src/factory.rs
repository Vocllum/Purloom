#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Template {
    pub kind: &'static str,
    pub version: u32,
    pub json: &'static str,
}

pub const DRUM_KIT_KIND: &str = "purloom.drum-kit";

pub const TEMPLATES: &[Template] = &[
    Template {
        kind: "purloom.basic-synth",
        version: 1,
        json: include_str!("../factory/basic-synth-1.json"),
    },
    Template {
        kind: "purloom.gain-effect",
        version: 1,
        json: include_str!("../factory/gain-1.json"),
    },
    Template {
        kind: "purloom.peak-eq",
        version: 1,
        json: include_str!("../factory/peak-eq-1.json"),
    },
    Template {
        kind: DRUM_KIT_KIND,
        version: 1,
        json: include_str!("../factory/drum-kit-1.json"),
    },
    Template {
        kind: "purloom.mod-matrix-voice",
        version: 1,
        json: include_str!("../factory/mod-matrix-voice-1.json"),
    },
    Template {
        kind: "purloom.feedback-echo",
        version: 1,
        json: include_str!("../factory/feedback-echo-1.json"),
    },
    Template {
        kind: "purloom.audio-rate-fm",
        version: 1,
        json: include_str!("../factory/audio-rate-fm-1.json"),
    },
    Template {
        kind: "purloom.reverb",
        version: 1,
        json: include_str!("../factory/reverb-1.json"),
    },
    Template {
        kind: "purloom.delay",
        version: 1,
        json: include_str!("../factory/delay-1.json"),
    },
    Template {
        kind: "purloom.compressor",
        version: 1,
        json: include_str!("../factory/compressor-1.json"),
    },
    Template {
        kind: "purloom.chorus",
        version: 1,
        json: include_str!("../factory/chorus-1.json"),
    },
    Template {
        kind: "purloom.wavetable-synth",
        version: 1,
        json: include_str!("../factory/wavetable-synth-1.json"),
    },
    Template {
        kind: "purloom.fm-synth",
        version: 1,
        json: include_str!("../factory/fm-synth-1.json"),
    },
    Template {
        kind: "purloom.drum-machine",
        version: 1,
        json: include_str!("../factory/drum-machine-1.json"),
    },
];
