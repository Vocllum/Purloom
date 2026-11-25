mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::{open_project, AssetId, ClipId, Command, LauncherSlot, Project, TrackId};
use purloom_gfx::Point;
use purloom_ui::theme::{MENU_ROW_HEIGHT, MENU_SEPARATOR_HEIGHT};
use purloom_ui::{Key, Modifiers};
use window_rig::{note, path_in, primary, Window};

const BAR: i64 = 3_840;

#[derive(Clone, Copy)]
struct Entry {
    index: usize,
    rules_above: usize,
}

const TRACK_DELETE: Entry = Entry {
    index: 3,
    rules_above: 2,
};
const AUDIO_DUPLICATE: Entry = Entry {
    index: 0,
    rules_above: 0,
};
const AUDIO_DELETE: Entry = Entry {
    index: 2,
    rules_above: 1,
};
const NOTE_DUPLICATE: Entry = Entry {
    index: 0,
    rules_above: 0,
};
const NOTE_DELETE: Entry = Entry {
    index: 1,
    rules_above: 0,
};

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct World {
    assets: Vec<AssetId>,
    tracks: Vec<TrackId>,
    audio: Vec<(ClipId, TrackId)>,
    notes: Vec<(ClipId, TrackId)>,
    slots: Vec<(TrackId, u32, ClipId)>,
}

impl World {
    fn of(project: &Project) -> Self {
        let mut audio: Vec<_> = project
            .clips()
            .values()
            .map(|clip| (clip.id, clip.track))
            .collect();
        let mut notes: Vec<_> = project
            .note_clips()
            .values()
            .map(|clip| (clip.id, clip.track))
            .collect();
        let mut slots: Vec<_> = project
            .launcher_slots()
            .iter()
            .map(|(slot, clip)| (slot.track, slot.scene, clip.id()))
            .collect();
        let mut assets: Vec<AssetId> = project.assets().keys().copied().collect();
        assets.sort();
        audio.sort();
        notes.sort();
        slots.sort();
        Self {
            assets,
            tracks: project.tracks().iter().map(|track| track.id).collect(),
            audio,
            notes,
            slots,
        }
    }

    fn without_tracks(&self, gone: &[TrackId]) -> Self {
        let keep = |(_, track): &(ClipId, TrackId)| !gone.contains(track);
        Self {
            assets: self.assets.clone(),
            tracks: self
                .tracks
                .iter()
                .copied()
                .filter(|track| !gone.contains(track))
                .collect(),
            audio: self.audio.iter().copied().filter(keep).collect(),
            notes: self.notes.iter().copied().filter(keep).collect(),
            slots: self
                .slots
                .iter()
                .copied()
                .filter(|(track, _, _)| !gone.contains(track))
                .collect(),
        }
    }

    fn without_clips(&self, gone: &[ClipId]) -> Self {
        let keep = |(clip, _): &(ClipId, TrackId)| !gone.contains(clip);
        Self {
            assets: self.assets.clone(),
            tracks: self.tracks.clone(),
            audio: self.audio.iter().copied().filter(keep).collect(),
            notes: self.notes.iter().copied().filter(keep).collect(),
            slots: self.slots.clone(),
        }
    }

    fn added_to(&self, after: &World) -> (Vec<TrackId>, Vec<TrackId>) {
        let fresh = |before: &[(ClipId, TrackId)], now: &[(ClipId, TrackId)]| {
            let mut tracks: Vec<TrackId> = now
                .iter()
                .filter(|entry| !before.contains(entry))
                .map(|(_, track)| *track)
                .collect();
            tracks.sort();
            tracks
        };
        (
            fresh(&self.audio, &after.audio),
            fresh(&self.notes, &after.notes),
        )
    }

    fn lost_nothing(&self, after: &World) -> bool {
        self.assets == after.assets
            && self.tracks.iter().all(|track| after.tracks.contains(track))
            && self.audio.iter().all(|entry| after.audio.contains(entry))
            && self.notes.iter().all(|entry| after.notes.contains(entry))
            && self.slots.iter().all(|entry| after.slots.contains(entry))
    }
}

