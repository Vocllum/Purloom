#![allow(dead_code)]

use purloom_devices::{ModuleEntry, ModuleRegistry, StereoEffect};

use crate::common::heap_events;

pub const RATES: [u32; 5] = [8_000, 44_100, 48_000, 96_000, 192_000];
const BURST_FRAMES: usize = 700;
const MAX_TAIL_FRAMES: u64 = 8_192;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn sample(&mut self) -> f32 {
        (self.unit() * 2.0 - 1.0) as f32
    }

    pub fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() % bound as u64) as usize
    }
}

pub struct Case {
    pub label: String,
    pub values: Vec<f32>,
    pub rate: u32,
}

pub fn for_every_entry(
    registry: &ModuleRegistry,
    mut check: impl FnMut(&ModuleEntry) -> Result<(), String>,
) {
    assert!(!registry.entries().is_empty(), "the registry is empty");
    for entry in registry.entries() {
        if let Err(message) = check(entry) {
            panic!("{}@{}: {message}", entry.kind, entry.version);
        }
    }
}

pub fn cases(entry: &ModuleEntry) -> Vec<Case> {
    let ids: Vec<String> = entry
        .parameters
        .definitions()
        .iter()
        .map(|definition| definition.id().as_str().to_owned())
        .collect();
    let mut rng = Rng::new(0xC0FFEE ^ ids.len() as u64);
    let mut stored_sets: Vec<(String, Vec<(String, f64)>)> = vec![
        ("defaults".to_owned(), Vec::new()),
        (
            "all minimum".to_owned(),
            ids.iter().map(|id| (id.clone(), 0.0)).collect(),
        ),
        (
            "all maximum".to_owned(),
            ids.iter().map(|id| (id.clone(), 1.0)).collect(),
        ),
    ];
    for draw in 0..6 {
        stored_sets.push((
            format!("draw {draw}"),
            ids.iter().map(|id| (id.clone(), rng.unit())).collect(),
        ));
    }
    let mut cases = Vec::new();
    for rate in RATES {
        for (name, stored) in &stored_sets {
            let actual =
                entry.actual_values(stored.iter().map(|(id, value)| (id.as_str(), *value)));
            cases.push(Case {
                label: format!("{name} at {rate} Hz"),
                values: actual.values,
                rate,
            });
        }
    }
    cases
}

fn burst_and_silence(tail: u64, seed: u64) -> (Vec<f32>, Vec<f32>) {
    let mut rng = Rng::new(seed);
    let total = BURST_FRAMES + tail.min(MAX_TAIL_FRAMES) as usize + 64;
    let mut left = vec![0.0; total];
    let mut right = vec![0.0; total];
    for frame in 0..BURST_FRAMES {
        left[frame] = rng.sample();
        right[frame] = rng.sample() * 0.5;
    }
    (left, right)
}

fn render_in_blocks(
    effect: &mut dyn StereoEffect,
    left: &[f32],
    right: &[f32],
    mut next_block: impl FnMut() -> usize,
) -> (Vec<f32>, Vec<f32>) {
    let (mut out_left, mut out_right) = (left.to_vec(), right.to_vec());
    let mut start = 0;
    while start < out_left.len() {
        let end = (start + next_block().max(1)).min(out_left.len());
        effect.process(&mut out_left[start..end], &mut out_right[start..end]);
        start = end;
    }
    (out_left, out_right)
}

fn first_difference(name: &str, expected: &[f32], actual: &[f32]) -> Result<(), String> {
    match expected
        .iter()
        .zip(actual)
        .position(|(a, b)| a.to_bits() != b.to_bits())
    {
        Some(frame) => Err(format!(
            "{name}: frame {frame} is {:e} (bits {:#x}), one-shot gives {:e} (bits {:#x})",
            actual[frame],
            actual[frame].to_bits(),
            expected[frame],
            expected[frame].to_bits()
        )),
        None => Ok(()),
    }
}

