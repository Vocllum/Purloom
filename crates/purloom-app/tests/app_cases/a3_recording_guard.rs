use super::*;

mod recording_history {
    use super::*;
    use purloom_app::{
        lifecycle::{project_file, NativeV2Dialogs},
        studio::RecordingPhase,
        V2Controller,
    };
    use purloom_core::{open_project, AssetStatus};
    use purloom_features::{snapshot::UnsavedChoice, V2Action};

    fn controller(rig: &mut Rig) -> V2Controller {
        let studio = std::mem::replace(&mut rig.studio, Studio::empty(Services::headless()));
        V2Controller::new(studio, None, true, Box::new(NativeV2Dialogs))
    }

    fn stop_then_step(mut rig: Rig, step: V2Action) {
        let mut app = controller(&mut rig);
        let before = app.studio().history().undo_len();
        app.dispatch_actions(&[V2Action::SelectTrack(rig.track.0), V2Action::ToggleRecord]);
        let port = rig.port();
        port.advance(BLOCK_NS);
        port.render(rig.block_frames() as usize);
        rig.deliver_seconds(1);
        app.poll_and_sync(rig.now + 0.125);
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Recording
        );

        app.dispatch_actions(&[V2Action::Stop, step]);
        assert!(
            app.studio().project().track(rig.track).is_some(),
            "{:?}",
            app.notices()
        );
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Stopping
        );
        assert_eq!(app.studio().history().undo_len(), before);
        assert!(app.notices().iter().any(|s| s.contains("录音")));
        rig.input
            .deliver(port.clock.now_ns(), rig.next_frame, rig.block_frames());
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        rig.until("the stopped take reached history", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let take = rig.finished().unwrap();
        assert_eq!(take.frames, 48_000);
        assert_eq!(rig.studio.history().undo_len(), before + 1);
        assert!(rig.studio.undo().changed);
        assert!(rig.studio.project().track(rig.track).is_some());
        assert!(rig.studio.project().clips().is_empty());
        assert!(rig.studio.redo().changed);
        rig.studio.request(Request::Save);
        rig.until("save after redo", |s| !s.jobs().saving);
        let folder = rig.temp.join("song");
        let reopened = open_project(&project_file(&folder)).unwrap();
        assert_eq!(reopened.asset_statuses[&take.asset], AssetStatus::Ok);
        let clip = &reopened.project.clips()[&take.clip];
        assert_eq!(
            (clip.track, clip.asset, clip.source_frames),
            (rig.track, take.asset, 48_000)
        );
        let asset = &reopened.project.assets()[&take.asset];
        let (_, pcm) = read_wav_f32(&folder.join(&asset.rel_path));
        assert_eq!(pcm.len(), 96_000);
        assert_eq!(max_abs_diff_from_ramp(&pcm, 0), 0.0);
    }

    #[test]
    fn stop_and_undo_must_not_remove_the_new_track_before_its_take_lands() {
        stop_then_step(Rig::open("a3-stop-undo", 48_000), V2Action::Undo);
    }

    #[test]
    fn stop_and_redo_must_not_reapply_an_earlier_track_deletion() {
        let mut rig = Rig::open("a3-stop-redo", 48_000);
        assert!(rig.studio.remove_tracks(&[rig.track]).changed);
        assert!(rig.studio.undo().changed && rig.studio.can_redo());
        rig.settle_audio();
        stop_then_step(rig, V2Action::Redo);
    }

    #[test]
    fn a_loop_take_blocks_direct_and_routed_history_until_finalization_finishes() {
        let mut rig = Rig::open("a3-loop-history", 48_000);
        let ctx = enable_loop_take_lanes(&mut rig);
        assert!(rig.studio.remove_tracks(&[rig.track]).changed);
        assert!(rig.studio.undo().changed);
        rig.settle_audio();
        assert!(rig.studio.can_undo() && rig.studio.can_redo());
        let check = |studio: &mut Studio| {
            let revision = studio.revision();
            for action in [AppAction::Undo, AppAction::Redo] {
                let result = studio.perform(action, ctx);
                assert!(!result.changed && result.message.is_some(), "{result:?}");
                assert!(!studio.can(action));
            }
            assert!(!studio.can_undo() && !studio.can_redo());
            assert!(!studio.undo().changed && !studio.redo().changed);
            assert_eq!(studio.revision(), revision);
        };
        rig.begin_take().unwrap();
        check(&mut rig.studio);
        rig.deliver_blocks(150);
        rig.align();
        check(&mut rig.studio);
        rig.studio.stop_recording().unwrap();
        rig.input.deliver(
            rig.port().clock.now_ns(),
            rig.next_frame,
            rig.block_frames(),
        );
        rig.poll();
        assert_eq!(
            rig.studio.recording_status().unwrap().phase,
            RecordingPhase::Finalizing
        );
        check(&mut rig.studio);
        rig.until("loop take finalized", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let take = rig.finished().unwrap();
        assert_eq!(take.frames, 72_000);
        assert_eq!(rig.studio.take_lanes(rig.track).len(), 2);
        assert!(rig.studio.perform(AppAction::Undo, ctx).changed);
        assert!(rig.studio.take_lanes(rig.track).is_empty());
        assert!(rig.studio.perform(AppAction::Redo, ctx).changed);
        assert_eq!(rig.studio.take_lanes(rig.track).len(), 2);
        assert_eq!(max_abs_diff_from_ramp(&rig.recorded_samples(&take), 0), 0.0);
    }

    #[test]
    fn delayed_plugin_consent_cannot_undo_a_track_under_a_new_recording() {
        use purloom_engine::{
            make_mock_descriptor, HostedPluginSlot, MockPluginBackend, PluginFormat,
        };

        let mut rig = Rig::open("a3-take-prompt", 48_000);
        let mut backend = MockPluginBackend::new();
        let desc = make_mock_descriptor(9, "test.recording-history", PluginFormat::Clap, 0);
        backend.register_plugin(desc.clone(), 1.0);
        let slot =
            HostedPluginSlot::instantiate(9, rig.track.0, 1, &mut backend, desc, rig.rate, 1024)
                .unwrap();
        rig.studio
            .attach_external_plugin_slot(rig.track, slot)
            .unwrap();
        rig.settle_audio();
        let mut app = controller(&mut rig);
        app.dispatch_actions(&[V2Action::Undo]);
        app.step(960, 600, 1.0, 0.016, &[], rig.now + 0.125);
        assert!(app.workbench().temporary_insert_prompt_visible());
        let generation = app.studio().generation();
        let route = InputRoute {
            device_id: INPUT_ID.to_owned(),
            channels: InputChannels::Stereo([0, 1]),
        };
        app.studio_mut()
            .start_recording(generation, rig.track, route)
            .unwrap();
        app.dispatch_actions(&[V2Action::AnswerUnsaved(UnsavedChoice::Discard)]);
        assert!(app.workbench().active_dialog.is_none());
        assert!(app.studio().project().track(rig.track).is_some());
        assert!(app.studio().external_plugin_monitor(9).is_some());
        assert!(app.studio().recording_status().is_some());
        app.dispatch_actions(&[V2Action::Undo]);
        assert!(app.workbench().active_dialog.is_none());
        assert!(app.notices().iter().any(|s| s.contains("录音")));
        assert!(app.studio_mut().cancel_recording());
    }
}

