use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dto::{prune_all, retain_keys};
use crate::project_file::{
    excerpt, read_source, refuse_newer, save_text_atomic_unlocked, with_save_lock, Header,
};
use crate::suite::{IdMode, Suite, SuiteInit, SUITE_KIND};
use crate::suite_check::{check_blobs, validate_device_full, validate_name, validate_suite};
use crate::suite_dto::{build_suite, prune_suite, suite_dto, SuiteDto};
use crate::{
    tree_cost, Device, DeviceId, Error, InvariantViolation, ModuleKind, ParamKey, Project, Result,
    MAX_NODES_PER_PROJECT, MAX_SUITE_FILE_BYTES, MAX_SUITE_RENAMES,
};

const FORMAT: &str = "purloom-suite";
const FILE_VERSION: u64 = 1;
const NODE_POSITIONS_VERSION: u64 = 2;
const FILE_KEYS: [&str; 8] = [
    "format",
    "version",
    "min_reader",
    "kind",
    "suite_version",
    "name",
    "suite",
    "renames",
];
const RENAME_KEYS: [&str; 4] = ["from_version", "def", "from", "to"];

#[derive(Clone, Debug, PartialEq)]
pub struct SuiteDef {
    pub kind: String,
    pub suite_version: u32,
    pub name: String,
    pub suite: SuiteInit,
    pub renames: Vec<Rename>,
}

impl Project {
    pub fn capture_suite(&self, source: DeviceId) -> Result<SuiteDef> {
        let device = self.device(source).ok_or(Error::MissingDevice(source))?;
        let mut suite = self.suite(source)?.clone();
        prepare_user_suite(&mut suite);
        Ok(SuiteDef {
            kind: SUITE_KIND.to_owned(),
            suite_version: device.module_version,
            name: suite.name.clone(),
            suite: SuiteInit(suite),
            renames: Vec::new(),
        })
    }
}

