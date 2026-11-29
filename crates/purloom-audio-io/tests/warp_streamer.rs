use std::f64::consts::TAU;
use std::sync::Arc;

use purloom_audio_io::{
    detect_transients_multiband, MultiBandTransientConfig, Pcm, WarpAlgorithm, WarpAnchor,
    WarpConfig, WarpMap, WarpSource, WarpStreamer,
};

const RATE: u32 = 48_000;

/// Virtual/synthetic multi-minute stereo audio source with zero backing PCM allocation.
struct VirtualSineChord {
    total_frames: u64,
    sample_rate: u32,
}

impl WarpSource for VirtualSineChord {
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
        let t = frame as f64 / f64::from(self.sample_rate);
        let l = 0.4 * (TAU * 220.0 * t).sin() + 0.3 * (TAU * 330.0 * t).sin();
        let r = 0.4 * (TAU * 220.0 * t).sin() + 0.3 * (TAU * 440.0 * t).sin();
        (l as f32, r as f32)
    }
}

fn render_all<S: WarpSource>(
    streamer: &mut WarpStreamer<S>,
    block_size: usize,
) -> (Vec<f32>, Vec<f32>) {
    let mut all_l = Vec::new();
    let mut all_r = Vec::new();
    let mut buf_l = vec![0.0_f32; block_size];
    let mut buf_r = vec![0.0_f32; block_size];
    loop {
        let written = streamer.read_block(&mut buf_l, &mut buf_r);
        if written == 0 {
            break;
        }
        all_l.extend_from_slice(&buf_l[..written]);
        all_r.extend_from_slice(&buf_r[..written]);
    }
    (all_l, all_r)
}

/// Estimates dominant frequency in `[min_hz, max_hz]` using Goertzel / DFT magnitude search.
fn estimate_dominant_hz(samples: &[f32], sample_rate: u32, min_hz: f64, max_hz: f64) -> f64 {
    let n = samples.len();
    assert!(n >= 512);
    let sr = f64::from(sample_rate);

    let dft_mag = |freq: f64| -> f64 {
        let mut re = 0.0_f64;
        let mut im = 0.0_f64;
        let step = TAU * freq / sr;
        for (i, &s) in samples.iter().enumerate() {
            let w = 0.5 * (1.0 - (TAU * i as f64 / n as f64).cos());
            let phase = step * i as f64;
            let val = f64::from(s) * w;
            re += val * phase.cos();
            im -= val * phase.sin();
        }
        (re * re + im * im).sqrt()
    };

    // Coarse 1 Hz scan, then fine 0.05 Hz refinement.
    let mut best_hz = min_hz;
    let mut best_mag = -1.0_f64;
    let mut f = min_hz;
    while f <= max_hz {
        let m = dft_mag(f);
        if m > best_mag {
            best_mag = m;
            best_hz = f;
        }
        f += 1.0;
    }

    let lo = (best_hz - 1.5).max(min_hz);
    let hi = (best_hz + 1.5).min(max_hz);
    let mut fine = lo;
    while fine <= hi {
        let m = dft_mag(fine);
        if m > best_mag {
            best_mag = m;
            best_hz = fine;
        }
        fine += 0.05;
    }
    best_hz
}

fn make_stereo_sine(frames: usize, hz: f64, amp: f32) -> Arc<Pcm> {
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s = amp * (TAU * hz * i as f64 / f64::from(RATE)).sin() as f32;
        samples.push(s);
        samples.push(s);
    }
    Arc::new(Pcm::new(2, samples.into_boxed_slice()).unwrap())
}

fn make_percussive_loop(frames: usize, hits: &[usize]) -> Arc<Pcm> {
    let mut samples = vec![0.0_f32; frames * 2];
    for &hit in hits {
        let len = 3_600.min(frames.saturating_sub(hit));
        for k in 0..len {
            let t = k as f64 / f64::from(RATE);
            let env = (-t * 45.0).exp();
            // Crisp transient click + pitched body so all 3 bands have clear percussive energy.
            let click = if k < 64 {
                0.7 * (1.0 - k as f64 / 64.0) * (TAU * 3_800.0 * t).cos()
            } else {
                0.0
            };
            let body = 0.65 * env * (TAU * (120.0 + 180.0 * (-t * 40.0).exp()) * t).sin();
            let val = (click + body).clamp(-0.95, 0.95) as f32;
            let idx = (hit + k) * 2;
            samples[idx] = (samples[idx] + val).clamp(-1.0, 1.0);
            samples[idx + 1] = (samples[idx + 1] + val).clamp(-1.0, 1.0);
        }
    }
    Arc::new(Pcm::new(2, samples.into_boxed_slice()).unwrap())
}

