use super::{
    cycle, fs, hear, same, save_atomic, takes, ClipMixProps, Command, Services, Studio, TempDir,
    Tick, TrackId, SAMPLE_RATE,
};
use purloom_core::{ClipWarpSpec, EdgeFadeMode, EdgeFades, WarpStretchMode};
use purloom_engine::EXPORT_RATES;

fn accepted(lane: usize, props: ClipMixProps, lo: i64, hi: i64, offset: i64) {
    let temp = TempDir::new("take-flat");
    let (mut s, track, _, _) = takes(&temp.0, lane, props, false);
    assert!(
        s.swipe_comp_range(track, lane, Tick(lo), Tick(hi))
            .unwrap()
            .changed
    );
    let before = s.project().snapshot();
    let old_undo = s.history().undo_len();
    let report = s.flatten_comp_to_clips(track, 0).unwrap();
    let target = report
        .clips
        .iter()
        .find(|c| c.source_lane_index == lane)
        .unwrap();
    assert_eq!(target.source_offset, offset + lane as i64 * 7200);
    assert_eq!(target.source_frames, (hi - lo) * 25);
    assert!(s.take_lanes(track).is_empty());
    assert_eq!(s.history().undo_len(), old_undo + 1);
    assert!(s.undo().changed);
    assert_eq!(s.project().take_lanes(), before.take_lanes());
    assert_eq!(s.project().clips(), before.clips());
    assert!(s.redo().changed);
    save_atomic(s.project(), temp.0.join("project.purloom")).unwrap();
    drop(s);
    let reopened = Studio::open_folder(&temp.0, Services::headless()).unwrap();
    assert!(reopened.take_lanes(track).is_empty());
    for rate in EXPORT_RATES {
        let frames = before
            .tempo_map()
            .at_rate(rate)
            .unwrap()
            .frame_at(Tick(288)) as u64
            + 17;
        let original = hear(&before, &temp.0, rate, 0, frames);
        let rendered = hear(reopened.project(), &temp.0, rate, 0, frames);
        same(&original, &rendered, rate);
    }
}

#[test]
fn reverse_slices_flatten_from_the_far_edge_on_either_pass() {
    for lane in 0..2 {
        accepted(
            lane,
            ClipMixProps {
                reverse: true,
                ..Default::default()
            },
            64,
            96,
            4800,
        );
    }
}

#[test]
fn loop_slices_keep_the_contiguous_part_of_the_actual_period() {
    for lane in 0..2 {
        accepted(lane, cycle(false, 0.0), 128, 192, 800);
        accepted(lane, cycle(true, 0.0), 128, 160, 800);
        accepted(lane, cycle(true, 0.0), 96, 288, 0);
    }
}

#[test]
fn unchanged_clock_and_complete_pitched_periods_survive_flatten_and_reload() {
    for lane in 0..2 {
        accepted(
            lane,
            ClipMixProps {
                pitch_semitones: 12.0,
                ..Default::default()
            },
            0,
            288,
            0,
        );
        accepted(lane, cycle(true, -3.0), 0, 192, 0);
    }
}

