//! Internal unit-test fixture ViewModel (compiled strictly under `#[cfg(test)]`).
#![allow(dead_code)]

mod media {
    //! MIDI notes, comp takes, and browser showcase fixtures for `test_fixture`.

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
            let accent_hash =
                ((beat_idx.wrapping_mul(2_654_435_761) ^ (seed as u32)) & 0xFF) as f32;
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

    pub(crate) fn fixture_midi_notes() -> Vec<MidiNoteVm> {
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
                    envelopes: None,
                    mpe_curve,
                }
            })
            .collect()
    }

    pub(crate) fn fixture_comp_takes() -> Vec<CompTakeVm> {
        const SPECS: &[TakeSpec] = &[
            TakeSpec {
                index: 1,
                label: "第 1 条",
                subtitle: "第 1 遍 · 14:12",
                usage: "拼接占 20%",
                ranges: &[(15.4, 21.8)],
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
                ranges: &[(0.0, 9.0), (21.8, 28.0)],
                seed: 703,
                density: 0.78,
            },
            TakeSpec {
                index: 4,
                label: "第 4 条",
                subtitle: "第 4 遍 · 14:15",
                usage: "拼接占 13%",
                ranges: &[(28.0, 32.0)],
                seed: 704,
                density: 0.68,
            },
            TakeSpec {
                index: 5,
                label: "第 5 条",
                subtitle: "第 5 遍 · 14:16",
                usage: "拼接占 20%",
                ranges: &[(9.0, 15.4)],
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

    pub(crate) fn fixture_browser_items() -> Vec<BrowserItemVm> {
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
                entry_key: format!("fixture:{i}"),
                section: sec.into(),
                name: name.into(),
                subtitle: sub.into(),
                icon_kind: ic,
                selected: false,
                category: BrowserCategory::Devices,
            })
            .collect()
    }

    pub(crate) fn fixture_devices() -> Vec<DeviceVm> {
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
                    DevicePresetVm {
                        name: "Glass".into(),
                        is_user: false,
                        category: "Factory".into(),
                    },
                    DevicePresetVm {
                        name: "Warm Pad".into(),
                        is_user: false,
                        category: "Factory".into(),
                    },
                ],
                active_param_page: 0,
                surface: None,
                show_all_params: false,
                container: None,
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
                    DevicePresetVm {
                        name: "Warm LP".into(),
                        is_user: false,
                        category: "Factory".into(),
                    },
                    DevicePresetVm {
                        name: "Resonant Sweep".into(),
                        is_user: false,
                        category: "Factory".into(),
                    },
                ],
                active_param_page: 0,
                surface: None,
                show_all_params: false,
                container: None,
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
                presets: vec![DevicePresetVm {
                    name: "Space".into(),
                    is_user: false,
                    category: "Factory".into(),
                }],
                active_param_page: 0,
                surface: None,
                show_all_params: false,
                container: None,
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
                    DevicePresetVm {
                        name: "Air".into(),
                        is_user: false,
                        category: "Factory".into(),
                    },
                    DevicePresetVm {
                        name: "Warm Tilt".into(),
                        is_user: false,
                        category: "Factory".into(),
                    },
                ],
                active_param_page: 0,
                surface: None,
                show_all_params: false,
                container: None,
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
}

/// Internal test fixture data for `test_fixture_vm()`.
use purloom_ui_core::{ClipHue, PPQ};
use purloom_widgets::MiniMidiNote;

use crate::snapshot::{
    AudioEngineSummaryVm, AutoPointVm, BrowserCategory, ChordVm, ClipKindVm, ClipVm, CompToolMode,
    CompZoomTab, CrossfadeCurve, EditTool, ExprLaneKind, MultiSelectSummaryVm, SectionMarkerVm,
    SendVm, StudioViewModel, TrackKindVm, TrackVm, ViewMode,
};

