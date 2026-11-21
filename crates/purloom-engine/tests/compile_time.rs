mod compile_common;

use compile_common::{channel, exact_position, nearest, render, SplitMix, Studio};
use purloom_core::{
    AssetId, Clip, ClipId, Command, RateMap, Tempo, TempoMap, Tick, TrackId, MAX_TIME,
};
use purloom_engine::{place_clip, DiagnosticKind, Placement, MAX_PLAN_FRAMES};

const ENGINE: [u32; 10] = [
    8_000, 11_025, 22_050, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 384_000,
];
const NATIVE: [u32; 9] = [
    8_000, 11_025, 22_050, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000,
];
const TEMPOS: [u32; 8] = [
    10_000, 60_000, 90_000, 120_000, 128_500, 133_300, 174_321, 999_000,
];

fn clip(start: i64, offset: i64, frames: i64) -> Clip {
    Clip {
        id: ClipId(1),
        track: TrackId(2),
        asset: AssetId(3),
        start: Tick(start),
        source_offset: offset,
        source_frames: frames,
        stretch_length: None,
    }
}

fn view(rate: u32, initial: u32, changes: &[(i64, u32)]) -> RateMap {
    let changes: Vec<(Tick, Tempo)> = changes
        .iter()
        .map(|&(tick, milli)| (Tick(tick), Tempo::from_milli_bpm(milli).unwrap()))
        .collect();
    TempoMap::new(Tempo::from_milli_bpm(initial).unwrap(), &changes)
        .unwrap()
        .at_rate(rate)
        .unwrap()
}

fn random_tempo_changes(random: &mut SplitMix) -> (u32, Vec<(i64, u32)>) {
    let initial = random.pick(&TEMPOS);
    let mut tick = 0;
    let changes = (0..random.below(4))
        .map(|_| {
            tick += random.between(1, 4_000);
            (tick, random.pick(&TEMPOS))
        })
        .collect();
    (initial, changes)
}

#[test]
fn source_positions_round_to_the_nearest_frame_with_halves_up() {
    for (engine, native, offset, expected) in [
        (44_100, 88_200, 1, 1),
        (44_100, 88_200, 2, 1),
        (44_100, 88_200, 3, 2),
        (44_100, 88_200, 4, 2),
        (16_000, 48_000, 1, 0),
        (16_000, 48_000, 2, 1),
        (16_000, 48_000, 3, 1),
        (16_000, 48_000, 4, 1),
        (16_000, 48_000, 5, 2),
        (48_000, 44_100, 0, 0),
        (48_000, 44_100, 44_100, 48_000),
    ] {
        let placed = place_clip(
            &view(engine, 120_000, &[]),
            &clip(0, offset, 1_000_000),
            native,
            u64::MAX,
        )
        .unwrap();
        assert_eq!(
            placed.pcm_start, expected,
            "offset {offset} at {native} Hz played at {engine} Hz"
        );
    }
}

#[test]
fn clip_slices_follow_an_exact_reference_for_every_rate_pair() {
    let mut random = SplitMix(0x5EED_0001);
    for &engine in &ENGINE {
        let tempo = view(engine, 120_000, &[]);
        for &native in &NATIVE {
            for _ in 0..120 {
                let offset = random.between(0, 5_000_000);
                let longest = random.pick(&[3, 40, 3_000_000]);
                let length = random.between(1, longest);
                let first = nearest(i128::from(offset), engine, native);
                let last = nearest(i128::from(offset + length), engine, native);
                let result = place_clip(&tempo, &clip(0, offset, length), native, u64::MAX);
                if last == first {
                    assert_eq!(result, Err(DiagnosticKind::ClipTooShort));
                    continue;
                }
                let placed = result.unwrap_or_else(|kind| {
                    panic!("{engine}/{native} offset {offset} length {length}: {kind:?}")
                });
                assert_eq!(i128::from(placed.pcm_start), first);
                assert_eq!(i128::from(placed.frames), last - first);
                let (engine_i, native_i) = (i128::from(engine), i128::from(native));
                for (frame, position) in [(first, offset), (last, offset + length)] {
                    let miss = (frame * native_i - i128::from(position) * engine_i).abs();
                    assert!(
                        2 * miss <= native_i,
                        "{engine}/{native} position {position}"
                    );
                }
                if engine == native {
                    assert_eq!(placed.pcm_start as i64, offset);
                    assert_eq!(placed.frames as i64, length);
                }
            }
        }
    }
}