fn unchanged(s: &mut Studio, track: TrackId, fade: i64, hint: &str) {
    let dir = s.folder().unwrap().to_owned();
    s.set_audition_take_lane(track, Some(0));
    let before = s.project().snapshot();
    let undo = s.history().undo_len();
    let redo = s.history().redo_len();
    let revision = s.revision();
    let pcm = hear(&before, &dir, SAMPLE_RATE, 0, 7200);
    let files = || {
        let mut paths = fs::read_dir(dir.join("media"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>();
        paths.sort();
        paths
    };
    let before_files = files();
    let error = s.flatten_comp_to_clips(track, fade).unwrap_err();
    assert!(error.to_string().contains(hint), "{error}");
    let applied = s.commit_comp_to_new_clip(track, fade, 0.0);
    assert!(!applied.changed);
    assert!(applied.message.is_some_and(|m| m.contains(hint)));
    assert_eq!(s.project(), &before);
    assert_eq!(s.revision(), revision);
    assert_eq!(
        (s.history().undo_len(), s.history().redo_len()),
        (undo, redo)
    );
    assert_eq!(s.audition_take_lane(track), Some(0));
    assert_eq!(files(), before_files);
    same(
        &pcm,
        &hear(s.project(), &dir, SAMPLE_RATE, 0, 7200),
        SAMPLE_RATE,
    );
}

#[test]
fn a_pitched_middle_slice_is_never_retimed_or_printed_on_refusal() {
    for props in [
        cycle(true, -3.0),
        ClipMixProps {
            pitch_semitones: 12.0,
            ..Default::default()
        },
    ] {
        let temp = TempDir::new("take-pitch");
        let (mut s, track, _, _) = takes(&temp.0, 0, props, false);
        s.swipe_comp_range(track, 0, Tick(48), Tick(96)).unwrap();
        unchanged(&mut s, track, 0, "拼接为新片段");
    }
}

#[test]
fn an_unrepresentable_loop_wrap_preserves_every_lane_and_redo() {
    let temp = TempDir::new("take-wrap");
    let (mut s, track, _, _) = takes(&temp.0, 0, cycle(false, 0.0), false);
    s.swipe_comp_range(track, 0, Tick(160), Tick(224)).unwrap();
    s.swipe_comp_range(track, 0, Tick(0), Tick(288)).unwrap();
    assert!(s.undo().changed);
    assert_ne!(s.history().redo_len(), 0);
    unchanged(&mut s, track, 0, "拼接为新片段");
}

#[test]
fn unprovable_rate_rounding_or_on_demand_edges_keep_the_comp_intact() {
    for demand in [false, true] {
        let temp = TempDir::new("take-rate");
        let (mut s, track, _, _) = takes(&temp.0, 0, cycle(true, 0.0), false);
        let lo = if demand { 128 } else { 1 };
        let hi = if demand { 160 } else { 33 };
        s.swipe_comp_range(track, 0, Tick(lo), Tick(hi)).unwrap();
        if demand {
            s.commit(Command::SetEdgeFades(EdgeFades {
                mode: EdgeFadeMode::OnDemand,
                ..EdgeFades::LEGACY
            }));
        }
        unchanged(&mut s, track, 0, "拼接为新片段");
    }
}

#[test]
fn active_warp_is_not_silently_stripped_when_flattening() {
    let temp = TempDir::new("take-warp");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
    let id = s.take_lanes(track)[1].source_clip.unwrap();
    assert!(
        s.set_clip_warp_spec(
            id,
            Some(ClipWarpSpec {
                mode: WarpStretchMode::RePitch,
                pins: vec![]
            })
        )
        .changed
    );
    unchanged(&mut s, track, 0, "Warp");
}

#[test]
fn a_changed_crossfade_handle_cannot_restart_a_loop() {
    let temp = TempDir::new("take-handle");
    let (mut s, track, _, _) = takes(&temp.0, 0, cycle(false, 0.0), true);
    s.swipe_comp_range(track, 0, Tick(96), Tick(192)).unwrap();
    unchanged(&mut s, track, 19, "拼接为新片段");
}
fn extra_asset(s: &mut Studio, rate: u32, frames: usize, level: f32) -> super::AssetId {
    let dir = s.folder().unwrap();
    let path = dir.join(format!("source-{rate}.wav"));
    fs::write(
        &path,
        super::encode_wav(
            &vec![level; 2 * frames],
            2,
            rate,
            super::OutputFormat::Float32,
            super::Dither::None,
        )
        .unwrap(),
    )
    .unwrap();
    let imported = super::import_wav_into(dir, &path, s.project()).unwrap();
    super::AssetId(s.commit(imported.add_asset()).changes.created[0])
}

#[test]
fn adjacent_plain_material_must_not_roll_one_frame_into_the_next_take() {
    adjacent_takes(true);
}

fn adjacent_takes(reverse: bool) {
    let temp = TempDir::new("take-adjacent");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
    let a = extra_asset(&mut s, 44_100, 6615, 0.25);
    let b = extra_asset(&mut s, 48_000, 2400, -0.5);
    let left = s.create_audio_clip(track, a, Tick(1), 0, 6615).unwrap();
    let right = s.create_audio_clip(track, b, Tick(217), 0, 2400).unwrap();
    if reverse {
        assert!(
            s.set_clip_mix_props(
                right,
                Some(ClipMixProps {
                    reverse,
                    ..Default::default()
                })
            )
            .changed
        );
    }
    for (index, start, end, clip) in [(0, 1, 217, left), (1, 217, 313, right)] {
        let take_lane = s.take_lanes(track)[index].id;
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane,
                active_ranges: vec![(Tick(start), Tick(end), clip)]
            })
            .changed
        );
    }
    let pcm = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7900);
    assert!(pcm[2 * 5424] > 0.24);
    assert_eq!(pcm[2 * 5425], -0.5);
    unchanged(&mut s, track, 0, "拼接为新片段");
}

