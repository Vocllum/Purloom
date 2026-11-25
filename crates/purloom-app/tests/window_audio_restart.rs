mod lifecycle_support;
mod playback_sim;
mod record_rig;
mod studio_e2e_support;
mod window_rig;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use lifecycle_support::Temp;
use playback_sim::sim::{lock, Log, Sim};
use playback_sim::{Scene, MS, SECOND};
use purloom_app::lifecycle::project_file;
use purloom_app::studio::{
    PlaybackFactory, RecordingActivity, RecordingPhase, Services, Studio, StudioEvent,
};
use purloom_app::{
    pace, poll_instant, AppAction, BackendEvent, Content, DeviceSelector, Dialog, LiveConfig,
    LivePlayback, PlaybackPort, PlaybackState, PlaybackStatus, Workbench,
};
use purloom_core::{save_atomic, ChangeSet, LoopRange, Project, Tick};
use purloom_engine::{Clock, ManualClock};
use purloom_gfx::{Command as Draw, Point, Rect, Scene as DrawScene};
use purloom_ui::theme::{
    MENU_ROW_HEIGHT, MENU_SEPARATOR_HEIGHT, RADIUS_PANEL, SPACE_3, SURFACE_RAISED, TEXT_13,
};
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui};
use record_rig::Rig;
use studio_e2e_support::device::Devices;
use window_rig::{path_in, primary, Window, SIZE, WATCHDOG};

const RATE: u32 = 48_000;
const REASON: &str = "the sound card was unplugged";
const NOT_RESTARTED: &str = "not restarted";

type Calls = Rc<RefCell<Vec<&'static str>>>;

struct Logged {
    live: Rc<RefCell<LivePlayback>>,
    calls: Calls,
}

impl Logged {
    fn note(&self, call: &'static str) {
        self.calls.borrow_mut().push(call);
    }
}

impl PlaybackPort for Logged {
    fn play_from(&mut self, tick: Tick) {
        self.note("play");
        self.live.borrow_mut().play_from(tick);
    }

    fn stop(&mut self) -> Tick {
        self.note("stop");
        self.live.borrow_mut().stop()
    }

    fn seek(&mut self, tick: Tick) {
        self.note("seek");
        self.live.borrow_mut().seek(tick);
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.note("loop");
        self.live.borrow_mut().set_loop(range);
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        self.note("changed");
        self.live.borrow_mut().project_changed(project, changes);
    }

    fn poll(&mut self) {
        self.note("poll");
        self.live.borrow_mut().poll();
    }

    fn status(&mut self) -> PlaybackStatus {
        self.live.borrow_mut().status()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        self.live.borrow_mut().take_peaks()
    }

    fn restart(&mut self) {
        self.note("restart");
        self.live.borrow_mut().restart();
    }

    fn restart_pending(&self) -> bool {
        self.live.borrow().restart_pending()
    }
}

#[derive(Clone)]
struct Output {
    calls: Calls,
    clock: Arc<ManualClock>,
    sim: Sim,
    live: Rc<RefCell<LivePlayback>>,
    broken: Rc<Cell<bool>>,
}

type Slot = Rc<RefCell<Option<Output>>>;

fn output(slot: &Slot, selector: DeviceSelector, broken: bool) -> PlaybackFactory {
    let slot = Rc::clone(slot);
    Box::new(
        move |folder: &Path, project: &Project| -> Box<dyn PlaybackPort> {
            let clock = Arc::new(ManualClock::new(0));
            let sim = Sim::new(Arc::clone(&clock), Log::default(), RATE);
            let device = sim.clone();
            let down = Rc::new(Cell::new(broken));
            let gate = Rc::clone(&down);
            let backend = Box::new(move || {
                if gate.get() {
                    Err(REASON.to_owned())
                } else {
                    Ok(device.backend())
                }
            });
            let mut config = LiveConfig::new(backend, clock.clone(), folder.to_path_buf());
            config.selector = selector.clone();
            let live = Rc::new(RefCell::new(LivePlayback::start(config, project)));
            let calls = Calls::default();
            *slot.borrow_mut() = Some(Output {
                calls: Rc::clone(&calls),
                clock,
                sim,
                live: Rc::clone(&live),
                broken: down,
            });
            Box::new(Logged { live, calls })
        },
    )
}

