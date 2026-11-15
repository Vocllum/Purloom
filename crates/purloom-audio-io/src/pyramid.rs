use std::fmt;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::{Error, WavReader};

pub const LEAF_FRAMES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    pub min: f32,
    pub max: f32,
}

impl Peak {
    const EMPTY: Self = Self {
        min: f32::INFINITY,
        max: f32::NEG_INFINITY,
    };

    fn include(&mut self, sample: f32) {
        self.min = self.min.min(sample);
        self.max = self.max.max(sample);
    }

    fn merge(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WaveformPyramid {
    channels: u16,
    frames: u64,
    levels: Vec<Vec<Peak>>,
}

impl WaveformPyramid {
    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn level_count(&self) -> usize {
        self.levels.len()
    }

    /// Peaks of `level`, indexed `bucket * channels + channel`.
    pub fn level(&self, level: usize) -> &[Peak] {
        &self.levels[level]
    }

    pub fn bucket_frames(&self, level: usize) -> usize {
        LEAF_FRAMES << level
    }
}

#[derive(Debug)]
pub struct PyramidBuilder {
    channels: usize,
    frames: u64,
    leaves: Vec<Peak>,
    current: Vec<Peak>,
    current_frames: usize,
}

impl PyramidBuilder {
    pub fn new(channels: u16) -> Self {
        assert!(channels > 0, "a waveform needs at least one channel");
        Self {
            channels: usize::from(channels),
            frames: 0,
            leaves: Vec::new(),
            current: vec![Peak::EMPTY; usize::from(channels)],
            current_frames: 0,
        }
    }

    pub fn push(&mut self, interleaved: &[f32]) {
        assert_eq!(
            interleaved.len() % self.channels,
            0,
            "interleaved input must hold whole frames"
        );
        for frame in interleaved.chunks_exact(self.channels) {
            for (peak, &sample) in self.current.iter_mut().zip(frame) {
                peak.include(sample);
            }
            self.current_frames += 1;
            if self.current_frames == LEAF_FRAMES {
                self.flush_leaf();
            }
        }
        self.frames += (interleaved.len() / self.channels) as u64;
    }

    pub fn finish(mut self) -> WaveformPyramid {
        if self.current_frames > 0 {
            self.flush_leaf();
        }
        let mut levels = Vec::new();
        if !self.leaves.is_empty() {
            levels.push(self.leaves);
            while levels[levels.len() - 1].len() > self.channels {
                let below = &levels[levels.len() - 1];
                let mut above = Vec::with_capacity(below.len().div_ceil(2));
                for pair in below.chunks(2 * self.channels) {
                    let (left, right) = pair.split_at(self.channels);
                    for (channel, &peak) in left.iter().enumerate() {
                        above.push(right.get(channel).map_or(peak, |&other| peak.merge(other)));
                    }
                }
                levels.push(above);
            }
        }
        WaveformPyramid {
            channels: self.channels as u16,
            frames: self.frames,
            levels,
        }
    }

    fn flush_leaf(&mut self) {
        self.leaves.extend_from_slice(&self.current);
        self.current.fill(Peak::EMPTY);
        self.current_frames = 0;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PyramidError {
    Unreadable(String),
    Empty,
}

impl fmt::Display for PyramidError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(reason) => write!(formatter, "cannot read the audio file: {reason}"),
            Self::Empty => write!(formatter, "the audio file holds no frames"),
        }
    }
}

impl std::error::Error for PyramidError {}

pub fn build_pyramid(path: &Path) -> Result<WaveformPyramid, PyramidError> {
    let unreadable = |error: Error| PyramidError::Unreadable(error.to_string());
    let file = File::open(path).map_err(|error| unreadable(error.into()))?;
    let mut reader = WavReader::new(BufReader::new(file)).map_err(unreadable)?;
    let mut builder = PyramidBuilder::new(reader.spec().channels);
    reader
        .stream(|chunk| {
            builder.push(chunk);
            Ok(())
        })
        .map_err(unreadable)?;
    let pyramid = builder.finish();
    if pyramid.frames() == 0 {
        return Err(PyramidError::Empty);
    }
    Ok(pyramid)
}
