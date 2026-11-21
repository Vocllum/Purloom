use std::collections::BTreeMap;

use super::*;
use crate::{AssetId, Tick, TrackId, MAX_TIME};

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for position in (1..items.len()).rev() {
            let other = self.below(position as u64 + 1) as usize;
            items.swap(position, other);
        }
    }
}

fn placed(id: u64, start: i64, end: i64) -> Placed {
    Placed {
        clip: Clip {
            id: ClipId(id),
            track: TrackId(1),
            asset: AssetId(1),
            start: Tick(start),
            source_offset: 0,
            source_frames: 1,
            stretch_length: None,
        },
        end,
    }
}

#[derive(Default)]
struct Brute(BTreeMap<(i64, u64), Placed>);

impl Brute {
    fn insert(&mut self, entry: Placed) -> Option<Placed> {
        self.0.insert(entry.key(), entry)
    }

    fn remove(&mut self, key: (i64, u64)) -> Option<Placed> {
        self.0.remove(&key)
    }

    fn visible(&self, t0: i64, t1: i64) -> Vec<u64> {
        if t0 >= t1 {
            return Vec::new();
        }
        self.0
            .values()
            .filter(|entry| entry.clip.start.0 < t1 && entry.end > t0)
            .map(|entry| entry.clip.id.0)
            .collect()
    }
}

fn ids(found: &[&Clip]) -> Vec<u64> {
    found.iter().map(|clip| clip.id.0).collect()
}

fn max_height(entries: usize) -> usize {
    if entries == 0 {
        return 0;
    }
    let (mut fewest, mut smaller, mut height) = (1_usize, 0_usize, 1_usize);
    while fewest + smaller < entries {
        (fewest, smaller) = (fewest + smaller + 1, fewest);
        height += 1;
    }
    height
}

fn assert_consistent(index: &TrackIndex, brute: &Brute, context: &str) {
    if let Err(problem) = index.check() {
        panic!("{context}: {problem}");
    }
    assert_eq!(index.len(), brute.0.len(), "{context}: length");
    assert!(
        index.height() <= max_height(index.len()),
        "{context}: height {} for {} entries exceeds the AVL bound {}",
        index.height(),
        index.len(),
        max_height(index.len())
    );
    let listed: Vec<Placed> = index.entries().copied().collect();
    let expected: Vec<Placed> = brute.0.values().copied().collect();
    assert_eq!(listed, expected, "{context}: entries");
}

fn assert_queries_agree(index: &TrackIndex, brute: &Brute, queries: &[(i64, i64)], context: &str) {
    for &(t0, t1) in queries {
        let (found, work) = index.visible(t0, t1);
        assert_eq!(
            ids(&found),
            brute.visible(t0, t1),
            "{context}: query {t0}..{t1}"
        );
        assert!(
            work.steps <= 2 * index.len() as u64 + 1,
            "{context}: query {t0}..{t1} visited {} nodes of {}",
            work.steps,
            index.len()
        );
    }
}

#[test]
fn max_height_matches_the_smallest_avl_trees() {
    let expected = [0, 1, 2, 2, 3, 3, 3, 4, 4, 4, 4, 4, 5];
    for (entries, height) in expected.into_iter().enumerate() {
        assert_eq!(max_height(entries), height, "{entries} entries");
    }
}

#[test]
fn an_empty_index_is_valid_and_answers_nothing() {
    let index = TrackIndex::default();
    assert!(index.is_empty());
    assert_eq!(index.len(), 0);
    assert_eq!(index.height(), 0);
    index.check().unwrap();
    assert_eq!(index.entries().count(), 0);
    assert_eq!(index.clips().count(), 0);
    let (found, work) = index.visible(i64::MIN, i64::MAX);
    assert!(found.is_empty());
    assert_eq!(work, Work::default());
    assert!(index.get(0, ClipId(1)).is_none());

    let built = TrackIndex::from_sorted(Vec::new());
    built.check().unwrap();
    assert!(built.is_empty());
    assert_eq!(built.height(), 0);
}

