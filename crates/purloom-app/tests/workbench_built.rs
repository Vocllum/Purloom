mod workbench_common;

use purloom_app::{arrangement_view, left_meter, PyramidState, ViewState};
use purloom_core::{AssetStatus, Command, LoopRange, Meter, MeterMap, Project, Tick, TrackMix};
use purloom_core::{Tempo, TempoMap};
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::{ClipLook, ClipView, WaveLook};
use workbench_common::{constant_pyramid, new_asset, new_clip, simple, stepped_pyramid};
use workbench_common::{view_at, view_state, view_with, Doubles, Statuses};

const UNIT: [f64; 3] = [0.0, 1.0, 3_000.0];

fn columns(clip: &ClipView) -> (i32, &[Option<(f32, f32)>]) {
    match &clip.wave {
        WaveLook::Columns { first, values } => (*first, values),
        other => panic!("expected columns, got {other:?}"),
    }
}

fn ids(project: &Project, left: f64, width: f64) -> Vec<u64> {
    let view = view_at(project, &mut Doubles::new(), [left, 1.0, width]);
    view.clips.iter().map(|clip| clip.id).collect()
}

#[test]
fn a_trimmed_clip_a_loop_range_and_a_meter_change_come_through() {
    let (mut project, _, _) = simple(48_000, 65_536, &[[960, 32_768, 16_384]]);
    let (start, end) = (Tick(1_920), Tick(7_680));
    let range = Command::SetLoopRange(Some(LoopRange { start, end }));
    let seven_eight = Meter::new(7, 8).unwrap();
    let changes = [(Tick(0), Meter::COMMON), (Tick(3_840), seven_eight)];
    let meter_map = MeterMap::new(&changes).unwrap();
    project.apply(range).unwrap();
    project.apply(Command::SetMeterMap { meter_map }).unwrap();

    let view = view_at(&project, &mut Doubles::new(), UNIT);
    let clip = &view.clips[0];
    assert_eq!((clip.start, clip.end), (960, 1_616));
    assert_eq!(view.loop_range, Some((1_920, 7_680)));
    assert!(!view.loop_enabled && view.playhead.is_none());
    assert_eq!(view.content_ticks, 15_360.0);
    let starts: Vec<_> = view.meters.iter().map(|m| m.start).collect();
    assert_eq!((starts, view.meters[1].beats_per_bar), (vec![0, 3_840], 7));

    let left = |left| left_meter(&project, Viewport { left, scale: 1.0 });
    let lefts = [3_839.9, 3_840.0, f64::NAN, -5.0, 1.0e300].map(left);
    assert_eq!(lefts.map(|meter| meter.numerator()), [4, 7, 4, 4, 7]);
    let grid = |left| view_at(&project, &mut Doubles::new(), [left, 0.003, 1_000.0]).grid_step;
    assert_eq!([grid(0.0), grid(3_840.0)], [7_680, 6_720]);
    let empty = view_at(&Project::new(), &mut Doubles::new(), UNIT);
    assert_eq!(empty.content_ticks, 15_360.0);
}

#[test]
fn only_a_clip_with_an_ok_status_looks_normal_and_has_a_waveform() {
    let mut project = Project::new();
    let track = project.add_track("A").unwrap();
    let kinds = [
        AssetStatus::Ok,
        AssetStatus::Missing,
        AssetStatus::HashMismatch,
        AssetStatus::Unreadable("denied".to_owned()),
    ];
    let (mut waves, mut statuses) = (Doubles::new(), Statuses::new());
    for (index, kind) in kinds.into_iter().enumerate() {
        let id = new_asset(&mut project, &format!("media/{index}.wav"), 48_000, 48_000);
        new_clip(&mut project, track, id, [index as i64 * 1_000, 0, 6_000]);
        waves.ready(id, constant_pyramid([0.5, 0.5], 48_000));
        statuses.insert(id, kind);
    }
    let view = view_with(&project, &statuses, &mut waves, UNIT);
    let looks: Vec<ClipLook> = view.clips.iter().map(|clip| clip.look).collect();
    let missing = ClipLook::Missing;
    assert_eq!(looks, [ClipLook::Normal, missing, missing, missing]);
    assert!(matches!(view.clips[0].wave, WaveLook::Columns { .. }));
    for clip in &view.clips[1..] {
        assert_eq!(clip.wave, WaveLook::Absent);
    }
    let view = view_with(&project, &Statuses::new(), &mut waves, UNIT);
    assert!(view.clips.iter().all(|clip| clip.look == missing));
}

