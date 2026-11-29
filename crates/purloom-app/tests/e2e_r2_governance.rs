mod e2e_r2_support;

use std::fs;
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use e2e_r2_support::{
    cleanroom_scan_crates, cleanroom_scan_docs_research, cleanroom_scan_scripts, mirror_root,
    repo_root, run_purloom_str, sha256_file_hex, walk_files, workspace_crate_names,
};

#[test]
fn t1_e1_01_cleanroom_crate_scan() {
    let repo = repo_root();
    cleanroom_scan_crates(&repo)
        .expect("crates/ must remain free of proprietary/research artifacts");
    cleanroom_scan_scripts(&repo)
        .expect("scripts/ must remain free of proprietary/research artifacts");
}

#[test]
fn t1_e1_02_cleanroom_docs_research_scan() {
    let repo = repo_root();
    let count = cleanroom_scan_docs_research(&repo)
        .expect("docs/research/ must contain only cleanroom files");
    assert!(
        count >= 10,
        "expected >= 10 cleanroom files in docs/research/, found {count}"
    );
}

#[test]
fn t1_e1_03_default_linux_audio_isolation() {
    let repo = repo_root();
    let app_toml = fs::read_to_string(repo.join("crates/purloom-app/Cargo.toml"))
        .expect("read purloom-app/Cargo.toml");
    assert!(
        app_toml.contains("linux-audio = [\"dep:cpal\", \"dep:midir\"]"),
        "linux-audio feature must gate cpal and midir as optional"
    );
    assert!(
        app_toml.contains("optional = true"),
        "Linux audio backends must be marked optional"
    );

    if cfg!(target_os = "linux") {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = Command::new(cargo)
            .current_dir(&repo)
            .args([
                "tree",
                "--locked",
                "-p",
                "purloom-app",
                "--target",
                "x86_64-unknown-linux-gnu",
                "-e",
                "normal",
            ])
            .output()
            .expect("run cargo tree");
        assert!(
            out.status.success(),
            "cargo tree failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let tree = String::from_utf8_lossy(&out.stdout);
        for forbidden in ["cpal", "midir", "alsa"] {
            assert!(
                !tree.contains(forbidden),
                "default Linux purloom-app dependency tree must exclude {forbidden}:\n{tree}"
            );
        }
    }
}

#[test]
fn t1_e1_04_workspace_crate_layering() {
    let repo = repo_root();
    let crates = workspace_crate_names(&repo);
    for required in [
        "purloom-core",
        "purloom-audio-io",
        "purloom-engine",
        "purloom-canvas",
        "purloom-dsp",
        "purloom-devices",
        "purloom-gfx",
        "purloom-ui",
        "purloom-app",
        "purloom-mcp",
    ] {
        assert!(
            crates.iter().any(|c| c == required),
            "missing workspace crate {required} in {crates:?}"
        );
    }

    let deps_section = |toml: &str| -> String {
        toml.split("[dependencies]")
            .nth(1)
            .unwrap_or_default()
            .to_owned()
    };

    let core_toml =
        fs::read_to_string(repo.join("crates/purloom-core/Cargo.toml")).expect("purloom-core");
    assert!(
        !deps_section(&core_toml).contains("purloom-"),
        "purloom-core must not depend on any sibling workspace crate"
    );

    let dsp_toml =
        fs::read_to_string(repo.join("crates/purloom-dsp/Cargo.toml")).expect("purloom-dsp");
    assert!(
        !deps_section(&dsp_toml).contains("purloom-"),
        "purloom-dsp must have zero sibling workspace dependencies"
    );

    let devices_toml = fs::read_to_string(repo.join("crates/purloom-devices/Cargo.toml"))
        .expect("purloom-devices");
    for forbidden in ["purloom-engine", "purloom-ui", "purloom-app"] {
        assert!(
            !deps_section(&devices_toml).contains(forbidden),
            "purloom-devices must not depend on {forbidden}"
        );
    }

    let engine_toml =
        fs::read_to_string(repo.join("crates/purloom-engine/Cargo.toml")).expect("purloom-engine");
    for forbidden in ["purloom-ui", "purloom-app"] {
        assert!(
            !deps_section(&engine_toml).contains(forbidden),
            "purloom-engine must not depend on {forbidden}"
        );
    }
}

#[test]
#[ignore = "R2 target: requires M1 (archive/status/design/board reconciliation)"]
fn t1_e1_05_mirror_archive_and_status_design_sync() {
    let repo = repo_root();
    let board = fs::read_to_string(repo.join("docs/tasks/board.md")).expect("read board.md");
    assert!(
        board.contains("d4984691")
            || board.contains("lotus/6b-4-integration")
            || board.contains("lotus/r2-progression"),
        "board.md must reconcile with lotus/6b-4-integration (d4984691)"
    );
    let workspace_crates = workspace_crate_names(&repo);
    assert!(
        workspace_crates.len() >= 10,
        "workspace must contain >= 10 crates, found {}",
        workspace_crates.len()
    );
    let parsed_board_count = board
        .split("workspace crate")
        .next()
        .and_then(|prefix| {
            prefix
                .split(|c: char| !c.is_ascii_digit())
                .filter(|tok| !tok.is_empty())
                .next_back()
                .and_then(|tok| tok.parse::<usize>().ok())
        })
        .unwrap_or_else(|| {
            if board.contains("11") {
                11
            } else if board.contains("10") {
                10
            } else {
                0
            }
        });
    assert!(
        !board.contains("5 crates") && parsed_board_count >= 10,
        "board.md must reflect current workspace crate inventory (>= 10 crates, parsed {parsed_board_count})"
    );

    if let Some(mirror) = mirror_root() {
        let status = fs::read_to_string(mirror.join("status.md")).expect("read status.md");
        assert!(
            status.contains("d4984691") || status.contains("lotus/6b-4-integration"),
            "mirror status.md must cite lotus/6b-4-integration alignment"
        );
        let design = fs::read_to_string(mirror.join("PURLOOM-STUDIO-DESIGN.md"))
            .expect("read PURLOOM-STUDIO-DESIGN.md");
        assert!(
            design.contains("Project. Lotus") && design.contains("D34"),
            "PURLOOM-STUDIO-DESIGN.md must use Project. Lotus and D27-D34"
        );
        let archive_dir = mirror.join("archive");
        assert!(archive_dir.is_dir(), "mirror archive/ directory must exist");
        let manifests: Vec<_> = walk_files(&archive_dir)
            .into_iter()
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == "MANIFEST.sha256")
                    && p.to_string_lossy().contains("2026-11-29")
            })
            .collect();
        assert!(
            !manifests.is_empty(),
            "expected dated 2026-11-29 archive MANIFEST.sha256 under {}",
            archive_dir.display()
        );
    } else if std::env::var_os("PURLOOM_REQUIRE_MIRROR").is_some() {
        panic!("PURLOOM_REQUIRE_MIRROR set but Windows mirror root not found");
    }
}

