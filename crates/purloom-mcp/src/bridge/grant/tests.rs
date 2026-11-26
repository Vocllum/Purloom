use std::collections::VecDeque;
use std::sync::Mutex;

use super::Capability::*;
use super::FileAccessKind::*;
use super::*;

struct Script<Query, Reply> {
    replies: VecDeque<Reply>,
    otherwise: Reply,
    asked: Vec<Query>,
}

impl<Query, Reply: Copy> Script<Query, Reply> {
    fn answer(&mut self, query: Query) -> Reply {
        self.asked.push(query);
        self.replies.pop_front().unwrap_or(self.otherwise)
    }
}

#[derive(Clone, Copy)]
enum Reading {
    Accepted,
    Declined,
    Unreadable,
}

type ApprovalScript = Script<(OperationKey, Confirmation), Reading>;
type AuditScript = Script<(OperationKey, Capability), bool>;

#[derive(Clone)]
struct ScriptedApprovalPort(Arc<Mutex<ApprovalScript>>);

impl ScriptedApprovalPort {
    fn replying(replies: &[Reading], otherwise: Reading) -> Self {
        Self(Arc::new(Mutex::new(Script {
            replies: replies.iter().copied().collect(),
            otherwise,
            asked: Vec::new(),
        })))
    }

    fn always(reading: Reading) -> Self {
        Self::replying(&[], reading)
    }

    fn asked(&self) -> Vec<(OperationKey, Confirmation)> {
        self.0.lock().unwrap().asked.clone()
    }
}

impl ApprovalPort for ScriptedApprovalPort {
    fn accepted(
        &self,
        key: OperationKey,
        confirmation: Confirmation,
    ) -> Result<bool, ApprovalReadFailed> {
        let reading = self.0.lock().unwrap().answer((key, confirmation));
        match reading {
            Reading::Accepted => Ok(true),
            Reading::Declined => Ok(false),
            Reading::Unreadable => Err(ApprovalReadFailed),
        }
    }
}

#[derive(Clone)]
struct ScriptedAuditPort(Arc<Mutex<AuditScript>>);

impl ScriptedAuditPort {
    fn replying(replies: &[bool], otherwise: bool) -> Self {
        Self(Arc::new(Mutex::new(Script {
            replies: replies.iter().copied().collect(),
            otherwise,
            asked: Vec::new(),
        })))
    }

    fn always(answer: bool) -> Self {
        Self::replying(&[], answer)
    }

    fn asked(&self) -> Vec<(OperationKey, Capability)> {
        self.0.lock().unwrap().asked.clone()
    }
}

impl AuditPort for ScriptedAuditPort {
    fn write_intent(&self, plan: &Operation) -> Result<(), AuditWriteFailed> {
        if self.0.lock().unwrap().answer((plan.key, plan.capability)) {
            Ok(())
        } else {
            Err(AuditWriteFailed)
        }
    }
}

fn new_grant(
    delivered: &[Capability],
    startup_limit: Option<&[Capability]>,
    folders: AllowedFolders,
) -> Grant {
    Grant::new(
        1,
        2,
        delivered,
        startup_limit,
        folders,
        Box::new(ScriptedApprovalPort::always(Reading::Accepted)),
        Box::new(ScriptedAuditPort::always(true)),
    )
}

fn folders() -> AllowedFolders {
    let base = std::env::current_dir().unwrap().join("grant-fixture");
    AllowedFolders::new(Some(base.join("project")), Some(base.join("exports"))).unwrap()
}

fn project_file(name: &str) -> PathBuf {
    folders().project.unwrap().join(name)
}

fn export_file(name: &str) -> PathBuf {
    folders().export.unwrap().join(name)
}

fn file(kind: FileAccessKind, resolved_target: PathBuf) -> FileAccess {
    FileAccess {
        kind,
        resolved_target,
    }
}

fn operation(session: SessionId, id: u64, capability: Capability) -> Operation {
    let files = match capability {
        ImportAllowedAudio => vec![
            file(Read, project_file("source.wav")),
            file(CreateNew, project_file("media/source.wav")),
        ],
        SaveCopy => vec![file(CreateNew, project_file("copy.lotus"))],
        ExportNewFile => vec![file(CreateNew, export_file("mix.wav"))],
        OverwriteOrDeleteFiles => vec![file(OverwriteOrDelete, project_file("original.lotus"))],
        Record => vec![file(CreateNew, project_file("media/recording.wav"))],
        OpenCreateCloseProject => vec![file(Read, project_file("next.lotus"))],
        _ => Vec::new(),
    };
    let action = match capability {
        Record => Action::RecordStart,
        OpenCreateCloseProject => Action::OpenProject,
        _ => Action::Standard,
    };
    Operation {
        key: OperationKey {
            session,
            id: OperationId(id),
        },
        expected_revision: 10,
        capability,
        action,
        claimed_preset: None,
        destructive_edit: false,
        files,
    }
}

fn configured_with_ports(
    permissions: Permissions,
    approvals: &ScriptedApprovalPort,
    audit: &ScriptedAuditPort,
) -> (Grant, SessionId) {
    let mut grant = Grant::new(
        1,
        2,
        &Capability::ALL,
        None,
        folders(),
        Box::new(approvals.clone()),
        Box::new(audit.clone()),
    );
    grant.set_audit_ready(true);
    grant.select(permissions);
    let session = grant.approve(&Capability::ALL).unwrap();
    (grant, session)
}

fn configured(permissions: Permissions) -> (Grant, SessionId) {
    configured_with_ports(
        permissions,
        &ScriptedApprovalPort::always(Reading::Accepted),
        &ScriptedAuditPort::always(true),
    )
}

fn with_preset(preset: Preset) -> (Grant, SessionId) {
    configured(Permissions::for_preset(preset))
}

fn ready(grant: &mut Grant, operation: Operation, confirmation: Confirmation) -> OperationPermit {
    match grant.admit(operation, 10) {
        Admission::Ready(permit) => {
            assert_eq!(permit.confirmation(), confirmation);
            permit
        }
        Admission::InFlight => panic!("operation already in flight"),
        Admission::Finished(receipt) => panic!("expected permit, got {receipt:?}"),
    }
}

fn finished(admission: Admission) -> OperationReceipt {
    match admission {
        Admission::Finished(receipt) => receipt,
        Admission::Ready(_) | Admission::InFlight => panic!("expected a terminal receipt"),
    }
}

fn assert_denied(grant: &mut Grant, operation: Operation, reason: GrantDenial) -> OperationReceipt {
    let receipt = finished(grant.admit(operation, 10));
    assert_eq!(receipt.result, OperationResult::Denied(reason));
    receipt
}

fn intent(grant: &Grant, permit: &OperationPermit) -> Result<AuditIntent, GrantDenial> {
    grant.record_audit_intent(permit)
}

fn approval(grant: &Grant, permit: &OperationPermit) -> Result<Approval, GrantDenial> {
    grant.accept(permit)
}

fn audited(grant: &Grant, permit: &OperationPermit) -> CommitContext {
    CommitContext {
        revision: 10,
        audit_intent: Some(intent(grant, permit).unwrap()),
        approval: None,
    }
}

fn accepted(grant: &Grant, permit: &OperationPermit) -> CommitContext {
    CommitContext {
        approval: Some(approval(grant, permit).unwrap()),
        ..audited(grant, permit)
    }
}

#[test]
fn each_layer_can_independently_hide_and_deny_each_capability() {
    let all = Capability::ALL;
    for disabled in Capability::ALL {
        let remaining: Vec<_> = Capability::ALL
            .into_iter()
            .filter(|capability| *capability != disabled)
            .collect();
        for (delivered, startup_limit, window_enabled, approved) in [
            (remaining.as_slice(), None, true, all.as_slice()),
            (
                all.as_slice(),
                Some(remaining.as_slice()),
                true,
                all.as_slice(),
            ),
            (all.as_slice(), None, false, all.as_slice()),
            (all.as_slice(), None, true, remaining.as_slice()),
        ] {
            let mut grant = new_grant(delivered, startup_limit, folders());
            grant.set_audit_ready(true);
            let mut selected = Permissions::for_preset(Preset::FullAccess);
            if !window_enabled {
                selected.set(disabled, None).unwrap();
            }
            grant.select(selected);
            let session = grant.approve(approved).unwrap();
            let discovered: Vec<_> = grant
                .discover(session)
                .unwrap()
                .into_iter()
                .map(|(capability, _)| capability)
                .collect();
            assert_eq!(discovered, remaining);
            for (id, capability) in (1_u64..).zip(Capability::ALL) {
                let operation = operation(session, id, capability);
                if capability == disabled {
                    assert_denied(&mut grant, operation, GrantDenial::CapabilityDisabled);
                } else {
                    ready(&mut grant, operation, Confirmation::Direct);
                }
            }
        }
    }
}