pub(crate) fn test_fixture_vm() -> StudioViewModel {
    let bar = PPQ * 4.0;
    let mut vm = StudioViewModel {
        project_title: "Reference Session".to_owned(),
        audio_edge_scope: (0, 0),
        save_status: "已保存 · v14".to_owned(),
        is_dirty: false,
        playing: false,
        recording: false,
        loop_enabled: true,
        metronome: false,
        automation_arm: false,
        auto_write_mode: crate::topbar::TopBarAutoMode::Read,
        follow_playhead: true,
        groove_pct: 54,
        bpm: 120.0,
        timeline: Default::default(),
        meter_num: 4,
        meter_den: 4,
        key_signature: "D 小调".to_owned(),
        playhead_tick: 20.0 * bar + PPQ,
        loop_start_tick: 16.0 * bar,
        loop_end_tick: 24.0 * bar,
        visible_bars: 24,
        arranger_origin_tick: 8.0 * bar,
        arranger_overscroll_tick: 0.0,
        arranger_scroll_y: 0.0,
        arr_snap_enabled: true,
        snap_label: "1/16".to_owned(),
        grid_label: "自适应".to_owned(),
        edit_tool: EditTool::Pointer,
        view_mode: ViewMode::Arrange,
        selected_track_id: 6,
        selected_clip_id: 112,
        selected_device_id: 2,
        selected_track_ids: vec![6],
        selected_clip_ids: vec![112],
        selected_note_ids: vec![501, 502, 503, 504],
        multi_select: MultiSelectSummaryVm::default(),
        launcher: crate::launcher::LauncherPanelVm::default(),
        sections: vec![
            SectionMarkerVm {
                name: "Verse".into(),
                range_label: "9–16".into(),
                start_tick: 8.0 * bar,
                end_tick: 16.0 * bar,
            },
            SectionMarkerVm {
                name: "Pre".into(),
                range_label: "17–24".into(),
                start_tick: 16.0 * bar,
                end_tick: 24.0 * bar,
            },
            SectionMarkerVm {
                name: "Chorus".into(),
                range_label: "25–32".into(),
                start_tick: 24.0 * bar,
                end_tick: 32.0 * bar,
            },
        ],
        tracks: fixture_tracks(),
        clips: fixture_clips(bar),
        devices: media::fixture_devices(),
        sends: vec![
            SendVm {
                id: 1,
                name: "FX Return".into(),
                db: -12.0,
                norm: 0.60,
            },
            SendVm {
                id: 2,
                name: "Room Return".into(),
                db: -18.0,
                norm: 0.46,
            },
        ],
        midi_notes: media::fixture_midi_notes(),
        chords: vec![
            ChordVm {
                name: "Dm9".into(),
                roman: "i".into(),
                start_beat: 0.0,
                len_beats: 8.0,
            },
            ChordVm {
                name: "B\u{266D}maj7".into(),
                roman: "VI".into(),
                start_beat: 8.0,
                len_beats: 8.0,
            },
            ChordVm {
                name: "Fsus2".into(),
                roman: "III".into(),
                start_beat: 16.0,
                len_beats: 8.0,
            },
            ChordVm {
                name: "C6".into(),
                roman: "VII".into(),
                start_beat: 24.0,
                len_beats: 8.0,
            },
        ],
        expr_lane: ExprLaneKind::Velocity,
        comp_takes: media::fixture_comp_takes(),
        comp_crossfade_ms: 12.0,
        comp_curve: CrossfadeCurve::EqualPower,
        comp_zero_cross: true,
        comp_auto_xfade: true,
        comp_hide_unused: false,
        comp_mode: CompToolMode::Comp,
        comp_follow: true,
        comp_audition: false,
        comp_zoom_tab: CompZoomTab::ZeroCrossing,
        comp_clip_gain_db: 0.0,
        comp_fade_in_ms: 0.0,
        comp_fade_out_ms: 40.0,
        browser_query: String::new(),
        browser_category: BrowserCategory::Devices,
        browser_items: media::fixture_browser_items(),
        browser_scroll_y: 0.0,
        assistant_prompt: String::new(),
        assistant_response: String::new(),
        cpu_pct: 16.0,
        buffer_frames: Some(128),
        latency_ms: 2.7,
        audio_summary: AudioEngineSummaryVm {
            driver: "WASAPI Exclusive".to_owned(),
            device_name: "Studio Interface 2x2".to_owned(),
            sample_rate: 48_000,
            buffer_size: 128,
            latency_ms: 2.7,
            cpu_pct: 16.0,
            available_rates: vec![44_100, 48_000, 88_200, 96_000],
            available_buffers: vec![64, 128, 256, 512, 1024],
            active: true,
        },
        master_lufs: -14.2,
        momentary_lufs: -13.6,
        short_lufs: -13.8,
        lufs_target: -14.0,
        true_peak_db: -0.8,
        master_clip_l: false,
        master_clip_r: false,
        master_peak_hold_l: 0.78,
        master_peak_hold_r: 0.75,
        master_peaks: synth_waveform(999, 1024, 0.72),
        master_rms_db: [-15.4, -15.6],
        master_spectrum_bins: Vec::new(),
        device_telemetry: Vec::new(),
        device_units: Default::default(),
        device_graphs: Vec::new(),
        open_device_graph_id: None,
        clip_warps: Vec::new(),
        mixer_scroll_x: 0.0,
        dock_scroll_x: 0.0,
        mixer_show_inserts: true,
        mixer_show_sends: true,
        mixer_show_io: true,
        pr_scale_lock: true,
        pr_fold: true,
        pr_ghost_notes: false,
        pr_expr_visible: true,
        pr_follow: true,
        pr_audition: false,
        piano_roll_auto: default_auto_points(),
        pr_auto_drag_index: None,
        arranger_auto_preview: None,
        color_picker_open: false,
        color_apply_to_track: true,
        settings: crate::dialogs_settings::SettingsDialogVm::default(),
        crash_recovery: crate::dialogs_settings::CrashRecoveryPromptVm::default(),
        clap_crash_banner: crate::dialogs_settings::ClapCrashBannerVm::default(),
    };
    vm.launcher = crate::launcher::LauncherPanelVm::test_fixture(&vm);
    vm.refresh_multi_select_summary();
    vm
}

