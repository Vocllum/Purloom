use std::f64::consts::TAU;
use std::sync::Arc;

use purloom_audio_io::{
    detect_transients_pcm, detect_transients_pyramid, AssetStore, Pcm, PyramidBuilder, StretchMap,
    TransientConfig, TransientMarker, WarpAnchor, WarpBoundary, WarpError, WarpMap, LEAF_FRAMES,
};
use purloom_core::{Tick, PPQ};

const RATE: u32 = 48_000;

fn approx_eq(a: f64, b: f64, eps: f64) -> bool {
    (a - b).abs() <= eps
}

#[test]
fn warp_map_zero_and_single_anchor_queries_handle_clamp_and_extrapolate() {
    let empty = WarpMap::new(RATE, 96_000, 120.0).unwrap();
    assert!(empty.is_empty());
    assert_eq!(empty.len(), 0);
    assert_eq!(empty.sample_rate(), RATE);
    assert_eq!(empty.source_frames(), 96_000);
    assert_eq!(empty.nominal_bpm(), 120.0);
    assert!(approx_eq(
        empty.local_stretch_ratio_at_frame(12_000.0),
        1.0,
        1e-12
    ));

    // At 120 BPM and 48 kHz, 1 beat = 24,000 frames.
    assert!(approx_eq(
        empty.beat_at_frame(24_000.0, WarpBoundary::Clamp),
        1.0,
        1e-12
    ));
    assert!(approx_eq(
        empty.beat_at_frame(-10_000.0, WarpBoundary::Clamp),
        0.0,
        1e-12
    ));
    assert!(approx_eq(
        empty.beat_at_frame(120_000.0, WarpBoundary::Clamp),
        4.0,
        1e-12
    ));
    assert!(approx_eq(
        empty.beat_at_frame(120_000.0, WarpBoundary::Extrapolate),
        5.0,
        1e-12
    ));
    assert!(approx_eq(
        empty.frame_at_beat(5.0, WarpBoundary::Clamp),
        96_000.0,
        1e-9
    ));
    assert!(approx_eq(
        empty.frame_at_beat(5.0, WarpBoundary::Extrapolate),
        120_000.0,
        1e-9
    ));
    assert_eq!(
        empty.tick_at_frame(24_000.0, WarpBoundary::Clamp),
        Tick(PPQ)
    );
    assert!(approx_eq(
        empty.frame_at_tick(Tick(PPQ), WarpBoundary::Clamp),
        24_000.0,
        1e-9
    ));

    let single = WarpMap::from_anchors(
        RATE,
        96_000,
        120.0,
        vec![WarpAnchor::new(24_000, 1.5).unwrap()],
    )
    .unwrap();
    assert_eq!(single.len(), 1);
    assert!(approx_eq(
        single.beat_at_frame(0.0, WarpBoundary::Clamp),
        1.5,
        1e-12
    ));
    assert!(approx_eq(
        single.beat_at_frame(96_000.0, WarpBoundary::Clamp),
        1.5,
        1e-12
    ));
    assert!(approx_eq(
        single.beat_at_frame(0.0, WarpBoundary::Extrapolate),
        0.5,
        1e-12
    ));
    assert!(approx_eq(
        single.beat_at_frame(48_000.0, WarpBoundary::Extrapolate),
        2.5,
        1e-12
    ));
    assert!(approx_eq(
        single.frame_at_beat(0.0, WarpBoundary::Clamp),
        24_000.0,
        1e-9
    ));
    assert!(approx_eq(
        single.frame_at_beat(2.5, WarpBoundary::Extrapolate),
        48_000.0,
        1e-9
    ));
}

