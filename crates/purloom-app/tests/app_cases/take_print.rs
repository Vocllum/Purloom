use std::collections::BTreeMap;

use crate::e2e_r2_support::read_wav_f32;
use crate::r4_freeze_bounce::hosted_print;
use purloom_app::studio::{BounceTarget, FreezeOptions};
use purloom_core::{ModuleKind, ParamKey};
use purloom_engine::WorkerPluginSpec;

use super::{
    cycle, encode_wav, fs, hear, import_wav_into, same, takes, AssetId, ClipMixProps, Command,
    Dither, EdgeFades, OutputFormat, Project, Services, Studio, TempDir, Tick, TrackId,
    SAMPLE_RATE,
};

fn print(s: &mut Studio, track: TrackId, lo: i64, hi: i64, rate: u32) -> Vec<f32> {
    let before = s.project().snapshot();
    let report = s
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
    assert_ne!(report.target_track_id, track);
    assert_eq!(report.replaced_clips, 0);
    assert_eq!(before.take_lanes(), s.project().take_lanes());
    for (id, clip) in before.clips() {
        assert_eq!(Some(clip), s.project().clips().get(id));
        assert_eq!(before.clip_mix_props(*id), s.project().clip_mix_props(*id));
    }
    let (spec, wav) = read_wav_f32(&s.folder().unwrap().join(report.rel_path));
    assert_eq!((spec.sample_rate, spec.channels), (rate, 2));
    assert!(s.undo().changed);
    assert_eq!(before.clips(), s.project().clips());
    assert_eq!(before.take_lanes(), s.project().take_lanes());
    wav
}

fn check_dry(props: ClipMixProps, lo: i64, hi: i64) {
    for isolated in [true, false] {
        let temp = TempDir::new("bounded-take");
        let (mut s, track, _, solo) = takes(&temp.0, 0, props, false);
        assert!(
            s.swipe_comp_range(track, 0, Tick(lo), Tick(hi))
                .unwrap()
                .changed
        );
        if isolated {
            let other = s.take_lanes(track)[1].id;
            assert!(
                s.commit(Command::SetCompRegion {
                    take_lane: other,
                    active_ranges: vec![]
                })
                .changed
            );
            assert_eq!(s.active_comp_segments(track).len(), 1);
        }
        for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
            let view = solo.tempo_map().at_rate(rate).unwrap();
            let (a, b) = (
                view.frame_at(Tick(lo)) as usize,
                view.frame_at(Tick(hi)) as usize,
            );
            let whole = hear(&solo, &temp.0, rate, 0, b as u64);
            let wav = print(&mut s, track, lo, hi, rate);
            let (printed, tail) = wav.split_at(2 * (b - a));
            same(&whole[2 * a..2 * b], printed, rate);
            assert_eq!(tail.len(), rate as usize / 10);
            assert!(tail.iter().all(|&v| v == 0.0));
        }
    }
}

#[test]
fn reverse_cycle_print_keeps_the_original_source() {
    check_dry(cycle(true, 0.0), 144, 192);
}

#[test]
fn pitched_print_never_uses_the_shortened_asset_as_its_whole_source() {
    check_dry(
        ClipMixProps {
            pitch_semitones: 12.0,
            ..Default::default()
        },
        48,
        96,
    );
}

#[test]
fn pitched_cycle_print_matches_the_full_take_across_wraps() {
    check_dry(cycle(true, -3.0), 55, 216);
}

#[test]
fn printing_either_half_of_a_take_transition_preserves_both_handles() {
    let temp = TempDir::new("print-take-seam");
    let (mut s, track, _, _) = takes(&temp.0, 0, cycle(true, 12.0), true);
    s.swipe_comp_range(track, 0, Tick(144), Tick(192)).unwrap();
    let reference = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7200);
    for (lo, hi) in [
        (60, 139),
        (60, 144),
        (60, 149),
        (139, 187),
        (144, 192),
        (149, 197),
    ] {
        let wav = print(&mut s, track, lo, hi, SAMPLE_RATE);
        let (a, b) = (lo as usize * 50, hi as usize * 50);
        same(&reference[a..b], &wav[..b - a], SAMPLE_RATE);
        assert!(wav[b - a..].iter().all(|&v| v == 0.0));
    }
}

