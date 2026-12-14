use purloom_gfx::{Backdrop, Color, Command, Point, Rect};
use purloom_ui_core::{
    paper_grain_mask, ClayBudget, ClipHue, TextAlign, TextEngine, ThemeCraft, ThemeId,
};

use crate::*;

fn make_text() -> TextEngine {
    TextEngine::bundled_only()
}

#[test]
fn sheet_desk_backdrop_emits_shader_and_optional_grain() {
    let rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let grain = paper_grain_mask(32, 7);
    for theme in ThemeId::ALL {
        let craft = ThemeCraft::for_theme(theme);
        let mut cmds = Vec::new();
        draw_desk_backdrop(rect, theme, &craft, 1.5, Some(&grain), &mut cmds);
        if let Some(expected_variant) = craft.backdrop_variant {
            assert!(matches!(
                cmds.first(),
                Some(Command::BackdropShader { variant, .. }) if *variant == expected_variant
            ));
        } else {
            assert!(matches!(cmds.first(), Some(Command::BrushedMetal { .. })));
        }
        let has_tile = cmds.iter().any(|c| matches!(c, Command::Tile { .. }));
        assert_eq!(has_tile, craft.grain > 0.0);
    }
}

#[test]
fn float_glass_blur_respects_material_and_never_stacks_glass_on_glass() {
    let rect = Rect::new(100.0, 100.0, 320.0, 220.0);
    let night = ThemeId::Night;
    let craft = ThemeCraft::for_theme(night);

    let mut glass_cmds = Vec::new();
    draw_float_glass(
        rect,
        FloatGlassOptions::default(),
        night.palette(),
        &craft,
        &mut glass_cmds,
    );
    assert!(glass_cmds.iter().any(|c| matches!(
        c,
        Command::PushLayer {
            backdrop: Some(Backdrop::Blur { radius }),
            ..
        } if *radius > 0.0
    )));

    // Stacked popover over glass must be opaque (no nested blur)
    let mut opaque_cmds = Vec::new();
    draw_float_glass(
        rect,
        FloatGlassOptions {
            opaque_over_glass: true,
            ..Default::default()
        },
        night.palette(),
        &craft,
        &mut opaque_cmds,
    );
    assert!(!opaque_cmds.iter().any(|c| matches!(
        c,
        Command::PushLayer {
            backdrop: Some(Backdrop::Blur { .. }),
            ..
        }
    )));
}

#[test]
fn splitter_stays_hidden_until_hover_active_or_layout_edit() {
    let rect = Rect::new(240.0, 48.0, 8.0, 600.0);
    let pal = ThemeId::Day.palette();
    let mut cmds = Vec::new();
    draw_splitter(
        rect,
        Orientation::Vertical,
        false,
        false,
        false,
        pal,
        &mut cmds,
    );
    assert!(cmds.is_empty(), "splitter must stay invisible at rest");

    draw_splitter(
        rect,
        Orientation::Vertical,
        true,
        false,
        false,
        pal,
        &mut cmds,
    );
    assert!(
        cmds.is_empty(),
        "passive hover alone must not show visual splitter grip pills"
    );

    draw_splitter(
        rect,
        Orientation::Vertical,
        false,
        true,
        false,
        pal,
        &mut cmds,
    );
    assert!(!cmds.is_empty(), "active drag reveals splitter handle");

    cmds.clear();
    draw_splitter(
        rect,
        Orientation::Horizontal,
        false,
        false,
        true,
        pal,
        &mut cmds,
    );
    assert!(!cmds.is_empty());
}

#[test]
fn pill_button_clay_budget_and_segmented_control_never_use_blue_for_active() {
    let mut budget = ClayBudget::new();
    assert_eq!(
        PillVariant::primary_in(&mut budget, 1),
        PillVariant::Primary
    );
    assert_eq!(
        PillVariant::primary_in(&mut budget, 1),
        PillVariant::Neutral
    );

    let theme = ThemeId::Day;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);

    let items = [
        SegmentItem::text("Arrange"),
        SegmentItem::text("Mix"),
        SegmentItem::text("Edit"),
    ];
    let rects = draw_segmented_control(
        &mut ctx,
        Rect::new(0.0, 0.0, 180.0, 26.0),
        &items,
        0,
        Some(1),
        None,
        false,
    );
    assert_eq!(rects.len(), 3);
    // Active tab must use raised + ink, never Lake selection blue
    let select = theme.palette().select;
    assert!(!cmds.iter().any(|c| matches!(
        c,
        Command::RoundedRect { fill, .. } if *fill == select
    )));
}

#[test]
fn track_msr_returns_all_hit_rects() {
    let theme = ThemeId::Night;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    let rects = draw_track_msr(
        &mut ctx,
        Rect::new(0.0, 0.0, 100.0, 20.0),
        TrackMsrState {
            mute: true,
            solo: false,
            arm: true,
            auto_open: Some(true),
            ..Default::default()
        },
    );
    assert!(rects.auto.is_some());
    assert!(!rects.mute.is_empty() && !rects.solo.is_empty() && !rects.arm.is_empty());
}

#[test]
fn knob_drag_fine_reset_and_paint() {
    assert!((knob_apply_drag(0.5, -100.0, false) - 1.0).abs() < 1e-5);
    assert!((knob_apply_drag(0.5, -100.0, true) - 0.55).abs() < 1e-5);
    assert_eq!(knob_double_click_reset(1, 0.4), None);
    assert_eq!(knob_double_click_reset(2, 0.4), Some(0.4));

    let theme = ThemeId::Day;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    let spec = KnobSpec::new(0.75, ClipHue::Ochre.color(theme))
        .bipolar(true)
        .mod_range(Some(-0.2))
        .label("Cutoff")
        .readout("2.40 kHz");
    let hit = draw_knob(
        &mut ctx,
        Rect::new(0.0, 0.0, 64.0, 68.0),
        &spec,
        WidgetState::NORMAL.hovered(true),
    );
    assert!(!hit.is_empty());
    let arc_count = cmds
        .iter()
        .filter(|c| matches!(c, Command::Arc { .. }))
        .count();
    assert!(arc_count >= 3, "expected track, value, and mod halo arcs");
}

#[test]
fn fader_db_roundtrip_grab_offset_and_meters() {
    for db in [-60.0_f32, -48.0, -24.0, -12.0, -6.0, 0.0, 3.0, 6.0] {
        let n = db_to_fader_norm(db);
        let back = fader_norm_to_db(n);
        assert!((back - db).abs() < 1e-3, "db={db}, norm={n}, back={back}");
    }
    let slot = Rect::new(20.0, 10.0, 4.0, 110.0);
    // Grabbed top edge of 10px cap when cap is at top (y=10): pointer_y=10, grab_offset=0 -> 1.0
    assert!((fader_drag_value(slot, 10.0, 0.0, 10.0) - 1.0).abs() < 1e-5);
    // Grabbed bottom edge (grab_offset=10) at bottom of slot (pointer_y=120) -> 0.0
    assert!(fader_drag_value(slot, 120.0, 10.0, 10.0).abs() < 1e-5);

    let theme = ThemeId::Night;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    let geom = draw_vertical_fader(
        &mut ctx,
        Rect::new(0.0, 0.0, 56.0, 180.0),
        &FaderSpec {
            db: -9.0,
            accent: ClipHue::Ochre.color(theme),
            show_ticks: true,
            readout: Some("-9.0"),
        },
        WidgetState::NORMAL,
    );
    assert!(!geom.slot.is_empty() && !geom.cap.is_empty());

    draw_stereo_meter(
        Rect::new(60.0, 10.0, 10.0, 150.0),
        StereoMeterSpec {
            left: 0.85,
            right: 0.95,
            peak_left: 0.90,
            peak_right: 0.98,
            clip_left: false,
            clip_right: true,
        },
        theme.palette(),
        ctx.cmds,
    );
    draw_lufs_meter(
        &mut ctx,
        Rect::new(80.0, 10.0, 64.0, 150.0),
        &LufsMeterSpec {
            integrated_lufs: -14.2,
            target_lufs: -14.0,
            target_label: "-14",
        },
    );
    assert!(cmds.len() > 20);
}

