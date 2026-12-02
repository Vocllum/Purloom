use crate::playback_sim;

use playback_sim::{range, Scene, SimPlayback};
use purloom_app::{BackendEvent, PlaybackPort, PlaybackState, Step, TimeMap, Wanted};
use purloom_core::{Command, LoopRange, Tempo, TempoMap, Tick};

fn bpm(value: u32) -> Tempo {
    Tempo::from_bpm(value).unwrap()
}

fn mbpm(value: u32) -> Tempo {
    Tempo::from_milli_bpm(value).unwrap()
}

#[test]
fn ceil_tick_and_tick_bracket_fractional_frame_boundaries() {
    let tempo = TempoMap::new(bpm(120), &[(Tick(3_840), mbpm(93_500))]).unwrap();
    let mut map = TimeMap::new(tempo);
    assert!(map.set_rate(Some(44_100)));

    for frame in [0, 1, 22, 23, 22_968, 88_200, 88_201, 150_000] {
        let floor_tick = map.tick_at(frame).unwrap();
        let ceil_tick = map.ceil_tick_at(frame).unwrap();
        assert!(floor_tick <= ceil_tick, "frame {frame}");
        assert!(map.frame_at(floor_tick).unwrap() <= frame);
        assert!(map.frame_at(ceil_tick).unwrap() >= frame);
    }

    assert_eq!(map.ceil_tick_at(i64::MIN), Some(Tick(i64::MIN)));
}

#[test]
fn piecewise_exact_projection_and_fractional_phase_match_across_rates() {
    let tempo = TempoMap::new(
        mbpm(98_466),
        &[
            (Tick(96), mbpm(133_333)),
            (Tick(480), mbpm(72_125)),
            (Tick(1_920), mbpm(175_000)),
        ],
    )
    .unwrap();

    for rate in [44_100, 48_000, 96_000, 384_000] {
        let mut map = TimeMap::new(tempo.clone());
        assert!(map.set_rate(Some(rate)));
        assert_eq!(map.segment_count(), 4);

        let mut prev_beats = map.beats_at_frame(0).unwrap();
        for frame in 1..=2_000 {
            let beats = map.beats_at_frame(frame).unwrap();
            assert!(beats > prev_beats, "rate {rate} frame {frame}");
            prev_beats = beats;
        }

        for tick in [Tick(0), Tick(96), Tick(480), Tick(1_920), Tick(3_840)] {
            let exact = map.exact_frame_at(tick).unwrap();
            let phase = map.fractional_phase_at(tick).unwrap();
            assert!((0.0..1.0).contains(&phase));
            let floored = map.frame_at(tick).unwrap() as f64;
            assert!((exact - (floored + phase)).abs() < 1e-6);
        }

        assert_eq!(map.tempo_at_frame(0), Some(98_466));
        let seg_end = map.frame_at(Tick(1_920)).unwrap() + 100;
        assert_eq!(map.tempo_at_frame(seg_end), Some(175_000));
    }
}

#[test]
fn loop_frame_range_and_wrap_overshoot_behave_cleanly() {
    let mut map = TimeMap::new(TempoMap::constant(bpm(120)));
    assert_eq!(
        map.loop_frame_range(LoopRange {
            start: Tick(0),
            end: Tick(960)
        }),
        None
    );

    assert!(map.set_rate(Some(48_000)));
    assert_eq!(
        map.loop_frame_range(LoopRange {
            start: Tick(0),
            end: Tick(960)
        }),
        Some(0..24_000)
    );
    assert_eq!(
        map.loop_frame_range(LoopRange {
            start: Tick(960),
            end: Tick(960)
        }),
        None
    );

    assert_eq!(TimeMap::wrap_loop_overshoot(24_017, 0, 24_000), 17);
    assert_eq!(TimeMap::wrap_loop_overshoot(72_017, 0, 24_000), 17);
    assert_eq!(TimeMap::wrap_loop_overshoot(12_345, 0, 24_000), 12_345);
}

#[test]
fn wanted_and_time_map_caching_handle_rate_gaps_and_seek_priority() {
    let mut map = TimeMap::new(TempoMap::constant(bpm(120)));
    let mut wanted = Wanted::default();
    wanted.play_from(Tick(960));
    assert_eq!(wanted.next(&map), None);

    assert!(map.set_rate(Some(48_000)));
    assert_eq!(map.rebuilds(), 1);
    assert_eq!(wanted.next(&map), Some(Step::Seek(24_000)));
    wanted.done(&Step::Seek(24_000));
    assert_eq!(wanted.next(&map), Some(Step::Play));
    wanted.done(&Step::Play);

    wanted.set_loop(Some(LoopRange {
        start: Tick(0),
        end: Tick(1_920),
    }));
    assert_eq!(wanted.next(&map), Some(Step::Loop(Some(0..48_000))));
    wanted.done(&Step::Loop(Some(0..48_000)));

    assert!(!map.set_rate(None));
    assert_eq!(map.beats_at_frame(0), None);
    assert_eq!(map.segment_count(), 0);
    assert!(!map.set_rate(Some(48_000)));
    assert_eq!(map.rebuilds(), 1);
    assert_eq!(map.segment_count(), 1);
}

#[test]
fn live_playback_tracks_multi_tempo_loop_wrap_seek_and_rate_switch() {
    let mut scene = Scene::new("r2-time-map");
    scene.audible("lead", 44_100);
    let mut pb = SimPlayback::new(44_100, &scene);
    pb.running();

    let tempo = TempoMap::new(bpm(120), &[(Tick(960), bpm(60))]).unwrap();
    scene.run(Command::SetTempoMap { tempo_map: tempo });
    pb.commit(&scene.project);
    pb.settle();

    pb.live.set_loop(Some(range(480, 1_440)));
    pb.live.play_from(Tick(1_400));
    pb.render(3_000);
    let pos_after_wrap = pb.status().position;
    assert!(
        (480..1_440).contains(&pos_after_wrap.0),
        "expected position wrapped inside loop 480..1440, got {pos_after_wrap:?}"
    );

    // Seek past loop_end: playback continues linearly without wrapping backward
    pb.live.seek(Tick(1_600));
    pb.render(512);
    assert!(pb.status().position.0 >= 1_600);

    // Sample-rate switch preserves musical position
    pb.sim.set_rate(48_000);
    pb.sim.emit(BackendEvent::Rerouted);
    pb.until("new rate runs", |s| {
        s.state == PlaybackState::Running && s.rate == Some(48_000) && !s.compiling
    });
    assert_eq!(pb.status().rate, Some(48_000));
}
