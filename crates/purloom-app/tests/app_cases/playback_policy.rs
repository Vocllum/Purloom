use crate::playback_sim;

use playback_sim::sim::{Log, SimMidi};
use playback_sim::{fail_next, range, silent, Scene, SimPlayback, MS, SECOND};
use purloom_app::NOT_BUILT_MESSAGE;
use purloom_app::{banner, BackendEvent, DeviceSelector, PlaybackPort, PlaybackState as State};
use purloom_core::Tick;
use purloom_engine::{BufferChoice, Preference};

const RATE: u32 = 48_000;

fn dead(scene: &Scene, state: State) -> SimPlayback {
    let mut pb = SimPlayback::with(RATE, &scene.project, scene, |config| match state {
        State::Unavailable => {
            let mut found = std::mem::replace(&mut config.backend, Box::new(|| Err(String::new())));
            let mut absent = Some(NOT_BUILT_MESSAGE.to_owned());
            config.backend = Box::new(move || absent.take().map_or_else(&mut found, Err));
        }
        State::Silent => config.selector = DeviceSelector::Id("sim:out".to_owned()),
        _ => {}
    });
    match state {
        State::Silent => {
            pb.running();
            pb.sim.emit(BackendEvent::Lost);
        }
        State::Faulted => {
            pb.running();
            pb.sim.render_wrong_sample_type();
        }
        _ => {}
    }
    pb.until("the session is dead", |status| status.state == state);
    pb
}

#[test]
fn without_an_audio_backend_the_state_is_unavailable_and_a_restart_asks_for_one_again() {
    let scene = Scene::new("unavailable");
    let mut pb = dead(&scene, State::Unavailable);
    pb.live.play_from(Tick(960));
    pb.live.seek(Tick(1_920));
    pb.live.set_loop(None);
    pb.commit(&scene.project);
    pb.live.poll();
    let status = pb.status();
    assert_eq!(status.state, State::Unavailable);
    assert_eq!(status.banner.as_deref(), Some(NOT_BUILT_MESSAGE));
    let (rate, playing) = (status.rate, status.playing);
    assert_eq!((rate, playing, status.position), (None, false, Tick(1_920)));
    assert_eq!(pb.notices, [NOT_BUILT_MESSAGE]);
    assert_eq!(pb.live.stop(), Tick(1_920));
    assert_eq!(pb.live.take_peaks(), [0.0; 2]);
    pb.advance(SECOND);
    pb.live.restart();
    assert_eq!(pb.running().banner, None);
}

#[test]
fn the_session_states_map_by_name_and_the_banner_is_the_newest_notice_or_a_fixed_text() {
    use purloom_app::SessionState as S;
    let faulted = "the audio callback failed and stays silent";
    let cases = [
        (S::Starting, State::Starting, None),
        (S::Running, State::Running, None),
        (
            S::Rebuilding,
            State::Rebuilding,
            Some("audio output is reopening"),
        ),
        (S::Silent, State::Silent, Some("audio output is silent")),
        (S::Faulted, State::Faulted, Some(faulted)),
        (S::Failed, State::Failed, Some("audio output failed")),
    ];
    for (session, state, fixed) in cases {
        assert_eq!(State::from(session), state, "{session}");
        assert_eq!(banner(state, None).as_deref(), fixed);
        assert_eq!(banner(state, Some("n")).as_deref(), fixed.and(Some("n")));
    }
    let absent = banner(State::Unavailable, None);
    assert_eq!(absent.as_deref(), Some("audio output is not available"));
    assert_eq!(banner(State::Unavailable, Some("n")).as_deref(), Some("n"));
}

#[test]
fn the_midi_backend_serves_the_session_that_a_restart_starts_too() {
    let scene = Scene::new("midi");
    let midi = SimMidi::new(Log::default());
    midi.add_port("midi:a", "Keys");
    let device = midi.clone();
    let mut pb = SimPlayback::with(RATE, &scene.project, &scene, |config| {
        config.midi = Box::new(move || Some(device.backend()));
    });
    pb.running();
    pb.live.poll();
    assert_eq!(midi.connects(), ["midi:a"]);
    pb.advance(SECOND);
    pb.live.restart();
    pb.running();
    pb.live.poll();
    assert_eq!(midi.connects(), ["midi:a", "midi:a"]);
}

#[test]
fn more_new_notices_than_the_session_keeps_are_cut_to_the_newest_ones_without_a_panic() {
    let scene = Scene::new("flood");
    let midi = SimMidi::new(Log::default());
    for port in 0..40 {
        midi.add_port(&format!("midi:{port}"), &format!("pad {port}"));
        midi.fail_connect(&format!("midi:{port}"), "busy");
    }
    let device = midi.clone();
    let mut pb = SimPlayback::with(RATE, &scene.project, &scene, |config| {
        config.midi = Box::new(move || Some(device.backend()));
    });
    pb.running();
    let kept = pb.notices.len();
    assert!((1..40).contains(&kept), "{:?}", pb.notices);
    let newest: Vec<String> = (40 - kept..40)
        .map(|port| format!("cannot open MIDI input pad {port}: busy"))
        .collect();
    assert_eq!(pb.notices, newest);
}

