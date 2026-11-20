use std::collections::{BTreeMap, HashMap};

use purloom_audio_io::ImportedWav;
use purloom_core::{path_key, AssetId, AssetStatus, History};

use super::exec::Held;
use super::{Replacement, Studio, StudioEvent};
use crate::editor::Editor;
use crate::lifecycle::{asset_notice_text, import_batch, BatchError, ImportBatch, ImportOutcome};

impl Studio {
    pub(super) fn replace(&mut self, replacement: Replacement) {
        self.stop_export();
        let (project, statuses, folder, notices) = match replacement {
            Replacement::Created { folder } => {
                let project = self.exec.created.take().unwrap_or_default();
                (project, BTreeMap::new(), folder, Vec::new())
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
                (opened.project, statuses, opened.folder, texts)
            }
        };
        self.set_midi_arm(None);
        self.project = project;
        self.history = History::new();
        self.editor = Editor::default();
        self.statuses = statuses;
        self.folder = Some(folder.clone());
        self.start_waveforms();
        self.bind_audio();
        self.events.push(StudioEvent::Opened { folder });
        self.warn_batch(notices);
    }

    pub(super) fn commit_import(&mut self, outcomes: Vec<ImportOutcome>) {
        if self.editor.busy() {
            let generation = self.lifecycle.generation();
            self.exec.held.push(Held {
                generation,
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
        let batch = match import_batch(&self.project, &wavs, self.editor.play_start()) {
            Ok(batch) => batch,
            Err(BatchError(text)) => ImportBatch {
                command: None,
                notices: vec![text],
            },
        };
        notices.extend(batch.notices);
        let mut added = 0;
        if let Some(command) = batch.command {
            let applied = self.commit(command);
            notices.extend(applied.message);
            if applied.changed {
                added = self.adopt(wavs);
            }
        }
        let skipped = total - added;
        self.events
            .push(StudioEvent::ImportFinished { added, skipped });
        self.warn_batch(notices);
    }

    fn adopt(&mut self, wavs: Vec<ImportedWav>) -> usize {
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
                self.waveform_worker().insert(id, wav.pyramid);
            }
        }
        added
    }
}
