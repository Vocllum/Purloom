mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Instant;

use lifecycle_support::Temp;
use purloom_app::lifecycle::Choice;
use purloom_app::{open_content, Content, Dialog, WindowArgs, Workbench};
use purloom_ui::{Event, Key, TextSystem, Ui};
use studio_e2e_support::device::Devices;
use window_rig::{path_in, primary, Window, SIZE, WATCHDOG};

const FRAME: f64 = 1.0 / 60.0;
const GIVE_UP_AFTER: f64 = 120.0;
const REST_CHECKS: [f64; 3] = [1.0, 4.0, 10.0];

struct Frames {
    content: Content,
    ui: Ui,
    t: f64,
}

impl Frames {
    fn over(content: Content) -> Self {
        Self {
            content,
            ui: Ui::new(TextSystem::bundled()),
            t: 0.0,
        }
    }

    fn from_window(window: Window) -> (Self, Temp, Devices) {
        let Window {
            content,
            ui,
            devices,
            now,
            temp,
            ..
        } = window;
        (
            Self {
                content,
                ui,
                t: now,
            },
            temp,
            devices,
        )
    }

    fn workbench(&mut self) -> &mut Workbench {
        match &mut self.content {
            Content::Workbench(workbench) => workbench,
            Content::DeviceChain(_) => panic!("expected the workbench"),
        }
    }

    fn wanted(&self) -> bool {
        self.content.wants_frame() || self.ui.needs_frame()
    }

    fn turn(&mut self) {
        self.t += FRAME;
        self.content.poll(self.t);
        if self.wanted() {
            self.draw();
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&mut Workbench) -> bool) {
        let deadline = Instant::now() + WATCHDOG;
        while !done(self.workbench()) {
            self.turn();
            assert!(Instant::now() < deadline, "{what}");
            thread::yield_now();
        }
    }

    fn asks_until_done(&mut self) {
        let deadline = Instant::now() + WATCHDOG;
        let give_up = self.t + GIVE_UP_AFTER;
        loop {
            self.t += FRAME;
            self.content.poll(self.t);
            if !self.wanted() {
                return;
            }
            self.draw();
            assert!(
                Instant::now() < deadline && self.t < give_up,
                "the window never stopped asking for frames: {}",
                self.reasons()
            );
            thread::yield_now();
        }
    }

    fn reasons(&mut self) -> String {
        let (ui, content) = (self.ui.needs_frame(), self.content.wants_frame());
        let workbench = self.workbench();
        format!(
            "content {content} ui {ui} opening_job {} toasts {} waveforms {}",
            workbench.studio().jobs().opening,
            workbench.toast_count(),
            workbench.pending_waveforms()
        )
    }

    fn draw(&mut self) {
        self.content.frame(&mut self.ui, SIZE, 1.0, self.t, &[]);
    }

    fn rests(&mut self) {
        self.asks_until_done();
        let mut owed = 0;
        for (index, after) in REST_CHECKS.into_iter().enumerate() {
            self.t += after;
            let mut polled = self.content.poll(self.t);
            while self.wanted() {
                self.draw();
                owed += 1;
                assert!(
                    owed <= 1,
                    "more than one frame owed at rest: {}",
                    self.reasons()
                );
                polled = self.content.poll(self.t);
            }
            assert!(!polled.wants_frame, "Content::poll wants a frame at rest");
            assert!(
                polled.wake_at.is_none_or(|at| at > self.t),
                "Content::poll has an overdue wake at rest"
            );
            if index + 1 == REST_CHECKS.len() {
                assert_eq!(polled.wake_at, None, "Content::poll wakes at rest");
            }
        }
        assert!(!self.workbench().studio().jobs().opening);
    }
}

fn stored(tag: &str) -> (Window, PathBuf) {
    let mut window = Window::new(tag);
    window.create_project("Song");
    window.import_three();
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
    let folder = path_in(&window, "Song");
    (window, folder)
}

fn command_line(folder: &Path) -> WindowArgs {
    WindowArgs {
        folder: Some(folder.to_path_buf()),
        device_chain: false,
        frames: None,
        exit: false,
    }
}

