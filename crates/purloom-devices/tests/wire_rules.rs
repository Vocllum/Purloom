use purloom_devices::{
    check_wire, check_wire_keys, Conversion, Curve, Dir, Domain, ModuleDescription, ModuleRegistry,
    ParameterDefinition, ParameterId, ParameterSet, ParameterSpec, PortDesc, Unit, WireError,
};

use Conversion::{Direct, Duplicate, Mean, Ramp, Sample};
use Domain::{Audio, Control, Event};

fn port(id: &str, domain: Domain, dir: Dir, channels: u8, fallback: bool) -> PortDesc {
    let (id, name, unit) = (ParameterId::new(id).unwrap(), id.into(), Unit::Unitless);
    PortDesc {
        id,
        name,
        domain,
        dir,
        unit,
        channels,
        fallback,
    }
}

fn expected(from: &PortDesc, to: &PortDesc) -> Result<Conversion, WireError> {
    if from.dir != Dir::Out || to.dir != Dir::In {
        return Err(WireError::Direction);
    }
    if (from.domain == Event) != (to.domain == Event) {
        return Err(WireError::Domain);
    }
    let valid = |p: &PortDesc| p.channels == 1 || (p.domain == Audio && p.channels == 2);
    if !valid(from) || !valid(to) {
        return Err(WireError::Channels);
    }
    let table = [
        ((Audio, 1, Audio, 1), Ok(Direct)),
        ((Audio, 2, Audio, 2), Ok(Direct)),
        ((Audio, 1, Audio, 2), Ok(Duplicate)),
        ((Audio, 2, Audio, 1), Ok(Mean)),
        ((Audio, 1, Control, 1), Ok(Sample)),
        ((Audio, 2, Control, 1), Err(WireError::Channels)),
        ((Control, 1, Audio, 1), Ok(Ramp)),
        ((Control, 1, Audio, 2), Err(WireError::Channels)),
        ((Control, 1, Control, 1), Ok(Direct)),
        ((Event, 1, Event, 1), Ok(Direct)),
    ];
    let key = (from.domain, from.channels, to.domain, to.channels);
    table.iter().find(|(row, _)| *row == key).unwrap().1
}

#[test]
fn the_whole_table_of_port_pairs_matches_an_independent_table() {
    let mut ports = Vec::new();
    for domain in [Audio, Control, Event] {
        for dir in [Dir::In, Dir::Out] {
            for channels in [0, 1, 2, 3, u8::MAX] {
                ports.push(port("p", domain, dir, channels, false));
            }
        }
    }
    let mut seen = Vec::new();
    for from in &ports {
        for to in &ports {
            let want = expected(from, to);
            assert_eq!(check_wire(from, to), want, "{from:?} to {to:?}");
            if !seen.contains(&want) {
                seen.push(want);
            }
        }
    }
    assert_eq!(seen.len(), 8, "{seen:?}");
}

#[test]
fn keys_resolve_to_explicit_ports_then_parameter_inputs_and_a_missing_key_is_unknown() {
    let registry = ModuleRegistry::builtin();
    let peq = &registry.module("purloom.peq", 1).unwrap().description;
    let gain = &registry.module("purloom.gain", 1).unwrap().description;
    let spec = ParameterSpec::new(0.0, 1.0, 0.5, Curve::Linear, true).unwrap();
    let level = ParameterDefinition::new(ParameterId::new("level").unwrap(), "L", Unit::Any, spec);
    let ports = vec![
        port("in", Audio, Dir::In, 1, false),
        port("level", Audio, Dir::In, 1, true),
        port("out", Audio, Dir::Out, 1, false),
        port("cv", Control, Dir::Out, 1, false),
    ];
    let params = ParameterSet::new(vec![level.unwrap()]).unwrap();
    let mix = ModuleDescription::new("test.mix", 1, ports, params, gain.caps).unwrap();
    let keyed = |from: &ModuleDescription, f: &str, to: &ModuleDescription, t: &str| {
        check_wire_keys(from, f, to, t)
    };
    assert_eq!(keyed(&mix, "cv", &mix, "level"), Ok(Ramp));
    assert_eq!(keyed(&mix, "out", &mix, "level"), Ok(Direct));
    assert_eq!(keyed(&mix, "cv", peq, "freq"), Ok(Direct));
    assert_eq!(keyed(&mix, "out", peq, "q"), Ok(Sample));
    assert_eq!(keyed(gain, "out", peq, "in"), Ok(Direct));
    assert_eq!(keyed(gain, "out", peq, "q"), Err(WireError::Channels));
    assert_eq!(keyed(&mix, "out", gain, "in"), Ok(Duplicate));
    assert_eq!(keyed(peq, "freq", gain, "in"), Err(WireError::Direction));
    assert_eq!(keyed(gain, "in", peq, "in"), Err(WireError::Direction));
    assert_eq!(keyed(gain, "out", gain, "out"), Err(WireError::Direction));
    let cases = [("nope", "in"), ("out", "nope"), ("", "in"), ("out", "IN")];
    for (from, to) in cases.into_iter().chain([("in", "nope"), ("nope", "out")]) {
        let wire = keyed(gain, from, gain, to);
        assert_eq!(wire, Err(WireError::UnknownPort), "{from:?} {to:?}");
    }
}