fn project_window(tag: &str, selector: DeviceSelector, broken: bool) -> (Window, Output) {
    let slot = Slot::default();
    let factory = output(&slot, selector, broken);
    let mut window = Window::with_playback(tag, Devices::default(), factory);
    assert!(!window.wb().studio().can_restart_audio());
    window.create_project("Restart");
    let out = slot.borrow().clone().expect("a port for the project");
    (window, out)
}

fn sent(out: &Output) -> Vec<&'static str> {
    std::mem::take(&mut *out.calls.borrow_mut())
}

fn status(window: &mut Window) -> PlaybackStatus {
    window
        .wb()
        .studio()
        .audio()
        .cloned()
        .expect("a polled status")
}

fn until(
    window: &mut Window,
    what: &str,
    done: impl Fn(&PlaybackStatus) -> bool,
) -> PlaybackStatus {
    let deadline = Instant::now() + WATCHDOG;
    loop {
        window.poll();
        window.frame(&[]);
        if let Some(found) = window.wb().studio().audio().cloned().filter(&done) {
            return found;
        }
        assert!(Instant::now() < deadline, "gave up waiting until {what}");
        thread::yield_now();
    }
}

fn running(window: &mut Window, out: &Output) -> PlaybackStatus {
    out.clock.advance(60 * MS);
    until(window, "the output runs", |s| {
        s.state == PlaybackState::Running && !s.compiling
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dead {
    Unavailable,
    Silent,
    Faulted,
}

fn dead_window(tag: &str, how: Dead) -> (Window, Output) {
    let selector = match how {
        Dead::Silent => DeviceSelector::Id("sim:out".to_owned()),
        Dead::Unavailable | Dead::Faulted => DeviceSelector::Default,
    };
    let (mut window, out) = project_window(tag, selector, how == Dead::Unavailable);
    let state = match how {
        Dead::Unavailable => PlaybackState::Unavailable,
        Dead::Silent => {
            running(&mut window, &out);
            out.sim.emit(BackendEvent::Lost);
            PlaybackState::Silent
        }
        Dead::Faulted => {
            running(&mut window, &out);
            out.sim.render_wrong_sample_type();
            PlaybackState::Faulted
        }
    };
    until(&mut window, "the output is down", |s| s.state == state);
    (window, out)
}

fn view_menu_title(window: &mut Window) -> Point {
    let strip = window.layout().strip;
    let mut left = strip.x;
    for title in ["File", "Edit", "Add"] {
        left += window.ui.text().layout(title, TEXT_13, None).width() + 2.0 * SPACE_3;
    }
    let cell = window.ui.text().layout("View", TEXT_13, None).width() + 2.0 * SPACE_3;
    Point::new(left + cell / 2.0, strip.y + strip.height / 2.0)
}

fn view_menu_rows() -> impl Iterator<Item = (&'static str, bool)> {
    let source = include_str!("../src/workbench/menus.rs");
    let (_, block) = source
        .split_once("const VIEW:")
        .expect("const VIEW in menus.rs");
    let (block, _) = block.split_once("];").expect("the end of const VIEW");
    block.split("row(").skip(1).map(|text| {
        let (_, text) = text.split_once('"').expect("a View menu row label");
        let (label, tail) = text
            .split_once('"')
            .expect("the end of a View menu row label");
        let tail = tail.trim_end_matches(|c: char| c == ',' || c == ')' || c.is_whitespace());
        let rule = match tail.rsplit(|c: char| !c.is_alphabetic()).next() {
            Some("true") => true,
            Some("false") => false,
            other => panic!("View menu row {label:?} has an invalid separator flag: {other:?}"),
        };
        (label, rule)
    })
}

fn panels(scene: &DrawScene) -> impl Iterator<Item = Rect> + '_ {
    scene.commands().iter().filter_map(|command| match command {
        Draw::Rect {
            rect,
            radius,
            color,
        } if *color == SURFACE_RAISED && *radius == RADIUS_PANEL => Some(*rect),
        _ => None,
    })
}

fn restart_row(before: &DrawScene, opened: &DrawScene) -> Point {
    let rows: Vec<_> = view_menu_rows().collect();
    let restart = rows
        .iter()
        .position(|(label, _)| *label == "Restart Audio Output")
        .expect("const VIEW in menus.rs must contain a Restart Audio Output row");
    let height_before = |count: usize| {
        let separators = rows[..count].iter().filter(|(_, rule)| *rule).count();
        count as f32 * MENU_ROW_HEIGHT + separators as f32 * MENU_SEPARATOR_HEIGHT
    };
    let height = height_before(rows.len() - 1) + MENU_ROW_HEIGHT;
    let before: Vec<_> = panels(before).collect();
    let popup = panels(opened)
        .find(|rect| !before.contains(rect))
        .expect("the opened View menu must draw a new popup panel");
    assert_eq!(
        popup.height, height,
        "drawn View menu height differs from const VIEW in menus.rs"
    );
    Point::new(
        popup.center().x,
        popup.y + height_before(restart) + MENU_ROW_HEIGHT / 2.0,
    )
}

fn click_events(at: Point) -> [Event; 2] {
    [
        Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at },
    ]
}

fn scene_in(window: &mut Window, events: &[Event]) -> DrawScene {
    window.now += FRAME;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, events)
}

