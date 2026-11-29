use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use crate::evidence::{Artifact, Error, CANCELLED};

fn check_cancel(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Acquire) {
        Err(CANCELLED)
    } else {
        Ok(())
    }
}

pub(crate) fn workspace_root() -> Option<PathBuf> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent()?.parent()?;
    root.join("crates").is_dir().then(|| root.to_path_buf())
}

pub(crate) fn verify(include_docs_research: bool, cancel: &AtomicBool) -> Result<Artifact, Error> {
    check_cancel(cancel)?;
    let root = workspace_root().ok_or(Error(
        "UNAVAILABLE",
        "Workspace source tree is not present for manifest verification",
    ))?;
    verify_at(&root, include_docs_research, cancel)
}

pub(crate) fn verify_at(
    repo: &Path,
    include_docs_research: bool,
    cancel: &AtomicBool,
) -> Result<Artifact, Error> {
    check_cancel(cancel)?;
    let crates_dir = repo.join("crates");
    if !crates_dir.is_dir() {
        return Err(Error(
            "UNAVAILABLE",
            "Workspace crates directory is not present for manifest verification",
        ));
    }

    let crates_forbidden = [
        concat!("Bitwig-", "Code-Map"),
        concat!("bitwig", "-map"),
        concat!("research/", "assets"),
        concat!("research/", "evidence"),
        concat!("0x", "140"),
        concat!("decomp", "iled"),
    ];

    let mut violations = Vec::new();
    let mut crate_files = Vec::new();
    collect_files(&crates_dir, &mut crate_files);

    let mut crates_scanned_files = 0_usize;
    for file in crate_files {
        check_cancel(cancel)?;
        let rel = file.strip_prefix(repo).unwrap_or(&file);
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if rel_str.starts_with("crates/purloom-app/tests/e2e_r2_") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        crates_scanned_files += 1;
        for needle in crates_forbidden {
            if text.contains(needle) {
                violations.push(json!({
                    "path": rel_str,
                    "marker": needle,
                }));
            }
        }
    }

    let mut docs_research_files = 0_usize;
    if include_docs_research {
        let research_dir = repo.join("docs/research");
        if !research_dir.is_dir() {
            violations.push(json!({
                "path": "docs/research",
                "marker": "missing_directory",
            }));
        } else {
            let allowed_exts = ["md", "svg", "png", "txt"];
            let universal_forbidden = [
                concat!("0x", "140"),
                concat!("research/", "evidence"),
                concat!("decomp", "iled"),
            ];
            let r2_forbidden = [
                concat!("Bitwig-", "Code-Map"),
                concat!("research/", "assets"),
            ];
            let mut doc_files = Vec::new();
            collect_files(&research_dir, &mut doc_files);
            for file in doc_files {
                check_cancel(cancel)?;
                docs_research_files += 1;
                let rel = file.strip_prefix(repo).unwrap_or(&file);
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                let ext = file
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_default();
                if !allowed_exts.contains(&ext.as_str()) {
                    violations.push(json!({
                        "path": rel_str,
                        "marker": "disallowed_extension",
                    }));
                    continue;
                }
                if ext == "md" || ext == "txt" {
                    let Ok(text) = fs::read_to_string(&file) else {
                        violations.push(json!({
                            "path": rel_str,
                            "marker": "unreadable_utf8",
                        }));
                        continue;
                    };
                    for needle in universal_forbidden {
                        if text.contains(needle) {
                            violations.push(json!({
                                "path": rel_str,
                                "marker": needle,
                            }));
                        }
                    }
                    let is_r2 = file
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("R2-"));
                    if is_r2 {
                        for needle in r2_forbidden {
                            if text.contains(needle) {
                                violations.push(json!({
                                    "path": rel_str,
                                    "marker": needle,
                                }));
                            }
                        }
                    }
                }
            }
        }
    }

    let status = if violations.is_empty() {
        "clean"
    } else {
        "violation"
    };
    let fields = json!({
        "status": status,
        "crates_scanned_files": crates_scanned_files,
        "docs_research_files": docs_research_files,
        "violations": violations,
    });
    Ok(Artifact {
        bytes: Vec::new(),
        fields,
        fault: None,
    })
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("target") {
                continue;
            }
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::support::Directory;

    #[test]
    fn cleanroom_verify_detects_clean_and_violating_trees_with_relative_paths() {
        let dir = Directory::new("cleanroom-unit");
        let root = dir.path();
        fs::create_dir_all(root.join("crates/demo/src")).unwrap();
        fs::create_dir_all(root.join("docs/research")).unwrap();
        fs::write(root.join("crates/demo/src/lib.rs"), "pub fn ok() {}\n").unwrap();
        fs::write(root.join("docs/research/R2-SPEC.md"), "# Cleanroom\n").unwrap();

        let cancel = AtomicBool::new(false);
        let clean = verify_at(root, true, &cancel).unwrap();
        assert_eq!(clean.fields["status"], "clean");
        assert_eq!(clean.fields["crates_scanned_files"], 1);
        assert_eq!(clean.fields["docs_research_files"], 1);
        assert_eq!(clean.fields["violations"], json!([]));

        let bad_marker = concat!("0x", "140", "000");
        fs::write(
            root.join("crates/demo/src/bad.rs"),
            format!("const BAD: &str = \"{bad_marker}\";\n"),
        )
        .unwrap();
        let dirty = verify_at(root, true, &cancel).unwrap();
        assert_eq!(dirty.fields["status"], "violation");
        assert_eq!(
            dirty.fields["violations"],
            json!([{"path": "crates/demo/src/bad.rs", "marker": concat!("0x", "140")}])
        );
    }

    #[test]
    fn cleanroom_verify_honors_cancellation() {
        let dir = Directory::new("cleanroom-cancel");
        fs::create_dir_all(dir.path().join("crates/demo")).unwrap();
        let cancel = AtomicBool::new(true);
        let err = verify_at(dir.path(), false, &cancel).err().unwrap();
        assert_eq!(err, CANCELLED);
    }
}
