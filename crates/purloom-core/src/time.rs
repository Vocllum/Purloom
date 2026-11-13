use std::ops::{Add, Sub};

use crate::{Error, InvariantViolation, Result};

pub const PPQ: i64 = 960;
pub const MAX_TIME: i64 = 1 << 53;
pub const MAX_TEMPO_CHANGES: usize = 8_192;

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
}

impl Default for TempoMap {
    fn default() -> Self {
        Self::constant(Tempo::DEFAULT)
    }
}

impl TempoMap {
    pub fn constant(tempo: Tempo) -> Self {
        Self {
            segments: vec![TempoSegment { tick: 0, tempo }],
        }
    }

    /// Each change must start at a positive tick later than the previous change and not after `MAX_TIME`.
    pub fn new(initial: Tempo, changes: &[(Tick, Tempo)]) -> Result<Self> {
        if changes.len() > MAX_TEMPO_CHANGES {
            return Err(Error::InvariantViolation(
                InvariantViolation::TempoChangeCount,
            ));
        }
        let mut segments = vec![TempoSegment {
            tick: 0,
            tempo: initial,
        }];
        for &(tick, tempo) in changes {
            if tick.0 <= segments[segments.len() - 1].tick || tick.0 > MAX_TIME {
                return Err(Error::InvariantViolation(InvariantViolation::TempoMap));
            }
            segments.push(TempoSegment {
                tick: tick.0,
                tempo,
            });
        }
        Ok(Self { segments })
    }

    pub fn changes(&self) -> impl Iterator<Item = (Tick, Tempo)> + '_ {
        self.segments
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
            let frame = segments
                .last()
                .map_or(0, |previous| previous.frame_at(segment.tick, rate));
            segments.push(RateSegment {
                tick: segment.tick,
                frame,
                tempo: segment.tempo,
            });
        }
        Ok(RateMap { rate, segments })
    }
}

/// A tempo map bound to one sample rate; `frame_at` and `tick_at` floor, `ceil_tick_at` rounds up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateMap {
    rate: u32,
    segments: Vec<RateSegment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RateSegment {
    tick: i64,
    frame: i128,
    tempo: Tempo,
}

impl RateMap {
    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn frame_at(&self, tick: Tick) -> i64 {
        saturate(self.frame_at_wide(tick.0))
    }

    pub fn tick_at(&self, frame: i64) -> Tick {
        let segment = self.segment_containing_frame(i128::from(frame));
        Tick(saturate(segment.tick_at(
            i128::from(frame),
            self.rate,
            false,
        )))
    }

    /// The first tick whose position is at or after `frame`.
    pub fn ceil_tick_at(&self, frame: i64) -> Tick {
        Tick(saturate(self.ceil_tick_at_wide(i128::from(frame))))
    }

    pub(crate) fn frame_at_wide(&self, tick: i64) -> i128 {
        let next = self
            .segments
            .partition_point(|segment| segment.tick <= tick);
        self.segments[next.saturating_sub(1)].frame_at(tick, self.rate)
    }

    pub(crate) fn ceil_tick_at_wide(&self, frame: i128) -> i128 {
        self.segment_containing_frame(frame)
            .tick_at(frame, self.rate, true)
    }

    fn segment_containing_frame(&self, frame: i128) -> &RateSegment {
        let next = self
            .segments
            .partition_point(|segment| segment.frame <= frame);
        &self.segments[next.saturating_sub(1)]
    }
}

impl RateSegment {
    fn frame_at(&self, tick: i64, rate: u32) -> i128 {
        let elapsed = i128::from(tick) - i128::from(self.tick);
        let numerator = elapsed * 60_000 * i128::from(rate);
        let denominator = i128::from(self.tempo.0) * i128::from(PPQ);
        self.frame + numerator.div_euclid(denominator)
    }

    fn tick_at(&self, frame: i128, rate: u32, round_up: bool) -> i128 {
        let elapsed = frame - self.frame;
        let numerator = elapsed * i128::from(self.tempo.0) * i128::from(PPQ);
        let denominator = 60_000 * i128::from(rate);
        let elapsed_ticks = if round_up {
            -(-numerator).div_euclid(denominator)
        } else {
            numerator.div_euclid(denominator)
        };
        i128::from(self.tick) + elapsed_ticks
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
