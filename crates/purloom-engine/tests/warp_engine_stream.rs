mod compile_common;

use std::f64::consts::TAU;
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_engine::{
    Engine, EngineConfig, RenderPlan, WarpConfig, WarpLoop, WarpMap, WarpMode, WarpSource,
    WarpedAudioPlayer, WarpedPlayerConfig,
};

const RATE: u32 = 48_000;
const ALL_MODES: [WarpMode; 5] = [
    WarpMode::RePitch,
    WarpMode::Beats,
    WarpMode::Monophonic,
    WarpMode::Polyphonic,
    WarpMode::Texture,
];

/// Deterministic O(1)-memory synthetic stereo source spanning arbitrary length (>60s)
/// with both pitched harmonic content and rhythmic beat transients.
struct SyntheticLongStereoSource {
    total_frames: u64,
    sample_rate: u32,
}

impl SyntheticLongStereoSource {
    fn new(seconds: u64, sample_rate: u32) -> Self {
        Self {
            total_frames: seconds * u64::from(sample_rate),
            sample_rate,
        }
    }
}

impl WarpSource for SyntheticLongStereoSource {
    fn channels(&self) -> u8 {
        2
    }

    fn total_frames(&self) -> u64 {
        self.total_frames
    }

    #[inline]
    fn frame_stereo(&self, frame: u64) -> (f32, f32) {
        if frame >= self.total_frames {
            return (0.0, 0.0);
        }
        let sr = f64::from(self.sample_rate);
        let t = frame as f64 / sr;
        // 220 Hz fundamental + 440 Hz harmonic + subtle rhythmic click every 0.5s (120 BPM).
        let beat_frames = u64::from(self.sample_rate) / 2;
        let beat_pos = frame % beat_frames;
        let transient = if beat_pos < 240 {
            let env = 1.0 - (beat_pos as f64 / 240.0);
            0.35 * env * (TAU * 900.0 * t).sin()
        } else {
            0.0
        };
        let l =
            (0.45 * (TAU * 220.0 * t).sin() + 0.15 * (TAU * 440.0 * t).sin() + transient) as f32;
        let r = (0.42 * (TAU * 220.0 * t + 0.3).sin()
            + 0.14 * (TAU * 330.0 * t).sin()
            + transient * 0.85) as f32;
        (l, r)
    }
}

fn smooth_stereo_pcm(seconds: f64, freq_l: f64, freq_r: f64, amp: f64) -> Arc<Pcm> {
    let frames = (seconds * f64::from(RATE)).round() as usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f64 / f64::from(RATE);
        samples.push((amp * (TAU * freq_l * t).sin()) as f32);
        samples.push((amp * (TAU * freq_r * t).sin()) as f32);
    }
    Arc::new(Pcm::new(2, samples.into_boxed_slice()).unwrap())
}

fn max_step_delta(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0_f32, f32::max)
}

