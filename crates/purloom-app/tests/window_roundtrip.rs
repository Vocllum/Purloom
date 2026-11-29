mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::BTreeMap;

use purloom_core::{
    Asset, AssetId, Clip, ClipId, Lane, LaneId, LauncherClip, LauncherSlot, Note, NoteClip, NoteId,
    Track, TrackId,
};
use purloom_gfx::Point;
use purloom_ui::{Event, Key};
use window_rig::{note, path_in, primary, shifted, Window};

const BAR: i64 = 3_840;

type Mix = (f32, f32, bool, bool);

#[derive(Clone, Debug, PartialEq)]
struct View {
    assets: BTreeMap<AssetId, Asset>,
    tracks: Vec<Track>,
    clips: BTreeMap<ClipId, Clip>,
    note_clips: BTreeMap<ClipId, NoteClip>,
    launcher: BTreeMap<LauncherSlot, LauncherClip>,
    lanes: BTreeMap<LaneId, Lane>,
    strips: Vec<Mix>,
}

fn view(window: &mut Window) -> View {
    let strips: Vec<Mix> = window
        .wb()
        .mixer_strips()
        .iter()
        .map(|strip| (strip.gain, strip.pan, strip.mute, strip.solo))
        .collect();
    let project = window.wb().project();
    let tracks = project.tracks().to_vec();
    let mixes: Vec<Mix> = tracks
        .iter()
        .map(|track| {
            (
                track.mix.gain,
                track.mix.pan,
                track.mix.mute,
                track.mix.solo,
            )
        })
        .collect();
    assert_eq!(strips, mixes, "the mixer strips read back the project");
    View {
        assets: project.assets().clone(),
        tracks,
        clips: project.clips().clone(),
        note_clips: project.note_clips().clone(),
        launcher: project.launcher_slots().clone(),
        lanes: project.lanes().clone(),
        strips,
    }
}

fn undo_len(window: &mut Window) -> usize {
    window.wb().history().undo_len()
}

fn redo_len(window: &mut Window) -> usize {
    window.wb().history().redo_len()
}

fn record(window: &mut Window, states: &mut Vec<View>, base: usize) {
    let now = view(window);
    assert_ne!(
        Some(&now),
        states.last(),
        "step {} changed nothing",
        states.len()
    );
    assert_eq!(undo_len(window), base + states.len());
    assert_eq!(redo_len(window), 0);
    states.push(now);
}

fn walk(window: &mut Window, states: &[View], base: usize) {
    let last = states.len() - 1;
    for (back, expected) in states.iter().enumerate().rev().skip(1) {
        window.key(Key::Z, primary());
        assert_eq!(&view(window), expected, "undo to state {back}");
        assert_eq!(undo_len(window), base + back);
        assert_eq!(redo_len(window), last - back);
    }
    for (forward, expected) in states.iter().enumerate().skip(1) {
        window.key(Key::Z, shifted());
        assert_eq!(&view(window), expected, "redo to state {forward}");
        assert_eq!(undo_len(window), base + forward);
        assert_eq!(redo_len(window), last - forward);
    }
}

fn save_and_reopen(window: &mut Window, project: &str, tag: &str, expected: &View) -> Window {
    window.key(Key::S, primary());
    window.settle();
    let mut reopened = Window::new(tag);
    reopened.frame(&[Event::FilesDropped(vec![path_in(window, project)])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open(), "{tag} opened the project");
    assert_eq!(&view(&mut reopened), expected, "{tag}");
    reopened
}

fn save_through_the_history(window: &mut Window, states: &[View], project: &str, tag: &str) {
    let last = states.len() - 1;
    save_and_reopen(window, project, &format!("{tag}-final"), &states[last]);
    for _ in 0..2 {
        window.key(Key::Z, primary());
    }
    assert_eq!(view(window), states[last - 2]);
    save_and_reopen(window, project, &format!("{tag}-middle"), &states[last - 2]);
    assert_eq!(redo_len(window), 2, "saving keeps the redo steps");
    for _ in 0..2 {
        window.key(Key::Z, shifted());
    }
    assert_eq!(view(window), states[last]);
    save_and_reopen(window, project, &format!("{tag}-again"), &states[last]);
}

fn phrase_window(tag: &str) -> (Window, TrackId, ClipId) {
    let mut window = Window::new(tag);
    window.create_project("Notes");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let notes = vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)];
    let clip = window.add_phrase(track, 0, 2 * BAR, notes);
    window.frame(&[]);
    (window, track, clip)
}

fn open_editor(window: &mut Window, clip: ClipId) {
    let center = window.clip_center(clip);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(clip));
    assert!(window.wb().last_frame().unwrap().notes.is_some());
}

fn note_in(window: &mut Window, clip: ClipId, id: NoteId) -> Option<Note> {
    let found = window.wb().project().note_clip(clip).expect("a note clip");
    found.notes().iter().find(|n| n.id == id).copied()
}

