mod common;
#[path = "common/open.rs"]
mod open;

use std::collections::BTreeMap;

use open::open_from_string;
use purloom_core::{
    clamp_curve_tension, clamp_fade_curve, eval_curve_progress, eval_curve_segment, eval_fade_gain,
    required_reader, save_to_string, validate_project, Binding, ClipId, ClipMixProps, ClipWarpSpec,
    Command, CurveLaneExt, DeviceId, Error, ExprBreakpoint, History, InvariantViolation, LaneId,
    LanePoint, ModuleKind, NewNote, NoteExpression, NoteId, Panel, PanelId, ParamKey,
    ProductionMeta, Project, SegmentCurve, Shape, Suite, SuiteInit, SurfaceControlDef, SurfaceDef,
    SurfaceWidgetKind, Target, Tick, WarpPin, WarpStretchMode, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB,
    PRODUCTION_EXTENSIONS_READER_VERSION,
};
use serde_json::{json, Value};

fn demo_project() -> (Project, ClipId, ClipId, NoteId, DeviceId, LaneId, Target) {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/lead.wav", "a".repeat(64), 2, 48_000, 96_000)
        .unwrap();
    let track = project.add_track("Lead").unwrap();
    let audio_clip = project.add_clip(track, asset, Tick(0), 0, 48_000).unwrap();

    let note_clip = ClipId(project.next_id());
    project
        .apply(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(1_920),
        })
        .unwrap();
    let note_id = NoteId(project.next_id());
    project
        .apply(Command::AddNotes {
            clip: note_clip,
            notes: vec![NewNote {
                start: Tick(0),
                length: Tick(480),
                key: 60,
                velocity: 100,
            }],
        })
        .unwrap();

    let device_id = DeviceId(project.next_id());
    project
        .apply(Command::AddDevice {
            track,
            position: 0,
            kind: ModuleKind::new("filter").unwrap(),
            module_version: 1,
            enabled: true,
            params: BTreeMap::from([(ParamKey::new("cutoff").unwrap(), 0.5)]),
        })
        .unwrap();

    let target = Target::Gain(track);
    let lane_id = LaneId(project.next_id());
    project
        .apply(Command::AddLane {
            target: target.clone(),
            points: vec![
                LanePoint {
                    tick: Tick(0),
                    value: 0.0,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(960),
                    value: 1.0,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(1_920),
                    value: 0.25,
                    shape: Shape::Hold,
                },
            ],
        })
        .unwrap();

    (
        project, audio_clip, note_clip, note_id, device_id, lane_id, target,
    )
}

#[test]
fn v1_through_v9_goldens_roundtrip_byte_identically_at_exact_reader_versions() {
    let goldens: &[(&str, &str, u64)] = &[
        ("v1_basic", include_str!("golden/v1_basic.purloom"), 1),
        ("v1_full", include_str!("golden/v1_full.purloom"), 1),
        ("v2_graph", include_str!("golden/v2_graph.purloom"), 2),
        ("v2_lanes", include_str!("golden/v2_lanes.purloom"), 2),
        ("v2_notes", include_str!("golden/v2_notes.purloom"), 2),
        (
            "v7_edge_fades",
            include_str!("golden/v7_edge_fades.purloom"),
            7,
        ),
        (
            "v8_clip_sharing_containers",
            include_str!("golden/v8_clip_sharing_containers.purloom"),
            8,
        ),
        (
            "v9_mixing_hierarchy",
            include_str!("golden/v9_mixing_hierarchy.purloom"),
            9,
        ),
    ];

    for &(name, text, expected_reader) in goldens {
        let project = open_from_string(text).unwrap_or_else(|e| panic!("{name} failed: {e:?}"));
        assert!(project.production().is_empty(), "{name}");
        assert_eq!(required_reader(&project), expected_reader, "{name}");
        let saved = save_to_string(&project);
        assert!(
            !saved.contains("\"production\""),
            "{name} leaked production key"
        );
        assert_eq!(saved, text, "{name} was not byte-identical");
    }
}