#[test]
fn clip_renderer_balances_clips_and_draws_waveform_and_midi() {
    let theme = ThemeId::Day;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);

    let peaks = [(-0.2, 0.3), (-0.8, 0.9), (-0.4, 0.5), (-0.1, 0.2)];
    let mut audio_spec = ClipSpec::new(
        "Kick B",
        ClipHue::Blue.color(theme),
        ClipContent::AudioWaveform(&peaks),
    );
    audio_spec.selected = true;
    audio_spec.fade_in_px = 12.0;
    audio_spec.fade_out_px = 10.0;
    audio_spec.loop_dividers_x = &[80.0];
    draw_clip(&mut ctx, Rect::new(0.0, 0.0, 160.0, 48.0), &audio_spec);

    let notes = [
        MiniMidiNote {
            start_norm: 0.05,
            len_norm: 0.25,
            pitch_norm: 0.2,
        },
        MiniMidiNote {
            start_norm: 0.4,
            len_norm: 0.45,
            pitch_norm: 0.8,
        },
    ];
    let midi_spec = ClipSpec::new(
        "Chorus chords",
        ClipHue::Ochre.color(theme),
        ClipContent::MidiNotes(&notes),
    );
    draw_clip(&mut ctx, Rect::new(0.0, 60.0, 160.0, 48.0), &midi_spec);

    let pushes = cmds
        .iter()
        .filter(|c| matches!(c, Command::PushRoundedClip { .. }))
        .count();
    let pops = cmds
        .iter()
        .filter(|c| matches!(c, Command::PopClip))
        .count();
    assert_eq!(pushes, pops);
    assert!(
        !cmds.iter().any(|c| matches!(c, Command::Ribbon { .. })),
        "waveforms must render crisp vertical columns, not blobby ribbons"
    );
    let column_count = cmds
        .iter()
        .filter(|c| matches!(c, Command::Rect { rect, .. } if (rect.width - 1.0).abs() < 0.01))
        .count();
    assert!(
        column_count >= 50,
        "expected dense 1px transient columns, got {column_count}"
    );
}

#[test]
fn segmented_control_sizes_segments_to_content_before_truncating() {
    let theme = ThemeId::Tide;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);

    let items = [
        SegmentItem::text("Equal power"),
        SegmentItem::text("Linear"),
    ];
    let rects = draw_segmented_control(
        &mut ctx,
        Rect::new(0.0, 0.0, 160.0, 24.0),
        &items,
        0,
        None,
        None,
        false,
    );
    assert_eq!(rects.len(), 2);
    assert!(
        rects[0].width > rects[1].width + 12.0,
        "longer 'Equal power' segment must get proportionally wider rect than 'Linear': {rects:?}"
    );
}

#[test]
fn eq_and_osc_visualizers_emit_paths_and_in_bounds_node() {
    let theme = ThemeId::Day;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    let rect = Rect::new(10.0, 10.0, 220.0, 110.0);

    for mode in [
        FilterMode::LowPass24,
        FilterMode::LowPass12,
        FilterMode::BandPass,
        FilterMode::HighPass,
        FilterMode::Tilt,
    ] {
        let mut spec = EqCurveSpec::new(mode, 0.65, 0.35, ClipHue::Ochre.color(theme));
        spec.tilt_db = -1.5;
        spec.header_readout = Some("2.40 kHz");
        let node: Point = draw_eq_curve(&mut ctx, rect, &spec, true, false);
        assert!(rect.contains(node), "node {node:?} outside {rect:?}");
    }

    for wave in [
        OscWave::Saw,
        OscWave::Square,
        OscWave::Triangle,
        OscWave::Sine,
    ] {
        draw_osc_display(
            &mut ctx,
            rect,
            &OscDisplaySpec {
                wave,
                detune_norm: 0.35,
                voices: 8,
                accent: ClipHue::Ochre.color(theme),
                header_readout: Some("Saw x8"),
            },
        );
    }
    assert!(cmds.iter().any(|c| matches!(c, Command::Path { .. })));
}

#[test]
fn fields_and_color_picker_return_valid_hit_regions() {
    let theme = ThemeId::Tide;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);

    draw_scrub_field(
        &mut ctx,
        Rect::new(0.0, 0.0, 96.0, 34.0),
        "120.00 BPM",
        Some("4/4 D"),
        TextAlign::Start,
        WidgetState::NORMAL.focused(true),
    );
    draw_select_chip(
        &mut ctx,
        Rect::new(0.0, 40.0, 110.0, 24.0),
        "1/16",
        WidgetState::NORMAL,
    );
    let sh = draw_search_field(
        &mut ctx,
        Rect::new(0.0, 70.0, 200.0, 28.0),
        "Ladder",
        "Search",
        WidgetState::NORMAL,
    );
    assert!(sh.clear.is_some());

    let picker = draw_color_picker_popover(
        &mut ctx,
        Rect::new(10.0, 110.0, 232.0, 186.0),
        ClipHue::Ochre.color(theme),
        true,
        Some(3),
        false,
    );
    assert_eq!(picker.swatches.len(), 16);
    assert!(picker.swatches.iter().all(|(r, _)| !r.is_empty()));
    assert!(!picker.apply_to_track.is_empty());
    assert!(!picker.default_btn.is_empty());
}

#[test]
fn every_icon_emits_commands() {
    let rect = Rect::new(0.0, 0.0, 16.0, 16.0);
    let color = ThemeId::Day.palette().ink;
    for &icon in Icon::ALL {
        let mut cmds = Vec::new();
        draw_icon(icon, rect, color, &mut cmds);
        assert!(!cmds.is_empty(), "icon {icon:?} emitted no commands");
    }
}

fn assert_pressed_e1_inverts_and_collapses_shadow(cmds: &[Command], label: &str) {
    assert!(
        !cmds.iter().any(|c| matches!(c, Command::Shadow { .. })),
        "{label}: pressed E1 control must collapse outer drop shadows"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Command::InnerShadow { offset, .. } if (offset.y - 1.0).abs() < 0.01
        )),
        "{label}: pressed E1 control must emit top (0, 1) shade inner shadow"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Command::InnerShadow { offset, .. } if (offset.y + 1.0).abs() < 0.01
        )),
        "{label}: pressed E1 control must emit bottom (0, -1) light catchlight inversion"
    );
}

fn assert_chamfer_after_outline(cmds: &[Command], label: &str) {
    let last_outline = cmds
        .iter()
        .rposition(|c| matches!(c, Command::Outline { .. }));
    let last_top_chamfer = cmds.iter().rposition(|c| {
        matches!(
            c,
            Command::InnerShadow { offset, .. } if (offset.y - 1.0).abs() < 0.01
        )
    });
    if let (Some(o), Some(ch)) = (last_outline, last_top_chamfer) {
        assert!(
            ch > o,
            "{label}: 1px top chamfer InnerShadow ({ch}) must sit after Outline ({o})"
        );
    }
}

#[test]
fn opaque_over_glass_and_reduce_transparency_force_unit_alpha() {
    let rect = Rect::new(100.0, 100.0, 260.0, 180.0);
    let night = ThemeId::Night;
    let craft = ThemeCraft::for_theme(night);
    let translucent_override = Color::rgba(0x20, 0x30, 0x40, 0x55);

    for opts in [
        FloatGlassOptions {
            fill_override: Some(translucent_override),
            ..Default::default()
        }
        .opaque_over_glass(true),
        FloatGlassOptions {
            fill_override: Some(translucent_override),
            ..Default::default()
        }
        .reduce_transparency(true),
    ] {
        let mut cmds = Vec::new();
        draw_float_glass(rect, opts, night.palette(), &craft, &mut cmds);
        assert!(!cmds.iter().any(|c| matches!(
            c,
            Command::PushLayer {
                backdrop: Some(Backdrop::Blur { .. }),
                ..
            }
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            Command::RoundedRect { fill, .. } if (fill.a - 1.0).abs() < 1e-4
        )));
    }
}

