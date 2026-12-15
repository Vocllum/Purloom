use crate::harness::{SilentE2eApp, TempDir};
use purloom_core::{ExprBreakpoint, NoteExpression, NoteId, SegmentCurve, Tick};
use purloom_features::{footer, piano_roll, ExprLaneKind, MidiNoteVm, V2Action};
use purloom_gfx::Point;
use purloom_ui_core::{Key, Modifiers, Sense};

fn editor() -> (SilentE2eApp, NoteId) {
    let mut app = SilentE2eApp::new_without_playback();
    let keys = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys)]);
    app.click_widget(footer::ID_VIEW_EDIT);
    let clip_id = app.vm().selected_clip_id;
    app.dispatch(&[V2Action::AddNote {
        clip_id,
        start_tick: 1380,
        length_ticks: 2400,
        key: 96,
        velocity: 81,
    }]);
    let id = app
        .vm()
        .midi_notes
        .iter()
        .find(|n| n.pitch == 96)
        .unwrap()
        .id;
    (app, NoteId(id))
}

fn note(app: &SilentE2eApp, id: NoteId) -> &MidiNoteVm {
    app.vm().midi_notes.iter().find(|n| n.id == id.0).unwrap()
}

fn tab(app: &mut SilentE2eApp, lane: ExprLaneKind) {
    let idx = piano_roll::EXPR_LANES
        .iter()
        .position(|x| *x == lane)
        .unwrap();
    app.click_widget(piano_roll::ID_PR_EXPR_BASE.child(idx as u64));
    app.tick();
    assert_eq!(app.vm().expr_lane, lane);
}

fn shape(a: f32, b: f32, c: f32) -> Vec<ExprBreakpoint> {
    let mut points = vec![
        ExprBreakpoint::new(Tick(0), a),
        ExprBreakpoint::new(Tick(1200), b),
        ExprBreakpoint::new(Tick(2400), c),
    ];
    points[0].curve = SegmentCurve::Hold;
    points[1].curve = SegmentCurve::SCurve { tension: 0.4 };
    points
}

fn only_timbre(app: &mut SilentE2eApp, id: NoteId) -> NoteExpression {
    let expr = NoteExpression {
        timbre: 0.34,
        timbre_envelope: shape(0.1, 0.8, 0.3),
        ..Default::default()
    };
    assert!(
        app.studio_mut()
            .set_note_expression(id, Some(expr.clone()))
            .changed
    );
    app.tick();
    tab(app, ExprLaneKind::Timbre);
    assert_eq!(
        note(app, id).mpe_curve,
        vec![(0., 0.1), (0.5, 0.8), (1., 0.3)]
    );
    expr
}

#[test]
fn empty_expression_lanes_do_not_inherit_the_timbre_curve() {
    let (mut app, id) = editor();
    let original = only_timbre(&mut app, id);
    for lane in [
        ExprLaneKind::Pressure,
        ExprLaneKind::Pitch,
        ExprLaneKind::Gain,
        ExprLaneKind::Chance,
        ExprLaneKind::Pan,
        ExprLaneKind::Velocity,
    ] {
        tab(&mut app, lane);
        assert!(
            note(&app, id).mpe_curve.is_empty(),
            "{lane:?} {:?}",
            note(&app, id).mpe_curve
        );
        assert_eq!(app.studio().note_expression(id), original);
    }
}

#[test]
fn first_pressure_gesture_does_not_import_timbre_points() {
    let (mut app, id) = editor();
    let original = only_timbre(&mut app, id);
    tab(&mut app, ExprLaneKind::Pressure);
    let stem = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(id.0));
    app.drag_from_to(
        stem.center(),
        Point::new(stem.center().x, stem.y + 12.),
        Modifiers::default(),
    );
    let after = app.studio().note_expression(id);
    assert_eq!(
        after.pressure_envelope.len(),
        2,
        "{:?}",
        after.pressure_envelope
    );
    assert!(after
        .pressure_envelope
        .iter()
        .all(|pt| (pt.value - after.pressure).abs() < 1e-5));
    assert_eq!(after.timbre_envelope, original.timbre_envelope);
    assert_eq!(note(&app, id).velocity, 81);
    assert!(app.studio_mut().undo().changed);
    app.tick();
    assert_eq!(app.studio().note_expression(id), original);
    assert!(note(&app, id).mpe_curve.is_empty());
}

