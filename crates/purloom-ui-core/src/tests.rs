//! Cross-module tests: tokens, elevation, materials, same-frame hit testing, focus, serde.

use purloom_gfx::{Color, Command, Point, Rect};

use super::*;
use crate::tokens::{DAY, NIGHT};

fn down(x: f32, y: f32, time: f64) -> InputEvent {
    InputEvent::PointerDown {
        pos: Point::new(x, y),
        button: PointerButton::Primary,
        mods: Modifiers::default(),
        time,
    }
}

fn up(x: f32, y: f32, time: f64) -> InputEvent {
    InputEvent::PointerUp {
        pos: Point::new(x, y),
        button: PointerButton::Primary,
        time,
    }
}

#[test]
fn palettes_match_figma_and_roles_hold() {
    assert_eq!(ThemeId::Day.palette().sheet, Color::rgb(0xF5, 0xF5, 0xF3));
    assert_eq!(ThemeId::Day.palette().primary, Color::rgb(0xA4, 0x4D, 0x37));
    assert_eq!(ThemeId::Night.palette().sheet, Color::rgb(0x14, 0x18, 0x21));
    assert_eq!(
        ThemeId::Night.palette().select,
        Color::rgb(0x7C, 0xB3, 0xD9)
    );
    assert_eq!(
        ThemeId::Meadow.palette().primary,
        Color::rgb(0x9A, 0x4A, 0x35)
    );
    assert_eq!(ThemeId::Tide.palette().play, Color::rgb(0x1B, 0x58, 0x62));
    assert_eq!(
        ThemeId::Night.palette().shade,
        Color::rgba(0x03, 0x06, 0x0C, 0x8C)
    );
    assert_eq!(ThemeId::ALL.len(), 4);
    assert!("aluminum".parse::<ThemeId>().is_err());
    for t in ThemeId::ALL {
        let p = t.palette();
        assert_eq!(p.role(ColorRole::Selection), p.select);
        assert_eq!(
            p.role(ColorRole::ActiveToggle),
            p.ink,
            "toggles are ink, never blue"
        );
        assert_ne!(p.role(ColorRole::ActiveToggle), p.select);
        let json = p.to_json_pretty().expect("serialize palette");
        let back = Palette::from_json_str(&json).expect("deserialize palette");
        assert_eq!(back, *p);
    }
    let lerped0 = Palette::lerp(&DAY, &NIGHT, 0.0);
    let lerped1 = Palette::lerp(&DAY, &NIGHT, 1.0);
    let lerped_mid = Palette::lerp(&DAY, &NIGHT, 0.5);
    assert_eq!(lerped0, DAY);
    assert_eq!(lerped1, NIGHT);
    assert_eq!(lerped_mid.desk, DAY.desk.mix(NIGHT.desk, 0.5));
    let mut clay = ClayBudget::new();
    assert!(clay.claim(7));
    assert!(!clay.claim(7), "second Clay action in one area is refused");
}

#[test]
fn clip_tint_uses_d31_opacities_and_adapts_for_night() {
    assert_eq!(ClipHue::ALL.len(), 16);
    for hue in ClipHue::ALL {
        assert!(!hue.label_zh().is_empty());
        assert!(!hue.label_en().is_empty());
    }
    let tint = clip_tint(ClipHue::Ochre.color(ThemeId::Day));
    assert_eq!(
        [
            tint.body.a,
            tint.border.a,
            tint.header.a,
            tint.waveform.a,
            tint.notes.a
        ],
        [0.18, 0.55, 0.85, 0.70, 0.85]
    );
    assert_eq!(
        ClipHue::Blue.color(ThemeId::Night),
        Color::rgb(0x76, 0xB7, 0xF2)
    );
    let custom = Color::rgb(0x9E, 0x7A, 0xC6);
    assert_eq!(adapt_custom_clip_color(custom, ThemeId::Tide), custom);
    assert_eq!(adapt_custom_clip_color(custom, ThemeId::Night), custom);
}

