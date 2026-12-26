use std::path::PathBuf;
use std::sync::Arc;

use purloom_app::studio::{Services, Studio};
use purloom_app::v2_app::V2HeadlessApp;
use purloom_app::{QueuedV2Dialogs, V2Controller};
use purloom_core::ClipId;
use purloom_features::{
    comping, device_dock, footer, inspector, mixer, piano_roll, topbar, ClipKindVm, TrackKindVm,
    V2Action, ViewMode,
};
use purloom_gfx::{Color, Point, Rect};
use purloom_ui_core::{
    InputEvent, Key, Modifiers, PointerButton, Sense, ThemeId, ThemeManifest, WidgetId,
};

fn null_services() -> Services {
    Services::null(Arc::new(|| {}))
}

fn rect_intersection_area(a: Rect, b: Rect) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    (x1 - x0).max(0.0) * (y1 - y0).max(0.0)
}

fn click_widget(app: &mut V2HeadlessApp, w: u32, h: u32, id: WidgetId, t0: f64) {
    click_control(app.controller_mut(), w, h, id, t0);
}

fn click_control(app: &mut V2Controller, w: u32, h: u32, id: WidgetId, t0: f64) {
    let _ = app.workbench_mut().frame(w, h, 1.0, 1.0 / 60.0, &[]);
    let rect = app
        .workbench()
        .hit_stack()
        .get(id)
        .unwrap_or_else(|| panic!("expected widget {id:?} to be hit-testable at {w}x{h}"))
        .rect;
    click_at(app, w, h, rect.center(), t0);
}

fn click_at(app: &mut V2Controller, w: u32, h: u32, pt: Point, t0: f64) {
    let events = [
        InputEvent::PointerMove {
            pos: pt,
            time: t0 + 0.01,
        },
        InputEvent::PointerDown {
            pos: pt,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: t0 + 0.02,
        },
        InputEvent::PointerUp {
            pos: pt,
            button: PointerButton::Primary,
            time: t0 + 0.04,
        },
    ];
    let _ = app.step_logical(w, h, 1.0, 1.0 / 60.0, &events, t0 + 0.05);
}

fn piano_with_selection() -> V2HeadlessApp {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    let keys_tid = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .expect("Keys track")
        .id;
    let midi_cid = app
        .vm()
        .clips
        .iter()
        .find(|c| c.track_id == keys_tid && c.kind == ClipKindVm::Midi)
        .expect("Keys MIDI clip")
        .id;
    app.dispatch_actions(&[
        V2Action::SelectTrack(keys_tid),
        V2Action::SelectClip(midi_cid),
    ]);
    app.workbench_mut().set_view_mode(ViewMode::Edit);
    for note in app.workbench_mut().vm.midi_notes.iter_mut().take(4) {
        note.selected = true;
    }

    app
}

fn overflow_visible(app: &mut V2HeadlessApp) -> bool {
    let _ = app.workbench_mut().frame(960, 600, 1.0, 1.0 / 60.0, &[]);
    app.workbench()
        .hit_stack()
        .get(piano_roll::ID_PR_SELBAR_HALF_TIME)
        .is_some()
}

fn note_count(app: &V2HeadlessApp) -> usize {
    app.studio()
        .project()
        .note_clip(ClipId(app.vm().selected_clip_id))
        .unwrap()
        .notes()
        .len()
}

fn check_grid_edit_under_menu(tool: WidgetId, delta: isize) {
    let mut app = piano_with_selection();
    click_widget(&mut app, 960, 600, tool, 0.1);
    let hits = app.workbench().hit_stack();
    let grid = hits.get(piano_roll::ID_PR_GRID).unwrap().rect;
    let more = hits.get(piano_roll::ID_PR_SELBAR_MORE).unwrap().rect;
    let x = more.right() - 47.0;
    let y = if tool == piano_roll::ID_PR_DRAW {
        grid.y + 6.5
    } else {
        app.vm()
            .midi_notes
            .iter()
            .filter_map(|note| hits.get(piano_roll::ID_PR_NOTE_BASE.child(note.id)))
            .map(|hit| hit.rect)
            .filter(|r| r.x <= x && x < r.right())
            .map(|r| r.center().y)
            .min_by(f32::total_cmp)
            .expect("note below the menu gap")
    };
    let gap = Point::new(x, y);
    let under = hits.hit(gap, Sense::CLICK).unwrap().id;
    if tool == piano_roll::ID_PR_DRAW {
        assert_eq!(under, piano_roll::ID_PR_GRID);
    } else {
        assert!(app
            .vm()
            .midi_notes
            .iter()
            .any(|note| under == piano_roll::ID_PR_NOTE_BASE.child(note.id)));
    }
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_SELBAR_MORE, 0.2);
    assert!(overflow_visible(&mut app));
    let count = note_count(&app);
    let revision = app.studio().revision();
    click_at(app.controller_mut(), 960, 600, gap, 0.3);
    assert_eq!(app.studio().revision(), revision);
    assert_eq!(
        note_count(&app),
        count,
        "the first click edited through the note menu"
    );
    assert!(!overflow_visible(&mut app));
    click_at(app.controller_mut(), 960, 600, gap, 0.8);
    assert_eq!(note_count(&app), count.checked_add_signed(delta).unwrap());
}