#[test]
fn warp_map_multi_anchor_interpolation_roundtrip_and_stretch_ratio() {
    let anchors = vec![
        WarpAnchor::from_ticks(0, 0),
        WarpAnchor::from_ticks(12_000, PPQ),
        WarpAnchor::from_ticks(48_000, 2 * PPQ),
    ];
    let map = WarpMap::from_anchors(RATE, 48_000, 120.0, anchors).unwrap();

    // First segment maps 12,000 source frames -> 1 beat (24,000 output frames at 120 BPM) => 2.0x stretch.
    assert!(approx_eq(
        map.local_stretch_ratio_at_frame(6_000.0),
        2.0,
        1e-12
    ));
    // Second segment maps 36,000 source frames -> 1 beat (24,000 output frames) => 2/3x stretch.
    assert!(approx_eq(
        map.local_stretch_ratio_at_frame(30_000.0),
        2.0 / 3.0,
        1e-12
    ));

    for frame in [0_u64, 3_000, 12_000, 24_000, 36_000, 48_000] {
        let beat = map.beat_at_frame(frame as f64, WarpBoundary::Clamp);
        let recovered = map.frame_at_beat(beat, WarpBoundary::Clamp);
        assert!(
            approx_eq(recovered, frame as f64, 1e-6),
            "frame={frame}, recovered={recovered}"
        );

        let tick = map.tick_at_frame(frame as f64, WarpBoundary::Clamp);
        let from_tick = map.frame_at_tick(tick, WarpBoundary::Clamp);
        assert!(
            approx_eq(from_tick, frame as f64, 1.0),
            "frame={frame}, from_tick={from_tick}"
        );
    }

    // Extrapolation past ends uses endpoint segment slopes.
    assert!(approx_eq(
        map.beat_at_frame(-6_000.0, WarpBoundary::Extrapolate),
        -0.5,
        1e-12
    ));
    assert!(approx_eq(
        map.beat_at_frame(66_000.0, WarpBoundary::Extrapolate),
        2.5,
        1e-12
    ));
    assert!(approx_eq(
        map.frame_at_beat(-0.5, WarpBoundary::Extrapolate),
        -6_000.0,
        1e-9
    ));
    assert!(approx_eq(
        map.frame_at_beat(2.5, WarpBoundary::Extrapolate),
        66_000.0,
        1e-9
    ));

    // Non-finite query coordinates never yield NaN/Inf.
    assert!(map.beat_at_frame(f64::NAN, WarpBoundary::Clamp).is_finite());
    assert!(map
        .frame_at_beat(f64::NAN, WarpBoundary::Extrapolate)
        .is_finite());
    assert!(map
        .beat_at_frame(f64::INFINITY, WarpBoundary::Clamp)
        .is_finite());
    assert!(map
        .frame_at_beat(f64::NEG_INFINITY, WarpBoundary::Clamp)
        .is_finite());
}

