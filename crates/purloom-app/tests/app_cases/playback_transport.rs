use crate::playback_sim;

use playback_sim::{range, Scene, SimPlayback, SECOND};
use purloom_app::PlaybackState as State;
use purloom_app::{
    stop_play_start, BackendEvent, DeviceSelector, PlaybackPort, Step, TimeMap, Wanted,
};
use purloom_core::{Command, Tempo, TempoMap, Tick, MAX_TIME};

struct Rig {
    wanted: Wanted,
    time: TimeMap,
}

impl Rig {
    fn new(rate: Option<u32>) -> Self {
        let mut time = TimeMap::new(TempoMap::constant(Tempo::from_bpm(120).unwrap()));
        time.set_rate(rate);
        Self {
            wanted: Wanted::default(),
            time,
        }
    }

    fn out(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        while let Some(step) = self.wanted.next(&self.time) {
            self.wanted.done(&step);
            steps.push(step);
        }
        steps
    }
}

fn lp(start: i64, end: i64) -> Step {
    Step::Loop(Some(start..end))
}

#[test]
fn the_play_start_after_a_stop_follows_the_table() {
    let table = [
        (true, 4_803, 4_803),
        (false, 4_803, 0),
        (true, -5, 0),
        (true, i64::MAX, MAX_TIME),
    ];
    for (was_playing, position, expected) in table {
        let start = stop_play_start(was_playing, Tick(position));
        assert_eq!(start, Tick(expected), "playing {was_playing} at {position}");
    }
}

#[test]
fn requests_wait_in_ticks_for_a_rate_go_out_in_order_and_the_latest_one_wins() {
    let mut rig = Rig::new(None);
    rig.wanted.play_from(Tick(960));
    rig.wanted.set_loop(Some(range(960, 1_920)));
    assert_eq!(rig.out(), []);
    rig.time.set_rate(Some(48_000));
    assert_eq!(
        rig.out(),
        [Step::Seek(24_000), lp(24_000, 48_000), Step::Play]
    );
    assert_eq!(rig.out(), []);
    rig.wanted.seek(Tick(10));
    assert_eq!(rig.wanted.next(&rig.time), Some(Step::Seek(250)));
    rig.wanted.seek(Tick(20));
    rig.wanted.play_from(Tick(30));
    rig.wanted.stop();
    assert_eq!(rig.out(), [Step::Seek(750), Step::Stop]);
    rig.time.set_rate(Some(96_000));
    rig.wanted.resend_loop();
    assert_eq!(rig.out(), [lp(48_000, 96_000)]);
    rig.wanted.play_from(Tick(0));
    rig.out();
    rig.wanted.restore(Tick(1_920));
    assert_eq!(
        rig.out(),
        [Step::Seek(96_000), lp(48_000, 96_000), Step::Play]
    );
    rig.wanted.seek(Tick(480));
    rig.wanted.restore(Tick(1_920));
    assert_eq!(rig.wanted.next(&rig.time), Some(Step::Seek(24_000)));
}

#[test]
fn without_a_rate_only_a_stop_goes_out_and_the_seek_and_loop_behind_it_wait() {
    let mut rig = Rig::new(None);
    rig.wanted.play_from(Tick(960));
    rig.wanted.set_loop(Some(range(960, 1_920)));
    rig.wanted.stop();
    assert_eq!(rig.out(), [Step::Stop]);
    rig.time.set_rate(Some(48_000));
    assert_eq!(rig.out(), [Step::Seek(24_000), lp(24_000, 48_000)]);
}

#[test]
fn a_loop_that_collapses_is_sent_as_off_and_wild_ticks_are_clamped() {
    let mut rig = Rig::new(Some(48_000));
    for collapsed in [range(960, 960), range(1_920, 960), range(-5, -1)] {
        rig.wanted.set_loop(Some(collapsed));
        assert_eq!(rig.out(), [Step::Loop(None)], "{collapsed:?}");
    }
    rig.wanted.set_loop(Some(range(i64::MIN, i64::MAX)));
    assert_eq!(rig.out(), [lp(0, 1 << 40)]);
    rig.wanted.set_loop(None);
    assert_eq!(rig.out(), [Step::Loop(None)]);
    rig.wanted.resend_loop();
    assert_eq!(rig.out(), []);
    for (tick, frame) in [(i64::MAX, 1 << 40), (i64::MIN, 0)] {
        rig.wanted.seek(Tick(tick));
        assert_eq!(rig.out(), [Step::Seek(frame)]);
    }
}

fn started(name: &str) -> (Scene, SimPlayback) {
    let mut scene = Scene::new(name);
    scene.audible("lead", 48_000);
    let mut pb = SimPlayback::new(48_000, &scene);
    pb.running();
    (scene, pb)
}

