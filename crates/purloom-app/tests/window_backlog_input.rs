#[allow(dead_code)]
#[path = "../../purloom-ui/tests/ask_rig/mod.rs"]
mod ask_rig;
mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Instant;

use ask_rig::text_at;
use lifecycle_support::pcm16;
use playback_sim::sim::{Log, Sim, SimMidi};
use purloom_app::lifecycle::{project_file, Choice, Generation, MEDIA_DIR};
use purloom_app::studio::{NoticeKind, PlaybackFactory, Services, StudioEvent};
use purloom_app::{
    live_compile, ActionId, Content, Dialog, KeyInput, LiveConfig, LivePlayback, PlaybackPort,
    Translator, Workbench,
};
use purloom_core::{open_project, Addr, AssetStatus, ParamKey, Project};
use purloom_engine::ManualClock;
use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_SELECTION, CONTROL_STANDARD, SPACE_2, SPACE_3, TEXT_13, TEXT_MUTED, TEXT_PRIMARY,
};
use purloom_ui::timeline::GridMode;
use purloom_ui::{Button, Event, ImeEvent, Key, Modifiers, TextSystem, WidgetId};
use studio_e2e_support::device::Devices;
use window_rig::{primary, Window, SIZE, WATCHDOG};
use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, ElementState, Ime, MouseButton, WindowEvent};
use winit::keyboard::{Key as WinitKey, KeyCode, NamedKey, PhysicalKey, SmolStr};

const QUERY: WidgetId = WidgetId::new("shell.command_bar").child(3);

fn open_replacement(window: &mut Window, folder: &Path) {
    let old = window.wb().studio().generation();
    window.wb().open_in_background(folder.to_path_buf());
    assert!(window.wb().studio().jobs().opening);
    finish_replacement(window, folder, old);
}

fn discard_into_replacement(window: &mut Window, folder: &Path) {
    let old = window.wb().studio().generation();
    assert!(window.wb().studio().is_dirty());
    window.wb().open_in_background(folder.to_path_buf());
    assert_eq!(window.wb().dialog(), Dialog::Question);
    assert!(!window.wb().studio().jobs().opening);
    assert_eq!(window.wb().studio().generation(), old);
    window.wb().answer(Choice::Discard);
    assert!(window.wb().studio().jobs().opening);
    finish_replacement(window, folder, old);
}

fn finish_replacement(window: &mut Window, folder: &Path, old: Generation) {
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().jobs().opening {
        assert!(!window.poll());
        assert!(Instant::now() < deadline, "the open never completed");
        thread::yield_now();
    }
    assert_ne!(window.wb().studio().generation(), old);
    assert_eq!(window.wb().folder(), folder);
}

fn boundary_keys(count: usize) -> Vec<Event> {
    let boundary = Event::Key {
        key: Key::Other(0),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    };
    vec![boundary; count]
}

fn after_chunk_budget(events: impl IntoIterator<Item = Event>) -> Vec<Event> {
    boundary_keys(16).into_iter().chain(events).collect()
}

fn browser_query(window: &mut Window) -> Rect {
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
    let browser = window.layout().browser;
    assert!(browser.width > 2.0 * SPACE_3);
    Rect::new(
        browser.x + SPACE_3,
        browser.y + 28.0 + 2.0 * SPACE_2 + TEXT_13.line_height,
        browser.width - 2.0 * SPACE_3,
        CONTROL_STANDARD,
    )
}

fn preedit(text: &str) -> Event {
    Event::Ime(ImeEvent::Preedit {
        text: text.to_owned(),
        cursor: None,
    })
}

fn draw(window: &mut Window, events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, events)
}

fn shows_preedit(scene: &Scene, query: Rect) -> bool {
    scene.commands().iter().any(|command| {
        matches!(command, Command::Rect { rect, color, .. }
            if *color == TEXT_PRIMARY && rect.height == 1.0 && rect.width > 2.0
                && query.contains(rect.center()))
    })
}

#[test]
fn an_empty_old_preedit_clears_a_field_that_keeps_focus() {
    let mut window = Window::new("preedit-backlog-source");
    window.create_project("A");
    let mut replacement = Window::new("preedit-backlog-replacement");
    replacement.create_project("B");
    let folder = replacement.wb().folder().to_path_buf();

    let query = browser_query(&mut window);
    window.click(query.center());
    window.text("Basic");
    let field = window.ui.ime_request().unwrap().field;
    assert_eq!(window.ui.focused(), Some(field));
    assert!(shows_preedit(&draw(&mut window, &[preedit("old")]), query));

    let queued = after_chunk_budget([
        preedit(""),
        preedit("stale"),
        Event::Ime(ImeEvent::Commit("stale".to_owned())),
        Event::Text("stale".to_owned()),
    ]);
    assert!(shows_preedit(&draw(&mut window, &queued), query));
    open_replacement(&mut window, &folder);
    assert!(!shows_preedit(&draw(&mut window, &[]), query));
    assert_eq!(window.ui.focused(), Some(field));
    assert_eq!(window.ui.ime_request().unwrap().field, field);
    let names: Vec<_> = window
        .wb()
        .browser_entries()
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, ["Basic Synth"]);
}

fn snap_center(window: &mut Window) -> Point {
    let transport = window.layout().transport;
    Point::new(transport.x + 785.0, transport.center().y)
}

fn snap_enabled(window: &mut Window) -> bool {
    window.wb().studio().editor().snap.enabled
}

fn press(at: Point) -> Event {
    Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }
}

#[test]
fn a_release_after_poll_only_replacement_cannot_complete_the_old_snap_click() {
    let mut window = Window::new("snap-capture-source");
    window.create_project("A");
    let mut replacement = Window::new("snap-capture-replacement");
    replacement.create_project("B");
    let folder = replacement.wb().folder().to_path_buf();

    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);
    window.frame(&[Event::PointerMoved(snap), press(snap)]);
    assert!(window.ui.is_dragging());
    assert_eq!(snap_enabled(&mut window), before);

    open_replacement(&mut window, &folder);
    let before = snap_enabled(&mut window);
    window.frame(&[Event::PointerReleased { at: snap }]);
    assert_eq!(snap_enabled(&mut window), before);
    assert!(!window.ui.is_dragging());
    window.click(snap);
    assert_eq!(snap_enabled(&mut window), !before);
}

#[test]
fn an_entire_old_snap_click_in_the_backlog_cannot_click_the_replacement() {
    let mut window = Window::new("snap-backlog-source");
    window.create_project("A");
    let mut replacement = Window::new("snap-backlog-replacement");
    replacement.create_project("B");
    let folder = replacement.wb().folder().to_path_buf();

    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);
    window.frame(&after_chunk_budget([
        Event::PointerMoved(snap),
        press(snap),
        Event::PointerReleased { at: snap },
    ]));
    assert_eq!(snap_enabled(&mut window), before);
    assert!(!window.ui.is_dragging());

    open_replacement(&mut window, &folder);
    let before = snap_enabled(&mut window);
    window.frame(&[]);
    assert_eq!(snap_enabled(&mut window), before);
    assert!(!window.ui.is_dragging());
    window.click(snap);
    assert_eq!(snap_enabled(&mut window), !before);
}

fn cutoff(window: &mut Window, address: &Addr) -> f64 {
    window.wb().studio().device_param_value(address).unwrap()
}