#[test]
#[ignore = "R2 target: requires M1/M2 (DESIGN-CORRECTION-R2.md & F4-F6 distills)"]
fn t1_e1_06_r2_design_correction_and_cleanroom_distills() {
    let repo = repo_root();
    let correction_path = repo.join("docs/design-project/DESIGN-CORRECTION-R2.md");
    assert!(
        correction_path.is_file(),
        "missing {}",
        correction_path.display()
    );
    let correction = fs::read_to_string(&correction_path).expect("read DESIGN-CORRECTION-R2.md");
    for marker in [
        "ThemePreset",
        "DockNode",
        "SceneColumn",
        "ActionRegistry",
        "ClipPoolId",
        "TrackKind",
        "PluginHostBackend",
        "Figma",
    ] {
        assert!(
            correction.contains(marker),
            "DESIGN-CORRECTION-R2.md missing required contract {marker}"
        );
    }
    cleanroom_scan_docs_research(&repo).expect("docs/research must stay cleanroom");
    let distill_path = repo.join("docs/research/R2-CLEANROOM-ENGINE-AND-HOST-ARCHITECTURE.md");
    assert!(
        distill_path.is_file(),
        "missing M2 cleanroom contract {}",
        distill_path.display()
    );
    let distill = fs::read_to_string(&distill_path).expect("read R2 cleanroom arch doc");
    for topic in [
        "BlockTimeSlice",
        "FeedbackPair",
        "ModTelemetryBank",
        "WorkerFence",
        "RetainedLayerCache",
        "journal.wal",
        "InterchangeIr",
        "LossReport",
    ] {
        assert!(
            distill.contains(topic),
            "M2 cleanroom architecture doc missing contract {topic}"
        );
    }
}

