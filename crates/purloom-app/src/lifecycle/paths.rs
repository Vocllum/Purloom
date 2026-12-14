use std::fmt;
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

use purloom_core::{save_new_atomic, Command, EdgeFadeMode, EdgeFades, Project};

use super::texts::{file_label, save_error_text, short};

pub const PROJECT_FILE: &str = "project.purloom";
pub const MEDIA_DIR: &str = "media";
pub const NEW_PROJECT_EDGE_FADES: EdgeFades = EdgeFades {
    length_us: 2_000,
    mode: EdgeFadeMode::OnDemand,
};

#[derive(Debug)]
pub enum LifecycleError {
    NotADirectory(PathBuf),
    LinkToFile(PathBuf),
    NotEmpty(PathBuf),
    ProjectExists(PathBuf),
    NoProjectFile(PathBuf),
    NotARegularFile(PathBuf),
    ParentOfMissing(PathBuf),
    RecoveryFolder(PathBuf),
    Io {
        path: PathBuf,
        source: io::Error,
    },
    Save {
        folder: PathBuf,
        source: purloom_core::Error,
    },
}

impl fmt::Display for LifecycleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotADirectory(path) => {
                write!(formatter, "\"{}\" is not a folder", file_label(path))
            }
            Self::LinkToFile(path) => write!(
                formatter,
                "\"{}\" is a link that does not lead to a folder",
                file_label(path)
            ),
            Self::NotEmpty(path) => write!(
                formatter,
                "\"{}\" is not empty; choose an empty folder",
                file_label(path)
            ),
            Self::ProjectExists(path) => write!(
                formatter,
                "\"{}\" already holds a project; open it instead",
                file_label(path)
            ),
            Self::NoProjectFile(path) => write!(
                formatter,
                "\"{}\" holds no {PROJECT_FILE} file",
                file_label(path)
            ),
            Self::NotARegularFile(path) => write!(
                formatter,
                "the {PROJECT_FILE} in \"{}\" is not a regular file",
                file_label(path)
            ),
            Self::ParentOfMissing(path) => write!(
                formatter,
                "\"{}\" cannot be created: \"..\" follows a folder that does not exist",
                file_label(path)
            ),
            Self::RecoveryFolder(path) => write!(
                formatter,
                "不能把工程保存在自动恢复目录中，请为“{}”选择其他位置",
                file_label(path)
            ),
            Self::Io { path, source } => write!(
                formatter,
                "cannot use \"{}\": {}",
                file_label(path),
                short(&source.to_string())
            ),
            Self::Save { folder, source } => formatter.write_str(&save_error_text(folder, source)),
        }
    }
}

impl std::error::Error for LifecycleError {}

pub fn project_file(folder: &Path) -> PathBuf {
    folder.join(PROJECT_FILE)
}

pub fn resolve_input_project_file(path: &Path) -> PathBuf {
    if path.is_dir() {
        project_file(path)
    } else {
        path.to_path_buf()
    }
}

pub fn project_folder(file: &Path) -> &Path {
    file.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub fn fresh_project() -> Project {
    let mut project = Project::new();
    project
        .apply(Command::SetEdgeFades(NEW_PROJECT_EDGE_FADES))
        .expect("the new-project edge fades are within range");
    project
}

pub(crate) fn validate_project_destination(folder: &Path) -> Result<(), LifecycleError> {
    use super::recovery::RECOVERY_DIR_NAME;

    if folder.as_os_str().is_empty() {
        return Err(LifecycleError::NotADirectory(folder.to_path_buf()));
    }
    let reserved = |path: &Path| {
        path.iter()
            .any(|part| part.eq_ignore_ascii_case(RECOVERY_DIR_NAME))
    };
    if reserved(folder) {
        return Err(LifecycleError::RecoveryFolder(folder.to_path_buf()));
    }
    for ancestor in folder.ancestors() {
        let path = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        match fs::canonicalize(path) {
            Ok(real) if reserved(&real) => {
                return Err(LifecycleError::RecoveryFolder(folder.to_path_buf()))
            }
            Ok(_) => break,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(LifecycleError::Io {
                    path: path.to_path_buf(),
                    source,
                })
            }
        }
    }
    Ok(())
}

pub fn create_project(folder: &Path) -> Result<Project, LifecycleError> {
    validate_project_destination(folder)?;
    let created = prepare_folder(folder)?;
    write_fresh_project(folder).inspect_err(|_| remove_created(&created))
}

