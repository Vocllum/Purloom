#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use purloom_app::studio::{Services, Studio};
use purloom_app::ViewContext;
use purloom_app::{AppAction as A, Applied, PlaybackPort, PlaybackState, PlaybackStatus};
use purloom_core::{ChangeSet, ClipId, LoopRange, Project, Tick};
use purloom_ui::views::ArrangementAction as Act;

use crate::editor_common as ec;

pub const NOT_ATTACHED: &str = "audio playback is not attached";

#[derive(Debug, PartialEq)]
pub enum Call {
    Play(Tick),
    Stop,
    Seek(Tick),
    Loop(Option<LoopRange>),
    Changed(Project),
    Poll,
    Restart,
}

pub struct Shared {
    pub calls: Vec<Call>,
    pub reported: Vec<ChangeSet>,
    pub status: PlaybackStatus,
    pub stop_at: Tick,
    pub wants: bool,
    pub polled: bool,
    pub pending: bool,
}

#[derive(Clone)]
pub struct Handle(pub Rc<RefCell<Shared>>);

impl Handle {
    pub fn new() -> Self {
        let status = PlaybackStatus {
            state: PlaybackState::Running,
            rate: Some(48_000),
            buffer_frames: Some(512),
            muted: false,
            cpu_pct: 0.0,
            latency_ms: 0.0,
            playing: false,
            position: Tick(0),
            compiling: false,
            deadline_misses: 0,
            late_callbacks: 0,
            max_callback_ns: 0,
            notices: Vec::new(),
            banner: None,
        };
        let stop_at = Tick(0);
        let calls = Vec::new();
        let (wants, polled, pending) = (false, false, false);
        Self(Rc::new(RefCell::new(Shared {
            calls,
            reported: Vec::new(),
            status,
            stop_at,
            wants,
            polled,
            pending,
        })))
    }

    pub fn take(&self) -> Vec<Call> {
        std::mem::take(&mut self.0.borrow_mut().calls)
    }

    pub fn moves(&self) -> Vec<Call> {
        let mut calls = self.take();
        calls.retain(|call| *call != Call::Poll);
        calls
    }

    pub fn polls(&self) -> usize {
        let calls = self.take();
        calls.iter().filter(|call| **call == Call::Poll).count()
    }

    pub fn stop_at(&self, tick: i64) {
        self.0.borrow_mut().stop_at = Tick(tick);
    }

    pub fn edit(&self, change: impl FnOnce(&mut PlaybackStatus)) {
        change(&mut self.0.borrow_mut().status);
    }

    pub fn state(&self, state: PlaybackState) {
        self.edit(|status| status.state = state);
    }

    pub fn pending(&self, waits: bool) {
        self.0.borrow_mut().pending = waits;
    }
}

pub struct Recorder(pub Handle);

impl PlaybackPort for Recorder {
    fn play_from(&mut self, tick: Tick) {
        let mut shared = self.0 .0.borrow_mut();
        assert!(!shared.wants, "play_from while playing");
        shared.wants = true;
        shared.calls.push(Call::Play(tick));
        shared.status.playing = true;
        shared.status.position = tick;
    }

    fn stop(&mut self) -> Tick {
        let mut shared = self.0 .0.borrow_mut();
        assert!(shared.wants, "stop while stopped");
        shared.wants = false;
        shared.calls.push(Call::Stop);
        shared.status.playing = false;
        shared.status.position = shared.stop_at;
        shared.stop_at
    }

    fn seek(&mut self, tick: Tick) {
        let mut shared = self.0 .0.borrow_mut();
        shared.calls.push(Call::Seek(tick));
        shared.status.position = tick;
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.0 .0.borrow_mut().calls.push(Call::Loop(range));
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        let snapshot = project.snapshot();
        let mut shared = self.0 .0.borrow_mut();
        shared.calls.push(Call::Changed(snapshot));
        shared.reported.push(changes.clone());
    }

    fn poll(&mut self) {
        let mut shared = self.0 .0.borrow_mut();
        shared.polled = true;
        shared.calls.push(Call::Poll);
    }

    fn status(&mut self) -> PlaybackStatus {
        let mut shared = self.0 .0.borrow_mut();
        assert!(shared.polled, "status read before the poll of its pull");
        shared.polled = false;
        let notices = std::mem::take(&mut shared.status.notices);
        PlaybackStatus {
            notices,
            ..shared.status.clone()
        }
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        [0.25, 0.5]
    }

    fn restart(&mut self) {
        self.0 .0.borrow_mut().calls.push(Call::Restart);
    }

    fn restart_pending(&self) -> bool {
        self.0 .0.borrow().pending
    }
}

pub fn scene() -> Project {
    let (mut project, asset, tracks) = ec::project(48_000, 480_000, 2);
    ec::clip_at(&mut project, tracks[0], asset, [960, 0, 24_000]);
    ec::clip_at(&mut project, tracks[1], asset, [1_920, 0, 12_000]);
    project
}

pub fn open(services: Services) -> Studio {
    Studio::from_project(scene(), BTreeMap::new(), "folder".into(), services)
}

pub fn attached() -> (Studio, Handle) {
    let (mut studio, handle) = (open(Services::headless()), Handle::new());
    studio.attach_playback(Box::new(Recorder(handle.clone())));
    handle.take();
    (studio, handle)
}

pub fn ctx() -> ViewContext {
    ec::Rig::new(Project::new()).ctx
}

pub fn act(studio: &mut Studio, action: Act) -> Applied {
    studio.apply(action, ctx())
}

pub fn key(studio: &mut Studio, action: A) -> Applied {
    studio.perform(action, ctx())
}

pub fn clip(studio: &Studio, index: usize) -> ClipId {
    *studio.project().clips().keys().nth(index).unwrap()
}
