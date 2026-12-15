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
