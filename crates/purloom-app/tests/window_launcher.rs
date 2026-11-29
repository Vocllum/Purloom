mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::Dialog;
use purloom_core::{ClipId, LauncherClip, LauncherSlot, TrackId};
use purloom_ui::{Key, Modifiers};
use window_rig::{note, primary, Window};

const BAR: i64 = 3_840;

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

struct Launch {
    window: Window,
    audio: ClipId,
    audio_track: TrackId,
    notes: ClipId,
    notes_track: TrackId,
}

fn launch(tag: &str) -> Launch {
    let mut window = Window::new(tag);
    window.create_project("Launch");
    window.import_three();
    let notes_track = window.add_track("Synth");
    window.add_synth(notes_track);
    let notes = window.add_phrase(notes_track, 0, 2 * BAR, vec![note(0, 480, 60)]);
    window.frame(&[]);
    let audio = window.clip_ids()[0];
    let audio_track = window.wb().project().clips()[&audio].track;
    Launch {
        window,
        audio,
        audio_track,
        notes,
        notes_track,
    }
}

impl Launch {
    fn column(&mut self, track: TrackId) -> usize {
        self.window
            .wb()
            .project()
            .tracks()
            .iter()
            .position(|found| found.id == track)
            .unwrap()
    }

    fn slot(&mut self, track: TrackId, scene: u32) -> LauncherSlot {
        LauncherSlot { track, scene }
    }

    fn steps(&mut self) -> usize {
        self.window.wb().studio().history().undo_len()
    }

    fn copy_into(&mut self, track: TrackId, scene: u32) {
        let column = self.column(track);
        let cell = self.window.launcher_cell(column, scene);
        self.window.right_click(cell);
        self.window.menu_row(cell, 0);
    }
}

#[test]
fn a_selected_audio_clip_is_copied_into_a_slot_and_undo_clears_it() {
    let mut l = launch("launch-copy-audio");
    let point = l.window.clip_center(l.audio);
    l.window.click(point);
    l.window.click_page(2);
    assert!(l.window.wb().launcher_open());
    let steps = l.steps();
    l.copy_into(l.audio_track, 0);
    let slot = l.slot(l.audio_track, 0);
    let found = l.window.wb().project().launcher_slots().get(&slot).cloned();
    assert!(matches!(found, Some(LauncherClip::Audio(_))), "{found:?}");
    assert_eq!(l.steps(), steps + 1);
    assert!(l.window.wb().undo().changed);
    assert!(!l.window.wb().project().launcher_slots().contains_key(&slot));
    assert!(l.window.wb().redo().changed);
    assert!(l.window.wb().project().launcher_slots().contains_key(&slot));
}

#[test]
fn a_selected_note_clip_becomes_a_notes_slot() {
    let mut l = launch("launch-copy-notes");
    let point = l.window.clip_center(l.notes);
    l.window.click(point);
    l.window.click_page(2);
    l.copy_into(l.notes_track, 1);
    let slot = l.slot(l.notes_track, 1);
    let found = l.window.wb().project().launcher_slots().get(&slot).cloned();
    assert!(matches!(found, Some(LauncherClip::Notes(_))), "{found:?}");
}

#[test]
fn copying_without_a_selected_clip_is_not_offered() {
    let mut l = launch("launch-no-selection");
    l.window.click_page(2);
    let steps = l.steps();
    l.copy_into(l.audio_track, 0);
    assert_eq!(l.steps(), steps);
    assert!(l.window.wb().project().launcher_slots().is_empty());
}

#[test]
fn launching_a_slot_and_returning_to_the_arranger_use_the_real_launcher() {
    let mut l = launch("launch-play");
    let point = l.window.clip_center(l.audio);
    l.window.click(point);
    l.window.click_page(2);
    l.copy_into(l.audio_track, 0);
    let column = l.column(l.audio_track);
    let cell = l.window.launcher_play(column, 0);
    l.window.click(cell);
    l.window.tick();
    let state = l.window.wb().studio().launcher_state(l.audio_track);
    assert!(
        state.queued.is_some() || state.source != purloom_app::LauncherSource::Arranger,
        "{state:?}"
    );
    let back = l.window.launcher_head(column, "arranger");
    l.window.click(back);
    l.window.tick();
    let state = l.window.wb().studio().launcher_state(l.audio_track);
    assert_eq!(
        state.source,
        purloom_app::LauncherSource::Arranger,
        "{state:?}"
    );
    assert_ne!(
        state.queued,
        Some(purloom_app::LauncherSource::Clip(0)),
        "the queued clip is cancelled: {state:?}"
    );
}