#[test]
fn warp_map_rejects_invalid_inputs_and_keeps_atomic_mutations() {
    assert_eq!(
        WarpMap::new(0, 48_000, 120.0),
        Err(WarpError::InvalidSampleRate(0))
    );
    assert_eq!(
        WarpMap::new(4_000, 48_000, 120.0),
        Err(WarpError::InvalidSampleRate(4_000))
    );
    assert_eq!(
        WarpMap::new(RATE, 48_000, 0.0),
        Err(WarpError::InvalidTempo)
    );
    assert_eq!(
        WarpMap::new(RATE, 48_000, -90.0),
        Err(WarpError::InvalidTempo)
    );
    assert_eq!(
        WarpMap::new(RATE, 48_000, f64::NAN),
        Err(WarpError::InvalidTempo)
    );
    assert_eq!(WarpAnchor::new(0, f64::NAN), Err(WarpError::NonFiniteBeat));

    assert_eq!(
        WarpMap::from_anchors(
            RATE,
            10_000,
            120.0,
            vec![WarpAnchor {
                source_frame: 10_001,
                beat: 1.0
            }],
        ),
        Err(WarpError::OutOfBounds {
            source_frame: 10_001,
            source_frames: 10_000,
        })
    );
    assert_eq!(
        WarpMap::from_anchors(
            RATE,
            10_000,
            120.0,
            vec![
                WarpAnchor {
                    source_frame: 1_000,
                    beat: 0.5
                },
                WarpAnchor {
                    source_frame: 1_000,
                    beat: 0.5
                },
            ],
        ),
        Err(WarpError::ZeroSpan)
    );
    assert_eq!(
        WarpMap::from_anchors(
            RATE,
            10_000,
            120.0,
            vec![
                WarpAnchor {
                    source_frame: 1_000,
                    beat: 0.5
                },
                WarpAnchor {
                    source_frame: 1_000,
                    beat: 1.0
                },
            ],
        ),
        Err(WarpError::DuplicateSourceFrame(1_000))
    );
    assert_eq!(
        WarpMap::from_anchors(
            RATE,
            10_000,
            120.0,
            vec![
                WarpAnchor {
                    source_frame: 1_000,
                    beat: 0.5
                },
                WarpAnchor {
                    source_frame: 2_000,
                    beat: 0.5
                },
            ],
        ),
        Err(WarpError::DuplicateBeat)
    );
    assert_eq!(
        WarpMap::from_anchors(
            RATE,
            10_000,
            120.0,
            vec![
                WarpAnchor {
                    source_frame: 2_000,
                    beat: 0.5
                },
                WarpAnchor {
                    source_frame: 1_000,
                    beat: 1.0
                },
            ],
        ),
        Err(WarpError::NonMonotonic)
    );

    let mut map = WarpMap::from_anchors(
        RATE,
        48_000,
        120.0,
        vec![
            WarpAnchor {
                source_frame: 0,
                beat: 0.0,
            },
            WarpAnchor {
                source_frame: 24_000,
                beat: 1.0,
            },
            WarpAnchor {
                source_frame: 48_000,
                beat: 2.0,
            },
        ],
    )
    .unwrap();
    let snapshot = map.anchors().to_vec();

    assert_eq!(
        map.insert_anchor(WarpAnchor {
            source_frame: 12_000,
            beat: 1.5
        }),
        Err(WarpError::NonMonotonic)
    );
    assert_eq!(
        map.insert_anchor(WarpAnchor {
            source_frame: 24_000,
            beat: 1.5
        }),
        Err(WarpError::DuplicateSourceFrame(24_000))
    );
    assert_eq!(
        map.move_anchor(1, 0, 0.5),
        Err(WarpError::DuplicateSourceFrame(0))
    );
    assert_eq!(
        map.move_anchor(1, 30_000, 2.5),
        Err(WarpError::NonMonotonic)
    );
    assert_eq!(map.remove_anchor(9), Err(WarpError::InvalidIndex(9)));
    assert_eq!(map.anchors(), snapshot.as_slice());

    assert_eq!(
        map.insert_anchor(WarpAnchor {
            source_frame: 12_000,
            beat: 0.5
        }),
        Ok(1)
    );
    assert_eq!(map.len(), 4);
    map.move_anchor(1, 10_000, 0.4).unwrap();
    assert_eq!(
        map.anchors()[1],
        WarpAnchor {
            source_frame: 10_000,
            beat: 0.4
        }
    );
    let removed = map.remove_anchor(1).unwrap();
    assert_eq!(removed.source_frame, 10_000);
    assert_eq!(map.anchors(), snapshot.as_slice());
}

