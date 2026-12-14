mod compile_common;

use std::collections::BTreeSet;
use std::sync::Arc;

use compile_common::{Studio, BUDGET};
use purloom_audio_io::{OutputFormat, Pcm, WavReader};
use purloom_core::{
    ClipId, Command, CueRouting, LaneId, SendSpec, SendTap, ShareMode, Tick, TrackId, TrackKind,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile, export_project, host_pair, prepare_assets, render_offline, CueMix, DeviceFormat,
    EngineConfig, ExportRange, ExportRate, ExportSettings, ManualClock, PumpConfig, Tail,
};

const RATE: u32 = 48_000;

fn constant_stereo_samples(frames: usize, value: f32) -> Vec<f32> {
    vec![value; frames * 2]
}

fn add_track_kind(
    studio: &mut Studio,
    name: &str,
    kind: TrackKind,
    parent: Option<TrackId>,
) -> TrackId {
    let changes = studio
        .history
        .do_changes(
            &mut studio.project,
            Command::AddTrackWithKind {
                name: name.to_owned(),
                kind,
                parent_group: parent,
            },
        )
        .unwrap();
    TrackId(changes.created[0])
}

fn add_audio_clip(
    studio: &mut Studio,
    track: TrackId,
    asset: purloom_core::AssetId,
    start: i64,
    frames: i64,
) -> ClipId {
    let changes = studio
        .history
        .do_changes(
            &mut studio.project,
            Command::AddClip {
                track,
                asset,
                start: Tick(start),
                source_offset: 0,
                source_frames: frames,
            },
        )
        .unwrap();
    ClipId(changes.created[0])
}

