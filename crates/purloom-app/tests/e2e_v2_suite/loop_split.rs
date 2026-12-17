use std::collections::BTreeMap;
use std::fs;

use crate::harness::{SilentE2eApp, TempDir};
use crate::phase2_loops::{render_project_at_rate, render_project_offline};
use purloom_app::studio::{Services, Studio};
use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
use purloom_core::{
    save_atomic, ClipId, ClipMixProps, Command, EdgeFadeMode, EdgeFades, Project, Tick, TrackId,
};
use purloom_engine::EXPORT_RATES;
use purloom_features::{V2Action, ViewMode};

use purloom_app::{PlaybackPort, PlaybackStatus};
pub(super) struct SimulatedOutput(pub(super) PlaybackStatus);
impl PlaybackPort for SimulatedOutput {
    fn play_from(&mut self, tick: Tick) {
        self.0.position = tick;
        self.0.playing = true;
    }
    fn stop(&mut self) -> Tick {
        self.0.playing = false;
        self.0.position
    }
    fn seek(&mut self, at: Tick) {
        self.0.position = at;
    }
    fn set_loop(&mut self, _: Option<purloom_core::LoopRange>) {}
    fn project_changed(&mut self, _: &Project, _: &purloom_core::ChangeSet) {}
    fn poll(&mut self) {}
    fn status(&mut self) -> PlaybackStatus {
        self.0.clone()
    }
    fn take_peaks(&mut self) -> [f32; 2] {
        [0.; 2]
    }
}