#[test]
fn t2_e1_01_gate_script_argument_validation() {
    let repo = repo_root();
    let gate = repo.join("scripts/gate.sh");
    assert!(gate.is_file(), "scripts/gate.sh must exist");
    if cfg!(unix) {
        let out = Command::new("bash")
            .current_dir(&repo)
            .args(["scripts/gate.sh", "--skip", "nonexistent_step"])
            .output()
            .expect("run gate.sh with invalid --skip");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 on invalid --skip, got {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    } else {
        let content = fs::read_to_string(&gate).expect("read gate.sh");
        assert!(content.contains("--skip") && content.contains("exit 2"));
    }
}

#[test]
fn t2_e1_02_cargo_lock_and_pure_feature_isolation() {
    let repo = repo_root();
    let lock_path = repo.join("Cargo.lock");
    assert!(lock_path.is_file(), "Cargo.lock must exist");
    let audio_mod =
        fs::read_to_string(repo.join("crates/purloom-app/src/audio/mod.rs")).expect("audio/mod.rs");
    assert!(
        audio_mod
            .contains("#[cfg(any(windows, target_os = \"macos\", feature = \"linux-audio\"))]"),
        "cpal_backend must be gated behind linux-audio on Linux"
    );
    let gate = fs::read_to_string(repo.join("scripts/gate.sh")).expect("gate.sh");
    assert!(
        gate.contains("CARGO_FEATURE_PURE=1"),
        "gate.sh cross-checks must isolate with CARGO_FEATURE_PURE=1"
    );
}

#[test]
fn t2_e1_03_zero_proprietary_or_legacy_codename_leaks_in_cli() {
    let ver = run_purloom_str(&["--version"], true);
    assert_eq!(ver.code, Some(0));
    assert_eq!(ver.stdout.trim(), "Purloom Studio 0.1.0");

    let usage = run_purloom_str(&["--unknown-flag-e2e"], true);
    assert_eq!(usage.code, Some(2));
    let devices = run_purloom_str(&["devices"], true);
    assert!(matches!(devices.code, Some(0) | Some(1)));

    let combined = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        ver.stdout, ver.stderr, usage.stdout, usage.stderr, devices.stdout, devices.stderr
    );
    for forbidden in [
        "Pluto",
        concat!("Bit", "wig"),
        concat!("0x", "140"),
        "Ableton",
    ] {
        assert!(
            !combined.contains(forbidden),
            "CLI output leaked forbidden/legacy string {forbidden:?}: {combined}"
        );
    }
}