#[test]
fn visibility_is_half_open_on_both_sides() {
    let mut index = TrackIndex::default();
    index.insert(placed(1, 10, 20));
    let visible = |t0, t1| ids(&index.visible(t0, t1).0);
    assert_eq!(visible(0, 10), Vec::<u64>::new());
    assert_eq!(visible(0, 11), vec![1]);
    assert_eq!(visible(19, 30), vec![1]);
    assert_eq!(visible(20, 30), Vec::<u64>::new());
    assert_eq!(visible(10, 11), vec![1]);
    assert_eq!(visible(15, 15), Vec::<u64>::new());
    assert_eq!(visible(16, 15), Vec::<u64>::new());
    assert_eq!(visible(i64::MIN, i64::MAX), vec![1]);
    assert_eq!(visible(i64::MIN, 10), Vec::<u64>::new());
    assert_eq!(visible(20, i64::MAX), Vec::<u64>::new());
}

#[test]
fn equal_starts_are_listed_by_id_whatever_the_insertion_order() {
    let mut random = SplitMix64(0x7157_0001);
    let mut entries: Vec<Placed> = (1..=300)
        .map(|id| placed(id, [7, 3, 9][(id % 3) as usize], 20 + (id % 5) as i64))
        .collect();
    random.shuffle(&mut entries);
    let mut index = TrackIndex::default();
    let mut brute = Brute::default();
    for entry in entries {
        assert!(index.insert(entry).0.is_none());
        brute.insert(entry);
    }
    assert_consistent(&index, &brute, "ties");
    let (found, _) = index.visible(0, 100);
    let expected: Vec<u64> = (1..=300)
        .filter(|id| id % 3 == 1)
        .chain((1..=300).filter(|id| id % 3 == 0))
        .chain((1..=300).filter(|id| id % 3 == 2))
        .collect();
    assert_eq!(ids(&found), expected);
    let listed: Vec<(i64, u64)> = index.entries().map(Placed::key).collect();
    let mut sorted = listed.clone();
    sorted.sort_unstable();
    assert_eq!(listed, sorted);
}

#[test]
fn entries_touching_the_time_bound_are_found_and_extreme_queries_do_not_overflow() {
    let mut index = TrackIndex::default();
    index.insert(placed(1, MAX_TIME - 1, MAX_TIME));
    index.insert(placed(2, 0, MAX_TIME));
    index.insert(placed(3, MAX_TIME - 5, MAX_TIME - 3));
    let visible = |t0, t1| ids(&index.visible(t0, t1).0);
    assert_eq!(visible(MAX_TIME - 1, MAX_TIME), vec![2, 1]);
    assert_eq!(visible(MAX_TIME, i64::MAX), Vec::<u64>::new());
    assert_eq!(visible(MAX_TIME - 1, i64::MAX), vec![2, 1]);
    assert_eq!(visible(i64::MIN, i64::MAX), vec![2, 3, 1]);
    assert_eq!(visible(i64::MIN, 0), Vec::<u64>::new());
    assert_eq!(visible(i64::MIN, 1), vec![2]);
    assert_eq!(visible(MAX_TIME - 4, MAX_TIME - 3), vec![2, 3]);
    assert_eq!(visible(MAX_TIME - 3, MAX_TIME - 2), vec![2]);
}

