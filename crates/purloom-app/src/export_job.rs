use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use purloom_audio_io::{Dither, OutputFormat, DEFAULT_BUDGET_BYTES};
use purloom_core::Project;
use purloom_engine::{ExportRange, ExportRate, ExportSettings};

use crate::export::{
    absolute, begin_with_publication, check_range, describe, run_export, settings_for,
    ExportAssets, ExportPublication, Failure, Gauge, Pace, PendingFile, Rendered,
};
use crate::lifecycle::{project_folder, run_guarded};

type Run = fn(
    &Project,
    &Path,
    u32,
    &ExportSettings,
    ExportAssets,
    PendingFile,
    Pace<'_>,
) -> Result<Rendered, Failure>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportRequest {
    pub output: PathBuf,
    /// The rate that `ExportRate::Current` stands for.
    pub engine_rate: u32,
    pub rate: ExportRate,
    pub format: OutputFormat,
    pub dither: Option<Dither>,
    pub range: ExportRange,
}

/// Bytes of the WAV stream handed to the file so far, and its full length once the header is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportProgress {
    pub written: u64,
    pub total: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExportSummary {
    pub path: PathBuf,
    pub rate: u32,
    pub frames: u64,
    pub seconds: f64,
    pub peak: f32,
    pub clipped: u64,
    pub sanitized: u64,
    pub notes: Vec<String>,
    pub audible_errors: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExportEnd {
    Finished(ExportSummary),
    Cancelled,
    /// The message first, then the lines that explain a silent project.
    Failed(Vec<String>),
}

#[derive(Debug)]
pub struct ExportJob {
    gauge: Arc<Gauge>,
    ends: Receiver<ExportEnd>,
    thread: Option<JoinHandle<()>>,
    delivered: bool,
}

impl ExportJob {
    pub fn start(
        project: Project,
        project_file: PathBuf,
        request: ExportRequest,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Self::start_with_options(
            project,
            project_file,
            request,
            wake,
            DEFAULT_BUDGET_BYTES,
            ExportPublication::Replace,
        )
    }

    pub(crate) fn start_with_options(
        project: Project,
        project_file: PathBuf,
        request: ExportRequest,
        wake: Arc<dyn Fn() + Send + Sync>,
        asset_budget_bytes: u64,
        publication: ExportPublication,
    ) -> Result<Self, String> {
        Self::launch(
            project,
            project_file,
            request,
            wake,
            asset_budget_bytes,
            publication,
            run_export,
        )
    }

    fn launch(
        project: Project,
        project_file: PathBuf,
        request: ExportRequest,
        wake: Arc<dyn Fn() + Send + Sync>,
        asset_budget_bytes: u64,
        publication: ExportPublication,
        run: Run,
    ) -> Result<Self, String> {
        let project_file = absolute(&project_file);
        check_range(&request.range).map_err(|failure| failure.into_lines().join("\n"))?;
        let mut pending =
            begin_with_publication(&request.output, &project_file, &project, publication)
                .map_err(|failure| failure.into_lines().join("\n"))?;
        pending.pin();
        let gauge = Arc::new(Gauge::default());
        let (sender, ends) = mpsc::channel();
        let worker_gauge = Arc::clone(&gauge);
        let thread = thread::Builder::new()
            .name("purloom-export".to_owned())
            .spawn(move || {
                let pace = Pace {
                    gauge: &worker_gauge,
                    wake: wake.as_ref(),
                };
                let end = render(
                    &project,
                    &project_file,
                    &request,
                    asset_budget_bytes,
                    pending,
                    pace,
                    run,
                );
                if sender.send(end).is_ok() {
                    pace.ring();
                }
            })
            .map_err(|error| format!("cannot start the export thread: {error}"))?;
        Ok(Self {
            gauge,
            ends,
            thread: Some(thread),
            delivered: false,
        })
    }

    pub fn progress(&self) -> ExportProgress {
        let written = self.gauge.written();
        ExportProgress {
            written,
            total: self.gauge.total(),
        }
    }

    pub fn cancel(&self) {
        self.gauge.cancel();
    }

    /// Returns the end once; `None` before it and after.
    pub fn poll(&mut self) -> Option<ExportEnd> {
        if self.delivered {
            return None;
        }
        let end = match self.ends.try_recv() {
            Ok(end) => end,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                ExportEnd::Failed(vec!["the export stopped without a result".to_owned()])
            }
        };
        self.delivered = true;
        Some(end)
    }
}