fn add_delay(s: &mut Studio, track: TrackId) {
    let params = [
        ("sync", 0.0),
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
}

fn wet_reference(dry: &[f32]) -> Vec<f32> {
    let temp = TempDir::new("take-wet-oracle");
    let dir = &temp.0;
    let mut s = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.clone(),
        Services::headless(),
    );
    let track = TrackId(
        s.commit(Command::AddTrack { name: "Dry".into() })
            .changes
            .created[0],
    );
    s.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let path = dir.join("dry.wav");
    fs::write(
        &path,
        encode_wav(dry, 2, SAMPLE_RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let import = import_wav_into(dir, &path, s.project()).unwrap();
    let asset = AssetId(s.commit(import.add_asset()).changes.created[0]);
    let frames = dry.len() as i64 / 2;
    assert!(
        s.commit(Command::AddClip {
            track,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: frames
        })
        .changed
    );
    add_delay(&mut s, track);
    hear(s.project(), dir, SAMPLE_RATE, 0, frames as u64 + 2400)
}

fn wet_print(pdc: bool) {
    let temp = TempDir::new("take-wet");
    let (mut s, track, _, _) = takes(&temp.0, 0, cycle(true, -3.0), true);
    s.swipe_comp_range(track, 0, Tick(144), Tick(192)).unwrap();
    let (lo, hi) = (139, 187);
    let (a, b) = (lo as usize * 50, hi as usize * 50);
    let dry = hear(s.project(), &temp.0, SAMPLE_RATE, 0, b as u64 / 2);
    let reference = wet_reference(&dry);
    assert!(reference[b + 128..].iter().any(|v| v.abs() > 0.005));
    add_delay(&mut s, track);
    if pdc {
        hosted_print(&mut s, track, WorkerPluginSpec::DelayLatency(4355));
    }
    let actual = print(&mut s, track, lo, hi, SAMPLE_RATE);
    same(&reference[a..], &actual, SAMPLE_RATE);
}

#[test]
fn the_take_gate_precedes_native_effects_and_keeps_wet_audio_after_the_cut() {
    wet_print(false);
}

#[test]
fn the_take_gate_precedes_compensated_latency_and_keeps_both_sides_of_the_seam() {
    wet_print(true);
}

fn check_touching_takes(lo: i64, hi: i64) {
    let temp = TempDir::new("take-butt");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    let asset = *s.project().assets().keys().next().unwrap();
    for (lane, start, offset) in [(0, 0, 0), (1, 144, 10_800)] {
        let take_lane = s.take_lanes(track)[lane].id;
        let clip = s
            .create_audio_clip(track, asset, Tick(start), offset, 3600)
            .unwrap();
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane,
                active_ranges: vec![(Tick(start), Tick(start + 144), clip)],
            })
            .changed
        );
    }
    let reference = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7200);
    let cut = 7200;
    assert!(reference[cut - 2].abs() < 0.002);
    assert!(reference[cut].abs() < 0.002);
    assert!(reference[cut - 960].abs() > 0.05);
    assert!(reference[cut + 960].abs() > 0.05);
    let actual = print(&mut s, track, lo, hi, SAMPLE_RATE);
    let (a, b) = (lo as usize * 50, hi as usize * 50);
    same(&reference[a..b], &actual[..b - a], SAMPLE_RATE);
    assert!(actual[b - a..].iter().all(|&v| v == 0.0));
}

#[test]
fn printing_until_a_butt_seam_keeps_the_last_fade_out() {
    check_touching_takes(60, 144);
}

#[test]
fn printing_after_a_butt_seam_keeps_the_first_fade_in() {
    check_touching_takes(144, 192);
}

