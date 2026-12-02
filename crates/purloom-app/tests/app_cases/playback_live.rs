use crate::playback_sim;

use std::path::Path;
use std::sync::{Arc, Mutex};

use playback_sim::sim::{fake_compile, pcm, CompileProbe};
use playback_sim::{add_clip, fail_next, first_tick, range, silent, Scene, SimPlayback, MS};
use purloom_app::{
    compile_published, BackendError, BackendEvent, PlaybackPort, PlaybackState as State,
};
use purloom_core::{ClipId, Command, Project, Tempo, TempoMap, Tick};
use purloom_engine::EngineConfig;

const RATE: u32 = 48_000;

type Damage = fn(&Path);

fn seen(pb: &SimPlayback) -> [u64; 4] {
    let (s, c) = (pb.live.stats(), pb.live.stats().counters);
    [s.requests, c.swaps, c.stale_dropped, s.plan_version]
}

fn until_answered(pb: &mut SimPlayback, answers: u64) {
    for _ in 0..2_000_000 {
        pb.live.poll();
        let counters = pb.live.stats().counters;
        if counters.swaps + counters.refused_swaps >= answers {
            return;
        }
        std::thread::yield_now();
    }
    panic!("the commits are not all answered: {:?}", pb.status());
}

#[test]
fn an_empty_project_runs_silently_and_the_first_commit_becomes_audible() {
    let mut scene = Scene::new("startup");
    let mut pb = SimPlayback::new(RATE, &scene);
    let port: &mut dyn PlaybackPort = &mut pb.live;
    port.play_from(Tick(960));
    let status = pb.running();
    assert_eq!((status.state, status.rate), (State::Running, Some(RATE)));
    let stats = pb.live.stats();
    assert_eq!((stats.plan_version, stats.counters.compile_errors), (1, 0));
    assert!(silent(&pb.render(1_000)));
    assert_eq!(pb.frames(), 25_000);
    scene.audible("lead", RATE);
    pb.commit(&scene.project);
    pb.settle();
    pb.live.play_from(Tick(0));
    assert!(!silent(&pb.render(4_096)) && pb.notices.is_empty());
}

#[test]
fn a_commit_inside_the_throttle_window_waits_as_one_pending_request_until_the_window_is_over() {
    let mut scene = Scene::new("pending");
    let ids = scene.audible("lead", RATE);
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    scene.move_clip(ids, 960);
    pb.commit(&scene.project);
    pb.idle();
    scene.move_clip(ids, 1_920);
    pb.commit(&scene.project);
    assert!(pb.status().compiling);
    for (wait, requests) in [(50 * MS - 1, 1), (1, 2)] {
        pb.advance(wait);
        pb.live.poll();
        assert_eq!(pb.live.stats().requests, requests);
    }
}

#[test]
fn each_isolated_commit_gives_one_compile_and_one_swap_and_refused_swaps_coalesce() {
    let mut scene = Scene::new("isolated");
    let ids = scene.audible("lead", RATE);
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    for round in 1..=6_u64 {
        scene.move_clip(ids, 960 * round as i64);
        pb.commit(&scene.project);
        pb.idle();
        pb.render(512);
        pb.advance(60 * MS);
        let want = [round, round, 0, 1 + round];
        assert_eq!(seen(&pb), want, "after commit {round}");
    }
    for round in 7..=12 {
        scene.move_clip(ids, 960 * round);
        pb.commit(&scene.project);
        until_answered(&mut pb, round as u64);
        pb.advance(60 * MS);
    }
    assert_eq!(pb.live.stats().counters.swaps, 6 + 4);
    assert_eq!(pb.live.stats().counters.refused_swaps, 2);
    for _ in 0..EngineConfig::new(RATE).plans_in_flight {
        pb.render(512);
        pb.live.poll();
    }
    pb.idle();
    assert_eq!(seen(&pb), [12, 11, 0, 14]);
    pb.live.play_from(Tick(0));
    assert_eq!(first_tick(&pb.render(300_000)), Some(960 * 12));
    pb.live.poll();
    pb.idle();
    assert_eq!(seen(&pb), [12, 11, 0, 14]);
    assert!(pb.notices.is_empty(), "{:?}", pb.notices);
}

