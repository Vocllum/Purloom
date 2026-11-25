mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::thread;
use std::time::Instant;

use purloom_app::studio::{PreviewState, StudioEvent};
use purloom_app::BackendEvent;
use purloom_core::{AssetId, Project, TrackId};
use purloom_gfx::Point;
use purloom_ui::views::browser_preview_rect;
use purloom_ui::{Event, Key, Modifiers};
use std::collections::BTreeSet;
use window_rig::{Window, WATCHDOG};

fn open_browser(window: &mut Window) {
    let layout = window.layout();
    let band = layout.pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
    assert!(window.layout().browser.width > 0.0, "the browser opened");
}

fn row_index(window: &mut Window, name: &str) -> usize {
    window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("no browser row named {name}"))
}

fn row_center(window: &mut Window, name: &str) -> Point {
    let index = row_index(window, name);
    let layout = window.layout();
    let top = layout.browser.y + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    Point::new(layout.browser.x + 70.0, top + 22.0 + 44.0 * index as f32)
}

fn entry_names(window: &mut Window) -> Vec<String> {
    let entries = window.wb().browser_entries();
    entries.iter().map(|entry| entry.name.clone()).collect()
}

fn press(window: &mut Window, at: Point) {
    window.frame(&[Event::PointerMoved(at)]);
    window.frame(&[Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }]);
}

fn release(window: &mut Window, at: Point) {
    window.frame(&[Event::PointerReleased { at }]);
    window.frame(&[]);
}

fn preview_button(window: &mut Window, name: &str) -> Point {
    let index = row_index(window, name);
    let browser = window.layout().browser;
    browser_preview_rect(browser, index, 0.0).center()
}

fn insert_button(window: &mut Window) -> Point {
    let layout = window.layout();
    Point::new(
        layout.browser.right() - 12.0 - 48.0,
        layout.browser.bottom() - 8.0 - 14.0,
    )
}

fn focus_search(window: &mut Window) {
    let browser = window.layout().browser;
    let field = Point::new(browser.x + 100.0, browser.y + 8.0 + 18.0 + 8.0 + 14.0);
    window.click(field);
}

fn select_first_track(window: &mut Window) {
    let layout = window.layout();
    let rows = purloom_ui::views::arrangement_layout(layout.page);
    window.click(Point::new(rows.headers.x + 40.0, rows.rows.y + 8.0));
}

fn asset_named(window: &mut Window, name: &str) -> AssetId {
    let assets = window.wb().project().assets();
    let found = assets.values().find(|asset| asset.rel_path.ends_with(name));
    found.map(|asset| asset.id).expect("an imported asset")
}

fn selected_tracks(window: &mut Window) -> BTreeSet<TrackId> {
    window.wb().studio().editor().selection().tracks.clone()
}

fn until(window: &mut Window, what: &str, done: impl Fn(&mut Window) -> bool) {
    let deadline = Instant::now() + WATCHDOG;
    while !done(window) {
        assert!(Instant::now() < deadline, "gave up waiting until {what}");
        window.poll();
        window.frame(&[]);
        thread::yield_now();
    }
}

fn previewing(window: &mut Window, asset: AssetId, state: PreviewState) -> bool {
    window.wb().studio().preview() == Some((asset, state))
}

fn project_playing(window: &mut Window) -> bool {
    window.poll();
    window.poll();
    window
        .wb()
        .studio()
        .audio()
        .is_some_and(|status| status.playing)
}

fn silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.to_bits() == 0)
}

struct Quiet {
    project: Project,
    undo: usize,
    dirty: bool,
    edits: u64,
}

impl Quiet {
    fn of(window: &mut Window) -> Self {
        let studio = window.wb().studio();
        Self {
            project: studio.project().snapshot(),
            undo: studio.history().undo_len(),
            dirty: studio.is_dirty(),
            edits: studio.edits(),
        }
    }