fn open_through_the_chooser(window: &mut Window, folder: &Path) {
    window.key(Key::O, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(folder.parent().unwrap());
    window.chooser_row(0);
    window.chooser_confirm();
}

#[test]
fn a_window_that_opened_nothing_is_at_rest() {
    let (mut frames, _temp, _devices) = Frames::from_window(Window::new("idle-blank"));
    frames.rests();
    assert!(!frames.workbench().studio().is_open());
}

#[test]
fn a_project_named_on_the_command_line_opens_in_the_background_and_the_window_then_rests() {
    let (_keep, folder) = stored("idle-command-line");
    let mut frames = Frames::over(open_content(&command_line(&folder)).unwrap());
    assert!(!frames.workbench().studio().is_open());
    assert!(frames.workbench().studio().jobs().opening);
    assert!(frames.content.wants_frame());

    frames.until("the project never opened", |workbench| {
        workbench.studio().is_open()
    });
    let opened = frames.workbench().studio().folder().map(Path::to_path_buf);
    assert_eq!(opened.as_deref(), Some(folder.as_path()));
    frames.rests();
}

#[test]
fn a_project_that_cannot_be_opened_is_reported_over_the_start_page_and_the_window_then_rests() {
    let keep = Temp::new("idle-broken");
    let broken = keep.join("Broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("project.purloom"), b"this is not a project").unwrap();
    let mut frames = Frames::over(open_content(&command_line(&broken)).unwrap());
    assert!(frames.workbench().studio().jobs().opening);

    frames.until("the failed open never finished", |workbench| {
        !workbench.studio().jobs().opening
    });
    assert!(!frames.workbench().studio().is_open());
    assert!(frames.workbench().toast_count() > 0, "the failure is shown");
    assert!(frames.content.wants_frame());
    frames.rests();
    assert!(!frames.workbench().studio().is_open());
    assert_eq!(frames.workbench().toast_count(), 0);
}

#[test]
fn a_project_opened_from_the_start_page_leaves_the_window_at_rest() {
    let (_keep, folder) = stored("idle-chooser");
    let mut window = Window::new("idle-chooser-window");
    assert!(!window.wb().studio().is_open());
    open_through_the_chooser(&mut window, &folder);
    let (mut frames, _temp, _devices) = Frames::from_window(window);
    frames.until("the project never opened", |workbench| {
        workbench.studio().is_open()
    });
    assert_eq!(frames.workbench().dialog(), Dialog::None);
    assert_eq!(frames.workbench().studio().folder(), Some(folder.as_path()));
    frames.rests();
}

#[test]
fn a_dropped_project_folder_replaces_the_start_page_and_leaves_the_window_at_rest() {
    let (_keep, folder) = stored("idle-dropped-source");
    let mut window = Window::new("idle-dropped");
    window.frame(&[Event::FilesDropped(vec![folder.clone()])]);
    let (mut frames, _temp, _devices) = Frames::from_window(window);
    frames.until("the project never opened", |workbench| {
        workbench.studio().is_open()
    });
    assert_eq!(frames.workbench().studio().folder(), Some(folder.as_path()));
    frames.rests();
}

#[test]
fn an_open_the_user_cancels_at_the_unsaved_question_leaves_the_window_at_rest() {
    let (_keep, other) = stored("idle-cancel-source");
    let mut window = Window::new("idle-cancel");
    window.create_project("Mine");
    window.import_three();
    let mine = path_in(&window, "Mine");
    assert!(window.wb().studio().is_dirty());

    window.wb().open_in_background(other);
    assert_eq!(window.wb().dialog(), Dialog::Question);
    let (mut frames, _temp, _devices) = Frames::from_window(window);
    frames.workbench().answer(Choice::Cancel);
    frames.until("the question never closed", |workbench| {
        workbench.dialog() == Dialog::None
    });
    frames.rests();
    assert_eq!(frames.workbench().studio().folder(), Some(mine.as_path()));
    assert!(frames.workbench().studio().is_dirty());
}

#[test]
fn an_open_after_discarding_unsaved_work_leaves_the_window_at_rest() {
    let (_keep, other) = stored("idle-discard-source");
    let mut window = Window::new("idle-discard");
    window.create_project("Mine");
    window.import_three();
    assert!(window.wb().studio().is_dirty());

    window.wb().open_in_background(other.clone());
    assert_eq!(window.wb().dialog(), Dialog::Question);
    let (mut frames, _temp, _devices) = Frames::from_window(window);
    frames.workbench().answer(Choice::Discard);
    frames.until("the other project never opened", |workbench| {
        workbench.studio().folder() == Some(other.as_path()) && workbench.studio().is_open()
    });
    frames.rests();
    assert!(!frames.workbench().studio().is_dirty());
}

#[test]
fn an_open_refused_while_another_one_runs_leaves_the_window_at_rest_once_the_first_is_open() {
    let (_first_keep, first) = stored("idle-busy-first");
    let (_second_keep, second) = stored("idle-busy-second");
    let mut frames = Frames::over(Content::Workbench(Box::new(Workbench::blank(
        purloom_app::studio::Services::headless(),
    ))));
    frames.workbench().open_in_background(first.clone());
    frames.workbench().open_in_background(second);
    frames.until("the first project never opened", |workbench| {
        workbench.studio().is_open()
    });
    assert_eq!(frames.workbench().studio().folder(), Some(first.as_path()));
    frames.rests();
}

#[test]
fn a_status_note_that_runs_out_costs_exactly_one_frame_and_the_window_rests_again() {
    let keep = Temp::new("idle-note");
    let broken = keep.join("Broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("project.purloom"), b"this is not a project").unwrap();
    let mut frames = Frames::over(open_content(&command_line(&broken)).unwrap());
    frames.until("the failed open never finished", |workbench| {
        !workbench.studio().jobs().opening
    });
    frames.asks_until_done();

    let polled = frames.content.poll(frames.t);
    let deadline = polled
        .wake_at
        .expect("a wake is scheduled for the note to run out");
    assert!(deadline > frames.t && !frames.wanted());
    frames.t = deadline - 1.0e-3;
    frames.content.poll(frames.t);
    assert!(!frames.wanted(), "a frame is owed before the note runs out");
    frames.t = deadline;
    frames.content.poll(frames.t);
    assert!(
        frames.wanted(),
        "no frame is owed once the note has run out"
    );
    frames.draw();
    let polled = frames.content.poll(frames.t);
    assert!(!frames.wanted() && polled.wake_at.is_none());
}