fn decode_wav(bytes: &[u8]) -> Vec<f32> {
    let mut reader = WavReader::new(bytes).unwrap();
    let channels = usize::from(reader.spec().channels);
    let mut all = Vec::new();
    let mut buf = vec![0.0_f32; 1_024 * channels];
    loop {
        let n = reader.read_frames(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        all.extend_from_slice(&buf[..n * channels]);
    }
    all
}

#[test]
fn topological_group_prefader_postfader_send_return_and_solo_safe() {
    let mut studio = Studio::new();
    let asset = studio.wav(
        "tone.wav",
        &constant_stereo_samples(2_400, 0.4),
        2,
        RATE,
        OutputFormat::Float32,
    );

    let master = add_track_kind(&mut studio, "Master", TrackKind::Master, None);
    let ret = add_track_kind(&mut studio, "Return", TrackKind::Return, None);
    let group_outer = add_track_kind(&mut studio, "GroupOuter", TrackKind::Group, None);
    let group_inner = add_track_kind(
        &mut studio,
        "GroupInner",
        TrackKind::Group,
        Some(group_outer),
    );
    let track_pre = add_track_kind(
        &mut studio,
        "TrackPre",
        TrackKind::AudioOrInstrument,
        Some(group_inner),
    );
    let track_post = add_track_kind(
        &mut studio,
        "TrackPost",
        TrackKind::AudioOrInstrument,
        Some(group_inner),
    );
    let track_other = add_track_kind(
        &mut studio,
        "TrackOther",
        TrackKind::AudioOrInstrument,
        None,
    );

    add_audio_clip(&mut studio, track_pre, asset, 0, 2_400);
    add_audio_clip(&mut studio, track_post, asset, 0, 2_400);
    add_audio_clip(&mut studio, track_other, asset, 0, 2_400);

    // TrackPre: fader=0.0, PreFader send=0.5 -> direct=0.0, send=0.2
    studio.mix(track_pre, 0.0, 0.0, false, false);
    studio.run(Command::SetTrackSends {
        id: track_pre,
        sends: vec![SendSpec {
            target: ret,
            gain: 0.5,
            tap: SendTap::PreFader,
            enabled: true,
        }],
    });

    // TrackPost: fader=0.5, PostFader send=0.5 -> direct=0.2, send=0.1
    studio.mix(track_post, 0.5, 0.0, false, false);
    studio.run(Command::SetTrackSends {
        id: track_post,
        sends: vec![SendSpec {
            target: ret,
            gain: 0.5,
            tap: SendTap::PostFader,
            enabled: true,
        }],
    });

    // TrackOther: fader=0.25 -> direct=0.1
    studio.mix(track_other, 0.25, 0.0, false, false);

    // GroupInner gain=0.5 -> (0.0 + 0.2) * 0.5 = 0.1 -> GroupOuter (gain=1.0) = 0.1
    studio.mix(group_inner, 0.5, 0.0, false, false);
    studio.mix(group_outer, 1.0, 0.0, false, false);
    studio.mix(ret, 1.0, 0.0, false, false);
    studio.mix(master, 1.0, 0.0, false, false);

    let mut store = studio.store(BUDGET);
    let reg = ModuleRegistry::builtin();
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    let compiled = compile(&studio.project, &store, &reg, RATE).unwrap();
    let out = render_offline(EngineConfig::new(RATE), compiled.plan, 2_400).unwrap();
    // After edge fade-in settles (~192 frames), sample 1000 should equal 0.1 + 0.3 + 0.1 = 0.5
    let steady = out[1_000 * 2];
    assert!(
        (steady - 0.5).abs() < 1e-4,
        "expected 0.5 from topological Group+PreFader+PostFader summing, got {steady}"
    );

    // Solo TrackPost: Master and Return remain solo-safe; PlanBus::target still matches flat solo rule.
    studio.mix(track_post, 0.5, 0.0, false, true);
    let compiled_solo = compile(&studio.project, &store, &reg, RATE).unwrap();
    let buses = compiled_solo.plan.buses();
    let ret_bus = buses.iter().find(|b| b.id == ret.0).unwrap();
    let master_bus = buses.iter().find(|b| b.id == master.0).unwrap();
    let post_bus = buses.iter().find(|b| b.id == track_post.0).unwrap();
    assert_eq!(ret_bus.target, [0.0, 0.0]);
    assert_eq!(master_bus.target, [0.0, 0.0]);
    assert!(post_bus.target[0] > 0.0);

    let out_solo = render_offline(EngineConfig::new(RATE), compiled_solo.plan, 2_400).unwrap();
    // Only TrackPost survives: GroupInner=0.4*0.5*0.5=0.1, Return=0.1 -> total 0.2
    let steady_solo = out_solo[1_000 * 2];
    assert!(
        (steady_solo - 0.2).abs() < 1e-4,
        "expected 0.2 with TrackPost soloed and Return solo-safe, got {steady_solo}"
    );

    // Mute Return: solo-safe does NOT override explicit mute on Return.
    studio.mix(ret, 1.0, 0.0, true, false);
    let compiled_muted_ret = compile(&studio.project, &store, &reg, RATE).unwrap();
    let out_muted_ret =
        render_offline(EngineConfig::new(RATE), compiled_muted_ret.plan, 2_400).unwrap();
    let steady_muted_ret = out_muted_ret[1_000 * 2];
    assert!(
        (steady_muted_ret - 0.1).abs() < 1e-4,
        "expected 0.1 when Return is explicitly muted, got {steady_muted_ret}"
    );
}

#[test]
fn cue_bus_isolates_preview_and_cued_tracks_from_master_meters_and_export() {
    let mut studio = Studio::new();
    let asset_master = studio.wav(
        "m.wav",
        &constant_stereo_samples(2_400, 0.2),
        2,
        RATE,
        OutputFormat::Float32,
    );
    let asset_cued = studio.wav(
        "c.wav",
        &constant_stereo_samples(2_400, 0.6),
        2,
        RATE,
        OutputFormat::Float32,
    );

    let _master = add_track_kind(&mut studio, "Master", TrackKind::Master, None);
    let t_master = add_track_kind(
        &mut studio,
        "TrackMaster",
        TrackKind::AudioOrInstrument,
        None,
    );
    let t_cued = add_track_kind(&mut studio, "TrackCued", TrackKind::AudioOrInstrument, None);

    add_audio_clip(&mut studio, t_master, asset_master, 0, 2_400);
    add_audio_clip(&mut studio, t_cued, asset_cued, 0, 2_400);

    // Mute t_cued in Master mix, but route t_cued to CueRouting with gain=0.5.
    studio.mix(t_cued, 1.0, 0.0, true, false);
    studio.run(Command::SetCueRouting {
        cue: CueRouting {
            output_bus: None,
            gain: 0.5,
            mute: false,
            solo_exclusive: false,
            cued_tracks: BTreeSet::from([t_cued]),
        },
    });

    let mut store = studio.store(BUDGET);
    let reg = ModuleRegistry::builtin();
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    let compiled = compile(&studio.project, &store, &reg, RATE).unwrap();

    // 1. Offline export must NOT contain cued muted track or cue gain scaling.
    let export_settings = ExportSettings {
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Float32,
        dither: None,
        range: ExportRange::Arrangement,
        tail: Tail::Auto,
    };
    let mut wav_bytes = Vec::new();
    export_project(
        &studio.project,
        &mut store,
        &reg,
        RATE,
        &export_settings,
        &mut wav_bytes,
    )
    .unwrap();
    let exported = decode_wav(&wav_bytes);
    let exported_steady = exported[1_000 * 2];
    assert!(
        (exported_steady - 0.2).abs() < 1e-4,
        "offline export should contain only TrackMaster (0.2), got {exported_steady}"
    );

    // 2. Real-time host with 4 channels & output_pair = Some(1) separates Master (0..2) and Cue (2..4).
    let clock = Arc::new(ManualClock::new(0));
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE),
        PumpConfig::new(DeviceFormat::F32, 4),
        compiled.plan,
        clock,
    )
    .unwrap();
    control.set_cue_mix(CueMix {
        gain: 0.5,
        mute: false,
        output_pair: Some(1),
    });

    // Start loud 0.9 preview; Master meters & clipped must remain isolated!
    let preview_pcm = Arc::new(Pcm::new(2, constant_stereo_samples(2_400, 0.9).into()).unwrap());
    control.preview_start(1, preview_pcm).unwrap();
    control.play().unwrap();
    control.poll();

    let mut interleaved = vec![0.0_f32; 1_200 * 4];
    pump.render(&mut interleaved);
    control.poll();

    // Master channels [0, 1] at frame 1000 have only TrackMaster (0.2)
    let m_sample = interleaved[1_000 * 4];
    assert!(
        (m_sample - 0.2).abs() < 1e-4,
        "Master pair [0,1] polluted by cue/preview: {m_sample}"
    );
    // Cue channels [2, 3] at frame 1000 have Cue (Preview 0.9 + Cued track) * 0.5 > 0.35
    let c_sample = interleaved[1_000 * 4 + 2];
    assert!(
        c_sample > 0.35,
        "Cue pair [2,3] did not receive Preview/Cued mix: {c_sample}"
    );

    let telemetry = control.telemetry();
    let master_peaks = telemetry.take_peaks();
    let cue_peaks = control.cue_peaks();
    assert!(
        master_peaks[0] <= 0.22,
        "Master MXM peak polluted by Preview/Cue: {master_peaks:?}"
    );
    assert_eq!(
        telemetry.clipped(),
        0,
        "Master clipped count should not trigger from CueBus"
    );
    assert!(
        cue_peaks[0] > 0.35,
        "CueBus peaks should reflect Preview/Cue energy: {cue_peaks:?}"
    );

    // Muting CueMix silences Cue pair [2, 3] while Master [0, 1] keeps playing.
    control.set_cue_mix(CueMix {
        gain: 0.5,
        mute: true,
        output_pair: Some(1),
    });
    let mut muted_buf = vec![0.0_f32; 512 * 4];
    pump.render(&mut muted_buf);
    for frame in 0..512 {
        assert_eq!(muted_buf[frame * 4 + 2], 0.0);
        assert_eq!(muted_buf[frame * 4 + 3], 0.0);
        assert!((muted_buf[frame * 4] - 0.2).abs() < 1e-4);
    }
}

