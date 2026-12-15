use crate::harness::{body_commands_signature, SilentE2eApp};
use purloom_features::{device_dock, selection_bar, ClipKindVm, V2Action};
use purloom_ui_core::{CursorIcon, Sense};

fn editor(kind: ClipKindVm, w: u32, h: u32) -> (SilentE2eApp, device_dock::ClipDockLayout) {
    let mut app = SilentE2eApp::new();
    app.set_viewport(w, h, 1.);
    let clip = app.vm().clips.iter().find(|c| c.kind == kind).unwrap();
    let (track, id) = (clip.track_id, clip.id);
    app.dispatch(&[V2Action::SelectTrack(track), V2Action::SelectClip(id)]);
    app.tick();
    app.click_widget(selection_bar::ID_SELBAR_OPEN_EDITOR);
    app.tick();
    let layout = device_dock::layout_dock(
        app.shell_regions().bottom.unwrap(),
        app.vm(),
        &app.workbench().workspace,
    )
    .clip_editor
    .unwrap();
    assert_eq!(id, layout.clip_id);
    (app, layout)
}

#[test]
fn compact_audio_editor_retains_a_seekable_source_preview_beside_the_controls() {
    for (w, h) in [(960, 600), (1024, 620), (1280, 720), (1920, 1080)] {
        let (mut app, dock) = editor(ClipKindVm::Audio, w, h);
        let rect = dock.preview_rect;
        assert!(rect.width >= 120., "{w}: {rect:?}");
        assert_eq!(
            app.require_hit(device_dock::ID_CLIP_DOCK_PREVIEW_STRIP),
            rect
        );
        for r in [
            dock.fade_out_knob,
            dock.env_link_btn,
            dock.follow_action_btn,
        ] {
            assert!(
                r.width >= 42. && r.right() < rect.x,
                "{r:?} overlaps {rect:?}"
            );
        }
        let clip = app.vm().selected_clip().unwrap();
        let expected = clip.start_tick + clip.length_ticks * 0.5;
        let edits = app.studio().edits();
        app.click_point(rect.center());
        app.tick();
        let actual = app.vm().playhead_tick;
        assert!(
            (actual - expected).abs() <= 2.,
            "{w}: expected {expected}, got {actual}"
        );
        assert_eq!(app.studio().edits(), edits);
    }
}

#[test]
fn compact_midi_editor_spends_space_on_the_roll_instead_of_an_empty_gutter() {
    for (w, h) in [(960, 600), (1024, 620), (1280, 720)] {
        let (_, dock) = editor(ClipKindVm::Midi, w, h);
        assert!(
            dock.preview_rect.width >= 310.,
            "{w}: {:?}",
            dock.preview_rect
        );
        assert!(dock.docked_piano_roll.is_some());
        assert!(dock.transpose_knob.right() < dock.preview_rect.x);
    }
}

#[test]
fn no_clip_mute_feedback_without_an_audio_command() {
    let (mut app, _) = editor(ClipKindVm::Audio, 960, 600);
    let id = device_dock::ID_CLIP_DOCK_MUTE;
    let hit = *app.hit_stack().get(id).unwrap();
    assert_eq!(hit.sense, Sense::HOVER);
    assert_eq!(hit.cursor, CursorIcon::NotAllowed);
    let edits = app.studio().edits();
    app.hover_widget(id);
    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .unwrap_or_default();
    assert!(hint.contains("不可用"), "{hint}");
    app.click_widget(id);
    assert!(!app.vm().selected_clip().unwrap().muted);
    app.tick();
    assert_eq!(app.studio().edits(), edits);
}

#[test]
fn toggling_an_unwired_link_never_invents_an_envelope_on_the_waveform() {
    let (mut app, dock) = editor(ClipKindVm::Audio, 1280, 720);
    let rect = dock.preview_rect;
    assert!(!rect.is_empty());
    let old = app
        .workbench()
        .clip_dock
        .extras(dock.clip_id)
        .envelope_linked;
    let before = body_commands_signature(&app.tick().frame.frame, rect, 1.);
    assert!(!before.is_empty());
    let id = device_dock::ID_CLIP_DOCK_ENV_LINK;
    app.click_widget(id);
    app.tick();
    assert_ne!(
        old,
        app.workbench()
            .clip_dock
            .extras(dock.clip_id)
            .envelope_linked
    );
    let after = body_commands_signature(&app.tick().frame.frame, rect, 1.);
    assert!(before == after, "envelope draft changed the source preview");
    for id in [device_dock::ID_CLIP_DOCK_FOLLOW_ACTION, id] {
        app.hover_widget(id);
        let hint = app
            .workbench()
            .workspace
            .hover_hint
            .as_deref()
            .unwrap_or_default();
        assert!(hint.contains("草稿") && hint.contains("回放"), "{hint}");
    }
}

