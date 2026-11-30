//! MIDI notes, comp takes, and browser showcase fixtures for `snapshot_showcase`.

use purloom_widgets::{FilterMode, OscWave};

use crate::snapshot::{
    BrowserCategory, BrowserItemVm, CompTakeVm, DeviceKindVm, DeviceParamVm, DevicePresetVm,
    DeviceVm, MidiNoteVm,
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum WaveProfile {
    Drums,
    Hats,
    Pad,
    Guitar,
    Master,
}

/// Generates realistic transient + exponential-decay min/max waveform peaks with a
/// continuous ~12% noise/body floor so waveforms read as musical audio, never click tracks.
pub(crate) fn synth_waveform_profile(
    seed: u64,
    count: usize,
    density: f32,
    profile: WaveProfile,
) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(count);
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x517C_C1B7_2722_0A95;
    let (beats, tau, floor) = match profile {
        WaveProfile::Drums => (16.0_f32, 0.25_f32, 0.12_f32),
        WaveProfile::Hats => (32.0_f32, 0.24_f32, 0.13_f32),
        WaveProfile::Pad => (4.0_f32, 1.35_f32, 0.22_f32),
        WaveProfile::Guitar => (12.0_f32, 0.65_f32, 0.13_f32),
        WaveProfile::Master => (28.0_f32, 0.34_f32, 0.14_f32),
    };
    let count_f = count.max(1) as f32;
    for i in 0..count {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        let r1 = ((s & 0xFFFF) as f32) / 65535.0;
        let r2 = (((s >> 16) & 0xFFFF) as f32) / 65535.0;
        let t = i as f32 / count_f;
        let beat_f = t * beats;
        let beat_idx = beat_f.floor() as u32;
        let phase = beat_f.fract();

        // Deterministic per-hit velocity accent so adjacent hits vary musically
        let accent_hash = ((beat_idx.wrapping_mul(2_654_435_761) ^ (seed as u32)) & 0xFF) as f32;
        let accent = 0.58 + 0.42 * (accent_hash / 255.0);

        let env = match profile {
            WaveProfile::Pad => {
                let swell =
                    0.45 + 0.55 * (t * std::f32::consts::TAU * 2.0 + seed as f32).sin().abs();
                swell * (0.35 + density * 0.45)
            }
            WaveProfile::Master => {
                let section_gain = 0.62 + 0.36 * t;
                let drum_hit = (-phase / tau).exp();
                let mix_bed = 0.24 + 0.14 * (t * std::f32::consts::TAU * 3.0).sin().abs();
                (mix_bed + drum_hit * 0.66 * accent) * section_gain
            }
            _ => {
                let decay = (-phase / tau).exp();
                let attack = if phase < 0.035 { 1.0 } else { 0.86 };
                decay * attack * accent * (0.55 + density * 0.45)
            }
        };

        let body_tex_top = 0.68 + 0.32 * r1;
        let body_tex_bot = 0.66 + 0.34 * r2;
        let noise_top = floor * (0.78 + 0.44 * r1);
        let noise_bot = floor * (0.78 + 0.44 * r2);
        let top = (noise_top + env * body_tex_top).clamp(0.08, 0.98);
        let bot = (noise_bot + env * body_tex_bot).clamp(0.08, 0.98);
        out.push((-bot, top));
    }
    out
}

struct TakeSpec {
    index: usize,
    label: &'static str,
    subtitle: &'static str,
    usage: &'static str,
    ranges: &'static [(f32, f32)],
    seed: u64,
    density: f32,
}

