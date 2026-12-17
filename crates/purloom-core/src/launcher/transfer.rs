use crate::{
    load_from_str, save_to_string, validate_project, ClipCopyMode, ClipId, ClipMixProps,
    ClipWarpSpec, Command, ExprBreakpoint, History, LauncherClip, LauncherSlot, NewNote,
    NoteExpression, NoteId, Project, ShareMode, Tick, TrackId, WarpPin, WarpStretchMode,
};

const COLOR: [u8; 4] = [95, 87, 22, 242];
const START: i64 = 480;
const DEST: i64 = 3840;

fn pins(start: i64, mode: WarpStretchMode) -> ClipWarpSpec {
    ClipWarpSpec {
        mode,
        pins: [(137, 0, true), (10337, 700, false), (24137, 960, true)]
            .map(|(source_frame, t, locked)| WarpPin {
                source_frame,
                song_tick: Tick(start + t),
                locked,
            })
            .to_vec(),
    }
}

fn audio(mode: WarpStretchMode) -> (Project, ClipId, LauncherSlot) {
    let mut p = Project::new();
    let track = p.add_track("voice").unwrap();
    let slot = LauncherSlot { track, scene: 1 };
    let asset = p
        .add_asset("audio/song.wav", "d".repeat(64), 2, 48000, 48000)
        .unwrap();
    let clip = p.add_clip(track, asset, Tick(START), 137, 24000).unwrap();
    p.set_clip_warp_spec(clip, Some(pins(START, mode))).unwrap();
    p.set_clip_mix_props(
        clip,
        Some(ClipMixProps {
            gain_db: -4.5,
            muted: true,
            ..Default::default()
        }),
    )
    .unwrap();
    p.set_clip_color(clip, Some(COLOR)).unwrap();
    (p, clip, slot)
}

fn add_notes(p: &mut Project, track: TrackId) -> ClipId {
    let mut h = History::new();
    let clip = ClipId(
        h.do_changes(
            p,
            Command::AddNoteClip {
                track,
                start: Tick(START),
                length: Tick(960),
            },
        )
        .unwrap()
        .created[0],
    );
    h.do_(
        p,
        Command::AddNotes {
            clip,
            notes: [(480, 69), (0, 65), (0, 61)]
                .map(|(t, key)| NewNote {
                    start: Tick(t),
                    length: Tick(320),
                    key,
                    velocity: 83,
                })
                .to_vec(),
        },
    )
    .unwrap();
    p.set_clip_mix_props(
        clip,
        Some(ClipMixProps {
            gain_db: -5.5,
            pitch_semitones: 3.,
            ..Default::default()
        }),
    )
    .unwrap();
    p.set_clip_color(clip, Some(COLOR)).unwrap();
    let ids = note_ids(p, clip);
    p.set_note_expression(ids[0], Some(expression(0))).unwrap();
    p.set_note_expression(ids[2], Some(expression(1))).unwrap();
    clip
}

fn note_ids(p: &Project, id: ClipId) -> Vec<NoteId> {
    let clip = p
        .note_clip(id)
        .or_else(|| {
            p.launcher_slots().values().find_map(|l| match l {
                LauncherClip::Notes(n) if n.id == id => Some(n),
                _ => None,
            })
        })
        .unwrap();
    clip.notes().iter().map(|n| n.id).collect()
}

fn expression(i: u8) -> NoteExpression {
    let v = 0.25 + f32::from(i) * 0.5;
    NoteExpression {
        pitch_bend_cents: 75. + v,
        timbre: v,
        pressure: 1. - v,
        release_velocity: 77 + i,
        gain_db: -v,
        pan: v,
        chance: 1.,
        pitch_envelope: vec![ExprBreakpoint::new(Tick(24), -55.0 - v)],
        timbre_envelope: vec![ExprBreakpoint::new(Tick(63), 1. - v)],
        pressure_envelope: vec![ExprBreakpoint::new(Tick(71), v)],
    }
}