fn open_view(window: &mut Window) -> Point {
    let title = view_menu_title(window);
    let before = scene_in(window, &[Event::PointerMoved(title)]);
    let _ = scene_in(window, &click_events(title));
    let opened = scene_in(window, &[]);
    restart_row(&before, &opened)
}

fn click_restart(window: &mut Window) {
    let row = open_view(window);
    window.click(row);
}

fn untouched(window: &mut Window) -> (u64, bool, bool, bool) {
    let studio = window.wb().studio();
    (
        studio.edits(),
        studio.is_dirty(),
        studio.can(AppAction::Undo),
        studio.can(AppAction::Redo),
    )
}

#[test]
fn a_dead_output_stays_dead_until_view_restart_audio_output_and_the_held_play_goes_on() {
    for how in [Dead::Unavailable, Dead::Silent, Dead::Faulted] {
        let (mut window, out) = dead_window(&format!("restart-{how:?}"), how);
        let down = status(&mut window);
        assert!(down.banner.is_some(), "{how:?} {down:?}");
        let before = untouched(&mut window);

        sent(&out);
        window.plain(Key::Space);
        assert_eq!(sent(&out), ["poll", "play"], "{how:?}");
        assert_eq!(status(&mut window).state, down.state, "{how:?}");

        out.clock.advance(5 * SECOND);
        for _ in 0..6 {
            window.tick();
            window.frame(&[]);
        }
        assert!(sent(&out).iter().all(|call| *call == "poll"), "{how:?}");
        assert_eq!(out.live.borrow().stats().restarts, 0, "{how:?}");
        assert_eq!(status(&mut window).state, down.state, "{how:?}");

        out.broken.set(false);
        sent(&out);
        click_restart(&mut window);
        assert_eq!(sent(&out), ["restart"], "{how:?}");
        assert_eq!(out.live.borrow().stats().restarts, 1, "{how:?}");
        let up = running(&mut window, &out);
        assert_eq!(up.banner, None, "{how:?}");
        assert_eq!(untouched(&mut window), before, "{how:?}");
        assert_eq!(
            window.wb().studio().recording_activity(),
            RecordingActivity::Idle
        );

        until(&mut window, "the held Play resumes", |s| {
            let _ = out.sim.render(256);
            s.playing
        });
        assert!(sent(&out).iter().all(|call| *call == "poll"), "{how:?}");

        window.plain(Key::Space);
        assert_eq!(sent(&out), ["poll", "stop"], "{how:?}");
        window.plain(Key::Space);
        assert_eq!(sent(&out), ["poll", "play"], "{how:?}");
        assert_eq!(untouched(&mut window), before, "{how:?}");
    }
}

