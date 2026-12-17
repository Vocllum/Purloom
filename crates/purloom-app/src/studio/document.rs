use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, io};

use purloom_audio_io::{ImportedWav, ParentDirectory};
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
        let reopening = self
            .folder
            .as_deref()
            .is_some_and(|left| same_folder(left, &folder));
        let dirty = self.history.is_dirty() || self.file_ahead.is_some();
        let discarded = self.folder.clone().filter(|_| !reopening && dirty);
        self.set_midi_arm(None);
        self.comp_audition.clear();
        self.project = project;
        self.disconnected_plugins.clear();
        self.revision = self.revision.saturating_add(1);
        self.asset_imports.clear();
        self.history = History::new();
        self.editor = Editor::default();
        self.statuses = statuses;
        self.folder = Some(folder.clone());
        self.retire_previous_recovery(discarded);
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
            if reopening && dirty {
                self.request_recovery_probe();
            } else {
                self.offer_recovery(probe);
            }
        }
    }

    pub(super) fn commit_import(
        &mut self,
        destination: ImportDestination,
        outcomes: Vec<ImportOutcome>,
    ) {
        if self.edit_in_progress() {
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
        let mut recovered = BTreeSet::new();
        for outcome in outcomes {
            match outcome.result {
                Ok(wav) => {
                    if destination == ImportDestination::ArrangementWithRecovery
                        && crate::lifecycle::partial_file(&outcome.source)
                    {
                        recovered.insert(path_key(&wav.rel_path));
                    }
                    wavs.push(wav);
                }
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
        if added != 0
            && !recovered.is_empty()
            && self.project.assets().values().any(|a| {
                recovered.contains(&path_key(&a.rel_path))
                    && self.statuses.get(&a.id) == Some(&AssetStatus::Ok)
            })
        {
            self.events.push(StudioEvent::Notice {
                kind: super::NoticeKind::Info,
                text: "已从完整帧恢复 WAV 副本，原文件未改动。请核对录音结尾。".into(),
            });
        }
        self.warn_batch(notices);
    }

    pub fn save_as(&mut self, folder: std::path::PathBuf) -> Result<(), String> {
        if self.insert_job_pending() {
            return Err(super::saved_insert::SAVE_BUSY.to_owned());
        }
        if !self.is_open() {
            return Err(super::NO_PROJECT.to_owned());
        }
        let jobs = self.jobs();
        if self.lifecycle.busy()
            || jobs.suite_files != 0
            || (jobs.importing != 0 && self.edit_in_progress())
        {
            return Err(super::lifecycle::BUSY.to_owned());
        }
        if folder.as_os_str().is_empty() {
            return Err("target project folder must not be empty".to_owned());
        }
        crate::lifecycle::validate_project_destination(&folder).map_err(|e| e.to_string())?;
        if jobs.importing != 0 {
            self.drain_worker();
        }
        self.publish_project_copy(&folder)
            .map_err(|error| format!("另存工程到 {} 时出错，{error}", folder.display()))?;

        let left = self.folder.replace(folder.clone());
        self.file_ahead = None;
        self.history.mark_saved();
        self.lifecycle.replace_open();
        let had_take_audition = !self.comp_audition.is_empty();
        self.comp_audition.clear();
        self.retire_previous_recovery(left.filter(|left| !same_folder(left, &folder)));
        self.revision = self.revision.saturating_add(1);
        self.seed_library_roots();
        self.start_waveforms();
        if self.plugin_records.is_empty() && self.plugin_states.is_empty() {
            self.bind_audio();
        } else {
            self.refresh_frozen_tracks();
            if had_take_audition {
                self.publish_playback_project(&purloom_core::ChangeSet {
                    global: true,
                    ..purloom_core::ChangeSet::default()
                });
            }
            if let Some(port) = self.audio.port() {
                port.rebase_media_root(&folder);
            }
        }
        self.events.push(StudioEvent::Opened { folder });
        self.events.push(StudioEvent::Saved);
        Ok(())
    }

    fn publish_project_copy(&self, folder: &Path) -> io::Result<()> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let parent = folder
            .parent()
            .ok_or_else(|| io::Error::other("请选择工程文件夹"))?;
        fs::create_dir_all(parent)?;
        let existing = match fs::symlink_metadata(folder) {
            Ok(meta) if meta.is_dir() && fs::read_dir(folder)?.next().transpose()?.is_none() => {
                Some(meta)
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "请选择空文件夹",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let directory = ParentDirectory::open(folder)?;
        let stage = parent.join(format!(
            ".purloom-save-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&stage)?;
        let result = self.stage_project_copy(&stage).and_then(|()| {
            if let Some(meta) = existing {
                fs::set_permissions(&stage, meta.permissions())?;
                #[cfg(windows)]
                {
                    // Windows cannot rename a directory over an existing empty directory.
                    fs::remove_dir(folder)?;
                    return fs::rename(&stage, folder).inspect_err(|_| {
                        let _ = fs::create_dir(folder);
                    });
                }
            }
            fs::rename(&stage, folder)
        });
        if let Err(error) = result {
            let _ = fs::remove_dir_all(&stage);
            return Err(error);
        }
        directory.sync().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("副本已写入，但无法同步父目录，{error}"),
            )
        })
    }

    fn stage_project_copy(&self, stage: &Path) -> io::Result<()> {
        fs::create_dir(stage.join(crate::lifecycle::MEDIA_DIR))?;
        purloom_core::save_atomic(&self.project, crate::lifecycle::project_file(stage))
            .map_err(io::Error::other)?;
        let media: BTreeSet<_> = self
            .project
            .assets()
            .values()
            .chain(self.history.restorable_assets())
            .map(|asset| (asset.rel_path.as_str(), asset.content_hash.as_str()))
            .collect();
        if media.is_empty() {
            return Ok(());
        }
        let root = self
            .folder()
            .ok_or_else(|| io::Error::other(super::NO_PROJECT))?
            .canonicalize()?;
        let recovery = root.join(crate::lifecycle::recovery::RECOVERY_DIR_NAME);
        for (path, expected) in media {
            let src = root.join(path).canonicalize().map_err(|error| {
                io::Error::new(error.kind(), format!("无法读取 {path}，{error}"))
            })?;
            if !src.starts_with(&root) || !src.is_file() {
                return Err(io::Error::other(format!("无效的工程音频文件 {path}")));
            }
            let first = path
                .split_once('/')
                .map_or(path, |(dir, _)| dir)
                .to_ascii_lowercase();
            if src.starts_with(&recovery)
                || first == crate::lifecycle::recovery::RECOVERY_DIR_NAME
                || matches!(
                    first.strip_prefix(crate::lifecycle::PROJECT_FILE),
                    Some("" | ".lock" | ".bak" | ".bak.1" | ".bak.2")
                )
            {
                return Err(io::Error::other(format!("工程音频占用了保留路径 {path}")));
            }
            let dst = stage.join(path);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = fs::File::create_new(&dst)?;
            io::copy(&mut fs::File::open(src)?, &mut output)?;
            output.sync_all()?;
            drop(output);
            if purloom_core::hash_file(&dst).map_err(io::Error::other)? != expected {
                return Err(io::Error::other(format!("音频文件内容已更改 {path}")));
            }
            for entry in dst.ancestors().take_while(|entry| *entry != stage) {
                ParentDirectory::open(entry)?.sync()?;
            }
        }
        Ok(())
    }

    fn import_plan(
        &mut self,
        destination: &ImportDestination,
        wavs: &[ImportedWav],
    ) -> Result<ImportBatch, String> {
        let placement = match destination {
            ImportDestination::Arrangement | ImportDestination::ArrangementWithRecovery => {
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

fn same_folder(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::same_folder;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "purloom-same-folder-{label}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_folder_is_the_same_as_itself_and_unlike_another() {
        let scratch = Scratch::new("plain");
        let one = scratch.0.join("one");
        let two = scratch.0.join("two");
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();

        assert!(same_folder(&one, &one));
        assert!(!same_folder(&one, &two));
    }

    #[test]
    fn two_spellings_of_one_folder_are_the_same() {
        let scratch = Scratch::new("spellings");
        let one = scratch.0.join("one");
        fs::create_dir(&one).unwrap();
        let roundabout = scratch.0.join("one").join("..").join("one");

        assert!(same_folder(&one, &roundabout));
        assert!(same_folder(&roundabout, &one));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_and_the_folder_it_points_to_are_the_same() {
        let scratch = Scratch::new("link");
        let real = scratch.0.join("real");
        fs::create_dir(&real).unwrap();
        let link = scratch.0.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        assert!(same_folder(&real, &link));
        assert!(same_folder(&link, &real));
    }

    #[test]
    fn folders_that_cannot_be_resolved_are_compared_by_their_text() {
        let gone = Path::new("/purloom/no/such/folder");

        assert!(same_folder(gone, gone));
        assert!(!same_folder(gone, Path::new("/purloom/no/such/other")));
    }
}