pub(crate) fn synth_waveform(seed: u64, count: usize, density: f32) -> Vec<(f32, f32)> {
    let profile = if seed == 999 {
        media::WaveProfile::Master
    } else if seed == 888 {
        media::WaveProfile::Guitar
    } else if density <= 0.35 {
        media::WaveProfile::Pad
    } else if density <= 0.46 {
        media::WaveProfile::Hats
    } else if (0.70..=0.80).contains(&density) {
        media::WaveProfile::Guitar
    } else {
        media::WaveProfile::Drums
    };
    media::synth_waveform_profile(seed, count, density, profile)
}

pub fn default_auto_points() -> Vec<AutoPointVm> {
    let bar = PPQ * 4.0;
    #[rustfmt::skip]
    let pts = [
        (8.0, 0.68),
        (12.0, 0.68),
        (15.0, 0.72),
        (16.5, 0.54),
        (19.5, 0.42),
        (22.5, 0.62),
        (23.75, 0.52),
        (24.25, 0.74),
        (25.5, 0.52),
        (26.75, 0.86),
        (28.0, 0.58),
        (29.25, 0.92),
        (30.5, 0.36),
        (31.5, 0.78),
        (32.25, 0.68),
    ];
    pts.into_iter()
        .map(|(b, value)| AutoPointVm {
            tick: b * bar,
            value,
            hold: false,
        })
        .collect()
}

