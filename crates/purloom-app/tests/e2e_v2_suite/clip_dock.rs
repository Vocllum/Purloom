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
fn audio_mute_edits_the_selected_clip_and_is_absent_for_midi() {
    let (mut app, dock) = editor(ClipKindVm::Audio, 960, 600);
    let id = device_dock::ID_CLIP_DOCK_MUTE;
    let hit = *app.hit_stack().get(id).unwrap();
    assert_eq!(hit.sense, Sense::CLICK);
    assert_eq!(hit.cursor, CursorIcon::Pointer);
    let clip = purloom_core::ClipId(dock.clip_id);
    let undo = app.studio().history().undo_len();
    app.hover_widget(id);
    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .unwrap_or_default();
    assert!(hint.contains("仅静音当前片段"), "{hint}");
    app.click_widget(id);
    app.tick();
    assert!(app.vm().selected_clip().unwrap().muted);
    assert!(app.studio().clip_mix_props(clip).muted);
    assert_eq!(app.studio().history().undo_len(), undo + 1);
    app.dispatch(&[V2Action::Undo]);
    assert!(!app.studio().clip_mix_props(clip).muted);
    assert!(!app.vm().selected_clip().unwrap().muted);
    let (midi, _) = editor(ClipKindVm::Midi, 960, 600);
    assert!(midi.hit_stack().get(id).is_none());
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

#[test]
fn dragging_the_audio_loop_subdivision_is_durable_and_never_changes_clip_duration() {
    use crate::harness::TempDir;
    use purloom_core::ClipId;
    use purloom_gfx::Point;
    use purloom_ui_core::Modifiers;
    let (mut app, dock) = editor(ClipKindVm::Audio, 960, 600);
    let id = ClipId(dock.clip_id);
    let original_clip = app.studio().project().clips()[&id];
    let initially = app.studio().clip_mix_props(id);
    assert_eq!(initially.loop_length_ticks, None);
    app.click_widget(device_dock::ID_CLIP_DOCK_LOOP);
    app.tick();
    let looping = app.studio().clip_mix_props(id);
    assert!(looping.loop_enabled);
    let duration = app.vm().selected_clip().unwrap().length_ticks;
    let prior = app.studio().history().undo_len();
    let start = dock.loop_len_field.center();
    let end = Point::new(start.x, start.y + 10.);
    app.drag_hold_from_to(start, end, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().history().undo_len(), prior);
    assert_eq!(app.studio().clip_mix_props(id), looping);
    app.pointer_up(end);
    app.tick();
    let edited = app.studio().clip_mix_props(id);
    let ticks = edited
        .loop_length_ticks
        .expect("loop must be written in project ticks")
        .0;
    assert!(
        ticks > 0 && (ticks as f64) < duration,
        "{ticks} of {duration}"
    );
    assert_eq!(ticks % 240, 0, "expected one-sixteenth resolution in 4/4");
    assert!(edited.loop_enabled);
    assert_eq!(app.studio().history().undo_len(), prior + 1);
    assert_eq!(app.studio().project().clips()[&id], original_clip);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().clip_mix_props(id), looping);
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(app.studio().clip_mix_props(id), edited);
    let dir = TempDir::new("loop_dock");
    let folder = dir.child("project");
    app.dispatch(&[V2Action::SaveAs {
        folder: Some(folder.clone()),
    }]);
    assert!(app.pump_until(std::time::Duration::from_secs(4), |a| !a.vm().is_dirty));
    drop(app);
    let reopened = SilentE2eApp::open_folder(&folder).unwrap();
    assert_eq!(reopened.studio().clip_mix_props(id), edited);
    assert_eq!(reopened.studio().project().clips()[&id], original_clip);
}

#[test]
fn resetting_a_loop_restores_the_source_length_rule_instead_of_writing_four_bars() {
    use purloom_core::{ClipId, Tick};
    let (mut app, dock) = editor(ClipKindVm::Audio, 1280, 720);
    let cid = ClipId(dock.clip_id);
    let mut mix = app.studio().clip_mix_props(cid);
    mix.loop_enabled = true;
    mix.loop_length_ticks = Some(Tick(120));
    mix.gain_db = -3.;
    assert!(app.studio_mut().set_clip_mix_props(cid, Some(mix)).changed);
    app.tick();
    let prior = app.studio().history().undo_len();
    app.dblclick_widget(device_dock::ID_CLIP_DOCK_LOOP_LEN);
    app.tick();
    assert_eq!(app.studio().history().undo_len(), prior + 1);
    let mut expected = mix;
    expected.loop_length_ticks = None;
    assert_eq!(app.studio().clip_mix_props(cid), expected);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().clip_mix_props(cid), mix);
}

