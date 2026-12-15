use crate::clip_dock::tone_editor;
use crate::harness::{SilentE2eApp, TempDir};
use crate::phase2_loops::render_project_offline;
use purloom_core::{ClipId, Tick};
use purloom_features::{arranger, V2Action};
use purloom_gfx::Point;
use purloom_ui_core::{Key, Modifiers};

fn edge(app: &mut SilentE2eApp, id: ClipId, left: bool, frac: f32) -> (Point, Point) {
    app.set_viewport(1920, 1080, 1.);
    app.tick();
    let r = app.require_hit(arranger::ID_CLIP_BASE.child(id.0));
    assert!(r.width > 12., "{r:?}");
    let dx = r.width * frac;
    let p = Point::new(if left { r.x + 2. } else { r.right() - 2. }, r.center().y);
    (p, Point::new(if left { p.x + dx } else { p.x - dx }, p.y))
}

fn render(app: &SilentE2eApp) -> Vec<f32> {
    render_project_offline(app.app().controller(), 96000)
}

#[test]
fn trimming_the_start_keeps_sample_alignment_and_does_not_retime_the_tail() {
    let dir = TempDir::new("trim_start");
    let (mut app, id) = tone_editor(&dir, 443.);
    let original = app.studio().project().clips()[&id];
    let pcm = render(&app);
    let before = app.studio().history().undo_len();
    let (from, to) = edge(&mut app, id, true, 0.25);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let clip = app.studio().project().clips()[&id];
    assert!(clip.start > original.start, "{clip:?}");
    let frames = app
        .studio()
        .project()
        .tempo_map()
        .at_rate(48_000)
        .unwrap()
        .frame_at(clip.start);
    assert_eq!(clip.source_offset, frames, "{clip:?}");
    assert_eq!(clip.source_frames, original.source_frames - frames);
    assert_eq!(clip.stretch_length, None);
    assert_eq!(app.studio().history().undo_len(), before + 1);
    let after = render(&app);
    let i = frames as usize * 2;
    assert!(after[..i].iter().all(|s| s.abs() < 1e-6));
    assert!(pcm[i + 4096..].iter().any(|s| s.abs() > 0.05));
    assert!(pcm[i + 4096..]
        .iter()
        .zip(&after[i + 4096..])
        .all(|(a, b)| (a - b).abs() < 1e-5));
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(render(&app), pcm);
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(app.studio().project().clips()[&id], clip);
    let folder = dir.child("reopened");
    app.dispatch(&[V2Action::SaveAs {
        folder: Some(folder.clone()),
    }]);
    assert!(app.pump_until(std::time::Duration::from_secs(4), |a| !a.vm().is_dirty));
    drop(app);
    let reopened = SilentE2eApp::open_folder(&folder).unwrap();
    assert_eq!(reopened.studio().project().clips()[&id], clip);
    assert_eq!(render(&reopened), after);
}

#[test]
fn trimming_the_tail_discards_only_the_end_and_can_reveal_the_hidden_samples() {
    let dir = TempDir::new("trim_end");
    let (mut app, id) = tone_editor(&dir, 443.);
    let original = app.studio().project().clips()[&id];
    let pcm = render(&app);
    let (from, to) = edge(&mut app, id, false, 0.25);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let clip = app.studio().project().clips()[&id];
    assert!(clip.source_frames < original.source_frames, "{clip:?}");
    assert_eq!(
        (clip.source_offset, clip.start, clip.stretch_length),
        (0, Tick::ZERO, None)
    );
    let after = render(&app);
    let i = clip.source_frames as usize * 2;
    assert!(after[i..].iter().all(|s| s.abs() < 1e-6));
    assert!(pcm[..i - 4096]
        .iter()
        .zip(&after[..i - 4096])
        .all(|(a, b)| (a - b).abs() < 1e-5));
    let (from, to) = edge(&mut app, id, false, -1.);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(render(&app), pcm);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips()[&id], clip);
}

#[test]
fn audio_edge_is_a_preview_until_release_and_escape_keeps_the_redo_branch() {
    let dir = TempDir::new("trim_cancel");
    let (mut app, id) = tone_editor(&dir, 443.);
    let original = app.studio().project().clips()[&id];
    let mut mix = app.studio().clip_mix_props(id);
    mix.gain_db = -4.;
    assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
    app.dispatch(&[V2Action::Undo]);
    let before = app.studio().edits();
    let (from, to) = edge(&mut app, id, true, 0.25);
    app.drag_hold_from_to(from, to, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().project().clips()[&id], original);
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(to);
    app.tick();
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(app.studio().edits(), before);
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(app.studio().clip_mix_props(id), mix);
}

#[test]
fn a_stretched_clip_is_cropped_at_its_existing_rate_instead_of_stretched_again() {
    let dir = TempDir::new("trim_stretched");
    let (mut app, id) = tone_editor(&dir, 443.);
    let count = app.studio().project().clip_end(id).unwrap().0;
    app.dispatch(&[V2Action::SetClipProperties {
        clip_id: id.0,
        length_ticks: Some((count * 2) as f64),
        start_tick: None,
        source_offset_ticks: None,
        loop_enabled: None,
        loop_bars: None,
        transpose: None,
        gain_db: None,
        phase: purloom_features::ControlPhase::End,
    }]);
    let original = app.studio().project().clips()[&id];
    assert_eq!(original.stretch_length, Some(Tick(count * 2)));
    let (from, to) = edge(&mut app, id, true, 0.25);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let clip = app.studio().project().clips()[&id];
    assert!(clip.start > original.start);
    assert_eq!(
        clip.source_offset,
        original.stretch_source_frame_at(clip.start).unwrap(),
        "{clip:?}"
    );
    assert_eq!(
        clip.source_frames,
        original.source_frames - clip.source_offset
    );
    assert_eq!(clip.stretch_length, Some(Tick(count * 2 - clip.start.0)));
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips()[&id], original);
}