#[test]
fn aluminum_surfaces_emit_brushed_metal_and_preserve_chamfer_order() {
    let base_theme = ThemeId::Day;
    let pal = Palette::from_json_str(include_str!(
        "../../purloom-app/tests/fixtures/themes/anodized_aluminum.json"
    ))
    .expect("load anodized_aluminum.json fixture");
    let craft = ThemeCraft::anodized_aluminum(pal.select.with_alpha(0.28));
    let rect = Rect::new(16.0, 16.0, 280.0, 180.0);

    let mut sheet_cmds = Vec::new();
    draw_sheet(rect, 0.0, None, &pal, &craft, &mut sheet_cmds);
    assert!(sheet_cmds
        .iter()
        .any(|c| matches!(c, Command::BrushedMetal { .. })));

    let mut glass_cmds = Vec::new();
    draw_float_glass(
        rect,
        FloatGlassOptions::default(),
        &pal,
        &craft,
        &mut glass_cmds,
    );
    assert!(glass_cmds
        .iter()
        .any(|c| matches!(c, Command::BrushedMetal { .. })));
    assert_chamfer_after_outline(&glass_cmds, "Aluminum draw_float_glass");

    // Pressed neutral Aluminum controls keep BrushedMetal texture without bright top chamfer
    let mut text = make_text();
    let mut pressed_cmds = Vec::new();
    let mut ctx = PaintCtx::with_palette(base_theme, &pal, &craft, &mut text, &mut pressed_cmds);
    draw_pill_button(
        &mut ctx,
        Rect::new(0.0, 0.0, 80.0, 24.0),
        Some("Active"),
        None,
        PillVariant::Neutral,
        WidgetState::NORMAL.active(true).pressed(true),
    );
    assert!(pressed_cmds.iter().any(|c| matches!(
        c,
        Command::BrushedMetal { chamfer_light, .. } if *chamfer_light == Color::TRANSPARENT
    )));
    assert_pressed_e1_inverts_and_collapses_shadow(&pressed_cmds, "Aluminum pressed neutral pill");
}

#[test]
fn tactile_e1_controls_collapse_shadow_invert_shade_and_keep_chamfer() {
    let theme = ThemeId::Day;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();

    // 1. Pill button (Primary pressed vs raised)
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_pill_button(
        &mut ctx,
        Rect::new(0.0, 0.0, 88.0, 24.0),
        Some("Keep"),
        None,
        PillVariant::Primary,
        WidgetState::NORMAL.pressed(true),
    );
    assert_pressed_e1_inverts_and_collapses_shadow(&cmds, "draw_pill_button Primary");

    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_pill_button(
        &mut ctx,
        Rect::new(0.0, 0.0, 88.0, 24.0),
        Some("Active"),
        None,
        PillVariant::Neutral,
        WidgetState::NORMAL.active(true),
    );
    assert_chamfer_after_outline(&cmds, "draw_pill_button raised");

    // 2. Segmented control (both active pressed and inactive pressed)
    let items = [SegmentItem::text("Arrange"), SegmentItem::text("Mix")];
    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_segmented_control(
        &mut ctx,
        Rect::new(0.0, 0.0, 160.0, 26.0),
        &items,
        0,
        None,
        Some(0),
        false,
    );
    assert_pressed_e1_inverts_and_collapses_shadow(&cmds, "segmented active pressed");

    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_segmented_control(
        &mut ctx,
        Rect::new(0.0, 0.0, 160.0, 26.0),
        &items,
        0,
        None,
        Some(1),
        false,
    );
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::InnerShadow { offset, .. } if (offset.y + 1.0).abs() < 0.01
    )));

    // 3. Transport Play pressed
    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_transport_button(
        &mut ctx,
        Rect::new(0.0, 0.0, 32.0, 26.0),
        TransportKind::Play,
        false,
        WidgetState::NORMAL.pressed(true),
    );
    assert_pressed_e1_inverts_and_collapses_shadow(&cmds, "transport Play pressed");

    // 4. Knob pressed vs raised
    let spec = KnobSpec::new(0.5, ClipHue::Blue.color(theme)).default_value(0.5);
    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_knob(
        &mut ctx,
        Rect::new(0.0, 0.0, 48.0, 48.0),
        &spec,
        WidgetState::NORMAL.pressed(true),
    );
    assert_pressed_e1_inverts_and_collapses_shadow(&cmds, "knob pressed");

    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_knob(
        &mut ctx,
        Rect::new(0.0, 0.0, 48.0, 48.0),
        &spec,
        WidgetState::NORMAL,
    );
    assert_chamfer_after_outline(&cmds, "knob raised");

    // 5. Vertical fader pressed (cap collapses shadow & inverts inner shade; note I1Well has no Shadow)
    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_vertical_fader(
        &mut ctx,
        Rect::new(0.0, 0.0, 56.0, 140.0),
        &FaderSpec {
            db: 0.0,
            accent: ClipHue::Blue.color(theme),
            show_ticks: true,
            readout: Some("0.0"),
        },
        WidgetState::NORMAL.pressed(true),
    );
    assert_pressed_e1_inverts_and_collapses_shadow(&cmds, "vertical fader pressed");

    // 6. Toggle switch & checkbox pressed
    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_toggle_switch(
        &mut ctx,
        Rect::new(0.0, 0.0, 34.0, 18.0),
        1.0,
        None,
        WidgetState::NORMAL.pressed(true),
    );
    assert_pressed_e1_inverts_and_collapses_shadow(&cmds, "toggle switch pressed");

    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_checkbox(
        &mut ctx,
        Rect::new(0.0, 0.0, 100.0, 18.0),
        false,
        Some("Check"),
        WidgetState::NORMAL.pressed(true),
    );
    assert_pressed_e1_inverts_and_collapses_shadow(&cmds, "checkbox pressed");
}

#[test]
fn narrow_labels_and_bounds_never_overflow_or_emit_stub_ellipsis() {
    let theme = ThemeId::Tide;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();

    // Narrow icon+label pill falls back to centered icon with zero glyph masks.
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    let ideal = pill_ideal_width(ctx.text, Some("Consolidate"), true, 24.0);
    assert!(ideal > 80.0);
    draw_pill_button(
        &mut ctx,
        Rect::new(0.0, 0.0, 34.0, 24.0),
        Some("Consolidate"),
        Some(Icon::Duplicate),
        PillVariant::Neutral,
        WidgetState::NORMAL,
    );
    assert!(
        !cmds.iter().any(|c| matches!(c, Command::Mask { .. })),
        "34px pill with icon+label must fall back to icon-only without ellipsis masks"
    );

    // Narrow EQ curve sweeps 80..=160px: never overflows or overlaps adjacent frequency labels.
    for w in [
        80.0_f32, 95.0, 96.0, 100.0, 104.0, 105.0, 108.0, 120.0, 160.0,
    ] {
        cmds.clear();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        let eq_rect = Rect::new(10.0, 10.0, w, 80.0);
        draw_eq_curve(
            &mut ctx,
            eq_rect,
            &EqCurveSpec::new(FilterMode::LowPass24, 0.5, 0.3, ClipHue::Teal.color(theme)),
            false,
            false,
        );
        let mut prev_right = f32::NEG_INFINITY;
        let mut glyph_count = 0usize;
        for cmd in &cmds {
            if let Command::Mask { x, mask, .. } = cmd {
                let left = *x as f32;
                let right = left + mask.width() as f32;
                assert!(
                    left >= eq_rect.x - 0.5 && right <= eq_rect.right() + 0.5,
                    "w={w}: EQ glyph [{left}, {right}] outside [{}, {}]",
                    eq_rect.x,
                    eq_rect.right()
                );
                assert!(
                    left >= prev_right - 0.5,
                    "w={w}: EQ label glyph left {left} overlaps prior glyph right {prev_right}"
                );
                prev_right = right;
                glyph_count += 1;
            }
        }
        if w >= 160.0 {
            assert_eq!(
                glyph_count, 8,
                "160px EQ curve should render 100 + 1k + 10k"
            );
        }
    }

    // Select chip suppresses stub ellipsis when narrower than 28px.
    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    draw_select_chip(
        &mut ctx,
        Rect::new(0.0, 0.0, 24.0, 22.0),
        "1/16",
        WidgetState::NORMAL,
    );
    assert!(
        !cmds.iter().any(|c| matches!(c, Command::Mask { .. })),
        "24px select chip must suppress stub ellipsis masks"
    );

    // Narrow color picker popover (10..=260px): swatches stay inside rect and zero OOB glyph masks.
    for w in (10..=60).chain([90, 120, 232, 260]) {
        let w = w as f32;
        cmds.clear();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        let r = Rect::new(10.0, 10.0, w, 180.0);
        let hit =
            draw_color_picker_popover(&mut ctx, r, ClipHue::Ochre.color(theme), true, None, false);
        for (sr, _) in hit.swatches {
            if !sr.is_empty() {
                assert!(
                    sr.x >= r.x && sr.right() <= r.right() + 0.01,
                    "w={w}: swatch {sr:?} overflows {r:?}"
                );
            }
        }
        for cmd in &cmds {
            if let Command::Mask { x, mask, .. } = cmd {
                let left = *x as f32;
                let right = left + mask.width() as f32;
                assert!(
                    left >= r.x - 0.5 && right <= r.right() + 0.5,
                    "ColorPicker w={w}: glyph [{left}, {right}] outside [{}, {}]",
                    r.x,
                    r.right()
                );
            }
        }
    }

    // Narrow checkbox (10..=60px): zero OOB glyph masks, and suppresses stub ellipsis when tr < 10px.
    for w in 10..=60 {
        let w = w as f32;
        cmds.clear();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        let r = Rect::new(10.0, 10.0, w, 18.0);
        draw_checkbox(
            &mut ctx,
            r,
            false,
            Some("Apply to track"),
            WidgetState::NORMAL,
        );
        for cmd in &cmds {
            if let Command::Mask { x, mask, .. } = cmd {
                let left = *x as f32;
                let right = left + mask.width() as f32;
                assert!(
                    left >= r.x - 0.5 && right <= r.right() + 0.5,
                    "Checkbox w={w}: glyph [{left}, {right}] outside [{}, {}]",
                    r.x,
                    r.right()
                );
            }
        }
        // box_s=15, gap=6 => label width < 10 when w < 31.
        if w < 31.0 {
            assert!(
                !cmds.iter().any(|c| matches!(c, Command::Mask { .. })),
                "Checkbox w={w} (< 31px) must suppress stub ellipsis masks"
            );
        }
    }

    // LUFS meter keeps >= 2px right margin for target label.
    cmds.clear();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    let lufs_rect = Rect::new(0.0, 0.0, 64.0, 140.0);
    draw_lufs_meter(
        &mut ctx,
        lufs_rect,
        &LufsMeterSpec {
            integrated_lufs: -14.0,
            target_lufs: -14.0,
            target_label: "-14",
        },
    );
    for cmd in &cmds {
        if let Command::Mask { x, mask, .. } = cmd {
            let right = (*x as f32) + mask.width() as f32;
            assert!(
                right <= lufs_rect.right() - 1.5,
                "LUFS label glyph right {right} encroaches on right edge {}",
                lufs_rect.right()
            );
        }
    }
}