#[test]
fn a_burst_of_commits_asks_the_worker_once_per_throttle_interval_and_ends_as_the_final_project() {
    let mut scene = Scene::new("burst");
    let ids = scene.audible("lead", RATE);
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    for step in 0..100 {
        scene.move_clip(ids, 960 + step * 10);
        pb.commit(&scene.project);
        pb.live.poll();
        pb.advance(10 * MS);
    }
    assert!(pb.status().compiling);
    pb.advance(60 * MS);
    pb.drain();
    for _ in 0..EngineConfig::new(RATE).plans_in_flight {
        pb.render(512);
        pb.live.poll();
    }
    pb.drain();
    assert_eq!(pb.live.stats().requests, 21);
    pb.live.play_from(Tick(0));
    assert_eq!(first_tick(&pb.render(60_000)), Some(960 + 99 * 10));
}

#[test]
fn a_device_rate_change_recompiles_keeps_the_position_by_tick_and_resends_the_loop_in_new_frames() {
    let mut scene = Scene::new("rates");
    scene.audible("lead", 44_100);
    let mut pb = SimPlayback::new(44_100, &scene);
    pb.running();
    pb.live.set_loop(Some(range(960, 1_000)));
    pb.live.seek(Tick(1_000));
    pb.render(512);
    for (step, (rate, wrapped)) in [(48_000, 974), (96_000, 964)].into_iter().enumerate() {
        pb.sim.set_rate(rate);
        pb.sim.emit(BackendEvent::Rerouted);
        pb.until("the new rate runs", |s| {
            s.state == State::Running && s.rate == Some(rate) && !s.compiling
        });
        pb.render(512);
        assert!(pb.status().position.0.abs_diff(1_000) <= 1, "{rate} Hz");
        let counters = pb.live.stats().counters;
        assert_eq!(counters.rebuilds, step as u64 + 1);
        assert_eq!(counters.compile_errors, 0);
        pb.live.play_from(Tick(990));
        pb.render(if rate == 48_000 { 600 } else { 700 });
        assert_eq!(pb.status().position, Tick(wrapped), "{rate} Hz loop wrap");
        pb.live.stop();
        pb.live.seek(Tick(1_000));
        pb.render(512);
    }
    pb.live.play_from(Tick(0));
    assert!(!silent(&pb.render(2_048)));
    assert_eq!(pb.notices, ["the device sample rate changed; reopening"; 2]);
}

#[test]
fn a_rate_change_after_a_tempo_edit_converts_the_playhead_with_the_new_tempo() {
    let mut scene = Scene::new("live-tempo");
    scene.audible("lead", 44_100);
    let mut pb = SimPlayback::new(44_100, &scene);
    pb.running();
    pb.live.seek(Tick(1_000));
    pb.render(512);
    let slower = TempoMap::constant(Tempo::from_bpm(60).unwrap());
    scene.run(Command::SetTempoMap { tempo_map: slower });
    pb.commit(&scene.project);
    pb.settle();
    pb.sim.set_rate(48_000);
    pb.sim.emit(BackendEvent::Rerouted);
    pb.until("the new rate runs", |s| {
        s.rate == Some(48_000) && !s.compiling
    });
    pb.render(512);
    assert_eq!(pb.frames(), 1_000 * 125 * 48_000 / (2 * 60_000));
}

#[test]
fn a_tempo_change_resends_the_loop_in_new_frames_and_an_empty_loop_is_off_and_noted() {
    let mut scene = Scene::new("tempo");
    scene.audible("lead", RATE);
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    pb.live.set_loop(Some(range(960, 960)));
    pb.status();
    let empty = "the loop range is empty at this sample rate; looping is off";
    assert_eq!(pb.notices, [empty]);
    pb.live.set_loop(None);
    pb.status();
    assert_eq!(pb.notices, [empty]);
    pb.live.set_loop(Some(range(960, 1_920)));
    pb.render(512);
    let slower = TempoMap::constant(Tempo::from_bpm(60).unwrap());
    scene.run(Command::SetTempoMap { tempo_map: slower });
    pb.commit(&scene.project);
    pb.settle();
    pb.live.play_from(Tick(1_900));
    pb.render(2_000);
    assert_eq!(pb.status().position, Tick(980));
    assert_eq!(pb.live.stats().map_rebuilds, 2);
}

