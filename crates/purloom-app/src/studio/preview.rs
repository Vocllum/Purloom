use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use purloom_audio_io::{AssetFailure, AssetStore, Pcm, DEFAULT_BUDGET_BYTES};
use purloom_core::{Asset, AssetId};

use super::{refused, Studio};
use crate::editor::Applied;
use crate::lifecycle::Generation;
use crate::playback::PreviewPhase;
use crate::workbench::asset_name;

const READER_STOPPED: &str = "The preview could not start. Try again.";
const FILE_GONE: &str = "That audio file is no longer in the project.";
const NO_AUDIO: &str = "No audio output is available. Check your audio device.";
const DEVICE_CHANGED: &str =
    "The audio output changed while the file was loading. Press Preview to try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewState {
    Loading,
    Playing,
}

#[derive(Clone, Debug)]
pub struct PreviewRead {
    pub request: u64,
    pub asset: Asset,
    pub rate: u32,
    pub folder: PathBuf,
}

pub type PreviewLoad = Box<dyn FnMut(&PreviewRead) -> Result<Arc<Pcm>, String> + Send>;

struct Done {
    request: u64,
    result: Result<Arc<Pcm>, String>,
}

fn failure_text(name: &str, failure: &AssetFailure) -> String {
    let reason = match failure {
        AssetFailure::Missing => "the audio file is missing. Import it again to hear it.",
        AssetFailure::Changed => {
            "the audio file has changed since it was imported. Import it again to hear the new version."
        }
        AssetFailure::Unreadable(_) => {
            "the audio file cannot be read. Import it again or replace the file."
        }
        AssetFailure::TooLarge { .. } => "the audio file is too large to load for previewing.",
        AssetFailure::NotLoaded => "the audio file was not loaded. Try again.",
    };
    format!("Cannot preview {name}: {reason}")
}

fn read_from_disk(read: &PreviewRead) -> Result<Arc<Pcm>, String> {
    let mut store = AssetStore::new(read.folder.clone(), DEFAULT_BUDGET_BYTES);
    store
        .ensure_verified(&read.asset, read.rate)
        .map_err(|failure| failure_text(&asset_name(&read.asset.rel_path), &failure))
}

struct Reader {
    jobs: Option<Sender<PreviewRead>>,
    done: Receiver<Done>,
    thread: Option<JoinHandle<()>>,
}

impl Reader {
    fn start(mut load: PreviewLoad, wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<PreviewRead>();
        let (sender, done) = mpsc::channel::<Done>();
        let thread = thread::Builder::new()
            .name("purloom-preview".to_owned())
            .spawn(move || {
                for read in queue {
                    let request = read.request;
                    let result =
                        catch_unwind(AssertUnwindSafe(|| load(&read))).unwrap_or_else(|_| {
                            Err(format!(
                                "Cannot preview {}: something went wrong while reading the audio file. Try again.",
                                asset_name(&read.asset.rel_path)
                            ))
                        });
                    if sender.send(Done { request, result }).is_err() {
                        return;
                    }
                    let _ = catch_unwind(AssertUnwindSafe(|| (*wake)()));
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
        })
    }

    fn submit(&self, read: PreviewRead) -> bool {
        self.jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(read).is_ok())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Loading,
    Playing,
}

struct Current {
    request: u64,
    asset: AssetId,
    record: Asset,
    generation: Generation,
    rate: u32,
    phase: Phase,
}

pub(super) struct Preview {
    wake: Arc<dyn Fn() + Send + Sync>,
    load: Option<PreviewLoad>,
    reader: Option<Reader>,
    last: u64,
    current: Option<Current>,
    reading: Option<u64>,
    queued: Option<PreviewRead>,
}

impl Preview {
    pub(super) fn new(wake: Arc<dyn Fn() + Send + Sync>, load: Option<PreviewLoad>) -> Self {
        Self {
            wake,
            load,
            reader: None,
            last: 0,
            current: None,
            reading: None,
            queued: None,
        }
    }

    fn fresh(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn submit(&mut self, read: PreviewRead) -> Result<(), String> {
        if self.reader.is_none() {
            let load: PreviewLoad = match self.load.take() {
                Some(load) => load,
                None => Box::new(read_from_disk),
            };
            let reader = Reader::start(load, Arc::clone(&self.wake))
                .map_err(|_| READER_STOPPED.to_owned())?;
            self.reader = Some(reader);
        }
        let request = read.request;
        let sent = self
            .reader
            .as_ref()
            .is_some_and(|reader| reader.submit(read));
        if sent {
            self.reading = Some(request);
            Ok(())
        } else {
            self.reader = None;
            self.reading = None;
            Err(READER_STOPPED.to_owned())
        }
    }

    fn try_done(&mut self) -> Option<Done> {
        self.reader.as_ref()?.done.try_recv().ok()
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        if self.reading.is_some() {
            if let Some(reader) = self.reader.as_mut() {
                drop(reader.thread.take());
            }
        }
    }
}

impl Studio {
    pub fn preview(&self) -> Option<(AssetId, PreviewState)> {
        let current = self.preview.current.as_ref()?;
        let state = match current.phase {
            Phase::Loading => PreviewState::Loading,
            Phase::Playing => PreviewState::Playing,
        };
        Some((current.asset, state))
    }

