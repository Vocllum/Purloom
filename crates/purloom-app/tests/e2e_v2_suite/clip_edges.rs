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

fn crossing_pin_editor(dir: &TempDir) -> (SilentE2eApp, ClipId) {
    use purloom_core::{Command, Tempo, TempoMap};
    let (mut app, id) = tone_editor(dir, 443.);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(1920), Tempo::from_bpm(60).unwrap())],
    )
    .unwrap();
    assert!(
        app.studio_mut()
            .commit(Command::SetTempoMap { tempo_map })
            .changed
    );
    pin_entire_source(&mut app, id, 5760);
    (app, id)
}

#[test]
fn a_slice_in_the_extended_pin_tail_cannot_shift_the_remaining_audio() {
    let dir = TempDir::new("split_pin_tempo");
    let (mut app, id) = crossing_pin_editor(&dir);
    let before = app.studio().edits();
    let depth = app.studio().history().undo_len();
    let render = |s: &SilentE2eApp| render_project_offline(s.app().controller(), 144_000);
    let pcm = render(&app);
    assert!(pcm[242_048..244_096].iter().any(|s| s.abs() > 0.1));
    app.dispatch(&[V2Action::SelectClip(id.0), V2Action::SplitSelectedAt(3360)]);
    app.tick();
    let after = render(&app);
    let delta = after
        .iter()
        .zip(&pcm)
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert_eq!(delta, 0., "split shifted audible material");
    assert_eq!(app.studio().project().clips().len(), 1);
    assert_eq!(app.studio().history().undo_len(), depth);
    assert_eq!(app.studio().edits(), before);
    assert!(app
        .app()
        .last_error()
        .is_some_and(|s| s.contains("变速锚点")));
}

#[test]
fn imported_pin_origin_is_relative_to_the_audio_not_the_song() {
    use purloom_core::Command;
    let dir = TempDir::new("trim_pin_origin");
    let (mut app, id) = tone_editor(&dir, 443.);
    pin_entire_source(&mut app, id, 5760);
    let original = app.studio().clip_warp_spec(id);
    let track = app.studio().project().clips()[&id].track;
    assert!(
        app.studio_mut()
            .commit(Command::MoveClip {
                id,
                track,
                start: Tick(960)
            })
            .changed
    );
    if app.studio().clip_warp_spec(id) != original {
        assert!(
            app.studio_mut()
                .commit(Command::SetClipWarpSpec {
                    clip: id,
                    warp: Some(original.clone())
                })
                .changed
        );
    }
    app.tick();
    let prior = app.studio().project().clips()[&id];
    let d = app.studio().history().undo_len();
    let render = |s: &SilentE2eApp| render_project_offline(s.app().controller(), 170_000);
    let before = render(&app);
    assert!(before[325_000..328_000].iter().any(|s| s.abs() > 0.1));
    let (from, to) = edge(&mut app, id, false, 1. / 6.);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let kept = app.studio().project().clips()[&id];
    assert_eq!(kept.source_frames, 80_000, "{kept:?}");
    assert_eq!(app.studio().history().undo_len(), d + 1);
    let after = render(&app);
    let err = (52_000..280_000)
        .map(|i| (before[i] - after[i]).abs())
        .fold(0f32, f32::max);
    assert!(err < 1e-5, "retained source drifted by {err}");
    assert!(after[294_000..].iter().all(|s| s.abs() < 1e-6));
    app.dispatch(&[V2Action::Undo]);
    app.tick();
    assert_eq!(app.studio().project().clips()[&id], prior);
    assert_eq!(app.studio().clip_warp_spec(id), original);
    let restored = render(&app);
    assert!(before == restored);
}

