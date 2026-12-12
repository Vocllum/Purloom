use std::path::PathBuf;
use std::sync::Arc;

use purloom_app::studio::{Services, Studio};
use purloom_app::v2_app::V2HeadlessApp;
use purloom_app::{QueuedV2Dialogs, V2Controller};
use purloom_core::ClipId;
use purloom_features::{
    inspector, piano_roll, topbar, ClipKindVm, TrackKindVm, V2Action, ViewMode,
};
use purloom_gfx::{Color, Rect};
use purloom_ui_core::{InputEvent, Modifiers, PointerButton, ThemeId, ThemeManifest, WidgetId};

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
    let _ = app.workbench_mut().frame(w, h, 1.0, 1.0 / 60.0, &[]);
    let rect = app
        .workbench()
        .hit_stack()
        .get(id)
        .unwrap_or_else(|| panic!("expected widget {id:?} to be hit-testable at {w}x{h}"))
        .rect;
    let pt = rect.center();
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
    let _ = app.tick(w, h, 1.0, 1.0 / 60.0, &events, t0 + 0.05);
}

#[test]
fn pv5_03_piano_roll_selbar_zero_grid_overlap_and_960x600_overflow_reachable() {
    piano_roll::set_selbar_overflow_open(false);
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

    for (w, h) in [(1920_u32, 1080_u32), (1280, 720), (960, 600)] {
        piano_roll::set_selbar_overflow_open(false);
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
        piano_roll::is_selbar_overflow_open(),
        "clicking ⋯ must open overflow menu"
    );
    let pr_960_open = piano_roll::layout_piano_roll(regions_960.center, app.vm());
    let total_exposed =
        pr_960_open.note_selbar_btns.len() + pr_960_open.note_selbar_overflow_btns.len();
    assert_eq!(
        total_exposed, 7,
        "all 7 note actions must be reachable at 960x600 when overflow is opened"
    );

    // Clicking Half-Speed from the open overflow menu runs Half-Speed and auto-closes the popover.
    click_widget(&mut app, 960, 600, piano_roll::ID_PR_SELBAR_HALF_TIME, 0.20);
    assert!(
        !piano_roll::is_selbar_overflow_open(),
        "clicking a note action must auto-close the overflow menu"
    );
}

#[test]
fn pv5_03_all_7_note_actions_numerical_accuracy_unselected_untouched_and_single_undo() {
    piano_roll::set_selbar_overflow_open(false);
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

    // 6. Delete via actual button click: removes both selected notes, sentinel untouched, single-step undo
    select_pair(&mut app);
    click_widget(&mut app, 1920, 1080, piano_roll::ID_PR_SELBAR_DELETE, 0.40);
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
    let _ = std::fs::remove_dir_all(&tmp);
}