#[test]
fn off_refuses_every_capability_and_view_only_allows_memory_reads() {
    let (mut grant, session) = with_preset(Preset::ViewOnly);
    let mut fresh = new_grant(&Capability::ALL, None, folders());
    assert_eq!(fresh.approve(&Capability::ALL), None);
    assert_eq!(fresh.discover(session), Err(GrantDenial::SessionInactive));
    assert_eq!(
        grant.discover(session).unwrap(),
        vec![
            (ReadProjectState, ConfirmationRule::Direct),
            (ReadRendersAndSnapshots, ConfirmationRule::Direct)
        ]
    );
    for (id, capability) in (1_u64..).zip(Capability::ALL) {
        assert_denied(
            &mut fresh,
            operation(session, id, capability),
            GrantDenial::SessionInactive,
        );
        if matches!(capability, ReadProjectState | ReadRendersAndSnapshots) {
            let permit = ready(
                &mut grant,
                operation(session, id, capability),
                Confirmation::Direct,
            );
            let receipt = grant.commit(permit, CommitContext::default(), |_| {
                (OperationResult::NoChange, 10)
            });
            assert_eq!(receipt.result, OperationResult::NoChange);
        } else {
            assert_denied(
                &mut grant,
                operation(session, id, capability),
                GrantDenial::CapabilityDisabled,
            );
        }
    }
    let mut render_to_disk = operation(session, 12, ReadRendersAndSnapshots);
    render_to_disk
        .files
        .push(file(CreateNew, export_file("snapshot.png")));
    assert_denied(&mut grant, render_to_disk, GrantDenial::CapabilityDisabled);
}

#[test]
fn review_edits_previews_changes_and_asks_before_saving_or_exporting() {
    let approvals = ScriptedApprovalPort::replying(&[Reading::Declined], Reading::Accepted);
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::ReviewEdits),
        &approvals,
        &ScriptedAuditPort::always(true),
    );
    assert_eq!(
        grant.discover(session).unwrap(),
        vec![
            (ReadProjectState, ConfirmationRule::Direct),
            (ReadRendersAndSnapshots, ConfirmationRule::Direct),
            (EditProject, ConfirmationRule::PreviewThenAccept),
            (SaveCopy, ConfirmationRule::AskEachTime),
            (ExportNewFile, ConfirmationRule::AskEachTime),
        ]
    );
    for (id, capability) in (1_u64..).zip(Capability::ALL) {
        let requested = operation(session, id, capability);
        let confirmation = match capability {
            ReadProjectState | ReadRendersAndSnapshots => Confirmation::Direct,
            EditProject => Confirmation::Preview,
            SaveCopy | ExportNewFile => Confirmation::Ask,
            _ => {
                assert_denied(&mut grant, requested, GrantDenial::CapabilityDisabled);
                continue;
            }
        };
        let permit = ready(&mut grant, requested, confirmation);
        if confirmation != Confirmation::Direct {
            let context = audited(&grant, &permit);
            let receipt = grant.commit(permit, context, |_| {
                panic!("missing approval reached the effect")
            });
            assert_eq!(
                receipt.result,
                OperationResult::Denied(GrantDenial::ConfirmationRequired)
            );
            assert_eq!(receipt.confirmation, Some(confirmation));
        }
    }
    let mut render_to_disk = operation(session, 12, ReadRendersAndSnapshots);
    render_to_disk
        .files
        .push(file(CreateNew, export_file("mix.wav")));
    ready(&mut grant, render_to_disk, Confirmation::Ask);

    let permit = ready(
        &mut grant,
        operation(session, 13, EditProject),
        Confirmation::Preview,
    );
    let context = audited(&grant, &permit);
    assert_eq!(
        approval(&grant, &permit).err(),
        Some(GrantDenial::ConfirmationRequired)
    );
    let receipt = grant.commit(permit, context, |_| {
        panic!("a request-card approval accepted a preview")
    });
    assert_eq!(
        receipt.result,
        OperationResult::Denied(GrantDenial::ConfirmationRequired)
    );

    let permit = ready(
        &mut grant,
        operation(session, 14, EditProject),
        Confirmation::Preview,
    );
    let context = accepted(&grant, &permit);
    let receipt = grant.commit(permit, context, |_| (OperationResult::Committed, 11));
    assert_eq!(receipt.result, OperationResult::Committed);
    assert_eq!(receipt.to_json()["confirmation"], "preview");
    assert_eq!(
        approvals
            .asked()
            .into_iter()
            .map(|(_, confirmation)| confirmation)
            .collect::<Vec<_>>(),
        [Confirmation::Preview; 2]
    );
}

#[test]
fn custom_uses_each_capability_rule_and_asks_for_destructive_edits() {
    let mut permissions = Permissions::for_preset(Preset::ViewOnly);
    assert_eq!(
        permissions.set(ReadProjectState, Some(ConfirmationRule::AskEachTime)),
        Err(InvalidConfirmationRule)
    );
    assert_eq!(
        permissions.set(Record, Some(ConfirmationRule::PreviewThenAccept)),
        Err(InvalidConfirmationRule)
    );
    assert_eq!(permissions.preset(), Preset::ViewOnly);
    permissions
        .set(
            EditProject,
            Some(ConfirmationRule::AskBeforeOverwriteOrDelete),
        )
        .unwrap();
    permissions
        .set(Record, Some(ConfirmationRule::AskEachTime))
        .unwrap();
    permissions
        .set(ChooseAudioMidiDevices, Some(ConfirmationRule::Direct))
        .unwrap();
    assert_eq!(permissions.preset(), Preset::Custom);
    assert_eq!(
        permissions.capabilities().collect::<Vec<_>>(),
        [
            ReadProjectState,
            ReadRendersAndSnapshots,
            EditProject,
            Record,
            ChooseAudioMidiDevices
        ]
    );
    let (mut grant, session) = configured(permissions);
    ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Direct,
    );
    let mut remove_track = operation(session, 2, EditProject);
    remove_track.destructive_edit = true;
    let remove = ready(&mut grant, remove_track, Confirmation::Ask);
    let record = ready(&mut grant, operation(session, 3, Record), Confirmation::Ask);
    let mut context = audited(&grant, &remove);
    context.approval = Some(approval(&grant, &record).unwrap());
    assert_eq!(
        grant
            .commit(remove, context, |_| panic!(
                "another operation's approval was reused"
            ))
            .result,
        OperationResult::Denied(GrantDenial::ConfirmationRequired)
    );

    let context = accepted(&grant, &record);
    assert_eq!(
        grant
            .commit(record, context, |_| (OperationResult::Committed, 11))
            .result,
        OperationResult::Committed
    );
    ready(
        &mut grant,
        operation(session, 4, ChooseAudioMidiDevices),
        Confirmation::Direct,
    );
    assert_denied(
        &mut grant,
        operation(session, 5, SaveCopy),
        GrantDenial::CapabilityDisabled,
    );
}

#[test]
fn approved_full_access_commits_each_capability_without_operation_confirmation() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let all = [
        ReadProjectState,
        ReadRendersAndSnapshots,
        EditProject,
        ImportAllowedAudio,
        SaveCopy,
        ExportNewFile,
        OverwriteOrDeleteFiles,
        PlayAndStop,
        Record,
        ChooseAudioMidiDevices,
        OpenCreateCloseProject,
    ];
    assert_eq!(
        grant.discover(session).unwrap(),
        all.map(|capability| (capability, ConfirmationRule::Direct))
    );
    let mut effects = Vec::new();
    for (id, capability) in (1_u64..).zip(all) {
        let mut requested = operation(session, id, capability);
        requested.claimed_preset = Some(Preset::FullAccess);
        requested.destructive_edit = capability == EditProject;
        let permit = ready(&mut grant, requested, Confirmation::Direct);
        let context = audited(&grant, &permit);
        let receipt = grant.commit(permit, context, |operation| {
            effects.push(operation.capability);
            (OperationResult::Committed, 11)
        });
        assert_eq!(receipt.result, OperationResult::Committed);
        assert_eq!(receipt.capability, capability);
        assert_eq!(receipt.to_json()["confirmation"], "direct");
    }
    assert_eq!(effects, all);
}

