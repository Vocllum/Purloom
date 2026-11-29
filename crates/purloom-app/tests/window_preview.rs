mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::thread;
use std::time::Instant;

use purloom_app::lifecycle::{project_file, Choice};
use purloom_app::studio::{PreviewState, Request, StudioEvent};
use purloom_app::{ActionId, ActionTrigger, AppAction, BackendEvent, Dialog};
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_core::{AssetId, Command, Project, TrackId};
use purloom_gfx::{Color, Command as Draw, Mask, Point, Rect, Scene};
use purloom_ui::theme::{ACCENT_RECORD, CONTROL_STANDARD, SPACE_2, TEXT_11, TEXT_SECONDARY};
use purloom_ui::views::{browser_preview_rect, browser_volume_rect};
use purloom_ui::{Event, Key, Modifiers, TextStyle, TextSystem};
use std::collections::BTreeSet;
use window_rig::{primary, Window, SIZE, WATCHDOG};

fn open_browser(window: &mut Window) {
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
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

fn browser_body(window: &mut Window) -> Rect {
    let browser = window.layout().browser;
    Rect::new(
        browser.x,
        browser.y + 28.0,
        browser.width,
        (browser.height - 28.0).max(0.0),
    )
}

fn row_center(window: &mut Window, name: &str) -> Point {
    let index = row_index(window, name);
    let body = browser_body(window);
    let top = body.y + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    let list_bottom = body.bottom() - 110.0;
    let list_center = Point::new(body.x + 70.0, (top + list_bottom) * 0.5);
    for _ in 0..24 {
        let y = top + 22.0 + 44.0 * index as f32 - window.wb().browser_scroll();
        if y <= list_bottom - 22.0 {
            return Point::new(body.x + 70.0, y);
        }
        window.frame(&[
            Event::PointerMoved(list_center),
            Event::Wheel {
                at: list_center,
                dx: 0.0,
                dy: -3.0,
                modifiers: Modifiers::default(),
            },
        ]);
        window.frame(&[]);
    }
    let y = top + 22.0 + 44.0 * index as f32 - window.wb().browser_scroll();
    Point::new(body.x + 70.0, y)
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
    let _ = row_center(window, name);
    let index = row_index(window, name);
    let body = browser_body(window);
    browser_preview_rect(body, index, window.wb().browser_scroll()).center()
}

fn insert_button(window: &mut Window) -> Point {
    let layout = window.layout();
    Point::new(
        layout.browser.right() - 12.0 - 48.0,
        layout.browser.bottom() - 8.0 - 14.0,
    )
}

fn focus_search(window: &mut Window) {
    let body = browser_body(window);
    let field = Point::new(body.x + 100.0, body.y + 8.0 + 18.0 + 8.0 + 14.0);
    window.click(field);
}

fn select_first_track(window: &mut Window) {
    window.select_track_row(0);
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

    focus_search(&mut window);
    window.text("tone-96000");
    let browser = window.layout().browser;
    window.click(Point::new(browser.x + 20.0, browser.y + 12.0));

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

    focus_search(&mut window);
    window.text("tone-96000");
    let browser = window.layout().browser;
    window.click(Point::new(browser.x + 20.0, browser.y + 12.0));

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
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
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

const TONE: &str = "preview-tone.wav";
const RATE: u32 = 48_000;
const AMPLITUDE: f32 = 0.25;

fn import_tone(window: &mut Window) {
    let path = window.temp.join(TONE);
    let samples = vec![AMPLITUDE; 96_000];
    let bytes = encode_wav(&samples, 1, RATE, OutputFormat::Pcm16, Dither::None).unwrap();
    fs::write(&path, bytes).unwrap();
    window.frame(&[Event::FilesDropped(vec![path])]);
    window.settle();
    assert_eq!(window.wb().project().assets().len(), 1);
}

fn volume_project(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Volume");
    import_tone(&mut window);
    open_browser(&mut window);
    window.audio_ready();
    window
}

fn volume_area(window: &mut Window) -> Rect {
    browser_volume_rect(browser_body(window))
}

fn slider_point(area: Rect) -> Point {
    Point::new(area.x + CONTROL_STANDARD + SPACE_2 + 70.0, area.center().y)
}

fn speaker_point(area: Rect) -> Point {
    Point::new(area.x + CONTROL_STANDARD / 2.0, area.center().y)
}

fn volume_db(window: &mut Window) -> f32 {
    window.wb().studio().preview_volume().db()
}

fn draw_scene(window: &mut Window, events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, events)
}

fn volume_row_drawn(window: &mut Window) -> bool {
    let area = volume_area(window);
    let slider = slider_point(area);
    draw_scene(window, &[]).commands().iter().any(|command| {
        matches!(command, Draw::Gradient { rect, .. }
            if rect.width == 10.0 && rect.height == 22.0 && rect.center().y == slider.y
                && area.contains(rect.center()))
    })
}

fn glyphs(scene: &Scene, area: Rect, ink: Color) -> Vec<&Mask> {
    let mut clips = vec![area];
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Draw::PushClip(rect) => {
                let clip = clips.last().unwrap().intersect(*rect);
                clips.push(clip);
                None
            }
            Draw::PopClip => {
                clips.pop();
                None
            }
            Draw::Mask { x, y, mask, color }
                if *color == ink
                    && clips
                        .last()
                        .unwrap()
                        .contains(Point::new(*x as f32, *y as f32)) =>
            {
                Some(mask.as_ref())
            }
            _ => None,
        })
        .collect()
}

