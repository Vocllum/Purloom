mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;
mod workbench_common;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use purloom_app::{arrangement_view, content_of};
use purloom_core::{open_project, Clip, ClipId, Command, NoteClip, Project, Tick, TrackId};
use purloom_gfx::{Point, Rect};
use purloom_ui::{Event, Key, Modifiers};
use window_rig::{note, path_in, primary, shifted, Window};
use workbench_common::Doubles;

const BAR: i64 = 3_840;
const SYNTH_LENGTH: i64 = 2 * BAR;
const ROW: f32 = 72.0;
const BUSY: &str = "finish the drag before editing";
const BUSY_HISTORY: &str = "finish the drag before undo or redo";

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

fn copy() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers {
            alt: true,
            ..Modifiers::default()
        }
    } else {
        Modifiers {
            control: true,
            ..Modifiers::default()
        }
    }
}

fn alt() -> Modifiers {
    Modifiers {
        alt: true,
        ..Modifiers::default()
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    audio: BTreeMap<ClipId, Clip>,
    notes: BTreeMap<ClipId, NoteClip>,
    tracks: Vec<TrackId>,
}

impl Snapshot {
    fn of(project: &Project) -> Self {
        Self {
            audio: project
                .clips()
                .iter()
                .map(|(id, clip)| (*id, *clip))
                .collect(),
            notes: project
                .note_clips()
                .iter()
                .map(|(id, clip)| (*id, clip.clone()))
                .collect(),
            tracks: project.tracks().iter().map(|track| track.id).collect(),
        }
    }

    fn audio(&self, id: ClipId) -> (TrackId, i64) {
        let clip = &self.audio[&id];
        (clip.track, clip.start.0)
    }

    fn notes(&self, id: ClipId) -> (TrackId, i64) {
        let clip = &self.notes[&id];
        (clip.track, clip.start.0)
    }

    fn ids(&self) -> BTreeSet<ClipId> {
        self.audio
            .keys()
            .chain(self.notes.keys())
            .copied()
            .collect()
    }

    fn same_content(&self, other: &Self, id: ClipId) {
        if let Some(clip) = self.audio.get(&id) {
            let then = &other.audio[&id];
            assert_eq!(
                (clip.asset, clip.source_offset, clip.source_frames),
                (then.asset, then.source_offset, then.source_frames),
                "{id:?}"
            );
        } else {
            let (clip, then) = (&self.notes[&id], &other.notes[&id]);
            assert_eq!(clip.length, then.length, "{id:?}");
            assert_eq!(clip.notes(), then.notes(), "{id:?}");
        }
    }

    fn untouched(&self, before: &Self, moved: &[ClipId]) {
        assert_eq!(self.tracks, before.tracks);
        for (id, clip) in &before.audio {
            if !moved.contains(id) {
                assert_eq!(self.audio.get(id), Some(clip), "{id:?}");
            }
        }
        for (id, clip) in &before.notes {
            if !moved.contains(id) {
                assert_eq!(self.notes.get(id), Some(clip), "{id:?}");
            }
        }
    }
}

struct Mix {
    window: Window,
    audio: Vec<ClipId>,
    tracks: Vec<TrackId>,
    synth: TrackId,
    synth_notes: ClipId,
    drum_notes: ClipId,
    base: usize,
}

fn mix(tag: &str) -> Mix {
    let mut window = Window::new(tag);
    window.hide_inspector();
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
    let tracks: Vec<TrackId> = project.tracks().iter().map(|track| track.id).collect();
    let audio: Vec<ClipId> = tracks
        .iter()
        .filter_map(|track| project.clips_on_track(*track).next().map(|clip| clip.id))
        .collect();
    assert_eq!(audio.len(), 3, "{audio:?}");
    assert_eq!(tracks.len(), 5, "{tracks:?}");
    Mix {
        window,
        audio,
        tracks,
        synth,
        synth_notes,
        drum_notes,
        base: 0,
    }
}

type Ghosts = Vec<(usize, i64, i64, bool)>;

impl Mix {
    fn add_beside(&mut self) -> ClipId {
        let asset = *self.window.wb().project().assets().keys().next().unwrap();
        let late = Command::AddClip {
            track: self.synth,
            asset,
            start: Tick(SYNTH_LENGTH + 480),
            source_offset: 0,
            source_frames: 88_200,
        };
        ClipId(self.window.edit(late).changes.created[0])
    }

    fn snapshot(&mut self) -> Snapshot {
        Snapshot::of(self.window.wb().project())
    }

    fn click(&mut self, id: ClipId, modifiers: Modifiers) {
        self.window.wait(1.0);
        let at = self.window.clip_center(id);
        self.window.click_with(at, modifiers);
    }

    fn select(&mut self, audio: ClipId, notes: ClipId) {
        self.click(audio, Modifiers::default());
        self.click(notes, shift());
        assert_eq!(self.audio_selection(), BTreeSet::from([audio]));
        assert_eq!(self.note_selection(), vec![notes]);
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

    fn edits(&mut self) -> u64 {
        self.window.wb().studio().edits()
    }

    fn busy(&mut self) -> bool {
        self.window.wb().studio().editor().busy()
    }

    fn said(&mut self) -> String {
        self.window.wb().status_message().unwrap_or_default()
    }

    fn step(&mut self) -> i64 {
        let view = self.window.wb().view_state();
        view.grid.effective(960, BAR, view.viewport.scale)
    }

    fn px(&mut self, ticks: i64) -> f32 {
        let scale = self.window.wb().view_state().viewport.scale;
        (ticks as f64 * scale).round() as f32
    }

    fn pointer(&mut self, clip: ClipId, by: (f32, f32)) -> (Point, Point) {
        self.window.wait(1.0);
        let from = self.window.clip_center(clip);
        (from, Point::new(from.x + by.0, from.y + by.1))
    }

    fn drag(&mut self, clip: ClipId, by: (f32, f32), modifiers: Modifiers) {
        let (from, to) = self.pointer(clip, by);
        self.window.drag_with(from, to, modifiers);
        self.window
            .frame(&[Event::ModifiersChanged(Modifiers::default())]);
    }

    fn hold(&mut self, clip: ClipId, by: (f32, f32), modifiers: Modifiers) -> (Point, Point) {
        let (from, to) = self.pointer(clip, by);
        self.window.frame(&[Event::PointerMoved(from)]);
        self.window.frame(&[Event::PointerPressed {
            at: from,
            modifiers,
        }]);
        let middle = Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        self.window.frame(&[Event::PointerMoved(middle)]);
        self.window.frame(&[Event::PointerMoved(to)]);
        (from, to)
    }

    fn let_go(&mut self, at: Point) {
        self.window.release_at(at);
        self.window
            .frame(&[Event::ModifiersChanged(Modifiers::default())]);
    }

    fn preview(&mut self) -> (Ghosts, Option<i64>, Vec<u64>) {
        let width = f64::from(self.window.arrangement().layout.rows.width);
        let state = self.window.wb().view_state().clone();
        let studio = self.window.wb().studio();
        let project = studio.project();
        let mut waves = Doubles::new();
        let content = content_of(project);
        let mut view = arrangement_view(
            project,
            studio.statuses(),
            &state,
            content,
            width,
            &mut waves,
        );
        studio.editor().overlay(&mut view);
        let ghosts = view
            .ghosts
            .iter()
            .map(|g| (g.track, g.start, g.end, g.copy))
            .collect();
        let dimmed = view
            .clips
            .iter()
            .filter(|c| c.dimmed)
            .map(|c| c.id)
            .collect();
        (ghosts, view.guide, dimmed)
    }

    fn saved(&mut self) -> Project {
        self.window.key(Key::S, primary());
        self.window.settle();
        open_project(&path_in(&self.window, "Smoke/project.purloom"))
            .expect("the saved project opens")
            .project
    }

    fn row(&self, track: TrackId) -> usize {
        self.tracks.iter().position(|id| *id == track).unwrap()
    }
}

fn both(before: &Snapshot, after: &Snapshot, audio: ClipId, notes: ClipId) -> (i64, i64) {
    (
        after.audio(audio).1 - before.audio(audio).1,
        after.notes(notes).1 - before.notes(notes).1,
    )
}

#[test]
fn grabbing_the_audio_clip_of_a_same_track_mixed_selection_moves_both_kinds_by_one_snapped_delta() {
    let mut m = mix("drag-same-audio");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let before = m.snapshot();
    assert_eq!(before.audio(beside), (m.synth, SYNTH_LENGTH + 480));
    assert_eq!(before.notes(notes), (m.synth, 0));
    let (steps, edits, step) = (m.steps(), m.edits(), m.step());
    assert_eq!(step, 240);

    let by = m.px(2 * step);
    m.drag(beside, (by, 0.0), Modifiers::default());
    let after = m.snapshot();
    assert_eq!(
        after.audio(beside),
        (m.synth, SYNTH_LENGTH + 480 + 2 * step)
    );
    assert_eq!(after.notes(notes), (m.synth, 2 * step));
    after.same_content(&before, beside);
    after.same_content(&before, notes);
    after.untouched(&before, &[beside, notes]);
    assert_eq!(after.ids(), before.ids());
    assert_eq!(m.steps(), steps + 1);
    assert_eq!(m.edits(), edits + 1);
    assert_eq!(m.audio_selection(), BTreeSet::from([beside]));
    assert_eq!(m.note_selection(), vec![notes]);
    assert!(m.track_selection().is_empty());
    assert!(!m.busy());

    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), before);
    assert_eq!(m.steps(), steps);
    assert_eq!(m.audio_selection(), BTreeSet::from([beside]));
    assert_eq!(m.note_selection(), vec![notes]);
    m.window.key(Key::Z, shifted());
    assert_eq!(m.snapshot(), after);
    assert_eq!(m.steps(), steps + 1);
}

