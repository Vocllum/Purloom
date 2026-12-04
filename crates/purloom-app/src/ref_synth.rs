use std::f32::consts::TAU;

const SEED_KICK: u64 = 0x51A7_9C2E_D341_8B07;
const SEED_SNARE: u64 = 0x9E37_79B9_7F4A_7C15;
const SEED_GUITAR: u64 = 0xA409_3822_299F_31D0;
const SEED_VOCAL: u64 = 0x243F_6A88_85A3_08D3;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 16) as u32
    }

    fn bipolar(&mut self) -> f32 {
        (self.next_u32() as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

fn midi_to_hz(midi: f32) -> f32 {
    440.0 * 2.0_f32.powf((midi - 69.0) / 12.0)
}

#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn bandpass(rate: f32, freq: f32, q: f32) -> Self {
        let w0 = TAU * (freq / rate).clamp(0.001, 0.45);
        let alpha = w0.sin() / (2.0 * q.max(0.5));
        let cos_w0 = w0.cos();
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b1: 0.0,
            b2: -alpha / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn set_bandpass(&mut self, rate: f32, freq: f32, q: f32) {
        let w0 = TAU * (freq / rate).clamp(0.001, 0.45);
        let alpha = w0.sin() / (2.0 * q.max(0.5));
        let cos_w0 = w0.cos();
        let a0 = 1.0 + alpha;
        self.b0 = alpha / a0;
        self.b1 = 0.0;
        self.b2 = -alpha / a0;
        self.a1 = (-2.0 * cos_w0) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

pub(crate) fn synth_kick_groove(rate: u32, bars: usize) -> Vec<f32> {
    let r = rate as f32;
    let beat_frames = (r * 0.5).round() as usize;
    let total_frames = bars.max(1) * 4 * beat_frames;
    let mut out = vec![0.0_f32; total_frames];
    let mut rng = Rng::new(SEED_KICK);

    // 2-bar rhythmic pattern (beats 0..8), repeated across `bars`.
    const PATTERN: [(f32, f32); 11] = [
        (0.0, 0.98),
        (1.0, 0.85),
        (2.0, 0.92),
        (3.0, 0.83),
        (3.75, 0.56),
        (4.0, 1.00),
        (5.0, 0.84),
        (5.5, 0.64),
        (6.0, 0.93),
        (7.0, 0.86),
        (7.75, 0.62),
    ];

    let max_hit_frames = (r * 0.44) as usize;
    let two_bar_cycles = (bars + 1) / 2;

    for cycle in 0..two_bar_cycles {
        for &(beat_off, vel) in &PATTERN {
            let start = ((cycle as f32 * 8.0 + beat_off) * beat_frames as f32).round() as usize;
            if start >= total_frames {
                continue;
            }
            let len = max_hit_frames.min(total_frames - start);
            let mut phase = 0.0_f32;
            let mut prev_noise = 0.0_f32;
            for i in 0..len {
                let t = i as f32 / r;
                let atk = (t / 0.0018).min(1.0);
                let rel = if i + 192 > len {
                    (len - i) as f32 / 192.0
                } else {
                    1.0
                };
                let freq = 46.0 + 108.0 * (-t / 0.034).exp();
                phase += TAU * freq / r;

                let n = rng.bipolar();
                let hp_noise = n - prev_noise * 0.72;
                prev_noise = n;
                let click =
                    (-t / 0.0038).exp() * (0.28 * (t * 1720.0 * TAU).sin() + 0.24 * hp_noise);

                let sub_env = (-t / 0.145).exp();
                let body = ((phase.sin() + 0.24 * (2.0 * phase).sin()) * 1.45).tanh() * sub_env;
                let tail = (phase * 0.995).sin() * (-t / 0.29).exp() * 0.16;

                let sample = (click + body * 0.84 + tail) * atk * rel * vel * 0.88;
                out[start + i] = (out[start + i] + sample).clamp(-0.96, 0.96);
            }
        }
    }

    out
}

pub(crate) fn synth_snare_groove(rate: u32, bars: usize) -> Vec<f32> {
    let r = rate as f32;
    let beat_frames = (r * 0.5).round() as usize;
    let total_frames = bars.max(1) * 4 * beat_frames;
    let mut out = vec![0.0_f32; total_frames * 2];
    let mut rng_l = Rng::new(SEED_SNARE);
    let mut rng_r = Rng::new(SEED_SNARE ^ 0xD1B5_4A32_D192_ED03);

    // Backbeats, pocket ghost hits, and bar-2 turnaround fill.
    const PATTERN: [(f32, f32, f32); 10] = [
        (1.0, 0.95, 1.00),
        (1.75, 0.29, 0.62),
        (2.5, 0.25, 0.58),
        (3.0, 0.91, 0.95),
        (4.75, 0.31, 0.65),
        (5.0, 0.98, 1.00),
        (6.5, 0.27, 0.60),
        (7.0, 0.93, 0.96),
        (7.5, 0.64, 0.85),
        (7.75, 0.82, 0.96),
    ];

    let max_hit_frames = (r * 0.36) as usize;
    let two_bar_cycles = (bars + 1) / 2;

    for cycle in 0..two_bar_cycles {
        for &(beat_off, vel, bright) in &PATTERN {
            let start = ((cycle as f32 * 8.0 + beat_off) * beat_frames as f32).round() as usize;
            if start >= total_frames {
                continue;
            }
            let len = max_hit_frames.min(total_frames - start);
            let mut ph1 = 0.0_f32;
            let mut ph2 = 0.0_f32;
            let mut hp_l = 0.0_f32;
            let mut hp_r = 0.0_f32;
            let mut lp_l = 0.0_f32;
            let mut lp_r = 0.0_f32;
            let mut wire_bp_l = Biquad::bandpass(r, 2900.0 * (0.75 + 0.25 * bright), 0.95);
            let mut wire_bp_r = Biquad::bandpass(r, 3150.0 * (0.75 + 0.25 * bright), 0.95);

            let wire_tau = 0.08 + 0.10 * bright;
            for i in 0..len {
                let t = i as f32 / r;
                let atk = (t / 0.0012).min(1.0);
                let rel = if i + 192 > len {
                    (len - i) as f32 / 192.0
                } else {
                    1.0
                };

                let f1 = 120.0 + 68.0 * (-t / 0.024).exp();
                let f2 = 225.0 + 96.0 * (-t / 0.019).exp();
                ph1 += TAU * f1 / r;
                ph2 += TAU * f2 / r;

                let shell = (ph1.sin() * 0.72 + ph2.sin() * 0.32) * (-t / 0.082).exp();
                let stick = (t * 1050.0 * TAU).sin() * (-t / 0.0028).exp() * 0.42;

                let nl = rng_l.bipolar();
                let nr = rng_r.bipolar();
                hp_l = nl - 0.84 * hp_l;
                hp_r = nr - 0.84 * hp_r;
                lp_l = lp_l * 0.42 + hp_l * 0.58;
                lp_r = lp_r * 0.42 + hp_r * 0.58;

                let wl = wire_bp_l.process(lp_l) * 1.45 + lp_l * 0.45;
                let wr = wire_bp_r.process(lp_r) * 1.45 + lp_r * 0.45;
                let wire_env = (-t / wire_tau).exp();
                let room_env = (-t / 0.24).exp() * 0.10;

                let sl = ((shell + stick + wl * (wire_env + room_env) * bright) * 1.15).tanh()
                    * atk
                    * rel
                    * vel
                    * 0.84;
                let sr = ((shell + stick + wr * (wire_env + room_env) * bright) * 1.15).tanh()
                    * atk
                    * rel
                    * vel
                    * 0.84;

                let idx = (start + i) * 2;
                out[idx] = (out[idx] + sl).clamp(-0.96, 0.96);
                out[idx + 1] = (out[idx + 1] + sr).clamp(-0.96, 0.96);
            }
        }
    }

    out
}

fn render_karplus_pluck(
    rate: f32,
    midi: f32,
    vel: f32,
    dur_sec: f32,
    pick_pos: f32,
    rng: &mut Rng,
) -> Vec<f32> {
    let freq = midi_to_hz(midi);
    let len = (rate * dur_sec).round() as usize;
    if len == 0 {
        return Vec::new();
    }
    let period = (rate / freq).max(2.0);
    let delay_len = (period.floor() as usize).max(2);
    let frac = period - delay_len as f32;

    let mut ring = vec![0.0_f32; delay_len + 1];
    let comb_offset =
        ((delay_len as f32 * pick_pos.clamp(0.08, 0.45)).round() as usize).clamp(1, delay_len - 1);

    let mut raw = vec![0.0_f32; delay_len];
    let mut lp = 0.0_f32;
    for s in &mut raw {
        lp = lp * 0.38 + rng.bipolar() * 0.62;
        *s = lp;
    }
    for i in 0..delay_len {
        let pick_comb = raw[i] - 0.68 * raw[(i + delay_len - comb_offset) % delay_len];
        let pluck_shape = (std::f32::consts::PI * (i as f32 / delay_len as f32)).sin();
        ring[i] = (pick_comb * 0.85 + pluck_shape * 0.35) * vel;
    }

    let damp = (0.9935 + 0.0042 * (1.0 - ((midi - 40.0) / 48.0).clamp(0.0, 1.0))).min(0.9978);
    let mut out = Vec::with_capacity(len);
    let mut body_1 = Biquad::bandpass(rate, 195.0, 1.6);
    let mut body_2 = Biquad::bandpass(rate, 430.0, 2.2);
    let mut cursor = 0_usize;
    let mut prev = 0.0_f32;

    for i in 0..len {
        let next = (cursor + 1) % delay_len;
        let sample = ring[cursor] * (1.0 - frac) + ring[next] * frac;
        let filtered = damp * 0.5 * (sample + prev);
        prev = sample;
        ring[cursor] = filtered;
        cursor = next;

        let t = i as f32 / rate;
        let pick_trans = (-t / 0.0045).exp() * 0.25 * rng.bipolar() * vel;
        let body = body_1.process(sample) * 0.22 + body_2.process(sample) * 0.14;
        let rel = if i + 512 > len {
            (len - i) as f32 / 512.0
        } else {
            1.0
        };
        out.push((sample * 0.86 + body + pick_trans) * rel);
    }
    out
}

pub(crate) fn synth_guitar_riff(rate: u32, bars: usize) -> Vec<f32> {
    let r = rate as f32;
    let beat_frames = (r * 0.5).round() as usize;
    let total_frames = bars.max(1) * 4 * beat_frames;
    let mut out = vec![0.0_f32; total_frames * 2];
    let mut rng = Rng::new(SEED_GUITAR);

    struct GuitarNote {
        beat: f32,
        midi: f32,
        vel: f32,
        dur_beats: f32,
        pan: f32,
    }

    // 4-bar acoustic/electric strummed + fingerpicked pattern in Dm9 -> Bbmaj7 -> Fmaj9 -> C6/Am7.
    let mut events: Vec<GuitarNote> = Vec::new();
    let chords: [(f32, [f32; 5], [f32; 6]); 4] = [
        // Bar 0: Dm9
        (
            0.0,
            [50.0, 57.0, 62.0, 64.0, 69.0],
            [64.0, 69.0, 62.0, 64.0, 65.0, 69.0],
        ),
        // Bar 1: Bbmaj7
        (
            4.0,
            [46.0, 53.0, 58.0, 62.0, 69.0],
            [62.0, 65.0, 69.0, 65.0, 62.0, 60.0],
        ),
        // Bar 2: Fmaj9
        (
            8.0,
            [41.0, 48.0, 53.0, 60.0, 67.0],
            [60.0, 64.0, 67.0, 69.0, 67.0, 64.0],
        ),
        // Bar 3: C6 -> Am7 turnaround
        (
            12.0,
            [48.0, 55.0, 60.0, 64.0, 69.0],
            [64.0, 67.0, 69.0, 72.0, 69.0, 64.0],
        ),
    ];

    for &(bar_beat, strum, arp) in &chords {
        for (s_idx, &midi) in strum.iter().enumerate() {
            events.push(GuitarNote {
                beat: bar_beat + s_idx as f32 * 0.032,
                midi,
                vel: 0.78 - s_idx as f32 * 0.04,
                dur_beats: 2.2,
                pan: -0.30 + s_idx as f32 * 0.14,
            });
        }
        // Upstroke accent on beat 2.0
        for (s_idx, &midi) in strum.iter().skip(1).enumerate() {
            events.push(GuitarNote {
                beat: bar_beat + 2.0 + (3 - s_idx) as f32 * 0.025,
                midi,
                vel: 0.56,
                dur_beats: 1.4,
                pan: 0.28 - s_idx as f32 * 0.15,
            });
        }
        let arp_beats = [0.75, 1.25, 1.625, 2.5, 3.0, 3.5];
        for (a_idx, (&ab, &midi)) in arp_beats.iter().zip(arp.iter()).enumerate() {
            events.push(GuitarNote {
                beat: bar_beat + ab,
                midi,
                vel: 0.62 + if a_idx % 2 == 0 { 0.12 } else { 0.0 },
                dur_beats: 1.15,
                pan: if a_idx % 2 == 0 { -0.22 } else { 0.24 },
            });
        }
    }

    let four_bar_cycles = (bars + 3) / 4;
    for cycle in 0..four_bar_cycles {
        for ev in &events {
            let start = ((cycle as f32 * 16.0 + ev.beat) * beat_frames as f32).round() as usize;
            if start >= total_frames {
                continue;
            }
            let max_dur = ((total_frames - start) as f32 / r).min(ev.dur_beats * 0.5);
            let mono = render_karplus_pluck(r, ev.midi, ev.vel, max_dur, 0.19, &mut rng);
            let gain_l = (0.5 - 0.5 * ev.pan).sqrt() * 0.42;
            let gain_r = (0.5 + 0.5 * ev.pan).sqrt() * 0.42;
            let haas = 5_usize;
            for (i, &s) in mono.iter().enumerate() {
                let frame = start + i;
                if frame >= total_frames {
                    break;
                }
                let s_delayed = if i >= haas { mono[i - haas] } else { 0.0 };
                let (sl, sr) = if ev.pan >= 0.0 {
                    (s_delayed * gain_l, s * gain_r)
                } else {
                    (s * gain_l, s_delayed * gain_r)
                };
                out[frame * 2] = (out[frame * 2] + sl).clamp(-0.95, 0.95);
                out[frame * 2 + 1] = (out[frame * 2 + 1] + sr).clamp(-0.95, 0.95);
            }
        }
    }

    out
}

#[derive(Clone, Copy)]
struct VowelFormant {
    f1: f32,
    f2: f32,
    f3: f32,
}

const VOWEL_AH: VowelFormant = VowelFormant {
    f1: 730.0,
    f2: 1090.0,
    f3: 2440.0,
};
const VOWEL_EH: VowelFormant = VowelFormant {
    f1: 530.0,
    f2: 1840.0,
    f3: 2480.0,
};
const VOWEL_OH: VowelFormant = VowelFormant {
    f1: 570.0,
    f2: 840.0,
    f3: 2410.0,
};
const VOWEL_OO: VowelFormant = VowelFormant {
    f1: 310.0,
    f2: 870.0,
    f3: 2240.0,
};

struct VocalPhrase {
    start_beat: f32,
    end_beat: f32,
    midi_start: f32,
    midi_end: f32,
    vowel: VowelFormant,
    vel: f32,
    vib_cents: f32,
}

pub(crate) fn synth_vocal_take(rate: u32, frames: usize, take_idx: usize) -> Vec<f32> {
    let r = rate as f32;
    let beat_frames = r * 0.5;
    let mut out = vec![0.0_f32; frames * 2];
    let mut rng = Rng::new(SEED_VOCAL ^ (take_idx as u64).wrapping_mul(0x9E37_79B9));

    let phrases: &[VocalPhrase] = match take_idx {
        0 => &[
            VocalPhrase {
                start_beat: 0.0,
                end_beat: 1.35,
                midi_start: 62.0,
                midi_end: 65.0,
                vowel: VOWEL_AH,
                vel: 0.86,
                vib_cents: 12.0,
            },
            VocalPhrase {
                start_beat: 1.85,
                end_beat: 3.15,
                midi_start: 69.0,
                midi_end: 67.0,
                vowel: VOWEL_EH,
                vel: 0.80,
                vib_cents: 14.0,
            },
            VocalPhrase {
                start_beat: 4.0,
                end_beat: 5.40,
                midi_start: 65.0,
                midi_end: 64.0,
                vowel: VOWEL_OH,
                vel: 0.88,
                vib_cents: 13.0,
            },
            VocalPhrase {
                start_beat: 5.90,
                end_beat: 7.55,
                midi_start: 62.0,
                midi_end: 69.0,
                vowel: VOWEL_AH,
                vel: 0.84,
                vib_cents: 16.0,
            },
        ],
        1 => &[
            VocalPhrase {
                start_beat: 0.25,
                end_beat: 1.25,
                midi_start: 69.0,
                midi_end: 72.0,
                vowel: VOWEL_EH,
                vel: 0.82,
                vib_cents: 14.0,
            },
            VocalPhrase {
                start_beat: 1.625,
                end_beat: 2.55,
                midi_start: 67.0,
                midi_end: 65.0,
                vowel: VOWEL_OO,
                vel: 0.74,
                vib_cents: 11.0,
            },
            VocalPhrase {
                start_beat: 3.00,
                end_beat: 4.30,
                midi_start: 65.0,
                midi_end: 69.0,
                vowel: VOWEL_AH,
                vel: 0.90,
                vib_cents: 15.0,
            },
            VocalPhrase {
                start_beat: 4.80,
                end_beat: 5.95,
                midi_start: 72.0,
                midi_end: 70.0,
                vowel: VOWEL_EH,
                vel: 0.85,
                vib_cents: 16.0,
            },
            VocalPhrase {
                start_beat: 6.30,
                end_beat: 7.65,
                midi_start: 69.0,
                midi_end: 65.0,
                vowel: VOWEL_OH,
                vel: 0.78,
                vib_cents: 18.0,
            },
        ],
        _ => &[
            VocalPhrase {
                start_beat: 0.0,
                end_beat: 2.15,
                midi_start: 65.0,
                midi_end: 74.0,
                vowel: VOWEL_OH,
                vel: 0.92,
                vib_cents: 18.0,
            },
            VocalPhrase {
                start_beat: 3.25,
                end_beat: 4.90,
                midi_start: 72.0,
                midi_end: 69.0,
                vowel: VOWEL_AH,
                vel: 0.84,
                vib_cents: 16.0,
            },
            VocalPhrase {
                start_beat: 5.45,
                end_beat: 7.75,
                midi_start: 67.0,
                midi_end: 62.0,
                vowel: VOWEL_OO,
                vel: 0.80,
                vib_cents: 20.0,
            },
        ],
    };

    let mut f1_filt = Biquad::bandpass(r, 730.0, 5.5);
    let mut f2_filt = Biquad::bandpass(r, 1090.0, 7.5);
    let mut f3_filt = Biquad::bandpass(r, 2440.0, 9.0);
    let mut prev_n = 0.0_f32;

    for ph in phrases {
        let s0 = (ph.start_beat * beat_frames).round() as usize;
        let s1 = ((ph.end_beat * beat_frames).round() as usize).min(frames);
        if s1 <= s0 {
            continue;
        }
        let len = s1 - s0;
        let mut phase_l = 0.0_f32;
        let mut phase_r = 0.0_f32;

        f1_filt.set_bandpass(r, ph.vowel.f1, 5.2);
        f2_filt.set_bandpass(r, ph.vowel.f2, 7.2);
        f3_filt.set_bandpass(r, ph.vowel.f3, 8.8);

        for i in 0..len {
            let t = i as f32 / r;
            let u = i as f32 / len as f32;
            let glide = (u * 4.5).min(1.0);
            let smooth_u = glide * glide * (3.0 - 2.0 * glide);
            let midi = ph.midi_start + (ph.midi_end - ph.midi_start) * smooth_u;

            let vib_onset = ((t - 0.08) / 0.14).clamp(0.0, 1.0);
            let vib_semi = (ph.vib_cents / 100.0)
                * vib_onset
                * (t * (5.1 + take_idx as f32 * 0.3) * TAU).sin();
            let hz_l = midi_to_hz(midi + vib_semi);
            let hz_r = hz_l * 1.0032;

            phase_l += hz_l / r;
            phase_r += hz_r / r;
            if phase_l >= 1.0 {
                phase_l -= 1.0;
            }
            if phase_r >= 1.0 {
                phase_r -= 1.0;
            }

            // Band-limited glottal harmonic stack (1..=10).
            let mut glot_l = 0.0_f32;
            let mut glot_r = 0.0_f32;
            for h in 1..=10 {
                let hf = h as f32;
                if hz_l * hf < r * 0.42 {
                    let w = 1.0 / hf.powf(1.12);
                    glot_l += (phase_l * hf * TAU).sin() * w;
                    glot_r += (phase_r * hf * TAU).sin() * w;
                }
            }

            let raw_n = rng.bipolar();
            let breath_hp = raw_n - 0.78 * prev_n;
            prev_n = raw_n;
            let consonant = (-t / 0.018).exp() * breath_hp * 0.42;

            let glot_mid = (glot_l + glot_r) * 0.5 + breath_hp * 0.08;
            let formant_body = f1_filt.process(glot_mid) * 1.45
                + f2_filt.process(glot_mid) * 0.95
                + f3_filt.process(glot_mid) * 0.42;

            let atk = (t / 0.014).min(1.0);
            let rel = if i + 1200 > len {
                (len - i) as f32 / 1200.0
            } else {
                1.0
            };
            let swell = 0.82 + 0.18 * (u * std::f32::consts::PI).sin();
            let env = atk * rel * swell * ph.vel;

            let sl = ((formant_body + glot_l * 0.22 + consonant) * env * 0.46).clamp(-0.92, 0.92);
            let sr =
                ((formant_body + glot_r * 0.22 + consonant * 0.92) * env * 0.46).clamp(-0.92, 0.92);

            let idx = (s0 + i) * 2;
            out[idx] = sl;
            out[idx + 1] = sr;
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::{synth_guitar_riff, synth_kick_groove, synth_snare_groove, synth_vocal_take};

    fn peak_and_rms(samples: &[f32]) -> (f32, f32) {
        let mut peak = 0.0_f32;
        let mut sq_sum = 0.0_f64;
        for &s in samples {
            peak = peak.max(s.abs());
            sq_sum += f64::from(s) * f64::from(s);
        }
        let rms = (sq_sum / samples.len().max(1) as f64).sqrt() as f32;
        (peak, rms)
    }

    #[test]
    fn kick_and_snare_grooves_have_strong_transients_and_dynamic_crest() {
        let kick = synth_kick_groove(48_000, 2);
        let snare = synth_snare_groove(48_000, 2);
        assert_eq!(kick.len(), 192_000);
        assert_eq!(snare.len(), 384_000);

        let (k_peak, k_rms) = peak_and_rms(&kick);
        let (s_peak, s_rms) = peak_and_rms(&snare);
        assert!(
            k_peak > 0.65 && k_rms > 0.08,
            "kick peak={k_peak} rms={k_rms}"
        );
        assert!(
            s_peak > 0.55 && s_rms > 0.04,
            "snare peak={s_peak} rms={s_rms}"
        );
        assert!(
            k_peak / k_rms > 2.0,
            "kick must have transient crest factor"
        );
        assert!(
            s_peak / s_rms > 3.0,
            "snare must have transient crest factor"
        );
    }

    #[test]
    fn guitar_riff_is_rich_stereo_and_non_flat() {
        let guitar = synth_guitar_riff(48_000, 4);
        assert_eq!(guitar.len(), 384_000 * 2);
        let (g_peak, g_rms) = peak_and_rms(&guitar);
        assert!(
            g_peak > 0.40 && g_rms > 0.06,
            "guitar peak={g_peak} rms={g_rms}"
        );
        let stereo_diff = guitar
            .chunks_exact(2)
            .take(48_000)
            .map(|lr| (lr[0] - lr[1]).abs())
            .fold(0.0_f32, f32::max);
        assert!(stereo_diff > 0.05, "guitar must be true stereo");
    }

    #[test]
    fn vocal_takes_have_distinct_phrasing_and_breath_pauses() {
        let t1 = synth_vocal_take(48_000, 192_000, 0);
        let t2 = synth_vocal_take(48_000, 192_000, 1);
        let t3 = synth_vocal_take(48_000, 192_000, 2);
        assert_eq!(t1.len(), 192_000 * 2);
        assert_ne!(t1, t2);
        assert_ne!(t2, t3);

        // Take 1 has a breath gap around beat 1.5 (frame 36,000..40,000).
        let breath_peak = t1[36_000 * 2..40_000 * 2]
            .iter()
            .fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!(
            breath_peak < 1e-4,
            "expected clean breath gap, got {breath_peak}"
        );

        // Take 3 is active during beat 0.5..1.5 and silent around beat 2.6 (frame 124,000).
        let (p3, r3) = peak_and_rms(&t3);
        assert!(p3 > 0.35 && r3 > 0.04, "take3 peak={p3} rms={r3}");
    }
}