#[test]
#[ignore = "R2 target: requires M1 (archive/2026-11-29-*/MANIFEST.sha256)"]
fn t2_e1_04_archive_immutability_sha256() {
    let Some(mirror) = mirror_root() else {
        if std::env::var_os("PURLOOM_REQUIRE_MIRROR").is_some() {
            panic!("PURLOOM_REQUIRE_MIRROR set but mirror root unavailable");
        }
        let repo = repo_root();
        let correction = repo.join("docs/design-project/DESIGN-CORRECTION-R2.md");
        assert!(
            correction.is_file(),
            "missing {} when checking M1 reconciliation",
            correction.display()
        );
        return;
    };
    let archive_dir = mirror.join("archive");
    let manifests: Vec<_> = walk_files(&archive_dir)
        .into_iter()
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()) == Some("MANIFEST.sha256")
                && p.to_string_lossy().contains("2026-11-29")
        })
        .collect();
    assert!(!manifests.is_empty(), "missing 2026-11-29 MANIFEST.sha256");
    for manifest in manifests {
        let dir = manifest.parent().expect("manifest parent");
        let text = fs::read_to_string(&manifest).expect("read MANIFEST.sha256");
        let mut checked = 0usize;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let (hash_part, file_part) = trimmed
                .split_once(char::is_whitespace)
                .expect("MANIFEST.sha256 entry must have hash and path");
            let expected = hash_part.to_ascii_lowercase();
            let rel = file_part.trim_start().trim_start_matches('*');
            let target = dir.join(rel);
            assert!(
                target.is_file(),
                "archived file missing: {}",
                target.display()
            );
            let actual = sha256_file_hex(&target).expect("sha256");
            assert_eq!(
                actual,
                expected,
                "archive mismatch for {}",
                target.display()
            );
            checked += 1;
        }
        assert!(
            checked > 0,
            "empty MANIFEST.sha256 at {}",
            manifest.display()
        );
    }
}

#[test]
#[ignore = "R2 target: requires M1 (DESIGN-CORRECTION-R2.md unconfirmed spec guard)"]
fn t2_e1_05_unconfirmed_spec_guard() {
    let repo = repo_root();
    let path = repo.join("docs/design-project/DESIGN-CORRECTION-R2.md");
    assert!(path.is_file(), "missing {}", path.display());
    let text = fs::read_to_string(&path).expect("read DESIGN-CORRECTION-R2.md");
    assert!(
        text.contains("Figma")
            && (text.contains("unreviewed")
                || text.contains("未经过严格审查")
                || text.contains("reference")),
        "DESIGN-CORRECTION-R2.md must explicitly mark Figma Make mock as unreviewed reference"
    );
    assert!(
        text.contains("Proposed")
            && text.contains("A01")
            && text.contains("A08")
            && text.contains("D06")
            && (text.contains("excluding D06") || text.contains("excluding `D06")),
        "DESIGN-CORRECTION-R2.md §1 must place A01-A08 and D06 under Proposed and exclude D06 from Confirmed"
    );
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if (line.contains("[TBD]")
            || line.contains("A05")
            || line.contains("A06")
            || line.contains("A07")
            || line.contains("A08")
            || line.contains("D06"))
            && !lower.contains("excluding d06")
            && !lower.contains("excluding `d06")
        {
            assert!(
                !line.contains("已确认") && !lower.contains("user confirmed"),
                "unconfirmed proposal/TBD labeled as confirmed: {line}"
            );
            let mut offset = 0;
            while let Some(rel_idx) = lower[offset..].find("confirmed") {
                let idx = offset + rel_idx;
                let is_unconfirmed = idx >= 2 && &lower[idx - 2..idx] == "un";
                let standalone = idx == 0 || !lower.as_bytes()[idx - 1].is_ascii_alphanumeric();
                assert!(
                    is_unconfirmed || !standalone,
                    "unconfirmed proposal/TBD labeled as Confirmed: {line}"
                );
                offset = idx + "confirmed".len();
            }
        }
    }
}