fn random_session(seed: u64, base: i64, span: u64, longest: u64, operations: usize) {
    let mut random = SplitMix64(seed);
    let mut index = TrackIndex::default();
    let mut brute = Brute::default();
    let mut replaced = 0;
    for step in 0..operations {
        let context = format!("seed {seed:#x} step {step}");
        match random.below(20) {
            0..=8 => {
                let start = base + random.below(span) as i64;
                let id = 1 + random.below(2_000_000);
                let end = (start + 1 + random.below(longest) as i64).min(MAX_TIME);
                let entry = placed(id, start, end);
                assert_eq!(
                    index.insert(entry).0,
                    brute.insert(entry),
                    "{context}: insert"
                );
            }
            9 => {
                let Some(&key) = brute
                    .0
                    .keys()
                    .nth(random.below(brute.0.len() as u64 + 1) as usize)
                else {
                    continue;
                };
                let start = key.0;
                let end = (start + 1 + random.below(longest) as i64).min(MAX_TIME);
                let entry = placed(key.1, start, end);
                let previous = index.insert(entry).0;
                assert_eq!(previous, brute.insert(entry), "{context}: replace");
                assert!(previous.is_some());
                replaced += 1;
            }
            10..=14 => {
                let Some(&key) = brute
                    .0
                    .keys()
                    .nth(random.below(brute.0.len() as u64 + 1) as usize)
                else {
                    continue;
                };
                assert_eq!(
                    index.remove(key.0, ClipId(key.1)).0,
                    brute.remove(key),
                    "{context}: remove"
                );
            }
            15 => {
                let start = base + random.below(span) as i64;
                let id = 1 + random.below(2_000_000);
                assert_eq!(
                    index.remove(start, ClipId(id)).0,
                    brute.remove((start, id)),
                    "{context}: remove of an absent or random key"
                );
            }
            _ => {
                let t0 = base - 3 + random.below(span + 6) as i64;
                let t1 = t0 + random.below(span / 2 + 3) as i64 - 1;
                let extremes = [(i64::MIN, i64::MAX), (i64::MIN, t1), (t0, i64::MAX)];
                let mut queries = vec![(t0, t1)];
                queries.extend(extremes);
                assert_queries_agree(&index, &brute, &queries, &context);
            }
        }
        assert_consistent(&index, &brute, &context);
    }
    assert!(replaced > 0, "seed {seed:#x} never replaced an entry");
    assert!(
        index.len() > 20,
        "seed {seed:#x} ended with {}",
        index.len()
    );
}

#[test]
fn random_sessions_with_heavy_start_ties_match_a_brute_force_model() {
    random_session(0x0000_17e5, 0, 6, 20, 3_000);
}

#[test]
fn random_sessions_over_a_wide_range_match_a_brute_force_model() {
    random_session(0x0000_2a11, 0, 1_000_000, 50_000, 3_000);
}

#[test]
fn random_sessions_at_the_time_bound_match_a_brute_force_model() {
    random_session(0x0000_3b0d, MAX_TIME - 1_000, 1_000, u64::MAX >> 12, 3_000);
}

#[test]
fn random_sessions_around_zero_match_a_brute_force_model() {
    random_session(0x0000_42e0, -500, 1_000, 300, 3_000);
}

#[test]
fn sequential_inserts_stay_balanced_at_every_size() {
    type Order = fn(u64, u64) -> (u64, i64);
    let orders: [(&str, Order); 5] = [
        ("ascending", |i, _| (i, i as i64)),
        ("descending", |i, n| (i, (n - i) as i64)),
        ("zigzag", |i, n| {
            (
                i,
                if i % 2 == 0 {
                    i as i64
                } else {
                    (n * 3 - i) as i64
                },
            )
        }),
        ("equal starts, ascending ids", |i, _| (i, 5)),
        ("equal starts, descending ids", |i, n| (n - i, 5)),
    ];
    for (name, order) in orders {
        let count = 700;
        let mut index = TrackIndex::default();
        let mut brute = Brute::default();
        for position in 0..count {
            let (id, start) = order(position, count);
            let entry = placed(id + 1, start, start + 1 + (position % 7) as i64);
            index.insert(entry);
            brute.insert(entry);
            assert_consistent(
                &index,
                &brute,
                &format!("{name}, {} inserted", position + 1),
            );
        }
        assert!(index.height() <= max_height(count as usize), "{name}");
    }
}

#[test]
fn sequential_removals_stay_balanced_at_every_size() {
    let count = 600_u64;
    for (name, mut order) in [
        ("ascending", (0..count).collect::<Vec<_>>()),
        ("descending", (0..count).rev().collect()),
        ("shuffled", {
            let mut keys: Vec<u64> = (0..count).collect();
            SplitMix64(0xde1e7e).shuffle(&mut keys);
            keys
        }),
        ("from the middle outwards", {
            let mut keys: Vec<u64> = (0..count).collect();
            keys.sort_by_key(|key| key.abs_diff(count / 2));
            keys
        }),
    ] {
        let mut index = TrackIndex::default();
        let mut brute = Brute::default();
        for position in 0..count {
            let entry = placed(position + 1, position as i64 * 3, position as i64 * 3 + 5);
            index.insert(entry);
            brute.insert(entry);
        }
        for (done, key) in order.drain(..).enumerate() {
            let start = key as i64 * 3;
            let removed = index.remove(start, ClipId(key + 1)).0;
            assert_eq!(removed, brute.remove((start, key + 1)), "{name}: {done}");
            assert_consistent(&index, &brute, &format!("{name}, {} removed", done + 1));
        }
        assert!(index.is_empty());
        assert_eq!(index.height(), 0);
    }
}