#[test]
fn grabbing_the_note_clip_of_a_same_track_mixed_selection_moves_both_kinds_by_one_snapped_delta() {
    let mut m = mix("drag-same-notes");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let before = m.snapshot();
    let (steps, step) = (m.steps(), m.step());

    let by = m.px(3 * step);
    m.drag(notes, (by, 0.0), Modifiers::default());
    let after = m.snapshot();
    assert_eq!(after.notes(notes), (m.synth, 3 * step));
    assert_eq!(
        after.audio(beside),
        (m.synth, SYNTH_LENGTH + 480 + 3 * step)
    );
    after.same_content(&before, beside);
    after.same_content(&before, notes);
    after.untouched(&before, &[beside, notes]);
    assert_eq!(m.steps(), steps + 1);
    assert_eq!(m.audio_selection(), BTreeSet::from([beside]));
    assert_eq!(m.note_selection(), vec![notes]);

    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), before);
    m.window.key(Key::Z, shifted());
    assert_eq!(m.snapshot(), after);
}

#[test]
fn a_cross_track_mixed_drag_started_on_the_audio_clip_moves_both_kinds_down_one_row_and_right() {
    let mut m = mix("drag-cross-audio");
    let (audio, notes) = (m.audio[1], m.synth_notes);
    m.select(audio, notes);
    let before = m.snapshot();
    let (steps, step) = (m.steps(), m.step());
    assert_eq!(before.audio(audio).0, m.tracks[1]);
    assert_eq!(before.notes(notes).0, m.tracks[3]);

    let by = m.px(2 * step);
    m.drag(audio, (by, ROW), Modifiers::default());
    let after = m.snapshot();
    assert_eq!(after.audio(audio), (m.tracks[2], 2 * step));
    assert_eq!(after.notes(notes), (m.tracks[4], 2 * step));
    after.same_content(&before, audio);
    after.same_content(&before, notes);
    after.untouched(&before, &[audio, notes]);
    assert_eq!(m.steps(), steps + 1);
    assert_eq!(m.audio_selection(), BTreeSet::from([audio]));
    assert_eq!(m.note_selection(), vec![notes]);

    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), before);
    assert_eq!(m.steps(), steps);
    m.window.key(Key::Z, shifted());
    assert_eq!(m.snapshot(), after);
}

