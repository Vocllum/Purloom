mod batch;
mod dialogs;
mod guard;
mod paths;
pub(crate) mod recovery;
mod texts;
mod worker;

pub use batch::{import_batch, BatchError, ImportBatch};
pub(crate) use batch::{plan_import, ImportPlacement};
pub use dialogs::{FileDialogs, NativeV2Dialogs, QueuedV2Dialogs, ScriptedDialogs, V2FileDialogs};
pub use guard::{Choice, Guard, Intent, Step};
pub(crate) use paths::validate_project_destination;
pub use paths::{
    create_project, fresh_project, open_folder, project_file, project_folder,
    resolve_input_project_file, LifecycleError, MEDIA_DIR, NEW_PROJECT_EDGE_FADES, PROJECT_FILE,
};
pub use texts::{
    asset_notice_text, import_error_text, not_a_file_text, open_error_text, save_error_text,
    AssetNotice,
};
pub(crate) use worker::{partial_file, AssetSelection};
pub use worker::{
    run_guarded, should_mark_saved, DeviceAssetImport, Done, Generation, ImportDestination,
    ImportOutcome, Job, Opened, ProjectWorker, SuiteFile, SuiteInsertTarget, WorkerStopped,
};
