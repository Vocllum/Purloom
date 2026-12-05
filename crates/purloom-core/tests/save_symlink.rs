#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use purloom_core::{open_project, save_atomic, Project};

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "purloom-save-symlink-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir(&path).unwrap();
        path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn project_with(track: &str) -> Project {
    let mut project = Project::new();
    project.add_track(track).unwrap();
    project
}

fn first_track(path: &Path) -> String {
    open_project(path).unwrap().project.tracks()[0].name.clone()
}

fn entries(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).unwrap().file_type().is_symlink()
}

#[test]
fn a_symlinked_project_file_stays_a_link_and_the_target_is_updated() {
    let dir = TestDirectory::new("relative");
    let real_dir = dir.folder("real");
    let linked_dir = dir.folder("linked");
    let real = real_dir.join("project.purloom");
    save_atomic(&project_with("Old"), &real).unwrap();
    let link = linked_dir.join("project.purloom");
    symlink("../real/project.purloom", &link).unwrap();

    save_atomic(&project_with("New"), &link).unwrap();

    assert!(is_link(&link));
    assert_eq!(
        fs::read_link(&link).unwrap(),
        Path::new("../real/project.purloom")
    );
    assert_eq!(first_track(&real), "New");
    assert_eq!(first_track(&link), "New");
    assert_eq!(entries(&linked_dir), ["project.purloom"]);
    assert_eq!(first_track(&real_dir.join("project.purloom.bak")), "Old");
}

#[test]
fn an_absolute_link_is_written_through_too() {
    let dir = TestDirectory::new("absolute");
    let real_dir = dir.folder("real");
    let linked_dir = dir.folder("linked");
    let real = real_dir.join("project.purloom");
    save_atomic(&project_with("Old"), &real).unwrap();
    let link = linked_dir.join("project.purloom");
    symlink(&real, &link).unwrap();

    save_atomic(&project_with("New"), &link).unwrap();

    assert!(is_link(&link));
    assert_eq!(first_track(&real), "New");
    assert_eq!(entries(&linked_dir), ["project.purloom"]);
}

#[test]
fn a_chain_of_links_is_followed_to_the_file() {
    let dir = TestDirectory::new("chain");
    let real_dir = dir.folder("real");
    let middle_dir = dir.folder("middle");
    let outer_dir = dir.folder("outer");
    let real = real_dir.join("project.purloom");
    save_atomic(&project_with("Old"), &real).unwrap();
    let middle = middle_dir.join("project.purloom");
    symlink("../real/project.purloom", &middle).unwrap();
    let outer = outer_dir.join("project.purloom");
    symlink("../middle/project.purloom", &outer).unwrap();

    save_atomic(&project_with("New"), &outer).unwrap();

    assert!(is_link(&outer) && is_link(&middle));
    assert_eq!(first_track(&real), "New");
    assert_eq!(entries(&middle_dir), ["project.purloom"]);
    assert_eq!(entries(&outer_dir), ["project.purloom"]);
}

#[test]
fn a_dangling_link_still_fails_and_changes_nothing() {
    let dir = TestDirectory::new("dangling");
    let link = dir.0.join("project.purloom");
    symlink("missing.purloom", &link).unwrap();

    assert!(save_atomic(&project_with("New"), &link).is_err());

    assert!(is_link(&link));
    assert_eq!(entries(&dir.0), ["project.purloom"]);
}