    /// Reads the project audio `asset` in the background and plays it next to the project; the project and its history stay untouched.
    pub fn preview_asset(&mut self, asset: AssetId) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(record) = self.project.assets().get(&asset).cloned() else {
            self.warn(FILE_GONE.to_owned());
            return Applied::default();
        };
        let Some(folder) = self.folder.clone() else {
            return refused();
        };
        let rate = match self.audio.port() {
            Some(port) => port.preview_rate(),
            None => Err(NO_AUDIO.to_owned()),
        };
        let rate = match rate {
            Ok(rate) => rate,
            Err(text) => {
                self.warn(text);
                return Applied::default();
            }
        };
        let request = self.preview.fresh();
        if let Some(port) = self.audio.port() {
            port.preview_stop(request);
        }
        let read = PreviewRead {
            request,
            asset: record.clone(),
            rate,
            folder,
        };
        self.preview.current = Some(Current {
            request,
            asset,
            record,
            generation: self.lifecycle.generation(),
            rate,
            phase: Phase::Loading,
        });
        self.preview.queued = None;
        let started = if self.preview.reading.is_some() {
            self.preview.queued = Some(read);
            Ok(())
        } else {
            self.preview.submit(read)
        };
        if let Err(text) = started {
            self.preview.current = None;
            self.warn(text);
        }
        Applied::default()
    }

    /// Ends the preview, also while its file is still loading; the project's own playback is not touched.
    pub fn stop_preview(&mut self) {
        let had = self.preview.current.take().is_some();
        self.preview.queued = None;
        if had {
            let request = self.preview.fresh();
            if let Some(port) = self.audio.port() {
                port.preview_stop(request);
            }
        }
    }

    pub(super) fn poll_preview(&mut self) {
        while let Some(done) = self.preview.try_done() {
            self.land_preview(done);
        }
    }

    pub(super) fn check_preview(&mut self) {
        let Some((request, rate, phase)) = self
            .preview
            .current
            .as_ref()
            .map(|current| (current.request, current.rate, current.phase))
        else {
            return;
        };
        match phase {
            Phase::Playing => {
                let heard = match self.audio.port() {
                    Some(port) => port.preview_phase(request),
                    None => PreviewPhase::Gone,
                };
                if matches!(heard, PreviewPhase::Ended | PreviewPhase::Gone) {
                    self.preview.current = None;
                }
            }
            Phase::Loading => {
                let same_output = self
                    .audio
                    .port()
                    .is_some_and(|port| port.preview_rate() == Ok(rate));
                if !same_output {
                    self.preview.current = None;
                    self.preview.queued = None;
                    self.warn(DEVICE_CHANGED.to_owned());
                }
            }
        }
    }

    pub(super) fn previewing(&self) -> bool {
        self.preview.current.is_some()
    }

    fn land_preview(&mut self, done: Done) {
        if self.preview.reading == Some(done.request) {
            self.preview.reading = None;
        }
        let waiting = self.preview.current.as_ref().is_some_and(|current| {
            current.request == done.request && current.phase == Phase::Loading
        });
        if waiting {
            match done.result {
                Ok(pcm) => self.deliver_preview(done.request, pcm),
                Err(text) => {
                    self.preview.current = None;
                    self.warn(text);
                }
            }
        }
        if self.preview.reading.is_none() {
            if let Some(read) = self.preview.queued.take() {
                if let Err(text) = self.preview.submit(read) {
                    self.preview.current = None;
                    self.warn(text);
                }
            }
        }
    }

    fn deliver_preview(&mut self, request: u64, pcm: Arc<Pcm>) {
        let Some(current) = self
            .preview
            .current
            .as_ref()
            .filter(|current| current.request == request)
        else {
            return;
        };
        let (asset, rate, generation) = (current.asset, current.rate, current.generation);
        let unchanged = self.project.assets().get(&asset) == Some(&current.record);
        if !(self.is_open() && generation == self.lifecycle.generation() && unchanged) {
            self.preview.current = None;
            return;
        }
        let sent = match self.audio.port() {
            Some(port) => match port.preview_rate() {
                Ok(now) if now == rate => port.preview_start(request, rate, pcm),
                Ok(_) => Err(DEVICE_CHANGED.to_owned()),
                Err(text) => Err(text),
            },
            None => Err(NO_AUDIO.to_owned()),
        };
        match sent {
            Ok(()) => {
                if let Some(current) = self.preview.current.as_mut() {
                    current.phase = Phase::Playing;
                }
            }
            Err(text) => {
                self.preview.current = None;
                self.warn(text);
            }
        }
    }
}