#[test]
fn clip_pool_dedup_container_seam_and_take_lane_gating() {
    let mut studio = Studio::new();
    // 2_400 frames at 48kHz / 120 BPM = 96 ticks (1 tick = 25 frames).
    let asset_a = studio.wav(
        "take_a.wav",
        &constant_stereo_samples(2_400, 0.25),
        2,
        RATE,
        OutputFormat::Float32,
    );
    let asset_b = studio.wav(
        "take_b.wav",
        &constant_stereo_samples(2_400, 0.5),
        2,
        RATE,
        OutputFormat::Float32,
    );
    let asset_c = studio.wav(
        "non_take.wav",
        &constant_stereo_samples(2_400, 0.1),
        2,
        RATE,
        OutputFormat::Float32,
    );

    let t_container = studio.track();
    let c1 = add_audio_clip(&mut studio, t_container, asset_a, 0, 1_200);
    let dup = studio
        .history
        .do_changes(
            &mut studio.project,
            Command::DuplicateClipLinked {
                id: c1,
                track: t_container,
                start: Tick(48),
            },
        )
        .unwrap();
    let c2 = ClipId(dup.created[0]);
    assert!(matches!(
        (
            studio.project.share_mode(c1),
            studio.project.share_mode(c2)
        ),
        (ShareMode::Linked(p1), ShareMode::Linked(p2)) if p1 == p2
    ));
    studio.run(Command::NestClipsToContainer {
        track: t_container,
        children: vec![c1, c2],
    });
    // Mute t_container so output measurement below focuses cleanly on take lane + non-take track.
    studio.mix(t_container, 1.0, 0.0, true, false);

    let t_take = studio.track();
    let take_a = add_audio_clip(&mut studio, t_take, asset_a, 0, 2_400);
    let take_b = add_audio_clip(&mut studio, t_take, asset_b, 0, 2_400);
    let tl_changes = studio
        .history
        .do_changes(
            &mut studio.project,
            Command::AddTakeLane {
                track: t_take,
                name: "Comp".to_owned(),
            },
        )
        .unwrap();
    let take_lane = LaneId(tl_changes.created[0]);
    studio.run(Command::SetCompRegion {
        take_lane,
        active_ranges: vec![(Tick(0), Tick(48), take_a), (Tick(48), Tick(96), take_b)],
    });

    let t_plain = studio.track();
    add_audio_clip(&mut studio, t_plain, asset_c, 0, 2_400);

    let mut store = studio.store(BUDGET);
    let reg = ModuleRegistry::builtin();
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    let compiled = compile(&studio.project, &store, &reg, RATE).unwrap();
    let out = render_offline(EngineConfig::new(RATE), compiled.plan, 2_400).unwrap();

    // First half [0..1200) -> take_a (0.25) + plain (0.1) = 0.35
    let first_half = out[600 * 2];
    assert!(
        (first_half - 0.35).abs() < 1e-4,
        "expected take_a (0.25) + non-take (0.1) = 0.35 at frame 600, got {first_half}"
    );
    // Second half [1200..2400) -> take_b (0.5) + plain (0.1) = 0.60
    let second_half = out[1_800 * 2];
    assert!(
        (second_half - 0.60).abs() < 1e-4,
        "expected take_b (0.50) + non-take (0.1) = 0.60 at frame 1800, got {second_half}"
    );
}