#[test]
fn all_five_warp_modes_stream_over_60_seconds_with_o1_bounded_scratch() {
    // 64 seconds at 48 kHz (> 60s), stretched from 120 BPM to 112 BPM (~68.5s timeline).
    let source_seconds = 64u64;
    let min_timeline_frames = 62u64 * u64::from(RATE);
    let block_frames = 512usize;
    let mut out_l = vec![0.0_f32; block_frames];
    let mut out_r = vec![0.0_f32; block_frames];

    for mode in ALL_MODES {
        let source = SyntheticLongStereoSource::new(source_seconds, RATE);
        let warp_map = WarpMap::new(RATE, source.total_frames(), 120.0).unwrap();
        let cfg = WarpedPlayerConfig {
            warp: WarpConfig {
                playback_bpm: Some(112.0),
                max_block_size: block_frames,
                ..WarpConfig::default()
            },
            ..WarpedPlayerConfig::default()
        };
        let mut player = WarpedAudioPlayer::new(source, warp_map, mode, cfg);
        assert_eq!(player.mode(), mode);
        assert!(
            player.total_timeline_frames() > min_timeline_frames,
            "{mode:?}: expected >62s timeline"
        );

        let mut total_rendered = 0u64;
        let mut energy_l = 0.0_f64;
        let mut energy_r = 0.0_f64;
        let mut peak = 0.0_f32;
        let mut scratch_at_10s = 0usize;

        while total_rendered < min_timeline_frames {
            let n = player.render_block(&mut out_l, &mut out_r);
            assert!(n > 0, "{mode:?}: stream stopped early at {total_rendered}");
            for i in 0..n {
                let l = out_l[i];
                let r = out_r[i];
                assert!(
                    l.is_finite() && r.is_finite(),
                    "{mode:?}: non-finite sample"
                );
                peak = peak.max(l.abs()).max(r.abs());
                energy_l += f64::from(l) * f64::from(l);
                energy_r += f64::from(r) * f64::from(r);
            }
            total_rendered += n as u64;
            if scratch_at_10s == 0 && total_rendered >= 10 * u64::from(RATE) {
                scratch_at_10s = player.scratch_memory_bytes();
            }
        }
        let scratch_at_end = player.scratch_memory_bytes();

        let rms_l = (energy_l / total_rendered as f64).sqrt();
        let rms_r = (energy_r / total_rendered as f64).sqrt();
        assert!(
            rms_l > 0.10 && rms_r > 0.10,
            "{mode:?}: expected audible stereo signal, rms=({rms_l:.4}, {rms_r:.4})"
        );
        assert!(peak < 2.0, "{mode:?}: excessive peak amplitude {peak}");
        assert!(
            scratch_at_end < 2 * 1024 * 1024,
            "{mode:?}: scratch exceeded 2 MiB O(1) bound: {scratch_at_end} bytes"
        );
        assert!(
            scratch_at_end <= scratch_at_10s + 64 * 1024,
            "{mode:?}: scratch grew unboundedly between 10s ({scratch_at_10s}) and >60s ({scratch_at_end})"
        );
        assert_eq!(player.sanitized_samples(), 0);
    }
}

#[test]
fn live_tempo_and_stretch_ratio_changes_are_click_free_across_all_modes() {
    let pcm = smooth_stereo_pcm(4.0, 220.0, 275.0, 0.65);
    let block = 128usize;

    for mode in ALL_MODES {
        let warp_map = WarpMap::new(RATE, pcm.frames, 120.0).unwrap();
        let cfg = WarpedPlayerConfig {
            warp: WarpConfig {
                playback_bpm: Some(120.0),
                max_block_size: block,
                ..WarpConfig::default()
            },
            crossfade_frames: 160,
            ..WarpedPlayerConfig::default()
        };
        let mut player = WarpedAudioPlayer::new(Arc::clone(&pcm), warp_map, mode, cfg);

        let mut stream_l = Vec::new();
        let mut stream_r = Vec::new();
        let mut buf_l = vec![0.0_f32; block];
        let mut buf_r = vec![0.0_f32; block];

        for b in 0..48usize {
            match b {
                12 => {
                    player.set_tempo_bpm(Some(148.0));
                    assert!(
                        player.is_crossfading(),
                        "{mode:?}: expected crossfade on tempo jump"
                    );
                }
                24 => {
                    player.set_stretch_ratio(1.30);
                    assert!(
                        player.is_crossfading(),
                        "{mode:?}: expected crossfade on ratio change"
                    );
                }
                36 => {
                    player.set_tempo_bpm(Some(110.0));
                    assert!(
                        player.is_crossfading(),
                        "{mode:?}: expected crossfade on tempo drop"
                    );
                }
                _ => {}
            }
            let n = player.render_block(&mut buf_l, &mut buf_r);
            assert_eq!(n, block);
            stream_l.extend_from_slice(&buf_l);
            stream_r.extend_from_slice(&buf_r);
        }
        assert!(
            !player.is_crossfading(),
            "{mode:?}: crossfade should complete"
        );

        // Skip initial attack warmup (first 256 samples) and verify bounded step delta across all transitions.
        let delta_l = max_step_delta(&stream_l[256..]);
        let delta_r = max_step_delta(&stream_r[256..]);
        assert!(
            delta_l < 0.14 && delta_r < 0.14,
            "{mode:?}: click detected on live tempo/ratio change: max_delta=({delta_l:.4}, {delta_r:.4})"
        );
    }
}