fn fixture(dir: &TempDir, rate: u32, reverse: bool, other: bool) -> (SilentE2eApp, ClipId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().into(),
        Services::headless(),
    );
    let _ = studio.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        mode: EdgeFadeMode::Always,
    }));
    let offset = if rate == 48000 { 137 } else { 0 };
    let period = (rate / 20) as usize;
    let src = dir.child("phrase.wav");
    let mut samples = vec![0.75; offset * 2];
    for n in 0..3 * period {
        let x = [0.5, -0.5, 0.25][n / period];
        samples.extend_from_slice(&[x, (n as f32 - period as f32) / 8192.]);
    }
    fs::write(
        &src,
        encode_wav(&samples, 2, rate, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let imported = import_wav_into(dir.path(), &src, studio.project()).unwrap();
    assert!(studio.commit(imported.add_asset()).changed);
    let asset = *studio.project().assets().keys().next().unwrap();
    let mut add = |name: &str| {
        let track = TrackId(
            studio
                .commit(Command::AddTrack { name: name.into() })
                .changes
                .created[0],
        );
        studio
            .create_audio_clip(
                track,
                asset,
                if rate == 48000 { Tick(0) } else { Tick(1) },
                offset as i64,
                (3 * period) as i64,
            )
            .unwrap()
    };
    if other {
        add("First");
    }
    let id = add("Loop");
    assert!(
        studio
            .set_clip_mix_props(
                id,
                Some(ClipMixProps {
                    reverse,
                    loop_enabled: true,
                    loop_length_ticks: Some(Tick(96)),
                    ..Default::default()
                })
            )
            .changed
    );
    save_atomic(studio.project(), dir.child("project.purloom")).unwrap();
    drop(studio);
    let mut app = SilentE2eApp::open_folder(dir.path()).unwrap();
    app.set_viewport(960, 600, 1.);
    app.workbench_mut().vm.view_mode = ViewMode::Arrange;
    app.dispatch(&[V2Action::SelectClip(id.0)]);
    (app, id)
}

fn pcm(app: &SilentE2eApp) -> Vec<f32> {
    render_project_offline(app.app().controller(), 18000)
}

#[test]
fn split_keeps_loop_phase_on_both_sides_after_move_reopen_and_undo() {
    for reverse in [false, true] {
        for cut in [96, 192, 216, 224] {
            let dir = TempDir::new("loop-split");
            let (mut app, id) = fixture(&dir, 48000, reverse, false);
            let orig = pcm(&app);
            let export = |a: &SilentE2eApp, r: u32| {
                render_project_at_rate(a.app().controller(), u64::from(r) * 3 / 8, r)
            };
            let exports = EXPORT_RATES.map(|r| export(&app, r));
            if reverse && cut == 216 {
                let p = app.studio().project();
                let clip = p.clips()[&id];
                let view = p.tempo_map().at_rate(88_200).unwrap();
                let tail = purloom_core::Clip {
                    start: Tick(cut),
                    source_frames: 1800,
                    ..clip
                };
                let span = purloom_engine::place_clip(&view, &tail, 48_000, 14_000).unwrap();
                assert_eq!(span.start + span.frames as i64, 13_229);
                assert_eq!(view.frame_at(Tick(288)), 13_230);
                assert_refusal(&mut app, V2Action::SplitSelectedAt(cut), "并轨");
                for (r, expected) in EXPORT_RATES.into_iter().zip(exports) {
                    assert!(export(&app, r) == expected);
                }
                continue;
            }
            assert_eq!(orig[0], 0.5);
            assert_eq!(&orig[..4800], &orig[4800..9600]);
            app.dispatch(&[V2Action::SplitSelectedAt(cut)]);
            assert_eq!(
                app.studio().project().clips().len(),
                2,
                "{cut} {:?}",
                app.app().last_error()
            );
            assert!(
                pcm(&app) == orig,
                "loop phase changed: {cut}, reverse={reverse}"
            );
            for (r, expected) in EXPORT_RATES.into_iter().zip(&exports) {
                assert!(
                    export(&app, r) == *expected,
                    "{cut}, reverse={reverse} changed the {r} Hz export"
                );
            }
            let right = *app
                .studio()
                .project()
                .clips()
                .values()
                .find(|c| c.id != id)
                .unwrap();
            assert_eq!(right.start, Tick(cut));
            assert!(
                app.studio_mut()
                    .commit(Command::MoveClip {
                        id: right.id,
                        track: right.track,
                        start: Tick(400)
                    })
                    .changed
            );
            let moved = pcm(&app);
            for (r, expected) in EXPORT_RATES.into_iter().zip(&exports) {
                let view = app.studio().project().tempo_map().at_rate(r).unwrap();
                let pos = |tick| 2 * view.frame_at(Tick(tick)) as usize;
                let after = export(&app, r);
                let part = &expected[pos(cut)..pos(288)];
                assert!(
                    after[pos(400)..pos(400) + part.len()] == *part,
                    "{cut}, reverse={reverse} moved at {r} Hz"
                );
            }
            let expect = &orig[50 * cut as usize..14400];
            assert!(
                moved[20000..20000 + expect.len()] == *expect,
                "wrong moved phase: {cut}, reverse={reverse}"
            );
            save_atomic(app.studio().project(), dir.child("project.purloom")).unwrap();
            let reopened = SilentE2eApp::open_folder(dir.path()).unwrap();
            assert!(pcm(&reopened) == moved);
            for action in [V2Action::Undo, V2Action::Undo, V2Action::Redo] {
                app.dispatch(&[action]);
                assert!(pcm(&app) == orig);
            }
            app.dispatch(&[V2Action::Redo]);
            assert!(pcm(&app) == moved);
        }
    }
}

fn assert_refusal(app: &mut SilentE2eApp, action: V2Action, reason: &str) {
    let orig = pcm(app);
    let p = app.studio().project().snapshot();
    let revision = app.studio().revision();
    let history = |a: &SilentE2eApp| {
        (
            a.studio().history().undo_len(),
            a.studio().history().redo_len(),
        )
    };
    let depth = history(app);
    app.dispatch(&[action]);
    assert_eq!(app.studio().project().clips(), p.clips());
    assert_eq!(app.studio().project().next_id(), p.next_id());
    assert_eq!(app.studio().revision(), revision);
    assert_eq!(history(app), depth);
    assert!(pcm(app) == orig);
    let toast = app
        .workbench()
        .active_toast()
        .expect("show why no clip was cut");
    assert!(
        toast.is_error && toast.message.contains(reason),
        "{toast:?}"
    );
    assert_eq!(app.app().last_error(), Some(toast.message.as_str()));
    let dismiss = purloom_ui_core::WidgetId::named("shell.toast.dismiss");
    let bounds = app.require_hit(dismiss);
    assert!(
        bounds.x >= 0.0 && bounds.y >= 0.0 && bounds.right() <= 960. && bounds.bottom() <= 600.,
        "{bounds:?}"
    );
    app.click_widget(dismiss);
    assert!(app.workbench().active_toast().is_none());
    assert_eq!(history(app), depth);
}

#[test]
fn crossing_the_loop_origin_refuses_the_entire_selection_before_mutation() {
    let dir = TempDir::new("loop-multi");
    let (mut app, id) = fixture(&dir, 48000, true, true);
    let members: Vec<_> = app.studio().project().clips().keys().map(|c| c.0).collect();
    assert_eq!(members.len(), 2);
    assert_eq!(members[1], id.0);
    assert!(
        app.studio_mut()
            .commit(Command::SetClipMixProps {
                clip: id,
                props: None
            })
            .changed
    );
    assert!(app.studio_mut().undo().changed);
    assert_eq!(app.studio().history().redo_len(), 1);
    app.dispatch(&[V2Action::SetPlayheadTick(24.)]);
    for action in [V2Action::SplitSelectedClip, V2Action::SplitSelectedAt(120)] {
        let vm = &mut app.workbench_mut().vm;
        vm.selected_clip_id = members[0];
        vm.selected_clip_ids = members.clone();
        assert_eq!(vm.effective_selected_clip_ids(), members);
        assert_refusal(&mut app, action, "循环边界");
    }
    app.dispatch(&[V2Action::SplitSelectedAt(96)]);
    assert_eq!(app.studio().project().clips().len(), 4);
    assert_eq!(app.studio().history().undo_len(), 1);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips().len(), 2);
}

#[test]
fn a_resampled_loop_must_not_borrow_a_sample_at_the_cut() {
    let dir = TempDir::new("loop-rate");
    let (mut app, _) = fixture(&dir, 44100, false, false);
    assert_refusal(&mut app, V2Action::SplitSelectedAt(217), "并轨");
}
#[test]
fn linked_nested_and_pitched_loops_do_not_split_other_material() {
    for reason in ["链接", "容器", "并轨"] {
        let dir = TempDir::new("loop-boundary");
        let (mut app, id) = fixture(&dir, 48000, false, false);
        let track = app.studio().project().clips()[&id].track;
        let op = match reason {
            "链接" => Command::DuplicateClipLinked {
                id,
                track,
                start: Tick(400),
            },
            "容器" => Command::NestClipsToContainer {
                track,
                children: vec![id],
            },
            _ => Command::SetClipMixProps {
                clip: id,
                props: Some(ClipMixProps {
                    pitch_semitones: 7.,
                    ..*app.studio().project().clip_mix_props(id).unwrap()
                }),
            },
        };
        assert!(app.studio_mut().commit(op).changed, "{reason}");
        app.dispatch(&[V2Action::SelectClip(id.0)]);
        assert_refusal(&mut app, V2Action::SplitSelectedAt(96), reason);
    }
}

