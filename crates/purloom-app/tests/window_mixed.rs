mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{ClipId, TrackId};
use purloom_gfx::Point;
use purloom_ui::{Event, Key, Modifiers};
use window_rig::{note, primary, shifted, Window};

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

const BAR: i64 = 3_840;

struct Mixed {
    window: Window,
    audio: Vec<ClipId>,
    notes: ClipId,
    track: TrackId,
}

fn mixed(tag: &str) -> Mixed {
    let mut window = Window::new(tag);
    window.create_project("Mixed");
    window.import_three();
    let track = window.add_track("Synth");
    window.add_synth(track);
    let phrase = vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)];
    let notes = window.add_phrase(track, 0, 2 * BAR, phrase);
    window.frame(&[]);
    let audio = window.clip_ids();
    assert!(audio.len() >= 3, "{audio:?}");
    Mixed {
        window,
        audio,
        notes,
        track,
    }
}

impl Mixed {
    fn click_audio(&mut self, index: usize, modifiers: Modifiers) {
        let point = self.window.clip_center(self.audio[index]);
        self.window.click_with(point, modifiers);
    }

    fn click_notes(&mut self, modifiers: Modifiers) {
        let point = self.window.clip_center(self.notes);
        self.window.click_with(point, modifiers);
    }

    fn audio_selection(&mut self) -> BTreeSet<ClipId> {
        self.window.wb().editor().selection().clips.clone()
    }

    fn note_selection(&mut self) -> Vec<ClipId> {
        self.window.wb().selected_note_clips()
    }

    fn steps(&mut self) -> usize {
        self.window.wb().studio().history().undo_len()
    }

    fn mix_two(&mut self) {
        self.click_audio(0, Modifiers::default());
        self.click_notes(shift());
        assert_eq!(self.audio_selection(), BTreeSet::from([self.audio[0]]));
        assert_eq!(self.note_selection(), vec![self.notes]);
    }
}

struct Snapshot {
    clips: BTreeMap<ClipId, purloom_core::Clip>,
    notes: BTreeMap<ClipId, purloom_core::NoteClip>,
    ends: BTreeMap<ClipId, i64>,
}

fn snapshot(window: &mut Window) -> Snapshot {
    let project = window.wb().project();
    Snapshot {
        clips: project
            .clips()
            .iter()
            .map(|(id, clip)| (*id, *clip))
            .collect(),
        notes: project
            .note_clips()
            .iter()
            .map(|(id, clip)| (*id, clip.clone()))
            .collect(),
        ends: project
            .clips()
            .keys()
            .filter_map(|id| project.clip_end(*id).map(|end| (*id, end.0)))
            .collect(),
    }
}

fn counts(window: &mut Window) -> (usize, usize) {
    let project = window.wb().project();
    (project.clips().len(), project.note_clips().len())
}

#[test]
fn shift_and_primary_clicks_mix_both_kinds_and_a_plain_click_replaces_them() {
    let mut m = mixed("mixed-click");
    m.click_audio(0, Modifiers::default());
    m.click_notes(shift());
    assert_eq!(m.audio_selection(), BTreeSet::from([m.audio[0]]));
    assert_eq!(m.note_selection(), vec![m.notes]);

    m.click_audio(1, primary());
    assert_eq!(
        m.audio_selection(),
        BTreeSet::from([m.audio[0], m.audio[1]])
    );
    assert_eq!(m.note_selection(), vec![m.notes]);

    m.click_notes(primary());
    assert!(
        m.note_selection().is_empty(),
        "primary toggles the note clip off"
    );
    assert_eq!(m.audio_selection().len(), 2);

    m.click_audio(2, Modifiers::default());
    assert_eq!(m.audio_selection(), BTreeSet::from([m.audio[2]]));
    assert!(m.note_selection().is_empty());

    m.click_audio(0, shift());
    m.click_notes(Modifiers::default());
    assert_eq!(m.note_selection(), vec![m.notes]);
    assert!(
        m.audio_selection().is_empty(),
        "a plain note click replaces the audio selection"
    );
}