#[test]
fn loop_boundary_wraps_smoothly_without_clicks_even_on_phase_inverted_seam() {
    // 220 Hz sine: pick a loop length that is an odd half-period so loop_end and loop_start
    // have deliberately opposite phase/amplitude (worst-case loop seam).
    let pcm = smooth_stereo_pcm(2.0, 220.0, 220.0, 0.7);
    let loop_start = 480u64;
    let loop_end = loop_start + 5_564; // ~25.5 cycles of 220 Hz at 48 kHz -> phase-inverted seam

    for mode in [
        WarpMode::RePitch,
        WarpMode::Polyphonic,
        WarpMode::Monophonic,
    ] {
        let warp_map = WarpMap::new(RATE, pcm.frames, 120.0).unwrap();
        let cfg = WarpedPlayerConfig {
            warp: WarpConfig {
                playback_bpm: Some(120.0),
                max_block_size: 256,
                ..WarpConfig::default()
            },
            crossfade_frames: 160,
            loop_region: Some(WarpLoop::Frames {
                start: loop_start,
                end: loop_end,
            }),
            ..WarpedPlayerConfig::default()
        };
        let mut player = WarpedAudioPlayer::new(Arc::clone(&pcm), warp_map, mode, cfg);
        player.seek(loop_start);

        let total_frames = 36_000usize; // > 6 complete loop wraps
        let mut out_l = Vec::with_capacity(total_frames);
        let mut out_r = Vec::with_capacity(total_frames);
        let mut bl = vec![0.0_f32; 256];
        let mut br = vec![0.0_f32; 256];

        while out_l.len() < total_frames {
            let req = (total_frames - out_l.len()).min(256);
            let n = player.render_block(&mut bl[..req], &mut br[..req]);
            assert_eq!(
                n, req,
                "{mode:?}: looping stream must fill every requested frame"
            );
            assert!(
                player.position() >= loop_start && player.position() <= loop_end,
                "{mode:?}: playhead escaped loop bounds: {}",
                player.position()
            );
            out_l.extend_from_slice(&bl[..req]);
            out_r.extend_from_slice(&br[..req]);
        }

        let delta_l = max_step_delta(&out_l[256..]);
        let delta_r = max_step_delta(&out_r[256..]);
        assert!(
            delta_l < 0.14 && delta_r < 0.14,
            "{mode:?}: click at phase-inverted loop boundary: max_delta=({delta_l:.4}, {delta_r:.4})"
        );
    }
}

struct HostileNonFiniteSource {
    total_frames: u64,
}

impl WarpSource for HostileNonFiniteSource {
    fn channels(&self) -> u8 {
        2
    }

    fn total_frames(&self) -> u64 {
        self.total_frames
    }

    fn frame_stereo(&self, frame: u64) -> (f32, f32) {
        match frame % 16 {
            0 => (f32::NAN, f32::INFINITY),
            1 => (f32::NEG_INFINITY, 1e-36),
            _ => (0.25, -0.25),
        }
    }
}

