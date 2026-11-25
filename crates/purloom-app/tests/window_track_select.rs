mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{Clip, ClipId, NoteClip, Track, TrackId};
use purloom_gfx::Point;
use purloom_ui::theme::{MENU_ROW_HEIGHT, SPACE_3, TEXT_13};
use purloom_ui::{Button, Event, Key, Modifiers};
use window_rig::{note, path_in, primary, shifted, Window};

const PROJECT: &str = "Track Selection";

#[derive(Clone, Debug, PartialEq)]
struct Objects {
    tracks: Vec<Track>,
    audio: BTreeMap<ClipId, Clip>,
    notes: BTreeMap<ClipId, NoteClip>,
}

impl Objects {
    fn read(window: &mut Window) -> Self {
        let project = window.wb().project();
        Self {
            tracks: project.tracks().to_vec(),
            audio: project.clips().clone(),
            notes: project.note_clips().clone(),
        }
    }

    fn track_ids(&self) -> BTreeSet<TrackId> {
        self.tracks.iter().map(|track| track.id).collect()
    }

    fn ids(&self) -> (BTreeSet<TrackId>, BTreeSet<ClipId>) {
        let clips = self.audio.keys().chain(self.notes.keys()).copied();
        (self.track_ids(), clips.collect())
    }

    fn without_track(&self, target: TrackId) -> Self {
        let mut remaining = self.clone();
        remaining.tracks.retain(|track| track.id != target);
        remaining.audio.retain(|_, clip| clip.track != target);
        remaining.notes.retain(|_, clip| clip.track != target);
        remaining
    }
}

fn add_midi_phrase(window: &mut Window, name: &str, key: u8) -> (TrackId, ClipId) {
    let track = window.add_track(name);
    window.add_synth(track);
    let clip = window.add_phrase(
        track,
        0,
        7_680,
        vec![note(0, 480, key), note(960, 480, key + 4)],
    );
    (track, clip)
}

fn fixture(tag: &str) -> (Window, TrackId, ClipId) {
    let mut window = Window::new(tag);
    window.create_project(PROJECT);
    let (track, clip) = add_midi_phrase(&mut window, "Original synth", 60);
    (window, track, clip)
}

fn click_phrase(window: &mut Window, track: TrackId, clip: ClipId) {
    let point = window.clip_center(clip);
    window.click(point);
    assert_eq!(window.wb().selected_note_clips(), [clip]);
    assert_eq!(
        window.wb().editor().selection().tracks,
        BTreeSet::from([track])
    );
}

fn steps(window: &mut Window) -> usize {
    window.wb().studio().history().undo_len()
}

fn assert_created_track_delete(window: &mut Window, original: &Objects, steps_before_add: usize) {
    let with_target = Objects::read(window);
    let new_ids: Vec<_> = with_target
        .track_ids()
        .difference(&original.track_ids())
        .copied()
        .collect();
    let [target] = new_ids.as_slice() else {
        panic!("expected one new track, got {new_ids:?}");
    };
    assert_eq!(&with_target.without_track(*target), original);
    assert_eq!(steps(window), steps_before_add + 1);
    assert_track_delete_round_trip(window, *target, with_target);
}