#[test]
fn play_starts_at_the_play_start_a_jump_lands_after_the_ramp_and_stop_reports_the_request_time() {
    let (_scene, mut pb) = started("play-jump-stop");
    pb.live.play_from(Tick(960));
    pb.render(1_000);
    let status = pb.status();
    let at = (pb.frames(), status.position, status.playing);
    assert_eq!(at, (25_000, Tick(1_000), true));
    pb.live.seek(Tick(1_920));
    pb.render(1_024);
    assert_eq!(pb.frames(), 48_000 + 1_024 - 480);
    assert_eq!(pb.status().position, Tick(1_941));
    let at_request = pb.live.stop();
    pb.render(1_024);
    assert_eq!((at_request, pb.frames()), (Tick(1_941), 48_544 + 480));
    assert!(!pb.status().playing);
    let stopped_at = pb.live.stop();
    assert_eq!(stopped_at, Tick(1_960));
    assert_eq!(stop_play_start(true, at_request), Tick(1_941));
    assert_eq!(stop_play_start(false, stopped_at), Tick(0));
}

#[test]
fn playing_goes_on_silently_past_the_end_and_a_tempo_change_keeps_the_playhead_tick() {
    let (mut scene, mut pb) = started("past-the-end");
    pb.live.play_from(Tick(0));
    let heard = pb.render(96_000);
    assert!(heard[48_000..].iter().all(|sample| *sample == 0.0));
    assert_eq!((pb.frames(), pb.status().playing), (96_000, true));
    let slower = TempoMap::constant(Tempo::from_bpm(60).unwrap());
    scene.run(Command::SetTempoMap { tempo_map: slower });
    pb.commit(&scene.project);
    pb.settle();
    assert_eq!(pb.frames(), 192_000 + 512 - 480);
    assert_eq!(pb.status().position, Tick(3_840));
}

#[test]
fn a_tempo_commit_behind_the_playhead_does_not_jump() {
    let (mut scene, mut pb) = started("late-tempo");
    let change_at_bar_ten = |bpm: u32| {
        let later = (Tick(19_200), Tempo::from_bpm(bpm).unwrap());
        TempoMap::new(Tempo::from_bpm(120).unwrap(), &[later]).unwrap()
    };
    scene.run(Command::SetTempoMap {
        tempo_map: change_at_bar_ten(90),
    });
    pb.commit(&scene.project);
    pb.settle();
    pb.live.play_from(Tick(960));
    pb.render(1_000);
    let taken = pb.sim.telemetry().transport_requests();
    scene.run(Command::SetTempoMap {
        tempo_map: change_at_bar_ten(60),
    });
    pb.commit(&scene.project);
    pb.settle();
    assert_eq!(pb.sim.telemetry().transport_requests(), taken);
    assert_eq!(pb.frames(), 25_000 + 512);
}

#[test]
fn a_faster_tempo_while_playing_keeps_the_playhead_tick_so_the_loop_still_wraps() {
    let (mut scene, mut pb) = started("tempo-up");
    pb.live.set_loop(Some(range(960, 1_920)));
    pb.live.play_from(Tick(1_800));
    pb.render(512);
    let faster = TempoMap::constant(Tempo::from_bpm(240).unwrap());
    scene.run(Command::SetTempoMap { tempo_map: faster });
    pb.commit(&scene.project);
    pb.settle();
    assert_eq!(pb.status().position, Tick(1_822));
    pb.render(20_000);
    assert!((12_000..24_000).contains(&pb.frames()), "{}", pb.frames());
    assert!((960..1_920).contains(&pb.status().position.0));
}

#[test]
fn a_tempo_commit_during_an_outage_keeps_the_playhead_tick_and_the_loop_wraps_after_the_reopen() {
    for rate in [48_000, 96_000] {
        let (mut scene, mut pb) = started("tempo-in-gap");
        pb.live.set_loop(Some(range(960, 1_920)));
        pb.live.play_from(Tick(1_800));
        pb.render(512);
        pb.status();
        pb.sim.emit(BackendEvent::Lost);
        pb.until("the stream is gone", |s| s.state == State::Rebuilding);
        let faster = TempoMap::constant(Tempo::from_bpm(240).unwrap());
        scene.run(Command::SetTempoMap { tempo_map: faster });
        pb.commit(&scene.project);
        pb.sim.set_rate(rate);
        pb.advance(SECOND);
        assert_eq!(pb.running().rate, Some(rate));
        pb.render(1_024);
        let tick = pb.status().position.0;
        assert!((1_820..1_905).contains(&tick), "{rate} Hz: tick {tick}");
        pb.render(40_000);
        assert!((960..1_920).contains(&pb.status().position.0), "{rate} Hz");
    }
}

