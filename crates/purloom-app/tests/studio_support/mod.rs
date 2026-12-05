#![allow(dead_code)]

use std::path::{Path, PathBuf};

use purloom_app::lifecycle::{
    AssetNotice, Choice, Done, Generation as G, ImportOutcome, Intent, Opened,
};
use purloom_app::studio::{Act, Input, Question, RecoveryProbe, Replacement, Request};
use purloom_audio_io::{ImportedWav, PyramidBuilder};
use purloom_core::{AssetId, AssetStatus, Project};

pub const SAVE_FAILED: &str = "cannot save";
pub const OPEN_FAILED: &str = "cannot open";
pub const CREATE_FAILED: &str = "cannot create";
pub const NO_PROJECT: &str = "no project is open";
pub const SAVE_RUNNING: &str = "the project is already being saved";
pub const BUSY: &str = "another project operation is in progress";
pub const CHANGED: &str = "the project changed while it was being saved";

fn path(name: &str) -> PathBuf {
    PathBuf::from(name)
}

fn files(count: usize) -> Vec<PathBuf> {
    (0..count).map(|n| path(&format!("f{n}.wav"))).collect()
}

fn wav(source: &Path) -> ImportedWav {
    let mut pyramid = PyramidBuilder::new(1);
    pyramid.push(&[0.5, -0.25]);
    ImportedWav {
        rel_path: format!("media/{}", source.display()),
        content_hash: format!("hash-{}", source.display()),
        channels: 1,
        sample_rate: 48_000,
        frames: 2,
        pyramid: pyramid.finish(),
        existing: None,
    }
}

fn outcomes(count: usize) -> Vec<ImportOutcome> {
    files(count)
        .into_iter()
        .enumerate()
        .map(|(n, source)| ImportOutcome {
            result: if n % 2 == 0 {
                Err(format!("{}: unreadable", source.display()))
            } else {
                Ok(wav(&source))
            },
            source,
        })
        .collect()
}

pub fn wav_outcome(source: &str, content: &str) -> ImportOutcome {
    ImportOutcome {
        source: path(source),
        result: Ok(wav(&path(content))),
    }
}

pub fn project_in(folder: &str) -> Opened {
    let mut project = Project::new();
    project.add_track("drums").unwrap();
    Opened {
        folder: path(folder),
        project,
        statuses: vec![AssetNotice {
            id: AssetId(1),
            status: AssetStatus::Missing,
        }],
        recovery: RecoveryProbe::None,
    }
}

fn request(request: Request, dirty: bool) -> Input {
    Input::Request { request, dirty }
}

pub fn new_in(folder: &str, dirty: bool) -> Input {
    request(
        Request::New {
            folder: path(folder),
        },
        dirty,
    )
}

pub fn open_in(folder: &str, dirty: bool) -> Input {
    request(
        Request::Open {
            folder: path(folder),
        },
        dirty,
    )
}

pub fn close(dirty: bool) -> Input {
    request(Request::Close, dirty)
}

pub fn save_with(dirty: bool) -> Input {
    request(Request::Save, dirty)
}

pub fn save() -> Input {
    save_with(true)
}

pub fn import_with(count: usize, dirty: bool) -> Input {
    request(
        Request::Import {
            files: files(count),
        },
        dirty,
    )
}

pub fn import(count: usize) -> Input {
    import_with(count, true)
}

pub fn answer(choice: Choice) -> Input {
    Input::Answer(choice)
}

pub fn edited() -> Input {
    Input::Edited
}

fn outcome(ok: bool, failure: &str) -> Result<(), String> {
    ok.then_some(()).ok_or_else(|| failure.to_owned())
}

pub fn saved(generation: u64, edits: u64, ok: bool) -> Input {
    Input::Done(Done::Saved {
        generation: G(generation),
        edits,
        result: outcome(ok, SAVE_FAILED),
    })
}

pub fn opened(generation: u64, folder: &str, ok: bool) -> Input {
    Input::Done(Done::Opened {
        generation: G(generation),
        result: outcome(ok, OPEN_FAILED).map(|()| project_in(folder)),
    })
}

pub fn imported(generation: u64, folder: &str, count: usize) -> Input {
    Input::Done(Done::Imported {
        destination: Default::default(),
        generation: G(generation),
        folder: path(folder),
        outcomes: outcomes(count),
    })
}

pub fn created(ok: bool) -> Input {
    Input::Created(outcome(ok, CREATE_FAILED))
}

pub fn nothing() -> Vec<Act> {
    Vec::new()
}

pub fn notice(text: &str) -> Act {
    Act::Notice(text.to_owned())
}

pub fn ask(then: Intent) -> Act {
    Act::Ask(Question::SaveChanges { then })
}

pub fn submit_save(generation: u64, edits: u64, then: Option<Intent>) -> Act {
    Act::SubmitSave {
        generation: G(generation),
        edits,
        then,
    }
}

pub fn submit_open(generation: u64, folder: &str) -> Act {
    Act::SubmitOpen {
        generation: G(generation),
        folder: path(folder),
    }
}

pub fn submit_import(generation: u64, count: usize) -> Act {
    Act::SubmitImport {
        destination: Default::default(),
        generation: G(generation),
        files: files(count),
    }
}

pub fn commit_import(folder: &str, count: usize) -> Act {
    Act::CommitImport {
        destination: Default::default(),
        outcomes: outcomes(count),
        folder: path(folder),
    }
}

pub fn create(folder: &str) -> Act {
    Act::CreateProject {
        folder: path(folder),
    }
}

pub fn replace_created(folder: &str) -> Act {
    Act::Replace(Replacement::Created {
        folder: path(folder),
    })
}

pub fn replace_opened(folder: &str) -> Act {
    Act::Replace(Replacement::Opened(project_in(folder)))
}