#[test]
fn streaming_long_over_90s_virtual_clip_runs_in_bounded_memory_without_prerender_cap() {
    // 100-second stereo source stretched 1.5x -> 150 seconds (7.2M output frames = 57.6 MiB raw,
    // well above the legacy 60s / 48 MiB pre-render ceiling).
    let source_frames = u64::from(RATE) * 100;
    let source = VirtualSineChord {
        total_frames: source_frames,
        sample_rate: RATE,
    };
    let warp_map = WarpMap::new(RATE, source_frames, 120.0).unwrap();
    let cfg = WarpConfig {
        playback_bpm: Some(80.0), // 1.5x duration -> 150 seconds
        max_block_size: 1_024,
        ..Default::default()
    };

    let mut streamer = WarpStreamer::new(source, warp_map, WarpAlgorithm::Polyphonic, cfg);
    assert_eq!(streamer.total_timeline_frames(), u64::from(RATE) * 150);
    assert_eq!(streamer.latency_samples(), 0);

    // Scratch memory must stay strictly O(block_size + OLA ring), nowhere near 48 MiB.
    assert!(
        streamer.scratch_memory_bytes() < 512 * 1024,
        "scratch memory too large: {} bytes",
        streamer.scratch_memory_bytes()
    );

    let mut out_l = vec![0.0_f32; 1_024];
    let mut out_r = vec![0.0_f32; 1_024];

    // Stream start, seek past 90s mark (to 110s), and stream to the very end (150s).
    let mut total_checked = 0_u64;
    let mut energy = 0.0_f64;
    for _ in 0..16 {
        let n = streamer.read_block(&mut out_l, &mut out_r);
        assert_eq!(n, 1_024);
        for i in 0..n {
            assert!(out_l[i].is_finite() && out_r[i].is_finite());
            energy += f64::from(out_l[i]).powi(2) + f64::from(out_r[i]).powi(2);
        }
        total_checked += n as u64;
    }
    assert!(energy > 10.0);

    // Seek past 90s (to 110 seconds on the 150-second timeline) and verify clean streaming.
    let seek_110s = u64::from(RATE) * 110;
    streamer.seek(seek_110s);
    assert_eq!(streamer.position(), seek_110s);
    let mut energy_110s = 0.0_f64;
    for _ in 0..16 {
        let n = streamer.read_block(&mut out_l, &mut out_r);
        assert_eq!(n, 1_024);
        for i in 0..n {
            assert!(out_l[i].is_finite() && out_r[i].is_finite());
            energy_110s += f64::from(out_l[i]).powi(2);
        }
    }
    assert!(energy_110s > 5.0);

    // Stream full 100s -> 150s timeline end-to-end in RePitch mode to prove full completion without cap.
    let source_full = VirtualSineChord {
        total_frames: source_frames,
        sample_rate: RATE,
    };
    let warp_full = WarpMap::new(RATE, source_frames, 120.0).unwrap();
    let mut full_streamer = WarpStreamer::new(
        source_full,
        warp_full,
        WarpAlgorithm::RePitch,
        WarpConfig {
            playback_bpm: Some(80.0),
            max_block_size: 4_096,
            ..Default::default()
        },
    );
    let mut big_l = vec![0.0_f32; 4_096];
    let mut big_r = vec![0.0_f32; 4_096];
    let mut streamed_frames = 0_u64;
    loop {
        let n = full_streamer.read_block(&mut big_l, &mut big_r);
        if n == 0 {
            break;
        }
        assert!(big_l[0].is_finite() && big_l[n - 1].is_finite());
        streamed_frames += n as u64;
    }
    assert_eq!(streamed_frames, u64::from(RATE) * 150);
    assert!(full_streamer.scratch_memory_bytes() < 512 * 1024);
    assert!(total_checked > 0);
}

