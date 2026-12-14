use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    saved_insert::MAX_INSERT_LABEL_BYTES, SavedInsert, SavedInsertFormat, TrackId,
    MAX_PROJECT_INSERT_BYTES, MAX_SAVED_INSERT_BYTES, MAX_TRACKS,
};

type Inserts = BTreeMap<TrackId, SavedInsert>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row<'a> {
    track: u64,
    slot_id: u64,
    format: SavedInsertFormat,
    #[serde(borrow)]
    stable_id: Cow<'a, str>,
    #[serde(borrow)]
    name: Cow<'a, str>,
    #[serde(borrow)]
    version: Cow<'a, str>,
    #[serde(borrow)]
    binary_hash: Cow<'a, str>,
    #[serde(borrow)]
    state: Cow<'a, str>,
    #[serde(borrow)]
    state_hash: Cow<'a, str>,
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(2 * bytes.len());
    for &b in bytes {
        text.push(char::from(DIGITS[usize::from(b >> 4)]));
        text.push(char::from(DIGITS[usize::from(b & 15)]));
    }
    text
}

pub(crate) fn serialize<S: Serializer>(map: &Inserts, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(map.iter().map(|(track, insert)| Row {
        track: track.0,
        slot_id: insert.slot_id,
        format: insert.format,
        stable_id: Cow::Borrowed(&insert.stable_id),
        name: Cow::Borrowed(&insert.name),
        version: Cow::Borrowed(&insert.version),
        binary_hash: Cow::Owned(hex(&insert.binary_hash)),
        state: Cow::Owned(hex(&insert.state)),
        state_hash: Cow::Owned(hex(&insert.state_hash)),
    }))
}

fn decode_hash<E: Error>(text: &str) -> Result<[u8; 32], E> {
    blake3::Hash::from_hex(text)
        .map(|hash| *hash.as_bytes())
        .map_err(|_| E::custom("invalid insert hash"))
}

fn decode_state<E: Error>(text: &str, remaining: &mut usize) -> Result<Vec<u8>, E> {
    fn digit<E: Error>(byte: u8) -> Result<u8, E> {
        match byte {
            b'0'..=b'9' => Ok(byte - b'0'),
            b'a'..=b'f' => Ok(byte - b'a' + 10),
            b'A'..=b'F' => Ok(byte - b'A' + 10),
            _ => Err(E::custom("invalid state hex")),
        }
    }
    let size = text.len() / 2;
    if text.len() % 2 != 0 || size > MAX_SAVED_INSERT_BYTES || size > *remaining {
        return Err(E::custom("invalid insert state length"));
    }
    *remaining -= size;
    let mut bytes = Vec::with_capacity(size);
    for pair in text.as_bytes().chunks_exact(2) {
        bytes.push((digit::<E>(pair[0])? << 4) | digit::<E>(pair[1])?);
    }
    Ok(bytes)
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Inserts, D::Error> {
    struct Rows;
    impl<'de> Visitor<'de> for Rows {
        type Value = Inserts;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of saved inserts")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<Self::Value, A::Error> {
            let mut inserts = Inserts::new();
            let mut slots = BTreeSet::new();
            let mut remaining = MAX_PROJECT_INSERT_BYTES;
            while let Some(row) = rows.next_element::<Row<'de>>()? {
                let track = TrackId(row.track);
                if inserts.len() >= MAX_TRACKS
                    || inserts.contains_key(&track)
                    || !slots.insert(row.slot_id)
                {
                    return Err(A::Error::custom("invalid saved insert ownership"));
                }
                if [row.stable_id.len(), row.name.len(), row.version.len()]
                    .into_iter()
                    .any(|n| n > MAX_INSERT_LABEL_BYTES)
                {
                    return Err(A::Error::custom("invalid insert label length"));
                }
                let insert = SavedInsert {
                    slot_id: row.slot_id,
                    format: row.format,
                    stable_id: row.stable_id.into_owned(),
                    name: row.name.into_owned(),
                    version: row.version.into_owned(),
                    binary_hash: decode_hash(&row.binary_hash)?,
                    state_hash: decode_hash(&row.state_hash)?,
                    state: decode_state(&row.state, &mut remaining)?.into(),
                };
                insert.validate().map_err(A::Error::custom)?;
                inserts.insert(track, insert);
            }
            Ok(inserts)
        }
    }
    deserializer.deserialize_seq(Rows)
}

// The compatibility fallback builds a JSON map, which would otherwise erase duplicate keys.
pub(crate) fn check_before_pruning(source: &str) -> crate::Result<()> {
    #[derive(Deserialize)]
    struct Check {
        #[serde(default, rename = "saved_inserts", deserialize_with = "deserialize")]
        _inserts: Inserts,
    }
    serde_json::from_str::<Check>(source)?;
    Ok(())
}
