use std::path::Path;

use purloom_core::{ClipId, ClipWarpSpec, WarpPin, WarpStretchMode};

use super::{
    hear, print, read_wav_f32, same, takes, BounceTarget, ClipMixProps, Command, FreezeOptions,
    Services, Studio, TempDir, Tick, TrackId, SAMPLE_RATE,
};

fn warped(dir: &Path, length: i64, pick: bool) -> (Studio, TrackId, ClipId) {
    let (mut s, track, _, _) = takes(dir, 0, ClipMixProps::default(), false);
    let lanes = s.take_lanes(track);
    let source = lanes[0].source_clip.unwrap();
    let pins = [(0, 0), (2400, length / 2), (7200, length)]
        .map(|(source_frame, t)| WarpPin {
            source_frame,
            song_tick: Tick(t),
            locked: true,
        })
        .to_vec();
    assert!(
        s.commit(Command::SetClipWarpSpec {
            clip: source,
            warp: Some(ClipWarpSpec {
                mode: WarpStretchMode::RePitch,
                pins
            })
        })
        .changed
    );
    if pick {
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane: lanes[1].id,
                active_ranges: vec![]
            })
            .changed
        );
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane: lanes[0].id,
                active_ranges: vec![(Tick(0), Tick(length), source)]
            })
            .changed
        );
    }
    (s, track, source)
}

#[test]
fn a_swipe_and_audition_use_the_same_warp_span_in_both_directions() {
    for length in [144, 576] {
        let temp = TempDir::new("warped-swipe");
        let (mut s, track, id) = warped(&temp.0, length, false);
        assert_eq!(s.take_lane_span(track, 0), Some((Tick(0), Tick(length))));
        assert!(
            s.swipe_comp_range(track, 0, Tick(12), Tick(700))
                .unwrap()
                .changed
        );
        let segments = s.active_comp_segments(track);
        let source = segments.iter().find(|seg| seg.clip_id == id).unwrap();
        assert_eq!((source.start, source.end), (Tick(12), Tick(length)));
        s.set_audition_take_lane(track, Some(0));
        let preview = s.effective_comp_segments(track);
        assert_eq!(preview.len(), 1);
        assert_eq!((preview[0].start, preview[0].end), (Tick(0), Tick(length)));
        s.set_audition_take_lane(track, None);
        assert_eq!(s.effective_comp_segments(track), segments);
    }
}

#[test]
fn printing_an_interior_section_never_retimes_the_take() {
    equal_print(72, 167);
}

#[test]
fn printing_past_the_native_end_uses_the_same_warp_clock() {
    equal_print(336, 517);
}

fn equal_print(lo: i64, hi: i64) {
    let temp = TempDir::new("warped-print");
    let (mut s, track, _) = warped(&temp.0, 576, true);
    for rate in [44_100, 48_000, 96_000, 192_000] {
        let view = s.project().tempo_map().at_rate(rate).unwrap();
        let (start, stop) = (view.frame_at(Tick(lo)), view.frame_at(Tick(hi)));
        let want = hear(s.project(), &temp.0, rate, 0, stop as u64);
        let expected = &want[2 * start as usize..];
        assert!(expected.iter().any(|&x| x.abs() > 0.01));
        let wav = print(&mut s, track, lo, hi, rate);
        same(expected, &wav[..expected.len()], rate);
        assert!(wav[expected.len()..].iter().all(|&x| x == 0.));
    }
    let before = purloom_core::save_to_string(s.project());
    assert!(s
        .bounce_range_in_place(
            track,
            Tick(lo),
            Tick(hi),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default()
        )
        .is_err());
    assert_eq!(purloom_core::save_to_string(s.project()), before);
}