#[test]
fn pitch_shift_non_finite_guard_transport_stop_reset_and_processor_bridge() {
    // 1. Non-finite + denormal sample guard
    let hostile = HostileNonFiniteSource { total_frames: 4096 };
    let wm = WarpMap::new(RATE, 4096, 120.0).unwrap();
    let mut guard_player = WarpedAudioPlayer::new(
        hostile,
        wm,
        WarpMode::RePitch,
        WarpedPlayerConfig::default(),
    );
    let mut bl = vec![0.0_f32; 256];
    let mut br = vec![0.0_f32; 256];
    let n = guard_player.render_block(&mut bl, &mut br);
    assert_eq!(n, 256);
    for (&l, &r) in bl.iter().zip(br.iter()) {
        assert!(l.is_finite() && r.is_finite());
        assert!(l == 0.0 || l.abs() >= 1e-30);
        assert!(r == 0.0 || r.abs() >= 1e-30);
    }

    // 2. Pitch shift + stop/reset + Processor::process_with_warped integration
    let pcm = smooth_stereo_pcm(1.0, 220.0, 330.0, 0.5);
    let warp_map = WarpMap::new(RATE, pcm.frames, 120.0).unwrap();
    let mut player = WarpedAudioPlayer::new(
        Arc::clone(&pcm),
        warp_map,
        WarpMode::Polyphonic,
        WarpedPlayerConfig::default(),
    );
    player.set_pitch_semitones(7.0);
    assert!((player.pitch_semitones() - 7.0).abs() < 1e-6);
    player.set_pitch_semitones(f32::NAN);
    assert_eq!(player.pitch_semitones(), 0.0);
    player.set_pitch_semitones(-5.0);
    assert!((player.pitch_semitones() + 5.0).abs() < 1e-6);

    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), RenderPlan::empty()).unwrap();
    engine.play().unwrap();
    let mut interleaved = vec![0.0_f32; 512 * 2];
    processor.process_with_warped(&mut interleaved, &mut [&mut player]);
    let peak = interleaved
        .iter()
        .copied()
        .map(f32::abs)
        .fold(0.0_f32, f32::max);
    assert!(
        peak > 0.1,
        "expected warped clip audio mixed via Processor, peak={peak}"
    );

    // Stop must silence immediately; reset must rewind cleanly to 0.
    player.stop();
    assert!(!player.is_playing());
    let mut silent = vec![1.0_f32; 128 * 2];
    let rendered = player.render_interleaved(&mut silent);
    assert_eq!(rendered, 0);
    assert!(silent.iter().all(|&s| s == 0.0));

    player.reset();
    assert_eq!(player.position(), 0);
    player.play();
    assert!(player.is_playing());
    let resumed = player.render_interleaved(&mut silent);
    assert_eq!(resumed, 128);
}

#[test]
fn clip_warp_spec_compiles_into_plan_bus_and_syncs_seek_loop_and_stop_play() {
    use purloom_core::{ClipWarpSpec, Command, Tick, WarpPin, WarpStretchMode, PPQ};
    use purloom_devices::ModuleRegistry;
    use purloom_engine::{compile, prepare_assets};

    let mut studio = compile_common::Studio::new();
    let track = studio.track();
    let source_frames = RATE as usize; // 1.0s @ 48 kHz = 2 beats at 120 BPM
    let mut samples = Vec::with_capacity(source_frames * 2);
    for i in 0..source_frames {
        let s = ((i as f64 / f64::from(RATE)) * 220.0 * TAU).sin() as f32 * 0.4;
        samples.push(s);
        samples.push(s);
    }
    let asset = studio.float("warp.wav", &samples, 2, RATE);
    let clip_id = studio.clip(track, asset, 0, 0, source_frames as i64);
    studio.run(Command::SetClipWarpSpec {
        clip: clip_id,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::Beats,
            pins: vec![
                WarpPin {
                    source_frame: 0,
                    song_tick: Tick(0),
                    locked: true,
                },
                WarpPin {
                    source_frame: source_frames as u64,
                    song_tick: Tick(PPQ * 4),
                    locked: true,
                },
            ],
        }),
    });

    let mut store = studio.store(64 * 1024 * 1024);
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    let compiled = compile(&studio.project, &store, &ModuleRegistry::builtin(), RATE).unwrap();
    assert_eq!(compiled.plan.buses()[0].clips[0].frames, RATE as u64 * 2);

    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
    engine.set_loop(Some(0..960)).unwrap();
    engine.play().unwrap();

    let mut block = vec![0.0_f32; 480 * 2];
    processor.process(&mut block);
    let peak = block.iter().copied().map(f32::abs).fold(0.0_f32, f32::max);
    assert!(peak > 0.05, "expected audible warped audio, peak={peak}");

    processor.process(&mut block);
    assert_eq!(processor.position(), 0);
    engine.stop().unwrap();
    processor.process(&mut block);
    assert!(block.iter().all(|&s| s == 0.0));
    engine.seek(RATE as i64).unwrap();
    engine.play().unwrap();
    processor.process(&mut block);
    let resumed_peak = block.iter().copied().map(f32::abs).fold(0.0_f32, f32::max);
    assert!(resumed_peak > 0.05 && block.iter().all(|s| s.is_finite()));
}
