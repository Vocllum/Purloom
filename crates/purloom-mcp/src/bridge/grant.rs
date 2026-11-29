#![allow(dead_code)]

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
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
}

impl Capability {
    pub const ALL: [Self; 11] = [
        Self::ReadProjectState,
        Self::ReadRendersAndSnapshots,
        Self::EditProject,
        Self::ImportAllowedAudio,
        Self::SaveCopy,
        Self::ExportNewFile,
        Self::OverwriteOrDeleteFiles,
        Self::PlayAndStop,
        Self::Record,
        Self::ChooseAudioMidiDevices,
        Self::OpenCreateCloseProject,
    ];

    fn is_read_only(self) -> bool {
        matches!(self, Self::ReadProjectState | Self::ReadRendersAndSnapshots)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ReadProjectState => "read_project_state",
            Self::ReadRendersAndSnapshots => "read_renders_and_snapshots",
            Self::EditProject => "edit_project",
            Self::ImportAllowedAudio => "import_allowed_audio",
            Self::SaveCopy => "save_copy",
            Self::ExportNewFile => "export_new_file",
            Self::OverwriteOrDeleteFiles => "overwrite_or_delete_files",
            Self::PlayAndStop => "play_and_stop",
            Self::Record => "record",
            Self::ChooseAudioMidiDevices => "choose_audio_midi_devices",
            Self::OpenCreateCloseProject => "open_create_close_project",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Off,
    ViewOnly,
    ReviewEdits,
    Custom,
    FullAccess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConfirmationRule {
    Direct,
    AskBeforeOverwriteOrDelete,
    AskEachTime,
    PreviewThenAccept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confirmation {
    Direct,
    Ask,
    Preview,
}

impl ConfirmationRule {
    fn confirmation(self, destructive: bool) -> Confirmation {
        match self {
            Self::AskEachTime => Confirmation::Ask,
            Self::AskBeforeOverwriteOrDelete if destructive => Confirmation::Ask,
            Self::PreviewThenAccept => Confirmation::Preview,
            Self::Direct | Self::AskBeforeOverwriteOrDelete => Confirmation::Direct,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidConfirmationRule;

#[derive(Clone)]
pub struct Permissions {
    preset: Preset,
    rules: [Option<ConfirmationRule>; Capability::ALL.len()],
}

impl Permissions {
    pub fn for_preset(preset: Preset) -> Self {
        let rules = Capability::ALL.map(|capability| match preset {
            Preset::Off | Preset::Custom => None,
            Preset::ViewOnly | Preset::ReviewEdits if capability.is_read_only() => {
                Some(ConfirmationRule::Direct)
            }
            Preset::ViewOnly => None,
            Preset::ReviewEdits => match capability {
                Capability::EditProject => Some(ConfirmationRule::PreviewThenAccept),
                Capability::SaveCopy | Capability::ExportNewFile => {
                    Some(ConfirmationRule::AskEachTime)
                }
                _ => None,
            },
            Preset::FullAccess => Some(ConfirmationRule::Direct),
        });
        Self { preset, rules }
    }

    pub fn preset(&self) -> Preset {
        self.preset
    }

    pub fn set(
        &mut self,
        capability: Capability,
        rule: Option<ConfirmationRule>,
    ) -> Result<(), InvalidConfirmationRule> {
        let valid = match rule {
            None | Some(ConfirmationRule::Direct) => true,
            Some(ConfirmationRule::AskEachTime) => {
                !capability.is_read_only() && capability != Capability::EditProject
            }
            Some(
                ConfirmationRule::AskBeforeOverwriteOrDelete | ConfirmationRule::PreviewThenAccept,
            ) => capability == Capability::EditProject,
        };
        if !valid {
            return Err(InvalidConfirmationRule);
        }
        self.preset = Preset::Custom;
        self.rules[capability as usize] = rule;
        Ok(())
    }

    pub fn capabilities(&self) -> impl Iterator<Item = Capability> + '_ {
        Capability::ALL
            .into_iter()
            .filter(|&capability| self.rule(capability).is_some())
    }

    fn rule(&self, capability: Capability) -> Option<ConfirmationRule> {
        self.rules[capability as usize]
    }

    fn limit_to(&mut self, allowed: &[Capability]) {
        for capability in Capability::ALL {
            if !allowed.contains(&capability) {
                self.rules[capability as usize] = None;
            }
        }
    }

    fn intersect(&mut self, other: &Self) {
        for (rule, other) in self.rules.iter_mut().zip(other.rules) {
            *rule = rule.zip(other).map(|(left, right)| left.max(right));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAccessKind {
    Read,
    CreateNew,
    OverwriteOrDelete,
}

pub struct FileAccess {
    pub kind: FileAccessKind,
    pub resolved_target: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidFolderRoot;

fn is_usable_root(root: &Path) -> bool {
    root.is_absolute()
        && root
            .components()
            .any(|part| matches!(part, Component::Normal(_)))
        && root.components().all(|part| part != Component::ParentDir)
}

#[derive(Default, PartialEq, Eq)]
pub struct AllowedFolders {
    project: Option<PathBuf>,
    export: Option<PathBuf>,
}

impl AllowedFolders {
    pub fn new(
        project: Option<PathBuf>,
        export: Option<PathBuf>,
    ) -> Result<Self, InvalidFolderRoot> {
        let roots = [project.as_deref(), export.as_deref()];
        if roots
            .into_iter()
            .flatten()
            .any(|root| !is_usable_root(root))
        {
            return Err(InvalidFolderRoot);
        }
        Ok(Self { project, export })
    }

    fn allows(&self, file: &FileAccess, capability: Capability) -> bool {
        let target = &file.resolved_target;
        let under = |root: &Path| target.as_path() != root && target.starts_with(root);
        if !target.is_absolute() || target.components().any(|part| part == Component::ParentDir) {
            return false;
        }
        if let Some(root) = self
            .export
            .as_deref()
            .filter(|root| target.starts_with(root))
        {
            return under(root)
                && file.kind == FileAccessKind::CreateNew
                && capability != Capability::ImportAllowedAudio;
        }
        let derived_new_file = capability.is_read_only() && file.kind == FileAccessKind::CreateNew;
        !derived_new_file && self.project.as_deref().is_some_and(under)
    }
}

static NEXT_BRIDGE_SESSION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SessionId {
    window_id: u64,
    generation: u64,
    serial: u64,
}

impl SessionId {
    pub fn window_id(self) -> u64 {
        self.window_id
    }

    pub fn generation(self) -> u64 {
        self.generation
    }

    pub fn serial(self) -> u64 {
        self.serial
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OperationId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OperationKey {
    pub session: SessionId,
    pub id: OperationId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Standard,
    RecordStart,
    RecordStop,
    OpenProject,
    CreateProject,
    CloseProject,
}

pub struct Operation {
    pub key: OperationKey,
    pub expected_revision: u64,
    pub capability: Capability,
    pub action: Action,
    pub claimed_preset: Option<Preset>,
    pub destructive_edit: bool,
    pub files: Vec<FileAccess>,
}

impl Operation {
    fn has_side_effects(&self) -> bool {
        !self.capability.is_read_only()
            || self
                .files
                .iter()
                .any(|file| file.kind != FileAccessKind::Read)
    }

    fn has_allowed_shape(&self) -> bool {
        let action_fits = match self.capability {
            Capability::Record => matches!(self.action, Action::RecordStart | Action::RecordStop),
            Capability::OpenCreateCloseProject => matches!(
                self.action,
                Action::OpenProject | Action::CreateProject | Action::CloseProject
            ),
            _ => self.action == Action::Standard,
        };
        let overwrites = self
            .files
            .iter()
            .any(|file| file.kind == FileAccessKind::OverwriteOrDelete);
        action_fits && !(self.capability.is_read_only() && overwrites)
    }

    fn has_required_files(&self) -> bool {
        let has = |kind| self.files.iter().any(|file| file.kind == kind);
        match (self.capability, self.action) {
            (Capability::ImportAllowedAudio, _) => {
                has(FileAccessKind::Read) && has(FileAccessKind::CreateNew)
            }
            (Capability::SaveCopy | Capability::ExportNewFile, _) => has(FileAccessKind::CreateNew),
            (Capability::OverwriteOrDeleteFiles, _) => has(FileAccessKind::OverwriteOrDelete),
            (Capability::Record, Action::RecordStart)
            | (Capability::OpenCreateCloseProject, Action::CreateProject) => {
                has(FileAccessKind::CreateNew)
            }
            (Capability::OpenCreateCloseProject, Action::OpenProject) => has(FileAccessKind::Read),
            _ => true,
        }
    }
}

pub enum Admission {
    Ready(OperationPermit),
    InFlight,
    Finished(OperationReceipt),
}

pub struct OperationPermit {
    operation: Arc<Operation>,
    confirmation: Confirmation,
    folders_revision: u64,
}

impl OperationPermit {
    pub fn operation(&self) -> &Operation {
        &self.operation
    }

    pub fn confirmation(&self) -> Confirmation {
        self.confirmation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantDenial {
    SessionInactive,
    PresetMismatch,
    CapabilityDisabled,
    FolderDenied,
    MissingFileTarget,
    ActionNotAllowed,
    OperationExpired,
    TooManyPending,
    AuditUnavailable,
    ApprovalChanged,
    ConfirmationRequired,
    AuditIntentRequired,
    RevisionConflict,
    Cancelled,
}

impl GrantDenial {
    pub fn code(self) -> &'static str {
        match self {
            Self::SessionInactive => "SESSION_INACTIVE",
            Self::PresetMismatch => "PRESET_MISMATCH",
            Self::CapabilityDisabled => "CAPABILITY_DISABLED",
            Self::FolderDenied => "FOLDER_DENIED",
            Self::MissingFileTarget => "MISSING_FILE_TARGET",
            Self::ActionNotAllowed => "ACTION_NOT_ALLOWED",
            Self::OperationExpired => "OPERATION_EXPIRED",
            Self::TooManyPending => "TOO_MANY_PENDING",
            Self::AuditUnavailable => "AUDIT_UNAVAILABLE",
            Self::ApprovalChanged => "APPROVAL_CHANGED",
            Self::ConfirmationRequired => "CONFIRMATION_REQUIRED",
            Self::AuditIntentRequired => "AUDIT_INTENT_REQUIRED",
            Self::RevisionConflict => "REVISION_CONFLICT",
            Self::Cancelled => "CANCELLED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationResult {
    Committed,
    NoChange,
    Failed,
    Denied(GrantDenial),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperationReceipt {
    pub key: OperationKey,
    pub expected_revision: u64,
    pub revision: u64,
    pub capability: Capability,
    pub confirmation: Option<Confirmation>,
    pub result: OperationResult,
}

impl OperationReceipt {
    pub fn to_json(self) -> Value {
        let (result, reason) = match self.result {
            OperationResult::Committed => ("committed", None),
            OperationResult::NoChange => ("no_change", None),
            OperationResult::Failed => ("failed", None),
            OperationResult::Denied(reason) => ("denied", Some(reason.code())),
        };
        json!({
            "operation_id": self.key.id.0.to_string(),
            "session_id": self.key.session.serial().to_string(),
            "window_id": self.key.session.window_id().to_string(),
            "generation": self.key.session.generation().to_string(),
            "expected_revision": self.expected_revision.to_string(),
            "revision": self.revision.to_string(),
            "capability": self.capability.name(),
            "confirmation": self.confirmation.map(|confirmation| match confirmation {
                Confirmation::Direct => "direct",
                Confirmation::Ask => "ask",
                Confirmation::Preview => "preview",
            }),
            "result": result,
            "reason": reason,
        })
    }

    fn denial(&self) -> Option<GrantDenial> {
        match self.result {
            OperationResult::Denied(reason) => Some(reason),
            _ => None,
        }
    }

    fn denied(operation: &Operation, revision: u64, reason: GrantDenial) -> Self {
        Self::new(operation, revision, None, OperationResult::Denied(reason))
    }

    fn new(
        operation: &Operation,
        revision: u64,
        confirmation: Option<Confirmation>,
        result: OperationResult,
    ) -> Self {
        Self {
            key: operation.key,
            expected_revision: operation.expected_revision,
            revision,
            capability: operation.capability,
            confirmation,
            result,
        }
    }
}

#[derive(Default)]
pub struct CommitContext {
    pub revision: u64,
    pub approval: Option<Approval>,
    pub audit_intent: Option<AuditIntent>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ApprovalReadFailed;

pub trait ApprovalPort: Send + Sync {
    fn accepted(
        &self,
        key: OperationKey,
        confirmation: Confirmation,
    ) -> Result<bool, ApprovalReadFailed>;
}

#[derive(Debug, PartialEq, Eq)]
pub struct AuditWriteFailed;

pub trait AuditPort: Send + Sync {
    fn write_intent(&self, plan: &Operation) -> Result<(), AuditWriteFailed>;
}

pub use credential::{Approval, AuditIntent};

mod credential {
    use super::{Confirmation, Grant, GrantDenial, OperationKey, OperationPermit};

    #[derive(Debug)]
    pub struct Approval {
        key: OperationKey,
        confirmation: Confirmation,
    }

    #[derive(Debug)]
    pub struct AuditIntent {
        key: OperationKey,
    }

    impl Approval {
        pub(super) fn matches(&self, key: OperationKey, confirmation: Confirmation) -> bool {
            self.key == key && self.confirmation == confirmation
        }
    }

    impl AuditIntent {
        pub(super) fn matches(&self, key: OperationKey) -> bool {
            self.key == key
        }
    }

    impl Grant {
        pub fn accept(&self, permit: &OperationPermit) -> Result<Approval, GrantDenial> {
            self.recheck(permit)?;
            let key = permit.operation().key;
            let confirmation = permit.confirmation();
            if confirmation != Confirmation::Direct {
                match self.approval_port.accepted(key, confirmation) {
                    Ok(true) => {}
                    Ok(false) => return Err(GrantDenial::ConfirmationRequired),
                    Err(_) => return Err(GrantDenial::ApprovalChanged),
                }
            }
            Ok(Approval { key, confirmation })
        }

        pub fn record_audit_intent(
            &self,
            permit: &OperationPermit,
        ) -> Result<AuditIntent, GrantDenial> {
            self.recheck(permit)?;
            self.audit_port
                .write_intent(permit.operation())
                .map_err(|_| GrantDenial::AuditUnavailable)?;
            Ok(AuditIntent {
                key: permit.operation().key,
            })
        }
    }
}

struct Pending {
    operation: Arc<Operation>,
    confirmation: Confirmation,
    folders_revision: u64,
    revision: u64,
}

enum Entry {
    InFlight(Pending),
    Done(OperationReceipt),
}

const MAX_IN_FLIGHT: usize = 64;
const MAX_RETAINED_RECEIPTS: usize = 1024;

struct ApprovedSession {
    id: SessionId,
    permissions: Permissions,
    operations: HashMap<OperationId, Entry>,
    retired_through: Option<u64>,
}

impl ApprovedSession {
    fn in_flight(&self) -> usize {
        self.operations
            .values()
            .filter(|entry| matches!(entry, Entry::InFlight(_)))
            .count()
    }

    fn is_retired(&self, id: OperationId) -> bool {
        self.retired_through.is_some_and(|floor| id.0 <= floor)
    }

    fn is_full(&self) -> bool {
        self.in_flight() >= MAX_IN_FLIGHT
    }

    fn retire_smallest_receipt_when_full(&mut self) {
        if self.operations.len() - self.in_flight() < MAX_RETAINED_RECEIPTS {
            return;
        }
        let smallest = self
            .operations
            .iter()
            .filter_map(|(id, entry)| matches!(entry, Entry::Done(_)).then_some(id.0))
            .min();
        if let Some(id) = smallest {
            self.operations.remove(&OperationId(id));
            self.retired_through = self.retired_through.max(Some(id));
        }
    }
}

pub struct Grant {
    window_id: u64,
    generation: u64,
    ceiling: Permissions,
    window: Permissions,
    folders: AllowedFolders,
    folders_revision: u64,
    audit_ready: bool,
    approval_port: Box<dyn ApprovalPort>,
    audit_port: Box<dyn AuditPort>,
    session: Option<ApprovedSession>,
}

impl Grant {
    pub fn new(
        window_id: u64,
        generation: u64,
        delivered: &[Capability],
        startup_limit: Option<&[Capability]>,
        folders: AllowedFolders,
        approval_port: Box<dyn ApprovalPort>,
        audit_port: Box<dyn AuditPort>,
    ) -> Self {
        let mut ceiling = Permissions::for_preset(Preset::FullAccess);
        ceiling.limit_to(delivered);
        if let Some(limit) = startup_limit {
            ceiling.limit_to(limit);
        }
        Self {
            window_id,
            generation,
            ceiling,
            window: Permissions::for_preset(Preset::Off),
            folders,
            folders_revision: 0,
            audit_ready: false,
            approval_port,
            audit_port,
            session: None,
        }
    }

    pub fn select(&mut self, permissions: Permissions) {
        self.window = permissions;
        if self.window.preset() == Preset::Off {
            self.revoke();
        } else if let Some(session) = &mut self.session {
            session.permissions.intersect(&self.window);
        }
        self.reconcile();
    }

    pub fn approve(&mut self, approved: &[Capability]) -> Option<SessionId> {
        if self.window.preset() == Preset::Off {
            return None;
        }
        let id = SessionId {
            window_id: self.window_id,
            generation: self.generation,
            serial: NEXT_BRIDGE_SESSION
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |serial| {
                    serial.checked_add(1)
                })
                .expect("bridge session IDs exhausted"),
        };
        let mut permissions = self.window.clone();
        permissions.intersect(&self.ceiling);
        permissions.limit_to(approved);
        self.session = Some(ApprovedSession {
            id,
            permissions,
            operations: HashMap::new(),
            retired_through: None,
        });
        Some(id)
    }

    pub fn set_generation(&mut self, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            self.revoke();
        }
    }

    pub fn set_allowed_folders(&mut self, folders: AllowedFolders) {
        if self.folders != folders {
            self.folders = folders;
            self.folders_revision = self
                .folders_revision
                .checked_add(1)
                .expect("folder revisions exhausted");
            self.reconcile();
        }
    }

    pub fn set_audit_ready(&mut self, ready: bool) {
        self.audit_ready = ready;
        self.reconcile();
    }

    pub fn revoke(&mut self) {
        self.session = None;
    }

    pub fn stop(&mut self) {
        self.select(Permissions::for_preset(Preset::Off));
    }

    pub fn discover(
        &self,
        id: SessionId,
    ) -> Result<Vec<(Capability, ConfirmationRule)>, GrantDenial> {
        let session = self.session(id)?;
        Ok(Capability::ALL
            .into_iter()
            .filter_map(|capability| {
                self.rule(session, capability)
                    .ok()
                    .map(|rule| (capability, rule))
            })
            .collect())
    }

    pub fn admit(&mut self, operation: Operation, revision: u64) -> Admission {
        let session = match self.session(operation.key.session) {
            Ok(session) => session,
            Err(reason) => {
                return Admission::Finished(OperationReceipt::denied(&operation, revision, reason))
            }
        };
        if let Some(entry) = session.operations.get(&operation.key.id) {
            return match entry {
                Entry::Done(receipt) => Admission::Finished(*receipt),
                Entry::InFlight(_) => Admission::InFlight,
            };
        }
        if session.is_retired(operation.key.id) {
            return Admission::Finished(OperationReceipt::denied(
                &operation,
                revision,
                GrantDenial::OperationExpired,
            ));
        }
        if !self.claim_matches(session, &operation) {
            return Admission::Finished(OperationReceipt::denied(
                &operation,
                revision,
                GrantDenial::PresetMismatch,
            ));
        }
        if session.is_full() {
            return Admission::Finished(OperationReceipt::denied(
                &operation,
                revision,
                GrantDenial::TooManyPending,
            ));
        }
        match self.confirmation(session, &operation) {
            Ok(confirmation) => {
                let operation = Arc::new(operation);
                let folders_revision = self.folders_revision;
                self.session.as_mut().unwrap().operations.insert(
                    operation.key.id,
                    Entry::InFlight(Pending {
                        operation: Arc::clone(&operation),
                        confirmation,
                        folders_revision,
                        revision,
                    }),
                );
                Admission::Ready(OperationPermit {
                    operation,
                    confirmation,
                    folders_revision,
                })
            }
            Err(reason) => Admission::Finished(
                self.finish(OperationReceipt::denied(&operation, revision, reason)),
            ),
        }
    }

    pub fn recheck(&self, permit: &OperationPermit) -> Result<(), GrantDenial> {
        let operation = permit.operation();
        let session = self.session(operation.key.session)?;
        match session.operations.get(&operation.key.id) {
            Some(Entry::InFlight(_)) => {}
            Some(Entry::Done(receipt)) => {
                return Err(receipt.denial().unwrap_or(GrantDenial::Cancelled))
            }
            None if session.is_retired(operation.key.id) => {
                return Err(GrantDenial::OperationExpired)
            }
            None => return Err(GrantDenial::SessionInactive),
        }
        self.check(
            session,
            operation,
            permit.confirmation(),
            permit.folders_revision,
        )
    }

    fn check(
        &self,
        session: &ApprovedSession,
        operation: &Operation,
        confirmation: Confirmation,
        folders_revision: u64,
    ) -> Result<(), GrantDenial> {
        let current = self.confirmation(session, operation)?;
        if current != confirmation
            || (!operation.files.is_empty() && self.folders_revision != folders_revision)
        {
            return Err(GrantDenial::ApprovalChanged);
        }
        Ok(())
    }

    fn reconcile(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        let stale: Vec<_> = session
            .operations
            .values()
            .filter_map(|entry| match entry {
                Entry::InFlight(pending) => self
                    .check(
                        session,
                        &pending.operation,
                        pending.confirmation,
                        pending.folders_revision,
                    )
                    .err()
                    .map(|reason| {
                        OperationReceipt::new(
                            &pending.operation,
                            pending.revision,
                            Some(pending.confirmation),
                            OperationResult::Denied(reason),
                        )
                    }),
                Entry::Done(_) => None,
            })
            .collect();
        for receipt in stale {
            self.finish(receipt);
        }
    }

    pub fn commit(
        &mut self,
        permit: OperationPermit,
        context: CommitContext,
        apply: impl FnOnce(&Operation) -> (OperationResult, u64),
    ) -> OperationReceipt {
        let operation = permit.operation();
        let confirmation = permit.confirmation();
        let approved = context
            .approval
            .as_ref()
            .is_some_and(|approval| approval.matches(operation.key, confirmation));
        let audited = context
            .audit_intent
            .as_ref()
            .is_some_and(|intent| intent.matches(operation.key));
        let (result, revision) = match self.recheck(&permit) {
            Err(reason) => (OperationResult::Denied(reason), context.revision),
            Ok(()) if confirmation != Confirmation::Direct && !approved => (
                OperationResult::Denied(GrantDenial::ConfirmationRequired),
                context.revision,
            ),
            Ok(()) if operation.has_side_effects() && !audited => (
                OperationResult::Denied(GrantDenial::AuditIntentRequired),
                context.revision,
            ),
            Ok(()) => apply(operation),
        };
        self.finish(OperationReceipt::new(
            operation,
            revision,
            Some(confirmation),
            result,
        ))
    }

    pub fn cancel(&mut self, permit: OperationPermit, revision: u64) -> OperationReceipt {
        let reason = self
            .recheck(&permit)
            .err()
            .unwrap_or(GrantDenial::Cancelled);
        self.finish(OperationReceipt::new(
            permit.operation(),
            revision,
            Some(permit.confirmation()),
            OperationResult::Denied(reason),
        ))
    }

    pub fn deny(
        &mut self,
        permit: OperationPermit,
        revision: u64,
        reason: GrantDenial,
    ) -> OperationReceipt {
        let final_reason = self.recheck(&permit).err().unwrap_or(reason);
        self.finish(OperationReceipt::new(
            permit.operation(),
            revision,
            Some(permit.confirmation()),
            OperationResult::Denied(final_reason),
        ))
    }

    fn finish(&mut self, receipt: OperationReceipt) -> OperationReceipt {
        let Some(session) = self
            .session
            .as_mut()
            .filter(|session| session.id == receipt.key.session)
        else {
            return receipt;
        };
        match session.operations.get(&receipt.key.id) {
            Some(Entry::Done(existing)) => return *existing,
            None if session.is_retired(receipt.key.id) => return receipt,
            _ => {}
        }
        session.retire_smallest_receipt_when_full();
        session
            .operations
            .insert(receipt.key.id, Entry::Done(receipt));
        receipt
    }

    fn session(&self, id: SessionId) -> Result<&ApprovedSession, GrantDenial> {
        self.session
            .as_ref()
            .filter(|session| session.id == id)
            .ok_or(GrantDenial::SessionInactive)
    }

    fn claim_matches(&self, session: &ApprovedSession, operation: &Operation) -> bool {
        operation.claimed_preset.is_none_or(|claim| {
            claim == self.window.preset() && claim == session.permissions.preset()
        })
    }

    fn rule(
        &self,
        session: &ApprovedSession,
        capability: Capability,
    ) -> Result<ConfirmationRule, GrantDenial> {
        let rule = session
            .permissions
            .rule(capability)
            .ok_or(GrantDenial::CapabilityDisabled)?;
        if !self.audit_ready && !capability.is_read_only() {
            return Err(GrantDenial::AuditUnavailable);
        }
        Ok(rule)
    }

    fn confirmation(
        &self,
        session: &ApprovedSession,
        operation: &Operation,
    ) -> Result<Confirmation, GrantDenial> {
        let rule = self.rule(session, operation.capability)?;
        if !operation.has_allowed_shape() {
            return Err(GrantDenial::ActionNotAllowed);
        }
        if !operation.has_required_files() {
            return Err(GrantDenial::MissingFileTarget);
        }
        if !operation.files.is_empty() && !self.audit_ready {
            return Err(GrantDenial::AuditUnavailable);
        }
        let mut confirmation = rule.confirmation(operation.destructive_edit);
        for file in &operation.files {
            if !self.folders.allows(file, operation.capability) {
                return Err(GrantDenial::FolderDenied);
            }
            match file.kind {
                FileAccessKind::OverwriteOrDelete => {
                    confirmation = confirmation.max(rule.confirmation(true)).max(
                        self.rule(session, Capability::OverwriteOrDeleteFiles)?
                            .confirmation(true),
                    );
                }
                FileAccessKind::CreateNew if operation.capability.is_read_only() => {
                    confirmation = confirmation.max(
                        self.rule(session, Capability::ExportNewFile)?
                            .confirmation(false),
                    );
                }
                FileAccessKind::Read | FileAccessKind::CreateNew => {}
            }
        }
        Ok(confirmation)
    }
}