#[test]
fn frozen_swipes_keep_the_audible_tail_and_thaw_to_the_same_warp() {
    let temp = TempDir::new("warped-freeze");
    let (mut s, track, id) = warped(&temp.0, 576, true);
    let spec = s.project().clip_warp_spec(id).unwrap().clone();
    let expected = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 14400);
    assert!(expected[15000..].iter().any(|&x| x.abs() > 0.1));
    let report = s
        .freeze_track(
            track,
            FreezeOptions::default()
                .with_sample_rate(SAMPLE_RATE)
                .with_tail_seconds(0.),
        )
        .unwrap();
    assert_eq!(report.content_end_tick, Tick(576));
    assert_eq!(report.frames, 14400);
    let (_, wav) = read_wav_f32(&temp.0.join(report.rel_path));
    same(&expected, &wav, SAMPLE_RATE);
    s.unfreeze_track(track).unwrap();
    let fresh = s.take_lanes(track)[0].source_clip.unwrap();
    assert_eq!(s.project().clip_warp_spec(fresh), Some(&spec));
    same(
        &expected,
        &hear(s.project(), &temp.0, SAMPLE_RATE, 0, 14400),
        SAMPLE_RATE,
    );
}

#[test]
fn v2_selected_bounce_does_not_stop_at_the_dry_end() {
    use purloom_app::V2HeadlessApp;
    use purloom_features::{V2Action, ViewMode};
    let temp = TempDir::new("warped-bounce-selected");
    let (s, track, id) = warped(&temp.0, 576, true);
    purloom_core::save_atomic(s.project(), temp.0.join("project.purloom")).unwrap();
    let expected = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 14400);
    let mut app = V2HeadlessApp::open_folder(&temp.0, Services::headless()).unwrap();
    app.workbench_mut().set_view_mode(ViewMode::Arrange);
    app.dispatch_actions(&[V2Action::SelectTrack(track.0), V2Action::SelectClip(id.0)]);
    app.dispatch_actions(&[V2Action::BounceTrackInPlace {
        replace_on_track: false,
    }]);
    let project = app.studio().project();
    let printed = project.clips().values().find(|c| c.track != track).unwrap();
    let (_, actual) = read_wav_f32(&temp.0.join(&project.assets()[&printed.asset].rel_path));
    assert!(
        actual.len() >= expected.len(),
        "{} rather than {}",
        actual.len(),
        expected.len()
    );
    same(&expected, &actual[..expected.len()], SAMPLE_RATE);
    assert!(actual[expected.len()..].iter().all(|&v| v == 0.));
}

#[test]
fn a_warped_neighbor_outside_the_print_keeps_both_sides_of_the_seam() {
    let temp = TempDir::new("warp-butt");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    super::adjacent_sources(
        &mut s,
        track,
        &[(0, 144, 144, false), (144, 288, 288, false)],
    );
    let id = s.active_comp_segments(track)[1].clip_id;
    assert!(
        s.commit(Command::SetClipWarpSpec {
            clip: id,
            warp: Some(ClipWarpSpec {
                mode: WarpStretchMode::RePitch,
                pins: vec![]
            })
        })
        .changed
    );
    let complete = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7200);
    for (lo, hi) in [(60, 144), (144, 210)] {
        let actual = print(&mut s, track, lo, hi, SAMPLE_RATE);
        let (a, b) = (lo as usize * 50, hi as usize * 50);
        same(&complete[a..b], &actual[..b - a], SAMPLE_RATE);
        assert!(actual[b - a..].iter().all(|&x| x == 0.));
    }
}

fn choose_warp_clock_take(s: &mut Studio, track: TrackId, clip: ClipId) {
    let lane = s.take_lanes(track)[0].id;
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: lane,
            active_ranges: vec![(Tick(0), Tick(600), clip)],
        })
        .changed
    );
}

fn editor_after_removing_warp_head(dir: &Path) -> (purloom_app::V2HeadlessApp, TrackId, ClipId) {
    use purloom_features::V2Action;

    let (mut s, track, clip) = warped(dir, 144, true);
    choose_warp_clock_take(&mut s, track, clip);
    purloom_core::save_atomic(s.project(), dir.join("project.purloom")).unwrap();
    let mut app = purloom_app::V2HeadlessApp::open_folder(dir, Services::headless()).unwrap();
    app.dispatch_actions(&[
        V2Action::RemoveWarpMarker {
            clip_id: clip.0,
            index: 0,
        },
        V2Action::RemoveWarpMarker {
            clip_id: clip.0,
            index: 0,
        },
    ]);
    let warp = app.studio().project().clip_warp_spec(clip).unwrap();
    assert_eq!(warp.mode, WarpStretchMode::RePitch);
    assert_eq!(
        warp.pins,
        [WarpPin {
            source_frame: 7200,
            song_tick: Tick(144),
            locked: true,
        }]
    );
    (app, track, clip)
}

