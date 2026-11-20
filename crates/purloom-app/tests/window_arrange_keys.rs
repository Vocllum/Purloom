mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::BTreeSet;

use purloom_core::{open_project, ClipId, Command, Project, Tick, TrackId, MAX_TIME};
use purloom_ui::{Key, Modifiers, WidgetId};
use window_rig::{note, path_in, primary, shifted, Window};

const BAR: i64 = 3_840;
const SYNTH_LENGTH: i64 = 2 * BAR;
const NO_ROOM: &str = "the selection cannot move further";

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

fn alt() -> Modifiers {
    Modifiers {
        alt: true,
        ..Modifiers::default()
    }
}

fn fine_alt() -> Modifiers {
    Modifiers {
        shift: true,
        ..alt()
    }
}

struct Smoke {
    window: Window,
    audio: Vec<ClipId>,
    synth: TrackId,
    synth_notes: ClipId,
    drums: TrackId,
    drum_notes: ClipId,
}

fn smoke(tag: &str) -> Smoke {
    let mut window = Window::new(tag);
    window.create_project("Smoke");
    window.import_three();
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    let phrase = vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)];
    let synth_notes = window.add_phrase(synth, 0, SYNTH_LENGTH, phrase);
    let drums = window.add_track("Drums");
    window.add_drum_kit(drums);
    let beat = (0..4).map(|n| note(n * 960, 240, 36)).collect();
    let drum_notes = window.add_phrase(drums, 0, BAR, beat);
    window.frame(&[]);
    let project = window.wb().project();
    let audio: Vec<ClipId> = project
        .tracks()
        .iter()
        .filter_map(|track| project.clips_on_track(track.id).next().map(|clip| clip.id))
        .collect();
    assert_eq!(audio.len(), 3, "{audio:?}");
    Smoke {
        window,
        audio,
        synth,
        synth_notes,
        drums,
        drum_notes,
    }
}

impl Smoke {
    fn click_audio(&mut self, index: usize, modifiers: Modifiers) {
        self.window.wait(1.0);
        let at = self.window.clip_center(self.audio[index]);
        self.window.click_with(at, modifiers);
    }

    fn click_notes(&mut self, clip: ClipId, modifiers: Modifiers) {
        self.window.wait(1.0);
        let at = self.window.clip_center(clip);
        self.window.click_with(at, modifiers);
    }

    fn audio_selection(&mut self) -> BTreeSet<ClipId> {
        self.window.wb().editor().selection().clips.clone()
    }

    fn note_selection(&mut self) -> Vec<ClipId> {
        self.window.wb().selected_note_clips()
    }

    fn track_selection(&mut self) -> BTreeSet<TrackId> {
        self.window.wb().editor().selection().tracks.clone()
    }

    fn steps(&mut self) -> usize {
        self.window.wb().studio().history().undo_len()
    }

    fn audio_start(&mut self, index: usize) -> i64 {
        let id = self.audio[index];
        self.window.wb().project().clips()[&id].start.0
    }

    fn notes_start(&mut self, clip: ClipId) -> i64 {
        let project = self.window.wb().project();
        project.note_clip(clip).expect("a note clip").start.0
    }

    fn starts(&mut self, index: usize, clip: ClipId) -> (i64, i64) {
        (self.audio_start(index), self.notes_start(clip))
    }

    fn mix(&mut self, index: usize) {
        self.click_audio(index, Modifiers::default());
        self.click_notes(self.synth_notes, shift());
        assert_eq!(self.audio_selection(), BTreeSet::from([self.audio[index]]));
        assert_eq!(self.note_selection(), vec![self.synth_notes]);
    }

    fn step(&mut self) -> i64 {
        let view = self.window.wb().view_state();
        view.grid.effective(960, BAR, view.viewport.scale)
    }

    fn fine(&mut self) -> i64 {
        (self.step() / 16).max(1)
    }