mod workbench_delete_source {
    use super::*;
    use purloom_app::{lifecycle::NativeV2Dialogs, studio::RecordingPhase, V2Controller};
    use purloom_features::{snapshot::UnsavedChoice, TrackKindVm, V2Action};

    fn setup() -> (Rig, V2Controller, TrackId) {
        let mut rig = Rig::open("a3-delete-source", 48_000);
        let studio = std::mem::replace(&mut rig.studio, Studio::empty(Services::headless()));
        let mut app = V2Controller::new(studio, None, true, Box::new(NativeV2Dialogs));
        app.dispatch_actions(&[V2Action::AddTrack {
            kind: TrackKindVm::Audio,
            name: Some("New input".into()),
        }]);
        let track = TrackId(app.vm().selected_track_id);
        assert_ne!(track, rig.track);
        assert_eq!(
            app.studio().project().track(track).unwrap().name,
            "New input"
        );
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        rig.settle_audio();
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        (rig, app, track)
    }

    fn capture(rig: &mut Rig, app: &mut V2Controller) {
        let port = rig.port();
        port.advance(BLOCK_NS);
        port.render(rig.block_frames() as usize);
        rig.deliver_blocks(12);
        app.studio_mut().poll(rig.now + 0.125);
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Recording
        );
    }

    fn refuse(app: &mut V2Controller, track: TrackId, phase: RecordingPhase) {
        let status = app.studio().recording_status().unwrap();
        assert_eq!((status.track, status.phase), (track, phase));
        let original = app.studio().project().snapshot();
        let revision = app.studio().revision();
        app.take_notices();
        app.dispatch_actions(&[
            V2Action::SelectTrack(track.0),
            V2Action::DeleteSelectedTrack,
        ]);
        assert!(
            app.studio().project().track(track).is_some(),
            "deleted the input in {phase:?}"
        );
        assert_eq!(app.studio().project(), &original);
        assert_eq!(app.studio().revision(), revision);
        assert_eq!(app.studio().recording_status(), Some(status));
        assert!(app.workbench().active_dialog.is_none());
        assert!(app.notices().iter().any(|s| s.contains("录音")));
    }

    fn finish(mut rig: Rig, mut app: V2Controller, track: TrackId) {
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        rig.until("source take delivered", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let take = rig.finished().unwrap();
        assert_eq!(rig.studio.project().clips()[&take.clip].track, track);
        assert_eq!(take.frames, rig.next_frame);
        let samples = rig.recorded_samples(&take);
        assert_eq!(samples.len() as u64, take.frames * 2);
        assert_eq!(max_abs_diff_from_ramp(&samples, 0), 0.0);
    }

    fn tail(rig: &Rig) {
        rig.input.deliver(
            rig.port().clock.now_ns(),
            rig.next_frame,
            rig.block_frames(),
        );
    }

    #[test]
    fn only_the_recording_source_is_protected_while_starting_and_recording() {
        let (mut rig, mut app, track) = setup();
        app.dispatch_actions(&[V2Action::ToggleRecord]);
        refuse(&mut app, track, RecordingPhase::Starting);
        capture(&mut rig, &mut app);
        refuse(&mut app, track, RecordingPhase::Recording);
        app.dispatch_actions(&[
            V2Action::SelectTrack(rig.track.0),
            V2Action::DeleteSelectedTrack,
        ]);
        assert!(app.studio().project().track(rig.track).is_none());
        app.dispatch_actions(&[V2Action::Stop]);
        tail(&rig);
        finish(rig, app, track);
    }

    #[test]
    fn source_survives_delete_before_the_last_callback_and_before_publish() {
        let (mut rig, mut app, track) = setup();
        app.dispatch_actions(&[V2Action::ToggleRecord]);
        capture(&mut rig, &mut app);
        app.dispatch_actions(&[V2Action::Stop]);
        refuse(&mut app, track, RecordingPhase::Stopping);
        tail(&rig);
        app.studio_mut().poll(rig.now + 0.25);
        refuse(&mut app, track, RecordingPhase::Finalizing);
        finish(rig, app, track);
    }

    #[test]
    fn an_older_insert_deletion_prompt_cannot_remove_a_new_recording() {
        use purloom_engine::{make_mock_descriptor, PluginFormat, WorkerPluginSpec};

        let (mut rig, mut app, track) = setup();
        let desc = make_mock_descriptor(91, "test.record.source", PluginFormat::Clap, 0);
        app.studio_mut()
            .set_plugin_worker_spec(&desc.stable_id, WorkerPluginSpec::Gain(0.5));
        app.studio_mut()
            .insert_external_plugin(91, track, desc)
            .unwrap();
        app.dispatch_actions(&[
            V2Action::SelectTrack(track.0),
            V2Action::DeleteSelectedTrack,
        ]);
        app.step(960, 600, 1.0, 0.016, &[], rig.now);
        assert!(app.workbench().temporary_insert_prompt_visible());
        let generation = app.studio().generation();
        let route = InputRoute {
            device_id: INPUT_ID.to_owned(),
            channels: InputChannels::Stereo([0, 1]),
        };
        app.studio_mut()
            .start_recording(generation, track, route)
            .unwrap();
        capture(&mut rig, &mut app);
        app.dispatch_actions(&[V2Action::AnswerUnsaved(UnsavedChoice::Discard)]);
        assert!(app.workbench().active_dialog.is_none());
        assert!(app.studio().project().track(track).is_some());
        assert!(app.studio().external_plugin_monitor(91).is_some());
        refuse(&mut app, track, RecordingPhase::Recording);
        app.dispatch_actions(&[V2Action::Stop]);
        tail(&rig);
        finish(rig, app, track);
    }
}

