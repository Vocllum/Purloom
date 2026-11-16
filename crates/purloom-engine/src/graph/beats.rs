#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeatSegment {
    pub frame: i64,
    pub beats: f64,
    pub per_frame: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BeatMap(Box<[BeatSegment]>);

impl BeatMap {
    /// Segments are ordered by start frame; an empty map is 0 beats everywhere.
    pub fn new(mut segments: Vec<BeatSegment>) -> Self {
        segments.sort_by_key(|segment| segment.frame);
        Self(segments.into_boxed_slice())
    }

    /// Frames before the first segment extend it backwards; a result that is not finite is 0.
    pub fn at(&self, frame: i64) -> f64 {
        let index = self.0.partition_point(|segment| segment.frame <= frame);
        let Some(segment) = self.0.get(index.saturating_sub(1)) else {
            return 0.0;
        };
        let beats = segment.beats + (frame as f64 - segment.frame as f64) * segment.per_frame;
        if beats.is_finite() {
            beats
        } else {
            0.0
        }
    }
}