#[test]
fn a_cross_track_mixed_drag_started_on_the_note_clip_moves_both_kinds_up_and_the_group_keeps_its_rows(
) {
    let mut m = mix("drag-cross-notes");
    let (audio, notes) = (m.audio[1], m.synth_notes);
    m.select(audio, notes);
    let before = m.snapshot();
    let steps = m.steps();

    m.drag(notes, (0.0, -2.0 * ROW), Modifiers::default());
    let after = m.snapshot();
    assert_eq!(
        after.audio(audio),
        (m.tracks[0], 0),
        "the audio clip stops on the top row, the group one row up"
    );
    assert_eq!(after.notes(notes), (m.tracks[2], 0));
    after.same_content(&before, audio);
    after.same_content(&before, notes);
    after.untouched(&before, &[audio, notes]);
    assert_eq!(m.steps(), steps + 1);

    let top = m.snapshot();
    m.drag(notes, (0.0, 9.0 * ROW), Modifiers::default());
    let low = m.snapshot();
    assert_eq!(low.audio(audio), (m.tracks[2], 0));
    assert_eq!(
        low.notes(notes),
        (m.tracks[4], 0),
        "a pointer below the last track stops at the last row"
    );
    assert_eq!(m.steps(), steps + 2);

    m.drag(notes, (0.0, 3.0 * ROW), Modifiers::default());
    assert_eq!(
        m.snapshot(),
        low,
        "the note clip is already on the last row"
    );
    assert_eq!(m.steps(), steps + 2);

    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), top);
    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), before);
    assert_eq!(m.steps(), steps);
}

#[test]
fn the_rows_are_limited_by_the_clip_of_the_group_that_was_not_grabbed() {
    let mut m = mix("drag-rows");
    let (audio, notes) = (m.audio[1], m.synth_notes);
    m.select(audio, notes);
    let before = m.snapshot();
    let steps = m.steps();

    m.drag(audio, (0.0, 9.0 * ROW), Modifiers::default());
    let low = m.snapshot();
    assert_eq!(low.audio(audio), (m.tracks[2], 0));
    assert_eq!(
        low.notes(notes),
        (m.tracks[4], 0),
        "the note clip stops on the last row and the audio clip stops with it"
    );
    assert_eq!(m.steps(), steps + 1);

    m.drag(notes, (0.0, -9.0 * ROW), Modifiers::default());
    let high = m.snapshot();
    assert_eq!(high.audio(audio), (m.tracks[0], 0));
    assert_eq!(
        high.notes(notes),
        (m.tracks[2], 0),
        "the audio clip stops on the first row and the note clip stops with it"
    );
    assert_eq!(m.steps(), steps + 2);
    high.same_content(&before, audio);
    high.same_content(&before, notes);

    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), low);
    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), before);
}

#[test]
fn the_group_stops_where_the_first_clip_of_either_kind_stops_and_keeps_its_offsets() {
    let mut m = mix("drag-limits");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let (steps, step) = (m.steps(), m.step());
    let gap = SYNTH_LENGTH + 480;

    let start = m.snapshot();
    let left = m.px(-20 * step);
    m.drag(beside, (left, 0.0), Modifiers::default());
    assert_eq!(m.snapshot(), start, "the note clip is at tick 0");
    assert_eq!(m.steps(), steps, "a drag that cannot move leaves no step");

    let by = m.px(2 * step);
    m.drag(beside, (by, 0.0), Modifiers::default());
    let moved = m.snapshot();
    assert_eq!(both(&start, &moved, beside, notes), (2 * step, 2 * step));
    assert_eq!(m.steps(), steps + 1);

    let left = m.px(-10 * step);
    m.drag(beside, (left, 0.0), Modifiers::default());
    let back = m.snapshot();
    assert_eq!(back.notes(notes).1, 0);
    assert_eq!(back.audio(beside).1, gap, "the audio clip keeps its offset");
    assert_eq!(back, start);
    assert_eq!(m.steps(), steps + 2);

    let left = m.px(-5 * step);
    m.drag(notes, (left, 0.0), Modifiers::default());
    assert_eq!(m.snapshot(), start);
    assert_eq!(m.steps(), steps + 2);

    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), moved);
    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), start);
    assert_eq!(m.steps(), steps);
}

#[test]
fn the_grabbed_clip_snaps_to_the_grid_and_the_rest_of_the_group_keeps_its_offsets() {
    let mut m = mix("drag-snap");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.window.edit(Command::MoveNoteClipTo {
        id: notes,
        track: m.synth,
        start: Tick(15),
    });
    m.select(beside, notes);
    let before = m.snapshot();
    let (steps, step) = (m.steps(), m.step());
    let gap = before.audio(beside).1 - before.notes(notes).1;
    assert_eq!(before.notes(notes).1, 15);

    let by = m.px(step);
    m.drag(beside, (by, 0.0), Modifiers::default());
    let after = m.snapshot();
    assert_eq!(after.audio(beside).1, SYNTH_LENGTH + 480 + step);
    assert_eq!(after.notes(notes).1, 15 + step);
    assert_eq!(after.audio(beside).1 - after.notes(notes).1, gap);
    assert_eq!(m.steps(), steps + 1);

    m.drag(notes, (by, 0.0), Modifiers::default());
    let then = m.snapshot();
    assert_eq!(
        then.notes(notes).1 % step,
        0,
        "the grabbed note clip lands on the grid"
    );
    assert_eq!(then.audio(beside).1 - then.notes(notes).1, gap);
    assert_ne!(
        then.audio(beside).1 % step,
        0,
        "the audio clip only follows"
    );
    assert_eq!(m.steps(), steps + 2);
}

#[test]
fn shift_turns_the_snap_off_for_the_whole_mixed_drag() {
    let mut m = mix("drag-free");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let before = m.snapshot();
    let steps = m.steps();

    m.drag(beside, (16.0, 0.0), shift());
    let after = m.snapshot();
    let delta = after.audio(beside).1 - before.audio(beside).1;
    let scale = m.window.wb().view_state().viewport.scale;
    let expected = (16.0 / scale).round() as i64;
    assert_eq!(after.notes(notes).1 - before.notes(notes).1, delta);
    assert_ne!(delta % 240, 0, "{delta}");
    assert!((delta - expected).abs() <= 1, "{delta} vs {expected}");
    assert_eq!(m.steps(), steps + 1);
}