#[test]
fn stretch_map_from_warp_map_renders_nonuniform_warp_via_asset_store() {
    // Identity WarpMap should produce an identity StretchMap.
    let identity_warp = WarpMap::from_anchors(
        RATE,
        48_000,
        120.0,
        vec![
            WarpAnchor {
                source_frame: 0,
                beat: 0.0,
            },
            WarpAnchor {
                source_frame: 24_000,
                beat: 1.0,
            },
            WarpAnchor {
                source_frame: 48_000,
                beat: 2.0,
            },
        ],
    )
    .unwrap();
    let identity_stretch = StretchMap::from_warp_map(RATE, 0, &identity_warp, 120.0).unwrap();
    assert!(identity_stretch.is_identity());
    assert_eq!(identity_stretch.frames(), 48_000);

    // Non-uniform WarpMap: move source frame 12,000 -> beat 1.0 (output frame 24,000).
    let mut samples = vec![0.0_f32; 48_000];
    for (i, sample) in samples.iter_mut().enumerate() {
        *sample = 0.05 * (TAU * 220.0 * i as f64 / f64::from(RATE)).sin() as f32;
    }
    for sample in &mut samples[12_000..12_200] {
        *sample = 0.9;
    }
    let source = Arc::new(Pcm::new(1, samples.into_boxed_slice()).unwrap());

    let warp = WarpMap::from_anchors(
        RATE,
        48_000,
        120.0,
        vec![
            WarpAnchor {
                source_frame: 0,
                beat: 0.0,
            },
            WarpAnchor {
                source_frame: 12_000,
                beat: 1.0,
            },
            WarpAnchor {
                source_frame: 48_000,
                beat: 2.0,
            },
        ],
    )
    .unwrap();
    let stretch = warp.to_stretch_map(0, 120.0).unwrap();
    assert!(!stretch.is_identity());
    assert_eq!(stretch.frames(), 48_000);

    let store = AssetStore::new(std::env::temp_dir(), 1 << 24);
    let rendered = store.stretched_pcm(&source, &stretch).unwrap();
    assert_eq!(rendered.available_frames(), 48_000);

    let peak_around = |center: usize, radius: usize| -> f32 {
        rendered.samples[center - radius..center + radius]
            .iter()
            .map(|s| s.abs())
            .fold(0.0, f32::max)
    };
    assert!(
        peak_around(24_000, 1_500) > 0.65,
        "warped attack should arrive near frame 24,000"
    );
    assert!(
        peak_around(12_000, 1_500) < 0.15,
        "source frame 12,000 should no longer sit at 12,000"
    );

    let roundtrip = stretch.to_warp_map(RATE, 120.0).unwrap();
    assert_eq!(roundtrip.anchors().len(), 3);
    assert_eq!(roundtrip.anchors()[1].source_frame, 12_000);
    assert!(approx_eq(roundtrip.anchors()[1].beat, 1.0, 1e-3));

    // Legacy StretchMap::new remains untouched and round-trips to WarpMap cleanly.
    let legacy = StretchMap::new(
        RATE,
        0,
        48_000,
        vec![(0, 0), (24_000, PPQ as u64), (48_000, (2 * PPQ) as u64)].into_boxed_slice(),
    )
    .unwrap();
    assert!(legacy.is_identity());
    assert_eq!(legacy.to_warp_map(RATE, 120.0).unwrap().len(), 3);
}

#[test]
fn detect_transients_pcm_and_pyramid_find_impulses_and_suppress_steady_sines() {
    let frames = 48_000_usize;
    let impulses = [1_024_usize, 12_288, 24_576, 36_864];
    let mut mono = vec![0.0_f32; frames];
    for &idx in &impulses {
        mono[idx] = 0.85;
    }

    let pcm = Pcm::new(1, mono.clone().into_boxed_slice()).unwrap();
    let mut pb = PyramidBuilder::new(1);
    pb.push(&mono);
    let pyramid = pb.finish();

    let cfg = TransientConfig::default();
    let pcm_markers = detect_transients_pcm(&pcm, RATE, &cfg);
    assert_eq!(
        pcm_markers.len(),
        impulses.len(),
        "pcm markers: {pcm_markers:?}"
    );
    for (marker, &expected) in pcm_markers.iter().zip(&impulses) {
        assert!(
            marker.frame.abs_diff(expected as u64) <= 2,
            "expected near {expected}, got {}",
            marker.frame
        );
        assert!(marker.strength > 0.0 && marker.strength <= 1.0);
    }

    let pyr_markers = detect_transients_pyramid(&pyramid, RATE, &cfg);
    assert_eq!(
        pyr_markers.len(),
        impulses.len(),
        "pyramid markers: {pyr_markers:?}"
    );
    for (marker, &expected) in pyr_markers.iter().zip(&impulses) {
        assert!(
            marker.frame.abs_diff(expected as u64) <= LEAF_FRAMES as u64,
            "expected within one leaf of {expected}, got {}",
            marker.frame
        );
    }

    // Build WarpMap from detected transients.
    let warp = WarpMap::from_transients(RATE, frames as u64, 120.0, &pcm_markers).unwrap();
    assert_eq!(warp.len(), impulses.len());

    // Steady sine waves (440 Hz and 50 Hz) must not emit false positives.
    for hz in [50.0, 440.0] {
        let sine: Vec<f32> = (0..frames)
            .map(|n| 0.5 * (TAU * hz * n as f64 / f64::from(RATE)).sin() as f32)
            .collect();
        let sine_pcm = Pcm::new(1, sine.clone().into_boxed_slice()).unwrap();
        let mut sine_pb = PyramidBuilder::new(1);
        sine_pb.push(&sine);
        let sine_pyr = sine_pb.finish();

        assert!(
            detect_transients_pcm(&sine_pcm, RATE, &cfg).is_empty(),
            "unexpected PCM transient on {hz} Hz steady sine"
        );
        assert!(
            detect_transients_pyramid(&sine_pyr, RATE, &cfg).is_empty(),
            "unexpected pyramid transient on {hz} Hz steady sine"
        );
    }

    // Stereo anti-phase impulse must not cancel out, and sample-0 impulse is captured.
    let mut stereo = vec![0.0_f32; frames * 2];
    stereo[0] = 0.9;
    stereo[1] = -0.9;
    stereo[20_000 * 2] = 0.8;
    stereo[20_000 * 2 + 1] = -0.8;
    let stereo_pcm = Pcm::new(2, stereo.into_boxed_slice()).unwrap();
    let stereo_markers = detect_transients_pcm(&stereo_pcm, RATE, &cfg);
    assert_eq!(
        stereo_markers.len(),
        2,
        "stereo markers: {stereo_markers:?}"
    );
    assert_eq!(stereo_markers[0].frame, 0);
    assert!(stereo_markers[1].frame.abs_diff(20_000) <= 2);
}