#[test]
fn changing_source_after_mouse_down_before_drag_does_not_reverse_a_cut() {
    use purloom_core::Command;
    use purloom_ui_core::{InputEvent, PointerButton};
    let dir = TempDir::new("trim_before_threshold");
    let (mut app, id) = tone_editor(&dir, 443.);
    let (from, to) = edge(&mut app, id, true, 0.25);
    app.tick_events(&[
        InputEvent::PointerMove {
            pos: from,
            time: 0.01,
        },
        InputEvent::PointerDown {
            pos: from,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.02,
        },
    ]);
    let mut props = app.studio().clip_mix_props(id);
    props.reverse = true;
    assert!(
        app.studio_mut()
            .commit(Command::SetClipMixProps {
                clip: id,
                props: Some(props)
            })
            .changed
    );
    app.tick();
    let before = app.studio().project().clips()[&id];
    let d = app.studio().history().undo_len();
    let mid = Point::new((from.x + to.x) * 0.5, to.y);
    app.tick_events(&[
        InputEvent::PointerMove {
            pos: mid,
            time: 0.04,
        },
        InputEvent::PointerMove {
            pos: to,
            time: 0.06,
        },
    ]);
    app.pointer_up(to);
    app.tick();
    assert_eq!(app.studio().project().clips()[&id], before);
    assert_eq!(app.studio().history().undo_len(), d);
    assert!(app.app().notices().iter().any(|s| s.contains("请重新拖动")));
}