#[test]
fn an_in_flight_knob_drag_cannot_edit_a_replacement_with_the_same_device_id() {
    let mut window = Window::new("knob-capture-source");
    window.create_project("A");
    let track = window.add_track("Synth");
    let device = window.add_synth(track);
    window.key(Key::S, primary());
    window.settle();

    let mut replacement = Window::new("knob-capture-replacement");
    replacement.create_project("B");
    let replacement_track = replacement.add_track("Synth");
    assert_eq!(track, replacement_track);
    assert_eq!(device, replacement.add_synth(replacement_track));
    replacement.key(Key::S, primary());
    replacement.settle();
    let folder = replacement.wb().folder().to_path_buf();
    let address = Addr {
        device,
        key: ParamKey::new("cutoff").unwrap(),
    };
    let replacement_cutoff = cutoff(&mut replacement, &address);

    window.open_devices();
    window.wait(2.0);
    let knob = window.knob_center(0);
    let before = cutoff(&mut window, &address);
    window.press_at(knob);
    window.move_to(Point::new(knob.x, knob.y + 50.0));
    window.frame(&[]);
    assert!(window.wb().device_gesture_active());
    assert!(window.wb().studio().editor().busy());
    assert!(window.ui.is_dragging());
    assert!((cutoff(&mut window, &address) - before).abs() > 1.0e-6);

    discard_into_replacement(&mut window, &folder);
    let undo = window.wb().history().undo_len();
    assert!(!window.wb().device_gesture_active());
    let at = Point::new(knob.x, knob.y - 60.0);
    window.frame(&[Event::PointerMoved(at), Event::PointerReleased { at }]);
    assert!(!window.ui.is_dragging());
    assert!(!window.wb().studio().editor().busy());
    assert_eq!(cutoff(&mut window, &address), replacement_cutoff);
    assert_eq!(window.wb().history().undo_len(), undo);
    assert!(!window.wb().studio().is_dirty());
}

const DROPPED_FILE_NOTE: &str =
    "The project changed, so the dropped file was not imported. Drop it again.";

fn media_state(window: &mut Window) -> (usize, usize, usize, bool) {
    let workbench = window.wb();
    (
        workbench.project().assets().len(),
        workbench.project().clips().len(),
        workbench.history().undo_len(),
        workbench.studio().is_dirty(),
    )
}

#[test]
fn an_old_file_drop_cannot_import_into_the_replacement_but_a_fresh_drop_can() {
    let mut window = Window::new("file-backlog-source");
    window.create_project("A");
    let existing = window.temp.join("existing.wav");
    let queued = window.temp.join("queued.wav");
    fs::write(&existing, pcm16(4_800, 48_000, 1)).unwrap();
    fs::write(&queued, pcm16(4_800, 48_000, 2)).unwrap();
    window.frame(&[Event::FilesDropped(vec![existing])]);
    window.settle();
    assert_eq!(media_state(&mut window), (1, 1, 1, true));
    window.key(Key::S, primary());
    window.settle();
    let source_state = media_state(&mut window);
    assert!(!source_state.3);
    let source_file = project_file(window.wb().folder());
    let saved_source = open_project(&source_file).unwrap();
    assert_eq!(saved_source.asset_statuses.len(), 1);
    assert!(saved_source
        .asset_statuses
        .values()
        .all(|status| *status == AssetStatus::Ok));

    let mut replacement = Window::new("file-backlog-replacement");
    replacement.create_project("B");
    let folder = replacement.wb().folder().to_path_buf();
    let replacement_state = media_state(&mut replacement);
    assert_eq!(replacement_state, (0, 0, 0, false));

    window.frame(&after_chunk_budget([Event::FilesDropped(vec![
        queued.clone()
    ])]));
    assert_eq!(window.wb().studio().jobs().importing, 0);
    assert_eq!(media_state(&mut window), source_state);
    assert_ne!(
        window.wb().status_message().as_deref(),
        Some(DROPPED_FILE_NOTE)
    );
    open_replacement(&mut window, &folder);
    let replacement_note = window.wb().status_message();
    window.settle();
    assert_eq!(
        media_state(&mut window),
        replacement_state,
        "the backlogged drop must not edit the replacement"
    );
    assert_eq!(replacement_note.as_deref(), Some(DROPPED_FILE_NOTE));
    assert_eq!(open_project(&source_file).unwrap(), saved_source);

    window.frame(&[Event::FilesDropped(vec![queued])]);
    window.settle();
    assert_eq!(media_state(&mut window), (1, 1, 1, true));
}

#[test]
fn an_empty_old_file_drop_does_not_report_a_lost_file() {
    let mut window = Window::new("empty-file-backlog-source");
    window.create_project("A");
    let mut replacement = Window::new("empty-file-backlog-replacement");
    replacement.create_project("B");
    let folder = replacement.wb().folder().to_path_buf();

    window.frame(&after_chunk_budget([Event::FilesDropped(Vec::new())]));
    open_replacement(&mut window, &folder);
    assert_ne!(
        window.wb().status_message().as_deref(),
        Some(DROPPED_FILE_NOTE)
    );
    window.frame(&[]);
    assert_ne!(
        window.wb().status_message().as_deref(),
        Some(DROPPED_FILE_NOTE)
    );
    assert_eq!(media_state(&mut window), (0, 0, 0, false));
}

fn window_with_open_wake(tag: &str) -> (Window, mpsc::Receiver<()>) {
    let (sender, completed) = mpsc::channel();
    let mut services = Services::headless();
    services.wake = Arc::new(move || {
        let _ = sender.send(());
    });
    let mut window = Window::new(tag);
    window.content = Content::Workbench(Box::new(Workbench::blank(services)));
    let start = window.temp.path().to_path_buf();
    window.wb().set_start_directory(start);
    window.create_project("A");
    assert_eq!(completed.try_recv(), Err(mpsc::TryRecvError::Empty));
    window.wb().take_events();
    (window, completed)
}

fn open_replacement_via_close(window: &mut Window, folder: &Path, completed: &mpsc::Receiver<()>) {
    let old = window.wb().studio().generation();
    let old_folder = window.wb().folder().to_path_buf();
    window.wb().open_in_background(folder.to_path_buf());
    assert!(window.wb().studio().jobs().opening);
    completed.recv_timeout(WATCHDOG).expect("open worker wake");
    assert_eq!(window.wb().studio().generation(), old);
    assert_eq!(window.wb().folder(), old_folder);
    assert!(!window.content.close_requested());
    assert!(!window.wb().studio().jobs().opening);
    assert_ne!(window.wb().studio().generation(), old);
    assert_eq!(window.wb().folder(), folder);
}

