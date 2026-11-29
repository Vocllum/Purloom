use std::fmt;

use purloom_core::{Command, History};

use crate::preferences::{ExtensionTier, ExtensionTrustGrant};
use crate::studio::{ProposalId, Studio};

use super::manifest::{
    is_external_capability, ExtensionCommandMode, ExtensionManifest, ManifestCommand,
};

#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionRecord {
    pub manifest: ExtensionManifest,
    pub source_dir: std::path::PathBuf,
    pub digest: String,
    pub digest_verified: bool,
    pub enabled: bool,
    pub trust: Option<ExtensionTrustGrant>,
    pub error_note: Option<String>,
}

impl ExtensionRecord {
    pub fn has_valid_tier3_consent(&self) -> bool {
        if self.manifest.tier != ExtensionTier::Trusted {
            return true;
        }
        let Some(trust) = &self.trust else {
            return false;
        };
        trust.granted_tier == ExtensionTier::Trusted
            && trust.verified_digest.as_deref() == Some(self.digest.as_str())
            && self
                .manifest
                .capabilities
                .iter()
                .all(|cap| trust.capabilities.contains(cap))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxError {
    Disabled(String),
    InErrorState { id: String, error: String },
    UnknownCommand { id: String, command: String },
    TierDenied(String),
    CapabilityDenied { id: String, capability: String },
    TrustConsentRequired(String),
    DigestMismatch { expected: String, actual: String },
    ProjectClosed,
    ExecutionFailed(String),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled(id) => write!(f, "extension {id:?} is disabled"),
            Self::InErrorState { id, error } => {
                write!(f, "extension {id:?} is in error state: {error}")
            }
            Self::UnknownCommand { id, command } => {
                write!(f, "extension {id:?} has no command {command:?}")
            }
            Self::TierDenied(msg) => f.write_str(msg),
            Self::CapabilityDenied { id, capability } => {
                write!(
                    f,
                    "extension {id:?} lacks permission for capability {capability:?}"
                )
            }
            Self::TrustConsentRequired(id) => {
                write!(
                    f,
                    "Tier 3 extension {id:?} requires explicit user consent before running"
                )
            }
            Self::DigestMismatch { expected, actual } => write!(
                f,
                "Tier 3 consent digest mismatch (consented {expected}, current {actual}); re-consent required"
            ),
            Self::ProjectClosed => f.write_str("open a project before running extension commands"),
            Self::ExecutionFailed(msg) => write!(f, "sandboxed command failed: {msg}"),
        }
    }
}

impl std::error::Error for SandboxError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxOutcome {
    pub message: Option<String>,
    pub committed_revision: Option<u64>,
    pub staged_proposal_id: Option<ProposalId>,
    pub bridge_action: Option<String>,
}

pub struct SandboxGate;