#[test]
fn a_failed_session_is_replaced_by_restart_or_a_commit_once_a_second() {
    let mut scene = Scene::new("restart");
    let ids = scene.audible("lead", RATE);
    let (mut pb, faults) = SimPlayback::with_faults(RATE, &scene, &["no good"]);
    let status = pb.until("the session fails", |s| s.state == State::Failed);
    assert_eq!(status.banner.as_deref(), Some("no good"));
    pb.live.play_from(Tick(960));
    pb.live.set_loop(Some(range(960, 1_920)));
    pb.live.restart();
    pb.live.poll();
    assert_eq!(pb.status().state, State::Failed);
    assert_eq!(pb.live.stats().restarts, 0);
    pb.advance(SECOND - 1);
    pb.live.poll();
    assert_eq!(pb.live.stats().restarts, 0);
    pb.advance(1);
    pb.live.poll();
    assert_eq!(pb.live.stats().restarts, 1);
    assert_eq!(pb.running().banner, None);
    pb.render(512);
    assert_eq!(pb.status().position, Tick(980));
    pb.advance(3 * SECOND);
    pb.live.poll();
    assert_eq!(pb.live.stats().restarts, 1);
    fail_next(&faults, "second");
    pb.advance(SECOND);
    pb.live.restart();
    pb.until("the second session fails", |s| s.state == State::Failed);
    assert_eq!((pb.live.stats().restarts, pb.sim.dropped_streams()), (2, 1));
    scene.move_clip(ids, 960);
    pb.commit(&scene.project);
    pb.live.poll();
    assert_eq!(pb.live.stats().restarts, 2);
    pb.advance(SECOND);
    pb.live.poll();
    assert_eq!(pb.live.stats().restarts, 3);
    pb.running();
    assert_eq!(pb.sim.live_streams(), 1);
}

#[test]
fn a_lost_device_and_an_invalidated_stream_show_a_banner_and_playback_resumes_after_the_reopen() {
    let mut scene = Scene::new("events");
    scene.audible("lead", RATE);
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    pb.live.play_from(Tick(0));
    pb.render(1_024);
    let lost = "the default output device was lost; reopening";
    let invalid = "the stream was invalidated; reopening";
    for (event, banner) in [(BackendEvent::Lost, lost), (BackendEvent::Rebuild, invalid)] {
        let before = pb.status().position;
        pb.sim.emit(event);
        let status = pb.until("the session rebuilds", |s| s.state == State::Rebuilding);
        assert_eq!(status.banner.as_deref(), Some(banner));
        assert_eq!((status.rate, status.position), (None, before));
        pb.advance(SECOND);
        let status = pb.running();
        assert_eq!((status.banner, status.rate), (None, Some(RATE)));
        assert_eq!(status.position, before);
        assert!(!silent(&pb.render(1_024)));
        assert!(pb.status().position > before);
    }
}

#[test]
fn a_restart_that_waits_for_its_second_withholds_the_recording_clock_until_the_new_session_runs() {
    let scene = Scene::new("restart-clock");
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    assert!(pb.live.recording_clock().is_some());
    assert!(!pb.live.restart_pending());
    pb.live.restart();
    assert_eq!(pb.live.stats().restarts, 0);
    assert!(pb.live.restart_pending());
    assert!(pb.live.recording_clock().is_none());
    pb.advance(SECOND);
    pb.live.poll();
    assert_eq!(pb.live.stats().restarts, 1);
    assert!(!pb.live.restart_pending());
    pb.running();
    assert!(pb.live.recording_clock().is_some());
    assert!(!pb.live.restart_pending());
}

#[test]
fn a_commit_restarts_only_a_failed_session_and_every_other_dead_state_waits_for_restart() {
    let scene = Scene::new("dead-states");
    for state in [State::Unavailable, State::Silent, State::Faulted] {
        let mut pb = dead(&scene, state);
        pb.advance(2 * SECOND);
        pb.commit(&scene.project);
        pb.live.poll();
        let after = (pb.status().state, pb.live.stats().restarts);
        assert_eq!(after, (state, 0), "{state:?}");
        pb.live.restart();
        assert_eq!(pb.live.stats().restarts, 1, "{state:?}");
        pb.running();
    }
}

#[test]
fn the_configured_device_buffer_and_throttle_are_the_ones_in_use() {
    let scene = Scene::new("configured");
    let chosen = DeviceSelector::Id("sim:out".to_owned());
    let mut pb = SimPlayback::with(RATE, &scene.project, &scene, |config| {
        config.selector = chosen.clone();
        config.preference = Preference {
            rate: None,
            buffer_target: 256,
        };
        config.throttle_ns = 200 * MS;
    });
    pb.running();
    let opens = pb.sim.opens();
    assert_eq!(opens.len(), 1);
    assert_eq!(
        (&opens[0].1, opens[0].2.buffer),
        (&chosen, BufferChoice::Fixed(256))
    );
    pb.commit(&scene.project);
    pb.advance(100 * MS);
    pb.commit(&scene.project);
    assert_eq!(pb.live.stats().requests, 1);
    pb.advance(100 * MS);
    pb.live.poll();
    assert_eq!(pb.live.stats().requests, 2);
}
