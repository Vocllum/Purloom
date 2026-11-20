mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::TrackId;
use purloom_gfx::Point;
use window_rig::Window;

fn open_browser(window: &mut Window) {
    let layout = window.layout();
    let band = layout.pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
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
    let top = layout.browser.y + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    Point::new(layout.browser.x + 70.0, top + 22.0 + 44.0 * index as f32)
}

fn insert_button(window: &mut Window) -> Point {
    let layout = window.layout();
    Point::new(
        layout.browser.right() - 12.0 - 48.0,
        layout.browser.bottom() - 8.0 - 14.0,
    )
}

fn select_first_track(window: &mut Window) {
    let layout = window.layout();
    let rows = purloom_ui::views::arrangement_layout(layout.page);
    window.click(Point::new(rows.headers.x + 40.0, rows.rows.y + 8.0));
}

fn devices_of(window: &mut Window, track: TrackId) -> Vec<String> {
    let tracks = window.wb().project().tracks().to_vec();
    let found = tracks
        .iter()
        .find(|candidate| candidate.id == track)
        .unwrap();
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
fn the_browser_lists_the_factory_content_and_the_project_audio() {
    let mut window = Window::new("browser-list");
    window.create_project("Browse");
    window.import_three();
    open_browser(&mut window);
    window.frame(&[]);
    let names: Vec<String> = window
        .wb()
        .browser_entries()
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    for factory in ["Basic Synth", "Peak EQ", "Gain"] {
        assert!(names.iter().any(|name| name == factory), "{names:?}");
    }
    assert!(
        names.iter().any(|name| name == "tone-44100.wav"),
        "{names:?}"
    );
}

#[test]
fn an_instrument_goes_onto_the_selected_track_through_the_insert_button() {
    let mut window = Window::new("browser-instrument");
    window.create_project("Insert");
    let track = window.add_track("Keys");
    open_browser(&mut window);
    select_first_track(&mut window);
    let row = row_center(&mut window, "Basic Synth");
    window.click(row);
    let button = insert_button(&mut window);
    window.click(button);
    assert_eq!(devices_of(&mut window, track), ["Basic Synth"]);
    assert_eq!(window.wb().project().tracks().len(), 1);
    assert!(window.wb().undo().changed);
    assert!(devices_of(&mut window, track).is_empty());
}

#[test]
fn a_double_click_inserts_into_a_new_track_when_none_is_selected_and_undo_removes_both() {
    let mut window = Window::new("browser-new-track");
    window.create_project("Fresh");
    open_browser(&mut window);
    let row = row_center(&mut window, "Basic Synth");
    window.double_click(row);
    let tracks = window.wb().project().tracks().to_vec();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].name, "Basic Synth");
    assert_eq!(devices_of(&mut window, tracks[0].id), ["Basic Synth"]);
    assert_eq!(window.wb().studio().history().undo_len(), 1);
    assert!(window.wb().undo().changed);
    assert!(window.wb().project().tracks().is_empty());
    assert!(window.wb().redo().changed);
    assert_eq!(window.wb().project().tracks().len(), 1);
}

#[test]
fn an_effect_needs_a_track_and_says_so_without_changing_the_project() {
    let mut window = Window::new("browser-effect");
    window.create_project("Effect");
    window.add_track("Bus");
    open_browser(&mut window);
    let row = row_center(&mut window, "Peak EQ");
    window.click(row);
    let before = window.wb().project().snapshot();
    let button = insert_button(&mut window);
    window.click(button);
    assert!(*window.wb().project() == before);
    select_first_track(&mut window);
    let button = insert_button(&mut window);
    window.click(button);
    let tracks = window.wb().project().tracks().to_vec();
    assert_eq!(tracks[0].devices.len(), 1);
}

#[test]
fn project_audio_becomes_a_clip_at_the_start_marker_of_the_selected_track() {
    let mut window = Window::new("browser-audio");
    window.create_project("Audio");
    window.import_three();
    let clips_before = window.wb().project().clips().len();
    let track = window.wb().project().tracks()[0].id;
    open_browser(&mut window);
    select_first_track(&mut window);
    let row = row_center(&mut window, "tone-48000.wav");
    window.click(row);
    let button = insert_button(&mut window);
    window.click(button);
    let project = window.wb().project();
    assert_eq!(project.clips().len(), clips_before + 1);
    let added = project.clips().values().last().unwrap();
    assert_eq!(added.track, track);
}