fn outward(clip: ClipId, slot: LauncherSlot, linked: bool) -> Command {
    if linked {
        Command::CopyToLauncherMode {
            clip,
            slot,
            mode: ClipCopyMode::Link,
        }
    } else {
        Command::CopyToLauncher { clip, slot }
    }
}
fn back(slot: LauncherSlot, track: TrackId, linked: bool) -> Command {
    let start = Tick(DEST);
    if linked {
        Command::CopyToArrangerMode {
            slot,
            track,
            start,
            mode: ClipCopyMode::Link,
        }
    } else {
        Command::CopyToArranger { slot, track, start }
    }
}
fn reopen(p: &Project) -> Project {
    validate_project(p).unwrap();
    let next = load_from_str(&save_to_string(p)).unwrap();
    validate_project(&next).unwrap();
    next
}
fn same_metadata(p: &Project, src: ClipId, dst: ClipId, linked: bool) {
    assert_ne!(src, dst);
    assert_eq!(p.clip_mix_props(src), p.clip_mix_props(dst));
    assert_eq!(p.clip_color(dst), Some(COLOR));
    assert_eq!(p.share_mode(src), p.share_mode(dst));
    assert_eq!(matches!(p.share_mode(dst), ShareMode::Linked(_)), linked);
}

#[test]
fn live_and_dormant_audio_follow_the_slot_and_arranger_origins() {
    for mode in [WarpStretchMode::RePitch, WarpStretchMode::Off] {
        for linked in [false, true] {
            let (mut p, src, slot) = audio(mode);
            let track = p.add_track("printed").unwrap();
            let mut h = History::new();
            h.do_(&mut p, outward(src, slot, linked)).unwrap();
            let local = p.launcher_slots()[&slot].id();
            assert_eq!(p.clip_warp_spec(local), Some(&pins(0, mode)));
            same_metadata(&p, src, local, linked);
            p = reopen(&p);
            let mut h = History::new();
            let dst = ClipId(
                h.do_changes(&mut p, back(slot, track, linked))
                    .unwrap()
                    .created[0],
            );
            let saved = save_to_string(&p);
            assert_eq!(p.clip_warp_spec(dst), Some(&pins(DEST, mode)));
            assert_eq!(p.clip_warp_spec(src), Some(&pins(START, mode)));
            assert_eq!(p.clips()[&dst].source_offset, 137);
            assert_eq!(p.clips()[&dst].source_frames, 24000);
            same_metadata(&reopen(&p), src, dst, linked);
            assert!(h.undo(&mut p).unwrap());
            assert!(p.clip_warp_spec(dst).is_none());
            assert_eq!(p.clip_warp_spec(local), Some(&pins(0, mode)));
            assert!(h.redo(&mut p).unwrap());
            assert_eq!(save_to_string(&p), saved);
        }
    }
}

#[test]
fn returning_an_already_populated_slot_does_not_reapply_local_song_ticks() {
    let mode = WarpStretchMode::RePitch;
    let (mut p, src, slot) = audio(mode);
    let mut h = History::new();
    h.do_(&mut p, outward(src, slot, false)).unwrap();
    let local = p.launcher_slots()[&slot].id();
    p.set_clip_warp_spec(local, Some(pins(0, mode))).unwrap();
    let copy = ClipId(
        h.do_changes(&mut p, back(slot, slot.track, false))
            .unwrap()
            .created[0],
    );
    assert_eq!(p.clip_warp_spec(copy), Some(&pins(DEST, mode)));
    assert_eq!(p.clip_warp_spec(local), Some(&pins(0, mode)));
}

