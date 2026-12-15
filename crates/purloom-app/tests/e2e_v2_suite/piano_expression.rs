use crate::harness::{SilentE2eApp, TempDir};
use purloom_core::{
    ExprBreakpoint, LanePoint, NoteExpression, NoteId, SegmentCurve, Shape, Target, Tick, TrackId,
};
use purloom_features::{footer, piano_roll, ControlPhase, ExprLaneKind, MidiNoteVm, V2Action};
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

fn auto_target(app: &mut SilentE2eApp, param: &str) -> TrackId {
    let track_id = app.vm().selected_track_id;
    app.dispatch(&[V2Action::SelectTrackAutomationTarget {
        track_id,
        param: param.into(),
    }]);
    app.tick();
    TrackId(track_id)
}

fn lane_points(app: &SilentE2eApp, target: Target) -> &[LanePoint] {
    app.studio()
        .project()
        .lanes()
        .values()
        .find(|l| l.target == target)
        .map_or(&[], |l| l.points())
}

fn cancel_drag(app: &mut SilentE2eApp, start: Point, end: Point) {
    app.drag_hold_from_to(start, end, Modifiers::default());
    app.tick();
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(end);
    app.tick();
}

#[test]
fn cancelling_a_first_pressure_stroke_leaves_no_curve_or_history_entry() {
    let (mut app, id) = editor();
    tab(&mut app, ExprLaneKind::Pressure);
    let stem = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(id.0));
    let before = app.studio().history().undo_len();
    cancel_drag(
        &mut app,
        stem.center(),
        Point::new(stem.center().x, stem.y + 10.),
    );
    assert_eq!(app.studio().note_expression(id), NoteExpression::default());
    assert!(note(&app, id).mpe_curve.is_empty());
    assert_eq!(app.studio().history().undo_len(), before);
}

#[test]
fn cancelling_drawn_automation_leaves_no_new_lane_and_preserves_redo() {
    let (mut app, _) = editor();
    let tid = auto_target(&mut app, "Pan");
    assert!(lane_points(&app, Target::Pan(tid)).is_empty());
    let original = app.studio().project().lanes().clone();
    let dirty = app.studio().is_dirty();
    let before = app.studio().history().undo_len();
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    let p = Point::new(plot.x + 20., plot.y + 8.);
    let q = Point::new(plot.x + 116., plot.bottom() - 10.);
    cancel_drag(&mut app, p, q);
    assert_eq!(app.studio().project().lanes(), &original);
    assert_eq!(app.studio().history().undo_len(), before);
    assert_eq!(app.studio().is_dirty(), dirty);
    app.drag_from_to(p, q, Modifiers::default());
    assert_eq!(app.studio().history().undo_len(), before + 1);
    assert!(app.studio_mut().undo().changed);
    app.tick();
    assert_eq!(app.studio().project().lanes(), &original);
    assert!(app.studio().can_redo());
    cancel_drag(&mut app, p, q);
    assert!(app.studio().can_redo());
    assert!(app.studio_mut().redo().changed);
    assert!(!lane_points(&app, Target::Pan(tid)).is_empty());
}

#[test]
fn empty_pan_does_not_display_or_overwrite_an_existing_gain_lane() {
    let (mut app, _) = editor();
    let tid = auto_target(&mut app, "Volume");
    assert!(
        app.studio_mut()
            .set_automation_point(
                Target::Gain(tid),
                LanePoint {
                    tick: Tick(120),
                    value: 1.25,
                    shape: Shape::Hold
                }
            )
            .changed
    );
    app.tick();
    let gain = lane_points(&app, Target::Gain(tid)).to_vec();
    assert!(!app.vm().piano_roll_auto.is_empty());
    auto_target(&mut app, "Pan");
    let tr = app.vm().selected_track().unwrap();
    assert_eq!(tr.auto_label, "Pan");
    assert!(tr.auto_points.is_empty() && app.vm().piano_roll_auto.is_empty());
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    app.click_point(plot.center());
    app.tick();
    assert_eq!(lane_points(&app, Target::Gain(tid)), gain);
    let pan = lane_points(&app, Target::Pan(tid));
    assert_eq!(pan.len(), 1);
    assert!(pan[0].value.abs() < 0.01, "{pan:?}");
}