fn assert_all_alphas_le(cmds: &[Command], max_alpha: f32, context: &str) {
    let eps = 1e-4;
    let check = |a: f32, kind: &str| {
        assert!(
            a <= max_alpha + eps,
            "{context}: {kind} alpha {a} exceeds {max_alpha}"
        );
    };
    for cmd in cmds {
        match cmd {
            Command::Rect { color, .. } => check(color.a, "Rect"),
            Command::Outline { color, .. } => check(color.a, "Outline"),
            Command::Gradient { top, bottom, .. } => {
                check(top.a, "Gradient.top");
                check(bottom.a, "Gradient.bottom");
            }
            Command::Line { color, .. } => check(color.a, "Line"),
            Command::Circle { color, .. } => check(color.a, "Circle"),
            Command::Arc { color, .. } => check(color.a, "Arc"),
            Command::Ribbon { color, .. } => check(color.a, "Ribbon"),
            Command::Polygon { color, .. } => check(color.a, "Polygon"),
            Command::Mask { color, .. } => check(color.a, "Mask"),
            Command::Tile { color, .. } => check(color.a, "Tile"),
            Command::Shadow { color, .. } => check(color.a, "Shadow"),
            Command::InnerShadow { color, .. } => check(color.a, "InnerShadow"),
            Command::RoundedRect {
                fill, border_color, ..
            } => {
                check(fill.a, "RoundedRect.fill");
                check(border_color.a, "RoundedRect.border_color");
            }
            Command::LinearGradient { stops, .. } => {
                for (_, c) in stops.iter() {
                    check(c.a, "LinearGradient.stop");
                }
            }
            Command::Path { fill, stroke, .. } => {
                if let Some(c) = fill {
                    check(c.a, "Path.fill");
                }
                if let Some(s) = stroke {
                    check(s.color.a, "Path.stroke");
                }
            }
            Command::BrushedMetal {
                base,
                tint,
                chamfer_light,
                chamfer_shade,
                ..
            } => {
                check(base.a, "BrushedMetal.base");
                check(tint.a, "BrushedMetal.tint");
                check(chamfer_light.a, "BrushedMetal.chamfer_light");
                check(chamfer_shade.a, "BrushedMetal.chamfer_shade");
            }
            Command::CeramicCap {
                base,
                highlight,
                rim_light,
                rim_shade,
                ..
            } => {
                check(base.a, "CeramicCap.base");
                check(highlight.a, "CeramicCap.highlight");
                check(rim_light.a, "CeramicCap.rim_light");
                check(rim_shade.a, "CeramicCap.rim_shade");
            }
            Command::BackdropShader {
                primary, secondary, ..
            } => {
                check(primary.a, "BackdropShader.primary");
                check(secondary.a, "BackdropShader.secondary");
            }
            Command::ClipSandHeader {
                base_sand,
                track_color,
                ..
            } => {
                check(base_sand.a, "ClipSandHeader.base_sand");
                check(track_color.a, "ClipSandHeader.track_color");
            }
            Command::ClipSeaGlassBody {
                track_color,
                glass_tint,
                body_opacity,
                ..
            } => {
                check(track_color.a, "ClipSeaGlassBody.track_color");
                check(glass_tint.a, "ClipSeaGlassBody.glass_tint");
                check(*body_opacity, "ClipSeaGlassBody.body_opacity");
            }
            Command::ImageStyled { tint, .. } => check(tint.a, "ImageStyled.tint"),
            Command::PushLayer { opacity, .. } => check(*opacity, "PushLayer.opacity"),
            Command::PushClip(_)
            | Command::PopClip
            | Command::Image { .. }
            | Command::PushRoundedClip { .. }
            | Command::PopLayer => {}
        }
    }
}

