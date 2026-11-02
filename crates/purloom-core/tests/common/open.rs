use purloom_core::{open_project, Error, Project};

use crate::common::TestDirectory;

pub fn open_from_string(source: &str) -> Result<Project, Error> {
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    std::fs::write(&path, source)?;
    open_project(&path).map(|opened| opened.project)
}