#[test]
fn close_receiving_an_open_completion_isolates_the_first_replacement_frame() {
    let (mut window, completed) = window_with_open_wake("close-backlog-source");
    let mut replacement = Window::new("close-backlog-replacement");
    replacement.create_project("B");
    let folder = replacement.wb().folder().to_path_buf();
    let tracks = replacement.wb().project().tracks().len();
    let media = media_state(&mut replacement);
    let snap_before = snap_enabled(&mut replacement);
    let snap = snap_center(&mut window);
    let queued = window.temp.join("queued.wav");
    fs::write(&queued, pcm16(4_800, 48_000, 1)).unwrap();
    window
        .wb()
        .set_shortcut_overrides(vec![(
            ActionId::builtin("add_audio_track"),
            vec!["T".parse().unwrap()],
        )])
        .unwrap();

    window.frame(&[Event::PointerMoved(snap), press(snap)]);
    assert!(window.ui.is_dragging());
    let source_tracks = window.wb().project().tracks().len();
    window.frame(&after_chunk_budget([
        Event::Key {
            key: Key::T,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased {
            at: Point::new(-1.0, -1.0),
        },
        Event::PointerMoved(snap),
        press(snap),
        Event::PointerReleased { at: snap },
        Event::FilesDropped(vec![queued]),
    ]));
    assert_eq!(window.wb().project().tracks().len(), source_tracks);
    assert_eq!(window.wb().studio().jobs().importing, 0);
    assert!(window.ui.is_dragging());

    open_replacement_via_close(&mut window, &folder, &completed);
    window.frame(&[]);
    assert_eq!(window.wb().project().tracks().len(), tracks);
    assert_eq!(snap_enabled(&mut window), snap_before);
    assert!(!window.ui.is_dragging());
    assert_eq!(window.wb().studio().jobs().importing, 0);
    assert_eq!(media_state(&mut window), media);
    assert!(window.wb().take_events().iter().any(|event| {
        matches!(event, StudioEvent::Notice { text, .. }
            if text == "another project operation is in progress")
    }));

    window.plain(Key::T);
    assert_eq!(window.wb().project().tracks().len(), tracks + 1);
    window.click(snap);
    assert_eq!(snap_enabled(&mut window), !snap_before);
}

type HeldCompile = Rc<RefCell<Option<mpsc::Receiver<()>>>>;

fn playback_holding_next_compile(held: &HeldCompile) -> PlaybackFactory {
    let held = Rc::clone(held);
    Box::new(
        move |folder: &Path, project: &Project| -> Box<dyn PlaybackPort> {
            let clock = Arc::new(ManualClock::new(0));
            let sim = Sim::new(Arc::clone(&clock), Log::default(), 48_000);
            let backend = Box::new(move || Ok(sim.backend()));
            let mut config = LiveConfig::new(backend, clock, folder.to_path_buf());
            let midi = SimMidi::new(Log::default());
            config.midi = Box::new(move || Some(midi.backend()));
            if let Some(gate) = held.borrow_mut().take() {
                let (mut gate, root) = (Some(gate), folder.to_path_buf());
                config.source = Some(Box::new(move |published, reported| {
                    let gate = gate.take().expect("one session");
                    let mut compile = live_compile(published, reported, root.clone());
                    Box::new(move |rate| {
                        let _ = gate.recv();
                        compile(rate)
                    })
                }));
            }
            Box::new(LivePlayback::start(config, project))
        },
    )
}

fn replacement_audio_at_rest(window: &mut Window) {
    let deadline = Instant::now() + WATCHDOG;
    loop {
        assert!(!window.poll());
        window.frame(&[]);
        let rest = window
            .wb()
            .studio()
            .audio()
            .is_some_and(|audio| audio.rate.is_some() && !audio.compiling);
        if rest {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the replacement audio never came up"
        );
        thread::yield_now();
    }
}

fn shows_drop_hint(scene: &Scene, page: Rect) -> bool {
    scene.commands().iter().any(|command| {
        matches!(command, Command::Rect { rect, radius, color }
            if *rect == page && *radius == 0.0 && *color == ACCENT_SELECTION.with_alpha(0.10))
    })
}

#[test]
fn replacement_clears_the_drawn_drop_hint_and_discards_backlogged_hover() {
    for queue_hover in [false, true] {
        let held = HeldCompile::default();
        let mut window = Window::with_playback(
            "hover-backlog-source",
            Devices::default(),
            playback_holding_next_compile(&held),
        );
        window.create_project("A");
        let mut replacement = Window::new("hover-backlog-replacement");
        replacement.create_project("B");
        let folder = replacement.wb().folder().to_path_buf();
        let wav = window.temp.join("hovered.wav");
        fs::write(&wav, pcm16(4_800, 48_000, 1)).unwrap();

        let hovered = Event::FilesHovered(vec![wav.clone()]);
        let dropped = Event::FilesDropped(vec![wav]);
        let scene = draw(&mut window, &[hovered.clone()]);
        assert!(shows_drop_hint(&scene, window.layout().page));
        let backlog = queue_hover
            .then(|| hovered.clone())
            .into_iter()
            .chain([dropped.clone()]);
        let scene = draw(&mut window, &after_chunk_budget(backlog));
        assert!(shows_drop_hint(&scene, window.layout().page));
        assert_eq!(window.wb().studio().jobs().importing, 0);

        let (release, gate) = mpsc::channel::<()>();
        *held.borrow_mut() = Some(gate);
        open_replacement(&mut window, &folder);
        assert!(window.content.wants_frame());
        drop(release);
        let scene = draw(&mut window, &[]);
        assert!(
            !shows_drop_hint(&scene, window.layout().page),
            "replacement drew a stale drop hint with a queued hover: {queue_hover}"
        );
        window.wait(20.0);
        assert_eq!(window.wb().toast_count(), 0);
        assert_eq!(window.wb().status_message(), None);
        assert_eq!(media_state(&mut window), (0, 0, 0, false));
        replacement_audio_at_rest(&mut window);
        assert!(!window.content.wants_frame());

        let scene = draw(&mut window, &[hovered]);
        assert!(shows_drop_hint(&scene, window.layout().page));
        assert!(window.content.wants_frame());
        let scene = draw(&mut window, &[dropped]);
        assert!(!shows_drop_hint(&scene, window.layout().page));
        window.settle();
        assert_eq!(media_state(&mut window), (1, 1, 1, true));
    }
}

#[test]
fn a_lost_drop_note_stays_visible_when_the_replacement_warns_about_missing_media() {
    let mut replacement = Window::new("missing-media-replacement");
    replacement.create_project("B");
    let existing = replacement.temp.join("missing.wav");
    fs::write(&existing, pcm16(4_800, 48_000, 1)).unwrap();
    replacement.frame(&[Event::FilesDropped(vec![existing])]);
    replacement.settle();
    assert_eq!(media_state(&mut replacement), (1, 1, 1, true));
    replacement.key(Key::S, primary());
    replacement.settle();
    assert!(!replacement.wb().studio().is_dirty());
    let folder = replacement.wb().folder().to_path_buf();
    let project_path = project_file(&folder);
    let saved = open_project(&project_path).unwrap();
    let (&asset_id, asset) = saved.project.assets().first_key_value().unwrap();
    assert_eq!(saved.asset_statuses.get(&asset_id), Some(&AssetStatus::Ok));
    fs::remove_file(folder.join(&asset.rel_path)).unwrap();
    let missing = open_project(&project_path).unwrap();
    assert_eq!(
        missing.asset_statuses.get(&asset_id),
        Some(&AssetStatus::Missing)
    );

    for via_close in [false, true] {
        let (mut window, completed) = window_with_open_wake("missing-media-backlog-source");
        let queued = window.temp.join("queued.wav");
        fs::write(&queued, pcm16(4_800, 48_000, 2)).unwrap();
        window.frame(&after_chunk_budget([Event::FilesDropped(vec![queued])]));
        assert_eq!(window.wb().studio().jobs().importing, 0);
        assert_eq!(window.wb().toast_count(), 0);

        if via_close {
            open_replacement_via_close(&mut window, &folder, &completed);
        } else {
            open_replacement(&mut window, &folder);
        }
        assert_eq!(window.wb().statuses(), &missing.asset_statuses);
        assert_eq!(window.wb().toast_count(), 1 + usize::from(via_close));
        assert_eq!(
            window.wb().status_message().as_deref(),
            Some(DROPPED_FILE_NOTE),
            "the replacement warning covered the lost drop note (Close: {via_close})"
        );

        window.frame(&[]);
        assert_eq!(
            window.wb().status_message().as_deref(),
            Some(DROPPED_FILE_NOTE)
        );
        assert_eq!(media_state(&mut window), (1, 1, 0, false));
        let events = window.wb().take_events();
        assert_eq!(
            events
                .iter()
                .filter(|event| {
                    matches!(event, StudioEvent::Notice { kind: NoticeKind::Warning, text }
                    if text.ends_with(": the audio file is missing"))
                })
                .count(),
            1
        );
        window.wait(11.0);
        assert!(!window.poll());
        assert_eq!(
            window.wb().status_message().as_deref(),
            Some(DROPPED_FILE_NOTE)
        );
        window.wait(2.0);
        assert_eq!(window.wb().status_message(), None);
        assert_eq!(window.wb().toast_count(), 0);
    }
}

fn key_down(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn click_at(at: Point) -> [Event; 3] {
    [
        Event::PointerMoved(at),
        press(at),
        Event::PointerReleased { at },
    ]
}

#[test]
fn a_click_after_the_bar_closes_inside_one_batch_reaches_the_window() {
    let mut window = Window::new("bar-closes-inside-batch");
    window.create_project("A");
    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);

    let mut batch = vec![
        key_down(Key::K, primary()),
        key_down(Key::Escape, Modifiers::default()),
    ];
    batch.extend(click_at(snap));
    window.frame(&batch);
    assert_eq!(snap_enabled(&mut window), !before);
    window.click(snap);
    assert_eq!(snap_enabled(&mut window), before);
}

#[test]
fn a_click_beyond_the_chunk_budget_survives_a_bar_that_closed_inside_the_batch() {
    let mut window = Window::new("bar-closes-before-budget");
    window.create_project("A");
    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);

    let mut batch = vec![
        key_down(Key::K, primary()),
        key_down(Key::Escape, Modifiers::default()),
    ];
    batch.extend(boundary_keys(14));
    batch.extend(click_at(snap));
    window.frame(&batch);
    assert_eq!(snap_enabled(&mut window), before);
    window.frame(&[]);
    assert_eq!(snap_enabled(&mut window), !before);
}