#[test]
fn linked_and_independent_note_copies_keep_expression_by_voice_after_reopen() {
    for linked in [false, true] {
        let mut p = Project::new();
        let track = p.add_track("keys").unwrap();
        let slot = LauncherSlot { track, scene: 5 };
        let src = add_notes(&mut p, track);
        let mut h = History::new();
        h.do_(&mut p, outward(src, slot, linked)).unwrap();
        p = reopen(&p);
        let local = p.launcher_slots()[&slot].id();
        let dst = ClipId(
            h.do_changes(&mut p, back(slot, track, linked))
                .unwrap()
                .created[0],
        );
        p = reopen(&p);
        for copy in [local, dst] {
            let want = note_ids(&p, src);
            let got = note_ids(&p, copy);
            assert_eq!(got.len(), 3);
            for (before, after) in want.into_iter().zip(got) {
                assert_ne!(before, after);
                assert_eq!(p.note_expression(after), p.note_expression(before));
            }
            same_metadata(&p, src, copy, linked);
        }
    }
}

#[test]
fn clearing_or_replacing_a_linked_slot_removes_expression_reversibly() {
    for replace in [false, true] {
        let (mut p, audio, slot) = audio(WarpStretchMode::Off);
        let src = add_notes(&mut p, slot.track);
        let mut h = History::new();
        h.do_(&mut p, outward(src, slot, true)).unwrap();
        let local = p.launcher_slots()[&slot].id();
        let notes = note_ids(&p, local);
        p.set_note_expression(notes[1], Some(expression(1)))
            .unwrap();
        let before = p.share_mode(local);
        h.do_(
            &mut p,
            if replace {
                outward(audio, slot, false)
            } else {
                Command::ClearLauncherSlot { slot }
            },
        )
        .unwrap();
        assert!(p.note_expression(notes[1]).is_none());
        let saved = save_to_string(&p);
        for id in &notes {
            assert!(reopen(&p).note_expression(*id).is_none());
        }
        assert!(h.undo(&mut p).unwrap());
        assert_eq!(p.launcher_slots()[&slot].id(), local);
        assert_eq!(p.note_expression(notes[1]), Some(&expression(1)));
        assert_eq!(p.share_mode(local), before);
        validate_project(&p).unwrap();
        assert!(h.redo(&mut p).unwrap());
        assert_eq!(save_to_string(&p), saved);
    }
}

#[test]
fn an_unrepresentable_anchor_cannot_replace_the_current_slot_or_spend_an_id() {
    let (mut p, clip, slot) = audio(WarpStretchMode::Off);
    let midi = add_notes(&mut p, slot.track);
    let mut h = History::new();
    h.do_(&mut p, outward(midi, slot, true)).unwrap();
    let mut pre = pins(START, WarpStretchMode::Off);
    pre.pins.insert(
        0,
        WarpPin {
            source_frame: 0,
            song_tick: Tick(START - 5),
            locked: true,
        },
    );
    p.set_clip_warp_spec(clip, Some(pre)).unwrap();
    let before = p.snapshot();
    let undo = h.undo_len();
    assert!(h.do_(&mut p, outward(clip, slot, false)).is_err());
    assert_eq!(p, before);
    assert_eq!(h.undo_len(), undo);
    validate_project(&p).unwrap();
}