fn assert_written(scene: &Scene, area: Rect, text: &str, style: TextStyle, ink: Color) {
    let mut system = TextSystem::bundled();
    let layout = system.layout(text, style, None);
    let mut expected = Scene::new(400, 40, Color::rgb(0, 0, 0));
    system.draw(&mut expected, &layout, Point::new(0.0, 0.0), ink);
    let expected = glyphs(&expected, Rect::new(-100.0, -100.0, 500.0, 140.0), ink);
    assert!(!expected.is_empty());
    assert!(glyphs(scene, area, ink) == expected, "expected {text:?}");
}

fn assert_readout(window: &mut Window, text: &str) {
    let area = volume_area(window);
    let value = Rect::new(area.right() - 56.0, area.y, 56.0, area.height);
    assert_written(
        &draw_scene(window, &[]),
        value,
        text,
        TEXT_11.mono(),
        TEXT_SECONDARY,
    );
}

fn start_tone(window: &mut Window) -> Point {
    let button = preview_button(window, TONE);
    let asset = asset_named(window, TONE);
    window.click(button);
    until(window, "the tone starts playing", |window| {
        previewing(window, asset, PreviewState::Playing)
    });
    button
}

fn export_bytes(window: &mut Window, name: &str) -> Vec<u8> {
    let output = window.temp.join(name);
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    window.text(&output.to_string_lossy());
    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    window.plain(Key::Enter);
    fs::read(output).unwrap()
}

#[test]
fn the_volume_row_follows_project_assets_even_when_the_search_hides_every_row() {
    let mut window = Window::new("volume-row-assets");
    window.create_project("Assets");
    open_browser(&mut window);
    assert!(!volume_row_drawn(&mut window));

    import_tone(&mut window);
    assert!(volume_row_drawn(&mut window));
    assert_readout(&mut window, "+0.0 dB");

    focus_search(&mut window);
    window.text("no-matching-audio-or-instruments");
    assert!(window.wb().browser_entries().is_empty());
    assert!(volume_row_drawn(&mut window));
    let clip = window.clip_ids()[0];
    let asset = asset_named(&mut window, TONE);
    window.edit(Command::RemoveClip { id: clip });
    assert!(volume_row_drawn(&mut window));
    window.edit(Command::RemoveAsset { id: asset });
    assert!(window.wb().project().assets().is_empty());
    assert!(!volume_row_drawn(&mut window));
}