#[test]
fn repitch_shifts_frequency_accurately_at_2x_and_half_speed_without_clicks() {
    let frames = RATE as usize; // 1.0 s
    let pcm = make_stereo_sine(frames, 220.0, 0.7);
    let warp_map = WarpMap::new(RATE, frames as u64, 120.0).unwrap();

    // 2x speed (0.5x duration): 220 Hz -> 440 Hz.
    let mut fast = WarpStreamer::new(
        Arc::clone(&pcm),
        warp_map.clone(),
        WarpAlgorithm::RePitch,
        WarpConfig {
            playback_bpm: Some(240.0),
            ..Default::default()
        },
    );
    let (fast_l, fast_r) = render_all(&mut fast, 256);
    assert_eq!(fast_l.len(), frames / 2);
    assert_eq!(fast_l, fast_r);
    let hz_fast = estimate_dominant_hz(&fast_l[2_048..18_432], RATE, 350.0, 520.0);
    assert!(
        (hz_fast - 440.0).abs() <= 1.0,
        "expected ~440 Hz at 2x speed, got {hz_fast:.2} Hz"
    );
    let max_step_fast = fast_l[100..fast_l.len() - 100]
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0_f32, f32::max);
    // Theoretical max derivative of 0.7 * sin(2*pi*440*t) is ~0.0403 per sample.
    assert!(
        max_step_fast < 0.06,
        "unexpected click in 2x RePitch: max step {max_step_fast}"
    );

    // 0.5x speed (2.0x duration): 220 Hz -> 110 Hz.
    let mut slow = WarpStreamer::new(
        pcm,
        warp_map,
        WarpAlgorithm::RePitch,
        WarpConfig {
            playback_bpm: Some(60.0),
            ..Default::default()
        },
    );
    let (slow_l, _) = render_all(&mut slow, 333); // intentionally non-power-of-two block size
    assert_eq!(slow_l.len(), frames * 2);
    let hz_slow = estimate_dominant_hz(&slow_l[4_096..36_864], RATE, 70.0, 180.0);
    assert!(
        (hz_slow - 110.0).abs() <= 1.0,
        "expected ~110 Hz at 0.5x speed, got {hz_slow:.2} Hz"
    );
    let max_step_slow = slow_l[100..slow_l.len() - 100]
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        max_step_slow < 0.03,
        "unexpected click in 0.5x RePitch: max step {max_step_slow}"
    );
}

#[test]
fn beats_preserves_transient_onset_timing_at_0_75x_and_1_33x_without_double_triggers() {
    let frames = RATE as usize * 2; // 2.0 s
    let hits = [4_800_usize, 24_000, 43_200, 62_400];
    let pcm = make_percussive_loop(frames, &hits);

    let tcfg = MultiBandTransientConfig::with_sample_rate(RATE);
    let detected = detect_transients_multiband(&pcm, &tcfg);
    assert_eq!(
        detected.len(),
        hits.len(),
        "source transients: {detected:?}"
    );

    let warp_map = WarpMap::new(RATE, frames as u64, 120.0).unwrap();

    // Test both 0.75x duration (160 BPM) and 1.333x duration (90 BPM), with both explicit
    // transients and automatic lazy detection.
    for (bpm, ratio, pass_explicit) in [
        (160.0_f64, 0.75_f64, true),
        (90.0_f64, 4.0 / 3.0, true),
        (160.0_f64, 0.75_f64, false),
        (90.0_f64, 4.0 / 3.0, false),
    ] {
        let cfg = WarpConfig {
            playback_bpm: Some(bpm),
            transients: pass_explicit.then(|| detected.clone()),
            ..Default::default()
        };
        let mut streamer = WarpStreamer::new(
            Arc::clone(&pcm),
            warp_map.clone(),
            WarpAlgorithm::Beats,
            cfg,
        );
        let (out_l, out_r) = render_all(&mut streamer, 512);
        assert!(out_l.iter().all(|s| s.is_finite()));
        assert!(out_r.iter().all(|s| s.is_finite()));

        let out_pcm = Pcm::new(1, out_l.into_boxed_slice()).unwrap();
        let out_markers = detect_transients_multiband(&out_pcm, &tcfg);
        assert_eq!(
            out_markers.len(),
            hits.len(),
            "bpm={bpm}, explicit={pass_explicit}: expected {} hits (no double triggers), got {out_markers:?}",
            hits.len()
        );
        for (marker, &src_hit) in out_markers.iter().zip(&hits) {
            let expected = (src_hit as f64 * ratio).round() as u64;
            assert!(
                marker.frame.abs_diff(expected) <= 256,
                "bpm={bpm}, explicit={pass_explicit}: onset {} too far from expected {expected}",
                marker.frame
            );
        }
    }
}

