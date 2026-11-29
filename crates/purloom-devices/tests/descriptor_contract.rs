use purloom_devices::modulator::{MathMode, MathOp, MathSource, Polarity};
use purloom_devices::{
    aggregate_voices, check_descriptor_wire_keys, check_port_wire, BoundaryPolicy, Curve, Dir,
    Domain, EffectModule, FeedbackDomain, ModTier, ModuleDescriptor, ModuleOrigin, ModuleRegistry,
    ModuleRuntime, Param, ParameterDefinition, ParameterId, ParameterSet, ParameterSpec, PortDesc,
    PortSchema, RateCapability, ScopeCap, SignalConversion, SignalDomain, SignalRate, SignalUnit,
    StereoEffect, TransferCurve, Unit, VoiceAggregation,
};

#[derive(Clone)]
struct LatencyEffect;

impl StereoEffect for LatencyEffect {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {}

    fn latency_samples(&self) -> u32 {
        256
    }
}

#[test]
fn registry_descriptors_cover_builtins_legacy_effects_and_modulator_wrappers() {
    let reg = ModuleRegistry::builtin();
    let descriptors = reg.descriptors();
    assert!(descriptors.len() >= reg.modules().len());

    let gain = reg.descriptor("purloom.gain", 1).unwrap();
    assert_eq!(gain.latency_samples(), 0);
    assert_eq!(gain.rate(), RateCapability::AudioRate);
    assert!(!gain.is_cycle_cut());

    let lfo = reg.descriptor("purloom.lfo", 1).unwrap();
    assert_eq!(lfo.origin, ModuleOrigin::ModulatorWrapper);
    assert_eq!(lfo.rate(), RateCapability::ControlRate);
    let lfo_out = lfo.port("out").unwrap();
    assert_eq!(lfo_out.signal_domain, SignalDomain::ControlBipolar);
    assert_eq!(lfo_out.signal_unit, SignalUnit::Bipolar);
    assert_eq!(lfo_out.signal_rate, SignalRate::ControlBlock);

    let feedback = reg.descriptor("purloom.feedback_delay", 1).unwrap();
    assert!(feedback.is_cycle_cut());
    assert_eq!(
        feedback.feedback_domain(),
        Some(FeedbackDomain::BlockCut { period_frames: 32 })
    );
    assert!(reg
        .module("purloom.feedback_delay", 1)
        .unwrap()
        .description
        .is_cycle_cut());
}

#[test]
fn module_version_id_is_deterministic_and_sensitive_to_schema_changes() {
    let reg_a = ModuleRegistry::builtin();
    let reg_b = ModuleRegistry::builtin();
    for (a, b) in reg_a.descriptors().iter().zip(reg_b.descriptors().iter()) {
        assert_eq!(a.version_id(), b.version_id(), "{}", a.kind);
    }

    let make_plugin = |latency: u32| {
        let port = PortSchema::from_desc(&PortDesc {
            id: ParameterId::new("out").unwrap(),
            name: "Out".into(),
            domain: Domain::Audio,
            dir: Dir::Out,
            unit: Unit::Unitless,
            channels: 1,
            fallback: false,
        });
        let param = ParameterDefinition::new(
            ParameterId::new("mix").unwrap(),
            "Mix",
            Unit::Ratio,
            ParameterSpec::new(0.0, 1.0, 0.5, Curve::Linear, true).unwrap(),
        )
        .unwrap();
        ModuleDescriptor::new_plugin(
            "vendor.test-plugin",
            1,
            ScopeCap::Either,
            RateCapability::AudioRate,
            latency,
            vec![port],
            ParameterSet::new(vec![param]).unwrap(),
        )
        .unwrap()
    };

    let p0 = make_plugin(0);
    let p1 = make_plugin(128);
    assert_ne!(p0.version_id(), p1.version_id());
    assert_eq!(p0.latency_samples(), 0);
    assert_eq!(p1.latency_samples(), 128);

    // with_feedback_domain sets cycle-cut metadata and updates version_id
    let p_cut = make_plugin(0).with_feedback_domain(Some(FeedbackDomain::SampleCut { scc_id: 3 }));
    assert!(p_cut.is_cycle_cut());
    assert_eq!(
        p_cut.feedback_domain(),
        Some(FeedbackDomain::SampleCut { scc_id: 3 })
    );
    assert_ne!(p0.version_id(), p_cut.version_id());

    // Mutating port.signal_rate independently of port.rate changes ModuleVersionId
    let mut port_a = PortSchema::from_desc(&PortDesc {
        id: ParameterId::new("sig").unwrap(),
        name: "Sig".into(),
        domain: Domain::Control,
        dir: Dir::Out,
        unit: Unit::Unitless,
        channels: 1,
        fallback: false,
    });
    let mut port_b = port_a.clone();
    port_a.signal_rate = SignalRate::ControlBlock;
    port_b.signal_rate = SignalRate::AudioRate;
    assert_eq!(port_a.rate, port_b.rate);
    let desc_a = ModuleDescriptor::new_plugin(
        "vendor.signal-rate-test",
        1,
        ScopeCap::Either,
        RateCapability::ControlRate,
        0,
        vec![port_a],
        ParameterSet::new(vec![]).unwrap(),
    )
    .unwrap();
    let desc_b = ModuleDescriptor::new_plugin(
        "vendor.signal-rate-test",
        1,
        ScopeCap::Either,
        RateCapability::ControlRate,
        0,
        vec![port_b],
        ParameterSet::new(vec![]).unwrap(),
    )
    .unwrap();
    assert_ne!(desc_a.version_id(), desc_b.version_id());
}