mod recording_clock_controls {
    use super::*;
    use purloom_app::{lifecycle::NativeV2Dialogs, studio::RecordingPhase, V2Controller};
    use purloom_features::V2Action;

    fn check_ordinary_take(tag: &str, action: V2Action, punch_out: bool) {
        let mut rig = Rig::open(tag, 48_000);
        rig.begin_take().unwrap();
        rig.deliver_seconds(1);
        rig.align();
        let before = rig.studio.history().undo_len();
        let marker = rig.studio.editor().play_start();
        let studio = std::mem::replace(&mut rig.studio, Studio::empty(Services::headless()));
        let mut app = V2Controller::new(studio, None, true, Box::new(NativeV2Dialogs));
        if punch_out {
            app.dispatch_actions(&[V2Action::ToggleRecord]);
            assert_eq!(
                app.studio().recording_status().unwrap().phase,
                RecordingPhase::Stopping
            );
        }
        let expected = app.studio().recording_status();
        app.dispatch_actions(&[action]);
        assert_eq!(
            app.studio().recording_status(),
            expected,
            "command discarded the take"
        );
        assert_eq!(app.studio().editor().play_start(), marker);
        assert!(!app.studio().editor().loop_enabled());
        assert!(app.studio().project().loop_range().is_none());
        assert_eq!(app.studio().history().undo_len(), before);
        assert!(app.notices().iter().any(|m| m.contains("录音")));
        if !punch_out {
            rig.deliver_blocks(20);
            app.dispatch_actions(&[V2Action::Stop]);
        }
        rig.input.deliver(
            rig.port().clock.now_ns(),
            rig.next_frame,
            rig.block_frames(),
        );
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        rig.until("take arrives after a protected transport edit", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let take = rig.finished().unwrap();
        assert_eq!(take.frames, if punch_out { 48_000 } else { 57_600 });
        assert_eq!(max_abs_diff_from_ramp(&rig.recorded_samples(&take), 0), 0.0);
        assert_eq!(rig.studio.history().undo_len(), before + 1);
        let mut app = V2Controller::new(rig.studio, None, true, Box::new(NativeV2Dialogs));
        app.dispatch_actions(&[
            V2Action::SetPlayheadTick(3_840.0),
            V2Action::LoopSelectedRange {
                start_tick: 0.0,
                end_tick: 3_840.0,
            },
        ]);
        assert_eq!(app.studio().editor().play_start(), Tick(3_840));
        assert_eq!(
            app.studio().project().loop_range(),
            Some(LoopRange {
                start: Tick(0),
                end: Tick(3_840)
            })
        );
        assert!(app.studio().editor().loop_enabled());
    }

    #[test]
    fn a_ruler_click_does_not_lose_the_playing_take() {
        check_ordinary_take("a3-clock-ruler", V2Action::SetPlayheadTick(3_840.), false);
    }

    #[test]
    fn a_ruler_click_just_after_punch_out_keeps_the_tail_while_playback_continues() {
        check_ordinary_take("a3-clock-punch", V2Action::SetPlayheadTick(3_840.), true);
    }

    #[test]
    fn enabling_the_loop_does_not_lose_an_ordinary_take() {
        check_ordinary_take("a3-clock-loop", V2Action::ToggleLoop, false);
    }

    #[test]
    fn looping_a_selection_neither_mutates_the_project_nor_loses_an_ordinary_take() {
        check_ordinary_take(
            "a3-clock-range",
            V2Action::LoopSelectedRange {
                start_tick: 0.0,
                end_tick: 3_840.0,
            },
            false,
        );
    }
}

mod recording_tempo_guard {
    use super::*;
    use purloom_app::{lifecycle::NativeV2Dialogs, studio::RecordingPhase, V2Controller};
    use purloom_core::{Meter, MeterMap, Tempo, TempoMap};
    use purloom_features::{ControlPhase, V2Action};