    fn assert_unchanged(&self, window: &mut Window) {
        let studio = window.wb().studio();
        assert_eq!(&self.project, studio.project());
        assert_eq!(self.undo, studio.history().undo_len());
        assert_eq!(self.dirty, studio.is_dirty());
        assert_eq!(self.edits, studio.edits());
    }
}

fn ready(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Preview");
    window.import_three();
    open_browser(&mut window);
    window.audio_ready();
    window
}

#[test]
fn the_row_button_previews_and_stops_a_project_sample_and_leaves_focus_selection_and_history_alone()
{
    let mut window = ready("preview-row");
    select_first_track(&mut window);
    let pick = row_center(&mut window, "tone-44100.wav");
    window.click(pick);
    focus_search(&mut window);
    window.text("tone");
    window.frame(&[]);
    let focus = window.ui.focused();
    assert!(focus.is_some(), "the search field has the keyboard");
    let tracks = selected_tracks(&mut window);
    assert!(!tracks.is_empty());
    let quiet = Quiet::of(&mut window);

    let button = preview_button(&mut window, "tone-48000.wav");
    let sounding = asset_named(&mut window, "tone-48000.wav");
    window.click(button);
    assert_eq!(window.ui.focused(), focus);
    assert_eq!(selected_tracks(&mut window), tracks);
    until(&mut window, "the preview plays", |window| {
        previewing(window, sounding, PreviewState::Playing)
    });
    assert_eq!(window.ui.focused(), focus);
    let device = window.devices.last().unwrap();
    assert!(device.render(2_000).iter().any(|sample| *sample != 0.0));

    window.click(button);
    assert_eq!(window.wb().studio().preview(), None);
    assert_eq!(window.ui.focused(), focus);
    assert!(silent(&device.render(2_000)[2 * 480..]));
    quiet.assert_unchanged(&mut window);

    let clips = window.wb().project().clips().len();
    let insert = insert_button(&mut window);
    window.click(insert);
    let picked = asset_named(&mut window, "tone-44100.wav");
    let project = window.wb().project();
    assert_eq!(project.clips().len(), clips + 1);
    assert_eq!(project.clips().values().last().unwrap().asset, picked);
}

#[test]
fn space_keeps_driving_only_the_project_while_a_preview_sounds() {
    let mut window = ready("preview-space");
    let sounding = asset_named(&mut window, "tone-48000.wav");
    let button = preview_button(&mut window, "tone-48000.wav");
    window.click(button);
    until(&mut window, "the preview plays", |window| {
        previewing(window, sounding, PreviewState::Playing)
    });
    assert_eq!(window.ui.focused(), None);
    let device = window.devices.last().unwrap();

    window.plain(Key::Space);
    device.render(512);
    assert!(project_playing(&mut window), "Space started the project");
    assert!(previewing(&mut window, sounding, PreviewState::Playing));

    window.plain(Key::Space);
    device.render(512);
    device.render(512);
    assert!(!project_playing(&mut window), "Space stopped the project");
    assert!(previewing(&mut window, sounding, PreviewState::Playing));

    window.click(button);
    assert_eq!(window.wb().studio().preview(), None);
}

#[test]
fn a_preview_started_while_the_project_plays_leaves_space_to_the_project() {
    let mut window = ready("preview-over-play");
    let device = window.devices.last().unwrap();
    window.plain(Key::Space);
    device.render(512);
    assert!(project_playing(&mut window), "Space started the project");

    let sounding = asset_named(&mut window, "tone-48000.wav");
    let button = preview_button(&mut window, "tone-48000.wav");
    window.click(button);
    until(&mut window, "the preview plays", |window| {
        previewing(window, sounding, PreviewState::Playing)
    });
    device.render(512);
    assert!(
        project_playing(&mut window),
        "the preview left the project playing"
    );

    window.plain(Key::Space);
    device.render(512);
    device.render(512);
    assert!(!project_playing(&mut window), "Space stopped the project");
    assert!(previewing(&mut window, sounding, PreviewState::Playing));
    assert!(device.render(2_000).iter().any(|sample| *sample != 0.0));

    window.click(button);
    assert_eq!(window.wb().studio().preview(), None);
}