#[test]
fn delete_removes_both_kinds_in_one_undo_step_and_undo_and_redo_bring_them_back() {
    let mut m = mixed("mixed-delete");
    m.mix_two();
    m.click_audio(1, primary());
    let before = counts(&mut m.window);
    let project = snapshot(&mut m.window);
    let steps = m.steps();

    m.window.plain(Key::Delete);
    assert_eq!(counts(&mut m.window), (before.0 - 2, before.1 - 1));
    assert_eq!(m.steps(), steps + 1);
    assert!(m.note_selection().is_empty());
    assert!(m.audio_selection().is_empty());

    m.window.key(Key::Z, primary());
    assert_eq!(counts(&mut m.window), before);
    assert_eq!(m.steps(), steps);
    let restored = snapshot(&mut m.window);
    assert_eq!(
        restored.clips.get(&m.audio[0]),
        project.clips.get(&m.audio[0])
    );
    assert_eq!(
        restored.clips.get(&m.audio[1]),
        project.clips.get(&m.audio[1])
    );
    assert_eq!(restored.notes.get(&m.notes), project.notes.get(&m.notes));

    m.window.key(Key::Z, shifted());
    assert_eq!(counts(&mut m.window), (before.0 - 2, before.1 - 1));
    assert_eq!(m.steps(), steps + 1);
}

#[test]
fn duplicate_copies_both_kinds_one_shared_span_later_in_one_step() {
    let mut m = mixed("mixed-duplicate");
    m.mix_two();
    let project = snapshot(&mut m.window);
    let audio = *project.clips.get(&m.audio[0]).unwrap();
    let audio_end = project.ends[&audio.id];
    let source = project.notes[&m.notes].clone();
    let first = audio.start.0.min(source.start.0);
    let last = audio_end.max(source.start.0 + source.length.0);
    let span = last - first;
    let before = counts(&mut m.window);
    let steps = m.steps();

    m.window.key(Key::D, primary());
    assert_eq!(counts(&mut m.window), (before.0 + 1, before.1 + 1));
    assert_eq!(m.steps(), steps + 1);

    let after = snapshot(&mut m.window);
    let copy = after
        .clips
        .values()
        .find(|clip| {
            clip.id != audio.id && clip.track == audio.track && clip.start.0 == audio.start.0 + span
        })
        .expect("the audio copy");
    assert_eq!(
        (copy.asset, copy.source_offset, copy.source_frames),
        (audio.asset, audio.source_offset, audio.source_frames)
    );
    let duplicate = after
        .notes
        .values()
        .find(|clip| clip.id != source.id && clip.start.0 == source.start.0 + span)
        .expect("the note clip copy");
    assert_eq!(duplicate.track, self::mixed_track(&source));
    assert_eq!(duplicate.length, source.length);
    assert_eq!(duplicate.notes().len(), source.notes().len());

    assert_eq!(m.audio_selection(), BTreeSet::from([copy.id]));
    assert_eq!(m.note_selection(), vec![duplicate.id]);

    m.window.key(Key::Z, primary());
    assert_eq!(counts(&mut m.window), before);
    assert_eq!(m.steps(), steps);
    assert!(m.note_selection().is_empty());
}

fn mixed_track(source: &purloom_core::NoteClip) -> TrackId {
    source.track
}

#[test]
fn escape_select_all_and_arrow_keys_treat_both_kinds_alike() {
    let mut m = mixed("mixed-keys");
    m.mix_two();
    m.window.plain(Key::Escape);
    assert!(m.note_selection().is_empty());
    assert!(m.audio_selection().is_empty());

    m.window.key(Key::A, primary());
    assert_eq!(m.audio_selection().len(), m.audio.len());
    assert_eq!(m.note_selection(), vec![m.notes]);

    m.mix_two();
    m.window.plain(Key::Right);
    assert!(
        m.note_selection().is_empty(),
        "an arrow key replaces the whole selection"
    );
    assert_eq!(m.audio_selection().len(), 1);

    m.mix_two();
    m.window.key(Key::Right, shift());
    assert_eq!(
        m.note_selection(),
        vec![m.notes],
        "extending keeps the note clip"
    );
    assert!(m.audio_selection().contains(&m.audio[0]));
}

#[test]
fn escape_cancels_a_note_clip_drag_and_an_audio_clip_drag_without_a_commit() {
    let mut m = mixed("mixed-cancel");
    let steps = m.steps();
    let start = m.window.wb().project().note_clip(m.notes).unwrap().start;
    let from = m.window.clip_center(m.notes);
    m.window.press_at(from);
    m.window.move_to(Point::new(from.x + 120.0, from.y));
    m.window.move_to(Point::new(from.x + 240.0, from.y));
    m.window.plain(Key::Escape);
    m.window.release_at(Point::new(from.x + 240.0, from.y));
    assert_eq!(
        m.window.wb().project().note_clip(m.notes).unwrap().start,
        start
    );
    assert_eq!(m.steps(), steps);

    let audio_start = m.window.wb().project().clips()[&m.audio[0]].start;
    let from = m.window.clip_center(m.audio[0]);
    m.window.press_at(from);
    m.window.move_to(Point::new(from.x + 120.0, from.y));
    m.window.move_to(Point::new(from.x + 240.0, from.y));
    m.window.plain(Key::Escape);
    m.window.release_at(Point::new(from.x + 240.0, from.y));
    assert_eq!(
        m.window.wb().project().clips()[&m.audio[0]].start,
        audio_start
    );
    assert_eq!(m.steps(), steps);
    assert!(!m.window.wb().studio().editor().busy());
}