fn drag_stem(window: &mut Window, note: Note, velocity: u8) {
    let frame = window.wb().last_frame().cloned().expect("a drawn frame");
    let lane = frame.notes.expect("the note editor is open").layout.lane;
    let viewport = window.wb().notes_viewport();
    let x = lane.x + viewport.tick_to_px(note.start.0 as f64) + 2.0;
    let floor = lane.bottom() - 4.0;
    let to = floor - f32::from(velocity) / 127.0 * (lane.height - 8.0);
    window.drag(Point::new(x, lane.center().y), Point::new(x, to));
}

#[test]
fn notes_edits_undo_redo_and_survive_save_and_reopen() {
    let (mut window, _, clip) = phrase_window("roundtrip-notes");
    open_editor(&mut window, clip);
    let base = undo_len(&mut window);
    let mut states = vec![view(&mut window)];

    let created_at = window.notes_point(3_000, 62);
    window.double_click(created_at);
    record(&mut window, &mut states, base);
    let made = *window
        .wb()
        .project()
        .note_clip(clip)
        .unwrap()
        .notes()
        .iter()
        .find(|n| n.key == 62)
        .expect("the new note");

    let half = made.length.0 / 2;
    let grab = window.notes_point(made.start.0 + half, 62);
    let to = window.notes_point(made.start.0 + half + 960, 66);
    window.drag(grab, to);
    record(&mut window, &mut states, base);
    let moved = note_in(&mut window, clip, made.id).unwrap();
    assert_eq!(moved.key, 66);
    assert!(moved.start.0 > made.start.0, "{moved:?}");
    assert_eq!(moved.length, made.length);

    let right = window.notes_point(moved.start.0 + moved.length.0, 66);
    let right = Point::new(right.x - 2.0, right.y);
    let wider = window.notes_point(moved.start.0 + moved.length.0 + 960, 66);
    window.drag(right, wider);
    record(&mut window, &mut states, base);
    let resized = note_in(&mut window, clip, made.id).unwrap();
    assert!(resized.length.0 > moved.length.0, "{resized:?}");
    assert_eq!(resized.start, moved.start);

    drag_stem(&mut window, resized, 40);
    record(&mut window, &mut states, base);
    let leveled = note_in(&mut window, clip, made.id).unwrap();
    assert!(leveled.velocity.abs_diff(40) <= 1, "{leveled:?}");
    assert_eq!(
        (leveled.start, leveled.length),
        (resized.start, resized.length)
    );

    window.plain(Key::Delete);
    record(&mut window, &mut states, base);
    assert_eq!(note_in(&mut window, clip, made.id), None);

    let first = window.wb().project().note_clip(clip).unwrap().notes()[0];
    drag_stem(&mut window, first, 30);
    record(&mut window, &mut states, base);
    let softer = note_in(&mut window, clip, first.id).unwrap();
    assert!(softer.velocity.abs_diff(30) <= 1, "{softer:?}");
    assert_eq!((softer.start, softer.key), (first.start, first.key));

    walk(&mut window, &states, base);
    save_through_the_history(&mut window, &states, "Notes", "roundtrip-notes");
}

fn mixer_window(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Mix");
    window.import_three();
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    window.add_phrase(synth, 0, 2 * BAR, vec![note(0, 480, 60)]);
    window.frame(&[]);
    window.click_page(1);
    assert!(window.wb().mixer_open());
    window
}

#[test]
fn mixer_edits_undo_redo_and_survive_save_and_reopen() {
    let mut window = mixer_window("roundtrip-mixer");
    let base = undo_len(&mut window);
    let mut states = vec![view(&mut window)];
    let rows = window.wb().project().tracks().len();
    assert_eq!(rows, 4);

    for row in [0, rows - 1] {
        let mute = window.strip_point(row, "mute");
        window.click(mute);
        record(&mut window, &mut states, base);
        assert!(window.wb().project().tracks()[row].mix.mute);

        let solo = window.strip_point(row, "solo");
        window.click(solo);
        record(&mut window, &mut states, base);
        assert!(window.wb().project().tracks()[row].mix.solo);

        let before = window.wb().project().tracks()[row].mix.gain;
        let fader = window.strip_point(row, "fader");
        window.drag(fader, Point::new(fader.x, fader.y - 50.0));
        record(&mut window, &mut states, base);
        assert!(window.wb().project().tracks()[row].mix.gain > before);

        let pan = window.strip_point(row, "pan");
        window.drag(pan, Point::new(pan.x + 30.0, pan.y));
        record(&mut window, &mut states, base);
        assert!(window.wb().project().tracks()[row].mix.pan > 0.05);
    }

    walk(&mut window, &states, base);
    save_through_the_history(&mut window, &states, "Mix", "roundtrip-mixer");
}

fn open_browser(window: &mut Window) {
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
    assert!(window.layout().browser.width > 0.0, "the browser opened");
}

