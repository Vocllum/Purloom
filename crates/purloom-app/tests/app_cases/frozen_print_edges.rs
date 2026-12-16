use super::{add_print_reference, read_wav_f32, render_project_span, TempDir};
use purloom_app::studio::{FreezeOptions, Services, Studio};
use purloom_core::{
    save_atomic, ClipId, ClipMixProps, Command, EdgeFadeMode, EdgeFades, Project, Tick, TrackId,
    PPQ,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs};

fn fixture(temp: &TempDir, length_us: u32, mode: EdgeFadeMode) -> (Studio, TrackId, ClipId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    let _ = studio.commit(Command::SetEdgeFades(EdgeFades { length_us, mode }));
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Pulse".into(),
            })
            .changes
            .created[0],
    );
    let clip = add_print_reference(&mut studio, track, &temp.0);
    (studio, track, clip)
}

fn pcm(studio: &Studio, temp: &TempDir) -> Vec<f32> {
    render_project_span(studio.project(), &temp.0, 48_000, 0, 16_384)
}

#[test]
fn frozen_pcm_keeps_the_printed_edges_once_through_reopen_undo_and_thaw() {
    use EdgeFadeMode::{Always, OnDemand};
    for (us, mode, manual, muted, tail) in [
        (4_000, Always, false, false, 0.0),
        (4_000, Always, true, false, 0.0),
        (4_000, Always, false, true, 2.0),
        (0, Always, false, false, 0.0),
        (2_000, OnDemand, false, false, 0.0),
        (2_000, OnDemand, true, false, 0.0),
    ] {
        let temp = TempDir::new("freeze-edges");
        let (mut s, track, id) = fixture(&temp, us, mode);
        if manual {
            assert!(
                s.set_clip_mix_props(
                    id,
                    Some(ClipMixProps {
                        fade_in_ticks: Tick(16),
                        fade_out_ticks: Tick(24),
                        fade_in_curve: 0.42,
                        fade_out_curve: -0.2,
                        ..Default::default()
                    })
                )
                .changed
            );
        }
        if muted {
            let asset = s.project().clips()[&id].asset;
            let hidden = s
                .create_audio_clip(track, asset, Tick(PPQ), 0, 4096)
                .unwrap();
            assert!(
                s.set_clip_mix_props(
                    hidden,
                    Some(ClipMixProps {
                        muted: true,
                        ..Default::default()
                    })
                )
                .changed
            );
        }
        let expected = pcm(&s, &temp);
        assert!(expected[4096] > 0.1);
        let report = s
            .freeze_track(track, FreezeOptions::default().with_tail_seconds(tail))
            .unwrap();
        let (_, _, _, wav) = read_wav_f32(&temp.0.join(report.rel_path));
        assert!(wav[..8192] == expected[..8192]);
        assert!(
            pcm(&s, &temp) == expected,
            "{us} us {mode:?} manual={manual}, muted={muted}"
        );
        assert!(s.undo().changed);
        assert!(pcm(&s, &temp) == expected);
        assert!(s.redo().changed);
        save_atomic(s.project(), temp.0.join("project.purloom")).unwrap();
        let mut opened = Studio::open_folder(&temp.0, Services::headless()).unwrap();
        assert!(pcm(&opened, &temp) == expected);
        opened.unfreeze_track(track).unwrap();
        assert!(pcm(&opened, &temp) == expected);
    }
}

#[test]
fn stale_or_absent_provenance_preserves_legacy_sound_and_unfreeze() {
    let temp = TempDir::new("old-print");
    let (mut s, track, _) = fixture(&temp, 4_000, EdgeFadeMode::Always);
    let before = pcm(&s, &temp);
    let report = s
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let path = temp.0.join("project.purloom");
    save_atomic(s.project(), &path).unwrap();
    let project: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let panel = "/tracks/0/devices/0/inner/panels/0/blob";
    let tag = "printed_edge_source";
    let hash = &s.project().assets()[&report.asset_id].content_hash;
    assert_eq!(
        project.pointer(panel).unwrap()[tag]["content_hash"],
        hash.as_str()
    );
    assert_eq!(before[192], 0.0625);
    for (key, value) in [
        ("v", json!(2)),
        ("snapshot", json!(0)),
        ("track", json!(u64::MAX)),
        ("content_hash", json!("0".repeat(64))),
        ("", Value::Null),
    ] {
        let mut changed = project.clone();
        let blob = changed.pointer_mut(panel).unwrap().as_object_mut().unwrap();
        if key.is_empty() {
            blob.remove(tag);
        } else {
            blob.get_mut(tag).unwrap()[key] = value;
        }
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        let mut old = Studio::open_folder(&temp.0, Services::headless()).unwrap();
        assert_eq!(pcm(&old, &temp)[192], 0.03125, "{key}");
        save_atomic(old.project(), &path).unwrap();
        assert!(serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap() == changed);
        old.unfreeze_track(track).unwrap();
        assert!(pcm(&old, &temp) == before);
    }
}

