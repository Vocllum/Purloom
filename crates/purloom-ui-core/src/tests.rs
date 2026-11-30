//! Cross-module tests: tokens, elevation, materials, same-frame hit testing, focus, serde.

use purloom_gfx::{Color, Command, Point, Rect};

use super::*;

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
    assert_eq!(ThemeId::Day.palette().primary, Color::rgb(0xA4, 0x4D, 0x37));
    assert_eq!(
        ThemeId::Night.palette().select,
        Color::rgb(0x8F, 0xBA, 0xD8)
    );
    assert_eq!(ThemeId::Meadow.palette().desk, Color::rgb(0xD8, 0xDC, 0xBC));
    assert_eq!(ThemeId::Tide.palette().play, Color::rgb(0x1D, 0x66, 0x70));
    assert_eq!(
        ThemeId::Night.palette().shade,
        Color::rgba(0x03, 0x06, 0x0C, 0x8C)
    );
    for t in ThemeId::ALL {
        let p = t.palette();
        assert_eq!(p.role(ColorRole::Selection), p.select);
        assert_eq!(
            p.role(ColorRole::ActiveToggle),
            p.ink,
            "toggles are ink, never blue"
        );
        assert_ne!(p.role(ColorRole::ActiveToggle), p.select);
    }
    let mut clay = ClayBudget::new();
    assert!(clay.claim(7));
    assert!(!clay.claim(7), "second Clay action in one area is refused");
}

#[test]
fn clip_tint_uses_d31_opacities_and_adapts_for_night() {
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
        Color::rgb(0x7D, 0xBD, 0xFA)
    );
    let custom = Color::rgb(0x9E, 0x7A, 0xC6);
    assert_eq!(adapt_custom_clip_color(custom, ThemeId::Tide), custom);
    assert!(adapt_custom_clip_color(custom, ThemeId::Night).r > custom.r);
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
    let alu = ThemeCraft::anodized_aluminum(Color::rgb(0x2C, 0x6A, 0x82));
    assert_eq!(alu.material, Material::AnodizedAluminum);
    assert!(matches!(
        alu.surface_commands(r, 6.0, p.raised)[0],
        Command::LinearGradient { .. }
    ));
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
        (partial.theme, partial.locale),
        (ThemeId::Night, Locale::ZhCn)
    );
    assert_eq!(UiStr::Inspector.zh(), "检查器");
    assert_eq!(UiStr::Mixer.get(Locale::EnUs), "Mixer");
}