    fn check_take(rig: &mut Rig, undo: usize) {
        rig.until("the original take reached the timeline", |studio| {
            studio.recording_activity() == RecordingActivity::Idle
        });
        let take = rig.finished().expect("the original take survived");
        assert_eq!(take.frames, rig.next_frame);
        assert!(take.frames > 0 && !take.salvaged_on_fault);
        let placed = &rig.studio.project().clips()[&take.clip];
        assert_eq!(
            (placed.track, placed.asset, placed.start),
            (rig.track, take.asset, take.start)
        );
        let pcm = rig.recorded_samples(&take);
        assert_eq!(pcm.len(), 2 * take.frames as usize);
        assert_eq!(max_abs_diff_from_ramp(&pcm, 0), 0.0);
        assert_eq!(rig.studio.history().undo_len(), undo + 1);
    }

    fn v2_bpm_during_take(tag: &str, stop: bool) {
        let mut rig = Rig::open(tag, 48_000);
        let tempo_map = TempoMap::new(
            Tempo::from_bpm(117).unwrap(),
            &[(Tick(3_840), Tempo::from_bpm(128).unwrap())],
        )
        .unwrap();
        assert!(
            rig.studio
                .commit(Command::SetTempoMap { tempo_map })
                .changed
        );
        rig.settle_audio();
        rig.begin_take().unwrap();
        rig.deliver_blocks(40);
        rig.align();
        let studio = std::mem::replace(&mut rig.studio, Studio::empty(Services::headless()));
        let mut app = V2Controller::new(studio, None, true, Box::new(NativeV2Dialogs));
        if stop {
            app.dispatch_actions(&[V2Action::Stop]);
        }
        let target = app.studio().recording_status().unwrap();
        assert_eq!(
            target.phase,
            if stop {
                RecordingPhase::Stopping
            } else {
                RecordingPhase::Recording
            }
        );
        let saved = save_to_string(app.studio().project());
        let undo = app.studio().history().undo_len();
        let revision = app.studio().revision();
        for (bpm, phase) in [
            (117.0, ControlPhase::Begin),
            (138.5, ControlPhase::Update),
            (147.0, ControlPhase::End),
        ] {
            app.vm_mut().bpm = bpm;
            app.dispatch_actions(&[V2Action::SetBpm { bpm, phase }]);
            assert_eq!(app.studio().recording_status(), Some(target), "{phase:?}");
            assert_eq!(save_to_string(app.studio().project()), saved);
            assert_eq!(app.studio().history().undo_len(), undo);
            assert_eq!(app.studio().revision(), revision);
            assert_eq!(app.vm().bpm, 117.0);
            assert!(app
                .last_error()
                .is_some_and(|message| message.contains("录音")));
            if phase == ControlPhase::Begin {
                app.studio_mut()
                    .begin_edit_group()
                    .expect("a rejected BPM drag must not own the take's history group");
                app.studio_mut().end_edit_group().unwrap();
            }
        }
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        if !stop {
            rig.deliver_blocks(10);
            rig.studio.stop_recording().unwrap();
        }
        rig.input.deliver(
            rig.port().clock.now_ns(),
            rig.next_frame,
            rig.block_frames(),
        );
        check_take(&mut rig, undo);
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        app.dispatch_actions(&[V2Action::SetBpm {
            bpm: 147.0,
            phase: ControlPhase::End,
        }]);
        assert_eq!(
            app.studio().project().tempo_map().tempo_at(Tick(0)).bpm(),
            147.0
        );
        assert_eq!(app.studio().history().undo_len(), undo + 2);
    }