#[test]
fn an_implicit_full_length_loop_still_splits_like_a_reversed_take() {
    let dir = TempDir::new("loop-implicit");
    let (mut app, id) = fixture(&dir, 48000, true, false);
    let props = ClipMixProps {
        loop_enabled: true,
        reverse: true,
        ..Default::default()
    };
    assert!(app.studio_mut().set_clip_mix_props(id, Some(props)).changed);
    let original = pcm(&app);
    app.dispatch(&[V2Action::SelectClip(id.0), V2Action::SplitSelectedAt(96)]);
    assert_eq!(app.studio().project().clips().len(), 2);
    assert!(pcm(&app) == original);
}

#[test]
fn split_checks_the_negotiated_output_rate_even_when_the_project_rate_did_not_change() {
    for reverse in [false, true] {
        for (action, range) in [
            (V2Action::SplitSelectedAt(224), false),
            (V2Action::SplitSelectedClip, false),
            (V2Action::SplitSelectedClip, true),
        ] {
            let dir = TempDir::new("loop-output");
            let (mut app, id) = fixture(&dir, 48000, reverse, false);
            let mut report = app.studio().audio().unwrap().clone();
            report.rate = Some(32000);
            app.studio_mut()
                .attach_playback(Box::new(SimulatedOutput(report.clone())));
            app.tick();
            assert_eq!(app.studio().audio().unwrap().rate, Some(32000));
            assert_eq!(app.studio().project().preferred_sample_rate(), 48000);
            let output =
                |a: &SilentE2eApp| render_project_at_rate(a.app().controller(), 5000, 32000);
            let orig = output(&app);
            app.dispatch(&[V2Action::SetPlayheadTick(224.)]);
            if range {
                let track = app.studio().project().clips()[&id].track;
                app.workbench_mut().arranger_range = Some((track.0, 96., 224.));
            }
            assert_refusal(&mut app, action, "并轨");
            assert!(orig == output(&app));
            app.workbench_mut().arranger_range = None;
            report.rate = Some(48000);
            app.studio_mut()
                .attach_playback(Box::new(SimulatedOutput(report)));
            app.tick();
            let full = pcm(&app);
            app.dispatch(&[V2Action::SelectClip(id.0), V2Action::SplitSelectedAt(224)]);
            assert_eq!(app.studio().project().clips().len(), 2);
            assert!(pcm(&app) == full);
        }
    }
}

fn aligned_pins(origin: u64, mode: purloom_core::WarpStretchMode) -> purloom_core::ClipWarpSpec {
    purloom_core::ClipWarpSpec {
        mode,
        pins: [
            (0, 0, true),
            (1_400, 48, false),
            (2_400, 96, true),
            (3_500, 170, true),
            (4_800, 192, false),
            (7_200, 288, true),
        ]
        .into_iter()
        .map(|(frame, tick, locked)| purloom_core::WarpPin {
            source_frame: origin + frame,
            song_tick: Tick(tick),
            locked,
        })
        .collect(),
    }
}

fn recorded_anchors(
    dir: &TempDir,
    origin: u64,
    start: i64,
    inactive: bool,
    other: bool,
) -> (SilentE2eApp, ClipId) {
    use purloom_core::WarpStretchMode;
    let (mut app, id) = fixture(dir, 48000, false, other);
    let clip = app.studio().project().clips()[&id];
    assert!(app.studio_mut().set_clip_mix_props(id, None).changed);
    assert!(
        app.studio_mut()
            .set_clip_warp_spec(id, Some(aligned_pins(origin, WarpStretchMode::RePitch)))
            .changed
    );
    if inactive {
        app.dispatch(&[V2Action::SetClipWarpMode {
            clip_id: id.0,
            mode: "关闭".into(),
        }]);
        assert_eq!(
            app.studio().clip_warp_spec(id),
            aligned_pins(origin, WarpStretchMode::Off)
        );
    }
    if start > 0 {
        assert!(
            app.studio_mut()
                .commit(Command::MoveClip {
                    id,
                    track: clip.track,
                    start: Tick(start)
                })
                .changed
        );
    }
    app.dispatch(&[V2Action::SelectClip(id.0)]);
    (app, id)
}

