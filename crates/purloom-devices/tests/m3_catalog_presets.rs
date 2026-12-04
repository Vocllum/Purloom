use std::collections::HashSet;

use purloom_devices::factory::TEMPLATES;
use purloom_devices::{
    all_factory_device_meta, factory_device_meta, factory_presets, resolve_preset_params, Curve,
    ModuleRegistry, ParameterDefinition, ParameterId, ParameterSpec, Unit,
};

#[test]
fn all_14_factory_templates_have_meta_and_at_least_four_valid_presets() {
    assert_eq!(TEMPLATES.len(), 14);
    let mut seen_kinds = HashSet::new();

    for tpl in TEMPLATES {
        assert!(
            seen_kinds.insert(tpl.kind),
            "duplicate template kind {}",
            tpl.kind
        );
        let meta = factory_device_meta(tpl.kind)
            .unwrap_or_else(|| panic!("missing FactoryDeviceMeta for {}", tpl.kind));
        assert_eq!(meta.kind, tpl.kind);
        assert_eq!(meta.version, tpl.version);
        assert!(!meta.name.is_empty());
        assert!(!meta.short_tag.is_empty());
        assert!(!meta.subtitle.is_empty());

        let presets = factory_presets(tpl.kind);
        assert!(
            presets.len() >= 4,
            "expected >= 4 presets for {}, got {}",
            tpl.kind,
            presets.len()
        );
        let mut preset_names = HashSet::new();
        for preset in &presets {
            assert!(!preset.name.is_empty());
            assert!(
                preset_names.insert(preset.name.clone()),
                "duplicate preset '{}' on {}",
                preset.name,
                tpl.kind
            );
            assert!(
                !preset.values.is_empty(),
                "preset '{}' on {} has empty values",
                preset.name,
                tpl.kind
            );
            for (k, &v) in &preset.values {
                assert!(
                    (0.0..=1.0).contains(&v) && v.is_finite(),
                    "preset '{}' param '{}' on {} out of range: {}",
                    preset.name,
                    k,
                    tpl.kind,
                    v
                );
            }
            let resolved = resolve_preset_params(tpl.kind, &preset.name).unwrap_or_else(|| {
                panic!(
                    "resolve_preset_params failed for {}:{}",
                    tpl.kind, preset.name
                )
            });
            assert_eq!(resolved, preset.values);
        }
    }

    let all_meta = all_factory_device_meta();
    assert!(all_meta.len() >= 14);
    for meta in all_meta {
        assert!(!meta.kind.is_empty());
        assert!(!meta.name.is_empty());
    }
}

#[test]
fn parameter_formatting_handles_units_and_stepped_labels() {
    let reg = ModuleRegistry::builtin();
    let delay = reg.get("purloom.delay", 1).expect("builtin delay");
    assert!(!delay.parameters.definitions().is_empty());

    let ms_param = ParameterDefinition::new(
        ParameterId::new("attack_ms").unwrap(),
        "Attack",
        Unit::Seconds,
        ParameterSpec::new(0.1, 250.0, 15.0, Curve::Exponential, true).unwrap(),
    )
    .unwrap();
    let formatted_ms = ms_param.format_normalized(0.0);
    assert!(
        formatted_ms.ends_with("ms"),
        "expected ms unit, got {formatted_ms}"
    );
    assert_eq!(ms_param.display_unit_symbol(), "ms");

    let sec_param = ParameterDefinition::new(
        ParameterId::new("decay").unwrap(),
        "Decay",
        Unit::Seconds,
        ParameterSpec::new(0.05, 5.0, 0.5, Curve::Exponential, true).unwrap(),
    )
    .unwrap();
    assert!(sec_param.format_normalized(0.0).ends_with("ms"));
    assert!(sec_param.format_normalized(1.0).ends_with("s"));
    assert_eq!(sec_param.display_unit_symbol(), "s");

    let hz_param = ParameterDefinition::new(
        ParameterId::new("cutoff").unwrap(),
        "Cutoff",
        Unit::Hertz,
        ParameterSpec::new(20.0, 20000.0, 1000.0, Curve::Exponential, true).unwrap(),
    )
    .unwrap();
    assert!(hz_param.format_normalized(0.0).contains("Hz"));
    assert!(hz_param.format_normalized(1.0).contains("kHz"));
    assert_eq!(hz_param.display_unit_symbol(), "Hz");

    let db_param = ParameterDefinition::new(
        ParameterId::new("gain").unwrap(),
        "Gain",
        Unit::Decibels,
        ParameterSpec::new(-24.0, 24.0, 0.0, Curve::Linear, true).unwrap(),
    )
    .unwrap();
    assert!(db_param.format_normalized(0.5).contains("dB"));
    assert_eq!(db_param.display_unit_symbol(), "dB");

    let ratio_param = ParameterDefinition::new(
        ParameterId::new("ratio").unwrap(),
        "Ratio",
        Unit::Ratio,
        ParameterSpec::new(1.0, 20.0, 4.0, Curve::Linear, true).unwrap(),
    )
    .unwrap();
    assert!(ratio_param.format_normalized(0.5).ends_with(":1"));
    assert_eq!(ratio_param.display_unit_symbol(), ":1");

    let stepped_wave = ParameterDefinition::new(
        ParameterId::new("wave").unwrap(),
        "Waveform",
        Unit::Unitless,
        ParameterSpec::new(0.0, 3.0, 0.0, Curve::Stepped { levels: 4 }, false).unwrap(),
    )
    .unwrap();
    assert_eq!(stepped_wave.format_normalized(0.0), "Sine");
    assert_eq!(stepped_wave.format_normalized(1.0), "Triangle");

    let bpm_param = ParameterDefinition::new(
        ParameterId::new("tempo_bpm").unwrap(),
        "Tempo",
        Unit::Unitless,
        ParameterSpec::new(40.0, 240.0, 120.0, Curve::Linear, false).unwrap(),
    )
    .unwrap();
    assert_eq!(bpm_param.format_normalized(0.4), "120 BPM");
    assert_eq!(bpm_param.display_unit_symbol(), "BPM");
}