#[test]
fn a_restart_that_still_cannot_open_the_device_says_why_and_never_reads_as_recovered() {
    let (mut window, out) = dead_window("restart-still-down", Dead::Unavailable);
    assert_eq!(status(&mut window).banner.as_deref(), Some(REASON));
    window.wb().take_events();
    out.clock.advance(2 * SECOND);
    sent(&out);
    click_restart(&mut window);
    assert_eq!(sent(&out), ["restart"]);
    assert_eq!(out.live.borrow().stats().restarts, 1);

    let mut events = Vec::new();
    let deadline = Instant::now() + WATCHDOG;
    let announced = |events: &[StudioEvent]| {
        events
            .iter()
            .any(|event| matches!(event, StudioEvent::Notice { text, .. } if text == REASON))
    };
    while !announced(&events) {
        window.poll();
        window.frame(&[]);
        events.extend(window.wb().take_events());
        assert!(Instant::now() < deadline, "the failure was not said again");
        thread::yield_now();
    }
    assert!(!events
        .iter()
        .any(|event| matches!(event, StudioEvent::AudioState(PlaybackState::Running))));
    let after = status(&mut window);
    assert_eq!(after.state, PlaybackState::Unavailable);
    assert_eq!(after.banner.as_deref(), Some(REASON));
    assert!(window.wb().toast_count() > 0);
    let note = window.wb().status_message();
    assert!(
        note.is_none() || note.as_deref() == Some(REASON),
        "{note:?}"
    );

    out.broken.set(false);
    out.clock.advance(2 * SECOND);
    click_restart(&mut window);
    let up = running(&mut window, &out);
    assert_eq!(up.banner, None);
    assert_eq!(out.live.borrow().stats().restarts, 2);
}

#[test]
fn pressing_restart_again_inside_the_second_makes_one_more_session_and_no_more() {
    let (mut window, out) = project_window("restart-repeat", DeviceSelector::Default, false);
    assert!(window.wb().studio().can_restart_audio());
    running(&mut window, &out);
    let opens = out.sim.opens().len();
    sent(&out);
    for _ in 0..3 {
        click_restart(&mut window);
    }
    assert_eq!(sent(&out), ["restart", "restart", "restart"]);
    assert_eq!(out.live.borrow().stats().restarts, 0);
    assert_eq!(out.sim.opens().len(), opens);

    out.clock.advance(SECOND);
    let deadline = Instant::now() + WATCHDOG;
    while out.live.borrow().stats().restarts == 0 {
        window.poll();
        window.frame(&[]);
        assert!(Instant::now() < deadline, "the waiting restart never ran");
        thread::yield_now();
    }
    running(&mut window, &out);
    out.clock.advance(3 * SECOND);
    for _ in 0..4 {
        window.tick();
        window.frame(&[]);
    }
    assert_eq!(out.live.borrow().stats().restarts, 1);
    assert_eq!(out.sim.opens().len(), opens + 1);
}

#[test]
fn the_same_menu_entry_works_by_mouse_and_by_keyboard_after_a_save_and_a_reopen() {
    let mut first = Window::new("restart-first");
    first.create_project("Again");
    first.audio_ready();
    let device = first.devices.last().expect("a device for the project");
    device.advance(SECOND);
    click_restart(&mut first);
    assert_eq!(device.live.borrow().stats().restarts, 1);
    first.key(Key::S, primary());
    first.settle();
    assert!(!first.wb().studio().is_dirty());
    let folder = path_in(&first, "Again");

    let mut second = Window::new("restart-second");
    second.wb().set_start_directory(folder);
    second.key(Key::O, primary());
    assert_eq!(second.wb().dialog(), Dialog::Chooser);
    second.plain(Key::Enter);
    second.settle();
    assert!(second.wb().studio().is_open());
    second.audio_ready();
    let reopened = second
        .devices
        .last()
        .expect("a device for the reopened project");
    reopened.advance(SECOND);
    open_view(&mut second);
    second.plain(Key::End);
    second.plain(Key::Enter);
    assert_eq!(reopened.live.borrow().stats().restarts, 1);
    assert_eq!(device.live.borrow().stats().restarts, 1);
}