#[test]
fn monophonic_psola_preserves_220hz_pitch_at_1_5x_and_0_75x_and_supports_pitch_shift() {
    let frames = RATE as usize; // 1.0 s
                                // Harmonic-rich monophonic tone at 220 Hz.
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f64 / f64::from(RATE);
        let s = (0.65 * (TAU * 220.0 * t).sin()
            + 0.20 * (TAU * 440.0 * t).sin()
            + 0.10 * (TAU * 660.0 * t).sin()) as f32;
        samples.push(s);
        samples.push(s);
    }
    let pcm = Arc::new(Pcm::new(2, samples.into_boxed_slice()).unwrap());
    let warp_map = WarpMap::new(RATE, frames as u64, 120.0).unwrap();

    // 1.5x stretch (80 BPM -> 72,000 frames)
    let mut stretched = WarpStreamer::new(
        Arc::clone(&pcm),
        warp_map.clone(),
        WarpAlgorithm::Monophonic,
        WarpConfig {
            playback_bpm: Some(80.0),
            ..Default::default()
        },
    );
    let (s_l, s_r) = render_all(&mut stretched, 512);
    assert_eq!(s_l.len(), (frames * 3) / 2);
    assert!(s_l.iter().all(|v| v.is_finite()) && s_r.iter().all(|v| v.is_finite()));
    let hz_15 = estimate_dominant_hz(&s_l[8_192..40_960], RATE, 150.0, 320.0);
    assert!(
        (hz_15 - 220.0).abs() <= 2.0,
        "Monophonic 1.5x drifted from 220 Hz: got {hz_15:.2} Hz"
    );

    // 0.75x compression (160 BPM -> 36,000 frames)
    let mut compressed = WarpStreamer::new(
        Arc::clone(&pcm),
        warp_map.clone(),
        WarpAlgorithm::Monophonic,
        WarpConfig {
            playback_bpm: Some(160.0),
            ..Default::default()
        },
    );
    let (c_l, _) = render_all(&mut compressed, 512);
    assert_eq!(c_l.len(), (frames * 3) / 4);
    assert!(c_l.iter().all(|v| v.is_finite()));
    let hz_075 = estimate_dominant_hz(&c_l[4_096..24_576], RATE, 150.0, 320.0);
    assert!(
        (hz_075 - 220.0).abs() <= 2.0,
        "Monophonic 0.75x drifted from 220 Hz: got {hz_075:.2} Hz"
    );

    // Pitch shift +12 semitones at 1.0x tempo: 220 Hz -> ~440 Hz.
    let mut octave_up = WarpStreamer::new(
        pcm,
        warp_map,
        WarpAlgorithm::Monophonic,
        WarpConfig::default(),
    );
    octave_up.set_pitch_semitones(12.0);
    assert!((octave_up.pitch_semitones() - 12.0).abs() < 1e-6);
    let (p_l, _) = render_all(&mut octave_up, 512);
    let hz_oct = estimate_dominant_hz(&p_l[8_192..32_768], RATE, 360.0, 520.0);
    assert!(
        (hz_oct - 440.0).abs() <= 4.0,
        "Monophonic +12st expected ~440 Hz, got {hz_oct:.2} Hz"
    );
}