#[test]
fn disabled_controls_ignore_hover_press_and_dim_uniformly() {
    let mut text = make_text();
    let disabled = WidgetState::NORMAL.disabled(true);
    let disabled_pressed = WidgetState::NORMAL
        .disabled(true)
        .pressed(true)
        .hovered(true);

    for theme in ThemeId::ALL {
        let craft = ThemeCraft::for_theme(theme);

        for variant in [
            PillVariant::Primary,
            PillVariant::Neutral,
            PillVariant::Ghost,
            PillVariant::Tinted(ClipHue::Blue.color(theme)),
        ] {
            let mut a = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut a);
            draw_pill_button(
                &mut ctx,
                Rect::new(0.0, 0.0, 88.0, 24.0),
                Some("Save"),
                None,
                variant,
                disabled,
            );
            let mut b = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut b);
            draw_pill_button(
                &mut ctx,
                Rect::new(0.0, 0.0, 88.0, 24.0),
                Some("Save"),
                None,
                variant,
                disabled_pressed,
            );
            assert_eq!(
                a, b,
                "{theme:?} disabled {variant:?} pill leaked hover/press"
            );
            assert_all_alphas_le(&a, 0.45, &format!("{theme:?} disabled pill {variant:?}"));
        }

        for kind in [
            TransportKind::Play,
            TransportKind::Stop,
            TransportKind::Record,
            TransportKind::Loop,
        ] {
            let mut a = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut a);
            draw_transport_button(
                &mut ctx,
                Rect::new(0.0, 0.0, 28.0, 24.0),
                kind,
                false,
                disabled,
            );
            let mut b = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut b);
            draw_transport_button(
                &mut ctx,
                Rect::new(0.0, 0.0, 28.0, 24.0),
                kind,
                false,
                disabled_pressed,
            );
            assert_eq!(
                a, b,
                "{theme:?} disabled transport {kind:?} leaked hover/press"
            );
            assert_all_alphas_le(&a, 0.45, &format!("{theme:?} disabled transport {kind:?}"));
        }

        for checked in [false, true] {
            let mut a = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut a);
            draw_checkbox(
                &mut ctx,
                Rect::new(0.0, 0.0, 120.0, 18.0),
                checked,
                Some("Enable"),
                disabled,
            );
            let mut b = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut b);
            draw_checkbox(
                &mut ctx,
                Rect::new(0.0, 0.0, 120.0, 18.0),
                checked,
                Some("Enable"),
                disabled_pressed,
            );
            assert_eq!(
                a, b,
                "{theme:?} disabled checkbox (checked={checked}) leaked hover/press"
            );
            assert_all_alphas_le(
                &a,
                0.45,
                &format!("{theme:?} disabled checkbox checked={checked}"),
            );
        }

        for anim_t in [0.0_f32, 1.0] {
            let mut a = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut a);
            draw_toggle_switch(
                &mut ctx,
                Rect::new(0.0, 0.0, 32.0, 18.0),
                anim_t,
                Some(ClipHue::Teal.color(theme)),
                disabled,
            );
            let mut b = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut b);
            draw_toggle_switch(
                &mut ctx,
                Rect::new(0.0, 0.0, 32.0, 18.0),
                anim_t,
                Some(ClipHue::Teal.color(theme)),
                disabled_pressed,
            );
            assert_eq!(
                a, b,
                "{theme:?} disabled toggle_switch (anim_t={anim_t}) leaked hover/press"
            );
            assert_all_alphas_le(
                &a,
                0.45,
                &format!("{theme:?} disabled toggle_switch anim_t={anim_t}"),
            );
        }

        for style in [KnobStyle::Standard, KnobStyle::Mini] {
            let spec = KnobSpec::new(0.65, ClipHue::Ochre.color(theme))
                .bipolar(true)
                .mod_range(Some(-0.25))
                .label("Cutoff")
                .readout("2.4 kHz")
                .style(style);
            let mut a = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut a);
            draw_knob(&mut ctx, Rect::new(0.0, 0.0, 64.0, 68.0), &spec, disabled);
            let mut b = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut b);
            draw_knob(
                &mut ctx,
                Rect::new(0.0, 0.0, 64.0, 68.0),
                &spec,
                disabled_pressed,
            );
            assert_eq!(
                a, b,
                "{theme:?} disabled knob ({style:?}) leaked hover/press"
            );
            assert_all_alphas_le(&a, 0.45, &format!("{theme:?} disabled knob {style:?}"));
        }

        {
            let mut a = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut a);
            draw_horizontal_slider(
                &mut ctx,
                Rect::new(0.0, 0.0, 120.0, 16.0),
                0.65,
                ClipHue::Green.color(theme),
                disabled,
            );
            let mut b = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut b);
            draw_horizontal_slider(
                &mut ctx,
                Rect::new(0.0, 0.0, 120.0, 16.0),
                0.65,
                ClipHue::Green.color(theme),
                disabled_pressed,
            );
            assert_eq!(
                a, b,
                "{theme:?} disabled horizontal_slider leaked hover/press"
            );
            assert_all_alphas_le(&a, 0.45, &format!("{theme:?} disabled horizontal_slider"));
        }

        for active in [false, true] {
            let mut a = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut a);
            draw_select_chip(
                &mut ctx,
                Rect::new(0.0, 0.0, 96.0, 24.0),
                "1/16",
                disabled.active(active),
            );
            let mut b = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut b);
            draw_select_chip(
                &mut ctx,
                Rect::new(0.0, 0.0, 96.0, 24.0),
                "1/16",
                disabled_pressed.active(active),
            );
            assert_eq!(
                a, b,
                "{theme:?} disabled select_chip (active={active}) leaked hover/press"
            );
            assert_all_alphas_le(
                &a,
                0.45,
                &format!("{theme:?} disabled select_chip active={active}"),
            );
        }

        for show_ticks in [false, true] {
            let mut fader_a = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut fader_a);
            let spec = FaderSpec {
                db: 0.0,
                accent: ClipHue::Blue.color(theme),
                show_ticks,
                readout: Some("0.0"),
            };
            draw_vertical_fader(&mut ctx, Rect::new(0.0, 0.0, 56.0, 140.0), &spec, disabled);

            let mut fader_b = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut fader_b);
            draw_vertical_fader(
                &mut ctx,
                Rect::new(0.0, 0.0, 56.0, 140.0),
                &spec,
                disabled_pressed,
            );
            assert_eq!(
                fader_a, fader_b,
                "{theme:?} disabled fader (show_ticks={show_ticks}) leaked hover/press"
            );
            assert_all_alphas_le(
                &fader_a,
                0.45,
                &format!("{theme:?} disabled fader show_ticks={show_ticks}"),
            );
        }
    }
}

#[test]
fn select_chip_active_without_focus_does_not_emit_selection_blue_outline() {
    let mut text = TextEngine::bundled_only();
    for theme in ThemeId::ALL {
        let craft = ThemeCraft::for_theme(theme);
        let pal = theme.palette();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        draw_select_chip(
            &mut ctx,
            Rect::new(0.0, 0.0, 64.0, 22.0),
            "1/16",
            WidgetState::NORMAL.active(true),
        );
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                Command::Outline { color, .. } if *color == pal.select
            )),
            "active unfocused select_chip in {theme:?} must not emit pal.select outline"
        );

        let mut focused_cmds = Vec::new();
        let mut ctx_f = PaintCtx::new(theme, &craft, &mut text, &mut focused_cmds);
        draw_select_chip(
            &mut ctx_f,
            Rect::new(0.0, 0.0, 64.0, 22.0),
            "1/16",
            WidgetState::NORMAL.focused(true),
        );
        assert!(
            focused_cmds.iter().any(|c| matches!(
                c,
                Command::Outline { color, .. } if *color == pal.select
            )),
            "focused select_chip in {theme:?} should emit pal.select focus outline"
        );
    }
}

#[test]
fn glaze_is_isolated_default_and_non_default_crafts_stay_isolated() {
    use purloom_ui_core::ControlCraft;
    let mut text = make_text();
    let knob_r = Rect::new(0.0, 0.0, 56.0, 64.0);
    let fader_r = Rect::new(0.0, 0.0, 56.0, 140.0);
    let toggle_r = Rect::new(0.0, 0.0, 34.0, 18.0);
    let well_r = Rect::new(0.0, 0.0, 80.0, 28.0);

    for theme in ThemeId::ALL {
        let craft = ThemeCraft::for_theme(theme);
        assert_eq!(craft.control_craft, ControlCraft::Glaze);

        let mut knob_cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut knob_cmds);
        draw_knob(
            &mut ctx,
            knob_r,
            &KnobSpec::new(0.6, ClipHue::Teal.color(theme)),
            WidgetState::NORMAL,
        );
        assert!(
            knob_cmds
                .iter()
                .any(|c| matches!(c, Command::CeramicCap { .. })),
            "Glaze knob in {theme:?} must render with Command::CeramicCap"
        );
        assert!(
            !knob_cmds
                .iter()
                .any(|c| matches!(c, Command::BrushedMetal { .. })),
            "Glaze knob in {theme:?} must never bleed BrushedMetal"
        );
        assert!(
            !knob_cmds
                .iter()
                .any(|c| matches!(c, Command::Outline { .. })),
            "Unfocused Glaze knob in {theme:?} must have zero dark circular Outline"
        );

        let mut fader_cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut fader_cmds);
        draw_vertical_fader(
            &mut ctx,
            fader_r,
            &FaderSpec {
                db: 0.0,
                accent: ClipHue::Ochre.color(theme),
                show_ticks: true,
                readout: Some("0.0"),
            },
            WidgetState::NORMAL,
        );
        assert!(
            fader_cmds
                .iter()
                .any(|c| matches!(c, Command::CeramicCap { .. })),
            "Glaze fader in {theme:?} must sculpt cap via Command::CeramicCap"
        );
        assert!(
            !fader_cmds
                .iter()
                .any(|c| matches!(c, Command::Outline { .. })),
            "Unfocused Glaze fader in {theme:?} must have borderless slot and cap"
        );

        let mut toggle_cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut toggle_cmds);
        draw_toggle_switch(&mut ctx, toggle_r, 1.0, None, WidgetState::NORMAL);
        assert!(
            toggle_cmds
                .iter()
                .any(|c| matches!(c, Command::CeramicCap { .. })),
            "Glaze toggle in {theme:?} must use Command::CeramicCap thumb"
        );
        assert!(
            !toggle_cmds
                .iter()
                .any(|c| matches!(c, Command::Outline { .. })),
            "Unfocused Glaze toggle in {theme:?} must use borderless I1Well track"
        );

        let mut well_cmds = Vec::new();
        draw_well_crafted(well_r, 6.0, None, theme.palette(), &craft, &mut well_cmds);
        assert!(
            !well_cmds
                .iter()
                .any(|c| matches!(c, Command::Outline { .. })),
            "Glaze well in {theme:?} must have zero Outline"
        );
    }

    // Non-default crafts remain strictly isolated behind ControlCraft.
    let day = ThemeId::Day;
    for craft_kind in [
        ControlCraft::Letterpress,
        ControlCraft::Frost,
        ControlCraft::Anodized,
    ] {
        let craft = ThemeCraft::for_theme(day).with_control_craft(craft_kind);
        let mut knob_cmds = Vec::new();
        let mut ctx = PaintCtx::new(day, &craft, &mut text, &mut knob_cmds);
        draw_knob(
            &mut ctx,
            knob_r,
            &KnobSpec::new(0.5, ClipHue::Blue.color(day)),
            WidgetState::NORMAL,
        );
        assert!(
            !knob_cmds
                .iter()
                .any(|c| matches!(c, Command::CeramicCap { .. })),
            "{craft_kind:?} knob must not emit Glaze CeramicCap"
        );
        match craft_kind {
            ControlCraft::Letterpress => {
                assert!(
                    !knob_cmds
                        .iter()
                        .any(|c| matches!(c, Command::Shadow { .. })),
                    "Letterpress knob must stay flush with zero outer drop shadow"
                );
            }
            ControlCraft::Frost => {
                assert!(
                    knob_cmds.iter().any(|c| matches!(
                        c,
                        Command::RoundedRect { fill, .. } if fill.a < 0.85
                    )),
                    "Frost knob must emit translucent frosted cap"
                );
            }
            ControlCraft::Anodized => {
                assert!(
                    knob_cmds
                        .iter()
                        .any(|c| matches!(c, Command::BrushedMetal { .. })),
                    "Anodized knob must emit BrushedMetal cap"
                );
            }
            ControlCraft::Glaze => unreachable!(),
        }
    }
}