#[test]
fn cropping_pin_only_audio_across_a_tempo_change_does_not_retime_the_source() {
    let dir = TempDir::new("trim_pin_tempo_change");
    let (mut app, id) = crossing_pin_editor(&dir);
    let clip = app.studio().project().clips()[&id];
    let warp = app.studio().clip_warp_spec(id);
    let pcm = render(&app);
    let kept = 76_000 * 2..82_000 * 2;
    assert!(pcm[kept.clone()].iter().any(|s| s.abs() > 0.1));
    let before = app.studio().edits();
    assert!(app.app().last_error().is_none());

    app.dispatch(&[V2Action::TrimAudioEdge {
        source: clip,
        scope: app.vm().audio_edge_scope,
        left: true,
        at_tick: 2400,
    }]);

    let after = render(&app);
    let error = after[kept.clone()]
        .iter()
        .zip(&pcm[kept])
        .map(|(actual, expected)| (actual - expected).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        error < 1e-6,
        "the crop shifted audible source material: {error}"
    );
    assert_eq!(app.studio().project().clips()[&id], clip);
    assert_eq!(app.studio().clip_warp_spec(id), warp);
    assert_eq!(app.studio().edits(), before);
    assert!(
        app.app()
            .last_error()
            .is_some_and(|s| s.contains("变速锚点")),
        "unsupported crop must be visible"
    );
    assert_eq!(after, pcm);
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
        scope: app.vm().audio_edge_scope,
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

#[test]
fn simultaneous_clip_gestures_are_private_to_their_workbenches() {
    let dir_a = TempDir::new("trim_window_a");
    let dir_b = TempDir::new("trim_window_b");
    let (mut a, first) = tone_editor(&dir_a, 443.);
    let (mut b, second) = tone_editor(&dir_b, 557.);
    let (a_from, a_to) = edge(&mut a, first, true, 0.25);
    let (b_from, b_to) = edge(&mut b, second, true, 0.5);
    assert_eq!(first, second);
    assert_eq!(a_from, b_from);
    a.drag_hold_from_to(a_from, a_to, Modifiers::default());
    b.drag_hold_from_to(b_from, b_to, Modifiers::default());
    a.tick();
    b.tick();
    a.pointer_up(a_to);
    b.pointer_up(b_to);
    a.tick();
    b.tick();
    assert_eq!(a.studio().project().clips()[&first].source_offset, 24000);
    assert_eq!(b.studio().project().clips()[&second].source_offset, 48000);
}

#[test]
fn moving_within_one_clip_switches_the_hover_readout_between_its_actual_zones() {
    let dir = TempDir::new("trim_hover");
    let (mut app, id) = tone_editor(&dir, 443.);
    let (from, _) = edge(&mut app, id, true, 0.25);
    let r = app.require_hit(arranger::ID_CLIP_BASE.child(id.0));
    app.hover_point(r.center());
    for (p, label) in [
        (from, "左边缘"),
        (Point::new(r.right() - 2., r.center().y), "右边缘"),
        (Point::new(r.center().x, r.bottom() - 3.), "时间选区"),
        (Point::new(r.center().x, r.y + 2.), "循环"),
    ] {
        app.hover_point(p);
        let hint = app
            .workbench()
            .workspace
            .hover_hint
            .as_deref()
            .unwrap_or_default();
        assert!(
            hint.contains(label),
            "{p:?}: expected {label}, got {hint:?}"
        );
    }
}

#[test]
fn trim_cursor_and_snapped_guide_follow_the_captured_edge_across_the_body() {
    use purloom_gfx::Command;
    use purloom_ui_core::CursorIcon;
    let dir = TempDir::new("trim_guide");
    let (mut app, id) = tone_editor(&dir, 443.);
    let (from, to) = edge(&mut app, id, true, 0.25);
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let target = layout.viewport.tick_to_x(960.);
    let before = app.hover_point(from);
    let drag = app.drag_hold_from_to(from, to, Modifiers::default());
    let scene = &drag.frame.frame.base;
    let guide = scene
        .commands()
        .iter()
        .filter_map(|cmd| match cmd {
            Command::Line {
                from, to, color, ..
            } if from.x == to.x
                && from.y == layout.timeline_rect.y
                && to.y == layout.timeline_rect.bottom()
                && (color.a - 0.32).abs() < 0.01 =>
            {
                Some(from.x)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        guide.iter().any(|x| (*x - target).abs() < 0.01),
        "{guide:?}, expected {target}"
    );
    assert!(
        !guide
            .iter()
            .any(|x| (*x - layout.viewport.tick_to_x(3840.)).abs() < 0.01),
        "{guide:?}"
    );
    assert_eq!(before.frame.cursor, CursorIcon::ResizeEw);
    assert_eq!(drag.frame.cursor, CursorIcon::ResizeEw);
    app.pointer_up(to);
    app.tick();
    let body = app.require_hit(arranger::ID_CLIP_BASE.child(id.0)).center();
    assert_eq!(app.hover_point(body).frame.cursor, CursorIcon::Grab);
    let selection = Point::new(body.x, body.y + 12.);
    assert_eq!(
        app.hover_point(selection).frame.cursor,
        CursorIcon::Crosshair
    );
}

#[test]
fn a_panned_viewport_border_is_not_the_clips_hidden_trim_handle() {
    use purloom_ui_core::CursorIcon;
    let dir = TempDir::new("trim_pan");
    let (mut app, id) = tone_editor(&dir, 443.);
    app.set_viewport(1920, 1080, 1.);
    let vm = &mut app.workbench_mut().vm;
    vm.visible_bars = 4;
    vm.arranger_origin_tick = 960.;
    app.tick();
    let r = app.require_hit(arranger::ID_CLIP_BASE.child(id.0));
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let original = layout
        .clip_rects
        .iter()
        .find(|(cid, _)| *cid == id.0)
        .unwrap()
        .1;
    assert!(original.x + 10. < r.x, "{original:?} {r:?}");
    let p = Point::new(r.x + 2., r.center().y);
    let step = app.hover_point(p);
    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .unwrap_or_default();
    assert!(!hint.is_empty() && !hint.contains("边缘"), "{hint:?}");
    assert_eq!(step.frame.cursor, CursorIcon::Grab);
    let to = Point::new(p.x + 16., p.y);
    app.drag_from_to(p, to, Modifiers::default());
    app.tick();
    let clip = app.studio().project().clips()[&id];
    assert!(clip.start > Tick::ZERO, "{clip:?}");
    assert_eq!((clip.source_offset, clip.source_frames), (0, 96000));
}

#[test]
fn range_and_slice_tools_never_advertise_an_edge_trim() {
    use purloom_ui_core::CursorIcon;
    let dir = TempDir::new("trim_range");
    let (mut app, id) = tone_editor(&dir, 443.);
    let (from, _) = edge(&mut app, id, true, 0.25);
    for (tool, label) in [
        (arranger::ID_TOOL_RANGE, "时间选区"),
        (arranger::ID_TOOL_SLICE, "切片"),
    ] {
        app.click_widget(tool);
        let cursor = app.hover_point(from).frame.cursor;
        let hint = app
            .workbench()
            .workspace
            .hover_hint
            .as_deref()
            .unwrap_or_default();
        assert!(
            hint.contains(label) && !hint.contains("裁剪"),
            "{label} {hint:?}"
        );
        assert_eq!(cursor, CursorIcon::Crosshair);
    }
}

fn loop_brace(app: &mut SilentE2eApp, id: ClipId) -> (Point, Point) {
    app.set_viewport(1920, 1080, 1.);
    app.tick();
    let r = app.require_hit(arranger::ID_CLIP_BASE.child(id.0));
    assert!(r.width > 32., "{r:?}");
    let p = Point::new(r.center().x, r.y + 2.);
    (p, Point::new(p.x + r.width * 0.25, p.y))
}

#[test]
fn a_short_arranger_loop_drags_from_its_actual_length_and_renders_at_the_preview_period() {
    let dir = TempDir::new("arrangement_loop");
    let (mut app, id) = tone_editor(&dir, 443.);
    let mut mix = app.studio().clip_mix_props(id);
    mix.loop_enabled = true;
    mix.loop_length_ticks = Some(Tick(120));
    assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
    let before = app.studio().history().undo_len();
    let (p, q) = loop_brace(&mut app, id);
    app.drag_hold_from_to(
        p,
        q,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    app.tick();
    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .unwrap_or_default();
    assert!(hint.contains("216 tk"), "{hint:?}");
    assert_eq!(app.studio().clip_mix_props(id), mix);
    app.pointer_up(q);
    app.tick();
    let next = app.studio().clip_mix_props(id);
    assert!(next.loop_enabled);
    assert_eq!(next.loop_length_ticks, Some(Tick(216)));
    assert_eq!(app.studio().history().undo_len(), before + 1);
    let pcm = render(&app);
    let period = 5400 * 2;
    let block = &pcm[period..2 * period];
    assert!(block.iter().any(|s| s.abs() > 0.04));
    assert!(block
        .iter()
        .zip(&pcm[2 * period..3 * period])
        .all(|(a, b)| (a - b).abs() < 1e-6));
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().clip_mix_props(id), mix);
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(app.studio().clip_mix_props(id), next);
}

#[test]
fn outward_motion_at_full_length_cannot_explicitly_pin_an_automatic_loop() {
    let dir = TempDir::new("arrangement_loop_limit");
    let (mut app, id) = tone_editor(&dir, 443.);
    let mut mix = app.studio().clip_mix_props(id);
    mix.loop_enabled = true;
    mix.loop_length_ticks = None;
    assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
    let before = app.studio().edits();
    let (p, q) = loop_brace(&mut app, id);
    app.drag_from_to(p, q, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().clip_mix_props(id), mix);
    assert_eq!(app.studio().edits(), before);
}

#[test]
fn escaping_a_loop_on_the_timeline_preserves_automatic_follow_and_the_redo_stack() {
    let dir = TempDir::new("arrangement_loop_escape");
    let (mut app, id) = tone_editor(&dir, 443.);
    let initial = app.studio().clip_mix_props(id);
    let mut mix = initial;
    mix.gain_db = -4.;
    assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
    app.dispatch(&[V2Action::Undo]);
    let before = app.studio().edits();
    let (p, q) = loop_brace(&mut app, id);
    let q = Point::new(p.x - (q.x - p.x), p.y);
    app.drag_hold_from_to(p, q, Modifiers::default());
    app.tick();
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(q);
    app.tick();
    assert_eq!(app.studio().clip_mix_props(id), initial);
    assert_eq!(app.studio().edits(), before);
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(app.studio().clip_mix_props(id), mix);
}

#[test]
fn midi_header_and_corners_move_notes_instead_of_editing_inaudible_audio_properties() {
    use purloom_features::ClipKindVm;
    use purloom_ui_core::CursorIcon;
    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.);
    let original = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Midi)
        .unwrap()
        .clone();
    let id = ClipId(original.id);
    app.dispatch(&[
        V2Action::SelectTrack(original.track_id),
        V2Action::SelectClip(id.0),
    ]);
    {
        let vm = &mut app.workbench_mut().vm;
        vm.visible_bars = 4;
        vm.arranger_origin_tick = original.start_tick;
        vm.follow_playhead = false;
    }
    app.tick();
    let r = app.require_hit(arranger::ID_CLIP_BASE.child(id.0));
    assert!(r.width > 42., "{r:?}");
    let initial = app.studio().clip_mix_props(id);
    for p in [
        Point::new(r.center().x, r.y + 2.),
        Point::new(r.x + 10., r.y + 18.),
        Point::new(r.right() - 10., r.y + 18.),
    ] {
        let hover = app.hover_point(p);
        let hint = app
            .workbench()
            .workspace
            .hover_hint
            .as_deref()
            .unwrap_or_default();
        assert!(
            hint.contains("MIDI") && !hint.contains("淡入") && !hint.contains("循环"),
            "{p:?} {hint:?}"
        );
        assert_eq!(hover.frame.cursor, CursorIcon::Grab);
    }
    let p = Point::new(r.center().x, r.y + 2.);
    app.drag_from_to(p, Point::new(p.x + 42., p.y), Modifiers::default());
    app.tick();
    let now = app.vm().clips.iter().find(|c| c.id == id.0).unwrap();
    assert!(now.start_tick > original.start_tick);
    assert_eq!(app.studio().clip_mix_props(id), initial);
}

#[test]
fn loop_uses_a_fixed_frame_period_across_tempo_changes_after_release() {
    use purloom_core::{Command, Tempo, TempoMap};
    let dir = TempDir::new("loop_tempo");
    let (mut app, id) = tone_editor(&dir, 443.);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(960), Tempo::from_bpm(60).unwrap())],
    )
    .unwrap();
    assert!(
        app.studio_mut()
            .commit(Command::SetTempoMap { tempo_map })
            .changed
    );
    app.tick();
    app.workbench_mut().vm.visible_bars = 4;
    let (p, q) = loop_brace(&mut app, id);
    let q = Point::new(p.x - (q.x - p.x) * 2.4, p.y);
    let before = app.studio().history().undo_len();
    app.drag_from_to(p, q, Modifiers::default());
    app.tick();
    let mix = app.studio().clip_mix_props(id);
    assert!(mix.loop_enabled);
    assert_eq!(mix.loop_length_ticks, Some(Tick(960)));
    assert_eq!(app.studio().history().undo_len(), before + 1);
    let pcm = render(&app);
    let period = 24_000 * 2;
    for k in 1..=3 {
        let block = &pcm[k * period + 512..(k + 1) * period - 512];
        assert!(block.iter().any(|s| s.abs() > 0.04));
        assert!(block
            .iter()
            .zip(&pcm[512..period - 512])
            .all(|(a, b)| (a - b).abs() < 1e-6));
    }
    app.dispatch(&[V2Action::Undo]);
    assert!(!app.studio().clip_mix_props(id).loop_enabled);
}