#[test]
fn explicit_take_end_silences_only_take_rows_on_a_mixed_bus() {
    use super::{
        audible_errors, prepare_assets, AssetStore, EngineConfig, ModuleRegistry,
        DEFAULT_BUDGET_BYTES,
    };
    use purloom_engine::{compile_offline_mix_with_take_context, render_blocks, OfflineTakeEnd};

    let temp = TempDir::new("take-gate");
    let (mut s, track, _, _) = takes(&temp.0, 0, cycle(true, -3.0), true);
    s.swipe_comp_range(track, 0, Tick(144), Tick(192)).unwrap();
    let asset = *s.project().assets().keys().next().unwrap();
    s.create_audio_clip(track, asset, Tick(133), 240, 3600)
        .unwrap();
    let whole = s.project().snapshot();
    for lane in 0..2 {
        let take_lane = s.take_lanes(track)[lane].id;
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane,
                active_ranges: vec![]
            })
            .changed
        );
    }
    let ordinary = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7200);
    assert!(ordinary[9000..].iter().any(|v| v.abs() > 0.05));
    let played = hear(&whole, &temp.0, SAMPLE_RATE, 0, 7200);
    let mut store = AssetStore::new(temp.0.clone(), DEFAULT_BUDGET_BYTES);
    prepare_assets(&whole, &mut store, SAMPLE_RATE).unwrap();
    for end in [None, Some(0), Some(3657), Some(4723), Some(7200), Some(-1)] {
        let result = compile_offline_mix_with_take_context(
            &whole,
            &store,
            &ModuleRegistry::builtin(),
            SAMPLE_RATE,
            Vec::new(),
            None,
            end.map(|frame| OfflineTakeEnd {
                timing: &whole,
                frame,
            }),
        );
        if end == Some(-1) {
            assert!(result.is_err());
            continue;
        }
        let (built, _guard) = result.unwrap();
        assert!(audible_errors(&whole, &built.diagnostics).is_empty());
        let mut pcm = Vec::new();
        render_blocks(
            EngineConfig {
                voices: 1,
                ..EngineConfig::new(SAMPLE_RATE)
            },
            built.plan,
            0,
            7200,
            127,
            |block| {
                pcm.extend_from_slice(block);
                Ok::<(), std::convert::Infallible>(())
            },
        )
        .unwrap();
        let boundary = 2 * end.unwrap_or(7200) as usize;
        same(&played[..boundary], &pcm[..boundary], SAMPLE_RATE);
        same(&ordinary[boundary..], &pcm[boundary..], SAMPLE_RATE);
    }
}

fn adjacent_sources(s: &mut Studio, track: TrackId, intervals: &[(i64, i64, i64, bool)]) {
    let asset = *s.project().assets().keys().next().unwrap();
    let mut ranges = [vec![], vec![]];
    for (i, &(lo, hi, active_hi, muted)) in intervals.iter().enumerate() {
        let clip = s
            .create_audio_clip(track, asset, Tick(lo), 1800, (hi - lo) * 25)
            .unwrap();
        if muted {
            assert!(
                s.set_clip_mix_props(
                    clip,
                    Some(ClipMixProps {
                        muted: true,
                        ..Default::default()
                    })
                )
                .changed
            );
        }
        ranges[i % 2].push((Tick(lo), Tick(active_hi), clip));
    }
    for (i, active_ranges) in ranges.into_iter().enumerate() {
        let take_lane = s.take_lanes(track)[i].id;
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane,
                active_ranges
            })
            .changed
        );
    }
}

#[test]
fn physical_edges_define_seams_even_when_raw_ranges_overlap() {
    let temp = TempDir::new("take-raw");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    adjacent_sources(
        &mut s,
        track,
        &[(0, 144, 192, false), (144, 288, 288, false)],
    );
    let expected = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 3600);
    let actual = print(&mut s, track, 60, 144, SAMPLE_RATE);
    same(&expected[3000..], &actual[..4200], SAMPLE_RATE);
}

#[test]
fn short_seams_preserve_the_interior_budget_at_an_exclusive_boundary() {
    let temp = TempDir::new("take-interior");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    adjacent_sources(
        &mut s,
        track,
        &[
            (0, 144, 144, false),
            (144, 156, 156, false),
            (156, 300, 300, false),
        ],
    );
    let expected = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 3600);
    let actual = print(&mut s, track, 60, 144, SAMPLE_RATE);
    same(&expected[3000..], &actual[..4200], SAMPLE_RATE);
}