#[test]
fn a_click_in_the_batch_that_opens_the_bar_never_reaches_the_window_below() {
    let mut window = Window::new("bar-stays-open");
    window.create_project("A");
    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);

    for queued in [0, 15] {
        let mut batch = vec![key_down(Key::K, primary())];
        batch.extend(boundary_keys(queued));
        batch.extend(click_at(snap));
        window.frame(&batch);
        window.frame(&[]);
        assert_eq!(snap_enabled(&mut window), before, "{queued} boundary keys");
        assert_eq!(window.ui.focused(), Some(QUERY), "{queued} boundary keys");
        window.plain(Key::Escape);
    }
}

fn escape() -> Event {
    key_down(Key::Escape, Modifiers::default())
}

fn opening_batch(rest: impl IntoIterator<Item = Event>) -> Vec<Event> {
    let mut batch = vec![key_down(Key::K, primary())];
    batch.extend(boundary_keys(15));
    batch.extend(rest);
    batch
}

#[test]
fn an_escape_and_a_click_behind_the_chunk_budget_replay_in_order() {
    let mut window = Window::new("bar-escape-behind-budget");
    window.create_project("A");
    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);

    window.frame(&opening_batch([escape()].into_iter().chain(click_at(snap))));
    assert_eq!(snap_enabled(&mut window), before);
    assert_eq!(window.ui.focused(), Some(QUERY));

    window.frame(&[]);
    assert_eq!(snap_enabled(&mut window), !before);
    assert_ne!(window.ui.focused(), Some(QUERY));
    window.frame(&[]);
    assert_eq!(snap_enabled(&mut window), !before);
}

#[test]
fn clicks_before_and_after_an_escape_replay_in_order_across_several_budgets() {
    let mut window = Window::new("bar-escape-across-budgets");
    window.create_project("A");
    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);

    let mut batch = opening_batch(click_at(snap));
    batch.extend(boundary_keys(15));
    batch.push(escape());
    batch.extend(click_at(snap));
    window.frame(&batch);
    window.frame(&[]);
    assert_eq!(snap_enabled(&mut window), before);
    assert_eq!(window.ui.focused(), Some(QUERY));

    window.frame(&[]);
    assert_eq!(snap_enabled(&mut window), !before);
    assert_ne!(window.ui.focused(), Some(QUERY));
    window.frame(&[]);
    assert_eq!(snap_enabled(&mut window), !before);
}

#[test]
fn only_the_click_after_an_escape_in_the_same_chunk_budget_reaches_the_window() {
    let mut window = Window::new("bar-escape-inside-budget");
    window.create_project("A");
    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);

    let mut batch = vec![key_down(Key::K, primary())];
    batch.extend(click_at(snap));
    batch.push(escape());
    batch.extend(click_at(snap));
    window.frame(&batch);
    assert_eq!(snap_enabled(&mut window), !before);
    window.click(snap);
    assert_eq!(snap_enabled(&mut window), before);
}

#[test]
fn a_new_click_after_the_opening_batch_is_not_held_back_with_the_old_backlog() {
    let mut window = Window::new("bar-fresh-click-after-backlog");
    window.create_project("A");
    let snap = snap_center(&mut window);
    let before = snap_enabled(&mut window);
    let elsewhere = Point::new(20.0, SIZE.1 as f32 - 20.0);

    window.frame(&opening_batch(click_at(snap)));
    assert_eq!(window.ui.focused(), Some(QUERY));
    window.frame(&click_at(elsewhere));
    assert_eq!(snap_enabled(&mut window), before);
    assert_ne!(window.ui.focused(), Some(QUERY));
    window.click(snap);
    assert_eq!(snap_enabled(&mut window), !before);
}

const CROSSED: &str = "the replacement consumed input queued behind the Enter that created it";
const BUSY_NOTICE: &str = "another project operation is in progress";

struct Seen {
    generation: Generation,
    folder: String,
    importing: u32,
    opening: bool,
    dialog: Dialog,
    media: (usize, usize, usize, bool),
    redo: usize,
    grid: GridMode,
    note: Option<String>,
}

fn observe(window: &mut Window) -> Seen {
    let workbench = window.wb();
    let jobs = workbench.studio().jobs();
    Seen {
        generation: workbench.studio().generation(),
        folder: workbench
            .folder()
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        importing: jobs.importing,
        opening: jobs.opening,
        dialog: workbench.dialog(),
        media: (
            workbench.project().assets().len(),
            workbench.project().clips().len(),
            workbench.history().undo_len(),
            workbench.studio().is_dirty(),
        ),
        redo: workbench.history().redo_len(),
        grid: workbench.view_state().grid,
        note: workbench.status_message(),
    }
}

enum Native {
    Key(KeyInput),
    Window(WindowEvent),
}

fn native_key(logical: WinitKey, code: KeyCode, text: &str, pressed: bool) -> Native {
    Native::Key(KeyInput {
        unmodified: logical.clone(),
        logical,
        physical: PhysicalKey::Code(code),
        text: Some(SmolStr::new(text)),
        pressed,
        repeat: false,
    })
}

fn tapped(logical: WinitKey, code: KeyCode, text: &str) -> [Native; 2] {
    [
        native_key(logical.clone(), code, text, true),
        native_key(logical, code, text, false),
    ]
}

fn enter_key() -> [Native; 2] {
    tapped(WinitKey::Named(NamedKey::Enter), KeyCode::Enter, "\r")
}

fn letter_key(letter: &str, code: KeyCode) -> [Native; 2] {
    tapped(WinitKey::Character(SmolStr::new(letter)), code, letter)
}

fn slash_key() -> [Native; 2] {
    letter_key("/", KeyCode::Slash)
}

fn dropped(path: &Path) -> Native {
    Native::Window(WindowEvent::DroppedFile(path.to_path_buf()))
}

fn from_window(steps: impl IntoIterator<Item = Native>) -> Vec<Event> {
    let mut translator = Translator::new();
    for step in steps {
        match step {
            Native::Key(input) => translator.key(&input, false),
            Native::Window(event) => translator.window_event(&event),
        }
    }
    let mut events = Vec::new();
    translator.flush(&mut events);
    events
}

fn clean_project_window(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("A");
    assert!(!window.wb().studio().is_dirty());
    window
}

fn dirty_project_window(tag: &str) -> Window {
    let mut window = clean_project_window(tag);
    window.add_track("Synth");
    assert!(window.wb().studio().is_dirty());
    window
}