#[test]
fn left_and_right_pan_are_both_reachable_from_the_automation_plot() {
    let (mut app, _) = editor();
    let tid = auto_target(&mut app, "Pan");
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    for p in [
        Point::new(plot.x + 20., plot.bottom() - 3.),
        plot.center(),
        Point::new(plot.right() - 20., plot.y + 3.),
    ] {
        app.click_point(p);
    }
    let pan = lane_points(&app, Target::Pan(tid));
    assert_eq!(pan.len(), 3);
    assert!(
        pan[0].value < -0.99 && pan[1].value.abs() < 0.01 && pan[2].value > 0.99,
        "{pan:?}"
    );
}

#[test]
fn gain_lane_has_a_unity_midpoint_and_can_draw_above_it() {
    let (mut app, _) = editor();
    let tid = auto_target(&mut app, "Volume");
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    app.click_point(plot.center());
    app.click_point(Point::new(plot.right() - 20., plot.y + 3.));
    let gain = lane_points(&app, Target::Gain(tid));
    assert!(
        gain.iter().any(|p| (p.value - 1.).abs() < 0.01) && gain.iter().any(|p| p.value > 1.),
        "{gain:?}"
    );
}

#[test]
fn invalid_clip_never_writes_to_an_unrelated_selected_track() {
    let (mut app, _) = editor();
    let before = app.studio().project().lanes().clone();
    app.dispatch(&[V2Action::SetPianoRollAutoPoint {
        clip_id: u64::MAX,
        tick: 42.,
        value: 0.72,
        phase: ControlPhase::End,
    }]);
    assert_eq!(app.studio().project().lanes(), &before);
}

fn held_pan() -> (SilentE2eApp, TrackId, Vec<LanePoint>) {
    let (mut app, _) = editor();
    let tid = auto_target(&mut app, "Pan");
    let clip = app.vm().selected_clip().unwrap();
    let (origin, len) = (clip.start_tick, clip.length_ticks);
    for (t, v) in [(0.125, -0.8), (0.5, 0.), (0.875, 0.72)] {
        let tick = Tick((origin + t * len).round() as i64);
        let point = LanePoint {
            tick,
            value: v,
            shape: Shape::Hold,
        };
        assert!(
            app.studio_mut()
                .set_automation_point(Target::Pan(tid), point)
                .changed
        );
    }
    app.tick();
    let before = lane_points(&app, Target::Pan(tid)).to_vec();
    (app, tid, before)
}

#[test]
fn moving_an_existing_point_moves_one_breakpoint_preserves_hold_and_undo() {
    let (mut app, tid, before) = held_pan();
    let undo = app.studio().history().undo_len();
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    let p = plot.center();
    let q = Point::new(p.x + 34., p.y - 19.);
    app.drag_hold_from_to(p, q, Modifiers::default());
    app.tick();
    let preview = &app.vm().piano_roll_auto;
    assert_eq!(preview.len(), before.len());
    assert!(preview[1].value > 0.1 && preview[1].tick > before[1].tick.0 as f64);
    app.pointer_up(q);
    app.tick();
    let actual = lane_points(&app, Target::Pan(tid));
    assert_eq!(actual.len(), before.len());
    assert_eq!(actual[0], before[0]);
    assert_eq!(actual[2], before[2]);
    assert_eq!(actual[1].shape, Shape::Hold);
    assert!(
        actual[1].tick > before[1].tick && actual[1].value > 0.1,
        "{actual:?}"
    );
    assert_eq!(app.studio().history().undo_len(), undo + 1);
    assert!(app.studio_mut().undo().changed);
    app.tick();
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
}

#[test]
fn clicking_a_handle_is_a_noop_and_cancelling_a_move_leaves_its_neighbors_untouched() {
    let (mut app, tid, before) = held_pan();
    let undo = app.studio().history().undo_len();
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    let p = plot.center();
    app.click_point(Point::new(p.x + 2., p.y - 1.));
    app.tick();
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
    cancel_drag(&mut app, p, Point::new(plot.right() - 1., plot.y));
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
    assert_eq!(app.studio().history().undo_len(), undo);
    assert_eq!(app.vm().piano_roll_auto[1].tick, before[1].tick.0 as f64);
}