#[test]
fn pooled_note_removals_drop_only_the_expressions_of_removed_rows() {
    for replace in [false, true] {
        for from_slot in [false, true] {
            let mut p = Project::new();
            let track = p.add_track("keys").unwrap();
            let slot = LauncherSlot { track, scene: 5 };
            let src = add_notes(&mut p, track);
            p.apply(outward(src, slot, true)).unwrap();
            let local = p.launcher_slots()[&slot].id();
            let mut h = History::new();
            let dst = ClipId(
                h.do_changes(&mut p, back(slot, track, true))
                    .unwrap()
                    .created[0],
            );
            let other = add_notes(&mut p, track);
            p.apply(outward(other, LauncherSlot { track, scene: 6 }, true))
                .unwrap();
            let members = [src, local, dst];
            for (i, id) in members.into_iter().enumerate() {
                p.set_note_expression(note_ids(&p, id)[1], Some(expression((i % 2) as u8)))
                    .unwrap();
            }
            let before = p.production_snapshot();
            let mut expected = before.clone();
            for id in members {
                let ids = note_ids(&p, id);
                for note in &ids[..if replace { ids.len() } else { 1 }] {
                    assert!(expected.note_expressions.remove(note).is_some());
                }
            }
            let clip = if from_slot { local } else { src };
            let command = if replace {
                Command::SetNotes {
                    clip,
                    notes: vec![NewNote {
                        start: Tick(0),
                        length: Tick(320),
                        key: 65,
                        velocity: 83,
                    }],
                }
            } else {
                Command::RemoveNotes {
                    clip,
                    ids: vec![note_ids(&p, clip)[0]],
                }
            };
            h.do_(&mut p, command).unwrap();
            assert_eq!(p.production(), &expected);
            assert_eq!(reopen(&p).production(), &expected);
            let saved = save_to_string(&p);
            assert!(h.undo(&mut p).unwrap());
            assert_eq!(p.production(), &before);
            validate_project(&p).unwrap();
            assert!(h.redo(&mut p).unwrap());
            assert_eq!(save_to_string(&p), saved);
        }
    }
}

#[test]
fn pooled_note_removal_keeps_the_matching_unison_voice_in_both_directions() {
    for from_slot in [false, true] {
        let mut p = Project::new();
        let track = p.add_track("keys").unwrap();
        let slot = LauncherSlot { track, scene: 7 };
        let src = add_notes(&mut p, track);
        let notes = p.note_clip(src).unwrap().notes();
        let mut second = notes[1];
        second.key = notes[0].key;
        p.apply(Command::EditNotes {
            clip: src,
            notes: vec![second],
        })
        .unwrap();
        p.set_note_expression(second.id, Some(expression(1)))
            .unwrap();
        p.apply(outward(src, slot, true)).unwrap();
        let local = p.launcher_slots()[&slot].id();
        let before = p.snapshot();
        let mut h = History::new();
        let clip = if from_slot { local } else { src };
        let ids = vec![note_ids(&p, clip)[1]];
        h.do_(&mut p, Command::RemoveNotes { clip, ids }).unwrap();
        for id in [src, local] {
            let original = note_ids(&before, id);
            assert_eq!(note_ids(&p, id), [original[0], original[2]]);
            assert_eq!(p.note_expression(original[0]), Some(&expression(0)));
            assert!(p.note_expression(original[1]).is_none());
        }
        assert_eq!(reopen(&p), p);
        assert!(h.undo(&mut p).unwrap());
        assert_eq!(p, before);
    }
}

#[test]
fn pooled_note_replacement_failure_restores_expressions_and_new_ids() {
    let mut p = Project::new();
    let track = p.add_track("keys").unwrap();
    let slot = LauncherSlot { track, scene: 3 };
    let src = add_notes(&mut p, track);
    let mut h = History::new();
    h.do_(&mut p, outward(src, slot, true)).unwrap();
    let clip = p.launcher_slots()[&slot].id();
    p.next_id = u64::MAX - 1;
    let before = p.snapshot();
    let history = (h.undo_len(), h.redo_len());
    let command = Command::SetNotes {
        clip,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(96),
            key: 61,
            velocity: 110,
        }],
    };
    assert!(matches!(
        h.do_(&mut p, command),
        Err(crate::Error::IdExhausted)
    ));
    assert_eq!(p, before);
    let foreign = note_ids(&p, src)[0];
    let command = Command::RemoveNotes {
        clip,
        ids: vec![foreign],
    };
    assert!(matches!(h.do_(&mut p, command), Err(crate::Error::MissingNote(id)) if id == foreign));
    assert_eq!(p, before);
    assert_eq!((h.undo_len(), h.redo_len()), history);
    validate_project(&p).unwrap();
}