#[test]
fn a_muted_neighbor_does_not_pull_an_earlier_take_into_the_wet_tail() {
    let temp = TempDir::new("take-muted");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    adjacent_sources(
        &mut s,
        track,
        &[(0, 144, 144, false), (144, 288, 288, true)],
    );
    let asset = *s.project().assets().keys().next().unwrap();
    s.create_audio_clip(track, asset, Tick(144), 200, 2400)
        .unwrap();
    add_delay(&mut s, track);
    let on = print(&mut s, track, 144, 192, SAMPLE_RATE);
    let mut settings = s.comp_settings();
    settings.auto_xfade = false;
    s.set_comp_settings(settings);
    let off = print(&mut s, track, 144, 192, SAMPLE_RATE);
    assert!(off.iter().any(|x| x.abs() > 0.01));
    same(&off, &on, SAMPLE_RATE);
}

#[test]
fn distant_missing_media_does_not_block_a_local_take_print() {
    let temp = TempDir::new("take-local");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    adjacent_sources(
        &mut s,
        track,
        &[(0, 144, 144, false), (144, 288, 288, false)],
    );
    let clip = s.active_comp_segments(track).first().unwrap().clip_id;
    let path = temp.0.join("unrelated.wav");
    let data = vec![0.19; 7200];
    fs::write(
        &path,
        encode_wav(&data, 2, SAMPLE_RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let loaded = import_wav_into(&temp.0, &path, s.project()).unwrap();
    let other = AssetId(s.commit(loaded.add_asset()).changes.created[0]);
    let missing = s
        .create_audio_clip(track, other, Tick(288), 0, 3600)
        .unwrap();
    let take_lane = s.take_lanes(track)[0].id;
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane,
            active_ranges: vec![(Tick(0), Tick(144), clip), (Tick(288), Tick(432), missing)]
        })
        .changed
    );
    let expected = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 2250);
    let media = temp.0.join(&s.project().assets()[&other].rel_path);
    fs::rename(&media, temp.0.join("offline.wav")).unwrap();
    let actual = print(&mut s, track, 60, 90, SAMPLE_RATE);
    same(&expected[3000..], &actual[..1500], SAMPLE_RATE);
    assert!(actual[1500..].iter().all(|&v| v == 0.0));
}

#[test]
fn ordinary_loop_and_transformed_take_stop_at_the_same_pre_fx_frame() {
    let temp = TempDir::new("take-mixed");
    let (mut s, track, _, _) = takes(&temp.0, 0, cycle(true, -3.0), true);
    s.swipe_comp_range(track, 0, Tick(144), Tick(192)).unwrap();
    let asset = *s.project().assets().keys().next().unwrap();
    let clip = s
        .create_audio_clip(track, asset, Tick(12), 113, 6600)
        .unwrap();
    assert!(
        s.set_clip_mix_props(
            clip,
            Some(ClipMixProps {
                gain_db: -11.0,
                loop_length_ticks: Some(Tick(60)),
                ..cycle(false, 7.0)
            })
        )
        .changed
    );
    let (a, b) = (139 * 50, 187 * 50);
    let expected = hear(s.project(), &temp.0, SAMPLE_RATE, 0, b as u64 / 2);
    let printed = print(&mut s, track, 139, 187, SAMPLE_RATE);
    same(&expected[a..], &printed[..b - a], SAMPLE_RATE);
    assert!(printed[b - a..].iter().all(|&v| v == 0.0));
}

#[test]
fn future_selection_depth_does_not_exhaust_the_current_range() {
    let temp = TempDir::new("take-window-depth");
    let (mut s, track, _, _) = takes(&temp.0, 0, cycle(true, 0.0), false);
    let lane = s.take_lanes(track)[0].clone();
    let main = lane.source_clip.unwrap();
    let asset = s.project().audio_clip(main).unwrap().asset;
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: lane.id,
            active_ranges: vec![(Tick(0), Tick(96), main)]
        })
        .changed
    );
    let second = s.take_lanes(track)[1].id;
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: second,
            active_ranges: vec![]
        })
        .changed
    );
    let expected = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 2400);
    for i in 0..17 {
        let clip = s.create_audio_clip(track, asset, Tick(0), 0, 7200).unwrap();
        let id = purloom_core::LaneId(
            s.commit(Command::AddTakeLane {
                track,
                name: format!("Later {i}"),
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
                active_ranges: vec![(Tick(192), Tick(288), clip)]
            })
            .changed
        );
    }
    let actual = print(&mut s, track, 0, 96, SAMPLE_RATE);
    same(&expected, &actual[..4800], SAMPLE_RATE);
    assert!(actual[4800..].iter().all(|&v| v == 0.0));
}