fn use_partial_take_warp(dir: &Path, pins: &[(u64, i64)]) -> (Studio, TrackId, ClipId) {
    let (mut s, track, clip) = warped(dir, 600, true);
    assert!(
        s.commit(Command::SetClipWarpSpec {
            clip,
            warp: Some(ClipWarpSpec {
                mode: WarpStretchMode::RePitch,
                pins: pins
                    .iter()
                    .map(|&(source_frame, tick)| WarpPin {
                        source_frame,
                        song_tick: Tick(tick),
                        locked: true,
                    })
                    .collect(),
            }),
        })
        .changed
    );
    (s, track, clip)
}

fn complete_warp_take_samples(s: &Studio, end_tick: i64) -> Vec<f32> {
    let rate = SAMPLE_RATE;
    let view = s.project().tempo_map().at_rate(rate).unwrap();
    let frames = view.frame_at(Tick(end_tick)) as usize;
    let mut exact = hear(
        s.project(),
        s.folder().unwrap(),
        rate,
        0,
        frames as u64 + 96,
    );
    assert!(exact[2 * (frames - 96)..2 * frames]
        .iter()
        .any(|sample| sample.abs() > 0.1));
    assert!(exact[2 * frames..].iter().all(|&sample| sample == 0.));
    exact.truncate(2 * frames);
    exact
}

#[test]
fn v2_removing_the_head_pin_preserves_the_take_swipe_and_audition_extent() {
    let temp = TempDir::new("one-warp-pin-swipe");
    let (mut app, track, clip) = editor_after_removing_warp_head(&temp.0);
    complete_warp_take_samples(app.studio(), 288);
    let s = app.studio_mut();
    assert_eq!(s.take_lane_span(track, 0), Some((Tick(0), Tick(288))));
    s.set_audition_take_lane(track, Some(0));
    let audition = s.effective_comp_segments(track);
    assert_eq!(audition.len(), 1);
    assert_eq!(
        (audition[0].clip_id, audition[0].start, audition[0].end),
        (clip, Tick(0), Tick(288))
    );
    s.set_audition_take_lane(track, None);
    let picked = s.swipe_comp_range(track, 0, Tick(168), Tick(216)).unwrap();
    assert_eq!((picked.start, picked.end), (Tick(168), Tick(216)));
}

#[test]
fn one_warp_endpoint_freezes_all_audible_frames_and_restores_the_same_take() {
    let temp = TempDir::new("one-warp-pin-freeze");
    let (mut app, track, clip) = editor_after_removing_warp_head(&temp.0);
    let s = app.studio_mut();
    let warp = s.project().clip_warp_spec(clip).unwrap().clone();
    let expected = complete_warp_take_samples(s, 288);
    let report = s
        .freeze_track(
            track,
            FreezeOptions::default()
                .with_sample_rate(SAMPLE_RATE)
                .with_tail_seconds(0.),
        )
        .unwrap();
    assert_eq!((report.content_end_tick, report.frames), (Tick(288), 7200));
    let (_, actual) = read_wav_f32(&temp.0.join(report.rel_path));
    same(&expected, &actual, SAMPLE_RATE);
    s.unfreeze_track(track).unwrap();
    let lanes = s.take_lanes(track);
    let restored = lanes[0].source_clip.unwrap();
    assert_eq!(s.project().clip_warp_spec(restored), Some(&warp));
    assert_eq!(lanes[0].active_ranges, [(Tick(0), Tick(600), restored)]);
    same(&expected, &complete_warp_take_samples(s, 288), SAMPLE_RATE);
}

#[test]
fn an_interior_range_after_the_only_warp_pin_prints_the_audible_take() {
    let temp = TempDir::new("one-warp-pin-range");
    let (mut app, track, _) = editor_after_removing_warp_head(&temp.0);
    let reference = complete_warp_take_samples(app.studio(), 288);
    let (lo, hi) = (168, 216);
    let actual = print(app.studio_mut(), track, lo, hi, SAMPLE_RATE);
    let (a, b) = (lo as usize * 50, hi as usize * 50);
    same(&reference[a..b], &actual[..b - a], SAMPLE_RATE);
    assert!(actual[b - a..].iter().all(|&sample| sample == 0.));
}