fn wav_in(window: &Window, name: &str, seed: u64) -> PathBuf {
    let path = window.temp.join(name);
    fs::write(&path, pcm16(4_800, 48_000, seed)).unwrap();
    path
}

fn files_under(root: &Path) -> Vec<(String, u64)> {
    fn collect(base: &Path, dir: &Path, found: &mut Vec<(String, u64)>) {
        let mut paths: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                collect(base, &path, found);
            } else {
                let name = path.strip_prefix(base).unwrap().to_string_lossy();
                found.push((name.into_owned(), fs::metadata(&path).unwrap().len()));
            }
        }
    }
    let mut found = Vec::new();
    collect(root, root, &mut found);
    found
}

fn name_new_project(window: &mut Window, name: &str) {
    window.key(Key::N, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.text(name);
}

fn ask_before_new_project(window: &mut Window, name: &str) {
    name_new_project(window, name);
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Question);
}

fn fresh_drop_imports(window: &mut Window, wav: &Path) {
    window.frame(&[Event::FilesDropped(vec![wav.to_path_buf()])]);
    window.settle();
    assert_eq!(media_state(window), (1, 1, 1, true));
}

struct Crossing {
    before: Generation,
    frame: Seen,
    settled: Seen,
}

fn one_frame(window: &mut Window, batch: &[Event]) -> Crossing {
    let before = window.wb().studio().generation();
    window.frame(batch);
    let frame = observe(window);
    window.settle();
    let settled = observe(window);
    Crossing {
        before,
        frame,
        settled,
    }
}

fn replaced_without_the_queued_drop(crossing: &Crossing) {
    assert_ne!(
        crossing.frame.generation, crossing.before,
        "the New did not replace the project inside the frame"
    );
    assert_eq!(crossing.frame.folder, "B");
    assert_eq!(crossing.frame.importing, 0, "{CROSSED}");
    assert_eq!(
        crossing.frame.note.as_deref(),
        Some(DROPPED_FILE_NOTE),
        "the lost drop was not reported"
    );
    assert_eq!(crossing.settled.media, (0, 0, 0, false), "{CROSSED}");
    assert_eq!(crossing.settled.redo, 0);
}

fn drop_behind_the_enter(padding: usize, wav: &Path) -> Vec<Event> {
    let mut batch = from_window(enter_key());
    batch.extend(boundary_keys(padding));
    batch.extend(from_window([dropped(wav)]));
    batch
}

fn drop_event(wav: Option<&Path>) -> Event {
    Event::FilesDropped(wav.into_iter().map(Path::to_path_buf).collect())
}

#[test]
fn the_real_translator_hands_the_enter_and_the_drop_over_in_one_batch() {
    let wav = PathBuf::from("behind-the-enter.wav");
    let batch = from_window(enter_key().into_iter().chain([dropped(&wav)]));
    let enter = |pressed| Event::Key {
        key: Key::Enter,
        pressed,
        repeat: false,
        modifiers: Modifiers::default(),
    };
    assert_eq!(
        batch,
        [enter(true), enter(false), Event::FilesDropped(vec![wav])]
    );
}

#[test]
fn a_file_dropped_behind_the_enter_that_creates_a_project_is_not_imported_into_it() {
    let mut window = clean_project_window("new-enter-drop");
    let wav = wav_in(&window, "behind-the-enter.wav", 1);
    let folder = window.wb().folder().to_path_buf();
    let files = files_under(&folder);
    let source = project_file(&folder);
    let saved = open_project(&source).unwrap();
    name_new_project(&mut window, "B");

    let batch = from_window(enter_key().into_iter().chain([dropped(&wav)]));
    let crossing = one_frame(&mut window, &batch);

    replaced_without_the_queued_drop(&crossing);
    assert!(!window.temp.join("B").join(MEDIA_DIR).exists());
    assert_eq!(files_under(&folder), files);
    assert_eq!(open_project(&source).unwrap(), saved);
    fresh_drop_imports(&mut window, &wav);
}

#[test]
fn a_file_dropped_behind_the_discard_answer_that_creates_a_project_is_not_imported_into_it() {
    let mut window = dirty_project_window("discard-answer-drop");
    let wav = wav_in(&window, "behind-the-answer.wav", 1);
    let folder = window.wb().folder().to_path_buf();
    let files = files_under(&folder);
    let source = project_file(&folder);
    let saved = open_project(&source).unwrap();
    ask_before_new_project(&mut window, "B");
    let asking = observe(&mut window);
    assert_eq!(asking.folder, "A");
    assert_eq!(asking.dialog, Dialog::Question);

    let batch = from_window(
        letter_key("d", KeyCode::KeyD)
            .into_iter()
            .chain([dropped(&wav)]),
    );
    let crossing = one_frame(&mut window, &batch);

    assert_eq!(crossing.before, asking.generation);
    replaced_without_the_queued_drop(&crossing);
    assert!(!window.temp.join("B").join(MEDIA_DIR).exists());
    assert_eq!(files_under(&folder), files);
    assert_eq!(open_project(&source).unwrap(), saved);
    fresh_drop_imports(&mut window, &wav);
}

#[test]
fn a_drop_inside_the_chunk_budget_behind_the_enter_is_not_imported_into_the_new_project() {
    let mut window = clean_project_window("new-enter-budget-inside");
    let wav = wav_in(&window, "inside-the-budget.wav", 1);
    name_new_project(&mut window, "B");

    let crossing = one_frame(&mut window, &drop_behind_the_enter(14, &wav));

    replaced_without_the_queued_drop(&crossing);
    fresh_drop_imports(&mut window, &wav);
}

#[test]
fn a_drop_beyond_the_chunk_budget_behind_the_enter_is_reported_as_a_lost_file() {
    let mut window = clean_project_window("new-enter-budget-beyond");
    let wav = wav_in(&window, "beyond-the-budget.wav", 1);
    name_new_project(&mut window, "B");

    let crossing = one_frame(&mut window, &drop_behind_the_enter(15, &wav));

    replaced_without_the_queued_drop(&crossing);
    fresh_drop_imports(&mut window, &wav);
}

#[test]
fn drops_lost_from_the_frame_and_the_backlog_show_one_visible_prompt_only_when_not_empty() {
    for (in_frame, in_backlog) in [(true, true), (true, false), (false, true), (false, false)] {
        let label = format!("drop in the frame: {in_frame}, in the backlog: {in_backlog}");
        let mut window = clean_project_window("new-enter-two-drops");
        let first = wav_in(&window, "in-the-frame.wav", 1);
        let second = wav_in(&window, "in-the-backlog.wav", 2);
        name_new_project(&mut window, "B");

        let mut batch = from_window(enter_key());
        batch.push(drop_event(in_frame.then_some(first.as_path())));
        batch.extend(boundary_keys(15));
        batch.push(drop_event(in_backlog.then_some(second.as_path())));
        let crossing = one_frame(&mut window, &batch);

        assert_ne!(crossing.frame.generation, crossing.before, "{label}");
        assert_eq!(crossing.frame.importing, 0, "{CROSSED} ({label})");
        assert_eq!(crossing.settled.media, (0, 0, 0, false), "{label}");
        assert_eq!(
            crossing.frame.note.as_deref() == Some(DROPPED_FILE_NOTE),
            in_frame || in_backlog,
            "one visible prompt, and only for a non-empty drop ({label})"
        );
        assert_eq!(
            window.wb().toast_count(),
            0,
            "no second visible prompt ({label})"
        );
        window.wait(30.0);
        assert_eq!(
            window.wb().status_message(),
            None,
            "the visible prompt did not expire ({label})"
        );
        window.frame(&[]);
        assert_eq!(
            window.wb().status_message(),
            None,
            "the visible prompt returned ({label})"
        );
    }
}

