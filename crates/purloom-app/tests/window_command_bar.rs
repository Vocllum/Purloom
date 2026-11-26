#[path = "../../purloom-ui/tests/ask_rig/mod.rs"]
mod ask_rig;
mod lifecycle_support;
mod playback_sim;
mod record_rig;
mod studio_e2e_support;
mod window_rig;

use std::fs;

use ask_rig::{solid, tap, text_at};
use playback_sim::sim::lock;
use purloom_app::{AppAction, Dialog, Keymap};
use purloom_gfx::{Color, Point, Scene};
use purloom_ui::theme::{
    MODAL_SCRIM, SPACE_3, TEXT_11, TEXT_12, TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use purloom_ui::{Event, ImeEvent, Key, Modifiers, TextStyle, TextSystem, WidgetId};
use record_rig::{three_devices, Rig};
use window_rig::{note, path_in, primary, Window, SIZE};

const QUERY: WidgetId = WidgetId::new("shell.command_bar").child(3);
const DEVICE_MENU: WidgetId = WidgetId::new("shell.inspector").child(2).child(0);
const CHANNELS_MENU: WidgetId = WidgetId::new("shell.inspector").child(3).child(0);
const TEMPO: WidgetId = WidgetId::new("shell.transport").child(6);
const NO_SCOPE: &str = "Select a track, clip, range or device to ask about.";
const NO_SERVICE: &str = "No assistant is set up yet.";

fn draw(window: &mut Window, events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, events)
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn label(scene: &Scene, text: &str, style: TextStyle, color: Color) -> Point {
    text_at(scene, &mut TextSystem::bundled(), text, style, color, None)
        .unwrap_or_else(|| panic!("missing {text:?}"))
}

fn open(window: &mut Window) {
    window.key(Key::K, primary());
    assert_eq!(window.ui.focused(), Some(QUERY));
}

fn search(window: &mut Window, query: &str) {
    open(window);
    window.text(query);
}

fn browser(window: &mut Window) -> (Point, Point) {
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
    let panel = window.layout().browser;
    assert!(panel.width > 0.0);
    let y = panel.y + 8.0 + 18.0 + 8.0 + 14.0;
    (
        Point::new(panel.x + 60.0, y),
        Point::new(panel.right() - SPACE_3 - 20.0, y),
    )
}

fn assert_ask(scene: &Scene, reason: &str) -> Point {
    assert_eq!(solid(scene, MODAL_SCRIM).len(), 1);
    for name in ["Scope", "Sends", "Never sends", "Service"] {
        label(scene, name, TEXT_12.medium(), TEXT_SECONDARY);
    }
    let never = "Audio · other tracks · project name · collaborator · file paths and file names · audio and MIDI hardware names";
    assert!(text_at(
        scene,
        &mut TextSystem::bundled(),
        never,
        TEXT_12,
        TEXT_PRIMARY,
        Some(588.0)
    )
    .is_some());
    label(scene, "Not configured", TEXT_12, TEXT_PRIMARY);
    label(scene, reason, TEXT_12, TEXT_MUTED);
    label(scene, "Choose service…", TEXT_12.medium(), TEXT_DISABLED);
    label(
        scene,
        "Nothing leaves this device until you press Send.",
        TEXT_12,
        TEXT_SECONDARY,
    );
    let send = label(scene, "Send", TEXT_12.medium(), TEXT_DISABLED);
    Point::new(send.x + 8.0, send.y + 8.0)
}

fn refuse_send(window: &mut Window, scene: &Scene, reason: &str) {
    let send = assert_ask(scene, reason);
    let before = window.wb().project().snapshot();
    let history = window.wb().history().undo_len();
    let scene = draw(window, &tap(send));
    assert_ask(&scene, reason);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(*window.wb().project() == before);
    assert_eq!(window.wb().history().undo_len(), history);
}

#[test]
fn the_start_page_view_menu_and_system_dialog_share_the_open_command() {
    let mut window = Window::new("command-bar-start");
    open(&mut window);
    let scene = draw(&mut window, &[]);
    label(&scene, "Search, or ask Assistant…", TEXT_13, TEXT_MUTED);
    label(
        &scene,
        "Open a project to use this command.",
        TEXT_11,
        TEXT_MUTED,
    );
    window.text("undo");
    window.plain(Key::Enter);
    assert_eq!(window.ui.focused(), Some(QUERY));
    window.plain(Key::Escape);
    assert_eq!(window.ui.focused(), None);

    let strip = window.layout().strip;
    let mut x = strip.x;
    for title in ["File", "Edit", "Add"] {
        x += window.ui.text().layout(title, TEXT_13, None).width() + 2.0 * SPACE_3;
    }
    x += window.ui.text().layout("View", TEXT_13, None).width() / 2.0 + SPACE_3;
    let view = Point::new(x, strip.center().y);
    window.click(view);
    let scene = draw(&mut window, &[]);
    let row = label(&scene, "Command Bar…", TEXT_13, TEXT_PRIMARY);
    let chord = if cfg!(target_os = "macos") {
        "Cmd+K"
    } else {
        "Ctrl+K"
    };
    let cap = label(&scene, chord, TEXT_13, TEXT_MUTED);
    assert_eq!(cap.y, row.y);
    let source = include_str!("../src/workbench/menus.rs");
    let view_rows = source
        .split_once("const VIEW:")
        .unwrap()
        .1
        .split_once("];")
        .unwrap()
        .0;
    assert_eq!(view_rows.matches("row(").count(), 13);
    open(&mut window);
    let scene = draw(&mut window, &[]);
    assert!(text_at(
        &scene,
        &mut TextSystem::bundled(),
        "Command Bar…",
        TEXT_13,
        TEXT_PRIMARY,
        None
    )
    .is_none());
    window.plain(Key::Escape);
    window.click(view);
    window.click(Point::new(row.x + 10.0, row.y + 8.0));
    assert_eq!(window.ui.focused(), Some(QUERY));
    window.plain(Key::Escape);

    window.key(Key::N, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    let focus = window.ui.focused();
    window.key(Key::K, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    assert_eq!(window.ui.focused(), focus);
    assert_ne!(focus, Some(QUERY));
}

#[test]
fn suggestions_filter_and_run_the_existing_menu_actions() {
    let mut window = Window::new("command-bar-actions");
    window.create_project("Commands");
    window.add_track("Before");
    search(&mut window, "add_audio_track");
    let scene = draw(&mut window, &[]);
    label(&scene, "Audio track", TEXT_12, TEXT_PRIMARY);
    window.plain(Key::Enter);
    assert_eq!(window.wb().project().tracks().len(), 2);
    let from_bar = window.wb().project().snapshot();
    search(&mut window, "undo");
    window.plain(Key::Enter);
    assert_eq!(window.wb().project().tracks().len(), 1);
    search(&mut window, "redo");
    window.plain(Key::Enter);
    assert!(*window.wb().project() == from_bar);

    search(&mut window, "preview volume");
    let scene = draw(&mut window, &[]);
    for name in [
        "Preview Volume Up",
        "Preview Volume Down",
        "Reset Preview Volume",
    ] {
        label(&scene, name, TEXT_12, TEXT_PRIMARY);
    }
    window.plain(Key::Down);
    window.plain(Key::Up);
    window.plain(Key::Down);
    window.plain(Key::Enter);
    assert!(window.wb().studio().preview_volume().db() < 0.0_f32);
    search(&mut window, "mute preview");
    label(
        &draw(&mut window, &[]),
        "Mute Preview",
        TEXT_12,
        TEXT_PRIMARY,
    );
    window.plain(Key::Enter);
    assert!(window.wb().studio().preview_volume().muted());
    search(&mut window, "Keyboard Shortcuts");
    window.plain(Key::Enter);
    assert!(window
        .wb()
        .status_message()
        .unwrap()
        .contains("shortcuts.json"));
}

#[test]
fn tempo_is_found_through_its_aliases_and_runs_by_focusing_the_bpm_field() {
    let mut window = Window::new("command-bar-tempo");
    search(&mut window, "bpm");
    let scene = draw(&mut window, &[]);
    label(
        &scene,
        "Open a project to use this command.",
        TEXT_11,
        TEXT_MUTED,
    );
    window.plain(Key::Enter);
    assert_eq!(window.ui.focused(), Some(QUERY));
    window.plain(Key::Escape);

    window.create_project("Tempo");
    for query in ["bpm", "tempo", "speed"] {
        search(&mut window, query);
        window.plain(Key::Enter);
        assert_eq!(window.ui.focused(), Some(TEMPO), "{query}");
        window.plain(Key::Escape);
        assert_eq!(window.ui.focused(), None, "{query}");
    }
}

#[test]
fn the_opening_batch_keeps_old_ime_and_pointer_events_out_of_both_layers() {
    let mut window = Window::new("command-bar-batch");
    window.create_project("Focus");
    let (search, ask) = browser(&mut window);
    window.click(search);
    let field = window.ui.ime_request().unwrap().field;
    window.press_at(search);
    assert!(window.ui.is_dragging());
    let click_ask = tap(ask);
    let scene = draw(
        &mut window,
        &[
            Event::Ime(ImeEvent::Commit("Basic".to_owned())),
            key(Key::K, primary()),
            Event::Ime(ImeEvent::Commit("stale".to_owned())),
            Event::PointerReleased { at: search },
            click_ask[0].clone(),
            click_ask[1].clone(),
            Event::Ime(ImeEvent::Commit("older".to_owned())),
            key(Key::Delete, Modifiers::default()),
        ],
    );
    label(&scene, "Search, or ask Assistant…", TEXT_13, TEXT_MUTED);
    assert_eq!(window.ui.focused(), Some(QUERY));
    assert!(!window.ui.is_dragging());
    window.plain(Key::Escape);
    assert_eq!(window.ui.ime_request().unwrap().field, field);
    assert_eq!(window.wb().browser_entries()[0].name, "Basic Synth");

    window.wb().set_keymap(
        Keymap::new(vec![(
            AppAction::OpenCommandBar,
            vec!["K".parse().unwrap()],
        )])
        .unwrap(),
    );
    let scene = draw(
        &mut window,
        &[
            key(Key::K, Modifiers::default()),
            Event::Text("k".to_owned()),
            Event::Text("undo".to_owned()),
        ],
    );
    label(&scene, "Ask Assistant: \"undo\"", TEXT_12, TEXT_DISABLED);
    window.plain(Key::Escape);
    assert_eq!(window.ui.focused(), Some(field));
}

fn boundary_keys(count: usize) -> Vec<Event> {
    vec![key(Key::Other(0), Modifiers::default()); count]
}

#[test]
fn a_dialog_closed_by_the_batch_that_opens_the_bar_leaves_the_query_empty() {
    let mut window = Window::new("command-bar-dialog-text");
    window.wb().set_keymap(
        Keymap::new(vec![(
            AppAction::OpenCommandBar,
            vec!["K".parse().unwrap()],
        )])
        .unwrap(),
    );
    let outside = Point::new(20.0, SIZE.1 as f32 - 20.0);
    for before in [0, 15] {
        window.key(Key::N, primary());
        assert_eq!(window.wb().dialog(), Dialog::Chooser);
        let mut events = boundary_keys(before);
        events.extend([
            Event::PointerPressed {
                at: outside,
                modifiers: Modifiers::default(),
            },
            key(Key::K, Modifiers::default()),
            Event::Text("k".to_owned()),
        ]);
        let _ = draw(&mut window, &events);
        let scene = draw(&mut window, &[]);
        assert_eq!(window.wb().dialog(), Dialog::None);
        assert_eq!(window.ui.focused(), Some(QUERY));
        label(&scene, "Search, or ask Assistant…", TEXT_13, TEXT_MUTED);
        window.plain(Key::Escape);
    }
}

#[test]
fn a_conflicting_shortcuts_file_keeps_the_users_chord_and_shows_one_notice() {
    let mut window = Window::new("command-bar-conflict");
    let path = path_in(&window, "shortcuts.json");
    fs::write(
        &path,
        r#"{"version":1,"bindings":[{"command":"new_project","keys":["Primary+K"]}]}"#,
    )
    .unwrap();
    let keymap = Keymap::load(path).unwrap();
    assert!(keymap
        .bindings(AppAction::OpenCommandBar, false)
        .next()
        .is_none());
    window.wb().set_keymap(keymap);
    window.frame(&[]);
    let keys = if cfg!(target_os = "macos") {
        "Cmd+K"
    } else {
        "Ctrl+K"
    };
    assert_eq!(window.wb().status_message().as_deref(), Some(format!("\"{keys}\" is used by your shortcuts file, so \"Command Bar…\" has no default key.").as_str()));
    window.frame(&[]);
    assert_eq!(window.wb().toast_count(), 1);
    window.wait(20.0);
    assert_eq!(window.wb().toast_count(), 0);
    assert!(window.wb().status_message().is_none());
    window.key(Key::K, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
}

#[test]
fn opening_the_bar_closes_the_inspector_menus_and_escape_does_not_bring_them_back() {
    let mut rig = Rig::new();
    lock(&rig.input).listing = Some(three_devices());
    rig.select(1);
    let device = rig.inspector_device_field();
    let channels = rig.inspector_channels_field();
    for (field, menu) in [(device, DEVICE_MENU), (channels, CHANNELS_MENU)] {
        rig.window.click(field);
        assert_eq!(rig.window.ui.focused(), Some(menu));
        rig.window.key(Key::K, primary());
        assert_eq!(rig.window.ui.focused(), Some(QUERY));
        rig.window.plain(Key::Escape);
        assert_eq!(rig.window.ui.focused(), None);
        rig.window.frame(&[]);
        assert_eq!(rig.window.ui.focused(), None);
    }
}

#[test]
fn closing_the_bar_does_not_restore_a_rename_that_committed_on_focus_loss() {
    let mut window = Window::new("command-bar-rename");
    window.create_project("Renaming");
    window.add_track("Before");
    let header = window.track_header_point(0);
    window.right_click(header);
    let scene = draw(&mut window, &[]);
    let row = label(&scene, "Rename", TEXT_13, TEXT_PRIMARY);
    window.click(Point::new(row.x + 10.0, row.y + 8.0));
    assert!(window.wb().editor().renaming().is_some());
    window.text("After");
    open(&mut window);
    assert_eq!(window.wb().project().tracks()[0].name, "After");
    assert!(window.wb().editor().renaming().is_none());
    window.plain(Key::Escape);
    assert_eq!(window.ui.focused(), None);
    window.key(Key::Z, primary());
    assert_eq!(window.wb().project().tracks()[0].name, "Before");
}

#[test]
fn the_ask_entries_show_the_same_privacy_panel_and_refuse_every_send_click() {
    let mut window = Window::new("command-bar-ask");
    window.create_project("Private project");
    window.import_three();
    let track = window.add_track("Keys");
    let clip = window.add_phrase(track, 0, 3_840, vec![note(0, 240, 60)]);
    window.plain(Key::Escape);
    window.plain(Key::Escape);
    search(&mut window, "undo");
    window.plain(Key::Tab);
    let scene = draw(&mut window, &[]);
    refuse_send(&mut window, &scene, NO_SCOPE);
    window.plain(Key::Escape);
    assert_eq!(window.ui.focused(), Some(QUERY));
    window.plain(Key::Enter);
    assert_eq!(
        window.wb().project().note_clip(clip).unwrap().notes().len(),
        0
    );
    assert!(window.wb().redo().changed);

    let row = window.wb().project().tracks().len() - 1;
    let header = window.track_header_point(row);
    let audio = window.clip_ids()[0];
    let audio_at = window.clip_center(audio);
    let note_at = window.clip_center(clip);
    for (at, scope) in [
        (header, "Track: Keys"),
        (audio_at, "Audio clip"),
        (note_at, "Note clip"),
    ] {
        window.right_click(at);
        let scene = draw(&mut window, &[]);
        let row = label(&scene, "Ask Assistant…", TEXT_13, TEXT_PRIMARY);
        window.click(Point::new(row.x + 10.0, row.y + 8.0));
        let scene = draw(&mut window, &[]);
        label(&scene, scope, TEXT_12, TEXT_PRIMARY);
        refuse_send(&mut window, &scene, NO_SERVICE);
        window.plain(Key::Escape);
        window.plain(Key::Escape);
    }

    let (search, ask) = browser(&mut window);
    window.plain(Key::Escape);
    window.plain(Key::Escape);
    let asset = window
        .wb()
        .project()
        .assets()
        .values()
        .find(|asset| asset.rel_path.contains("tone-44100.wav"))
        .unwrap()
        .rel_path
        .clone();
    window.click(search);
    window.text("find a drum sound");
    let field = window.ui.ime_request().unwrap().field;
    window.frame(&[Event::Ime(ImeEvent::Preedit {
        text: "compose".to_owned(),
        cursor: Some((0, 7)),
    })]);
    window.plain(Key::Tab);
    assert_eq!(window.ui.focused(), Some(field));
    window.frame(&[Event::Ime(ImeEvent::Preedit {
        text: String::new(),
        cursor: None,
    })]);
    for via_tab in [true, false] {
        if via_tab {
            window.plain(Key::Tab);
        } else {
            window.click(ask);
        }
        let scene = draw(&mut window, &[]);
        label(&scene, "Target: a new track", TEXT_12, TEXT_PRIMARY);
        label(
            &scene,
            "Your own samples are never sent.",
            TEXT_11,
            TEXT_MUTED,
        );
        for name in ["Basic Synth", "Gain", "Peak EQ", "Drum Kit", "Init"] {
            label(&scene, name, TEXT_12, TEXT_PRIMARY);
        }
        for private in ["tone-44100.wav", asset.as_str(), "Private project"] {
            assert!(text_at(
                &scene,
                &mut TextSystem::bundled(),
                private,
                TEXT_12,
                TEXT_PRIMARY,
                None
            )
            .is_none());
        }
        refuse_send(&mut window, &scene, NO_SERVICE);
        window.plain(Key::Escape);
        assert_eq!(window.ui.ime_request().unwrap().field, field);
        assert!(window.wb().browser_entries().is_empty());
    }
    window.select_track_row(row);
    window.click(search);
    window.plain(Key::Tab);
    label(
        &draw(&mut window, &[]),
        "Target: Keys",
        TEXT_12,
        TEXT_PRIMARY,
    );
    window.plain(Key::Escape);
    let first = window.track_header_point(0);
    window.click_with(
        first,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert!(window.wb().editor().selection().tracks.len() > 1);
    window.click(search);
    window.plain(Key::Tab);
    label(
        &draw(&mut window, &[]),
        "Target: a new track",
        TEXT_12,
        TEXT_PRIMARY,
    );
    window.plain(Key::Escape);
    let note_at = window.clip_center(clip);
    window.click(note_at);
    window.click(search);
    window.plain(Key::Tab);
    label(
        &draw(&mut window, &[]),
        "Target: a new track",
        TEXT_12,
        TEXT_PRIMARY,
    );
}

fn shows(scene: &Scene, text: &str) -> bool {
    text_at(
        scene,
        &mut TextSystem::bundled(),
        text,
        TEXT_12,
        TEXT_PRIMARY,
        None,
    )
    .is_some()
}

fn browser_ask(window: &mut Window, search: Point) -> Scene {
    window.click(search);
    window.plain(Key::Tab);
    let scene = draw(window, &[]);
    window.plain(Key::Escape);
    scene
}

#[test]
fn the_browser_ask_target_tells_an_explicit_track_from_one_a_clip_implies() {
    let mut window = Window::new("command-bar-ask-target");
    window.create_project("Targets");
    window.add_track("Plain");
    let keys = window.add_track("Keys");
    window.add_synth(keys);
    let clip = window.add_phrase(keys, 0, 3_840, vec![note(0, 240, 60)]);
    let (search, _) = browser(&mut window);
    window.click(search);
    window.text("kick");

    window.select_track_row(0);
    let scene = browser_ask(&mut window, search);
    assert!(shows(&scene, "Target: Plain") && shows(&scene, "audio track"));

    window.select_track_row(1);
    let scene = browser_ask(&mut window, search);
    assert!(shows(&scene, "Target: Keys") && shows(&scene, "instrument track"));

    let at = window.clip_center(clip);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    window.click_with(at, shift);
    assert_eq!(window.wb().selected_note_clips(), [clip]);
    assert_eq!(window.wb().editor().selection().tracks.len(), 1);
    let scene = browser_ask(&mut window, search);
    assert!(shows(&scene, "Target: Keys") && shows(&scene, "instrument track"));

    window.click(at);
    assert_eq!(window.wb().selected_note_clips(), [clip]);
    let scene = browser_ask(&mut window, search);
    assert!(shows(&scene, "Target: a new track"));
    assert!(!shows(&scene, "instrument track"));
}

const NETWORK: &[&str] = &[
    "std::net",
    "TcpStream",
    "UdpSocket",
    "ToSocketAddrs",
    "reqwest",
    "ureq",
    "hyper",
    "http://",
    "https://",
    "std::process",
];
const NETWORK_CRATES: &[&str] = &[
    "reqwest",
    "ureq",
    "hyper",
    "curl",
    "isahc",
    "surf",
    "attohttpc",
    "tokio",
    "async-std",
    "socket2",
    "tungstenite",
    "rustls",
    "native-tls",
    "openssl",
    "h2",
    "mio",
];
const PRIVATE: &[&str] = &[".assets()", "rel_path", "BrowserId::Asset"];
const SOURCES: &[(&str, &str, &str)] = &[
    (
        "content.rs",
        include_str!("../src/content.rs"),
        "frame_chunks",
    ),
    (
        "editor/actions.rs",
        include_str!("../src/editor/actions.rs"),
        "pub enum AppAction",
    ),
    (
        "editor/keymap.rs",
        include_str!("../src/editor/keymap.rs"),
        "SHORTCUT_COMMANDS",
    ),
    (
        "studio/catalog.rs",
        include_str!("../src/studio/catalog.rs"),
        "ask_factory_catalogue",
    ),
    (
        "workbench/ask.rs",
        include_str!("../src/workbench/ask.rs"),
        "Studio::ask_factory_catalogue()",
    ),
    (
        "workbench/command_bar.rs",
        include_str!("../src/workbench/command_bar.rs"),
        "prepare_input_frame",
    ),
    (
        "workbench/menus.rs",
        include_str!("../src/workbench/menus.rs"),
        "const VIEW",
    ),
    (
        "workbench/mod.rs",
        include_str!("../src/workbench/mod.rs"),
        "pub struct Workbench",
    ),
    (
        "workbench/note_clips.rs",
        include_str!("../src/workbench/note_clips.rs"),
        "pub(super) struct NoteClips",
    ),
];

fn forbidden<'a>(code: &str, words: &[&'a str]) -> Vec<&'a str> {
    words
        .iter()
        .copied()
        .filter(|word| code.contains(*word))
        .collect()
}

fn dependency_crates(manifest: &str) -> Vec<String> {
    let mut listed = false;
    let mut names = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            listed = section.ends_with("dependencies");
            if let Some((_, name)) = section.rsplit_once("dependencies.") {
                names.push(name.to_owned());
            }
        } else if let Some((name, _)) = line.split_once('=').filter(|_| listed) {
            names.push(name.trim().to_owned());
        }
    }
    names
}