#[test]
fn claimed_full_access_cannot_replace_a_window_and_connection_approval() {
    let (mut grant, session) = with_preset(Preset::ReviewEdits);
    let mut forged = operation(session, 1, EditProject);
    forged.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, forged, GrantDenial::PresetMismatch);
    ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Preview,
    );

    grant.select(Permissions::for_preset(Preset::FullAccess));
    let mut forged = operation(session, 2, Record);
    forged.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, forged, GrantDenial::PresetMismatch);
    assert_denied(
        &mut grant,
        operation(session, 2, Record),
        GrantDenial::CapabilityDisabled,
    );
    ready(
        &mut grant,
        operation(session, 3, EditProject),
        Confirmation::Preview,
    );

    let reapproved = grant.approve(&Capability::ALL).unwrap();
    ready(
        &mut grant,
        operation(reapproved, 2, Record),
        Confirmation::Direct,
    );
    assert_denied(
        &mut grant,
        operation(session, 4, ReadProjectState),
        GrantDenial::SessionInactive,
    );
}

#[test]
fn full_access_checks_each_target_and_never_expands_the_export_root() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let base = folders().project.unwrap().parent().unwrap().to_path_buf();
    let sibling = base.join("project-other/audio.wav");
    for (id, capability, access) in [
        (1, ReadRendersAndSnapshots, file(Read, sibling)),
        (2, SaveCopy, file(CreateNew, base.join("outside.lotus"))),
        (
            3,
            OverwriteOrDeleteFiles,
            file(OverwriteOrDelete, export_file("old.wav")),
        ),
        (
            4,
            ReadRendersAndSnapshots,
            file(Read, export_file("existing.wav")),
        ),
        (
            5,
            ExportNewFile,
            file(CreateNew, project_file("../escaped.wav")),
        ),
        (6, Record, file(CreateNew, PathBuf::from("relative.wav"))),
        (
            7,
            OpenCreateCloseProject,
            file(Read, base.join("outside.lotus")),
        ),
        (8, ExportNewFile, file(CreateNew, folders().export.unwrap())),
    ] {
        let mut requested = operation(session, id, capability);
        requested.files = vec![access];
        assert_denied(&mut grant, requested, GrantDenial::FolderDenied);
    }

    let mut import = operation(session, 9, ImportAllowedAudio);
    import.files[0] = file(Read, base.join("outside.wav"));
    assert_denied(&mut grant, import, GrantDenial::FolderDenied);
    let mut import = operation(session, 10, ImportAllowedAudio);
    import.files[1] = file(CreateNew, export_file("copy.wav"));
    assert_denied(&mut grant, import, GrantDenial::FolderDenied);
    let mut import = operation(session, 11, ImportAllowedAudio);
    import.files.clear();
    assert_denied(&mut grant, import, GrantDenial::MissingFileTarget);

    grant.set_allowed_folders(
        AllowedFolders::new(folders().project, Some(project_file("exports"))).unwrap(),
    );
    let mut overwrite = operation(session, 12, OverwriteOrDeleteFiles);
    overwrite.files = vec![file(OverwriteOrDelete, project_file("exports/old.wav"))];
    assert_denied(&mut grant, overwrite, GrantDenial::FolderDenied);
    let mut export = operation(session, 13, ExportNewFile);
    export.files = vec![file(CreateNew, project_file("exports/new.wav"))];
    ready(&mut grant, export, Confirmation::Direct);
    let mut overwrite = operation(session, 14, OverwriteOrDeleteFiles);
    overwrite.files = vec![file(OverwriteOrDelete, project_file("exports"))];
    assert_denied(&mut grant, overwrite, GrantDenial::FolderDenied);
}

#[test]
fn tightening_revokes_affected_work_and_restoring_settings_cannot_resurrect_it() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let record = ready(
        &mut grant,
        operation(session, 1, Record),
        Confirmation::Direct,
    );
    let edit = ready(
        &mut grant,
        operation(session, 2, EditProject),
        Confirmation::Direct,
    );
    let read = ready(
        &mut grant,
        operation(session, 3, ReadProjectState),
        Confirmation::Direct,
    );
    let mut narrowed = Permissions::for_preset(Preset::FullAccess);
    narrowed.set(Record, None).unwrap();
    narrowed
        .set(EditProject, Some(ConfirmationRule::PreviewThenAccept))
        .unwrap();
    grant.select(narrowed);
    assert_eq!(grant.recheck(&record), Err(GrantDenial::CapabilityDisabled));
    assert_eq!(grant.recheck(&edit), Err(GrantDenial::ApprovalChanged));
    assert_eq!(grant.recheck(&read), Ok(()));
    assert_eq!(
        intent(&grant, &record).err(),
        Some(GrantDenial::CapabilityDisabled)
    );
    assert_eq!(
        approval(&grant, &edit).err(),
        Some(GrantDenial::ApprovalChanged)
    );
    grant.select(Permissions::for_preset(Preset::FullAccess));
    for (permit, reason) in [
        (record, GrantDenial::CapabilityDisabled),
        (edit, GrantDenial::ApprovalChanged),
    ] {
        let receipt = grant.commit(permit, CommitContext::default(), |_| {
            panic!("tightened permission still reached the effect")
        });
        assert_eq!(receipt.result, OperationResult::Denied(reason));
    }
    ready(
        &mut grant,
        operation(session, 4, EditProject),
        Confirmation::Preview,
    );

    let export = ready(
        &mut grant,
        operation(session, 5, ExportNewFile),
        Confirmation::Direct,
    );
    grant.set_allowed_folders(AllowedFolders::default());
    assert_eq!(grant.recheck(&export), Err(GrantDenial::FolderDenied));
    grant.set_allowed_folders(folders());
    assert_eq!(grant.recheck(&export), Err(GrantDenial::FolderDenied));
    assert_eq!(grant.recheck(&read), Ok(()));
}

#[test]
fn full_access_stops_before_commit_and_old_sessions_cannot_cross_windows_or_generations() {
    let (mut grant, first) = with_preset(Preset::FullAccess);
    let rejected = ready(
        &mut grant,
        operation(first, 1, EditProject),
        Confirmation::Direct,
    );
    let committed = ready(
        &mut grant,
        operation(first, 2, PlayAndStop),
        Confirmation::Direct,
    );
    let context = audited(&grant, &committed);
    let prior = grant.commit(committed, context, |_| (OperationResult::Committed, 11));
    let stale = audited(&grant, &rejected);
    grant.stop();
    assert_eq!(grant.approve(&Capability::ALL), None);
    assert_eq!(grant.discover(first), Err(GrantDenial::SessionInactive));
    assert_denied(
        &mut grant,
        operation(first, 2, PlayAndStop),
        GrantDenial::SessionInactive,
    );
    assert_eq!(
        intent(&grant, &rejected).err(),
        Some(GrantDenial::SessionInactive)
    );
    let late = grant.commit(rejected, stale, |_| {
        panic!("stopped operation still reached the effect")
    });
    assert_eq!(
        late.result,
        OperationResult::Denied(GrantDenial::SessionInactive)
    );
    assert_eq!(
        (prior.result, prior.revision),
        (OperationResult::Committed, 11)
    );

    grant.select(Permissions::for_preset(Preset::FullAccess));
    let second = grant.approve(&Capability::ALL).unwrap();
    assert_ne!(first, second);
    let (mut other, _) = with_preset(Preset::FullAccess);
    assert_denied(
        &mut other,
        operation(second, 1, ReadProjectState),
        GrantDenial::SessionInactive,
    );
    let queued = ready(
        &mut grant,
        operation(second, 1, EditProject),
        Confirmation::Direct,
    );
    grant.set_generation(3);
    assert_eq!(grant.recheck(&queued), Err(GrantDenial::SessionInactive));
    let third = grant.approve(&Capability::ALL).unwrap();
    assert_eq!(third.generation(), 3);
    assert_denied(
        &mut grant,
        operation(second, 2, ReadProjectState),
        GrantDenial::SessionInactive,
    );
    ready(
        &mut grant,
        operation(third, 1, EditProject),
        Confirmation::Direct,
    );
    grant.revoke();
    assert_denied(
        &mut grant,
        operation(third, 2, ReadProjectState),
        GrantDenial::SessionInactive,
    );
}