#[test]
fn a_file_dropped_after_the_frame_that_created_the_project_is_imported_into_it() {
    let mut window = clean_project_window("new-then-drop");
    let wav = wav_in(&window, "after-the-enter.wav", 1);
    name_new_project(&mut window, "B");

    window.frame(&from_window(enter_key()));
    let created = observe(&mut window);
    window.frame(&from_window([dropped(&wav)]));
    let frame = observe(&mut window);
    window.settle();
    let settled = observe(&mut window);

    assert_eq!(created.folder, "B");
    assert_eq!(created.media, (0, 0, 0, false));
    assert_eq!(frame.generation, created.generation);
    assert_eq!(frame.importing, 1);
    assert_eq!(settled.media, (1, 1, 1, true));
    assert!(window.temp.join("B").join(MEDIA_DIR).is_dir());
}

#[test]
fn an_ordinary_key_behind_the_enter_that_creates_a_project_does_not_reach_it() {
    let mut window = clean_project_window("new-enter-slash");
    let before = window.wb().studio().generation();
    name_new_project(&mut window, "B");

    window.frame(&from_window(enter_key().into_iter().chain(slash_key())));
    let frame = observe(&mut window);

    assert_ne!(
        frame.generation, before,
        "the New did not replace the project inside the frame"
    );
    assert_eq!(frame.folder, "B");
    assert_eq!(frame.grid, GridMode::DEFAULT, "{CROSSED}");

    window.frame(&from_window(slash_key()));
    assert!(!observe(&mut window).grid.adaptive);
}

#[test]
fn a_slash_after_the_frame_that_created_the_project_toggles_its_grid() {
    let mut window = clean_project_window("new-then-slash");
    name_new_project(&mut window, "B");

    window.frame(&from_window(enter_key()));
    let created = observe(&mut window);
    window.frame(&from_window(slash_key()));
    let toggled = observe(&mut window);

    assert_eq!(created.folder, "B");
    assert_eq!(created.grid, GridMode::DEFAULT);
    assert_eq!(toggled.generation, created.generation);
    assert!(!toggled.grid.adaptive);
}

#[test]
fn a_shortcut_behind_the_enter_that_creates_a_project_does_not_open_the_command_bar() {
    let cases = [
        ("behind the Enter release", from_window(enter_key())),
        (
            "straight behind the Enter press",
            vec![key_down(Key::Enter, Modifiers::default())],
        ),
    ];
    for (name, mut batch) in cases {
        let mut window = clean_project_window("new-enter-shortcut");
        let before = window.wb().studio().generation();
        name_new_project(&mut window, "B");

        batch.push(key_down(Key::K, primary()));
        window.frame(&batch);
        window.frame(&[]);
        let frame = observe(&mut window);

        assert_ne!(
            frame.generation, before,
            "the New did not replace the project inside the frame ({name})"
        );
        assert_eq!(frame.folder, "B");
        assert_ne!(window.ui.focused(), Some(QUERY), "{CROSSED} ({name})");

        window.frame(&[key_down(Key::K, primary())]);
        window.frame(&[]);
        assert_eq!(window.ui.focused(), Some(QUERY), "{name}");
    }
}

#[test]
fn a_typable_shortcut_behind_the_enter_opens_nothing_and_the_next_one_pairs_its_text() {
    let mut window = clean_project_window("new-enter-typable-shortcut");
    window
        .wb()
        .set_shortcut_overrides(vec![(
            ActionId::builtin("open_command_bar"),
            vec!["K".parse().unwrap()],
        )])
        .unwrap();
    let before = window.wb().studio().generation();
    name_new_project(&mut window, "B");

    let opener = || letter_key("k", KeyCode::KeyK);
    window.frame(&from_window(enter_key().into_iter().chain(opener())));
    window.frame(&[]);
    assert_ne!(
        window.wb().studio().generation(),
        before,
        "the New did not replace the project inside the frame"
    );
    assert_ne!(window.ui.focused(), Some(QUERY), "{CROSSED}");

    let scene = draw(&mut window, &from_window(opener()));
    assert_eq!(window.ui.focused(), Some(QUERY));
    let empty_query = text_at(
        &scene,
        &mut TextSystem::bundled(),
        "Search, or ask Assistant…",
        TEXT_13,
        TEXT_MUTED,
        None,
    );
    assert!(
        empty_query.is_some(),
        "the opening key's text reached the query"
    );
}

#[test]
fn a_click_behind_the_enter_that_creates_a_project_does_not_click_it() {
    let mut reference = clean_project_window("new-enter-click-reference");
    name_new_project(&mut reference, "B");
    reference.frame(&from_window(enter_key()));
    let untouched = snap_enabled(&mut reference);

    let mut window = clean_project_window("new-enter-click");
    let snap = snap_center(&mut window);
    let before = window.wb().studio().generation();
    name_new_project(&mut window, "B");

    let mut batch = from_window(enter_key());
    batch.extend(boundary_keys(1));
    batch.extend(click_at(snap));
    window.frame(&batch);
    window.frame(&[]);
    let frame = observe(&mut window);
    let clicked = snap_enabled(&mut window);

    assert_ne!(
        frame.generation, before,
        "the New did not replace the project inside the frame"
    );
    assert_eq!(frame.folder, "B");
    assert_eq!(clicked, untouched, "{CROSSED}");

    window.click(snap);
    assert_eq!(snap_enabled(&mut window), !untouched);
}

#[test]
fn old_composition_behind_the_enter_reaches_no_field_of_the_new_project() {
    let mut window = clean_project_window("new-enter-composition");
    let before = window.wb().studio().generation();
    name_new_project(&mut window, "B");

    let mut batch = from_window(enter_key());
    batch.push(key_down(Key::K, primary()));
    batch.extend([
        preedit("stale"),
        Event::Text("stale".to_owned()),
        Event::Ime(ImeEvent::Commit("stale".to_owned())),
    ]);
    window.frame(&batch);
    window.frame(&[]);

    assert_ne!(
        window.wb().studio().generation(),
        before,
        "the New did not replace the project inside the frame"
    );
    assert_ne!(window.ui.focused(), Some(QUERY), "{CROSSED}");
    assert!(window.ui.ime_request().is_none(), "{CROSSED}");

    window.frame(&[key_down(Key::K, primary())]);
    window.frame(&[preedit("fresh")]);
    assert_eq!(window.ui.focused(), Some(QUERY));
    assert_eq!(
        window.ui.ime_request().map(|request| request.field),
        Some(QUERY)
    );
}

#[test]
fn pointer_moves_and_releases_behind_the_enter_still_reach_the_new_project() {
    let at = Point::new(333.0, 222.0);
    let tails = [
        ("move", Event::PointerMoved(at)),
        ("release", Event::PointerReleased { at }),
        (
            "button release",
            Event::ButtonReleased {
                button: Button::Secondary,
                at,
            },
        ),
    ];
    for (name, tail) in tails {
        let mut window = clean_project_window("new-enter-pointer");
        let before = window.wb().studio().generation();
        name_new_project(&mut window, "B");

        let mut batch = from_window(enter_key());
        batch.extend(boundary_keys(1));
        batch.push(tail);
        window.frame(&batch);

        assert_ne!(
            window.wb().studio().generation(),
            before,
            "the New did not replace the project inside the frame ({name})"
        );
        assert_eq!(
            window.ui.pointer(),
            Some(at),
            "a {name} behind the Enter was discarded"
        );
    }
}

