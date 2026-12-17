use std::path::Path;

use purloom_core::{ClipId, ClipWarpSpec, WarpPin, WarpStretchMode};

use super::{
    hear, print, read_wav_f32, same, BounceTarget, ClipMixProps, Command, FreezeOptions, Services,
    Studio, TempDir, Tick, TrackId, SAMPLE_RATE,
};

fn ordinary_print_source(
    dir: &Path,
    samples: &[f32],
    start: Tick,
    source_offset: i64,
    source_frames: i64,
) -> (Studio, TrackId, ClipId) {
    use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
    use purloom_core::{AssetId, EdgeFades, Project};
    use std::collections::BTreeMap;

    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.to_owned(),
        Services::headless(),
    );
    studio.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Warp".into(),
            })
            .changes
            .created[0],
    );
    let path = dir.join("source.wav");
    std::fs::write(
        &path,
        encode_wav(samples, 2, SAMPLE_RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let media = import_wav_into(dir, &path, studio.project()).unwrap();
    let asset = AssetId(studio.commit(media.add_asset()).changes.created[0]);
    let clip = studio
        .create_audio_clip(track, asset, start, source_offset, source_frames)
        .unwrap();
    assert!(studio.take_lanes(track).is_empty());
    (studio, track, clip)
}

fn ordinary_warp_fixture(dir: &Path, start: i64, looped: bool) -> (Studio, TrackId, ClipId) {
    let source_offset = 137;
    let source_frames = 7200;
    let samples: Vec<_> = (0..source_offset + source_frames + 99)
        .flat_map(|n| {
            let fade = n as f32 / 8192.;
            [
                0.075 + 0.35 * fade + ((n * 17) % 197) as f32 / 2048.,
                -0.18 + 0.38 * (1. - fade) + ((n * 7) % 53) as f32 / 1024.,
            ]
        })
        .collect();
    let (mut studio, track, clip) =
        ordinary_print_source(dir, &samples, Tick(start), source_offset, source_frames);
    let pins = [(137, 0), (2337, 156), (7337, 576)]
        .map(|(source_frame, rel)| WarpPin {
            source_frame,
            song_tick: Tick(start + rel),
            locked: true,
        })
        .to_vec();
    assert!(
        studio
            .commit(Command::SetClipWarpSpec {
                clip,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::RePitch,
                    pins,
                }),
            })
            .changed
    );
    assert!(
        studio
            .set_clip_mix_props(
                clip,
                Some(ClipMixProps {
                    gain_db: -1.25,
                    reverse: true,
                    pitch_semitones: -3.5,
                    loop_enabled: looped,
                    loop_length_ticks: looped.then_some(Tick(84)),
                    fade_in_ticks: Tick(11),
                    fade_out_ticks: Tick(112),
                    fade_in_curve: 0.31,
                    fade_out_curve: -0.25,
                    ..Default::default()
                }),
            )
            .changed
    );
    (studio, track, clip)
}

fn ordinary_warp_print_fx(studio: &mut Studio, track: TrackId) {
    use purloom_core::{ModuleKind, ParamKey};

    let processors: [(&str, &[(&str, f64)]); 2] = [
        ("purloom.lowpass", &[("cutoff", 0.32), ("q", 0.32)]),
        (
            "purloom.delay",
            &[
                ("sync", 0.),
                ("time_ms", 0.25),
                ("feedback", 0.75),
                ("mix", 0.6),
            ],
        ),
    ];
    for (position, (kind, controls)) in processors.into_iter().enumerate() {
        let params = controls
            .iter()
            .map(|&(key, value)| (ParamKey::new(key).unwrap(), value))
            .collect();
        assert!(
            studio
                .commit(Command::AddDevice {
                    track,
                    position,
                    kind: ModuleKind::new(kind).unwrap(),
                    module_version: 1,
                    enabled: true,
                    params,
                })
                .changed
        );
    }
}