#[test]
fn detect_transients_enforces_refractory_handles_edge_inputs_and_is_deterministic() {
    let frames = 48_000_usize;
    let mut samples = vec![0.0_f32; frames];
    // Two impulses 10 ms apart (480 frames < 35 ms refractory gap): stronger second must replace first.
    samples[4_000] = 0.30;
    samples[4_480] = 0.90;
    // Two equal impulses 10 ms apart: earlier must survive.
    samples[20_000] = 0.70;
    samples[20_480] = 0.70;

    let pcm = Pcm::new(1, samples.into_boxed_slice()).unwrap();
    let cfg = TransientConfig::default();
    let first_run = detect_transients_pcm(&pcm, RATE, &cfg);
    let second_run = detect_transients_pcm(&pcm, RATE, &cfg);
    assert_eq!(first_run, second_run, "detection must be deterministic");
    assert_eq!(first_run.len(), 2, "markers: {first_run:?}");
    assert!(first_run[0].frame.abs_diff(4_480) <= 2);
    assert!(first_run[1].frame.abs_diff(20_000) <= 2);

    // Edge inputs: empty, silent, NaN/Inf, invalid sample rate, NaN config.
    let empty_pcm = Pcm::new(1, Box::new([])).unwrap();
    assert!(detect_transients_pcm(&empty_pcm, RATE, &cfg).is_empty());
    let empty_pyr = PyramidBuilder::new(1).finish();
    assert!(detect_transients_pyramid(&empty_pyr, RATE, &cfg).is_empty());

    let silent_pcm = Pcm::new(1, vec![0.0_f32; 4_096].into_boxed_slice()).unwrap();
    assert!(detect_transients_pcm(&silent_pcm, RATE, &cfg).is_empty());

    let mut nan_samples = vec![f32::NAN; 8_192];
    nan_samples[4_096] = 0.8;
    nan_samples[4_097] = f32::INFINITY;
    let nan_pcm = Pcm::new(1, nan_samples.into_boxed_slice()).unwrap();
    let nan_cfg = TransientConfig {
        sensitivity: f32::NAN,
        min_gap_ms: f32::NEG_INFINITY,
        noise_floor: f32::NAN,
        hop_frames: 0,
        window_hops: 0,
    };
    assert!(detect_transients_pcm(&nan_pcm, 0, &nan_cfg).is_empty());
    let nan_markers = detect_transients_pcm(&nan_pcm, RATE, &nan_cfg);
    assert!(!nan_markers.is_empty());
    assert!(nan_markers.iter().all(|m| m.strength.is_finite()));

    // Duplicate/unsorted TransientMarkers passed to WarpMap::from_transients remain strictly ordered.
    let messy = [
        TransientMarker {
            frame: 10_000,
            strength: 0.8,
        },
        TransientMarker {
            frame: 2_000,
            strength: 0.5,
        },
        TransientMarker {
            frame: 2_000,
            strength: 0.9,
        },
        TransientMarker {
            frame: 999_999,
            strength: 1.0,
        },
    ];
    let map = WarpMap::from_transients(RATE, 48_000, 120.0, &messy).unwrap();
    assert_eq!(map.len(), 2);
    assert_eq!(map.anchors()[0].source_frame, 2_000);
    assert_eq!(map.anchors()[1].source_frame, 10_000);
}