#[test]
fn polyphonic_maintains_stereo_phase_coherence_and_bounded_amplitude_on_unit_chord() {
    let frames = RATE as usize; // 1.0 s
    let delay_samples = 12_usize;
    let chord_sample = |frame: usize| -> f32 {
        let t = frame as f64 / f64::from(RATE);
        let raw = (TAU * 261.63 * t).sin()
            + (TAU * 329.63 * t).sin()
            + (TAU * 392.00 * t).sin()
            + (TAU * 523.25 * t).sin();
        (raw * 0.25) as f32 // strictly bounded <= 1.0 unit chord
    };

    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let l = chord_sample(i);
        let r = if i >= delay_samples {
            chord_sample(i - delay_samples)
        } else {
            0.0
        };
        samples.push(l);
        samples.push(r);
    }
    let pcm = Arc::new(Pcm::new(2, samples.into_boxed_slice()).unwrap());

    // Non-uniform multi-anchor warp map.
    let warp_map = WarpMap::from_anchors(
        RATE,
        frames as u64,
        120.0,
        vec![
            WarpAnchor {
                source_frame: 0,
                beat: 0.0,
            },
            WarpAnchor {
                source_frame: 18_000,
                beat: 1.0,
            },
            WarpAnchor {
                source_frame: frames as u64,
                beat: 2.0,
            },
        ],
    )
    .unwrap();

    for bpm in [90.0_f64, 120.0, 150.0] {
        let mut streamer = WarpStreamer::new(
            Arc::clone(&pcm),
            warp_map.clone(),
            WarpAlgorithm::Polyphonic,
            WarpConfig {
                playback_bpm: Some(bpm),
                ..Default::default()
            },
        );
        let (out_l, out_r) = render_all(&mut streamer, 512);
        assert!(!out_l.is_empty());

        let mut peak = 0.0_f32;
        for (&l, &r) in out_l.iter().zip(&out_r) {
            assert!(l.is_finite() && r.is_finite(), "NaN/Inf in Polyphonic");
            peak = peak.max(l.abs()).max(r.abs());
        }
        assert!(
            peak <= 1.5,
            "Polyphonic peak {peak} exceeded 1.5 bound on unit chord at bpm={bpm}"
        );

        // Verify inter-channel phase coherence at the original 12-sample stereo ITD.
        let start = 4_096.min(out_l.len() / 4);
        let end = out_l.len().saturating_sub(4_096).max(start + 1_024);
        let mut dot = 0.0_f64;
        let mut el = 0.0_f64;
        let mut er = 0.0_f64;
        for i in start..(end - delay_samples) {
            let l = f64::from(out_l[i]);
            let r = f64::from(out_r[i + delay_samples]);
            dot += l * r;
            el += l * l;
            er += r * r;
        }
        let corr = dot / (el * er).sqrt().max(1e-12);
        assert!(
            corr > 0.95,
            "Polyphonic stereo L/R phase coherence degraded at bpm={bpm}: corr={corr:.4}"
        );
    }
}

#[test]
fn texture_handles_extreme_stretch_ratios_smoothly_without_clicks_or_nans() {
    let frames = RATE as usize; // 1.0 s
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f64 / f64::from(RATE);
        let l = (0.4 * (TAU * 220.0 * t).sin() + 0.3 * (TAU * 329.63 * t).sin()) as f32;
        let r = (0.4 * (TAU * 220.0 * t).sin() + 0.3 * (TAU * 440.0 * t).sin()) as f32;
        samples.push(l);
        samples.push(r);
    }
    let pcm = Arc::new(Pcm::new(2, samples.into_boxed_slice()).unwrap());
    let warp_map = WarpMap::new(RATE, frames as u64, 120.0).unwrap();

    // Test 0.25x duration (480 BPM), 4.0x duration (30 BPM), 0.125x (960 BPM), and 8.0x (15 BPM).
    for (bpm, expected_ratio) in [
        (480.0_f64, 0.25_f64),
        (30.0_f64, 4.0_f64),
        (960.0_f64, 0.125_f64),
        (15.0_f64, 8.0_f64),
    ] {
        let mut streamer = WarpStreamer::new(
            Arc::clone(&pcm),
            warp_map.clone(),
            WarpAlgorithm::Texture,
            WarpConfig {
                playback_bpm: Some(bpm),
                texture_grain_ms: 45.0,
                texture_flux: 0.2,
                ..Default::default()
            },
        );
        let expected_len = (frames as f64 * expected_ratio).round() as usize;
        let (out_l, out_r) = render_all(&mut streamer, 1_024);
        assert_eq!(out_l.len(), expected_len);

        let mut peak = 0.0_f32;
        let mut sum_sq = 0.0_f64;
        for (&l, &r) in out_l.iter().zip(&out_r) {
            assert!(
                l.is_finite() && r.is_finite(),
                "NaN/Inf in Texture bpm={bpm}"
            );
            peak = peak.max(l.abs()).max(r.abs());
            sum_sq += f64::from(l).powi(2) + f64::from(r).powi(2);
        }
        assert!(peak <= 1.5, "Texture peak {peak} > 1.5 at bpm={bpm}");
        let rms = (sum_sq / (out_l.len() * 2) as f64).sqrt();
        assert!(
            rms > 0.1,
            "Texture output unexpectedly silent (rms={rms}) at bpm={bpm}"
        );

        let max_jump = out_l
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_jump < 0.25,
            "Texture click detected at bpm={bpm}: max sample jump {max_jump}"
        );
    }
}