#[derive(Debug)]
struct Outcome {
    selection_before: String,
    before: World,
    after: World,
    steps_added: usize,
    undo_changed: bool,
    undone_to_before: bool,
    undone_world: World,
    redo_changed: bool,
    redone_to_after: bool,
}

fn expect_edit(outcome: &Outcome, expected: &World, label: &str) {
    let right = outcome.after == *expected
        && outcome.steps_added == 1
        && outcome.undo_changed
        && outcome.undone_to_before
        && outcome.redo_changed
        && outcome.redone_to_after;
    assert!(
        right,
        "{label}\nselection before: {}\nexpected after: {expected:?}\n{outcome:?}",
        outcome.selection_before
    );
}

fn expect_copies(outcome: &Outcome, audio_on: &[TrackId], notes_on: &[TrackId], label: &str) {
    let (audio, notes) = outcome.before.added_to(&outcome.after);
    let right = audio == audio_on
        && notes == notes_on
        && outcome.before.lost_nothing(&outcome.after)
        && outcome.steps_added == 1
        && outcome.undo_changed
        && outcome.undone_world == outcome.before
        && outcome.redo_changed
        && outcome.redone_to_after;
    assert!(
        right,
        "{label}\nselection before: {}\nexpected copies: audio on {audio_on:?}, notes on {notes_on:?}\nfound copies: audio on {audio:?}, notes on {notes:?}\n{outcome:?}",
        outcome.selection_before
    );
}

struct Scene {
    window: Window,
    target: TrackId,
    second: TrackId,
    third: TrackId,
    synth: TrackId,
    audio: [ClipId; 3],
    own_notes: ClipId,
    notes: ClipId,
    before: World,
}

fn phrase() -> Vec<purloom_core::NewNote> {
    vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)]
}

fn scene(tag: &str) -> Scene {
    let mut window = Window::new(tag);
    window.create_project("TrackMenu");
    window.import_three();
    let rows: Vec<TrackId> = window
        .wb()
        .project()
        .tracks()
        .iter()
        .map(|track| track.id)
        .collect();
    assert_eq!(rows.len(), 3, "one track per imported file: {rows:?}");
    let audio_of = |window: &mut Window, track: TrackId| {
        let project = window.wb().project();
        let found: Vec<ClipId> = project
            .clips()
            .values()
            .filter(|clip| clip.track == track)
            .map(|clip| clip.id)
            .collect();
        assert_eq!(found.len(), 1, "{track:?} holds {found:?}");
        found[0]
    };
    let audio = [
        audio_of(&mut window, rows[0]),
        audio_of(&mut window, rows[1]),
        audio_of(&mut window, rows[2]),
    ];
    window.add_synth(rows[0]);
    let own_notes = window.add_phrase(rows[0], 2 * BAR, 2 * BAR, phrase());
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    let notes = window.add_phrase(synth, 0, 2 * BAR, phrase());
    for (clip, track) in [(audio[0], rows[0]), (audio[1], rows[1]), (notes, synth)] {
        let slot = LauncherSlot { track, scene: 0 };
        window.edit(Command::CopyToLauncher { clip, slot });
    }
    window.frame(&[]);
    let before = World::of(window.wb().project());
    assert_eq!(before.tracks, [rows[0], rows[1], rows[2], synth]);
    assert_eq!(before.notes.len(), 2);
    assert_eq!(before.slots.len(), 3, "{:?}", before.slots);
    Scene {
        window,
        target: rows[0],
        second: rows[1],
        third: rows[2],
        synth,
        audio,
        own_notes,
        notes,
        before,
    }
}

impl Scene {
    fn world(&mut self) -> World {
        World::of(self.window.wb().project())
    }

    fn steps(&mut self) -> usize {
        self.window.wb().studio().history().undo_len()
    }

    fn picked(&mut self) -> String {
        let notes = self.window.wb().selected_note_clips();
        let selection = self.window.wb().editor().selection();
        format!(
            "selected note clips {notes:?}, audio clips {:?}, tracks {:?}",
            selection.clips, selection.tracks
        )
    }