#[test]
fn dormant_split_reopens_with_the_same_mapping_as_a_cut_on_the_active_anchor() {
    use purloom_core::WarpStretchMode;
    for (origin, start) in [(0, 0), (137, 1)] {
        let dir = TempDir::new("dormant-split");
        let (mut app, id) = recorded_anchors(&dir, origin, start, true, false);
        let original = app.studio().clip_warp_spec(id);
        let before = app.studio().history().undo_len();
        let export = |a: &SilentE2eApp, r: u32| {
            render_project_at_rate(a.app().controller(), u64::from(r) * 3 / 8, r)
        };
        let dry = EXPORT_RATES.map(|r| export(&app, r));
        let at = V2Action::SplitSelectedAt(start + 96);
        let right = ClipId(app.studio().project().next_id());
        app.dispatch(std::slice::from_ref(&at));
        let assert_sides = |a: &SilentE2eApp| {
            assert_eq!(a.studio().project().clips().len(), 2);
            let mut canonical = aligned_pins(137, WarpStretchMode::Off);
            for pin in &mut canonical.pins {
                pin.song_tick.0 += start;
            }
            for (cid, expected) in [(id, &canonical.pins[..=2]), (right, &canonical.pins[2..])] {
                let spec = a.studio().clip_warp_spec(cid);
                assert_eq!(spec.mode, WarpStretchMode::Off);
                assert_eq!(spec.pins, expected);
                assert!(a.studio().project().clips()[&cid].stretch_length.is_none());
            }
        };
        assert_sides(&app);
        assert_eq!(app.studio().history().undo_len(), before + 1);
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(app.studio().project().clips().len(), 1);
        assert_eq!(app.studio().clip_warp_spec(id), original);
        app.dispatch(&[V2Action::Redo]);
        assert_sides(&app);
        save_atomic(app.studio().project(), dir.child("project.purloom")).unwrap();
        drop(app);
        let mut reopened = SilentE2eApp::open_folder(dir.path()).unwrap();
        assert_sides(&reopened);
        for (r, reference) in EXPORT_RATES.into_iter().zip(dry) {
            assert!(export(&reopened, r) == reference, "dry {r} Hz");
        }
        let live = TempDir::new("active-split");
        let (mut control, control_id) = recorded_anchors(&live, origin, start, false, false);
        assert_eq!(id, control_id);
        control.dispatch(&[at]);
        assert_eq!(control.studio().project().clips().len(), 2);
        for cid in [id, right] {
            reopened.dispatch(&[V2Action::SetClipWarpMode {
                clip_id: cid.0,
                mode: "重采样".into(),
            }]);
            assert_eq!(
                reopened.studio().clip_warp_spec(cid),
                control.studio().clip_warp_spec(cid)
            );
        }
        for r in EXPORT_RATES {
            let expected = export(&control, r);
            assert!(expected.iter().any(|v| v.abs() > 0.1));
            assert!(export(&reopened, r) == expected, "re-enabled {r} Hz");
        }
    }
}

#[test]
fn dormant_split_guard_covers_a_missing_and_an_out_of_phase_anchor_before_any_edit() {
    let dir = TempDir::new("dormant-multiple");
    let (mut app, id) = recorded_anchors(&dir, 137, 0, true, true);
    let members: Vec<_> = app.studio().project().clips().keys().map(|c| c.0).collect();
    assert_eq!(members.len(), 2);
    assert_eq!(members[1], id.0);
    assert!(app.studio_mut().set_clip_warp_spec(id, None).changed);
    assert!(app.studio_mut().undo().changed);
    assert_eq!(app.studio().history().redo_len(), 1);
    app.dispatch(&[V2Action::SetPlayheadTick(72.)]);
    let before = app.studio().project().snapshot();
    for action in [
        V2Action::SplitSelectedAt(170),
        V2Action::SplitSelectedAt(72),
        V2Action::SplitSelectedClip,
    ] {
        let vm = &mut app.workbench_mut().vm;
        vm.selected_clip_id = members[0];
        vm.selected_clip_ids = members.clone();
        assert_eq!(vm.effective_selected_clip_ids(), members);
        assert_refusal(&mut app, action, "Warp");
        assert_eq!(app.studio().project(), &before);
    }
}

#[test]
fn dormant_split_range_cannot_leave_a_single_good_cut_behind() {
    let dir = TempDir::new("dormant-range");
    let (mut app, id) = recorded_anchors(&dir, 0, 0, true, false);
    let track = app.studio().project().clips()[&id].track;
    let before = app.studio().project().snapshot();
    app.workbench_mut().arranger_range = Some((track.0, 72., 192.));
    assert_refusal(&mut app, V2Action::SplitSelectedClip, "Warp");
    assert_eq!(app.studio().project(), &before);
    assert_eq!(app.workbench().arranger_range, Some((track.0, 72., 192.)));
    let depth = app.studio().history().undo_len();
    app.workbench_mut().arranger_range = Some((track.0, 96., 192.));
    app.dispatch(&[V2Action::SplitSelectedClip]);
    let clips = app.studio().project().clips();
    assert_eq!(clips.len(), 3);
    for (&id, c) in clips {
        let spec = app.studio().clip_warp_spec(id);
        assert_eq!(spec.pins.first().unwrap().song_tick, c.start);
        assert_eq!(spec.pins.last().unwrap().song_tick, Tick(c.start.0 + 96));
        assert_eq!(spec.pins.first().unwrap().locked, c.start.0 != 192);
        assert_eq!(spec.pins.last().unwrap().locked, c.start.0 != 96);
    }
    assert_eq!(app.studio().history().undo_len(), depth + 1);
    let after = app.studio().project().snapshot();
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips(), before.clips());
    assert_eq!(
        app.studio().project().clip_warp_spec(id),
        before.clip_warp_spec(id)
    );
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(app.studio().project().clips(), after.clips());
    for cid in after.clips().keys() {
        assert_eq!(
            app.studio().project().clip_warp_spec(*cid),
            after.clip_warp_spec(*cid)
        );
    }
}

