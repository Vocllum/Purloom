use std::path::PathBuf;

use crate::lifecycle::{
    should_mark_saved, Choice, Done, Generation, Guard, ImportDestination, ImportOutcome, Intent,
    Opened, Step,
};

const NO_PROJECT: &str = "no project is open";
const SAVE_RUNNING: &str = "the project is already being saved";
pub(super) const BUSY: &str = "another project operation is in progress";
const CHANGED_WHILE_SAVING: &str = "the project changed while it was being saved";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    New { folder: PathBuf },
    Open { folder: PathBuf },
    Save,
    Import { files: Vec<PathBuf> },
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    SaveChanges { then: Intent },
}

#[derive(Debug)]
pub enum Input {
    Request {
        request: Request,
        /// `Studio::is_dirty()` at the moment of the request.
        dirty: bool,
    },
    ImportTo {
        destination: ImportDestination,
        files: Vec<PathBuf>,
    },
    Answer(Choice),
    /// Every document change: each editor outcome with `changed`, undo, redo and an import commit.
    Edited,
    Done(Done),
    Created(Result<(), String>),
}

#[derive(Debug, PartialEq)]
pub enum Replacement {
    Created { folder: PathBuf },
    Opened(Opened),
}

#[derive(Debug, PartialEq)]
pub enum Act {
    CreateProject {
        folder: PathBuf,
    },
    SubmitSave {
        generation: Generation,
        edits: u64,
        then: Option<Intent>,
    },
    SubmitOpen {
        generation: Generation,
        folder: PathBuf,
    },
    SubmitImport {
        generation: Generation,
        destination: ImportDestination,
        files: Vec<PathBuf>,
    },
    CommitImport {
        destination: ImportDestination,
        outcomes: Vec<ImportOutcome>,
        folder: PathBuf,
    },
    MarkSaved,
    Replace(Replacement),
    Ask(Question),
    Exit,
    Notice(String),
}

impl PartialEq for Opened {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            folder,
            project,
            statuses,
            recovery,
        } = self;
        *folder == other.folder
            && *project == other.project
            && *statuses == other.statuses
            && *recovery == other.recovery
    }
}

impl PartialEq for ImportOutcome {
    fn eq(&self, other: &Self) -> bool {
        let Self { source, result } = self;
        *source == other.source && *result == other.result
    }
}

#[derive(Debug)]
enum Pending {
    New(PathBuf),
    Open(PathBuf),
    Close,
}

impl Pending {
    fn intent(&self) -> Intent {
        match self {
            Self::New(_) => Intent::New,
            Self::Open(_) => Intent::Open,
            Self::Close => Intent::Close,
        }
    }
}

#[derive(Debug, PartialEq)]
enum Replacing {
    Creating(PathBuf),
    Opening(Generation),
}

#[derive(Debug, Default)]
pub struct Lifecycle {
    guard: Guard,
    open: bool,
    exited: bool,
    generation: Generation,
    edits: u64,
    saving: Option<u64>,
    imports: u32,
    replacing: Option<Replacing>,
    pending: Option<Pending>,
}

fn notice(text: impl Into<String>) -> Act {
    Act::Notice(text.into())
}