fn prepare_user_suite(suite: &mut Suite) {
    suite.origin = None;
    let used: BTreeSet<_> = suite.nodes.iter().map(|node| node.def).collect();
    let mut next = 1;
    for node in &mut suite.nodes {
        if node.def == 0 {
            while used.contains(&next) {
                next += 1;
            }
            node.def = next;
            next += 1;
        }
        if let Some(inner) = node.inner.as_deref_mut() {
            prepare_user_suite(inner);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rename {
    pub from_version: u32,
    pub def: u32,
    pub from: String,
    pub to: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SuiteFile {
    format: String,
    version: u64,
    min_reader: u64,
    kind: String,
    suite_version: u32,
    name: String,
    suite: SuiteDto,
    #[serde(default)]
    renames: Vec<RenameDto>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameDto {
    from_version: u32,
    def: u32,
    from: String,
    to: String,
}

fn count_nodes(suite: &Suite) -> usize {
    suite
        .nodes
        .iter()
        .map(|node| 1 + node.inner.as_deref().map_or(0, count_nodes))
        .sum()
}

fn has_defs(suite: &Suite) -> bool {
    suite
        .nodes
        .iter()
        .all(|node| node.def != 0 && node.inner.as_deref().is_none_or(has_defs))
}

fn size_error(error: Error) -> Error {
    match error {
        Error::InvariantViolation(InvariantViolation::FileSize) => {
            Error::LimitExceeded("suite file bytes")
        }
        other => other,
    }
}

fn validate_def(def: &SuiteDef) -> Result<()> {
    ModuleKind::new(def.kind.as_str())?;
    validate_name(&def.name)?;
    if def.renames.len() > MAX_SUITE_RENAMES {
        return Err(Error::LimitExceeded("suite renames"));
    }
    for rename in &def.renames {
        ParamKey::new(rename.from.as_str())?;
        ParamKey::new(rename.to.as_str())?;
    }
    let suite = &def.suite.0;
    validate_suite(suite, 1)?;
    if suite.nodes.iter().any(Device::has_asset_bindings) {
        return Err(Error::LimitExceeded(
            "project asset bindings in a standalone suite",
        ));
    }
    check_blobs(suite)?;
    if count_nodes(suite) > MAX_NODES_PER_PROJECT {
        return Err(Error::LimitExceeded("nodes per project"));
    }
    let mut last = 0_u64;
    let mut alloc = || {
        last += 1;
        Ok(last)
    };
    let (inner, _) = suite.instantiate(&mut alloc, IdMode::Template)?;
    if !has_defs(&inner) {
        return Err(Error::LimitExceeded("template node id"));
    }
    validate_device_full(&Device {
        id: DeviceId(0),
        kind: ModuleKind::new(SUITE_KIND)?,
        module_version: def.suite_version,
        enabled: true,
        params: BTreeMap::new(),
        assets: BTreeMap::new(),
        def: 0,
        inner: Some(Box::new(inner)),
    })
}

impl SuiteFile {
    fn from_def(def: &SuiteDef) -> Self {
        let version = if def.suite.0.has_node_positions() {
            NODE_POSITIONS_VERSION
        } else {
            FILE_VERSION
        };
        Self {
            format: FORMAT.to_owned(),
            version,
            min_reader: version,
            kind: def.kind.clone(),
            suite_version: def.suite_version,
            name: def.name.clone(),
            suite: suite_dto(&def.suite.0),
            renames: def
                .renames
                .iter()
                .map(|rename| RenameDto {
                    from_version: rename.from_version,
                    def: rename.def,
                    from: rename.from.clone(),
                    to: rename.to.clone(),
                })
                .collect(),
        }
    }

    fn into_def(self) -> Result<SuiteDef> {
        if self.min_reader == 0
            || (self.min_reader < NODE_POSITIONS_VERSION && self.suite.has_node_positions())
        {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        if self.renames.len() > MAX_SUITE_RENAMES {
            return Err(Error::LimitExceeded("suite renames"));
        }
        let def = SuiteDef {
            kind: self.kind,
            suite_version: self.suite_version,
            name: self.name,
            suite: SuiteInit(build_suite(self.suite, 1)?),
            renames: self
                .renames
                .into_iter()
                .map(|rename| Rename {
                    from_version: rename.from_version,
                    def: rename.def,
                    from: rename.from,
                    to: rename.to,
                })
                .collect(),
        };
        validate_def(&def)?;
        Ok(def)
    }
}

fn prune_file(root: &mut Value) {
    let Some(map) = retain_keys(root, &FILE_KEYS) else {
        return;
    };
    if let Some(suite) = map.get_mut("suite") {
        prune_suite(suite);
    }
    prune_all(map.get_mut("renames"), &RENAME_KEYS);
}

pub fn load_suite_from_str(source: &str) -> Result<SuiteDef> {
    if source.len() as u64 > MAX_SUITE_FILE_BYTES {
        return Err(Error::LimitExceeded("suite file bytes"));
    }
    let header: Header = serde_json::from_str(source)?;
    if header.format != FORMAT {
        return Err(Error::InvalidFormat {
            found: excerpt(&header.format),
        });
    }
    if header.min_reader.is_some_and(|min_reader| {
        min_reader > NODE_POSITIONS_VERSION
            || (header.version >= FILE_VERSION && min_reader > header.version)
    }) {
        return Err(Error::UnsupportedVersion {
            version: header.required_version(),
        });
    }
    if header.version >= FILE_VERSION {
        tree_cost::check_blob_trees(source)?;
    }
    let file: SuiteFile = match header.version.cmp(&FILE_VERSION) {
        Ordering::Less => {
            return Err(Error::UnsupportedVersion {
                version: header.version,
            })
        }
        Ordering::Equal => serde_json::from_str(source)?,
        Ordering::Greater => match serde_json::from_str(source) {
            Ok(file) => file,
            Err(_) => {
                tree_cost::check(source)?;
                let mut value: Value = serde_json::from_str(source)?;
                prune_file(&mut value);
                serde_json::from_value(value)?
            }
        },
    };
    file.into_def()
}

pub fn load_suite(path: &Path) -> Result<SuiteDef> {
    let source = read_source(path, MAX_SUITE_FILE_BYTES).map_err(size_error)?;
    load_suite_from_str(&source)
}

pub fn save_suite(def: &SuiteDef, path: &Path) -> Result<()> {
    validate_def(def)?;
    let mut text = serde_json::to_string_pretty(&SuiteFile::from_def(def))?;
    text.push('\n');
    if text.len() as u64 > MAX_SUITE_FILE_BYTES {
        return Err(Error::LimitExceeded("suite file bytes"));
    }
    with_save_lock(path, |target| {
        refuse_newer(target, MAX_SUITE_FILE_BYTES, |bytes, header| {
            header.format == FORMAT
                && header.required_version() > FILE_VERSION
                && !is_known_position_format(bytes, header)
        })
        .map_err(size_error)?;
        save_text_atomic_unlocked(&text, target)
    })
}

fn is_known_position_format(bytes: &[u8], header: &Header) -> bool {
    header.version == NODE_POSITIONS_VERSION
        && header.min_reader == Some(NODE_POSITIONS_VERSION)
        && std::str::from_utf8(bytes).is_ok_and(|text| tree_cost::check_blob_trees(text).is_ok())
        && serde_json::from_slice::<SuiteFile>(bytes).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, TrackId};

    fn sorted(keys: impl IntoIterator<Item = impl Into<String>>) -> Vec<String> {
        let mut keys: Vec<String> = keys.into_iter().map(Into::into).collect();
        keys.sort_unstable();
        keys
    }

    fn keys_of(value: &Value) -> Vec<String> {
        sorted(value.as_object().unwrap().keys().cloned())
    }

    #[test]
    fn known_key_lists_match_the_serialized_shape() {
        let def = SuiteDef {
            kind: "k".to_owned(),
            suite_version: 1,
            name: "n".to_owned(),
            suite: SuiteInit(Suite::default()),
            renames: vec![Rename {
                from_version: 1,
                def: 1,
                from: "a".to_owned(),
                to: "b".to_owned(),
            }],
        };
        let value = serde_json::to_value(SuiteFile::from_def(&def)).unwrap();
        assert_eq!(keys_of(&value), sorted(FILE_KEYS));
        assert_eq!(keys_of(&value["renames"][0]), sorted(RENAME_KEYS));
    }

    #[test]
    fn capture_assigns_definition_ids_without_narrowing_project_ids() {
        let mut project = Project {
            next_id: u64::from(u32::MAX) + 1,
            ..Project::new()
        };
        let track = TrackId(project.next_id());
        project
            .apply(Command::AddTrack {
                name: "Keys".to_owned(),
            })
            .unwrap();
        let owner = DeviceId(project.next_id());
        let suite_kind = ModuleKind::new(SUITE_KIND).unwrap();
        let leaf_kind = ModuleKind::new("purloom.vca").unwrap();
        project
            .apply(Command::AddSuiteDevice {
                track,
                position: 0,
                kind: suite_kind,
                module_version: 1,
                params: BTreeMap::new(),
                inner: SuiteInit(Suite::default()),
            })
            .unwrap();
        let leaf_command = Command::AddNode {
            owner,
            kind: leaf_kind,
            module_version: 1,
            params: BTreeMap::new(),
            inner: None,
        };
        let existing = DeviceId(project.next_id());
        project.apply(leaf_command.clone()).unwrap();
        project.device_mut(existing).unwrap().def = 1;
        let leaf = DeviceId(project.next_id());
        project.apply(leaf_command).unwrap();
        assert_eq!(project.device(leaf).unwrap().def, 0);
        let captured = project.capture_suite(owner).unwrap();
        assert_eq!(captured.suite.0.nodes[0].def, 1);
        assert_eq!(captured.suite.0.nodes[1].def, 2);
        assert_eq!(captured.suite.0.nodes[1].id, leaf);
        validate_def(&captured).unwrap();
        assert_eq!(project.device(leaf).unwrap().def, 0);
    }
}