#[test]
fn a_copy_drag_of_a_mixed_selection_adds_both_kinds_in_one_step_and_selects_the_copies() {
    let mut m = mix("drag-copy");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let before = m.snapshot();
    let (steps, step) = (m.steps(), m.step());

    let by = m.px(2 * step);
    m.drag(beside, (by, ROW), copy());
    let after = m.snapshot();
    assert_eq!(after.audio.len(), before.audio.len() + 1);
    assert_eq!(after.notes.len(), before.notes.len() + 1);
    assert_eq!(m.steps(), steps + 1);
    after.untouched(&before, &[]);

    let made: BTreeSet<ClipId> = after.ids().difference(&before.ids()).copied().collect();
    let audio_copy = *after.audio.keys().find(|id| made.contains(id)).unwrap();
    let note_copy = *after.notes.keys().find(|id| made.contains(id)).unwrap();
    assert_eq!(made, BTreeSet::from([audio_copy, note_copy]));
    let row = m.row(m.synth);
    assert_eq!(
        after.audio(audio_copy),
        (m.tracks[row + 1], SYNTH_LENGTH + 480 + 2 * step)
    );
    assert_eq!(after.notes(note_copy), (m.tracks[row + 1], 2 * step));
    let (source, copy) = (&before.audio[&beside], &after.audio[&audio_copy]);
    assert_eq!(
        (copy.asset, copy.source_offset, copy.source_frames),
        (source.asset, source.source_offset, source.source_frames)
    );
    let (source, copy) = (&before.notes[&notes], &after.notes[&note_copy]);
    assert_eq!(copy.length, source.length);
    let rows = |clip: &NoteClip| -> Vec<(i64, i64, u8, u8)> {
        clip.notes()
            .iter()
            .map(|n| (n.start.0, n.length.0, n.key, n.velocity))
            .collect()
    };
    assert_eq!(rows(copy), rows(source));

    assert_eq!(m.audio_selection(), BTreeSet::from([audio_copy]));
    assert_eq!(m.note_selection(), vec![note_copy]);
    assert!(m.track_selection().is_empty());

    m.window.key(Key::Z, primary());
    assert_eq!(m.snapshot(), before);
    assert_eq!(m.steps(), steps);
    assert!(m.note_selection().is_empty());
    m.window.key(Key::Z, shifted());
    assert_eq!(m.snapshot(), after);
    assert_eq!(m.steps(), steps + 1);
}

#[test]
fn a_copy_drag_without_any_displacement_still_copies_both_kinds_in_place() {
    let mut m = mix("drag-copy-here");
    let (audio, notes) = (m.audio[2], m.synth_notes);
    m.select(audio, notes);
    let before = m.snapshot();
    let steps = m.steps();

    m.drag(audio, (6.0, 0.0), copy());
    let after = m.snapshot();
    assert_eq!(after.audio.len(), before.audio.len() + 1);
    assert_eq!(after.notes.len(), before.notes.len() + 1);
    assert_eq!(m.steps(), steps + 1);
    after.untouched(&before, &[]);
    let made: Vec<ClipId> = after.ids().difference(&before.ids()).copied().collect();
    assert_eq!(made.len(), 2);
    let audio_copy = *made.iter().find(|id| after.audio.contains_key(id)).unwrap();
    let note_copy = *made.iter().find(|id| after.notes.contains_key(id)).unwrap();
    assert_eq!(after.audio(audio_copy), before.audio(audio));
    assert_eq!(after.notes(note_copy), before.notes(notes));
    assert_eq!(m.audio_selection(), BTreeSet::from([audio_copy]));
    assert_eq!(m.note_selection(), vec![note_copy]);
}

#[test]
fn the_preview_shows_a_ghost_for_each_kind_and_exists_only_while_the_drag_runs() {
    let mut m = mix("drag-preview");
    let (audio, notes) = (m.audio[1], m.synth_notes);
    m.select(audio, notes);
    let before = m.snapshot();
    let step = m.step();
    let (ghosts, guide, dimmed) = m.preview();
    assert!(ghosts.is_empty() && guide.is_none() && dimmed.is_empty());

    let by = m.px(2 * step);
    let (_, to) = m.hold(audio, (by, ROW), Modifiers::default());
    assert!(m.busy());
    let (ghosts, guide, dimmed) = m.preview();
    let audio_end = before.audio[&audio].start.0 + BAR;
    let note_end = SYNTH_LENGTH;
    assert_eq!(
        ghosts,
        [
            (2, 2 * step, audio_end + 2 * step, false),
            (4, 2 * step, note_end + 2 * step, false)
        ]
    );
    assert_eq!(guide, Some(2 * step));
    let mut both = vec![audio.0, notes.0];
    both.sort_unstable();
    assert_eq!(dimmed, both);
    assert_eq!(
        m.snapshot(),
        before,
        "nothing is written while the drag runs"
    );

    m.window.frame(&[Event::ModifiersChanged(copy())]);
    let (ghosts, _, dimmed) = m.preview();
    assert_eq!(ghosts.len(), 2);
    assert!(ghosts.iter().all(|g| g.3), "{ghosts:?}");
    assert!(dimmed.is_empty(), "a copy leaves the originals bright");

    m.window
        .frame(&[Event::ModifiersChanged(Modifiers::default())]);
    m.let_go(to);
    let (ghosts, guide, dimmed) = m.preview();
    assert!(ghosts.is_empty() && guide.is_none() && dimmed.is_empty());
    assert!(!m.busy());
    let after = m.snapshot();
    assert_eq!(
        after.audio(audio),
        (m.tracks[2], 2 * step),
        "the ghost is what lands"
    );
    assert_eq!(after.notes(notes), (m.tracks[4], 2 * step));
}

#[test]
fn escape_cancels_a_mixed_drag_and_keeps_both_selections_and_the_project() {
    let mut m = mix("drag-escape");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let before = m.snapshot();
    let (steps, edits, step) = (m.steps(), m.edits(), m.step());

    let by = m.px(3 * step);
    let (_, to) = m.hold(beside, (by, ROW), Modifiers::default());
    assert!(m.busy());
    m.window.plain(Key::Escape);
    assert!(!m.busy());
    assert_eq!(m.audio_selection(), BTreeSet::from([beside]));
    assert_eq!(m.note_selection(), vec![notes]);
    let (ghosts, guide, dimmed) = m.preview();
    assert!(ghosts.is_empty() && guide.is_none() && dimmed.is_empty());

    m.window
        .frame(&[Event::PointerMoved(Point::new(to.x + 40.0, to.y))]);
    m.let_go(Point::new(to.x + 40.0, to.y));
    assert_eq!(m.snapshot(), before);
    assert_eq!((m.steps(), m.edits()), (steps, edits));
    assert_eq!(m.audio_selection(), BTreeSet::from([beside]));
    assert_eq!(m.note_selection(), vec![notes]);

    let by = m.px(step);
    m.drag(beside, (by, 0.0), Modifiers::default());
    assert_eq!(m.steps(), steps + 1, "the next drag works as usual");

    m.window.plain(Key::Escape);
    assert!(m.audio_selection().is_empty() && m.note_selection().is_empty());
}

