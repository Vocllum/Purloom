#![allow(dead_code)]

use std::cmp::Ordering;

use purloom_core::{RateMap, Tempo, TempoMap, Tick};

pub const RATES: [u32; 8] = [
    8_000, 22_050, 44_100, 48_000, 88_200, 96_000, 192_000, 384_000,
];

pub const AWKWARD_TEMPOS: [u32; 6] = [98_466, 140_000, 10_000, 999_000, 120_000, 133_333];

pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    pub fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Big(Vec<u64>);

impl Big {
    pub fn new(value: u64) -> Self {
        Self(vec![value])
    }

    pub fn from_u128(value: u128) -> Self {
        Self(vec![value as u64, (value >> 64) as u64]).trimmed()
    }

    fn trimmed(mut self) -> Self {
        while self.0.len() > 1 && self.0[self.0.len() - 1] == 0 {
            self.0.pop();
        }
        self
    }

    pub fn mul(&self, factor: u64) -> Self {
        let mut carry = 0_u128;
        let mut limbs = Vec::with_capacity(self.0.len() + 1);
        for &limb in &self.0 {
            let product = u128::from(limb) * u128::from(factor) + carry;
            limbs.push(product as u64);
            carry = product >> 64;
        }
        limbs.push(carry as u64);
        Self(limbs).trimmed()
    }

    pub fn shifted(&self, bits: u32) -> Self {
        let mut value = self.clone();
        for _ in 0..bits / 32 {
            value = value.mul(1 << 32);
        }
        value.mul(1 << (bits % 32))
    }

    pub fn add(&self, other: &Self) -> Self {
        let mut carry = 0_u128;
        let mut limbs = Vec::new();
        for index in 0..self.0.len().max(other.0.len()) {
            let sum = u128::from(self.0.get(index).copied().unwrap_or(0))
                + u128::from(other.0.get(index).copied().unwrap_or(0))
                + carry;
            limbs.push(sum as u64);
            carry = sum >> 64;
        }
        limbs.push(carry as u64);
        Self(limbs).trimmed()
    }
}

impl Ord for Big {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }
}

