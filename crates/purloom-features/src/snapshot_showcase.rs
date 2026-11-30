//! Rich `Quiet Hours` musical showcase data for `StudioViewModel::showcase()`.

#[path = "snapshot_media.rs"]
mod media;

use purloom_ui_core::{ClipHue, PPQ};
use purloom_widgets::MiniMidiNote;

use crate::snapshot::{
    AudioEngineSummaryVm, AutoPointVm, BrowserCategory, ChordVm, ClipKindVm, ClipVm, CompToolMode,
    CompZoomTab, CrossfadeCurve, EditTool, ExprLaneKind, MultiSelectSummaryVm, SectionMarkerVm,
    SendVm, StudioViewModel, TrackKindVm, TrackVm, ViewMode,
};

pub fn build_showcase() -> StudioViewModel {
    let bar = PPQ * 4.0;
    let mut vm = StudioViewModel {
        project_title: "Quiet Hours".to_owned(),
        save_status: "已保存 · v14".to_owned(),
        is_dirty: false,
        playing: false,
        recording: false,
        loop_enabled: true,
        metronome: false,
        automation_arm: false,
        follow_playhead: true,
        groove_pct: 54,
        bpm: 120.0,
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
        tracks: showcase_tracks(),
        clips: showcase_clips(bar),
        devices: media::showcase_devices(),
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
        midi_notes: media::showcase_midi_notes(),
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
        comp_takes: media::showcase_comp_takes(),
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
        browser_items: media::showcase_browser_items(),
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
        mixer_scroll_x: 0.0,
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
        color_picker_open: false,
        color_apply_to_track: true,
        settings: crate::dialogs_settings::SettingsDialogVm::default(),
        crash_recovery: crate::dialogs_settings::CrashRecoveryPromptVm::default(),
        clap_crash_banner: crate::dialogs_settings::ClapCrashBannerVm::default(),
    };
    vm.launcher = crate::launcher::LauncherPanelVm::showcase(&vm);
    vm.refresh_multi_select_summary();
    vm
}

pub fn synth_waveform(seed: u64, count: usize, density: f32) -> Vec<(f32, f32)> {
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
        })
        .collect()
}

fn showcase_tracks() -> Vec<TrackVm> {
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
        TrackKindVm::AudioOrInstrument => TrackKindVm::AudioOrInstrument.default_input_label().to_owned(),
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

fn showcase_clips(bar: f64) -> Vec<ClipVm> {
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
        gain_db: 0.0,
        transpose: 0,
        source_offset_ticks: 0,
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
        gain_db: 0.0,
        transpose: 0,
        source_offset_ticks: 0,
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
    fn showcase_automation_curve_has_expressive_chorus_contour() {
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
