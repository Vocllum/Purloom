use std::path::PathBuf;
use std::sync::Arc;

use purloom_audio_io::DEFAULT_BUDGET_BYTES;

use super::lifecycle::BUSY;
use super::{refused, Studio, StudioEvent};
use crate::editor::Applied;
use crate::export::{ExportMix, ExportPublication, MixInsert};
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

    pub(crate) fn start_new_export(&mut self, request: ExportRequest) -> Applied {
        self.start_export_with_options(request, DEFAULT_BUDGET_BYTES, ExportPublication::CreateNew)
    }

    /// A desktop bounce is a new delivery, not permission to replace another take.
    pub(crate) fn export_new_interchange(
        &self,
        path: &std::path::Path,
    ) -> Result<purloom_interchange::LossReport, super::interchange::InterchangeStudioError> {
        use super::interchange::{
            encode_ump_events_bytes, project_to_interchange, InterchangeStudioError, NoteTimingMode,
        };
        if !self.is_open() {
            return Err(InterchangeStudioError::NoProject);
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (bytes, report) = match ext.as_str() {
            "ump" => {
                let (events, report) = self.export_ump_events(false)?;
                (encode_ump_events_bytes(&events), report)
            }
            "mid" | "midi" => {
                let (ir, mut report) =
                    project_to_interchange(self.project(), None, NoteTimingMode::SongAbsolute);
                let (bytes, loss) = purloom_interchange::export_smf(&ir, &Default::default())?;
                report.merge(loss);
                (bytes, self.with_hosted_plugin_losses(report))
            }
            "dawproject" => {
                let (ir, mut report) = project_to_interchange(
                    self.project(),
                    self.folder(),
                    NoteTimingMode::ClipRelative,
                );
                let (bytes, loss) = purloom_interchange::export_dawproject_bytes(&ir)?;
                report.merge(loss);
                (bytes, self.with_hosted_plugin_losses(report))
            }
            _ => return Err(InterchangeStudioError::Mapping("未识别的导出格式".into())),
        };
        crate::export::PendingFile::write_new(path, &bytes).map_err(|source| {
            InterchangeStudioError::Io {
                path: path.to_owned(),
                source,
            }
        })?;
        Ok(report)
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

    pub(super) fn offline_mix(
        &self,
        only_track: Option<purloom_core::TrackId>,
    ) -> Result<ExportMix, String> {
        self.require_connected_plugins(only_track)?;
        let mut mix = ExportMix::new(self.dag_workers);
        for (&slot_id, record) in &self.plugin_records {
            if self.project.track(record.track_id).is_none()
                || only_track.is_some_and(|track| record.track_id != track)
            {
                continue;
            }
            if record.monitor.status() != purloom_engine::PluginStatus::Ready
                || record.monitor.is_auto_bypassed()
            {
                return Err(format!(
                    "插件 {} 未正常运行，请先排除故障再导出。",
                    record.descriptor.name
                ));
            }
            let insert = record.insert.clone().ok_or_else(|| {
                format!(
                    "插件 {} 无法独立渲染，未导出未经处理的声音。",
                    record.descriptor.name
                )
            })?;
            self.require_current_insert_pin(&record.descriptor, insert.verified_binary_hash)?;
            mix.inserts.push(MixInsert {
                slot_id,
                bus_id: record.track_id.0,
                descriptor: record.descriptor.clone(),
                insert,
            });
        }
        mix.require_saved_inserts(&self.project, only_track)?;
        Ok(mix)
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
        let mix = self.offline_mix(None)?;
        let wake = Arc::clone(&self.exec.wake);
        let job = ExportJob::start_with_mix(
            self.isolated_export_project(),
            file,
            request,
            wake,
            asset_budget_bytes,
            publication,
            mix,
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