#[test]
fn ordinary_warp_range_preserves_reverse_loop_phase_and_gates_before_filter_and_delay() {
    let temp = TempDir::new("ordinary-warp-wet-range");
    let (mut studio, track, clip) = ordinary_warp_fixture(&temp.0, 0, true);
    let (lo, hi) = (77, 226);
    let view = studio.project().tempo_map().at_rate(SAMPLE_RATE).unwrap();
    let (a, b) = (
        view.frame_at(Tick(lo)) as usize,
        view.frame_at(Tick(hi)) as usize,
    );
    let tail = SAMPLE_RATE as usize / 20;
    let dry = hear(studio.project(), &temp.0, SAMPLE_RATE, 0, b as u64);

    let oracle = TempDir::new("ordinary-warp-wet-oracle");
    let (mut gated, gated_track, _) = ordinary_print_source(&oracle.0, &dry, Tick(0), 0, b as i64);
    ordinary_warp_print_fx(&mut gated, gated_track);
    let reference = hear(
        gated.project(),
        &oracle.0,
        SAMPLE_RATE,
        0,
        (b + tail) as u64,
    );
    assert!(reference[2 * a..2 * (a + 48)]
        .iter()
        .any(|v| v.abs() > 0.01));
    assert!(reference[2 * b..2 * (b + 128)]
        .iter()
        .any(|v| v.abs() > 0.01));

    ordinary_warp_print_fx(&mut studio, track);
    let still_feeding = hear(studio.project(), &temp.0, SAMPLE_RATE, 0, (b + tail) as u64);
    assert!(reference[2 * b..]
        .iter()
        .zip(&still_feeding[2 * b..])
        .any(|(a, b)| (a - b).abs() > 0.01));
    let warp = studio.project().clip_warp_spec(clip).unwrap().clone();
    let actual = print(&mut studio, track, lo, hi, SAMPLE_RATE);
    same(&reference[2 * a..], &actual, SAMPLE_RATE);
    assert_eq!(studio.project().clip_warp_spec(clip), Some(&warp));
}

#[test]
fn ordinary_warp_range_bounce_does_not_lose_audio_after_its_native_end() {
    let temp = TempDir::new("ordinary-warp-past-dry-end");
    let (mut studio, track, clip) = ordinary_warp_fixture(&temp.0, 48, false);
    let (lo, hi) = (384, 517);
    let view = studio.project().tempo_map().at_rate(SAMPLE_RATE).unwrap();
    let (a, b) = (
        view.frame_at(Tick(lo)) as usize,
        view.frame_at(Tick(hi)) as usize,
    );
    let reference = hear(studio.project(), &temp.0, SAMPLE_RATE, 0, b as u64);
    assert!(reference[2 * a..2 * b].iter().any(|v| v.abs() > 0.1));
    let before = studio.project().snapshot();
    let actual = print(&mut studio, track, lo, hi, SAMPLE_RATE);
    same(
        &reference[2 * a..2 * b],
        &actual[..2 * (b - a)],
        SAMPLE_RATE,
    );
    assert!(actual[2 * (b - a)..].iter().all(|&v| v == 0.));
    assert_eq!(
        studio.project().clip_warp_spec(clip),
        before.clip_warp_spec(clip)
    );
}

#[test]
fn non_destructive_arranger_selection_prints_only_the_ordinary_warped_region() {
    use purloom_app::V2HeadlessApp;
    use purloom_features::{V2Action, ViewMode};

    let temp = TempDir::new("ordinary-warp-selection");
    let (studio, track, clip) = ordinary_warp_fixture(&temp.0, 48, false);
    let (lo, hi) = (384, 517);
    let view = studio.project().tempo_map().at_rate(SAMPLE_RATE).unwrap();
    let (a, b) = (
        view.frame_at(Tick(lo)) as usize,
        view.frame_at(Tick(hi)) as usize,
    );
    let reference = hear(studio.project(), &temp.0, SAMPLE_RATE, 0, b as u64);
    let expected = &reference[2 * a..2 * b];
    assert!(expected.iter().any(|v| v.abs() > 0.1));

    let before = studio.project().snapshot();
    purloom_core::save_atomic(studio.project(), temp.0.join("project.purloom")).unwrap();
    let mut app = V2HeadlessApp::open_folder(&temp.0, Services::headless()).unwrap();
    app.workbench_mut().set_view_mode(ViewMode::Arrange);
    app.dispatch_actions(&[V2Action::SelectTrack(track.0), V2Action::SelectClip(clip.0)]);
    app.workbench_mut().arranger_range = Some((track.0, lo as f64, hi as f64));
    assert_eq!(
        app.workbench().arranger_range_clip_ids(),
        Some(vec![clip.0])
    );
    app.dispatch_actions(&[V2Action::BounceTrackInPlace {
        replace_on_track: false,
    }]);

    let project = app.studio().project();
    let printed = project.clips().values().find(|c| c.track != track).unwrap();
    assert_eq!(printed.start, Tick(lo));
    let (spec, actual) = read_wav_f32(&temp.0.join(&project.assets()[&printed.asset].rel_path));
    assert_eq!((spec.sample_rate, spec.channels), (SAMPLE_RATE, 2));
    same(expected, &actual[..expected.len()], SAMPLE_RATE);
    assert!(actual[expected.len()..].iter().all(|&v| v == 0.));
    assert_eq!(project.clips().get(&clip), before.clips().get(&clip));
    assert_eq!(project.clip_mix_props(clip), before.clip_mix_props(clip));
    assert_eq!(project.clip_warp_spec(clip), before.clip_warp_spec(clip));
    assert!(project.take_lanes().is_empty());
}