    fn said(&mut self) -> String {
        self.window.wb().status_message().unwrap_or_default()
    }

    fn saved(&mut self) -> Project {
        self.window.key(Key::S, primary());
        self.window.settle();
        open_project(&path_in(&self.window, "Smoke/project.purloom"))
            .expect("the saved project opens")
            .project
    }
}

#[test]
fn down_from_the_synth_note_clip_selects_the_drums_note_clip_and_not_the_first_audio_clip() {
    let mut s = smoke("arrange-down");
    s.click_notes(s.synth_notes, Modifiers::default());
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    assert!(s.audio_selection().is_empty());
    let steps = s.steps();

    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.drum_notes]);
    assert!(s.audio_selection().is_empty(), "no audio clip joins");
    assert_eq!(s.track_selection(), BTreeSet::from([s.drums]));
    assert_eq!(s.steps(), steps);
    assert_eq!(s.window.wb().detail(), None);

    s.window.plain(Key::Down);
    assert_eq!(
        s.note_selection(),
        vec![s.drum_notes],
        "the last track stays"
    );
    assert!(s.audio_selection().is_empty());
}

#[test]
fn the_up_and_down_keys_walk_audio_and_note_clips_in_one_track_order() {
    let mut s = smoke("arrange-walk");
    let (first, middle, last) = (s.audio[0], s.audio[1], s.audio[2]);
    s.click_audio(2, Modifiers::default());
    assert_eq!(s.audio_selection(), BTreeSet::from([last]));

    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    assert!(s.audio_selection().is_empty(), "a plain key replaces both");
    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.drum_notes]);
    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.drum_notes]);

    s.window.plain(Key::Up);
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    s.window.plain(Key::Up);
    assert_eq!(s.audio_selection(), BTreeSet::from([last]));
    assert!(s.note_selection().is_empty());
    s.window.plain(Key::Up);
    assert_eq!(s.audio_selection(), BTreeSet::from([middle]));
    s.window.plain(Key::Up);
    assert_eq!(s.audio_selection(), BTreeSet::from([first]));
    s.window.plain(Key::Up);
    assert_eq!(
        s.audio_selection(),
        BTreeSet::from([first]),
        "the top stays"
    );
}

#[test]
fn a_plain_arrow_key_replaces_a_mixed_selection_and_a_missing_neighbour_changes_nothing() {
    let mut s = smoke("arrange-replace");
    s.mix(0);
    s.window.plain(Key::Right);
    assert_eq!(s.audio_selection(), BTreeSet::from([s.audio[0]]));
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.drum_notes]);
    assert!(s.audio_selection().is_empty());
}

#[test]
fn an_arrow_key_follows_the_last_clip_the_selection_grew_by_whichever_kind_it_was() {
    let mut s = smoke("arrange-lead");
    s.click_notes(s.synth_notes, Modifiers::default());
    s.click_audio(0, shift());
    assert_eq!(s.audio_selection(), BTreeSet::from([s.audio[0]]));
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    s.window.plain(Key::Down);
    assert_eq!(s.audio_selection(), BTreeSet::from([s.audio[1]]));
    assert!(s.note_selection().is_empty());

    s.click_audio(0, Modifiers::default());
    s.click_notes(s.synth_notes, shift());
    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.drum_notes]);
    assert!(s.audio_selection().is_empty());
}

#[test]
fn the_neighbour_keys_step_along_a_track_that_holds_both_kinds_and_shift_extends_the_selection() {
    let mut s = smoke("arrange-line");
    let asset = *s.window.wb().project().assets().keys().next().unwrap();
    let late = Command::AddClip {
        track: s.synth,
        asset,
        start: Tick(SYNTH_LENGTH + 480),
        source_offset: 0,
        source_frames: 24_000,
    };
    let audio = ClipId(s.window.edit(late).changes.created[0]);
    s.click_notes(s.synth_notes, Modifiers::default());

    s.window.plain(Key::Right);
    assert_eq!(s.audio_selection(), BTreeSet::from([audio]));
    assert!(s.note_selection().is_empty());
    s.window.plain(Key::Right);
    assert_eq!(
        s.audio_selection(),
        BTreeSet::from([audio]),
        "the end stays"
    );

    s.window.plain(Key::Left);
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    assert!(s.audio_selection().is_empty());

    s.window.key(Key::Right, shift());
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    assert_eq!(s.audio_selection(), BTreeSet::from([audio]));
    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.drum_notes]);
    assert!(s.audio_selection().is_empty());
}