#[test]
fn dormant_split_checks_the_other_members_before_trimming_a_linked_source() {
    use purloom_core::{ClipCopyMode, LauncherSlot, WarpStretchMode};
    for launcher in [true, false] {
        let dir = TempDir::new("sibling-warp");
        let (mut app, id) = fixture(&dir, 48000, false, false);
        assert!(app.studio_mut().set_clip_mix_props(id, None).changed);
        let track = app.studio().project().clips()[&id].track;
        let linked = if launcher {
            app.studio_mut().copy_to_launcher_mode(
                id,
                LauncherSlot { track, scene: 0 },
                ClipCopyMode::Link,
            )
        } else {
            app.studio_mut().commit(Command::DuplicateClipLinked {
                id,
                track,
                start: Tick(400),
            })
        };
        assert!(linked.changed);
        let sibling = ClipId(linked.changes.created[0]);
        assert!(
            app.studio_mut()
                .set_clip_warp_spec(sibling, Some(aligned_pins(0, WarpStretchMode::Off)))
                .changed
        );
        assert!(app.studio().clip_warp_spec(id).pins.is_empty());
        let before = app.studio().project().snapshot();
        app.dispatch(&[V2Action::SelectClip(id.0), V2Action::SetPlayheadTick(96.)]);
        assert_refusal(&mut app, V2Action::SplitSelectedClip, "Warp");
        assert_eq!(app.studio().project(), &before);
        assert!(app.studio_mut().set_clip_warp_spec(sibling, None).changed);
        app.dispatch(&[V2Action::SelectClip(id.0), V2Action::SplitSelectedAt(96)]);
        assert_eq!(
            app.studio().project().clips().len(),
            before.clips().len() + 1
        );
    }
}

#[test]
fn dormant_split_rejects_a_cut_that_rounds_to_a_different_warp_speed() {
    use purloom_core::{ClipWarpSpec, WarpPin};
    for (start, cut, extra) in [(0, 48, false), (1, 32, true)] {
        let dir = TempDir::new("dormant-clock");
        let (mut app, id) = recorded_anchors(&dir, 0, start, true, false);
        let warp = ClipWarpSpec {
            pins: [(0, 0), (25 * cut, cut), (3500, 170), (7200, 288)]
                .into_iter()
                .map(|(f, t)| WarpPin {
                    source_frame: f as u64,
                    song_tick: Tick(t),
                    locked: true,
                })
                .collect(),
            ..Default::default()
        };
        assert!(app.studio_mut().set_clip_warp_spec(id, Some(warp)).changed);
        let before = app.studio().project().snapshot();
        let mut report = app.studio().audio().unwrap().clone();
        if extra {
            report.rate = Some(32000);
            app.studio_mut()
                .attach_playback(Box::new(SimulatedOutput(report.clone())));
            app.tick();
        }
        let cut = V2Action::SplitSelectedAt(start + cut);
        assert_refusal(&mut app, cut.clone(), "Warp");
        assert_eq!(app.studio().project(), &before);
        if extra {
            report.rate = Some(48000);
            app.studio_mut()
                .attach_playback(Box::new(SimulatedOutput(report)));
            app.tick();
            app.dispatch(&[V2Action::SelectClip(id.0), cut]);
            assert_eq!(app.studio().project().clips().len(), 2);
        }
    }
}

#[test]
fn dormant_split_cannot_introduce_a_fade_or_join_another_copy_at_the_cut() {
    for case in ["fade", "curve", "loop-length", "other-copy", "gain"] {
        let dir = TempDir::new("dormant-seam");
        let (mut app, id) = recorded_anchors(&dir, 0, 0, true, false);
        let c = app.studio().project().clips()[&id];
        assert!(
            app.studio_mut()
                .commit(Command::SetEdgeFades(EdgeFades::LEGACY))
                .changed
        );
        let mut mix = ClipMixProps::default();
        match case {
            "fade" => mix.fade_in_ticks = Tick(16),
            "curve" => mix.fade_in_curve = 0.8,
            "loop-length" => mix.loop_length_ticks = Some(Tick(96)),
            "other-copy" => {
                app.studio_mut()
                    .create_audio_clip(c.track, c.asset, Tick(96), c.source_offset + 2400, 100)
                    .unwrap();
            }
            _ => mix.gain_db = -6.,
        }
        if !mix.is_default() {
            assert!(app.studio_mut().set_clip_mix_props(id, Some(mix)).changed);
        }
        app.dispatch(&[V2Action::SelectClip(id.0)]);
        let cut = V2Action::SplitSelectedAt(96);
        if case == "gain" {
            let dry = pcm(&app);
            app.dispatch(&[cut]);
            assert_eq!(app.studio().project().clips().len(), 2);
            assert!(pcm(&app) == dry);
        } else {
            let before = app.studio().project().snapshot();
            assert_refusal(&mut app, cut, "Warp");
            assert_eq!(app.studio().project(), &before);
        }
    }
}