impl Lifecycle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_project() -> Self {
        Self {
            open: true,
            ..Self::default()
        }
    }

    pub fn generation(&self) -> Generation {
        self.generation
    }

    pub fn edits(&self) -> u64 {
        self.edits
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn busy(&self) -> bool {
        self.saving.is_some() || self.replacing.is_some() || self.imports > 0 || self.guard.busy()
    }

    pub(super) fn replacing_or_closing(&self) -> bool {
        self.replacing.is_some() || self.guard.busy()
    }

    pub fn question(&self) -> Option<Question> {
        let pending = self.pending.as_ref()?;
        self.saving.is_none().then(|| Question::SaveChanges {
            then: pending.intent(),
        })
    }

    pub fn step(&mut self, input: Input) -> Vec<Act> {
        if self.exited {
            return Vec::new();
        }
        match input {
            Input::Request { request, dirty } => self.request(request, dirty),
            Input::ImportTo { destination, files } => self.import(destination, files),
            Input::Answer(choice) => self.answer(choice),
            Input::Edited => {
                self.edits = self.edits.saturating_add(1);
                Vec::new()
            }
            Input::Done(done) => self.done(done),
            Input::Created(result) => self.created(result),
        }
    }

    fn request(&mut self, request: Request, dirty: bool) -> Vec<Act> {
        match request {
            Request::Save => self.save(),
            Request::Import { files } => self.import(ImportDestination::Arrangement, files),
            Request::New { folder } => self.begin(Pending::New(folder), dirty),
            Request::Open { folder } => self.begin(Pending::Open(folder), dirty),
            Request::Close => self.begin(Pending::Close, dirty),
        }
    }

    fn save(&mut self) -> Vec<Act> {
        if !self.open {
            return vec![notice(NO_PROJECT)];
        }
        if self.saving.is_some() {
            return vec![notice(SAVE_RUNNING)];
        }
        if self.guard.busy() || self.replacing.is_some() {
            return vec![notice(BUSY)];
        }
        self.saving = Some(self.edits);
        vec![Act::SubmitSave {
            generation: self.generation,
            edits: self.edits,
            then: None,
        }]
    }

    fn import(&mut self, destination: ImportDestination, files: Vec<PathBuf>) -> Vec<Act> {
        if !self.open {
            return vec![notice(NO_PROJECT)];
        }
        if files.is_empty() {
            return Vec::new();
        }
        if self.replacing.is_some() {
            return vec![notice(BUSY)];
        }
        self.imports = self.imports.saturating_add(1);
        vec![Act::SubmitImport {
            generation: self.generation,
            destination,
            files,
        }]
    }

    fn begin(&mut self, pending: Pending, dirty: bool) -> Vec<Act> {
        if self.replacing.is_some() || self.saving.is_some() || self.guard.busy() {
            return vec![notice(BUSY)];
        }
        match self.guard.request(pending.intent(), dirty && self.open) {
            Step::Run(_) => self.perform(pending),
            Step::Ask(then) => {
                self.pending = Some(pending);
                vec![Act::Ask(Question::SaveChanges { then })]
            }
            Step::Save { .. } | Step::Nothing => Vec::new(),
        }
    }

    fn answer(&mut self, choice: Choice) -> Vec<Act> {
        let asking = self.question().is_some();
        match self.guard.answer(choice) {
            Step::Run(_) => match self.pending.take() {
                Some(pending) => self.perform(pending),
                None => Vec::new(),
            },
            Step::Save { then } => {
                self.saving = Some(self.edits);
                vec![Act::SubmitSave {
                    generation: self.generation,
                    edits: self.edits,
                    then: Some(then),
                }]
            }
            Step::Ask(_) | Step::Nothing => {
                if asking {
                    self.pending = None;
                }
                Vec::new()
            }
        }
    }

    fn perform(&mut self, pending: Pending) -> Vec<Act> {
        match pending {
            Pending::New(folder) => {
                self.replacing = Some(Replacing::Creating(folder.clone()));
                vec![Act::CreateProject { folder }]
            }
            Pending::Open(folder) => {
                let generation = self.generation.next();
                self.replacing = Some(Replacing::Opening(generation));
                vec![Act::SubmitOpen { generation, folder }]
            }
            Pending::Close => {
                *self = Self {
                    generation: self.generation,
                    edits: self.edits,
                    exited: true,
                    ..Self::default()
                };
                vec![Act::Exit]
            }
        }
    }

    fn done(&mut self, done: Done) -> Vec<Act> {
        match done {
            Done::Saved {
                generation,
                edits,
                result,
            } => {
                let ours = generation == self.generation
                    && self.saving.take_if(|saving| *saving == edits).is_some();
                if ours {
                    self.saved(edits, result)
                } else {
                    Vec::new()
                }
            }
            Done::Opened { generation, result } => {
                let ours = Replacing::Opening(generation);
                if self
                    .replacing
                    .take_if(|replacing| *replacing == ours)
                    .is_none()
                {
                    return Vec::new();
                }
                match result {
                    Ok(opened) => {
                        self.replace(generation);
                        vec![Act::Replace(Replacement::Opened(opened))]
                    }
                    Err(text) => vec![notice(text)],
                }
            }
            Done::Imported {
                generation,
                destination,
                folder,
                outcomes,
            } => {
                if generation != self.generation || self.imports == 0 {
                    return Vec::new();
                }
                self.imports -= 1;
                vec![Act::CommitImport {
                    destination,
                    outcomes,
                    folder,
                }]
            }
            Done::SuiteSaved { .. }
            | Done::SuiteLoaded { .. }
            | Done::Checkpointed { .. }
            | Done::Probed { .. }
            | Done::RecoveryCleared { .. } => Vec::new(),
        }
    }

    fn saved(&mut self, edits: u64, result: Result<(), String>) -> Vec<Act> {
        let failed = result.is_err();
        let unchanged = should_mark_saved(self.edits, edits, !failed);
        let mut acts = match result {
            Ok(()) if unchanged => vec![Act::MarkSaved],
            Ok(()) => Vec::new(),
            Err(text) => vec![notice(text)],
        };
        let step = self.guard.saved(unchanged);
        match (self.pending.take(), step) {
            (Some(pending), Step::Run(_)) => acts.extend(self.perform(pending)),
            (Some(_), _) if !failed => acts.push(notice(CHANGED_WHILE_SAVING)),
            _ => {}
        }
        acts
    }

    fn created(&mut self, result: Result<(), String>) -> Vec<Act> {
        let creating = self
            .replacing
            .take_if(|replacing| matches!(replacing, Replacing::Creating(_)));
        let Some(Replacing::Creating(folder)) = creating else {
            return Vec::new();
        };
        match result {
            Ok(()) => {
                self.replace(self.generation.next());
                vec![Act::Replace(Replacement::Created { folder })]
            }
            Err(text) => vec![notice(text)],
        }
    }

    fn replace(&mut self, generation: Generation) {
        self.open = true;
        self.generation = generation;
        self.edits = 0;
        self.imports = 0;
    }

    pub(super) fn replace_open(&mut self) {
        self.open = true;
        self.exited = false;
        self.generation = self.generation.next();
        self.edits = 0;
        self.imports = 0;
        self.saving = None;
        self.replacing = None;
        self.pending = None;
        self.guard = Guard::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near_the_limit(edits: u64, imports: u32) -> Lifecycle {
        Lifecycle {
            edits,
            imports,
            ..Lifecycle::with_project()
        }
    }

    fn files() -> Vec<PathBuf> {
        vec![PathBuf::from("a.wav")]
    }

    #[test]
    fn the_edit_counter_stops_at_the_limit() {
        let mut lifecycle = near_the_limit(u64::MAX - 1, 0);
        for _ in 0..2 {
            assert!(lifecycle.step(Input::Edited).is_empty());
            assert_eq!(lifecycle.edits(), u64::MAX);
        }
    }

    #[test]
    fn the_import_counter_stops_at_the_limit_and_the_imports_stay_in_flight() {
        let mut lifecycle = near_the_limit(0, u32::MAX - 1);
        for _ in 0..2 {
            let import = Input::Request {
                request: Request::Import { files: files() },
                dirty: false,
            };
            assert_eq!(
                lifecycle.step(import),
                [Act::SubmitImport {
                    generation: Generation(0),
                    destination: ImportDestination::Arrangement,
                    files: files(),
                }]
            );
            assert!(lifecycle.busy());
        }
        assert_eq!(lifecycle.imports, u32::MAX);
    }
}