#[test]
fn the_volume_row_and_rebound_commands_share_a_value_outside_the_saved_mix() {
    let mut window = volume_project("volume-row-commands");
    window
        .wb()
        .set_shortcut_overrides(vec![
            (
                ActionId::from_app_action(AppAction::PreviewVolumeDown).unwrap(),
                vec!["Q".parse::<ActionTrigger>().unwrap()],
            ),
            (
                ActionId::from_app_action(AppAction::PreviewVolumeUp).unwrap(),
                vec!["W".parse::<ActionTrigger>().unwrap()],
            ),
            (
                ActionId::from_app_action(AppAction::ResetPreviewVolume).unwrap(),
                vec!["R".parse::<ActionTrigger>().unwrap()],
            ),
            (
                ActionId::from_app_action(AppAction::MutePreview).unwrap(),
                vec!["M".parse::<ActionTrigger>().unwrap()],
            ),
        ])
        .unwrap();
    window.key(Key::S, primary());
    window.settle();
    let file = project_file(window.wb().folder());
    let saved = fs::read(&file).unwrap();
    assert!(!window.wb().studio().is_dirty());
    let original = Quiet::of(&mut window);
    let redo = window.wb().history().redo_len();
    let mix = export_bytes(&mut window, "baseline.wav");

    let area = volume_area(&mut window);
    let slider = slider_point(area);
    window.drag(slider, Point::new(slider.x - 24.0, slider.y));
    let dragged = volume_db(&mut window);
    assert!(dragged < -8.0 && dragged > -9.0, "{dragged}");
    window.wheel_at(slider, 1.0);
    let wheeled = volume_db(&mut window);
    assert!((wheeled - dragged + 0.485).abs() < 0.002, "{wheeled}");
    assert_readout(&mut window, &format!("{wheeled:+.1} dB"));
    window.wait(0.5);
    window.double_click(slider);
    assert_eq!(volume_db(&mut window), 0.0);

    window.plain(Key::Q);
    assert_eq!(volume_db(&mut window), -1.0);
    assert_readout(&mut window, "-1.0 dB");
    window.plain(Key::W);
    assert_eq!(volume_db(&mut window), 0.0);
    assert_readout(&mut window, "+0.0 dB");
    window.plain(Key::Q);
    let speaker = speaker_point(area);
    window.click(speaker);
    assert!(window.wb().studio().preview_volume().muted());
    assert_eq!(volume_db(&mut window), -1.0);
    assert_readout(&mut window, "Muted");
    window.plain(Key::M);
    assert!(!window.wb().studio().preview_volume().muted());
    assert_readout(&mut window, "-1.0 dB");
    window.plain(Key::R);
    assert_eq!(volume_db(&mut window), 0.0);
    assert_readout(&mut window, "+0.0 dB");

    window.plain(Key::Q);
    window.plain(Key::M);
    start_tone(&mut window);
    original.assert_unchanged(&mut window);
    assert_eq!(window.wb().history().redo_len(), redo);
    window.key(Key::S, primary());
    window.settle();
    assert_eq!(fs::read(file).unwrap(), saved);
    assert_eq!(export_bytes(&mut window, "muted.wav"), mix);
    original.assert_unchanged(&mut window);
}

