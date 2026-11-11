use std::collections::HashSet;

use purloom_devices::{
    Curve, ParameterDefinition, ParameterError, ParameterId, ParameterSet, ParameterSpec, Unit,
};

fn spec() -> ParameterSpec {
    ParameterSpec::new(0.0, 1.0, 0.5, Curve::Linear, true).unwrap()
}

fn definition(id: &str, name: &str) -> ParameterDefinition {
    ParameterDefinition::new(ParameterId::new(id).unwrap(), name, Unit::Unitless, spec()).unwrap()
}

#[test]
fn identifiers_accept_only_nonempty_ascii_names_from_the_documented_set() {
    for valid in [
        "gain",
        "filter.cutoff",
        "osc_2.pitch",
        "env-1.attack",
        "A",
        "0",
        "Gain",
        "a.b.c-d_e",
    ] {
        assert_eq!(ParameterId::new(valid).unwrap().as_str(), valid);
    }
    for invalid in [
        "",
        " ",
        "cutoff freq",
        "gain ",
        " gain",
        "截止",
        "ｇａｉｎ",
        "é",
        "a/b",
        "a:b",
        "a+b",
        "a@b",
        "a\0b",
        "a\nb",
        "a\tb",
    ] {
        assert_eq!(
            ParameterId::new(invalid),
            Err(ParameterError::InvalidId),
            "{invalid:?}"
        );
    }
}

#[test]
fn identifiers_are_case_sensitive() {
    assert_eq!(ParameterId::new("gain"), ParameterId::new("gain"));
    assert_ne!(ParameterId::new("gain"), ParameterId::new("Gain"));
    let set: HashSet<_> = ["gain", "Gain", "gain"]
        .iter()
        .map(|id| ParameterId::new(id).unwrap())
        .collect();
    assert_eq!(set.len(), 2);
}

#[test]
fn identifiers_own_their_text_and_do_not_borrow_the_input() {
    let mut source = String::from("voice.cutoff");
    let id = ParameterId::new(&source).unwrap();
    source.clear();
    source.push_str("other.name");
    assert_eq!(id.as_str(), "voice.cutoff");
    assert_eq!(id.to_string(), "voice.cutoff");
    let runtime = {
        let temporary = format!("osc{}.pitch", 3);
        ParameterId::new(&temporary).unwrap()
    };
    assert_eq!(runtime.as_str(), "osc3.pitch");
    let copy = runtime.clone();
    drop(runtime);
    assert_eq!(copy.as_str(), "osc3.pitch");
}

#[test]
fn runtime_ids_go_through_the_same_validation_as_literals() {
    for number in 1..=3 {
        let id = format!("voice{number}.cutoff");
        assert_eq!(ParameterId::new(&id).unwrap().as_str(), id);
    }
    assert_eq!(
        ParameterId::new(&format!("voice{}.cutoff", "\u{3b1}")),
        Err(ParameterError::InvalidId)
    );
}

#[test]
fn definitions_keep_control_side_metadata_next_to_a_copy_numeric_core() {
    let spec = ParameterSpec::new(20.0, 20_000.0, 1_000.0, Curve::Exponential, true).unwrap();
    let definition = ParameterDefinition::new(
        ParameterId::new("filter.cutoff").unwrap(),
        "Cutoff",
        Unit::Hertz,
        spec,
    )
    .unwrap();
    assert_eq!(definition.id().as_str(), "filter.cutoff");
    assert_eq!(definition.name(), "Cutoff");
    assert_eq!(definition.unit(), Unit::Hertz);
    assert_eq!(definition.spec(), spec);
    let audio_copy: ParameterSpec = definition.spec();
    drop(definition);
    assert_eq!(audio_copy, spec);
}

#[test]
fn blank_display_names_are_rejected_but_the_name_is_not_an_identity() {
    for name in ["", " ", " \t\n", "\u{3000}"] {
        assert_eq!(
            ParameterDefinition::new(
                ParameterId::new("gain").unwrap(),
                name,
                Unit::Unitless,
                spec()
            ),
            Err(ParameterError::EmptyName),
            "{name:?}"
        );
    }
    let first = definition("a", "Same");
    let second = definition("b", "Same");
    assert_ne!(first.id(), second.id());
    assert_eq!(first.name(), second.name());
}

#[test]
fn sets_reject_duplicate_ids_wherever_they_occur_and_keep_declared_order() {
    let set = ParameterSet::new(vec![
        definition("b", "B"),
        definition("a", "A"),
        definition("Gain", "G"),
        definition("gain", "g"),
    ])
    .unwrap();
    let ids: Vec<_> = set
        .definitions()
        .iter()
        .map(|definition| definition.id().as_str())
        .collect();
    assert_eq!(ids, ["b", "a", "Gain", "gain"]);
    assert_eq!(set.get("a").unwrap().name(), "A");
    assert_eq!(set.get("gain").unwrap().name(), "g");
    assert_eq!(set.get("GAIN"), None);
    assert_eq!(set.get(""), None);
    for definitions in [
        vec![definition("a", "1"), definition("a", "2")],
        vec![
            definition("a", "1"),
            definition("b", "2"),
            definition("a", "3"),
        ],
        vec![
            definition("x", "1"),
            definition("y", "2"),
            definition("y", "3"),
        ],
    ] {
        assert_eq!(
            ParameterSet::new(definitions),
            Err(ParameterError::DuplicateId)
        );
    }
    assert!(ParameterSet::new(Vec::new())
        .unwrap()
        .definitions()
        .is_empty());
}