#[test]
fn detect_transients_regression_overflow_nan_subbass_and_frame_zero_short_clips() {
    // Bug 1: window_hops = usize::MAX and hop_frames = usize::MAX must never overflow/panic.
    let mut imp = vec![0.0_f32; 4_096];
    imp[1_024] = 0.8;
    let imp_pcm = Pcm::new(1, imp.clone().into_boxed_slice()).unwrap();
    let mut imp_pb = PyramidBuilder::new(1);
    imp_pb.push(&imp);
    let imp_pyr = imp_pb.finish();
    let overflow_cfg = TransientConfig {
        sensitivity: 1.0,
        min_gap_ms: -5.0,
        noise_floor: 0.0,
        hop_frames: 0,
        window_hops: usize::MAX,
    };
    let m1 = detect_transients_pcm(&imp_pcm, RATE, &overflow_cfg);
    assert!(!m1.is_empty());
    assert!(m1
        .iter()
        .all(|m| m.strength.is_finite() && (0.0..=1.0).contains(&m.strength)));
    let m1_pyr = detect_transients_pyramid(&imp_pyr, RATE, &overflow_cfg);
    assert!(!m1_pyr.is_empty());
    assert!(m1_pyr
        .iter()
        .all(|m| m.strength.is_finite() && (0.0..=1.0).contains(&m.strength)));
    let huge_hop_cfg = TransientConfig {
        hop_frames: usize::MAX,
        window_hops: usize::MAX,
        ..Default::default()
    };
    let _ = detect_transients_pcm(&imp_pcm, RATE, &huge_hop_cfg);

    // Bug 2: large finite f32 samples (±3.0e38) must produce finite strength in [0.0, 1.0].
    let mut huge = vec![0.0_f32; 4_096];
    huge[1_000] = 3.0e38;
    huge[1_001] = -3.0e38;
    let huge_pcm = Pcm::new(1, huge.clone().into_boxed_slice()).unwrap();
    let mut huge_pb = PyramidBuilder::new(1);
    huge_pb.push(&huge);
    let huge_pyr = huge_pb.finish();
    let huge_pcm_markers = detect_transients_pcm(&huge_pcm, RATE, &TransientConfig::default());
    assert!(!huge_pcm_markers.is_empty());
    assert!(huge_pcm_markers
        .iter()
        .all(|m| m.strength.is_finite() && (0.0..=1.0).contains(&m.strength)));
    let huge_pyr_markers = detect_transients_pyramid(&huge_pyr, RATE, &TransientConfig::default());
    assert!(!huge_pyr_markers.is_empty());
    assert!(huge_pyr_markers
        .iter()
        .all(|m| m.strength.is_finite() && (0.0..=1.0).contains(&m.strength)));

    // Bug 3: steady 20 Hz..10 kHz and multi-tone sines emit 0 false positives at all sensitivities.
    let long_frames = 96_000_usize;
    for hz in [20.0_f64, 50.0, 440.0, 5_000.0, 10_000.0] {
        let sine: Vec<f32> = (0..long_frames)
            .map(|n| 0.5 * (TAU * hz * n as f64 / f64::from(RATE)).sin() as f32)
            .collect();
        let sine_pcm = Pcm::new(1, sine.clone().into_boxed_slice()).unwrap();
        let mut pb = PyramidBuilder::new(1);
        pb.push(&sine);
        let sine_pyr = pb.finish();
        for sens in [0.0_f32, 0.5, 1.0] {
            let cfg = TransientConfig {
                sensitivity: sens,
                ..Default::default()
            };
            assert!(
                detect_transients_pcm(&sine_pcm, RATE, &cfg).is_empty(),
                "false positive in PCM for {hz} Hz at sensitivity={sens}"
            );
            assert!(
                detect_transients_pyramid(&sine_pyr, RATE, &cfg).is_empty(),
                "false positive in Pyramid for {hz} Hz at sensitivity={sens}"
            );
        }
    }
    let multi: Vec<f32> = (0..long_frames)
        .map(|n| {
            let t = n as f64 / f64::from(RATE);
            (0.2 * (TAU * 50.0 * t).sin()
                + 0.2 * (TAU * 440.0 * t).sin()
                + 0.2 * (TAU * 5_000.0 * t).sin()) as f32
        })
        .collect();
    let multi_pcm = Pcm::new(1, multi.clone().into_boxed_slice()).unwrap();
    let mut multi_pb = PyramidBuilder::new(1);
    multi_pb.push(&multi);
    let multi_pyr = multi_pb.finish();
    for sens in [0.0_f32, 0.5, 1.0] {
        let cfg = TransientConfig {
            sensitivity: sens,
            ..Default::default()
        };
        assert!(detect_transients_pcm(&multi_pcm, RATE, &cfg).is_empty());
        assert!(detect_transients_pyramid(&multi_pyr, RATE, &cfg).is_empty());
    }

    // Bug 4: frame-0 impulse with hop_frames=1, short 2-sample PCM, and 1-bucket 200-frame Pyramid.
    let mut imp0_48k = vec![0.0_f32; 48_000];
    imp0_48k[0] = 1.0;
    let imp0_pcm = Pcm::new(1, imp0_48k.into_boxed_slice()).unwrap();
    let hop1_markers = detect_transients_pcm(
        &imp0_pcm,
        RATE,
        &TransientConfig {
            hop_frames: 1,
            ..Default::default()
        },
    );
    assert_eq!(hop1_markers.len(), 1, "hop1 markers: {hop1_markers:?}");
    assert_eq!(hop1_markers[0].frame, 0);

    let short_pcm_0 = Pcm::new(1, Box::new([1.0_f32, 0.0])).unwrap();
    let short_m0 = detect_transients_pcm(&short_pcm_0, RATE, &TransientConfig::default());
    assert_eq!(short_m0.len(), 1, "short_m0: {short_m0:?}");
    assert_eq!(short_m0[0].frame, 0);
    let short_m0_hop1 = detect_transients_pcm(
        &short_pcm_0,
        RATE,
        &TransientConfig {
            hop_frames: 1,
            ..Default::default()
        },
    );
    assert_eq!(short_m0_hop1.len(), 1);
    assert_eq!(short_m0_hop1[0].frame, 0);

    let short_pcm_1 = Pcm::new(1, Box::new([0.0_f32, 1.0])).unwrap();
    let short_m1 = detect_transients_pcm(&short_pcm_1, RATE, &TransientConfig::default());
    assert_eq!(short_m1.len(), 1);
    assert_eq!(short_m1[0].frame, 1);

    let mut short_200 = vec![0.0_f32; 200];
    short_200[0] = 1.0;
    let mut short_pb = PyramidBuilder::new(1);
    short_pb.push(&short_200);
    let short_pyr = short_pb.finish();
    assert_eq!(short_pyr.level(0).len(), 1);
    let short_pyr_markers =
        detect_transients_pyramid(&short_pyr, RATE, &TransientConfig::default());
    assert_eq!(short_pyr_markers.len(), 1);
    assert_eq!(short_pyr_markers[0].frame, 0);

    // StretchMap::from_warp_map rejects mismatched sample rates explicitly.
    let warp_48k = WarpMap::new(RATE, 48_000, 120.0).unwrap();
    assert_eq!(
        StretchMap::from_warp_map(44_100, 0, &warp_48k, 120.0),
        Err(WarpError::InvalidSampleRate(44_100))
    );
}