#[test]
fn removing_an_absent_key_changes_nothing() {
    let mut index = TrackIndex::default();
    let mut brute = Brute::default();
    for id in 1..=40 {
        let entry = placed(id, id as i64 * 10, id as i64 * 10 + 5);
        index.insert(entry);
        brute.insert(entry);
    }
    for (start, id) in [
        (0, 1),
        (10, 2),
        (10, 1),
        (405, 40),
        (400, 41),
        (i64::MAX, 1),
    ] {
        let (removed, _) = index.remove(start, ClipId(id));
        assert_eq!(removed, brute.remove((start, id)));
        assert_consistent(&index, &brute, &format!("absent ({start}, {id})"));
    }
    assert_eq!(index.len(), 39);
}

#[test]
fn inserting_an_existing_key_replaces_the_value_and_refreshes_the_maximum_end() {
    let mut index = TrackIndex::default();
    for entry in [placed(1, 0, 10), placed(2, 5, 8), placed(3, 9, 12)] {
        index.insert(entry);
    }
    let visible = |index: &TrackIndex| ids(&index.visible(50, 60).0);
    assert_eq!(visible(&index), Vec::<u64>::new());
    let (previous, _) = index.insert(placed(2, 5, 100));
    assert_eq!(previous, Some(placed(2, 5, 8)));
    assert_eq!(index.len(), 3);
    assert_eq!(visible(&index), vec![2]);
    index.check().unwrap();
    let (previous, _) = index.insert(placed(2, 5, 6));
    assert_eq!(previous, Some(placed(2, 5, 100)));
    assert_eq!(visible(&index), Vec::<u64>::new());
    index.check().unwrap();
    assert_eq!(index.get(5, ClipId(2)).map(|entry| entry.end), Some(6));
}

#[test]
fn many_overlapping_entries_and_one_huge_entry_are_found_in_order() {
    let mut random = SplitMix64(0x0b16_c11b);
    let mut index = TrackIndex::default();
    let mut brute = Brute::default();
    let mut entries: Vec<Placed> = (1..=3_000)
        .map(|id| {
            let start = random.below(5_000) as i64;
            placed(id, start, 5_001 + random.below(5_000) as i64)
        })
        .collect();
    entries.push(placed(9_999, 0, MAX_TIME));
    random.shuffle(&mut entries);
    for entry in entries {
        index.insert(entry);
        brute.insert(entry);
    }
    assert_consistent(&index, &brute, "overlap");
    let (found, work) = index.visible(5_000, 5_001);
    assert_eq!(found.len(), 3_001);
    assert_eq!(ids(&found), brute.visible(5_000, 5_001));
    assert!(work.steps <= 2 * 3_001 + 1, "visited {}", work.steps);

    let (found, work) = index.visible(MAX_TIME - 1, MAX_TIME);
    assert_eq!(ids(&found), vec![9_999]);
    assert!(
        work.steps <= 2 * index.height() as u64 + 2,
        "the huge entry alone cost {} visits at height {}",
        work.steps,
        index.height()
    );

    index.remove(0, ClipId(9_999));
    brute.remove((0, 9_999));
    assert_consistent(&index, &brute, "after removing the huge entry");
    let (found, work) = index.visible(MAX_TIME - 1, MAX_TIME);
    assert!(found.is_empty());
    assert_eq!(
        work.steps, 1,
        "the root alone proves nothing reaches that far"
    );
}

#[test]
fn a_window_starting_at_the_largest_end_stops_at_the_root() {
    let entries: Vec<Placed> = (0..500_i64)
        .map(|position| placed(position as u64 + 1, position * 10, position * 10 + 10))
        .collect();
    let index = TrackIndex::from_sorted(entries);
    let (found, work) = index.visible(5_000, 5_100);
    assert!(found.is_empty());
    assert_eq!(work.steps, 1);
    let (found, work) = index.visible(4_999, 5_100);
    assert_eq!(ids(&found), vec![500]);
    assert!(work.steps > 1);
}