#[test]
fn start_frames_follow_the_exact_position_across_tempo_changes() {
    let mut random = SplitMix(0x5EED_0002);
    let mut checked_after_changes = 0;
    for case in 0..1_500 {
        let (initial, changes) = random_tempo_changes(&mut random);
        let rate = random.pick(&ENGINE);
        let tempo = view(rate, initial, &changes);
        let mut ticks = vec![random.between(0, 20_000), random.between(0, 400)];
        if let Some(&(at, _)) = changes.last() {
            ticks.extend([at - 1, at, at + 1]);
        }
        for tick in ticks {
            let exact = exact_position(initial, &changes, tick, rate);
            let placed = place_clip(&tempo, &clip(tick, 0, 10), rate, u64::MAX).unwrap();
            let start = i128::from(placed.start);
            let passed = changes.iter().filter(|change| change.0 <= tick).count();
            assert!(
                exact.is_below(start + 1),
                "case {case} tick {tick} after {passed} changes: start {start} loses a whole frame of {exact:?}"
            );
            assert!(
                exact.is_floor_or_guarded_next(start),
                "case {case} tick {tick} after {passed} changes: start {start} is not the floor of {exact:?}"
            );
            checked_after_changes += passed;
        }
    }
    assert!(checked_after_changes > 1_000);
}

#[test]
fn a_clip_that_maps_to_no_frames_is_too_short_and_one_frame_is_kept() {
    let tempo = view(8_000, 120_000, &[]);
    for offset in [0, 11, 12, 13, 100_000] {
        let first = nearest(offset, 8_000, 192_000);
        let kept = (1..=48)
            .find(|length| nearest(offset + length, 8_000, 192_000) > first)
            .unwrap();
        assert_eq!(
            place_clip(
                &tempo,
                &clip(0, offset as i64, kept as i64 - 1),
                192_000,
                u64::MAX
            ),
            Err(DiagnosticKind::ClipTooShort),
            "offset {offset}"
        );
        assert_eq!(
            place_clip(
                &tempo,
                &clip(0, offset as i64, kept as i64),
                192_000,
                u64::MAX
            ),
            Ok(Placement {
                start: 0,
                pcm_start: first as u64,
                frames: 1
            }),
            "offset {offset}"
        );
    }
    for length in [0, -1, -5_000] {
        assert_eq!(
            place_clip(&tempo, &clip(0, 10, length), 8_000, u64::MAX),
            Err(DiagnosticKind::ClipTooShort)
        );
    }
}

#[test]
fn clips_beyond_the_audio_the_timeline_or_the_rates_are_out_of_range() {
    let tempo = view(48_000, 120_000, &[]);
    assert!(place_clip(&tempo, &clip(0, 100, 50), 48_000, 150).is_ok());
    assert_eq!(
        place_clip(&tempo, &clip(0, 100, 50), 48_000, 149),
        Err(DiagnosticKind::ClipOutOfRange)
    );
    assert_eq!(
        place_clip(&tempo, &clip(0, -1, 5), 48_000, u64::MAX),
        Err(DiagnosticKind::ClipOutOfRange)
    );
    assert_eq!(tempo.frame_at(Tick(-1)), -25);
    assert_eq!(
        place_clip(&tempo, &clip(-1, 0, 5), 48_000, u64::MAX),
        Err(DiagnosticKind::ClipOutOfRange)
    );
    assert_eq!(
        place_clip(&tempo, &clip(0, 0, 5), 0, u64::MAX),
        Err(DiagnosticKind::ClipOutOfRange)
    );
    assert!(place_clip(&tempo, &clip(0, 0, MAX_PLAN_FRAMES), 48_000, u64::MAX).is_ok());
    assert_eq!(
        place_clip(&tempo, &clip(0, 0, MAX_PLAN_FRAMES + 1), 48_000, u64::MAX),
        Err(DiagnosticKind::ClipOutOfRange)
    );
}

