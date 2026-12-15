use std::ops::{Add, Sub};

use crate::{Error, InvariantViolation, Result};

pub const PPQ: i64 = 960;
pub const MAX_TIME: i64 = 1 << 53;
pub const MAX_TEMPO_CHANGES: usize = 8_192;

const FRACTION_BITS: u32 = 96;
const FRACTION_MASK: u128 = (1 << FRACTION_BITS) - 1;
const GUARD: u128 = 1 << 64;
const HALF_BITS: u32 = 48;
const HALF_MASK: u128 = (1 << HALF_BITS) - 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tick(pub i64);

impl Tick {
    pub const ZERO: Self = Self(0);

    pub const fn from_beats(beats: i64) -> Self {
        Self(beats * PPQ)
    }

    /// Rounds to the nearest multiple of a positive `grid`; ties round up.
    pub fn snap(self, grid: Tick) -> Self {
        assert!(grid.0 > 0, "snap grid must be positive");
        Self((self.0 + grid.0 / 2).div_euclid(grid.0) * grid.0)
    }

    pub fn floor_to(self, grid: Tick) -> Self {
        assert!(grid.0 > 0, "floor grid must be positive");
        Self(self.0.div_euclid(grid.0) * grid.0)
    }
}

impl Add for Tick {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0)
    }
}

impl Sub for Tick {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tempo(u32);

impl Tempo {
    pub const DEFAULT: Self = Self(120_000);
    pub const MIN_MILLI_BPM: u32 = 10_000;
    pub const MAX_MILLI_BPM: u32 = 999_000;

    pub fn from_milli_bpm(milli_bpm: u32) -> Result<Self> {
        if (Self::MIN_MILLI_BPM..=Self::MAX_MILLI_BPM).contains(&milli_bpm) {
            Ok(Self(milli_bpm))
        } else {
            Err(Error::InvariantViolation(InvariantViolation::Tempo))
        }
    }

    pub fn from_bpm(bpm: u32) -> Result<Self> {
        Self::from_milli_bpm(bpm.saturating_mul(1_000))
    }

    pub fn milli_bpm(self) -> u32 {
        self.0
    }

    pub fn bpm(self) -> f64 {
        f64::from(self.0) / 1_000.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Meter {
    numerator: u8,
    denominator: u8,
}

impl Meter {
    pub const COMMON: Self = Self {
        numerator: 4,
        denominator: 4,
    };

    pub fn new(numerator: u8, denominator: u8) -> Result<Self> {
        if numerator == 0 || !matches!(denominator, 1 | 2 | 4 | 8 | 16 | 32) {
            return Err(Error::InvariantViolation(InvariantViolation::Meter));
        }
        Ok(Self {
            numerator,
            denominator,
        })
    }

    pub fn numerator(self) -> u8 {
        self.numerator
    }

    pub fn denominator(self) -> u8 {
        self.denominator
    }

    pub fn beat(self) -> Tick {
        Tick(PPQ * 4 / i64::from(self.denominator))
    }

    pub fn bar(self) -> Tick {
        Tick(self.beat().0 * i64::from(self.numerator))
    }
}

/// Piecewise-constant tempo without a sample rate; see [`RateMap`] for conversions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TempoMap {
    segments: Vec<TempoSegment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TempoSegment {
    tick: i64,
    tempo: Tempo,
    step: u128,
}

impl TempoSegment {
    fn new(tick: i64, tempo: Tempo) -> Self {
        Self {
            tick,
            tempo,
            step: (125_u128 << FRACTION_BITS).div_ceil(2 * u128::from(tempo.0)),
        }
    }
}

impl Default for TempoMap {
    fn default() -> Self {
        Self::constant(Tempo::DEFAULT)
    }
}

impl TempoMap {
    pub fn constant(tempo: Tempo) -> Self {
        Self {
            segments: vec![TempoSegment::new(0, tempo)],
        }
    }

    /// Each change must start at a positive tick later than the previous change and not after `MAX_TIME`.
    pub fn new(initial: Tempo, changes: &[(Tick, Tempo)]) -> Result<Self> {
        if changes.len() > MAX_TEMPO_CHANGES {
            return Err(Error::InvariantViolation(
                InvariantViolation::TempoChangeCount,
            ));
        }
        let mut segments = vec![TempoSegment::new(0, initial)];
        for &(tick, tempo) in changes {
            if tick.0 <= segments[segments.len() - 1].tick || tick.0 > MAX_TIME {
                return Err(Error::InvariantViolation(InvariantViolation::TempoMap));
            }
            segments.push(TempoSegment::new(tick.0, tempo));
        }
        Ok(Self { segments })
    }

    pub fn changes(&self) -> impl Iterator<Item = (Tick, Tempo)> + '_ {
        self.segments
            .iter()
            .map(|segment| (Tick(segment.tick), segment.tempo))
    }

    /// Whether the tempo stays unchanged over the half-open interval [start, end).
    pub fn is_constant_between(&self, start: Tick, end: Tick) -> bool {
        let initial = self.tempo_at(start);
        self.changes_between(start, end)
            .all(|(_, tempo)| tempo == initial)
    }

    pub fn changes_between(
        &self,
        start: Tick,
        end: Tick,
    ) -> impl Iterator<Item = (Tick, Tempo)> + '_ {
        let first = self
            .segments
            .partition_point(|segment| segment.tick <= start.0);
        let last = self
            .segments
            .partition_point(|segment| segment.tick < end.0)
            .max(first);
        self.segments[first..last]
            .iter()
            .map(|segment| (Tick(segment.tick), segment.tempo))
    }

    pub fn tempo_at(&self, tick: Tick) -> Tempo {
        let next = self
            .segments
            .partition_point(|segment| segment.tick <= tick.0);
        self.segments[next.saturating_sub(1)].tempo
    }

