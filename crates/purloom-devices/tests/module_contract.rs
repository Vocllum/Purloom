use purloom_devices::{
    Caps, Curve, DescriptionError, Dir, Domain, DuplicateModule, ModuleDef, ModuleDescription,
    ModuleEntry, ModuleMigration, ModuleRegistry, ParameterDefinition, ParameterId, ParameterSet,
    ParameterSpec, PortDesc, ScopeCap, Unit,
};

fn pid(id: &str) -> ParameterId {
    ParameterId::new(id).unwrap()
}

fn param(id: &str, unit: Unit) -> ParameterDefinition {
    let spec = ParameterSpec::new(0.0, 1.0, 0.5, Curve::Linear, true).unwrap();
    ParameterDefinition::new(pid(id), id, unit, spec).unwrap()
}

fn ports(spec: &str) -> Vec<PortDesc> {
    let port = |token: &str| {
        let (id, kind) = token.split_once(':').unwrap();
        let kind = kind.as_bytes();
        let domain = match kind[0] {
            b'a' => Domain::Audio,
            b'c' => Domain::Control,
            _ => Domain::Event,
        };
        let dir = if kind[2] == b'i' { Dir::In } else { Dir::Out };
        let (channels, fallback) = (kind[1] - b'0', kind.len() > 3);
        let (id, name, unit) = (pid(id), id.into(), Unit::Unitless);
        PortDesc {
            id,
            name,
            domain,
            dir,
            unit,
            channels,
            fallback,
        }
    };
    spec.split_whitespace().map(port).collect()
}

fn describe(spec: &str, ids: &[&str]) -> Result<ModuleDescription, DescriptionError> {
    let params = ParameterSet::new(ids.iter().map(|id| param(id, Unit::Hertz)).collect());
    let caps = Caps {
        scope: ScopeCap::Either,
        latency_frames: 0,
        cost: 1,
        state_bytes: 0,
    };
    ModuleDescription::new("test.module", 1, ports(spec), params.unwrap(), caps)
}

fn def(kind: &'static str, version: u32, cost: u32) -> ModuleDef {
    let mut def = ModuleRegistry::builtin()
        .module("purloom.gain", 1)
        .unwrap()
        .clone();
    (
        def.description.kind,
        def.description.version,
        def.description.caps.cost,
    ) = (kind, version, cost);
    def
}

fn entry(kind: &'static str, version: u32) -> ModuleEntry {
    let gain = ModuleRegistry::builtin()
        .get("purloom.gain", 1)
        .unwrap()
        .clone();
    ModuleEntry {
        kind,
        version,
        ..gain
    }
}