impl Drop for ExportJob {
    fn drop(&mut self) {
        self.gauge.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn render(
    project: &Project,
    project_file: &Path,
    request: &ExportRequest,
    asset_budget_bytes: u64,
    pending: PendingFile,
    pace: Pace<'_>,
    run: Run,
) -> ExportEnd {
    let settings = settings_for(
        request.rate,
        request.format,
        request.dither,
        request.range.clone(),
    );
    let media_root = project_folder(project_file);
    let assets = ExportAssets {
        budget_bytes: asset_budget_bytes,
        allow_unavailable: false,
    };
    end_of(run_guarded(|| {
        Ok(run(
            project,
            media_root,
            request.engine_rate,
            &settings,
            assets,
            pending,
            pace,
        )
        .map(|rendered| summarize(project, &request.output, rendered)))
    }))
}

fn end_of(ended: Result<Result<ExportSummary, Failure>, String>) -> ExportEnd {
    match ended {
        Ok(Ok(summary)) => ExportEnd::Finished(summary),
        Ok(Err(Failure::Cancelled)) => ExportEnd::Cancelled,
        Ok(Err(failure)) => ExportEnd::Failed(failure.into_lines()),
        Err(text) => ExportEnd::Failed(vec![text]),
    }
}

fn summarize(project: &Project, output: &Path, rendered: Rendered) -> ExportSummary {
    let report = rendered.report;
    ExportSummary {
        path: output.to_path_buf(),
        rate: report.rate,
        frames: report.frames,
        seconds: report.frames as f64 / f64::from(report.rate),
        peak: report.peak,
        clipped: report.clipped,
        sanitized: report.sanitized,
        notes: report
            .diagnostics
            .iter()
            .map(|diagnostic| describe(project, diagnostic))
            .collect(),
        audible_errors: rendered.audible_errors,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::Receiver;
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;
    use crate::export::begin;
    use crate::export::tests::{audible_project, Dir};

    fn scratch(name: &str) -> Dir {
        let path =
            std::env::temp_dir().join(format!("purloom-export-job-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Dir(path)
    }

    fn request_in(dir: &Dir) -> ExportRequest {
        ExportRequest {
            output: dir.0.join("out.wav"),
            engine_rate: 48_000,
            rate: ExportRate::Hz(44_100),
            format: OutputFormat::Pcm16,
            dither: None,
            range: ExportRange::Arrangement,
        }
    }

    fn quiet(gauge: &Gauge) -> Pace<'_> {
        Pace {
            gauge,
            wake: &|| {},
        }
    }

    fn waking() -> (Arc<dyn Fn() + Send + Sync>, Receiver<()>) {
        let (sender, wakes) = mpsc::channel();
        let wake = move || {
            let _ = sender.send(());
        };
        (Arc::new(wake), wakes)
    }

    fn wait_for_the_end(job: &mut ExportJob, wakes: &Receiver<()>) -> ExportEnd {
        loop {
            if let Some(end) = job.poll() {
                return end;
            }
            wakes
                .recv_timeout(Duration::from_secs(120))
                .expect("the job woke the test before it ended");
        }
    }

    fn exploding(
        _: &Project,
        _: &Path,
        _: u32,
        _: &ExportSettings,
        _: ExportAssets,
        pending: PendingFile,
        _: Pace<'_>,
    ) -> Result<Rendered, Failure> {
        let _held = pending;
        panic!("render exploded");
    }

    fn cancelled_after_the_commit(
        project: &Project,
        media_root: &Path,
        engine_rate: u32,
        settings: &ExportSettings,
        assets: ExportAssets,
        pending: PendingFile,
        pace: Pace<'_>,
    ) -> Result<Rendered, Failure> {
        let rendered = run_export(
            project,
            media_root,
            engine_rate,
            settings,
            assets,
            pending,
            pace,
        );
        pace.gauge.cancel();
        rendered
    }

    #[test]
    fn a_job_cancelled_before_it_renders_ends_cancelled_without_touching_the_output() {
        let dir = scratch("unit");
        let file = dir.0.join("song.purloom");
        let request = request_in(&dir);
        let project = Project::new();
        let pending = begin(&request.output, &file, &project).unwrap();
        let gauge = Gauge::default();
        gauge.cancel();
        let end = render(
            &project,
            &file,
            &request,
            DEFAULT_BUDGET_BYTES,
            pending,
            quiet(&gauge),
            run_export,
        );
        assert_eq!(end, ExportEnd::Cancelled);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn a_panic_in_the_render_ends_failed_and_the_unwinding_removes_the_temporary_file() {
        let dir = scratch("panic");
        let file = dir.0.join("song.purloom");
        let request = request_in(&dir);
        let project = Project::new();
        let pending = begin(&request.output, &file, &project).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        let gauge = Gauge::default();
        let end = render(
            &project,
            &file,
            &request,
            DEFAULT_BUDGET_BYTES,
            pending,
            quiet(&gauge),
            exploding,
        );
        let message = "internal error: render exploded".to_owned();
        assert_eq!(end, ExportEnd::Failed(vec![message]));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn a_cancel_that_arrives_after_the_commit_ends_finished_and_the_file_stays() {
        let dir = scratch("late");
        let project = audible_project(&dir.0);
        let file = dir.0.join("song.purloom");
        let request = request_in(&dir);
        let pending = begin(&request.output, &file, &project).unwrap();
        let gauge = Gauge::default();
        let pace = quiet(&gauge);
        let end = render(
            &project,
            &file,
            &request,
            DEFAULT_BUDGET_BYTES,
            pending,
            pace,
            cancelled_after_the_commit,
        );
        assert!(gauge.is_cancelled());
        let ExportEnd::Finished(summary) = end else {
            panic!("{end:?}");
        };
        assert_eq!(summary.path, request.output);
        assert!(request.output.is_file());
        let leftovers = fs::read_dir(&dir.0)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".partial")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn a_job_whose_render_panicked_ends_failed_once_and_the_next_job_works() {
        let dir = scratch("reuse");
        let project = audible_project(&dir.0);
        let file = dir.0.join("song.purloom");
        let (wake, wakes) = waking();

        let (snapshot, request) = (project.snapshot(), request_in(&dir));
        let mut first = ExportJob::launch(
            snapshot,
            file.clone(),
            request,
            Arc::clone(&wake),
            DEFAULT_BUDGET_BYTES,
            ExportPublication::Replace,
            exploding,
        )
        .unwrap();
        let message = "internal error: render exploded".to_owned();
        assert_eq!(
            wait_for_the_end(&mut first, &wakes),
            ExportEnd::Failed(vec![message])
        );
        assert_eq!(first.poll(), None);
        drop(first);
        assert!(!dir.0.join("out.wav").exists());

        let (snapshot, request) = (project.snapshot(), request_in(&dir));
        let mut second = ExportJob::launch(
            snapshot,
            file,
            request,
            wake,
            DEFAULT_BUDGET_BYTES,
            ExportPublication::Replace,
            run_export,
        )
        .unwrap();
        let end = wait_for_the_end(&mut second, &wakes);
        assert!(matches!(end, ExportEnd::Finished(_)), "{end:?}");
        assert!(dir.0.join("out.wav").is_file());
    }

    #[test]
    fn a_relative_project_path_is_made_absolute_before_the_thread_takes_its_media_root() {
        static SEEN: Mutex<Option<PathBuf>> = Mutex::new(None);

        fn spy(
            _: &Project,
            media_root: &Path,
            _: u32,
            _: &ExportSettings,
            _: ExportAssets,
            _: PendingFile,
            _: Pace<'_>,
        ) -> Result<Rendered, Failure> {
            *SEEN.lock().unwrap() = Some(media_root.to_path_buf());
            Err(Failure::Run("spied".to_owned()))
        }

        let dir = scratch("pinned");
        let (wake, wakes) = waking();
        let file = PathBuf::from("pinned-media-folder/song.purloom");
        let mut job = ExportJob::launch(
            Project::new(),
            file,
            request_in(&dir),
            wake,
            DEFAULT_BUDGET_BYTES,
            ExportPublication::Replace,
            spy,
        )
        .unwrap();
        let end = wait_for_the_end(&mut job, &wakes);
        assert_eq!(end, ExportEnd::Failed(vec!["spied".to_owned()]));
        let expected = std::env::current_dir().unwrap().join("pinned-media-folder");
        assert_eq!(SEEN.lock().unwrap().as_deref(), Some(expected.as_path()));
    }

    #[test]
    fn dropping_a_job_cancels_it_and_waits_for_its_thread() {
        let gauge = Arc::new(Gauge::default());
        let (_sender, ends) = mpsc::channel();
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let watcher = {
            let (gauge, saw_cancel) = (Arc::clone(&gauge), Arc::clone(&saw_cancel));
            thread::spawn(move || {
                for _ in 0..50_000_000_u32 {
                    if gauge.is_cancelled() {
                        saw_cancel.store(true, Ordering::SeqCst);
                        return;
                    }
                    thread::yield_now();
                }
            })
        };
        drop(ExportJob {
            gauge,
            ends,
            thread: Some(watcher),
            delivered: false,
        });
        assert!(saw_cancel.load(Ordering::SeqCst));
    }

    #[test]
    fn a_job_whose_thread_vanished_reports_one_failure_and_then_nothing() {
        let (sender, ends) = mpsc::channel();
        drop(sender);
        let mut job = ExportJob {
            gauge: Arc::new(Gauge::default()),
            ends,
            thread: None,
            delivered: false,
        };
        assert!(matches!(job.poll(), Some(ExportEnd::Failed(lines)) if lines.len() == 1));
        assert_eq!(job.poll(), None);
    }
}