#[test]
fn the_last_frame_of_the_plan_is_the_boundary_and_saturated_ticks_are_refused() {
    let slow = view(192_000, 10_000, &[]);
    let tick = 916_259_689;
    let start = slow.frame_at(Tick(tick));
    assert_eq!(start, 1_099_511_626_800);
    assert_eq!(MAX_PLAN_FRAMES - start, 976);
    assert_eq!(
        place_clip(&slow, &clip(tick, 0, 976), 192_000, u64::MAX),
        Ok(Placement {
            start,
            pcm_start: 0,
            frames: 976
        })
    );
    assert_eq!(
        place_clip(&slow, &clip(tick, 0, 977), 192_000, u64::MAX),
        Err(DiagnosticKind::ClipOutOfRange)
    );
    assert_eq!(
        place_clip(&slow, &clip(tick + 1, 0, 1), 192_000, u64::MAX),
        Err(DiagnosticKind::ClipOutOfRange)
    );
    assert_eq!(slow.frame_at(Tick(MAX_TIME)), i64::MAX);
    assert_eq!(
        place_clip(&slow, &clip(MAX_TIME, 0, 1), 192_000, u64::MAX),
        Err(DiagnosticKind::ClipOutOfRange)
    );
}

fn impulse_peak(rate: u32, start_tick: i64, tempo: Option<TempoMap>, frames: u64) -> usize {
    let mut impulse = vec![0.0_f32; 24_000];
    impulse[4_800] = 1.0;
    let mut studio = Studio::new();
    let asset = studio.float("impulse.wav", &impulse, 1, 48_000);
    let track = studio.track();
    studio.clip(track, asset, start_tick, 0, 24_000);
    if let Some(tempo_map) = tempo {
        studio.run(Command::SetTempoMap { tempo_map });
    }
    let left = channel(&render(&studio, rate, frames), 0);
    let mut peak = 0;
    for (index, value) in left.iter().enumerate() {
        if value.abs() > left[peak].abs() {
            peak = index;
        }
    }
    peak
}

#[test]
fn an_aligned_impulse_peaks_exactly_where_the_time_map_puts_it_at_every_rate() {
    for (rate, expected) in [(44_100, 26_460), (48_000, 28_800), (96_000, 57_600)] {
        assert_eq!(
            impulse_peak(rate, 960, None, u64::from(rate) * 7 / 10),
            expected,
            "{rate} Hz"
        );
    }
}

#[test]
fn unaligned_and_tempo_changed_impulses_stay_inside_the_error_bound() {
    let tempo_map = |changes: &[(i64, u32)]| {
        let changes: Vec<(Tick, Tempo)> = changes
            .iter()
            .map(|&(tick, milli)| (Tick(tick), Tempo::from_milli_bpm(milli).unwrap()))
            .collect();
        TempoMap::new(Tempo::from_milli_bpm(120_000).unwrap(), &changes).unwrap()
    };
    let cases: [(i64, &[(i64, u32)]); 4] = [
        (961, &[]),
        (1_500, &[(700, 133_300)]),
        (1_501, &[(500, 99_999), (1_200, 133_300)]),
        (2_999, &[(333, 174_321), (777, 61_111), (1_999, 97_531)]),
    ];
    let mut worst = f64::MIN;
    for rate in [44_100_u32, 48_000, 96_000] {
        for (tick, changes) in cases {
            let exact = exact_position(120_000, changes, tick, rate);
            let frames = exact.floor();
            let window = frames as u64 + u64::from(rate) / 10 + 400;
            let peak = impulse_peak(rate, tick, Some(tempo_map(changes)), window) as f64;
            let ideal = frames as f64 + exact.fraction() + f64::from(rate / 10);
            let error = peak - ideal;
            assert!(
                -1.0 - 0.55 < error && error < 0.55,
                "{rate} Hz tick {tick}: error {error}"
            );
            assert_eq!(peak, frames as f64 + f64::from(rate / 10));
            worst = worst.max(-error);
        }
    }
    assert!(worst > 0.5, "the cases must actually lose fractions");
}