#[test]
fn stereo_effect_and_effect_module_forward_latency_samples() {
    let effect = LatencyEffect;
    assert_eq!(effect.latency_samples(), 256);
    let wrapped = EffectModule::new(effect, &[]);
    assert_eq!(wrapped.latency_samples(), 256);
}

#[test]
fn modulator_math_source_supports_unclamped_mode_while_preserving_bounded_default() {
    let mut bounded = MathSource::new(MathOp::Add, Polarity::Bipolar);
    assert_eq!(bounded.mode(), MathMode::Bounded);
    let sum = bounded.combine(0.75, 0.75);
    assert_eq!(sum, 1.0);
    let mut mul = MathSource::new(MathOp::Multiply, Polarity::Bipolar);
    assert_eq!(mul.combine(sum, 0.5), 0.5);

    let mut unclamped = MathSource::with_mode(MathOp::Add, Polarity::Bipolar, MathMode::Unclamped);
    assert_eq!(unclamped.mode(), MathMode::Unclamped);
    let u_sum = unclamped.combine(0.75, 0.75);
    assert_eq!(u_sum, 1.5);
    unclamped.set_op(MathOp::Multiply);
    assert_eq!(unclamped.combine(u_sum, 0.5), 0.75);
    assert_eq!(unclamped.combine(f32::INFINITY, 1.0), 0.0);
    assert_eq!(unclamped.combine(1e-35, 0.0), 0.0);

    unclamped.set_op(MathOp::Add);
    unclamped.combine(0.75, 0.75);
    unclamped.set_mode(MathMode::Bounded);
    assert_eq!(unclamped.output(), 1.0);
}

#[test]
fn boundary_policies_transfer_curves_and_voice_aggregation_work() {
    let spec = ParameterSpec::new(0.0, 1.0, 0.5, Curve::Linear, true).unwrap();
    let param = Param::new(spec);
    let mods = [purloom_devices::Modulation {
        source: 0.75,
        amount: 1.0,
    }];
    assert_eq!(
        param
            .effective_normalized_with_policy(&mods, BoundaryPolicy::Clamp)
            .value(),
        1.0
    );
    assert!(
        (param
            .effective_normalized_with_policy(&mods, BoundaryPolicy::Wrap)
            .value()
            - 0.25)
            .abs()
            < 1e-6
    );
    assert!(
        (param
            .effective_normalized_with_policy(&mods, BoundaryPolicy::Fold)
            .value()
            - 0.75)
            .abs()
            < 1e-6
    );

    assert_eq!(TransferCurve::Abs.apply(-0.4), 0.4);
    assert_eq!(TransferCurve::OneMinusAbs.apply(-0.25), 0.75);
    assert_eq!(TransferCurve::Cubic.apply(0.5), 0.125);
    assert_eq!(TransferCurve::PositiveHalf.apply(-0.5), 0.0);
    assert_eq!(TransferCurve::NegativeHalf.apply(0.5), 0.0);

    assert!(
        (aggregate_voices(VoiceAggregation::MeanContributing, &[0.2, 0.4, 0.6]) - 0.4).abs() < 1e-6
    );
    assert_eq!(
        aggregate_voices(VoiceAggregation::MeanContributing, &[]),
        0.0
    );
    assert_eq!(aggregate_voices(VoiceAggregation::Sum, &[0.5, 0.75]), 1.25);
    assert_eq!(
        aggregate_voices(VoiceAggregation::Max, &[0.2, 0.9, 0.4]),
        0.9
    );
    assert_eq!(
        aggregate_voices(VoiceAggregation::Min, &[0.2, -0.3, 0.4]),
        -0.3
    );
    assert_eq!(
        aggregate_voices(VoiceAggregation::LatestVoice, &[0.2, 0.8]),
        0.8
    );

    // Ensure ModTier is publicly exported and constructible
    assert_ne!(ModTier::Constant, ModTier::AudioBuffer);
}

#[test]
fn port_wire_check_reports_audio_rate_mod_unit_mismatch_and_boundary_clamp() {
    let reg = ModuleRegistry::builtin();
    let osc = reg.descriptor("purloom.osc", 1).unwrap();
    let lowpass = reg.descriptor("purloom.lowpass", 1).unwrap();
    let math = reg.descriptor("purloom.math", 1).unwrap();
    let lfo = reg.descriptor("purloom.lfo", 1).unwrap();

    // Audio out -> lowpass.cutoff (audio-rate modulatable) => AudioRateMod + unitless->Hz compatible + requires_boundary_clamp
    let compat = check_descriptor_wire_keys(&osc, "out", &lowpass, "cutoff").unwrap();
    assert_eq!(compat.conversion, SignalConversion::AudioRateMod);
    assert!(!compat.unit_mismatch);
    assert!(compat.requires_boundary_clamp);

    // Non-audio-rate-modulatable control input => Sample
    let sample_compat = check_descriptor_wire_keys(&osc, "out", &math, "a").unwrap();
    assert_eq!(sample_compat.conversion, SignalConversion::Sample);
    assert!(!sample_compat.requires_boundary_clamp);

    // LFO (Bipolar) -> Lowpass.q (Unitless) => Direct
    let direct = check_descriptor_wire_keys(&lfo, "out", &lowpass, "q").unwrap();
    assert_eq!(direct.conversion, SignalConversion::Direct);

    // Unit mismatch check: Hertz -> Semitones
    let hz_out = PortSchema::from_desc(&PortDesc {
        id: ParameterId::new("hz").unwrap(),
        name: "Hz".into(),
        domain: Domain::Control,
        dir: Dir::Out,
        unit: Unit::Hertz,
        channels: 1,
        fallback: false,
    });
    let pitch_in = osc.port("pitch").unwrap();
    let mismatch = check_port_wire(&hz_out, &pitch_in).unwrap();
    assert!(mismatch.unit_mismatch);
}
