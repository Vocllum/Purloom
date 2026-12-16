use super::{hosted_print, read_wav_f32, render_project_span, TempDir};
use purloom_app::studio::{BounceTarget, FreezeOptions, Services, Studio};
use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
use purloom_core::{
    save_atomic, ClipId, ClipMixProps, Command, EdgeFadeMode, EdgeFades, ModuleKind, ParamKey,
    Project, Tick, TrackId,
};
use std::collections::BTreeMap;
use std::fs;

fn loop_fixture(dir: &TempDir, reverse: bool, pitch: f32) -> (Studio, TrackId, ClipId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.0.clone(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Pulse".into(),
            })
            .changes
            .created[0],
    );
    studio.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        mode: EdgeFadeMode::Always,
    }));
    let src = dir.0.join("phrase.wav");
    let mut samples = vec![0.75; 137 * 2];
    for n in 0..7200 {
        samples.extend_from_slice(&[[0.5, -0.5, 0.25][n / 2400], (n as f32 - 3600.) / 8192.]);
    }
    if !reverse && pitch == 0. {
        samples[137 * 2..137 * 2 + 2].fill(0.);
        samples[(137 + 7199) * 2..].fill(0.);
    }
    fs::write(
        &src,
        encode_wav(&samples, 2, 48_000, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let media = import_wav_into(&dir.0, &src, studio.project()).unwrap();
    assert!(studio.commit(media.add_asset()).changed);
    let asset = *studio.project().assets().keys().next().unwrap();
    let id = studio
        .create_audio_clip(track, asset, Tick(0), 137, 7200)
        .unwrap();
    assert!(
        studio
            .set_clip_mix_props(
                id,
                Some(ClipMixProps {
                    loop_enabled: true,
                    loop_length_ticks: Some(Tick(96)),
                    reverse,
                    pitch_semitones: pitch,
                    ..Default::default()
                })
            )
            .changed
    );
    (studio, track, id)
}

fn print(
    studio: &mut Studio,
    dir: &TempDir,
    track: TrackId,
    lo: i64,
    hi: i64,
    rate: u32,
) -> Vec<f32> {
    let report = studio
        .bounce_range_in_place(
            track,
            Tick(lo),
            Tick(hi),
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default()
                .with_sample_rate(rate)
                .with_tail_seconds(0.05),
        )
        .unwrap();
    let (output, channels, _, wav) = read_wav_f32(&dir.0.join(report.rel_path));
    assert_eq!((rate, 2), (output, channels));
    wav
}

#[test]
fn loop_print_keeps_the_playback_cycle_not_the_last_material_in_the_file() {
    for (reverse, pitch, lo, hi, rate) in [
        (true, 0.0, 0, 192, 48_000),
        (true, 0.0, 8, 96, 44_100),
        (false, 12.0, 0, 24, 48_000),
        (true, -3.0, 55, 216, 88_200),
        (true, 0.0, 0, 24, 88_200),
        (true, 12.0, 20, 120, 192_000),
    ] {
        let dir = TempDir::new("loop-print");
        let (mut s, track, id) = loop_fixture(&dir, reverse, pitch);
        let view = s.project().tempo_map().at_rate(rate).unwrap();
        let start = view.frame_at(Tick(lo)) as usize;
        let end = view.frame_at(Tick(hi)) as usize;
        let original = render_project_span(s.project(), &dir.0, rate, 0, end as u64);
        let expected = &original[start * 2..];
        assert!(expected.iter().any(|n| n.abs() > 0.2));
        let wav = print(&mut s, &dir, track, lo, hi, rate);
        assert_eq!(wav.len(), expected.len() + (rate / 20) as usize * 2);
        assert!(
            wav[..expected.len()] == *expected,
            "{reverse} {pitch} {lo}..{hi} at {rate}"
        );
        assert!(wav[expected.len()..].iter().all(|v| *v == 0.));
        assert!(s.undo().changed);
        assert!(original == render_project_span(s.project(), &dir.0, rate, 0, end as u64));
        assert!(s.redo().changed);
        save_atomic(s.project(), dir.0.join("project.purloom")).unwrap();
        drop(s);
        let reloaded = Studio::open_folder(&dir.0, Services::headless()).unwrap();
        assert_eq!(reloaded.project().clips()[&id].source_offset, 137);
    }
}

#[test]
fn two_linked_instances_stop_at_the_same_output_frame_without_moving_either_read_head() {
    let dir = TempDir::new("loop-pool");
    let (mut s, track, id) = loop_fixture(&dir, true, 0.);
    assert!(
        s.commit(Command::DuplicateClipLinked {
            id,
            track,
            start: Tick(48)
        })
        .changed
    );
    let before = render_project_span(s.project(), &dir.0, 48000, 0, 4800);
    assert_eq!(before[0], 0.5);
    assert_eq!(before[2 * 1601], 1.0);
    let wav = print(&mut s, &dir, track, 0, 192, 48_000);
    assert!(wav[..9600] == before);
    assert!(wav[9600..].iter().all(|v| *v == 0.));
    assert_eq!(s.project().clip_links().len(), 2);
    assert!(s
        .project()
        .clips_on_track(track)
        .all(|c| c.source_offset == 137 && c.source_frames == 7200));
}

#[test]
fn the_range_gate_is_before_fx_and_does_not_cut_the_delay_tail() {
    let dir = TempDir::new("loop-delay");
    let (mut s, track, id) = loop_fixture(&dir, true, 0.);
    let params = [
        ("sync", 0.),
        ("time_ms", 0.25),
        ("feedback", 0.75),
        ("mix", 0.6),
    ]
    .into_iter()
    .map(|(k, v)| (ParamKey::new(k).unwrap(), v))
    .collect();
    assert!(
        s.commit(Command::AddDevice {
            track,
            position: 0,
            kind: ModuleKind::new("purloom.delay").unwrap(),
            module_version: 1,
            enabled: true,
            params
        })
        .changed
    );
    let mut isolated = s.project().snapshot();
    isolated
        .apply(Command::TrimClip {
            id,
            start: Tick(0),
            source_offset: 137,
            source_frames: 4800,
        })
        .unwrap();
    let reference = render_project_span(&isolated, &dir.0, 48000, 0, 7200);
    assert!(reference[9728..].iter().any(|v| v.abs() > 0.01));
    let wav = print(&mut s, &dir, track, 0, 192, 48000);
    assert!(wav == reference);
}

#[test]
fn the_loop_input_gate_survives_hosted_pdc_and_preroll() {
    let dir = TempDir::new("loop-pdc");
    let (mut s, track, _) = loop_fixture(&dir, true, 0.);
    let reference = render_project_span(s.project(), &dir.0, 48000, 0, 4800);
    hosted_print(
        &mut s,
        track,
        purloom_engine::WorkerPluginSpec::DelayLatency(4355),
    );
    let wav = print(&mut s, &dir, track, 24, 192, 48000);
    assert!(wav[..8400] == reference[1200..9600]);
    assert!(wav[8400..].iter().all(|v| *v == 0.));
}

#[test]
fn a_quiet_file_end_must_not_disable_the_fade_at_the_new_audible_edge() {
    let dir = TempDir::new("loop-on-demand");
    let (mut s, track, _) = loop_fixture(&dir, false, 0.);
    s.commit(Command::SetEdgeFades(EdgeFades {
        mode: EdgeFadeMode::OnDemand,
        length_us: 4000,
    }));
    let pcm = print(&mut s, &dir, track, 0, 192, 48_000);
    assert_eq!(pcm[(4800 - 193) * 2], 0.5);
    assert_eq!(pcm[(4800 - 97) * 2], 0.25);
    assert_eq!(pcm[(4800 - 1) * 2], 0.);
}

#[test]
fn an_existing_manual_attack_keeps_priority_at_short_loop_edges() {
    let dir = TempDir::new("loop-short-manual");
    let (mut s, track, id) = loop_fixture(&dir, false, 0.);
    let mix = *s.project().clip_mix_props(id).unwrap();
    assert!(
        s.set_clip_mix_props(
            id,
            Some(ClipMixProps {
                fade_in_ticks: Tick(8),
                fade_out_ticks: Tick(4),
                ..mix
            })
        )
        .changed
    );
    let pcm = print(&mut s, &dir, track, 0, 4, 48_000);
    assert_eq!(pcm[2 * 60], 0.3);
    assert_eq!(pcm[2 * 99], 0.495);
}

#[test]
fn cropping_a_later_linked_instance_never_changes_the_earlier_source() {
    for muted in [true, false] {
        let dir = TempDir::new("loop-link-trim");
        let (mut s, track, id) = loop_fixture(&dir, true, 0.);
        let before = render_project_span(s.project(), &dir.0, 48000, 0, 8400);
        let added = s.commit(Command::DuplicateClipLinked {
            id,
            track,
            start: Tick(336),
        });
        assert!(added.changed);
        let other = s
            .project()
            .clips_on_track(track)
            .find(|c| c.id != id)
            .unwrap()
            .id;
        assert!(
            s.set_clip_mix_props(
                other,
                Some(ClipMixProps {
                    gain_db: -3.,
                    muted,
                    ..Default::default()
                })
            )
            .changed
        );
        assert_eq!(s.project().clip_links().len(), 2);
        assert!(s.project().clip_mix_props(id).unwrap().loop_enabled);
        let wav = print(&mut s, &dir, track, 0, 360, 48000);
        assert!(wav[..16800] == before);
        assert_eq!(s.project().clip_links().len(), 2);
    }
}

#[test]
fn manual_loop_release_uses_the_tempo_at_the_new_right_edge() {
    use purloom_core::{Tempo, TempoMap};
    let dir = TempDir::new("loop-tempo-release");
    let (mut s, track, id) = loop_fixture(&dir, true, 0.);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(120), Tempo::from_bpm(240).unwrap())],
    )
    .unwrap();
    assert!(s.commit(Command::SetTempoMap { tempo_map }).changed);
    let mix = *s.project().clip_mix_props(id).unwrap();
    assert!(
        s.set_clip_mix_props(
            id,
            Some(ClipMixProps {
                fade_out_ticks: Tick(24),
                ..mix
            })
        )
        .changed
    );
    let pcm = print(&mut s, &dir, track, 0, 96, 48000);
    assert_eq!(pcm[2 * 1799], 0.5);
    assert_eq!(pcm[2 * 2099], 0.25);
    assert_eq!(pcm[2 * 2399], 0.);
    assert!(pcm[2 * 2400..].iter().all(|n| *n == 0.));
}
#[test]
fn a_right_only_print_does_not_change_the_existing_reverse_attack() {
    let dir = TempDir::new("loop-print-attack");
    let (mut s, track, id) = loop_fixture(&dir, false, 0.);
    let props = *s.project().clip_mix_props(id).unwrap();
    assert!(
        s.set_clip_mix_props(
            id,
            Some(ClipMixProps {
                reverse: true,
                ..props
            })
        )
        .changed
    );
    s.commit(Command::SetEdgeFades(EdgeFades {
        mode: EdgeFadeMode::OnDemand,
        length_us: 4000,
    }));
    let before = render_project_span(s.project(), &dir.0, 48_000, 0, 2400);
    assert_eq!(before[0], 0.5);
    let printed = print(&mut s, &dir, track, 0, 192, 48_000);
    assert!(printed[..before.len()] == before);
}
fn rounded_loop_source(
    dir: &TempDir,
    bpm: u16,
    start: i64,
    offset: i64,
    len: i64,
) -> (Studio, TrackId, ClipId) {
    use purloom_core::{Tempo, TempoMap};
    let mut s = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.0.clone(),
        Services::headless(),
    );
    assert_eq!(s.project().preferred_sample_rate(), 48_000);
    if bpm != 120 {
        let tempo_map = TempoMap::new(Tempo::from_bpm(bpm.into()).unwrap(), &[]).unwrap();
        assert!(s.commit(Command::SetTempoMap { tempo_map }).changed);
    }
    let track = TrackId(
        s.commit(Command::AddTrack {
            name: "Phase".into(),
        })
        .changes
        .created[0],
    );
    s.commit(Command::SetEdgeFades(EdgeFades {
        mode: EdgeFadeMode::Always,
        length_us: 0,
    }));
    let src = dir.0.join("loop-44k.wav");
    let pcm: Vec<_> = (0..4096).flat_map(|n| [0.25, n as f32 / 8192.]).collect();
    fs::write(
        &src,
        encode_wav(&pcm, 2, 44100, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let media = import_wav_into(&dir.0, &src, s.project()).unwrap();
    assert!(s.commit(media.add_asset()).changed);
    let asset = *s.project().assets().keys().next().unwrap();
    let id = s
        .create_audio_clip(track, asset, Tick(start), offset, len)
        .unwrap();
    assert!(
        s.set_clip_mix_props(
            id,
            Some(ClipMixProps {
                loop_enabled: true,
                loop_length_ticks: Some(Tick(12)),
                reverse: true,
                ..Default::default()
            })
        )
        .changed
    );
    (s, track, id)
}

#[test]
fn an_explicit_range_stops_at_the_grid_but_whole_loop_print_keeps_the_resampled_end() {
    let dir = TempDir::new("loop-44k-plus");
    let (mut s, track, id) = rounded_loop_source(&dir, 120, 1, 3, 919);
    assert_eq!(s.project().clip_end(id), Some(Tick(41)));
    let before = render_project_span(s.project(), &dir.0, 48000, 0, 1050);
    assert!(before[2 * 1025].abs() > 0.2);
    assert_eq!(before[2 * 1026], 0.);
    let crop = print(&mut s, &dir, track, 1, 41, 48000);
    assert!(crop[..2000] == before[50..2050]);
    assert!(crop[2000..].iter().all(|v| *v == 0.));
    assert!(s.undo().changed);
    let whole = s.bounce_selection_or_track(track, &[id], None);
    assert!(whole.changed, "{whole:?}");
    let asset = purloom_core::AssetId(whole.changes.created[1]);
    let full = read_wav_f32(&dir.0.join(&s.project().assets()[&asset].rel_path)).3;
    assert!(full[..2002] == before[50..2052]);
    assert!(full[2002..].iter().all(|v| *v == 0.));
}

#[test]
fn a_loop_ending_one_frame_early_never_grows_to_the_cut() {
    let dir = TempDir::new("loop-44k-minus");
    let (mut s, track, id) = rounded_loop_source(&dir, 123, 5, 17, 1255);
    assert_eq!(s.project().clip_end(id), Some(Tick(62)));
    let before = render_project_span(s.project(), &dir.0, 48000, 0, 1500);
    assert!(before[2 * 1485].abs() > 0.2);
    assert_eq!(before[2 * 1486], 0.);
    let crop = print(&mut s, &dir, track, 0, 61, 48000);
    assert!(crop[..3000] == before);
}
#[test]
fn a_selected_whole_loop_keeps_its_resampled_tail_when_replaced_in_arrange() {
    use purloom_app::V2HeadlessApp;
    use purloom_features::V2Action;
    let dir = TempDir::new("loop-replace-grid");
    let (s, track, id) = rounded_loop_source(&dir, 120, 1, 3, 919);
    let before = render_project_span(s.project(), &dir.0, 48_000, 0, 1050);
    save_atomic(s.project(), dir.0.join("project.purloom")).unwrap();
    drop(s);
    let mut app = V2HeadlessApp::open_folder(&dir.0, Services::headless()).unwrap();
    app.dispatch_actions(&[V2Action::SelectTrack(track.0), V2Action::SelectClip(id.0)]);
    assert_eq!(app.vm().selected_clip_id, id.0);
    assert!(app.controller_mut().bounce_in_place(true));
    let replaced = app.studio().project();
    assert!(!replaced.clips().contains_key(&id));
    let new_clip = replaced.clips_on_track(track).next().unwrap();
    let full = read_wav_f32(&dir.0.join(&replaced.assets()[&new_clip.asset].rel_path)).3;
    assert!(full[..2002] == before[50..2052]);
    assert!(full[2002..].iter().all(|v| *v == 0.));
    app.dispatch_actions(&[V2Action::Undo]);
    assert!(render_project_span(app.studio().project(), &dir.0, 48_000, 0, 1050) == before);
}

#[test]
fn a_second_source_beginning_exactly_at_the_last_output_boundary_is_silent() {
    let dir = TempDir::new("loop-last-boundary");
    let (mut s, track, id) = rounded_loop_source(&dir, 999, 0, 3, 919);
    let view = s.project().tempo_map().at_rate(8000).unwrap();
    let end = view.frame_at(Tick(101));
    assert_eq!(view.frame_at(Tick(100)), end);
    let before = render_project_span(s.project(), &dir.0, 8000, 0, end as u64);
    assert!(
        s.commit(Command::DuplicateClipLinked {
            id,
            track,
            start: Tick(100)
        })
        .changed
    );
    let wav = print(&mut s, &dir, track, 0, 101, 8000);
    assert!(wav[..before.len()] == before);
    assert!(wav[before.len()..].iter().all(|n| *n == 0.));
}

#[test]
fn input_gates_require_ordinary_loops_even_for_an_empty_interval() {
    use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
    use purloom_core::{ClipWarpSpec, WarpStretchMode};
    use purloom_devices::ModuleRegistry;
    use purloom_engine::{compile_offline_mix_with_loop_end, prepare_assets, OfflineLoopEnd};
    let dir = TempDir::new("loop-api");
    let (mut s, _, id) = loop_fixture(&dir, true, 0.);
    let mut store = AssetStore::new(dir.0.clone(), DEFAULT_BUDGET_BYTES);
    prepare_assets(s.project(), &mut store, 48_000).unwrap();
    let registry = ModuleRegistry::builtin();
    let accepts = |s: &Studio, id: ClipId, frame: i64| {
        compile_offline_mix_with_loop_end(
            s.project(),
            &store,
            &registry,
            48_000,
            Vec::new(),
            Some(OfflineLoopEnd {
                frame,
                clips: [id].into(),
            }),
        )
        .is_ok()
    };
    for frame in [0, 48] {
        assert!(accepts(&s, id, frame));
        assert!(s.set_clip_mix_props(id, None).changed);
        assert!(!accepts(&s, id, frame), "not a loop");
        assert!(s.undo().changed);
        assert!(
            s.set_clip_warp_spec(
                id,
                Some(ClipWarpSpec {
                    mode: WarpStretchMode::RePitch,
                    pins: Vec::new()
                })
            )
            .changed
        );
        assert!(!accepts(&s, id, frame), "warped");
        assert!(s.undo().changed);
        assert!(
            s.commit(Command::SetClipStretch {
                id,
                length: Some(Tick(300))
            })
            .changed
        );
        assert!(!accepts(&s, id, frame), "stretched");
        assert!(s.undo().changed);
        assert!(!accepts(&s, ClipId(999_999), frame), "missing");
    }
}