#[test]
fn a_take_keeps_the_menu_entry_disabled_and_a_forced_call_is_refused_without_touching_the_take() {
    let mut rig = Rig::new();
    assert!(rig.wb().studio().can_restart_audio());
    rig.select(1);
    rig.click_record();
    assert!(matches!(rig.activity(), RecordingActivity::Active(_)));
    rig.open_start(882);
    assert!(matches!(
        rig.activity(),
        RecordingActivity::Active(status) if status.phase == RecordingPhase::Recording
    ));
    let opens = rig.output.opens().len();
    assert!(!rig.wb().studio().can_restart_audio());

    let row = open_view(&mut rig.window);
    rig.window.click(row);
    rig.window.plain(Key::Escape);
    assert!(matches!(rig.activity(), RecordingActivity::Active(_)));

    assert!(rig.wb().run_menu_item("View", "Restart Audio Output"));
    let said = rig.wb().status_message().expect("the refusal is shown");
    assert!(said.contains(NOT_RESTARTED), "{said}");
    rig.pump();
    assert!(matches!(
        rig.activity(),
        RecordingActivity::Active(status) if status.phase == RecordingPhase::Recording
    ));
    assert_eq!(rig.output.opens().len(), opens);

    rig.click_record();
    rig.finish_capture();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    let finished: Vec<_> = rig
        .wb()
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            StudioEvent::RecordingFinished { result, .. } => Some(result),
            _ => None,
        })
        .collect();
    assert!(
        matches!(finished.as_slice(), [Ok(_)]),
        "the take must end well: {finished:?}"
    );
    assert_eq!(rig.wb().project().clips().len(), 1);
    assert!(rig.wb().studio().can_restart_audio());
}

#[test]
fn a_restart_still_waiting_for_its_second_keeps_a_new_take_from_starting_until_it_has_run() {
    let mut rig = Rig::new();
    rig.select(1);
    click_restart(&mut rig.window);
    let output = rig.output.clone();
    let opens = output.opens().len();
    rig.click_record();
    assert!(rig.idle());
    assert_eq!(lock(&rig.input).starts, 0);
    assert_eq!(
        rig.wb().status_message().as_deref(),
        Some("Recording did not start: the playback clock is not ready for recording.")
    );
    assert_eq!(output.opens().len(), opens);

    rig.clock.set(2_000 * MS);
    rig.until(|window| {
        let running = window
            .wb()
            .studio()
            .audio()
            .is_some_and(|s| s.state == PlaybackState::Running && !s.compiling);
        running && output.opens().len() == opens + 1
    });
    rig.click_record();
    assert!(matches!(rig.activity(), RecordingActivity::Active(_)));
    rig.click_discard();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    rig.assert_nothing_kept();
}

const FRAME: f64 = 1.0 / 60.0;
const ANIMATION_WINDOW: f64 = 0.3;
const TURN_LIMIT: usize = 400_000;

type Chip = (PlaybackState, Option<u32>, Option<String>);

struct Drawn {
    at: f64,
    chip: Option<Chip>,
}

struct Polled {
    at: f64,
    wants: bool,
    chip: Option<Chip>,
}

fn chip(window: &mut Window) -> Option<Chip> {
    window
        .wb()
        .studio()
        .audio()
        .map(|status| (status.state, status.rate, status.banner.clone()))
}

struct EventLoop {
    started: Instant,
    t: f64,
    origin: f64,
    clock: Option<(Arc<ManualClock>, u64)>,
    next_frame: Instant,
    usable: bool,
    last_input: Option<f64>,
    dirty: bool,
    queued: Vec<Event>,
    wake: Option<f64>,
    turns: usize,
    polls: Vec<Polled>,
    frames: Vec<Drawn>,
    last_scene: Option<DrawScene>,
}

impl EventLoop {
    fn new(window: &Window) -> Self {
        let started = Instant::now();
        Self {
            started,
            t: window.now,
            origin: window.now,
            clock: None,
            next_frame: started,
            usable: true,
            last_input: None,
            dirty: false,
            queued: Vec::new(),
            wake: None,
            turns: 0,
            polls: Vec::new(),
            frames: Vec::new(),
            last_scene: None,
        }
    }

    fn follow(&mut self, clock: &Arc<ManualClock>) {
        self.origin = self.t;
        self.clock = Some((Arc::clone(clock), clock.now_ns()));
    }

    fn wanted(&self, window: &Window) -> bool {
        self.dirty
            || window.ui.needs_frame()
            || window.content.wants_frame()
            || self
                .last_input
                .is_some_and(|at| self.t - at < ANIMATION_WINDOW)
    }