#[test]
fn selected_take_bounce_after_removing_the_head_pin_keeps_the_audible_tail() {
    use purloom_features::{V2Action, ViewMode};

    let temp = TempDir::new("one-warp-pin-bounce");
    let (mut app, track, clip) = editor_after_removing_warp_head(&temp.0);
    let expected = complete_warp_take_samples(app.studio(), 288);
    app.workbench_mut().set_view_mode(ViewMode::Arrange);
    app.dispatch_actions(&[V2Action::SelectTrack(track.0), V2Action::SelectClip(clip.0)]);
    app.dispatch_actions(&[V2Action::BounceTrackInPlace {
        replace_on_track: false,
    }]);
    let project = app.studio().project();
    let printed = project.clips().values().find(|c| c.track != track).unwrap();
    let (_, actual) = read_wav_f32(&temp.0.join(&project.assets()[&printed.asset].rel_path));
    assert!(actual.len() >= expected.len());
    same(&expected, &actual[..expected.len()], SAMPLE_RATE);
    assert!(actual[expected.len()..].iter().all(|&sample| sample == 0.));
}

#[test]
fn a_missing_tail_pin_extrapolates_the_selectable_take_past_its_dry_end() {
    let temp = TempDir::new("missing-warp-tail-pin");
    let (mut s, track, _) = use_partial_take_warp(&temp.0, &[(0, 0), (3600, 216)]);
    let expected = complete_warp_take_samples(&s, 432);
    assert_eq!(s.take_lane_span(track, 0), Some((Tick(0), Tick(432))));
    let picked = s.swipe_comp_range(track, 0, Tick(300), Tick(520)).unwrap();
    assert_eq!((picked.start, picked.end), (Tick(300), Tick(432)));
    let (lo, hi) = (340, 408);
    let actual = print(&mut s, track, lo, hi, SAMPLE_RATE);
    let (a, b) = (lo as usize * 50, hi as usize * 50);
    same(&expected[a..b], &actual[..b - a], SAMPLE_RATE);
    assert!(actual[b - a..].iter().all(|&sample| sample == 0.));
}

#[test]
fn internal_warp_pins_use_the_extrapolated_origin_and_end_for_audition() {
    let temp = TempDir::new("interior-warp-pins");
    let (mut s, track, clip) = use_partial_take_warp(&temp.0, &[(1800, 120), (5400, 336)]);
    complete_warp_take_samples(&s, 432);
    s.set_audition_take_lane(track, Some(0));
    let audition = s.effective_comp_segments(track);
    assert_eq!(audition.len(), 1);
    assert_eq!(
        (audition[0].clip_id, audition[0].start, audition[0].end),
        (clip, Tick(0), Tick(432))
    );
}

#[test]
fn a_single_far_offset_interior_pin_does_not_create_a_silent_selectable_tail() {
    let temp = TempDir::new("offset-warp-pin");
    let (mut s, track, _) = use_partial_take_warp(&temp.0, &[(3600, 480)]);
    complete_warp_take_samples(&s, 288);
    assert!(s.swipe_comp_range(track, 0, Tick(300), Tick(360)).is_err());
    assert_eq!(s.take_lane_span(track, 0), Some((Tick(0), Tick(288))));
}

fn adjacent_long_warp_take(dir: &Path, pick_end: i64) -> (Studio, TrackId, ClipId) {
    let (mut s, track, _, _) = takes(dir, 0, ClipMixProps::default(), true);
    super::adjacent_sources(
        &mut s,
        track,
        &[(0, 144, 144, false), (144, 288, pick_end, false)],
    );
    let right = s.active_comp_segments(track)[1].clip_id;
    assert!(
        s.commit(Command::SetClipWarpSpec {
            clip: right,
            warp: Some(ClipWarpSpec {
                mode: WarpStretchMode::RePitch,
                pins: [
                    WarpPin {
                        source_frame: 0,
                        song_tick: Tick(144),
                        locked: true,
                    },
                    WarpPin {
                        source_frame: 3600,
                        song_tick: Tick(300_144),
                        locked: true,
                    },
                ]
                .to_vec(),
            }),
        })
        .changed
    );
    (s, track, right)
}