#[test]
fn replay_preserves_the_original_receipt_and_cannot_commit_twice() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let permit = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Direct,
    );
    assert!(matches!(
        grant.admit(operation(session, 1, Record), 10),
        Admission::InFlight
    ));
    let mut calls = 0;
    let mut context = audited(&grant, &permit);
    context.revision = 11;
    let receipt = grant.commit(permit, context, |operation| {
        assert_eq!(operation.expected_revision, 10);
        calls += 1;
        (OperationResult::Committed, 12)
    });
    assert_eq!(
        finished(grant.admit(operation(session, 1, Record), 99)),
        receipt
    );
    assert_eq!(calls, 1);
    let serialized = receipt.to_json();
    assert_eq!(serialized["operation_id"], "1");
    assert_eq!(serialized["session_id"], session.serial().to_string());
    assert_eq!(serialized["window_id"], "1");
    assert_eq!(serialized["generation"], "2");
    assert_eq!(serialized["capability"], "edit_project");
    assert_eq!(serialized["expected_revision"], "10");
    assert_eq!(serialized["revision"], "12");
    assert_eq!(serialized["result"], "committed");

    let cancelled = ready(
        &mut grant,
        operation(session, 2, EditProject),
        Confirmation::Direct,
    );
    let receipt = grant.cancel(cancelled, 13);
    assert_eq!(receipt.to_json()["reason"], "CANCELLED");
    assert_eq!(
        finished(grant.admit(operation(session, 2, EditProject), 14)),
        receipt
    );

    for (id, (result, status)) in (3_u64..).zip([
        (
            OperationResult::Denied(GrantDenial::RevisionConflict),
            "denied",
        ),
        (OperationResult::Failed, "failed"),
    ]) {
        let permit = ready(
            &mut grant,
            operation(session, id, Record),
            Confirmation::Direct,
        );
        let context = audited(&grant, &permit);
        let receipt = grant.commit(permit, context, |_| (result, 15));
        assert_eq!(receipt.to_json()["result"], status);
        assert_eq!(
            finished(grant.admit(operation(session, id, Record), 16)),
            receipt
        );
    }
}

#[test]
fn audit_is_required_even_for_unconfirmed_full_access_effects() {
    let audit = ScriptedAuditPort::replying(&[true, true, false], true);
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::FullAccess),
        &ScriptedApprovalPort::always(Reading::Accepted),
        &audit,
    );
    let pending = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Direct,
    );
    let context = audited(&grant, &pending);
    grant.set_audit_ready(false);
    assert_eq!(
        grant.discover(session).unwrap(),
        [
            (ReadProjectState, ConfirmationRule::Direct),
            (ReadRendersAndSnapshots, ConfirmationRule::Direct)
        ]
    );
    assert_eq!(
        intent(&grant, &pending).err(),
        Some(GrantDenial::AuditUnavailable)
    );
    let receipt = grant.commit(pending, context, |_| {
        panic!("disabled audit still allowed a write")
    });
    assert_eq!(
        receipt.result,
        OperationResult::Denied(GrantDenial::AuditUnavailable)
    );
    assert_denied(
        &mut grant,
        operation(session, 2, ChooseAudioMidiDevices),
        GrantDenial::AuditUnavailable,
    );

    let mut disk_read = operation(session, 3, ReadRendersAndSnapshots);
    disk_read.files.push(file(Read, project_file("source.wav")));
    assert_denied(&mut grant, disk_read, GrantDenial::AuditUnavailable);
    ready(
        &mut grant,
        operation(session, 4, ReadRendersAndSnapshots),
        Confirmation::Direct,
    );
    grant.set_audit_ready(true);

    let other = ready(
        &mut grant,
        operation(session, 5, EditProject),
        Confirmation::Direct,
    );
    let borrowed = intent(&grant, &other).unwrap();
    let missing = ready(
        &mut grant,
        operation(session, 6, EditProject),
        Confirmation::Direct,
    );
    let unrelated = ready(
        &mut grant,
        operation(session, 7, EditProject),
        Confirmation::Direct,
    );
    for (permit, audit_intent) in [(missing, None), (unrelated, Some(borrowed))] {
        let context = CommitContext {
            revision: 10,
            audit_intent,
            approval: None,
        };
        let receipt = grant.commit(permit, context, |_| {
            panic!("missing or unrelated audit intent allowed an effect")
        });
        assert_eq!(
            receipt.result,
            OperationResult::Denied(GrantDenial::AuditIntentRequired)
        );
    }
    assert_eq!(
        intent(&grant, &other).err(),
        Some(GrantDenial::AuditUnavailable)
    );
    let context = audited(&grant, &other);
    let receipt = grant.commit(other, context, |_| (OperationResult::Committed, 11));
    assert_eq!(receipt.result, OperationResult::Committed);
    assert_eq!(audit.asked().len(), 4);

    let rejected = assert_denied(
        &mut grant,
        {
            let mut operation = operation(session, 8, SaveCopy);
            operation.files[0].resolved_target = project_file("../outside-sentinel.lotus");
            operation
        },
        GrantDenial::FolderDenied,
    );
    assert_eq!(rejected.to_json()["reason"], "FOLDER_DENIED");
    assert!(!rejected.to_json().to_string().contains("outside-sentinel"));
}

#[test]
fn unusable_folder_roots_are_rejected_before_they_can_allow_anything() {
    let project = folders().project.unwrap();
    for root in [
        PathBuf::new(),
        PathBuf::from("relative/root"),
        PathBuf::from("/"),
        project.join("../escape"),
    ] {
        assert_eq!(
            AllowedFolders::new(Some(root.clone()), None).err(),
            Some(InvalidFolderRoot)
        );
        assert_eq!(
            AllowedFolders::new(None, Some(root)).err(),
            Some(InvalidFolderRoot)
        );
    }
    assert_eq!(
        AllowedFolders::new(Some(project.clone()), Some(PathBuf::new())).err(),
        Some(InvalidFolderRoot)
    );
    assert_eq!(
        AllowedFolders::new(Some(PathBuf::new()), Some(project.clone())).err(),
        Some(InvalidFolderRoot)
    );
    assert!(AllowedFolders::new(Some(project), None).is_ok());
}

#[test]
fn empty_allowed_folders_deny_every_file_action() {
    let anywhere = std::env::temp_dir().join("anywhere.wav");
    for empty in [
        AllowedFolders::default(),
        AllowedFolders::new(None, None).unwrap(),
    ] {
        let mut grant = new_grant(&Capability::ALL, None, empty);
        grant.set_audit_ready(true);
        grant.select(Permissions::for_preset(Preset::FullAccess));
        let session = grant.approve(&Capability::ALL).unwrap();
        for (id, (capability, kind)) in (1_u64..).zip([
            (ReadRendersAndSnapshots, Read),
            (ReadRendersAndSnapshots, CreateNew),
            (ExportNewFile, CreateNew),
            (SaveCopy, CreateNew),
            (OverwriteOrDeleteFiles, OverwriteOrDelete),
            (Record, CreateNew),
            (OpenCreateCloseProject, Read),
        ]) {
            let mut requested = operation(session, id, capability);
            requested.files = vec![file(kind, anywhere.clone())];
            assert_denied(&mut grant, requested, GrantDenial::FolderDenied);
        }
        assert_denied(
            &mut grant,
            operation(session, 8, ImportAllowedAudio),
            GrantDenial::FolderDenied,
        );
        ready(
            &mut grant,
            operation(session, 9, ReadProjectState),
            Confirmation::Direct,
        );
    }
}

macro_rules! assert_not_impl {
    ($ty:ty: $bound:path) => {
        const _: fn() = || {
            trait Probe<A> {
                fn probe() {}
            }
            impl<T> Probe<()> for T {}
            impl<T: $bound> Probe<u8> for T {}
            let _ = <$ty as Probe<_>>::probe;
        };
    };
}

assert_not_impl!(Approval: Clone);
assert_not_impl!(Approval: Copy);
assert_not_impl!(Approval: Default);
assert_not_impl!(AuditIntent: Clone);
assert_not_impl!(AuditIntent: Copy);
assert_not_impl!(AuditIntent: Default);

