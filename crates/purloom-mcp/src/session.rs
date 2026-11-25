use std::path::PathBuf;

use purloom_app::studio::{Services, Studio};
use purloom_app::Workbench;
use purloom_core::{
    save_to_string, ClipId, Command, History, ModuleKind, NewNote, Project, Tick, TrackId,
    SUITE_KIND,
};
use purloom_engine::factory_def;
use serde_json::{json, Value};

pub(crate) struct Session {
    studio: Studio,
    revision: u64,
}

pub(crate) fn headless() -> Services {
    Services::headless()
}

impl Session {
    pub(crate) fn sample(revision: u64, services: fn() -> Services) -> Self {
        Self {
            studio: studio(sample(), services),
            revision,
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn project(&self) -> &Project {
        self.studio.project()
    }

    pub(crate) fn inspect(&self) -> Value {
        let history = self.studio.history();
        json!({
            "revision": self.revision,
            "project_json": save_to_string(self.project()),
            "edits": self.studio.edits(),
            "history": { "undo": history.undo_len(), "redo": history.redo_len(), "dirty": history.is_dirty() }
        })
    }
}

fn studio(project: Project, services: fn() -> Services) -> Studio {
    Studio::from_project(project, Default::default(), PathBuf::new(), services())
}

pub(crate) fn snapshot_workbench(project: Project, services: fn() -> Services) -> Workbench {
    Workbench::from_studio(studio(project, services))
}

pub(crate) fn sample() -> Project {
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(project.next_id());
    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "Sample synth".into(),
            },
        )
        .unwrap();
    let definition = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    history
        .do_(
            &mut project,
            Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: definition.suite_version,
                params: Default::default(),
                inner: definition.suite,
            },
        )
        .unwrap();
    let clip = ClipId(project.next_id());
    history
        .do_(
            &mut project,
            Command::AddNoteClip {
                track,
                start: Tick(0),
                length: Tick(960),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(480),
                    key: 60,
                    velocity: 100,
                }],
            },
        )
        .unwrap();
    project
}
