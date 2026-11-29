use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::estimate;
use crate::{
    save_to_string, Addr, Command, LanePoint, ModuleKind, NewNote, ParamKey, Project, Shape,
    Target, Tick,
};

mod blob;
mod scan;
mod sites;
mod v0;

const V2_LANES: &str = include_str!("../../tests/golden/v2_lanes.purloom");
const V2_NOTES: &str = include_str!("../../tests/golden/v2_notes.purloom");
const MIB: usize = 1 << 20;
const EXACT: u64 = 101;
const BTREE_ORDER: u64 = 165;
const LONG_NUMBER: u64 = 175;
const DECODED_SHORTER: u64 = 320;

struct CountingAllocator;

#[cfg(not(windows))]
mod tracking {
    use std::cell::Cell;

    thread_local! {
        static LIVE: Cell<isize> = const { Cell::new(0) };
        static PEAK: Cell<isize> = const { Cell::new(0) };
    }

    pub(super) fn track(delta: isize) {
        let live = LIVE.get().wrapping_add(delta);
        LIVE.set(live);
        if live > PEAK.get() {
            PEAK.set(live);
        }
    }

    pub(super) fn peak_during<T>(work: impl FnOnce() -> T) -> (u64, T) {
        let base = LIVE.get();
        PEAK.set(base);
        let output = work();
        ((PEAK.get() - base) as u64, output)
    }
}

#[cfg(windows)]
mod tracking {
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
    use std::sync::Mutex;

    // On x86_64-pc-windows-gnu, `std::thread_local!` uses OS TLS backed by
    // `Box::new` on first access per thread, which recurses infinitely when
    // called from `#[global_allocator]`. Track the active test thread via
    // allocation-free Win32 `GetCurrentThreadId` + `Mutex` instead.
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    static PEAK_LOCK: Mutex<()> = Mutex::new(());
    static ACTIVE_TID: AtomicU32 = AtomicU32::new(0);
    static LIVE: AtomicIsize = AtomicIsize::new(0);
    static PEAK: AtomicIsize = AtomicIsize::new(0);

    fn current_tid() -> u32 {
        // SAFETY: `GetCurrentThreadId` takes no pointers and reads the calling thread's TEB ID.
        unsafe { GetCurrentThreadId() }
    }

    pub(super) fn track(delta: isize) {
        let active = ACTIVE_TID.load(Ordering::Relaxed);
        if active != 0 && active == current_tid() {
            let live = LIVE.fetch_add(delta, Ordering::Relaxed).wrapping_add(delta);
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
    }

    pub(super) fn peak_during<T>(work: impl FnOnce() -> T) -> (u64, T) {
        struct ResetTid;
        impl Drop for ResetTid {
            fn drop(&mut self) {
                ACTIVE_TID.store(0, Ordering::Release);
            }
        }

        let _guard = PEAK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        LIVE.store(0, Ordering::Relaxed);
        PEAK.store(0, Ordering::Relaxed);
        ACTIVE_TID.store(current_tid(), Ordering::Release);
        let reset = ResetTid;
        let output = work();
        drop(reset);
        (PEAK.load(Ordering::Acquire).max(0) as u64, output)
    }
}

// SAFETY: every method forwards unchanged to System after updating counters that never allocate.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        tracking::track(layout.size() as isize);
        // SAFETY: the caller upholds the contract of `GlobalAlloc::alloc`, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        tracking::track(-(layout.size() as isize));
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        tracking::track(new_size as isize - layout.size() as isize);
        // SAFETY: the pointer and layout come from this allocator and the caller upholds the contract of `realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn peak_during<T>(work: impl FnOnce() -> T) -> (u64, T) {
    tracking::peak_during(work)
}

