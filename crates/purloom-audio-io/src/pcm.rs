use std::fmt;

#[derive(Clone, PartialEq)]
pub struct Pcm {
    pub channels: u8,
    pub frames: u64,
    pub samples: Box<[f32]>,
}

impl Pcm {
    /// `None` unless `channels` is 1 or 2 and `samples` holds whole interleaved frames.
    pub fn new(channels: u8, samples: Box<[f32]>) -> Option<Self> {
        if !matches!(channels, 1 | 2) || samples.len() % usize::from(channels) != 0 {
            return None;
        }
        let frames = (samples.len() / usize::from(channels)) as u64;
        Some(Self {
            channels,
            frames,
            samples,
        })
    }

    pub fn available_frames(&self) -> u64 {
        match self.channels {
            1 | 2 => self
                .frames
                .min((self.samples.len() / usize::from(self.channels)) as u64),
            _ => 0,
        }
    }
}

impl fmt::Debug for Pcm {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Pcm")
            .field("channels", &self.channels)
            .field("frames", &self.frames)
            .finish_non_exhaustive()
    }
}