#[test]
fn a_query_that_finds_nothing_visits_one_node_and_a_narrow_one_visits_a_path() {
    let entries: Vec<Placed> = (0..1_000_i64)
        .map(|position| placed(position as u64 + 1, position * 10, position * 10 + 10))
        .collect();
    let index = TrackIndex::from_sorted(entries);
    let (found, work) = index.visible(10_000, 20_000);
    assert!(found.is_empty());
    assert_eq!(work.steps, 1);
    let (found, work) = index.visible(5_000, 5_001);
    assert_eq!(ids(&found), vec![501]);
    assert!(
        work.steps <= 4 * index.height() as u64,
        "visited {} at height {}",
        work.steps,
        index.height()
    );
    let (found, work) = index.visible(5_000, 5_100);
    assert_eq!(found.len(), 10);
    assert!(
        work.steps <= 4 * index.height() as u64 + 2 * 10,
        "visited {} for ten results at height {}",
        work.steps,
        index.height()
    );
}

#[test]
fn every_update_touches_at_most_one_root_to_leaf_path_and_rotates_boundedly() {
    let mut index = TrackIndex::default();
    let mut random = SplitMix64(0xd0_0b1e);
    let mut keys = Vec::new();
    for position in 0..4_096_u64 {
        let height = index.height() as u64;
        let (replaced, work) =
            index.insert(placed(position + 1, position as i64, position as i64 + 4));
        assert!(replaced.is_none());
        assert!(
            work.steps <= height,
            "insert {position}: {} steps at height {height}",
            work.steps
        );
        assert!(
            work.rotations <= 2,
            "insert {position}: {} rotations",
            work.rotations
        );
        keys.push(position);
    }
    index.check().unwrap();
    random.shuffle(&mut keys);
    for key in keys {
        let height = index.height() as u64;
        let (removed, work) = index.remove(key as i64, ClipId(key + 1));
        assert!(removed.is_some());
        assert!(
            work.steps <= height,
            "remove {key}: {} steps at height {height}",
            work.steps
        );
        assert!(
            work.rotations <= height,
            "remove {key}: {} rotations at height {height}",
            work.rotations
        );
    }
    assert!(index.is_empty());
}

#[test]
fn bulk_building_gives_the_same_listing_as_inserting_and_a_perfectly_balanced_tree() {
    for count in [
        0_usize, 1, 2, 3, 4, 5, 6, 7, 8, 9, 15, 16, 17, 100, 1_000, 4_095, 4_096, 4_097,
    ] {
        let mut random = SplitMix64(count as u64 + 77);
        let entries: Vec<Placed> = (0..count)
            .map(|position| {
                let start = position as i64 * 4;
                placed(
                    position as u64 + 1,
                    start,
                    start + 1 + random.below(40) as i64,
                )
            })
            .collect();
        let built = TrackIndex::from_sorted(entries.clone());
        built.check().unwrap();
        assert_eq!(built.len(), count);
        let bits = usize::BITS as usize - count.leading_zeros() as usize;
        assert_eq!(built.height(), bits, "{count} entries");
        assert_eq!(built.entries().copied().collect::<Vec<_>>(), entries);

        let mut inserted = TrackIndex::default();
        let mut brute = Brute::default();
        for entry in &entries {
            inserted.insert(*entry);
            brute.insert(*entry);
        }
        for (t0, t1) in [(0, 10), (50, 120), (-5, 1_000_000), (3, 3), (400, 401)] {
            assert_eq!(
                ids(&built.visible(t0, t1).0),
                ids(&inserted.visible(t0, t1).0),
                "{count} entries, {t0}..{t1}"
            );
        }
        let mut grown = built;
        for position in 0..50_u64 {
            let entry = placed(
                10_000 + position,
                position as i64 * 7 + 1,
                position as i64 * 7 + 30,
            );
            grown.insert(entry);
            brute.insert(entry);
        }
        assert_consistent(
            &grown,
            &brute,
            &format!("{count} entries grown after a bulk build"),
        );
    }
}