const _: fn() = || {
    fn auto_traits<T: Send + Sync>() {}
    auto_traits::<Grant>();
};

fn plan(
    session: SessionId,
    id: u64,
    capability: Capability,
    action: Action,
    files: Vec<FileAccess>,
) -> Operation {
    let mut requested = operation(session, id, capability);
    requested.action = action;
    requested.files = files;
    requested
}

fn render_with(session: SessionId, id: u64, access: FileAccess) -> Operation {
    plan(
        session,
        id,
        ReadRendersAndSnapshots,
        Action::Standard,
        vec![access],
    )
}

#[test]
fn recording_start_and_project_open_need_a_guarded_target_but_stop_and_close_do_not() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    for (id, capability, action, files) in [
        (1, Record, Action::RecordStart, vec![]),
        (
            2,
            Record,
            Action::RecordStart,
            vec![file(Read, project_file("media/recording.wav"))],
        ),
        (3, OpenCreateCloseProject, Action::OpenProject, vec![]),
        (
            4,
            OpenCreateCloseProject,
            Action::OpenProject,
            vec![file(CreateNew, project_file("next.lotus"))],
        ),
        (5, OpenCreateCloseProject, Action::CreateProject, vec![]),
        (
            6,
            OpenCreateCloseProject,
            Action::CreateProject,
            vec![file(Read, project_file("next.lotus"))],
        ),
    ] {
        assert_denied(
            &mut grant,
            plan(session, id, capability, action, files),
            GrantDenial::MissingFileTarget,
        );
    }

    let outside = folders().project.unwrap().join("../outside.lotus");
    for (id, capability, action, files) in [
        (7, Record, Action::RecordStop, vec![]),
        (8, OpenCreateCloseProject, Action::CloseProject, vec![]),
        (
            9,
            Record,
            Action::RecordStart,
            vec![file(CreateNew, project_file("media/take.wav"))],
        ),
        (
            10,
            OpenCreateCloseProject,
            Action::OpenProject,
            vec![file(Read, project_file("next.lotus"))],
        ),
        (
            11,
            OpenCreateCloseProject,
            Action::CreateProject,
            vec![file(CreateNew, project_file("fresh.lotus"))],
        ),
        (
            12,
            OpenCreateCloseProject,
            Action::CloseProject,
            vec![
                file(OverwriteOrDelete, project_file("original.lotus")),
                file(CreateNew, project_file("original.lotus.bak")),
            ],
        ),
    ] {
        ready(
            &mut grant,
            plan(session, id, capability, action, files),
            Confirmation::Direct,
        );
    }
    for (id, action, files) in [
        (
            13,
            Action::CloseProject,
            vec![file(OverwriteOrDelete, outside.clone())],
        ),
        (
            14,
            Action::OpenProject,
            vec![
                file(Read, project_file("next.lotus")),
                file(OverwriteOrDelete, outside.clone()),
            ],
        ),
        (
            15,
            Action::CreateProject,
            vec![file(CreateNew, outside.clone())],
        ),
    ] {
        assert_denied(
            &mut grant,
            plan(session, id, OpenCreateCloseProject, action, files),
            GrantDenial::FolderDenied,
        );
    }

    let mut narrowed = Permissions::for_preset(Preset::FullAccess);
    narrowed.set(OverwriteOrDeleteFiles, None).unwrap();
    let (mut limited, limited_session) = configured(narrowed);
    assert_denied(
        &mut limited,
        plan(
            limited_session,
            1,
            OpenCreateCloseProject,
            Action::CloseProject,
            vec![file(OverwriteOrDelete, project_file("original.lotus"))],
        ),
        GrantDenial::CapabilityDisabled,
    );

    for (id, capability, action) in [
        (20, Record, Action::Standard),
        (21, OpenCreateCloseProject, Action::Standard),
        (22, EditProject, Action::RecordStart),
        (23, PlayAndStop, Action::CloseProject),
        (24, Record, Action::OpenProject),
        (25, OpenCreateCloseProject, Action::RecordStop),
    ] {
        assert_denied(
            &mut grant,
            plan(session, id, capability, action, Vec::new()),
            GrantDenial::ActionNotAllowed,
        );
    }

    let start = ready(
        &mut grant,
        plan(
            session,
            30,
            Record,
            Action::RecordStart,
            vec![file(CreateNew, project_file("media/take.wav"))],
        ),
        Confirmation::Direct,
    );
    let open = ready(
        &mut grant,
        plan(
            session,
            31,
            OpenCreateCloseProject,
            Action::OpenProject,
            vec![file(Read, project_file("next.lotus"))],
        ),
        Confirmation::Direct,
    );
    for permit in [start, open] {
        let receipt = grant.commit(permit, CommitContext::default(), |_| {
            panic!("an unaudited start or open reached the effect")
        });
        assert_eq!(
            receipt.result,
            OperationResult::Denied(GrantDenial::AuditIntentRequired)
        );
    }
}

#[test]
fn read_capabilities_cannot_derive_overwrites_and_exports_need_their_own_capability() {
    let mut permissions = Permissions::for_preset(Preset::ViewOnly);
    permissions
        .set(OverwriteOrDeleteFiles, Some(ConfirmationRule::Direct))
        .unwrap();
    permissions
        .set(EditProject, Some(ConfirmationRule::Direct))
        .unwrap();
    let (mut grant, session) = configured(permissions);
    for (id, capability) in [(1, ReadRendersAndSnapshots), (2, ReadProjectState)] {
        let mut requested = operation(session, id, capability);
        requested.files = vec![file(OverwriteOrDelete, project_file("original.lotus"))];
        assert_denied(&mut grant, requested, GrantDenial::ActionNotAllowed);
    }
    assert_denied(
        &mut grant,
        render_with(session, 3, file(CreateNew, export_file("mix.wav"))),
        GrantDenial::CapabilityDisabled,
    );
    let mut edit = operation(session, 4, EditProject);
    edit.files = vec![file(OverwriteOrDelete, project_file("original.lotus"))];
    ready(&mut grant, edit, Confirmation::Direct);

    let mut permissions = Permissions::for_preset(Preset::ViewOnly);
    permissions
        .set(EditProject, Some(ConfirmationRule::Direct))
        .unwrap();
    let (mut grant, session) = configured(permissions);
    let mut edit = operation(session, 1, EditProject);
    edit.files = vec![file(OverwriteOrDelete, project_file("original.lotus"))];
    assert_denied(&mut grant, edit, GrantDenial::CapabilityDisabled);

    let (mut grant, session) = with_preset(Preset::FullAccess);
    assert_denied(
        &mut grant,
        render_with(
            session,
            1,
            file(OverwriteOrDelete, project_file("original.lotus")),
        ),
        GrantDenial::ActionNotAllowed,
    );
    ready(
        &mut grant,
        render_with(session, 2, file(CreateNew, export_file("mix.wav"))),
        Confirmation::Direct,
    );
}

#[test]
fn read_derived_disk_writes_need_the_audit_intent_of_their_own_operation() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let other = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Direct,
    );
    let borrowed = intent(&grant, &other).unwrap();
    let missing = ready(
        &mut grant,
        render_with(session, 2, file(CreateNew, export_file("a.wav"))),
        Confirmation::Direct,
    );
    let unrelated = ready(
        &mut grant,
        render_with(session, 3, file(CreateNew, export_file("b.wav"))),
        Confirmation::Direct,
    );
    for (permit, audit_intent) in [(missing, None), (unrelated, Some(borrowed))] {
        let context = CommitContext {
            revision: 10,
            audit_intent,
            approval: None,
        };
        let receipt = grant.commit(permit, context, |_| {
            panic!("a render published a file without its own audit intent")
        });
        assert_eq!(
            receipt.result,
            OperationResult::Denied(GrantDenial::AuditIntentRequired)
        );
    }
    let published = ready(
        &mut grant,
        render_with(session, 4, file(CreateNew, export_file("c.wav"))),
        Confirmation::Direct,
    );
    let context = audited(&grant, &published);
    let receipt = grant.commit(published, context, |_| (OperationResult::Committed, 11));
    assert_eq!(receipt.result, OperationResult::Committed);

    let read = ready(
        &mut grant,
        render_with(session, 5, file(Read, project_file("source.wav"))),
        Confirmation::Direct,
    );
    let mut calls = 0;
    let receipt = grant.commit(read, CommitContext::default(), |_| {
        calls += 1;
        (OperationResult::NoChange, 10)
    });
    assert_eq!((receipt.result, calls), (OperationResult::NoChange, 1));

    let (mut grant, session) = with_preset(Preset::ReviewEdits);
    let permit = ready(
        &mut grant,
        render_with(session, 1, file(CreateNew, export_file("a.wav"))),
        Confirmation::Ask,
    );
    let context = CommitContext {
        revision: 10,
        approval: Some(approval(&grant, &permit).unwrap()),
        audit_intent: None,
    };
    let receipt = grant.commit(permit, context, |_| {
        panic!("an approved render published a file without an audit intent")
    });
    assert_eq!(
        receipt.result,
        OperationResult::Denied(GrantDenial::AuditIntentRequired)
    );
}