#[test]
fn ask_preview_uses_local_dependencies_only() {
    let ask = include_str!("../src/workbench/ask.rs");
    let catalogue = include_str!("../src/studio/catalog.rs")
        .split_once("fn ask_factory_catalogue")
        .unwrap()
        .1
        .split_once("pub fn browser_entries")
        .unwrap()
        .0;
    assert!(ask.contains("Studio::ask_factory_catalogue()"));
    assert!(catalogue.contains("suites()") && catalogue.contains(".presets"));
    for code in [ask, catalogue] {
        let found = forbidden(code, NETWORK);
        assert!(found.is_empty(), "unexpected dependency {found:?}");
        let found = forbidden(code, PRIVATE);
        assert!(found.is_empty(), "unexpected user data {found:?}");
    }
}

#[test]
fn application_sources_and_manifest_have_no_network_or_process_dependencies() {
    for &(name, code, marker) in SOURCES {
        assert!(code.contains(marker), "{name} is not the scanned file");
        let found = forbidden(code, NETWORK);
        assert!(found.is_empty(), "{name} uses {found:?}");
    }
    let crates = dependency_crates(include_str!("../Cargo.toml"));
    assert!(crates.iter().any(|name| name == "purloom-ui"));
    for name in &crates {
        assert!(
            !NETWORK_CRATES.contains(&name.as_str()),
            "network crate {name}"
        );
    }
}

#[test]
fn the_static_scan_flags_what_it_forbids() {
    for &word in NETWORK {
        let sample = format!("fn leak() {{ connect(\"{word}\"); }}");
        assert_eq!(forbidden(&sample, NETWORK), [word]);
    }
    assert!(forbidden("fn local() { undo(); }", NETWORK).is_empty());
    let manifest = "[dependencies]\nserde = \"1\"\nreqwest = { version = \"0.12\" }\n\n[target.'cfg(unix)'.dev-dependencies]\nureq = \"2\"\n\n[dependencies.hyper]\nversion = \"1\"\n\n[features]\nlocal = []\n";
    assert_eq!(
        dependency_crates(manifest),
        ["serde", "reqwest", "ureq", "hyper"]
    );
}