#[test]
fn piano_menu_gap_blocks_note_drawing() {
    check_grid_edit_under_menu(piano_roll::ID_PR_DRAW, 1);
}

#[test]
fn piano_menu_gap_blocks_note_deletion() {
    check_grid_edit_under_menu(piano_roll::ID_PR_SLICE, -1);
}

#[test]
fn piano_menu_is_local_to_each_workbench() {
    let mut first = piano_with_selection();
    let mut second = piano_with_selection();
    click_widget(&mut first, 960, 600, piano_roll::ID_PR_SELBAR_MORE, 0.1);
    assert!(overflow_visible(&mut first));
    assert!(!overflow_visible(&mut second));
    assert!(overflow_visible(&mut first));
}

#[test]
fn piano_menu_closes_on_resize_and_works_in_the_dock() {
    let mut app = piano_with_selection();
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_SELBAR_MORE, 0.1);
    assert!(overflow_visible(&mut app));
    let _ = app.workbench_mut().frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
    assert!(app
        .workbench()
        .hit_stack()
        .get(piano_roll::ID_PR_SELBAR_MORE)
        .is_none());
    assert!(!overflow_visible(&mut app));
    let wb = app.workbench_mut();
    wb.set_view_mode(ViewMode::Arrange);
    wb.workspace.bottom_tab = purloom_ui_core::BottomTab::Clip;
    wb.workspace.bottom_open = true;
    click_widget(&mut app, 1280, 720, piano_roll::ID_PR_SELBAR_MORE, 0.2);
    let hits = app.workbench().hit_stack();
    let button = hits.get(piano_roll::ID_PR_SELBAR_DOUBLE_TIME).unwrap();
    assert_eq!(button.layer, purloom_ui_core::ZLayer::Popover);
    assert_eq!(
        hits.hit(button.rect.center(), Sense::CLICK).unwrap().id,
        button.id
    );
    click_widget(&mut app, 1280, 720, piano_roll::ID_PR_SELBAR_MORE, 0.3);
    assert!(app
        .workbench()
        .hit_stack()
        .get(piano_roll::ID_PR_SELBAR_DOUBLE_TIME)
        .is_none());
}

#[test]
fn piano_menu_opens_in_the_roll_that_owns_the_clicked_toggle() {
    for (w, h) in [(1920, 1080), (1280, 720)] {
        let mut app = piano_with_selection();
        let wb = app.workbench_mut();
        wb.workspace.bottom_tab = purloom_ui_core::BottomTab::Clip;
        wb.workspace.bottom_height = 200.0;
        click_widget(&mut app, w, h, footer::ID_TOGGLE_BOTTOM, 0.1);
        assert_eq!(app.vm().view_mode, ViewMode::Edit);
        let bounds = purloom_features::compute_shell_regions_for_vm(
            Rect::new(0.0, 0.0, w as f32, h as f32),
            &app.workbench().workspace,
            app.vm(),
        );
        let dock = bounds.bottom.unwrap();
        let more = app
            .workbench()
            .hit_stack()
            .get(piano_roll::ID_PR_SELBAR_MORE)
            .unwrap()
            .rect;
        assert!(dock.contains(more.center()));
        click_at(app.controller_mut(), w, h, more.center(), 0.2);
        let hits = app.workbench().hit_stack();
        let button = hits
            .get(piano_roll::ID_PR_SELBAR_DELETE)
            .expect("docked menu exposes delete");
        assert!(
            dock.contains(button.rect.center()) && button.layer == purloom_ui_core::ZLayer::Popover,
            "wrong menu at {w}x{h}"
        );
        let count = note_count(&app);
        let selected = app.vm().effective_selected_note_ids().len();
        click_widget(&mut app, w, h, piano_roll::ID_PR_SELBAR_DELETE, 0.3);
        assert_eq!(note_count(&app), count - selected);
        app.dispatch_actions(&[V2Action::Undo]);
        assert_eq!(note_count(&app), count);
    }
}

#[test]
fn piano_menu_escape_preserves_selection() {
    let mut app = piano_with_selection();
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_SELBAR_MORE, 0.1);
    assert!(overflow_visible(&mut app));
    let selected = app.vm().effective_selected_note_ids();
    let _ = app.tick(
        960,
        600,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Key {
            key: Key::Escape,
            mods: Modifiers::default(),
        }],
        0.2,
    );
    assert!(!overflow_visible(&mut app));
    assert_eq!(app.vm().effective_selected_note_ids(), selected);
}