#[test]
fn volume_gestures_keep_the_search_caret_and_space_still_controls_the_project() {
    let mut window = volume_project("volume-row-focus");
    focus_search(&mut window);
    window.text("preview");
    window.plain(Key::Left);
    let caret = window.ui.ime_request().expect("the Browser search caret");
    let area = volume_area(&mut window);
    let slider = slider_point(area);
    assert!(window.ui.keeps_focus_at(slider));
    window.press_at(slider);
    assert!(window.ui.is_dragging());
    assert_eq!(window.ui.ime_request(), Some(caret));
    let dragged = Point::new(slider.x - 20.0, slider.y);
    window.move_to(dragged);
    assert!(volume_db(&mut window) < 0.0);
    assert_eq!(window.ui.ime_request(), Some(caret));
    window.release_at(dragged);
    let before_wheel = volume_db(&mut window);
    window.wheel_at(slider, 1.0);
    assert!(volume_db(&mut window) < before_wheel);
    assert_eq!(window.ui.focused(), Some(caret.field));
    assert_eq!(window.ui.ime_request(), Some(caret));
    assert_eq!(entry_names(&mut window), [TONE]);

    start_tone(&mut window);
    let preview = window.wb().studio().preview();
    window.plain(Key::Space);
    assert!(!project_playing(&mut window));
    assert_eq!(window.ui.ime_request(), Some(caret));
    let row = row_center(&mut window, TONE);
    window.click(row);
    assert_eq!(window.ui.focused(), None);
    let device = window.devices.last().unwrap();
    window.plain(Key::Space);
    device.render(512);
    assert!(project_playing(&mut window));
    assert_eq!(window.wb().studio().preview(), preview);
    window.plain(Key::Space);
    device.render(512);
    device.render(512);
    assert!(!project_playing(&mut window));
    assert_eq!(window.wb().studio().preview(), preview);
}

#[test]
fn starting_a_preview_draws_the_short_notice_for_off_low_and_muted_volume() {
    let mut window = volume_project("volume-row-notices");
    let area = volume_area(&mut window);
    let slider = slider_point(area);
    let speaker = speaker_point(area);
    let message = Rect::new(
        area.x,
        area.bottom() + SPACE_2,
        area.width,
        TEXT_11.line_height,
    );
    let device = window.devices.last().unwrap();
    for (lines, muted, notice) in [
        (100.0, false, "Preview volume is off."),
        (85.0, false, "Preview volume is low."),
        (0.0, true, "Preview is muted."),
    ] {
        window.move_to(slider);
        window.wait(0.5);
        window.double_click(slider);
        window.wheel_at(slider, lines);
        if muted {
            window.click(speaker);
        }
        let button = start_tone(&mut window);
        let scene = draw_scene(&mut window, &[]);
        assert_written(&scene, message, notice, TEXT_11, ACCENT_RECORD);
        let samples = device.render(1_024);
        assert_eq!(silent(&samples), muted || lines == 100.0);
        assert_eq!(
            window
                .wb()
                .studio()
                .preview_progress()
                .unwrap()
                .played_frames,
            1_024
        );
        window.click(button);
        assert!(window.wb().studio().preview().is_none());
        let scene = draw_scene(&mut window, &[]);
        assert!(glyphs(&scene, message, ACCENT_RECORD).is_empty());
        device.render(1_024);
    }
}

#[test]
fn changing_the_volume_reaches_the_next_callback_and_survives_an_output_reopen() {
    let mut window = volume_project("volume-row-output");
    let device = window.devices.last().unwrap();
    start_tone(&mut window);
    assert_eq!(device.render(1_024)[2 * 1_023], AMPLITUDE);

    let slider = slider_point(volume_area(&mut window));
    window.wheel_at(slider, 24.75);
    let db = volume_db(&mut window);
    assert!((db + 12.0).abs() < 0.001, "{db}");
    assert_readout(&mut window, "-12.0 dB");
    let level = AMPLITUDE * 10.0_f32.powf(db / 20.0);
    let samples = device.render(512);
    assert!(samples[2] < AMPLITUDE && samples[2] > level);
    assert_eq!(samples[2 * 511], level);

    device.sim.emit(BackendEvent::Rebuild);
    until(&mut window, "the old preview ends", |window| {
        window.wb().studio().preview().is_none()
    });
    device.advance(1_000_000_000);
    until(&mut window, "the output reopens", |_| {
        device.sim.opens().len() == 2
    });
    window.audio_ready();
    assert!(silent(&device.render(512)));
    assert_eq!(volume_db(&mut window), db);
    assert_readout(&mut window, "-12.0 dB");
    start_tone(&mut window);
    assert_eq!(device.render(512)[2 * 511], level);
}

fn save_project(window: &mut Window) {
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
}

