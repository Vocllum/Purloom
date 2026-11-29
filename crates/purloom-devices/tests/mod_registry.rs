mod common;
mod modsupport;

use modsupport::{
    build, call, def, defaults, expect_description, flat, period, silent, ParamRow, PortRow,
};
use purloom_devices::Dir::{In, Out};
use purloom_devices::Domain::{Audio, Control, Event};
use purloom_devices::ScopeCap::{Either, Reduce, Voice};
use purloom_devices::{
    check_wire_keys, Conversion, Curve, ModuleDescription, ModuleRegistry, ScopeCap, Unit,
    WireError,
};

const KINDS: [&str; 8] = [
    "purloom.note",
    "purloom.osc",
    "purloom.lowpass",
    "purloom.vca",
    "purloom.adsr",
    "purloom.math",
    "purloom.range",
    "purloom.voice-sum",
];
const WRAPPER_KINDS: usize = 5;
const COSTS: [u32; 8] = [2, 40, 12, 2, 6, 1, 1, 1];
const STATEFUL: [&str; 4] = [
    "purloom.note",
    "purloom.osc",
    "purloom.lowpass",
    "purloom.adsr",
];

fn table(kind: &str, scope: ScopeCap, ports: &[PortRow<'_>], params: &[ParamRow<'_>]) {
    expect_description(&def(kind), kind, scope, ports, params);
}

#[test]
fn every_description_is_the_contract_table() {
    let linear = |id, default| (id, -16.0, 16.0, default, Curve::Linear);
    let time = |id, default| (id, 0.001, 10.0, default, Curve::Exponential);
    let note_ports = [("events", Event, In, false), ("pitch", Control, Out, false)];
    let more = [
        ("velocity", Control, Out, false),
        ("gate", Audio, Out, false),
    ];
    let note: Vec<PortRow<'_>> = note_ports.into_iter().chain(more).collect();
    table(
        "purloom.note",
        Voice,
        &note,
        &[("voices", 1.0, 64.0, 8.0, Curve::Stepped { levels: 64 })],
    );
    let osc = [("pitch", Control, In, false), ("out", Audio, Out, false)];
    let (wave, tune) = (
        Curve::Stepped { levels: 4 },
        ("tune", -24.0, 24.0, 0.0, Curve::Linear),
    );
    table(
        "purloom.osc",
        Either,
        &osc,
        &[("wave", 0.0, 3.0, 0.0, wave), tune],
    );
    let mono = [("in", Audio, In, false), ("out", Audio, Out, false)];
    let (cutoff, q) = (("cutoff", 20.0, 20_000.0, 1_000.0), ("q", 0.1, 40.0, 0.707));
    let curve = |(id, min, max, default): (&'static str, f32, f32, f32)| {
        (id, min, max, default, Curve::Exponential)
    };
    table("purloom.lowpass", Either, &mono, &[curve(cutoff), curve(q)]);
    let vca = [
        ("in", Audio, In, false),
        ("gain", Audio, In, true),
        ("out", Audio, Out, false),
    ];
    table(
        "purloom.vca",
        Either,
        &vca,
        &[("gain", 0.0, 1.0, 1.0, Curve::Linear)],
    );
    let adsr = [("gate", Audio, In, false), ("env", Audio, Out, false)];
    let sustain = ("sustain", 0.0, 1.0, 0.7, Curve::Linear);
    table(
        "purloom.adsr",
        Either,
        &adsr,
        &[
            time("attack", 0.005),
            time("decay", 0.1),
            sustain,
            time("release", 0.2),
        ],
    );
    let math = [
        ("a", Control, In, true),
        ("b", Control, In, true),
        ("out", Control, Out, false),
    ];
    let (op, mix, clamp_mode) = (
        ("op", 0.0, 5.0, 0.0, Curve::Stepped { levels: 6 }),
        ("mix", 0.0, 1.0, 0.5, Curve::Linear),
        ("clamp_mode", 0.0, 2.0, 0.0, Curve::Stepped { levels: 3 }),
    );
    let params = [
        linear("a", 0.0),
        linear("b", 0.0),
        op,
        linear("scale", 1.0),
        linear("offset", 0.0),
        mix,
        clamp_mode,
    ];
    table("purloom.math", Either, &math, &params);
    let range = [("in", Control, In, false), ("out", Control, Out, false)];
    let params = [
        linear("in_min", 0.0),
        linear("in_max", 1.0),
        linear("out_min", 0.0),
        linear("out_max", 1.0),
    ];
    table("purloom.range", Either, &range, &params);
    table("purloom.voice-sum", Reduce, &mono, &[]);
    let unit = |kind: &str, key: &str| def(kind).description.port(key).unwrap().unit;
    let units = [
        unit("purloom.note", "pitch"),
        unit("purloom.osc", "pitch"),
        unit("purloom.lowpass", "cutoff"),
        unit("purloom.math", "a"),
        unit("purloom.math", "b"),
    ];
    assert_eq!(
        units,
        [
            Unit::Semitones,
            Unit::Semitones,
            Unit::Hertz,
            Unit::Any,
            Unit::Any
        ]
    );
    for kind in KINDS {
        for p in def(kind).description.params.definitions() {
            let fixed = (kind, p.id().as_str()) == ("purloom.note", "voices");
            let flags = (p.is_live(), p.spec().is_modulatable());
            assert_eq!(flags, (!fixed, !fixed), "{kind} {}", p.id());
        }
    }
}