fn write_fresh_project(folder: &Path) -> Result<Project, LifecycleError> {
    let project = fresh_project();
    match save_new_atomic(&project, project_file(folder)) {
        Ok(true) => Ok(project),
        Ok(false) => Err(LifecycleError::ProjectExists(folder.to_path_buf())),
        Err(source) => Err(LifecycleError::Save {
            folder: folder.to_path_buf(),
            source,
        }),
    }
}

pub fn open_folder(folder: &Path) -> Result<PathBuf, LifecycleError> {
    if folder.as_os_str().is_empty() {
        return Err(LifecycleError::NoProjectFile(folder.to_path_buf()));
    }
    let file = project_file(folder);
    match fs::metadata(&file) {
        Ok(metadata) if metadata.is_file() => Ok(file),
        Ok(_) => Err(LifecycleError::NotARegularFile(folder.to_path_buf())),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Err(LifecycleError::NoProjectFile(folder.to_path_buf()))
        }
        Err(source) => Err(LifecycleError::Io { path: file, source }),
    }
}

fn prepare_folder(folder: &Path) -> Result<Vec<PathBuf>, LifecycleError> {
    match fs::symlink_metadata(folder) {
        Ok(metadata) => {
            check_existing(folder, &metadata)?;
            Ok(Vec::new())
        }
        Err(error) if error.kind() == ErrorKind::NotFound => create_missing(folder),
        Err(source) => Err(LifecycleError::Io {
            path: folder.to_path_buf(),
            source,
        }),
    }
}

fn check_existing(folder: &Path, metadata: &Metadata) -> Result<(), LifecycleError> {
    let resolved = if metadata.file_type().is_symlink() {
        match fs::metadata(folder) {
            Ok(target) if target.is_dir() => target,
            _ => return Err(LifecycleError::LinkToFile(folder.to_path_buf())),
        }
    } else {
        metadata.clone()
    };
    if !resolved.is_dir() {
        return Err(LifecycleError::NotADirectory(folder.to_path_buf()));
    }
    if fs::symlink_metadata(project_file(folder)).is_ok() {
        return Err(LifecycleError::ProjectExists(folder.to_path_buf()));
    }
    let io_error = |source| LifecycleError::Io {
        path: folder.to_path_buf(),
        source,
    };
    match fs::read_dir(folder).map_err(io_error)?.next() {
        None => Ok(()),
        Some(Ok(_)) => Err(LifecycleError::NotEmpty(folder.to_path_buf())),
        Some(Err(source)) => Err(io_error(source)),
    }
}

fn create_missing(folder: &Path) -> Result<Vec<PathBuf>, LifecycleError> {
    let mut missing: Vec<PathBuf> = folder
        .ancestors()
        .take_while(|path| !path.as_os_str().is_empty() && fs::symlink_metadata(path).is_err())
        .map(Path::to_path_buf)
        .collect();
    missing.reverse();
    if missing
        .iter()
        .any(|path| path.components().next_back() == Some(Component::ParentDir))
    {
        return Err(LifecycleError::ParentOfMissing(folder.to_path_buf()));
    }
    match fs::create_dir_all(folder) {
        Ok(()) => Ok(missing),
        Err(source) => {
            remove_created(&missing);
            Err(LifecycleError::Io {
                path: folder.to_path_buf(),
                source,
            })
        }
    }
}

fn remove_created(created: &[PathBuf]) {
    for path in created.iter().rev() {
        let _ = fs::remove_dir(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{Services, Studio};

    #[test]
    fn new_project_cannot_replace_a_save_as_published_after_folder_preparation() {
        const SOURCE: &str = "PURLOOM_TEST_NEW_VS_SAVE_AS";
        if let Some(path) = std::env::var_os(SOURCE) {
            let source = PathBuf::from(path);
            let mut studio = Studio::open_folder(&source, Services::headless()).unwrap();
            studio.save_as(source.with_file_name("target")).unwrap();
            return;
        }

        let root = std::env::temp_dir().join(format!("purloom-create-copy-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let source = root.join("source");
        let target = root.join("target");
        let mut project = create_project(&source).unwrap();
        project.add_track("Recorded piano").unwrap();
        purloom_core::save_atomic(&project, project_file(&source)).unwrap();

        prepare_folder(&target).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(SOURCE, &source)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let file = project_file(&target);
        let published = fs::read(&file).unwrap();
        assert_eq!(purloom_core::open_project(&file).unwrap().project, project);
        let result = write_fresh_project(&target);
        let unchanged = fs::read(&file).unwrap() == published;
        fs::remove_dir_all(root).unwrap();
        assert!(unchanged, "new project overwrote the published copy");
        assert!(matches!(result, Err(LifecycleError::ProjectExists(_))));
    }
}
