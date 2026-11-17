use crate::limits::MAX_TREE_ESTIMATE_BYTES;
use crate::{Error, Result};

const MAX_DEPTH: usize = 128;
const VALUE_BYTES: u64 = 32;
const MIN_VEC_SLOTS: u64 = 4;
const BTREE_NODE_KEYS: u64 = 11;
const BTREE_LEAF_BYTES: u64 = 632;
const BTREE_KEY_BYTES: u64 = 130;
const BTREE_ROOT_BYTES: u64 = 700;
const SCRATCH_FACTOR: u64 = 2;
const MIN_SCRATCH_BYTES: u64 = 8;
const LONG_NUMBER_BYTES: u64 = 19;
const FLOAT_BIGINT_BYTES: u64 = 4096;
const BLOB_KEY: [u8; 4] = *b"blob";
const NOT_IN_BLOB: usize = usize::MAX;

#[derive(Clone, Copy, Default)]
struct Frame {
    object: bool,
    children: u64,
}

impl Frame {
    fn bytes(self) -> u64 {
        match (self.object, self.children) {
            (_, 0) => 0,
            (false, children) => {
                let slots = children.checked_next_power_of_two().unwrap_or(u64::MAX);
                VALUE_BYTES.saturating_mul(slots.max(MIN_VEC_SLOTS))
            }
            (true, 1..=BTREE_NODE_KEYS) => BTREE_LEAF_BYTES,
            (true, children) => BTREE_KEY_BYTES
                .saturating_mul(children)
                .saturating_add(BTREE_ROOT_BYTES),
        }
    }
}

struct Stack {
    frames: [Frame; MAX_DEPTH],
    depth: usize,
}

impl Stack {
    fn push(&mut self, object: bool) {
        if let Some(frame) = self.frames.get_mut(self.depth) {
            *frame = Frame {
                object,
                children: 0,
            };
        }
        self.depth = self.depth.saturating_add(1);
    }

    fn top(&mut self) -> Option<&mut Frame> {
        self.frames.get_mut(self.depth.checked_sub(1)?)
    }

    fn pop(&mut self) -> Option<(usize, u64)> {
        let index = self.depth.checked_sub(1)?;
        let bytes = self.frames.get(index).map_or(0, |frame| frame.bytes());
        self.depth = index;
        Some((index, bytes))
    }
}

struct Tally {
    file: u64,
    blobs: u64,
    blob_floor: usize,
}

impl Tally {
    fn add_string(&mut self, length: u64, blob_value: bool) {
        self.file = self.file.saturating_add(length);
        if blob_value || self.blob_floor != NOT_IN_BLOB {
            self.blobs = self.blobs.saturating_add(length);
        }
    }

    fn add_container(&mut self, index: usize, bytes: u64) {
        self.file = self.file.saturating_add(bytes);
        if index >= self.blob_floor {
            self.blobs = self.blobs.saturating_add(bytes);
            if index == self.blob_floor {
                self.blob_floor = NOT_IN_BLOB;
            }
        }
    }
}

fn skip_string(bytes: &mut impl Iterator<Item = u8>) -> (u64, bool, bool) {
    let (mut length, mut escaped, mut head) = (0u64, false, 0u32);
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => break,
            b'\\' => {
                escaped = true;
                bytes.next();
                length += 2;
            }
            _ => {
                if length < 4 {
                    head = (head << 8) | u32::from(byte);
                }
                length += 1;
            }
        }
    }
    let plain_blob = !escaped && length == 4 && head == u32::from_be_bytes(BLOB_KEY);
    (length, escaped, plain_blob)
}

fn is_number_byte(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')
}

fn scratch_bytes(longest_token: u64) -> u64 {
    if longest_token == 0 {
        0
    } else {
        SCRATCH_FACTOR
            .saturating_mul(longest_token)
            .max(MIN_SCRATCH_BYTES)
    }
}

fn scan(mut bytes: impl Iterator<Item = u8>) -> Tally {
    let mut stack = Stack {
        frames: [Frame::default(); MAX_DEPTH],
        depth: 0,
    };
    let mut tally = Tally {
        file: 0,
        blobs: 0,
        blob_floor: NOT_IN_BLOB,
    };
    let (mut longest_token, mut number_run, mut opened, mut float_token) =
        (0u64, 0u64, false, false);
    let (mut blob_key, mut blob_value) = (false, false);
    while let Some(byte) = bytes.next() {
        let previous_run = number_run;
        number_run = if is_number_byte(byte) {
            number_run + 1
        } else {
            0
        };
        if number_run > LONG_NUMBER_BYTES {
            longest_token = longest_token.max(number_run);
            float_token = true;
        }
        if previous_run > 0 && matches!(byte, b'.' | b'e' | b'E') {
            float_token = true;
        }
        if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
            continue;
        }
        if opened {
            opened = false;
            if let (Some(frame), false) = (stack.top(), matches!(byte, b']' | b'}')) {
                frame.children = 1;
            }
        }
        let value_of_blob = blob_value;
        blob_value = byte == b':' && blob_key;
        blob_key = false;
        match byte {
            b'"' => {
                let (length, escaped, plain_blob) = skip_string(&mut bytes);
                tally.add_string(length, value_of_blob);
                if escaped {
                    longest_token = longest_token.max(length);
                }
                blob_key = escaped || plain_blob;
            }
            b'[' | b'{' => {
                if value_of_blob && tally.blob_floor == NOT_IN_BLOB {
                    tally.blob_floor = stack.depth;
                }
                stack.push(byte == b'{');
                opened = true;
            }
            b',' => {
                if let Some(frame) = stack.top() {
                    frame.children = frame.children.saturating_add(1);
                }
            }
            b']' | b'}' => {
                if let Some((index, cost)) = stack.pop() {
                    tally.add_container(index, cost);
                }
            }
            _ => {}
        }
    }
    stack.depth = stack.depth.min(MAX_DEPTH);
    while let Some((index, cost)) = stack.pop() {
        tally.add_container(index, cost);
    }
    let scratch = scratch_bytes(longest_token).saturating_add(if float_token {
        FLOAT_BIGINT_BYTES
    } else {
        0
    });
    tally.file = tally.file.saturating_add(scratch);
    tally.blobs = tally.blobs.saturating_add(scratch);
    tally
}

pub(crate) fn estimate(text: &str) -> u64 {
    scan(text.bytes()).file
}

pub(crate) fn estimate_blobs(text: &str) -> u64 {
    scan(text.bytes()).blobs
}

fn within_limit(estimate: u64) -> Result<()> {
    if estimate > MAX_TREE_ESTIMATE_BYTES {
        Err(Error::LimitExceeded("file tree"))
    } else {
        Ok(())
    }
}

pub(crate) fn check(text: &str) -> Result<()> {
    within_limit(estimate(text))
}

pub(crate) fn check_migration(text: &str, from: u64) -> Result<()> {
    check(text).map_err(|_| Error::Migration {
        from,
        reason: "the file tree would be too large",
    })
}

pub(crate) fn check_blob_trees(text: &str) -> Result<()> {
    if text.contains("blob") || text.contains('\\') {
        within_limit(estimate_blobs(text))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
