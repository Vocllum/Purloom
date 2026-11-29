use purloom_devices::ModuleRegistry;

const WRAPPERS: [&str; 5] = [
    "purloom.lfo",
    "purloom.random",
    "purloom.step",
    "purloom.macro",
    "purloom.follower",
];
const EARLIER: [&str; 6] = [
    "purloom.gain",
    "purloom.peq",
    "purloom.reverb",
    "purloom.delay",
    "purloom.compressor",
    "purloom.chorus",
];

#[test]
fn the_builtin_registry_holds_the_wrappers_beside_the_legacy_and_the_m0_entries() {
    let registry = ModuleRegistry::builtin();
    assert_eq!(registry.entries().len(), EARLIER.len());
    for kind in WRAPPERS {
        assert!(registry.module(kind, 1).is_some() && registry.get(kind, 1).is_none());
        assert!(registry.module(kind, 2).is_none() && registry.module(kind, 0).is_none());
    }
    for kind in EARLIER {
        assert!(registry.module(kind, 1).is_some() && registry.get(kind, 1).is_some());
    }
}

#[test]
fn the_builtin_registry_lists_every_kind_once_per_table() {
    let dump = format!("{:?}", ModuleRegistry::builtin());
    for kind in WRAPPERS.into_iter().chain(EARLIER) {
        let tables = 1 + usize::from(EARLIER.contains(&kind));
        let count = dump.matches(&format!("kind: {kind:?}")).count();
        assert_eq!(count, tables, "{kind}");
    }
}