#[test]
fn only_the_clips_in_view_are_listed_with_a_pixel_of_slack_even_among_twenty_thousand() {
    let some = [0, 10_000, 20_000].map(|start| [start, 0, 6_000]);
    let (project, _, ids3) = simple(48_000, 48_000 * 60, &some);
    assert_eq!(ids(&project, 0.0, 200.0), [ids3[0]]);
    assert_eq!(ids(&project, 9_900.0, 200.0), [ids3[1]]);
    assert_eq!(ids(&project, 20_239.0, 200.0), [ids3[2]]);
    assert!(ids(&project, 5_000.0, 200.0).is_empty() && ids(&project, 1.0e12, 200.0).is_empty());
    assert_eq!(ids(&project, 0.0, 100_000.0), ids3);
    assert_eq!(ids(&project, 240.0, 200.0), [ids3[0]]);
    assert_eq!(ids(&project, 9_800.0, 200.0), [ids3[1]]);
    assert!(ids(&project, 241.0, 200.0).is_empty() && ids(&project, 9_799.0, 200.0).is_empty());

    let at: Vec<[i64; 3]> = (0..20_000).map(|i| [i * 480, 0, 6_000]).collect();
    let (many, _, all) = simple(48_000, 48_000 * 60, &at);
    assert_eq!(ids(&many, 4_800_000.0, 960.0), all[10_000..10_003]);
    assert_eq!(ids(&many, 0.0, 1.0e7).len(), 20_000);
}

#[test]
fn the_worker_state_of_the_asset_decides_the_wave_look() {
    let mut project = Project::new();
    let track = project.add_track("A").unwrap();
    let mut assets = Vec::new();
    for index in 0..4_i64 {
        let id = new_asset(&mut project, &format!("media/{index}.wav"), 48_000, 48_000);
        new_clip(&mut project, track, id, [100 + index * 1_000, 0, 6_000]);
        assets.push(id);
    }
    let mut waves = Doubles::new();
    waves.ready(assets[0], constant_pyramid([0.5, 0.5], 48_000));
    let failed = PyramidState::Failed("gone".to_owned());
    waves.states.insert(assets[1], PyramidState::Loading);
    waves.states.insert(assets[3], failed);
    let view = view_at(&project, &mut waves, [0.0, 1.0, 5_000.0]);
    let (first, values) = columns(&view.clips[0]);
    assert_eq!((first, values.len()), (100, 240));
    assert!(values.iter().all(|value| *value == Some((0.5, 0.5))));
    let rest: Vec<&WaveLook> = view.clips[1..].iter().map(|clip| &clip.wave).collect();
    let (loading, absent) = (WaveLook::Loading, WaveLook::Absent);
    assert_eq!(rest, [&loading, &loading, &absent]);
}