#[test]
fn production_extensions_gate_reader_version_10_and_roundtrip_all_five_tables() {
    let (mut project, audio_clip, _note_clip, note_id, device_id, _lane_id, target) =
        demo_project();
    assert_eq!(required_reader(&project), 2);
    let baseline = save_to_string(&project);
    assert!(!baseline.contains("\"production\""));

    // Add a suite with a panel so panel_surfaces is also tested.
    let track = project.tracks()[0].id;
    let suite_device = DeviceId(project.next_id());
    let panel_id = PanelId(project.next_id() + 1);
    let suite = Suite {
        name: "Synth".into(),
        panels: vec![Panel {
            id: panel_id,
            name: "Main".into(),
            schema: 1,
            bindings: vec![],
            blob: json!({ "legacy": true }),
        }],
        ..Suite::default()
    };
    project
        .apply(Command::AddSuiteDevice {
            track,
            position: 1,
            kind: ModuleKind::new("purloom.suite").unwrap(),
            module_version: 1,
            params: BTreeMap::new(),
            inner: SuiteInit(suite),
        })
        .unwrap();
    let real_panel_id = project
        .device(suite_device)
        .unwrap()
        .inner
        .as_deref()
        .unwrap()
        .panels[0]
        .id;

    // G2: ClipMixProps
    let mix_props = ClipMixProps {
        fade_in_ticks: Tick(120),
        fade_out_ticks: Tick(240),
        fade_in_curve: 0.45,
        fade_out_curve: -0.35,
        gain_db: -4.5,
        loop_enabled: true,
        loop_length_ticks: Some(Tick(960)),
        reverse: true,
        pitch_semitones: 3.5,
        muted: false,
    };
    project
        .apply(Command::SetClipMixProps {
            clip: audio_clip,
            props: Some(mix_props),
        })
        .unwrap();

    // G11: NoteExpression with breakpoint envelopes
    let note_expr = NoteExpression {
        release_velocity: 92,
        pitch_bend_cents: 150.0,
        timbre: 0.65,
        pressure: 0.8,
        pan: -0.25,
        gain_db: -2.0,
        chance: 0.75,
        pitch_envelope: vec![
            ExprBreakpoint::new(Tick(0), 0.0),
            ExprBreakpoint {
                offset_ticks: Tick(240),
                value: 200.0,
                curve: SegmentCurve::Curve { tension: 0.5 },
            },
        ],
        pressure_envelope: vec![
            ExprBreakpoint::new(Tick(0), 0.1),
            ExprBreakpoint {
                offset_ticks: Tick(360),
                value: 0.9,
                curve: SegmentCurve::SCurve { tension: -0.3 },
            },
        ],
        timbre_envelope: vec![ExprBreakpoint {
            offset_ticks: Tick(120),
            value: 0.4,
            curve: SegmentCurve::Hold,
        }],
    };
    project
        .apply(Command::SetNoteExpression {
            note: note_id,
            expression: Some(note_expr.clone()),
        })
        .unwrap();

    // G12: CurveLaneExt
    project
        .apply(Command::SetSegmentCurve {
            target: target.clone(),
            tick: Tick(0),
            curve: Some(SegmentCurve::Curve { tension: 0.6 }),
        })
        .unwrap();
    project
        .apply(Command::SetSegmentCurve {
            target: target.clone(),
            tick: Tick(960),
            curve: Some(SegmentCurve::SCurve { tension: -0.4 }),
        })
        .unwrap();

    // G13: ClipWarpSpec
    let warp_spec = ClipWarpSpec {
        mode: WarpStretchMode::Polyphonic,
        pins: vec![
            WarpPin {
                source_frame: 0,
                song_tick: Tick(0),
                locked: true,
            },
            WarpPin {
                source_frame: 24_000,
                song_tick: Tick(480),
                locked: false,
            },
            WarpPin {
                source_frame: 48_000,
                song_tick: Tick(1_020),
                locked: true,
            },
        ],
    };
    project
        .apply(Command::SetClipWarpSpec {
            clip: audio_clip,
            warp: Some(warp_spec.clone()),
        })
        .unwrap();

    // G10: SurfaceDef (all 9 widget kinds across device & panel)
    let device_surface = SurfaceDef::new(
        6,
        3,
        vec![
            SurfaceControlDef {
                kind: SurfaceWidgetKind::Knob,
                col: 0,
                row: 0,
                col_span: 1,
                row_span: 1,
                target_param: Some(ParamKey::new("cutoff").unwrap()),
                label: "Cutoff".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::BipolarKnob,
                col: 1,
                row: 0,
                col_span: 1,
                row_span: 1,
                target_param: None,
                label: "Pan".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::VerticalFader,
                col: 2,
                row: 0,
                col_span: 1,
                row_span: 2,
                target_param: None,
                label: "Level".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::Toggle,
                col: 3,
                row: 0,
                col_span: 1,
                row_span: 1,
                target_param: None,
                label: "Bypass".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::SteppedSelector,
                col: 4,
                row: 0,
                col_span: 2,
                row_span: 1,
                target_param: None,
                label: "Mode".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::XyPad,
                col: 0,
                row: 1,
                col_span: 2,
                row_span: 2,
                target_param: None,
                label: "Morph".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::Meter,
                col: 3,
                row: 1,
                col_span: 1,
                row_span: 2,
                target_param: None,
                label: "GR".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::Label,
                col: 4,
                row: 1,
                col_span: 2,
                row_span: 1,
                target_param: None,
                label: "Filter".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::Divider,
                col: 4,
                row: 2,
                col_span: 2,
                row_span: 1,
                target_param: None,
                label: String::new(),
            },
        ],
    )
    .unwrap();
    project
        .apply(Command::SetDeviceSurface {
            device: device_id,
            surface: Some(device_surface.clone()),
        })
        .unwrap();

    let panel_surface = SurfaceDef::new(
        2,
        1,
        vec![SurfaceControlDef {
            kind: SurfaceWidgetKind::Knob,
            col: 0,
            row: 0,
            col_span: 2,
            row_span: 1,
            target_param: Some(ParamKey::new("cutoff").unwrap()),
            label: "Macro 1".into(),
        }],
    )
    .unwrap();
    project
        .apply(Command::SetPanelSurface {
            panel: real_panel_id,
            surface: Some(panel_surface.clone()),
        })
        .unwrap();

    validate_project(&project).unwrap();
    assert_eq!(
        required_reader(&project),
        PRODUCTION_EXTENSIONS_READER_VERSION
    );
    assert_eq!(PRODUCTION_EXTENSIONS_READER_VERSION, 10);

    let saved = save_to_string(&project);
    let parsed: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(parsed["version"], json!(10));
    assert_eq!(parsed["min_reader"], json!(10));

    let loaded = open_from_string(&saved).unwrap();
    assert_eq!(loaded, project);
    assert_eq!(save_to_string(&loaded), saved);
    assert_eq!(loaded.clip_mix_props(audio_clip), Some(&mix_props));
    assert_eq!(loaded.note_expression(note_id), Some(&note_expr));
    assert_eq!(loaded.clip_warp_spec(audio_clip), Some(&warp_spec));
    assert_eq!(loaded.device_surface(device_id), Some(&device_surface));
    assert_eq!(loaded.panel_surface(real_panel_id), Some(&panel_surface));
    assert_eq!(
        loaded.segment_curve(&target, Tick(0)),
        Some(SegmentCurve::Curve { tension: 0.6 })
    );

    // Downgrading min_reader below 10 must be rejected when production metadata is present.
    let mut downgraded = parsed.clone();
    downgraded["min_reader"] = json!(9);
    assert!(matches!(
        open_from_string(&serde_json::to_string(&downgraded).unwrap()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));

    // Future-file pruning keeps known production fields and drops unknown nested keys.
    let mut future = parsed;
    future["version"] = json!(11);
    future["min_reader"] = json!(10);
    future["production"]["future_table"] = json!([1, 2, 3]);
    future["production"]["clip_mix"][0]["future_flag"] = json!(true);
    future["production"]["note_expressions"][0]["future_lane"] = json!([]);
    future["production"]["clip_warps"][0]["pins"][0]["future_transient"] = json!(0.9);
    future["production"]["device_surfaces"][0]["surface"]["controls"][0]["future_style"] =
        json!("flat");
    let pruned_loaded = open_from_string(&serde_json::to_string(&future).unwrap()).unwrap();
    assert_eq!(pruned_loaded, project);
}

#[test]
fn warp_pin_validation_enforces_strict_monotonicity_and_maps_ticks_to_frames() {
    let valid = ClipWarpSpec {
        mode: WarpStretchMode::Beats,
        pins: vec![
            WarpPin {
                source_frame: 0,
                song_tick: Tick(0),
                locked: true,
            },
            WarpPin {
                source_frame: 48_000,
                song_tick: Tick(960),
                locked: true,
            },
            WarpPin {
                source_frame: 96_000,
                song_tick: Tick(1_440),
                locked: false,
            },
        ],
    };
    valid.validate().unwrap();
    assert_eq!(valid.map_tick_to_source_frame(Tick(0)), Some(0.0));
    assert_eq!(valid.map_tick_to_source_frame(Tick(480)), Some(24_000.0));
    assert_eq!(valid.map_tick_to_source_frame(Tick(1_200)), Some(72_000.0));
    assert_eq!(valid.map_tick_to_source_frame(Tick(2_000)), Some(96_000.0));

    let invalid_cases = [
        // Equal source_frame
        vec![
            WarpPin {
                source_frame: 100,
                song_tick: Tick(0),
                locked: false,
            },
            WarpPin {
                source_frame: 100,
                song_tick: Tick(480),
                locked: false,
            },
        ],
        // Decreasing source_frame
        vec![
            WarpPin {
                source_frame: 500,
                song_tick: Tick(0),
                locked: false,
            },
            WarpPin {
                source_frame: 400,
                song_tick: Tick(480),
                locked: false,
            },
        ],
        // Equal song_tick
        vec![
            WarpPin {
                source_frame: 0,
                song_tick: Tick(480),
                locked: false,
            },
            WarpPin {
                source_frame: 1_000,
                song_tick: Tick(480),
                locked: false,
            },
        ],
        // Decreasing song_tick
        vec![
            WarpPin {
                source_frame: 0,
                song_tick: Tick(480),
                locked: false,
            },
            WarpPin {
                source_frame: 1_000,
                song_tick: Tick(240),
                locked: false,
            },
        ],
        // Negative song_tick
        vec![WarpPin {
            source_frame: 0,
            song_tick: Tick(-1),
            locked: false,
        }],
    ];

    for pins in invalid_cases {
        let spec = ClipWarpSpec {
            mode: WarpStretchMode::Monophonic,
            pins,
        };
        assert!(matches!(
            spec.validate(),
            Err(Error::InvariantViolation(InvariantViolation::WarpPinOrder))
        ));
    }

    // All 7 stretch modes roundtrip cleanly
    let (mut project, audio_clip, ..) = demo_project();
    for mode in [
        WarpStretchMode::Off,
        WarpStretchMode::Uniform,
        WarpStretchMode::RePitch,
        WarpStretchMode::Beats,
        WarpStretchMode::Monophonic,
        WarpStretchMode::Polyphonic,
        WarpStretchMode::Texture,
    ] {
        project
            .set_clip_warp_spec(
                audio_clip,
                Some(ClipWarpSpec {
                    mode,
                    pins: Vec::new(),
                }),
            )
            .unwrap();
        let loaded = open_from_string(&save_to_string(&project)).unwrap();
        assert_eq!(loaded.clip_warp_spec(audio_clip).unwrap().mode, mode);
    }
}

#[test]
fn curve_evaluation_is_monotonic_matches_ui_math_and_is_nan_safe() {
    let curves = [
        SegmentCurve::Linear,
        SegmentCurve::Hold,
        SegmentCurve::Curve { tension: -1.0 },
        SegmentCurve::Curve { tension: -0.5 },
        SegmentCurve::Curve { tension: 0.0 },
        SegmentCurve::Curve { tension: 0.5 },
        SegmentCurve::Curve { tension: 1.0 },
        SegmentCurve::SCurve { tension: -1.0 },
        SegmentCurve::SCurve { tension: -0.5 },
        SegmentCurve::SCurve { tension: 0.0 },
        SegmentCurve::SCurve { tension: 0.5 },
        SegmentCurve::SCurve { tension: 1.0 },
    ];

    // Monotonicity on ascending [0.2, 0.9] and descending [0.9, 0.2] segments
    for curve in curves {
        let mut prev_asc = f64::NEG_INFINITY;
        let mut prev_desc = f64::INFINITY;
        for step in 0..=100 {
            let t = f64::from(step) / 100.0;
            let asc = eval_curve_segment(t, 0.2, 0.9, curve);
            let desc = eval_curve_segment(t, 0.9, 0.2, curve);
            assert!(asc.is_finite() && (0.2..=0.9).contains(&asc));
            assert!(desc.is_finite() && (0.2..=0.9).contains(&desc));
            assert!(asc >= prev_asc - 1.0e-12, "asc not monotonic for {curve:?}");
            assert!(
                desc <= prev_desc + 1.0e-12,
                "desc not monotonic for {curve:?}"
            );
            prev_asc = asc;
            prev_desc = desc;
        }
        assert_eq!(eval_curve_segment(0.0, 0.2, 0.9, curve), 0.2);
        assert_eq!(eval_curve_segment(1.0, 0.2, 0.9, curve), 0.9);
    }

    // Exact UI parity checks:
    // Positive Curve tension bows above linear midpoint; negative bows below.
    let mid_pos = eval_curve_progress(0.5, SegmentCurve::Curve { tension: 0.5 });
    let mid_neg = eval_curve_progress(0.5, SegmentCurve::Curve { tension: -0.5 });
    assert!(mid_pos > 0.5 && mid_neg < 0.5);
    // Symmetric S-curve passes through 0.5 at t = 0.5
    let scurve_mid = eval_curve_progress(0.5, SegmentCurve::SCurve { tension: 0.8 });
    assert!((scurve_mid - 0.5).abs() < 1.0e-12);
    // Hold stays at y0 until t >= 1.0
    assert_eq!(eval_curve_segment(0.999, 0.1, 0.8, SegmentCurve::Hold), 0.1);
    assert_eq!(eval_curve_segment(1.0, 0.1, 0.8, SegmentCurve::Hold), 0.8);

    // NaN / Inf safety
    for bad_t in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let out = eval_curve_segment(bad_t, 0.25, 0.75, SegmentCurve::Curve { tension: f32::NAN });
        assert!(out.is_finite());
    }
    let bad_y = eval_curve_segment(
        0.5,
        f64::NAN,
        f64::INFINITY,
        SegmentCurve::SCurve {
            tension: f32::INFINITY,
        },
    );
    assert!(bad_y.is_finite());
    assert_eq!(clamp_curve_tension(f32::NAN), 0.0);
    assert_eq!(clamp_curve_tension(5.0), 1.0);
    assert_eq!(clamp_curve_tension(-5.0), -1.0);

    // Project::lane_value_at_curved uses companion curve and falls back to base Shape
    let (mut project, _audio, _note_clip, _note, _device, lane_id, target) = demo_project();
    assert!((project.lane_value_at_curved(lane_id, Tick(480)).unwrap() - 0.5).abs() < 1.0e-9);
    project
        .set_segment_curve(target, Tick(0), Some(SegmentCurve::Curve { tension: 0.75 }))
        .unwrap();
    let curved = project.lane_value_at_curved(lane_id, Tick(480)).unwrap();
    assert!(curved > 0.75 && curved < 1.0);
    // Second segment [960..1920) has no override, uses Shape::Linear
    let second_mid = project.lane_value_at_curved(lane_id, Tick(1_440)).unwrap();
    assert!((second_mid - 0.625).abs() < 1.0e-9);
}

