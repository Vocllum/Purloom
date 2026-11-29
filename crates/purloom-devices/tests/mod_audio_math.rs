mod common;
mod modsupport;

use modsupport::{build, call, def, flat, period, silent, Case};
use purloom_devices::{PortIn, Rig, Slope};

#[test]
fn audio_math_computes_sample_accurate_unclamped_arithmetic_and_hygiene() {
    let params = [0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.0];
    let mut rt = build(&def("purloom.audio-math"), 48_000, &params);
    let mut a = [0.75f32; 32];
    let mut b = [0.75f32; 32];
    a[1] = f32::NAN;
    b[1] = 0.5;
    a[2] = 1e-35;
    b[2] = 0.0;
    a[3] = 3.0e38;
    b[3] = 3.0e38;
    let ins = [
        PortIn {
            audio: [&a, &[]],
            ..silent()
        },
        PortIn {
            audio: [&b, &[]],
            ..silent()
        },
        silent(),
    ];
    let out = call(rt.as_mut(), period(0), &ins, &params.map(flat));
    assert_eq!(out.audio[2][0], 1.5);
    assert_eq!(out.audio[2][1], 0.5);
    assert_eq!(out.audio[2][2], 0.0);
    assert_eq!(out.audio[2][3], 0.0);
}

#[test]
fn audio_math_supports_fallback_parameters_and_clamp_modes() {
    let params = [0.75, 0.75, 0.0, 0.5, 0.0, 0.5, 0.0];
    let mut rt = build(&def("purloom.audio-math"), 48_000, &params);
    let out = call(
        rt.as_mut(),
        period(0),
        &[silent(), silent(), silent()],
        &params.map(flat),
    );
    assert_eq!(out.audio[2][0], 0.75);

    let clamped = [0.75, 0.75, 0.0, 1.0, 0.0, 0.5, 2.0];
    let mut rt_clamped = build(&def("purloom.audio-math"), 48_000, &clamped);
    let out_clamped = call(
        rt_clamped.as_mut(),
        period(0),
        &[silent(), silent(), silent()],
        &clamped.map(flat),
    );
    assert_eq!(out_clamped.audio[2][0], 1.0);

    // Cross-check audio-rate Rig execution
    let am = def("purloom.audio-math");
    let mut rig = Rig::new(&am.description, 48_000).cuts(11);
    let sig_a: Vec<f32> = (0..64).map(|i| i as f32 * 0.1).collect();
    let sig_b: Vec<f32> = vec![0.5; 64];
    rig.feed_audio(0, 0, &sig_a);
    rig.feed_audio(1, 0, &sig_b);
    let mut built = rig.build(am.build);
    rig.run(built.as_mut(), 64);
    for (i, (&xa, &xb)) in sig_a.iter().zip(&sig_b).enumerate() {
        assert!(
            (rig.audio_out(2, 0)[i] - (xa + xb)).abs() < 1e-6,
            "frame {i}"
        );
    }
}

#[test]
fn audio_math_keeps_the_module_contract() {
    let am = def("purloom.audio-math");
    Case::new(am, 128, &|rig| {
        let a: Vec<f32> = (0..128).map(|i| (i as f32) * 0.02 - 1.0).collect();
        let b: Vec<f32> = (0..128).map(|i| 0.5 - (i as f32) * 0.01).collect();
        rig.feed_audio(0, 0, &a);
        rig.feed_audio(1, 0, &b);
    })
    .check();
}

#[test]
fn audio_math_unwired_slopes_interpolate_across_period() {
    let params = [0.0, 1.0, 0.0, 1.0, 0.0, 0.5, 0.0];
    let mut rt = build(&def("purloom.audio-math"), 48_000, &params);
    let slopes = [
        Slope { from: 0.0, to: 1.0 },
        flat(0.0),
        flat(0.0),
        flat(1.0),
        flat(0.0),
        flat(0.5),
        flat(0.0),
    ];
    let out = call(
        rt.as_mut(),
        period(0),
        &[silent(), silent(), silent()],
        &slopes,
    );
    assert!((out.audio[2][0] - 1.0 / 32.0).abs() < 1e-6);
    assert!((out.audio[2][31] - 1.0).abs() < 1e-6);
}

#[test]
fn factory_audio_rate_fm_node_five_produces_nonzero_modulation_when_driven() {
    let template = purloom_devices::factory::TEMPLATES
        .iter()
        .find(|t| (t.kind, t.version) == ("purloom.audio-rate-fm", 1))
        .expect("audio-rate-fm factory template present");
    let compact: String = template
        .json
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let (_, after_id5) = compact
        .split_once("{\"id\":5,\"kind\":\"purloom.audio-math\"")
        .expect("node 5 audio-math present");
    let (node5_params, _) = after_id5
        .split_once("},\"def\":5")
        .expect("node 5 params block");
    let pick_norm = |key: &str| -> f32 {
        let marker = format!("\"{key}\":");
        let (_, rest) = node5_params
            .split_once(&marker)
            .unwrap_or_else(|| panic!("node 5 must specify {key}: {node5_params}"));
        let end = rest.find([',', '}']).unwrap_or(rest.len());
        rest[..end].parse::<f32>().expect("numeric param")
    };

    let am = def("purloom.audio-math");
    let defs = am.description.params.definitions();
    let denorm = |id: &str, norm: f32| -> f32 {
        let p = defs.iter().find(|p| p.id().as_str() == id).unwrap();
        p.spec()
            .denormalize(purloom_devices::Normalized::new(norm).unwrap())
    };
    let params = [
        0.0,
        denorm("b", pick_norm("b")),
        denorm("op", pick_norm("op")),
        denorm("scale", pick_norm("scale")),
        0.0,
        0.5,
        denorm("clamp_mode", pick_norm("clamp_mode")),
    ];
    let mut rt = build(&am, 48_000, &params);
    let mod_a = [0.8f32; 32];
    let ins = [
        PortIn {
            audio: [&mod_a, &[]],
            ..silent()
        },
        silent(),
        silent(),
    ];
    let out = call(rt.as_mut(), period(0), &ins, &params.map(flat));
    assert!(
        (out.audio[2][0] - 0.4).abs() < 1e-6 && out.audio[2][0].abs() > 0.1,
        "expected non-zero FM output ~0.4, got {}",
        out.audio[2][0]
    );
}