#[test]
fn the_window_goes_back_to_rest_when_a_preview_ends_by_itself() {
    let mut window = ready("preview-rest");
    window.wait(30.0);
    window.wait(30.0);
    assert!(
        !window.wb().animating(),
        "the window rests before the preview"
    );
    let sounding = asset_named(&mut window, "tone-48000.wav");
    let button = preview_button(&mut window, "tone-48000.wav");
    window.click(button);
    until(&mut window, "the preview plays", |window| {
        previewing(window, sounding, PreviewState::Playing)
    });
    window.frame(&[]);
    assert!(
        !window.wb().animating(),
        "a sounding preview needs no frames"
    );

    let device = window.devices.last().unwrap();
    device.render(100_000);
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().preview().is_some() {
        assert!(Instant::now() < deadline, "the preview never ended");
        window.poll();
        thread::yield_now();
    }
    assert!(window.wb().animating(), "the row still shows Stop");
    assert!(window.content.poll(window.now).wants_frame);
    window.frame(&[]);
    assert!(!window.wb().animating());
    assert!(!window.content.poll(window.now).wants_frame);
}

#[test]
fn a_preview_that_fails_tells_the_user_and_returns_the_row_to_preview_and_the_window_to_rest() {
    let mut window = ready("preview-fail");
    let name = "tone-96000.wav";
    let record = window
        .wb()
        .project()
        .assets()
        .values()
        .find(|asset| asset.rel_path.ends_with(name))
        .cloned()
        .unwrap();
    let folder = window.wb().studio().folder().unwrap().to_path_buf();
    fs::remove_file(folder.join(&record.rel_path)).unwrap();

    let button = preview_button(&mut window, name);
    window.click(button);
    until(&mut window, "the preview fails", |window| {
        window.wb().studio().preview().is_none()
    });
    assert!(window.wb().toast_count() >= 1, "the failure is shown");
    let events = window.wb().take_events();
    let said = events.iter().any(|event| {
        matches!(event, StudioEvent::Notice { text, .. }
            if text.contains("Cannot preview tone-96000.wav") && text.contains("Import it again"))
    });
    assert!(said, "{events:?}");
    window.wait(30.0);
    window.wait(30.0);
    assert_eq!(window.wb().shown_preview(), None);
    assert!(!window.wb().animating());
    assert!(!window.content.poll(window.now).wants_frame);
}

#[test]
fn a_damaged_file_also_tells_the_user_what_to_do() {
    let mut window = ready("preview-damaged");
    let name = "tone-96000.wav";
    let record = window
        .wb()
        .project()
        .assets()
        .values()
        .find(|asset| asset.rel_path.ends_with(name))
        .cloned()
        .unwrap();
    let folder = window.wb().studio().folder().unwrap().to_path_buf();
    fs::write(folder.join(&record.rel_path), b"not audio any more").unwrap();

    let button = preview_button(&mut window, name);
    window.click(button);
    until(&mut window, "the preview fails", |window| {
        window.wb().studio().preview().is_none()
    });
    assert!(window.wb().toast_count() >= 1, "the failure is shown");
    let events = window.wb().take_events();
    let said = events.iter().any(|event| {
        matches!(event, StudioEvent::Notice { text, .. }
            if text.contains("Cannot preview tone-96000.wav") && text.contains("Import it again"))
    });
    assert!(said, "{events:?}");
    assert_eq!(window.wb().project().assets().len(), 3);
}