#[test]
fn a_compile_error_after_the_first_stream_keeps_the_old_plan_and_adds_a_notice() {
    let mut scene = Scene::new("late-error");
    let ids = scene.audible("lead", RATE);
    let (mut pb, faults) = SimPlayback::with_faults(RATE, &scene, &[]);
    pb.running();
    fail_next(&faults, "injected failure");
    scene.move_clip(ids, 960);
    pb.commit(&scene.project);
    assert_eq!(pb.idle().state, State::Running);
    assert_eq!(pb.notices, ["compile failed: injected failure"]);
    pb.live.play_from(Tick(0));
    assert_eq!(first_tick(&pb.render(2_048)), Some(0));
    let counters = pb.live.stats().counters;
    assert_eq!((counters.compile_errors, counters.swaps), (1, 0));
}

#[test]
fn a_missing_changed_or_unreadable_file_is_silent_and_reported_once_while_the_other_clips_play() {
    let mut only_good = Scene::new("only-good");
    only_good.audible("good", RATE);
    let mut reference = SimPlayback::new(RATE, &only_good);
    reference.running();
    reference.live.play_from(Tick(0));
    let expected = reference.render(4_096);
    let damages: [(&str, Damage); 3] = [
        ("the audio file is missing", |file| {
            std::fs::remove_file(file).unwrap();
        }),
        ("no longer matches the project's record", |file| {
            let bytes = [std::fs::read(file).unwrap(), vec![0]].concat();
            std::fs::write(file, bytes).unwrap();
        }),
        ("the audio file cannot be read", |file| {
            std::fs::remove_file(file).unwrap();
            std::fs::create_dir(file).unwrap();
        }),
    ];
    for (reason, damage) in damages {
        let mut scene = Scene::new("damaged");
        scene.audible("good", RATE);
        scene.audible("bad", RATE);
        damage(&scene.files[1]);
        let mut pb = SimPlayback::new(RATE, &scene);
        assert_eq!(pb.running().state, State::Running);
        for _ in 0..3 {
            pb.commit(&scene.project);
            pb.settle();
        }
        let [notice] = pb.notices.as_slice() else {
            panic!("expected one notice, got {:?}", pb.notices);
        };
        assert!(
            notice.starts_with("asset #4 (") && notice.contains(reason),
            "{notice}"
        );
        pb.live.play_from(Tick(0));
        let heard = pb.render(4_096);
        assert!(!silent(&heard) && heard == expected, "{reason}");
    }
}

fn reporting(scene: &Scene, lines: impl IntoIterator<Item = String>) -> SimPlayback {
    let lines: Vec<String> = lines.into_iter().collect();
    with_lines(scene, move |_| lines.clone()).0
}

fn with_lines(
    scene: &Scene,
    lines: impl Fn(&Project) -> Vec<String> + Send + 'static,
) -> (SimPlayback, CompileProbe) {
    let (fake, probe) = fake_compile(pcm(), true);
    let mut source = Some((fake, lines));
    let pb = SimPlayback::with(RATE, &scene.project, scene, |config| {
        config.source = Some(Box::new(move |published, reported| {
            let (mut fake, lines) = source.take().expect("one session");
            compile_published(published, reported, move |project, rate| {
                fake(rate).map(|plan| (plan, lines(project)))
            })
        }));
    });
    (pb, probe)
}

#[test]
fn a_compile_for_a_stream_that_fails_to_open_does_not_report_its_diagnostics() {
    let scene = Scene::new("unopened-diagnostics");
    let mut pb = reporting(&scene, ["unopened plan".to_owned()]);
    let error = BackendError::Permission;
    pb.sim.fail_opens(vec![error.clone()]);
    assert_eq!(pb.idle().state, State::Failed);
    assert_eq!(pb.live.stats().counters.open_failures, 1);
    assert_eq!(pb.live.stats().plan_version, 0);
    assert_eq!(pb.notices, [error.to_string()]);
}