#[test]
fn mpe_expression_and_clip_mix_bounds_clamping_and_validation() {
    let raw_expr = NoteExpression {
        release_velocity: 200,
        pitch_bend_cents: 9_999.0,
        timbre: 2.5,
        pressure: -0.5,
        pan: f32::NAN,
        gain_db: -120.0,
        chance: f32::INFINITY,
        pitch_envelope: vec![
            ExprBreakpoint {
                offset_ticks: Tick(200),
                value: -9_999.0,
                curve: SegmentCurve::Curve { tension: 3.0 },
            },
            ExprBreakpoint {
                offset_ticks: Tick(-10),
                value: f32::NAN,
                curve: SegmentCurve::SCurve { tension: f32::NAN },
            },
            ExprBreakpoint {
                offset_ticks: Tick(200),
                value: 100.0,
                curve: SegmentCurve::Linear,
            },
        ],
        pressure_envelope: vec![ExprBreakpoint::new(Tick(10), 4.0)],
        timbre_envelope: vec![ExprBreakpoint::new(Tick(10), -2.0)],
    };
    assert!(matches!(
        raw_expr.validate(),
        Err(Error::InvariantViolation(
            InvariantViolation::NoteExpression
        ))
    ));

    let clean = raw_expr.sanitized();
    clean.validate().unwrap();
    assert_eq!(clean.release_velocity, 127);
    assert_eq!(clean.pitch_bend_cents, 4_800.0);
    assert_eq!(clean.timbre, 1.0);
    assert_eq!(clean.pressure, 0.0);
    assert_eq!(clean.pan, 0.0);
    assert_eq!(clean.gain_db, -60.0);
    assert_eq!(clean.chance, 1.0);
    assert_eq!(clean.pitch_envelope.len(), 2);
    assert_eq!(clean.pitch_envelope[0].offset_ticks, Tick(0));
    assert_eq!(clean.pitch_envelope[0].value, 0.0);
    assert_eq!(clean.pitch_envelope[1].offset_ticks, Tick(200));
    assert_eq!(clean.pitch_envelope[1].value, 100.0);
    assert_eq!(clean.pressure_envelope[0].value, 1.0);
    assert_eq!(clean.timbre_envelope[0].value, 0.0);

    let raw_mix = ClipMixProps {
        fade_in_ticks: Tick(-5),
        fade_out_ticks: Tick(100),
        fade_in_curve: 4.0,
        fade_out_curve: f32::NAN,
        gain_db: 42.0,
        loop_enabled: true,
        loop_length_ticks: Some(Tick(0)),
        reverse: false,
        pitch_semitones: -99.0,
        muted: true,
    };
    assert!(matches!(
        raw_mix.validate(),
        Err(Error::InvariantViolation(InvariantViolation::ClipMixProps))
    ));
    let clean_mix = raw_mix.sanitized();
    clean_mix.validate().unwrap();
    assert_eq!(clean_mix.fade_in_ticks, Tick(0));
    assert_eq!(clean_mix.fade_in_curve, 1.0);
    assert_eq!(clean_mix.fade_out_curve, 0.0);
    assert_eq!(clean_mix.gain_db, CLIP_GAIN_MAX_DB);
    assert_eq!(clean_mix.loop_length_ticks, None);
    assert_eq!(clean_mix.pitch_semitones, -48.0);
    assert!(clean_mix.muted);
    assert_eq!(
        ClipMixProps {
            gain_db: -200.0,
            ..Default::default()
        }
        .sanitized()
        .gain_db,
        CLIP_GAIN_MIN_DB
    );
    assert_eq!(clamp_fade_curve(f32::NEG_INFINITY), 0.0);
    assert_eq!(eval_fade_gain(0.0, 0.5), 0.0);
    assert_eq!(eval_fade_gain(1.0, 0.5), 1.0);
    assert!(eval_fade_gain(0.5, 0.5) > 0.5);
    assert!(eval_fade_gain(0.5, -0.5) < 0.5);
    assert_eq!(eval_fade_gain(f32::NAN, 0.5), 0.0);
}