fn the_next_batches_keep_the_bar_guard(
    window: &mut Window,
    snap: Point,
    untouched: bool,
    name: &str,
) {
    for queued in [0, 15] {
        let mut next = vec![key_down(Key::K, primary())];
        next.extend(boundary_keys(queued));
        next.extend(click_at(snap));
        window.frame(&next);
        window.frame(&[]);
        let label = format!("{name}, {queued} boundary keys");
        assert_eq!(snap_enabled(window), untouched, "{label}");
        assert_eq!(window.ui.focused(), Some(QUERY), "{label}");
        window.plain(Key::Escape);
    }
    window.click(snap);
    assert_eq!(snap_enabled(window), !untouched, "{name}");
}

#[test]
fn a_replaced_frame_leaves_nothing_behind_for_the_next_command_bar_batch() {
    let mut reference = clean_project_window("new-enter-bar-reference");
    name_new_project(&mut reference, "B");
    reference.frame(&from_window(enter_key()));
    let untouched = snap_enabled(&mut reference);

    for (name, boundary_count) in [("inside the budget", 1), ("behind the budget", 15)] {
        let mut window = clean_project_window("new-enter-bar");
        let snap = snap_center(&mut window);
        name_new_project(&mut window, "B");

        let mut batch = from_window(enter_key());
        batch.extend(boundary_keys(boundary_count));
        batch.extend(click_at(snap));
        batch.extend([preedit(""), preedit("old")]);
        window.frame(&batch);
        window.frame(&[]);
        assert_eq!(snap_enabled(&mut window), untouched, "{CROSSED} ({name})");

        the_next_batches_keep_the_bar_guard(&mut window, snap, untouched, name);
    }
}

const PROJECT_NAME: WidgetId = WidgetId::new("workbench.dialog").child(19);

fn open_the_bar(window: &mut Window) {
    window.key(Key::K, primary());
    assert_eq!(window.ui.focused(), Some(QUERY));
}

fn project_name_field(window: &mut Window) -> Point {
    for step in 0..60 {
        let at = Point::new(500.0, 400.0 + 3.0 * step as f32);
        window.click(at);
        if window.ui.focused() == Some(PROJECT_NAME) {
            return at;
        }
    }
    panic!("no click reached the project name field");
}

#[test]
fn a_new_started_from_the_command_bar_isolates_the_rest_of_the_frame() {
    let mut reference = clean_project_window("bar-new-reference");
    name_new_project(&mut reference, "B");
    reference.frame(&from_window(enter_key()));
    let untouched = snap_enabled(&mut reference);

    let mut probe = clean_project_window("bar-new-probe");
    open_the_bar(&mut probe);
    probe.frame(&[Event::Text("new project".to_owned())]);
    probe.plain(Key::Enter);
    assert_eq!(probe.wb().dialog(), Dialog::Chooser);
    let name_at = project_name_field(&mut probe);

    let mut window = clean_project_window("bar-new");
    let wav = wav_in(&window, "behind-the-bar-new.wav", 1);
    let snap = snap_center(&mut window);
    open_the_bar(&mut window);

    let enter = || key_down(Key::Enter, Modifiers::default());
    let mut batch = vec![Event::Text("new project".to_owned())];
    batch.extend(boundary_keys(1));
    batch.push(enter());
    batch.extend(click_at(name_at));
    batch.push(Event::Text("B".to_owned()));
    batch.extend(boundary_keys(1));
    batch.push(enter());
    batch.extend(boundary_keys(1));
    batch.extend(click_at(snap));
    batch.extend([Event::FilesDropped(vec![wav.clone()]), preedit("stale")]);
    let crossing = one_frame(&mut window, &batch);

    replaced_without_the_queued_drop(&crossing);
    window.frame(&[]);
    assert_eq!(snap_enabled(&mut window), untouched, "{CROSSED}");
    assert_ne!(window.ui.focused(), Some(QUERY), "{CROSSED}");
    the_next_batches_keep_the_bar_guard(&mut window, snap, untouched, "after a New from the bar");
    fresh_drop_imports(&mut window, &wav);
}

#[test]
fn a_file_dropped_ahead_of_the_enter_is_consumed_by_the_dialog_that_was_open() {
    let mut window = clean_project_window("new-drop-enter");
    let wav = wav_in(&window, "ahead-of-the-enter.wav", 1);
    name_new_project(&mut window, "B");

    let batch = from_window([dropped(&wav)].into_iter().chain(enter_key()));
    let crossing = one_frame(&mut window, &batch);

    assert_ne!(crossing.frame.generation, crossing.before);
    assert_eq!(crossing.frame.folder, "B");
    assert_eq!(crossing.frame.importing, 0);
    assert_eq!(crossing.settled.media, (0, 0, 0, false));
    fresh_drop_imports(&mut window, &wav);
}

#[test]
fn a_file_dropped_behind_a_cancelled_new_is_imported_into_the_current_project() {
    let mut window = dirty_project_window("cancel-answer-drop");
    let wav = wav_in(&window, "behind-the-cancel.wav", 1);
    ask_before_new_project(&mut window, "B");
    let asking = observe(&mut window);

    let batch = from_window(
        letter_key("c", KeyCode::KeyC)
            .into_iter()
            .chain([dropped(&wav)]),
    );
    let crossing = one_frame(&mut window, &batch);

    assert_eq!(crossing.frame.generation, asking.generation);
    assert_eq!(crossing.frame.folder, "A");
    assert_eq!(crossing.frame.dialog, Dialog::None);
    assert_eq!(crossing.frame.importing, 1);
    assert_eq!(crossing.settled.media, (1, 1, asking.media.2 + 1, true));
    assert!(!window.temp.join("B").exists());
}