fn tree_peak(text: &str) -> u64 {
    peak_during(|| serde_json::from_str::<Value>(text).unwrap()).0
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

fn repeated(unit: &str, count: usize, wrap: usize) -> String {
    let item = format!("{}{unit}{}", "{\"\":".repeat(wrap), "}".repeat(wrap));
    format!("[{}]", vec![item; count].join(","))
}

fn payload(unit: &str, bytes: usize) -> String {
    let mut text = String::with_capacity(bytes);
    text.push('[');
    while text.len() + unit.len() + 2 <= bytes {
        text.push_str(unit);
        text.push(',');
    }
    text.push_str(unit);
    text.push(']');
    text
}

fn keyed(keys: impl Iterator<Item = u64>) -> String {
    let members: Vec<String> = keys.map(|key| format!("\"k{key:07}\":0")).collect();
    format!("{{{}}}", members.join(","))
}

fn escaped_string(unit: &str, plain: &str, length: usize, every: usize) -> String {
    let body: String = (0..length)
        .map(|index| if index % every == 0 { unit } else { plain })
        .collect();
    format!("[\"{body}\"]")
}

fn realistic(pointer: &str, rows: Vec<Value>, golden: &str) -> [String; 2] {
    let mut value: Value = serde_json::from_str(golden).unwrap();
    *value.pointer_mut(pointer).unwrap() = Value::Array(rows);
    [
        serde_json::to_string_pretty(&value).unwrap(),
        value.to_string(),
    ]
}

fn saved_project() -> String {
    let mut project = Project::new();
    let hash = "a".repeat(64);
    let assets: Vec<_> = (0..100)
        .map(|index| {
            project
                .add_asset(
                    format!("audio/take{index}.wav"),
                    hash.clone(),
                    2,
                    48_000,
                    4_800_000,
                )
                .unwrap()
        })
        .collect();
    let tracks: Vec<_> = (0..200)
        .map(|index| project.add_track(format!("Track {index}")).unwrap())
        .collect();
    let mut targets = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        for clip in 0..15 {
            project
                .add_clip(
                    *track,
                    assets[(index + clip) % 100],
                    Tick(clip as i64 * 1_920),
                    12_000,
                    96_000,
                )
                .unwrap();
        }
        for position in 0..4 {
            let params: BTreeMap<ParamKey, f64> = (0..6)
                .map(|key| {
                    (
                        ParamKey::new(format!("p{key}")).unwrap(),
                        (key as f64 + 1.0) / 8.0,
                    )
                })
                .collect();
            let kind = ModuleKind::new("osc").unwrap();
            project
                .apply(Command::AddDevice {
                    track: *track,
                    position,
                    kind,
                    module_version: 1,
                    enabled: true,
                    params,
                })
                .unwrap();
        }
        let device = project.tracks()[index].devices[0].id;
        targets.extend((0..5).map(|key| {
            Target::Param(Addr {
                device,
                key: ParamKey::new(format!("p{key}")).unwrap(),
            })
        }));
    }
    for (index, track) in tracks.iter().take(20).enumerate() {
        let length = Tick(150 * 240);
        project
            .apply(Command::AddNoteClip {
                track: *track,
                start: Tick(index as i64 * 1_000_000),
                length,
            })
            .unwrap();
        let clip = *project.note_clips().keys().next_back().unwrap();
        let notes = (0..150)
            .map(|note| NewNote {
                start: Tick(note * 240),
                length: Tick(240),
                key: 40 + (note % 24) as u8,
                velocity: 90,
            })
            .collect();
        project.apply(Command::AddNotes { clip, notes }).unwrap();
    }
    for target in targets.into_iter().take(1_000) {
        let points = (0..8)
            .map(|point| LanePoint {
                tick: Tick(point * 480),
                value: point as f64 / 8.0,
                shape: Shape::Linear,
            })
            .collect();
        project.apply(Command::AddLane { target, points }).unwrap();
    }
    save_to_string(&project)
}

#[rustfmt::skip]
fn corpus() -> Vec<(&'static str, String, u64)> {
    let scattered = (0..100_000u64).map(|index| index * 7_919 % 100_000);
    let bit_reversed = (0..65_536u64).map(|index| u64::from((index as u16).reverse_bits()));
    let lane = |index: u64| json!({ "id": 100 + index, "target": { "gain": 1 }, "points": (0..10).map(|point| json!([point * 480, point as f64 / 10.0, point % 2])).collect::<Vec<_>>() });
    let note = |index: u64| json!([index, index * 240, 480, 60 + index % 12, 90]);
    let lanes = realistic("/lanes", (0..2_000).map(lane).collect(), V2_LANES);
    let notes = realistic("/note_clips/0/notes", (0..20_000).map(note).collect(), V2_NOTES);
    let [lanes_pretty, lanes_compact] = lanes;
    let [notes_pretty, notes_compact] = notes;
    vec![
        ("flat numbers", repeated("0", 500_000, 0), EXACT),
        ("flat numbers at a power of two", repeated("0", 262_144, 0), EXACT),
        ("flat numbers over a power of two", repeated("0", 262_145, 0), EXACT),
        ("rows of three", repeated("[1,2,3]", 100_000, 0), EXACT),
        ("rows of three over a power of two", repeated("[1,2,3]", 65_537, 0), EXACT),
        ("rows of five", repeated("[1,2,3,4,5]", 100_000, 0), EXACT),
        ("empty arrays", repeated("[]", 300_000, 0), EXACT),
        ("empty objects", repeated("{}", 300_000, 0), EXACT),
        ("one-element arrays", repeated("[0]", 250_000, 0), EXACT),
        ("one-key objects", repeated("0", 150_000, 1), EXACT),
        ("objects nested 10 deep", repeated("0", 6_000, 10), EXACT),
        ("objects nested 100 deep", repeated("0", 300, 100), EXACT),
        ("objects nested to the recursion limit", repeated("0", 250, 126), EXACT),
        ("objects of 11 keys", repeated(&keyed(0..11), 20_000, 0), EXACT),
        ("short strings", repeated("\"abc\"", 200_000, 0), EXACT),
        ("one long string", format!("[\"{}\"]", "a".repeat(MIB)), EXACT),
        ("one long string escaped at the end", format!("[\"{}\\n\"]", "a".repeat(MIB)), EXACT),
        ("arrays nested to the recursion limit", format!("{}0{}", "[".repeat(127), "]".repeat(127)), EXACT),
        ("lanes of a project file, pretty", lanes_pretty, EXACT),
        ("lanes of a project file, compact", lanes_compact, EXACT),
        ("notes of a project file, pretty", notes_pretty, EXACT),
        ("notes of a project file, compact", notes_compact, EXACT),
        ("a project written by save_to_string", saved_project(), EXACT),
        ("objects of 12 keys", repeated(&keyed(0..12), 20_000, 0), BTREE_ORDER),
        ("one object of ascending keys", keyed(0..100_000), BTREE_ORDER),
        ("one object of descending keys", keyed((0..100_000).rev()), BTREE_ORDER),
        ("one object of scattered keys", keyed(scattered), BTREE_ORDER),
        ("one object of bit-reversed keys", keyed(bit_reversed), BTREE_ORDER),
        ("one long string with escapes", escaped_string("\\n", "a", MIB, 64), BTREE_ORDER),
        ("one long string with unicode escapes", escaped_string("\\u00e9", "a", MIB / 4, 1), DECODED_SHORTER),
        ("one long decimal", format!("[0.{}]", "7".repeat(MIB)), LONG_NUMBER),
        ("one long decimal with an exponent", format!("[0.{}e-5]", "7".repeat(MIB)), LONG_NUMBER),
    ]
}