#[test]
fn loop_origin_is_fixed_to_clip_start_and_cannot_change_source_offset() {
    let (mut app, dock) = editor(ClipKindVm::Audio, 960, 600);
    let id = device_dock::ID_CLIP_DOCK_LOOP_START;
    let hit = *app.hit_stack().get(id).unwrap();
    assert_eq!(hit.sense, Sense::HOVER);
    let edits = app.studio().edits();
    app.hover_widget(id);
    assert!(app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .is_some_and(|s| s.contains("片头")));
    app.click_widget(id);
    app.tick();
    assert_eq!(
        app.workbench()
            .clip_dock
            .extras(dock.clip_id)
            .loop_start_bars,
        0.
    );
    assert_eq!(app.studio().edits(), edits);
}

#[test]
fn escaping_a_loop_or_leaving_the_editor_discards_the_pending_change() {
    use purloom_core::ClipId;
    use purloom_gfx::Point;
    use purloom_ui_core::{Key, Modifiers};
    for escape in [true, false] {
        let (mut app, dock) = editor(ClipKindVm::Audio, 1280, 720);
        let id = ClipId(dock.clip_id);
        let original = app.studio().clip_mix_props(id);
        let bars = app.vm().selected_clip().unwrap().loop_bars;
        let history = app.studio().history().undo_len();
        let start = dock.loop_len_field.center();
        let end = Point::new(start.x - 25., start.y + 10.);
        app.drag_hold_from_to(start, end, Modifiers::default());
        if escape {
            app.press_key(Key::Escape, Modifiers::default());
        } else {
            app.workbench_mut().workspace.bottom_open = false;
            app.tick();
        }
        app.pointer_up(end);
        app.workbench_mut().workspace.bottom_open = true;
        app.tick();
        assert_eq!(app.vm().selected_clip().unwrap().loop_bars, bars);
        assert_eq!(app.studio().clip_mix_props(id), original);
        assert_eq!(app.studio().history().undo_len(), history);
    }
}

#[test]
fn loop_fine_drag_moves_ticks_instead_of_fixed_four_four_fractions() {
    use purloom_core::{ClipId, Tick};
    use purloom_gfx::Point;
    use purloom_ui_core::Modifiers;
    let (mut app, dock) = editor(ClipKindVm::Audio, 1280, 720);
    let cid = ClipId(dock.clip_id);
    let mut mix = app.studio().clip_mix_props(cid);
    mix.loop_enabled = true;
    mix.loop_length_ticks = Some(Tick(120));
    assert!(app.studio_mut().set_clip_mix_props(cid, Some(mix)).changed);
    app.tick();
    let start = dock.loop_len_field.center();
    let end = Point::new(start.x, start.y - 9.);
    app.drag_from_to(
        start,
        end,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    app.tick();
    assert_eq!(
        app.studio().clip_mix_props(cid).loop_length_ticks,
        Some(Tick(129))
    );
}

pub(super) fn tone_editor(
    dir: &crate::harness::TempDir,
    frequency: f32,
) -> (SilentE2eApp, purloom_core::ClipId) {
    use crate::harness::write_test_wav;
    use purloom_features::TrackKindVm;
    let folder = dir.child("tone");
    purloom_app::lifecycle::create_project(&folder).unwrap();
    let mut app = SilentE2eApp::open_folder(&folder).unwrap();
    app.set_viewport(960, 600, 1.);
    let wav = dir.child("tone.wav");
    write_test_wav(&wav, frequency, 0.40, 2.);
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Audio,
        name: Some("Reference".into()),
    }]);
    let tid = app
        .studio()
        .project()
        .tracks()
        .iter()
        .find(|t| t.name == "Reference")
        .unwrap()
        .id;
    app.dispatch(&[
        V2Action::SelectTrack(tid.0),
        V2Action::SetPlayheadTick(0.),
        V2Action::ImportAudio { files: vec![wav] },
    ]);
    assert!(app.pump_until(std::time::Duration::from_secs(5), |a| !a
        .studio()
        .project()
        .clips()
        .is_empty()));
    let clip = *app.studio().project().clips().values().next().unwrap();
    assert_eq!(clip.start.0, 0);
    app.dispatch(&[
        V2Action::SelectTrack(clip.track.0),
        V2Action::SelectClip(clip.id.0),
    ]);
    app.click_widget(selection_bar::ID_SELBAR_OPEN_EDITOR);
    app.tick();
    (app, clip.id)
}