#[test]
fn surface_def_rejects_overlaps_and_upgrades_legacy_panel_blobs() {
    // Overlapping controls must fail with SurfaceOverlap
    let overlapping = SurfaceDef::new(
        4,
        2,
        vec![
            SurfaceControlDef {
                kind: SurfaceWidgetKind::XyPad,
                col: 0,
                row: 0,
                col_span: 2,
                row_span: 2,
                target_param: None,
                label: "Pad".into(),
            },
            SurfaceControlDef {
                kind: SurfaceWidgetKind::Knob,
                col: 1,
                row: 1,
                col_span: 1,
                row_span: 1,
                target_param: None,
                label: "Collide".into(),
            },
        ],
    );
    assert!(matches!(
        overlapping,
        Err(Error::InvariantViolation(
            InvariantViolation::SurfaceOverlap
        ))
    ));

    // Out-of-bounds span or zero grid dimension must fail with SurfaceDef
    assert!(matches!(
        SurfaceDef::new(0, 2, vec![]),
        Err(Error::InvariantViolation(InvariantViolation::SurfaceDef))
    ));
    assert!(matches!(
        SurfaceDef::new(
            2,
            2,
            vec![SurfaceControlDef {
                kind: SurfaceWidgetKind::Knob,
                col: 1,
                row: 0,
                col_span: 2,
                row_span: 1,
                target_param: None,
                label: "TooWide".into(),
            }]
        ),
        Err(Error::InvariantViolation(InvariantViolation::SurfaceDef))
    ));

    // Legacy Panel.blob (v1 grid) upgrades cleanly into SurfaceDef
    let legacy_panel = Panel {
        id: PanelId(50),
        name: "Filter".into(),
        schema: 1,
        bindings: vec![
            Binding {
                control: "cutoff".into(),
                exposed: ParamKey::new("cutoff").unwrap(),
            },
            Binding {
                control: "res".into(),
                exposed: ParamKey::new("resonance").unwrap(),
            },
        ],
        blob: json!({
            "grid": {
                "v": 1,
                "columns": 4,
                "cells": {
                    "cutoff": { "x": 0, "y": 0 },
                    "res": { "x": 1, "y": 1 }
                }
            }
        }),
    };
    let upgraded = SurfaceDef::from_panel(&legacy_panel).unwrap().unwrap();
    assert_eq!(upgraded.columns, 4);
    assert_eq!(upgraded.rows, 2);
    assert_eq!(upgraded.controls.len(), 2);
    assert_eq!(
        upgraded.controls[0].target_param,
        Some(ParamKey::new("cutoff").unwrap())
    );

    // Typed blob roundtrip via to_panel_blob / from_panel
    let blob_panel = Panel {
        id: PanelId(51),
        name: "Typed".into(),
        schema: 2,
        bindings: vec![],
        blob: upgraded.to_panel_blob(),
    };
    assert_eq!(SurfaceDef::from_panel(&blob_panel).unwrap(), Some(upgraded));

    // Opaque unknown legacy blob returns Ok(None) safely
    let opaque_panel = Panel {
        id: PanelId(52),
        name: "Opaque".into(),
        schema: 1,
        bindings: vec![],
        blob: json!({ "custom_vendor": [1, 2, 3] }),
    };
    assert_eq!(SurfaceDef::from_panel(&opaque_panel).unwrap(), None);
}