#[test]
fn alt_right_moves_the_audio_clip_and_the_note_clip_of_a_mixed_selection_by_one_shared_step() {
    let mut s = smoke("arrange-nudge");
    s.mix(1);
    assert_eq!(s.starts(1, s.synth_notes), (0, 0));
    let (step, fine) = (s.step(), s.fine());
    assert!(step > fine && fine >= 1, "{step} {fine}");
    let steps = s.steps();
    let clips = s.window.wb().project().clips().len();
    let phrases = s.window.wb().project().note_clips().len();

    s.window.key(Key::Right, alt());
    assert_eq!(s.starts(1, s.synth_notes), (step, step));
    assert_eq!(s.steps(), steps + 1);
    assert_eq!(s.audio_selection(), BTreeSet::from([s.audio[1]]));
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    let project = s.window.wb().project();
    assert_eq!(
        (project.clips().len(), project.note_clips().len()),
        (clips, phrases)
    );
    assert_eq!(s.audio_start(0), 0);
    assert_eq!(s.audio_start(2), 0);
    assert_eq!(s.notes_start(s.drum_notes), 0);

    let saved = s.saved();
    assert_eq!(saved.clips()[&s.audio[1]].start.0, step);
    assert_eq!(saved.note_clip(s.synth_notes).unwrap().start.0, step);
    assert_eq!(saved.note_clip(s.drum_notes).unwrap().start.0, 0);

    s.window.key(Key::Z, primary());
    assert_eq!(s.starts(1, s.synth_notes), (0, 0));
    assert_eq!(s.steps(), steps);
    s.window.key(Key::Z, shifted());
    assert_eq!(s.starts(1, s.synth_notes), (step, step));
    assert_eq!(s.steps(), steps + 1);

    s.window.key(Key::Right, fine_alt());
    assert_eq!(s.starts(1, s.synth_notes), (step + fine, step + fine));
    assert_eq!(s.steps(), steps + 2);
    s.window.key(Key::Left, alt());
    s.window.key(Key::Left, alt());
    assert_eq!(s.starts(1, s.synth_notes), (0, 0));
    assert_eq!(s.steps(), steps + 4);
}

#[test]
fn a_mixed_nudge_stops_where_the_first_clip_of_either_kind_stops() {
    let mut s = smoke("arrange-limits");
    s.mix(1);
    let step = s.step();
    s.window.key(Key::Right, alt());
    s.window.key(Key::Right, alt());
    assert_eq!(s.starts(1, s.synth_notes), (2 * step, 2 * step));

    let steps = s.steps();
    let note_id = s.synth_notes;
    let track = s.synth;
    let lone = Command::MoveNoteClipTo {
        id: note_id,
        track,
        start: Tick(0),
    };
    s.window.edit(lone);
    assert_eq!(s.starts(1, note_id), (2 * step, 0));
    s.window.key(Key::Left, alt());
    assert_eq!(s.starts(1, note_id), (2 * step, 0), "the note clip is at 0");
    assert_eq!(s.steps(), steps + 1);
    assert!(s.said().contains(NO_ROOM), "{:?}", s.said());

    let last = MAX_TIME - SYNTH_LENGTH;
    let near = Command::MoveNoteClipTo {
        id: note_id,
        track,
        start: Tick(last - 100),
    };
    s.window.edit(near);
    let steps = s.steps();
    s.window.key(Key::Right, alt());
    assert_eq!(s.starts(1, note_id), (2 * step + 100, last));
    assert_eq!(s.steps(), steps + 1);
    s.window.key(Key::Right, alt());
    assert_eq!(s.starts(1, note_id), (2 * step + 100, last));
    assert_eq!(s.steps(), steps + 1);
    assert!(s.said().contains(NO_ROOM), "{:?}", s.said());

    s.window.key(Key::Z, primary());
    assert_eq!(s.starts(1, note_id), (2 * step, last - 100));
    s.window.key(Key::Left, alt());
    assert_eq!(s.starts(1, note_id), (step, last - 100 - step));
}