#[test]
fn disabled_focused_controls_never_emit_focus_ring() {
    use purloom_ui_core::ControlCraft;
    let mut text = make_text();
    let fader_r = Rect::new(0.0, 0.0, 56.0, 140.0);
    let slider_r = Rect::new(0.0, 0.0, 120.0, 20.0);
    let toggle_r = Rect::new(0.0, 0.0, 34.0, 18.0);
    let check_r = Rect::new(0.0, 0.0, 120.0, 20.0);
    let pill_r = Rect::new(0.0, 0.0, 88.0, 28.0);
    let play_r = Rect::new(0.0, 0.0, 32.0, 28.0);
    let knob_r = Rect::new(0.0, 0.0, 56.0, 64.0);
    let scrub_r = Rect::new(0.0, 0.0, 90.0, 30.0);
    let chip_r = Rect::new(0.0, 0.0, 96.0, 24.0);
    let search_r = Rect::new(0.0, 0.0, 160.0, 26.0);

    let disabled_unfocused = WidgetState::NORMAL.disabled(true);
    let disabled_focused = WidgetState::NORMAL.disabled(true).focused(true);
    let disabled_hover_press = WidgetState::NORMAL
        .disabled(true)
        .hovered(true)
        .pressed(true)
        .focused(true);
    let enabled_focused = WidgetState::NORMAL.focused(true);

    for theme in ThemeId::ALL {
        let pal = theme.palette();
        let has_focus_outline = |cmds: &[Command]| {
            cmds.iter().any(|c| match c {
                Command::Outline { color, .. } => {
                    color.r == pal.select.r && color.g == pal.select.g && color.b == pal.select.b
                }
                Command::RoundedRect { border_color, .. } => {
                    border_color.r == pal.select.r
                        && border_color.g == pal.select.g
                        && border_color.b == pal.select.b
                }
                _ => false,
            })
        };

        for craft_kind in [
            ControlCraft::Glaze,
            ControlCraft::Letterpress,
            ControlCraft::Frost,
            ControlCraft::Anodized,
        ] {
            let craft = ThemeCraft::for_theme(theme).with_control_craft(craft_kind);

            let assert_disabled_parity =
                |name: &str, cmds_u: &[Command], cmds_f: &[Command], cmds_hp: &[Command]| {
                    assert!(
                    !has_focus_outline(cmds_f),
                    "{theme:?}/{craft_kind:?}: disabled+focused {name} must not emit pal.select ring or border"
                );
                    assert_eq!(
                    cmds_f, cmds_u,
                    "{theme:?}/{craft_kind:?}: disabled+focused {name} must match disabled+unfocused commands"
                );
                    assert_eq!(
                    cmds_hp, cmds_u,
                    "{theme:?}/{craft_kind:?}: disabled+hovered+pressed+focused {name} must match disabled+unfocused commands"
                );
                };

            let mut scrub_u = Vec::new();
            let mut scrub_f = Vec::new();
            let mut scrub_hp = Vec::new();
            let mut scrub_en = Vec::new();
            draw_scrub_field(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut scrub_u),
                scrub_r,
                "120.00 BPM",
                Some("TEMPO"),
                TextAlign::Start,
                disabled_unfocused,
            );
            draw_scrub_field(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut scrub_f),
                scrub_r,
                "120.00 BPM",
                Some("TEMPO"),
                TextAlign::Start,
                disabled_focused,
            );
            draw_scrub_field(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut scrub_hp),
                scrub_r,
                "120.00 BPM",
                Some("TEMPO"),
                TextAlign::Start,
                disabled_hover_press,
            );
            draw_scrub_field(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut scrub_en),
                scrub_r,
                "120.00 BPM",
                Some("TEMPO"),
                TextAlign::Start,
                enabled_focused,
            );
            assert_disabled_parity("draw_scrub_field", &scrub_u, &scrub_f, &scrub_hp);
            assert!(
                has_focus_outline(&scrub_en),
                "{theme:?}/{craft_kind:?}: enabled+focused scrub field must emit focus ring"
            );

            for active in [false, true] {
                let mut chip_u = Vec::new();
                let mut chip_f = Vec::new();
                let mut chip_hp = Vec::new();
                draw_select_chip(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut chip_u),
                    chip_r,
                    "1/16",
                    disabled_unfocused.active(active),
                );
                draw_select_chip(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut chip_f),
                    chip_r,
                    "1/16",
                    disabled_focused.active(active),
                );
                draw_select_chip(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut chip_hp),
                    chip_r,
                    "1/16",
                    disabled_hover_press.active(active),
                );
                assert_disabled_parity("draw_select_chip", &chip_u, &chip_f, &chip_hp);
            }

            let mut search_u = Vec::new();
            let mut search_f = Vec::new();
            let mut search_hp = Vec::new();
            let mut search_en = Vec::new();
            draw_search_field(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut search_u),
                search_r,
                "eq",
                "Search",
                disabled_unfocused,
            );
            draw_search_field(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut search_f),
                search_r,
                "eq",
                "Search",
                disabled_focused,
            );
            draw_search_field(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut search_hp),
                search_r,
                "eq",
                "Search",
                disabled_hover_press,
            );
            draw_search_field(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut search_en),
                search_r,
                "eq",
                "Search",
                enabled_focused,
            );
            assert_disabled_parity("draw_search_field", &search_u, &search_f, &search_hp);
            assert!(
                has_focus_outline(&search_en),
                "{theme:?}/{craft_kind:?}: enabled+focused search field must emit focus ring"
            );

            let fader_spec = FaderSpec {
                db: 0.0,
                accent: ClipHue::Ochre.color(theme),
                show_ticks: false,
                readout: None,
            };
            let mut fader_u = Vec::new();
            let mut fader_f = Vec::new();
            let mut fader_hp = Vec::new();
            let mut fader_en = Vec::new();
            draw_vertical_fader(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut fader_u),
                fader_r,
                &fader_spec,
                disabled_unfocused,
            );
            draw_vertical_fader(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut fader_f),
                fader_r,
                &fader_spec,
                disabled_focused,
            );
            draw_vertical_fader(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut fader_hp),
                fader_r,
                &fader_spec,
                disabled_hover_press,
            );
            draw_vertical_fader(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut fader_en),
                fader_r,
                &fader_spec,
                enabled_focused,
            );
            assert_disabled_parity("draw_vertical_fader", &fader_u, &fader_f, &fader_hp);
            assert!(
                has_focus_outline(&fader_en),
                "{theme:?}/{craft_kind:?}: enabled+focused vertical fader must emit focus ring"
            );

            let mut slider_u = Vec::new();
            let mut slider_f = Vec::new();
            let mut slider_hp = Vec::new();
            draw_horizontal_slider(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut slider_u),
                slider_r,
                0.5,
                pal.primary,
                disabled_unfocused,
            );
            draw_horizontal_slider(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut slider_f),
                slider_r,
                0.5,
                pal.primary,
                disabled_focused,
            );
            draw_horizontal_slider(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut slider_hp),
                slider_r,
                0.5,
                pal.primary,
                disabled_hover_press,
            );
            assert_disabled_parity("draw_horizontal_slider", &slider_u, &slider_f, &slider_hp);

            let mut toggle_u = Vec::new();
            let mut toggle_f = Vec::new();
            let mut toggle_hp = Vec::new();
            let mut toggle_en = Vec::new();
            draw_toggle_switch(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut toggle_u),
                toggle_r,
                1.0,
                None,
                disabled_unfocused,
            );
            draw_toggle_switch(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut toggle_f),
                toggle_r,
                1.0,
                None,
                disabled_focused,
            );
            draw_toggle_switch(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut toggle_hp),
                toggle_r,
                1.0,
                None,
                disabled_hover_press,
            );
            draw_toggle_switch(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut toggle_en),
                toggle_r,
                1.0,
                None,
                enabled_focused,
            );
            assert_disabled_parity("draw_toggle_switch", &toggle_u, &toggle_f, &toggle_hp);
            assert!(
                has_focus_outline(&toggle_en),
                "{theme:?}/{craft_kind:?}: enabled+focused toggle switch must emit focus ring"
            );

            for checked in [false, true] {
                let mut check_u = Vec::new();
                let mut check_f = Vec::new();
                let mut check_hp = Vec::new();
                draw_checkbox(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut check_u),
                    check_r,
                    checked,
                    Some("Snap"),
                    disabled_unfocused,
                );
                draw_checkbox(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut check_f),
                    check_r,
                    checked,
                    Some("Snap"),
                    disabled_focused,
                );
                draw_checkbox(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut check_hp),
                    check_r,
                    checked,
                    Some("Snap"),
                    disabled_hover_press,
                );
                assert_disabled_parity("draw_checkbox", &check_u, &check_f, &check_hp);
            }

            for variant in [
                PillVariant::Primary,
                PillVariant::Neutral,
                PillVariant::Ghost,
                PillVariant::Tinted(ClipHue::Blue.color(theme)),
            ] {
                let mut pill_u = Vec::new();
                let mut pill_f = Vec::new();
                let mut pill_hp = Vec::new();
                draw_pill_button(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut pill_u),
                    pill_r,
                    Some("Export"),
                    None,
                    variant,
                    disabled_unfocused,
                );
                draw_pill_button(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut pill_f),
                    pill_r,
                    Some("Export"),
                    None,
                    variant,
                    disabled_focused,
                );
                draw_pill_button(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut pill_hp),
                    pill_r,
                    Some("Export"),
                    None,
                    variant,
                    disabled_hover_press,
                );
                assert_disabled_parity("draw_pill_button", &pill_u, &pill_f, &pill_hp);
            }

            for kind in [
                TransportKind::Play,
                TransportKind::Stop,
                TransportKind::Record,
                TransportKind::Loop,
            ] {
                let mut tr_u = Vec::new();
                let mut tr_f = Vec::new();
                let mut tr_hp = Vec::new();
                draw_transport_button(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut tr_u),
                    play_r,
                    kind,
                    false,
                    disabled_unfocused,
                );
                draw_transport_button(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut tr_f),
                    play_r,
                    kind,
                    false,
                    disabled_focused,
                );
                draw_transport_button(
                    &mut PaintCtx::new(theme, &craft, &mut text, &mut tr_hp),
                    play_r,
                    kind,
                    false,
                    disabled_hover_press,
                );
                assert_disabled_parity("draw_transport_button", &tr_u, &tr_f, &tr_hp);
            }

            let knob_spec = KnobSpec::new(0.5, pal.select);
            let mut knob_u = Vec::new();
            let mut knob_f = Vec::new();
            let mut knob_hp = Vec::new();
            draw_knob(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut knob_u),
                knob_r,
                &knob_spec,
                disabled_unfocused,
            );
            draw_knob(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut knob_f),
                knob_r,
                &knob_spec,
                disabled_focused,
            );
            draw_knob(
                &mut PaintCtx::new(theme, &craft, &mut text, &mut knob_hp),
                knob_r,
                &knob_spec,
                disabled_hover_press,
            );
            assert_disabled_parity("draw_knob", &knob_u, &knob_f, &knob_hp);
        }
    }
}