#[test]
fn one_subdivision_repeats_in_rendered_audio_and_undo_restores_the_original_pcm() {
    use crate::phase2_loops::render_project_offline;
    use purloom_core::Tick;
    use purloom_ui_core::{Key, Modifiers};
    let dir = crate::harness::TempDir::new("loop_pcm");
    let (mut app, id) = tone_editor(&dir, 443.);
    app.click_widget(device_dock::ID_CLIP_DOCK_LOOP);
    app.tick();
    let measure = Tick(240);
    let frames = app
        .studio()
        .project()
        .tempo_map()
        .at_rate(48_000)
        .unwrap()
        .frame_at(measure) as usize;
    let render =
        |app: &SilentE2eApp| render_project_offline(app.app().controller(), (frames * 4) as u64);
    let diff = |pcm: &[f32]| {
        pcm[2 * frames..4 * frames]
            .iter()
            .zip(&pcm[4 * frames..6 * frames])
            .map(|(a, b)| (a - b).abs())
            .fold(0., f32::max)
    };
    let before = render(&app);
    assert!(diff(&before) > 0.05);
    app.dispatch(&[V2Action::SetClipLoopLength {
        clip_id: id.0,
        length_ticks: Some(480),
        activate: false,
    }]);
    let longer = render(&app);
    assert!(diff(&longer) > 0.05);
    app.click_widget(device_dock::ID_CLIP_DOCK_LOOP_LEN);
    app.press_key(Key::Down, Modifiers::default());
    app.tick();
    assert_eq!(
        app.studio().clip_mix_props(id).loop_length_ticks,
        Some(measure)
    );
    let repeated = render(&app);
    assert!(repeated.iter().any(|x| x.abs() > 0.05));
    assert!(diff(&repeated) < 1e-5);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(render(&app), longer);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(render(&app), before);
}

fn measured_hz(app: &SilentE2eApp) -> f64 {
    let pcm = crate::phase2_loops::render_project_offline(app.app().controller(), 48_000);
    let crossings = (1024..46_000)
        .filter_map(|i| {
            let prev = f64::from(pcm[2 * i - 2]);
            let now = f64::from(pcm[2 * i]);
            (prev < 0. && now >= 0.).then(|| (i - 1) as f64 - prev / (now - prev))
        })
        .collect::<Vec<_>>();
    assert!(crossings.len() > 32);
    48_000. * (crossings.len() - 1) as f64 / (crossings.last().unwrap() - crossings[0])
}

#[test]
fn cents_reach_the_rendered_pitch_and_survive_undo_redo_and_reopen() {
    use crate::harness::TempDir;
    let dir = TempDir::new("clip_cents");
    let (mut app, id) = tone_editor(&dir, 440.);
    let expected = 440. * 2.0_f64.powf(0.25 / 12.);
    assert!((measured_hz(&app) - 440.).abs() < 0.02);
    let history = app.studio().history().undo_len();
    app.drag_widget(device_dock::ID_CLIP_DOCK_PITCH_FINE, 0., -25.);
    app.tick();
    let hz = measured_hz(&app);
    assert!(
        (hz - expected).abs() < 0.02,
        "{hz} Hz instead of {expected} Hz"
    );
    assert_eq!(app.studio().clip_mix_props(id).pitch_semitones, 0.25);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert!((measured_hz(&app) - 440.).abs() < 0.02);
    app.dispatch(&[V2Action::Redo]);
    assert!((measured_hz(&app) - expected).abs() < 0.02);
    let folder = dir.child("reopen");
    app.dispatch(&[V2Action::SaveAs {
        folder: Some(folder.clone()),
    }]);
    assert!(app.pump_until(std::time::Duration::from_secs(4), |a| !a.vm().is_dirty));
    drop(app);
    let reopened = SilentE2eApp::open_folder(&folder).unwrap();
    assert!((measured_hz(&reopened) - expected).abs() < 0.02);
}

#[test]
fn transposing_an_audio_clip_preserves_its_existing_fine_tuning() {
    use purloom_core::ClipId;
    let (mut app, dock) = editor(ClipKindVm::Audio, 1280, 720);
    let id = ClipId(dock.clip_id);
    let mut mix = app.studio().clip_mix_props(id);
    mix.pitch_semitones = -1.25;
    mix.gain_db = -4.5;
    assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
    app.tick();
    app.wheel_at(dock.transpose_knob.center(), 0., 1.);
    app.tick();
    let mut edited = mix;
    edited.pitch_semitones = -0.25;
    assert_eq!(app.studio().clip_mix_props(id), edited);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().clip_mix_props(id), mix);
    app.dblclick_widget(device_dock::ID_CLIP_DOCK_PITCH_FINE);
    app.tick();
    edited.pitch_semitones = -1.;
    assert_eq!(app.studio().clip_mix_props(id), edited);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().clip_mix_props(id), mix);
}