#[test]
fn a_mixed_nudge_is_held_back_by_an_audio_clip_that_reaches_the_end_of_time() {
    let mut s = smoke("arrange-end");
    s.mix(1);
    let step = s.step();
    let id = s.audio[1];
    let (track, length) = {
        let project = s.window.wb().project();
        let clip = project.clips()[&id];
        (clip.track, project.clip_end(id).unwrap().0 - clip.start.0)
    };
    let late = Command::MoveClip {
        id,
        track,
        start: Tick(MAX_TIME - length - 40),
    };
    s.window.edit(late);
    let before = s.audio_start(1);
    s.window.key(Key::Right, alt());
    let moved = s.audio_start(1) - before;
    assert!(0 < moved && moved < step, "{moved} {step}");
    assert_eq!(s.notes_start(s.synth_notes), moved);
    assert_eq!(s.window.wb().project().clip_end(id).unwrap().0, MAX_TIME);

    let steps = s.steps();
    s.window.key(Key::Right, alt());
    assert_eq!(s.notes_start(s.synth_notes), moved);
    assert_eq!(s.steps(), steps);
    assert!(s.said().contains(NO_ROOM), "{:?}", s.said());
}

#[test]
fn the_overlap_rule_ranks_the_audio_and_the_note_clips_of_the_next_track_together() {
    let mut s = smoke("arrange-rank");
    let asset = *s.window.wb().project().assets().keys().next().unwrap();
    let away = Command::MoveNoteClipTo {
        id: s.drum_notes,
        track: s.drums,
        start: Tick(6_000),
    };
    s.window.edit(away);
    let beside = Command::AddClip {
        track: s.synth,
        asset,
        start: Tick(6_000),
        source_offset: 0,
        source_frames: 88_200,
    };
    let held = ClipId(s.window.edit(beside).changes.created[0]);
    s.click_notes(s.drum_notes, Modifiers::default());

    s.window.plain(Key::Up);
    assert_eq!(s.audio_selection(), BTreeSet::from([held]));
    assert!(s.note_selection().is_empty());
    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.drum_notes]);
    assert!(s.audio_selection().is_empty());

    let home = Command::MoveNoteClipTo {
        id: s.drum_notes,
        track: s.drums,
        start: Tick(0),
    };
    s.window.edit(home);
    s.window.plain(Key::Up);
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    assert!(s.audio_selection().is_empty());
}

#[test]
fn a_single_kind_selection_still_nudges_on_its_own_and_an_empty_one_says_so() {
    let mut s = smoke("arrange-single");
    let (step, fine) = (s.step(), s.fine());
    let steps = s.steps();
    s.window.key(Key::Right, alt());
    assert_eq!(s.steps(), steps);
    assert!(s.said().contains("select clips"), "{:?}", s.said());

    s.click_audio(2, Modifiers::default());
    s.window.key(Key::Right, alt());
    assert_eq!(s.starts(2, s.synth_notes), (step, 0));
    assert_eq!(s.steps(), steps + 1);
    s.window.key(Key::Left, alt());
    s.window.key(Key::Left, alt());
    assert_eq!(s.audio_start(2), 0);
    assert_eq!(s.steps(), steps + 2);
    assert!(s.said().contains(NO_ROOM), "{:?}", s.said());

    s.click_notes(s.synth_notes, Modifiers::default());
    s.window.key(Key::Right, alt());
    assert_eq!(s.starts(2, s.synth_notes), (0, step));
    assert_eq!(s.steps(), steps + 3);
    s.window.key(Key::Right, fine_alt());
    assert_eq!(s.notes_start(s.synth_notes), step + fine);
    s.window.key(Key::Left, alt());
    assert_eq!(s.notes_start(s.synth_notes), fine);
    s.window.key(Key::Left, alt());
    assert_eq!(s.notes_start(s.synth_notes), 0);
    assert_eq!(s.audio_start(2), 0);
    assert_eq!(s.notes_start(s.drum_notes), 0);
}

