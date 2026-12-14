use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    names::is_direction_or_zero_width, Error, InvariantViolation, Project, Result, TrackId,
};

pub const MAX_SAVED_INSERT_BYTES: usize = 1 << 20;
pub const MAX_PROJECT_INSERT_BYTES: usize = 8 << 20;
pub(crate) const MAX_INSERT_LABEL_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SavedInsertFormat {
    Clap,
    Vst3,
}

/// An inert, explicitly captured insert. The binary fingerprint is not a path or permission to run it.
/// An empty state is distinct from a failed capture, which must not replace an existing record.
#[derive(Clone, Eq, PartialEq)]
pub struct SavedInsert {
    pub slot_id: u64,
    pub format: SavedInsertFormat,
    pub stable_id: String,
    pub name: String,
    pub version: String,
    pub binary_hash: [u8; 32],
    pub state: Arc<[u8]>,
    pub state_hash: [u8; 32],
}

impl fmt::Debug for SavedInsert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedInsert")
            .field("slot_id", &self.slot_id)
            .field("format", &self.format)
            .field("stable_id", &self.stable_id)
            .field("state_bytes", &self.state.len())
            .finish_non_exhaustive()
    }
}

fn invalid() -> Error {
    Error::InvariantViolation(InvariantViolation::SavedInsert)
}

impl SavedInsert {
    pub fn validate(&self) -> Result<()> {
        fn valid_label(s: &str) -> bool {
            s.len() <= MAX_INSERT_LABEL_BYTES
                && !s
                    .chars()
                    .any(|c| c.is_control() || is_direction_or_zero_width(c))
        }
        if self.slot_id == 0
            || self.stable_id.trim().is_empty()
            || self.stable_id.contains(['/', '\\'])
            || self.name.trim().is_empty()
            || !valid_label(&self.stable_id)
            || !valid_label(&self.name)
            || !valid_label(&self.version)
            || self.state.len() > MAX_SAVED_INSERT_BYTES
            || *blake3::hash(&self.state).as_bytes() != self.state_hash
        {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Project {
    pub fn saved_insert(&self, track: TrackId) -> Option<&SavedInsert> {
        self.saved_inserts.get(&track)
    }

    pub fn saved_inserts(&self) -> &BTreeMap<TrackId, SavedInsert> {
        &self.saved_inserts
    }

    pub(crate) fn validate_saved_inserts(&self) -> Result<()> {
        let mut slots = BTreeSet::new();
        let mut remaining = MAX_PROJECT_INSERT_BYTES;
        for (&track, insert) in &self.saved_inserts {
            if !self.index.contains_key(&track) {
                return Err(Error::MissingTrack(track));
            }
            if !slots.insert(insert.slot_id) {
                return Err(invalid());
            }
            remaining = remaining
                .checked_sub(insert.state.len())
                .ok_or_else(invalid)?;
            insert.validate()?;
        }
        Ok(())
    }

    pub(crate) fn set_saved_insert(
        &mut self,
        track: TrackId,
        insert: Option<SavedInsert>,
    ) -> Result<Option<SavedInsert>> {
        if !self.index.contains_key(&track) {
            return Err(Error::MissingTrack(track));
        }
        let Some(insert) = insert else {
            return Ok(self.saved_inserts.remove(&track));
        };
        insert.validate()?;
        let mut total = insert.state.len();
        for (&other, saved) in &self.saved_inserts {
            if track != other {
                if saved.slot_id == insert.slot_id {
                    return Err(invalid());
                }
                total += saved.state.len();
            }
        }
        if total > MAX_PROJECT_INSERT_BYTES {
            return Err(invalid());
        }
        Ok(self.saved_inserts.insert(track, insert))
    }
}