#[test]
fn a_compile_failure_and_a_refused_swap_keep_the_last_valid_diagnostics_until_a_swap_succeeds() {
    let mut scene = Scene::new("last-valid-diagnostics");
    let base = scene.project.snapshot();
    let (mut pb, probe) = with_lines(&scene, |project| {
        let line = if project.tracks().is_empty() {
            "last valid plan"
        } else {
            "next valid plan"
        };
        vec![line.to_owned()]
    });
    pb.running();
    scene.run(Command::AddTrack { name: "New".into() });
    probe.fail_next("injected failure");
    pb.commit(&scene.project);
    assert_eq!(pb.idle().state, State::Running);
    assert_eq!(pb.live.stats().plan_version, 1);
    let valid = ["last valid plan", "compile failed: injected failure"];
    assert_eq!(pb.notices, valid);

    let limit = EngineConfig::new(RATE).plans_in_flight as u64;
    for swaps in 1..=limit {
        pb.advance(60 * MS);
        pb.commit(&base);
        until_answered(&mut pb, swaps);
    }
    pb.advance(60 * MS);
    pb.commit(&scene.project);
    until_answered(&mut pb, limit + 1);
    let before = pb.live.stats();
    assert_eq!(before.counters.refused_swaps, 1);
    assert!(pb.status().compiling);
    assert_eq!(pb.notices, valid);

    for _ in 0..limit {
        pb.render(512);
        pb.live.poll();
    }
    pb.idle();
    assert_eq!(pb.live.stats().counters.swaps, limit + 1);
    assert!(pb.live.stats().plan_version > before.plan_version);
    assert_eq!(pb.notices, [valid[0], valid[1], "next valid plan"]);
}

#[test]
fn a_compile_that_returns_to_a_faulted_pump_does_not_report_its_diagnostics() {
    let mut scene = Scene::new("faulted-diagnostics");
    let (mut pb, probe) = with_lines(&scene, |project| {
        vec![format!("tracks: {}", project.tracks().len())]
    });
    pb.running();
    let release = probe.gate();
    scene.run(Command::AddTrack { name: "New".into() });
    pb.commit(&scene.project);
    probe.wait_started(2);
    pb.sim.render_wrong_sample_type();
    release.send(()).unwrap();
    assert_eq!(pb.idle().state, State::Faulted);
    assert_eq!(
        pb.notices,
        ["tracks: 0", "the audio callback failed and stays silent"]
    );
}

#[test]
fn the_lines_a_compile_reports_are_noticed_once_each_in_sorted_order() {
    let scene = Scene::new("lines");
    let mut pb = reporting(
        &scene,
        ["b: broken", "a: broken", "b: broken"].map(String::from),
    );
    pb.running();
    assert_eq!(pb.notices, ["a: broken", "b: broken"]);
}

#[test]
fn more_lines_than_fit_are_cut_to_seven_and_a_count_that_is_noticed_once() {
    let line = |n: usize| format!("asset #{n:04}: broken");
    let first: Vec<String> = (0..7).map(line).collect();
    let cases = [
        (8, line(7)),
        (9, "2 more problems are not listed".to_owned()),
        (1_000, "993 more problems are not listed".to_owned()),
    ];
    for (count, last) in cases {
        let scene = Scene::new("flood");
        let mut pb = reporting(&scene, (0..count).map(line));
        pb.running();
        assert_eq!(
            (&pb.notices[..7], pb.notices.len()),
            (&first[..], 8),
            "{count}"
        );
        assert_eq!(pb.notices[7], last, "{count}");
        pb.commit(&scene.project);
        pb.settle();
        assert_eq!(pb.notices.len(), 8, "{count} again");
    }
}