    #[test]
    fn v2_bpm_drag_does_not_drop_a_live_take_or_flatten_later_tempo_changes() {
        v2_bpm_during_take("a3-tempo-live", false);
    }

    #[test]
    fn v2_bpm_rejected_between_stop_and_the_last_input_callback() {
        v2_bpm_during_take("a3-tempo-stop", true);
    }

    #[test]
    fn a_direct_tempo_edit_is_refused_while_starting() {
        let mut rig = Rig::open("a3-tempo-transaction", 48_000);
        rig.begin_take().unwrap();
        let tempo_map = TempoMap::new(
            Tempo::from_bpm(120).unwrap(),
            &[(Tick(960), Tempo::from_bpm(146).unwrap())],
        )
        .unwrap();
        let before = save_to_string(rig.studio.project());
        let undo = rig.studio.history().undo_len();
        assert_eq!(
            rig.studio.recording_status().unwrap().phase,
            RecordingPhase::Starting
        );
        let applied = rig.studio.commit(Command::SetTempoMap { tempo_map });
        assert!(!applied.changed && applied.message.is_some_and(|m| m.contains("录音")));
        assert_eq!(save_to_string(rig.studio.project()), before);
        assert_eq!(rig.studio.history().undo_len(), undo);
        rig.deliver_blocks(40);
        rig.align();
        rig.end_take();
        check_take(&mut rig, undo);
    }

    #[test]
    fn a_nested_tempo_edit_is_refused_atomically_while_finalizing() {
        let mut rig = Rig::open("a3-tempo-transaction-final", 48_000);
        rig.begin_take().unwrap();
        rig.deliver_blocks(40);
        rig.align();
        let before = save_to_string(rig.studio.project());
        let undo = rig.studio.history().undo_len();
        let tempo_map = TempoMap::constant(Tempo::from_bpm(146).unwrap());
        rig.studio.stop_recording().unwrap();
        rig.input.deliver(
            rig.port().clock.now_ns(),
            rig.next_frame,
            rig.block_frames(),
        );
        rig.until("the take started finalizing", |s| {
            s.recording_status()
                .is_none_or(|st| st.phase == RecordingPhase::Finalizing)
        });
        let status = rig.studio.recording_status().unwrap();
        assert_eq!(status.phase, RecordingPhase::Finalizing);
        let applied = rig.studio.commit(Command::Batch(vec![
            Command::RenameTrack {
                id: rig.track,
                name: "Do not apply".into(),
            },
            Command::Batch(vec![Command::SetTempoMap { tempo_map }]),
        ]));
        assert!(!applied.changed && applied.message.is_some_and(|m| m.contains("录音")));
        assert_eq!(rig.studio.recording_status(), Some(status));
        assert_eq!(save_to_string(rig.studio.project()), before);
        assert_eq!(rig.studio.history().undo_len(), undo);
        check_take(&mut rig, undo);
    }

