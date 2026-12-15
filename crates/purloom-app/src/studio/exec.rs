use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use purloom_audio_io::Error as AudioError;
use purloom_core::{DeviceId, Project};

use super::{Act, Input, NoticeKind, RecordingError, Request, Studio, StudioEvent};
use crate::editor::{AppAction, Applied};
use crate::export_job::ExportProgress;
use crate::lifecycle::recovery::RecoveryProbe;
use crate::lifecycle::{
    create_project, import_error_text, project_file, Choice, Done, Generation, ImportDestination,
    ImportOutcome, Job, LifecycleError, ProjectWorker, SuiteFile, SuiteInsertTarget,
};

const WORKER_STOPPED: &str = "the project worker is not running";
const SAVE_STOPPED: &str = "cannot save: the project worker is not running";
const OPEN_STOPPED: &str = "cannot open: the project worker is not running";
const OPEN_CHANGED: &str = "cannot open: the project changed while it was being opened";
const NOTICES_PER_BATCH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderUse {
    New,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Need {
    Folder(FolderUse),
    AudioFiles,
    ExportTarget,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Jobs {
    pub saving: bool,
    pub opening: bool,
    pub importing: u32,
    pub suite_files: usize,
    pub asking: bool,
    pub export: Option<ExportProgress>,
}

pub(super) enum Flight {
    Save {
        generation: Generation,
        edits: u64,
    },
    Open {
        generation: Generation,
    },
    Import {
        generation: Generation,
        destination: ImportDestination,
        folder: PathBuf,
        files: Vec<PathBuf>,
    },
    SuiteSave(SuiteFile<DeviceId>),
    SuiteLoad(SuiteFile<SuiteInsertTarget>),
    Checkpoint {
        generation: Generation,
        revision: u64,
    },
    Probe {
        generation: Generation,
    },
    ClearRecovery {
        generation: Generation,
    },
}

impl Flight {
    fn answers(&self, done: &Done) -> bool {
        match (self, done) {
            (
                Self::Save { generation, edits },
                Done::Saved {
                    generation: other,
                    edits: counter,
                    ..
                },
            ) => generation == other && edits == counter,
            (
                Self::Open { generation },
                Done::Opened {
                    generation: other, ..
                },
            ) => generation == other,
            (
                Self::Import {
                    generation,
                    destination,
                    ..
                },
                Done::Imported {
                    generation: other,
                    destination: landed,
                    ..
                },
            ) => generation == other && destination == landed,
            (Self::SuiteSave(file), Done::SuiteSaved { file: other, .. }) => file == other,
            (Self::SuiteLoad(file), Done::SuiteLoaded { file: other, .. }) => file == other,
            (
                Self::Checkpoint {
                    generation,
                    revision,
                },
                Done::Checkpointed {
                    generation: other,
                    revision: written,
                    ..
                },
            ) => generation == other && revision == written,
            (
                Self::Probe { generation },
                Done::Probed {
                    generation: other, ..
                },
            ) => generation == other,
            (
                Self::ClearRecovery { generation },
                Done::RecoveryCleared {
                    generation: other, ..
                },
            ) => generation == other,
            _ => false,
        }
    }

    fn failed(self) -> Done {
        match self {
            Self::Save { generation, edits } => Done::Saved {
                generation,
                edits,
                result: Err(SAVE_STOPPED.to_owned()),
            },
            Self::Open { generation } => Done::Opened {
                generation,
                result: Err(OPEN_STOPPED.to_owned()),
            },
            Self::Import {
                generation,
                destination,
                folder,
                files,
            } => {
                let stopped = AudioError::Io(io::Error::other(WORKER_STOPPED));
                let outcomes = files.into_iter().map(|source| ImportOutcome {
                    result: Err(import_error_text(&source, &stopped)),
                    source,
                });
                Done::Imported {
                    generation,
                    destination,
                    folder,
                    outcomes: outcomes.collect(),
                }
            }
            Self::SuiteSave(file) => Done::SuiteSaved {
                file,
                result: Err(WORKER_STOPPED.to_owned()),
            },
            Self::SuiteLoad(file) => Done::SuiteLoaded {
                file,
                result: Err(WORKER_STOPPED.to_owned()),
            },
            Self::Checkpoint {
                generation,
                revision,
            } => Done::Checkpointed {
                generation,
                revision,
                result: Err(WORKER_STOPPED.to_owned()),
            },
            Self::Probe { generation } => Done::Probed {
                generation,
                probe: RecoveryProbe::Corrupted {
                    reason: WORKER_STOPPED.to_owned(),
                    journal_path: PathBuf::new(),
                },
            },
            Self::ClearRecovery { generation } => Done::RecoveryCleared {
                generation,
                result: Err(WORKER_STOPPED.to_owned()),
            },
        }
    }
}

pub(super) struct Held {
    pub(super) generation: Generation,
    pub(super) destination: ImportDestination,
    pub(super) outcomes: Vec<ImportOutcome>,
}

pub(super) struct Exec {
    pub(super) wake: Arc<dyn Fn() + Send + Sync>,
    worker: Option<ProjectWorker>,
    flights: Vec<Flight>,
    opened_at: Option<(Generation, u64)>,
    pub(super) held: Vec<Held>,
    pub(super) created: Option<Project>,
    pub(super) exit: bool,
}

impl Exec {
    pub(super) fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            wake,
            worker: None,
            flights: Vec::new(),
            opened_at: None,
            held: Vec::new(),
            created: None,
            exit: false,
        }
    }

    pub(super) fn replacing_or_saving(&self) -> bool {
        self.flights
            .iter()
            .any(|flight| matches!(flight, Flight::Save { .. } | Flight::Open { .. }))
    }

    pub(super) fn dispatch(&mut self, job: Job, flight: Flight) -> Vec<Input> {
        let dead = self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_alive());
        let mut dones = if dead { self.retire() } else { Vec::new() };
        if self.worker.is_none() {
            self.worker = ProjectWorker::start(Arc::clone(&self.wake)).ok();
        }
        let sent = self.worker.as_ref().map(|worker| worker.submit(job));
        if sent == Some(Ok(())) {
            self.flights.push(flight);
        } else {
            dones.push(flight.failed());
            dones.extend(self.retire());
        }
        dones.into_iter().map(Input::Done).collect()
    }

    fn collect(&mut self) -> Vec<Done> {
        let Some(worker) = self.worker.as_ref() else {
            return Vec::new();
        };
        if !worker.is_alive() {
            return self.retire();
        }
        let dones = worker.poll();
        for done in &dones {
            self.land(done);
        }
        dones
    }

    fn retire(&mut self) -> Vec<Done> {
        let Some(worker) = self.worker.take() else {
            return Vec::new();
        };
        let mut dones = worker.poll();
        for done in &dones {
            self.land(done);
        }
        let lost = std::mem::take(&mut self.flights);
        dones.extend(lost.into_iter().map(Flight::failed));
        dones
    }

    fn land(&mut self, done: &Done) {
        let at = self.flights.iter().position(|flight| flight.answers(done));
        if let Some(at) = at {
            self.flights.remove(at);
        }
    }
}