#[test]
fn the_slot_menu_copies_to_the_arranger_and_clears_the_slot() {
    let mut l = launch("launch-menu");
    let point = l.window.clip_center(l.audio);
    l.window.click(point);
    l.window.click_page(2);
    l.copy_into(l.audio_track, 0);
    let column = l.column(l.audio_track);
    let slot = l.slot(l.audio_track, 0);
    let before = l.window.wb().project().clips().len();
    let steps = l.steps();

    let cell = l.window.launcher_cell(column, 0);
    l.window.right_click(cell);
    l.window.menu_row(cell, 1);
    assert_eq!(l.window.wb().project().clips().len(), before + 1);
    assert_eq!(l.steps(), steps + 1);

    let cell = l.window.launcher_cell(column, 0);
    l.window.right_click(cell);
    l.window.menu_row(cell, 2);
    assert!(!l.window.wb().project().launcher_slots().contains_key(&slot));
    assert_eq!(l.steps(), steps + 2);
    assert!(l.window.wb().undo().changed);
    assert!(l.window.wb().project().launcher_slots().contains_key(&slot));
    let _ = Modifiers::default();
}

#[test]
fn a_scene_button_launches_every_filled_slot_in_its_row() {
    let mut l = launch("launch-scene");
    let point = l.window.clip_center(l.audio);
    l.window.click(point);
    l.window.click_page(2);
    l.copy_into(l.audio_track, 0);
    let scene = l.window.launcher_scene_button(0);
    l.window.click(scene);
    l.window.tick();
    let state = l.window.wb().studio().launcher_state(l.audio_track);
    assert!(
        state.queued.is_some() || state.source != purloom_app::LauncherSource::Arranger,
        "{state:?}"
    );
}

fn copy_in(window: &mut Window, clip: ClipId, slot: LauncherSlot) {
    let applied = window.edit(purloom_core::Command::CopyToLauncher { clip, slot });
    assert!(applied.changed, "{applied:?}");
}

#[test]
fn sparse_high_scene_ids_open_render_and_act_on_their_own_scene() {
    let mut l = launch("launch-sparse");
    let clip = l.audio;
    let track = l.audio_track;
    let wanted = [0_u32, 70_000, 4_000_000_000, u32::MAX];
    for scene in wanted {
        copy_in(&mut l.window, clip, LauncherSlot { track, scene });
    }
    for scene in 200_000..200_012_u32 {
        copy_in(&mut l.window, clip, LauncherSlot { track, scene });
    }
    l.window.click_page(2);
    let rows = l.window.wb().launcher_rows();
    assert_eq!(rows.len(), 11 + 13, "{rows:?}");
    assert_eq!(
        rows.last(),
        Some(&u32::MAX),
        "no scene is appended past the end"
    );
    assert!(rows.windows(2).all(|pair| pair[0] < pair[1]));
    for scene in wanted {
        assert!(rows.contains(&scene), "{scene} in {rows:?}");
    }
    assert!(rows.contains(&4_000_000_001));
    let _ = l.window.picture(window_rig::SIZE, 1.0);

    l.window.launcher_scroll_lines(40.0);
    assert!(l.window.wb().launcher_scroll().0 > 0.0, "the page scrolled");
    let column = l.column(track);
    let cell = l.window.launcher_play(column, 4_000_000_000);
    l.window.click(cell);
    l.window.tick();
    let state = l.window.wb().studio().launcher_state(track);
    assert!(
        state.queued == Some(purloom_app::LauncherSource::Clip(4_000_000_000))
            || state.source == purloom_app::LauncherSource::Clip(4_000_000_000),
        "{state:?}"
    );

    let before = l.window.wb().project().clips().len();
    let cell = l.window.launcher_cell(column, 4_000_000_000);
    l.window.right_click(cell);
    l.window.menu_row(cell, 1);
    assert_eq!(l.window.wb().project().clips().len(), before + 1);

    let back = l.window.launcher_head(column, "arranger");
    l.window.click(back);
    l.window.tick();
    let scene = l.window.launcher_scene_button(u32::MAX);
    l.window.click(scene);
    l.window.tick();
    let state = l.window.wb().studio().launcher_state(track);
    assert!(
        state.queued == Some(purloom_app::LauncherSource::Clip(u32::MAX))
            || state.source == purloom_app::LauncherSource::Clip(u32::MAX),
        "{state:?}"
    );
}