#[test]
fn printing_before_a_rejected_warp_take_does_not_invent_a_butt_seam() {
    use purloom_audio_io::{AssetStore, StretchFailure, DEFAULT_BUDGET_BYTES};
    use purloom_engine::{
        compile_with_project_fades, prepare_assets, render_blocks, DiagnosticKind, EngineConfig,
        ModuleRegistry, Subject,
    };

    let temp = TempDir::new("omitted-overbudget-warp");
    let (mut s, track, right) = adjacent_long_warp_take(&temp.0, 300_144);
    let mut store = AssetStore::new(temp.0.clone(), DEFAULT_BUDGET_BYTES);
    prepare_assets(s.project(), &mut store, SAMPLE_RATE).unwrap();
    let full =
        compile_with_project_fades(s.project(), &store, &ModuleRegistry::builtin(), SAMPLE_RATE)
            .unwrap();
    assert!(full.diagnostics.iter().any(|d| {
        d.subject == Subject::Clip(right)
            && d.kind
                == DiagnosticKind::Stretch(StretchFailure::PcmBudget {
                    needed: 60_000_000,
                    limit: 48 << 20,
                })
    }));

    let mut reference = Vec::new();
    render_blocks(
        EngineConfig::new(SAMPLE_RATE),
        full.plan,
        0,
        3600,
        257,
        |block| {
            reference.extend_from_slice(block);
            Ok::<(), std::convert::Infallible>(())
        },
    )
    .unwrap();
    assert!(reference[7198].abs() > 0.1);

    let actual = print(&mut s, track, 60, 144, SAMPLE_RATE);
    let expected = &reference[60 * 50..144 * 50];
    same(expected, &actual[..expected.len()], SAMPLE_RATE);
    assert!(actual[expected.len()..].iter().all(|&v| v == 0.));
}

#[test]
fn a_short_pick_from_the_same_long_warp_still_shapes_the_butt_seam() {
    let temp = TempDir::new("omitted-long-warp-short-pick");
    let (mut s, track, _) = adjacent_long_warp_take(&temp.0, 288);
    let reference = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7200);
    assert!(reference[7198].abs() < 0.002);
    assert!(reference[7200].abs() < 0.002);
    assert!(reference[7200 - 960].abs() > 0.1);
    let actual = print(&mut s, track, 60, 144, SAMPLE_RATE);
    let expected = &reference[60 * 50..144 * 50];
    same(expected, &actual[..expected.len()], SAMPLE_RATE);
    assert!(actual[expected.len()..].iter().all(|&v| v == 0.));
}

#[test]
fn a_long_warp_pick_can_still_print_its_small_intersecting_window() {
    let temp = TempDir::new("inside-long-warp-short-print");
    let (mut s, track, right) = adjacent_long_warp_take(&temp.0, 288);
    let (lo, hi) = (168, 210);
    let reference = hear(s.project(), &temp.0, SAMPLE_RATE, 0, (hi * 25) as u64);
    let right_lane = s.take_lanes(track)[1].id;
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: right_lane,
            active_ranges: vec![(Tick(144), Tick(300_144), right)],
        })
        .changed
    );

    let expected = &reference[lo as usize * 50..hi as usize * 50];
    assert!(expected.iter().any(|v| v.abs() > 0.1));
    let actual = print(&mut s, track, lo, hi, SAMPLE_RATE);
    same(expected, &actual[..expected.len()], SAMPLE_RATE);
    assert!(actual[expected.len()..].iter().all(|&v| v == 0.));
}

#[test]
fn replacing_the_extrapolated_warp_tail_refuses_before_touching_the_take() {
    let temp = TempDir::new("replace-extrapolated-tail");
    let (mut s, track, _) = use_partial_take_warp(&temp.0, &[(0, 0), (3600, 216)]);
    complete_warp_take_samples(&s, 432);
    let before = purloom_core::save_to_string(s.project());
    let result = s.bounce_range_in_place(
        track,
        Tick(340),
        Tick(408),
        BounceTarget::ReplaceOnTrack,
        FreezeOptions::default(),
    );
    assert!(
        matches!(result, Err(purloom_app::studio::FreezeError::InvalidOptions(ref reason)) if reason.contains("录音分轨")),
        "{result:?}"
    );
    assert_eq!(purloom_core::save_to_string(s.project()), before);
}