#[test]
fn dragging_a_midi_clip_across_a_meter_change_previews_the_dropped_bar() {
    use purloom_core::{Command, Meter, MeterMap};
    use purloom_features::ClipKindVm;
    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.);
    let meter_map = MeterMap::new(&[
        (Tick::ZERO, Meter::COMMON),
        (Tick(3840), Meter::new(3, 4).unwrap()),
        (Tick(6720), Meter::new(6, 8).unwrap()),
    ])
    .unwrap();
    assert!(
        app.studio_mut()
            .commit(Command::SetMeterMap { meter_map })
            .changed
    );
    app.tick();
    let c = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Midi && c.start_tick == 0.)
        .unwrap()
        .clone();
    app.dispatch(&[
        V2Action::SelectTrack(c.track_id),
        V2Action::SelectClip(c.id),
    ]);
    let vm = &mut app.workbench_mut().vm;
    vm.visible_bars = 8;
    vm.arranger_origin_tick = 0.;
    vm.follow_playhead = false;
    app.tick();
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let r = app.require_hit(arranger::ID_CLIP_BASE.child(c.id));
    let p = Point::new(r.x + 40., r.center().y);
    let q = Point::new(p.x + (layout.viewport.px_per_tick * 6720.) as f32, p.y);
    app.drag_hold_from_to(p, q, Modifiers::default());
    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .unwrap_or_default();
    assert!(hint.contains("3.1.1"), "{hint:?}");
    app.pointer_up(q);
    app.tick();
    let now = app.vm().clips.iter().find(|n| n.id == c.id).unwrap();
    assert_eq!(now.start_tick, 6720.);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(
        app.vm()
            .clips
            .iter()
            .find(|n| n.id == c.id)
            .unwrap()
            .start_tick,
        0.
    );
}