pub(crate) fn showcase_midi_notes() -> Vec<MidiNoteVm> {
    #[rustfmt::skip]
    let raw: &[(f32, f32, i32, u8, bool)] = &[
        (0.0, 7.0, 50, 92, false), (0.0, 7.0, 53, 88, false), (0.0, 7.0, 57, 84, false),
        (0.0, 7.8, 64, 96, false), (0.0, 1.5, 69, 90, false), (1.5, 0.6, 72, 86, false),
        (2.0, 1.5, 74, 94, false), (3.5, 0.5, 72, 82, false), (4.0, 1.0, 69, 88, false),
        (5.0, 1.0, 65, 85, false),
        (8.0, 7.0, 53, 90, false), (8.0, 7.0, 57, 88, false), (8.0, 7.0, 58, 92, false),
        (8.0, 7.0, 62, 90, false), (8.0, 1.5, 70, 98, true),  (9.5, 0.5, 69, 92, true),
        (10.0, 1.5, 65, 95, true), (11.5, 0.5, 69, 90, true), (12.0, 2.0, 70, 88, false),
        (14.0, 2.0, 74, 92, false),
        (16.0, 7.0, 53, 88, false), (16.0, 7.0, 55, 86, false), (16.0, 7.0, 60, 90, false),
        (16.0, 1.0, 72, 92, false), (17.0, 1.0, 70, 88, false), (18.0, 2.0, 65, 85, false),
        (20.0, 1.0, 67, 84, false), (21.0, 1.0, 69, 86, false), (22.0, 2.0, 65, 82, false),
        (24.0, 7.0, 52, 86, false), (24.0, 7.0, 55, 88, false), (24.0, 7.0, 57, 84, false),
        (24.0, 7.0, 60, 90, false), (24.0, 1.5, 64, 86, false), (25.5, 0.5, 65, 84, false),
        (26.0, 2.0, 67, 88, false), (28.0, 2.0, 69, 90, false), (30.0, 1.5, 72, 94, false),
        (31.5, 0.5, 74, 92, false),
    ];
    raw.iter()
        .enumerate()
        .map(|(i, &(s, l, p, v, sel))| {
            let mpe_curve = if sel {
                vec![
                    (0.0, 0.0),
                    (0.25, 0.25),
                    (0.55, 0.42),
                    (0.82, 0.15),
                    (1.0, if p == 65 { 0.85 } else { 0.0 }),
                ]
            } else {
                Vec::new()
            };
            MidiNoteVm {
                id: 500 + i as u64,
                start_beat: s,
                len_beats: l,
                pitch: p,
                velocity: v,
                release_velocity: 64,
                chance: 1.0,
                gain_db: 0.0,
                pan: 0.0,
                timbre: if sel { 0.7 } else { 0.5 },
                pressure: if sel { 0.71 } else { 0.0 },
                pitch_bend_cents: 0.0,
                selected: sel,
                mpe_curve,
            }
        })
        .collect()
}

pub(crate) fn showcase_comp_takes() -> Vec<CompTakeVm> {
    const SPECS: &[TakeSpec] = &[
        TakeSpec {
            index: 1,
            label: "第 1 条",
            subtitle: "第 1 遍 · 14:12",
            usage: "拼接占 20%",
            ranges: &[(3.85, 5.45)],
            seed: 701,
            density: 0.72,
        },
        TakeSpec {
            index: 2,
            label: "第 2 条",
            subtitle: "第 2 遍 · 14:13",
            usage: "未使用",
            ranges: &[],
            seed: 702,
            density: 0.64,
        },
        TakeSpec {
            index: 3,
            label: "第 3 条",
            subtitle: "第 3 遍 · 14:14",
            usage: "拼接占 47%",
            ranges: &[(0.0, 2.25), (5.45, 7.0)],
            seed: 703,
            density: 0.78,
        },
        TakeSpec {
            index: 4,
            label: "第 4 条",
            subtitle: "第 4 遍 · 14:15",
            usage: "拼接占 13%",
            ranges: &[(7.0, 8.0)],
            seed: 704,
            density: 0.68,
        },
        TakeSpec {
            index: 5,
            label: "第 5 条",
            subtitle: "第 5 遍 · 14:16",
            usage: "拼接占 20%",
            ranges: &[(2.25, 3.85)],
            seed: 705,
            density: 0.75,
        },
    ];
    SPECS
        .iter()
        .map(|s| CompTakeVm {
            id: s.index as u64,
            index: s.index,
            label: s.label.into(),
            subtitle: s.subtitle.into(),
            usage_label: s.usage.into(),
            solo: false,
            source_clip_id: None,
            active_ranges: s.ranges.to_vec(),
            peaks: synth_waveform_profile(s.seed, 640, s.density, WaveProfile::Guitar),
        })
        .collect()
}

pub(crate) fn showcase_browser_items() -> Vec<BrowserItemVm> {
    const ENTRIES: &[(&str, &str, &str, u8)] = &[
        ("适用于 Keys", "Poly Synth", "内置", 0),
        ("适用于 Keys", "Wavetable", "Purloom", 0),
        ("适用于 Keys", "Sampler", "Purloom", 0),
        ("音色", "Ladder 24", "滤波", 1),
        ("音色", "TDR Nova", "VST3 · Dynamic EQ", 1),
        ("音色", "Chow Tape Model", "CLAP · Saturation", 1),
        ("空间与时间", "Room Reverb", "Purloom", 2),
        ("空间与时间", "Stereo Echo", "内置", 2),
    ];
    ENTRIES
        .iter()
        .enumerate()
        .map(|(i, &(sec, name, sub, ic))| BrowserItemVm {
            id: 900 + i as u64,
            entry_key: format!("showcase:{i}"),
            section: sec.into(),
            name: name.into(),
            subtitle: sub.into(),
            icon_kind: ic,
            selected: false,
            category: BrowserCategory::Devices,
        })
        .collect()
}