#[test]
fn zero_base_bend_with_an_envelope_still_exposes_editable_points() {
    let (mut app, id) = editor();
    let expr = NoteExpression {
        pitch_envelope: shape(-600., 300., 1200.),
        ..Default::default()
    };
    assert!(app.studio_mut().set_note_expression(id, Some(expr)).changed);
    app.tick();
    tab(&mut app, ExprLaneKind::Pitch);
    assert_eq!(
        note(&app, id).mpe_curve,
        vec![(0., 0.375), (0.5, 0.5625), (1., 0.75)]
    );
    let middle = app.require_hit(
        piano_roll::ID_PR_EXPR_POINT_BASE.child(piano_roll::expr_point_child_id(id.0, 1)),
    );
    let key = app.require_hit(piano_roll::ID_PR_NOTE_BASE.child(id.0));
    assert!((middle.center().x - key.center().x).abs() < 0.1);
}

#[test]
fn inspector_timbre_is_not_the_last_value_of_another_expression() {
    let (mut app, id) = editor();
    let expr = NoteExpression {
        timbre: 0.34,
        pressure: 0.2,
        pressure_envelope: shape(0.3, 0.1, 0.74),
        ..Default::default()
    };
    assert!(app.studio_mut().set_note_expression(id, Some(expr)).changed);
    app.tick();
    app.click_widget(piano_roll::ID_PR_NOTE_BASE.child(id.0));
    tab(&mut app, ExprLaneKind::Pressure);
    let summary = app.vm().compute_multi_select_summary().notes;
    assert_eq!(summary.count, 1);
    assert!(
        (summary.timbre.mean - 34.).abs() < 0.01,
        "{}",
        summary.timbre.mean
    );
}

#[test]
fn editing_a_breakpoint_preserves_segment_shape_and_neighbor_values() {
    let (mut app, id) = editor();
    let original = only_timbre(&mut app, id);
    let p = app
        .require_hit(
            piano_roll::ID_PR_EXPR_POINT_BASE.child(piano_roll::expr_point_child_id(id.0, 1)),
        )
        .center();
    app.drag_from_to(p, Point::new(p.x, p.y + 24.), Modifiers::default());
    let after = app.studio().note_expression(id);
    assert_eq!(after.timbre_envelope.len(), 3);
    assert_eq!(after.timbre, original.timbre);
    assert!((after.timbre_envelope[1].value - 0.8).abs() > 0.01);
    assert_eq!(after.timbre_envelope[0], original.timbre_envelope[0]);
    assert_eq!(
        after.timbre_envelope[1].curve,
        original.timbre_envelope[1].curve
    );
    assert_eq!(after.timbre_envelope[2], original.timbre_envelope[2]);
    assert!(app.studio_mut().undo().changed);
    app.tick();
    assert_eq!(app.studio().note_expression(id), original);
}

#[test]
fn dragging_one_stem_does_not_alter_an_entire_unselected_chord() {
    let (mut app, id) = editor();
    let clip_id = app.vm().selected_clip_id;
    app.dispatch(&[V2Action::AddNote {
        clip_id,
        start_tick: 1380,
        length_ticks: 2400,
        key: 94,
        velocity: 48,
    }]);
    let other = NoteId(
        app.vm()
            .midi_notes
            .iter()
            .find(|n| n.pitch == 94)
            .unwrap()
            .id,
    );
    tab(&mut app, ExprLaneKind::Pressure);
    assert!(!note(&app, id).selected && !note(&app, other).selected);
    let stem = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(id.0));
    let stack = app.hit_stack();
    let wid = stack.hit(stem.center(), Sense::DRAG).unwrap().id;
    let target = [id, other]
        .into_iter()
        .find(|it| piano_roll::ID_PR_EXPR_STEM_BASE.child(it.0) == wid)
        .unwrap();
    let untouched = if target == id { other } else { id };
    let before = app.studio().note_expression(untouched);
    app.drag_from_to(
        stem.center(),
        Point::new(stem.center().x, stem.y + 12.),
        Modifiers::default(),
    );
    assert!(app.studio().note_expression(target).pressure > 0.1);
    assert_eq!(app.studio().note_expression(untouched), before);
    assert!(app.studio_mut().undo().changed);
    app.tick();
    assert_eq!(app.studio().note_expression(target), before);
}