fn wcag_contrast_rgba(a: [u8; 4], b: [u8; 4]) -> f32 {
    let l = |c: [u8; 4]| {
        let lin = |u: u8| {
            let s = f32::from(u) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    };
    let la = l(a);
    let lb = l(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn glaze_dark_and_saturated_buttons_preserve_rendered_contrast_on_gpu_and_cpu() {
    use purloom_gfx::{rasterize, FrameScene, GpuContext, GpuRenderer, Scene, WgpuPowerPreference};
    use std::sync::Arc;

    let gpu_ctx = GpuContext::new(WgpuPowerPreference::HighPerformance)
        .or_else(|_| GpuContext::new(WgpuPowerPreference::LowPower))
        .ok()
        .map(Arc::new);
    let mut renderer = gpu_ctx.map(GpuRenderer::new);
    let mut text = make_text();

    let render_both = |renderer: &mut Option<GpuRenderer>, pal: &Palette, cmds: Vec<Command>| {
        let mut scene = Scene::with_scale(140, 64, 1.0, pal.sheet);
        for cmd in cmds {
            scene.push(cmd);
        }
        let cpu = rasterize(&scene).expect("cpu button render");
        let gpu = renderer.as_mut().map(|r| {
            r.render_headless(&FrameScene::new(scene), 1, Color::rgb(0xFF, 0xFF, 0xFF))
                .expect("gpu button render")
                .0
        });
        (cpu, gpu)
    };

    for theme in ThemeId::ALL {
        let pal = theme.palette();
        let craft = ThemeCraft::for_theme(theme);

        // Verify emit_e1_box in Glaze raised mode emits no redundant trailing InnerShadow.
        let mut box_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut box_cmds);
            emit_e1_box(
                &mut ctx,
                Rect::new(16.0, 16.0, 40.0, 28.0),
                4.0,
                pal.play,
                Color::TRANSPARENT,
                0.0,
                false,
                true,
            );
        }
        assert!(
            box_cmds
                .iter()
                .any(|c| matches!(c, Command::CeramicCap { .. })),
            "{theme:?}: raised Glaze box must emit Command::CeramicCap"
        );
        assert!(
            !box_cmds
                .iter()
                .any(|c| matches!(c, Command::InnerShadow { .. })),
            "{theme:?}: raised Glaze box must not stack redundant InnerShadow over CeramicCap"
        );

        let play_r = Rect::new(20.0, 16.0, 32.0, 28.0);
        let mut play_bg_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut play_bg_cmds);
            emit_e1_box(
                &mut ctx,
                play_r,
                4.0,
                pal.play,
                Color::TRANSPARENT,
                0.0,
                false,
                true,
            );
        }
        let mut play_fg_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut play_fg_cmds);
            draw_transport_button(
                &mut ctx,
                play_r,
                TransportKind::Play,
                false,
                WidgetState::NORMAL,
            );
        }

        let primary_r = Rect::new(20.0, 16.0, 92.0, 28.0);
        let mut primary_bg_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut primary_bg_cmds);
            emit_e1_box(
                &mut ctx,
                primary_r,
                4.0,
                pal.primary,
                Color::TRANSPARENT,
                0.0,
                false,
                true,
            );
        }
        let mut primary_fg_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut primary_fg_cmds);
            draw_pill_button(
                &mut ctx,
                primary_r,
                Some("Export"),
                None,
                PillVariant::Primary,
                WidgetState::NORMAL,
            );
        }

        let mut primary_hov_bg_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut primary_hov_bg_cmds);
            emit_e1_box(
                &mut ctx,
                primary_r,
                4.0,
                pal.primary.mix(pal.raised, 0.08),
                Color::TRANSPARENT,
                0.0,
                false,
                true,
            );
        }
        let mut primary_hov_fg_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut primary_hov_fg_cmds);
            draw_pill_button(
                &mut ctx,
                primary_r,
                Some("Export"),
                None,
                PillVariant::Primary,
                WidgetState::NORMAL.hovered(true),
            );
        }

        let msr_r = Rect::new(20.0, 20.0, 62.0, 18.0);
        let mut msr_fg_cmds = Vec::new();
        let msr_rects = {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut msr_fg_cmds);
            draw_track_msr(
                &mut ctx,
                msr_r,
                TrackMsrState {
                    mute: true,
                    solo: true,
                    ..Default::default()
                },
            )
        };
        let mut mute_bg_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut mute_bg_cmds);
            emit_e1_box(
                &mut ctx,
                msr_rects.mute,
                3.0,
                pal.ink,
                pal.ink,
                1.0,
                false,
                true,
            );
        }
        let mut solo_bg_cmds = Vec::new();
        {
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut solo_bg_cmds);
            emit_e1_box(
                &mut ctx,
                msr_rects.solo,
                3.0,
                pal.playhead,
                pal.playhead,
                1.0,
                false,
                true,
            );
        }

        let checks = [
            ("Play", play_bg_cmds, play_fg_cmds, play_r, pal.play_on),
            (
                "Primary",
                primary_bg_cmds,
                primary_fg_cmds,
                primary_r,
                pal.on_primary,
            ),
            (
                "PrimaryHovered",
                primary_hov_bg_cmds,
                primary_hov_fg_cmds,
                primary_r,
                pal.on_primary,
            ),
            (
                "ActiveMute",
                mute_bg_cmds,
                msr_fg_cmds.clone(),
                msr_rects.mute,
                pal.raised,
            ),
            (
                "ActiveSolo",
                solo_bg_cmds,
                msr_fg_cmds,
                msr_rects.solo,
                pal.on_primary,
            ),
        ];

        for (label, bg_cmds, fg_cmds, rect, fg_tok) in checks {
            let fg_px = [
                (fg_tok.r * 255.0).round() as u8,
                (fg_tok.g * 255.0).round() as u8,
                (fg_tok.b * 255.0).round() as u8,
                255,
            ];
            let (bg_cpu, bg_gpu) = render_both(&mut renderer, pal, bg_cmds);
            let (fg_cpu, fg_gpu) = render_both(&mut renderer, pal, fg_cmds);

            let cx = rect.center().x.round() as u32;
            let cy = rect.center().y.round() as u32;
            let tlx = (rect.x + rect.width * 0.36).round() as u32;
            let tly = (rect.y + rect.height * 0.28).round() as u32;

            let check_img = |backend: &str,
                             bg_img: &purloom_gfx::Image,
                             fg_img: &purloom_gfx::Image| {
                let bg_center = bg_img.pixel(cx, cy).expect("bg center");
                let bg_peak = bg_img.pixel(tlx, tly).expect("bg dome peak");
                let c_center = wcag_contrast_rgba(bg_center, fg_px);
                let c_peak = wcag_contrast_rgba(bg_peak, fg_px);
                assert!(
                    c_center >= 4.5,
                    "{theme:?} {backend} {label}: center contrast {c_center:.2}:1 < 4.5:1 (bg={bg_center:?}, fg={fg_px:?})"
                );
                assert!(
                    c_peak >= 4.5,
                    "{theme:?} {backend} {label}: dome peak contrast {c_peak:.2}:1 < 4.5:1 (bg={bg_peak:?}, fg={fg_px:?})"
                );

                // Also verify the actual rendered foreground glyph/icon pixels inside the button center region.
                let mut best_fg_contrast = 0.0_f32;
                let x0 = (rect.x + 2.0).floor() as u32;
                let y0 = (rect.y + 2.0).floor() as u32;
                let x1 = (rect.right() - 2.0).ceil() as u32;
                let y1 = (rect.bottom() - 2.0).ceil() as u32;
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        if let Some(p) = fg_img.pixel(x, y) {
                            best_fg_contrast =
                                best_fg_contrast.max(wcag_contrast_rgba(bg_center, p));
                        }
                    }
                }
                assert!(
                    best_fg_contrast >= 4.5,
                    "{theme:?} {backend} {label}: rendered fg-to-bg contrast {best_fg_contrast:.2}:1 < 4.5:1"
                );
            };

            check_img("cpu", &bg_cpu, &fg_cpu);
            if let (Some(bg_g), Some(fg_g)) = (&bg_gpu, &fg_gpu) {
                check_img("gpu", bg_g, fg_g);
            }
        }
    }
}