impl Studio {
    pub fn request(&mut self, request: Request) -> Applied {
        self.release_held();
        match request {
            Request::Save if self.insert_job_pending() => Applied {
                message: Some(super::saved_insert::SAVE_BUSY.into()),
                ..Applied::default()
            },
            Request::Import { files }
                if files
                    .iter()
                    .any(|file| crate::lifecycle::partial_file(file)) =>
            {
                if self.recording_activity() != super::RecordingActivity::Idle {
                    return Applied {
                        message: Some("请先结束录音，再导入中断录音的副本。".into()),
                        ..Applied::default()
                    };
                }
                self.feed(Input::ImportTo {
                    destination: ImportDestination::ArrangementWithRecovery,
                    files,
                })
            }
            request => self.feed(Input::Request {
                request,
                dirty: self.is_dirty(),
            }),
        }
    }

    pub fn answer(&mut self, choice: Choice) -> Applied {
        self.feed(Input::Answer(choice))
    }

    pub fn jobs(&self) -> Jobs {
        let current = self.lifecycle.generation();
        let flights = &self.exec.flights;
        let running = flights
            .iter()
            .filter(|flight| matches!(flight, Flight::Import { generation, .. } if *generation == current))
            .count();
        let held = self.exec.held.iter();
        let importing = running + held.filter(|held| held.generation == current).count();
        Jobs {
            saving: flights
                .iter()
                .any(|flight| matches!(flight, Flight::Save { .. })),
            opening: flights
                .iter()
                .any(|flight| matches!(flight, Flight::Open { .. })),
            importing: u32::try_from(importing).unwrap_or(u32::MAX),
            suite_files: flights
                .iter()
                .filter(|flight| matches!(flight, Flight::SuiteSave(_) | Flight::SuiteLoad(_)))
                .count(),
            asking: self.question().is_some(),
            export: self.export_progress(),
        }
    }