#[test]
fn cancelling_a_drag_restores_all_breakpoints_in_model_and_view() {
    let (mut app, id) = editor();
    let original = only_timbre(&mut app, id);
    let initial = note(&app, id).mpe_curve.clone();
    let p = app
        .require_hit(
            piano_roll::ID_PR_EXPR_POINT_BASE.child(piano_roll::expr_point_child_id(id.0, 1)),
        )
        .center();
    let q = Point::new(p.x, p.y + 28.);
    app.drag_hold_from_to(p, q, Modifiers::default());
    app.tick();
    assert_ne!(note(&app, id).mpe_curve, initial);
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(q);
    app.tick();
    assert_eq!(app.studio().note_expression(id), original);
    assert_eq!(note(&app, id).mpe_curve, initial);
}

#[test]
fn edited_expression_survives_save_reopen_and_lane_switches() {
    let (mut app, id) = editor();
    let original = only_timbre(&mut app, id);
    let p = app
        .require_hit(
            piano_roll::ID_PR_EXPR_POINT_BASE.child(piano_roll::expr_point_child_id(id.0, 1)),
        )
        .center();
    app.drag_from_to(p, Point::new(p.x, p.y + 18.), Modifiers::default());
    let after = app.studio().note_expression(id);
    assert_ne!(
        original.timbre_envelope[1].value,
        after.timbre_envelope[1].value
    );
    let points = note(&app, id).mpe_curve.clone();
    let dir = TempDir::new("note_expression");
    let folder = dir.child("song");
    app.dispatch(&[V2Action::SaveAs {
        folder: Some(folder.clone()),
    }]);
    assert!(app.pump_until(std::time::Duration::from_secs(4), |a| !a.vm().is_dirty));
    drop(app);
    let mut reopened = SilentE2eApp::open_folder(&folder).expect("reopen expression project");
    assert_eq!(reopened.studio().note_expression(id), after);
    let keys = reopened
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    reopened.dispatch(&[V2Action::SelectTrack(keys)]);
    reopened.click_widget(footer::ID_VIEW_EDIT);
    tab(&mut reopened, ExprLaneKind::Pressure);
    assert!(note(&reopened, id).mpe_curve.is_empty());
    tab(&mut reopened, ExprLaneKind::Timbre);
    assert_eq!(note(&reopened, id).mpe_curve, points);
}

#[test]
fn short_note_at_clip_edge_keeps_a_flat_envelope_on_vertical_stem_drag() {
    let (mut app, _) = editor();
    let clip_id = app.vm().selected_clip_id;
    app.dispatch(&[V2Action::AddNote {
        clip_id,
        start_tick: 0,
        length_ticks: 48,
        key: 103,
        velocity: 81,
    }]);
    let id = NoteId(
        app.vm()
            .midi_notes
            .iter()
            .find(|n| n.pitch == 103)
            .unwrap()
            .id,
    );
    app.click_widget(piano_roll::ID_PR_NOTE_BASE.child(id.0));
    tab(&mut app, ExprLaneKind::Pressure);
    let stem = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(id.0));
    let p = stem.center();
    let q = Point::new(p.x, stem.y + 8.);
    app.drag_from_to(p, q, Modifiers::default());
    let after = app.studio().note_expression(id);
    assert!(after.pressure > 0.1);
    assert_eq!(after.pressure_envelope.len(), 2);
    assert!(
        after
            .pressure_envelope
            .iter()
            .all(|pt| (pt.value - after.pressure).abs() < 1e-5),
        "{after:?}"
    );
}