#[test]
fn pooled_note_clip_removal_clears_only_the_removed_member_with_full_undo() {
    let mut p = Project::new();
    let track = p.add_track("keys").unwrap();
    let slot = LauncherSlot { track, scene: 4 };
    let src = add_notes(&mut p, track);
    p.apply(outward(src, slot, true)).unwrap();
    let before = p.snapshot();
    let action = Command::RemoveNoteClip { id: src };
    let mut h = History::new();
    h.do_(&mut p, action).unwrap();
    let mut expected = before.production_snapshot();
    expected.clip_mix.remove(&src);
    expected.clip_colors.remove(&src);
    for id in note_ids(&before, src) {
        expected.note_expressions.remove(&id);
    }
    assert_eq!(p.production(), &expected);
    assert_eq!(reopen(&p).production(), &expected);
    assert!(h.undo(&mut p).unwrap());
    assert_eq!(p, before);
    assert!(h.redo(&mut p).unwrap());
    assert_eq!(p.production(), &expected);
}

#[test]
fn returning_a_linked_slot_with_expressions_reports_id_exhaustion_atomically() {
    let mut p = Project::new();
    let track = p.add_track("keys").unwrap();
    let slot = LauncherSlot { track, scene: 5 };
    let mut h = History::new();
    let source = ClipId(
        h.do_changes(
            &mut p,
            Command::AddNoteClip {
                track,
                start: Tick(START),
                length: Tick(960),
            },
        )
        .unwrap()
        .created[0],
    );
    h.do_(
        &mut p,
        Command::AddNotes {
            clip: source,
            notes: [60, 64]
                .map(|key| NewNote {
                    start: Tick(0),
                    length: Tick(240),
                    key,
                    velocity: 83,
                })
                .to_vec(),
        },
    )
    .unwrap();
    p.set_note_expression(note_ids(&p, source)[1], Some(expression(1)))
        .unwrap();
    h.do_(&mut p, outward(source, slot, true)).unwrap();
    let local = p.launcher_slots()[&slot].id();
    assert!(matches!(p.share_mode(local), ShareMode::Linked(_)));
    assert_eq!(
        p.note_expression(note_ids(&p, local)[1]),
        Some(&expression(1))
    );

    p.next_id = u64::MAX - 1;
    let mut p = reopen(&p);
    let before = p.snapshot();
    let history = (h.undo_len(), h.redo_len());
    assert!(matches!(
        h.do_(&mut p, back(slot, track, true)),
        Err(crate::Error::IdExhausted)
    ));
    assert_eq!(p, before);
    assert_eq!((h.undo_len(), h.redo_len()), history);
}

fn linked_duplicate(p: &mut Project, id: ClipId, track: TrackId, start: Tick) -> ClipId {
    let mut h = History::new();
    let before = p.snapshot();
    let changes = h
        .do_changes(p, Command::DuplicateClipLinked { id, track, start })
        .unwrap();
    assert_eq!(changes.created.len(), 1);
    let dst = ClipId(changes.created[0]);
    let saved = save_to_string(p);
    assert!(h.undo(p).unwrap());
    assert_eq!(p.production(), before.production());
    assert_eq!(p.clip_links(), before.clip_links());
    assert_eq!(p.clip_pools(), before.clip_pools());
    assert!(p.audio_clip(dst).is_none() && p.note_clip(dst).is_none());
    validate_project(p).unwrap();
    assert!(h.redo(p).unwrap());
    assert_eq!(save_to_string(p), saved);
    *p = reopen(p);
    assert_eq!(save_to_string(p), saved);
    dst
}