fn assert_track_delete_round_trip(window: &mut Window, target: TrackId, with_target: Objects) {
    assert!(!window.wb().mixer_open());
    let tracks_selected = window.wb().editor().selection().tracks.clone();
    let notes_selected = window.wb().selected_note_clips();
    let steps_before_delete = steps(window);
    let expected = with_target.without_track(target);

    window.plain(Key::Delete);
    let deleted = Objects::read(window);
    let steps_after_delete = steps(window);
    eprintln!(
        "target={target:?} selected_tracks={tracks_selected:?} selected_notes={notes_selected:?} \
         ids_before={:?} ids_after={:?} history={steps_before_delete}->{steps_after_delete}",
        with_target.ids(),
        deleted.ids()
    );
    assert_eq!(
        deleted.ids(),
        expected.ids(),
        "Delete must target {target:?}"
    );
    assert_eq!(deleted, expected);
    assert_eq!(tracks_selected, BTreeSet::from([target]));
    assert!(notes_selected.is_empty(), "{notes_selected:?}");
    assert_eq!(steps_after_delete, steps_before_delete + 1);

    window.key(Key::Z, primary());
    assert_eq!(Objects::read(window), with_target);
    assert_eq!(steps(window), steps_before_delete);

    window.key(Key::Z, shifted());
    assert_eq!(Objects::read(window), expected);
    assert_eq!(steps(window), steps_after_delete);

    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
    let folder = path_in(window, PROJECT);
    let mut reopened = Window::new("track-select-reopen");
    assert!(!reopened.wb().studio().is_open());
    reopened.frame(&[Event::FilesDropped(vec![folder])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    assert_eq!(Objects::read(&mut reopened), expected);
}

#[test]
fn main_add_audio_track_replaces_the_note_clip_selection() {
    let (mut window, track, clip) = fixture("track-select-main-add");
    click_phrase(&mut window, track, clip);
    let original = Objects::read(&mut window);
    let steps_before_add = steps(&mut window);
    let strip = window.layout().strip;
    let add_x = strip.x
        + ["File", "Edit"]
            .into_iter()
            .map(|title| window.ui.text().layout(title, TEXT_13, None).width() + 2.0 * SPACE_3)
            .sum::<f32>()
        + SPACE_3;
    window.click(Point::new(add_x, strip.center().y));
    window.click(Point::new(add_x, strip.bottom() + MENU_ROW_HEIGHT / 2.0));

    assert_created_track_delete(&mut window, &original, steps_before_add);
}

#[test]
fn blank_arrangement_add_audio_track_replaces_the_note_clip_selection() {
    let (mut window, track, clip) = fixture("track-select-arrangement-add");
    click_phrase(&mut window, track, clip);
    let original = Objects::read(&mut window);
    let steps_before_add = steps(&mut window);
    let rows = window.arrangement().layout.rows;
    let blank = Point::new(rows.center().x, window.clip_center(clip).y);
    window.frame(&[Event::PointerMoved(blank)]);
    window.frame(&[Event::ButtonPressed {
        button: Button::Secondary,
        at: blank,
        modifiers: Modifiers::default(),
    }]);
    window.frame(&[Event::ButtonReleased {
        button: Button::Secondary,
        at: blank,
    }]);
    window.frame(&[]);
    assert_eq!(window.wb().selected_note_clips(), [clip]);
    window.menu_row(blank, 1);

    assert_created_track_delete(&mut window, &original, steps_before_add);
}

#[test]
fn a_browser_instrument_on_a_new_track_replaces_the_note_clip_selection() {
    let (mut window, _, clip) = fixture("track-select-browser");
    let pages = window.layout().pages;
    window.click(Point::new(pages.right() - 54.0, pages.center().y));
    assert!(window.layout().browser.width > 0.0, "the Browser opened");

    let rows = window.arrangement().layout.rows;
    let center = window.clip_center(clip);
    window.drag(Point::new(rows.right() - 24.0, center.y - 8.0), center);
    assert_eq!(window.wb().selected_note_clips(), [clip]);
    assert!(window.wb().editor().selection().tracks.is_empty());

    let original = Objects::read(&mut window);
    let steps_before_add = steps(&mut window);
    let browser = window.layout().browser;
    let index = window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == "Basic Synth")
        .expect("the Basic Synth Browser entry");
    let top = browser.y + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    window.double_click(Point::new(
        browser.x + 70.0,
        top + 22.0 + 44.0 * index as f32,
    ));

    assert_created_track_delete(&mut window, &original, steps_before_add);
}

#[test]
fn mixer_devices_on_another_track_replaces_the_note_clip_selection() {
    let (mut window, track, clip) = fixture("track-select-mixer-devices");
    let (target, _) = add_midi_phrase(&mut window, "Other synth", 67);
    click_phrase(&mut window, track, clip);
    let original = Objects::read(&mut window);
    let steps_before_switch = steps(&mut window);
    window.click_page(1);
    assert!(window.wb().mixer_open());
    let devices = window.strip_point(1, "devices");
    window.click(devices);
    assert!(!window.wb().mixer_open());
    assert!(window.wb().devices_open());
    assert_eq!(Objects::read(&mut window), original);
    assert_eq!(steps(&mut window), steps_before_switch);

    assert_track_delete_round_trip(&mut window, target, original);
}

#[test]
fn clicking_a_note_clip_then_delete_removes_only_the_clip() {
    let (mut window, track, clip) = fixture("track-select-clip-delete");
    click_phrase(&mut window, track, clip);
    let mut expected = Objects::read(&mut window);
    assert!(expected.notes.remove(&clip).is_some());
    let steps_before_delete = steps(&mut window);

    window.plain(Key::Delete);

    assert_eq!(Objects::read(&mut window), expected);
    assert_eq!(steps(&mut window), steps_before_delete + 1);
}

#[test]
fn shift_click_keeps_note_clips_selected_across_tracks() {
    let (mut window, track, clip) = fixture("track-select-shift-clips");
    let (_, other) = add_midi_phrase(&mut window, "Other synth", 67);
    let original = Objects::read(&mut window);
    let steps_before_select = steps(&mut window);
    click_phrase(&mut window, track, clip);
    let point = window.clip_center(other);
    window.click_with(
        point,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );

    assert_eq!(window.wb().selected_note_clips(), [clip, other]);
    assert_eq!(Objects::read(&mut window), original);
    assert_eq!(steps(&mut window), steps_before_select);
}