#[test]
fn losing_the_pointer_capture_or_the_window_focus_cancels_a_mixed_drag_without_a_commit() {
    let mut m = mix("drag-focus");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let before = m.snapshot();
    let (steps, edits, step) = (m.steps(), m.edits(), m.step());
    let by = m.px(3 * step);

    let (_, to) = m.hold(notes, (by, ROW), Modifiers::default());
    assert!(m.busy());
    m.window.frame(&[Event::Focus(false)]);
    m.window.frame(&[]);
    assert!(!m.busy());
    m.let_go(to);
    assert_eq!(m.snapshot(), before);
    assert_eq!((m.steps(), m.edits()), (steps, edits));
    assert_eq!(m.audio_selection(), BTreeSet::from([beside]));
    assert_eq!(m.note_selection(), vec![notes]);

    let (_, to) = m.hold(beside, (by, ROW), Modifiers::default());
    assert!(m.busy());
    m.window.ui.capture_lost();
    m.window.frame(&[]);
    m.window.frame(&[]);
    assert!(!m.busy());
    m.let_go(to);
    assert_eq!(m.snapshot(), before);
    assert_eq!((m.steps(), m.edits()), (steps, edits));
    let (ghosts, guide, dimmed) = m.preview();
    assert!(ghosts.is_empty() && guide.is_none() && dimmed.is_empty());

    m.drag(notes, (by, 0.0), Modifiers::default());
    assert_eq!(m.steps(), steps + 1);
}

#[test]
fn switching_the_project_during_a_mixed_drag_leaves_the_new_project_untouched() {
    let mut other = mix("drag-switch-other");
    other.window.key(Key::S, primary());
    other.window.settle();
    let folder = path_in(&other.window, "Smoke");
    let untouched = other.snapshot();

    let mut m = mix("drag-switch");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    m.window.key(Key::S, primary());
    m.window.settle();
    assert!(!m.window.wb().studio().is_dirty());
    let step = m.step();
    let by = m.px(3 * step);

    let (_, to) = m.hold(beside, (by, ROW), Modifiers::default());
    assert!(m.busy());
    m.window.wb().open_in_background(folder);
    m.window.settle();
    assert!(!m.busy(), "a new project starts without a gesture");
    m.window
        .frame(&[Event::PointerMoved(Point::new(to.x + 30.0, to.y))]);
    m.let_go(Point::new(to.x + 30.0, to.y));
    m.window.settle();

    assert_eq!(m.snapshot(), untouched);
    assert_eq!(m.steps(), 0);
    assert!(!m.window.wb().studio().is_dirty());
    assert!(m.audio_selection().is_empty());
    assert!(m.note_selection().is_empty());
    let (ghosts, guide, dimmed) = m.preview();
    assert!(ghosts.is_empty() && guide.is_none() && dimmed.is_empty());

    let audio = m.audio[1];
    m.click(audio, Modifiers::default());
    let step = m.step();
    let by = m.px(step);
    m.drag(audio, (by, 0.0), Modifiers::default());
    assert_eq!(m.snapshot().audio(audio).1, step);
    assert_eq!(m.steps(), 1);
}

#[test]
fn edits_and_history_steps_are_refused_while_a_drag_runs_and_the_drag_still_commits_once() {
    let mut m = mix("drag-refuse");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let before = m.snapshot();
    let (steps, step) = (m.steps(), m.step());
    let by = m.px(2 * step);

    let (_, to) = m.hold(beside, (by, 0.0), Modifiers::default());
    assert!(m.busy());
    m.window.key(Key::Z, primary());
    assert!(m.said().contains(BUSY_HISTORY), "{:?}", m.said());
    assert!(m.busy());
    for (key, modifiers) in [
        (Key::Delete, Modifiers::default()),
        (Key::D, primary()),
        (Key::Right, alt()),
    ] {
        m.window.key(key, modifiers);
        assert_eq!(m.snapshot(), before, "{key:?}");
        assert_eq!(m.steps(), steps, "{key:?}");
        assert!(m.busy(), "{key:?}");
        assert!(m.said().contains(BUSY), "{key:?} {:?}", m.said());
        assert_eq!(m.audio_selection(), BTreeSet::from([beside]), "{key:?}");
        assert_eq!(m.note_selection(), vec![notes], "{key:?}");
    }
    m.let_go(to);
    let after = m.snapshot();
    assert_eq!(both(&before, &after, beside, notes), (2 * step, 2 * step));
    assert_eq!(m.steps(), steps + 1);
    assert!(!m.busy());
    assert_eq!(m.audio_selection(), BTreeSet::from([beside]));
    assert_eq!(m.note_selection(), vec![notes]);
}

#[test]
fn a_selection_change_during_a_drag_does_not_change_what_the_drag_moves() {
    let mut m = mix("drag-capture");
    let beside = m.add_beside();
    let notes = m.synth_notes;
    m.select(beside, notes);
    let before = m.snapshot();
    let (steps, step) = (m.steps(), m.step());
    let by = m.px(2 * step);

    let (_, to) = m.hold(beside, (by, 0.0), Modifiers::default());
    m.window.plain(Key::Down);
    m.window.frame(&[Event::PointerMoved(to)]);
    assert_eq!(m.note_selection(), vec![m.drum_notes]);
    assert!(m.audio_selection().is_empty());
    m.let_go(to);

    let after = m.snapshot();
    assert_eq!(both(&before, &after, beside, notes), (2 * step, 2 * step));
    assert_eq!(after.notes(m.drum_notes), before.notes(m.drum_notes));
    assert_eq!(m.steps(), steps + 1);
    assert_eq!(m.note_selection(), vec![m.drum_notes]);
}