#[test]
fn printing_beyond_a_compressed_take_does_not_stretch_it_over_real_audio() {
    let temp = TempDir::new("short-warp-tail-print");
    let (mut s, track, compressed) = use_partial_take_warp(&temp.0, &[(0, 0), (3600, 72)]);
    assert_eq!(s.project().clip_end(compressed), Some(Tick(288)));
    let asset = s.project().clips()[&compressed].asset;
    s.create_audio_clip(track, asset, Tick(192), 9000, 600)
        .unwrap();

    let reference = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 216 * 25);
    assert!(reference[130 * 50..144 * 50].iter().any(|v| v.abs() > 0.1));
    assert!(reference[168 * 50..192 * 50].iter().all(|&v| v == 0.));
    assert!(reference[192 * 50..216 * 50].iter().any(|v| v.abs() > 0.1));
    let expected = &reference[168 * 50..216 * 50];
    let printed = print(&mut s, track, 168, 216, SAMPLE_RATE);
    same(expected, &printed[..expected.len()], SAMPLE_RATE);
    assert!(printed[expected.len()..].iter().all(|&v| v == 0.));
}

#[test]
fn printing_each_side_of_a_compressed_take_end_keeps_the_real_butt_seam() {
    let temp = TempDir::new("short-warp-butt-seam");
    let (mut s, track, left) = use_partial_take_warp(&temp.0, &[(0, 0), (3600, 72)]);
    let mut comp = s.comp_settings();
    comp.auto_xfade = true;
    s.set_comp_settings(comp);
    let asset = s.project().clips()[&left].asset;
    let right = s
        .create_audio_clip(track, asset, Tick(144), 9000, 3600)
        .unwrap();
    let lanes = s.take_lanes(track);
    for (lane, start, end, clip) in [(lanes[0].id, 0, 144, left), (lanes[1].id, 144, 288, right)] {
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane: lane,
                active_ranges: vec![(Tick(start), Tick(end), clip)],
            })
            .changed
        );
    }

    let reference = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 210 * 25);
    let cut = 144 * 50;
    assert!(reference[cut - 960].abs() > 0.1);
    assert!(reference[cut - 2].abs() < 0.002);
    assert!(reference[cut].abs() < 0.002);
    assert!(reference[cut + 960].abs() > 0.1);

    for (lo, hi) in [(60, 144), (144, 210), (130, 164)] {
        let expected = &reference[lo as usize * 50..hi as usize * 50];
        let printed = print(&mut s, track, lo, hi, SAMPLE_RATE);
        same(expected, &printed[..expected.len()], SAMPLE_RATE);
        assert!(printed[expected.len()..].iter().all(|&v| v == 0.));
    }
}