    fn click_clip(&mut self, clip: ClipId, modifiers: Modifiers) {
        let at = self.window.clip_center(clip);
        self.window.click_with(at, modifiers);
    }

    fn select_notes(&mut self) {
        self.click_clip(self.notes, Modifiers::default());
        assert_eq!(self.window.wb().selected_note_clips(), vec![self.notes]);
        assert!(self
            .window
            .wb()
            .editor()
            .selection()
            .tracks
            .contains(&self.synth));
    }

    fn select_audio(&mut self, index: usize) {
        self.click_clip(self.audio[index], Modifiers::default());
        let selected = self.window.wb().editor().selection().clips.clone();
        assert_eq!(
            selected.into_iter().collect::<Vec<_>>(),
            [self.audio[index]]
        );
    }

    fn select_mixed(&mut self) {
        self.select_audio(1);
        self.click_clip(self.notes, shift());
        assert_eq!(self.window.wb().selected_note_clips(), vec![self.notes]);
        assert_eq!(self.window.wb().editor().selection().clips.len(), 1);
    }

    fn pick(&mut self, anchor: Point, entry: Entry) {
        let y = anchor.y
            + MENU_ROW_HEIGHT * entry.index as f32
            + MENU_SEPARATOR_HEIGHT * entry.rules_above as f32
            + MENU_ROW_HEIGHT / 2.0;
        self.window.click(Point::new(anchor.x + 40.0, y));
    }

    fn open_track_menu(&mut self, row: usize) -> Point {
        let at = self.window.track_header_point(row);
        self.window.right_click(at);
        at
    }

    fn open_clip_menu(&mut self, clip: ClipId) -> Point {
        let at = self.window.clip_center(clip);
        self.window.right_click(at);
        at
    }

    fn observe(&mut self, act: impl FnOnce(&mut Scene)) -> Outcome {
        let selection_before = self.picked();
        let before = self.world();
        let snapshot_before = self.window.wb().project().snapshot();
        let steps_before = self.steps();
        act(self);
        let after = self.world();
        let snapshot_after = self.window.wb().project().snapshot();
        let steps_added = self.steps().saturating_sub(steps_before);
        let mut outcome = Outcome {
            selection_before,
            before,
            undone_world: after.clone(),
            after,
            steps_added,
            undo_changed: false,
            undone_to_before: false,
            redo_changed: false,
            redone_to_after: false,
        };
        if steps_added > 0 {
            outcome.undo_changed = self.window.wb().undo().changed;
            outcome.undone_to_before = *self.window.wb().project() == snapshot_before;
            outcome.undone_world = self.world();
            outcome.redo_changed = self.window.wb().redo().changed;
            outcome.redone_to_after = *self.window.wb().project() == snapshot_after;
        }
        outcome
    }

    fn select_tracks(&mut self, rows: &[usize]) {
        for (index, row) in rows.iter().enumerate() {
            let at = self.window.track_header_point(*row);
            let modifiers = if index == 0 {
                Modifiers::default()
            } else {
                primary()
            };
            self.window.click_with(at, modifiers);
        }
        let selected = self.window.wb().editor().selection().tracks.len();
        assert_eq!(selected, rows.len());
    }

    fn focus_open_dock(&mut self, row: usize) {
        self.window.select_track_row(row);
        self.window.click_detail_tab("Devices");
        assert!(self.window.wb().devices_open());
        let dock = self.window.layout().dock;
        self.window.click(dock.center());
    }

    fn track_menu_delete(&mut self, row: usize) {
        let at = self.open_track_menu(row);
        self.pick(at, TRACK_DELETE);
    }

    fn clip_menu(&mut self, clip: ClipId, entry: Entry) {
        let at = self.open_clip_menu(clip);
        self.pick(at, entry);
    }
}