#[test]
fn a_marquee_selects_audio_and_note_clips_together() {
    let mut m = mixed("mixed-marquee");
    let layout = m.window.arrangement().layout;
    let rows = layout.rows;
    let headers = m.window.arrangement().headers;
    let top = headers
        .iter()
        .map(|(_, rect)| rect.center().y)
        .fold(f32::MAX, f32::min);
    let bottom = headers
        .iter()
        .map(|(_, rect)| rect.center().y)
        .fold(f32::MIN, f32::max);
    let from = Point::new(rows.right() - 24.0, top);
    let to = Point::new(rows.x + 12.0, bottom);
    m.window.drag(from, to);
    assert_eq!(m.audio_selection().len(), m.audio.len());
    assert_eq!(m.note_selection(), vec![m.notes]);
    let _ = (m.track, Event::ModifiersChanged(Modifiers::default()));
}

#[test]
fn delete_acts_on_the_focused_surface_only() {
    let mut m = mixed("mixed-focus");
    m.click_notes(Modifiers::default());
    m.window.click_detail_tab("Clip");
    m.window.frame(&[]);
    assert_eq!(m.window.wb().detail(), Some(m.notes));
    m.click_audio(0, shift());
    assert_eq!(m.note_selection(), vec![m.notes]);
    assert_eq!(m.audio_selection(), BTreeSet::from([m.audio[0]]));

    let note_count = m
        .window
        .wb()
        .project()
        .note_clip(m.notes)
        .unwrap()
        .notes()
        .len();
    let inside = m.window.notes_point(100, 60);
    m.window.click(inside);
    assert!(!m.window.wb().selected_notes().is_empty());
    let steps = m.steps();
    m.window.plain(Key::Delete);
    {
        let project = m.window.wb().project();
        let clip = project.note_clip(m.notes).expect("the clip itself stays");
        assert_eq!(clip.notes().len(), note_count - 1);
        assert!(project.clips().contains_key(&m.audio[0]));
    }
    assert_eq!(m.steps(), steps + 1);

    m.window.key(Key::Z, primary());
    assert_eq!(
        m.window
            .wb()
            .project()
            .note_clip(m.notes)
            .unwrap()
            .notes()
            .len(),
        note_count
    );

    let (clips, notes) = counts(&mut m.window);
    m.window.plain(Key::Delete);
    assert_eq!(
        counts(&mut m.window),
        (clips, notes),
        "a focused Dock with nothing selected leaves the clips alone"
    );
    m.window.click_detail_tab("Clip");
    m.window.frame(&[]);
    assert_eq!(m.window.wb().detail(), None);
    m.click_audio(0, Modifiers::default());
    m.click_notes(shift());
    m.window.plain(Key::Delete);
    assert!(m.window.wb().project().note_clip(m.notes).is_none());
    assert!(!m.window.wb().project().clips().contains_key(&m.audio[0]));
}

#[test]
fn originals_stay_independent_of_their_duplicates() {
    let mut m = mixed("mixed-independent");
    m.mix_two();
    m.window.key(Key::D, primary());
    let project = snapshot(&mut m.window);
    let copies = m.note_selection();
    assert_eq!(copies.len(), 1);
    assert_ne!(copies[0], m.notes);
    let original = &project.notes[&m.notes];
    let copy = &project.notes[&copies[0]];
    assert_eq!(original.notes().len(), copy.notes().len());
    let ids: BTreeSet<_> = original
        .notes()
        .iter()
        .chain(copy.notes())
        .map(|note| note.id)
        .collect();
    assert_eq!(
        ids.len(),
        original.notes().len() * 2,
        "note ids are not shared"
    );

    m.window.plain(Key::Delete);
    let after = snapshot(&mut m.window);
    assert!(!after.notes.contains_key(&copies[0]));
    assert_eq!(after.notes[&m.notes].notes().len(), original.notes().len());
    assert!(after.clips.contains_key(&m.audio[0]));
}