fn docked(tag: &str) -> (Window, ClipId, ClipId) {
    let mut window = Window::new(tag);
    window.create_project("Dock");
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    let phrase = vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)];
    let notes = window.add_phrase(synth, 0, SYNTH_LENGTH, phrase);
    window.import_three();
    window.frame(&[]);
    let first = window.clip_ids()[0];
    (window, notes, first)
}

fn row_of(window: &mut Window, clip: ClipId, id: purloom_core::NoteId) -> purloom_core::Note {
    let project = window.wb().project();
    let rows = project.note_clip(clip).expect("a note clip").notes();
    *rows.iter().find(|row| row.id == id).expect("a note row")
}

#[test]
fn the_focused_note_editor_keeps_the_arrow_keys_for_its_notes_until_the_arrangement_is_clicked() {
    let (mut window, notes, first) = docked("arrange-dock");
    let center = window.clip_center(notes);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(notes));
    let inside = window.notes_point(100, 60);
    window.click(inside);
    let chosen = window.wb().selected_notes();
    assert_eq!(chosen.len(), 1);
    let before = row_of(&mut window, notes, chosen[0]);

    window.plain(Key::Right);
    let moved = row_of(&mut window, notes, chosen[0]);
    assert!(moved.start.0 > before.start.0, "{before:?} {moved:?}");
    window.plain(Key::Up);
    let raised = row_of(&mut window, notes, chosen[0]);
    assert_eq!(raised.key, before.key + 1);
    assert_eq!(window.wb().selected_note_clips(), vec![notes]);
    assert!(window.wb().editor().selection().clips.is_empty());
    assert_eq!(window.wb().project().note_clip(notes).unwrap().start.0, 0);

    window.wait(1.0);
    let center = window.clip_center(notes);
    window.click(center);
    window.plain(Key::Down);
    assert_eq!(
        window.wb().editor().selection().clips,
        BTreeSet::from([first])
    );
    assert!(window.wb().selected_note_clips().is_empty());
    assert_eq!(window.wb().detail(), Some(notes));
}

#[test]
fn a_focused_text_field_keeps_every_arrow_key_and_a_released_field_gives_them_back() {
    let mut s = smoke("arrange-field");
    s.mix(1);
    let step = s.step();
    let steps = s.steps();
    for (key, modifiers) in [
        (Key::Down, Modifiers::default()),
        (Key::Left, Modifiers::default()),
        (Key::Up, Modifiers::default()),
        (Key::Right, alt()),
    ] {
        s.window.ui.focus(WidgetId::new("rename-field"));
        s.window.key(key, modifiers);
    }
    assert_eq!(s.audio_selection(), BTreeSet::from([s.audio[1]]));
    assert_eq!(s.note_selection(), vec![s.synth_notes]);
    assert_eq!(s.starts(1, s.synth_notes), (0, 0));
    assert_eq!(s.steps(), steps);

    s.window.ui.blur();
    s.window.key(Key::Right, alt());
    assert_eq!(s.starts(1, s.synth_notes), (step, step));
    assert_eq!(s.steps(), steps + 1);
    s.window.plain(Key::Down);
    assert_eq!(s.note_selection(), vec![s.drum_notes]);
}