fn begin_volume_drag(window: &mut Window) -> (Point, f32) {
    let slider = slider_point(volume_area(window));
    assert_eq!(volume_db(window), 0.0);
    window.press_at(slider);
    let at = Point::new(slider.x - 20.0, slider.y);
    window.move_to(at);
    let applied = volume_db(window);
    assert!(applied < 0.0 && applied.is_finite());
    assert!(window.ui.is_dragging());
    (at, applied)
}

fn assert_old_drag_cancelled(window: &mut Window, at: Point, retained: f32) {
    assert_eq!(volume_db(window), retained);
    let late = Point::new(at.x - 30.0, at.y);
    window.move_to(late);
    assert!(!window.ui.is_dragging());
    assert_eq!(volume_db(window), retained);
    window.release_at(late);
    assert_eq!(volume_db(window), retained);
    assert_eq!(window.wb().history().undo_len(), 0);
    assert!(!window.wb().studio().is_dirty());
}

#[test]
fn new_cancels_the_drag_and_hides_the_volume_row_in_the_empty_project() {
    let mut window = volume_project("volume-new-source");
    save_project(&mut window);
    let (at, retained) = begin_volume_drag(&mut window);
    let generation = window.wb().studio().generation();
    let folder = window.temp.join("New");
    window.wb().request(Request::New {
        folder: folder.clone(),
    });
    assert_eq!(window.wb().folder(), folder.as_path());
    assert_ne!(window.wb().studio().generation(), generation);
    assert_old_drag_cancelled(&mut window, at, retained);
    assert!(window.wb().project().assets().is_empty());
    assert!(!volume_row_drawn(&mut window));
}

#[test]
fn open_and_drop_cancel_the_drag_when_the_replacement_still_has_a_volume_row() {
    let mut target = volume_project("volume-switch-target");
    save_project(&mut target);
    let folder = target.wb().folder().to_path_buf();
    for (tag, drop) in [("volume-open-source", false), ("volume-drop-source", true)] {
        let mut window = volume_project(tag);
        save_project(&mut window);
        let (at, retained) = begin_volume_drag(&mut window);
        let generation = window.wb().studio().generation();
        if drop {
            window.frame(&[Event::FilesDropped(vec![folder.clone()])]);
        } else {
            window.wb().open_in_background(folder.clone());
        }
        assert!(window.wb().studio().jobs().opening, "{tag}");
        let deadline = Instant::now() + WATCHDOG;
        while window.wb().studio().jobs().opening {
            window.poll();
            assert!(Instant::now() < deadline, "the project never opened: {tag}");
            thread::yield_now();
        }
        assert_ne!(window.wb().studio().generation(), generation, "{tag}");
        assert_eq!(window.wb().folder(), folder.as_path(), "{tag}");
        assert_old_drag_cancelled(&mut window, at, retained);
        assert_eq!(window.wb().project().assets().len(), 1);
        assert_readout(&mut window, &format!("{retained:+.1} dB"));

        let slider = slider_point(volume_area(&mut window));
        window.drag(slider, Point::new(slider.x - 20.0, slider.y));
        assert!(volume_db(&mut window) < retained, "{tag}");
    }
}

#[test]
fn a_folder_drop_that_opens_the_save_question_keeps_the_rest_of_its_batch_from_importing() {
    let mut target = volume_project("volume-ask-target");
    save_project(&mut target);
    let folder = target.wb().folder().to_path_buf();

    let mut window = volume_project("volume-ask-source");
    let late = window.temp.join("late-drop.wav");
    let samples = vec![AMPLITUDE; 4_800];
    let bytes = encode_wav(&samples, 1, RATE, OutputFormat::Pcm16, Dither::None).unwrap();
    fs::write(&late, bytes).unwrap();
    assert!(window.wb().studio().is_dirty());
    let unsaved = Quiet::of(&mut window);
    let assets = window.wb().project().assets().len();

    window.frame(&[
        Event::FilesDropped(vec![folder]),
        Event::FilesHovered(vec![late.clone()]),
        Event::FilesDropped(vec![late.clone()]),
    ]);
    assert_eq!(window.wb().dialog(), Dialog::Question);
    assert_eq!(window.wb().studio().jobs().importing, 0);
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::Question);
    assert_eq!(window.wb().studio().jobs().importing, 0);
    unsaved.assert_unchanged(&mut window);
    assert_eq!(window.wb().project().assets().len(), assets);

    window.wb().answer(Choice::Cancel);
    assert_eq!(window.wb().dialog(), Dialog::None);
    window.frame(&[Event::FilesDropped(vec![late])]);
    window.settle();
    assert_eq!(window.wb().project().assets().len(), assets + 1);
    assert!(window.wb().studio().is_dirty());
}