#[test]
fn a_device_rebuild_returns_the_row_to_preview_and_nothing_replays() {
    let mut window = ready("preview-rebuild");
    let sounding = asset_named(&mut window, "tone-48000.wav");
    let button = preview_button(&mut window, "tone-48000.wav");
    window.click(button);
    until(&mut window, "the preview plays", |window| {
        previewing(window, sounding, PreviewState::Playing)
    });
    window.frame(&[]);
    assert_eq!(
        window.wb().shown_preview(),
        Some((sounding, PreviewState::Playing))
    );

    let device = window.devices.last().unwrap();
    device.sim.emit(BackendEvent::Rebuild);
    until(&mut window, "the row is back to Preview", |window| {
        window.wb().shown_preview().is_none()
    });
    assert_eq!(window.wb().studio().preview(), None);

    device.advance(1_000_000_000);
    until(&mut window, "the output reopens", |_| {
        device.sim.opens().len() == 2
    });
    window.audio_ready();
    assert_eq!(window.wb().studio().preview(), None);
    assert_eq!(window.wb().shown_preview(), None);
    assert!(silent(&device.render(2_000)));
}

#[test]
fn factory_rows_have_no_preview_button() {
    let mut window = ready("preview-factory");
    let factory = row_index(&mut window, "Basic Synth");
    let browser = window.layout().browser;
    window.click(browser_preview_rect(browser, factory, 0.0).center());
    assert_eq!(window.wb().studio().preview(), None);
}

#[test]
fn a_preview_does_not_outlive_the_row_that_holds_its_stop_button() {
    let mut window = ready("preview-reach");
    let sounding = asset_named(&mut window, "tone-48000.wav");
    let button = preview_button(&mut window, "tone-48000.wav");
    window.click(button);
    until(&mut window, "the preview plays", |window| {
        previewing(window, sounding, PreviewState::Playing)
    });

    focus_search(&mut window);
    window.text("zzz-nothing-matches");
    window.frame(&[]);
    window.frame(&[]);
    assert!(window.wb().browser_entries().is_empty());
    assert_eq!(window.wb().studio().preview(), None);
    let device = window.devices.last().unwrap();
    device.render(1_000);
    assert!(silent(&device.render(2_000)));

    let mut window = ready("preview-closed");
    let sounding = asset_named(&mut window, "tone-48000.wav");
    let button = preview_button(&mut window, "tone-48000.wav");
    window.click(button);
    until(&mut window, "the preview plays", |window| {
        previewing(window, sounding, PreviewState::Playing)
    });
    let band = window.layout().pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
    assert_eq!(window.layout().browser.width, 0.0, "the browser closed");
    assert_eq!(window.wb().studio().preview(), None);
}

#[test]
fn a_held_stop_does_not_replay_the_sample_that_ended_under_the_pointer() {
    let mut window = ready("preview-held-stop");
    let sounding = asset_named(&mut window, "tone-48000.wav");
    let button = preview_button(&mut window, "tone-48000.wav");
    window.click(button);
    until(&mut window, "the preview plays", |window| {
        previewing(window, sounding, PreviewState::Playing)
    });
    window.frame(&[]);
    let device = window.devices.last().unwrap();

    press(&mut window, button);
    device.render(100_000);
    until(
        &mut window,
        "the preview ends under the pointer",
        |window| window.wb().studio().preview().is_none(),
    );
    window.frame(&[]);
    release(&mut window, button);
    assert_eq!(window.wb().studio().preview(), None);
    assert_eq!(window.wb().shown_preview(), None);
}

#[test]
fn a_press_on_one_sample_does_not_preview_another_that_took_its_row() {
    let mut window = ready("preview-held-row");
    focus_search(&mut window);
    window.text("tone-4");
    window.frame(&[]);
    window.frame(&[]);
    let names = entry_names(&mut window);
    assert_eq!(names.len(), 2, "{names:?}");
    let focus = window.ui.focused();
    assert!(focus.is_some(), "the search field has the keyboard");

    let button = preview_button(&mut window, &names[0]);
    press(&mut window, button);
    let extra = names[1].chars().nth(6).unwrap().to_string();
    window.text(&extra);
    window.frame(&[]);
    window.frame(&[]);
    assert_eq!(entry_names(&mut window), [names[1].clone()]);

    release(&mut window, button);
    assert_eq!(window.wb().studio().preview(), None);
    assert_eq!(window.ui.focused(), focus);
}
