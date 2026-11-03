use std::ops::{Add, Sub};

use crate::{Error, InvariantViolation, Result};

pub const PPQ: i64 = 960;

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

/// Piecewise-constant tempo; every conversion floors to the containing tick or frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TempoMap {
    sample_rate: u32,
    segments: Vec<Segment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Segment {
    tick: i64,
    frame: i64,
    tempo: Tempo,
}

impl TempoMap {
    pub fn constant(sample_rate: u32, tempo: Tempo) -> Result<Self> {
        Self::new(sample_rate, tempo, &[])
    }

    /// Each change must start at a positive tick later than the previous change.
    pub fn new(sample_rate: u32, initial: Tempo, changes: &[(Tick, Tempo)]) -> Result<Self> {
        if sample_rate == 0 {
            return Err(Error::InvariantViolation(InvariantViolation::SampleRate));
        }
        let mut segments = vec![Segment {
            tick: 0,
            frame: 0,
            tempo: initial,
        }];
        for &(tick, tempo) in changes {
            let previous = segments[segments.len() - 1];
            if tick.0 <= previous.tick {
                return Err(Error::InvariantViolation(InvariantViolation::TempoMap));
            }
            segments.push(Segment {
                tick: tick.0,
                frame: previous.frame_at(tick.0, sample_rate),
                tempo,
            });
        }
        Ok(Self {
            sample_rate,
            segments,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn changes(&self) -> impl Iterator<Item = (Tick, Tempo)> + '_ {
        self.segments
            .iter()
            .map(|segment| (Tick(segment.tick), segment.tempo))
    }

    pub fn tempo_at(&self, tick: Tick) -> Tempo {
        self.segment_containing_tick(tick.0).tempo
    }

    pub fn frame_at(&self, tick: Tick) -> i64 {
        self.segment_containing_tick(tick.0)
            .frame_at(tick.0, self.sample_rate)
    }

    pub fn tick_at(&self, frame: i64) -> Tick {
        Tick(
            self.segment_containing_frame(frame)
                .tick_at(frame, self.sample_rate),
        )
    }

    fn segment_containing_tick(&self, tick: i64) -> &Segment {
        let next = self
            .segments
            .partition_point(|segment| segment.tick <= tick);
        &self.segments[next.saturating_sub(1)]
    }

    fn segment_containing_frame(&self, frame: i64) -> &Segment {
        let next = self
            .segments
            .partition_point(|segment| segment.frame <= frame);
        &self.segments[next.saturating_sub(1)]
    }
}

impl Segment {
    fn frame_at(&self, tick: i64, sample_rate: u32) -> i64 {
        let elapsed = i128::from(tick) - i128::from(self.tick);
        let numerator = elapsed * 60_000 * i128::from(sample_rate);
        let denominator = i128::from(self.tempo.0) * i128::from(PPQ);
        saturate(i128::from(self.frame) + numerator.div_euclid(denominator))
    }

    fn tick_at(&self, frame: i64, sample_rate: u32) -> i64 {
        let elapsed = i128::from(frame) - i128::from(self.frame);
        let numerator = elapsed * i128::from(self.tempo.0) * i128::from(PPQ);
        let denominator = 60_000 * i128::from(sample_rate);
        saturate(i128::from(self.tick) + numerator.div_euclid(denominator))
    }
}

fn saturate(value: i128) -> i64 {
    i64::try_from(value).unwrap_or(if value < 0 { i64::MIN } else { i64::MAX })
}