fn fixture_tracks() -> Vec<TrackVm> {
    let mut keys = make_track(
        6,
        "Keys",
        TrackKindVm::Midi,
        Some(5),
        "Master",
        ClipHue::Ochre,
        -9.0,
        -24.0,
        0.52,
        &["Ladder 24", "Parallel", "Tilt EQ"],
    );
    keys.auto_open = true;
    keys.auto_label = "Filter Cutoff".into();
    keys.auto_source = "Ladder 24 · Read".into();
    keys.auto_readout = "1.12 kHz".into();

    let mut pad = make_track(
        7,
        "Pad",
        TrackKindVm::Audio,
        Some(5),
        "Master",
        ClipHue::Slate,
        -14.0,
        -32.0,
        0.12,
        &["Chorus"],
    );
    pad.mute = true;
    let mut drums = make_track(
        1,
        "Drums",
        TrackKindVm::Group,
        None,
        "Master",
        ClipHue::Blue,
        -1.4,
        -12.5,
        0.68,
        &["Shaper", "Glue Comp", "Clipper"],
    );
    drums.child_count = 3;
    let mut inst = make_track(
        5,
        "Instruments",
        TrackKindVm::Group,
        None,
        "Master",
        ClipHue::Green,
        -2.0,
        -14.8,
        0.56,
        &["Bus Glue"],
    );
    inst.child_count = 4;

    vec![
        drums,
        make_track(
            2,
            "Kick",
            TrackKindVm::Audio,
            Some(1),
            "Drums",
            ClipHue::Blue,
            -6.0,
            -18.2,
            0.62,
            &["Transient", "Tilt EQ"],
        ),
        make_track(
            3,
            "Snare",
            TrackKindVm::Audio,
            Some(1),
            "Drums",
            ClipHue::Blue,
            -8.5,
            -21.6,
            0.54,
            &["Gate", "Tape"],
        ),
        make_track(
            4,
            "Hats",
            TrackKindVm::Audio,
            Some(1),
            "Drums",
            ClipHue::Blue,
            -12.0,
            -27.8,
            0.42,
            &["HPF 300"],
        ),
        inst,
        make_track(
            10,
            "Bass",
            TrackKindVm::Midi,
            Some(5),
            "Master",
            ClipHue::Teal,
            -5.0,
            -16.3,
            0.58,
            &["Saturate", "Mono < 120"],
        ),
        keys,
        pad,
        make_track(
            8,
            "Guitar",
            TrackKindVm::Audio,
            Some(5),
            "Master",
            ClipHue::Orange,
            -10.5,
            -25.0,
            0.48,
            &["Amp Sim", "Comp", "Tuner"],
        ),
        make_track(
            9,
            "FX",
            TrackKindVm::Return,
            None,
            "Master",
            ClipHue::Violet,
            -12.0,
            -33.6,
            0.34,
            &["Stereo Echo"],
        ),
        make_track(
            11,
            "Room",
            TrackKindVm::Return,
            None,
            "Master",
            ClipHue::Teal,
            -18.0,
            -35.5,
            0.30,
            &["Room Reverb", "HPF 200"],
        ),
        make_track(
            99,
            "Master",
            TrackKindVm::Master,
            None,
            "输出 1–2",
            ClipHue::Slate,
            0.0,
            -10.6,
            0.72,
            &["Limiter"],
        ),
    ]
}

#[allow(clippy::too_many_arguments)]
fn make_track(
    id: u64,
    name: &str,
    kind: TrackKindVm,
    parent_group: Option<u64>,
    routing: &str,
    hue: ClipHue,
    gain_db: f32,
    peak_db: f32,
    meter: f32,
    inserts: &[&str],
) -> TrackVm {
    let input_label = match kind {
        TrackKindVm::Midi => "全部 MIDI · 通道 1".to_owned(),
        TrackKindVm::Audio => "立体声输入 1–2".to_owned(),
        TrackKindVm::AudioOrInstrument => TrackKindVm::AudioOrInstrument
            .default_input_label()
            .to_owned(),
        TrackKindVm::Group => "编组总线".to_owned(),
        TrackKindVm::Return => "效果返回".to_owned(),
        TrackKindVm::Master => "内部总线".to_owned(),
    };
    let insert_states = inserts
        .iter()
        .enumerate()
        .map(|(i, &s)| (id * 100 + i as u64 + 1, s.to_owned(), true))
        .collect();
    TrackVm {
        id,
        name: name.into(),
        kind,
        parent_group,
        routing_label: routing.into(),
        input_label,
        sidechain_label: String::new(),
        hue,
        custom_color: None,
        gain_db,
        pan: 0.0,
        fx_send: 0.35,
        room_send: 0.26,
        mute: false,
        solo: false,
        arm: false,
        folded: false,
        auto_open: false,
        auto_label: "Volume".into(),
        auto_target: None,
        auto_source: "Mixer · Read".into(),
        auto_readout: format!("{gain_db:.1} dB"),
        auto_targets: vec!["Volume".into(), "Pan".into(), "Filter Cutoff".into()],
        auto_points: default_auto_points(),
        meter_l: meter,
        meter_r: (meter * 0.94).max(0.05),
        peak_hold_l: (meter * 1.06).min(0.95),
        peak_hold_r: (meter * 1.02).min(0.95),
        clip_l: false,
        clip_r: false,
        peak_db,
        inserts: inserts.iter().map(|&s| s.to_owned()).collect(),
        insert_states,
        child_count: 0,
    }
}

