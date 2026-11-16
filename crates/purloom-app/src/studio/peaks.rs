use std::path::Path;
use std::sync::Arc;

use purloom_core::{AssetId, AssetStatus};

use super::Studio;
use crate::waveforms::{PyramidRequest, PyramidState, PyramidWorker};

impl Studio {
    pub fn start_waveforms(&mut self) {
        let requests = self.waveform_requests();
        self.waveform_worker().open(requests);
    }

    pub fn waveform_state(&self, asset: AssetId) -> Option<&PyramidState> {
        self.waves.as_ref()?.state(asset)
    }

    pub fn pending_waveforms(&self) -> usize {
        self.waves.as_ref().map_or(0, PyramidWorker::pending)
    }

    pub(crate) fn start_waveforms_with(&mut self, wake: impl Fn() + Send + 'static) {
        let requests = self.waveform_requests();
        let mut worker = PyramidWorker::start_with_wake(wake);
        worker.open(requests);
        self.waves = Some(worker);
    }

    pub(crate) fn wait_waveforms(&mut self) {
        if let Some(worker) = self.waves.as_mut() {
            worker.wait();
        }
    }

    pub(crate) fn poll_waveforms(&mut self) {
        if let Some(worker) = self.waves.as_mut() {
            worker.poll();
        }
    }

    pub(super) fn waveform_worker(&mut self) -> &mut PyramidWorker {
        let wake = &self.exec.wake;
        self.waves.get_or_insert_with(|| {
            let wake = Arc::clone(wake);
            PyramidWorker::start_with_wake(move || wake())
        })
    }

    fn waveform_requests(&self) -> Vec<PyramidRequest> {
        let folder = self.folder.as_deref().unwrap_or(Path::new(""));
        let assets = self.project.assets().values();
        assets
            .filter(|asset| self.statuses.get(&asset.id) == Some(&AssetStatus::Ok))
            .map(|asset| PyramidRequest {
                asset: asset.id,
                path: folder.join(&asset.rel_path),
            })
            .collect()
    }
}
