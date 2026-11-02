mod common;

use std::fs;
use std::process::Command;

use common::TestDirectory;

#[test]
fn public_opening_requires_asset_checks() {
    let directory = TestDirectory::new();
    let executable = std::env::current_exe().unwrap();
    let dependencies = executable.parent().unwrap();
    let library = fs::read_dir(dependencies)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("libpurloom_core-")
                && path
                    .extension()
                    .is_some_and(|extension| extension == "rlib")
        })
        .max_by_key(|path| fs::metadata(path).unwrap().modified().unwrap())
        .unwrap();
    let source = directory.path().join("opening.rs");
    let compile = |code| {
        fs::write(&source, code).unwrap();
        Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .arg("--edition=2021")
            .arg("--emit=metadata")
            .arg("--extern")
            .arg(format!("purloom_core={}", library.display()))
            .arg("-L")
            .arg(format!("dependency={}", dependencies.display()))
            .arg("--out-dir")
            .arg(directory.path())
            .arg(&source)
            .output()
            .unwrap()
    };
    let public = compile("fn main() { let _ = purloom_core::open_project(std::path::Path::new(\"project.purloom\")); }");
    assert!(
        public.status.success(),
        "{}",
        String::from_utf8_lossy(&public.stderr)
    );
    let unchecked = compile("fn main() { let _ = purloom_core::load_from_str(\"{}\"); }");
    assert!(
        !unchecked.status.success(),
        "unchecked public opening compiled successfully"
    );
    assert!(String::from_utf8_lossy(&unchecked.stderr).contains("E0603"));
}