#[test]
fn edge_conversion_uses_the_native_clock_across_a_tempo_change() {
    use purloom_core::{Command, Tempo, TempoMap};
    let dir = TempDir::new("trim_map");
    let (mut app, id) = tone_editor(&dir, 443.);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(480), Tempo::from_bpm(60).unwrap())],
    )
    .unwrap();
    assert!(
        app.studio_mut()
            .commit(Command::SetTempoMap { tempo_map })
            .changed
    );
    app.tick();
    let end = app.studio().project().clip_end(id).unwrap();
    let (from, to) = edge(&mut app, id, true, 960. / end.0 as f32);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let project = app.studio().project();
    let clip = project.clips()[&id];
    assert_eq!(
        (clip.start, clip.source_offset, clip.source_frames),
        (Tick(960), 36000, 60000)
    );
    assert_eq!(project.clip_end(id), Some(end));
    let (from, to) = edge(&mut app, id, true, -1.);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let clip = app.studio().project().clips()[&id];
    assert_eq!(
        (clip.start, clip.source_offset, clip.source_frames),
        (Tick::ZERO, 0, 96000)
    );
}

#[test]
fn reverse_audio_reveals_samples_from_the_opposite_side_of_the_asset() {
    let dir = TempDir::new("trim_reverse");
    let (mut app, id) = tone_editor(&dir, 443.);
    let mut mix = app.studio().clip_mix_props(id);
    mix.reverse = true;
    mix.gain_db = -1.5;
    assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
    app.tick();
    let original = app.studio().project().clips()[&id];
    for left in [false, true] {
        let (from, to) = edge(&mut app, id, left, 0.25);
        app.drag_from_to(from, to, Modifiers::default());
        app.tick();
        let clip = app.studio().project().clips()[&id];
        assert_eq!(
            (clip.source_offset, clip.source_frames, clip.stretch_length),
            (if left { 0 } else { 24000 }, 72000, None)
        );
        let (from, to) = edge(&mut app, id, left, -0.75);
        app.drag_from_to(from, to, Modifiers::default());
        app.tick();
        assert_eq!(app.studio().project().clips()[&id], original);
        assert_eq!(app.studio().clip_mix_props(id), mix);
    }
}

#[test]
fn trimming_a_pinned_clip_follows_the_warp_map_and_undo_restores_all_pins() {
    use purloom_core::{ClipWarpSpec, Command, WarpPin, WarpStretchMode};
    let dir = TempDir::new("trim_pins");
    let (mut app, id) = tone_editor(&dir, 443.);
    let warp = ClipWarpSpec {
        mode: WarpStretchMode::Polyphonic,
        pins: vec![
            WarpPin {
                source_frame: 18000,
                song_tick: Tick(960),
                locked: false,
            },
            WarpPin {
                source_frame: 72000,
                song_tick: Tick(2880),
                locked: false,
            },
        ],
    };
    assert!(
        app.studio_mut()
            .commit(Command::SetClipWarpSpec {
                clip: id,
                warp: Some(warp.clone())
            })
            .changed
    );
    app.tick();
    let original = app.studio().project().clips()[&id];
    let before = app.studio().history().undo_len();
    let (from, to) = edge(&mut app, id, true, 0.25);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let clip = app.studio().project().clips()[&id];
    assert_eq!(
        (clip.start, clip.source_offset, clip.source_frames),
        (Tick(960), 18000, 78000)
    );
    assert!(app
        .studio()
        .clip_warp_spec(id)
        .pins
        .iter()
        .any(|p| p.song_tick == Tick(2880) && p.source_frame == 72000));
    assert_eq!(app.studio().history().undo_len(), before + 1);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(app.studio().clip_warp_spec(id), warp);
}

#[test]
fn a_stale_or_outside_trim_does_not_retime_a_changed_clip() {
    let dir = TempDir::new("trim_stale");
    let (mut app, id) = tone_editor(&dir, 443.);
    let original = app.studio().project().clips()[&id];
    let before = app.studio().edits();
    let (from, to) = edge(&mut app, id, false, -0.5);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(app.studio().edits(), before);
    let (from, to) = edge(&mut app, id, true, 0.25);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let edited = app.studio().project().clips()[&id];
    assert_ne!(edited, original);
    let history = app.studio().history().undo_len();
    app.dispatch(&[V2Action::TrimAudioEdge {
        source: original,
        left: false,
        at_tick: 1920,
    }]);
    assert_eq!(app.studio().project().clips()[&id], edited);
    assert_eq!(app.studio().history().undo_len(), history);
}

#[test]
fn an_outward_pull_at_a_non_grid_asset_boundary_never_trims_inward() {
    use purloom_core::{Command, Tempo, TempoMap};
    let dir = TempDir::new("trim_grid");
    let (mut app, id) = tone_editor(&dir, 443.);
    let tempo_map = TempoMap::new(Tempo::from_bpm(121).unwrap(), &[]).unwrap();
    assert!(
        app.studio_mut()
            .commit(Command::SetTempoMap { tempo_map })
            .changed
    );
    let original = app.studio().project().clips()[&id];
    let before = app.studio().edits();
    let (from, to) = edge(&mut app, id, false, -0.75);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(app.studio().edits(), before);
}