fn assert_budgeted_neighbor(seam: i64, right_end: i64, same_source: bool) {
    use purloom_audio_io::{AssetStore, StretchFailure, DEFAULT_BUDGET_BYTES};
    use purloom_engine::{
        compile_with_project_fades, prepare_assets, render_blocks, DiagnosticKind, EngineConfig,
        ModuleRegistry, Subject,
    };

    let temp = TempDir::new("omitted-cumulative-warp-pcm");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    let right_len = if same_source { 144 } else { 160 };
    super::adjacent_sources(
        &mut s,
        track,
        &[
            (0, 144, seam, false),
            (seam, seam + right_len, right_end, false),
        ],
    );
    let rows = s.active_comp_segments(track);
    let (left, right) = (rows[0].clip_id, rows[1].clip_id);
    for (clip, start, end, frames) in [
        (left, 0, seam, 3600),
        (right, seam, right_end, right_len as u64 * 25),
    ] {
        let spec = ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: [(0, start), (frames, end)]
                .map(|(source_frame, tick)| WarpPin {
                    source_frame,
                    song_tick: Tick(tick),
                    locked: true,
                })
                .to_vec(),
        };
        assert!(
            s.commit(Command::SetClipWarpSpec {
                clip,
                warp: Some(spec)
            })
            .changed
        );
    }
    assert_eq!(
        purloom_engine::playback_clip_end(s.project(), right, None),
        Some(Tick(right_end))
    );

    let mut store = AssetStore::new(temp.0.clone(), DEFAULT_BUDGET_BYTES);
    prepare_assets(s.project(), &mut store, SAMPLE_RATE).unwrap();
    let full =
        compile_with_project_fades(s.project(), &store, &ModuleRegistry::builtin(), SAMPLE_RATE)
            .unwrap();
    let limit = 48_u64 << 20;
    let left_bytes = seam as u64 * 25 * 8;
    let right_bytes = (right_end - seam) as u64 * 25 * 8;
    assert!(left_bytes < limit && right_bytes < limit && left_bytes + right_bytes > limit);
    assert_eq!(
        full.diagnostics.iter().any(|d| {
            d.subject == Subject::Clip(right)
                && d.kind
                    == DiagnosticKind::Stretch(StretchFailure::PcmBudget {
                        needed: left_bytes + right_bytes,
                        limit,
                    })
        }),
        !same_source
    );
    assert!(!full
        .diagnostics
        .iter()
        .any(|d| d.subject == Subject::Clip(left)));

    let lo = seam - 40;
    let mut reference = Vec::new();
    render_blocks(
        EngineConfig::new(SAMPLE_RATE),
        full.plan,
        lo * 25,
        ((seam - lo) * 25) as u64,
        257,
        |block| {
            reference.extend_from_slice(block);
            Ok::<(), std::convert::Infallible>(())
        },
    )
    .unwrap();
    let edge = reference[reference.len() - 2].abs();
    if same_source {
        assert!(edge < 0.002, "shared neighbor still needs its seam: {edge}");
    } else {
        assert!(edge > 0.1, "refused neighbor cannot create a seam: {edge}");
    }
    let printed = print(&mut s, track, lo, seam, SAMPLE_RATE);
    same(&reference, &printed[..reference.len()], SAMPLE_RATE);
    assert!(printed[reference.len()..].iter().all(|&v| v == 0.));
}

#[test]
fn printing_before_a_warp_rejected_by_the_shared_pcm_budget_keeps_the_unfaded_tail() {
    assert_budgeted_neighbor(2_000, 252_000, false);
    assert_budgeted_neighbor(200_000, 252_000, false);
}

#[test]
fn two_equal_length_warps_only_reuse_the_same_render() {
    assert_budgeted_neighbor(126_000, 252_000, true);
    assert_budgeted_neighbor(126_000, 252_000, false);
}

#[test]
fn whole_track_bounce_omits_the_unused_late_warp_without_cutting_an_active_pick() {
    auto_span_bounce(true, false);
}

#[test]
fn no_selection_bounce_includes_ordinary_warp_beyond_the_last_pick() {
    auto_span_bounce(false, true);
}

#[test]
fn whole_track_bounce_keeps_the_ordinary_neighbor_too() {
    auto_span_bounce(true, true);
}

