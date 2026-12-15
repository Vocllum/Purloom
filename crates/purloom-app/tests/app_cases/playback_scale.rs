use crate::playback_sim;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use playback_sim::{add_clip, Scene, SimPlayback, MS};
use purloom_app::{PlaybackPort, PlaybackStatus};
use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{Command, Tick, TrackId};
use purloom_engine::{compile, prepare_assets, Clock, ModuleRegistry};

const RATE: u32 = 48_000;
const CALLBACKS: u64 = 56_250;

struct StepClock {
    now: AtomicU64,
    step: u64,
}

impl Clock for StepClock {
    fn now_ns(&self) -> u64 {
        self.now.fetch_add(self.step, Ordering::Relaxed)
    }
}

fn ten_minutes(step: u64) -> PlaybackStatus {
    let mut scene = Scene::new("scale");
    scene.audible("lead", RATE);
    let mut pb = SimPlayback::with(RATE, &scene.project, &scene, |config| {
        let now = AtomicU64::new(0);
        config.clock = Arc::new(StepClock { now, step });
    });
    pb.running();
    pb.live.play_from(Tick(0));
    for callback in 0..CALLBACKS {
        pb.render(512);
        if callback % 5_000 == 4_999 {
            pb.live.poll();
        }
    }
    pb.live.poll();
    let status = pb.status();
    assert_eq!(pb.status().max_callback_ns, 0);
    status
}

#[test]
fn ten_simulated_minutes_meet_every_deadline_at_two_milliseconds_and_miss_all_at_twenty() {
    let fast = ten_minutes(2 * MS);
    assert_eq!((fast.deadline_misses, fast.late_callbacks), (0, 0));
    assert_eq!(fast.max_callback_ns, 2 * MS);
    assert_eq!(fast.position, Tick(1_152_000));
    let slow = ten_minutes(20 * MS);
    assert_eq!(slow.deadline_misses, CALLBACKS);
    assert!(slow.late_callbacks > 0);
    assert_eq!(slow.max_callback_ns, 20 * MS);
}

struct LoadClock {
    now: AtomicU64,
    step: AtomicU64,
}

impl Clock for LoadClock {
    fn now_ns(&self) -> u64 {
        self.now
            .fetch_add(self.step.load(Ordering::Relaxed), Ordering::Relaxed)
    }
}

fn load_across_blocks(blocks: [(usize, u64); 2], poll_between: bool) -> PlaybackStatus {
    let mut scene = Scene::new("callback-load");
    scene.audible("lead", RATE);
    let clock = Arc::new(LoadClock {
        now: AtomicU64::new(0),
        step: AtomicU64::new(MS),
    });
    let mut pb = SimPlayback::with(RATE, &scene.project, &scene, |config| {
        config.clock = clock.clone();
    });
    pb.running();
    pb.live.play_from(Tick(0));
    for (i, (frames, step)) in blocks.into_iter().enumerate() {
        clock.step.store(step * MS, Ordering::Relaxed);
        pb.render(frames);
        if i == 0 && poll_between {
            pb.live.poll();
        }
    }
    let status = pb.status();
    let again = pb.status();
    assert_eq!((again.cpu_pct, again.max_callback_ns), (0.0, 0));
    assert_eq!(again.deadline_misses, status.deadline_misses);
    pb.sim.set_rate(96_000);
    pb.sim.emit(purloom_app::BackendEvent::Rerouted);
    let reopened = pb.until("new rate runs", |s| {
        s.state == purloom_app::PlaybackState::Running && s.rate == Some(96_000) && !s.compiling
    });
    assert_eq!(reopened.cpu_pct, 0.);
    clock.step.store(2 * MS, Ordering::Relaxed);
    pb.render(192);
    let exact = pb.status();
    assert_eq!((exact.cpu_pct, exact.deadline_misses), (100., 0));
    status
}

#[test]
fn peak_load_keeps_a_short_overrun_before_a_longer_callback() {
    for poll in [false, true] {
        let status = load_across_blocks([(128, 4), (512, 8)], poll);
        assert_eq!(status.max_callback_ns, 8 * MS);
        assert_eq!(status.buffer_frames, Some(512));
        assert_eq!(status.deadline_misses, 1);
        assert_eq!(status.cpu_pct, 150.);
    }
}

#[test]
fn peak_load_does_not_invent_a_spike_when_the_last_block_is_short() {
    for poll in [false, true] {
        let status = load_across_blocks([(512, 8), (128, 1)], poll);
        assert_eq!(status.max_callback_ns, 8 * MS);
        assert_eq!(status.buffer_frames, Some(128));
        assert_eq!(status.deadline_misses, 0);
        assert_eq!(status.cpu_pct, 75.);
    }
}

#[test]
fn peak_load_does_not_follow_a_replaced_output_stream() {
    for fallback in [true, false] {
        let mut scene = Scene::new("reroute-load");
        scene.audible("lead", RATE);
        let mut pb = SimPlayback::with(RATE, &scene.project, &scene, |cfg| {
            cfg.clock = Arc::new(StepClock {
                now: AtomicU64::new(0),
                step: 4 * MS,
            });
        });
        pb.running();
        pb.live.play_from(Tick(0));
        pb.render(128);
        pb.live.poll();
        if fallback {
            pb.sim
                .fail_opens(vec![purloom_app::BackendError::UnsupportedConfig]);
        }
        pb.sim.set_rate(96_000);
        pb.sim.emit(purloom_app::BackendEvent::Rerouted);
        // Internal polls consume telemetry; do not drain the public peak until the next stream.
        for _ in 0..2_000_000 {
            pb.live.poll();
            if pb.live.stats().counters.rebuilds > 0 {
                break;
            }
            std::thread::yield_now();
        }
        let fresh = pb.status();
        assert_eq!(fresh.rate, Some(96_000));
        assert_eq!(fresh.buffer_frames.is_none(), fallback);
        assert_eq!(fresh.cpu_pct, 0.);
        pb.render(768);
        let next = pb.status();
        assert_eq!(next.buffer_frames, Some(768));
        assert_eq!(next.cpu_pct, 50.);
    }
}

fn big_project(tracks: usize, clips: usize) -> Scene {
    let mut scene = Scene::new("timing");
    let mut assets = Vec::new();
    for n in 0..8 {
        assets.push(scene.wav(&n.to_string(), 24_000, RATE));
    }
    for track in 0..tracks {
        let id = TrackId(scene.project.next_id());
        let name = format!("track {track}");
        scene.run(Command::AddTrack { name });
        let add = |clip: usize| add_clip(id, assets[(track + clip) % 8], 960 * clip as i64, 24_000);
        scene.run(Command::Batch((0..clips).map(add).collect()));
    }
    scene
}

#[test]
#[ignore = "prints timings; run in release mode with --nocapture"]
fn compile_timings_of_large_projects() {
    for (tracks, clips) in [(8, 100), (50, 1_000)] {
        let scene = big_project(tracks, clips);
        let mut store = AssetStore::new(scene.dir.clone(), DEFAULT_BUDGET_BYTES);
        let started = Instant::now();
        let copy = scene.project.snapshot();
        println!("{tracks} x {clips}: snapshot {:?}", started.elapsed());
        for pass in ["cold", "warm"] {
            let started = Instant::now();
            prepare_assets(&copy, &mut store, RATE).unwrap();
            let prepared = started.elapsed();
            let started = Instant::now();
            compile(&copy, &store, &ModuleRegistry::builtin(), RATE).unwrap();
            let compiled = started.elapsed();
            println!("{tracks}x{clips} {pass} prep {prepared:?} comp {compiled:?}");
        }
    }
}
