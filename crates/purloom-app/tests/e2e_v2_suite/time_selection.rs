use purloom_features::{arranger, inspector, ClipKindVm, V2Action};
use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{Key, Modifiers};

use crate::harness::SilentE2eApp;
use crate::multi_clip::range_select_first_three_kick_clips;

fn visible_kick(app: &mut SilentE2eApp) -> crate::multi_clip::KickSelection {
    let kick = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let lane = layout
        .rows
        .iter()
        .find(|r| !r.is_auto_lane && r.track_id == kick)
        .unwrap()
        .lane;
    if !layout.timeline_rect.contains(lane.center()) {
        app.workbench_mut().vm.arranger_scroll_y = (lane.y - layout.timeline_rect.y - 8.).max(0.);
        app.tick();
    }
    range_select_first_three_kick_clips(app)
}

fn start_elsewhere(app: &mut SilentE2eApp) -> u64 {
    let clip = app
        .vm()
        .clips
        .iter()
        .find(|clip| clip.kind == ClipKindVm::Midi)
        .unwrap();
    let (track, id) = (clip.track_id, clip.id);
    app.dispatch(&[V2Action::SelectTrack(track), V2Action::SelectClip(id)]);
    app.tick();
    track
}

#[test]
fn crossing_to_a_different_track_changes_the_inspected_track_without_moving_playback() {
    for (w, h) in [(960, 600), (1280, 720), (1920, 1080)] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(w, h, 1.);
        let original = start_elsewhere(&mut app);
        let edits = app.studio().edits();
        let pos = app.vm().playhead_tick;
        visible_kick(&mut app);
        let (active, _, _) = app.workbench().arranger_range.unwrap();
        assert_ne!(active, original);
        for _ in 0..2 {
            app.tick();
            assert_eq!(app.vm().selected_track_id, active);
            assert_eq!(app.vm().effective_selected_track_ids(), [active]);
            assert_eq!(app.vm().selected_track().unwrap().name, "Kick Audio");
            assert_eq!(app.studio().edits(), edits);
            assert_eq!(app.vm().playhead_tick, pos);
        }
    }
}

#[test]
fn range_does_not_offer_controls_that_would_modify_an_entire_clip_or_the_project() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.);
    let pick = visible_kick(&mut app);
    for id in [
        inspector::ID_INSP_CLIP_LOOP,
        inspector::ID_INSP_CLIP_GAIN,
        inspector::ID_INSP_CLIP_TRANSPOSE,
        inspector::ID_INSP_QUANTIZE,
        inspector::ID_INSP_GROOVE,
        inspector::ID_CLIP_SWATCH,
    ] {
        assert!(app.hit_rect(id).is_none(), "{id:?}");
    }
    app.click_widget(inspector::ID_TAB_TRACK);
    assert!(app.hit_rect(inspector::ID_CLIP_SWATCH).is_some());
    app.click_widget(inspector::ID_TAB_INSPECTOR);
    assert!(app.workbench().arranger_range.is_some());
    assert!(app.hit_rect(inspector::ID_INSP_CLIP_GAIN).is_none());
    app.press_key(Key::Escape, Modifiers::default());
    app.tick();
    assert_eq!(app.vm().effective_selected_clip_ids(), pick.selected);
    assert!(app.hit_rect(inspector::ID_INSP_CLIP_GAIN).is_some());
    assert!(app.hit_rect(inspector::ID_INSP_GROOVE).is_some());
}

#[test]
fn single_track_range_highlight_is_bounded_by_that_track_in_both_directions() {
    for reversed in [false, true] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(960, 600, 1.);
        visible_kick(&mut app);
        let (active, a, b) = app.workbench().arranger_range.unwrap();
        if reversed {
            app.workbench_mut().arranger_range = Some((active, b, a));
        }
        let scene = app.tick();
        let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
        let lane = layout
            .rows
            .iter()
            .find(|r| !r.is_auto_lane && r.track_id == active)
            .unwrap()
            .lane
            .intersect(layout.timeline_rect);
        let x = layout.viewport.tick_to_x(a).max(lane.x);
        let end = layout.viewport.tick_to_x(b).min(lane.right());
        let expected = Rect::new(x, lane.y, end - x, lane.height);
        let bounds: Vec<_> = scene
            .frame
            .frame
            .base
            .commands()
            .iter()
            .filter_map(|cmd| match cmd {
                Command::Outline { rect, .. }
                    if (rect.x - x).abs() < 0.01 && (rect.right() - end).abs() < 0.01 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        assert!(
            bounds
                .iter()
                .any(|r| r.y == expected.y && r.height == expected.height),
            "{bounds:?}, wanted {expected:?}"
        );
        assert!(!bounds.iter().any(|r| r.height > lane.height));
    }
}

#[test]
fn empty_time_still_has_a_track_but_cancel_never_steals_it() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.);
    let original = start_elsewhere(&mut app);
    app.click_widget(arranger::ID_ZOOM_OUT);
    app.click_widget(arranger::ID_ZOOM_OUT);
    app.click_widget(arranger::ID_TOOL_RANGE);
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let track = layout
        .rows
        .iter()
        .find(|r| !r.is_auto_lane && r.track_id != original && r.lane.height > 24.)
        .unwrap();
    let at = |pos: f64| Point::new(layout.viewport.tick_to_x(pos), track.lane.center().y);
    let from = at(15. * app.vm().bar_ticks());
    let to = at(11. * app.vm().bar_ticks());
    let history = app.studio().edits();
    app.drag_hold_from_to(from, to, Modifiers::default());
    assert!(app.workbench().arranger_range.is_some());
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(to);
    app.tick();
    assert!(app.workbench().arranger_range.is_none());
    assert_eq!(app.vm().selected_track_id, original);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    assert_eq!(app.workbench().arranger_range_clip_ids(), Some(vec![]));
    assert_eq!(app.vm().selected_track_id, track.track_id);
    assert!(app.vm().effective_selected_clip_ids().is_empty());
    assert_eq!(app.studio().edits(), history);
}