#[test]
fn a_finished_retry_returns_its_receipt_after_the_preset_changes_but_new_claims_do_not() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let mut claimed = operation(session, 1, EditProject);
    claimed.claimed_preset = Some(Preset::FullAccess);
    let permit = ready(&mut grant, claimed, Confirmation::Direct);
    let context = audited(&grant, &permit);
    let receipt = grant.commit(permit, context, |_| (OperationResult::Committed, 11));
    assert_eq!(receipt.result, OperationResult::Committed);

    grant.select(Permissions::for_preset(Preset::ViewOnly));
    let mut closed = operation(session, 2, Record);
    closed.claimed_preset = Some(Preset::ViewOnly);
    assert_denied(&mut grant, closed, GrantDenial::PresetMismatch);
    let terminal_denial = assert_denied(
        &mut grant,
        operation(session, 3, Record),
        GrantDenial::CapabilityDisabled,
    );

    let mut retry = operation(session, 1, EditProject);
    retry.claimed_preset = Some(Preset::FullAccess);
    assert_eq!(finished(grant.admit(retry, 99)), receipt);
    let mut retry = operation(session, 3, Record);
    retry.claimed_preset = Some(Preset::ReviewEdits);
    assert_eq!(finished(grant.admit(retry, 99)), terminal_denial);

    let mut fresh = operation(session, 4, ReadProjectState);
    fresh.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, fresh, GrantDenial::PresetMismatch);

    grant.stop();
    let mut stale = operation(session, 1, EditProject);
    stale.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, stale, GrantDenial::SessionInactive);
}

#[test]
fn tightening_ends_affected_in_flight_ids_with_their_reason_instead_of_leaving_them_pending() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let record = ready(
        &mut grant,
        operation(session, 1, Record),
        Confirmation::Direct,
    );
    let edit = ready(
        &mut grant,
        operation(session, 2, EditProject),
        Confirmation::Direct,
    );
    ready(
        &mut grant,
        operation(session, 3, ReadProjectState),
        Confirmation::Direct,
    );
    assert!(matches!(
        grant.admit(operation(session, 1, Record), 10),
        Admission::InFlight
    ));
    let mut narrowed = Permissions::for_preset(Preset::FullAccess);
    narrowed.set(Record, None).unwrap();
    narrowed
        .set(EditProject, Some(ConfirmationRule::PreviewThenAccept))
        .unwrap();
    grant.select(narrowed);

    let ended = finished(grant.admit(operation(session, 1, Record), 99));
    assert_eq!(
        ended.result,
        OperationResult::Denied(GrantDenial::CapabilityDisabled)
    );
    assert_eq!(ended.revision, 10);
    assert_eq!(ended.confirmation, Some(Confirmation::Direct));
    assert_eq!(
        finished(grant.admit(operation(session, 2, EditProject), 99)).result,
        OperationResult::Denied(GrantDenial::ApprovalChanged)
    );
    assert!(matches!(
        grant.admit(operation(session, 3, ReadProjectState), 99),
        Admission::InFlight
    ));

    let late = grant.commit(record, CommitContext::default(), |_| {
        panic!("an ended operation reached the effect")
    });
    assert_eq!(late, ended);
    let cancelled = grant.cancel(edit, 50);
    assert_eq!(
        cancelled.result,
        OperationResult::Denied(GrantDenial::ApprovalChanged)
    );
    assert_eq!(
        finished(grant.admit(operation(session, 2, EditProject), 99)),
        cancelled
    );

    let export = ready(
        &mut grant,
        operation(session, 4, ExportNewFile),
        Confirmation::Direct,
    );
    grant.set_allowed_folders(AllowedFolders::default());
    assert_eq!(
        finished(grant.admit(operation(session, 4, ExportNewFile), 99)).result,
        OperationResult::Denied(GrantDenial::FolderDenied)
    );
    grant.set_allowed_folders(folders());
    assert_eq!(grant.recheck(&export), Err(GrantDenial::FolderDenied));
    let late = grant.commit(export, CommitContext::default(), |_| {
        panic!("an ended export reached the effect")
    });
    assert_eq!(
        late.result,
        OperationResult::Denied(GrantDenial::FolderDenied)
    );

    let pending = ready(
        &mut grant,
        operation(session, 5, PlayAndStop),
        Confirmation::Direct,
    );
    grant.set_audit_ready(false);
    assert!(matches!(
        grant.admit(operation(session, 3, ReadProjectState), 99),
        Admission::InFlight
    ));
    assert_eq!(
        finished(grant.admit(operation(session, 5, PlayAndStop), 99)).result,
        OperationResult::Denied(GrantDenial::AuditUnavailable)
    );
    grant.set_audit_ready(true);
    assert_eq!(
        finished(grant.admit(operation(session, 5, PlayAndStop), 99)).result,
        OperationResult::Denied(GrantDenial::AuditUnavailable)
    );
    let late = grant.commit(pending, CommitContext::default(), |_| {
        panic!("an operation ended by an audit outage reached the effect")
    });
    assert_eq!(
        late.result,
        OperationResult::Denied(GrantDenial::AuditUnavailable)
    );

    grant.stop();
    assert_denied(
        &mut grant,
        operation(session, 3, ReadProjectState),
        GrantDenial::SessionInactive,
    );
}

#[test]
fn retained_receipts_are_bounded_and_no_submitted_id_can_run_again() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let last = 2 * (MAX_RETAINED_RECEIPTS as u64 + 5);
    let mut effects = 0;
    let mut receipts = Vec::new();
    for id in (2..=last).step_by(2) {
        let permit = ready(
            &mut grant,
            operation(session, id, PlayAndStop),
            Confirmation::Direct,
        );
        let context = audited(&grant, &permit);
        receipts.push(grant.commit(permit, context, |_| {
            effects += 1;
            (OperationResult::Committed, 11)
        }));
    }
    assert_eq!(effects, MAX_RETAINED_RECEIPTS + 5);
    assert_eq!(
        grant.session.as_ref().unwrap().operations.len(),
        MAX_RETAINED_RECEIPTS
    );

    for (index, id) in (2..=last).step_by(2).enumerate() {
        let retry = finished(grant.admit(operation(session, id, PlayAndStop), 99));
        if index < 5 {
            assert_eq!(
                retry.result,
                OperationResult::Denied(GrantDenial::OperationExpired)
            );
        } else {
            assert_eq!(retry, receipts[index]);
        }
    }
    assert_eq!(effects, MAX_RETAINED_RECEIPTS + 5);
    assert_denied(
        &mut grant,
        operation(session, 3, PlayAndStop),
        GrantDenial::OperationExpired,
    );
    ready(
        &mut grant,
        operation(session, 11, PlayAndStop),
        Confirmation::Direct,
    );
}

#[test]
fn denied_requests_with_fresh_ids_cannot_grow_the_ledger_without_bound() {
    let (mut grant, session) = with_preset(Preset::ViewOnly);
    let last = MAX_RETAINED_RECEIPTS as u64 + 10;
    for id in 1..=last {
        assert_denied(
            &mut grant,
            operation(session, id, Record),
            GrantDenial::CapabilityDisabled,
        );
    }
    assert_eq!(
        grant.session.as_ref().unwrap().operations.len(),
        MAX_RETAINED_RECEIPTS
    );
    assert_denied(
        &mut grant,
        operation(session, 1, Record),
        GrantDenial::OperationExpired,
    );
    assert_denied(
        &mut grant,
        operation(session, last, Record),
        GrantDenial::CapabilityDisabled,
    );
    ready(
        &mut grant,
        operation(session, last + 1, ReadProjectState),
        Confirmation::Direct,
    );
}