#[test]
fn track_menu_delete_on_another_track_removes_only_that_track_while_a_note_clip_is_selected() {
    let mut s = scene("track-menu-other");
    s.select_notes();
    let expected = s.before.without_tracks(&[s.target]);
    let outcome = s.observe(|s| s.track_menu_delete(0));
    expect_edit(
        &outcome,
        &expected,
        "right-click the header of the other track, then Delete track",
    );
    assert!(outcome.after.notes.contains(&(s.notes, s.synth)));
    assert!(!outcome.after.notes.contains(&(s.own_notes, s.target)));
}

#[test]
fn track_menu_delete_on_the_track_of_the_selected_note_clip_removes_that_track() {
    let mut s = scene("track-menu-self");
    s.select_notes();
    let expected = s.before.without_tracks(&[s.synth]);
    let outcome = s.observe(|s| s.track_menu_delete(3));
    expect_edit(
        &outcome,
        &expected,
        "right-click the header of the track that owns the selected note clip, then Delete track",
    );
    assert_eq!(outcome.after.tracks, [s.target, s.second, s.third]);
}

#[test]
fn track_menu_delete_on_another_track_removes_only_that_track_while_an_audio_clip_is_selected() {
    let mut s = scene("track-menu-audio");
    s.select_audio(1);
    let expected = s.before.without_tracks(&[s.target]);
    let outcome = s.observe(|s| s.track_menu_delete(0));
    expect_edit(
        &outcome,
        &expected,
        "audio clip selected, right-click another header, then Delete track",
    );
}

#[test]
fn opening_the_track_menu_or_pressing_escape_deletes_nothing() {
    let mut s = scene("track-menu-escape");
    s.select_notes();
    let before = s.window.wb().project().snapshot();
    let steps = s.steps();
    let at = s.open_track_menu(0);
    assert_eq!(s.world(), s.before);
    assert_eq!(s.steps(), steps);
    s.window.plain(Key::Escape);
    assert!(*s.window.wb().project() == before);
    assert_eq!(s.world(), s.before);
    assert_eq!(s.steps(), steps);
    let elsewhere = Point::new(at.x + 600.0, at.y + 300.0);
    s.open_track_menu(3);
    s.window.click(elsewhere);
    assert!(*s.window.wb().project() == before);
    assert_eq!(s.steps(), steps);
}

#[test]
fn the_delete_key_removes_only_the_selected_note_clip_and_undo_restores_it() {
    let mut s = scene("track-menu-key");
    s.select_notes();
    let expected = s.before.without_clips(&[s.notes]);
    let outcome = s.observe(|s| s.window.plain(Key::Delete));
    expect_edit(&outcome, &expected, "note clip selected, Delete key");
    assert_eq!(outcome.after.tracks, s.before.tracks);
}

#[test]
fn clicking_a_track_header_then_the_delete_key_removes_that_track_after_a_note_clip_was_selected() {
    let mut s = scene("track-menu-header-key");
    s.select_notes();
    let expected = s.before.without_tracks(&[s.target]);
    let outcome = s.observe(|s| {
        s.window.select_track_row(0);
        s.window.plain(Key::Delete);
    });
    expect_edit(&outcome, &expected, "left-click a header, then Delete key");
}

#[test]
fn a_clip_menu_on_an_unselected_audio_clip_deletes_only_that_clip_while_a_note_clip_is_selected() {
    let mut s = scene("clip-menu-audio-delete");
    s.select_notes();
    let expected = s.before.without_clips(&[s.audio[1]]);
    let clip = s.audio[1];
    let outcome = s.observe(|s| s.clip_menu(clip, AUDIO_DELETE));
    expect_edit(
        &outcome,
        &expected,
        "note clip selected, right-click an unselected audio clip, Delete",
    );
}

#[test]
fn a_clip_menu_on_an_unselected_audio_clip_duplicates_only_that_clip_while_a_note_clip_is_selected()
{
    let mut s = scene("clip-menu-audio-duplicate");
    s.select_notes();
    let clip = s.audio[1];
    let second = s.second;
    let outcome = s.observe(|s| s.clip_menu(clip, AUDIO_DUPLICATE));
    expect_copies(
        &outcome,
        &[second],
        &[],
        "note clip selected, right-click an unselected audio clip, Duplicate",
    );
}

