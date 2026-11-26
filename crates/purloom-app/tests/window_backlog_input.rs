mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Instant;

use lifecycle_support::pcm16;
use playback_sim::sim::{Log, Sim, SimMidi};
use purloom_app::lifecycle::{project_file, Choice, Generation};
use purloom_app::studio::{NoticeKind, PlaybackFactory, Services, StudioEvent};
use purloom_app::{
    live_compile, AppAction, Content, Dialog, Keymap, LiveConfig, LivePlayback, PlaybackPort,
    Workbench,
};
use purloom_core::{open_project, Addr, AssetStatus, ParamKey, Project};
use purloom_engine::ManualClock;
use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_SELECTION, CONTROL_STANDARD, SPACE_2, SPACE_3, TEXT_13, TEXT_PRIMARY,
};
use purloom_ui::{Event, ImeEvent, Key, Modifiers, WidgetId};
use studio_e2e_support::device::Devices;
use window_rig::{primary, Window, SIZE, WATCHDOG};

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
    let band = window.layout().pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
    let browser = window.layout().browser;
    assert!(browser.width > 2.0 * SPACE_3);
    Rect::new(
        browser.x + SPACE_3,
        browser.y + 2.0 * SPACE_2 + TEXT_13.line_height,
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
    let keymap = Keymap::new(vec![(AppAction::AddAudioTrack, vec!["T".parse().unwrap()])]).unwrap();
    window.wb().set_keymap(keymap);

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