#[test]
fn an_escaped_or_stale_cents_drag_never_leaks_into_a_later_edit() {
    use purloom_core::ClipId;
    use purloom_gfx::Point;
    use purloom_ui_core::{Key, Modifiers};
    for escape in [true, false] {
        let (mut app, dock) = editor(ClipKindVm::Audio, 960, 600);
        let id = ClipId(dock.clip_id);
        let other = app
            .vm()
            .clips
            .iter()
            .find(|c| c.id != id.0 && c.kind == ClipKindVm::Audio)
            .unwrap()
            .id;
        let history = app.studio().history().undo_len();
        let before = app.studio().clip_mix_props(id);
        let start = dock.pitch_fine_knob.center();
        let end = Point::new(start.x, start.y + 24.);
        app.drag_hold_from_to(start, end, Modifiers::default());
        assert_eq!(app.studio().clip_mix_props(id), before);
        if escape {
            app.press_key(Key::Escape, Modifiers::default());
        } else {
            app.dispatch(&[V2Action::SelectClip(other)]);
        }
        app.pointer_up(end);
        app.dispatch(&[V2Action::SelectClip(id.0)]);
        assert_eq!(app.studio().clip_mix_props(id), before);
        assert_eq!(app.studio().history().undo_len(), history);
        assert_eq!(app.workbench().clip_dock.extras(id.0).fine_pitch_cents, 0);
        app.click_widget(device_dock::ID_CLIP_DOCK_PITCH_FINE);
        app.press_key(Key::Down, Modifiers::default());
        app.tick();
        assert!((app.studio().clip_mix_props(id).pitch_semitones + 0.01).abs() < 0.0001);
    }
}

#[test]
fn fine_tuning_does_not_apply_to_midi_or_reset_unrelated_properties() {
    use purloom_core::ClipId;
    let (app, _) = editor(ClipKindVm::Midi, 960, 600);
    assert!(app
        .hit_stack()
        .get(device_dock::ID_CLIP_DOCK_PITCH_FINE)
        .is_none());
    let (mut app, dock) = editor(ClipKindVm::Audio, 960, 600);
    let id = ClipId(dock.clip_id);
    let mut mix = app.studio().clip_mix_props(id);
    mix.pitch_semitones = 47.75;
    mix.gain_db = -3.;
    mix.loop_enabled = true;
    assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
    app.tick();
    app.drag_widget(device_dock::ID_CLIP_DOCK_PITCH_FINE, 0., -48.);
    app.tick();
    let mut result = mix;
    result.pitch_semitones = 48.;
    assert_eq!(app.studio().clip_mix_props(id), result);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().clip_mix_props(id), mix);
}

#[test]
fn inspector_offset_reports_audio_frames_at_the_native_rate_not_musical_ticks() {
    use purloom_features::ControlPhase;
    use purloom_ui_core::WidgetId;
    let dir = crate::harness::TempDir::new("clip_offset");
    let (mut app, id) = tone_editor(&dir, 440.);
    app.dispatch(&[V2Action::SetClipProperties {
        clip_id: id.0,
        start_tick: None,
        length_ticks: None,
        source_offset_ticks: Some(12000),
        loop_enabled: None,
        loop_bars: None,
        gain_db: None,
        transpose: None,
        phase: ControlPhase::End,
    }]);
    let before = app.studio().edits();
    let offset = WidgetId::named("inspector.clip.source_offset");
    let stack = app.hit_stack();
    let hit = stack
        .get(offset)
        .expect("audio offset should explain frame units");
    assert_eq!(hit.sense, Sense::HOVER);
    app.hover_widget(offset);
    let hint = app.workbench().workspace.hover_hint.as_deref().unwrap();
    assert!(
        hint.contains("250 ms") && hint.contains("12000 帧") && hint.contains("48000 Hz"),
        "{hint}"
    );
    app.click_widget(offset);
    assert_eq!(app.studio().edits(), before);
    assert_eq!(app.studio().project().clips()[&id].source_offset, 12000);
    let (midi, _) = editor(ClipKindVm::Midi, 960, 600);
    assert!(midi.hit_stack().get(offset).is_none());
}