#[test]
fn dragging_a_handle_past_the_next_point_never_deletes_other_automation_events() {
    let (mut app, tid, before) = held_pan();
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    app.drag_from_to(
        plot.center(),
        Point::new(plot.right() - 1., plot.y + 8.),
        Modifiers::default(),
    );
    let after = lane_points(&app, Target::Pan(tid));
    assert_eq!(after.len(), 3);
    assert_eq!(after[0], before[0]);
    assert_eq!(after[2], before[2]);
    assert!(after[1].tick > before[1].tick && after[1].tick < before[2].tick);
    assert_eq!(after[1].shape, Shape::Hold);
}

#[test]
fn fine_drag_changes_only_value_and_retains_the_step_after_reload() {
    let (mut app, tid, before) = held_pan();
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    let p = plot.center();
    let q = Point::new(p.x + 1., p.y - 18.);
    let fine = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    app.drag_from_to(p, q, fine);
    app.tick();
    let after = lane_points(&app, Target::Pan(tid)).to_vec();
    assert_eq!(after[1].tick, before[1].tick);
    assert_eq!(after[1].shape, Shape::Hold);
    let amount = 2. * 1.8 / (plot.height - 9.);
    assert!(
        (after[1].value as f32 - amount).abs() < 1e-4,
        "{after:?}, expected {amount}"
    );
    assert!(app.vm().pr_auto_drag_index.is_none());
    let dir = TempDir::new("pan_breakpoint");
    let folder = dir.child("song");
    app.dispatch(&[V2Action::SaveAs {
        folder: Some(folder.clone()),
    }]);
    assert!(app.pump_until(std::time::Duration::from_secs(4), |a| !a.vm().is_dirty));
    drop(app);
    let mut reopened = SilentE2eApp::open_folder(&folder).expect("reopen pan project");
    assert_eq!(lane_points(&reopened, Target::Pan(tid)), after);
    reopened.dispatch(&[V2Action::SelectTrack(tid.0)]);
    reopened.click_widget(footer::ID_VIEW_EDIT);
    reopened.tick();
    assert!(reopened.vm().piano_roll_auto[1].hold);
}

#[test]
fn horizontal_move_preserves_sub_float_precision_and_rejects_stale_target() {
    let (mut app, tid, before) = held_pan();
    let precise = 0.0000001234567890123;
    let middle = LanePoint {
        value: precise,
        ..before[1]
    };
    assert!(
        app.studio_mut()
            .set_automation_point(Target::Pan(tid), middle)
            .changed
    );
    app.tick();
    let plot = app.require_hit(piano_roll::ID_PR_AUTO_PLOT);
    let p = plot.center();
    app.drag_from_to(p, Point::new(p.x - 38., p.y), Modifiers::default());
    app.tick();
    let after = lane_points(&app, Target::Pan(tid)).to_vec();
    assert_eq!(after[1].value.to_bits(), precise.to_bits());
    assert!(after[1].tick < before[1].tick);
    let from = app.vm().piano_roll_auto[1];
    let action = V2Action::MovePianoRollAutoPoint {
        clip_id: app.vm().selected_clip_id,
        target: Target::Pan(tid),
        from,
        to: purloom_features::AutoPointVm {
            value: -0.6,
            ..from
        },
    };
    auto_target(&mut app, "Volume");
    let history = app.studio().history().undo_len();
    app.dispatch(&[action]);
    assert_eq!(app.studio().history().undo_len(), history);
    assert_eq!(lane_points(&app, Target::Pan(tid)), after);
}

#[test]
fn a_move_cannot_overwrite_a_changed_breakpoint_or_an_existing_neighbor() {
    let (mut app, tid, before) = held_pan();
    let from = app.vm().piano_roll_auto[1];
    let clip_id = app.vm().selected_clip_id;
    let change = |tick| V2Action::MovePianoRollAutoPoint {
        clip_id,
        target: Target::Pan(tid),
        from,
        to: purloom_features::AutoPointVm {
            tick,
            value: -0.6,
            ..from
        },
    };
    let history = app.studio().history().undo_len();
    app.dispatch(&[change(before[2].tick.0 as f64)]);
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
    assert_eq!(app.studio().history().undo_len(), history);
    let changed = LanePoint {
        value: 0.61,
        ..before[1]
    };
    assert!(
        app.studio_mut()
            .set_automation_point(Target::Pan(tid), changed)
            .changed
    );
    app.tick();
    let history = app.studio().history().undo_len();
    app.dispatch(&[change(from.tick + 100.)]);
    assert_eq!(lane_points(&app, Target::Pan(tid))[1], changed);
    assert_eq!(app.studio().history().undo_len(), history);
}