#[test]
fn elevations_emit_figma_stacks_in_paint_order() {
    let p = ThemeId::Day.palette();
    let mut out = Vec::new();
    let r = Rect::new(10.0, 10.0, 200.0, 120.0);
    Elevation::E4Float.emit(r, radius::FLOAT, p.raised, p, &mut out);
    assert_eq!(out.len(), 5);
    assert!(matches!(out[0], Command::Shadow { spread, .. } if spread == 1.0));
    assert!(
        matches!(out[2], Command::Shadow { blur, offset, .. } if blur == 36.0 && offset.y == 16.0)
    );
    assert!(matches!(out[3], Command::RoundedRect { .. }));
    assert!(matches!(out[4], Command::InnerShadow { color, .. } if color == p.light));
    let well = Elevation::I1Well.layers(p);
    assert!(well.iter().all(|l| l.kind == ShadowKind::Inner) && well.len() == 3);
    let night = ThemeCraft::for_theme(ThemeId::Night);
    assert!(Elevation::E4Float.backdrop(&night).is_some());
    assert!(Elevation::E4Float
        .backdrop(&ThemeCraft::for_theme(ThemeId::Day))
        .is_none());
    let alu = ThemeCraft::anodized_aluminum(p.select.with_alpha(0.28));
    assert_eq!(alu.material, Material::AnodizedAluminum);
    assert!(alu.backdrop_variant.is_none());
    assert!(matches!(
        alu.surface_commands(r, 6.0, p.raised)[0],
        Command::BrushedMetal { .. }
    ));
    let reduced = night.with_reduce_transparency(true);
    assert_eq!((reduced.float_blur, reduced.float_opacity), (0.0, 1.0));
    assert!(Elevation::E4Float.backdrop(&reduced).is_none());
}

#[test]
fn ambient_clock_calms_while_playing_and_freezes_when_recording() {
    let mut c = AmbientClock::default();
    let idle = c.advance(0.1, 120.0, TransportMood::Idle, false);
    let playing = c.advance(0.1, 120.0, TransportMood::Playing, false) - idle;
    assert!((playing - 0.025).abs() < 1e-5);
    let t = c.time();
    assert_eq!(c.advance(0.1, 120.0, TransportMood::Recording, false), t);
    assert_eq!(c.advance(0.1, 120.0, TransportMood::Idle, true), t);
    let day = ThemeCraft::for_theme(ThemeId::Day);
    assert_eq!(
        c.advance_for(&day, 0.1, 120.0, TransportMood::Idle, false),
        t
    );
    let tide = ThemeCraft::for_theme(ThemeId::Tide);
    assert!(c.advance_for(&tide, 0.1, 120.0, TransportMood::Idle, false) > t);
    let alu = ThemeCraft::anodized_aluminum(ThemeId::Day.palette().select.with_alpha(0.28));
    assert_eq!(
        c.advance_with_mode(&alu, AmbientMode::Calm, 0.1, 120.0, TransportMood::Idle, false),
        None
    );
    assert_eq!(
        c.advance_with_mode(&tide, AmbientMode::Off, 0.1, 120.0, TransportMood::Idle, false),
        None
    );
    assert_eq!(
        c.advance_with_mode(&tide, AmbientMode::Static, 0.1, 120.0, TransportMood::Idle, false),
        Some(0.0)
    );
    let t_before = c.time();
    let t_calm = c
        .advance_with_mode(&tide, AmbientMode::Calm, 0.1, 120.0, TransportMood::Idle, false)
        .unwrap();
    assert!(t_calm > t_before);
    assert_eq!(
        c.advance_with_mode(&tide, AmbientMode::Calm, 0.1, 120.0, TransportMood::Idle, true),
        Some(t_calm)
    );
    assert_eq!(c.backdrop_time_for(&tide, AmbientMode::Calm), Some(t_calm));
    assert_eq!(c.backdrop_time_for(&tide, AmbientMode::Off), None);
    let grain = paper_grain_mask(64, 1);
    assert_eq!((grain.width(), grain.height()), (64, 64));
    assert!(grain.coverage().iter().any(|&v| v > 0));
}