    pub fn at_rate(&self, rate: u32) -> Result<RateMap> {
        if rate == 0 {
            return Err(Error::InvariantViolation(InvariantViolation::SampleRate));
        }
        let mut segments: Vec<RateSegment> = Vec::with_capacity(self.segments.len());
        for segment in &self.segments {
            let start = segments
                .last()
                .map_or(Seconds::ZERO, |previous| previous.seconds_at(segment.tick));
            segments.push(RateSegment {
                tick: segment.tick,
                step: segment.step,
                start,
            });
        }
        Ok(RateMap { rate, segments })
    }
}

/// A tempo map bound to one sample rate; `tick_at` and `ceil_tick_at` invert `frame_at`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateMap {
    rate: u32,
    segments: Vec<RateSegment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RateSegment {
    tick: i64,
    step: u128,
    start: Seconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seconds {
    whole: i64,
    fraction: u128,
}

impl Seconds {
    const ZERO: Self = Self {
        whole: 0,
        fraction: 0,
    };

    fn of_ticks(ticks: i64, step: u128) -> Self {
        let count = u128::from(ticks.unsigned_abs());
        let high = count * (step >> HALF_BITS);
        let rest = ((high & HALF_MASK) << HALF_BITS) + count * (step & HALF_MASK);
        let whole = ((high >> HALF_BITS) + (rest >> FRACTION_BITS)) as i64;
        let fraction = rest & FRACTION_MASK;
        match (ticks >= 0, fraction) {
            (true, _) => Self { whole, fraction },
            (false, 0) => Self {
                whole: -whole,
                fraction,
            },
            (false, _) => Self {
                whole: -whole - 1,
                fraction: (1 << FRACTION_BITS) - fraction,
            },
        }
    }

    fn plus(self, other: Self) -> Self {
        let fraction = self.fraction + other.fraction;
        Self {
            whole: self.whole + other.whole + (fraction >> FRACTION_BITS) as i64,
            fraction: fraction & FRACTION_MASK,
        }
    }

    fn frames(self, rate: u32) -> i128 {
        let rate = u128::from(rate);
        i128::from(self.whole) * rate as i128
            + ((self.fraction * rate + GUARD) >> FRACTION_BITS) as i128
    }
}

impl RateMap {
    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn frame_at(&self, tick: Tick) -> i64 {
        saturate(self.frame_at_wide(tick.0))
    }

    /// The last tick whose frame is at or before `frame`.
    pub fn tick_at(&self, frame: i64) -> Tick {
        if frame == i64::MAX {
            return Tick(i64::MAX);
        }
        Tick(saturate(self.ceil_tick_at_wide(i128::from(frame) + 1) - 1))
    }

    /// The first tick whose frame is at or after `frame`.
    pub fn ceil_tick_at(&self, frame: i64) -> Tick {
        if frame == i64::MIN {
            return Tick(i64::MIN);
        }
        Tick(saturate(self.ceil_tick_at_wide(i128::from(frame))))
    }

    pub fn frame_at_wide(&self, tick: i64) -> i128 {
        let next = self
            .segments
            .partition_point(|segment| segment.tick <= tick);
        self.segments[next.saturating_sub(1)].frame_at(tick, self.rate)
    }

    pub fn ceil_tick_at_wide(&self, frame: i128) -> i128 {
        let before = self
            .segments
            .partition_point(|segment| segment.start.frames(self.rate) < frame);
        let segment = &self.segments[before.saturating_sub(1)];
        let mut low = if before == 0 {
            i128::from(i64::MIN)
        } else {
            i128::from(segment.tick)
        };
        let mut high = self
            .segments
            .get(before)
            .map_or(i128::from(i64::MAX), |next| i128::from(next.tick));
        let reaches = |tick: i128| segment.frame_at(tick as i64, self.rate) >= frame;
        if !reaches(high) {
            return high + 1;
        }
        while low < high {
            let middle = low + (high - low) / 2;
            if reaches(middle) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        low
    }
}

impl RateSegment {
    fn seconds_at(&self, tick: i64) -> Seconds {
        self.start
            .plus(Seconds::of_ticks(tick - self.tick, self.step))
    }

    fn frame_at(&self, tick: i64, rate: u32) -> i128 {
        self.seconds_at(tick).frames(rate)
    }
}

fn saturate(value: i128) -> i64 {
    i64::try_from(value).unwrap_or(if value < 0 { i64::MIN } else { i64::MAX })
}

/// Meter changes; the first entry sits at tick 0 and later entries strictly increase up to `MAX_TIME`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeterMap {
    entries: Vec<(Tick, Meter)>,
}

impl Default for MeterMap {
    fn default() -> Self {
        Self::constant(Meter::COMMON)
    }
}

impl MeterMap {
    pub fn constant(meter: Meter) -> Self {
        Self {
            entries: vec![(Tick::ZERO, meter)],
        }
    }

    pub fn new(entries: &[(Tick, Meter)]) -> Result<Self> {
        let valid = entries.first().is_some_and(|first| first.0 == Tick::ZERO)
            && entries.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && entries.iter().all(|entry| entry.0 .0 <= MAX_TIME);
        if valid {
            Ok(Self {
                entries: entries.to_vec(),
            })
        } else {
            Err(Error::InvariantViolation(InvariantViolation::MeterMap))
        }
    }

    pub fn entries(&self) -> &[(Tick, Meter)] {
        &self.entries
    }

    pub fn meter_at(&self, tick: Tick) -> Meter {
        let next = self.entries.partition_point(|entry| entry.0 <= tick);
        self.entries[next.saturating_sub(1)].1
    }
}