    fn redraw(&mut self, window: &mut Window) {
        if !self.wanted(window) {
            return;
        }
        let shown = chip(window);
        let events = std::mem::take(&mut self.queued);
        self.last_scene = Some(
            window
                .content
                .frame(&mut window.ui, SIZE, 1.0, self.t, &events),
        );
        window.now = self.t;
        self.dirty = false;
        self.frames.push(Drawn {
            at: self.t,
            chip: shown,
        });
    }

    fn turn(&mut self, window: &mut Window) {
        if let Some((clock, base)) = &self.clock {
            clock.set(base + ((self.t - self.origin) * 1.0e9) as u64);
        }
        let polled = window.content.poll(self.t);
        let seen = chip(window);
        self.polls.push(Polled {
            at: self.t,
            wants: polled.wants_frame,
            chip: seen,
        });
        let wanted = self.wanted(window);
        let at = self.started + Duration::from_secs_f64(self.t);
        let polling = poll_instant(self.started, polled.wake_at);
        let pacing = pace(at, self.next_frame, wanted, self.usable, polling);
        self.next_frame = pacing.next_frame;
        if pacing.redraw {
            self.redraw(window);
        }
        self.wake = pacing
            .wake_at
            .map(|wake| wake.saturating_duration_since(self.started).as_secs_f64());
    }

    fn expose(&mut self, window: &mut Window) {
        self.usable = true;
        self.redraw(window);
        self.turn(window);
    }

    fn input(&mut self, window: &mut Window, events: Vec<Event>) {
        self.queued.extend(events);
        self.dirty = true;
        self.last_input = Some(self.t);
        self.turn(window);
    }

    fn run_until(&mut self, window: &mut Window, end: f64) {
        let deadline = Instant::now() + WATCHDOG;
        while let Some(wake) = self.wake.filter(|wake| *wake <= end) {
            self.t = wake.max(self.t);
            self.turns += 1;
            assert!(
                self.turns < TURN_LIMIT && Instant::now() < deadline,
                "the loop never came to rest"
            );
            self.turn(window);
            thread::yield_now();
        }
    }

    fn sleep(&mut self, window: &mut Window, seconds: f64) {
        let end = self.t + seconds;
        self.run_until(window, end);
        self.t = self.t.max(end);
    }

    fn move_pointer(&mut self, window: &mut Window, at: Point) {
        self.input(window, vec![Event::PointerMoved(at)]);
        self.t += FRAME;
    }

    fn press_pointer(&mut self, window: &mut Window, at: Point) {
        self.input(window, click_events(at).into());
        self.t += FRAME;
    }

    fn key(&mut self, window: &mut Window, key: Key) {
        let press = Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        };
        self.input(window, vec![press]);
    }

    fn restart_from_the_view_menu(&mut self, window: &mut Window) {
        let title = view_menu_title(window);
        self.move_pointer(window, title);
        let before = self.last_scene.take().expect("a frame before opening View");
        self.press_pointer(window, title);
        let opened = self.last_scene.as_ref().expect("a frame with View open");
        let row = restart_row(&before, opened);
        self.move_pointer(window, row);
        self.press_pointer(window, row);
    }
}