#[test]
fn same_frame_hit_testing_uses_current_geometry() {
    let mut hits = HitStack::new();
    let mut input = InputState::new();
    let knob = WidgetId::named("ladder.cutoff");
    let peek = WidgetId::named("peek.card");
    // Frame N: knob at x=100.
    hits.begin_frame();
    hits.add(HitRegion::new(knob, Rect::new(100.0, 100.0, 20.0, 20.0), Sense::DRAG).slop(6.0));
    // Frame N+1: the dock resized and the knob moved to x=300 this frame; a Peek floats above.
    hits.begin_frame();
    hits.add(HitRegion::new(knob, Rect::new(300.0, 100.0, 20.0, 20.0), Sense::DRAG).slop(6.0));
    hits.add(
        HitRegion::new(peek, Rect::new(0.0, 0.0, 80.0, 80.0), Sense::CLICK)
            .layer(ZLayer::FloatPeek),
    );
    assert!(
        hits.hit(Point::new(110.0, 110.0), Sense::HOVER).is_none(),
        "no stale geometry"
    );
    assert_eq!(
        hits.hit(Point::new(305.0, 105.0), Sense::DRAG).unwrap().id,
        knob
    );
    assert_eq!(
        hits.hit(Point::new(323.0, 110.0), Sense::DRAG).unwrap().id,
        knob,
        "slop"
    );
    let auto_small = HitRegion::new(knob, Rect::new(0.0, 0.0, 15.0, 15.0), Sense::CLICK).auto_slop();
    assert_eq!(auto_small.slop, SMALL_TARGET_SLOP);
    let auto_large = HitRegion::new(knob, Rect::new(0.0, 0.0, 60.0, 24.0), Sense::CLICK).auto_slop();
    assert_eq!(auto_large.slop, 0.0);
    assert_eq!(
        HitRegion::small_target(knob, Rect::new(0.0, 0.0, 12.0, 12.0), Sense::CLICK).slop,
        SMALL_TARGET_SLOP
    );

    let ev = input.handle(down(305.0, 104.0, 0.0), &hits);
    assert!(matches!(ev[0], UiEvent::Press { id, click_count: 1, .. } if id == knob));
    let ev = input.handle(
        InputEvent::PointerMove {
            pos: Point::new(305.0, 84.0),
            time: 0.016,
        },
        &hits,
    );
    assert!(
        matches!(ev[0], UiEvent::DragStart { grab_offset, .. } if grab_offset == Point::new(5.0, 4.0))
    );
    assert!(matches!(ev[1], UiEvent::DragMove { total, .. } if total.y == -20.0));
    input.handle(
        InputEvent::PointerMove {
            pos: Point::new(305.0, 64.0),
            time: 0.032,
        },
        &hits,
    );
    let ev = input.handle(up(305.0, 64.0, 0.032), &hits);
    assert!(matches!(ev[0], UiEvent::DragEnd { velocity, .. } if velocity.y < -1000.0));

    // Double-click on the Peek, then a modal floor makes it inert.
    for t in [1.0, 1.2] {
        input.handle(down(10.0, 10.0, t), &hits);
        let ev = input.handle(up(10.0, 10.0, t + 0.05), &hits);
        assert!(ev
            .iter()
            .any(|e| matches!(e, UiEvent::Click { id, .. } if *id == peek)));
    }
    let ev = input.handle(down(10.0, 10.0, 1.3), &hits);
    assert!(matches!(ev[0], UiEvent::Press { click_count: 3, .. }));
    hits.set_floor(ZLayer::Modal);
    assert!(hits.hit(Point::new(10.0, 10.0), Sense::CLICK).is_none());
}

#[test]
fn tab_traversal_follows_registration_order_and_escape_forwards() {
    let mut hits = HitStack::new();
    let mut input = InputState::new();
    for i in 1..=3u64 {
        let rect = Rect::new(i as f32 * 30.0, 0.0, 24.0, 24.0);
        hits.add(HitRegion::new(
            WidgetId(i),
            rect,
            Sense::CLICK | Sense::FOCUS,
        ));
    }
    let tab = InputEvent::Key {
        key: Key::Tab,
        mods: Modifiers::default(),
    };
    input.handle(tab, &hits);
    input.handle(tab, &hits);
    assert_eq!(input.focus(), Some(WidgetId(2)));
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    input.handle(
        InputEvent::Key {
            key: Key::Tab,
            mods: shift,
        },
        &hits,
    );
    assert_eq!(input.focus(), Some(WidgetId(1)));
    let esc = input.handle(
        InputEvent::Key {
            key: Key::Escape,
            mods: Modifiers::default(),
        },
        &hits,
    );
    assert_eq!(esc, vec![UiEvent::Escape]);
}