#[test]
fn every_corpus_shape_costs_no_more_than_its_estimate_and_the_estimate_stays_close() {
    for (name, text, percent) in corpus() {
        let (real, estimated) = (tree_peak(&text), estimate(&text));
        assert!(
            estimated >= real,
            "{name}: estimate {estimated} under peak {real}"
        );
        assert!(
            estimated * 100 <= real * percent,
            "{name}: estimate {estimated} over {percent}% of peak {real}"
        );
    }
}

fn number(random: &mut SplitMix64, out: &mut String) {
    match random.below(5) {
        0 => out.push_str(&random.below(10).to_string()),
        1 => out.push_str(&(random.next() >> random.below(60)).to_string()),
        2 => out.push_str(&format!(
            "-{}.{}",
            random.below(1_000),
            random.below(1_000_000)
        )),
        3 => out.push_str(&format!("{}e{}", random.below(100), random.below(40))),
        _ => out.push_str(&"7".repeat(20 + random.below(30) as usize)),
    }
}

fn string(random: &mut SplitMix64, out: &mut String) {
    out.push('"');
    for _ in 0..random.below(9) {
        out.push_str(["a", "bc", "\\n", "\\\"", "\\\\", "é", "{[,]}:"][random.below(7) as usize]);
    }
    out.push('"');
}

fn value(random: &mut SplitMix64, depth: u64, out: &mut String) {
    match random.below(if depth < 5 { 7 } else { 3 }) {
        0 => number(random, out),
        1 => string(random, out),
        2 => out.push_str(["null", "true", "false"][random.below(3) as usize]),
        3 | 4 => {
            out.push('[');
            for index in 0..random.below(12) {
                if index > 0 {
                    out.push(',');
                }
                value(random, depth + 1, out);
            }
            out.push(']');
        }
        _ => {
            out.push('{');
            let salt = random.below(1_000);
            for index in 0..random.below(14) {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&format!("\"k{}\":", (index * 7_919 + salt) % 100_003));
                value(random, depth + 1, out);
            }
            out.push('}');
        }
    }
}

fn document(random: &mut SplitMix64, target: usize) -> String {
    let mut text = String::from("[");
    while text.len() < target {
        if text.len() > 1 {
            text.push(',');
        }
        value(random, 1, &mut text);
    }
    text.push(']');
    text
}

#[test]
fn seeded_random_documents_never_cost_more_than_estimated_and_stay_within_two_and_a_half_times() {
    let mut random = SplitMix64(0x5EED_7EE5);
    for index in 0..24 {
        let text = document(&mut random, 1 << (8 + index % 14));
        let (real, estimated) = (tree_peak(&text), estimate(&text));
        assert!(
            estimated >= real,
            "document {index}: estimate {estimated} under peak {real}"
        );
        assert!(
            text.len() < 1 << 16 || estimated * 2 <= real * 5,
            "document {index}: estimate {estimated} over 2.5 x peak {real}"
        );
    }
}

fn slowest_filling_order(count: usize) -> Vec<u64> {
    let mut keys: Vec<u64> = (0..11).map(|index| index * 10).collect();
    keys.push(51);
    let mut top = 100;
    while keys.len() < count {
        keys.extend((1..=5).map(|step| top + step * 10));
        keys.push(top + 1);
        top += 50;
    }
    keys.truncate(count);
    keys
}

#[test]
fn the_slowest_filling_key_order_of_an_object_stays_under_its_estimate() {
    for count in (12..=600).chain([5_000, 100_000]) {
        let text = keyed(slowest_filling_order(count).into_iter());
        let (real, estimated) = (tree_peak(&text), estimate(&text));
        assert!(
            estimated >= real,
            "{count} keys: estimate {estimated} under peak {real}"
        );
        if count == 100_000 {
            assert!(
                estimated * 100 <= real * 105,
                "{count} keys: estimate {estimated} over 1.05 x peak {real}"
            );
        }
    }
}