    #[test]
    fn meter_and_rename_are_not_tempo_edits() {
        let mut rig = Rig::open("a3-tempo-other", 48_000);
        rig.begin_take().unwrap();
        rig.deliver_blocks(40);
        rig.align();
        let undo = rig.studio.history().undo_len();
        let applied = rig.studio.commit(Command::Batch(vec![
            Command::RenameTrack {
                id: rig.track,
                name: "Vocal".into(),
            },
            Command::SetMeterMap {
                meter_map: MeterMap::constant(Meter::new(3, 4).unwrap()),
            },
        ]));
        assert!(applied.changed, "{applied:?}");
        assert_eq!(rig.studio.project().track(rig.track).unwrap().name, "Vocal");
        rig.deliver_blocks(10);
        rig.end_take();
        check_take(&mut rig, undo + 1);
    }
}

#[test]
fn recording_clock_protects_direct_transport_commands_before_the_first_poll() {
    use purloom_app::legacy_domain::views::ArrangementAction;
    let mut rig = Rig::open("a3-clock-direct", 48_000);
    let ctx = enable_loop_take_lanes(&mut rig);
    rig.studio.perform(AppAction::ToggleLoop, ctx);
    assert!(!rig.studio.editor().loop_enabled());
    rig.settle_audio();
    let marker = rig.studio.editor().play_start();
    rig.begin_take().unwrap();
    let status = rig.studio.recording_status().unwrap();
    assert!(!rig.studio.can(AppAction::ToggleLoop));
    let result = rig.studio.perform(AppAction::ToggleLoop, ctx);
    assert!(!result.changed && result.message.is_some());
    assert!(!rig.studio.editor().loop_enabled());
    let seek = rig
        .studio
        .apply(ArrangementAction::SetPlayStart { tick: 3_840. }, ctx);
    assert!(!seek.changed && seek.message.is_some());
    assert_eq!(rig.studio.editor().play_start(), marker);
    assert_eq!(rig.studio.recording_status(), Some(status));
    rig.deliver_blocks(50);
    rig.align();
    rig.end_take();
    let take = rig.finished().unwrap();
    assert_eq!(take.frames, 24_000);
    assert_eq!(max_abs_diff_from_ramp(&rig.recorded_samples(&take), 0), 0.0);
    assert!(rig.studio.can(AppAction::ToggleLoop));
}

mod recording_guard_commands {
    use super::*;
    fn check(tag: &str, action: impl FnOnce(&mut Rig)) {
        let mut rig = Rig::open(tag, 48_000);
        rig.studio.select_v2_track(rig.track);
        let rev = rig.studio.revision();
        rig.begin_take().unwrap();
        rig.deliver_blocks(25);
        rig.align();
        action(&mut rig);
        assert_eq!(rig.studio.revision(), rev);
        assert!(rig.studio.project().track(rig.track).is_some());
        assert!(rig.studio.recording_status().is_some());
        rig.end_take();
        let take = rig.finished().unwrap();
        assert_eq!(take.frames, 12_000);
        assert_eq!(max_abs_diff_from_ramp(&rig.recorded_samples(&take), 0), 0.0);
    }

    #[test]
    fn direct_removal_keeps_the_source() {
        check("a3-remove-direct", |rig| {
            let result = rig.studio.remove_tracks(&[rig.track]);
            assert!(!result.changed && result.message.is_some());
        });
    }

    #[test]
    fn nested_removal_is_rejected_as_a_unit() {
        check("a3-remove-batch", |rig| {
            let result = rig.studio.commit(Command::Batch(vec![
                Command::RenameTrack {
                    id: rig.track,
                    name: "Rejected".into(),
                },
                Command::Batch(vec![Command::RemoveTrack { id: rig.track }]),
            ]));
            assert!(!result.changed && result.message.is_some());
            assert_eq!(rig.studio.project().track(rig.track).unwrap().name, "Take");
        });
    }

    #[test]
    fn delete_selection_cannot_remove_a_recording_track() {
        check("a3-remove-action", |rig| {
            assert!(rig.studio.editor().selection().tracks.contains(&rig.track));
            assert!(!rig.studio.can(AppAction::DeleteSelection));
            let context = ViewContext {
                viewport: Viewport {
                    left: 0.,
                    scale: 0.05,
                },
                width_px: 1_200.,
                grid: GridMode {
                    adaptive: true,
                    step: 960,
                },
                mac: false,
            };
            let result = rig.studio.perform(AppAction::DeleteSelection, context);
            assert!(!result.changed && result.message.is_some());
        });
    }
}

#[test]
fn recording_clock_drawing_the_first_enabled_loop_cannot_drop_a_take() {
    use crate::studio_e2e_support::gestures::NONE;
    use purloom_app::legacy_domain::views::{ArrangementAction, DragPhase, LoopGrab};
    for enabled in [true, false] {
        let mut rig = Rig::open(
            if enabled {
                "a3-draw-loop-on"
            } else {
                "a3-draw-loop-off"
            },
            48_000,
        );
        let ctx = ViewContext {
            viewport: Viewport {
                left: 0.,
                scale: 0.05,
            },
            width_px: 1_200.,
            grid: GridMode {
                adaptive: true,
                step: 960,
            },
            mac: false,
        };
        if enabled {
            rig.studio.perform(AppAction::ToggleLoop, ctx);
        }
        assert_eq!(rig.studio.editor().loop_enabled(), enabled);
        assert!(rig.studio.project().loop_range().is_none());
        rig.begin_take().unwrap();
        rig.deliver_blocks(40);
        rig.align();
        let before = rig.studio.recording_status();
        let history = rig.studio.history().undo_len();
        for (phase, to_tick) in [
            (DragPhase::Begin, 0.),
            (DragPhase::Update, 1_920.),
            (DragPhase::End, 1_920.),
        ] {
            rig.studio.apply(
                ArrangementAction::Loop {
                    grab: LoopGrab::New,
                    phase,
                    from_tick: 0.,
                    to_tick,
                    modifiers: NONE,
                },
                ctx,
            );
        }
        assert_eq!(rig.studio.recording_status(), before);
        assert_eq!(rig.studio.project().loop_range().is_some(), !enabled);
        assert_eq!(
            rig.studio.history().undo_len(),
            history + usize::from(!enabled)
        );
        rig.end_take();
        let take = rig.finished().unwrap();
        assert_eq!(take.frames, 19_200);
        assert_eq!(max_abs_diff_from_ramp(&rig.recorded_samples(&take), 0), 0.0);
    }
}

mod recording_pdc {
    use super::*;
    use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
    use purloom_core::{EdgeFadeMode, EdgeFades};
    use purloom_engine::{make_mock_descriptor, HostedPluginSlot, MockPluginBackend, PluginFormat};