#[test]
fn a_restart_queued_inside_the_second_is_sent_when_it_falls_due_by_the_event_loop_alone() {
    let mut rig = Rig::new();
    rig.select(1);
    rig.until(|window| {
        let audio = window.wb().studio().audio();
        audio.is_some_and(|s| s.state == PlaybackState::Running && !s.compiling)
            && !window.content.wants_frame()
    });
    let output = rig.output.clone();
    let opens = output.opens().len();
    let mut lp = EventLoop::new(&rig.window);
    lp.turn(&mut rig.window);
    lp.run_until(&mut rig.window, lp.t + 60.0);
    assert_eq!(lp.wake, None, "the window starts at rest");

    lp.follow(&rig.clock);
    lp.restart_from_the_view_menu(&mut rig.window);
    assert_eq!(
        output.opens().len(),
        opens,
        "the restart waits for its second"
    );
    for _ in 0..14 {
        lp.sleep(&mut rig.window, 0.015);
        lp.key(&mut rig.window, Key::Home);
    }
    let quiet_from = lp.last_input.expect("an input") + ANIMATION_WINDOW;
    lp.sleep(&mut rig.window, quiet_from + 0.05 - lp.t);
    assert!(
        lp.wake.is_some(),
        "no wake-up is left for the restart that waits"
    );
    assert_eq!(output.opens().len(), opens, "it is not due yet");

    lp.run_until(&mut rig.window, lp.t + 600.0);
    assert_eq!(lp.wake, None, "the loop comes to rest again");
    assert_eq!(output.opens().len(), opens + 1, "sent once, when due");
    let sent = lp
        .polls
        .iter()
        .find(|poll| poll.at > quiet_from && poll.wants)
        .expect("the poll that sent the restart");
    let waited = lp
        .polls
        .iter()
        .filter(|poll| poll.at > quiet_from && poll.at < sent.at)
        .count();
    assert!(
        (1..=12).contains(&waited),
        "{waited} wake-ups waited for the restart"
    );
    let status = rig.wb().studio().audio().cloned().expect("a status");
    assert_eq!(
        (status.state, status.compiling, status.banner),
        (PlaybackState::Running, false, None)
    );

    rig.window.now = lp.t;
    rig.click_record();
    assert!(matches!(rig.activity(), RecordingActivity::Active(_)));
    rig.click_discard();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    rig.assert_nothing_kept();
}

struct Script {
    status: PlaybackStatus,
    starting: u32,
}

struct Scripted(Rc<RefCell<Script>>);

impl PlaybackPort for Scripted {
    fn play_from(&mut self, _tick: Tick) {}

    fn stop(&mut self) -> Tick {
        Tick(0)
    }

    fn seek(&mut self, _tick: Tick) {}

    fn set_loop(&mut self, _range: Option<LoopRange>) {}

    fn project_changed(&mut self, _project: &Project, _changes: &ChangeSet) {}

    fn poll(&mut self) {
        let mut script = self.0.borrow_mut();
        if script.starting > 0 {
            script.starting -= 1;
            if script.starting == 0 {
                script.status.state = PlaybackState::Running;
                script.status.rate = Some(RATE);
            }
        }
    }

    fn status(&mut self) -> PlaybackStatus {
        self.0.borrow().status.clone()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        [0.0; 2]
    }

    fn restart(&mut self) {
        let mut script = self.0.borrow_mut();
        script.status.state = PlaybackState::Starting;
        script.status.rate = None;
        script.starting = 6;
    }
}

fn scripted_window() -> (Window, Scene, Rc<RefCell<Script>>) {
    let scene = Scene::new("restart-script");
    save_atomic(&scene.project, project_file(&scene.dir)).unwrap();
    let mut studio = Studio::open_folder(&scene.dir, Services::headless()).unwrap();
    let status = PlaybackStatus {
        state: PlaybackState::Running,
        rate: Some(RATE),
        playing: false,
        position: Tick(0),
        compiling: false,
        deadline_misses: 0,
        late_callbacks: 0,
        max_callback_ns: 0,
        notices: Vec::new(),
        banner: None,
    };
    let script = Rc::new(RefCell::new(Script {
        status,
        starting: 0,
    }));
    studio.attach_playback(Box::new(Scripted(Rc::clone(&script))));
    let window = Window {
        content: Content::Workbench(Box::new(Workbench::from_studio(studio))),
        ui: Ui::new(TextSystem::bundled()),
        devices: Devices::default(),
        now: 0.0,
        temp: Temp::new("restart-script"),
        scale: 1.0,
    };
    (window, scene, script)
}