fn auto_span_bounce(track_header: bool, neighbor: bool) {
    use purloom_app::V2HeadlessApp;
    use purloom_features::{V2Action, ViewMode};
    let tmp = TempDir::new("warp-auto-span");
    let (mut s, track, id) = warped(&tmp.0, 576, true);
    let other = s.take_lanes(track)[1].source_clip.unwrap();
    assert!(s.take_lanes(track)[1].active_ranges.is_empty());
    let to_length = |end| {
        Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: [(0, 0), (7200, end)]
                .map(|(source_frame, tick)| WarpPin {
                    source_frame,
                    song_tick: Tick(tick),
                    locked: true,
                })
                .to_vec(),
        })
    };
    assert!(
        s.commit(Command::SetClipWarpSpec {
            clip: other,
            warp: to_length(3840)
        })
        .changed
    );
    let end = if neighbor {
        let asset = s.project().clips()[&id].asset;
        let late = s
            .create_audio_clip(track, asset, Tick(960), 0, 7200)
            .unwrap();
        assert!(
            s.commit(Command::SetClipWarpSpec {
                clip: late,
                warp: to_length(960)
            })
            .changed
        );
        1920
    } else {
        576
    };
    let expected = hear(s.project(), &tmp.0, SAMPLE_RATE, 0, 25 * end);
    assert!(expected.iter().take(14400 * 2).any(|x| x.abs() > 0.1));
    if neighbor {
        assert!(expected[25 * 2 * 960..].iter().any(|x| x.abs() > 0.1));
    }
    let scratch = (!track_header).then(|| {
        let asset = s.project().clips()[&id].asset;
        s.create_audio_clip(track, asset, Tick(4800), 0, 7200)
            .unwrap()
    });
    purloom_core::save_atomic(s.project(), tmp.0.join("project.purloom")).unwrap();
    let mut app = V2HeadlessApp::open_folder(&tmp.0, Services::headless()).unwrap();
    app.workbench_mut().set_view_mode(ViewMode::Arrange);
    app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
    if let Some(x) = scratch {
        app.dispatch_actions(&[V2Action::SelectClip(x.0), V2Action::DeleteSelectedClip]);
        assert!(app.studio().project().audio_clip(x).is_none());
        assert!(app.vm().effective_selected_clip_ids().is_empty());
    }
    let before = purloom_core::save_to_string(app.studio().project());
    let history = app.studio().history().undo_len();
    if track_header {
        use purloom_features::arranger::ID_TRACK_BASE;
        use purloom_gfx::Point;
        use purloom_ui_core::{InputEvent, Modifiers, PointerButton, ZLayer};
        let click = |app: &mut V2HeadlessApp, pos: Point, button: PointerButton, time: f64| {
            app.tick(
                1440,
                960,
                1.,
                1. / 60.,
                &[
                    InputEvent::PointerMove { pos, time },
                    InputEvent::PointerDown {
                        pos,
                        button,
                        mods: Modifiers::default(),
                        time: time + 0.01,
                    },
                    InputEvent::PointerUp {
                        pos,
                        button,
                        time: time + 0.03,
                    },
                ],
                time + 0.04,
            );
            app.tick(1440, 960, 1., 1. / 60., &[], time + 0.08);
        };
        app.tick(1440, 960, 1., 1. / 60., &[], 0.);
        let center = app
            .workbench()
            .hit_stack()
            .get(ID_TRACK_BASE.child(track.0))
            .expect("actual track header")
            .rect
            .center();
        click(&mut app, center, PointerButton::Secondary, 0.1);
        let stack = app.workbench().hit_stack();
        let mut items: Vec<_> = stack
            .regions()
            .iter()
            .filter(|r| r.layer == ZLayer::Popover)
            .map(|r| r.rect)
            .collect();
        let area = |r: &purloom_gfx::Rect| r.width * r.height;
        let menu = *items
            .iter()
            .max_by(|a, b| area(a).total_cmp(&area(b)))
            .expect("header menu");
        items.retain(|r| *r != menu && menu.contains(r.center()));
        items.sort_by(|a, b| a.y.total_cmp(&b.y));
        assert_eq!(items.len(), 5);
        click(&mut app, items[2].center(), PointerButton::Primary, 0.3);
    } else {
        app.dispatch_actions(&[V2Action::BounceSelectionOrTrack]);
    }
    let project = app.studio().project();
    let printed = project
        .clips()
        .values()
        .find(|c| c.track != track)
        .expect("missing whole-track render");
    let asset = &project.assets()[&printed.asset];
    let (_, actual) = read_wav_f32(&tmp.0.join(&asset.rel_path));
    assert_eq!(printed.start, Tick(0));
    assert_eq!(
        actual.len() / 2,
        expected.len() / 2 + 96_000,
        "automatic bounce chose the wrong audible range"
    );
    same(&expected, &actual[..expected.len()], SAMPLE_RATE);
    assert!(actual[expected.len()..].iter().all(|&v| v == 0.));
    assert_eq!(s.project().take_lanes(), project.take_lanes());
    assert_eq!(
        s.project().clip_warp_spec(other),
        project.clip_warp_spec(other)
    );
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(app.studio().history().undo_len(), history);
    let mut expected: serde_json::Value = serde_json::from_str(&before).unwrap();
    let after: serde_json::Value =
        serde_json::from_str(&purloom_core::save_to_string(app.studio().project())).unwrap();
    expected["next_id"] = (expected["next_id"].as_u64().unwrap() + 3).into();
    assert_eq!(after, expected);
}