#[test]
fn ports_and_parameters_share_one_key_namespace() {
    use DescriptionError::{BadFallback, Channels, DuplicatePort, KeyClash, TooManyPorts};
    let cases = [
        ("plain", "in:a2i out:a2o", Ok(())),
        ("same id in and out", "x:a2i x:a2o", Err(DuplicatePort)),
        ("same id twice", "x:a2i x:a2i", Err(DuplicatePort)),
        ("port named like a parameter", "gain:c1i", Err(KeyClash)),
        ("output named like a parameter", "gain:a1o", Err(KeyClash)),
        ("fallback audio input", "gain:a1if", Ok(())),
        ("fallback control input", "gain:c1if", Ok(())),
        ("fallback output", "gain:a1of", Err(BadFallback)),
        ("fallback event", "gain:e1if", Err(BadFallback)),
        ("fallback without parameter", "none:a1if", Err(BadFallback)),
        ("audio without channels", "a:a0i", Err(Channels)),
        ("audio with three channels", "a:a3i", Err(Channels)),
        ("stereo control", "c:c2o", Err(Channels)),
        ("channel-less event", "e:e0i", Err(Channels)),
    ];
    for (name, spec, expected) in cases {
        assert_eq!(describe(spec, &["gain"]).map(|_| ()), expected, "{name}");
    }
    let many = |count: usize| {
        (0..count)
            .map(|n| format!("p{n}:e1i"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(describe(&many(16), &[]).is_ok());
    assert_eq!(describe(&many(17), &[]).map(|_| ()), Err(TooManyPorts));
    let words = [
        (TooManyPorts, "MAX_MODULE_PORTS"),
        (DuplicatePort, "unique"),
        (KeyClash, "shares"),
        (BadFallback, "Audio or Control input"),
        (Channels, "one or two channels"),
    ];
    for (error, word) in words {
        assert!(error.to_string().contains(word), "{error:?}");
    }
    let boxed: Box<dyn std::error::Error> = Box::new(KeyClash);
    assert_eq!(boxed.to_string(), KeyClash.to_string());
}

#[test]
fn port_lookup_names_the_explicit_port_before_the_parameter() {
    let description = describe("in:a2i gain:a1if out:a2o", &["gain", "cutoff"]).unwrap();
    let explicit = ports("in:a2i gain:a1if out:a2o");
    for (key, port) in ["in", "gain", "out"].iter().zip(&explicit) {
        assert_eq!(description.port(key).as_ref(), Some(port));
    }
    let implicit = description.port("cutoff").unwrap();
    assert_eq!(
        (implicit.id.as_str(), &*implicit.name),
        ("cutoff", "cutoff")
    );
    assert_eq!(
        (implicit.domain, implicit.dir, implicit.unit),
        (Domain::Control, Dir::In, Unit::Hertz)
    );
    assert_eq!((implicit.channels, implicit.fallback), (1, false));
    for unknown in ["", "IN", "in ", "nothing", "gain_db"] {
        assert_eq!(description.port(unknown), None, "{unknown:?}");
    }
    let mut hostile = describe("a:a2i", &[]).unwrap();
    hostile.ports = ports("x:a1i x:a2o").into();
    let found = hostile.port("x").unwrap();
    assert_eq!((found.dir, found.channels), (Dir::In, 1));
}

#[test]
fn parameters_are_live_until_they_rebuild() {
    let plain = param("a", Unit::Unitless);
    let rebuilding = plain.clone().rebuilds();
    assert!(plain.is_live() && !rebuilding.is_live() && !rebuilding.clone().rebuilds().is_live());
    assert_ne!(rebuilding, plain);
    assert_eq!(
        (rebuilding.id(), rebuilding.spec()),
        (plain.id(), plain.spec())
    );
    let set = ParameterSet::new(vec![plain, param("b", Unit::Unitless).rebuilds()]).unwrap();
    assert_eq!(
        set.definitions()
            .iter()
            .map(|d| d.is_live())
            .collect::<Vec<_>>(),
        [true, false]
    );
}

#[test]
fn the_builtin_registry_describes_gain_and_peq_beside_the_legacy_entries() {
    let registry = ModuleRegistry::builtin();
    for (kind, count, cost) in [("purloom.gain", 1, 2), ("purloom.peq", 3, 24)] {
        let d = &registry.module(kind, 1).unwrap().description;
        assert_eq!(
            (d.kind, d.version, d.caps.scope, d.caps.cost),
            (kind, 1, ScopeCap::Either, cost)
        );
        assert_eq!(
            (d.caps.latency_frames > 0, d.caps.state_bytes > 0),
            (false, true)
        );
        assert_eq!(d.params, registry.get(kind, 1).unwrap().parameters);
        assert_eq!(d.params.definitions().len(), count);
        let shape: Vec<_> = d
            .ports
            .iter()
            .map(|p| (p.id.as_str(), p.domain, p.dir, p.channels))
            .collect();
        assert_eq!(
            shape,
            [
                ("in", Domain::Audio, Dir::In, 2),
                ("out", Domain::Audio, Dir::Out, 2)
            ]
        );
        assert!(d.ports.iter().all(|p| !p.fallback));
        assert!(registry.module(kind, 2).is_none());
    }
    assert!(registry.module("test.absent", 1).is_none());
    let peq = &registry.module("purloom.peq", 1).unwrap().description;
    let names = ["freq", "q", "gain_db"].map(|key| peq.port(key).unwrap().name.to_string());
    assert_eq!(names, ["Frequency", "Q", "Gain"]);
}

#[test]
fn a_kind_and_version_registers_once_across_both_tables() {
    let taken = |kind, version| Err(DuplicateModule { kind, version });
    let mut registry = ModuleRegistry::new();
    assert_eq!(registry.register_module(def("test.a", 1, 10)), Ok(()));
    assert_eq!(
        registry.register_module(def("test.a", 1, 11)),
        taken("test.a", 1)
    );
    assert_eq!(registry.register(entry("test.a", 1)), taken("test.a", 1));
    assert_eq!(
        registry.module("test.a", 1).unwrap().description.caps.cost,
        10
    );
    assert!(registry.get("test.a", 1).is_none());
    assert_eq!(registry.register(entry("test.b", 1)), Ok(()));
    assert_eq!(
        registry.register_module(def("test.b", 1, 12)),
        taken("test.b", 1)
    );
    assert!(registry.module("test.b", 1).is_none() && registry.get("test.b", 1).is_some());
    assert_eq!(registry.register_module(def("test.a", 2, 13)), Ok(()));
    assert_eq!(registry.register_module(def("test.b", 2, 14)), Ok(()));
    let mut builtin = ModuleRegistry::builtin();
    assert_eq!(
        builtin.register_module(def("purloom.gain", 1, 1)),
        taken("purloom.gain", 1)
    );
    assert_eq!(
        builtin.register(entry("purloom.peq", 1)),
        taken("purloom.peq", 1)
    );
    assert_eq!(builtin.register_module(def("purloom.gain", 2, 1)), Ok(()));
}

#[test]
fn migrations_are_found_by_kind_and_both_versions_and_the_first_one_stays() {
    let migration = |name: &'static str| ModuleMigration {
        renames: vec![(name, "new")],
        port_renames: vec![("a", "b")],
        dropped: vec!["old"],
    };
    let mut registry = ModuleRegistry::builtin();
    assert_eq!(registry.migration("purloom.gain", 1, 2), None);
    registry.register_migration("purloom.gain", 1, 2, migration("first"));
    registry.register_migration("purloom.gain", 1, 2, migration("second"));
    registry.register_migration("purloom.gain", 2, 3, migration("third"));
    assert_eq!(
        registry.migration("purloom.gain", 1, 2),
        Some(&migration("first"))
    );
    assert_eq!(
        registry.clone().migration("purloom.gain", 2, 3),
        Some(&migration("third"))
    );
    for (kind, from, to) in [
        ("purloom.gain", 2, 1),
        ("purloom.gain", 1, 3),
        ("purloom.peq", 1, 2),
    ] {
        assert_eq!(registry.migration(kind, from, to), None);
    }
}
