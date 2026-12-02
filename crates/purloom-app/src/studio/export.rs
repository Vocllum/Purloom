use std::path::PathBuf;
use std::sync::Arc;

use purloom_audio_io::DEFAULT_BUDGET_BYTES;

use super::lifecycle::BUSY;
use super::{refused, Studio, StudioEvent};
use crate::editor::Applied;
use crate::export::ExportPublication;
use crate::export_job::{ExportEnd, ExportJob, ExportProgress, ExportRequest};
use crate::lifecycle::project_file;

const RUNNING: &str = "an export is already running";

fn event_of(end: ExportEnd) -> StudioEvent {
    match end {
        ExportEnd::Finished(summary) => StudioEvent::ExportFinished(summary),
        ExportEnd::Cancelled => StudioEvent::ExportCancelled,
        ExportEnd::Failed(lines) => StudioEvent::ExportFailed(lines),
    }
}

impl Studio {
    pub fn start_export(&mut self, request: ExportRequest) -> Applied {
        self.start_export_with_asset_budget(request, DEFAULT_BUDGET_BYTES)
    }

    pub fn start_export_with_asset_budget(
        &mut self,
        request: ExportRequest,
        asset_budget_bytes: u64,
    ) -> Applied {
        self.start_export_with_options(request, asset_budget_bytes, ExportPublication::Replace)
    }

    #[allow(dead_code)]
    pub(crate) fn start_new_export(&mut self, request: ExportRequest) -> Applied {
        self.start_export_with_options(request, DEFAULT_BUDGET_BYTES, ExportPublication::CreateNew)
    }

    fn start_export_with_options(
        &mut self,
        request: ExportRequest,
        asset_budget_bytes: u64,
        publication: ExportPublication,
    ) -> Applied {
        let Some(file) = self
            .folder
            .as_deref()
            .filter(|_| self.is_open())
            .map(project_file)
        else {
            return refused();
        };
        Applied {
            message: self
                .launch_export(file, request, asset_budget_bytes, publication)
                .err(),
            ..Applied::default()
        }
    }

    pub fn cancel_export(&mut self) {
        if let Some(job) = self.export.as_ref() {
            job.cancel();
        }
    }

    pub fn export_progress(&self) -> Option<ExportProgress> {
        self.export.as_ref().map(ExportJob::progress)
    }

    pub(super) fn isolated_export_project(&self) -> purloom_core::Project {
        self.project.snapshot()
    }

    fn launch_export(
        &mut self,
        file: PathBuf,
        request: ExportRequest,
        asset_budget_bytes: u64,
        publication: ExportPublication,
    ) -> Result<(), String> {
        if self.export.is_some() {
            return Err(RUNNING.to_owned());
        }
        if self.lifecycle.replacing_or_closing() {
            return Err(BUSY.to_owned());
        }
        let wake = Arc::clone(&self.exec.wake);
        let job = ExportJob::start_with_options_and_workers(
            self.isolated_export_project(),
            file,
            request,
            wake,
            asset_budget_bytes,
            publication,
            self.dag_workers,
        )?;
        self.export = Some(job);
        Ok(())
    }

    pub(super) fn poll_export(&mut self) {
        if let Some(end) = self.export.as_mut().and_then(ExportJob::poll) {
            self.export = None;
            self.events.push(event_of(end));
        }
    }

    pub(super) fn stop_export(&mut self) {
        let Some(mut job) = self.export.take() else {
            return;
        };
        let end = job.poll().unwrap_or(ExportEnd::Cancelled);
        drop(job);
        self.events.push(event_of(end));
    }
}