#[test]
fn live_click_follows_the_cue_track_set_across_plan_swaps() {
    use purloom_core::EdgeFades;
    use purloom_engine::{compile_live, MetronomeSynth};

    let mut studio = Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let master = add_track_kind(&mut studio, "Master", TrackKind::Master, None);
    let main = studio.track();
    let cue = studio.track();
    for (track, name, level) in [(main, "main.wav", 0.2), (cue, "cue.wav", 0.6)] {
        let asset = studio.float(name, &constant_stereo_samples(2_400, level), 2, RATE);
        add_audio_clip(&mut studio, track, asset, 0, 2_400);
    }
    studio.mix(cue, 1.0, 0.0, true, false);
    let mut store = studio.store(BUDGET);
    let registry = ModuleRegistry::builtin();
    let mut plan = |send: bool| {
        studio.run(Command::SetCueRouting {
            cue: CueRouting {
                output_bus: Some(master),
                gain: 0.5,
                cued_tracks: send.then_some(cue).into_iter().collect(),
                ..CueRouting::default()
            },
        });
        compile_live(&studio.project, &mut store, &registry, RATE)
            .unwrap()
            .plan
    };
    let config = PumpConfig {
        stage_frames: 73,
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 4)
    };
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE),
        config,
        plan(true),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let mut synth = MetronomeSynth::new(RATE);
    synth.set_enabled(true);
    synth.set_gain(0.2);
    control.set_metronome_enabled(true);
    control.play().unwrap();

    let mut position = 0;
    for (send, frames) in [(true, 337), (false, 461), (true, 1_231)] {
        if position != 0 {
            control.swap_plan(plan(send)).unwrap();
        }
        let mut pcm = vec![f32::NAN; frames * 4];
        pump.render(&mut pcm);
        assert!(!control.poll().faulted);
        let telemetry = control.telemetry();
        let mut tone = vec![0.0; frames];
        synth.render_clicks(&mut tone, &mut vec![0.0; frames], true);
        assert!(tone.iter().any(|sample| sample.abs() > 0.001));
        let mut peak = 0.0_f32;
        for (offset, (pair, click)) in pcm.chunks_exact(4).zip(tone).enumerate() {
            let monitor = (click + if send { 0.6 } else { 0.0 }) * 0.5;
            peak = peak.max(monitor.abs());
            for (sample, expected) in pair.iter().zip([0.2, 0.2, monitor, monitor]) {
                assert!(
                    (sample - expected).abs() < 1e-6,
                    "frame {}, send {send}: {pair:?}, expected 0.2 and {monitor}",
                    position + offset
                );
            }
        }
        position += frames;
        assert_eq!(telemetry.position(), position as i64);
        assert_eq!(telemetry.clipped(), 0);
        for sample in telemetry.take_peaks() {
            assert!((sample - 0.2).abs() < 1e-6);
        }
        for sample in control.cue_peaks() {
            assert!((sample - peak).abs() < 1e-6);
        }
    }
}