fn row_center(window: &mut Window, name: &str) -> Point {
    let layout = window.layout();
    let index = window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("no browser row named {name}"));
    let top = layout.browser.y + 28.0 + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    let list_bottom = layout.browser.bottom() - 110.0;
    let list_center = Point::new(layout.browser.x + 70.0, (top + list_bottom) * 0.5);
    for _ in 0..24 {
        let y = top + 22.0 + 44.0 * index as f32 - window.wb().browser_scroll();
        if y <= list_bottom - 22.0 {
            return Point::new(layout.browser.x + 70.0, y);
        }
        window.frame(&[
            purloom_ui::Event::PointerMoved(list_center),
            purloom_ui::Event::Wheel {
                at: list_center,
                dx: 0.0,
                dy: -3.0,
                modifiers: purloom_ui::Modifiers::default(),
            },
        ]);
        window.frame(&[]);
    }
    let y = top + 22.0 + 44.0 * index as f32 - window.wb().browser_scroll();
    Point::new(layout.browser.x + 70.0, y)
}

fn insert_selected_row(window: &mut Window, name: &str) {
    let row = row_center(window, name);
    window.click(row);
    let browser = window.layout().browser;
    let button = Point::new(browser.right() - 12.0 - 48.0, browser.bottom() - 8.0 - 14.0);
    window.click(button);
}

fn devices_of(window: &mut Window, track: TrackId) -> Vec<String> {
    let tracks = window.wb().project().tracks().to_vec();
    let found = tracks.iter().find(|t| t.id == track).unwrap();
    found
        .devices
        .iter()
        .map(|device| {
            device.inner.as_ref().map_or_else(
                || device.kind.as_str().to_owned(),
                |suite| suite.name.clone(),
            )
        })
        .collect()
}

#[test]
fn browser_inserts_undo_redo_and_survive_save_and_reopen() {
    let mut window = Window::new("roundtrip-browser");
    window.create_project("Browse");
    let keys = window.add_track("Keys");
    window.import_three();
    open_browser(&mut window);
    window.frame(&[]);
    let base = undo_len(&mut window);
    let mut states = vec![view(&mut window)];
    assert!(window.wb().editor().selection().tracks.is_empty());

    let row = row_center(&mut window, "Basic Synth");
    window.double_click(row);
    record(&mut window, &mut states, base);
    let tracks = window.wb().project().tracks().to_vec();
    assert_eq!(tracks.len(), 5);
    assert_eq!(tracks[4].name, "Basic Synth");
    assert_eq!(devices_of(&mut window, tracks[4].id), ["Basic Synth"]);

    window.select_track_row(0);
    insert_selected_row(&mut window, "Basic Synth");
    record(&mut window, &mut states, base);
    assert_eq!(devices_of(&mut window, keys), ["Basic Synth"]);

    insert_selected_row(&mut window, "Peak EQ");
    record(&mut window, &mut states, base);
    assert_eq!(devices_of(&mut window, keys), ["Basic Synth", "Peak EQ"]);

    let clips_before = window.wb().project().clips().len();
    let audio_track = window.wb().project().tracks()[1].id;
    window.select_track_row(1);
    insert_selected_row(&mut window, "tone-48000.wav");
    record(&mut window, &mut states, base);
    let project = window.wb().project();
    assert_eq!(project.clips().len(), clips_before + 1);
    let added = project
        .clips()
        .values()
        .find(|clip| !states[states.len() - 2].clips.contains_key(&clip.id));
    let added = added.expect("the new clip");
    assert_eq!(added.track, audio_track);
    assert_eq!(added.start.0, 0);

    walk(&mut window, &states, base);
    save_through_the_history(&mut window, &states, "Browse", "roundtrip-browser");
}

#[test]
fn launcher_slots_undo_redo_and_survive_save_and_reopen() {
    let mut window = Window::new("roundtrip-launcher");
    window.create_project("Launch");
    window.import_three();
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    let notes = window.add_phrase(synth, 0, 2 * BAR, vec![note(0, 480, 60)]);
    window.frame(&[]);
    let audio = window.clip_ids()[0];
    let audio_track = window.wb().project().clips()[&audio].track;
    let base = undo_len(&mut window);
    let mut states = vec![view(&mut window)];

    let point = window.clip_center(audio);
    window.click(point);
    window.click_page(2);
    assert!(window.wb().launcher_open());
    let tracks = window.wb().project().tracks().to_vec();
    let column = tracks.iter().position(|t| t.id == audio_track).unwrap();
    let cell = window.launcher_cell(column, 0);
    window.right_click(cell);
    window.menu_row(cell, 0);
    record(&mut window, &mut states, base);
    let slot = LauncherSlot {
        track: audio_track,
        scene: 0,
    };
    let found = window.wb().project().launcher_slots().get(&slot).cloned();
    assert!(matches!(found, Some(LauncherClip::Audio(_))), "{found:?}");

    window.click_page(0);
    let point = window.clip_center(notes);
    window.click(point);
    window.click_page(2);
    let column = tracks.iter().position(|t| t.id == synth).unwrap();
    let cell = window.launcher_cell(column, 1);
    window.right_click(cell);
    window.menu_row(cell, 0);
    record(&mut window, &mut states, base);
    let slot = LauncherSlot {
        track: synth,
        scene: 1,
    };
    let found = window.wb().project().launcher_slots().get(&slot).cloned();
    assert!(matches!(found, Some(LauncherClip::Notes(_))), "{found:?}");

    walk(&mut window, &states, base);
    save_through_the_history(&mut window, &states, "Launch", "roundtrip-launcher");
}