#[test]
fn a_new_track_does_not_borrow_the_first_tracks_clip_editor() {
    let (mut app, old) = editor(ClipKindVm::Audio, 960, 600);
    app.dispatch(&[V2Action::AddTrack {
        kind: purloom_features::TrackKindVm::Audio,
        name: Some("Empty".to_owned()),
    }]);
    let empty = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Empty")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(empty)]);
    app.tick();
    assert_eq!(app.vm().selected_track_id, empty);
    assert!(
        app.vm().selected_clip().is_none(),
        "stale selection: {:?}",
        app.vm().selected_clip_id
    );
    assert_eq!(
        app.workbench().workspace.bottom_tab,
        purloom_ui_core::BottomTab::Clip
    );
    assert!(app.hit_rect(device_dock::ID_CLIP_DOCK_GAIN).is_none());
    app.click_widget(purloom_features::footer::ID_VIEW_MIX);
    app.tick();
    app.click_widget(device_dock::ID_TAB_CLIP);
    app.tick();
    assert_eq!(app.vm().selected_track_id, empty);
    assert!(app.vm().selected_clip().is_none());
    assert_eq!(
        app.workbench().workspace.bottom_tab,
        purloom_ui_core::BottomTab::Clip
    );
    let layout = device_dock::layout_dock(
        app.shell_regions().bottom.unwrap(),
        app.vm(),
        &app.workbench().workspace,
    );
    assert!(
        layout.clip_editor.is_none(),
        "empty track targets {:?}, old {}",
        layout.clip_editor.map(|c| c.clip_id),
        old.clip_id
    );
    for id in [
        device_dock::ID_CLIP_DOCK_GAIN,
        device_dock::ID_CLIP_DOCK_WARP_MODE,
        device_dock::ID_CLIP_DOCK_OPEN_EDIT,
        device_dock::ID_CLIP_DOCK_PREVIEW_STRIP,
    ] {
        assert!(app.hit_rect(id).is_none(), "{id:?}");
    }
}

#[test]
fn warp_mode_cycles_from_the_audible_project_mode_and_follows_undo() {
    use purloom_core::{ClipId, WarpStretchMode as Mode};
    let (mut app, dock) = editor(ClipKindVm::Audio, 960, 600);
    let cid = ClipId(dock.clip_id);
    let btn = device_dock::ID_CLIP_DOCK_WARP_MODE;
    let expected = [
        Mode::RePitch,
        Mode::Uniform,
        Mode::Beats,
        Mode::Monophonic,
        Mode::Polyphonic,
        Mode::Texture,
        Mode::Off,
    ];
    assert_eq!(app.studio().clip_warp_spec(cid).mode, Mode::Off);
    for mode in expected {
        let edits = app.studio().history().undo_len();
        app.click_widget(btn);
        app.tick();
        assert_eq!(app.studio().clip_warp_spec(cid).mode, mode);
        let label = purloom_features::snapshot::warp_mode_label(mode);
        assert_eq!(app.vm().clip_warp(cid.0).unwrap().mode, label);
        assert_eq!(app.workbench().clip_dock.extras(cid.0).warp_mode, label);
        assert_eq!(app.studio().history().undo_len(), edits + 1);
    }
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().clip_warp_spec(cid).mode, Mode::Texture);
    app.click_widget(btn);
    app.tick();
    assert_eq!(app.studio().clip_warp_spec(cid).mode, Mode::Off);
}