#[test]
fn transformed_layers_cannot_be_silently_resolved_by_flatten_order() {
    let temp = TempDir::new("take-overlap");
    let (mut s, track, _, _) = takes(&temp.0, 0, cycle(true, 0.0), false);
    let lane = s.take_lanes(track)[0].clone();
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: lane.id,
            active_ranges: vec![(Tick(0), Tick(192), lane.source_clip.unwrap())]
        })
        .changed
    );
    unchanged(&mut s, track, 0, "拼接为新片段");
    let before = s.project().snapshot();
    let depth = s.history().undo_len();
    assert!(s.flatten_comp_with_curve(track, 48, 0.0).is_err());
    assert_eq!(s.project(), &before);
    assert_eq!(s.history().undo_len(), depth);
}

#[test]
fn a_curved_full_take_keeps_the_same_edge_envelopes_while_flattening() {
    preserve_curves(true);
}

fn preserve_curves(reverse: bool) {
    let temp = TempDir::new("take-curves");
    let (mut s, track, _, _) = takes(
        &temp.0,
        0,
        ClipMixProps {
            reverse,
            fade_in_curve: 0.65,
            fade_out_curve: -0.75,
            gain_db: -3.0,
            ..Default::default()
        },
        false,
    );
    s.swipe_comp_range(track, 0, Tick(0), Tick(288)).unwrap();
    s.commit(Command::SetEdgeFades(EdgeFades::LEGACY));
    let before = s.project().snapshot();
    s.flatten_comp_to_clips(track, 0).unwrap();
    for rate in EXPORT_RATES {
        let frames = (rate as u64 * 3 / 20) + 17;
        same(
            &hear(&before, &temp.0, rate, 0, frames),
            &hear(s.project(), &temp.0, rate, 0, frames),
            rate,
        );
    }
}

#[test]
fn separate_ticks_can_still_join_at_the_project_sample_rate() {
    quantized_gap(true);
}

fn quantized_gap(reverse: bool) {
    use purloom_core::{LaneId, Project, Tempo, TempoMap};
    let temp = TempDir::new("take-quantized");
    let mut s = Studio::from_project(
        Project::with_preferred_sample_rate(8000).unwrap(),
        Default::default(),
        temp.0.clone(),
        Services::headless(),
    );
    assert!(
        s.commit(Command::SetTempoMap {
            tempo_map: TempoMap::constant(Tempo::from_bpm(999).unwrap())
        })
        .changed
    );
    let track = TrackId(
        s.commit(Command::AddTrack {
            name: "Quantized".into(),
        })
        .changes
        .created[0],
    );
    s.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let mut settings = s.comp_settings();
    settings.auto_xfade = true;
    settings.crossfade_ms = 4.0;
    s.set_comp_settings(settings);
    for (lo, hi, rate, frames, level) in [(0, 320, 8_000, 160, 0.25), (321, 400, 48_000, 237, -0.5)]
    {
        let asset = extra_asset(&mut s, rate, frames, level);
        let clip = s
            .create_audio_clip(track, asset, Tick(lo), 0, frames as i64)
            .unwrap();
        if reverse {
            assert!(
                s.set_clip_mix_props(
                    clip,
                    Some(ClipMixProps {
                        reverse,
                        ..Default::default()
                    })
                )
                .changed
            );
        }
        let id = LaneId(
            s.commit(Command::AddTakeLane {
                track,
                name: format!("Pass {rate}"),
            })
            .changes
            .created[0],
        );
        assert!(
            s.commit(Command::SetTakeLaneSourceClip {
                id,
                source_clip: Some(clip)
            })
            .changed
        );
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane: id,
                active_ranges: vec![(Tick(lo), Tick(hi), clip)]
            })
            .changed
        );
    }
    let pcm = hear(s.project(), &temp.0, 8000, 0, 256);
    assert_eq!((pcm[2 * 159], pcm[2 * 160]), (0., 0.));
    unchanged(&mut s, track, 0, "拼接为新片段");
}