#[test]
fn a_clip_menu_on_an_unselected_note_clip_deletes_only_that_clip_while_an_audio_clip_is_selected() {
    let mut s = scene("clip-menu-note-delete");
    s.select_audio(1);
    let expected = s.before.without_clips(&[s.notes]);
    let clip = s.notes;
    let outcome = s.observe(|s| s.clip_menu(clip, NOTE_DELETE));
    expect_edit(
        &outcome,
        &expected,
        "audio clip selected, right-click an unselected note clip, Delete",
    );
}

#[test]
fn a_clip_menu_on_an_unselected_note_clip_duplicates_only_that_clip_while_an_audio_clip_is_selected(
) {
    let mut s = scene("clip-menu-note-duplicate");
    s.select_audio(1);
    let clip = s.notes;
    let synth = s.synth;
    let outcome = s.observe(|s| s.clip_menu(clip, NOTE_DUPLICATE));
    expect_copies(
        &outcome,
        &[],
        &[synth],
        "audio clip selected, right-click an unselected note clip, Duplicate",
    );
}

#[test]
fn a_clip_menu_on_a_selected_note_member_of_a_mixed_selection_deletes_the_whole_group() {
    let mut s = scene("clip-menu-mixed-note-delete");
    s.select_mixed();
    let expected = s.before.without_clips(&[s.audio[1], s.notes]);
    let clip = s.notes;
    let outcome = s.observe(|s| s.clip_menu(clip, NOTE_DELETE));
    expect_edit(
        &outcome,
        &expected,
        "mixed selection, right-click the selected note clip, Delete",
    );
}

#[test]
fn a_clip_menu_on_a_selected_audio_member_of_a_mixed_selection_deletes_the_whole_group() {
    let mut s = scene("clip-menu-mixed-audio-delete");
    s.select_mixed();
    let expected = s.before.without_clips(&[s.audio[1], s.notes]);
    let clip = s.audio[1];
    let outcome = s.observe(|s| s.clip_menu(clip, AUDIO_DELETE));
    expect_edit(
        &outcome,
        &expected,
        "mixed selection, right-click the selected audio clip, Delete",
    );
}

#[test]
fn a_clip_menu_on_a_selected_member_of_a_mixed_selection_duplicates_the_whole_group() {
    for note_member in [true, false] {
        let mut s = scene("clip-menu-mixed-duplicate");
        s.select_mixed();
        let (clip, entry) = if note_member {
            (s.notes, NOTE_DUPLICATE)
        } else {
            (s.audio[1], AUDIO_DUPLICATE)
        };
        let (second, synth) = (s.second, s.synth);
        let outcome = s.observe(|s| s.clip_menu(clip, entry));
        expect_copies(
            &outcome,
            &[second],
            &[synth],
            &format!(
                "mixed selection, right-click the selected member (note {note_member}), Duplicate"
            ),
        );
    }
}

#[test]
fn track_menu_delete_removes_the_track_after_the_pointer_last_pressed_in_the_open_dock() {
    let mut s = scene("track-menu-dock");
    let expected = s.before.without_tracks(&[s.target]);
    let outcome = s.observe(|s| {
        s.focus_open_dock(1);
        s.track_menu_delete(0);
    });
    expect_edit(
        &outcome,
        &expected,
        "Devices tab open, pointer last pressed in the dock, right-click a header, Delete track",
    );
}

#[test]
fn track_menu_delete_is_saved_and_reopens_without_the_deleted_track() {
    let mut s = scene("track-menu-save");
    s.select_notes();
    let expected = s.before.without_tracks(&[s.target]);
    s.track_menu_delete(0);
    s.window.key(Key::S, primary());
    s.window.settle();
    let file = path_in(&s.window, "TrackMenu/project.purloom");
    let saved = open_project(&file)
        .expect("the saved project opens")
        .project;
    assert_eq!(World::of(&saved), expected);
}