fn ordinary_print_media(dir: &Path) -> Vec<std::ffi::OsString> {
    let mut names = std::fs::read_dir(dir.join("media"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn replacing_only_part_of_a_pitched_warp_tail_cannot_change_the_unprinted_audio() {
    let temp = TempDir::new("ordinary-warp-replace-refusal");
    let (mut studio, track, _) = ordinary_warp_fixture(&temp.0, 48, false);
    let (lo, hi) = (384, 517);
    let view = studio.project().tempo_map().at_rate(SAMPLE_RATE).unwrap();
    let (a, b, end) = (
        view.frame_at(Tick(lo)) as usize,
        view.frame_at(Tick(hi)) as usize,
        view.frame_at(Tick(624)) as usize,
    );
    let audio = hear(studio.project(), &temp.0, SAMPLE_RATE, 0, end as u64);
    assert!(audio[..2 * a].iter().any(|sample| sample.abs() > 0.1));
    assert!(audio[2 * b..].iter().any(|sample| sample.abs() > 0.1));
    let bytes = purloom_core::save_to_string(studio.project());
    let undo = studio.history().undo_len();
    let redo = studio.history().redo_len();
    let media = ordinary_print_media(&temp.0);
    assert!(studio
        .bounce_range_in_place(
            track,
            Tick(lo),
            Tick(hi),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default()
                .with_sample_rate(SAMPLE_RATE)
                .with_tail_seconds(0.),
        )
        .is_err());
    assert_eq!(purloom_core::save_to_string(studio.project()), bytes);
    assert_eq!(
        (studio.history().undo_len(), studio.history().redo_len()),
        (undo, redo)
    );
    assert_eq!(ordinary_print_media(&temp.0), media);
    same(
        &audio,
        &hear(studio.project(), &temp.0, SAMPLE_RATE, 0, end as u64),
        SAMPLE_RATE,
    );
}

fn assert_ordinary_baked_clip(
    studio: &Studio,
    dir: &Path,
    track: TrackId,
    clip: ClipId,
    start: Tick,
    expected: &[f32],
) {
    let project = studio.project();
    let baked = project.audio_clip(clip).unwrap();
    let frames = (expected.len() / 2) as i64;
    assert_eq!(
        (
            baked.track,
            baked.start,
            baked.source_offset,
            baked.source_frames
        ),
        (track, start, 0, frames)
    );
    assert!(baked.stretch_length.is_none());
    assert!(project.clip_warp_spec(clip).is_none());
    let (spec, pcm) = read_wav_f32(&dir.join(&project.assets()[&baked.asset].rel_path));
    assert_eq!(
        (spec.sample_rate, spec.channels, spec.format, spec.frames),
        (
            SAMPLE_RATE,
            2,
            purloom_audio_io::SampleFormat::Float32,
            frames as u64
        )
    );
    same(expected, &pcm, SAMPLE_RATE);
}

fn consolidate_ordinary_clip(studio: &mut Studio, clip: ClipId) -> ClipId {
    let edit = studio.consolidate_clips(&[clip], None);
    assert!(edit.changed, "{:?}", edit.message);
    edit.changes
        .created
        .into_iter()
        .map(ClipId)
        .find(|&id| studio.project().audio_clip(id).is_some())
        .expect("consolidation created an audio clip")
}

fn assert_ordinary_print_undo(
    studio: &mut Studio,
    dir: &Path,
    before: &purloom_core::Project,
    pcm: &[f32],
) {
    assert!(studio.undo().changed);
    let restored = studio.project();
    assert_eq!(restored.clips(), before.clips());
    assert_eq!(restored.assets(), before.assets());
    for &id in before.clips().keys() {
        assert_eq!(restored.clip_mix_props(id), before.clip_mix_props(id));
        assert_eq!(restored.clip_warp_spec(id), before.clip_warp_spec(id));
    }
    same(
        pcm,
        &hear(restored, dir, SAMPLE_RATE, 0, (pcm.len() / 2) as u64),
        SAMPLE_RATE,
    );
}

#[test]
fn replaces_the_whole_active_ordinary_warp_and_undo_restores_its_source() {
    let temp = TempDir::new("ordinary-warp-replace-full");
    let (start, end) = (Tick(48), Tick(624));
    let (mut studio, track, clip) = ordinary_warp_fixture(&temp.0, start.0, false);
    let before = studio.project().snapshot();
    let view = before.tempo_map().at_rate(SAMPLE_RATE).unwrap();
    let (a, native, b) = (
        view.frame_at(start) as usize,
        view.frame_at(before.clip_end(clip).unwrap()) as usize,
        view.frame_at(end) as usize,
    );
    let frames = b as u64 + 257;
    let pcm = hear(&before, &temp.0, SAMPLE_RATE, 0, frames);
    assert!(native < b);
    assert!(pcm[2 * native..2 * b].iter().any(|v| v.abs() > 0.1));
    assert!(pcm[2 * b..].iter().all(|&v| v == 0.));

    let bounce = studio
        .bounce_range_in_place(
            track,
            start,
            end,
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default()
                .with_sample_rate(SAMPLE_RATE)
                .with_tail_seconds(0.),
        )
        .expect("the range covers the active warp completely");
    assert_eq!((bounce.target_track_id, bounce.replaced_clips), (track, 1));
    assert_eq!(bounce.frames, (b - a) as i64);
    assert!(studio.project().audio_clip(clip).is_none());
    assert_eq!(studio.project().clips_on_track(track).count(), 1);
    assert_ordinary_baked_clip(
        &studio,
        &temp.0,
        track,
        bounce.clip_id,
        start,
        &pcm[2 * a..2 * b],
    );
    same(
        &pcm,
        &hear(studio.project(), &temp.0, SAMPLE_RATE, 0, frames),
        SAMPLE_RATE,
    );
    assert_ordinary_print_undo(&mut studio, &temp.0, &before, &pcm);
}

#[test]
fn consolidating_one_ordinary_warp_uses_its_engine_end_not_the_last_pin_or_native_end() {
    for (single_tail, length, witness) in [(true, 288, 144), (false, 576, 288)] {
        let temp = TempDir::new("ordinary-warp-consolidate-full");
        let start = Tick(48);
        let (mut studio, track, clip) = ordinary_warp_fixture(&temp.0, start.0, false);
        if single_tail {
            let source = studio.project().audio_clip(clip).unwrap();
            let source_end = (source.source_offset + source.source_frames) as u64;
            assert!(
                studio
                    .commit(Command::SetClipWarpSpec {
                        clip,
                        warp: Some(ClipWarpSpec {
                            mode: WarpStretchMode::RePitch,
                            pins: vec![WarpPin {
                                source_frame: source_end,
                                song_tick: Tick(start.0 + witness),
                                locked: true,
                            }],
                        }),
                    })
                    .changed
            );
        }
        let before = studio.project().snapshot();
        let view = before.tempo_map().at_rate(SAMPLE_RATE).unwrap();
        let (a, middle, b) = (
            view.frame_at(start) as usize,
            view.frame_at(Tick(start.0 + witness)) as usize,
            view.frame_at(Tick(start.0 + length)) as usize,
        );
        let frames = b as u64 + 257;
        let pcm = hear(&before, &temp.0, SAMPLE_RATE, 0, frames);
        assert!(pcm[2 * middle..2 * b].iter().any(|v| v.abs() > 0.1));
        assert!(pcm[2 * b..].iter().all(|&v| v == 0.));

        let baked = consolidate_ordinary_clip(&mut studio, clip);
        assert!(studio.project().audio_clip(clip).is_none());
        assert_eq!(studio.project().clips_on_track(track).count(), 1);
        assert_ordinary_baked_clip(&studio, &temp.0, track, baked, start, &pcm[2 * a..2 * b]);
        same(
            &pcm,
            &hear(studio.project(), &temp.0, SAMPLE_RATE, 0, frames),
            SAMPLE_RATE,
        );
        assert_ordinary_print_undo(&mut studio, &temp.0, &before, &pcm);
    }
}

fn check_print_after_compressed_ordinary_warp(replace: bool) {
    let temp = TempDir::new("ordinary-warp-compressed-neighbor");
    let (mut studio, track, warp) = ordinary_warp_fixture(&temp.0, 48, false);
    let (start, end) = (Tick(192), Tick(288));
    let mut compressed = studio.project().clip_warp_spec(warp).unwrap().clone();
    compressed.pins[1].song_tick = Tick(108);
    compressed.pins[2].song_tick = start;
    assert!(
        studio
            .commit(Command::SetClipWarpSpec {
                clip: warp,
                warp: Some(compressed)
            })
            .changed
    );
    assert!(studio.project().clip_end(warp).unwrap() > end);
    let view = studio.project().tempo_map().at_rate(SAMPLE_RATE).unwrap();
    let (a, b) = (view.frame_at(start) as usize, view.frame_at(end) as usize);
    let frames = b as u64 + 257;
    let first = hear(studio.project(), &temp.0, SAMPLE_RATE, 0, frames);
    assert!(first[..2 * a].iter().any(|v| v.abs() > 0.1));
    assert!(first[2 * a..].iter().all(|&v| v == 0.));

    let asset = studio.project().audio_clip(warp).unwrap().asset;
    let second = studio
        .create_audio_clip(track, asset, start, 511, 2400)
        .unwrap();
    let before = studio.project().snapshot();
    assert_eq!(before.clip_end(second), Some(end));
    let pcm = hear(&before, &temp.0, SAMPLE_RATE, 0, frames);
    same(&first[..2 * a], &pcm[..2 * a], SAMPLE_RATE);
    assert!(pcm[2 * a..2 * b].iter().any(|v| v.abs() > 0.1));
    assert!(pcm[2 * b..].iter().all(|&v| v == 0.));

    let baked = if replace {
        let report = studio
            .bounce_range_in_place(
                track,
                start,
                end,
                BounceTarget::ReplaceOnTrack,
                FreezeOptions::default()
                    .with_sample_rate(SAMPLE_RATE)
                    .with_tail_seconds(0.),
            )
            .expect("the preceding warp has finished playing");
        assert_eq!(report.replaced_clips, 1);
        report.clip_id
    } else {
        consolidate_ordinary_clip(&mut studio, second)
    };
    let project = studio.project();
    assert!(project.audio_clip(second).is_none());
    assert_eq!(project.clips_on_track(track).count(), 2);
    assert_eq!(project.audio_clip(warp), before.audio_clip(warp));
    assert_eq!(project.clip_mix_props(warp), before.clip_mix_props(warp));
    assert_eq!(project.clip_warp_spec(warp), before.clip_warp_spec(warp));
    assert_ordinary_baked_clip(&studio, &temp.0, track, baked, start, &pcm[2 * a..2 * b]);
    same(
        &pcm,
        &hear(project, &temp.0, SAMPLE_RATE, 0, frames),
        SAMPLE_RATE,
    );
}

#[test]
fn replacing_the_next_clip_leaves_an_already_ended_compressed_warp_alone() {
    check_print_after_compressed_ordinary_warp(true);
}

#[test]
fn consolidating_the_next_clip_leaves_an_already_ended_compressed_warp_alone() {
    check_print_after_compressed_ordinary_warp(false);
}