fn check_live_send_gain(tap: SendTap) {
    use purloom_core::EdgeFades;
    use purloom_engine::compile_live;

    const BEAT: usize = RATE as usize / 2;
    const FADE: usize = (RATE as usize + 50) / 100;
    const START: f32 = 0.0625;
    const END: f32 = 0.84375;

    let mut studio = Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let bass = studio.track();
    let ret = add_track_kind(&mut studio, "Return", TrackKind::Return, None);
    let beat: Vec<_> = (0..BEAT)
        .flat_map(|i| {
            let phase = std::f32::consts::TAU * 60.0 * i as f32 / RATE as f32;
            [0.25, 0.2 * phase.cos()]
        })
        .collect();
    let asset = studio.float("bass.wav", &beat, 2, RATE);
    add_audio_clip(&mut studio, bass, asset, 0, BEAT as i64);
    studio.mix(bass, 0.5, 0.0, false, false);
    let mut store = studio.store(BUDGET);
    let registry = ModuleRegistry::builtin();
    let mut plan = |gain| {
        studio.run(Command::SetTrackSends {
            id: bass,
            sends: vec![SendSpec {
                target: ret,
                gain,
                tap,
                enabled: true,
            }],
        });
        compile_live(&studio.project, &mut store, &registry, RATE)
            .unwrap()
            .plan
    };
    let config = PumpConfig {
        stage_frames: 73,
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE),
        config,
        plan(START),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let start = BEAT - 257;
    control.set_loop(Some(0..BEAT as i64)).unwrap();
    control.seek(start as i64).unwrap();
    control.play().unwrap();

    let ramp = |a: f32, b: f32| (1..=FADE).map(move |i| a + (b - a) * i as f32 / FADE as f32);
    let mut expected = std::iter::repeat_n(START, 137)
        .chain(ramp(START, 1.0))
        .chain(std::iter::repeat_n(1.0, 37))
        .chain(ramp(1.0, 0.0).take(300))
        .chain(ramp(1.0 - 300.0 / FADE as f32, END))
        .chain(std::iter::repeat_n(END, 83));
    let wet = if tap == SendTap::PreFader { 1.0 } else { 0.5 };
    let mut position = 0;
    for (gain, n) in [
        (START, 137),
        (1.0, 173),
        (1.0, FADE - 173 + 37),
        (0.0, 300),
        (END, FADE + 83),
    ] {
        if position != 0 {
            control.swap_plan(plan(gain)).unwrap();
        }
        let mut pcm = vec![f32::NAN; n * 2];
        for block in pcm.chunks_mut(2 * 109) {
            pump.render(block);
            assert!(!control.poll().faulted);
        }
        for frame in pcm.chunks_exact(2) {
            let i = 2 * ((start + position) % BEAT);
            let mix = 0.5 + wet * expected.next().unwrap();
            for (ch, &sample) in frame.iter().enumerate() {
                let want = beat[i + ch] * mix;
                assert!(
                    (sample - want).abs() < 4e-6,
                    "{tap:?} frame {position} ch {ch}: {sample} vs {want}"
                );
            }
            position += 1;
        }
    }
    assert!(expected.next().is_none());
    assert_eq!(control.telemetry().clipped(), 0);
    let delivery = compile(&studio.project, &store, &registry, RATE).unwrap();
    let printed = render_offline(EngineConfig::new(RATE), delivery.plan, FADE).unwrap();
    for (out, raw) in printed.iter().zip(beat) {
        assert!((out - raw * (0.5 + wet * END)).abs() < 1e-6);
    }
}

#[test]
fn live_send_gain_pre_fader_tracks_the_fade_across_swaps_and_loop_wrap() {
    check_live_send_gain(SendTap::PreFader);
}

#[test]
fn live_send_gain_post_fader_tracks_the_fade_across_swaps_and_loop_wrap() {
    check_live_send_gain(SendTap::PostFader);
}