#[test]
fn first_loop_stops_on_the_fifth_downbeat_including_truncated_measures() {
    use crate::clip_dock::tone_editor;
    use crate::harness::TempDir;
    use purloom_core::{Command, Meter, MeterMap, Tick};
    use purloom_features::topbar;
    for (case, changes, end) in [
        (
            "compound",
            vec![
                (Tick(0), Meter::COMMON),
                (Tick(3840), Meter::new(3, 4).unwrap()),
                (Tick(6720), Meter::new(6, 8).unwrap()),
            ],
            12480,
        ),
        (
            "partial",
            vec![
                (Tick(0), Meter::COMMON),
                (Tick(1920), Meter::new(3, 4).unwrap()),
            ],
            10560,
        ),
        ("short", vec![(Tick(0), Meter::new(1, 16).unwrap())], 960),
    ] {
        let dir = TempDir::new(case);
        let (mut app, _) = tone_editor(&dir, 440.);
        app.set_viewport(1920, 1080, 1.);
        let meter_map = MeterMap::new(&changes).unwrap();
        assert!(
            app.studio_mut()
                .commit(Command::SetMeterMap { meter_map })
                .changed
        );
        app.tick();
        assert!(app.studio().project().loop_range().is_none());
        let before = app.studio().history().undo_len();
        app.click_widget(topbar::ID_LOOP);
        app.tick();
        let range = app.studio().project().loop_range().unwrap();
        assert_eq!((range.start.0, range.end.0), (0, end), "{case}");
        assert_eq!(app.studio().history().undo_len(), before + 1);
        assert!(app.vm().loop_enabled);
        app.hover_widget(topbar::ID_LOOP);
        let hint = app
            .workbench()
            .workspace
            .hover_hint
            .as_deref()
            .unwrap_or_default();
        assert!(hint.contains("1.1.1") && hint.contains("5.1.1"), "{hint:?}");
        app.dispatch(&[V2Action::Undo]);
        app.tick();
        assert!(app.studio().project().loop_range().is_none());
        assert!(!app.vm().loop_enabled);
        assert_eq!((app.vm().loop_start_tick, app.vm().loop_end_tick), (0., 0.));
        app.dispatch(&[V2Action::ToggleLoop]);
        app.tick();
        assert_eq!(app.studio().project().loop_range(), Some(range));
        assert!(app.vm().loop_enabled);
        app.dispatch(&[V2Action::ToggleLoop]);
        assert!(!app.vm().loop_enabled);
        assert_eq!(app.studio().project().loop_range(), Some(range));
    }
}

#[test]
fn lower_clip_drag_previews_then_commits_one_actual_transport_loop_and_escape_keeps_history() {
    use crate::clip_dock::tone_editor;
    use crate::harness::TempDir;
    use purloom_core::Tick;
    let dir = TempDir::new("clip_transport_loop");
    let (mut app, id) = tone_editor(&dir, 440.);
    app.set_viewport(1920, 1080, 1.);
    app.workbench_mut().vm.visible_bars = 4;
    app.tick();
    let r = app.require_hit(arranger::ID_CLIP_BASE.child(id.0));
    let a = Point::new(r.x + r.width * 0.25, r.bottom() - 6.);
    let b = Point::new(r.x + r.width * 0.75, r.bottom() - 6.);
    let original = app.studio().project().clips()[&id];
    let before = app.studio().history().undo_len();
    app.drag_hold_from_to(b, a, Modifiers::default());
    app.tick();
    assert!(app.studio().project().loop_range().is_none());
    assert!(!app.vm().loop_enabled);
    app.pointer_up(a);
    app.tick();
    let lr = app.studio().project().loop_range().expect("released loop");
    assert_eq!((lr.start, lr.end), (Tick(960), Tick(2880)));
    assert_eq!(app.studio().editor().play_start(), lr.start);
    assert!(app.vm().loop_enabled);
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(app.studio().history().undo_len(), before + 1);
    app.dispatch(&[V2Action::Undo]);
    app.tick();
    assert!(!app.vm().loop_enabled);
    assert!(app.studio().project().loop_range().is_none());
    app.drag_hold_from_to(a, r.center(), Modifiers::default());
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(r.center());
    app.tick();
    assert!(app.studio().project().loop_range().is_none());
    assert_eq!(app.studio().history().undo_len(), before);
    app.dispatch(&[V2Action::Redo]);
    app.tick();
    assert_eq!(app.studio().project().loop_range(), Some(lr));
    assert!(app.vm().loop_enabled);
}

