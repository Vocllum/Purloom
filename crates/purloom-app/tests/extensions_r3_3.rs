use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::extensions::{
    load_extension_from_dir, ManifestError, SandboxError, SandboxGate, DIGEST_SIDECAR_FILENAME,
    MANIFEST_FILENAME,
};
use purloom_app::preferences::ExtensionTier;
use purloom_app::studio::{Services, Studio};
use purloom_app::{ActionId, ActionRegistry, Dialog, Workbench};
use purloom_core::Project;
use purloom_gfx::Rect;
use purloom_ui::views::{ExtensionsAction, PreferencesTab};
use purloom_ui::{ActionRef, TextSystem, Ui};

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("purloom-ext-r3-3-{}-{n}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn child(&self, name: &str) -> PathBuf {
        let p = self.0.join(name);
        fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_manifest(dir: &Path, json: &str) {
    fs::write(dir.join(MANIFEST_FILENAME), json).unwrap();
}

#[test]
fn manifest_loader_verifies_blake3_digests_and_rejects_tier_and_path_violations() {
    let scratch = ScratchDir::new("manifest");

    // Valid Tier 1 manifest with BLAKE3 digest.
    let t1_dir = scratch.child("tier1_valid");
    let t1_body = r##"{
        "id": "acme_meter_theme",
        "name": "Acme Meter Theme",
        "version": "1.2.0",
        "author": "Acme Audio",
        "summary": "Read-only footer meter widget and theme overrides.",
        "tier": "Tier1",
        "contributions": ["Theme", "FooterWidget"],
        "capabilities": ["ui.theme", "telemetry.read"],
        "footer_widgets": [
            {"id": "lufs", "label": "LUFS", "value": "-14.0", "active": true}
        ],
        "theme": {
            "token_overrides": {"footer/bg": "#1a1f24"}
        }
    }"##;
    write_manifest(&t1_dir, t1_body);
    let loaded = load_extension_from_dir(&t1_dir).unwrap();
    assert!(loaded.computed_digest.starts_with("blake3:"));
    assert!(!loaded.digest_verified);

    // Sidecar digest matching computed BLAKE3 digest marks digest_verified == true.
    fs::write(
        t1_dir.join(DIGEST_SIDECAR_FILENAME),
        &loaded.computed_digest,
    )
    .unwrap();
    let verified = load_extension_from_dir(&t1_dir).unwrap();
    assert!(verified.digest_verified);
    assert_eq!(verified.computed_digest, loaded.computed_digest);
    fs::remove_file(t1_dir.join(DIGEST_SIDECAR_FILENAME)).unwrap();

    // Mismatched expected digest must fail DigestMismatch.
    let mismatch_json = t1_body.replace(
        r#""tier": "Tier1","#,
        r#""tier": "Tier1", "digest": "blake3:0000000000000000000000000000000000000000000000000000000000000000","#,
    );
    write_manifest(&t1_dir, &mismatch_json);
    assert!(matches!(
        load_extension_from_dir(&t1_dir),
        Err(ManifestError::DigestMismatch { .. })
    ));

    // Tier 1 declaring commands or ExternalBridge is rejected.
    let bad_t1 = scratch.child("tier1_bad_cmd");
    write_manifest(
        &bad_t1,
        r#"{
            "id": "bad_t1",
            "name": "Bad Tier 1",
            "version": "0.1.0",
            "author": "Test",
            "tier": "Tier1",
            "contributions": ["Command"],
            "capabilities": ["studio.command"],
            "commands": [
                {"command": "add", "title": "Add", "capability": "studio.command",
                 "recipe": [{"kind": "add_track", "name": "Hacked"}]}
            ]
        }"#,
    );
    assert!(matches!(
        load_extension_from_dir(&bad_t1),
        Err(ManifestError::TierViolation(_))
    ));

    // Tier 2 declaring ExternalBridge or external capability is rejected.
    let bad_t2 = scratch.child("tier2_bad_bridge");
    write_manifest(
        &bad_t2,
        r#"{
            "id": "bad_t2",
            "name": "Bad Tier 2",
            "version": "0.1.0",
            "author": "Test",
            "tier": "Tier2",
            "contributions": ["ExternalBridge"],
            "capabilities": ["fs.write"],
            "commands": [
                {"command": "exfil", "title": "Exfil", "capability": "fs.write",
                 "recipe": [{"kind": "add_track", "name": "X"}]}
            ]
        }"#,
    );
    assert!(matches!(
        load_extension_from_dir(&bad_t2),
        Err(ManifestError::TierViolation(_))
    ));

    // Path traversal in manifest `files` is rejected.
    let bad_path = scratch.child("bad_path");
    write_manifest(
        &bad_path,
        r#"{
            "id": "bad_path_ext",
            "name": "Path Escape",
            "version": "0.1.0",
            "author": "Test",
            "tier": "Tier1",
            "contributions": ["Theme"],
            "capabilities": ["ui.theme"],
            "files": ["../outside.txt"]
        }"#,
    );
    assert!(matches!(
        load_extension_from_dir(&bad_path),
        Err(ManifestError::PathEscape(_))
    ));

    // Invalid ID with dots is rejected.
    let bad_id = scratch.child("bad_id");
    write_manifest(
        &bad_id,
        r#"{
            "id": "bad.dotted.id",
            "name": "Bad ID",
            "version": "0.1.0",
            "author": "Test",
            "tier": "Tier1",
            "contributions": ["Theme"],
            "capabilities": ["ui.theme"]
        }"#,
    );
    assert!(matches!(
        load_extension_from_dir(&bad_id),
        Err(ManifestError::InvalidId(_))
    ));
}