#[test]
fn pending_operations_are_bounded_and_registered_ids_are_still_served() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let mut held = Vec::new();
    for id in 1..=MAX_IN_FLIGHT as u64 {
        held.push(ready(
            &mut grant,
            operation(session, id, PlayAndStop),
            Confirmation::Direct,
        ));
    }
    let overflow = MAX_IN_FLIGHT as u64 + 1;
    assert_denied(
        &mut grant,
        operation(session, overflow, PlayAndStop),
        GrantDenial::TooManyPending,
    );
    assert!(matches!(
        grant.admit(operation(session, 1, PlayAndStop), 10),
        Admission::InFlight
    ));
    let first = held.remove(0);
    grant.cancel(first, 10);
    ready(
        &mut grant,
        operation(session, overflow, PlayAndStop),
        Confirmation::Direct,
    );
    assert_denied(
        &mut grant,
        operation(session, overflow + 1, PlayAndStop),
        GrantDenial::TooManyPending,
    );
}

#[test]
fn a_declining_approval_port_mints_no_credential_so_a_review_edit_cannot_commit() {
    let approvals = ScriptedApprovalPort::always(Reading::Declined);
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::ReviewEdits),
        &approvals,
        &ScriptedAuditPort::always(true),
    );
    let permit = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Preview,
    );
    let key = permit.operation().key;
    assert_eq!(
        approval(&grant, &permit).err(),
        Some(GrantDenial::ConfirmationRequired)
    );
    assert_eq!(approvals.asked(), [(key, Confirmation::Preview)]);
    let context = audited(&grant, &permit);
    let receipt = grant.commit(permit, context, |_| {
        panic!("a declined approval still reached the effect")
    });
    assert_eq!(
        receipt.result,
        OperationResult::Denied(GrantDenial::ConfirmationRequired)
    );
    assert_eq!(approvals.asked().len(), 1);
    assert_eq!(
        finished(grant.admit(operation(session, 1, EditProject), 99)),
        receipt
    );
}

#[test]
fn the_approval_port_may_accept_decline_or_fail_to_read_and_each_ends_differently() {
    let approvals = ScriptedApprovalPort::replying(
        &[Reading::Declined, Reading::Unreadable, Reading::Accepted],
        Reading::Declined,
    );
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::ReviewEdits),
        &approvals,
        &ScriptedAuditPort::always(true),
    );
    let permit = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Preview,
    );
    let key = permit.operation().key;
    let declined = approval(&grant, &permit).err();
    let unreadable = approval(&grant, &permit).err();
    assert_eq!(declined, Some(GrantDenial::ConfirmationRequired));
    assert_eq!(unreadable, Some(GrantDenial::ApprovalChanged));
    assert_eq!(
        declined.map(GrantDenial::code),
        Some("CONFIRMATION_REQUIRED")
    );
    assert_eq!(unreadable.map(GrantDenial::code), Some("APPROVAL_CHANGED"));
    assert!(approval(&grant, &permit).is_ok());
    assert_eq!(approvals.asked(), [(key, Confirmation::Preview); 3]);
}

#[test]
fn an_unreadable_approval_port_is_asked_once_and_mints_nothing_beside_a_matching_audit_intent() {
    let approvals = ScriptedApprovalPort::always(Reading::Unreadable);
    let audit = ScriptedAuditPort::always(true);
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::ReviewEdits),
        &approvals,
        &audit,
    );
    let permit = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Preview,
    );
    let key = permit.operation().key;
    let issued = approval(&grant, &permit);
    assert_eq!(issued.as_ref().err(), Some(&GrantDenial::ApprovalChanged));
    assert_eq!(approvals.asked(), [(key, Confirmation::Preview)]);
    let context = CommitContext {
        approval: issued.ok(),
        ..audited(&grant, &permit)
    };
    assert_eq!(audit.asked(), [(key, EditProject)]);
    let receipt = grant.commit(permit, context, |_| {
        panic!("an unreadable approval still reached the effect")
    });
    assert_eq!(
        receipt.result,
        OperationResult::Denied(GrantDenial::ConfirmationRequired)
    );
    assert_eq!(approvals.asked().len(), 1);
    assert_eq!(
        finished(grant.admit(operation(session, 1, EditProject), 99)),
        receipt
    );
}

#[test]
fn an_unreadable_approval_port_rejects_only_that_issuance_and_leaves_the_permit_live() {
    let approvals = ScriptedApprovalPort::replying(
        &[Reading::Unreadable, Reading::Accepted],
        Reading::Declined,
    );
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::ReviewEdits),
        &approvals,
        &ScriptedAuditPort::always(true),
    );
    let permit = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Preview,
    );
    let key = permit.operation().key;
    assert_eq!(
        approval(&grant, &permit).err(),
        Some(GrantDenial::ApprovalChanged)
    );
    assert_eq!(grant.recheck(&permit), Ok(()));
    assert!(matches!(
        grant.admit(operation(session, 1, EditProject), 99),
        Admission::InFlight
    ));
    let context = accepted(&grant, &permit);
    assert_eq!(approvals.asked(), [(key, Confirmation::Preview); 2]);
    let mut effects = 0;
    let receipt = grant.commit(permit, context, |_| {
        effects += 1;
        (OperationResult::Committed, 11)
    });
    assert_eq!((receipt.result, effects), (OperationResult::Committed, 1));
}

#[test]
fn each_issuance_asks_its_port_once_with_the_permit_key_and_required_method() {
    let approvals = ScriptedApprovalPort::replying(&[Reading::Accepted], Reading::Declined);
    let audit = ScriptedAuditPort::replying(&[true], false);
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::ReviewEdits),
        &approvals,
        &audit,
    );
    let permit = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Preview,
    );
    let key = permit.operation().key;
    assert!(approval(&grant, &permit).is_ok());
    assert_eq!(approvals.asked(), [(key, Confirmation::Preview)]);
    assert!(intent(&grant, &permit).is_ok());
    assert_eq!(audit.asked(), [(key, EditProject)]);

    assert_eq!(
        approval(&grant, &permit).err(),
        Some(GrantDenial::ConfirmationRequired)
    );
    assert_eq!(
        intent(&grant, &permit).err(),
        Some(GrantDenial::AuditUnavailable)
    );
    assert_eq!(approvals.asked().len(), 2);
    assert_eq!(audit.asked().len(), 2);
}

#[test]
fn full_access_skips_the_approval_port_but_every_effect_needs_a_written_audit_intent() {
    let approvals = ScriptedApprovalPort::always(Reading::Unreadable);
    let audit = ScriptedAuditPort::replying(&[false], true);
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::FullAccess),
        &approvals,
        &audit,
    );
    let first = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Direct,
    );
    let first_key = first.operation().key;
    let approved = approval(&grant, &first).unwrap();
    assert!(approvals.asked().is_empty());
    assert_eq!(
        intent(&grant, &first).err(),
        Some(GrantDenial::AuditUnavailable)
    );
    let context = CommitContext {
        revision: 10,
        approval: Some(approved),
        audit_intent: None,
    };
    let receipt = grant.commit(first, context, |_| {
        panic!("an unwritten audit intent reached the effect")
    });
    assert_eq!(
        receipt.result,
        OperationResult::Denied(GrantDenial::AuditIntentRequired)
    );

    let second = ready(
        &mut grant,
        operation(session, 2, EditProject),
        Confirmation::Direct,
    );
    let second_key = second.operation().key;
    let context = audited(&grant, &second);
    let mut effects = 0;
    let receipt = grant.commit(second, context, |_| {
        effects += 1;
        (OperationResult::Committed, 11)
    });
    assert_eq!((receipt.result, effects), (OperationResult::Committed, 1));
    assert_eq!(
        audit.asked(),
        [(first_key, EditProject), (second_key, EditProject)]
    );
    assert!(approvals.asked().is_empty());
}