#[test]
fn dragging_an_unselected_clip_replaces_both_selections_and_moves_only_that_clip() {
    let mut m = mix("drag-replace");
    let (audio, notes) = (m.audio[1], m.synth_notes);
    m.select(audio, notes);
    let before = m.snapshot();
    let (steps, step) = (m.steps(), m.step());
    let by = m.px(step);

    let other = m.audio[2];
    m.drag(other, (by, 0.0), Modifiers::default());
    let after = m.snapshot();
    assert_eq!(after.audio(other).1, step);
    assert_eq!(after.audio(audio), before.audio(audio));
    assert_eq!(after.notes(notes), before.notes(notes));
    assert_eq!(m.audio_selection(), BTreeSet::from([other]));
    assert!(m.note_selection().is_empty());
    assert_eq!(m.steps(), steps + 1);

    m.select(audio, notes);
    let drums = m.drum_notes;
    m.drag(drums, (by, 0.0), Modifiers::default());
    let then = m.snapshot();
    assert_eq!(then.notes(drums).1, step);
    assert_eq!(then.audio(audio), after.audio(audio));
    assert_eq!(then.notes(notes), after.notes(notes));
    assert_eq!(m.note_selection(), vec![drums]);
    assert!(m.audio_selection().is_empty());
    assert_eq!(m.steps(), steps + 2);
}

#[test]
fn a_single_kind_selection_drags_exactly_as_before() {
    let mut m = mix("drag-single");
    let (first, second) = (m.audio[0], m.audio[1]);
    m.click(first, Modifiers::default());
    m.click(second, shift());
    let before = m.snapshot();
    let (steps, step) = (m.steps(), m.step());
    let by = m.px(2 * step);
    m.drag(second, (by, ROW), Modifiers::default());
    let after = m.snapshot();
    assert_eq!(after.audio(first), (m.tracks[1], 2 * step));
    assert_eq!(after.audio(second), (m.tracks[2], 2 * step));
    after.untouched(&before, &[first, second]);
    assert_eq!(m.steps(), steps + 1);
    assert!(m.note_selection().is_empty());

    let (synth_notes, drum_notes) = (m.synth_notes, m.drum_notes);
    m.click(synth_notes, Modifiers::default());
    m.click(drum_notes, shift());
    let before = m.snapshot();
    m.drag(synth_notes, (by, -ROW), Modifiers::default());
    let after = m.snapshot();
    assert_eq!(after.notes(synth_notes), (m.tracks[2], 2 * step));
    assert_eq!(after.notes(drum_notes), (m.tracks[3], 2 * step));
    after.untouched(&before, &[synth_notes, drum_notes]);
    assert_eq!(m.steps(), steps + 2);
    assert!(m.audio_selection().is_empty());
    assert_eq!(
        m.note_selection().into_iter().collect::<BTreeSet<_>>(),
        BTreeSet::from([synth_notes, drum_notes])
    );
}

#[test]
fn a_copy_drag_of_one_kind_copies_only_that_kind_and_selects_the_copy() {
    let mut m = mix("drag-copy-single");
    let (audio, notes) = (m.audio[0], m.synth_notes);
    let step = m.step();
    let by = m.px(2 * step);

    m.click(audio, Modifiers::default());
    let before = m.snapshot();
    let steps = m.steps();
    m.drag(audio, (by, 0.0), copy());
    let after = m.snapshot();
    assert_eq!(after.audio.len(), before.audio.len() + 1);
    assert_eq!(after.notes, before.notes);
    let made = *after
        .audio
        .keys()
        .find(|id| !before.audio.contains_key(id))
        .unwrap();
    assert_eq!(after.audio(made), (before.audio(audio).0, 2 * step));
    assert_eq!(m.audio_selection(), BTreeSet::from([made]));
    assert!(m.note_selection().is_empty());
    assert_eq!(m.steps(), steps + 1);

    m.click(notes, Modifiers::default());
    let before = m.snapshot();
    m.drag(notes, (by, 0.0), copy());
    let after = m.snapshot();
    assert_eq!(after.notes.len(), before.notes.len() + 1);
    assert_eq!(after.audio, before.audio);
    let made = *after
        .notes
        .keys()
        .find(|id| !before.notes.contains_key(id))
        .unwrap();
    assert_eq!(after.notes(made), (before.notes(notes).0, 2 * step));
    assert_eq!(m.note_selection(), vec![made]);
    assert!(m.audio_selection().is_empty());
    assert_eq!(m.steps(), steps + 2);
    after.same_content(&before, notes);
}

fn edge(window: &mut Window, clip: ClipId) -> Point {
    let rect: Rect = window
        .arrangement()
        .clips
        .iter()
        .find(|(id, _)| *id == clip.0)
        .map(|(_, rect)| *rect)
        .expect("a visible clip");
    Point::new(rect.right() - 2.0, rect.center().y)
}

#[test]
fn the_edge_handles_still_trim_the_audio_clip_and_resize_the_note_clip_of_a_mixed_selection() {
    let mut m = mix("drag-edges");
    let (audio, notes) = (m.audio[1], m.synth_notes);
    m.select(audio, notes);
    let before = m.snapshot();
    let steps = m.steps();

    m.window.wait(1.0);
    let from = edge(&mut m.window, audio);
    m.window.drag_with(
        from,
        Point::new(from.x - 60.0, from.y),
        Modifiers::default(),
    );
    let trimmed = m.snapshot();
    let (was, now) = (&before.audio[&audio], &trimmed.audio[&audio]);
    assert_eq!(
        (now.track, now.start, now.source_offset),
        (was.track, was.start, was.source_offset)
    );
    assert!(now.source_frames < was.source_frames, "{now:?}");
    assert_eq!(trimmed.notes, before.notes);
    assert_eq!(m.steps(), steps + 1);
    assert_eq!(m.audio_selection(), BTreeSet::from([audio]));
    assert_eq!(m.note_selection(), vec![notes]);

    m.window.wait(1.0);
    let from = edge(&mut m.window, notes);
    m.window.drag_with(
        from,
        Point::new(from.x - 60.0, from.y),
        Modifiers::default(),
    );
    let resized = m.snapshot();
    let (was, now) = (&before.notes[&notes], &resized.notes[&notes]);
    assert_eq!((now.track, now.start), (was.track, was.start));
    assert!(now.length.0 < was.length.0, "{now:?}");
    assert_eq!(now.notes(), was.notes());
    assert_eq!(resized.audio, trimmed.audio);
    assert_eq!(m.steps(), steps + 2);
    assert_eq!(m.audio_selection(), BTreeSet::from([audio]));
    assert_eq!(m.note_selection(), vec![notes]);
}