#[test]
fn a_plain_take_cannot_merge_into_adjacent_arrangement_audio() {
    arrangement_boundary(true);
}

fn arrangement_boundary(reverse: bool) {
    let temp = TempDir::new("take-merge");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
    let asset = extra_asset(&mut s, 48_000, 7200, 0.25);
    let a = s.create_audio_clip(track, asset, Tick(0), 0, 2400).unwrap();
    s.create_audio_clip(track, asset, Tick(96), 2400, 2400)
        .unwrap();
    let b = s
        .create_audio_clip(track, asset, Tick(192), 4800, 2400)
        .unwrap();
    if reverse {
        assert!(
            s.set_clip_mix_props(
                b,
                Some(ClipMixProps {
                    reverse,
                    ..Default::default()
                })
            )
            .changed
        );
    }
    for (index, start, end, clip) in [(0, 0, 96, a), (1, 192, 288, b)] {
        let take_lane = s.take_lanes(track)[index].id;
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane,
                active_ranges: vec![(Tick(start), Tick(end), clip)]
            })
            .changed
        );
    }
    s.commit(Command::SetEdgeFades(EdgeFades::LEGACY));
    let pcm = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7200);
    assert_eq!((pcm[2 * 2399], pcm[2 * 2400]), (0., 0.));
    unchanged(&mut s, track, 0, "拼接为新片段");
}

#[test]
fn an_overlapping_take_cannot_hide_stretch_from_preflight() {
    let temp = TempDir::new("take-stretch");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
    let lanes = s.take_lanes(track);
    assert!(
        s.commit(Command::SetClipStretch {
            id: lanes[0].source_clip.unwrap(),
            length: Some(Tick(192))
        })
        .changed
    );
    for lane in lanes {
        s.commit(Command::SetCompRegion {
            take_lane: lane.id,
            active_ranges: vec![(Tick(0), Tick(96), lane.source_clip.unwrap())],
        });
    }
    unchanged(&mut s, track, 0, "stretched take");
}

#[test]
fn ordinary_rate_conversion_cannot_bleed_into_the_next_take() {
    adjacent_takes(false);
}

#[test]
fn ordinary_edge_curves_survive_removing_the_take_lanes() {
    preserve_curves(false);
}

#[test]
fn ordinary_crossfades_must_not_disappear_at_an_invisible_frame_join() {
    quantized_gap(false);
}

#[test]
fn ordinary_takes_cannot_erase_an_unselected_arrangement_seam() {
    arrangement_boundary(false);
}

#[test]
fn stacked_ordinary_passes_are_not_a_last_writer_wins_selection() {
    let temp = TempDir::new("plain-overlap");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
    let lane = s.take_lanes(track)[0].clone();
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: lane.id,
            active_ranges: vec![(Tick(0), Tick(192), lane.source_clip.unwrap())]
        })
        .changed
    );
    unchanged(&mut s, track, 0, "拼接为新片段");
    unchanged(&mut s, track, 48, "拼接为新片段");
    let before = s.project().snapshot();
    let depth = s.history().undo_len();
    let authored = s.flatten_comp_with_curve(track, 48, 0.0).unwrap();
    assert_eq!(authored.clips.len(), 1);
    assert_eq!(authored.clips[0].source_lane_index, 1);
    assert_eq!(s.history().undo_len(), depth + 1);
    assert!(s.undo().changed);
    assert_eq!(s.project().clips(), before.clips());
    assert_eq!(s.project().take_lanes(), before.take_lanes());
}