#[test]
fn a_native_clip_end_can_have_an_audible_handle_on_the_export_clock() {
    let temp = TempDir::new("take-clock");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    let path = temp.0.join("low-rate.wav");
    fs::write(
        &path,
        encode_wav(
            &vec![0.5; 8192],
            2,
            44100,
            OutputFormat::Float32,
            Dither::None,
        )
        .unwrap(),
    )
    .unwrap();
    let imported = import_wav_into(&temp.0, &path, s.project()).unwrap();
    let low = AssetId(s.commit(imported.add_asset()).changes.created[0]);
    let left = s.create_audio_clip(track, low, Tick(1), 0, 713).unwrap();
    assert_eq!(s.project().clip_end(left), Some(Tick(32)));
    let high = s
        .project()
        .audio_clip(s.take_lanes(track)[1].source_clip.unwrap())
        .unwrap()
        .asset;
    let right = s
        .create_audio_clip(track, high, Tick(32), 7200, 2400)
        .unwrap();
    for (i, lo, hi, clip) in [(0, 1, 32, left), (1, 32, 128, right)] {
        let take_lane = s.take_lanes(track)[i].id;
        assert!(
            s.commit(Command::SetCompRegion {
                take_lane,
                active_ranges: vec![(Tick(lo), Tick(hi), clip)]
            })
            .changed
        );
    }
    for rate in [192000, 48000, 96000] {
        let start = rate as usize / 60;
        let end = rate as usize / 48;
        let expected = hear(s.project(), &temp.0, rate, 0, end as u64);
        if rate == 192000 {
            assert!(expected[2 * start] > 0.37);
        }
        let actual = print(&mut s, track, 32, 40, rate);
        same(&expected[2 * start..], &actual[..2 * (end - start)], rate);
        assert!(actual[2 * (end - start)..].iter().all(|&v| v == 0.0));
    }
}

#[test]
fn printing_only_the_selected_take_excludes_unselected_handles() {
    use purloom_app::V2HeadlessApp;
    use purloom_features::{V2Action, ViewMode};

    let temp = TempDir::new("take-selection");
    let (mut s, track, _, _) = takes(&temp.0, 0, ClipMixProps::default(), true);
    assert!(
        s.swipe_comp_range(track, 0, Tick(0), Tick(144))
            .unwrap()
            .changed
    );
    let lanes = s.take_lanes(track);
    let right = lanes[1].source_clip.unwrap();
    purloom_core::save_atomic(s.project(), temp.0.join("project.purloom")).unwrap();
    let mut app = V2HeadlessApp::open_folder(&temp.0, Services::headless()).unwrap();
    app.workbench_mut().set_view_mode(ViewMode::Arrange);
    app.dispatch_actions(&[
        V2Action::SelectTrack(track.0),
        V2Action::SelectClip(right.0),
    ]);
    app.dispatch_actions(&[V2Action::BounceTrackInPlace {
        replace_on_track: false,
    }]);
    let p = app.studio().project();
    let bounced = p.clips().values().find(|clip| clip.track != track).unwrap();
    assert_eq!(bounced.start, Tick(0));
    let (_, actual) = read_wav_f32(&temp.0.join(&p.assets()[&bounced.asset].rel_path));
    assert!(
        s.commit(Command::SetCompRegion {
            take_lane: lanes[0].id,
            active_ranges: vec![]
        })
        .changed
    );
    let want = hear(s.project(), &temp.0, SAMPLE_RATE, 0, 7200);
    assert!(want[..7200].iter().all(|&v| v == 0.) && want[7200].abs() > 0.1);
    same(&want, &actual[..want.len()], SAMPLE_RATE);
}

#[path = "take_print_warp.rs"]
mod warp_print;

#[path = "take_print_ordinary_warp.rs"]
mod ordinary_warp;