fn looping_edge_editor(dir: &TempDir) -> (SilentE2eApp, ClipId) {
    use purloom_audio_io::{encode_wav, Dither, OutputFormat};
    use purloom_core::{Command, EdgeFades};
    use purloom_features::TrackKindVm;
    use std::time::Duration;

    let folder = dir.child("edge-project");
    purloom_app::lifecycle::create_project(&folder).unwrap();
    let mut app = SilentE2eApp::open_folder(&folder).unwrap();
    let wav = dir.child("two-levels.wav");
    let mut samples = vec![-0.5; 96_000];
    samples[..12_000].fill(0.25);
    std::fs::write(
        &wav,
        encode_wav(&samples, 1, 48_000, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Audio,
        name: Some("Loop edge".into()),
    }]);
    let track = app.studio().project().tracks().last().unwrap().id;
    app.dispatch(&[
        V2Action::SelectTrack(track.0),
        V2Action::ImportAudio { files: vec![wav] },
    ]);
    assert!(app.pump_until(Duration::from_secs(5), |a| !a
        .studio()
        .project()
        .clips()
        .is_empty()));
    let id = *app.studio().project().clips().keys().next().unwrap();
    let mut mix = app.studio().clip_mix_props(id);
    mix.loop_enabled = true;
    mix.loop_length_ticks = Some(Tick(480));
    assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
    app.studio_mut().commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    app.tick();
    (app, id)
}