    const RATE: u32 = 48_000;
    const PULSE: usize = 1_024;
    const BLOCK: usize = 480;

    fn song(q: u32, marker: Tick) -> Rig {
        let mut rig = Rig::open("a3-monitor-record", RATE);
        rig.studio.commit(Command::SetEdgeFades(EdgeFades {
            length_us: 0,
            mode: EdgeFadeMode::OnDemand,
        }));
        let guide = TrackId(
            rig.studio
                .commit(Command::AddTrack {
                    name: "Dry guide".into(),
                })
                .changes
                .created[0],
        );
        let mut impulse = vec![0.0_f32; 2_400];
        impulse[PULSE] = 0.5;
        let wav = rig.temp.join("guide.wav");
        std::fs::write(
            &wav,
            encode_wav(&impulse, 1, RATE, OutputFormat::Float32, Dither::None).unwrap(),
        )
        .unwrap();
        let media = import_wav_into(&rig.temp.join("song"), &wav, rig.studio.project()).unwrap();
        assert!(rig.studio.commit(media.add_asset()).changed);
        let asset = *rig.studio.project().assets().keys().next().unwrap();
        assert!(
            rig.studio
                .commit(Command::AddClip {
                    track: guide,
                    asset,
                    start: marker,
                    source_offset: 0,
                    source_frames: impulse.len() as i64,
                })
                .changed
        );
        rig.settle_audio();
        if q != 0 {
            // The mock is silent. The measured delay is the mixer's real compensation of the dry guide.
            let mut backend = MockPluginBackend::new();
            let desc = make_mock_descriptor(98, "test.recording-latency", PluginFormat::Clap, q);
            backend.register_plugin(desc.clone(), 1.0);
            let slot =
                HostedPluginSlot::instantiate(98, rig.track.0, 1, &mut backend, desc, RATE, 1024)
                    .unwrap();
            rig.studio
                .attach_external_plugin_slot(rig.track, slot)
                .unwrap();
            rig.settle_audio();
        }
        let graph = rig.studio.graph_compile_summary().unwrap();
        assert_eq!(graph.total_pdc_latency_frames, q);
        assert_eq!(
            graph
                .tracks
                .iter()
                .find(|t| t.track == guide)
                .unwrap()
                .pdc_compensation_frames,
            q
        );
        rig.studio.set_play_start(marker.0 as f64);
        rig
    }