#[test]
fn dormant_split_range_copy_excludes_its_origin_but_not_a_neighbor_at_the_cut() {
    for competing in [false, true] {
        let dir = TempDir::new("dormant-copy");
        let (mut app, id) = recorded_anchors(&dir, 137, 0, true, false);
        let c = app.studio().project().clips()[&id];
        if competing {
            app.studio_mut()
                .create_audio_clip(c.track, c.asset, Tick(96), c.source_offset + 2400, 100)
                .unwrap();
        }
        let before = app.studio().project().snapshot();
        let depth = app.studio().history().undo_len();
        app.dispatch(&[V2Action::SelectClip(id.0)]);
        app.workbench_mut().arranger_range = Some((c.track.0, 96., 192.));
        if competing {
            assert_refusal(&mut app, V2Action::DuplicateSelectedClip, "Warp");
            assert_eq!(app.studio().project(), &before);
            continue;
        }
        app.dispatch(&[V2Action::DuplicateSelectedClip]);
        assert_eq!(
            app.studio().project().clips().len(),
            2,
            "{:?}",
            app.app().last_error()
        );
        assert_eq!(app.studio().project().clips()[&id], c);
        assert_eq!(
            app.studio().project().clip_warp_spec(id),
            before.clip_warp_spec(id)
        );
        let copy = *app
            .studio()
            .project()
            .clips()
            .values()
            .find(|v| v.id != id)
            .unwrap();
        assert_eq!(
            (copy.start, copy.source_offset, copy.source_frames),
            (Tick(192), 2537, 2400)
        );
        let spec = app.studio().clip_warp_spec(copy.id);
        assert_eq!(spec.mode, purloom_core::WarpStretchMode::Off);
        let pins: Vec<_> = spec
            .pins
            .iter()
            .map(|p| (p.song_tick.0, p.source_frame, p.locked))
            .collect();
        assert_eq!(
            pins,
            [(192, 2537, true), (266, 3637, true), (288, 4937, false)]
        );
        assert_eq!(app.studio().history().undo_len(), depth + 1);
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(app.studio().project().clips(), before.clips());
    }
}

#[test]
fn dormant_split_cannot_discard_a_partial_pin_span_or_retime_a_transformed_take() {
    use purloom_core::{Tempo, TempoMap};
    for case in [
        "first",
        "last",
        "reverse",
        "pitch",
        "loop",
        "warp-length",
        "tempo",
        "pool",
        "container",
    ] {
        let dir = TempDir::new("dormant-protection");
        let (mut app, id) = recorded_anchors(&dir, 0, 0, true, false);
        let c = app.studio().project().clips()[&id];
        let mut warp = app.studio().clip_warp_spec(id);
        let command = match case {
            "first" | "last" => {
                if case == "first" {
                    warp.pins.remove(0);
                } else {
                    warp.pins.pop();
                }
                Command::SetClipWarpSpec {
                    clip: id,
                    warp: Some(warp),
                }
            }
            "pool" => Command::DuplicateClipLinked {
                id,
                track: c.track,
                start: Tick(400),
            },
            "container" => Command::NestClipsToContainer {
                track: c.track,
                children: vec![id],
            },
            "warp-length" => Command::SetClipStretch {
                id,
                length: Some(Tick(288)),
            },
            "tempo" => Command::SetTempoMap {
                tempo_map: TempoMap::new(
                    Tempo::from_bpm(120).unwrap(),
                    &[(Tick(128), Tempo::from_bpm(90).unwrap())],
                )
                .unwrap(),
            },
            _ => Command::SetClipMixProps {
                clip: id,
                props: Some(ClipMixProps {
                    reverse: case == "reverse",
                    loop_enabled: case == "loop",
                    pitch_semitones: if case == "pitch" { 7. } else { 0. },
                    ..Default::default()
                }),
            },
        };
        assert!(app.studio_mut().commit(command).changed, "{case}");
        app.dispatch(&[V2Action::SelectClip(id.0)]);
        let before = app.studio().project().snapshot();
        assert_refusal(&mut app, V2Action::SplitSelectedAt(96), "Warp");
        assert_eq!(app.studio().project(), &before);
    }
}

fn edge_copy(app: &mut SilentE2eApp, id: ClipId, left: bool, at: i64) -> V2Action {
    app.tick();
    V2Action::TrimAudioEdge {
        source: app.studio().project().clips()[&id],
        scope: app.vm().audio_edge_scope,
        left,
        at_tick: at,
    }
}

fn crop_aligned(app: &mut SilentE2eApp, id: ClipId, left: bool, at: i64) {
    let action = edge_copy(app, id, left, at);
    let n = app.studio().history().undo_len();
    app.dispatch(&[action]);
    assert!(
        app.workbench().active_toast().is_none_or(|t| !t.is_error),
        "{:?}",
        app.app().last_error()
    );
    assert_eq!(app.studio().history().undo_len(), n + 1);
}