#[test]
fn drag_ratio_is_one_reversible_transaction_starting_from_the_saved_ratio() {
    use crate::harness::TempDir;
    use purloom_features::ControlPhase;
    use purloom_gfx::Point;
    use purloom_ui_core::Modifiers;
    let (mut app, dock) = editor(ClipKindVm::Audio, 960, 600);
    let cid = dock.clip_id;
    app.dispatch(&[V2Action::SetClipWarpRatio {
        clip_id: cid,
        ratio: 2.,
        phase: ControlPhase::End,
    }]);
    let ratio = |a: &SilentE2eApp| a.vm().clip_warp(cid).unwrap().ratio;
    assert!((ratio(&app) - 2.).abs() < 0.002);
    let before = app.studio().history().undo_len();
    let start = dock.stretch_ratio_field.center();
    let to = Point::new(start.x, start.y - 40.);
    app.drag_hold_from_to(start, to, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().history().undo_len(), before);
    assert!((ratio(&app) - 2.).abs() < 0.002);
    app.pointer_up(to);
    app.tick();
    assert_eq!(app.studio().history().undo_len(), before + 1);
    let actual = ratio(&app);
    assert!((actual - 2.2).abs() < 0.002, "{actual}");
    app.dispatch(&[V2Action::Undo]);
    assert!((ratio(&app) - 2.).abs() < 0.002);
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(ratio(&app), actual);
    let dir = TempDir::new("ratio_dock");
    let folder = dir.child("project");
    app.dispatch(&[V2Action::SaveAs {
        folder: Some(folder.clone()),
    }]);
    assert!(app.pump_until(std::time::Duration::from_secs(4), |a| !a.vm().is_dirty));
    drop(app);
    let reopened = SilentE2eApp::open_folder(&folder).unwrap();
    assert_eq!(ratio(&reopened), actual);
}

#[test]
fn previewing_a_warp_then_escaping_does_not_change_the_project_or_break_redo() {
    use purloom_core::ClipId;
    use purloom_gfx::Point;
    use purloom_ui_core::{Key, Modifiers};
    let (mut app, dock) = editor(ClipKindVm::Audio, 1280, 720);
    let cid = ClipId(dock.clip_id);
    let old = app.studio().project().clips()[&cid].stretch_length;
    app.click_widget(device_dock::ID_CLIP_DOCK_WARP_RATIO_CHIP_BASE.child(2));
    app.dispatch(&[V2Action::Undo]);
    assert!(app.studio().can_redo());
    let before = app.studio().history().undo_len();
    let start = dock.stretch_ratio_field.center();
    let to = Point::new(start.x, start.y - 30.);
    app.drag_hold_from_to(start, to, Modifiers::default());
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(to);
    app.tick();
    assert_eq!(app.studio().project().clips()[&cid].stretch_length, old);
    assert_eq!(app.studio().history().undo_len(), before);
    assert!(app.studio().can_redo());
    app.dispatch(&[V2Action::Redo]);
    assert!((app.vm().clip_warp(cid.0).unwrap().ratio - 2.).abs() < 0.002);
}

#[test]
fn a_pending_stretch_is_discarded_if_the_clip_owner_changes() {
    use purloom_core::ClipId;
    use purloom_gfx::Point;
    use purloom_ui_core::Modifiers;
    let (mut app, dock) = editor(ClipKindVm::Audio, 960, 600);
    let old = ClipId(dock.clip_id);
    let other = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Audio && c.id != old.0)
        .unwrap();
    let next = ClipId(other.id);
    let lengths =
        |a: &SilentE2eApp| [old, next].map(|id| a.studio().project().clips()[&id].stretch_length);
    let before = lengths(&app);
    let history = app.studio().history().undo_len();
    let start = dock.stretch_ratio_field.center();
    let to = Point::new(start.x, start.y - 50.);
    app.drag_hold_from_to(start, to, Modifiers::default());
    app.dispatch(&[V2Action::SelectClip(next.0)]);
    app.pointer_up(to);
    app.tick();
    assert_eq!(lengths(&app), before);
    assert_eq!(app.studio().history().undo_len(), history);
}

#[test]
fn tapping_current_ratio_does_not_enable_warp_or_add_an_undo_step() {
    let (mut app, dock) = editor(ClipKindVm::Audio, 1280, 720);
    let before = app.studio().history().undo_len();
    let state = app
        .studio()
        .project()
        .clip_warp_spec(purloom_core::ClipId(dock.clip_id))
        .cloned();
    app.click_widget(device_dock::ID_CLIP_DOCK_WARP_RATIO_CHIP_BASE.child(1));
    app.tick();
    assert_eq!(app.studio().history().undo_len(), before);
    assert_eq!(
        app.studio()
            .project()
            .clip_warp_spec(purloom_core::ClipId(dock.clip_id)),
        state.as_ref()
    );
}
