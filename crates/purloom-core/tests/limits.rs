use std::collections::BTreeSet;

use purloom_core::*;

const LIMITS_SOURCE: &str = include_str!("../src/limits.rs");

macro_rules! table {
    ($($name:ident: $ty:ty = $value:expr;)*) => {
        [$({ let _: $ty = $name; (stringify!($name), $name as u128, $value as u128) }),*]
    };
}

#[test]
fn every_limit_has_the_type_and_the_number_the_contract_gives() {
    let rows = table! {
        MAX_TRACKS: usize = 4_096; MAX_CLIPS: usize = 2_000_000; MAX_ASSETS: usize = 100_000;
        MAX_ASSET_RATES: usize = 64; MAX_DEVICES_PER_TRACK: usize = 256;
        MAX_PARAMS_PER_DEVICE: usize = 1_024; MAX_CHANNELS: u16 = 128;
        MIN_SAMPLE_RATE: u32 = 8_000; MAX_SAMPLE_RATE: u32 = 192_000;
        MAX_TEMPO_CHANGES: usize = 8_192; MAX_TIME: i64 = 9_007_199_254_740_992;
        MAX_COMPONENT_BYTES: usize = 255; MAX_PROJECT_FILE_BYTES: u64 = 536_870_912;
        MAX_NAME_BYTES: usize = 128; MAX_SUITE_NODES: usize = 128; MAX_SUITE_WIRES: usize = 512;
        MAX_SUITE_EXPOSED: usize = 256; MAX_SUITE_PORTS: usize = 64; MAX_SUITE_PANELS: usize = 8;
        MAX_SUITE_PRESETS: usize = 64; MAX_SUITE_RENAMES: usize = 1_024;
        MAX_SUITE_FILE_BYTES: u64 = 16_777_216; MAX_PANEL_BLOB_BYTES: usize = 262_144;
        MAX_PANEL_BLOB_DEPTH: usize = 32; MAX_PANEL_BINDINGS: usize = 1_024;
        MAX_NESTING: usize = 4; MAX_LEAF_NODES_PER_DEVICE: usize = 256;
        MAX_NODES_PER_PROJECT: usize = 8_192; MAX_NOTE_CLIPS: usize = 65_536;
        MAX_NOTES_PER_CLIP: usize = 200_000; MAX_NOTES_PER_PROJECT: usize = 4_000_000;
        MAX_LANES: usize = 16_384; MAX_POINTS_PER_LANE: usize = 65_536;
        MAX_POINTS_PER_PROJECT: usize = 4_000_000; MAX_NOTE_KEY: u8 = 127;
        MAX_NOTE_VELOCITY: u8 = 127; DEFAULT_HISTORY_ENTRIES: usize = 1_000;
        DEFAULT_HISTORY_BYTES: usize = 67_108_864; MAX_TREE_ESTIMATE_BYTES: u64 = 1_073_741_824;
        MAX_CLIP_POOLS: usize = 65_536; MAX_CONTAINERS: usize = 65_536;
        MAX_CONTAINER_CHILDREN: usize = 4_096; MAX_CONTAINER_NESTING: usize = 16;
        MAX_TAKE_LANES: usize = 16_384; MAX_COMP_REGIONS: usize = 4_096;
        MAX_SENDS_PER_TRACK: usize = 32; MAX_GROUP_DEPTH: usize = 32;
    };
    for (name, actual, expected) in rows {
        assert_eq!(actual, expected, "{name}");
    }
    assert_eq!(MAX_GAIN, 4.0);
    let listed: BTreeSet<&str> = rows.iter().map(|row| row.0).chain(["MAX_GAIN"]).collect();
    let is_constant = |token: &&str| {
        let upper = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
        token.starts_with(|c: char| c.is_ascii_uppercase()) && token.chars().all(upper)
    };
    let words = LIMITS_SOURCE.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
    assert_eq!(words.filter(is_constant).collect::<BTreeSet<_>>(), listed);
}