#[test]
fn freed_slots_are_reused_before_the_arena_grows() {
    let mut index = TrackIndex::default();
    for position in 0..1_000_u64 {
        index.insert(placed(position + 1, position as i64, position as i64 + 2));
    }
    let arena = index.nodes.len();
    assert_eq!(arena, 1_000);
    for position in 0..1_000_u64 {
        index.remove(position as i64, ClipId(position + 1));
    }
    assert!(index.is_empty());
    index.check().unwrap();
    for position in 0..1_000_u64 {
        index.insert(placed(
            position + 5_000,
            position as i64 * 2,
            position as i64 * 2 + 3,
        ));
    }
    assert_eq!(index.nodes.len(), arena);
    index.check().unwrap();
}

#[test]
fn one_million_entries_build_and_update_without_deep_recursion() {
    let count = 1_000_000_i64;
    let entries: Vec<Placed> = (0..count)
        .map(|position| placed(position as u64 + 1, position * 2, position * 2 + 3))
        .collect();
    let mut index = TrackIndex::from_sorted(entries);
    index.check().unwrap();
    assert_eq!(index.len(), count as usize);
    assert_eq!(index.height(), 20);
    let (found, work) = index.visible(1_000_000, 1_000_010);
    assert_eq!(found.len(), 6);
    assert!(work.steps <= 4 * 20 + 2 * 6, "visited {}", work.steps);

    let mut random = SplitMix64(0x1_000_000);
    for round in 0..2_000_u64 {
        let key = random.below(count as u64);
        let (removed, work) = index.remove(key as i64 * 2, ClipId(key + 1));
        if removed.is_some() {
            assert!(work.steps <= 20);
            let (replaced, work) = index.insert(placed(
                key + 1,
                key as i64 * 2,
                key as i64 * 2 + 3 + round as i64 % 5,
            ));
            assert!(replaced.is_none());
            assert!(work.steps <= 21);
        }
    }
    index.check().unwrap();
    assert!(index.height() <= max_height(index.len()));
}

#[test]
fn a_hundred_thousand_sorted_inserts_keep_the_logarithmic_height() {
    let mut index = TrackIndex::default();
    for position in 0..100_000_i64 {
        index.insert(placed(position as u64 + 1, position, position + 2));
    }
    index.check().unwrap();
    assert!(index.height() <= max_height(100_000));
    assert!(index.height() <= 24, "height {}", index.height());
    let mut index = TrackIndex::default();
    for position in (0..100_000_i64).rev() {
        index.insert(placed(position as u64 + 1, position, position + 2));
    }
    index.check().unwrap();
    assert!(index.height() <= max_height(100_000));
}

#[test]
fn the_checker_reports_corruption_instead_of_trusting_the_links() {
    let build = || {
        TrackIndex::from_sorted(
            (0..15)
                .map(|position| placed(position + 1, position as i64, position as i64 + 3))
                .collect(),
        )
    };
    build().check().unwrap();

    let mut index = build();
    index.nodes[3].max_end += 1;
    assert!(index.check().unwrap_err().contains("maximum end"));

    let mut index = build();
    index.nodes[3].height += 1;
    assert!(index.check().unwrap_err().contains("height"));

    let mut index = build();
    index.nodes.swap(0, 1);
    assert!(index.check().is_err());

    let mut index = build();
    let root = index.root as usize;
    let right = index.nodes[root].right;
    index.nodes[right as usize].right = index.root;
    assert!(index.check().is_err());

    let mut index = build();
    index.len += 1;
    assert!(index.check().unwrap_err().contains("length"));

    let mut index = build();
    let mut skewed = TrackIndex::default();
    for position in 0..10 {
        skewed.nodes.push(Node {
            placed: placed(position + 1, position as i64, position as i64 + 3),
            max_end: 12,
            left: NIL,
            right: if position == 9 {
                NIL
            } else {
                position as u32 + 1
            },
            height: (10 - position) as u8,
        });
    }
    skewed.root = 0;
    skewed.len = 10;
    assert!(skewed.check().unwrap_err().contains("leans"));
    index.free = 0;
    assert!(index.check().is_err());
}
