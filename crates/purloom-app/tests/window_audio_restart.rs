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
use std::time::Instant;

use playback_sim::sim::{lock, Log, Sim};
use playback_sim::{MS, SECOND};
use purloom_app::studio::{PlaybackFactory, RecordingActivity, RecordingPhase, StudioEvent};
use purloom_app::{
    AppAction, BackendEvent, DeviceSelector, Dialog, LiveConfig, LivePlayback, PlaybackPort,
    PlaybackState, PlaybackStatus,
};
use purloom_core::{ChangeSet, LoopRange, Project, Tick};
use purloom_engine::ManualClock;
use purloom_gfx::Point;
use purloom_ui::theme::{MENU_ROW_HEIGHT, MENU_SEPARATOR_HEIGHT, SPACE_3, TEXT_13};
use purloom_ui::Key;
use record_rig::Rig;
use studio_e2e_support::device::Devices;
use window_rig::{path_in, primary, Window, WATCHDOG};

const RATE: u32 = 48_000;
const REASON: &str = "the sound card was unplugged";
const NOT_RESTARTED: &str = "not restarted";
const RESTART_TOP: f32 = 10.0 * MENU_ROW_HEIGHT + 4.0 * MENU_SEPARATOR_HEIGHT;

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

fn open_view(window: &mut Window) -> Point {
    let strip = window.layout().strip;
    let mut left = strip.x;
    for title in ["File", "Edit", "Add"] {
        left += window.ui.text().layout(title, TEXT_13, None).width() + 2.0 * SPACE_3;
    }
    let cell = window.ui.text().layout("View", TEXT_13, None).width() + 2.0 * SPACE_3;
    let title = Point::new(left + cell / 2.0, strip.y + strip.height / 2.0);
    window.click(title);
    Point::new(
        title.x,
        strip.bottom() + RESTART_TOP + MENU_ROW_HEIGHT / 2.0,
    )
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