#[test]
fn continuous_scenes_scroll_and_a_click_after_scrolling_launches_the_scene_under_it() {
    let mut l = launch("launch-scroll");
    let clip = l.audio;
    let track = l.audio_track;
    for scene in 0..20_u32 {
        copy_in(&mut l.window, clip, LauncherSlot { track, scene });
    }
    l.window.click_page(2);
    let rows = l.window.wb().launcher_rows();
    assert_eq!(rows, (0..=20).collect::<Vec<u32>>());
    assert_eq!(l.window.wb().launcher_scroll(), (0.0, 0.0));
    l.window.launcher_scroll_lines(40.0);
    assert!(l.window.wb().launcher_scroll().0 > 0.0);
    let column = l.column(track);
    let cell = l.window.launcher_play(column, 17);
    l.window.click(cell);
    l.window.tick();
    let state = l.window.wb().studio().launcher_state(track);
    assert!(
        state.queued == Some(purloom_app::LauncherSource::Clip(17))
            || state.source == purloom_app::LauncherSource::Clip(17),
        "{state:?}"
    );

    l.window.launcher_scroll_lines(-80.0);
    assert_eq!(l.window.wb().launcher_scroll().0, 0.0);
    let notes_column = l.column(l.notes_track);
    let empty = l.window.launcher_cell(notes_column, 2);
    let before = l.window.wb().studio().launcher_state(l.notes_track);
    l.window.click(empty);
    assert_eq!(l.window.wb().studio().launcher_state(l.notes_track), before);
}

fn cell_in_view(l: &mut Launch, track: TrackId) -> purloom_gfx::Point {
    let column = l.column(track);
    let page = l.window.layout().page;
    let body = purloom_gfx::Rect::new(
        page.x,
        page.y + 28.0,
        page.width,
        (page.height - 28.0).max(0.0),
    );
    let below_heads = body.y + 38.0 + 8.0;
    let left_edge = body.x + 180.0;
    let right_edge = body.right() - purloom_ui::views::DOCKED_STOP_WIDTH;
    (0..=20_u32)
        .map(|scene| l.window.launcher_cell(column, scene))
        .find(|at| {
            body.contains(*at) && at.x > left_edge && at.x < right_edge && at.y > below_heads
        })
        .expect("a cell inside the page and below the track heads")
}

#[test]
fn the_wheel_scrolls_the_launcher_over_its_cells_and_not_behind_a_menu_or_a_chooser() {
    let mut l = launch("launch-wheel");
    let clip = l.audio;
    let track = l.audio_track;
    for scene in 0..20_u32 {
        copy_in(&mut l.window, clip, LauncherSlot { track, scene });
    }
    l.window.click_page(2);
    let offset = |l: &mut Launch| l.window.wb().launcher_scroll().0;
    let wheel_scenes = |l: &mut Launch, at: purloom_gfx::Point, lines: f32| {
        l.window.frame(&[
            purloom_ui::Event::PointerMoved(at),
            purloom_ui::Event::Wheel {
                at,
                dx: -lines,
                dy: 0.0,
                modifiers: Modifiers::default(),
            },
        ]);
        l.window.frame(&[]);
    };

    let over = cell_in_view(&mut l, track);
    wheel_scenes(&mut l, over, 3.0);
    let scrolled = offset(&mut l);
    assert!(scrolled > 0.0, "a wheel over a cell scrolls the page");

    let over = cell_in_view(&mut l, track);
    l.window.right_click(over);
    wheel_scenes(&mut l, over, 6.0);
    assert_eq!(offset(&mut l), scrolled, "an open slot menu owns the wheel");
    l.window.plain(Key::Escape);
    let over = cell_in_view(&mut l, track);
    wheel_scenes(&mut l, over, 3.0);
    let after_menu = offset(&mut l);
    assert!(
        after_menu > scrolled,
        "the page scrolls once the menu is gone"
    );

    l.window.key(Key::O, primary());
    assert_eq!(l.window.wb().dialog(), Dialog::Chooser);
    let over = cell_in_view(&mut l, track);
    wheel_scenes(&mut l, over, 6.0);
    assert_eq!(offset(&mut l), after_menu, "an open chooser owns the wheel");
    l.window.plain(Key::Escape);
    assert_eq!(l.window.wb().dialog(), Dialog::None);
    let over = cell_in_view(&mut l, track);
    wheel_scenes(&mut l, over, 3.0);
    assert!(
        offset(&mut l) > after_menu,
        "the page scrolls once the chooser is gone"
    );
}

#[test]
fn a_mixed_selection_offers_no_single_clip_copy_and_leaves_a_filled_slot_alone() {
    let mut l = launch("launch-mixed");
    let point = l.window.clip_center(l.audio);
    l.window.click(point);
    l.window.click_page(2);
    l.copy_into(l.audio_track, 0);
    let slot = l.slot(l.audio_track, 0);
    let filled = l.window.wb().project().launcher_slots().get(&slot).cloned();
    assert!(matches!(filled, Some(LauncherClip::Audio(_))));
    l.window.click_page(0);

    let audio = l.window.clip_center(l.audio);
    l.window.click(audio);
    let notes = l.window.clip_center(l.notes);
    l.window.click_with(notes, shift());
    assert_eq!(l.window.wb().selected_note_clips(), vec![l.notes]);
    l.window.click_page(2);
    let steps = l.steps();
    l.copy_into(l.audio_track, 0);
    assert_eq!(l.steps(), steps, "two selected clips are not one clip");
    assert_eq!(
        l.window.wb().project().launcher_slots().get(&slot).cloned(),
        filled
    );
}