fn clear_note_selection(app: &mut SilentE2eApp) {
    if app.vm().effective_selected_note_ids().is_empty() {
        return;
    }
    let grid = app.require_hit(piano_roll::ID_PR_GRID);
    app.click_point(Point::new(grid.right() - 5., grid.y + 4.));
    app.tick();
    assert!(app.vm().effective_selected_note_ids().is_empty());
}

#[test]
fn inspector_profile_selects_only_matching_notes_without_writing_the_project() {
    let (mut app, id) = editor();
    let cid = app.vm().selected_clip_id;
    app.dispatch(&[V2Action::AddNote {
        clip_id: cid,
        start_tick: 200,
        length_ticks: 180,
        key: 96,
        velocity: 37,
    }]);
    clear_note_selection(&mut app);
    let expected: Vec<_> = app
        .vm()
        .midi_notes
        .iter()
        .filter(|n| n.pitch == 96)
        .map(|n| n.id)
        .collect();
    assert!(expected.len() >= 2 && expected.contains(&id.0));
    let undo = app.studio().history().undo_len();
    let bar = purloom_ui_core::WidgetId::named("inspector.pitch.bin").child(96);
    app.click_widget(bar);
    app.tick();
    assert_eq!(app.vm().effective_selected_note_ids(), expected);
    assert!(app.hit_rect(bar).is_none());
    assert_eq!(app.studio().history().undo_len(), undo);
    assert_eq!(app.vm().selected_clip_id, cid);
    clear_note_selection(&mut app);
    assert!(app.hit_rect(bar).is_some());
}

#[test]
fn inspector_expression_readouts_open_the_corresponding_lane_even_if_folded() {
    let (mut app, id) = editor();
    app.click_widget(piano_roll::ID_PR_NOTE_BASE.child(id.0));
    app.tick();
    if app.vm().pr_expr_visible {
        app.click_widget(piano_roll::ID_PR_EXPR_TOGGLE);
    }
    assert!(!app.vm().pr_expr_visible);
    let undo = app.studio().history().undo_len();
    let field = purloom_ui_core::WidgetId::named("inspector.note.readout");
    assert!(app.hit_rect(field.child(1)).is_none());
    for (index, lane) in [
        (4, ExprLaneKind::Pressure),
        (5, ExprLaneKind::Timbre),
        (2, ExprLaneKind::Chance),
        (3, ExprLaneKind::Pitch),
        (0, ExprLaneKind::Velocity),
    ] {
        app.click_widget(field.child(index));
        app.tick();
        assert!(app.vm().pr_expr_visible);
        assert_eq!(app.vm().expr_lane, lane);
        assert_eq!(app.vm().effective_selected_note_ids(), vec![id.0]);
    }
    assert_eq!(app.studio().history().undo_len(), undo);
}

#[test]
fn midi_inspector_uses_one_clip_row_with_transpose_not_disabled_audio_properties() {
    use purloom_features::inspector;
    let (mut app, _) = editor();
    clear_note_selection(&mut app);
    let transpose = app.require_hit(inspector::ID_INSP_CLIP_TRANSPOSE);
    let quantize = app.require_hit(inspector::ID_INSP_QUANTIZE);
    let swatch = app.require_hit(inspector::ID_CLIP_SWATCH);
    assert!(app.hit_rect(inspector::ID_INSP_CLIP_GAIN).is_none());
    assert!(app.hit_rect(inspector::ID_INSP_CLIP_LOOP).is_none());
    assert!(transpose.y - swatch.y < 183., "{transpose:?} {swatch:?}");
    assert!((quantize.y - transpose.y - 36.).abs() < 0.1);
    let mut vm = app.vm().clone();
    let track = vm.selected_track().unwrap().name.clone();
    vm.clips
        .iter_mut()
        .find(|c| c.id == vm.selected_clip_id)
        .unwrap()
        .title = track.clone();
    let (title, sub) = inspector::inspector_header_texts(&vm);
    assert_eq!(title, track);
    assert_eq!(sub, format!("MIDI · {} 个音符", vm.midi_notes.len()));
}

#[path = "automation_arranger.rs"]
mod automation_arranger;