#[cfg(unix)]
#[test]
fn a_file_dropped_behind_a_failed_new_is_imported_into_the_current_project() {
    use std::os::unix::fs::PermissionsExt;

    struct Writable(PathBuf);

    impl Drop for Writable {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let mut window = clean_project_window("failed-new-drop");
    let wav = wav_in(&window, "behind-the-failure.wav", 1);
    let before = window.wb().studio().generation();
    name_new_project(&mut window, "B");
    let _writable = Writable(window.temp.path().to_path_buf());
    fs::set_permissions(window.temp.path(), fs::Permissions::from_mode(0o555)).unwrap();
    let probe = window.temp.join("probe");
    if fs::create_dir(&probe).is_ok() {
        fs::remove_dir(&probe).unwrap();
        return;
    }

    let batch = from_window(enter_key().into_iter().chain([dropped(&wav)]));
    let crossing = one_frame(&mut window, &batch);

    assert_eq!(crossing.frame.generation, before);
    assert_eq!(crossing.frame.folder, "A");
    assert_eq!(crossing.frame.importing, 1);
    assert_eq!(crossing.settled.media, (1, 1, 1, true));
    assert!(!window.temp.join("B").exists());
    assert!(window.wb().take_events().iter().any(|event| {
        matches!(
            event,
            StudioEvent::Notice {
                kind: NoticeKind::Warning,
                ..
            }
        )
    }));
}

#[test]
fn a_file_dropped_behind_an_open_that_is_still_pending_is_refused_as_busy() {
    let mut window = clean_project_window("pending-open-drop");
    let mut replacement = Window::new("pending-open-replacement");
    replacement.create_project("B");
    let folder = replacement.wb().folder().to_path_buf();
    let wav = wav_in(&window, "behind-the-open.wav", 1);
    let before = window.wb().studio().generation();

    let mut batch = from_window([dropped(&folder)]);
    batch.extend(boundary_keys(1));
    batch.extend(from_window([dropped(&wav)]));
    window.frame(&batch);
    let frame = observe(&mut window);
    let events = window.wb().take_events();
    finish_replacement(&mut window, &folder, before);
    let opened = observe(&mut window);

    assert_eq!(frame.generation, before);
    assert!(frame.opening);
    assert_eq!(frame.importing, 0);
    assert!(events
        .iter()
        .any(|event| { matches!(event, StudioEvent::Notice { text, .. } if text == BUSY_NOTICE) }));
    assert_eq!(opened.media, (0, 0, 0, false));
    fresh_drop_imports(&mut window, &wav);
}

#[test]
fn an_empty_drop_behind_the_enter_that_creates_a_project_is_not_reported_as_a_lost_file() {
    let mut window = clean_project_window("new-enter-empty-drop");
    name_new_project(&mut window, "B");

    let mut batch = from_window(enter_key());
    batch.push(Event::FilesDropped(Vec::new()));
    let crossing = one_frame(&mut window, &batch);

    assert_ne!(crossing.frame.generation, crossing.before);
    assert_eq!(crossing.frame.folder, "B");
    assert_ne!(crossing.frame.note.as_deref(), Some(DROPPED_FILE_NOTE));
    assert_eq!(crossing.frame.importing, 0);
    assert_eq!(crossing.settled.media, (0, 0, 0, false));
}

const DEVICE: DeviceId = DeviceId::dummy();

fn key_up(key: Key) -> Event {
    Event::Key {
        key,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn native_mouse(state: ElementState) -> Native {
    Native::Window(WindowEvent::MouseInput {
        device_id: DEVICE,
        state,
        button: MouseButton::Left,
    })
}

fn native_click(at: Point) -> [Native; 3] {
    [
        Native::Window(WindowEvent::CursorMoved {
            device_id: DEVICE,
            position: PhysicalPosition::new(f64::from(at.x), f64::from(at.y)),
        }),
        native_mouse(ElementState::Pressed),
        native_mouse(ElementState::Released),
    ]
}

fn native_composition(text: &str) -> [Native; 3] {
    [
        Native::Window(WindowEvent::Ime(Ime::Enabled)),
        Native::Window(WindowEvent::Ime(Ime::Preedit(
            text.to_owned(),
            Some((0, text.len())),
        ))),
        Native::Window(WindowEvent::Ime(Ime::Commit(text.to_owned()))),
    ]
}

fn bytes_under(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn collect(base: &Path, dir: &Path, found: &mut Vec<(PathBuf, Vec<u8>)>) {
        let mut paths: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                collect(base, &path, found);
            } else {
                let bytes = fs::read(&path).unwrap();
                found.push((path.strip_prefix(base).unwrap().to_owned(), bytes));
            }
        }
    }
    let mut found = Vec::new();
    collect(root, root, &mut found);
    found
}

fn window_asking_before_new_project(tag: &str) -> Window {
    let mut window = dirty_project_window(tag);
    ask_before_new_project(&mut window, "B");
    window
}

#[test]
fn discard_answer_isolates_mixed_native_input_and_preserves_both_project_files() {
    let mut reference = window_asking_before_new_project("discard-mixed-reference");
    reference.frame(&from_window(letter_key("d", KeyCode::KeyD)));
    reference.settle();
    let untouched = observe(&mut reference);
    let untouched_snap = snap_enabled(&mut reference);
    let untouched_files = bytes_under(reference.wb().folder());
    assert_eq!(untouched.folder, "B");
    assert_eq!(untouched.media, (0, 0, 0, false));
    assert!(!untouched_files.is_empty());

    let mut window = window_asking_before_new_project("discard-mixed");
    let wav = wav_in(&window, "old.wav", 42);
    let snap = snap_center(&mut window);
    let asking = observe(&mut window);
    let folder_a = window.wb().folder().to_path_buf();
    let folder_b = window.temp.join("B");
    let original_a = bytes_under(&folder_a);
    assert_eq!(asking.folder, "A");
    assert_eq!(asking.dialog, Dialog::Question);

    let mut batch = from_window(
        letter_key("d", KeyCode::KeyD)
            .into_iter()
            .chain([dropped(&wav)])
            .chain(slash_key())
            .chain(native_click(snap)),
    );
    batch.push(key_down(Key::K, primary()));
    batch.extend(from_window(native_composition("old")));
    let carries = |wanted: fn(&Event) -> bool| batch.iter().any(wanted);
    assert!(carries(|event| {
        matches!(event, Event::FilesDropped(paths) if !paths.is_empty())
    }));
    assert!(carries(|event| {
        matches!(
            event,
            Event::Key {
                key: Key::Slash,
                pressed: true,
                ..
            }
        )
    }));
    assert!(carries(|event| {
        matches!(event, Event::PointerReleased { .. })
    }));
    assert!(carries(|event| {
        matches!(event, Event::Ime(ImeEvent::Preedit { text, .. }) if text == "old")
    }));

    window.frame(&batch);
    let frame = observe(&mut window);
    assert_ne!(
        frame.generation, asking.generation,
        "the Don't save answer did not replace the project inside the frame"
    );
    assert_eq!(window.wb().folder(), folder_b);
    assert_eq!(frame.importing, 0, "{CROSSED}");
    assert_eq!(
        frame.note.as_deref(),
        Some(DROPPED_FILE_NOTE),
        "the lost drop was not reported"
    );
    assert_eq!(frame.grid, GridMode::DEFAULT, "{CROSSED}");
    assert_eq!(snap_enabled(&mut window), untouched_snap, "{CROSSED}");
    assert_ne!(window.ui.focused(), Some(QUERY), "{CROSSED}");
    assert!(
        !window.ui.events().iter().any(|event| {
            matches!(event, Event::Ime(ImeEvent::Preedit { text, .. }) | Event::Text(text) if text == "old")
        }),
        "{CROSSED}"
    );
    assert_eq!(bytes_under(&folder_b), untouched_files, "{CROSSED}");

    window.settle();
    let settled = observe(&mut window);
    assert_eq!(settled.media, (0, 0, 0, false), "{CROSSED}");
    assert_eq!(settled.redo, 0, "{CROSSED}");
    assert_eq!(window.wb().project(), reference.wb().project(), "{CROSSED}");
    assert!(!folder_b.join(MEDIA_DIR).exists(), "{CROSSED}");
    assert_eq!(bytes_under(&folder_b), untouched_files, "{CROSSED}");
    assert_eq!(bytes_under(&folder_a), original_a);
    fresh_drop_imports(&mut window, &wav);
}

#[test]
fn old_release_and_empty_preedit_keep_order_without_editing_the_new_project() {
    for secondary in [false, true] {
        let mut window = clean_project_window("ordered-cleanup");
        let folder_b = window.temp.join("B");
        let at = snap_center(&mut window);
        let untouched_snap = snap_enabled(&mut window);
        name_new_project(&mut window, "B");

        let release = if secondary {
            Event::ButtonReleased {
                button: Button::Secondary,
                at,
            }
        } else {
            Event::PointerReleased { at }
        };
        let cleanup = [
            Event::PointerMoved(at),
            key_up(Key::Slash),
            preedit(""),
            release,
        ];
        let mut batch = vec![
            key_down(Key::Enter, Modifiers::default()),
            press(at),
            preedit("old"),
        ];
        batch.extend(cleanup.iter().cloned());
        window.frame(&batch);

        assert_eq!(
            window.wb().folder(),
            folder_b,
            "the Enter did not create the new project (secondary release: {secondary})"
        );
        assert_eq!(
            window.ui.events(),
            cleanup,
            "the cleanup did not arrive whole and in order (secondary release: {secondary})"
        );
        assert_eq!(
            snap_enabled(&mut window),
            untouched_snap,
            "{CROSSED} (secondary release: {secondary})"
        );
        assert_eq!(window.wb().history().undo_len(), 0, "{CROSSED}");
        assert_eq!(window.wb().history().redo_len(), 0, "{CROSSED}");
        assert!(!window.wb().studio().is_dirty(), "{CROSSED}");
    }
}