    fn take(q: u32, looping: bool) {
        let marker = if looping { Tick(0) } else { Tick(3_840) };
        let mut rig = song(q, marker);
        if looping {
            enable_loop_take_lanes(&mut rig);
            rig.settle_audio();
        }
        let port = rig.port();
        let generation = rig.studio.generation();
        rig.studio
            .start_recording(
                generation,
                rig.track,
                InputRoute {
                    device_id: INPUT_ID.to_owned(),
                    channels: InputChannels::Stereo([0, 1]),
                },
            )
            .unwrap();
        let blocks = if looping { 101 } else { 16 };
        let mut sent = Vec::new();
        let mut peaks = Vec::new();
        port.advance(BLOCK_NS);
        for block in 0..blocks {
            let pcm = port.render(BLOCK);
            let offset = sent.len();
            for (i, monitor) in pcm.chunks_exact(2).enumerate() {
                let at = block * BLOCK + i;
                let [left, right] = ramp_frame(at as u64);
                if monitor[0].abs() > 0.1 {
                    peaks.push(at);
                }
                // Ideal loopback: a marker from the actual speaker PCM, not an assumed delay.
                sent.extend([left + monitor[0], right]);
            }
            locked(&rig.input.capture).as_mut().unwrap().push(
                port.clock.now_ns(),
                &sent[offset..],
                |x| x,
            );
            port.advance(BLOCK_NS);
        }
        assert_eq!(
            peaks,
            [PULSE + q as usize],
            "the dry guide must actually be delayed"
        );
        rig.align();

        // The final input callback straddles Stop. Keep all 96 real frames up to Stop.
        let tail_started = port.clock.now_ns();
        port.advance(2 * MS);
        rig.studio.stop_recording().unwrap();
        let tail = blocks * BLOCK;
        rig.input.deliver(tail_started, tail as u64, BLOCK as u64);
        for i in tail..tail + 96 {
            sent.extend(ramp_frame(i as u64));
        }
        rig.until("aligned take finished", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let take = rig.finished().unwrap();
        let wav = rig.recorded_samples(&take);
        assert_eq!(take.start, marker);
        assert_eq!(
            wav.chunks_exact(2).position(|ch| ch[0].abs() > 0.1),
            Some(PULSE),
            "a recorded guide landed late by the monitor latency ({q} frames)"
        );
        assert_eq!(take.frames as usize, tail + 96 - q as usize);
        assert_eq!(
            &wav[..],
            &sent[2 * q as usize..],
            "leading trim or final input lost"
        );
        if looping {
            let project = rig.studio.project();
            let passes: Vec<_> = project
                .take_lanes()
                .values()
                .map(|lane| {
                    let clip = &project.clips()[&lane.source_clip.unwrap()];
                    (clip.source_offset, clip.source_frames)
                })
                .collect();
            assert_eq!(passes, [(0, 48_000), (48_000, 320)]);
        } else {
            let clip = &rig.studio.project().clips()[&take.clip];
            assert_eq!(
                (clip.start, clip.source_offset, clip.source_frames),
                (marker, 0, take.frames as i64)
            );
        }
    }

    #[test]
    fn a_nonzero_marker_with_no_plugin_delay_keeps_every_input_frame() {
        take(0, false);
    }

    #[test]
    fn monitor_latency_does_not_shift_a_take_or_cut_the_stop_tail() {
        take(256, false);
    }

    #[test]
    fn monitor_latency_can_exceed_the_first_output_block() {
        take(4096, false);
    }

    #[test]
    fn the_loop_uses_the_audible_start_once_and_not_again_on_wrap() {
        take(256, true);
    }

    fn punch(marker: Tick, q: u32, played: usize) {
        let mut rig = song(q, marker);
        let port = rig.port();
        rig.studio.perform(
            AppAction::PlayStop,
            crate::studio_e2e_support::gestures::ctx(),
        );
        port.advance(BLOCK_NS);
        for at in (0..played).step_by(BLOCK) {
            let n = (played - at).min(BLOCK);
            port.render(n);
            port.advance(n as u64 * 1_000_000_000 / u64::from(RATE));
        }
        rig.poll();
        assert!(rig.studio.audio().is_some_and(|a| a.playing));
        let generation = rig.studio.generation();
        rig.studio
            .start_recording(
                generation,
                rig.track,
                InputRoute {
                    device_id: INPUT_ID.to_owned(),
                    channels: InputChannels::Stereo([0, 1]),
                },
            )
            .unwrap();
        let mut sent = Vec::new();
        for _ in 0..12 {
            let offset = sent.len();
            sent.extend(port.render(BLOCK));
            locked(&rig.input.capture).as_mut().unwrap().push(
                port.clock.now_ns(),
                &sent[offset..],
                |x| x,
            );
            port.advance(BLOCK_NS);
        }
        let peak = |pcm: &[f32]| {
            pcm.chunks_exact(2)
                .position(|ch| ch[0].abs() > 0.1)
                .expect("audible guide")
        };
        assert_eq!(played + peak(&sent), PULSE + q as usize);
        rig.align();
        rig.end_take();
        let take = rig.finished().unwrap();
        let wav = rig.recorded_samples(&take);
        let project = rig.studio.project();
        let map = project.tempo_map().at_rate(RATE).unwrap();
        let clip = &project.clips()[&take.clip];
        let start = map.frame_at(marker);
        let heard = start + played as i64 - i64::from(q);
        assert_eq!(
            map.frame_at(clip.start) + peak(&wav) as i64,
            start + PULSE as i64,
            "clamping a negative tick must not shift the captured guide"
        );
        assert_eq!(map.frame_at(clip.start), heard.max(0));
        let trim = (-heard).max(0) as usize;
        assert_eq!(wav.len(), sent.len() - trim * 2);
        assert!(
            wav == sent[trim * 2..],
            "punch-in must trim only pre-project input"
        );
    }

    #[test]
    fn punch_at_zero_during_monitor_warmup_discards_only_negative_time() {
        punch(Tick(0), 4096, 480);
    }

    #[test]
    fn punch_during_monitor_warmup_preserves_valid_time_before_a_nonzero_marker() {
        // These offsets land on whole ticks at 120 BPM and whole nanoseconds at 48 kHz.
        punch(Tick(3_840), 4096, 471);
    }

    #[test]
    fn punch_after_monitor_warmup_keeps_the_full_performance() {
        punch(Tick(0), 4096, 4596);
        punch(Tick(0), 0, 600);
    }
}
