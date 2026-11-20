use std::path::PathBuf;

use purloom_core::{
    Command, DeviceId, Error, InvariantViolation, ModuleKind, Project, SuiteDef, SUITE_KIND,
};

use super::exec::Flight;
use super::lifecycle::BUSY;
use super::{Studio, StudioEvent, NO_PROJECT};
use crate::editor::Applied;
use crate::lifecycle::{project_file, Job, SuiteFile};

pub use crate::lifecycle::SuiteInsertTarget;

fn check_target(project: &Project, target: SuiteInsertTarget) -> purloom_core::Result<()> {
    match target {
        SuiteInsertTarget::Track { track, position } => {
            let track = project
                .tracks()
                .iter()
                .find(|entry| entry.id == track)
                .ok_or(Error::MissingTrack(track))?;
            if position > track.devices.len() {
                return Err(Error::InvariantViolation(
                    InvariantViolation::DevicePosition,
                ));
            }
        }
        SuiteInsertTarget::Suite { owner } => {
            let device = project.device(owner).ok_or(Error::MissingDevice(owner))?;
            if device.inner.is_none() {
                return Err(Error::InvariantViolation(InvariantViolation::NotASuite));
            }
        }
    }
    Ok(())
}

impl Studio {
    pub fn save_suite(&mut self, source: DeviceId, path: PathBuf) -> Applied {
        let dispatched = (|| {
            self.suite_file_ready()?;
            let def = self
                .project
                .capture_suite(source)
                .map_err(|error| error.to_string())?;
            let document = project_file(self.folder.as_deref().ok_or(NO_PROJECT)?);
            let file = SuiteFile {
                generation: self.generation(),
                path,
                target: source,
            };
            let job = Job::SaveSuite {
                file: file.clone(),
                document,
                def: Box::new(def),
            };
            self.dispatch_suite_file(job, Flight::SuiteSave(file));
            Ok(())
        })();
        Applied {
            message: dispatched.err(),
            ..Applied::default()
        }
    }

    pub fn insert_suite(&mut self, target: SuiteInsertTarget, path: PathBuf) -> Applied {
        let dispatched = (|| {
            self.suite_file_ready()?;
            check_target(&self.project, target).map_err(|error| error.to_string())?;
            let file = SuiteFile {
                generation: self.generation(),
                path,
                target,
            };
            self.dispatch_suite_file(Job::LoadSuite(file.clone()), Flight::SuiteLoad(file));
            Ok(())
        })();
        Applied {
            message: dispatched.err(),
            ..Applied::default()
        }
    }

    fn suite_file_ready(&self) -> Result<(), String> {
        if !self.is_open() {
            return Err(NO_PROJECT.to_owned());
        }
        if self.lifecycle.replacing_or_closing() {
            return Err(BUSY.to_owned());
        }
        Ok(())
    }

    fn dispatch_suite_file(&mut self, job: Job, flight: Flight) {
        for input in self.exec.dispatch(job, flight) {
            self.feed(input);
        }
    }

    pub(super) fn finish_suite_insert(
        &mut self,
        file: SuiteFile<SuiteInsertTarget>,
        loaded: Result<Box<SuiteDef>, String>,
    ) {
        let result = if !self.is_open() || file.generation != self.generation() {
            Err("The project changed before the suite could be inserted.".to_owned())
        } else if self.lifecycle.replacing_or_closing() {
            Err("The project is being replaced or closed.".to_owned())
        } else {
            loaded.and_then(|def| self.commit_suite_insert(file.target, *def))
        };
        self.events.push(StudioEvent::SuiteInsertFinished {
            generation: file.generation,
            path: file.path,
            target: file.target,
            result,
        });
    }

    fn commit_suite_insert(
        &mut self,
        target: SuiteInsertTarget,
        def: SuiteDef,
    ) -> Result<DeviceId, String> {
        check_target(&self.project, target).map_err(|error| error.to_string())?;
        let kind = ModuleKind::new(SUITE_KIND).map_err(|error| error.to_string())?;
        let module_version = def.suite_version;
        let params = Default::default();
        let command = match target {
            SuiteInsertTarget::Track { track, position } => Command::AddSuiteDevice {
                track,
                position,
                kind,
                module_version,
                params,
                inner: def.suite,
            },
            SuiteInsertTarget::Suite { owner } => Command::AddNode {
                owner,
                kind,
                module_version,
                params,
                inner: Some(def.suite),
            },
        };
        let applied = self.commit(command);
        if !applied.changed {
            return Err(applied
                .message
                .unwrap_or_else(|| "The suite could not be inserted.".to_owned()));
        }
        Ok(DeviceId(applied.changes.created[0]))
    }
}