#[test]
#[ignore = "R2 target: requires M2 (frozen research/ immutability check)"]
fn t2_e1_06_frozen_research_immutability() {
    let repo = repo_root();
    assert!(
        !repo.join("research").exists(),
        "product repo must not contain top-level research/ directory"
    );
    let distill_dir = repo.join("docs/research");
    let entries = walk_files(&distill_dir);
    assert!(
        entries.len() > 16,
        "M2 deepening must add new cleanroom distills to docs/research (found {})",
        entries.len()
    );
    for req_doc in [
        "docs/research/R2-CLEANROOM-ENGINE-AND-HOST-ARCHITECTURE.md",
        "docs/research/R2-CLEANROOM-WORKFLOW-AND-UX-PATTERNS.md",
    ] {
        assert!(repo.join(req_doc).is_file(), "missing M2 doc {req_doc}");
    }
    cleanroom_scan_docs_research(&repo).expect("docs/research cleanroom check");

    if let Some(mirror) = mirror_root() {
        let research = mirror.join("research");
        assert!(research.is_dir(), "mirror research/ directory missing");
        let cutoff = UNIX_EPOCH + Duration::from_secs(1_793_491_200); // 2026-11-01T00:00:00Z

        for name in [
            "START-HERE.md",
            "README.md",
            "STATUS.md",
            "TODO.md",
            "INDEX.md",
            "AGENTS.md",
            "methodology.md",
        ] {
            let p = research.join(name);
            assert!(p.is_file(), "missing frozen research doc {}", p.display());
            let mtime = fs::metadata(&p)
                .and_then(|m| m.modified())
                .expect("frozen doc mtime");
            assert!(
                mtime < cutoff,
                "frozen research doc {} was modified after 2026-11-01: {:?}",
                p.display(),
                mtime
            );
        }

        for (snap_name, expected_prefix) in [
            ("README.history-before-r53-0ef07c498e72.md", "0ef07c498e72"),
            ("INDEX.history-before-r53-791d2b6a6da9.md", "791d2b6a6da9"),
            (
                "START-HERE.history-before-r53-f789f15992e1.md",
                "f789f15992e1",
            ),
        ] {
            let snap_path = research.join(snap_name);
            assert!(
                snap_path.is_file(),
                "missing frozen r53 snapshot {}",
                snap_path.display()
            );
            let mtime = fs::metadata(&snap_path)
                .and_then(|m| m.modified())
                .expect("r53 snapshot mtime");
            assert!(
                mtime < cutoff,
                "frozen r53 snapshot {} modified after 2026-11-01",
                snap_path.display()
            );
            let actual_sha = sha256_file_hex(&snap_path).expect("sha256 r53 snapshot");
            assert!(
                actual_sha.starts_with(expected_prefix),
                "r53 snapshot {} hash mismatch: expected prefix {expected_prefix}, got {actual_sha}",
                snap_path.display()
            );
        }

        let mut frozen_subdir_count = 0usize;
        for entry in fs::read_dir(&research)
            .expect("read research dir")
            .flatten()
        {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            if matches!(dir_name.as_str(), "purloom" | "comparative" | "assets") {
                continue;
            }
            let files = walk_files(&path);
            assert!(
                !files.is_empty(),
                "frozen research subdir {} is empty",
                path.display()
            );
            for file in files {
                let mtime = fs::metadata(&file)
                    .and_then(|m| m.modified())
                    .expect("frozen file mtime");
                assert!(
                    mtime < cutoff,
                    "frozen research file {} modified after 2026-11-01",
                    file.display()
                );
            }
            frozen_subdir_count += 1;
        }
        assert!(
            frozen_subdir_count >= 5,
            "expected frozen October subdirectories under research/, found {frozen_subdir_count}"
        );

        let new_notes = walk_files(&research.join("purloom")).len()
            + walk_files(&research.join("comparative")).len();
        assert!(new_notes > 0, "expected dated M2 notes under research/");
    } else if std::env::var_os("PURLOOM_REQUIRE_MIRROR").is_some() {
        panic!("PURLOOM_REQUIRE_MIRROR set but Windows mirror root not found");
    }
}

#[test]
#[ignore = "R2 target: requires M2 (docs/research/ F4-F6 cleanroom boundary)"]
fn t2_e1_07_cleanroom_distill_boundary() {
    let repo = repo_root();
    let count = cleanroom_scan_docs_research(&repo).expect("docs/research cleanroom check");
    assert!(
        count > 16,
        "expected new F4-F6 cleanroom distills in docs/research (baseline has 16, found {count})"
    );
}
