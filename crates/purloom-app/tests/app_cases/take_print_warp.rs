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
