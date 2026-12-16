use std::fs;
use std::path::{Path, PathBuf};

use crate::harness::{SilentE2eApp, TempDir};
use crate::loop_split::SimulatedOutput;
use crate::phase2_loops::render_project_at_rate;
use purloom_app::studio::{Services, Studio};
use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
use purloom_core::{
    save_atomic, AssetId, ClipMixProps, Command, EdgeFades, Project, Tick, TrackId,
};
use purloom_features::{comping, V2Action, ViewMode};
use purloom_ui_core::{type_scale, TextEngine, WidgetId};

fn fixture(dir: &TempDir, partial_pitch: bool) -> (SilentE2eApp, TrackId) {
    let mut studio = Studio::from_project(
        Project::new(),
        Default::default(),
        dir.path().into(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Passes".into(),
            })
            .changes
            .created[0],
    );
    studio.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let mut settings = studio.comp_settings();
    settings.crossfade_ms = 0.0;
    settings.auto_xfade = false;
    studio.set_comp_settings(settings);
    let samples: Vec<f32> = [1.0, -1.0]
        .into_iter()
        .flat_map(|sign| {
            (1..=7200)
                .flat_map(move |f| [sign * f as f32 / 16384., sign * (f - 3600) as f32 / 8192.])
        })
        .collect();
    let path = dir.child("passes.wav");
    fs::write(
        &path,
        encode_wav(&samples, 2, 48_000, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let imported = import_wav_into(dir.path(), &path, studio.project()).unwrap();
    let asset = AssetId(studio.commit(imported.add_asset()).changes.created[0]);
    let split = studio
        .split_recording_into_take_lanes(track, asset, Tick(0), Tick(288), 576)
        .unwrap();
    let id = split.passes[0].clip_id;
    let props = if partial_pitch {
        ClipMixProps {
            pitch_semitones: 12.,
            ..Default::default()
        }
    } else {
        ClipMixProps {
            reverse: true,
            loop_enabled: true,
            loop_length_ticks: Some(Tick(96)),
            ..Default::default()
        }
    };
    assert!(studio.set_clip_mix_props(id, Some(props)).changed);
    if partial_pitch {
        assert!(
            studio
                .swipe_comp_range(track, 0, Tick(48), Tick(96))
                .unwrap()
                .changed
        );
    } else {
        let lanes = studio.take_lanes(track);
        assert!(
            studio
                .commit(Command::SetCompRegion {
                    take_lane: lanes[1].id,
                    active_ranges: vec![]
                })
                .changed
        );
        assert!(
            studio
                .commit(Command::SetCompRegion {
                    take_lane: lanes[0].id,
                    active_ranges: vec![(Tick(128), Tick(160), id)]
                })
                .changed
        );
    }
    save_atomic(studio.project(), dir.child("project.purloom")).unwrap();
    drop(studio);
    let mut app = SilentE2eApp::open_folder(dir.path()).unwrap();
    app.set_viewport(960, 600, 1.);
    app.dispatch(&[V2Action::SelectTrack(track.0)]);
    app.workbench_mut().set_view_mode(ViewMode::Comp);
    app.tick();
    assert_eq!(app.vm().selected_track_id, track.0);
    (app, track)
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut names = fs::read_dir(dir.join("media"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn assert_refused(app: &mut SilentE2eApp, dir: &TempDir, rate: u32) {
    refusal_reason(app, dir, rate, &["手动「拼接为新片段」", "可能叠播"]);
}

fn refusal_reason(app: &mut SilentE2eApp, dir: &TempDir, rate: u32, words: &[&str]) {
    let p = app.studio().project().snapshot();
    let before = files(dir.path());
    let history = |app: &SilentE2eApp| {
        (
            app.studio().history().undo_len(),
            app.studio().history().redo_len(),
            app.studio().revision(),
        )
    };
    let depths = history(app);
    let hear = |app: &SilentE2eApp| render_project_at_rate(app.app().controller(), 8_000, rate);
    let pcm = hear(app);
    assert!(pcm.iter().any(|x| x.abs() > 0.01));
    app.click_widget(comping::ID_COMP_FLATTEN);
    app.tick();
    assert_eq!(app.studio().project(), &p);
    assert_eq!(files(dir.path()), before);
    assert_eq!(history(app), depths);
    assert!(hear(app) == pcm);
    let toast = app
        .workbench()
        .active_toast()
        .expect("explain why the comp was not flattened");
    assert!(
        toast.is_error
            && toast.message.contains("分轨未改")
            && words.iter().all(|&word| toast.message.contains(word)),
        "{toast:?}"
    );
    assert_eq!(app.app().last_error(), Some(toast.message.as_str()));
    let line = TextEngine::new().shape_line(&toast.message, &type_scale::BODY_12, None);
    if line.missing_glyphs == 0 {
        assert!(line.width <= 392., "warning clipped at {} px", line.width);
    }
    let dismiss = WidgetId::named("shell.toast.dismiss");
    for widget in [dismiss, comping::ID_COMP_NEW_CLIP] {
        let r = app.require_hit(widget);
        assert!(
            r.x >= 0. && r.y >= 0. && r.right() <= 960. && r.bottom() <= 600.,
            "{r:?}"
        );
    }
    app.click_widget(dismiss);
    assert!(app.workbench().active_toast().is_none());
    assert_eq!(history(app), depths);
    assert_eq!(files(dir.path()), before);
}

#[test]
fn the_manual_print_button_is_not_an_implicit_fallback_for_three_slices() {
    let dir = TempDir::new("comp-print-choice");
    let (mut app, track) = fixture(&dir, true);
    let source = app.studio().project().snapshot();
    let count = files(dir.path()).len();
    let depth = app.studio().history().undo_len();
    assert_refused(&mut app, &dir, 48_000);
    app.click_widget(comping::ID_COMP_NEW_CLIP);
    app.tick();
    let p = app.studio().project();
    assert_eq!(p.take_lanes(), source.take_lanes());
    assert_eq!(
        p.clips_on_track(track).count(),
        source.clips_on_track(track).count()
    );
    assert_eq!(p.tracks().len(), source.tracks().len() + 1);
    assert_eq!(p.assets().len(), source.assets().len() + 1);
    assert!(files(dir.path()).len() > count);
    assert_eq!(app.studio().history().undo_len(), depth + 1);
    assert!(app.studio_mut().undo().changed);
    assert_eq!(app.studio().project().clips(), source.clips());
    assert_eq!(app.studio().project().take_lanes(), source.take_lanes());
}

#[test]
fn a_reverse_cycle_can_fit_at_project_rate_but_not_the_negotiated_clock() {
    let dir = TempDir::new("comp-output-clock");
    let (mut app, track) = fixture(&dir, false);
    let mut status = app.studio().audio().unwrap().clone();
    status.rate = Some(32_000);
    app.studio_mut()
        .attach_playback(Box::new(SimulatedOutput(status.clone())));
    app.tick();
    assert_eq!(app.studio().audio().unwrap().rate, Some(32_000));
    assert_eq!(app.studio().project().preferred_sample_rate(), 48_000);
    assert_refused(&mut app, &dir, 32_000);
    status.rate = Some(48_000);
    app.studio_mut()
        .attach_playback(Box::new(SimulatedOutput(status)));
    app.tick();
    let pcm = render_project_at_rate(app.app().controller(), 8_000, 48_000);
    app.click_widget(comping::ID_COMP_FLATTEN);
    app.tick();
    assert!(app.studio().take_lanes(track).is_empty());
    let clip = app.studio().project().clips_on_track(track).next().unwrap();
    assert_eq!((clip.source_offset, clip.source_frames), (800, 800));
    assert!(render_project_at_rate(app.app().controller(), 8_000, 48_000) == pcm);
}

#[test]
fn disabling_auto_crossfades_keeps_the_last_duration_but_does_not_apply_it() {
    let dir = TempDir::new("comp-dry");
    let (mut app, track) = fixture(&dir, true);
    let studio = app.studio_mut();
    let id = studio.take_lanes(track)[0].source_clip.unwrap();
    assert!(studio.set_clip_mix_props(id, None).changed);
    let mut settings = studio.comp_settings();
    settings.auto_xfade = false;
    settings.crossfade_ms = 12.;
    assert!(studio.set_comp_settings(settings).changed);
    studio
        .swipe_comp_range(track, 1, Tick(0), Tick(288))
        .unwrap();
    studio
        .swipe_comp_range(track, 0, Tick(64), Tick(128))
        .unwrap();
    app.tick();
    let renders = |a: &SilentE2eApp| {
        [48000, 44100].map(|rate| render_project_at_rate(a.app().controller(), 8_000, rate))
    };
    let pcm = renders(&app);
    let media = files(dir.path());
    let history = app.studio().history().undo_len();
    app.click_widget(comping::ID_COMP_FLATTEN);
    app.tick();
    assert!(app.studio().take_lanes(track).is_empty());
    assert_eq!(app.studio().history().undo_len(), history + 1);
    assert_eq!(app.studio().comp_settings().crossfade_ms, 12.);
    assert_eq!(files(dir.path()), media);
    let after = renders(&app);
    for (expected, actual) in pcm.iter().zip(&after) {
        assert_eq!(expected.len(), actual.len());
        let changes = expected
            .iter()
            .zip(actual)
            .enumerate()
            .filter(|(_, (a, b))| a.to_bits() != b.to_bits())
            .collect::<Vec<_>>();
        if let Some((i, (a, b))) = changes.first() {
            panic!(
                "{} changed interleaved samples, first {i}: {a} -> {b}",
                changes.len()
            );
        }
    }
}

#[test]
fn partial_dormant_warp_shows_a_safe_alternative_before_removing_lanes() {
    let dir = TempDir::new("comp-dormant-pins");
    let (mut app, track) = fixture(&dir, false);
    let studio = app.studio_mut();
    let id = studio.take_lanes(track)[0].source_clip.unwrap();
    let warp = purloom_core::ClipWarpSpec {
        pins: vec![purloom_core::WarpPin {
            source_frame: 2_400,
            song_tick: Tick(96),
            locked: true,
        }],
        ..Default::default()
    };
    assert!(studio.set_clip_warp_spec(id, Some(warp.clone())).changed);
    app.tick();
    refusal_reason(&mut app, &dir, 48_000, &["Warp", "整段"]);
    assert_eq!(app.studio().clip_warp_spec(id), warp);
}