#[test]
fn explicit_seams_change_only_the_two_edges_they_connect() {
    let temp = TempDir::new("plain-explicit");
    let mix = ClipMixProps {
        fade_in_curve: 0.65,
        fade_out_curve: -0.75,
        ..Default::default()
    };
    let (mut s, track, _, _) = takes(&temp.0, 1, mix, false);
    s.swipe_comp_range(track, 0, Tick(96), Tick(192)).unwrap();
    s.swipe_comp_range(track, 1, Tick(0), Tick(96)).unwrap();
    s.swipe_comp_range(track, 1, Tick(192), Tick(288)).unwrap();
    let original = s.project().snapshot();
    let placed = s.flatten_comp_with_curve(track, 32, 0.4).unwrap();
    let [a, b, c] = placed.clips.as_slice() else {
        panic!("expected three slices")
    };
    let mix = |id| s.clip_mix_props(id);
    assert_eq!(
        (mix(a.clip_id).fade_in_curve, mix(a.clip_id).fade_out_curve),
        (0.65, 0.4)
    );
    assert_eq!(
        (mix(b.clip_id).fade_in_curve, mix(b.clip_id).fade_out_curve),
        (0.4, 0.4)
    );
    assert_eq!(
        (mix(c.clip_id).fade_in_curve, mix(c.clip_id).fade_out_curve),
        (0.4, -0.75)
    );
    assert_eq!(
        (
            a.fade_out_ticks,
            b.fade_in_ticks,
            b.fade_out_ticks,
            c.fade_in_ticks
        ),
        (Tick(32), Tick(32), Tick(32), Tick(32))
    );
    assert!(s.undo().changed);
    same(
        &hear(&original, &temp.0, SAMPLE_RATE, 0, 7200),
        &hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7200),
        SAMPLE_RATE,
    );
}

fn dormant(origin: u64) -> ClipWarpSpec {
    ClipWarpSpec {
        mode: WarpStretchMode::Off,
        pins: [(0, 0, false), (2_400, 135, true), (7_200, 288, false)]
            .map(|(frame, tick, locked)| purloom_core::WarpPin {
                source_frame: origin + frame,
                song_tick: Tick(tick),
                locked,
            })
            .into(),
    }
}

#[test]
fn flatten_color_follows_the_active_clip_not_the_owner_lane() {
    let temp = TempDir::new("take-colors");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
    let lanes = s.take_lanes(track);
    let a = lanes[0].source_clip.unwrap();
    let b = lanes[1].source_clip.unwrap();
    let red = Some([176, 57, 72, 255]);
    let blue = Some([31, 84, 202, 137]);
    assert!(s.set_clip_color(a, red).changed);
    assert!(s.set_clip_color(b, blue).changed);
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: lanes[1].id,
            active_ranges: vec![
                (Tick(0), Tick(96), b),
                (Tick(96), Tick(192), a),
                (Tick(192), Tick(288), b),
            ]
        })
        .changed
    );
    let before = s.project().snapshot();
    let depth = s.history().undo_len();
    let report = s.flatten_comp_to_clips(track, 0).unwrap();
    assert_eq!(report.clips.len(), 3);
    let check = |s: &Studio| {
        assert!(report.clips.iter().all(|c| c.source_lane_index == 1));
        for (clip, expected) in report.clips.iter().zip([blue, red, blue]) {
            assert_eq!(s.clip_color(clip.clip_id), expected);
        }
        assert_eq!((s.clip_color(a), s.clip_color(b)), (None, None));
    };
    check(&s);
    assert_eq!(s.history().undo_len(), depth + 1);
    assert!(s.undo().changed);
    assert_eq!((s.clip_color(a), s.clip_color(b)), (red, blue));
    assert_eq!(s.project().take_lanes(), before.take_lanes());
    assert!(s.redo().changed);
    check(&s);
    save_atomic(s.project(), temp.0.join("project.purloom")).unwrap();
    drop(s);
    let reopened = Studio::open_folder(&temp.0, Services::headless()).unwrap();
    check(&reopened);
    for rate in EXPORT_RATES {
        let frames = u64::from(rate) * 3 / 20;
        same(
            &hear(&before, &temp.0, rate, 0, frames),
            &hear(reopened.project(), &temp.0, rate, 0, frames),
            rate,
        );
    }
}