#[test]
fn ports_are_not_asked_once_the_live_recheck_fails() {
    let approvals = ScriptedApprovalPort::always(Reading::Accepted);
    let audit = ScriptedAuditPort::always(true);
    let (mut grant, session) = configured_with_ports(
        Permissions::for_preset(Preset::ReviewEdits),
        &approvals,
        &audit,
    );
    let permit = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Preview,
    );
    grant.set_audit_ready(false);
    assert_eq!(
        approval(&grant, &permit).err(),
        Some(GrantDenial::AuditUnavailable)
    );
    assert_eq!(
        intent(&grant, &permit).err(),
        Some(GrantDenial::AuditUnavailable)
    );
    grant.set_audit_ready(true);
    assert_eq!(
        approval(&grant, &permit).err(),
        Some(GrantDenial::AuditUnavailable)
    );
    let receipt = grant.commit(permit, CommitContext::default(), |_| {
        panic!("an ended operation reached the effect")
    });
    assert_eq!(
        receipt.result,
        OperationResult::Denied(GrantDenial::AuditUnavailable)
    );

    let other = ready(
        &mut grant,
        operation(session, 2, EditProject),
        Confirmation::Preview,
    );
    grant.stop();
    assert_eq!(
        approval(&grant, &other).err(),
        Some(GrantDenial::SessionInactive)
    );
    assert_eq!(
        intent(&grant, &other).err(),
        Some(GrantDenial::SessionInactive)
    );
    assert!(approvals.asked().is_empty());
    assert!(audit.asked().is_empty());
}

#[test]
fn a_credential_for_another_key_or_method_cannot_be_reused() {
    let (mut grant, session) = with_preset(Preset::ReviewEdits);
    let edit = ready(
        &mut grant,
        operation(session, 1, EditProject),
        Confirmation::Preview,
    );
    let other_edit = ready(
        &mut grant,
        operation(session, 2, EditProject),
        Confirmation::Preview,
    );
    let copy = ready(
        &mut grant,
        operation(session, 3, SaveCopy),
        Confirmation::Ask,
    );
    for target in [other_edit, copy] {
        let context = CommitContext {
            approval: Some(approval(&grant, &edit).unwrap()),
            ..audited(&grant, &target)
        };
        let receipt = grant.commit(target, context, |_| {
            panic!("a credential issued for another operation reached the effect")
        });
        assert_eq!(
            receipt.result,
            OperationResult::Denied(GrantDenial::ConfirmationRequired)
        );
    }
    let context = accepted(&grant, &edit);
    let receipt = grant.commit(edit, context, |_| (OperationResult::Committed, 11));
    assert_eq!(receipt.result, OperationResult::Committed);
}

#[test]
fn a_late_commit_or_cancel_of_an_evicted_permit_expires_without_touching_the_ledger() {
    let last = MAX_RETAINED_RECEIPTS as u64 + 1;
    for cancel in [false, true] {
        let (mut grant, session) = with_preset(Preset::FullAccess);
        let survivor = ready(
            &mut grant,
            operation(session, 0, ReadProjectState),
            Confirmation::Direct,
        );
        let late = ready(
            &mut grant,
            operation(session, 1, Record),
            Confirmation::Direct,
        );
        grant.select(Permissions::for_preset(Preset::ViewOnly));
        let mut reads = Vec::new();
        for id in 2..=last {
            let permit = ready(
                &mut grant,
                operation(session, id, ReadProjectState),
                Confirmation::Direct,
            );
            reads.push(grant.commit(permit, CommitContext::default(), |_| {
                (OperationResult::NoChange, 10)
            }));
        }
        assert_denied(
            &mut grant,
            operation(session, 1, Record),
            GrantDenial::OperationExpired,
        );
        assert_eq!(grant.recheck(&late), Err(GrantDenial::OperationExpired));

        let receipt = if cancel {
            grant.cancel(late, 77)
        } else {
            grant.commit(late, CommitContext::default(), |_| {
                panic!("an expired permit reached the effect")
            })
        };
        assert_eq!(
            receipt.result,
            OperationResult::Denied(GrantDenial::OperationExpired)
        );
        assert_denied(
            &mut grant,
            operation(session, 1, Record),
            GrantDenial::OperationExpired,
        );
        for (id, original) in (2..).zip(&reads) {
            assert_eq!(
                finished(grant.admit(operation(session, id, ReadProjectState), 99)),
                *original
            );
        }

        assert!(matches!(
            grant.admit(operation(session, 0, ReadProjectState), 99),
            Admission::InFlight
        ));
        let mut effects = 0;
        let served = grant.commit(survivor, CommitContext::default(), |_| {
            effects += 1;
            (OperationResult::NoChange, 10)
        });
        assert_eq!((served.result, effects), (OperationResult::NoChange, 1));
    }
}

#[test]
fn after_a_preset_switch_explicit_claims_mismatch_and_only_an_unclaimed_id_meets_the_limit() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    let mut held = Vec::new();
    for id in 1..=MAX_IN_FLIGHT as u64 {
        held.push(ready(
            &mut grant,
            operation(session, id, ReadProjectState),
            Confirmation::Direct,
        ));
    }
    let overflow = MAX_IN_FLIGHT as u64 + 1;
    let mut current = operation(session, overflow, ReadProjectState);
    current.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, current, GrantDenial::TooManyPending);

    grant.select(Permissions::for_preset(Preset::ViewOnly));
    let mut stale = operation(session, overflow, ReadProjectState);
    stale.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, stale, GrantDenial::PresetMismatch);
    let mut renamed = operation(session, overflow, ReadProjectState);
    renamed.claimed_preset = Some(Preset::ViewOnly);
    assert_denied(&mut grant, renamed, GrantDenial::PresetMismatch);
    assert_denied(
        &mut grant,
        operation(session, overflow, ReadProjectState),
        GrantDenial::TooManyPending,
    );

    let mut replay = operation(session, 1, ReadProjectState);
    replay.claimed_preset = Some(Preset::FullAccess);
    assert!(matches!(grant.admit(replay, 99), Admission::InFlight));

    grant.cancel(held.remove(0), 10);
    let mut claimed = operation(session, overflow, ReadProjectState);
    claimed.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, claimed, GrantDenial::PresetMismatch);
    ready(
        &mut grant,
        operation(session, overflow, ReadProjectState),
        Confirmation::Direct,
    );
    assert_denied(
        &mut grant,
        operation(session, overflow + 1, ReadProjectState),
        GrantDenial::TooManyPending,
    );
    assert_eq!(held.len(), MAX_IN_FLIGHT - 1);

    let reapproved = grant.approve(&Capability::ALL).unwrap();
    let mut old = operation(session, overflow + 2, ReadProjectState);
    old.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, old, GrantDenial::SessionInactive);
    let mut renewed = operation(reapproved, 1, ReadProjectState);
    renewed.claimed_preset = Some(Preset::ViewOnly);
    ready(&mut grant, renewed, Confirmation::Direct);
}

#[test]
fn an_evicted_id_reports_expiry_before_a_stale_preset_claim_is_looked_at() {
    let (mut grant, session) = with_preset(Preset::ViewOnly);
    let last = MAX_RETAINED_RECEIPTS as u64 + 1;
    for id in 1..=last {
        assert_denied(
            &mut grant,
            operation(session, id, Record),
            GrantDenial::CapabilityDisabled,
        );
    }
    let mut retry = operation(session, 1, Record);
    retry.claimed_preset = Some(Preset::FullAccess);
    assert_denied(&mut grant, retry, GrantDenial::OperationExpired);
}

#[test]
fn read_derived_new_files_need_the_export_root_while_memory_reads_do_not() {
    let (mut grant, session) = with_preset(Preset::FullAccess);
    for (id, target) in [
        (1, project_file("render.wav")),
        (2, folders().export.unwrap()),
    ] {
        assert_denied(
            &mut grant,
            render_with(session, id, file(CreateNew, target)),
            GrantDenial::FolderDenied,
        );
    }
    ready(
        &mut grant,
        render_with(session, 3, file(CreateNew, export_file("render.wav"))),
        Confirmation::Direct,
    );

    grant.set_allowed_folders(AllowedFolders::new(folders().project, None).unwrap());
    for (id, target) in [
        (4, project_file("render.wav")),
        (5, export_file("render.wav")),
    ] {
        assert_denied(
            &mut grant,
            render_with(session, id, file(CreateNew, target)),
            GrantDenial::FolderDenied,
        );
    }
    ready(
        &mut grant,
        operation(session, 6, ReadRendersAndSnapshots),
        Confirmation::Direct,
    );
    ready(
        &mut grant,
        render_with(session, 7, file(Read, project_file("source.wav"))),
        Confirmation::Direct,
    );
    ready(
        &mut grant,
        operation(session, 8, SaveCopy),
        Confirmation::Direct,
    );
}
