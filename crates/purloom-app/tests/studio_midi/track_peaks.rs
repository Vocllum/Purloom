use std::collections::BTreeMap;

use purloom_app::lifecycle::PROJECT_FILE;
use purloom_app::{AppAction, Applied, BackendEvent, PlaybackState};
use purloom_core::{Command, LanePoint, LauncherSlot, Shape, Target, Tick, TrackId, TrackMix};

use crate::playback_sim::{Scene, SECOND};
use crate::route_support::add_gain;
use crate::studio_e2e_support::{gestures::ctx, Session};

use super::{arm, commit, hit, pan, peak, two_synths, RATE};

fn snapshot(song: &Session) -> BTreeMap<TrackId, [f32; 2]> {
    song.studio.track_peaks().into_iter().collect()
}

fn rendered_peaks(song: &Session, frames: usize) -> [f32; 2] {
    let output = song.device().render(frames);
    [peak(&output, 0), peak(&output, 1)]
}

fn set_mix(song: &mut Session, track: TrackId, mix: TrackMix) {
    commit(&mut song.studio, Command::SetTrackMix { id: track, mix });
}

fn set_playing(song: &mut Session) {
    assert_eq!(
        song.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    song.device().render(512);
    song.poll();
}

fn wait_for_plan(song: &mut Session) {
    song.device().advance(60 * super::MS);
    song.until_audio("the edited plan is queued", |status| !status.compiling);
}

#[test]
fn stereo_peaks_follow_the_actual_mix_and_stable_ids_across_edits() {
    let mut scene = Scene::new("stereo-peaks");
    let (left, left_clip) = scene.audible("left", RATE);
    let (right, _) = scene.audible("right", RATE);
    let left_mix = TrackMix {
        gain: 0.5,
        pan: -1.0,
        ..TrackMix::default()
    };
    scene.run(Command::SetTrackMix {
        id: left,
        mix: left_mix,
    });
    scene.run(pan(right, 1.0));
    scene.run(add_gain(left, 0, 0.75));
    scene
        .project
        .save_atomic(scene.dir.join(PROJECT_FILE))
        .unwrap();
    let mut song = Session::open(&scene.dir, "stereo-peaks", RATE, None);
    assert!(snapshot(&song).is_empty());
    song.settle();
    assert_eq!(
        snapshot(&song),
        [(left, [0.0; 2]), (right, [0.0; 2])].into()
    );

    set_playing(&mut song);
    let [l, r] = rendered_peaks(&song, 1_024);
    assert_eq!(
        snapshot(&song),
        [(left, [l, 0.0]), (right, [0.0, r])].into()
    );
    assert!((l - 0.25 * 0.5 * 10.0_f32.powf(-12.0 / 20.0)).abs() < 1e-6);
    assert_eq!(r, 0.25);
    assert_eq!(song.studio.take_peaks(), [l, r]);
    assert_eq!(song.studio.take_peaks(), [0.0; 2]);
    assert_eq!(snapshot(&song)[&left], [l, 0.0]);

    let muted = TrackMix {
        mute: true,
        ..left_mix
    };
    set_mix(&mut song, left, muted);
    wait_for_plan(&mut song);
    let fade = rendered_peaks(&song, 64);
    assert!(fade[0] > 0.0 && fade[0] < l);
    assert_eq!(snapshot(&song)[&left], [fade[0], 0.0]);
    song.settle();
    assert_eq!(rendered_peaks(&song, 512), [0.0, r]);
    assert_eq!(snapshot(&song)[&left], [0.0; 2]);

    set_mix(
        &mut song,
        left,
        TrackMix {
            solo: true,
            ..muted
        },
    );
    song.settle();
    assert_eq!(rendered_peaks(&song, 512), [l, 0.0]);
    assert_eq!(
        snapshot(&song),
        [(left, [l, 0.0]), (right, [0.0; 2])].into()
    );

    commit(
        &mut song.studio,
        Command::Batch(vec![
            Command::SetTrackMix {
                id: left,
                mix: muted,
            },
            Command::AddLane {
                target: Target::Gain(right),
                points: vec![
                    LanePoint {
                        tick: Tick(0),
                        value: 0.5,
                        shape: Shape::Hold,
                    },
                    LanePoint {
                        tick: Tick(240),
                        value: 0.75,
                        shape: Shape::Hold,
                    },
                ],
            },
            Command::AddLane {
                target: Target::Pan(right),
                points: vec![LanePoint {
                    tick: Tick(0),
                    value: -1.0,
                    shape: Shape::Hold,
                }],
            },
            Command::MoveTrack {
                id: right,
                position: 0,
            },
        ]),
    );
    wait_for_plan(&mut song);
    assert!(snapshot(&song).is_empty());
    assert_eq!(song.studio.project().tracks()[0].id, right);
    let first = rendered_peaks(&song, 1);
    let current = snapshot(&song);
    assert!(first[0] > 0.0 && current[&left][0] > current[&right][0]);
    assert_eq!([first[1], current[&left][1], current[&right][1]], [0.0; 3]);
    assert_eq!(rendered_peaks(&song, 1_024)[1], 0.0);
    let right_clip_left_peak = 0.2475;
    let before_step = [right_clip_left_peak * 0.5, 0.0];
    let after_step = [right_clip_left_peak * 0.75, 0.0];
    assert_eq!(rendered_peaks(&song, 512), before_step);
    assert_eq!(
        snapshot(&song),
        [(left, [0.0; 2]), (right, before_step)].into()
    );
    rendered_peaks(&song, 1_024);
    assert_eq!(rendered_peaks(&song, 512), after_step);
    assert_eq!(snapshot(&song)[&right], after_step);

    commit(
        &mut song.studio,
        Command::Batch(vec![
            Command::RemoveClip { id: left_clip },
            Command::RemoveTrack { id: left },
        ]),
    );
    assert_eq!(snapshot(&song), [(right, after_step)].into());
    song.settle();
    assert_eq!(snapshot(&song), [(right, after_step)].into());
    set_playing(&mut song);
    assert!(!song.status().playing);
    assert_eq!(rendered_peaks(&song, 512), [0.0; 2]);
    assert_eq!(snapshot(&song), [(right, [0.0; 2])].into());
}

#[test]
fn launcher_peaks_follow_its_source_and_disappear_during_rebuild_and_fault() {
    let mut scene = Scene::new("launcher-peaks");
    let (left, clip) = scene.audible("left", RATE);
    let (right, _) = scene.audible("right", RATE);
    let slot = LauncherSlot {
        track: left,
        scene: 0,
    };
    scene.run(Command::CopyToLauncher { clip, slot });
    scene.move_clip((left, clip), 960);
    scene.run(pan(left, -1.0));
    scene.run(pan(right, 1.0));
    scene
        .project
        .save_atomic(scene.dir.join(PROJECT_FILE))
        .unwrap();
    let mut song = Session::open(&scene.dir, "launcher-peaks", RATE, None);
    song.settle();
    assert_eq!(song.studio.launch_clip(slot), Applied::default());
    let [l, r] = rendered_peaks(&song, 1_024);
    assert!(l > 0.0 && r > 0.0);
    assert_eq!(
        snapshot(&song),
        [(left, [l, 0.0]), (right, [0.0, r])].into()
    );
    assert_eq!(song.studio.return_to_arranger(left), Applied::default());
    assert_eq!(rendered_peaks(&song, 512), [0.0, r]);
    assert_eq!(snapshot(&song)[&left], [0.0; 2]);

    let device = song.device();
    device.sim.set_rate(44_100);
    device.sim.emit(BackendEvent::Lost);
    song.poll();
    assert_eq!(song.status().state, PlaybackState::Rebuilding);
    assert!(snapshot(&song).is_empty());
    device.advance(SECOND);
    song.until_audio("the device has reopened", |status| {
        status.state == PlaybackState::Running
    });
    assert_eq!(song.status().rate, Some(44_100));
    assert!(snapshot(&song).is_empty());
    rendered_peaks(&song, 512);
    assert_eq!(snapshot(&song).len(), 2);
    device.sim.render_wrong_sample_type();
    assert!(snapshot(&song).is_empty());
}

#[test]
fn an_armed_track_can_show_actual_midi_peaks_with_transport_stopped() {
    let (mut song, left, right) = two_synths("stopped-monitor-peaks");
    song.settle();
    arm(&mut song.studio, Some(left));
    let output = hit(&song.device());
    let [l, r] = [0, 1].map(|side| peak(&output, side));
    assert!(l > 0.0);
    assert_eq!(r, 0.0);
    assert!(!song.status().playing);
    assert_eq!(
        snapshot(&song),
        [(left, [l, 0.0]), (right, [0.0; 2])].into()
    );
}