#[test]
fn a_trimmed_clip_draws_only_its_segment_at_the_native_rate_of_its_asset() {
    let mut project = Project::new();
    let trimmed = project.add_track("A").unwrap();
    let whole = project.add_track("B").unwrap();
    let t = new_asset(&mut project, "media/t.wav", 48_000, 65_536);
    let k = new_asset(&mut project, "media/k.wav", 44_100, 22_050);
    new_clip(&mut project, trimmed, t, [960, 32_768, 16_384]);
    new_clip(&mut project, whole, t, [0, 0, 65_536]);
    new_clip(&mut project, whole, k, [5_000, 0, 22_050]);
    let mut waves = Doubles::new();
    waves.ready(t, stepped_pyramid(&[0.25, 0.25, 0.75, 0.5], 16_384));
    waves.ready(k, constant_pyramid([0.5, 0.5], 22_050));
    let view = view_at(&project, &mut waves, [0.0, 1.0, 7_000.0]);
    let (first, values) = columns(&view.clips[0]);
    assert_eq!((first, values.len()), (960, 656));
    assert!(values.iter().all(|value| *value == Some((0.75, 0.75))));
    let (first, values) = columns(&view.clips[1]);
    assert_eq!((first, values.len()), (0, 2_622));
    let seen = |wanted| values.iter().any(|value| *value == Some(wanted));
    assert!(seen((0.25, 0.25)) && seen((0.75, 0.75)) && seen((0.25, 0.75)));
    assert_eq!((view.clips[2].start, view.clips[2].end), (5_000, 5_960));
    let (first, values) = columns(&view.clips[2]);
    assert_eq!((first, values.len()), (5_000, 960));
    assert!(values.iter().all(|value| *value == Some((0.5, 0.5))));
}

#[test]
fn two_assets_with_the_same_geometry_keep_their_own_columns() {
    let mut project = Project::new();
    let mut waves = Doubles::new();
    for (name, level) in [("a", 0.5), ("b", 0.25)] {
        let track = project.add_track(name).unwrap();
        let asset = new_asset(&mut project, &format!("media/{name}.wav"), 48_000, 48_000);
        new_clip(&mut project, track, asset, [0, 0, 48_000]);
        waves.ready(asset, constant_pyramid([level, level], 48_000));
    }
    let view = view_at(&project, &mut waves, UNIT);
    let first = |clip: &ClipView| columns(clip).1[0];
    assert_eq!(first(&view.clips[0]), Some((0.5, 0.5)));
    assert_eq!(first(&view.clips[1]), Some((0.25, 0.25)));
}

#[test]
fn a_clip_wider_than_the_view_gets_columns_for_the_view_only() {
    let (project, asset, _) = simple(48_000, 480_000, &[[0, 0, 480_000]]);
    let mut waves = Doubles::new();
    waves.ready(asset, constant_pyramid([0.5, 0.5], 480_000));
    for left in [0.0, 1_000.0] {
        let view = view_at(&project, &mut waves, [left, 1.0, 500.0]);
        let (first, values) = columns(&view.clips[0]);
        assert_eq!((first, values.len()), (0, 500), "{left}");
    }
}