#[test]
fn a_saved_and_reopened_project_keeps_the_dragged_audio_and_note_clips_with_the_same_ids() {
    let mut m = mix("drag-reopen");
    let (audio, notes) = (m.audio[1], m.synth_notes);
    m.select(audio, notes);
    let step = m.step();
    let by = m.px(2 * step);
    m.drag(audio, (by, ROW), Modifiers::default());
    let live = m.snapshot();
    assert_eq!(live.audio(audio), (m.tracks[2], 2 * step));
    assert_eq!(live.notes(notes), (m.tracks[4], 2 * step));

    let saved = m.saved();
    assert_eq!(Snapshot::of(&saved), live);

    let folder = path_in(&m.window, "Smoke");
    let mut again = Window::new("drag-reopen-second");
    again.hide_inspector();
    again.wb().open_in_background(folder);
    again.settle();
    again.frame(&[]);
    assert_eq!(Snapshot::of(again.wb().project()), live);
    assert_eq!(again.wb().studio().history().undo_len(), 0);
    assert!(again.wb().editor().selection().clips.is_empty());
    assert!(again.wb().selected_note_clips().is_empty());
    let scale = again.wb().view_state().viewport.scale;
    let rows = again.arrangement().layout.rows;
    for (id, start) in [(audio, live.audio(audio).1), (notes, live.notes(notes).1)] {
        let rect = again
            .arrangement()
            .clips
            .iter()
            .find(|(clip, _)| *clip == id.0)
            .map(|(_, rect)| *rect)
            .expect("a visible clip");
        let left = rows.x + (start as f64 * scale) as f32;
        assert!((rect.x - left).abs() < 0.6, "{id:?} {rect:?} {left}");
    }
}

fn rounded(window: &mut Window, id: ClipId) -> String {
    let found = window.arrangement().clips;
    found
        .iter()
        .find(|(clip, _)| *clip == id.0)
        .map_or_else(|| "-".to_owned(), |(_, rect)| format!("{}", rect.x.round()))
}

fn dump(m: &mut Mix, label: &str, out: &mut String) {
    m.window.frame(&[]);
    let steps = m.steps() - m.base;
    let audio: Vec<u64> = m.audio_selection().iter().map(|id| id.0).collect();
    let notes: Vec<u64> = m.note_selection().iter().map(|id| id.0).collect();
    writeln!(
        out,
        "  {label} steps={steps} selection audio={audio:?} notes={notes:?}"
    )
    .unwrap();
    let snapshot = m.snapshot();
    for (id, clip) in &snapshot.audio {
        let (row, x) = (m.row(clip.track), rounded(&mut m.window, *id));
        writeln!(
            out,
            "  {label} clip={} track={} row={row} start={} frames={} x={x}",
            id.0, clip.track.0, clip.start.0, clip.source_frames
        )
        .unwrap();
    }
    for (id, clip) in &snapshot.notes {
        let (row, x) = (m.row(clip.track), rounded(&mut m.window, *id));
        writeln!(
            out,
            "  {label} notes={} track={} row={row} start={} length={} rows={} x={x}",
            id.0,
            clip.track.0,
            clip.start.0,
            clip.length.0,
            clip.notes().len()
        )
        .unwrap();
    }
}

struct Card {
    out: String,
}

impl Card {
    fn scenario(&mut self, name: &str, text: &str) -> Mix {
        writeln!(self.out, "scenario {name}\n  {text}").unwrap();
        let mut m = mix(&format!("card-{name}"));
        m.base = m.steps();
        dump(&mut m, "before", &mut self.out);
        m
    }

    fn both(&mut self, m: &mut Mix) {
        let (audio, notes) = (m.audio[1], m.synth_notes);
        let at = m.window.clip_center(audio);
        writeln!(self.out, "  select click {} {}", at.x, at.y).unwrap();
        m.click(audio, Modifiers::default());
        let at = m.window.clip_center(notes);
        writeln!(self.out, "  select shift-click {} {}", at.x, at.y).unwrap();
        m.click(notes, shift());
    }

    fn drag(&mut self, m: &mut Mix, clip: ClipId, by: (f32, f32), modifiers: &str) {
        m.window.wait(1.0);
        let from = m.window.clip_center(clip);
        let to = Point::new(from.x + by.0, from.y + by.1);
        writeln!(
            self.out,
            "  drag press={} {} release={} {} modifiers={modifiers}",
            from.x, from.y, to.x, to.y
        )
        .unwrap();
        let held = match modifiers {
            "copy" => copy(),
            _ => Modifiers::default(),
        };
        m.window.drag_with(from, to, held);
        m.window
            .frame(&[Event::ModifiersChanged(Modifiers::default())]);
    }

    fn history(&mut self, m: &mut Mix) {
        m.window.key(Key::Z, primary());
        dump(m, "undo", &mut self.out);
        m.window.key(Key::Z, shifted());
        dump(m, "redo", &mut self.out);
    }
}