#[test]
fn looping_audio_refuses_a_left_crop_even_at_a_complete_cycle() {
    let dir = TempDir::new("trim_loop_origin");
    let (mut app, id) = looping_edge_editor(&dir);
    let original = app.studio().project().clips()[&id];
    let mix = app.studio().clip_mix_props(id);
    let before = render(&app);
    assert_eq!(before[2 * 27_000], 0.25);
    let edits = app.studio().edits();
    let undo = app.studio().history().undo_len();
    let (from, to) = edge(&mut app, id, true, 0.25);
    app.drag_hold_from_to(from, to, Modifiers::default());
    let hint = app.workbench().workspace.hover_hint.clone();
    app.pointer_up(to);
    app.tick();
    let after = render(&app);
    assert_eq!(
        after[2 * 27_000],
        0.25,
        "trim started playing a different source window"
    );
    assert_eq!(after, before);
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(app.studio().clip_mix_props(id), mix);
    assert_eq!(app.studio().edits(), edits);
    assert_eq!(app.studio().history().undo_len(), undo);
    assert!(hint.as_deref().is_some_and(|s| s.contains("关闭片段循环")));
    assert!(app
        .app()
        .notices()
        .iter()
        .any(|s| s.contains("关闭片段循环")));
}

#[test]
fn right_crop_of_a_forward_native_loop_keeps_its_original_pcm_phase() {
    let dir = TempDir::new("trim_loop_tail");
    let (mut app, id) = looping_edge_editor(&dir);
    let original = app.studio().project().clips()[&id];
    let mix = app.studio().clip_mix_props(id);
    let before = render(&app);
    let undo = app.studio().history().undo_len();
    let (from, to) = edge(&mut app, id, false, 0.25);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let clip = app.studio().project().clips()[&id];
    assert_eq!(
        (clip.start, clip.source_offset, clip.source_frames),
        (original.start, original.source_offset, 72_000)
    );
    assert_eq!(app.studio().clip_mix_props(id), mix);
    assert_eq!(app.studio().history().undo_len(), undo + 1);
    let after = render(&app);
    assert_eq!(&after[..144_000], &before[..144_000]);
    assert!(after[144_000..].iter().all(|s| s.abs() < 1e-6));
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips()[&id], original);
    assert_eq!(render(&app), before);
}

#[test]
fn releasing_a_held_edge_cannot_apply_after_its_source_mapping_changes() {
    use purloom_core::{ClipWarpSpec, Command, Tempo, TempoMap, WarpPin, WarpStretchMode};

    for change in ["reverse", "warp", "tempo"] {
        let dir = TempDir::new(change);
        let (mut app, id) = tone_editor(&dir, 443.);
        let original = app.studio().project().clips()[&id];
        let from_revision = app.studio().revision();
        let (from, to) = edge(&mut app, id, true, 0.25);
        app.drag_hold_from_to(from, to, Modifiers::default());
        let cmd = match change {
            "reverse" => {
                let mut props = app.studio().clip_mix_props(id);
                props.reverse = true;
                Command::SetClipMixProps {
                    clip: id,
                    props: Some(props),
                }
            }
            "warp" => Command::SetClipWarpSpec {
                clip: id,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::RePitch,
                    pins: vec![WarpPin {
                        source_frame: 18_000,
                        song_tick: Tick(960),
                        locked: false,
                    }],
                }),
            },
            _ => Command::SetTempoMap {
                tempo_map: TempoMap::new(Tempo::from_bpm(96).unwrap(), &[]).unwrap(),
            },
        };
        assert!(app.studio_mut().commit(cmd).changed, "{change}");
        assert_eq!(app.studio().project().clips()[&id], original);
        assert!(app.studio().revision() > from_revision);
        let undo = app.studio().history().undo_len();
        let edits = app.studio().edits();
        if change != "warp" {
            app.tick();
        }
        app.pointer_up(to);
        app.tick();
        assert_eq!(app.studio().project().clips()[&id], original, "{change}");
        assert_eq!(app.studio().history().undo_len(), undo, "{change}");
        assert_eq!(app.studio().edits(), edits, "{change}");
        assert!(
            app.app().notices().iter().any(|s| s.contains("请重新拖动")),
            "{change}"
        );
    }
}

