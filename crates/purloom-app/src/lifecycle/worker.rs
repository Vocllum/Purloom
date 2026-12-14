use std::any::Any;
use std::fs;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};

use purloom_audio_io::{import_wav_into, Error as AudioError, ImportedWav};
use purloom_core::{
    load_suite, open_project, save_atomic, save_suite, AssetId, AssetStatus, DeviceId,
    Error as CoreError, ModuleKind, ParamKey, Project, SuiteDef, TrackId,
};

use super::paths::{project_file, project_folder};
use super::recovery::{self, RecoveryProbe, RecoverySnapshotInfo};
use super::texts::{
    file_label, folder_missing_text, import_error_text, not_a_file_text, open_error_text,
    save_error_text, short, AssetNotice,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(pub u64);

impl Generation {
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuiteInsertTarget {
    Track { track: TrackId, position: usize },
    Suite { owner: DeviceId },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuiteFile<T> {
    pub generation: Generation,
    pub path: PathBuf,
    pub target: T,
}

#[derive(Debug)]
pub(crate) struct AssetSelection {
    pub generation: Generation,
    pub device: DeviceId,
    pub slot: ParamKey,
    pub kind: ModuleKind,
    pub version: u32,
    pub previous: Option<AssetId>,
}

#[derive(Clone, Debug)]
pub struct DeviceAssetImport(pub(crate) Arc<AssetSelection>);

impl PartialEq for DeviceAssetImport {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for DeviceAssetImport {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ImportDestination {
    #[default]
    Arrangement,
    ArrangementWithRecovery,
    ProjectAssets,
    DeviceAsset(DeviceAssetImport),
}

pub(crate) fn partial_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("partial"))
}

#[derive(Debug)]
pub enum Job {
    Save {
        generation: Generation,
        edits: u64,
        snapshot: Project,
        folder: PathBuf,
    },
    Open {
        generation: Generation,
        file: PathBuf,
    },
    Import {
        generation: Generation,
        destination: ImportDestination,
        folder: PathBuf,
        files: Vec<PathBuf>,
        snapshot: Project,
    },
    SaveSuite {
        file: SuiteFile<DeviceId>,
        document: PathBuf,
        def: Box<SuiteDef>,
    },
    LoadSuite(SuiteFile<SuiteInsertTarget>),
    Checkpoint {
        generation: Generation,
        revision: u64,
        snapshot: Project,
        folder: PathBuf,
        target: recovery::CheckpointTarget,
    },
    Probe {
        generation: Generation,
        folder: PathBuf,
        claim: Option<Arc<OnceLock<recovery::UnsavedSlot>>>,
    },
    ClearRecovery {
        generation: Generation,
        cleanup: recovery::Cleanup,
        completion: Option<Sender<Result<(), recovery::JournalError>>>,
    },
}

#[derive(Debug)]
pub struct Opened {
    pub folder: PathBuf,
    pub project: Project,
    pub statuses: Vec<AssetNotice>,
    pub recovery: RecoveryProbe,
}

#[derive(Debug)]
pub struct ImportOutcome {
    pub source: PathBuf,
    pub result: Result<ImportedWav, String>,
}

#[derive(Debug)]
pub enum Done {
    Saved {
        generation: Generation,
        edits: u64,
        result: Result<(), String>,
    },
    Opened {
        generation: Generation,
        result: Result<Opened, String>,
    },
    Imported {
        generation: Generation,
        destination: ImportDestination,
        folder: PathBuf,
        outcomes: Vec<ImportOutcome>,
    },
    SuiteSaved {
        file: SuiteFile<DeviceId>,
        result: Result<(), String>,
    },
    SuiteLoaded {
        file: SuiteFile<SuiteInsertTarget>,
        result: Result<Box<SuiteDef>, String>,
    },
    Checkpointed {
        generation: Generation,
        revision: u64,
        result: Result<RecoverySnapshotInfo, String>,
    },
    Probed {
        generation: Generation,
        probe: RecoveryProbe,
    },
    RecoveryCleared {
        generation: Generation,
        result: Result<(), String>,
    },
}

impl Done {
    pub fn generation(&self) -> Generation {
        match self {
            Self::Saved { generation, .. }
            | Self::Opened { generation, .. }
            | Self::Imported { generation, .. }
            | Self::Checkpointed { generation, .. }
            | Self::Probed { generation, .. }
            | Self::RecoveryCleared { generation, .. } => *generation,
            Self::SuiteSaved { file, .. } => file.generation,
            Self::SuiteLoaded { file, .. } => file.generation,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerStopped;

pub fn should_mark_saved(counter_now: u64, edits: u64, ok: bool) -> bool {
    ok && counter_now == edits
}

pub fn run_guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|payload| Err(panic_text(payload.as_ref())))
}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned());
    match message {
        Some(message) => short(&format!("internal error: {message}")),
        None => "internal error".to_owned(),
    }
}

#[derive(Debug)]
pub struct ProjectWorker {
    jobs: Option<Sender<Job>>,
    results: Receiver<Done>,
    thread: Option<JoinHandle<()>>,
}

impl ProjectWorker {
    pub fn start(wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<Self> {
        let (jobs, job_receiver) = mpsc::channel();
        let (result_sender, results) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("purloom-project".to_owned())
            .spawn(move || serve(&job_receiver, &result_sender, wake.as_ref()))?;
        Ok(Self {
            jobs: Some(jobs),
            results,
            thread: Some(thread),
        })
    }

    pub fn submit(&self, job: Job) -> Result<(), WorkerStopped> {
        let jobs = self.jobs.as_ref().ok_or(WorkerStopped)?;
        jobs.send(job).map_err(|_| WorkerStopped)
    }

    pub fn poll(&self) -> Vec<Done> {
        self.results.try_iter().collect()
    }

    pub fn is_alive(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }
}

impl Drop for ProjectWorker {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(jobs: &Receiver<Job>, results: &Sender<Done>, wake: &(dyn Fn() + Send + Sync)) {
    for job in jobs {
        if results.send(run(job)).is_ok() {
            let _ = catch_unwind(AssertUnwindSafe(wake));
        }
    }
}

fn run(job: Job) -> Done {
    match job {
        Job::Save {
            generation,
            edits,
            snapshot,
            folder,
        } => Done::Saved {
            generation,
            edits,
            result: run_guarded(|| save(&snapshot, &folder)),
        },
        Job::Open { generation, file } => Done::Opened {
            generation,
            result: run_guarded(|| open(&file)),
        },
        Job::Import {
            generation,
            destination,
            folder,
            files,
            snapshot,
        } => Done::Imported {
            generation,
            outcomes: import(
                &folder,
                files,
                snapshot,
                destination == ImportDestination::ArrangementWithRecovery,
            ),
            destination,
            folder,
        },
        Job::SaveSuite {
            file,
            document,
            def,
        } => Done::SuiteSaved {
            result: run_guarded(|| save_suite_file(&def, &file.path, &document)),
            file,
        },
        Job::LoadSuite(file) => Done::SuiteLoaded {
            result: run_guarded(|| load_suite_file(&file.path).map(Box::new)),
            file,
        },
        Job::Checkpoint {
            generation,
            revision,
            snapshot,
            folder,
            target,
        } => Done::Checkpointed {
            generation,
            revision,
            result: run_guarded(|| {
                target
                    .write(&folder, &snapshot, revision)
                    .map_err(|error| error.to_string())
            }),
        },
        Job::Probe {
            generation,
            folder,
            claim,
        } => Done::Probed {
            generation,
            probe: run_guarded(|| {
                let Some(claim) = claim else {
                    return Ok(recovery::probe_recoverable(&folder));
                };
                let Some((slot, probe)) = recovery::claim_latest_unsaved(&folder, None) else {
                    return Ok(RecoveryProbe::None);
                };
                if matches!(probe, RecoveryProbe::Available(_)) {
                    claim.set(slot).map_err(|_| "已选择恢复槽".to_owned())?;
                }
                Ok(probe)
            })
            .unwrap_or_else(|reason| RecoveryProbe::Corrupted {
                reason,
                journal_path: recovery::recovery_dir_for(&folder)
                    .join(recovery::RECOVERY_JOURNAL_FILE),
            }),
        },
        Job::ClearRecovery {
            generation,
            cleanup,
            completion,
        } => Done::RecoveryCleared {
            generation,
            result: run_guarded(|| {
                let result = cleanup.run();
                let result = if let Some(sender) = completion {
                    match sender.send(result) {
                        Ok(()) => return Ok(()),
                        Err(unsent) => unsent.0,
                    }
                } else {
                    result
                };
                result.map_err(|error| error.to_string())
            }),
        },
    }
}

fn refuse_special(file: &Path) -> Result<(), String> {
    match fs::metadata(file) {
        Ok(metadata) if !metadata.is_file() => Err(not_a_file_text(file)),
        _ => Ok(()),
    }
}

fn suite_error_text(path: &Path, action: &str, error: &CoreError) -> String {
    let reason = match error {
        CoreError::InvalidFormat { .. } => "The file is not a Purloom suite.".to_owned(),
        CoreError::UnsupportedVersion { version } => {
            format!("This Purloom cannot read suite file version {version}.")
        }
        CoreError::FileIsNewer { version } => {
            format!("The existing suite uses file version {version}.")
        }
        CoreError::InvalidJson(error) => short(&format!("Invalid suite JSON ({error}).")),
        CoreError::Io(error) => short(&error.to_string()),
        other => short(&other.to_string()),
    };
    format!("Cannot {action} suite \"{}\". {reason}", file_label(path))
}

fn save_suite_file(def: &SuiteDef, path: &Path, document: &Path) -> Result<(), String> {
    refuse_special(path)?;
    if path == document
        || path.canonicalize().is_ok_and(|path| {
            document
                .canonicalize()
                .is_ok_and(|document| path == document)
        })
    {
        return Err(
            "Choose a separate file for the suite to preserve the project file.".to_owned(),
        );
    }
    save_suite(def, path).map_err(|error| suite_error_text(path, "save", &error))
}

fn load_suite_file(path: &Path) -> Result<SuiteDef, String> {
    refuse_special(path)?;
    load_suite(path).map_err(|error| suite_error_text(path, "load", &error))
}

fn save(snapshot: &Project, folder: &Path) -> Result<(), String> {
    if folder.as_os_str().is_empty() {
        let missing = CoreError::Io(io::ErrorKind::NotFound.into());
        return Err(save_error_text(folder, &missing));
    }
    let file = project_file(folder);
    refuse_special(&file)?;
    save_atomic(snapshot, &file).map_err(|error| save_error_text(folder, &error))
}

fn open(file: &Path) -> Result<Opened, String> {
    refuse_special(file)?;
    let folder = project_folder(file);
    let opened = open_project(file).map_err(|error| open_error_text(folder, &error))?;
    let statuses = opened
        .asset_statuses
        .into_iter()
        .filter(|(_, status)| *status != AssetStatus::Ok)
        .map(|(id, status)| AssetNotice { id, status })
        .collect();
    Ok(Opened {
        folder: folder.to_path_buf(),
        project: opened.project,
        statuses,
        recovery: recovery::probe_recoverable(folder),
    })
}

fn import(
    folder: &Path,
    files: Vec<PathBuf>,
    snapshot: Project,
    recover: bool,
) -> Vec<ImportOutcome> {
    let mut working = snapshot;
    files
        .into_iter()
        .map(|source| {
            let result = run_guarded(|| {
                let wav = import_one(folder, &source, &working, recover)?;
                if wav.existing.is_none() {
                    let _ = working.apply(wav.add_asset());
                }
                Ok(wav)
            });
            ImportOutcome { source, result }
        })
        .collect()
}

fn import_one(
    folder: &Path,
    source: &Path,
    working: &Project,
    recover: bool,
) -> Result<ImportedWav, String> {
    if !fs::metadata(folder).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(folder_missing_text(source));
    }
    match fs::metadata(source) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(not_a_file_text(source)),
        Err(error) => return Err(import_error_text(source, &AudioError::Io(error))),
    }
    if partial_file(source) {
        if !recover {
            return Err("请用「文件 → 导入音频」单独抢救中断的录音。".into());
        }
        return purloom_audio_io::recover_recording_into(folder, source, working)
            .map_err(|error| import_error_text(source, &error));
    }
    import_wav_into(folder, source, working).map_err(|error| import_error_text(source, &error))
}