impl SandboxGate {
    pub fn authorize_command<'a>(
        record: &'a ExtensionRecord,
        command: &str,
    ) -> Result<&'a ManifestCommand, SandboxError> {
        let id = &record.manifest.id;
        if !record.enabled {
            return Err(SandboxError::Disabled(id.clone()));
        }
        if let Some(err) = &record.error_note {
            return Err(SandboxError::InErrorState {
                id: id.clone(),
                error: err.clone(),
            });
        }
        let cmd = record
            .manifest
            .commands
            .iter()
            .find(|c| c.command == command)
            .ok_or_else(|| SandboxError::UnknownCommand {
                id: id.clone(),
                command: command.to_owned(),
            })?;

        if !record.manifest.capabilities.contains(&cmd.capability) {
            return Err(SandboxError::CapabilityDenied {
                id: id.clone(),
                capability: cmd.capability.clone(),
            });
        }

        match record.manifest.tier {
            ExtensionTier::ThemeData => Err(SandboxError::TierDenied(
                "Tier 1 (ThemeData) extensions are read-only and cannot execute commands."
                    .to_owned(),
            )),
            ExtensionTier::SandboxedUi => {
                if is_external_capability(&cmd.capability) || cmd.external_action.is_some() {
                    return Err(SandboxError::TierDenied(
                        "Tier 2 (SandboxedUi) extensions cannot access workspace or external bridges."
                            .to_owned(),
                    ));
                }
                if cmd.recipe.is_empty() {
                    return Err(SandboxError::TierDenied(
                        "Tier 2 (SandboxedUi) commands must declare a Command recipe.".to_owned(),
                    ));
                }
                Ok(cmd)
            }
            ExtensionTier::Trusted => {
                Self::authorize_tier3_capability(record, &cmd.capability)?;
                Ok(cmd)
            }
        }
    }

    pub fn authorize_tier3_capability(
        record: &ExtensionRecord,
        capability: &str,
    ) -> Result<(), SandboxError> {
        let id = &record.manifest.id;
        if !record.enabled {
            return Err(SandboxError::Disabled(id.clone()));
        }
        if let Some(err) = &record.error_note {
            return Err(SandboxError::InErrorState {
                id: id.clone(),
                error: err.clone(),
            });
        }
        if record.manifest.tier != ExtensionTier::Trusted {
            return Err(SandboxError::TierDenied(format!(
                "extension {id:?} is not Tier 3 (Trusted)"
            )));
        }
        if !record.manifest.capabilities.contains(capability) {
            return Err(SandboxError::CapabilityDenied {
                id: id.clone(),
                capability: capability.to_owned(),
            });
        }
        let Some(trust) = &record.trust else {
            return Err(SandboxError::TrustConsentRequired(id.clone()));
        };
        if trust.granted_tier != ExtensionTier::Trusted {
            return Err(SandboxError::TrustConsentRequired(id.clone()));
        }
        let Some(consented_digest) = trust.verified_digest.as_deref() else {
            return Err(SandboxError::TrustConsentRequired(id.clone()));
        };
        if !consented_digest.eq_ignore_ascii_case(&record.digest) {
            return Err(SandboxError::DigestMismatch {
                expected: consented_digest.to_owned(),
                actual: record.digest.clone(),
            });
        }
        if !trust.capabilities.contains(capability) {
            return Err(SandboxError::CapabilityDenied {
                id: id.clone(),
                capability: capability.to_owned(),
            });
        }
        Ok(())
    }

    pub fn authorize_and_execute(
        record: &ExtensionRecord,
        command: &str,
        studio: &mut Studio,
    ) -> Result<SandboxOutcome, SandboxError> {
        let cmd = Self::authorize_command(record, command)?;

        let mut committed_revision = None;
        let mut staged_proposal_id = None;

        if !cmd.recipe.is_empty() {
            if !studio.is_open() {
                return Err(SandboxError::ProjectClosed);
            }
            let mut batch = Vec::with_capacity(cmd.recipe.len());
            let mut scratch = studio.project().snapshot();
            let mut scratch_history = History::new();
            let mut selection = studio.editor().selection().clone();
            for step in &cmd.recipe {
                let prev_tracks = scratch.tracks().len();
                let prev_clips: std::collections::BTreeSet<_> =
                    scratch.note_clips().keys().copied().collect();
                let resolved = step
                    .resolve(&scratch, &selection)
                    .map_err(SandboxError::ExecutionFailed)?;
                scratch_history
                    .commit_changes(&mut scratch, resolved.clone())
                    .map_err(|e| SandboxError::ExecutionFailed(e.to_string()))?;
                if scratch.tracks().len() > prev_tracks {
                    if let Some(new_track) = scratch.tracks().last() {
                        selection.tracks.clear();
                        selection.tracks.insert(new_track.id);
                    }
                }
                if let Some(&new_clip) = scratch
                    .note_clips()
                    .keys()
                    .find(|id| !prev_clips.contains(id))
                {
                    selection.clips.clear();
                    selection.clips.insert(new_clip);
                }
                batch.push(resolved);
            }
            match cmd.mode {
                ExtensionCommandMode::Commit => {
                    let applied = studio.commit(Command::Batch(batch));
                    if !applied.changed {
                        let msg = applied
                            .message
                            .unwrap_or_else(|| "extension batch made no changes".to_owned());
                        return Err(SandboxError::ExecutionFailed(msg));
                    }
                    committed_revision = Some(studio.revision());
                }
                ExtensionCommandMode::Propose => {
                    let label = format!("{}: {}", record.manifest.name, cmd.title);
                    let id = studio
                        .stage_proposal_at(studio.revision(), label, batch)
                        .map_err(|e| SandboxError::ExecutionFailed(e.to_string()))?;
                    staged_proposal_id = Some(id);
                }
            }
        }

        let bridge_action = cmd.external_action.clone();
        let message = if let Some(pid) = staged_proposal_id {
            Some(format!(
                "Extension {}.{} staged proposal #{pid} (sandbox preview).",
                record.manifest.id, cmd.command
            ))
        } else if let Some(rev) = committed_revision {
            Some(format!(
                "Extension {}.{} applied in 1 undo step (rev {rev}).",
                record.manifest.id, cmd.command
            ))
        } else {
            bridge_action.as_ref().map(|action| {
                format!(
                    "Tier 3 extension {}.{} executed bridge action {action:?}.",
                    record.manifest.id, cmd.command
                )
            })
        };

        Ok(SandboxOutcome {
            message,
            committed_revision,
            staged_proposal_id,
            bridge_action,
        })
    }
}