fn pin_entire_source(app: &mut SilentE2eApp, clip: ClipId, end: i64) {
    use purloom_core::{ClipWarpSpec, Command, WarpPin, WarpStretchMode};
    let audio = app.studio().project().clips()[&clip];
    assert_eq!(
        (audio.start, audio.source_offset, audio.stretch_length),
        (Tick::ZERO, 0, None)
    );
    assert_eq!(audio.source_frames, 96_000);
    let warp = ClipWarpSpec {
        mode: WarpStretchMode::RePitch,
        pins: [(0, 0), (audio.source_frames as u64, end)]
            .into_iter()
            .map(|(source_frame, tick)| WarpPin {
                source_frame,
                song_tick: Tick(tick),
                locked: true,
            })
            .collect(),
    };
    let applied = app.studio_mut().commit(Command::SetClipWarpSpec {
        clip,
        warp: Some(warp),
    });
    assert!(applied.changed, "{:?}", applied.message);
    app.tick();
}

fn assert_rendered_end(app: &SilentE2eApp, end_frame: u64) {
    let pcm = render_project_offline(app.app().controller(), end_frame + 2_048);
    let end = end_frame as usize * 2;
    assert!(pcm[end - 4_096..end - 512].iter().any(|s| s.abs() > 0.05));
    assert!(pcm[end..].iter().all(|s| s.abs() <= 1e-6));
}

#[test]
fn pins_without_stretch_use_the_heard_end_for_display_and_longer_loop() {
    use purloom_core::{Command, Tempo, TempoMap};
    let dir = TempDir::new("pin-bounds-expanded");
    let (mut app, id) = tone_editor(&dir, 443.);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(1_920), Tempo::from_bpm(60).unwrap())],
    )
    .unwrap();
    assert!(
        app.studio_mut()
            .commit(Command::SetTempoMap { tempo_map })
            .changed
    );
    pin_entire_source(&mut app, id, 5_760);

    let project = app.studio().project();
    assert_eq!(project.clip_end(id), Some(Tick(2_880)));
    let clock = project.tempo_map().at_rate(48_000).unwrap();
    let heard_end = clock.ceil_tick_at(144_000);
    assert_eq!(heard_end, Tick(3_840));
    assert_rendered_end(&app, 144_000);
    assert_eq!(
        app.vm().selected_clip().unwrap().length_ticks,
        heard_end.0 as f64
    );

    let length = Tick(3_360);
    let period = clock.frame_at(length) as usize * 2;
    app.dispatch(&[V2Action::SetClipLoopLength {
        clip_id: id.0,
        length_ticks: Some(length.0),
        activate: true,
    }]);
    app.tick();
    let mix = app.studio().clip_mix_props(id);
    assert!(mix.loop_enabled);
    assert_eq!(mix.loop_length_ticks, Some(length));
    let looped = render_project_offline(app.app().controller(), 146_048);
    assert!(looped[2_048..4_096]
        .iter()
        .zip(&looped[period + 2_048..period + 4_096])
        .all(|(a, b)| (a - b).abs() <= 1e-5));
}

#[test]
fn shortened_pin_only_audio_rejects_a_loop_past_its_heard_end() {
    let dir = TempDir::new("pin-bounds-compressed");
    let (mut app, id) = tone_editor(&dir, 443.);
    pin_entire_source(&mut app, id, 2_880);
    assert_eq!(app.studio().project().clip_end(id), Some(Tick(3_840)));
    assert_rendered_end(&app, 72_000);

    let before = app.studio().edits();
    app.dispatch(&[V2Action::SetClipLoopLength {
        clip_id: id.0,
        length_ticks: Some(3_360),
        activate: true,
    }]);
    app.tick();
    assert_eq!(app.studio().edits(), before);
    assert!(!app.studio().clip_mix_props(id).loop_enabled);
    assert_eq!(app.vm().selected_clip().unwrap().length_ticks, 2_880.);
}