#[test]
fn requests_made_without_a_rate_are_never_converted_with_a_guessed_rate() {
    let (_scene, mut pb) = started("no-rate");
    pb.sim.emit(BackendEvent::Lost);
    let gone = pb.until("the stream is gone", |s| s.state == State::Rebuilding);
    assert_eq!(gone.rate, None);
    pb.live.play_from(Tick(960));
    pb.live.set_loop(Some(range(960, 1_920)));
    pb.live.poll();
    assert_eq!(pb.status().position, Tick(960));
    pb.sim.set_rate(96_000);
    pb.advance(SECOND);
    assert_eq!(pb.running().rate, Some(96_000));
    pb.render(1_000);
    assert_eq!((pb.frames(), pb.status().playing), (48_000 + 1_000, true));
    pb.live.stop();
    pb.render(1_024);
    pb.live.play_from(Tick(1_900));
    pb.render(2_000);
    assert_eq!(pb.frames(), 48_000 + (1_900 * 50 - 48_000 + 2_000) % 48_000);
}

#[test]
fn a_stop_during_an_outage_reaches_the_session_at_once_and_the_reopen_stays_stopped() {
    for chosen in [false, true] {
        let mut scene = Scene::new("stop-in-gap");
        scene.audible("lead", 48_000);
        let mut pb = SimPlayback::with(48_000, &scene.project, &scene, |config| {
            if chosen {
                config.selector = DeviceSelector::Id("sim:out".to_owned());
            }
        });
        pb.running();
        pb.live.play_from(Tick(960));
        pb.render(1_000);
        let before = pb.status().position;
        pb.sim.emit(BackendEvent::Lost);
        let gone = if chosen {
            State::Silent
        } else {
            State::Rebuilding
        };
        pb.until("the stream is gone", |s| s.state == gone);
        assert_eq!(pb.live.stop(), before);
        assert!(!pb.status().playing, "chosen device: {chosen}");
        pb.advance(SECOND);
        if chosen {
            pb.live.restart();
        }
        pb.running();
        pb.render(1_024);
        assert_eq!((pb.frames(), pb.status().playing), (25_000, false));
    }
}

#[test]
fn a_loop_switched_off_during_an_outage_stays_off_when_the_device_returns_at_another_rate() {
    let (_scene, mut pb) = started("loop-off-in-gap");
    pb.live.set_loop(Some(range(960, 1_920)));
    pb.sim.emit(BackendEvent::Lost);
    pb.until("the stream is gone", |s| s.state == State::Rebuilding);
    pb.live.set_loop(None);
    pb.sim.set_rate(96_000);
    pb.advance(SECOND);
    assert_eq!(pb.running().rate, Some(96_000));
    pb.live.play_from(Tick(1_900));
    pb.render(2_000);
    assert_eq!(pb.frames(), 1_900 * 50 + 2_000);
}

#[test]
fn a_jump_the_audio_has_not_taken_yet_is_the_position_and_the_stop_tick() {
    let (_scene, mut pb) = started("jump-pending");
    pb.live.play_from(Tick(960));
    pb.render(1_000);
    pb.live.seek(Tick(1_920));
    assert_eq!(pb.status().position, Tick(1_920));
    pb.live.play_from(Tick(100));
    assert_eq!(pb.live.stop(), Tick(100));
}

#[test]
fn extreme_ticks_never_panic_and_the_position_stays_inside_the_timeline() {
    let (_scene, mut pb) = started("extreme");
    for tick in [i64::MIN, i64::MAX] {
        pb.live.play_from(Tick(tick));
        pb.live.set_loop(Some(range(tick, tick.saturating_add(1))));
        assert!((0..=MAX_TIME).contains(&pb.status().position.0), "{tick}");
    }
    pb.render(512);
    assert!((0..=MAX_TIME).contains(&pb.status().position.0));
}

#[test]
fn a_refused_seek_or_play_keeps_the_latest_tick_and_goes_out_at_the_next_poll() {
    let (_scene, mut pb) = started("queue-full");
    for step in 0..40 {
        pb.live.seek(Tick(100 + step));
    }
    pb.render(512);
    assert_eq!(pb.frames(), 115 * 25);
    pb.live.poll();
    pb.render(512);
    assert_eq!(pb.frames(), 139 * 25);
    for step in 0..16 {
        pb.live.seek(Tick(200 + step));
    }
    pb.live.play_from(Tick(960));
    pb.render(512);
    assert_eq!((pb.frames(), pb.status().playing), (215 * 25, false));
    pb.live.poll();
    pb.render(1_000);
    assert_eq!((pb.frames(), pb.status().playing), (25_000, true));
}

#[test]
fn a_jump_that_waits_for_a_free_slot_is_the_position_meanwhile() {
    let (_scene, mut pb) = started("queue-full-position");
    for step in 0..16 {
        pb.live.seek(Tick(200 + step));
    }
    pb.live.seek(Tick(300));
    pb.render(512);
    pb.live.poll();
    assert_eq!(pb.status().position, Tick(300));
}