fn card() -> String {
    let mut c = Card { out: String::new() };
    let platform = if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    writeln!(
        c.out,
        "card_version 1\ngenerated_on {platform}\nwindow {}x{} scale 1\ncopy_modifier linux=ctrl windows=ctrl macos=alt\nshift_inverts_snap yes\nsteps are relative to the freshly opened project\nx is the left edge of the clip in window pixels\nrow is the index of the track\nthe release point decides, the path between press and release does not\nmodifiers=copy means the copy_modifier of the platform",
        window_rig::SIZE.0,
        window_rig::SIZE.1
    )
    .unwrap();
    let mut probe = mix("card-geometry");
    let (scale, step) = (probe.window.wb().view_state().viewport.scale, probe.step());
    writeln!(c.out, "px_per_tick {scale}\ngrid_step {step}").unwrap();
    let names = [
        ("audio-0", probe.audio[0]),
        ("audio-1", probe.audio[1]),
        ("audio-2", probe.audio[2]),
        ("notes-synth", probe.synth_notes),
        ("notes-drums", probe.drum_notes),
    ];
    for (name, id) in names {
        let at = probe.window.clip_center(id);
        writeln!(c.out, "point {name} id={} {} {}", id.0, at.x, at.y).unwrap();
    }
    let two = probe.px(2 * step);
    let three = probe.px(3 * step);

    let mut m = c.scenario(
        "horizontal-from-audio",
        "both kinds stay on their tracks and move two grid steps",
    );
    c.both(&mut m);
    let grab = m.audio[1];
    c.drag(&mut m, grab, (two, 0.0), "none");
    dump(&mut m, "after", &mut c.out);
    c.history(&mut m);
    let saved = m.saved();
    let live = m.snapshot();
    assert_eq!(Snapshot::of(&saved), live);
    dump(&mut m, "saved", &mut c.out);

    let mut m = c.scenario(
        "horizontal-from-notes",
        "the note clip is grabbed, three grid steps",
    );
    c.both(&mut m);
    let grab = m.synth_notes;
    c.drag(&mut m, grab, (three, 0.0), "none");
    dump(&mut m, "after", &mut c.out);
    c.history(&mut m);

    let mut m = c.scenario(
        "down-one-row-from-audio",
        "both kinds move one row down and two grid steps right",
    );
    c.both(&mut m);
    let grab = m.audio[1];
    c.drag(&mut m, grab, (two, ROW), "none");
    dump(&mut m, "after", &mut c.out);
    c.history(&mut m);
    m.saved();
    dump(&mut m, "saved", &mut c.out);

    let mut m = c.scenario(
        "up-two-rows-from-notes",
        "the audio clip is on row 1, so the group moves one row up only",
    );
    c.both(&mut m);
    let grab = m.synth_notes;
    c.drag(&mut m, grab, (0.0, -2.0 * ROW), "none");
    dump(&mut m, "after", &mut c.out);
    c.history(&mut m);

    let mut m = c.scenario(
        "left-limit-from-audio",
        "right two steps, then ten steps left stops at tick 0 of both kinds",
    );
    c.both(&mut m);
    let grab = m.audio[1];
    c.drag(&mut m, grab, (two, 0.0), "none");
    dump(&mut m, "after-right", &mut c.out);
    let left = m.px(-10 * step);
    let grab = m.audio[1];
    c.drag(&mut m, grab, (left, 0.0), "none");
    dump(&mut m, "after-left", &mut c.out);

    let mut m = c.scenario(
        "copy-from-audio",
        "the copy modifier adds one audio and one note clip two grid steps right",
    );
    c.both(&mut m);
    let grab = m.audio[1];
    c.drag(&mut m, grab, (two, 0.0), "copy");
    dump(&mut m, "after", &mut c.out);
    c.history(&mut m);

    let mut m = c.scenario(
        "escape-cancel",
        "press, move, Escape, move, release: nothing changes and both stay selected",
    );
    c.both(&mut m);
    m.window.wait(1.0);
    let from = m.window.clip_center(m.audio[1]);
    let to = Point::new(from.x + two, from.y + ROW);
    writeln!(
        c.out,
        "  hold press={} {} move={} {} then Escape then release={} {}",
        from.x,
        from.y,
        to.x,
        to.y,
        to.x + 20.0,
        to.y
    )
    .unwrap();
    let (_, to) = m.hold(m.audio[1], (two, ROW), Modifiers::default());
    m.window.plain(Key::Escape);
    m.window
        .frame(&[Event::PointerMoved(Point::new(to.x + 20.0, to.y))]);
    m.let_go(Point::new(to.x + 20.0, to.y));
    dump(&mut m, "after", &mut c.out);

    let mut m = c.scenario(
        "unselected-replaces",
        "an unselected audio clip is grabbed while a mixed selection exists",
    );
    c.both(&mut m);
    let grab = m.audio[0];
    c.drag(&mut m, grab, (two, 0.0), "none");
    dump(&mut m, "after", &mut c.out);
    c.history(&mut m);
    c.out
}

#[test]
fn the_real_window_card_lists_the_known_points_and_the_expected_fields_of_every_scenario() {
    let text = card();
    for line in [
        "point audio-0 id=3 563 246",
        "point audio-1 id=6 563 318",
        "point audio-2 id=9 563 390",
        "point notes-synth id=35 663.5 462",
        "point notes-drums id=59 563 534",
        "window 1280x720 scale 1",
        "grid_step 240",
    ] {
        assert!(text.lines().any(|found| found == line), "{line}\n{text}");
    }
    let names: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("scenario "))
        .collect();
    assert_eq!(
        names,
        [
            "horizontal-from-audio",
            "horizontal-from-notes",
            "down-one-row-from-audio",
            "up-two-rows-from-notes",
            "left-limit-from-audio",
            "copy-from-audio",
            "escape-cancel",
            "unselected-replaces",
        ]
    );
    let has = |needle: &str| text.lines().any(|line| line.contains(needle));
    assert!(
        has("after steps=1 selection audio=[6] notes=[35]"),
        "{text}"
    );
    assert!(has("after clip=6 track=5 row=1 start=480"), "{text}");
    assert!(has("after notes=35 track=10 row=3 start=480"), "{text}");
    assert!(has("after clip=6 track=8 row=2 start=480"), "{text}");
    assert!(has("after notes=35 track=39 row=4 start=480"), "{text}");
    assert!(has("after-left steps=2"), "{text}");
    assert!(has("undo steps=0"), "{text}");
    assert!(has("redo steps=1"), "{text}");
    assert!(
        has("after steps=0 selection audio=[6] notes=[35]"),
        "{text}"
    );
}

#[test]
#[ignore = "prints the real-window card and writes it when PLUTO_MIXED_DRAG_DIR names a folder"]
fn write_the_real_window_card() {
    let text = card();
    println!("CARD-BEGIN\n{text}CARD-END");
    if let Ok(dir) = std::env::var("PLUTO_MIXED_DRAG_DIR") {
        let dir = PathBuf::from(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("mixed-drag-card.txt"), text).unwrap();
    }
}
