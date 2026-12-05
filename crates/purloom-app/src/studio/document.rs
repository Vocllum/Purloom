use std::collections::{BTreeMap, HashMap};

use purloom_audio_io::ImportedWav;
use purloom_core::{path_key, AssetId, AssetStatus, History};

use super::exec::Held;
use super::{RecordingError, Replacement, Studio, StudioEvent};
use crate::editor::Editor;
use crate::lifecycle::{
    asset_notice_text, import_batch, plan_import, BatchError, ImportBatch, ImportDestination,
    ImportOutcome, ImportPlacement,
};

impl Studio {
    pub(super) fn replace(&mut self, replacement: Replacement) {
        self.stop_export();
        self.stop_preview();
        self.clear_suggestion_audition();
        self.end_recording(RecordingError::TargetChanged);
        let (project, statuses, folder, notices, recovery) = match replacement {
            Replacement::Created { folder } => {
                let project = self
                    .exec
                    .created
                    .take()
                    .unwrap_or_else(crate::lifecycle::fresh_project);
                (project, BTreeMap::new(), folder, Vec::new(), None)
            }
            Replacement::Opened(opened) => {
                let assets = opened.project.assets().keys();
                let mut statuses: BTreeMap<AssetId, AssetStatus> =
                    assets.map(|id| (*id, AssetStatus::Ok)).collect();
                let texts: Vec<String> = opened
                    .statuses
                    .iter()
                    .map(|notice| asset_notice_text(&opened.project, notice.id, &notice.status))
                    .collect();
                statuses.extend(opened.statuses.into_iter().map(|n| (n.id, n.status)));
                (
                    opened.project,
                    statuses,
                    opened.folder,
                    texts,
                    Some(opened.recovery),
                )
            }
        };
        let discarded = self.folder.clone().filter(|left| {
            *left != folder && (self.history.is_dirty() || self.file_ahead.is_some())
        });
        self.set_midi_arm(None);
        self.project = project;
        self.revision = self.revision.saturating_add(1);
        self.asset_imports.clear();
        self.history = History::new();
        self.editor = Editor::default();
        self.statuses = statuses;
        self.folder = Some(folder.clone());
        if let Some(left) = discarded {
            let _ = Self::clear_recovery(&left);
        }
        self.waves = None;
        self.retained_peaks.clear();
        self.opened_wave_keys.clear();
        self.master_peak_cache = None;
        self.meter_bank.reset();
        self.active_device_presets.clear();
        self.seed_library_roots();
        self.start_waveforms();
        self.bind_audio();
        self.events.push(StudioEvent::Opened { folder });
        self.warn_batch(notices);
        if let Some(probe) = recovery {
            self.offer_recovery(probe);
        }
    }

    pub(super) fn commit_import(
        &mut self,
        destination: ImportDestination,
        outcomes: Vec<ImportOutcome>,
    ) {
        if self.editor.busy() {
            let generation = self.lifecycle.generation();
            self.exec.held.push(Held {
                generation,
                destination,
                outcomes,
            });
            return;
        }
        let total = outcomes.len();
        let (mut wavs, mut notices) = (Vec::new(), Vec::new());
        for outcome in outcomes {
            match outcome.result {
                Ok(wav) => wavs.push(wav),
                Err(text) => notices.push(text),
            }
        }
        let added = match self.import_plan(&destination, &wavs) {
            Ok(batch) => {
                notices.extend(batch.notices);
                let accepted = batch.command.is_none_or(|command| {
                    let applied = self.commit(command);
                    notices.extend(applied.message);
                    applied.changed
                });
                if accepted {
                    self.adopt(wavs)
                } else {
                    0
                }
            }
            Err(text) => {
                notices.push(text);
                0
            }
        };
        let skipped = total - added;
        self.events
            .push(StudioEvent::ImportFinished { added, skipped });
        self.warn_batch(notices);
    }