#[test]
fn stop_reads_the_playhead_of_the_last_callback_without_a_status_call_before_it() {
    let (_scene, mut pb) = started("stop-reads");
    pb.live.play_from(Tick(960));
    pb.render(1_000);
    assert_eq!(pb.live.stop(), Tick(1_000));
}

#[test]
fn a_project_given_at_start_is_converted_with_its_own_tempo_before_any_commit() {
    let mut scene = Scene::new("start-tempo");
    scene.audible("lead", 48_000);
    let slower = TempoMap::constant(Tempo::from_bpm(60).unwrap());
    scene.run(Command::SetTempoMap { tempo_map: slower });
    let mut pb = SimPlayback::new(48_000, &scene);
    pb.running();
    pb.live.play_from(Tick(960));
    pb.render(1_000);
    let at = (pb.frames(), pb.status().position);
    assert_eq!(at, (48_000 + 1_000, Tick(980)));
}

#[test]
fn peaks_come_from_the_stream_and_are_taken_once() {
    let (_scene, mut pb) = started("peaks");
    pb.live.play_from(Tick(0));
    pb.render(2_048);
    let peaks = pb.live.take_peaks();
    assert!(
        peaks.iter().all(|peak| *peak > 0.0 && *peak <= 1.0),
        "{peaks:?}"
    );
    assert_eq!(pb.live.take_peaks(), [0.0; 2]);
}

#[test]
fn count_in_needs_the_current_graph_and_a_fresh_transport_and_never_resumes_after_restart() {
    use purloom_engine::CountInSpec;
    let spec = || CountInSpec::new(1, 120_000, 4, 4).unwrap();
    let (mut scene, mut pb) = started("count-in-live-gates");
    pb.render(512);
    pb.live.poll();
    assert!(pb.live.can_count_in());
    pb.live.set_loop(Some(range(0, 960)));
    assert!(!pb.live.can_count_in());
    assert!(pb.live.play_after_count_in(Tick(480), spec()).is_err());
    pb.live.set_loop(None);
    pb.render(512);
    pb.live.poll();
    assert!(pb.live.can_count_in());
    pb.live.seek(Tick(480));
    assert!(!pb.live.can_count_in());
    pb.render(512);
    pb.live.poll();
    assert!(pb.live.can_count_in());
    scene.run(Command::SetTempoMap {
        tempo_map: TempoMap::constant(Tempo::from_bpm(90).unwrap()),
    });
    pb.commit(&scene.project);
    assert!(!pb.live.can_count_in());
    pb.settle();
    assert!(pb.live.can_count_in());
    let first = CountInSpec::new(1, 90_000, 4, 4).unwrap();
    pb.live.play_after_count_in(Tick(480), first).unwrap();
    assert!(!pb.live.can_count_in());
    assert!(pb.live.play_after_count_in(Tick(480), spec()).is_err());
    assert!(pb.render(256).iter().any(|v| v.abs() > 0.01));
    assert_eq!(pb.frames(), 16_000);
    assert!(!pb.status().playing);
    pb.advance(SECOND);
    pb.live.restart();
    pb.advance(SECOND);
    pb.running();
    pb.render(130_000);
    assert!(!pb.status().playing);
    assert_eq!(pb.frames(), 16_000);
    pb.live.poll();
    assert!(pb.live.can_count_in());
    pb.live.play_from(Tick(480));
    pb.render(64);
    assert!(pb.status().playing);
}

#[test]
fn count_in_refuses_the_previous_graph_if_the_latest_compile_failed() {
    use purloom_engine::CountInSpec;
    let mut scene = Scene::new("count-in-old-graph");
    scene.audible("lead", 48_000);
    let (mut pb, faults) = SimPlayback::with_faults(48_000, &scene, &[]);
    pb.running();
    pb.render(512);
    pb.live.poll();
    assert!(pb.live.can_count_in());
    playback_sim::fail_next(&faults, "not the current song");
    scene.run(Command::SetTempoMap {
        tempo_map: TempoMap::constant(Tempo::from_bpm(90).unwrap()),
    });
    pb.commit(&scene.project);
    pb.settle();
    assert!(!pb.live.can_count_in());
    let spec = CountInSpec::new(1, 90_000, 4, 4).unwrap();
    assert!(pb.live.play_after_count_in(Tick(480), spec).is_err());
    assert!(playback_sim::silent(&pb.render(130_000)));
    assert!(!pb.status().playing);
    assert!(pb.sim.telemetry().count_in_progress(spec.id()).is_none());
    pb.commit(&scene.project);
    pb.settle();
    assert!(pb.live.can_count_in());
}