fn message_area(area: Rect) -> Rect {
    Rect::new(
        area.x,
        area.bottom() + SPACE_2,
        area.width,
        TEXT_11.line_height,
    )
}

fn finish_unseen(window: &mut Window, asset: AssetId) {
    let device = window.devices.last().unwrap();
    let deadline = Instant::now() + WATCHDOG;
    while !previewing(window, asset, PreviewState::Playing) {
        assert!(Instant::now() < deadline, "the tone never started");
        window.poll();
        thread::yield_now();
    }
    device.render(100_000);
    while window.wb().studio().preview().is_some() {
        assert!(Instant::now() < deadline, "the tone never ended");
        window.poll();
        thread::yield_now();
    }
    assert_eq!(
        window.wb().shown_preview(),
        Some((asset, PreviewState::Loading))
    );
}

#[test]
fn a_preview_that_ends_before_the_next_frame_still_shows_its_start_notice_once() {
    let mut window = volume_project("volume-notice-unseen");
    let area = volume_area(&mut window);
    let slider = slider_point(area);
    let speaker = speaker_point(area);
    let message = message_area(area);
    for (lines, muted, notice) in [
        (0.0, false, None),
        (100.0, false, Some("Preview volume is off.")),
        (85.0, false, Some("Preview volume is low.")),
        (0.0, true, Some("Preview is muted.")),
    ] {
        window.move_to(slider);
        window.wait(0.5);
        window.double_click(slider);
        window.wheel_at(slider, lines);
        if muted {
            window.click(speaker);
        }
        let asset = asset_named(&mut window, TONE);
        let button = preview_button(&mut window, TONE);
        window.click(button);
        finish_unseen(&mut window, asset);
        assert!(window.wb().animating());

        let scene = draw_scene(&mut window, &[]);
        match notice {
            Some(text) => assert_written(&scene, message, text, TEXT_11, ACCENT_RECORD),
            None => assert!(glyphs(&scene, message, ACCENT_RECORD).is_empty()),
        }
        let scene = draw_scene(&mut window, &[]);
        assert!(glyphs(&scene, message, ACCENT_RECORD).is_empty());
    }
}

#[test]
fn the_start_notice_stays_through_the_repaint_that_settles_the_frame_showing_it() {
    let mut window = volume_project("volume-notice-settle");
    let area = volume_area(&mut window);
    window.click(speaker_point(area));
    assert!(window.wb().studio().preview_volume().muted());
    let asset = asset_named(&mut window, TONE);
    let button = preview_button(&mut window, TONE);
    let row = row_center(&mut window, TONE);
    window.click(button);
    window.move_to(row);
    finish_unseen(&mut window, asset);

    let modifiers = Modifiers::default();
    let scene = draw_scene(
        &mut window,
        &[
            Event::PointerPressed { at: row, modifiers },
            Event::PointerReleased { at: row },
        ],
    );
    let message = message_area(area);
    assert_written(&scene, message, "Preview is muted.", TEXT_11, ACCENT_RECORD);
    let scene = draw_scene(&mut window, &[]);
    assert!(glyphs(&scene, message, ACCENT_RECORD).is_empty());
}