#[test]
fn copied_or_edited_material_does_not_inherit_the_original_print_exception() {
    let temp = TempDir::new("changed-print");
    let (mut s, track, _) = fixture(&temp, 4000, EdgeFadeMode::Always);
    let id = s
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap()
        .clip_id;
    assert!(
        s.commit(Command::DuplicateAudioClip {
            id,
            track,
            start: Tick(400)
        })
        .changed
    );
    let copy = pcm(&s, &temp);
    assert_eq!(copy[20_192], 0.03125);
    assert_eq!(copy[192], 0.0625);
    assert!(s.undo().changed);
    for op in [
        Command::DuplicateClipLinked {
            id,
            track,
            start: Tick(400),
        },
        Command::TrimClip {
            id,
            start: Tick(0),
            source_offset: 0,
            source_frames: 4000,
        },
        Command::SetClipMixProps {
            clip: id,
            props: Some(ClipMixProps {
                loop_enabled: true,
                loop_length_ticks: Some(Tick(96)),
                ..Default::default()
            }),
        },
    ] {
        assert!(s.commit(op).changed);
        assert_eq!(pcm(&s, &temp)[192], 0.03125);
        assert!(s.undo().changed);
        assert_eq!(pcm(&s, &temp)[192], 0.0625);
    }
}

#[test]
fn nonzero_print_endpoints_keep_click_protection() {
    let temp = TempDir::new("print-protection");
    let (mut s, track, _) = fixture(&temp, 0, EdgeFadeMode::Always);
    s.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    assert_eq!(pcm(&s, &temp)[0], 0.125);
    assert!(
        s.commit(Command::SetEdgeFades(EdgeFades {
            length_us: 4000,
            mode: EdgeFadeMode::Always
        }))
        .changed
    );
    let protected = pcm(&s, &temp);
    assert_eq!(protected[0], 0.0);
    assert_eq!(protected[192], 0.0625);
}

fn bypass(track: TrackId, position: usize) -> Command {
    Command::AddDevice {
        track,
        position,
        kind: purloom_core::ModuleKind::new("purloom.gain").unwrap(),
        module_version: 1,
        enabled: false,
        params: BTreeMap::new(),
    }
}

fn assert_print_persists(s: &Studio, temp: &TempDir, expected: &[f32]) {
    let now = pcm(s, temp);
    assert_eq!(now[192], expected[192]);
    assert!(now == expected);
    save_atomic(s.project(), temp.0.join("project.purloom")).unwrap();
    let opened = Studio::open_folder(&temp.0, Services::headless()).unwrap();
    assert!(pcm(&opened, temp) == expected);
}

#[test]
fn adding_an_unrelated_bypassed_effect_does_not_change_the_print() {
    let temp = TempDir::new("print-pass");
    let (mut s, track, _) = fixture(&temp, 4_000, EdgeFadeMode::Always);
    let expected = pcm(&s, &temp);
    s.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.))
        .unwrap();
    for position in [1, 0] {
        assert!(s.commit(bypass(track, position)).changed);
        assert_print_persists(&s, &temp, &expected);
        assert!(s.undo().changed);
    }
}

#[test]
fn a_bypassed_effect_moving_to_another_track_does_not_change_the_print() {
    let temp = TempDir::new("print-move-bypass");
    let (mut s, track, _) = fixture(&temp, 4_000, EdgeFadeMode::Always);
    let other = super::add_neighbor(&mut s);
    let id = purloom_core::DeviceId(s.commit(bypass(track, 0)).changes.created[0]);
    let expected = pcm(&s, &temp);
    s.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.))
        .unwrap();
    assert_print_persists(&s, &temp, &expected);
    assert!(
        s.commit(Command::MoveDevice {
            id,
            track: other,
            position: 0
        })
        .changed
    );
    assert_print_persists(&s, &temp, &expected);
    s.unfreeze_track(track).unwrap();
    assert!(pcm(&s, &temp) == expected);
}

#[test]
fn unrelated_inactive_take_does_not_change_the_print() {
    let temp = TempDir::new("print-take");
    let (mut s, track, original) = fixture(&temp, 4_000, EdgeFadeMode::Always);
    let asset = s.project().clips()[&original].asset;
    let expected = pcm(&s, &temp);
    s.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.))
        .unwrap();
    let other = s
        .create_audio_clip(track, asset, Tick(1000), 0, 4096)
        .unwrap();
    let added = s.commit(Command::AddTakeLane {
        track,
        name: "Far take".into(),
    });
    assert!(added.changed);
    let id = purloom_core::LaneId(added.changes.created[0]);
    assert!(
        s.commit(Command::SetTakeLaneSourceClip {
            id,
            source_clip: Some(other)
        })
        .changed
    );
    assert_print_persists(&s, &temp, &expected);
    assert!(s.undo().changed);
    assert!(pcm(&s, &temp) == expected);
}

#[test]
fn incomplete_source_geometry_cannot_claim_a_recognized_frozen_take() {
    let temp = TempDir::new("incomplete-print");
    let (mut s, track, _) = fixture(&temp, 4_000, EdgeFadeMode::Always);
    s.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.))
        .unwrap();
    let path = temp.0.join("project.purloom");
    save_atomic(s.project(), &path).unwrap();
    let mut malformed: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let item = malformed
        .pointer_mut("/tracks/0/devices/0/inner/panels/0/blob/original_audio_clips/0")
        .unwrap();
    assert!(item
        .as_object_mut()
        .unwrap()
        .remove("source_offset")
        .is_some());
    fs::write(&path, serde_json::to_vec(&malformed).unwrap()).unwrap();
    let open = Studio::open_folder(&temp.0, Services::headless()).unwrap();
    assert!(!open.is_track_frozen(track));
    assert_eq!(pcm(&open, &temp)[192], 0.03125);
}