fn lcd_editor(dir: &crate::harness::TempDir) -> SilentE2eApp {
    use purloom_core::{Command, Meter, MeterMap, Tempo, TempoMap, Tick};
    let (mut app, _) = crate::clip_dock::tone_editor(dir, 440.);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(6720), Tempo::from_bpm(150).unwrap())],
    )
    .unwrap();
    let meter_map = MeterMap::new(&[
        (Tick(0), Meter::COMMON),
        (Tick(3840), Meter::new(3, 4).unwrap()),
        (Tick(6720), Meter::new(6, 8).unwrap()),
    ])
    .unwrap();
    assert!(
        app.studio_mut()
            .commit(Command::SetTempoMap { tempo_map })
            .changed
    );
    assert!(
        app.studio_mut()
            .commit(Command::SetMeterMap { meter_map })
            .changed
    );
    app.tick();
    app
}

#[test]
fn lcd_follows_tick_boundaries_and_names_the_edited_tempo_even_without_pointer_motion() {
    use purloom_features::topbar;
    let dir = crate::harness::TempDir::new("lcd_hint");
    let mut app = lcd_editor(&dir);
    app.hover_widget(topbar::ID_BPM_FIELD);
    for (tick, bpm, meter) in [
        (0., "120.00 BPM", "4/4"),
        (3840., "120.00 BPM", "3/4"),
        (6719., "120.00 BPM", "3/4"),
        (6720., "150.00 BPM", "6/8"),
        (3840., "120.00 BPM", "3/4"),
    ] {
        app.dispatch(&[V2Action::SetPlayheadTick(tick)]);
        app.tick();
        assert_eq!(app.vm().playhead_tick, tick);
        assert_eq!(app.vm().bpm, 120.);
        let line = app
            .workbench()
            .workspace
            .hover_hint
            .as_deref()
            .unwrap_or_default();
        assert!(
            line.contains(bpm) && line.contains(meter),
            "{tick} {line:?}"
        );
        if tick >= 6720. {
            assert!(line.contains("起始") && line.contains("120.00"), "{line}");
        }
    }
}

#[test]
fn lcd_small_pointer_steps_keep_the_first_two_pixels_on_a_meter_boundary() {
    use purloom_features::topbar;
    use purloom_ui_core::{InputEvent, PointerButton};
    let dir = crate::harness::TempDir::new("lcd_slow_scrub");
    let mut app = lcd_editor(&dir);
    let depth = app.studio().history().undo_len();
    for (from, step, to) in [
        (6720., -2., 7680.),
        (7680., 2., 6720.),
        (5760., -2., 7200.),
        (7200., 2., 5760.),
    ] {
        app.dispatch(&[V2Action::SetPlayheadTick(from)]);
        app.tick();
        let p = app.require_hit(topbar::ID_POS_FIELD).center();
        app.tick_events(&[
            InputEvent::PointerMove { pos: p, time: 0.01 },
            InputEvent::PointerDown {
                pos: p,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.02,
            },
        ]);
        let mut pos = p;
        for i in 1..=6 {
            pos.y = p.y + i as f32 * step;
            app.tick_events(&[InputEvent::PointerMove {
                pos,
                time: 0.02 + i as f64 * 0.01,
            }]);
            if i == 1 {
                assert_eq!(app.vm().playhead_tick, from);
            }
        }
        app.pointer_up(pos);
        app.tick();
        assert_eq!(app.vm().playhead_tick, to, "from {from}, 6 × {step} px");
    }
    assert_eq!(app.studio().history().undo_len(), depth);
}

#[test]
fn lcd_scrubbing_moves_in_notated_beats_on_both_sides_of_the_meter_boundary() {
    use purloom_features::topbar;
    let dir = crate::harness::TempDir::new("lcd_drag");
    let mut app = lcd_editor(&dir);
    let depth = app.studio().history().undo_len();
    for (from, dy, to) in [
        (6720., -12., 7680.),
        (7680., 12., 6720.),
        (5760., -12., 7200.),
        (7200., 12., 5760.),
    ] {
        app.dispatch(&[V2Action::SetPlayheadTick(from)]);
        app.tick();
        app.drag_widget(topbar::ID_POS_FIELD, 0., dy);
        app.tick();
        assert_eq!(app.vm().playhead_tick, to, "from {from} dy {dy}");
    }
    assert_eq!(app.studio().history().undo_len(), depth);
}