    pub fn needs(action: AppAction) -> Option<Need> {
        match action {
            AppAction::NewProject => Some(Need::Folder(FolderUse::New)),
            AppAction::OpenProject => Some(Need::Folder(FolderUse::Open)),
            AppAction::ImportAudio => Some(Need::AudioFiles),
            AppAction::ExportAudio => Some(Need::ExportTarget),
            _ => None,
        }
    }

    pub(crate) fn settle_imports_before_file_action(&mut self) -> bool {
        let jobs = self.jobs();
        if jobs.saving || jobs.opening || jobs.asking || self.edit_in_progress() {
            return false;
        }
        self.drain_worker();
        self.jobs().importing == 0
    }

    pub(super) fn drain_worker(&mut self) {
        self.release_held();
        for done in self.exec.collect() {
            let ahead = self.changed_since_the_snapshot(&done);
            self.feed(Input::Done(done));
            if ahead {
                self.file_ahead = Some(self.lifecycle.generation());
            }
        }
    }

    fn release_held(&mut self) {
        let current = self.lifecycle.generation();
        self.exec.held.retain(|held| held.generation == current);
        while !self.edit_in_progress() && !self.exec.held.is_empty() {
            let held = self.exec.held.remove(0);
            self.commit_import(held.destination, held.outcomes);
        }
    }

    fn changed_since_the_snapshot(&self, done: &Done) -> bool {
        matches!(done, Done::Saved { generation, edits, result: Ok(()) }
            if *generation == self.lifecycle.generation() && *edits != self.lifecycle.edits())
    }

    pub(super) fn warn(&mut self, text: String) {
        let kind = NoticeKind::Warning;
        self.events.push(StudioEvent::Notice { kind, text });
    }

    pub(super) fn warn_batch(&mut self, mut texts: Vec<String>) {
        let left_out = texts.len().saturating_sub(NOTICES_PER_BATCH);
        texts.truncate(NOTICES_PER_BATCH);
        for text in texts {
            self.warn(text);
        }
        if left_out > 0 {
            self.warn(format!("{left_out} more notices were left out"));
        }
    }

    pub(super) fn feed(&mut self, input: Input) -> Applied {
        let acts = self.step(input);
        self.check_recording_target();
        Applied {
            message: self.execute(acts),
            ..Applied::default()
        }
    }

    fn step(&mut self, input: Input) -> Vec<Act> {
        let input = match input {
            Input::Done(Done::SuiteSaved { file, result }) => {
                self.events.push(StudioEvent::SuiteSaveFinished {
                    generation: file.generation,
                    path: file.path,
                    source: file.target,
                    result,
                });
                return Vec::new();
            }
            Input::Done(Done::SuiteLoaded { file, result }) => {
                self.finish_suite_insert(file, result);
                return Vec::new();
            }
            Input::Done(Done::Checkpointed {
                generation,
                revision,
                result,
            }) => {
                self.checkpoint_finished(generation, revision, result);
                return Vec::new();
            }
            Input::Done(Done::Probed { generation, probe }) => {
                self.recovery_probed(generation, probe);
                return Vec::new();
            }
            Input::Done(Done::RecoveryCleared { generation, result }) => {
                self.recovery_cleared(generation, result);
                return Vec::new();
            }
            Input::Done(Done::Opened { generation, result }) => {
                let opened = self.exec.opened_at.take_if(|(at, _)| *at == generation);
                let moved = opened.is_some_and(|(_, edits)| edits != self.lifecycle.edits());
                let result = match result {
                    Ok(_) if moved => Err(OPEN_CHANGED.to_owned()),
                    other => other,
                };
                Input::Done(Done::Opened { generation, result })
            }
            other => other,
        };
        self.lifecycle.step(input)
    }