#[test]
fn dormant_crop_keeps_source_pins_outside_the_window_through_reopen_and_restore() {
    use purloom_core::WarpStretchMode;
    let render = |a: &SilentE2eApp, r: u32| {
        render_project_at_rate(a.app().controller(), u64::from(r) * 3 / 8, r)
    };
    let assert_pcm = |a: &SilentE2eApp, r: u32, b: &[f32]| {
        let x = render(a, r);
        assert_eq!(x.len(), b.len());
        assert!(b.iter().any(|x| x.abs() > 0.1));
        assert!(
            x.iter().zip(b).all(|(s, t)| s.to_bits() == t.to_bits()),
            "rate {r}"
        );
    };
    for (origin, start) in [(0, 0), (137, 1), (0, 47)] {
        let dir = TempDir::new("trim-off");
        let (mut a, id) = recorded_anchors(&dir, origin, start, true, false);
        let source = a.studio().project().clips()[&id];
        let old = a.studio().clip_warp_spec(id);
        let full = EXPORT_RATES.map(|r| render(&a, r));
        let mut canonical = aligned_pins(137, WarpStretchMode::Off);
        for p in &mut canonical.pins {
            p.song_tick.0 += start;
        }
        crop_aligned(&mut a, id, true, start + 96);
        assert_eq!(a.studio().clip_warp_spec(id), canonical);
        a.dispatch(&[V2Action::Undo]);
        assert_eq!(a.studio().project().clips()[&id], source);
        assert_eq!(a.studio().clip_warp_spec(id), old);
        a.dispatch(&[V2Action::Redo]);
        assert_eq!(a.studio().clip_warp_spec(id), canonical);
        crop_aligned(&mut a, id, false, start + 192);
        assert_eq!(a.studio().clip_warp_spec(id), canonical);
        let clipped = a.studio().project().clips()[&id];
        assert_eq!((clipped.source_offset, clipped.source_frames), (2537, 2400));
        assert_eq!(clipped.stretch_length, None);
        save_atomic(a.studio().project(), dir.child("project.purloom")).unwrap();
        drop(a);
        let mut reopened = SilentE2eApp::open_folder(dir.path()).unwrap();
        assert_eq!(reopened.studio().clip_warp_spec(id), canonical);
        let dry = TempDir::new("trim-plain");
        let (mut plain, j) = recorded_anchors(&dry, origin, start, true, false);
        assert!(plain.studio_mut().set_clip_warp_spec(j, None).changed);
        let v = TempDir::new("trim-on");
        let (mut control, k) = recorded_anchors(&v, origin, start, false, false);
        for (app, clip) in [(&mut plain, j), (&mut control, k)] {
            crop_aligned(app, clip, true, start + 96);
            crop_aligned(app, clip, false, start + 192);
        }
        for r in EXPORT_RATES {
            assert_pcm(&reopened, r, &render(&plain, r));
        }
        reopened.dispatch(&[V2Action::SetClipWarpMode {
            clip_id: id.0,
            mode: "重采样".into(),
        }]);
        for r in EXPORT_RATES {
            assert_pcm(&reopened, r, &render(&control, r));
        }
        reopened.dispatch(&[V2Action::Undo]);
        assert_eq!(reopened.studio().clip_warp_spec(id), canonical);
        crop_aligned(&mut reopened, id, false, start + 288);
        crop_aligned(&mut reopened, id, true, start);
        assert_eq!(reopened.studio().project().clips()[&id], source);
        assert_eq!(reopened.studio().clip_warp_spec(id), canonical);
        for (r, expected) in EXPORT_RATES.into_iter().zip(full) {
            assert_pcm(&reopened, r, &expected);
        }
        let reference = TempDir::new("trim-initial");
        let (live, _) = recorded_anchors(&reference, origin, start, false, false);
        reopened.dispatch(&[V2Action::SetClipWarpMode {
            clip_id: id.0,
            mode: "重采样".into(),
        }]);
        for r in EXPORT_RATES {
            assert_pcm(&reopened, r, &render(&live, r));
        }
    }
}

#[test]
fn dormant_crop_cannot_retarget_a_pin_or_erase_the_last_edge() {
    for (left, tick) in [
        (true, 48),
        (true, 170),
        (false, 56),
        (false, 170),
        (true, -4),
    ] {
        let d = TempDir::new("trim-unrepresentable");
        let (mut a, id) = recorded_anchors(&d, 0, 47, true, false);
        let e = edge_copy(&mut a, id, left, 47 + tick);
        let before = a.studio().project().snapshot();
        assert_refusal(&mut a, e, "Warp");
        assert_eq!(a.studio().project(), &before);
    }
}

#[test]
fn dormant_crop_protects_a_sibling_in_the_launcher() {
    use purloom_core::{ClipCopyMode, LauncherSlot, WarpStretchMode};
    let dir = TempDir::new("trim-brother");
    let (mut a, id) = fixture(&dir, 48000, false, false);
    assert!(a.studio_mut().set_clip_mix_props(id, None).changed);
    let track = a.studio().project().clips()[&id].track;
    let linked = a.studio_mut().copy_to_launcher_mode(
        id,
        LauncherSlot { track, scene: 0 },
        ClipCopyMode::Link,
    );
    assert!(linked.changed);
    let brother = ClipId(linked.changes.created[0]);
    assert!(
        a.studio_mut()
            .set_clip_warp_spec(brother, Some(aligned_pins(0, WarpStretchMode::Off)))
            .changed
    );
    let e = edge_copy(&mut a, id, true, 96);
    let before = a.studio().project().snapshot();
    assert_refusal(&mut a, e, "关联");
    assert_eq!(a.studio().project(), &before);
    assert!(a.studio_mut().set_clip_warp_spec(brother, None).changed);
    crop_aligned(&mut a, id, true, 96);
    assert_eq!(a.studio().project().clips()[&id].source_offset, 2537);
}