#[test]
fn linked_duplicate_audio_preserves_active_and_dormant_pins_from_either_origin() {
    for mode in [WarpStretchMode::RePitch, WarpStretchMode::Off] {
        for from_slot in [false, true] {
            let (mut p, arranged, slot) = audio(mode);
            let track = p.add_track("print").unwrap();
            let (src, origin, start) = if from_slot {
                p.apply(outward(arranged, slot, true)).unwrap();
                (p.launcher_slots()[&slot].id(), 0, DEST)
            } else {
                (arranged, START, 120)
            };
            let dst = linked_duplicate(&mut p, src, track, Tick(start));
            assert_eq!(p.audio_clip(dst).unwrap().start, Tick(start));
            assert_eq!(p.clip_warp_spec(src), Some(&pins(origin, mode)));
            assert_eq!(p.clip_warp_spec(dst), Some(&pins(start, mode)));
            same_metadata(&p, src, dst, true);
            p.set_clip_mix_props(dst, None).unwrap();
            assert!(p.clip_mix_props(src).unwrap().muted);
            p.apply(Command::SetClipStretch {
                id: dst,
                length: Some(Tick(1_920)),
            })
            .unwrap();
            assert_eq!(
                p.audio_clip(arranged).unwrap().stretch_length,
                Some(Tick(1_920))
            );
        }
    }
}

#[test]
fn linked_duplicate_notes_keep_each_voices_expression_from_either_origin() {
    for from_slot in [false, true] {
        let mut p = Project::new();
        let track = p.add_track("keys").unwrap();
        let arranged = add_notes(&mut p, track);
        let src = if from_slot {
            let slot = LauncherSlot { track, scene: 5 };
            p.apply(outward(arranged, slot, true)).unwrap();
            p.launcher_slots()[&slot].id()
        } else {
            arranged
        };
        let target = p.add_track("double").unwrap();
        let dst = linked_duplicate(&mut p, src, target, Tick(DEST));
        let copy = p.note_clip(dst).unwrap();
        assert_eq!((copy.track, copy.start), (target, Tick(DEST)));
        let ids = note_ids(&p, src);
        for (&before, after) in ids.iter().zip(copy.notes()) {
            assert_ne!(before, after.id);
            assert_eq!(p.note_expression(after.id), p.note_expression(before));
        }
        same_metadata(&p, src, dst, true);
        let mut first = copy.notes()[0];
        p.set_note_expression(first.id, None).unwrap();
        assert_eq!(p.note_expression(ids[0]), Some(&expression(0)));
        first.velocity = 111;
        p.apply(Command::EditNotes {
            clip: dst,
            notes: vec![first],
        })
        .unwrap();
        assert_eq!(p.note_clip(arranged).unwrap().notes()[0].velocity, 111);
    }
}

#[test]
fn linked_duplicate_rolls_back_new_and_existing_pools_on_invalid_warp_shift() {
    for from_slot in [false, true] {
        let (mut p, src, slot) = audio(WarpStretchMode::Off);
        let mut h = History::new();
        let id = if from_slot {
            h.do_(&mut p, outward(src, slot, true)).unwrap();
            p.launcher_slots()[&slot].id()
        } else {
            src
        };
        let mut spec = p.clip_warp_spec(id).unwrap().clone();
        spec.pins.last_mut().unwrap().song_tick = Tick(crate::MAX_TIME);
        p.set_clip_warp_spec(id, Some(spec)).unwrap();
        let before = p.snapshot();
        let history = (h.undo_len(), h.redo_len());
        let result = h.do_(
            &mut p,
            Command::DuplicateClipLinked {
                id,
                track: slot.track,
                start: Tick(DEST),
            },
        );
        assert!(matches!(
            result,
            Err(crate::Error::InvariantViolation(
                crate::InvariantViolation::WarpPinOrder
            ))
        ));
        assert_eq!(p, before);
        assert_eq!((h.undo_len(), h.redo_len()), history);
        validate_project(&p).unwrap();
    }
}

#[test]
fn linked_duplicate_note_id_exhaustion_leaves_no_half_created_pool() {
    let mut p = Project::new();
    let track = p.add_track("keys").unwrap();
    let id = add_notes(&mut p, track);
    p.next_id = u64::MAX - 3;
    let before = p.snapshot();
    let result = p.apply(Command::DuplicateClipLinked {
        id,
        track,
        start: Tick(DEST),
    });
    assert!(matches!(result, Err(crate::Error::IdExhausted)));
    assert_eq!(p, before);
    validate_project(&p).unwrap();
}