#[test]
fn a_restored_audio_file_plays_again_after_the_next_commit_without_a_new_notice() {
    let mut scene = Scene::new("restored");
    scene.audible("good", RATE);
    scene.audible("bad", RATE);
    let kept = std::fs::read(&scene.files[1]).unwrap();
    std::fs::remove_file(&scene.files[1]).unwrap();
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    std::fs::write(&scene.files[1], kept).unwrap();
    pb.commit(&scene.project);
    pb.settle();
    pb.live.play_from(Tick(0));
    let heard = pb.render(4_096);
    let mut both = Scene::new("both");
    both.audible("good", RATE);
    both.audible("bad", RATE);
    let mut reference = SimPlayback::new(RATE, &both);
    reference.running();
    reference.live.play_from(Tick(0));
    assert_eq!(heard, reference.render(4_096));
    assert_eq!(pb.notices.len(), 1, "{:?}", pb.notices);
}

#[test]
fn a_commit_never_waits_for_a_compile_in_flight_and_the_result_it_made_stale_is_dropped() {
    let mut scene = Scene::new("in-flight");
    let (fake, probe) = fake_compile(pcm(), true);
    let free: Arc<Mutex<Vec<bool>>> = Arc::default();
    let seen_tracks: Arc<Mutex<Vec<usize>>> = Arc::default();
    let (note_free, note_tracks) = (Arc::clone(&free), Arc::clone(&seen_tracks));
    let mut fake = Some(fake);
    let mut pb = SimPlayback::with(RATE, &scene.project, &scene, |config| {
        config.source = Some(Box::new(move |published, reported| {
            let mut fake = fake.take().expect("one session");
            let (handle, free) = (Arc::clone(&published), Arc::clone(&note_free));
            let tracks = Arc::clone(&note_tracks);
            compile_published(published, reported, move |project, rate| {
                let count = project.tracks().len();
                free.lock().unwrap().push(handle.try_lock().is_ok());
                tracks.lock().unwrap().push(count);
                fake(rate).map(|plan| (plan, vec![format!("tracks: {count}")]))
            })
        }));
    });
    pb.running();
    let (release, latest) = (probe.gate(), probe.gate());
    for (round, name) in ["a", "b", "c"].into_iter().enumerate() {
        let name = name.to_owned();
        scene.run(Command::AddTrack { name });
        pb.commit(&scene.project);
        if round == 0 {
            probe.wait_started(2);
        }
        pb.advance(60 * MS);
    }
    release.send(()).unwrap();
    probe.wait_started(3);
    pb.live.poll();
    assert_eq!(seen(&pb), [3, 0, 1, 1]);
    pb.status();
    assert_eq!(pb.notices, ["tracks: 0"]);
    latest.send(()).unwrap();
    pb.idle();
    assert_eq!(*free.lock().unwrap(), [true; 3]);
    assert_eq!(*seen_tracks.lock().unwrap(), [0, 1, 3]);
    assert_eq!(seen(&pb), [3, 1, 1, 4]);
    assert_eq!(probe.calls(), [RATE; 3]);
    assert_eq!(pb.notices, ["tracks: 0", "tracks: 3"]);
}

#[test]
fn a_problem_is_announced_again_after_it_went_away_and_a_different_one_is_announced_too() {
    let mut scene = Scene::new("lifecycle");
    scene.audible("good", RATE);
    let (track, clip) = scene.audible("bad", RATE);
    let asset = *scene.project.assets().keys().nth(1).unwrap();
    std::fs::remove_file(&scene.files[1]).unwrap();
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    pb.commit(&scene.project);
    pb.settle();
    assert_eq!(pb.notices.len(), 1, "{:?}", pb.notices);
    scene.run(Command::RemoveClip { id: clip });
    pb.commit(&scene.project);
    pb.settle();
    assert_eq!(pb.notices.len(), 1, "{:?}", pb.notices);
    let again = ClipId(scene.project.next_id());
    scene.run(add_clip(track, asset, 0, i64::from(RATE / 2)));
    pb.commit(&scene.project);
    pb.settle();
    assert_eq!(pb.notices.len(), 2, "{:?}", pb.notices);
    assert_eq!(pb.notices[0], pb.notices[1]);
    scene.run(Command::RemoveClip { id: again });
    scene.audible("worse", RATE);
    std::fs::remove_file(&scene.files[2]).unwrap();
    pb.commit(&scene.project);
    pb.settle();
    assert_eq!(pb.notices.len(), 3, "{:?}", pb.notices);
    assert_ne!(pb.notices[2], pb.notices[1]);
}