pub fn check_partitions(entry: &ModuleEntry, case: &Case, seed: u64) -> Result<(), String> {
    let tail = (entry.build)(&case.values, case.rate).tail_frames();
    let (left, right) = burst_and_silence(tail, seed);
    let total = left.len();
    let mut reference = (entry.build)(&case.values, case.rate);
    let (mut expected_left, mut expected_right) = (left.clone(), right.clone());
    reference.process(&mut expected_left, &mut expected_right);

    let mut rng = Rng::new(seed ^ 0x5151);
    let mut schemes: Vec<(String, Box<dyn FnMut() -> usize>)> = vec![
        ("1-frame blocks".to_owned(), Box::new(|| 1)),
        ("63-frame blocks".to_owned(), Box::new(|| 63)),
        ("480-frame blocks".to_owned(), Box::new(|| 480)),
        ("1024-frame blocks".to_owned(), Box::new(|| 1024)),
        (
            "split at the end of the burst".to_owned(),
            Box::new({
                let mut calls = 0;
                move || {
                    calls += 1;
                    if calls == 1 {
                        BURST_FRAMES
                    } else {
                        total
                    }
                }
            }),
        ),
        (
            "random blocks".to_owned(),
            Box::new(move || match rng.below(10) {
                0..=3 => 1,
                4..=6 => 2 + rng.below(16),
                7..=8 => 18 + rng.below(283),
                _ => 301 + rng.below(1700),
            }),
        ),
    ];
    for (name, next_block) in schemes.iter_mut() {
        let mut effect = (entry.build)(&case.values, case.rate);
        let (out_left, out_right) = render_in_blocks(effect.as_mut(), &left, &right, next_block);
        first_difference(&format!("{name}, left"), &expected_left, &out_left)?;
        first_difference(&format!("{name}, right"), &expected_right, &out_right)?;
    }
    Ok(())
}

pub fn check_defaults(entry: &ModuleEntry) -> Result<(), String> {
    let definitions = entry.parameters.definitions();
    let defaults: Vec<f32> = definitions
        .iter()
        .map(|definition| definition.spec().default_value())
        .collect();
    let empty = entry.actual_values(std::iter::empty());
    if empty.values != defaults || !empty.unknown.is_empty() {
        return Err(format!(
            "an empty map gives {:?} (unknown {:?}), the defaults are {defaults:?}",
            empty.values, empty.unknown
        ));
    }
    let mut stored = Vec::new();
    for definition in definitions {
        let normalized = definition.spec().default_normalized().value();
        let wide = f64::from(normalized);
        if (wide as f32).to_bits() != normalized.to_bits() {
            return Err(format!(
                "{}: the default {normalized:e} does not survive f64 -> f32",
                definition.id()
            ));
        }
        stored.push((definition.id().as_str(), wide));
    }
    let explicit = entry.actual_values(stored.iter().copied());
    if explicit.values != defaults {
        return Err(format!(
            "stored default_normalized values give {:?}, the defaults are {defaults:?}",
            explicit.values
        ));
    }
    for definition in definitions {
        let single = entry.actual_values([(
            definition.id().as_str(),
            f64::from(definition.spec().default_normalized().value()),
        )]);
        if single.values != defaults {
            return Err(format!(
                "{}: storing only its default gives {:?}",
                definition.id(),
                single.values
            ));
        }
    }
    for rate in RATES {
        let (left, right) = burst_and_silence(0, 99);
        let mut from_defaults = (entry.build)(&defaults, rate);
        let mut from_nothing = (entry.build)(&[], rate);
        let (a_left, a_right) = {
            let (mut l, mut r) = (left.clone(), right.clone());
            from_defaults.process(&mut l, &mut r);
            (l, r)
        };
        let (b_left, b_right) = {
            let (mut l, mut r) = (left.clone(), right.clone());
            from_nothing.process(&mut l, &mut r);
            (l, r)
        };
        first_difference("build(&[]) against build(defaults), left", &a_left, &b_left)?;
        first_difference(
            "build(&[]) against build(defaults), right",
            &a_right,
            &b_right,
        )?;
        if from_defaults.tail_frames() != from_nothing.tail_frames() {
            return Err(format!("build(&[]) reports another tail at {rate} Hz"));
        }
    }
    Ok(())
}

pub fn check_no_heap(entry: &ModuleEntry, case: &Case) -> Result<(), String> {
    if heap_events(|| drop(std::hint::black_box(vec![1u8; 64]))) == 0 {
        return Err("the counting allocator did not see an allocation".to_owned());
    }
    let mut effect = (entry.build)(&case.values, case.rate);
    let (mut left, mut right) = burst_and_silence(256, 7);
    let mut events = 0;
    for block in [1usize, 7, 64, 480, 4096] {
        let mut start = 0;
        while start < left.len().min(1500) {
            let end = (start + block).min(left.len());
            let (l, r) = (&mut left[start..end], &mut right[start..end]);
            events += heap_events(|| effect.process(l, r));
            start = end;
        }
    }
    events += heap_events(|| {
        std::hint::black_box(effect.tail_frames());
    });
    if events == 0 {
        Ok(())
    } else {
        Err(format!("{events} heap events while processing"))
    }
}

pub fn check_everything(entry: &ModuleEntry) -> Result<(), String> {
    check_defaults(entry)?;
    for (index, case) in cases(entry).iter().enumerate() {
        check_partitions(entry, case, 1000 + index as u64)
            .map_err(|message| format!("{}: {message}", case.label))?;
        check_no_heap(entry, case).map_err(|message| format!("{}: {message}", case.label))?;
    }
    Ok(())
}