#[test]
fn track_menu_delete_on_a_selected_member_of_a_track_group_removes_the_whole_group() {
    let mut s = scene("track-menu-group");
    s.select_tracks(&[0, 2]);
    let expected = s.before.without_tracks(&[s.target, s.third]);
    let outcome = s.observe(|s| s.track_menu_delete(2));
    expect_edit(
        &outcome,
        &expected,
        "tracks 0 and 2 selected, right-click the selected track 2, Delete track",
    );
}

#[test]
fn track_menu_delete_on_a_selected_member_keeps_the_group_that_holds_the_note_clip_track() {
    let mut s = scene("track-menu-group-notes");
    s.select_notes();
    let at = s.window.track_header_point(0);
    s.window.click_with(at, primary());
    assert_eq!(s.window.wb().selected_note_clips(), vec![s.notes]);
    assert_eq!(s.window.wb().editor().selection().tracks.len(), 2);
    let expected = s.before.without_tracks(&[s.target, s.synth]);
    let outcome = s.observe(|s| s.track_menu_delete(0));
    expect_edit(
        &outcome,
        &expected,
        "note clip and tracks 0 and 3 selected, right-click the selected track 0, Delete track",
    );
}

#[test]
fn track_menu_delete_on_an_unselected_track_replaces_the_group_with_that_track() {
    let mut s = scene("track-menu-group-replace");
    s.select_tracks(&[0, 2]);
    let expected = s.before.without_tracks(&[s.second]);
    let outcome = s.observe(|s| s.track_menu_delete(1));
    expect_edit(
        &outcome,
        &expected,
        "tracks 0 and 2 selected, right-click the unselected track 1, Delete track",
    );
}

#[test]
fn the_delete_key_removes_a_mixed_selection_in_one_undo_step() {
    let mut s = scene("track-menu-key-mixed");
    s.select_mixed();
    let expected = s.before.without_clips(&[s.audio[1], s.notes]);
    let outcome = s.observe(|s| s.window.plain(Key::Delete));
    expect_edit(&outcome, &expected, "mixed selection, Delete key");
}

#[test]
fn the_delete_key_is_still_consumed_by_a_focused_dock() {
    let mut s = scene("track-menu-key-dock");
    s.focus_open_dock(1);
    assert!(s
        .window
        .wb()
        .editor()
        .selection()
        .tracks
        .contains(&s.second));
    let steps = s.steps();
    s.window.plain(Key::Delete);
    assert_eq!(s.world(), s.before);
    assert_eq!(s.steps(), steps);
}

#[test]
fn a_clip_menu_delete_removes_the_clip_after_the_pointer_last_pressed_in_the_open_dock() {
    let mut s = scene("clip-menu-dock-delete");
    let expected = s.before.without_clips(&[s.audio[0]]);
    let clip = s.audio[0];
    let outcome = s.observe(|s| {
        s.focus_open_dock(1);
        s.clip_menu(clip, AUDIO_DELETE);
    });
    expect_edit(
        &outcome,
        &expected,
        "Devices tab open, pointer last pressed in the dock, right-click an audio clip, Delete",
    );
}

#[test]
fn a_clip_menu_duplicate_copies_the_clip_after_the_pointer_last_pressed_in_the_open_dock() {
    let mut s = scene("clip-menu-dock-duplicate");
    let clip = s.audio[0];
    let target = s.target;
    let outcome = s.observe(|s| {
        s.focus_open_dock(1);
        s.clip_menu(clip, AUDIO_DUPLICATE);
    });
    expect_copies(
        &outcome,
        &[target],
        &[],
        "Devices tab open, pointer last pressed in the dock, right-click an audio clip, Duplicate",
    );
}

#[test]
fn a_note_clip_menu_delete_removes_the_clip_after_the_pointer_last_pressed_in_the_open_dock() {
    let mut s = scene("note-menu-dock-delete");
    let expected = s.before.without_clips(&[s.own_notes]);
    let clip = s.own_notes;
    let outcome = s.observe(|s| {
        s.focus_open_dock(1);
        s.clip_menu(clip, NOTE_DELETE);
    });
    expect_edit(
        &outcome,
        &expected,
        "Devices tab open, pointer last pressed in the dock, right-click a note clip, Delete",
    );
}