#[test]
fn dormant_crop_handles_the_active_unpinned_and_stretched_senders_in_a_link_pool() {
    use purloom_core::{ClipWarpSpec, WarpStretchMode};
    for kind in ["stretch", "active", "independent-after-detach"] {
        let dir = TempDir::new("linked-edge");
        let (mut a, id) = fixture(&dir, 48000, false, false);
        assert!(a.studio_mut().set_clip_mix_props(id, None).changed);
        let track = a.studio().project().clips()[&id].track;
        let linked = a.studio_mut().commit(Command::DuplicateClipLinked {
            id,
            track,
            start: Tick(400),
        });
        assert!(linked.changed);
        let peer = ClipId(linked.changes.created[0]);
        assert!(
            a.studio_mut()
                .set_clip_warp_spec(peer, Some(aligned_pins(0, WarpStretchMode::Off)))
                .changed
        );
        let set = match kind {
            "stretch" => Command::SetClipStretch {
                id,
                length: Some(Tick(576)),
            },
            "active" => Command::SetClipWarpSpec {
                clip: id,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::RePitch,
                    pins: vec![],
                }),
            },
            _ => Command::SetClipWarpSpec {
                clip: id,
                warp: Some(aligned_pins(0, WarpStretchMode::RePitch)),
            },
        };
        assert!(a.studio_mut().commit(set).changed);
        let e = edge_copy(&mut a, id, true, 96);
        let p = a.studio().project().snapshot();
        if kind == "independent-after-detach" {
            a.dispatch(&[e]);
            assert_eq!(a.studio().project().clips()[&id].source_offset, 2537);
            assert_eq!(a.studio().project().clips()[&peer], p.clips()[&peer]);
            assert_eq!(
                a.studio().project().clip_warp_spec(peer),
                p.clip_warp_spec(peer)
            );
        } else {
            assert_refusal(&mut a, e, "关联");
            assert_eq!(a.studio().project(), &p);
        }
    }
}

#[test]
fn dormant_crop_rejects_a_stored_song_origin_that_is_not_the_visible_edge() {
    use purloom_core::WarpStretchMode;
    let d = TempDir::new("trim-unrelated-song-tick");
    let (mut a, id) = recorded_anchors(&d, 0, 0, true, false);
    let mut w = aligned_pins(0, WarpStretchMode::Off);
    for pin in &mut w.pins {
        pin.song_tick.0 += 12;
    }
    assert!(a.studio_mut().set_clip_warp_spec(id, Some(w)).changed);
    let e = edge_copy(&mut a, id, false, 96);
    let before = a.studio().project().snapshot();
    assert_refusal(&mut a, e, "Warp");
    assert_eq!(a.studio().project(), &before);
}

#[test]
fn live_launcher_actions_move_local_warp_time_and_sounding_audio_through_history() {
    use purloom_core::{LauncherSlot, WarpStretchMode};
    let dir = TempDir::new("warp-via-launcher");
    let (mut app, id) = recorded_anchors(&dir, 137, 480, false, false);
    let track = app.studio().project().clips()[&id].track;
    let slot = LauncherSlot { scene: 2, track };
    let original =
        render_project_at_rate(app.app().controller(), 20_000, 48_000)[24_000..38_400].to_vec();
    let before = app.studio().history().undo_len();
    app.dispatch(&[V2Action::CopyClipToLauncher {
        clip_id: id.0,
        track_id: track.0,
        scene: slot.scene,
    }]);
    let staged = app.studio().project().launcher_slots()[&slot].id();
    let local = aligned_pins(137, WarpStretchMode::RePitch);
    assert_eq!(app.studio().project().clip_warp_spec(staged), Some(&local));
    let back = ClipId(app.studio().project().next_id());
    app.dispatch(&[V2Action::CopyLauncherSlotToArranger {
        slot_track_id: track.0,
        scene: slot.scene,
        dest_track_id: track.0,
        start_tick: 960.,
    }]);
    assert_eq!(app.studio().history().undo_len(), before + 2);
    let mut target = local.clone();
    for pin in &mut target.pins {
        pin.song_tick.0 += 960;
    }
    let verify = |app: &SilentE2eApp| {
        let project = app.studio().project();
        assert_eq!(project.clip_warp_spec(staged), Some(&local));
        assert_eq!(project.clip_warp_spec(back), Some(&target));
        let out = render_project_at_rate(app.app().controller(), 32_000, 48_000);
        assert_eq!(&out[48_000..48_000 + original.len()], &original);
        assert!(original.iter().any(|x| x.abs() > 0.1));
    };
    verify(&app);
    app.dispatch(&[V2Action::Undo]);
    assert!(app.studio().project().clip_warp_spec(back).is_none());
    app.dispatch(&[V2Action::Undo]);
    assert!(app.studio().project().launcher_slots().is_empty());
    assert!(app.studio().project().clip_warp_spec(staged).is_none());
    app.dispatch(&[V2Action::Redo]);
    app.dispatch(&[V2Action::Redo]);
    verify(&app);
    save_atomic(app.studio().project(), dir.child("project.purloom")).unwrap();
    drop(app);
    verify(&SilentE2eApp::open_folder(dir.path()).unwrap());
}