pub(crate) fn showcase_devices() -> Vec<DeviceVm> {
    vec![
        DeviceVm {
            id: 1,
            name: "Poly Synth".into(),
            preset: "Glass".into(),
            subtitle: "Saw ×8 · +7 ct".into(),
            kind: DeviceKindVm::PolySynth,
            enabled: true,
            osc_wave: OscWave::Saw,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params: vec![
                param(101, "Detune", 0.35, 0.35, false, None, "+7 ct"),
                param(102, "Voices", 1.0, 0.5, false, None, "8"),
                param(103, "Glide", 0.0, 0.0, false, None, "0 ms"),
                param(104, "Level", 0.65, 0.75, false, None, "-9.0 dB"),
            ],
            presets: vec![
                DevicePresetVm { name: "Glass".into(), is_user: false, category: "Factory".into() },
                DevicePresetVm { name: "Warm Pad".into(), is_user: false, category: "Factory".into() },
            ],
            active_param_page: 0,
        },
        DeviceVm {
            id: 2,
            name: "Ladder 24".into(),
            preset: "Warm LP".into(),
            subtitle: "2.40 kHz · Q 18%".into(),
            kind: DeviceKindVm::Ladder24,
            enabled: true,
            osc_wave: OscWave::Saw,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params: vec![
                param(201, "Cutoff", 0.69, 0.65, false, Some(-0.18), "2.40 kHz"),
                param(202, "Reso", 0.18, 0.15, false, None, "18%"),
                param(203, "Drive", 0.38, 0.20, false, None, "+2.0 dB"),
                param(204, "Mix", 1.0, 1.0, false, None, "100%"),
            ],
            presets: vec![
                DevicePresetVm { name: "Warm LP".into(), is_user: false, category: "Factory".into() },
                DevicePresetVm { name: "Resonant Sweep".into(), is_user: false, category: "Factory".into() },
            ],
            active_param_page: 0,
        },
        DeviceVm {
            id: 3,
            name: "Parallel".into(),
            preset: "Space".into(),
            subtitle: "Audio Effect Rack".into(),
            kind: DeviceKindVm::ParallelRack,
            enabled: true,
            osc_wave: OscWave::Sine,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params: vec![
                param(301, "Space", 0.62, 0.50, false, None, "62%"),
                param(302, "Time", 0.48, 0.50, false, None, "1/8 D"),
                param(303, "Decay", 0.54, 0.50, false, None, "2.4 s"),
                param(304, "Wet", 0.24, 0.30, false, None, "24%"),
            ],
            presets: vec![
                DevicePresetVm { name: "Space".into(), is_user: false, category: "Factory".into() },
            ],
            active_param_page: 0,
        },
        DeviceVm {
            id: 4,
            name: "Tilt EQ".into(),
            preset: "Air".into(),
            subtitle: "5.2 kHz · -1.2 dB".into(),
            kind: DeviceKindVm::TiltEq,
            enabled: true,
            osc_wave: OscWave::Sine,
            filter_mode: FilterMode::Tilt,
            tilt_linear: true,
            params: vec![
                param(401, "Gain", 0.42, 0.50, true, None, "-1.2 dB"),
                param(402, "Freq", 0.80, 0.60, false, None, "5.2 kHz"),
                param(403, "Output", 0.50, 0.50, true, None, "0.0 dB"),
            ],
            presets: vec![
                DevicePresetVm { name: "Air".into(), is_user: false, category: "Factory".into() },
                DevicePresetVm { name: "Warm Tilt".into(), is_user: false, category: "Factory".into() },
            ],
            active_param_page: 0,
        },
    ]
}

fn param(
    id: u64,
    name: &str,
    value: f32,
    default_value: f32,
    bipolar: bool,
    mod_range: Option<f32>,
    readout: &str,
) -> DeviceParamVm {
    DeviceParamVm {
        id,
        key: name.to_lowercase(),
        label: name.into(),
        unit: String::new(),
        min: 0.0,
        max: 1.0,
        default: default_value,
        value,
        bipolar,
        mod_range,
        readout: readout.into(),
    }
}