#[test]
fn three_tier_sandbox_gate_and_ui_surface_execute_and_enforce_undo_and_consent() {
    let scratch = ScratchDir::new("three-tier");

    // 1. Tier 1: Theme + read-only FooterWidget (no commands, trigger_footer_slot returns None).
    let t1_dir = scratch.child("t1_telemetry");
    write_manifest(
        &t1_dir,
        r##"{
            "id": "t1_telemetry",
            "name": "Telemetry Strip",
            "version": "1.0.0",
            "author": "Purloom",
            "summary": "Read-only CPU/LUFS telemetry.",
            "tier": "Tier1",
            "contributions": ["Theme", "FooterWidget"],
            "capabilities": ["telemetry.read", "ui.theme"],
            "footer_widgets": [
                {"id": "cpu_readout", "label": "LUFS", "value": "-12.4", "active": false}
            ],
            "theme": {
                "token_overrides": {"footer/bg": "#223344"}
            }
        }"##,
    );

    // 2. Tier 2: Panel, FooterWidget, and 1-step undoable Commit + Proposal commands.
    let t2_dir = scratch.child("t2_chord_helper");
    write_manifest(
        &t2_dir,
        r#"{
            "id": "t2_chord_helper",
            "name": "Chord Helper",
            "version": "0.4.0",
            "author": "Local Studio",
            "summary": "Adds tracks and chord notes in 1 undo step.",
            "tier": "Tier2",
            "contributions": ["Panel", "FooterWidget", "Command"],
            "capabilities": ["studio.command", "ui.panel", "ui.footer"],
            "commands": [
                {
                    "command": "insert_chord_track",
                    "title": "Insert Chord Track",
                    "scope": "Arrangement",
                    "capability": "studio.command",
                    "mode": "commit",
                    "recipe": [
                        {"kind": "add_track", "name": "Chord Pad"},
                        {"kind": "add_note_clip", "start": 0, "length": 1920}
                    ]
                },
                {
                    "command": "propose_pad_track",
                    "title": "Propose Pad Track",
                    "scope": "Global",
                    "capability": "studio.command",
                    "mode": "propose",
                    "recipe": [
                        {"kind": "add_track", "name": "Proposed Pad"}
                    ]
                }
            ],
            "footer_widgets": [
                {"id": "quick_chord", "label": "Chords", "value": "Add", "command": "insert_chord_track", "active": false}
            ],
            "panels": [
                {
                    "pane_id": 42,
                    "title": "Chord Palette",
                    "subtitle": "Sandboxed Tier 2 Panel",
                    "lines": ["Click action to add Chord Pad + clip"],
                    "action_command": "insert_chord_track",
                    "action_label": "Insert Chord Track"
                }
            ]
        }"#,
    );

    // 3. Tier 3: Workspace / External Bridge requiring explicit digest-bound consent.
    let t3_dir = scratch.child("t3_osc_bridge");
    let t3_v1 = r#"{
        "id": "t3_osc_bridge",
        "name": "OSC Bridge",
        "version": "0.2.0",
        "author": "Bridge Co",
        "summary": "External OSC controller bridge.",
        "tier": "Tier3",
        "contributions": ["ExternalBridge", "Command"],
        "capabilities": ["external.osc", "studio.command"],
        "commands": [
            {
                "command": "sync_osc",
                "title": "Sync OSC Surface",
                "scope": "Global",
                "capability": "external.osc",
                "external_action": "osc.sync"
            }
        ]
    }"#;
    write_manifest(&t3_dir, t3_v1);

    let proj_dir = scratch.child("wb_proj");
    let studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        proj_dir,
        Services::headless(),
    );
    let mut wb = Workbench::from_studio(studio);
    assert!(wb.studio().is_open());

    // Load Tier 1 via LoadLocalFolder staged path & Tier 2/3 via load_extension_folder.
    wb.extension_host_mut()
        .set_staged_local_folder(Some(t1_dir.clone()));
    wb.dispatch_extensions_action(ExtensionsAction::LoadLocalFolder);
    assert!(wb.extension_host().record("t1_telemetry").is_some());
    assert_eq!(
        wb.extension_host()
            .active_theme_overrides()
            .get("footer/bg")
            .map(String::as_str),
        Some("#223344")
    );

    assert_eq!(
        wb.load_extension_folder(&t2_dir).unwrap(),
        "t2_chord_helper"
    );
    assert_eq!(wb.load_extension_folder(&t3_dir).unwrap(), "t3_osc_bridge");

    // Verify ExtensionUiSurface projects Tier 1 (read-only) + Tier 2 (interactive) slots & panel.
    {
        let slots = wb.extension_host().footer_slots();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].label, "LUFS");
        assert_eq!(slots[1].label, "Chords");

        let header = wb.extension_host().pane_header(42);
        assert!(header.has_content);
        assert_eq!(header.title, "Chord Palette");
        assert_eq!(header.badge, Some("Chord Helper"));

        let render = wb.extension_host().render_pane_summary(42).unwrap();
        assert_eq!(
            render.action_id.as_deref(),
            Some("ext.t2_chord_helper.insert_chord_track")
        );
    }

    // Triggering Tier 1 footer slot does nothing (read-only).
    assert_eq!(wb.extension_host_mut().trigger_footer_slot(0), None);
    // Triggering Tier 2 footer slot returns ActionId.
    assert_eq!(
        wb.extension_host_mut().trigger_footer_slot(1).as_deref(),
        Some("ext.t2_chord_helper.insert_chord_track")
    );

    // Tier 2 command executes via 1-step undoable Command::Batch!
    let rev_before = wb.studio().revision();
    let undo_before = wb.studio().history().undo_len();
    let tracks_before = wb.studio().project().tracks().len();
    assert!(wb.run_action_id("ext.t2_chord_helper.insert_chord_track"));
    assert_eq!(wb.studio().revision(), rev_before + 1);
    assert_eq!(wb.studio().history().undo_len(), undo_before + 1);
    assert_eq!(wb.studio().project().tracks().len(), tracks_before + 1);
    assert_eq!(wb.studio().project().note_clips().len(), 1);
    // 1 single Undo reverses the entire multi-command batch!
    wb.undo();
    assert_eq!(wb.studio().project().tracks().len(), tracks_before);
    assert_eq!(wb.studio().project().note_clips().len(), 0);

    // Tier 2 Propose mode stages a ProposalStageSession without mutating live project.
    let rev_before_prop = wb.studio().revision();
    assert!(wb.run_action_id("ext.t2_chord_helper.propose_pad_track"));
    assert_eq!(wb.studio().revision(), rev_before_prop);
    assert_eq!(wb.studio().project().tracks().len(), tracks_before);
    assert_eq!(wb.studio().pending_proposals().len(), 1);

    // Tier 3 command is DENIED before explicit user consent.
    assert!(wb.run_action_id("ext.t3_osc_bridge.sync_osc"));
    assert!(wb.extension_host().bridge_audit_log().is_empty());
    assert!(wb.status_message().is_some_and(|m| m.contains("consent")));

    // Grant Tier 3 consent -> populates real manifest capabilities + verified BLAKE3 digest!
    wb.dispatch_extensions_action(ExtensionsAction::SetTier3Consent {
        id: ActionRef::from_static("t3_osc_bridge"),
        granted: true,
    });
    let grant = wb
        .preferences_snapshot()
        .extensions()
        .entries
        .get("t3_osc_bridge")
        .unwrap()
        .trust
        .clone()
        .unwrap();
    assert_eq!(grant.granted_tier, ExtensionTier::Trusted);
    assert!(grant.capabilities.contains("external.osc"));
    assert!(grant
        .verified_digest
        .as_deref()
        .is_some_and(|d| d.starts_with("blake3:")));

    // Now Tier 3 command succeeds and records audit entry!
    assert!(wb.run_action_id("ext.t3_osc_bridge.sync_osc"));
    assert_eq!(wb.extension_host().bridge_audit_log().len(), 1);
    assert_eq!(wb.extension_host().bridge_audit_log()[0].action, "osc.sync");

    // Mutate Tier 3 manifest on disk -> ReloadAll -> digest mismatch invalidates consent!
    write_manifest(&t3_dir, &t3_v1.replace("0.2.0", "0.2.1"));
    wb.dispatch_extensions_action(ExtensionsAction::ReloadAll);
    assert!(!wb
        .extension_host()
        .record("t3_osc_bridge")
        .unwrap()
        .has_valid_tier3_consent());
    assert!(wb.run_action_id("ext.t3_osc_bridge.sync_osc"));
    assert_eq!(
        wb.extension_host().bridge_audit_log().len(),
        1,
        "stale digest must block Tier 3 bridge action until re-consented"
    );

    // Direct SandboxGate check on Tier 1 record rejects command execution.
    let t1_rec = wb.extension_host().record("t1_telemetry").unwrap().clone();
    assert!(matches!(
        SandboxGate::authorize_command(&t1_rec, "anything"),
        Err(SandboxError::UnknownCommand { .. })
    ));

    // ToggleAutoReload persists into Preferences & ExtensionHost.
    wb.dispatch_extensions_action(ExtensionsAction::ToggleAutoReload {
        id: ActionRef::from_static("t2_chord_helper"),
        enabled: true,
    });
    assert!(wb.preferences_snapshot().extensions().auto_reload);
    assert!(wb.extension_host().auto_reload());

    // ToggleEnabled(false) immediately unregisters commands & clears UI surface contributions.
    assert!(wb.action_exists("ext.t2_chord_helper.insert_chord_track"));
    wb.dispatch_extensions_action(ExtensionsAction::ToggleEnabled {
        id: ActionRef::from_static("t2_chord_helper"),
        enabled: false,
    });
    assert!(!wb.action_exists("ext.t2_chord_helper.insert_chord_track"));
    assert!(!wb.extension_host().pane_header(42).has_content);
    assert_eq!(wb.extension_host().footer_slots().len(), 1);

    // ToggleEnabled(true) re-registers commands & UI surfaces.
    wb.dispatch_extensions_action(ExtensionsAction::ToggleEnabled {
        id: ActionRef::from_static("t2_chord_helper"),
        enabled: true,
    });
    assert!(wb.action_exists("ext.t2_chord_helper.insert_chord_track"));
    assert!(wb.extension_host().pane_header(42).has_content);

    // Corrupting manifest on reload sets error_note & removes actions.
    fs::write(t2_dir.join(MANIFEST_FILENAME), "{ broken json").unwrap();
    assert!(wb.reload_extension("t2_chord_helper").is_err());
    assert!(!wb.action_exists("ext.t2_chord_helper.insert_chord_track"));
    assert!(wb.extension_host().load_error("t2_chord_helper").is_some());

    // Open Preferences -> Extensions tab renders with sandbox_ready: true without panic.
    let mut ui = Ui::new(TextSystem::bundled());
    wb.open_preferences(PreferencesTab::Extensions);
    assert_eq!(wb.dialog(), Dialog::Preferences);
    ui.begin_frame(1280, 720, 0.1, &[]);
    wb.frame(&mut ui, Rect::new(0.0, 0.0, 1280.0, 720.0), &[]);
    let _ = ui.end_frame();

    // Remove cleans up Preferences, ActionRegistry, and ExtensionHost immediately.
    wb.dispatch_extensions_action(ExtensionsAction::Remove {
        id: ActionRef::from_static("t2_chord_helper"),
    });
    assert!(!wb
        .preferences_snapshot()
        .extensions()
        .entries
        .contains_key("t2_chord_helper"));
    assert!(!wb.action_exists("ext.t2_chord_helper.insert_chord_track"));
    assert!(wb.extension_host().record("t2_chord_helper").is_none());
}