#[test]
fn tide_sand_header_contrast_passes_aa_across_all_16_hues_and_renders_seaglass() {
    use purloom_ui_core::{ClipBodyMaterial, ClipHeaderMaterial, ClipMaterialSpec};

    let theme = ThemeId::Tide;
    let pal = theme.palette();
    let craft = ThemeCraft::for_theme(theme);
    assert_eq!(
        craft.clip_material.header_style,
        ClipHeaderMaterial::SandGrain
    );
    assert_eq!(craft.clip_material.body_style, ClipBodyMaterial::SeaGlass);

    let sand_base = craft
        .clip_material
        .sand_tint
        .unwrap_or(Color::rgb(0xE6, 0xD4, 0xAE));
    for hue in ClipHue::ALL {
        let track_col = hue.color(theme);
        let blended = sand_base.mix(track_col, 0.28);
        let fg =
            crate::best_header_text_color(blended, pal.canvas, craft.clip_material.header_opacity);
        let a = craft.clip_material.header_opacity;
        let composited = pal.canvas.mix(blended, a);
        let fg_px = [
            (fg.r * 255.0).round() as u8,
            (fg.g * 255.0).round() as u8,
            (fg.b * 255.0).round() as u8,
            255,
        ];
        let bg_px = [
            (composited.r * 255.0).round() as u8,
            (composited.g * 255.0).round() as u8,
            (composited.b * 255.0).round() as u8,
            255,
        ];
        let cr = wcag_contrast_rgba(bg_px, fg_px);
        assert!(
            cr >= 4.5,
            "Tide sand header contrast for {hue:?} failed AA: {cr:.2}:1 < 4.5:1"
        );
    }

    let mut text = make_text();
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
    let peaks = [(-0.2, 0.3), (-0.8, 0.9), (-0.4, 0.5), (-0.1, 0.2)];
    let spec = ClipSpec::new(
        "Tide Wave",
        ClipHue::Teal.color(theme),
        ClipContent::AudioWaveform(&peaks),
    );
    draw_clip(&mut ctx, Rect::new(0.0, 0.0, 180.0, 56.0), &spec);
    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::ClipSandHeader { .. })));
    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::ClipSeaGlassBody { .. })));

    // Verify Letterpress & Frost clip materials emit their distinct styles
    let mut lp_craft = ThemeCraft::for_theme(ThemeId::Day);
    lp_craft.clip_material = ClipMaterialSpec::LETTERPRESS;
    let mut lp_cmds = Vec::new();
    let mut lp_ctx = PaintCtx::new(ThemeId::Day, &lp_craft, &mut text, &mut lp_cmds);
    draw_clip(&mut lp_ctx, Rect::new(0.0, 0.0, 180.0, 56.0), &spec);
    assert!(!lp_cmds
        .iter()
        .any(|c| matches!(c, Command::ClipSandHeader { .. })));
    assert!(lp_cmds.iter().any(|c| matches!(c, Command::Line { .. })));

    let mut fr_craft = ThemeCraft::for_theme(ThemeId::Day);
    fr_craft.clip_material = ClipMaterialSpec::FROST;
    let mut fr_cmds = Vec::new();
    let mut fr_ctx = PaintCtx::new(ThemeId::Day, &fr_craft, &mut text, &mut fr_cmds);
    draw_clip(&mut fr_ctx, Rect::new(0.0, 0.0, 180.0, 56.0), &spec);
    assert!(fr_cmds
        .iter()
        .any(|c| matches!(c, Command::ClipSeaGlassBody { .. })));
}

#[test]
fn mixer_scale_maintains_legible_label_separation_with_unity_at_all_heights() {
    let theme = ThemeId::Day;
    let craft = ThemeCraft::for_theme(theme);
    let mut text = make_text();
    for h in [24.0, 40.0, 55.0, 72.0, 90.0, 120.0, 180.0, 256.0] {
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        let spec = FaderSpec {
            db: 0.0,
            accent: theme.palette().play,
            show_ticks: true,
            readout: None,
        };
        let geometry = draw_vertical_fader(
            &mut ctx,
            Rect::new(0.0, 12.0, 68.0, h),
            &spec,
            WidgetState::default(),
        );
        let mut labels = Vec::new();
        let mut y = None;
        for cmd in &cmds {
            match cmd {
                Command::Line { from, to, .. }
                    if to.x <= geometry.slot.x && (to.x - from.x).abs() > 3.0 =>
                {
                    y = Some(from.y)
                }
                Command::Mask { x, .. } if (*x as f32) < geometry.slot.x => {
                    if let Some(c) = y.take() {
                        labels.push(c);
                    }
                }
                _ => {}
            }
        }
        labels.sort_by(f32::total_cmp);
        assert!(
            labels
                .iter()
                .any(|y| (*y - geometry.cap.center().y).abs() < 0.1),
            "h={h} unity missing {labels:?}"
        );
        assert!(
            labels.windows(2).all(|pair| pair[1] - pair[0] >= 11.99),
            "h={h} labels={labels:?}"
        );
        if h >= 120.0 {
            assert_eq!(labels.len(), 5);
        }
    }
}