#[test]
fn orphan_pruning_and_undo_redo_snapshots_keep_production_state_consistent() {
    let (mut project, audio_clip, _note_clip, note_id, device_id, lane_id, target) = demo_project();
    let mut history = History::new();

    // Populate via undoable commands
    let mix = ClipMixProps {
        gain_db: -6.0,
        ..Default::default()
    };
    let warp = ClipWarpSpec {
        mode: WarpStretchMode::Uniform,
        pins: vec![WarpPin {
            source_frame: 0,
            song_tick: Tick(0),
            locked: true,
        }],
    };
    let expr = NoteExpression {
        timbre: 0.7,
        ..Default::default()
    };
    let surface = SurfaceDef::new(
        2,
        1,
        vec![SurfaceControlDef {
            kind: SurfaceWidgetKind::Knob,
            col: 0,
            row: 0,
            col_span: 1,
            row_span: 1,
            target_param: Some(ParamKey::new("cutoff").unwrap()),
            label: "Cutoff".into(),
        }],
    )
    .unwrap();

    history
        .do_(
            &mut project,
            Command::Batch(vec![
                Command::SetClipMixProps {
                    clip: audio_clip,
                    props: Some(mix),
                },
                Command::SetClipWarpSpec {
                    clip: audio_clip,
                    warp: Some(warp.clone()),
                },
                Command::SetNoteExpression {
                    note: note_id,
                    expression: Some(expr.clone()),
                },
                Command::SetSegmentCurve {
                    target: target.clone(),
                    tick: Tick(0),
                    curve: Some(SegmentCurve::Curve { tension: 0.4 }),
                },
                Command::SetDeviceSurface {
                    device: device_id,
                    surface: Some(surface.clone()),
                },
            ]),
        )
        .unwrap();
    assert_eq!(required_reader(&project), 10);

    // Project::snapshot stays independent
    let snap = project.snapshot();
    assert_eq!(snap, project);

    // Deleting entities via Command cleans up production entries and undo restores them cleanly
    history
        .do_(&mut project, Command::RemoveClip { id: audio_clip })
        .unwrap();
    assert_eq!(project.clip_mix_props(audio_clip), None);
    assert_eq!(project.clip_warp_spec(audio_clip), None);
    history.undo(&mut project).unwrap();
    assert_eq!(project.clip_mix_props(audio_clip), Some(&mix));
    assert_eq!(project.clip_warp_spec(audio_clip), Some(&warp));

    history
        .do_(&mut project, Command::RemoveDevice { id: device_id })
        .unwrap();
    assert_eq!(project.device_surface(device_id), None);
    history.undo(&mut project).unwrap();
    assert_eq!(project.device_surface(device_id), Some(&surface));

    history
        .do_(&mut project, Command::RemoveLane { id: lane_id })
        .unwrap();
    assert_eq!(project.curve_lane(&target), None);
    history.undo(&mut project).unwrap();
    assert_eq!(
        project.segment_curve(&target, Tick(0)),
        Some(SegmentCurve::Curve { tension: 0.4 })
    );

    // Direct low-level removal + snapshot injection with stale IDs -> prune_orphans sweeps all of them
    let saved_prod = project.production_snapshot();
    project.remove_clip(audio_clip).unwrap();
    let pruned_clip = project.prune_orphans();
    assert_eq!(pruned_clip, 2); // clip_mix + clip_warps
    assert_eq!(project.clip_mix_props(audio_clip), None);
    assert_eq!(project.clip_warp_spec(audio_clip), None);

    // Inject stale entries via restore_production_snapshot (e.g. from external/legacy state)
    let mut stale = ProductionMeta::default();
    stale.clip_mix.insert(ClipId(999_991), mix);
    stale.clip_warps.insert(ClipId(999_992), warp);
    stale.note_expressions.insert(NoteId(999_993), expr);
    stale.curve_lanes.insert(
        Target::Pan(purloom_core::TrackId(999_994)),
        CurveLaneExt {
            segments: BTreeMap::from([(Tick(0), SegmentCurve::Hold)]),
        },
    );
    stale
        .device_surfaces
        .insert(DeviceId(999_995), surface.clone());
    stale.panel_surfaces.insert(PanelId(999_996), surface);
    project.restore_production_snapshot(stale).unwrap();
    assert_eq!(required_reader(&project), 10);

    let pruned_all = project.prune_orphans();
    assert_eq!(pruned_all, 6);
    assert!(project.production().is_empty());
    assert_eq!(required_reader(&project), 2);

    // Snapshot remained untouched throughout
    assert_eq!(snap.production(), &saved_prod);
}
