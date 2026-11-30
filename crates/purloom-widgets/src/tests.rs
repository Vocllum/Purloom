use purloom_gfx::{Backdrop, Command, Point, Rect};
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
        assert!(matches!(
            cmds.first(),
            Some(Command::BackdropShader { variant, .. }) if *variant == theme.backdrop_variant()
        ));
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
    assert!(!cmds.is_empty());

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
