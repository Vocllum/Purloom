use purloom_app::studio::{Request, Services, Studio};
use purloom_app::PlaybackPort;
use purloom_core::{ClipId, Command, Note, Tick, TrackMix};

use super::{equals, note, synth_track, Lab, Scene};

#[test]
fn a_studio_cross_track_move_releases_the_old_voice_and_plays_only_on_the_destination() {
    let mut scene = Scene::new("studio-move-note-clip");
    let source = synth_track(
        &mut scene,
        "Left",
        0.1,
        &[note(0, 1_000, 60), note(720, 120, 65)],
    );
    let destination = synth_track(&mut scene, "Right", 0.1, &[note(1_500, 200, 69)]);
    for (index, (id, pan)) in [(source.0, -1.0), (destination.0, 1.0)]
        .into_iter()
        .enumerate()
    {
        let mix = TrackMix {
            pan,
            ..scene.project.tracks()[index].mix
        };
        scene.run(Command::SetTrackMix { id, mix });
    }
    let mut lab = Lab::from_scene(scene, [source, destination]);
    lab.live.borrow_mut().play_from(Tick(0));
    lab.render(2_048);

    let channel_silent = |samples: &[u32], channel| {
        samples
            .chunks_exact(2)
            .all(|frame: &[u32]| f32::from_bits(frame[channel]) == 0.0)
    };
    assert!(!channel_silent(&lab.heard, 0));
    assert!(channel_silent(&lab.heard, 1));

    let clip = destination.2;
    let row = lab.studio.project().note_clip(clip).unwrap().notes()[0];
    assert!(
        lab.studio
            .commit(Command::EditNotes {
                clip,
                notes: vec![Note {
                    start: Tick(1_400),
                    ..row
                }],
            })
            .changed
    );
    let before = lab.studio.project().snapshot();
    let original = before.note_clip(source.2).unwrap();
    let stats = lab.stats();
    assert!(stats.requests > 0);
    let applied = lab.studio.commit(Command::MoveNoteClipTo {
        id: original.id,
        track: destination.0,
        start: Tick(1_200),
    });
    assert!(applied.changed && applied.changes.created.is_empty());
    assert_eq!(applied.changes.notes, [original.id].into());
    let moved = lab.studio.project().note_clip(original.id).unwrap();
    assert_eq!(
        (moved.track, moved.start, moved.length),
        (destination.0, Tick(1_200), original.length)
    );
    assert_eq!(moved.notes(), original.notes());

    let live = lab.live.clone();
    lab.until(|_| live.borrow().stats().counters.table_dropped > stats.counters.table_dropped);
    assert_eq!(lab.stats().requests, stats.requests);
    assert_eq!(lab.stats().counters.event_swaps, stats.counters.event_swaps);

    lab.settle();
    let after = lab.stats();
    assert_eq!(after.requests, stats.requests + 1);
    assert_eq!(after.table_fallbacks, stats.table_fallbacks + 1);
    assert_eq!(after.counters.swaps, stats.counters.swaps + 1);
    assert_eq!(after.counters.event_swaps, stats.counters.event_swaps);
    lab.render(72_000 - lab.frame());
    assert!(channel_silent(&lab.heard[16_000 * 2..], 0));
    assert!(!channel_silent(&lab.heard[30_000 * 2..34_900 * 2], 1));
    equals(&lab.heard, &lab.model(), 16_000);

    let after_move = lab.studio.project().snapshot();
    assert_eq!(lab.studio.undo().changes, applied.changes);
    assert_eq!(lab.studio.project(), &before);
    assert_eq!(lab.studio.redo().changes, applied.changes);
    assert_eq!(lab.studio.project(), &after_move);
    assert_eq!(lab.stats().table_fallbacks, after.table_fallbacks + 2);

    lab.studio.request(Request::Save);
    for tick in 0..2_000_000 {
        lab.studio.poll(f64::from(tick) / 60.0);
        if !lab.studio.is_dirty() {
            break;
        }
        std::thread::yield_now();
    }
    assert!(!lab.studio.is_dirty());
    let reopened = Studio::open_folder(&lab.scene.dir, Services::headless()).unwrap();
    assert_eq!(reopened.project(), &after_move);
}