#[test]
fn workspace_serde_round_trip_skips_hover_hint() {
    let mut ws = Workspace::default();
    ws.update(WorkspaceMsg::SetTheme(ThemeId::Tide));
    ws.update(WorkspaceMsg::SetHoverHint(Some(
        "Ladder 24 › Cutoff".into(),
    )));
    let json = serde_json::to_string(&ws).unwrap();
    let back: Workspace = serde_json::from_str(&json).unwrap();
    assert_eq!(back.theme, ThemeId::Tide);
    assert_eq!(back.hover_hint, None);
    let partial: Workspace = serde_json::from_str(r#"{"theme":"Night"}"#).unwrap();
    assert_eq!(
        (
            partial.theme,
            partial.locale,
            partial.ambient_mode,
            partial.reduced_motion,
            partial.reduce_transparency
        ),
        (
            ThemeId::Night,
            Locale::ZhCn,
            AmbientMode::Calm,
            false,
            false
        )
    );
    ws.update(WorkspaceMsg::SetAmbientMode(AmbientMode::Static));
    ws.update(WorkspaceMsg::SetReducedMotion(true));
    ws.update(WorkspaceMsg::SetReduceTransparency(true));
    let json2 = serde_json::to_string(&ws).unwrap();
    let back2: Workspace = serde_json::from_str(&json2).unwrap();
    assert_eq!(back2.ambient_mode, AmbientMode::Static);
    assert!(back2.reduced_motion && back2.reduce_transparency);
    assert_eq!(UiStr::Inspector.zh(), "检查器");
    assert_eq!(UiStr::Mixer.get(Locale::EnUs), "Mixer");
    assert_eq!(UiStr::ThemeAluminum.get(Locale::EnUs), "Aluminum");
    assert_eq!(UiStr::ReduceTransparency.zh(), "降低透明度");
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(c: Color) -> f32 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

fn wcag_contrast(fg: Color, bg: Color) -> f32 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn wcag_aa_contrast_holds_across_all_themes() {
    for theme in ThemeId::ALL {
        let p = theme.palette();
        let surfaces = [
            ("sheet", p.sheet),
            ("sheet_2", p.sheet_2),
            ("sheet_3", p.sheet_3),
            ("canvas", p.canvas),
            ("well", p.well),
            ("raised", p.raised),
        ];
        for (bg_name, bg) in surfaces {
            let ink_cr = wcag_contrast(p.ink, bg);
            assert!(
                ink_cr >= 7.0,
                "{theme:?}: ink on {bg_name} contrast {ink_cr:.2}:1 < 7.0:1"
            );
            for (fg_name, fg) in [("sub", p.sub), ("muted", p.muted)] {
                let cr = wcag_contrast(fg, bg);
                assert!(
                    cr >= 4.5,
                    "{theme:?}: {fg_name} on {bg_name} contrast {cr:.2}:1 < 4.5:1"
                );
            }
        }
        for (bg_name, bg) in [("sheet", p.sheet), ("canvas", p.canvas)] {
            for (fg_name, fg) in [
                ("primary", p.primary),
                ("select", p.select),
                ("run", p.run),
                ("playhead", p.playhead),
                ("record", p.record),
            ] {
                let cr = wcag_contrast(fg, bg);
                assert!(
                    cr >= 3.2,
                    "{theme:?}: {fg_name} on {bg_name} contrast {cr:.2}:1 < 3.2:1"
                );
            }
        }
        let primary_cr = wcag_contrast(p.on_primary, p.primary);
        assert!(
            primary_cr >= 4.5,
            "{theme:?}: on_primary on primary contrast {primary_cr:.2}:1 < 4.5:1"
        );
        let play_cr = wcag_contrast(p.play_on, p.play);
        assert!(
            play_cr >= 4.5,
            "{theme:?}: play_on on play contrast {play_cr:.2}:1 < 4.5:1"
        );
        let footer_cr = wcag_contrast(p.footer_icon, p.footer_bg);
        assert!(
            footer_cr >= 4.5,
            "{theme:?}: footer_icon on footer_bg contrast {footer_cr:.2}:1 < 4.5:1"
        );
    }
}

#[test]
fn control_craft_defaults_to_glaze_and_isolates_overrides() {
    assert_eq!(ControlCraft::default(), ControlCraft::Glaze);
    for theme in ThemeId::ALL {
        let craft = ThemeCraft::for_theme(theme);
        assert_eq!(
            craft.control_craft,
            ControlCraft::Glaze,
            "{theme:?} must default to Glaze without bleeding other crafts"
        );
        assert!(craft.brushed.is_none());
    }

    let alu = ThemeCraft::anodized_aluminum(ThemeId::Day.palette().select.with_alpha(0.28));
    assert_eq!(alu.control_craft, ControlCraft::Anodized);

    let custom = ThemeCraft::for_theme(ThemeId::Day).with_control_craft(ControlCraft::Letterpress);
    assert_eq!(custom.control_craft, ControlCraft::Letterpress);
    assert_eq!(custom.material, Material::CottonPaper);

    let params = ControlCraftParams {
        highlight_strength: 9.0,
        shadow_strength: -1.0,
        gloss_exponent: f32::NAN,
        warmth: 2.0,
        groove_depth: f32::INFINITY,
    }
    .sanitized();
    assert_eq!(params.highlight_strength, 1.5);
    assert_eq!(params.shadow_strength, 0.0);
    assert_eq!(params.gloss_exponent, ControlCraftParams::DEFAULT.gloss_exponent);
    assert_eq!(params.warmth, 1.0);
    assert_eq!(params.groove_depth, ControlCraftParams::DEFAULT.groove_depth);

    let mut ws = Workspace::default();
    assert_eq!(ws.craft_override, None);
    assert!(ws.update(WorkspaceMsg::SetControlCraft(Some(ControlCraft::Frost))));
    assert_eq!(ws.craft_override, Some(ControlCraft::Frost));
    assert!(!ws.update(WorkspaceMsg::SetControlCraft(Some(ControlCraft::Frost))));
    assert!(ws.update(WorkspaceMsg::SetControlCraft(None)));
    assert_eq!(ws.craft_override, None);
}