#[test]
fn piano_menu_outside_click_dismisses_before_grid_edit() {
    let mut app = piano_with_selection();
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_DRAW, 0.1);
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_SELBAR_MORE, 0.2);
    assert!(overflow_visible(&mut app));
    let grid = app
        .workbench()
        .hit_stack()
        .get(piano_roll::ID_PR_GRID)
        .unwrap()
        .rect;
    let outside = Point::new(grid.x + 5.0, grid.y + 5.0);
    let count = note_count(&app);
    click_at(app.controller_mut(), 960, 600, outside, 0.3);
    assert!(!overflow_visible(&mut app));
    assert_eq!(note_count(&app), count);
    click_at(app.controller_mut(), 960, 600, outside, 0.8);
    assert_eq!(note_count(&app), count + 1);
}

#[test]
fn pv5_03_piano_roll_selbar_zero_grid_overlap_and_960x600_overflow_reachable() {
    let mut app = piano_with_selection();
    for (w, h) in [(1920_u32, 1080_u32), (1280, 720), (960, 600)] {
        let regions = purloom_features::compute_shell_regions_for_vm(
            Rect::new(0.0, 0.0, w as f32, h as f32),
            &app.workbench().workspace,
            app.vm(),
        );
        let pr_l = piano_roll::layout_piano_roll(regions.center, app.vm());
        assert!(
            !pr_l.note_selbar_rect.is_empty(),
            "note_selbar_rect must remain visible at {w}x{h}"
        );
        assert_eq!(
            rect_intersection_area(pr_l.note_selbar_rect, pr_l.grid_rect),
            0.0,
            "note_selbar_rect must NEVER overlap grid_rect at {w}x{h}"
        );
        for &(id, label, br) in &pr_l.note_selbar_btns {
            assert_eq!(
                rect_intersection_area(br, pr_l.grid_rect),
                0.0,
                "note_selbar button {label} ({id:?}) must NEVER overlap grid_rect at {w}x{h}"
            );
        }
        if !pr_l.note_selbar_more_rect.is_empty() {
            assert_eq!(
                rect_intersection_area(pr_l.note_selbar_more_rect, pr_l.grid_rect),
                0.0,
                "note_selbar overflow toggle must NEVER overlap grid_rect at {w}x{h}"
            );
        }
        assert!(
            pr_l.note_selbar_overflow_btns.is_empty(),
            "overflow popover must be closed by default at {w}x{h}"
        );
    }

    // At 960x600, toggling "⋯" exposes all remaining actions and clicking an action auto-closes it.
    let regions_960 = purloom_features::compute_shell_regions_for_vm(
        Rect::new(0.0, 0.0, 960.0, 600.0),
        &app.workbench().workspace,
        app.vm(),
    );
    let pr_960_closed = piano_roll::layout_piano_roll(regions_960.center, app.vm());
    assert!(
        !pr_960_closed.note_selbar_more_rect.is_empty(),
        "960x600 should fold excess actions into the overflow toggle"
    );
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_SELBAR_MORE, 0.10);
    assert!(
        overflow_visible(&mut app),
        "clicking ⋯ must open overflow menu"
    );
    let hits = app.workbench().hit_stack();
    for id in [
        piano_roll::ID_PR_SELBAR_QUANTIZE,
        piano_roll::ID_PR_SELBAR_LEGATO,
        piano_roll::ID_PR_SELBAR_OCT_DOWN,
        piano_roll::ID_PR_SELBAR_OCT_UP,
        piano_roll::ID_PR_SELBAR_HUMANIZE,
        piano_roll::ID_PR_SELBAR_HALF_TIME,
        piano_roll::ID_PR_SELBAR_DOUBLE_TIME,
        piano_roll::ID_PR_SELBAR_DELETE,
    ] {
        let rect = hits.get(id).expect("note action must be exposed").rect;
        assert_eq!(hits.hit(rect.center(), Sense::CLICK).unwrap().id, id);
        assert_eq!(rect_intersection_area(rect, pr_960_closed.grid_rect), 0.0);
    }
    let humanize = hits.get(piano_roll::ID_PR_SELBAR_HUMANIZE).unwrap().rect;
    let half = hits.get(piano_roll::ID_PR_SELBAR_HALF_TIME).unwrap().rect;
    let gap = Point::new((humanize.right() + half.x) * 0.5, half.center().y);
    assert!(humanize.right() < gap.x && gap.x < half.x);
    let background = hits
        .hit(gap, Sense::CLICK)
        .expect("menu padding captures clicks");
    assert_eq!(background.layer, purloom_ui_core::ZLayer::Popover);
    assert_eq!(
        rect_intersection_area(background.rect, pr_960_closed.grid_rect),
        0.0
    );
    let background = background.rect;
    let open = app.workbench_mut().frame(960, 600, 1.0, 1.0 / 60.0, &[]);
    assert!(open.frame.overlay_occluders.contains(&background));
    let revision = app.studio().revision();
    click_at(app.controller_mut(), 960, 600, gap, 0.15);
    assert!(overflow_visible(&mut app));
    assert_eq!(app.studio().revision(), revision);

    // Clicking Half-Speed from the open overflow menu runs Half-Speed and auto-closes the popover.
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_SELBAR_HALF_TIME, 0.20);
    assert!(
        !overflow_visible(&mut app),
        "clicking a note action must auto-close the overflow menu"
    );
}