    pub fn save_as(&mut self, folder: std::path::PathBuf) -> Result<(), String> {
        if !self.is_open() {
            return Err(super::NO_PROJECT.to_owned());
        }
        if self.lifecycle.busy() {
            return Err(super::lifecycle::BUSY.to_owned());
        }
        if folder.as_os_str().is_empty() {
            return Err("target project folder must not be empty".to_owned());
        }
        let target_file = crate::lifecycle::project_file(&folder);
        std::fs::create_dir_all(&folder)
            .map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
        let media_dir = folder.join(crate::lifecycle::MEDIA_DIR);
        std::fs::create_dir_all(&media_dir)
            .map_err(|e| format!("cannot create {}: {e}", media_dir.display()))?;

        if let Some(old_folder) = self.folder.clone() {
            if old_folder != folder {
                let old_canon = std::fs::canonicalize(&old_folder).ok();
                let new_canon = std::fs::canonicalize(&folder).ok();
                if old_canon.is_none() || old_canon != new_canon {
                    for asset in self.project.assets().values() {
                        let src = old_folder.join(&asset.rel_path);
                        let dst = folder.join(&asset.rel_path);
                        if src.is_file() && src != dst {
                            if let Some(parent) = dst.parent() {
                                std::fs::create_dir_all(parent).map_err(|e| {
                                    format!("cannot create {}: {e}", parent.display())
                                })?;
                            }
                            std::fs::copy(&src, &dst).map_err(|e| {
                                format!(
                                    "cannot copy asset {} to {}: {e}",
                                    src.display(),
                                    dst.display()
                                )
                            })?;
                        }
                    }
                }
            }
        }

        purloom_core::save_atomic(&self.project, &target_file)
            .map_err(|e| format!("cannot save {}: {e}", target_file.display()))?;

        self.settle_checkpoint();
        let left = self.folder.replace(folder.clone());
        self.file_ahead = None;
        self.history.mark_saved();
        self.lifecycle.replace_open();
        let _ = Self::clear_recovery(&folder);
        if let Some(left) = left.filter(|left| *left != folder) {
            let _ = Self::clear_recovery(&left);
        }
        self.revision = self.revision.saturating_add(1);
        self.seed_library_roots();
        self.start_waveforms();
        self.bind_audio();
        self.events.push(StudioEvent::Opened { folder });
        self.events.push(StudioEvent::Saved);
        Ok(())
    }

    fn import_plan(
        &mut self,
        destination: &ImportDestination,
        wavs: &[ImportedWav],
    ) -> Result<ImportBatch, String> {
        let placement = match destination {
            ImportDestination::Arrangement => {
                return import_batch(&self.project, wavs, self.editor.play_start())
                    .map_err(|BatchError(text)| text);
            }
            ImportDestination::ProjectAssets => {
                self.check_import_project(self.generation())?;
                ImportPlacement::ProjectAssets
            }
            ImportDestination::DeviceAsset(selection) => {
                self.finish_selection(selection)?;
                let selection = &selection.0;
                ImportPlacement::DeviceAsset {
                    id: selection.device,
                    slot: &selection.slot,
                    previous: selection.previous,
                }
            }
        };
        Ok(plan_import(&self.project, wavs, placement))
    }

    pub(super) fn adopt(&mut self, wavs: Vec<ImportedWav>) -> usize {
        let assets = self.project.assets().values();
        let ids: HashMap<String, AssetId> = assets
            .map(|asset| (path_key(&asset.rel_path), asset.id))
            .collect();
        let mut added = 0;
        for wav in wavs.into_iter().filter(|wav| wav.frames > 0) {
            added += 1;
            let Some(id) = ids.get(&path_key(&wav.rel_path)).copied() else {
                continue;
            };
            let kept = self.statuses.get(&id);
            let changed = matches!(
                kept,
                Some(AssetStatus::HashMismatch | AssetStatus::Unreadable(_))
            );
            if !changed {
                self.statuses.insert(id, AssetStatus::Ok);
                let pyramid = std::sync::Arc::new(wav.pyramid);
                self.retain_peak(id, std::sync::Arc::clone(&pyramid));
                self.waveform_worker().insert(id, (*pyramid).clone());
            }
        }
        added
    }
}