#[test]
fn detect_transients_multiband_hits_impulses_sub_5ms_and_rejects_steady_sine_and_noise() {
    let frames = RATE as usize * 2; // 2.0 s
    let impulses = [2_048_usize, 18_000, 42_500, 71_000];
    let mut mono = vec![0.0_f32; frames];
    for &idx in &impulses {
        mono[idx] = 0.9;
        mono[idx + 1] = -0.45;
    }
    let pcm = Pcm::new(1, mono.into_boxed_slice()).unwrap();
    let cfg = MultiBandTransientConfig::with_sample_rate(RATE);
    let markers = detect_transients_multiband(&pcm, &cfg);
    assert_eq!(markers.len(), impulses.len(), "markers: {markers:?}");
    for (m, &expected) in markers.iter().zip(&impulses) {
        assert!(
            m.frame.abs_diff(expected as u64) <= 256,
            "impulse at {expected} detected at {} (> 256 frames off)",
            m.frame
        );
        assert!(m.strength > 0.0 && m.strength <= 1.0 && m.strength.is_finite());
    }

    // Also test percussive hits spanning distinct low (kick), mid (snare), and high (hat) bands.
    let mut multi_band = vec![0.0_f32; frames];
    // Kick at 10,000 (~90 Hz decaying burst)
    for k in 0..4_000 {
        let t = k as f64 / f64::from(RATE);
        multi_band[10_000 + k] += (0.9 * (-t * 25.0).exp() * (TAU * 90.0 * t).sin()) as f32;
    }
    // Mid pluck at 35,000 (~900 Hz burst)
    for k in 0..3_000 {
        let t = k as f64 / f64::from(RATE);
        multi_band[35_000 + k] += (0.85 * (-t * 35.0).exp() * (TAU * 900.0 * t).sin()) as f32;
    }
    // Hi-hat at 60,000 (~6 kHz burst)
    for k in 0..2_000 {
        let t = k as f64 / f64::from(RATE);
        multi_band[60_000 + k] += (0.8 * (-t * 60.0).exp() * (TAU * 6_000.0 * t).sin()) as f32;
    }
    let mb_pcm = Pcm::new(1, multi_band.into_boxed_slice()).unwrap();
    let mb_markers = detect_transients_multiband(&mb_pcm, &cfg);
    let expected_mb = [10_000_u64, 35_000, 60_000];
    assert_eq!(mb_markers.len(), 3, "multiband markers: {mb_markers:?}");
    for (m, &exp) in mb_markers.iter().zip(&expected_mb) {
        assert!(
            m.frame.abs_diff(exp) <= 256,
            "expected near {exp}, got {}",
            m.frame
        );
    }

    // Zero false positives on steady sine waves (20 Hz, 50 Hz, 440 Hz, 5 kHz, 10 kHz).
    for hz in [20.0_f64, 50.0, 440.0, 5_000.0, 10_000.0] {
        let sine: Vec<f32> = (0..frames)
            .map(|n| 0.5 * (TAU * hz * n as f64 / f64::from(RATE)).sin() as f32)
            .collect();
        let sine_pcm = Pcm::new(1, sine.into_boxed_slice()).unwrap();
        let found = detect_transients_multiband(&sine_pcm, &cfg);
        assert!(
            found.is_empty(),
            "expected 0 false positives on steady {hz} Hz sine, got {found:?}"
        );
    }

    // Zero false positives on steady deterministic broadband white noise.
    let mut state = 0x1234_5678_9ABC_DEF0_u64;
    let mut noise = Vec::with_capacity(frames);
    for _ in 0..frames {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let unit = ((state >> 33) as f64) / ((1_u64 << 31) as f64); // [0, 1)
        noise.push((0.3 * (2.0 * unit - 1.0)) as f32);
    }
    let noise_pcm = Pcm::new(1, noise.into_boxed_slice()).unwrap();
    let noise_markers = detect_transients_multiband(&noise_pcm, &cfg);
    assert!(
        noise_markers.is_empty(),
        "expected 0 false positives on steady white noise, got {noise_markers:?}"
    );
}