#[test]
fn the_last_change_of_the_audio_chip_after_two_adjacent_restarts_is_drawn_without_another_event() {
    let (mut window, _scene, _script) = scripted_window();
    window.frame(&[]);
    window.poll();
    window.frame(&[]);
    let mut lp = EventLoop::new(&window);
    lp.turn(&mut window);
    lp.run_until(&mut window, lp.t + 60.0);
    assert_eq!(lp.wake, None, "the window starts at rest");
    let finale: Chip = (PlaybackState::Running, Some(RATE), None);
    assert_eq!(chip(&mut window).as_ref(), Some(&finale));

    lp.restart_from_the_view_menu(&mut window);
    lp.sleep(&mut window, 0.1);
    lp.restart_from_the_view_menu(&mut window);
    lp.run_until(&mut window, lp.t + 60.0);
    assert_eq!(lp.wake, None, "the window comes to rest");
    assert_eq!(chip(&mut window).as_ref(), Some(&finale));
    assert_eq!(window.wb().toast_count(), 0);

    let polls = &lp.polls;
    let changed = (1..polls.len())
        .rev()
        .find(|&at| {
            polls[at].chip.as_ref() == Some(&finale) && polls[at - 1].chip.as_ref() != Some(&finale)
        })
        .expect("the poll that saw the output run again");
    let quiet_from = lp.last_input.expect("an input") + ANIMATION_WINDOW;
    assert!(
        polls[changed].at > quiet_from,
        "the change came inside the input's own frames"
    );
    assert!(polls[changed].wants, "the change asked for no frame");
    let after: Vec<&Drawn> = lp
        .frames
        .iter()
        .filter(|frame| frame.at >= polls[changed].at)
        .collect();
    assert_eq!(after.len(), 1, "one frame for one change");
    assert_eq!(after[0].chip.as_ref(), Some(&finale));
}

#[test]
fn a_chip_change_nothing_could_draw_is_kept_across_equal_polls_and_drawn_once_when_the_window_can_draw_again(
) {
    let (mut window, _scene, _script) = scripted_window();
    window.frame(&[]);
    window.poll();
    window.frame(&[]);
    let mut lp = EventLoop::new(&window);
    lp.turn(&mut window);
    lp.run_until(&mut window, lp.t + 60.0);
    assert_eq!(lp.wake, None, "the window starts at rest");
    let finale: Chip = (PlaybackState::Running, Some(RATE), None);
    let restart_at = lp.t;

    lp.restart_from_the_view_menu(&mut window);
    lp.sleep(&mut window, 0.3);
    assert!(
        lp.frames.iter().any(|frame| frame
            .chip
            .as_ref()
            .is_some_and(|chip| chip.0 == PlaybackState::Starting)),
        "the chip without a rate was drawn"
    );
    lp.usable = false;
    let (drawn, turns) = (lp.frames.len(), lp.turns);
    lp.run_until(&mut window, lp.t + 60.0);
    assert_eq!(lp.wake, None, "the loop rests while the window cannot draw");
    assert_eq!(lp.frames.len(), drawn, "nothing is drawn while it cannot");
    assert!(
        lp.turns - turns <= 40,
        "the loop turned {} times",
        lp.turns - turns
    );
    assert_eq!(chip(&mut window).as_ref(), Some(&finale));
    let equal = lp
        .polls
        .iter()
        .filter(|poll| poll.at > restart_at && poll.chip.as_ref() == Some(&finale))
        .count();
    assert!(equal >= 2, "{equal} polls read the new value");
    assert!(window.content.wants_frame(), "the change is still owed");

    let before = lp.frames.len();
    lp.expose(&mut window);
    lp.run_until(&mut window, lp.t + 60.0);
    assert_eq!(lp.wake, None, "the window rests once it has drawn");
    let after: Vec<&Drawn> = lp.frames[before..].iter().collect();
    assert_eq!(after.len(), 1, "one frame once it can draw");
    assert_eq!(after[0].chip.as_ref(), Some(&finale));
    assert!(!window.content.wants_frame());
}

#[test]
fn the_first_status_and_a_change_that_leaves_the_chip_text_alone_owe_no_frame() {
    let (mut window, _scene, script) = scripted_window();
    let first = window.content.poll(0.0);
    assert_eq!((first.wants_frame, first.wake_at), (false, None));
    window.frame(&[]);
    assert!(!window.content.wants_frame());

    script.borrow_mut().status.state = PlaybackState::Silent;
    let silent = window.content.poll(0.5);
    assert_eq!((silent.wants_frame, silent.wake_at), (false, None));
    assert!(!window.content.wants_frame());

    script.borrow_mut().status.rate = Some(96_000);
    assert!(window.content.poll(1.0).wants_frame);
    window.frame(&[]);
    assert!(!window.content.wants_frame());
    let later = window.content.poll(1.5);
    assert_eq!((later.wants_frame, later.wake_at), (false, None));
}
