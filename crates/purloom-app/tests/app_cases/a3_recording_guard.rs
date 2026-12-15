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

    fn dag_controller(rig: &mut Rig) -> (V2Controller, std::path::PathBuf) {
        let config = rig.temp.join("settings");
        std::fs::create_dir(&config).unwrap();
        let runtime = purloom_app::v2_app::V2SettingsRuntime::in_directory(&config);
        runtime.persist_profile().unwrap();
        let mut app = controller(rig);
        app.set_settings_runtime(runtime);
        (app, config)
    }

    fn dag_preference_bytes(config: &std::path::Path) -> [Vec<u8>; 2] {
        ["preferences.json", "v2-settings.json"]
            .map(|name| std::fs::read(config.join(name)).unwrap())
    }

    fn refuse_dag_change(app: &mut V2Controller, config: &std::path::Path) {
        let old = dag_preference_bytes(config);
        let count = app.studio().dag_workers();
        let _ = app.take_notices();
        app.dispatch_actions(&[V2Action::CycleDagWorkers]);
        assert_eq!(app.studio().dag_workers(), count, "{:?}", app.notices());
        assert_eq!(dag_preference_bytes(config), old);
        assert!(
            app.notices().iter().any(|s| s.contains("并行")),
            "{:?}",
            app.notices()
        );
    }

    #[test]
    fn n3y_dag_cycle_keeps_the_entire_recording_and_changes_only_when_idle() {
        let mut rig = Rig::open("dag-recording", 48_000);
        let (mut app, config) = dag_controller(&mut rig);
        let port = rig.port();
        let original = port.out.telemetry();
        let rebuilds = port.live.borrow().stats().counters.rebuilds;

        app.dispatch_actions(&[V2Action::SelectTrack(rig.track.0), V2Action::ToggleRecord]);
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Starting
        );
        refuse_dag_change(&mut app, &config);
        port.advance(BLOCK_NS);
        port.render(rig.block_frames() as usize);
        rig.deliver_seconds(1);
        app.poll_and_sync(rig.now + 0.125);
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Recording
        );
        refuse_dag_change(&mut app, &config);

        app.dispatch_actions(&[V2Action::Stop]);
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Stopping
        );
        refuse_dag_change(&mut app, &config);
        rig.input
            .deliver(port.clock.now_ns(), rig.next_frame, rig.block_frames());
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        rig.until("DAG refusal preserves the full take", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let take = rig.finished().unwrap();
        assert_eq!(take.frames, 48_000);
        assert!(!take.salvaged_on_fault);
        assert_eq!(max_abs_diff_from_ramp(&rig.recorded_samples(&take), 0), 0.0);
        assert_eq!(port.live.borrow().stats().counters.rebuilds, rebuilds);
        assert!(Arc::ptr_eq(&port.out.telemetry(), &original));

        rig.settle_audio();
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        app.dispatch_actions(&[V2Action::CycleDagWorkers]);
        assert_eq!(app.studio().dag_workers(), 2, "{:?}", app.notices());
        let reloaded = purloom_app::v2_app::V2SettingsRuntime::in_directory(&config);
        assert_eq!(reloaded.profile.dag_workers, 2);
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        rig.settle_audio();
        assert_eq!(port.live.borrow().stats().counters.rebuilds, rebuilds + 1);
        assert!(!Arc::ptr_eq(&port.out.telemetry(), &original));
        assert_eq!(max_abs_diff_from_ramp(&rig.recorded_samples(&take), 0), 0.0);
    }

    #[test]
    fn n3y_dag_cycle_does_not_restart_an_armed_count_in() {
        let mut rig = Rig::open("dag-count-in", 48_000);
        rig.studio.request(Request::Save);
        rig.until("save the initial recording track", |s| !s.jobs().saving);
        assert!(!rig.studio.is_dirty());
        let (mut app, config) = dag_controller(&mut rig);
        let port = rig.port();
        port.allow_count_in.set(true);
        let original = port.out.telemetry();
        let before = app.studio().project().snapshot();
        let files = rig.files();
        app.dispatch_actions(&[
            V2Action::SelectTrack(rig.track.0),
            V2Action::TriggerCountInRecord { bars: 1 },
        ]);
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Starting
        );
        assert!(!original.is_playing());
        refuse_dag_change(&mut app, &config);
        let pcm = port.render(rig.block_frames() as usize);
        assert!(pcm.iter().any(|v| v.abs() > 0.01));
        rig.input
            .deliver(port.clock.now_ns(), 0, rig.block_frames());
        port.advance(BLOCK_NS);
        app.poll_and_sync(rig.now + 0.125);
        assert!(Arc::ptr_eq(&port.out.telemetry(), &original));
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Starting
        );
        assert!(!original.is_playing());
        app.dispatch_actions(&[V2Action::Stop]);
        assert_eq!(app.studio().recording_activity(), RecordingActivity::Idle);
        assert_eq!(app.studio().project(), &before);
        assert!(!app.studio().is_dirty());
        assert_eq!(rig.files(), files);
    }

    #[test]
    fn n3y_dag_cycle_does_not_rebuild_an_output_already_waiting_to_restart() {
        use purloom_app::PlaybackPort;
        let mut rig = Rig::open("dag-output-restart", 48_000);
        let (mut app, config) = dag_controller(&mut rig);
        let port = rig.port();
        let original = port.out.telemetry();
        assert!(app.studio_mut().restart_audio().message.is_none());
        assert!(port.live.borrow().restart_pending());
        refuse_dag_change(&mut app, &config);
        assert!(Arc::ptr_eq(&port.out.telemetry(), &original));
        assert!(port.live.borrow().restart_pending());
    }

    #[test]
    fn n3y_rebuild_cannot_cycle_dag_twice_before_the_new_output_opens() {
        use purloom_app::PlaybackPort;

        let mut rig = Rig::open("dag-reentry", 48_000);
        let (mut app, config) = dag_controller(&mut rig);
        let port = rig.port();
        let old = port.out.telemetry();
        let rebuilds = port.live.borrow().stats().counters.rebuilds;
        app.dispatch_actions(&[V2Action::CycleDagWorkers]);
        assert_eq!(app.studio().dag_workers(), 2);

        let pending = port.live.borrow().restart_pending();
        let status = port.live.borrow_mut().status();
        assert_eq!(status.rate, None);
        refuse_dag_change(&mut app, &config);
        assert!(pending);
        assert_eq!(status.state, PlaybackState::Rebuilding);
        assert!(Arc::ptr_eq(&port.out.telemetry(), &old));

        std::mem::swap(app.studio_mut(), &mut rig.studio);
        rig.settle_audio();
        assert_eq!(port.live.borrow().stats().counters.rebuilds, rebuilds + 1);
        assert!(!port.live.borrow().restart_pending());
        std::mem::swap(app.studio_mut(), &mut rig.studio);
        app.dispatch_actions(&[V2Action::CycleDagWorkers]);
        assert_eq!(app.studio().dag_workers(), 4);
        assert_eq!(
            purloom_app::v2_app::V2SettingsRuntime::in_directory(&config)
                .profile
                .dag_workers,
            4
        );
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum AutomationFinish {
        Release,
        Escape,
        OutputFaultAndCaptureLoss,
    }

    fn verify_take_while_holding_automation(looped: bool, finish: AutomationFinish) {
        let escape = finish != AutomationFinish::Release;
        let lost = finish == AutomationFinish::OutputFaultAndCaptureLoss;
        use purloom_features::{arranger::ID_AUTO_LANE_BASE, ControlPhase};
        use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton};

        let mut rig = Rig::open("mpe-escape-take-boundary", 48_000);
        if looped {
            enable_loop_take_lanes(&mut rig);
            rig.settle_audio();
        }
        let mut app = controller(&mut rig);
        app.dispatch_actions(&[
            V2Action::SelectTrack(rig.track.0),
            V2Action::ToggleTrackAutomation(rig.track.0),
            V2Action::ToggleRecord,
        ]);
        let before = app.studio().history().undo_len();
        let original_lanes = app.studio().project().lanes().clone();
        let port = rig.port();
        port.advance(BLOCK_NS);
        port.render(rig.block_frames() as usize);
        rig.deliver_blocks(if looped { 150 } else { 100 });
        let mut now = rig.now + 0.125;
        app.step_logical(1280, 800, 1., 0.016, &[], now);
        assert_eq!(
            app.studio().recording_status().unwrap().phase,
            RecordingPhase::Recording
        );
        let id = ID_AUTO_LANE_BASE.child(rig.track.0);
        let hits = app.workbench().hit_stack();
        let rect = hits.get(id).expect("armed track automation lane").rect;
        let origin = purloom_gfx::Point::new(rect.x + 32., rect.center().y);
        let moved = purloom_gfx::Point::new(origin.x + 36., origin.y - 5.);
        now += 0.125;
        let begin = app.step_logical(
            1280,
            800,
            1.,
            0.016,
            &[
                InputEvent::PointerDown {
                    pos: origin,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time: 0.1,
                },
                InputEvent::PointerMove {
                    pos: moved,
                    time: 0.2,
                },
            ],
            now,
        );
        assert!(begin.frame.actions.iter().any(|action| matches!(
            action, V2Action::SetTrackAutoPoint{track_id,phase:ControlPhase::Begin,..} if *track_id==rig.track.0
        )), "{:?}", begin.frame.actions);

        if lost {
            port.out.emit(purloom_app::BackendEvent::Lost);
        } else {
            app.dispatch_actions(&[V2Action::ToggleRecord]);
            assert_eq!(
                app.studio().recording_status().unwrap().phase,
                RecordingPhase::Stopping
            );
            rig.input
                .deliver(port.clock.now_ns(), rig.next_frame, rig.block_frames());
        }
        let allow_finalize = Instant::now() + Duration::from_millis(900);
        while app.studio().recording_activity() != RecordingActivity::Idle
            && Instant::now() < allow_finalize
        {
            now += 0.125;
            app.poll_and_sync(now);
            thread::sleep(Duration::from_millis(2));
        }
        let before_finish = app.studio().recording_activity();
        let (event, expected_phase) = if lost {
            (InputEvent::PointerCancel, ControlPhase::Cancel)
        } else if escape {
            (
                InputEvent::Key {
                    key: Key::Escape,
                    mods: Modifiers::default(),
                },
                ControlPhase::Cancel,
            )
        } else {
            (
                InputEvent::PointerUp {
                    pos: moved,
                    button: PointerButton::Primary,
                    time: 0.3,
                },
                ControlPhase::End,
            )
        };
        now += 0.125;
        let stop = app.step_logical(1280, 800, 1., 0.016, &[event], now);
        assert!(stop.frame.actions.iter().any(|action| matches!(
            action, V2Action::SetTrackAutoPoint{track_id, phase,..} if *track_id==rig.track.0 && *phase == expected_phase
        )), "{:?}", stop.frame.actions);
        let finished_lanes = app.studio().project().lanes().clone();
        assert_eq!(finished_lanes == original_lanes, escape);

        let deadline = Instant::now() + WATCHDOG;
        while app.studio().recording_activity() != RecordingActivity::Idle {
            now += 0.125;
            assert!(
                Instant::now() < deadline,
                "take stuck behind the finished gesture"
            );
            app.poll_and_sync(now);
            thread::sleep(Duration::from_millis(2));
        }
        let project = app.studio().project();
        assert_eq!(
            project.assets().len(),
            1,
            "take lost: {before_finish:?}; {:?}",
            app.notices()
        );
        if lost {
            assert!(
                app.notices()
                    .iter()
                    .any(|s| s.contains("录音在故障处中断，已保留前半段录音")),
                "{:?}",
                app.notices()
            );
        }
        let asset = project.assets().values().next().unwrap();
        let (spec, pcm) = read_wav_f32(&rig.temp.join("song").join(&asset.rel_path));
        assert_eq!((spec.sample_rate, spec.channels), (48_000, 2));
        assert_eq!(pcm.len() as u64, rig.next_frame * 2, "take truncated");
        assert_eq!(max_abs_diff_from_ramp(&pcm, 0), 0.0);
        assert_eq!(
            app.studio().take_lanes(rig.track).len(),
            if looped { 2 } else { 0 }
        );
        assert_eq!(
            app.studio().history().undo_len(),
            before + 1 + usize::from(!escape)
        );
        app.dispatch_actions(&[V2Action::Undo]);
        assert!(app.studio().project().assets().is_empty());
        assert!(app.studio().project().track(rig.track).is_some());
        assert_eq!(app.studio().project().lanes(), &finished_lanes);
        assert!(app.studio().take_lanes(rig.track).is_empty());
        if !escape {
            app.dispatch_actions(&[V2Action::Undo]);
            assert_eq!(app.studio().project().lanes(), &original_lanes);
            app.dispatch_actions(&[V2Action::Redo]);
            assert_eq!(app.studio().project().lanes(), &finished_lanes);
            assert!(app.studio().project().assets().is_empty());
        }
        app.dispatch_actions(&[V2Action::Redo]);
        assert_eq!(app.studio().project().assets().len(), 1);
        assert_eq!(
            app.studio().take_lanes(rig.track).len(),
            if looped { 2 } else { 0 }
        );
    }

    #[test]
    fn ui_automation_lost_capture_preserves_pcm_salvaged_after_output_fault() {
        verify_take_while_holding_automation(false, AutomationFinish::OutputFaultAndCaptureLoss);
    }

    #[test]
    fn ui_automation_escape_does_not_undo_a_finished_ordinary_take() {
        verify_take_while_holding_automation(false, AutomationFinish::Escape);
    }

    #[test]
    fn ui_automation_escape_does_not_discard_a_waiting_loop_take() {
        verify_take_while_holding_automation(true, AutomationFinish::Escape);
    }

    #[test]
    fn ui_automation_release_commits_a_distinct_history_item_before_a_recording() {
        verify_take_while_holding_automation(false, AutomationFinish::Release);
    }

    #[test]
    fn ui_automation_release_does_not_nest_a_loop_take_group() {
        verify_take_while_holding_automation(true, AutomationFinish::Release);
    }

    fn finish_track_auto_as_touch_playback_starts(cancel: bool) {
        use purloom_app::studio::AutoWriteMode;
        use purloom_features::{arranger::ID_AUTO_LANE_BASE, ControlPhase};
        use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton};

        let mut rig = Rig::open("arranger-touch-play-drag", 48_000);
        let mut app = controller(&mut rig);
        app.dispatch_actions(&[
            V2Action::SelectTrack(rig.track.0),
            V2Action::ToggleTrackAutomation(rig.track.0),
        ]);
        app.set_auto_write_mode(AutoWriteMode::Touch);
        let mut now = rig.now + 0.125;
        app.step_logical(1280, 800, 1., 0.016, &[], now);
        assert_eq!(app.auto_write_mode(), AutoWriteMode::Touch);
        assert!(app.studio().automation_write_enabled());
        assert!(!app.vm().playing);

        let before = app.studio().project().lanes().clone();
        let history = app.studio().history().undo_len();
        let lane = app
            .workbench()
            .hit_stack()
            .get(ID_AUTO_LANE_BASE.child(rig.track.0))
            .expect("arranger automation lane")
            .rect;
        let from = purloom_gfx::Point::new(lane.x + 32., lane.center().y);
        let to = purloom_gfx::Point::new(from.x + 36., from.y - 5.);
        now += 0.125;
        let begin = app.step_logical(
            1280,
            800,
            1.,
            0.016,
            &[
                InputEvent::PointerDown {
                    pos: from,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time: 0.1,
                },
                InputEvent::PointerMove { pos: to, time: 0.2 },
            ],
            now,
        );
        let phase_is = |expect, action: &V2Action| {
            matches!(action, V2Action::SetTrackAutoPoint { track_id, phase, .. }
                if *track_id == rig.track.0 && *phase == expect)
        };
        assert!(begin
            .frame
            .actions
            .iter()
            .any(|a| phase_is(ControlPhase::Begin, a)));
        assert!(begin
            .frame
            .actions
            .iter()
            .any(|a| phase_is(ControlPhase::Update, a)));
        assert!(app.studio().history().has_open_group());
        assert!(!app.vm().playing);
        let held = app.studio().project().lanes().clone();
        assert_ne!(held, before);

        let (finish, phase) = if cancel {
            (InputEvent::PointerCancel, ControlPhase::Cancel)
        } else {
            (
                InputEvent::PointerUp {
                    pos: to,
                    button: PointerButton::Primary,
                    time: 0.3,
                },
                ControlPhase::End,
            )
        };
        now += 0.125;
        let finished = app.step_logical(
            1280,
            800,
            1.,
            0.016,
            &[
                InputEvent::Key {
                    key: Key::Space,
                    mods: Modifiers::default(),
                },
                finish,
            ],
            now,
        );
        let actions = &finished.frame.actions;
        let play = actions
            .iter()
            .position(|a| matches!(a, V2Action::TogglePlay));
        let end = actions.iter().position(|a| phase_is(phase, a));
        assert!(
            matches!((play, end), (Some(play), Some(end)) if play < end),
            "{actions:?}"
        );
        assert!(app.vm().playing, "{:?}", app.notices());
        assert!(
            !app.studio().history().has_open_group(),
            "{phase:?} left the edit group open"
        );
        let expected = if cancel { &before } else { &held };
        assert_eq!(app.studio().project().lanes(), expected);
        assert_eq!(
            app.studio().history().undo_len(),
            history + usize::from(!cancel)
        );

        let port = rig.port();
        port.advance(BLOCK_NS);
        port.render(rig.block_frames() as usize);
        assert!(port.out.telemetry().is_playing());
        app.dispatch_actions(&[V2Action::Stop]);
        assert_eq!(app.studio().project().lanes(), expected);
        assert_eq!(
            app.studio().history().undo_len(),
            history + usize::from(!cancel)
        );
        if !cancel {
            app.dispatch_actions(&[V2Action::Undo]);
            assert_eq!(app.studio().project().lanes(), &before);
        }
    }

    #[test]
    fn arranger_touch_play_and_pointer_cancel_close_the_stopped_automation_group() {
        finish_track_auto_as_touch_playback_starts(true);
    }

    #[test]
    fn arranger_touch_play_and_pointer_release_commit_the_stopped_automation_group_once() {
        finish_track_auto_as_touch_playback_starts(false);
    }

    fn stop_live_arranger_touch(
        expected: Option<&[purloom_core::LanePoint]>,
    ) -> Vec<purloom_core::LanePoint> {
        use purloom_app::studio::AutoWriteMode;
        use purloom_core::Target;
        use purloom_features::{arranger::ID_AUTO_LANE_BASE, ControlPhase};
        use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton};

        let mut rig = Rig::open("arranger-touch-stop-with-tail", 48_000);
        let mut app = controller(&mut rig);
        let port = rig.port();
        let step = |app: &mut V2Controller, events: &[InputEvent], now| {
            app.step_logical(1280, 800, 1., 0.016, events, now)
        };
        app.dispatch_actions(&[
            V2Action::SelectTrack(rig.track.0),
            V2Action::ToggleTrackAutomation(rig.track.0),
        ]);
        app.set_auto_write_mode(AutoWriteMode::Touch);
        app.dispatch_actions(&[V2Action::TogglePlay]);
        port.advance(BLOCK_NS);
        port.render(rig.block_frames() as usize);
        let mut now = rig.now + 0.125;
        step(&mut app, &[], now);
        assert!(port.out.telemetry().is_playing() && app.vm().playing);
        assert_eq!(app.auto_write_mode(), AutoWriteMode::Touch);
        assert!(app.studio().automation_write_enabled());
        let target = Target::Gain(rig.track);
        let points = |app: &V2Controller| {
            app.studio()
                .project()
                .lanes_of_target(&target)
                .flat_map(|lane| lane.points().iter().copied())
                .collect::<Vec<_>>()
        };
        let history = app.studio().history().undo_len();
        let before = points(&app);
        assert!(before.is_empty());

        let lane = app
            .workbench()
            .hit_stack()
            .get(ID_AUTO_LANE_BASE.child(rig.track.0))
            .expect("arranger automation lane")
            .rect;
        let from = purloom_gfx::Point::new(lane.x + 32., lane.center().y);
        let to = purloom_gfx::Point::new(from.x + 36., from.y - 5.);
        let late = purloom_gfx::Point::new(lane.x + lane.width * 0.72, lane.center().y + 7.);
        now += 0.125;
        let drag = step(
            &mut app,
            &[
                InputEvent::PointerDown {
                    pos: from,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time: 0.1,
                },
                InputEvent::PointerMove { pos: to, time: 0.2 },
            ],
            now,
        );
        let point_at_phase = |action: &V2Action, expected| match action {
            V2Action::SetTrackAutoPoint {
                track_id,
                tick,
                phase,
                ..
            } if *track_id == rig.track.0 && *phase == expected => Some(Tick(tick.round() as i64)),
            _ => None,
        };
        assert!(drag
            .frame
            .actions
            .iter()
            .any(|a| point_at_phase(a, ControlPhase::Begin).is_some()));
        let live_tick = drag
            .frame
            .actions
            .iter()
            .find_map(|a| point_at_phase(a, ControlPhase::Update))
            .unwrap();
        assert_eq!(points(&app), before);
        assert_eq!(app.studio().history().undo_len(), history);
        assert!(!app.studio().history().has_open_group());

        let mut events = vec![InputEvent::Key {
            key: Key::Space,
            mods: Modifiers::default(),
        }];
        if expected.is_some() {
            events.extend([
                InputEvent::PointerMove {
                    pos: late,
                    time: 0.3,
                },
                InputEvent::PointerUp {
                    pos: late,
                    button: PointerButton::Primary,
                    time: 0.4,
                },
            ]);
        }
        port.advance(BLOCK_NS);
        port.render(rig.block_frames() as usize);
        now += 0.125;
        let stop = step(&mut app, &events, now);
        let actions = &stop.frame.actions;
        let toggle = actions
            .iter()
            .position(|a| matches!(a, V2Action::TogglePlay))
            .expect("Space toggles play");
        assert!(!app.vm().playing, "{:?}", app.notices());
        if let Some(control) = expected {
            let tail = actions
                .iter()
                .enumerate()
                .find_map(|(i, a)| point_at_phase(a, ControlPhase::Update).map(|t| (i, t)));
            let release = actions
                .iter()
                .position(|a| point_at_phase(a, ControlPhase::End).is_some());
            assert!(
                matches!((tail, release), (Some((i, tick)), Some(end))
                if toggle < i && i < end && tick.0 > live_tick.0 + purloom_core::PPQ / 4),
                "{actions:?}"
            );
            let late_tick = tail.unwrap().1;
            assert!(control.iter().all(|p| p.tick != late_tick));
            assert_eq!(
                points(&app),
                control,
                "a static point escaped at {late_tick:?}"
            );
        }
        let after = points(&app);
        assert!(
            after.len() >= 2,
            "stopping lost the live take: {:?}",
            app.notices()
        );
        assert!(!app.studio().history().has_open_group());
        assert_eq!(app.studio().history().undo_len(), history + 1);
        app.dispatch_actions(&[V2Action::Undo]);
        assert_eq!(points(&app), before);
        assert_eq!(app.studio().history().undo_len(), history);
        app.dispatch_actions(&[V2Action::Redo]);
        assert_eq!(points(&app), after);
        assert_eq!(app.studio().history().undo_len(), history + 1);
        after
    }

    #[test]
    fn arranger_touch_stop_and_pointer_tail_preserve_only_the_live_take() {
        let stopped = stop_live_arranger_touch(None);
        stop_live_arranger_touch(Some(&stopped));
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
        song_with_input_rate(q, marker, RATE)
    }

    fn song_with_input_rate(q: u32, marker: Tick, input_rate: u32) -> Rig {
        let mut rig = Rig::open_at_rates("a3-monitor-record", input_rate, RATE);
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

    fn ready_counter(rig: &mut Rig) -> SimPlaybackPort {
        use purloom_app::PlaybackPort;
        let port = rig.port();
        port.allow_count_in.set(true);
        // Compilation can finish before the output has consumed both queued graphs.
        for _ in 0..6 {
            if port.live.borrow().can_count_in() {
                return port;
            }
            port.advance(BLOCK_NS);
            port.render(BLOCK);
            rig.poll();
        }
        assert!(port.live.borrow().can_count_in(), "output still settling");
        port
    }

    #[test]
    fn counted_mixed_rate_take_survives_replay_and_wav_delivery_without_click_or_drift() {
        use crate::{export_job_common, studio_e2e_support::gestures::ctx};
        use purloom_core::{AssetStatus, Meter, MeterMap, Tempo, TempoMap, TrackMix};
        use purloom_engine::{ExportRange, ExportRate};

        // One mic at 44.1 kHz and 48 kHz monitors. At the marker, 4/4 @ 120
        // becomes 7/8 @ 123. The one-bar count is neither a whole block nor
        // an integer number of input samples. N+Q ends exactly at a callback cut.
        const INPUT: usize = 44_100;
        const MIC_BLOCK: usize = 441;
        const Q: usize = 4096;
        const ENTRY: usize = 7 * 60 * 48_000 / (123 * 2) + Q;
        const BLOCKS: usize = 1350;
        const SPACING: usize = 11;
        let marker = Tick(3_840);
        let mut rig = song_with_input_rate(Q as u32, marker, INPUT as u32);
        let guide = rig.studio.project().clips().values().next().unwrap().track;
        let tempo_map = TempoMap::new(
            Tempo::from_bpm(120).unwrap(),
            &[(marker, Tempo::from_bpm(123).unwrap())],
        )
        .unwrap();
        let meter_map = MeterMap::new(&[
            (Tick(0), Meter::COMMON),
            (marker, Meter::new(7, 8).unwrap()),
        ])
        .unwrap();
        assert!(
            rig.studio
                .commit(Command::SetTempoMap { tempo_map })
                .changed
        );
        assert!(
            rig.studio
                .commit(Command::SetMeterMap { meter_map })
                .changed
        );
        assert!(rig.studio.set_metronome_enabled(true).changed);
        rig.settle_audio();
        assert_eq!(
            rig.studio
                .graph_compile_summary()
                .unwrap()
                .total_pdc_latency_frames,
            Q as u32
        );
        let port = ready_counter(&mut rig);
        let generation = rig.studio.generation();
        rig.studio
            .start_count_in_recording(
                generation,
                rig.track,
                InputRoute {
                    device_id: INPUT_ID.to_owned(),
                    channels: InputChannels::Stereo([0, 1]),
                },
                1,
            )
            .unwrap();

        let native = |frame: usize| (frame * MIC_BLOCK).div_ceil(BLOCK);
        let first = native(ENTRY);
        let last = BLOCKS * MIC_BLOCK + 89; // 2 ms into the final callback: ceil(88.2).
        let mut mic = vec![0.0_f32; 2 * (BLOCKS + 1) * MIC_BLOCK];
        mic[..first * 2].fill(0.125);
        mic[last * 2 - 1] = 0.25;
        mic[last * 2..].fill(-0.125);
        let mut heard = None;
        let mut counts: Vec<usize> = Vec::new();
        assert_eq!(ENTRY % BLOCK, 127);
        for i in 0..BLOCKS {
            let t = port.clock.now_ns();
            let split = if i % 2 == 0 || i == ENTRY / BLOCK {
                127
            } else {
                293
            };
            let mut monitor = port.render(split);
            port.advance(split as u64 * 1_000_000_000 / u64::from(RATE));
            monitor.extend(port.render(BLOCK - split));
            port.clock.set(t + BLOCK_NS);
            for (j, frame) in monitor.chunks_exact(2).enumerate() {
                let at = i * BLOCK + j;
                if at < ENTRY
                    && frame[0].abs() > 1e-5
                    && counts.last().is_none_or(|&prev| at - prev > 2048)
                {
                    counts.push(at);
                }
                if frame[0] > 0.25 {
                    // A transducer responds to the actual monitored guide. A second, opposite
                    // polarity pulse comes from the other channel eleven native seconds later.
                    assert!(heard.replace(at).is_none());
                    let hit = native(at);
                    mic[2 * hit] = 0.625;
                    mic[2 * (hit + SPACING * INPUT) + 1] = -0.5;
                }
            }
            let split = if i % 2 == 0 { 173 } else { 257 };
            {
                let mut guard = locked(&rig.input.capture);
                let input = guard.as_mut().unwrap();
                let block = &mic[2 * i * MIC_BLOCK..2 * (i + 1) * MIC_BLOCK];
                input.push(t, &block[..2 * split], |x| x);
                input.push(
                    t + split as u64 * 1_000_000_000 / INPUT as u64,
                    &block[2 * split..],
                    |x| x,
                );
            }
            if i % 13 == 0 {
                rig.poll();
            }
            thread::sleep(BLOCK_PACE);
        }
        assert_eq!(
            counts,
            (0..7)
                .map(|b| Q + b * 60 * 48_000 / (123 * 2))
                .collect::<Vec<_>>()
        );
        assert_eq!(heard, Some(ENTRY + PULSE));
        let tail = port.clock.now_ns();
        port.advance(2 * MS);
        rig.studio.stop_recording().unwrap();
        locked(&rig.input.capture).as_mut().unwrap().push(
            tail,
            &mic[2 * BLOCKS * MIC_BLOCK..],
            |x| x,
        );
        rig.until("mixed-rate take committed", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
        let take = rig.finished().unwrap();
        assert_eq!((take.start, take.frames), (marker, (last - first) as u64));
        assert!(!take.salvaged_on_fault);
        let raw = rig.recorded_samples(&take);
        assert!(
            raw == mic[2 * first..2 * last],
            "wrong 44.1 kHz preroll trim, mic channel or stop tail"
        );

        // Remove the temporary latency probe; mute the guide so it cannot mask a lost take.
        rig.studio.perform(AppAction::PlayStop, ctx());
        port.render(1024);
        assert!(rig.studio.remove_external_plugin(98));
        assert!(
            rig.studio
                .commit(Command::SetTrackMix {
                    id: guide,
                    mix: TrackMix {
                        mute: true,
                        ..TrackMix::default()
                    }
                })
                .changed
        );
        rig.studio.request(Request::Save);
        rig.until("save two-channel take", |s| !s.jobs().saving);
        assert!(!rig.studio.is_dirty());
        drop(port);
        let mut services = Services::headless();
        services.playback = Some(SimPlaybackPort::factory(RATE, Rc::clone(&rig.playback)));
        rig.studio = Studio::open_folder(&rig.temp.join("song"), services).unwrap();
        rig.settle_audio();
        assert_eq!(
            rig.studio.statuses().get(&take.asset),
            Some(&AssetStatus::Ok)
        );
        assert!(rig.studio.metronome_enabled());
        let clip = &rig.studio.project().clips()[&take.clip];
        assert_eq!(
            (clip.start, clip.source_offset, clip.source_frames),
            (marker, 0, take.frames as i64)
        );
        let frames = 23 * 60 * RATE as usize / 123;
        rig.studio.set_play_start(marker.0 as f64);
        rig.studio.perform(AppAction::PlayStop, ctx());
        let replay = rig.port();
        let mut live = Vec::with_capacity(frames * 2);
        for offset in (0..frames).step_by(BLOCK) {
            live.extend(replay.render(BLOCK.min(frames - offset)));
            replay.advance(BLOCK_NS);
        }
        assert!(
            live[..256].iter().any(|x| x.abs() > 0.005),
            "monitor click missing"
        );
        rig.studio.perform(AppAction::PlayStop, ctx());
        replay.render(1024);

        let dest = rig.temp.join("delivery.wav");
        let mut request = export_job_common::request(dest.clone());
        request.rate = ExportRate::Hz(RATE);
        request.format = OutputFormat::Float32;
        request.range = ExportRange::Ticks(marker..Tick(marker.0 + 23 * 960));
        let job = rig.studio.start_export(request);
        assert!(job.message.is_none(), "{job:?}");
        rig.until("deliver counted take", |s| s.jobs().export.is_none());
        let events = rig.studio.take_events();
        assert!(events.iter().any(|e|matches!(e,StudioEvent::ExportFinished(r) if r.frames==frames as u64 && r.rate==RATE && r.audible_errors==0)),"{events:?}");
        let (spec, mix) = read_wav_f32(&dest);
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.frames),
            (2, RATE, frames as u64)
        );
        assert!(
            mix[..256].iter().all(|x| x.abs() < 1e-5),
            "click leaked into delivery"
        );
        assert!(
            mix[2 * RATE as usize..2 * 10 * RATE as usize]
                .iter()
                .all(|x| x.abs() < 1e-6),
            "monitor click or stale audio in the silent middle"
        );
        let peaks = |pcm: &[f32]| {
            let [a, b] = [0_usize, 1].map(|ch| {
                pcm.chunks_exact(2)
                    .enumerate()
                    .max_by(|(_, x), (_, y)| x[ch].abs().total_cmp(&y[ch].abs()))
                    .unwrap()
                    .0
            });
            assert!(pcm[2 * a] > 0.3 && pcm[2 * b + 1] < -0.2);
            assert!(
                a.abs_diff(PULSE) <= 1,
                "guide at {PULSE}, recorded peak at {a}"
            );
            assert_eq!(b, a + SPACING * RATE as usize);
            (a, b)
        };
        assert_eq!(peaks(&live), peaks(&mix));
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

    mod count_in {
        use super::*;
        use purloom_app::{lifecycle::project_file, BackendEvent, REOPEN_INTERVAL_NS};
        use purloom_core::{open_project, AssetStatus, Tempo, TempoMap};

        fn start(rig: &mut Rig, bars: u8) -> SimPlaybackPort {
            let port = ready_counter(rig);
            let generation = rig.studio.generation();
            let route = InputRoute {
                device_id: INPUT_ID.to_owned(),
                channels: InputChannels::Stereo([0, 1]),
            };
            rig.studio
                .start_count_in_recording(generation, rig.track, route, bars)
                .unwrap();
            port
        }

        #[test]
        fn count_in_preflight_reaps_only_output_accepted_graphs_after_idle() {
            use purloom_app::PlaybackPort;
            let mut rig = song(0, Tick(3_840));
            let port = ready_counter(&mut rig);
            let tempo_map = TempoMap::constant(Tempo::from_bpm(133).unwrap());
            assert!(
                rig.studio
                    .commit(Command::SetTempoMap { tempo_map })
                    .changed
            );
            port.advance(60 * MS);
            rig.until("queued new tempo", |s| {
                s.audio().is_some_and(|a| !a.compiling)
            });
            let route = || InputRoute {
                device_id: INPUT_ID.to_owned(),
                channels: InputChannels::Stereo([0, 1]),
            };
            let generation = rig.studio.generation();
            assert_eq!(
                rig.studio
                    .start_count_in_recording(generation, rig.track, route(), 1),
                Err(RecordingError::TransportUnavailable)
            );
            for _ in 0..3 {
                port.advance(BLOCK_NS);
                port.render(BLOCK);
            }
            // The UI has not polled since the swap reached the output.
            assert!(!port.live.borrow().can_count_in());
            rig.studio
                .start_count_in_recording(generation, rig.track, route(), 1)
                .unwrap();
            assert!(rig.studio.cancel_recording());
            rig.until("count-in cancelled", |s| {
                s.recording_activity() == RecordingActivity::Idle
            });
            assert_eq!(rig.finished(), Err(RecordingError::Cancelled));
        }

        #[test]
        fn eight_bars_without_ui_polls_keep_the_exact_audible_take() {
            let marker = Tick(3_840);
            let q = 256;
            let mut rig = song(q, marker);
            let tempo_map = TempoMap::constant(Tempo::from_bpm(137).unwrap());
            assert!(
                rig.studio
                    .commit(Command::SetTempoMap { tempo_map })
                    .changed
            );
            rig.settle_audio();
            let before = rig.studio.project().snapshot();
            let history = rig.studio.history().undo_len();
            assert!(!rig.studio.metronome_enabled());
            let port = start(&mut rig, 8);

            // Input opens one whole block before the first output callback.
            rig.input.deliver(port.clock.now_ns(), 0, BLOCK as u64);
            port.advance(BLOCK_NS);
            let count = 32 * 60 * RATE as usize / 137;
            let audible = count + q as usize;
            assert_eq!(audible % BLOCK, BLOCK - 4);
            let blocks = audible / BLOCK + 8;
            let mut monitor = Vec::with_capacity(blocks * BLOCK);
            for i in 0..blocks {
                let pcm = port.render(BLOCK);
                monitor.extend(pcm.chunks_exact(2).map(|x| x[0]));
                rig.input
                    .deliver(port.clock.now_ns(), ((i + 1) * BLOCK) as u64, BLOCK as u64);
                port.advance(BLOCK_NS);
                // Pace only the simulated device; no Studio polls, including at the punch.
                thread::sleep(BLOCK_PACE);
            }
            assert_eq!(rig.studio.project(), &before);
            for beat in 0..32 {
                let at = q as usize + beat * 60 * RATE as usize / 137;
                assert!(monitor[at - 64..at].iter().all(|&x| x == 0.0));
                assert!(
                    monitor[at..at + 64].iter().any(|x| x.abs() > 0.001),
                    "no count on beat {beat}"
                );
            }
            // The guide pulse is the only project sound. The temporary click must be gone.
            let peaks: Vec<_> = monitor[count..]
                .iter()
                .enumerate()
                .filter_map(|(i, sample)| (sample.abs() > 0.001).then_some(count + i))
                .collect();
            assert_eq!(peaks, [audible + PULSE]);

            let tail_start = port.clock.now_ns();
            let tail = (blocks + 1) * BLOCK;
            port.advance(2 * MS);
            rig.studio.stop_recording().unwrap();
            rig.input.deliver(tail_start, tail as u64, BLOCK as u64);
            rig.until("counted take finalized", |s| {
                s.recording_activity() == RecordingActivity::Idle
            });
            let take = rig.finished().unwrap();
            let first = BLOCK + audible;
            assert_eq!(take.frames, (tail + 96 - first) as u64);
            assert_eq!(take.start, marker);
            assert!(!take.salvaged_on_fault);
            assert!(!rig.studio.metronome_enabled());
            assert_eq!(rig.studio.history().undo_len(), history + 1);
            rig.studio.request(Request::Save);
            rig.until("counted take saved", |s| !s.jobs().saving);
            let folder = rig.temp.join("song");
            let reopened = open_project(&project_file(&folder)).unwrap();
            assert_eq!(reopened.asset_statuses[&take.asset], AssetStatus::Ok);
            let project = reopened.project;
            assert!(!project.studio_flags().metronome_enabled);
            let clip = &project.clips()[&take.clip];
            assert_eq!(
                (
                    clip.track,
                    clip.asset,
                    clip.start,
                    clip.source_offset,
                    clip.source_frames
                ),
                (rig.track, take.asset, marker, 0, take.frames as i64)
            );
            let (spec, samples) =
                read_wav_f32(&folder.join(&project.assets()[&take.asset].rel_path));
            assert_eq!((spec.channels, spec.sample_rate), (2, RATE));
            assert_eq!(samples.len(), take.frames as usize * 2);
            assert_eq!(max_abs_diff_from_ramp(&samples, first as u64), 0.0);
        }

        #[test]
        fn cancel_or_stop_just_before_the_downbeat_never_publishes_a_take() {
            for cancel in [true, false] {
                let mut rig = song(0, Tick(3_840));
                let files = rig.files();
                let before = rig.studio.project().snapshot();
                let history = rig.studio.history().undo_len();
                let port = start(&mut rig, 1);
                // 120 bpm, 4/4. The last callback ends exactly one sample before beat one.
                for i in 0..200 {
                    let frames = if i == 199 { BLOCK - 1 } else { BLOCK };
                    port.render(frames);
                    rig.input
                        .deliver(port.clock.now_ns(), (i * BLOCK) as u64, frames as u64);
                    port.advance(frames as u64 * 1_000_000_000 / u64::from(RATE));
                    if i % 10 == 0 {
                        rig.poll();
                        let status = rig.studio.recording_status().unwrap();
                        assert_eq!(status.phase, purloom_app::studio::RecordingPhase::Starting);
                        assert_eq!((status.start, status.frames), (None, 0));
                    }
                }
                if cancel {
                    assert!(rig.studio.cancel_recording());
                } else {
                    rig.studio.stop_recording().unwrap();
                    rig.input.deliver(port.clock.now_ns(), 95_999, BLOCK as u64);
                }
                rig.until("count-in cancelled", |s| {
                    s.recording_activity() == RecordingActivity::Idle
                });
                assert_eq!(rig.finished(), Err(RecordingError::Cancelled));
                assert_eq!(rig.studio.project(), &before);
                assert_eq!(rig.studio.history().undo_len(), history);
                assert_eq!(rig.files(), files);
                port.render(BLOCK);
                assert!(!port.out.telemetry().is_playing());
                assert!(port.render(BLOCK * 4).iter().all(|&x| x == 0.0));
            }
        }

        #[test]
        fn transport_keys_cancel_without_restarting_or_homing_the_marker() {
            use crate::studio_e2e_support::gestures::ctx;
            for action in [AppAction::PlayStop, AppAction::StopOrHome] {
                for elapsed in [0, 8] {
                    let marker = Tick(3_840);
                    let mut rig = song(0, marker);
                    let before = rig.studio.project().snapshot();
                    let files = rig.files();
                    let port = start(&mut rig, 1);
                    rig.deliver_blocks(elapsed);
                    rig.studio.perform(action, ctx());
                    assert_eq!(rig.studio.recording_activity(), RecordingActivity::Idle);
                    assert_eq!(rig.finished(), Err(RecordingError::Cancelled));
                    assert_eq!(rig.studio.editor().play_start(), marker);
                    for _ in 0..204 {
                        assert!(port.render(BLOCK).iter().all(|&x| x == 0.0));
                        assert!(!port.out.telemetry().is_playing());
                        port.advance(BLOCK_NS);
                    }
                    rig.poll();
                    assert_eq!(rig.studio.editor().play_start(), marker);
                    assert_eq!(rig.studio.project(), &before);
                    assert_eq!(rig.files(), files);
                    // A stale play intent would turn this fresh Play into a Stop.
                    rig.studio.perform(AppAction::PlayStop, ctx());
                    let resumed = port.render(BLOCK * 4);
                    assert!(port.out.telemetry().is_playing());
                    assert!(resumed[PULSE * 2].abs() > 0.1);
                }
            }
        }

        #[test]
        fn replacing_the_output_during_count_in_does_not_resume_or_salvage_it() {
            for event in [BackendEvent::Lost, BackendEvent::Rebuild] {
                let mut rig = song(0, Tick(3_840));
                assert!(rig.studio.set_metronome_enabled(true).changed);
                rig.settle_audio();
                let before = rig.studio.project().snapshot();
                let files = rig.files();
                let port = start(&mut rig, 1);
                let old = port.out.telemetry();
                rig.deliver_blocks(4);
                port.out.emit(event);
                rig.poll();
                port.advance(REOPEN_INTERVAL_NS);
                rig.until("replacement output opened", |s| {
                    s.audio().is_some_and(|a| a.state == PlaybackState::Running)
                        && !Arc::ptr_eq(&old, &port.out.telemetry())
                        && s.recording_activity() == RecordingActivity::Idle
                });
                assert_eq!(rig.finished(), Err(RecordingError::TransportChanged));
                for block in 0..204 {
                    assert!(port.render(BLOCK).iter().all(|&x| x == 0.0));
                    assert!(!port.out.telemetry().is_playing());
                    port.advance(BLOCK_NS);
                    if block % 10 == 0 {
                        rig.poll();
                    }
                }
                assert!(rig.studio.metronome_enabled());
                assert_eq!(rig.studio.project(), &before);
                assert_eq!(rig.files(), files);
            }
        }
    }
}