fn mini(s: f32, l: f32, p: f32) -> MiniMidiNote {
    MiniMidiNote {
        start_norm: s,
        len_norm: l,
        pitch_norm: p,
    }
}

fn fixture_clips(bar: f64) -> Vec<ClipVm> {
    #[rustfmt::skip]
    let chords = vec![
        mini(0.02, 0.22, 0.25), mini(0.02, 0.22, 0.50), mini(0.02, 0.22, 0.74),
        mini(0.27, 0.21, 0.20), mini(0.27, 0.21, 0.55), mini(0.27, 0.21, 0.80),
        mini(0.52, 0.22, 0.32), mini(0.52, 0.22, 0.62), mini(0.76, 0.22, 0.28),
        mini(0.76, 0.22, 0.58), mini(0.76, 0.22, 0.84),
    ];
    #[rustfmt::skip]
    let bass = vec![
        mini(0.02, 0.14, 0.30), mini(0.22, 0.10, 0.55), mini(0.42, 0.16, 0.25),
        mini(0.66, 0.12, 0.70), mini(0.84, 0.12, 0.45),
    ];
    vec![
        audio_clip(101, 2, "Kick B", 8.0 * bar, 8.0 * bar, ClipHue::Blue, 0.85),
        audio_clip(102, 2, "Kick A", 16.0 * bar, 8.0 * bar, ClipHue::Blue, 0.88),
        audio_clip(103, 2, "Kick B", 24.0 * bar, 8.0 * bar, ClipHue::Blue, 0.90),
        audio_clip(
            104,
            3,
            "Backbeat",
            8.0 * bar,
            8.0 * bar,
            ClipHue::Blue,
            0.62,
        ),
        audio_clip(
            105,
            3,
            "Backbeat",
            16.0 * bar,
            8.0 * bar,
            ClipHue::Blue,
            0.64,
        ),
        audio_clip(106, 3, "Ghosts", 24.0 * bar, 8.0 * bar, ClipHue::Blue, 0.52),
        audio_clip(107, 4, "", 8.0 * bar, 8.0 * bar, ClipHue::Blue, 0.36),
        audio_clip(
            108,
            4,
            "Shuffle",
            16.0 * bar,
            8.0 * bar,
            ClipHue::Blue,
            0.40,
        ),
        audio_clip(109, 4, "Open", 24.0 * bar, 8.0 * bar, ClipHue::Blue, 0.44),
        midi_clip(110, 10, "Sub A", 8.0 * bar, 8.0 * bar, ClipHue::Teal, &bass),
        midi_clip(
            111,
            10,
            "Sub B",
            16.0 * bar,
            8.0 * bar,
            ClipHue::Teal,
            &bass,
        ),
        midi_clip(
            113,
            10,
            "Chorus",
            24.0 * bar,
            8.0 * bar,
            ClipHue::Teal,
            &bass,
        ),
        midi_clip(
            114,
            6,
            "Verse chords",
            8.0 * bar,
            8.0 * bar,
            ClipHue::Ochre,
            &chords,
        ),
        midi_clip(
            115,
            6,
            "Arp",
            16.0 * bar,
            8.0 * bar,
            ClipHue::Ochre,
            &chords,
        ),
        midi_clip(
            112,
            6,
            "Chorus chords",
            24.0 * bar,
            8.0 * bar,
            ClipHue::Ochre,
            &chords,
        ),
        audio_clip(116, 7, "", 8.0 * bar, 8.0 * bar, ClipHue::Slate, 0.30),
        audio_clip(117, 7, "Pad 2", 16.0 * bar, 8.0 * bar, ClipHue::Slate, 0.34),
        audio_clip(118, 8, "Verse", 8.0 * bar, 8.0 * bar, ClipHue::Orange, 0.72),
        audio_clip(
            119,
            8,
            "Strum double",
            16.0 * bar,
            8.0 * bar,
            ClipHue::Orange,
            0.78,
        ),
    ]
}