#[test]
fn hostile_viewports_and_widths_never_panic_and_keep_the_view_consistent() {
    let at: Vec<[i64; 3]> = (0..6).map(|i| [i * 300, 0, 6_000]).collect();
    let (project, asset, _) = simple(48_000, 48_000, &at);
    let mut waves = Doubles::new();
    waves.ready(asset, constant_pyramid([0.5, -0.5], 48_000));
    let special = [f64::NAN, f64::INFINITY, f64::MIN, 0.0, -1.0, 1.0e300];
    let mut seed = 0x5EED_u64;
    let mut random = || {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mixed = (seed ^ (seed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        f64::from_bits(mixed ^ (mixed >> 27))
    };
    let mut cases: Vec<[f64; 3]> = Vec::new();
    for left in special {
        cases.extend(special.map(|scale| [left, scale, 800.0]));
        cases.push([0.0, 1.0, left]);
    }
    cases.extend((0..300).map(|_| [random(), random(), random()]));
    for at in cases {
        let view = view_at(&project, &mut waves, at);
        assert!(
            view.clips.len() <= 6 && view.tracks.len() == 1 && view.grid_step > 0,
            "{at:?}"
        );
        for clip in &view.clips {
            assert!(clip.track == 0 && clip.start < clip.end, "{at:?}");
        }
    }
}

#[test]
fn a_waveform_follows_the_tempo_map_of_the_project() {
    let (mut project, asset, _) = simple(48_000, 65_536, &[[0, 0, 65_536]]);
    let tempo_map = TempoMap::constant(Tempo::from_bpm(60).unwrap());
    project.apply(Command::SetTempoMap { tempo_map }).unwrap();
    let mut waves = Doubles::new();
    waves.ready(asset, constant_pyramid([0.25, 0.75], 65_536));
    let view = view_at(&project, &mut waves, [0.0, 1.0, 1_400.0]);
    assert_eq!(view.clips[0].end, 1_311);
    let (first, values) = columns(&view.clips[0]);
    assert_eq!((first, values.len()), (0, 1_311));
    assert_eq!(values[..655], [Some((0.25, 0.25)); 655]);
    assert_eq!(values[655], Some((0.25, 0.75)));
    assert_eq!(values[656..], [Some((0.75, 0.75)); 655]);
}

#[test]
fn the_grid_mode_of_the_view_state_sets_the_grid_step_of_the_view() {
    let (project, _, _) = simple(48_000, 48_000, &[[0, 0, 6_000]]);
    let state_at = |grid, scale| ViewState {
        viewport: Viewport { left: 0.0, scale },
        grid,
        ..ViewState::default()
    };
    let step = |grid, scale| {
        let (statuses, mut waves) = (Statuses::new(), Doubles::new());
        let state = state_at(grid, scale);
        view_state(&project, &statuses, &mut waves, &state, 1_208.0).grid_step
    };
    let fixed = |step| GridMode {
        adaptive: false,
        step,
    };
    let steps = [
        step(GridMode::DEFAULT, 0.04),
        step(GridMode::DEFAULT, 4.0),
        step(fixed(240), 0.04),
        step(fixed(480), 4.0),
        step(fixed(960), 0.04),
    ];
    assert_eq!(steps, [480, 15, 240, 480, 960]);
}

#[test]
fn the_view_reports_the_end_of_the_project_that_its_caller_gives_it() {
    let (project, _, _) = simple(48_000, 48_000, &[[0, 0, 6_000]]);
    let (statuses, state, mut waves) = (Statuses::new(), ViewState::default(), Doubles::new());
    let view = arrangement_view(&project, &statuses, &state, 7_777.0, 800.0, &mut waves);
    assert_eq!(view.content_ticks, 7_777.0);
}

#[test]
fn a_track_name_is_cleaned_and_cut_to_255_characters_before_it_reaches_the_view() {
    let mut project = Project::new();
    let given = [
        "a\u{202e}b\u{0}c".to_owned(),
        "n".repeat(255),
        "n".repeat(256),
        "é".repeat(300),
        "t".repeat(2_000_000),
    ];
    for name in &given {
        project.add_track(name.as_str()).unwrap();
    }
    let view = view_at(&project, &mut Doubles::new(), UNIT);
    let shown: Vec<&str> = view
        .tracks
        .iter()
        .map(|track| track.name.as_str())
        .collect();
    assert_eq!(shown[..2], ["a\u{FFFD}b\u{FFFD}c", given[1].as_str()]);
    for (name, letter) in shown[2..].iter().zip(["n", "é", "t"]) {
        let cut = format!("{}…", letter.repeat(254));
        assert!(*name == cut, "{} characters", name.chars().count());
    }
}

#[test]
fn the_mix_of_every_track_reaches_its_header() {
    let mut project = Project::new();
    let tracks = ["A", "B", "C"].map(|name| project.add_track(name).unwrap());
    let mix = |gain, pan, mute, solo| TrackMix {
        gain,
        pan,
        mute,
        solo,
    };
    let mixes = [mix(0.5, -0.25, true, false), mix(2.0, 0.75, false, true)];
    for (id, mix) in tracks[1..].iter().copied().zip(mixes) {
        project.apply(Command::SetTrackMix { id, mix }).unwrap();
    }
    let view = view_at(&project, &mut Doubles::new(), UNIT);
    let headers = view.tracks.iter().map(|t| (t.mute, t.solo, t.gain, t.pan));
    let expected = [
        (false, false, 1.0, 0.0),
        (true, false, 0.5, -0.25),
        (false, true, 2.0, 0.75),
    ];
    assert_eq!(headers.collect::<Vec<_>>(), expected);
}
