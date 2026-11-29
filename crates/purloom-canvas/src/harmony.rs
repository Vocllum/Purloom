use crate::CanvasError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scale {
    Major,
    NaturalMinor,
    Dorian,
    Lydian,
    Mixolydian,
    MajorPentatonic,
    MinorPentatonic,
}

impl Scale {
    pub const ALL: [Self; 7] = [
        Self::Major,
        Self::NaturalMinor,
        Self::Dorian,
        Self::Lydian,
        Self::Mixolydian,
        Self::MajorPentatonic,
        Self::MinorPentatonic,
    ];

    pub fn intervals(self) -> &'static [i32] {
        match self {
            Self::Major => &[0, 2, 4, 5, 7, 9, 11],
            Self::NaturalMinor => &[0, 2, 3, 5, 7, 8, 10],
            Self::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Self::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            Self::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            Self::MajorPentatonic => &[0, 2, 4, 7, 9],
            Self::MinorPentatonic => &[0, 3, 5, 7, 10],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Harmony {
    root: u8,
    scale: Scale,
}

impl Harmony {
    pub fn new(root: u8, scale: Scale) -> Result<Self, CanvasError> {
        if root >= 12 {
            return Err(CanvasError::PitchClass);
        }
        Ok(Self { root, scale })
    }

    pub fn root(self) -> u8 {
        self.root
    }

    pub fn scale(self) -> Scale {
        self.scale
    }

    pub fn contains(self, pitch: u8) -> bool {
        let class = (i32::from(pitch) - i32::from(self.root)).rem_euclid(12);
        self.scale.intervals().contains(&class)
    }

    /// Degree of the highest scale tone at or below `pitch`; degree 0 is the root's lowest MIDI pitch.
    pub fn degree_at_or_below(self, pitch: i32) -> i32 {
        let intervals = self.scale.intervals();
        let relative = i64::from(pitch) - i64::from(self.root);
        let class = relative.rem_euclid(12) as i32;
        let index = intervals.partition_point(|&interval| interval <= class) - 1;
        let degree = relative.div_euclid(12) * intervals.len() as i64 + index as i64;
        degree.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }

    pub fn pitch_of_degree(self, degree: i32) -> i32 {
        let intervals = self.scale.intervals();
        let count = intervals.len() as i64;
        let degree = i64::from(degree);
        let pitch = i64::from(self.root)
            + degree.div_euclid(count) * 12
            + i64::from(intervals[degree.rem_euclid(count) as usize]);
        pitch.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }

    /// Nearest scale tone within MIDI range; ties round up and non-finite input starts from middle C.
    pub fn snap(self, pitch: f32) -> u8 {
        let pitch = if pitch.is_finite() {
            pitch.clamp(-24.0, 151.0)
        } else {
            60.0
        };
        let below = self.degree_at_or_below(pitch.floor() as i32);
        let low = self.pitch_of_degree(below) as f32;
        let high = self.pitch_of_degree(below + 1) as f32;
        let mut degree = if pitch - low < high - pitch {
            below
        } else {
            below + 1
        };
        while self.pitch_of_degree(degree) > 127 {
            degree -= 1;
        }
        while self.pitch_of_degree(degree) < 0 {
            degree += 1;
        }
        self.pitch_of_degree(degree) as u8
    }

    /// Stacks scale thirds upward from the scale degree at or below `root`.
    pub fn chord(self, root: u8, voices: u8) -> Vec<u8> {
        let degree = self.degree_at_or_below(i32::from(root));
        (0..i32::from(voices))
            .map(|voice| self.pitch_of_degree(degree + 2 * voice))
            .filter(|pitch| (0..=127).contains(pitch))
            .map(|pitch| pitch as u8)
            .collect()
    }
}