#[test]
fn pv5_03_all_8_note_actions_numerical_accuracy_unselected_untouched_and_single_undo() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    app.dispatch_actions(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("P-V5-03 Test".to_owned()),
    }]);
    let tid = app.vm().selected_track_id;
    app.dispatch_actions(&[V2Action::CreateClip {
        track_id: tid,
        start_tick: 0.0,
        length_ticks: 15_360.0,
    }]);
    let cid = app.vm().selected_clip_id;
    // Add 3 notes: first 2 will be selected, 3rd stays unselected as sentinel.
    app.dispatch_actions(&[
        V2Action::AddNote {
            clip_id: cid,
            start_tick: 53,
            length_ticks: 240,
            key: 60,
            velocity: 90,
        },
        V2Action::AddNote {
            clip_id: cid,
            start_tick: 1011,
            length_ticks: 240,
            key: 64,
            velocity: 95,
        },
        V2Action::AddNote {
            clip_id: cid,
            start_tick: 2917,
            length_ticks: 300,
            key: 72,
            velocity: 80,
        },
    ]);

    let snapshot_notes = |app: &V2HeadlessApp| -> Vec<(u64, i64, i64, u8, u8)> {
        let mut notes: Vec<_> = app
            .studio()
            .project()
            .note_clip(ClipId(cid))
            .unwrap()
            .notes()
            .iter()
            .map(|n| (n.id.0, n.start.0, n.length.0, n.key, n.velocity))
            .collect();
        notes.sort_by_key(|n| n.0);
        notes
    };

    let base = snapshot_notes(&app);
    assert_eq!(base.len(), 3);
    let sel_ids = [base[0].0, base[1].0];
    let sentinel = base[2];

    let select_pair = |app: &mut V2HeadlessApp| {
        app.workbench_mut().vm.selected_note_ids = sel_ids.to_vec();
        for n in &mut app.workbench_mut().vm.midi_notes {
            n.selected = sel_ids.contains(&n.id);
        }
    };

    // 1. Quantize: 0 tick error on selected, sentinel untouched, single-step undo
    select_pair(&mut app);
    app.dispatch_actions(&[V2Action::QuantizeNotes { clip_id: cid }]);
    let after_q = snapshot_notes(&app);
    assert_eq!(
        after_q[2], sentinel,
        "Quantize must not modify unselected note"
    );
    assert_eq!(
        after_q[0].1 % 240,
        0,
        "Quantized note 0 must land on grid (0 tick error)"
    );
    assert_eq!(
        after_q[1].1 % 240,
        0,
        "Quantized note 1 must land on grid (0 tick error)"
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(snapshot_notes(&app), base, "Quantize must undo in 1 step");

    // 2. Legato: 0 tick gap between consecutive selected notes, sentinel untouched, single-step undo
    select_pair(&mut app);
    app.dispatch_actions(&[V2Action::LegatoNotes { clip_id: cid }]);
    let after_leg = snapshot_notes(&app);
    assert_eq!(
        after_leg[2], sentinel,
        "Legato must not modify unselected note"
    );
    assert_eq!(
        after_leg[0].1 + after_leg[0].2,
        after_leg[1].1,
        "Legato must leave 0 tick gap between consecutive selected notes"
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(snapshot_notes(&app), base, "Legato must undo in 1 step");

    // 3. -12 and +12: exact semitone shift, sentinel untouched, single-step undo
    for delta in [-12_i32, 12_i32] {
        select_pair(&mut app);
        app.dispatch_actions(&[V2Action::TransposeSelectedNotes {
            clip_id: cid,
            semitones: delta,
        }]);
        let after_tr = snapshot_notes(&app);
        assert_eq!(
            after_tr[2], sentinel,
            "Transpose({delta}) must not modify unselected note"
        );
        assert_eq!(after_tr[0].3, (i32::from(base[0].3) + delta) as u8);
        assert_eq!(after_tr[1].3, (i32::from(base[1].3) + delta) as u8);
        app.dispatch_actions(&[V2Action::Undo]);
        assert_eq!(
            snapshot_notes(&app),
            base,
            "Transpose({delta}) must undo in 1 step"
        );
    }

    // 4. Humanize: <= 18 tick, <= 10 velocity, >= 1 changed, sentinel untouched, single-step undo
    select_pair(&mut app);
    app.dispatch_actions(&[V2Action::HumanizeNotes {
        clip_id: cid,
        timing_ticks: 18,
        velocity_delta: 10,
    }]);
    let after_hum = snapshot_notes(&app);
    assert_eq!(
        after_hum[2], sentinel,
        "Humanize must not modify unselected note"
    );
    let mut changed_count = 0;
    for i in 0..2 {
        let dt = (after_hum[i].1 - base[i].1).abs();
        let dv = (i16::from(after_hum[i].4) - i16::from(base[i].4)).abs();
        assert!(dt <= 18, "Humanize timing offset {dt} > 18 ticks");
        assert!(dv <= 10, "Humanize velocity offset {dv} > 10");
        if dt > 0 || dv > 0 {
            changed_count += 1;
        }
    }
    assert!(
        changed_count >= 1,
        "Humanize must change at least 1 selected note"
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(snapshot_notes(&app), base, "Humanize must undo in 1 step");

    // 5. Half-Speed via actual button click: 2x relative start & 2x duration, Chinese notice, sentinel untouched, single-step undo
    app.workbench_mut().set_view_mode(ViewMode::Edit);
    select_pair(&mut app);
    click_widget(
        &mut app,
        1920,
        1080,
        piano_roll::ID_PR_SELBAR_HALF_TIME,
        0.30,
    );
    let after_half = snapshot_notes(&app);
    assert_eq!(
        after_half[2], sentinel,
        "Half-Speed must not modify unselected note"
    );
    let anchor = base[0].1;
    assert_eq!(
        after_half[0].1, anchor,
        "Half-Speed anchor note start stays anchored"
    );
    assert_eq!(
        after_half[0].2,
        base[0].2 * 2,
        "Half-Speed must double note 0 duration"
    );
    assert_eq!(
        after_half[1].1 - anchor,
        (base[1].1 - anchor) * 2,
        "Half-Speed must double relative start interval"
    );
    assert_eq!(
        after_half[1].2,
        base[1].2 * 2,
        "Half-Speed must double note 1 duration"
    );
    assert_eq!(
        app.notices().last().map(String::as_str),
        Some("已应用半速"),
        "Half-Speed notice must be localized Chinese '已应用半速'"
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(snapshot_notes(&app), base, "Half-Speed must undo in 1 step");

    select_pair(&mut app);
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_SELBAR_MORE, 0.35);
    click_widget(
        &mut app,
        960,
        600,
        piano_roll::ID_PR_SELBAR_DOUBLE_TIME,
        0.45,
    );
    let after_double = snapshot_notes(&app);
    assert_eq!(after_double[0].1, anchor);
    assert_eq!(after_double[0].2, base[0].2 / 2);
    assert_eq!(after_double[1].1 - anchor, (base[1].1 - anchor) / 2);
    assert_eq!(after_double[1].2, base[1].2 / 2);
    assert_eq!(after_double[2], sentinel);
    assert_eq!(app.notices().last().map(String::as_str), Some("已应用倍速"));
    assert!(!overflow_visible(&mut app));
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(
        snapshot_notes(&app),
        base,
        "Double-Speed must undo in 1 step"
    );

    let length = |app: &V2HeadlessApp| {
        app.studio()
            .project()
            .note_clip(ClipId(cid))
            .unwrap()
            .length
            .0
    };
    let old_length = length(&app);
    app.dispatch_actions(&[V2Action::AddNote {
        clip_id: cid,
        start_tick: old_length - 240,
        length_ticks: 240,
        key: 70,
        velocity: 90,
    }]);
    let with_tail = snapshot_notes(&app);
    assert_eq!(with_tail.len(), 4);
    let tail = with_tail[3].0;
    app.workbench_mut().vm.selected_note_ids = vec![tail];
    for n in &mut app.workbench_mut().vm.midi_notes {
        n.selected = n.id == tail;
    }
    click_widget(
        &mut app,
        1920,
        1080,
        piano_roll::ID_PR_SELBAR_HALF_TIME,
        0.55,
    );
    assert_eq!(length(&app), old_length + 240);
    let extended = snapshot_notes(&app);
    assert_eq!(extended[..3], base);
    assert_eq!(extended[3].2, 480);
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(length(&app), old_length);
    assert_eq!(snapshot_notes(&app), with_tail);
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(snapshot_notes(&app), base);

    // 6. Delete via actual button click: removes both selected notes, sentinel untouched, single-step undo
    select_pair(&mut app);
    click_widget(&mut app, 1920, 1080, piano_roll::ID_PR_SELBAR_DELETE, 0.65);
    let after_del = snapshot_notes(&app);
    assert_eq!(
        after_del,
        vec![sentinel],
        "Delete must remove only selected notes"
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(
        snapshot_notes(&app),
        base,
        "Multi-note Delete must undo in 1 step"
    );
}

#[test]
fn pv6_02_transport_capsule_follows_all_7_themes_and_custom_json_with_aa_contrast() {
    fn srgb_lum(c: Color) -> f32 {
        let lin = |u: f32| {
            if u <= 0.03928 {
                u / 12.92
            } else {
                ((u + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn wcag_cr(a: Color, b: Color) -> f32 {
        let la = srgb_lum(a);
        let lb = srgb_lum(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    let mut seen_bgs = Vec::new();
    for theme in ThemeId::ALL {
        let (bg, _border, ink, sub, _div) = topbar::transport_capsule_colors(theme.palette());
        assert!(
            wcag_cr(ink, bg) >= 4.5,
            "{theme:?} capsule ink contrast < 4.5"
        );
        assert!(
            wcag_cr(sub, bg) >= 4.5,
            "{theme:?} capsule sub contrast < 4.5"
        );
        seen_bgs.push((theme.name().to_owned(), bg));
    }

    let themes_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("themes");
    for (label, filename) in [
        ("AnodizedAluminum", "anodized_aluminum.json"),
        ("LetterpressCotton", "letterpress_cotton.json"),
        ("FrostGlass", "frost_glass.json"),
    ] {
        let loaded =
            ThemeManifest::load_from_path(&themes_dir.join(filename)).expect("load theme fixture");
        let (bg, _border, ink, sub, _div) = topbar::transport_capsule_colors(&loaded.palette);
        assert!(
            wcag_cr(ink, bg) >= 4.5,
            "{label} capsule ink contrast < 4.5"
        );
        assert!(
            wcag_cr(sub, bg) >= 4.5,
            "{label} capsule sub contrast < 4.5"
        );
        seen_bgs.push((label.to_owned(), bg));
    }

    let day_bg = seen_bgs[0].1;
    let night_bg = seen_bgs[1].1;
    let tide_bg = seen_bgs[3].1;
    assert_ne!(day_bg, night_bg);
    assert_ne!(day_bg, tide_bg);
    assert_ne!(day_bg, Color::rgb(0x13, 0x16, 0x1C));
    assert_ne!(night_bg, Color::rgb(0x07, 0x09, 0x0D));
}

mod lifecycle_support;

fn inspector_midi_session() -> V2HeadlessApp {
    let mut app = piano_with_selection();
    let wb = app.workbench_mut();
    wb.set_view_mode(ViewMode::Arrange);
    wb.workspace.left_open = true;
    wb.workspace.bottom_tab = purloom_ui_core::BottomTab::Clip;
    wb.workspace.bottom_open = true;
    wb.workspace.bottom_height = 264.0;
    wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
    app
}

#[test]
fn inspector_midi_only_offers_applicable_clip_controls() {
    let mut app = inspector_midi_session();
    let controls = [
        inspector::ID_INSP_CLIP_GAIN,
        inspector::ID_INSP_CLIP_LOOP,
        device_dock::ID_CLIP_DOCK_GAIN,
        device_dock::ID_CLIP_DOCK_LOOP,
        device_dock::ID_CLIP_DOCK_LOOP_START,
        device_dock::ID_CLIP_DOCK_LOOP_LEN,
        device_dock::ID_CLIP_DOCK_MUTE,
        device_dock::ID_CLIP_DOCK_FADE_IN,
        device_dock::ID_CLIP_DOCK_FADE_OUT,
        device_dock::ID_CLIP_DOCK_PITCH_FINE,
        device_dock::ID_CLIP_DOCK_WARP_MODE,
        device_dock::ID_CLIP_DOCK_STRETCH_RATIO,
        device_dock::ID_CLIP_DOCK_ENV_LINK,
        device_dock::ID_CLIP_DOCK_FOLLOW_ACTION,
    ];
    for kind in [ClipKindVm::Midi, ClipKindVm::Audio, ClipKindVm::Midi] {
        let clip = app.vm().clips.iter().find(|c| c.kind == kind).unwrap();
        app.dispatch_actions(&[
            V2Action::SelectTrack(clip.track_id),
            V2Action::SelectClip(clip.id),
        ]);
        app.workbench_mut().frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
        let hits = app.workbench().hit_stack();
        assert!(hits.get(inspector::ID_INSP_CLIP_TRANSPOSE).is_some());
        assert!(hits.get(device_dock::ID_CLIP_DOCK_TRANSPOSE).is_some());
        assert!(hits.get(device_dock::ID_CLIP_DOCK_OPEN_EDIT).is_some());
        let wrong: Vec<_> = controls
            .into_iter()
            .filter(|id| hits.get(*id).is_some() != (kind == ClipKindVm::Audio))
            .collect();
        assert!(wrong.is_empty(), "{kind:?} unexpected controls: {wrong:?}");
    }
}

#[test]
fn inspector_midi_wheel_transpose_undo_redo_reopen_preserves_performance() {
    let tmp = lifecycle_support::Temp::new("inspector-midi");
    let mut app = inspector_midi_session();
    let clip = ClipId(app.vm().selected_clip_id);
    let notes = |studio: &Studio| studio.project().note_clip(clip).unwrap().notes().to_vec();
    let before = notes(app.studio());
    assert!(!before.is_empty());
    let mix = purloom_core::ClipMixProps {
        gain_db: -3.5,
        loop_enabled: true,
        loop_length_ticks: Some(purloom_core::Tick(960)),
        ..app.studio().clip_mix_props(clip)
    };
    assert!(app.studio_mut().set_clip_mix_props(clip, Some(mix)).changed);
    app.poll_and_sync(0.1);
    let pos = app
        .workbench()
        .hit_stack()
        .get(inspector::ID_INSP_CLIP_TRANSPOSE)
        .unwrap()
        .rect
        .center();
    app.tick(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Wheel {
            pos,
            delta: Point::new(0.0, 1.0),
            mods: Modifiers::default(),
        }],
        0.2,
    );
    let mut after = before.clone();
    for note in &mut after {
        note.key += 1;
    }
    let shifted_mix = purloom_core::ClipMixProps {
        pitch_semitones: mix.pitch_semitones + 1.0,
        ..mix
    };
    assert_eq!(notes(app.studio()), after);
    assert_eq!(app.studio().clip_mix_props(clip), shifted_mix);
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(app.studio().clip_mix_props(clip), mix);
    assert_eq!(
        notes(app.studio()),
        before,
        "one undo must restore notes and semitone readout"
    );
    app.dispatch_actions(&[V2Action::Redo]);
    assert_eq!(notes(app.studio()), after);
    assert_eq!(app.studio().clip_mix_props(clip), shifted_mix);
    let folder = tmp.join("transposed");
    app.dispatch_actions(&[V2Action::SaveAs {
        folder: Some(folder.clone()),
    }]);
    assert!(!app.studio().is_dirty());
    let reopened = Studio::open_folder(&folder, null_services()).unwrap();
    assert_eq!(notes(&reopened), after);
    assert_eq!(reopened.clip_mix_props(clip), shifted_mix);
}

#[test]
fn comp_empty_track_has_no_clip_edit_targets() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    assert!(!app.vm().clips.is_empty());
    app.dispatch_actions(&[V2Action::AddTrack {
        kind: TrackKindVm::AudioOrInstrument,
        name: Some("空轨".to_owned()),
    }]);
    let tid = app.vm().selected_track_id;
    app.dispatch_actions(&[V2Action::SelectTrack(tid)]);
    click_widget(&mut app, 1920, 1080, footer::ID_TOGGLE_COMP, 0.1);
    assert_eq!(app.vm().view_mode, ViewMode::Comp);
    assert_eq!(app.vm().selected_track_id, tid);
    assert_eq!(inspector::inspector_header_texts(app.vm()).0, "空轨");
    let _ = app.workbench_mut().frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
    let hits = app.workbench().hit_stack();
    assert!(hits.get(comping::ID_COMP_SCRUB_XFADE).is_some());
    for id in [
        inspector::ID_INSP_CLIP_LOOP,
        inspector::ID_INSP_CLIP_GAIN,
        inspector::ID_INSP_CLIP_TRANSPOSE,
        comping::ID_COMP_SCRUB_GAIN,
        comping::ID_COMP_SCRUB_FADE_IN,
        comping::ID_COMP_SCRUB_FADE_OUT,
    ] {
        assert!(
            hits.get(id).is_none(),
            "empty track offers clip control {id:?}"
        );
    }
    assert!(app.vm().effective_selected_clip_ids().is_empty());
    click_widget(&mut app, 1920, 1080, footer::ID_TOGGLE_BOTTOM, 0.2);
    click_widget(&mut app, 1920, 1080, device_dock::ID_TAB_CLIP, 0.3);
    let workspace = &app.workbench().workspace;
    assert_eq!(workspace.bottom_tab, purloom_ui_core::BottomTab::Clip);
    let dock = device_dock::layout_dock(Rect::new(0.0, 0.0, 1200.0, 264.0), app.vm(), workspace);
    assert!(dock.clip_editor.is_none());
    let _ = app.workbench_mut().frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
    assert!(app
        .workbench()
        .hit_stack()
        .get(device_dock::ID_CLIP_DOCK_LOOP)
        .is_none());
}

#[test]
fn comp_does_not_offer_audio_controls_for_midi_only_tracks() {
    let mut app = piano_with_selection();
    let track = app.vm().selected_track_id;
    click_widget(&mut app, 1920, 1080, footer::ID_TOGGLE_COMP, 0.1);
    assert_eq!(app.vm().view_mode, ViewMode::Comp);
    assert_eq!(app.vm().selected_track_id, track);
    assert!(app
        .workbench()
        .hit_stack()
        .get(inspector::ID_INSP_CLIP_LOOP)
        .is_none());
    assert!(app
        .workbench()
        .hit_stack()
        .get(comping::ID_COMP_SCRUB_GAIN)
        .is_none());
    assert_eq!(app.vm().selected_clip_id, 0);
    let revision = app.studio().revision();
    let _ = app.tick(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Key {
            key: Key::Delete,
            mods: Modifiers::default(),
        }],
        0.2,
    );
    assert_eq!(app.studio().revision(), revision);
    assert!(app
        .studio()
        .project()
        .track(purloom_core::TrackId(track))
        .is_some());
}

#[test]
fn v19_comp_view_inspector_title_matches_selected_comp_track() {
    let tmp = std::env::temp_dir().join(format!("purloom_wp1e_v19_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let studio = Studio::create_reference(tmp.join("ref"), null_services()).expect("ref");
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);

    let comp_tid = ctrl
        .studio()
        .project()
        .tracks()
        .iter()
        .find(|t| !ctrl.studio().take_lanes(t.id).is_empty())
        .expect("reference project must have a comp track")
        .id
        .0;
    let comp_track_name = ctrl
        .vm()
        .tracks
        .iter()
        .find(|t| t.id == comp_tid)
        .expect("comp track vm")
        .name
        .clone();
    let other_clip = ctrl
        .vm()
        .clips
        .iter()
        .find(|c| c.track_id != comp_tid)
        .expect("clip on non-comp track")
        .clone();

    // Deliberately point selected_clip_id at another track's clip while entering Comp view.
    ctrl.workbench_mut().vm.selected_clip_id = other_clip.id;
    ctrl.workbench_mut().vm.selected_track_id = comp_tid;
    ctrl.studio_mut()
        .select_v2_track(purloom_core::TrackId(comp_tid));
    let _ = ctrl.poll_and_sync(0.0);
    ctrl.workbench_mut().set_view_mode(ViewMode::Comp);

    let (title, subtitle) = inspector::inspector_header_texts(ctrl.vm());
    assert_ne!(
        title, other_clip.title,
        "Comp view inspector title must not show stale clip '{}' from another track",
        other_clip.title
    );
    assert!(
        subtitle.contains(&comp_track_name),
        "Comp view inspector subtitle '{subtitle}' must reference comp track '{comp_track_name}'"
    );

    let target = ctrl.studio().take_lanes(purloom_core::TrackId(comp_tid))[0]
        .source_clip
        .unwrap();
    let insert = ctrl.vm().selected_track().unwrap().insert_states[0].0;
    ctrl.dispatch_actions(&[V2Action::SelectClip(other_clip.id)]);
    click_control(&mut ctrl, 1920, 1080, footer::ID_VIEW_MIX, 0.1);
    assert_eq!(ctrl.vm().view_mode, ViewMode::Mix);
    click_control(
        &mut ctrl,
        1920,
        1080,
        mixer::ID_MIX_INSERT_BASE.child(insert),
        0.2,
    );
    assert_eq!(ctrl.vm().selected_track_id, comp_tid);
    click_control(&mut ctrl, 1920, 1080, footer::ID_TOGGLE_COMP, 0.3);
    assert_eq!(ctrl.vm().view_mode, ViewMode::Comp);
    let target_title = &ctrl
        .vm()
        .clips
        .iter()
        .find(|c| c.id == target.0)
        .unwrap()
        .title;
    assert_eq!(
        &inspector::inspector_header_texts(ctrl.vm()).0,
        target_title
    );
    let loops = |app: &V2Controller| {
        (
            app.studio()
                .clip_mix_props(ClipId(other_clip.id))
                .loop_enabled,
            app.studio().clip_mix_props(target).loop_enabled,
        )
    };
    let before = loops(&ctrl);
    click_control(&mut ctrl, 1920, 1080, inspector::ID_INSP_CLIP_LOOP, 0.4);
    assert_eq!(loops(&ctrl), (before.0, !before.1));
    assert_eq!(ctrl.vm().selected_clip_id, target.0);
    ctrl.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(loops(&ctrl), before);

    let second = ctrl.studio().take_lanes(purloom_core::TrackId(comp_tid))[1]
        .source_clip
        .unwrap();
    ctrl.dispatch_actions(&[V2Action::SelectClip(second.0)]);
    let _ = ctrl.poll_and_sync(0.5);
    assert_eq!(ctrl.vm().selected_clip_id, second.0);
    let _ = ctrl.workbench_mut().frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
    let pos = ctrl
        .workbench()
        .hit_stack()
        .get(comping::ID_COMP_SCRUB_GAIN)
        .unwrap()
        .rect
        .center();
    let gain = |app: &V2Controller, id| app.studio().clip_mix_props(id).gain_db;
    let gains = (gain(&ctrl, target), gain(&ctrl, second));
    let _ = ctrl.step_logical(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Wheel {
            pos,
            delta: Point::new(0.0, 1.0),
            mods: Modifiers::default(),
        }],
        0.6,
    );
    let _ = ctrl.poll_and_sync(0.7);
    assert_eq!(gain(&ctrl, target), gains.0);
    assert_ne!(gain(&ctrl, second), gains.1);
    assert_eq!(ctrl.vm().comp_clip_gain_db, gain(&ctrl, second));

    click_control(&mut ctrl, 1920, 1080, footer::ID_VIEW_ARRANGE, 0.8);
    ctrl.dispatch_actions(&[V2Action::CreateClip {
        track_id: comp_tid,
        start_tick: 38400.0,
        length_ticks: 3840.0,
    }]);
    let _ = ctrl.poll_and_sync(0.9);
    let midi = ctrl.vm().selected_clip().unwrap();
    assert_eq!((midi.kind, midi.track_id), (ClipKindVm::Midi, comp_tid));
    let midi_id = ClipId(midi.id);
    let midi_props = ctrl.studio().clip_mix_props(midi_id);
    let before = loops(&ctrl);
    click_control(&mut ctrl, 1920, 1080, footer::ID_TOGGLE_COMP, 1.0);
    click_control(&mut ctrl, 1920, 1080, inspector::ID_INSP_CLIP_LOOP, 1.1);
    assert_eq!(ctrl.studio().clip_mix_props(midi_id), midi_props);
    assert_eq!(loops(&ctrl), (before.0, !before.1));
    assert_eq!(ctrl.vm().selected_clip_id, target.0);
    ctrl.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(loops(&ctrl), before);
    let _ = std::fs::remove_dir_all(&tmp);
}