    fn execute(&mut self, mut acts: Vec<Act>) -> Option<String> {
        let mut first = None;
        let mut pending = VecDeque::new();
        loop {
            for act in acts {
                pending.extend(self.run(act, &mut first));
            }
            let Some(input) = pending.pop_front() else {
                return first;
            };
            acts = self.step(input);
        }
    }

    fn run(&mut self, act: Act, first: &mut Option<String>) -> Vec<Input> {
        match act {
            Act::CreateProject { folder } => vec![Input::Created(self.create(&folder))],
            Act::SubmitSave {
                generation, edits, ..
            } => self.submit_save(generation, edits),
            Act::SubmitOpen { generation, folder } => self.submit_open(generation, &folder),
            Act::SubmitImport {
                generation,
                destination,
                files,
            } => self.submit_import(generation, destination, files),
            Act::CommitImport {
                destination,
                outcomes,
                ..
            } => {
                self.commit_import(destination, outcomes);
                Vec::new()
            }
            Act::MarkSaved => {
                self.file_ahead = None;
                self.history.mark_saved();
                if self.has_session_checkpoint() {
                    if let Err(error) = self.clear_own_recovery() {
                        self.warn(format!("清除恢复检查点失败：{error}"));
                    }
                }
                self.events.push(StudioEvent::Saved);
                Vec::new()
            }
            Act::Replace(replacement) => {
                self.replace(replacement);
                Vec::new()
            }
            Act::Ask(_) => Vec::new(),
            Act::Exit => {
                self.stop_export();
                self.stop_preview();
                self.clear_suggestion_audition();
                self.end_recording(RecordingError::TargetChanged);
                self.set_midi_arm(None);
                self.revision = self.revision.saturating_add(1);
                self.exec.exit = true;
                self.exec.held.clear();
                self.asset_imports.clear();
                Vec::new()
            }
            Act::Notice(text) => {
                first.get_or_insert_with(|| text.clone());
                self.warn(text);
                Vec::new()
            }
        }
    }

    fn create(&mut self, folder: &Path) -> Result<(), String> {
        let project = create_project(folder).map_err(|error| error.to_string())?;
        self.exec.created = Some(project);
        Ok(())
    }

    fn submit_save(&mut self, generation: Generation, edits: u64) -> Vec<Input> {
        let folder = self.folder.clone().unwrap_or_default();
        let snapshot = self.project.snapshot();
        let job = Job::Save {
            generation,
            edits,
            snapshot,
            folder,
        };
        self.exec.dispatch(job, Flight::Save { generation, edits })
    }

    fn submit_open(&mut self, generation: Generation, folder: &Path) -> Vec<Input> {
        self.exec.opened_at = Some((generation, self.lifecycle.edits()));
        if folder.as_os_str().is_empty() {
            let text = LifecycleError::NoProjectFile(folder.to_path_buf()).to_string();
            let result = Err(text);
            return vec![Input::Done(Done::Opened { generation, result })];
        }
        let file = project_file(folder);
        let job = Job::Open { generation, file };
        self.exec.dispatch(job, Flight::Open { generation })
    }

    fn submit_import(
        &mut self,
        generation: Generation,
        destination: ImportDestination,
        files: Vec<PathBuf>,
    ) -> Vec<Input> {
        let folder = self.folder.clone().unwrap_or_default();
        let snapshot = self.project.snapshot();
        let job = Job::Import {
            generation,
            destination: destination.clone(),
            folder: folder.clone(),
            files: files.clone(),
            snapshot,
        };
        let flight = Flight::Import {
            generation,
            destination,
            folder,
            files,
        };
        self.exec.dispatch(job, flight)
    }
}