fn audio_clip(
    id: u64,
    track_id: u64,
    title: &str,
    start: f64,
    len: f64,
    hue: ClipHue,
    d: f32,
) -> ClipVm {
    ClipVm {
        id,
        track_id,
        title: title.into(),
        kind: ClipKindVm::Audio,
        start_tick: start,
        length_ticks: len,
        hue,
        custom_color: None,
        muted: false,
        fade_in_ticks: 0.0,
        fade_out_ticks: 0.0,
        loop_bars: 4.0,
        loop_length_ticks: None,
        gain_db: 0.0,
        transpose: 0,
        fine_pitch_cents: 0,
        source_offset_ticks: 0,
        source_rate_hz: 48000,
        audio_trim: Some(super::AudioTrimVm {
            source: purloom_core::Clip {
                id: purloom_core::ClipId(id),
                track: purloom_core::TrackId(track_id),
                asset: purloom_core::AssetId(id),
                start: purloom_core::Tick(start as i64),
                source_offset: 0,
                source_frames: (len * 25.) as i64,
                stretch_length: None,
            },
            extension: None,
            blocks: [None; 2],
        }),
        loop_enabled: true,
        stretch_mode: "Elastic · Mono".into(),
        peaks: synth_waveform(id, 480, d),
        mini_notes: Vec::new(),
    }
}

fn midi_clip(
    id: u64,
    track_id: u64,
    title: &str,
    start: f64,
    len: f64,
    hue: ClipHue,
    notes: &[MiniMidiNote],
) -> ClipVm {
    ClipVm {
        id,
        track_id,
        title: title.into(),
        kind: ClipKindVm::Midi,
        start_tick: start,
        length_ticks: len,
        hue,
        custom_color: None,
        muted: false,
        fade_in_ticks: 0.0,
        fade_out_ticks: 0.0,
        loop_bars: 4.0,
        loop_length_ticks: None,
        gain_db: 0.0,
        transpose: 0,
        fine_pitch_cents: 0,
        source_offset_ticks: 0,
        source_rate_hz: 0,
        audio_trim: None,
        loop_enabled: true,
        stretch_mode: String::new(),
        peaks: Vec::new(),
        mini_notes: notes.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_automation_curve_has_expressive_chorus_contour() {
        let bar = PPQ * 4.0;
        let pts = default_auto_points();
        let start = 24.0 * bar;
        let end = 32.0 * bar;
        let interior: Vec<f32> = pts
            .iter()
            .filter(|p| p.tick > start && p.tick < end)
            .map(|p| p.value)
            .collect();
        assert!(
            interior.len() >= 6,
            "expected multi-point chorus contour across bars 24..32, got {} pts",
            interior.len()
        );
        let min_v = interior.iter().copied().fold(f32::INFINITY, f32::min);
        let max_v = interior.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(
            max_v - min_v >= 0.45,
            "chorus curve must be dynamic, got range {min_v}..{max_v}"
        );
        assert!(
            !pts.iter().any(|p| (p.tick - end).abs() < 1e-3),
            "no breakpoint right on bar 32 boundary to avoid half-clipped endpoint"
        );
        assert!(
            pts.last().is_some_and(|p| p.tick > end),
            "trailing point past bar 32 keeps edge interpolation smooth"
        );
    }
}