#[test]
fn a_studio_note_edit_updates_one_playing_table_and_leaves_other_rows_intact() {
    let mut scene = Scene::new("studio-edit-note");
    let source = synth_track(
        &mut scene,
        "A",
        0.1,
        &[note(0, 100, 60), note(900, 240, 69), note(1_600, 240, 60)],
    );
    let other = synth_track(&mut scene, "B", 0.1, &[note(40, 100, 64)]);
    let mut lab = Lab::from_scene(scene, [source, other]);
    let clip = source.2;
    lab.live.borrow_mut().play_from(Tick(0));
    lab.render(8_192);

    let before = lab.studio.project().snapshot();
    let original = before.note_clip(clip).unwrap().notes();
    let edited = Note {
        id: original[1].id,
        start: Tick(1_900),
        length: Tick(320),
        key: 72,
        velocity: 57,
    };
    let stats = lab.stats();
    let applied = lab.studio.commit(Command::EditNotes {
        clip,
        notes: vec![edited],
    });
    assert!(applied.changed && applied.changes.created.is_empty());
    assert_eq!(applied.changes.notes, [clip].into());
    assert_eq!(
        lab.studio.project().note_clip(clip).unwrap().notes(),
        [original[0], original[2], edited]
    );
    lab.settle();
    let after = lab.stats();
    assert_eq!(after.counters.event_swaps, stats.counters.event_swaps + 1);
    assert_eq!(after.requests, stats.requests);
    lab.render(70_000 - lab.frame());
    equals(&lab.heard, &lab.model(), 16_000);
    let unedited = super::offline_at(&before, &lab.scene.dir, super::RATE);
    super::route_support::differs(&lab.heard, &unedited, 16_000);

    let after_edit = lab.studio.project().snapshot();
    assert_eq!(lab.studio.undo().changes, applied.changes);
    assert_eq!(lab.studio.project(), &before);
    assert_eq!(lab.studio.redo().changes, applied.changes);
    assert_eq!(lab.studio.project(), &after_edit);
}

#[test]
fn duplicating_a_note_clip_swaps_the_destination_table_on_commit_undo_and_redo() {
    let mut scene = Scene::new("studio-duplicate-note-clip");
    let source = synth_track(&mut scene, "Source", 0.1, &[note(0, 240, 60)]);
    let destination = synth_track(&mut scene, "Destination", 0.1, &[note(2_400, 120, 67)]);
    let mut lab = Lab::from_scene(scene, [source, destination]);
    lab.live.borrow_mut().play_from(Tick(0));
    lab.render(2_048);

    let before = lab.studio.project().snapshot();
    let stats = lab.stats();
    let applied = lab.studio.commit(Command::DuplicateNoteClip {
        id: source.2,
        track: destination.0,
        start: Tick(960),
    });
    assert!(applied.changed);
    let [id] = applied.changes.created.as_slice() else {
        panic!("expected one new clip ID");
    };
    let copy = ClipId(*id);
    assert_eq!(applied.changes.notes, [copy].into());
    lab.settle();
    let duplicated = lab.studio.project().snapshot();
    assert_eq!(
        lab.stats().counters.event_swaps,
        stats.counters.event_swaps + 1
    );

    let undone = lab.studio.undo();
    assert_eq!(undone.changes.notes, [copy].into());
    assert!(undone.changes.created.is_empty());
    assert!(lab.studio.project().note_clip(copy).is_none());
    lab.settle();
    assert_eq!(
        lab.stats().counters.event_swaps,
        stats.counters.event_swaps + 2
    );

    assert_eq!(lab.studio.redo().changes, applied.changes);
    assert_eq!(lab.studio.project(), &duplicated);
    lab.settle();
    let after = lab.stats();
    assert_eq!(after.counters.event_swaps, stats.counters.event_swaps + 3);
    assert_eq!(after.requests, stats.requests);

    lab.render(36_000 - lab.frame());
    equals(&lab.heard, &lab.model(), 16_000);
    let original = super::offline_at(&before, &lab.scene.dir, super::RATE);
    super::route_support::differs(&lab.heard, &original, 16_000);
}