#[test]
fn an_unseen_start_notice_does_not_follow_a_project_replacement() {
    let mut target = volume_project("volume-notice-target");
    save_project(&mut target);
    let folder = target.wb().folder().to_path_buf();

    let mut window = volume_project("volume-notice-source");
    save_project(&mut window);
    let area = volume_area(&mut window);
    window.click(speaker_point(area));
    let asset = asset_named(&mut window, TONE);
    let button = preview_button(&mut window, TONE);
    window.click(button);
    finish_unseen(&mut window, asset);

    window.wb().open_in_background(folder.clone());
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().jobs().opening {
        assert!(Instant::now() < deadline, "the project never opened");
        window.poll();
        thread::yield_now();
    }
    assert_eq!(window.wb().folder(), folder.as_path());
    assert!(window.wb().studio().preview_volume().muted());
    let scene = draw_scene(&mut window, &[]);
    assert!(glyphs(&scene, message_area(area), ACCENT_RECORD).is_empty());
}

fn end_first_unseen_holding_second(window: &mut Window) -> (AssetId, Point) {
    let area = volume_area(window);
    window.click(speaker_point(area));
    assert!(window.wb().studio().preview_volume().muted());
    let first = asset_named(window, "tone-48000.wav");
    let second = asset_named(window, "tone-44100.wav");
    let first_button = preview_button(window, "tone-48000.wav");
    let second_button = preview_button(window, "tone-44100.wav");
    window.click(first_button);
    press(window, second_button);
    finish_unseen(window, first);
    (second, second_button)
}

#[test]
fn a_start_notice_taken_for_one_preview_does_not_label_the_preview_that_starts_in_the_same_frame() {
    let mut window = ready("preview-notice-next-loading");
    let (second, button) = end_first_unseen_holding_second(&mut window);
    let message = message_area(volume_area(&mut window));

    let scene = draw_scene(&mut window, &[Event::PointerReleased { at: button }]);
    assert!(previewing(&mut window, second, PreviewState::Loading));
    assert_eq!(
        window.wb().shown_preview(),
        Some((second, PreviewState::Loading))
    );
    assert!(glyphs(&scene, message, ACCENT_RECORD).is_empty());

    until(&mut window, "the second preview plays", |window| {
        previewing(window, second, PreviewState::Playing)
    });
    let scene = draw_scene(&mut window, &[]);
    assert_written(&scene, message, "Preview is muted.", TEXT_11, ACCENT_RECORD);
}

#[test]
fn a_start_notice_taken_for_one_preview_does_not_outlive_the_stop_of_the_preview_after_it() {
    let mut window = ready("preview-notice-next-stop");
    let (second, button) = end_first_unseen_holding_second(&mut window);
    let message = message_area(volume_area(&mut window));
    let modifiers = Modifiers::default();

    let scene = draw_scene(
        &mut window,
        &[
            Event::PointerReleased { at: button },
            Event::Key {
                key: Key::Other(0),
                pressed: true,
                repeat: false,
                modifiers,
            },
            Event::PointerPressed {
                at: button,
                modifiers,
            },
            Event::PointerReleased { at: button },
        ],
    );
    assert!(!previewing(&mut window, second, PreviewState::Loading));
    assert_eq!(window.wb().studio().preview(), None);
    assert_eq!(window.wb().shown_preview(), None);
    assert!(glyphs(&scene, message, ACCENT_RECORD).is_empty());
}

#[test]
fn a_project_saved_while_muted_opens_in_a_new_window_at_the_default_preview_volume() {
    let mut window = volume_project("volume-reopen-source");
    let area = volume_area(&mut window);
    window.wheel_at(slider_point(area), 10.0);
    window.click(speaker_point(area));
    assert!(volume_db(&mut window) < 0.0);
    assert!(window.wb().studio().preview_volume().muted());
    save_project(&mut window);
    let folder = window.wb().folder().to_path_buf();

    let mut reopened = Window::new("volume-reopen-target");
    reopened.frame(&[Event::FilesDropped(vec![folder.clone()])]);
    reopened.settle();
    assert_eq!(reopened.wb().folder(), folder.as_path());
    assert_eq!(reopened.wb().project().assets().len(), 1);
    assert_eq!(volume_db(&mut reopened), 0.0);
    assert!(!reopened.wb().studio().preview_volume().muted());
    assert!(window.wb().studio().preview_volume().muted());
}