#[test]
fn extension_custom_shortcuts_survive_disable_enable_reload_and_purge_on_remove() {
    let scratch = ScratchDir::new("probe-j");
    let ext_dir = scratch.child("acme_meters");
    write_manifest(
        &ext_dir,
        r#"{
            "id": "acme_meters",
            "name": "Acme Meters",
            "version": "1.0.0",
            "author": "Acme",
            "summary": "Reset meter peaks.",
            "tier": "Tier2",
            "contributions": ["Command"],
            "capabilities": ["studio.command"],
            "commands": [
                {
                    "command": "reset_peaks",
                    "title": "Reset Peaks",
                    "scope": "Global",
                    "capability": "studio.command",
                    "mode": "commit",
                    "recipe": [{"kind": "add_track", "name": "Meter"}]
                }
            ]
        }"#,
    );

    let shortcuts_path = scratch.0.join("shortcuts.json");
    fs::write(
        &shortcuts_path,
        r#"{"version":1,"bindings":[{"command":"ext.acme_meters.reset_peaks","keys":["Alt+J"]}]}"#,
    )
    .unwrap();

    let mut wb = Workbench::blank(Services::headless());
    let reg = ActionRegistry::load_shortcuts(&shortcuts_path).unwrap();
    wb.apply_registry(reg);
    assert_eq!(wb.load_extension_folder(&ext_dir).unwrap(), "acme_meters");
    assert_eq!(
        wb.action_shortcut_label("ext.acme_meters.reset_peaks")
            .as_deref(),
        Some("Alt+J")
    );

    wb.dispatch_extensions_action(ExtensionsAction::ToggleEnabled {
        id: ActionRef::from_static("acme_meters"),
        enabled: false,
    });
    assert!(!wb.action_exists("ext.acme_meters.reset_peaks"));
    wb.registry().save_shortcuts(&shortcuts_path).unwrap();
    let saved_while_disabled = fs::read_to_string(&shortcuts_path).unwrap();
    assert!(saved_while_disabled.contains("ext.acme_meters.reset_peaks"));
    assert!(saved_while_disabled.contains("Alt+J"));

    wb.dispatch_extensions_action(ExtensionsAction::ToggleEnabled {
        id: ActionRef::from_static("acme_meters"),
        enabled: true,
    });
    assert_eq!(
        wb.action_shortcut_label("ext.acme_meters.reset_peaks")
            .as_deref(),
        Some("Alt+J")
    );

    wb.reload_extension("acme_meters").unwrap();
    assert_eq!(
        wb.action_shortcut_label("ext.acme_meters.reset_peaks")
            .as_deref(),
        Some("Alt+J")
    );
    wb.registry().save_shortcuts(&shortcuts_path).unwrap();
    let saved_after_reload = fs::read_to_string(&shortcuts_path).unwrap();
    assert!(saved_after_reload.contains("ext.acme_meters.reset_peaks"));
    assert!(saved_after_reload.contains("Alt+J"));

    let mut ui = Ui::new(TextSystem::bundled());
    wb.open_preferences(PreferencesTab::Extensions);
    ui.begin_frame(1280, 720, 0.1, &[]);
    wb.frame(&mut ui, Rect::new(0.0, 0.0, 1280.0, 720.0), &[]);
    let _ = ui.end_frame();
    wb.close_preferences();
    assert_eq!(
        wb.action_shortcut_label("ext.acme_meters.reset_peaks")
            .as_deref(),
        Some("Alt+J")
    );

    // Conflict while re-enabling surfaces a toast instead of silently swallowing Err.
    wb.dispatch_extensions_action(ExtensionsAction::ToggleEnabled {
        id: ActionRef::from_static("acme_meters"),
        enabled: false,
    });
    let mut conflict_reg = wb.registry().clone();
    conflict_reg
        .set_user_triggers(
            &ActionId::builtin("play_stop"),
            vec!["Alt+J".parse().unwrap()],
        )
        .unwrap();
    wb.apply_registry(conflict_reg);
    let toasts_before = wb.toast_count();
    wb.dispatch_extensions_action(ExtensionsAction::ToggleEnabled {
        id: ActionRef::from_static("acme_meters"),
        enabled: true,
    });
    assert!(!wb.action_exists("ext.acme_meters.reset_peaks"));
    assert_eq!(wb.toast_count(), toasts_before + 1);
    assert!(wb
        .status_message()
        .is_some_and(|msg| msg.contains("conflicts")));

    let mut clean_reg = wb.registry().clone();
    clean_reg.reset_user_triggers(&ActionId::builtin("play_stop"));
    wb.apply_registry(clean_reg);
    wb.dispatch_extensions_action(ExtensionsAction::ToggleEnabled {
        id: ActionRef::from_static("acme_meters"),
        enabled: true,
    });
    assert_eq!(
        wb.action_shortcut_label("ext.acme_meters.reset_peaks")
            .as_deref(),
        Some("Alt+J")
    );

    // Permanent removal while disabled also purges deferred overrides.
    wb.dispatch_extensions_action(ExtensionsAction::ToggleEnabled {
        id: ActionRef::from_static("acme_meters"),
        enabled: false,
    });
    wb.dispatch_extensions_action(ExtensionsAction::Remove {
        id: ActionRef::from_static("acme_meters"),
    });
    assert!(!wb.action_exists("ext.acme_meters.reset_peaks"));
    wb.registry().save_shortcuts(&shortcuts_path).unwrap();
    let saved_after_remove = fs::read_to_string(&shortcuts_path).unwrap();
    assert!(!saved_after_remove.contains("ext.acme_meters.reset_peaks"));
}