#[test]
fn warp_streamer_and_multiband_detector_never_panic_on_edge_and_nan_inputs() {
    let all_modes = [
        WarpAlgorithm::RePitch,
        WarpAlgorithm::Beats,
        WarpAlgorithm::Monophonic,
        WarpAlgorithm::Polyphonic,
        WarpAlgorithm::Texture,
    ];

    // 1. Empty clip.
    let empty = Arc::new(Pcm::new(1, Box::new([])).unwrap());
    let empty_map = WarpMap::new(RATE, 0, 120.0).unwrap();
    for mode in all_modes {
        let mut s = WarpStreamer::new(
            Arc::clone(&empty),
            empty_map.clone(),
            mode,
            WarpConfig::default(),
        );
        let mut l = [1.0_f32; 64];
        let mut r = [1.0_f32; 32];
        assert_eq!(s.read_block(&mut l, &mut r), 0);
        assert!(l[..32].iter().all(|&v| v == 0.0));
        assert!(r.iter().all(|&v| v == 0.0));
        s.seek(999);
        assert_eq!(s.read_block(&mut l, &mut r), 0);
    }

    // 2. Tiny mono clip with NaN / Inf / extreme samples + NaN config & pitch.
    let weird = Arc::new(
        Pcm::new(
            1,
            Box::new([f32::NAN, f32::INFINITY, -0.5, 0.5, f32::NEG_INFINITY, 0.25]),
        )
        .unwrap(),
    );
    let weird_map = WarpMap::new(RATE, weird.available_frames(), 120.0).unwrap();
    let mut streamer = WarpStreamer::new(
        Arc::clone(&weird),
        weird_map,
        WarpAlgorithm::RePitch,
        WarpConfig {
            playback_bpm: Some(f64::NAN),
            pitch_semitones: f32::NAN,
            max_block_size: 0,
            transients: None,
            texture_grain_ms: f32::INFINITY,
            texture_flux: f32::NEG_INFINITY,
        },
    );
    for mode in all_modes {
        streamer.set_algorithm(mode);
        streamer.set_pitch_semitones(f32::INFINITY);
        streamer.set_playback_bpm(Some(-10.0));
        streamer.seek(0);
        let mut l = [0.0_f32; 128];
        let mut r = [0.0_f32; 128];
        let written = streamer.read_block(&mut l, &mut r);
        assert!(written <= 128);
        assert!(l.iter().all(|v| v.is_finite()));
        assert!(r.iter().all(|v| v.is_finite()));
    }

    // 3. Mid-stream dynamic algorithm switching over a real stereo clip.
    let stereo = make_stereo_sine(RATE as usize, 220.0, 0.5);
    let map = WarpMap::new(RATE, RATE as u64, 120.0).unwrap();
    let mut dyn_streamer = WarpStreamer::new(
        &*stereo,
        map,
        WarpAlgorithm::RePitch,
        WarpConfig {
            playback_bpm: Some(100.0),
            ..Default::default()
        },
    );
    let mut l = [0.0_f32; 512];
    let mut r = [0.0_f32; 512];
    for mode in all_modes {
        dyn_streamer.set_algorithm(mode);
        let n = dyn_streamer.read_block(&mut l, &mut r);
        assert_eq!(n, 512);
        assert!(l.iter().all(|v| v.is_finite()));
        assert!(r.iter().all(|v| v.is_finite()));
    }

    // 4. Multi-band detector edge/NaN/overflow resilience.
    let bad_cfg = MultiBandTransientConfig {
        sample_rate: RATE,
        sensitivity: f32::NAN,
        min_gap_ms: f32::NEG_INFINITY,
        noise_floor: f32::NAN,
        hop_frames: 0,
        window_hops: usize::MAX,
        low_crossover_hz: f32::NAN,
        high_crossover_hz: f32::INFINITY,
        band_weights: [f32::NAN, -1.0, f32::INFINITY],
    };
    let m = detect_transients_multiband(&weird, &bad_cfg);
    assert!(m
        .iter()
        .all(|t| t.strength.is_finite() && (0.0..=1.0).contains(&t.strength)));
    assert!(
        detect_transients_multiband(&empty, &MultiBandTransientConfig::with_sample_rate(0))
            .is_empty()
    );
}