impl PartialOrd for Big {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub type Segments = Vec<(i64, u32)>;

pub fn tempo(milli_bpm: u32) -> Tempo {
    Tempo::from_milli_bpm(milli_bpm).unwrap()
}

pub fn tempo_map(segments: &[(i64, u32)]) -> TempoMap {
    let changes: Vec<_> = segments[1..]
        .iter()
        .map(|&(tick, milli_bpm)| (Tick(tick), tempo(milli_bpm)))
        .collect();
    TempoMap::new(tempo(segments[0].1), &changes).unwrap()
}

pub fn rate_map(segments: &[(i64, u32)], rate: u32) -> RateMap {
    tempo_map(segments).at_rate(rate).unwrap()
}

pub fn exact_position(segments: &[(i64, u32)], rate: u32, tick: i64) -> (Big, Big) {
    let mut numerator = Big::new(0);
    let mut denominator = Big::new(1);
    for (index, &(start, milli_bpm)) in segments.iter().enumerate() {
        let end = segments
            .get(index + 1)
            .map_or(tick, |next| next.0.min(tick));
        let term = denominator
            .mul((end - start).max(0) as u64)
            .mul(125)
            .mul(u64::from(rate));
        let divisor = 2 * u64::from(milli_bpm);
        numerator = numerator.mul(divisor).add(&term);
        denominator = denominator.mul(divisor);
    }
    (numerator, denominator)
}

pub fn assert_within_bound_of_exact(segments: &[(i64, u32)], rate: u32, tick: i64, frame: i64) {
    let (numerator, denominator) = exact_position(segments, rate, tick);
    let context = format!("rate {rate}, tick {tick}, frame {frame}, segments {segments:?}");
    let slack = denominator.mul(tick as u64).mul(u64::from(rate));
    let guarded = numerator.shifted(96).add(&denominator.shifted(64));
    let lower = denominator.mul(frame as u64).shifted(96);
    assert!(
        guarded.add(&slack) >= lower,
        "frame above E + 2^-32 + tick * rate * 2^-96: {context}"
    );
    if frame < i64::MAX {
        let upper = denominator.mul(frame as u64 + 1).shifted(96);
        assert!(
            guarded < upper,
            "frame at or below E - 1 + 2^-32: {context}"
        );
    }
}

pub fn assert_negative_within_bound_of_exact(milli_bpm: u32, rate: u32, ticks: i64, frame: i64) {
    let (numerator, denominator) = exact_position(&[(0, milli_bpm)], rate, ticks);
    let context = format!("rate {rate}, tick -{ticks}, frame {frame}, {milli_bpm} mBPM");
    let slack = denominator.mul(ticks as u64).mul(u64::from(rate));
    let magnitude = denominator.mul(frame.unsigned_abs()).shifted(96);
    let guard = denominator.shifted(64);
    let position = numerator.shifted(96);
    assert!(position <= magnitude.add(&guard), "{context}");
    let above = position.add(&denominator.shifted(96)).add(&slack);
    assert!(magnitude.add(&guard) < above, "{context}");
}

pub fn random_tempo(random: &mut SplitMix64) -> u32 {
    if random.below(6) == 0 {
        AWKWARD_TEMPOS[random.below(6) as usize]
    } else {
        10_000 + random.below(989_001) as u32
    }
}

pub fn random_rate(random: &mut SplitMix64) -> u32 {
    if random.below(2) == 0 {
        RATES[random.below(8) as usize]
    } else {
        8_000 + random.below(376_001) as u32
    }
}

pub fn random_segments(random: &mut SplitMix64) -> Segments {
    let count = 1 + random.below(40);
    let span = [48, 5_000, 1 << 20, 1 << 40][random.below(4) as usize];
    let mut ticks: Vec<i64> = (1..count).map(|_| 1 + random.below(span) as i64).collect();
    ticks.sort_unstable();
    ticks.dedup();
    let mut segments = vec![(0, random_tempo(random))];
    for tick in ticks {
        segments.push((tick, random_tempo(random)));
    }
    segments
}

pub fn query_ticks(random: &mut SplitMix64, segments: &[(i64, u32)]) -> Vec<i64> {
    let last = segments[segments.len() - 1].0 as u64;
    let mut ticks = vec![0, 1];
    for &(tick, _) in segments {
        ticks.extend([tick - 1, tick, tick + 1]);
    }
    for _ in 0..12 {
        ticks.push(random.below(last + (1 << 20)) as i64);
    }
    ticks.retain(|&tick| tick >= 0);
    ticks
}

pub fn assert_inverses(map: &RateMap, frame: i64) {
    let context = format!("frame {frame} at {} Hz", map.rate());
    let floor = map.tick_at(frame);
    if map.frame_at(Tick(i64::MIN)) > frame {
        assert_eq!(floor, Tick(i64::MIN), "{context}");
    } else {
        assert!(map.frame_at(floor) <= frame, "floor above: {context}");
        assert!(
            floor.0 == i64::MAX || map.frame_at(Tick(floor.0 + 1)) > frame,
            "floor not the largest: {context}"
        );
    }
    let ceil = map.ceil_tick_at(frame);
    if map.frame_at(Tick(i64::MAX)) < frame {
        assert_eq!(ceil, Tick(i64::MAX), "{context}");
    } else {
        assert!(map.frame_at(ceil) >= frame, "ceil below: {context}");
        assert!(
            ceil.0 == i64::MIN || map.frame_at(Tick(ceil.0 - 1)) < frame,
            "ceil not the first: {context}"
        );
    }
}

pub fn assert_is_q96_floor(segments: &[(i64, u32)], rate: u32, tick: i64, frame: i64) {
    let mut seconds = Big::new(0);
    for (index, &(start, milli_bpm)) in segments.iter().enumerate() {
        let end = segments
            .get(index + 1)
            .map_or(tick, |next| next.0.min(tick));
        let step = Big::from_u128(q96_step(milli_bpm));
        seconds = seconds.add(&step.mul((end - start).max(0) as u64));
    }
    let scaled = seconds.mul(u64::from(rate)).add(&Big::new(1).shifted(64));
    let context = format!("rate {rate}, tick {tick}, frame {frame}, segments {segments:?}");
    let floor = Big::new(frame as u64).shifted(96);
    assert!(floor <= scaled, "frame above the Q96 floor: {context}");
    if frame < i64::MAX {
        let next = Big::new(frame as u64 + 1).shifted(96);
        assert!(scaled < next, "frame below the Q96 floor: {context}");
    }
}

pub fn assert_is_negative_q96_floor(milli_bpm: u32, rate: u32, ticks: i64, frame: i64) {
    let product = Big::from_u128(q96_step(milli_bpm))
        .mul(ticks as u64)
        .mul(u64::from(rate));
    let guard = Big::new(1).shifted(64);
    let context = format!("rate {rate}, tick -{ticks}, frame {frame}, {milli_bpm} mBPM");
    let magnitude = frame.unsigned_abs();
    assert!(
        product <= guard.add(&Big::new(magnitude).shifted(96)),
        "{context}"
    );
    if magnitude > 0 {
        let below = guard.add(&Big::new(magnitude - 1).shifted(96));
        assert!(product > below, "{context}");
    }
}

pub fn q96_step(milli_bpm: u32) -> u128 {
    (125_u128 << 96).div_ceil(2 * u128::from(milli_bpm))
}