#[test]
fn flatten_preserves_dormant_relative_and_absolute_anchors() {
    for origin in [0, 7_200] {
        let temp = TempDir::new("take-pins");
        let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
        let id = s.take_lanes(track)[1].source_clip.unwrap();
        let lane = s.take_lanes(track)[0].id;
        let other = s.take_lanes(track)[1].id;
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane: other,
                active_ranges: vec![]
            })
            .changed
        );
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane: lane,
                active_ranges: vec![(Tick(0), Tick(288), id)]
            })
            .changed
        );
        let warp = dormant(origin);
        let color = Some([130, 84, 43, 215]);
        assert!(s.set_clip_warp_spec(id, Some(warp.clone())).changed);
        assert!(s.set_clip_color(id, color).changed);
        let mut before = s.project().snapshot();
        let report = s.flatten_comp_to_clips(track, 0).unwrap();
        assert_eq!(report.clips.len(), 1);
        assert_eq!(report.clips[0].source_lane_index, 0);
        let target = report.clips[0].clip_id;
        assert_eq!(s.clip_warp_spec(target), warp);
        assert_eq!(s.clip_color(target), color);
        assert_eq!(s.project().clip_warp_spec(id), None);
        assert!(s.undo().changed);
        assert_eq!(s.clip_warp_spec(id), warp);
        assert_eq!(s.project().clip_warp_spec(target), None);
        assert!(s.redo().changed);
        save_atomic(s.project(), temp.0.join("project.purloom")).unwrap();
        drop(s);
        let mut reopened = Studio::open_folder(&temp.0, Services::headless()).unwrap();
        assert_eq!(reopened.clip_warp_spec(target), warp);
        assert_eq!(reopened.clip_color(target), color);
        let enabled = ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            ..warp
        };
        before
            .set_clip_warp_spec(id, Some(enabled.clone()))
            .unwrap();
        assert!(reopened.set_clip_warp_spec(target, Some(enabled)).changed);
        assert_eq!(before.complete_warp_clip_end(id, None), Some(Tick(288)));
        assert_eq!(
            reopened.project().complete_warp_clip_end(target, None),
            Some(Tick(288))
        );
    }
}

#[test]
fn flatten_does_not_discard_dormant_anchors_inside_a_swipe() {
    let temp = TempDir::new("take-pins-cut");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
    let id = s.take_lanes(track)[0].source_clip.unwrap();
    assert!(s.set_clip_warp_spec(id, Some(dormant(0))).changed);
    assert!(
        s.swipe_comp_range(track, 0, Tick(96), Tick(192))
            .unwrap()
            .changed
    );
    unchanged(&mut s, track, 0, "Warp");
}

#[test]
fn explicit_overlap_cannot_hide_an_active_anchored_recording() {
    let temp = TempDir::new("take-pins-cover");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), false);
    let lane = s.take_lanes(track)[0].clone();
    let a = lane.source_clip.unwrap();
    assert!(s.set_clip_warp_spec(a, Some(dormant(0))).changed);
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: lane.id,
            active_ranges: vec![(Tick(0), Tick(288), a)]
        })
        .changed
    );
    let before = s.project().snapshot();
    let revision = s.revision();
    let depth = s.history().undo_len();
    let reason = s.flatten_comp_with_curve(track, 0, 0.0).unwrap_err();
    assert!(reason.to_string().contains("Warp"), "{reason}");
    assert_eq!(s.project(), &before);
    assert_eq!(s.project().next_id(), before.next_id());
    assert_eq!((s.revision(), s.history().undo_len()), (revision, depth));
}