#[test]
fn builtin_holds_every_new_kind_beside_the_legacy_entries_without_duplicates() {
    let mut registry = ModuleRegistry::builtin();
    let legacy = [
        "purloom.gain",
        "purloom.peq",
        "purloom.reverb",
        "purloom.delay",
        "purloom.compressor",
        "purloom.chorus",
    ];
    let additional = [
        "purloom.keyfilter",
        "purloom.sampler",
        "purloom.stereo-voice-sum",
        "purloom.audio-math",
        "purloom.feedback_delay",
        "purloom.wavetable-osc",
        "purloom.fm-voice",
        "purloom.drum-pad-bank",
    ];
    assert_eq!(registry.entries().len(), legacy.len());
    for kind in legacy {
        assert!(registry.get(kind, 1).is_some() && registry.module(kind, 1).is_some());
    }
    for kind in KINDS {
        assert!(
            registry.get(kind, 1).is_none() && registry.module(kind, 2).is_none(),
            "{kind}"
        );
        let refused = registry.register_module(def(kind)).unwrap_err();
        assert_eq!((refused.kind, refused.version), (kind, 1));
    }
    for kind in additional {
        assert!(registry.get(kind, 1).is_none() && registry.module(kind, 2).is_none());
        let refused = registry.register_module(def(kind)).unwrap_err();
        assert_eq!((refused.kind, refused.version), (kind, 1));
    }
    assert_eq!(
        registry.modules().len(),
        KINDS.len() + legacy.len() + WRAPPER_KINDS + additional.len()
    );
    for def in registry.modules() {
        let d = &def.description;
        assert!(std::ptr::eq(
            registry.module(d.kind, d.version).unwrap(),
            def
        ));
    }
    let mut next = def("purloom.math");
    next.description.version = 2;
    registry.register_module(next).unwrap();
    assert_eq!(registry.modules().last().unwrap().description.version, 2);
    assert_eq!(registry.entries().len(), legacy.len());
    assert!(registry.module("test.tap", 1).is_none());
}

#[test]
fn every_description_passes_the_module_validation_and_every_default_maps_back() {
    for (kind, cost) in KINDS.into_iter().zip(COSTS) {
        let d = def(kind).description;
        let rebuilt = ModuleDescription::new(
            d.kind,
            d.version,
            d.ports.to_vec(),
            d.params.clone(),
            d.caps,
        );
        assert_eq!(rebuilt.as_ref(), Ok(&d), "{kind}");
        for definition in d.params.definitions() {
            let spec = definition.spec();
            assert_eq!(
                spec.denormalize(spec.default_normalized()),
                spec.default_value(),
                "{kind}"
            );
            assert!(
                d.port(definition.id().as_str()).is_some(),
                "{kind} {}",
                definition.id()
            );
        }
        assert_eq!(d.caps.cost, cost, "{kind}");
        assert_eq!(d.caps.state_bytes > 0, STATEFUL.contains(&kind), "{kind}");
    }
}

#[test]
fn an_audio_input_without_samples_reads_as_silence() {
    for kind in [
        "purloom.vca",
        "purloom.lowpass",
        "purloom.adsr",
        "purloom.voice-sum",
    ] {
        let d = def(kind);
        let mut module = build(&d, 48_000, &defaults(&d));
        let ins: Vec<_> = d.description.ports.iter().map(|_| silent()).collect();
        let params: Vec<_> = defaults(&d).into_iter().map(flat).collect();
        let out = call(module.as_mut(), period(0), &ins, &params);
        assert!(out.audio.iter().flatten().all(|x| *x == 0.0), "{kind}");
    }
}

#[test]
fn the_fixture_wires_are_accepted_and_the_wrong_ones_refused() {
    let wire = |from: (&str, &str), to: (&str, &str)| {
        check_wire_keys(
            &def(from.0).description,
            from.1,
            &def(to.0).description,
            to.1,
        )
    };
    let direct = [
        (("purloom.note", "pitch"), ("purloom.osc", "pitch")),
        (("purloom.note", "gate"), ("purloom.adsr", "gate")),
        (("purloom.osc", "out"), ("purloom.lowpass", "in")),
        (("purloom.math", "out"), ("purloom.lowpass", "cutoff")),
        (("purloom.adsr", "env"), ("purloom.vca", "gain")),
        (("purloom.lowpass", "out"), ("purloom.vca", "in")),
        (("purloom.vca", "out"), ("purloom.voice-sum", "in")),
        (("purloom.range", "out"), ("purloom.math", "a")),
    ];
    for (from, to) in direct {
        assert_eq!(wire(from, to), Ok(Conversion::Direct), "{from:?} {to:?}");
    }
    assert_eq!(
        wire(("purloom.note", "pitch"), ("purloom.vca", "gain")),
        Ok(Conversion::Ramp)
    );
    assert_eq!(
        wire(("purloom.adsr", "env"), ("purloom.math", "a")),
        Ok(Conversion::Sample)
    );
    assert_eq!(
        wire(("purloom.note", "gate"), ("purloom.gain", "in")),
        Ok(Conversion::Duplicate)
    );
    let events = ("purloom.note", "events");
    assert_eq!(wire(("purloom.osc", "out"), events), Err(WireError::Domain));
    assert_eq!(
        wire(("purloom.math", "out"), events),
        Err(WireError::Domain)
    );
    assert_eq!(
        wire(("purloom.osc", "pitch"), ("purloom.lowpass", "in")),
        Err(WireError::Direction)
    );
    assert_eq!(
        wire(events, ("purloom.osc", "pitch")),
        Err(WireError::Direction)
    );
    assert_eq!(
        wire(("purloom.gain", "out"), ("purloom.math", "a")),
        Err(WireError::Channels)
    );
    assert_eq!(
        wire(("purloom.osc", "out"), ("purloom.lowpass", "nope")),
        Err(WireError::UnknownPort)
    );
}
