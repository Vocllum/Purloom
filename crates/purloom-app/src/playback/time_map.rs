use std::ops::Range;

use purloom_core::{LoopRange, RateMap, TempoMap, Tick, PPQ};
use purloom_engine::MAX_PLAN_FRAMES;

#[allow(dead_code)]
pub(crate) const GRAPH_PERIOD_FRAMES: usize = 32;

const FRACTION_BITS: u32 = 96;
const FRACTION_MASK: u128 = (1 << FRACTION_BITS) - 1;
const GUARD: u128 = 1 << 64;
const HALF_BITS: u32 = 48;
const HALF_MASK: u128 = (1 << HALF_BITS) - 1;
const PPQ_F64: f64 = PPQ as f64;
const TWO_POW_NEG_96: f64 = 1.0_f64 / ((1_u128 << FRACTION_BITS) as f64);

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimeDiscontinuity {
    Start,
    Seek {
        from_frame: i64,
        to_frame: i64,
    },
    LoopWrap {
        loop_start_frame: i64,
        loop_end_frame: i64,
    },
    TempoStep {
        new_milli_bpm: u32,
    },
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlockTimeSlice {
    pub(crate) song_start_frame: i64,
    pub(crate) song_end_frame: i64,
    pub(crate) work_beats_start: f64,
    pub(crate) work_beats_per_frame: f64,
    pub(crate) song_beats_start: f64,
    pub(crate) song_beats_per_frame: f64,
    pub(crate) discontinuity: Option<TimeDiscontinuity>,
}

#[allow(dead_code)]
impl BlockTimeSlice {
    pub(crate) fn len_frames(&self) -> usize {
        (self.song_end_frame - self.song_start_frame).max(0) as usize
    }

    pub(crate) fn work_beats_end(&self) -> f64 {
        self.work_beats_at(self.len_frames())
    }

    pub(crate) fn song_beats_end(&self) -> f64 {
        self.song_beats_at(self.len_frames())
    }

    pub(crate) fn work_beats_at(&self, frame_offset: usize) -> f64 {
        self.work_beats_start + frame_offset as f64 * self.work_beats_per_frame
    }

    pub(crate) fn song_beats_at(&self, frame_offset: usize) -> f64 {
        self.song_beats_start + frame_offset as f64 * self.song_beats_per_frame
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TimedSlice {
    pub(crate) frames: usize,
    pub(crate) slice: BlockTimeSlice,
}

#[allow(dead_code)]
impl TimedSlice {
    pub(crate) fn work_beats_end(&self) -> f64 {
        self.slice.work_beats_at(self.frames)
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TimeCursor {
    pub(crate) song_frame: i64,
    pub(crate) work_beats: f64,
    pub(crate) playing: bool,
    pub(crate) pending_discontinuity: Option<TimeDiscontinuity>,
}

#[allow(dead_code)]
impl TimeCursor {
    pub(crate) fn stopped_at(song_frame: i64) -> Self {
        Self {
            song_frame,
            work_beats: 0.0,
            playing: false,
            pending_discontinuity: None,
        }
    }

    pub(crate) fn start_at(song_frame: i64) -> Self {
        Self {
            song_frame,
            work_beats: 0.0,
            playing: true,
            pending_discontinuity: Some(TimeDiscontinuity::Start),
        }
    }

    pub(crate) fn seek_to(&mut self, to_frame: i64) {
        let from_frame = match self.pending_discontinuity {
            Some(TimeDiscontinuity::Seek { from_frame, .. }) => from_frame,
            _ => self.song_frame,
        };
        self.song_frame = to_frame;
        self.pending_discontinuity = Some(TimeDiscontinuity::Seek {
            from_frame,
            to_frame,
        });
    }

    pub(crate) fn set_playing(&mut self, playing: bool) {
        if !self.playing && playing {
            if !matches!(
                self.pending_discontinuity,
                Some(TimeDiscontinuity::Seek { .. })
            ) {
                self.pending_discontinuity = Some(TimeDiscontinuity::Start);
            }
        } else if self.playing
            && !playing
            && matches!(self.pending_discontinuity, Some(TimeDiscontinuity::Start))
        {
            self.pending_discontinuity = None;
        }
        self.playing = playing;
    }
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

    fn exact_frames_q96(self, rate: u32) -> (i128, u128) {
        let rate_u128 = u128::from(rate);
        let prod_frac = self.fraction * rate_u128;
        let exact_int =
            i128::from(self.whole) * i128::from(rate) + (prod_frac >> FRACTION_BITS) as i128;
        let mut rem_q96 = prod_frac & FRACTION_MASK;
        if rem_q96 <= GUARD {
            rem_q96 = 0;
        }
        (exact_int, rem_q96)
    }
}

fn step_for_milli_bpm(milli_bpm: u32) -> u128 {
    (125_u128 << FRACTION_BITS).div_ceil(2 * u128::from(milli_bpm))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ExactBeatSegment {
    start_tick: i64,
    start_sec: Seconds,
    step: u128,
    milli_bpm: u32,
    start_frame_ceil: i128,
    frac_offset_from_ceil: f64,
    start_beats: f64,
    beats_per_frame: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExactBeatProjection {
    rate: u32,
    segments: Vec<ExactBeatSegment>,
}

impl ExactBeatProjection {
    pub(crate) fn from_tempo_map(tempo: &TempoMap, rate: u32) -> Option<Self> {
        if rate == 0 {
            return None;
        }
        let mut segments = Vec::new();
        let mut prev: Option<(i64, Seconds, u128)> = None;
        for (tick, t) in tempo.changes() {
            let start_sec = match prev {
                None => Seconds::ZERO,
                Some((prev_tick, prev_sec, prev_step)) => {
                    prev_sec.plus(Seconds::of_ticks(tick.0 - prev_tick, prev_step))
                }
            };
            let milli_bpm = t.milli_bpm();
            let step = step_for_milli_bpm(milli_bpm);
            let (exact_int, rem_q96) = start_sec.exact_frames_q96(rate);
            let (start_frame_ceil, frac_offset_from_ceil) = if rem_q96 == 0 {
                (exact_int, 0.0)
            } else {
                let diff_q96 = (1_u128 << FRACTION_BITS) - rem_q96;
                (exact_int + 1, -((diff_q96 as f64) * TWO_POW_NEG_96))
            };
            let start_beats = tick.0 as f64 / PPQ_F64;
            let beats_per_frame = (f64::from(milli_bpm) / 60_000.0) / f64::from(rate);
            segments.push(ExactBeatSegment {
                start_tick: tick.0,
                start_sec,
                step,
                milli_bpm,
                start_frame_ceil,
                frac_offset_from_ceil,
                start_beats,
                beats_per_frame,
            });
            prev = Some((tick.0, start_sec, step));
        }
        (!segments.is_empty()).then_some(Self { rate, segments })
    }

    pub(crate) fn segment_count(&self) -> usize {
        self.segments.len()
    }

    fn segment_with_index_at_frame(&self, frame: i64) -> (usize, &ExactBeatSegment) {
        let frame_wide = i128::from(frame);
        let next = self
            .segments
            .partition_point(|seg| seg.start_frame_ceil <= frame_wide);
        let idx = next.saturating_sub(1);
        (idx, &self.segments[idx])
    }

    fn segment_at_frame(&self, frame: i64) -> &ExactBeatSegment {
        self.segment_with_index_at_frame(frame).1
    }

    pub(crate) fn beats_at_frame(&self, frame: i64) -> f64 {
        let seg = self.segment_at_frame(frame);
        let elapsed_frames =
            (i128::from(frame) - seg.start_frame_ceil) as f64 - seg.frac_offset_from_ceil;
        seg.start_beats + elapsed_frames * seg.beats_per_frame
    }

    pub(crate) fn tempo_at_frame(&self, frame: i64) -> u32 {
        self.segment_at_frame(frame).milli_bpm
    }

    fn exact_q96_at_tick(&self, tick: Tick) -> (i128, u128) {
        let next = self
            .segments
            .partition_point(|seg| seg.start_tick <= tick.0);
        let seg = &self.segments[next.saturating_sub(1)];
        let sec = seg
            .start_sec
            .plus(Seconds::of_ticks(tick.0 - seg.start_tick, seg.step));
        sec.exact_frames_q96(self.rate)
    }

    pub(crate) fn exact_frame_at(&self, tick: Tick) -> f64 {
        let (exact_int, rem_q96) = self.exact_q96_at_tick(tick);
        exact_int as f64 + (rem_q96 as f64) * TWO_POW_NEG_96
    }

    pub(crate) fn fractional_phase_at(&self, tick: Tick) -> f64 {
        let (_, rem_q96) = self.exact_q96_at_tick(tick);
        (rem_q96 as f64) * TWO_POW_NEG_96
    }
}

pub struct TimeMap {
    tempo: TempoMap,
    rate: Option<u32>,
    map: Option<RateMap>,
    projection: Option<ExactBeatProjection>,
    rebuilds: u64,
}

impl TimeMap {
    pub fn new(tempo: TempoMap) -> Self {
        Self {
            tempo,
            rate: None,
            map: None,
            projection: None,
            rebuilds: 0,
        }
    }

    pub fn rate(&self) -> Option<u32> {
        self.rate
    }

    pub fn rebuilds(&self) -> u64 {
        self.rebuilds
    }

    /// True when the cached map was rebuilt.
    pub fn set_rate(&mut self, rate: Option<u32>) -> bool {
        self.rate = rate;
        self.ensure()
    }

    /// True when the tempo map differs from the cached one, whether or not a rate is known.
    pub fn set_tempo(&mut self, tempo: &TempoMap) -> bool {
        let changed = self.tempo != *tempo;
        if changed {
            self.tempo = tempo.clone();
            self.map = None;
            self.projection = None;
            self.ensure();
        }
        changed
    }

    pub fn frame_at(&self, tick: Tick) -> Option<i64> {
        self.current().map(|map| map.frame_at(tick))
    }

    pub fn tick_at(&self, frame: i64) -> Option<Tick> {
        self.current().map(|map| map.tick_at(frame))
    }

    pub fn ceil_tick_at(&self, frame: i64) -> Option<Tick> {
        self.current().map(|map| map.ceil_tick_at(frame))
    }

    pub fn beats_at_frame(&self, frame: i64) -> Option<f64> {
        self.current_projection()
            .map(|proj| proj.beats_at_frame(frame))
    }

    pub fn exact_frame_at(&self, tick: Tick) -> Option<f64> {
        self.current_projection()
            .map(|proj| proj.exact_frame_at(tick))
    }

    pub fn fractional_phase_at(&self, tick: Tick) -> Option<f64> {
        self.current_projection()
            .map(|proj| proj.fractional_phase_at(tick))
    }

    pub fn tempo_at_frame(&self, frame: i64) -> Option<u32> {
        self.current_projection()
            .map(|proj| proj.tempo_at_frame(frame))
    }

    pub fn segment_count(&self) -> usize {
        self.current_projection()
            .map_or(0, ExactBeatProjection::segment_count)
    }

    pub fn loop_frame_range(&self, range: LoopRange) -> Option<Range<i64>> {
        let start = self.frame_at(range.start)?.clamp(0, MAX_PLAN_FRAMES);
        let end = self.frame_at(range.end)?.clamp(0, MAX_PLAN_FRAMES);
        (start < end).then_some(start..end)
    }

    pub fn wrap_loop_overshoot(pos_frame: i64, loop_start_frame: i64, loop_end_frame: i64) -> i64 {
        if loop_start_frame >= loop_end_frame || pos_frame < loop_end_frame {
            return pos_frame;
        }
        let span = i128::from(loop_end_frame) - i128::from(loop_start_frame);
        let offset = (i128::from(pos_frame) - i128::from(loop_start_frame)).rem_euclid(span);
        (i128::from(loop_start_frame) + offset) as i64
    }

    #[allow(dead_code)]
    pub(crate) fn slice_block(
        &self,
        cursor: &mut TimeCursor,
        block_frames: usize,
        loop_range: Option<Range<i64>>,
        max_slice_frames: usize,
    ) -> Option<Vec<BlockTimeSlice>> {
        let mut out = Vec::new();
        self.slice_block_into(
            cursor,
            block_frames,
            loop_range,
            max_slice_frames,
            &[],
            &mut out,
        )?;
        Some(out.into_iter().map(|entry| entry.slice).collect())
    }

    #[allow(dead_code)]
    pub(crate) fn slice_block_into(
        &self,
        cursor: &mut TimeCursor,
        block_frames: usize,
        loop_range: Option<Range<i64>>,
        max_slice_frames: usize,
        split_at_frames: &[usize],
        out: &mut Vec<TimedSlice>,
    ) -> Option<()> {
        let proj = self.current_projection()?;
        out.clear();
        if block_frames == 0 {
            return Some(());
        }
        let max_slice = if max_slice_frames == 0 {
            GRAPH_PERIOD_FRAMES
        } else {
            max_slice_frames.min(GRAPH_PERIOD_FRAMES)
        };
        let valid_loop = loop_range.filter(|range| range.start < range.end);
        let mut done = 0_usize;

        if !cursor.playing {
            while done < block_frames {
                let mut end = (done + max_slice).min(block_frames);
                for &split in split_at_frames {
                    if split > done && split < end {
                        end = split;
                    }
                }
                let frames = end - done;
                let seg = proj.segment_at_frame(cursor.song_frame);
                let discontinuity = cursor.pending_discontinuity.take();
                out.push(TimedSlice {
                    frames,
                    slice: BlockTimeSlice {
                        song_start_frame: cursor.song_frame,
                        song_end_frame: cursor.song_frame,
                        work_beats_start: cursor.work_beats,
                        work_beats_per_frame: seg.beats_per_frame,
                        song_beats_start: proj.beats_at_frame(cursor.song_frame),
                        song_beats_per_frame: 0.0,
                        discontinuity,
                    },
                });
                cursor.work_beats += frames as f64 * seg.beats_per_frame;
                done = end;
            }
            return Some(());
        }

        while done < block_frames {
            let mut max_end = (done + max_slice).min(block_frames);
            for &split in split_at_frames {
                if split > done && split < max_end {
                    max_end = split;
                }
            }
            let mut step = max_end - done;
            let (seg_idx, seg) = proj.segment_with_index_at_frame(cursor.song_frame);
            if let Some(next_seg) = proj.segments.get(seg_idx + 1) {
                let dist = next_seg.start_frame_ceil - i128::from(cursor.song_frame);
                if dist > 0 && dist < i128::from(step as i64) {
                    step = dist as usize;
                }
            }
            if let Some(ref lr) = valid_loop {
                if cursor.song_frame < lr.end {
                    let dist = lr.end - cursor.song_frame;
                    if dist < step as i64 {
                        step = dist as usize;
                    }
                }
            }

            let song_start = cursor.song_frame;
            let song_end = song_start + step as i64;
            let discontinuity = cursor.pending_discontinuity.take();
            let song_beats_start = proj.beats_at_frame(song_start);
            out.push(TimedSlice {
                frames: step,
                slice: BlockTimeSlice {
                    song_start_frame: song_start,
                    song_end_frame: song_end,
                    work_beats_start: cursor.work_beats,
                    work_beats_per_frame: seg.beats_per_frame,
                    song_beats_start,
                    song_beats_per_frame: seg.beats_per_frame,
                    discontinuity,
                },
            });

            cursor.work_beats += step as f64 * seg.beats_per_frame;
            done += step;

            if let Some(ref lr) = valid_loop {
                if song_start < lr.end && song_end == lr.end {
                    cursor.song_frame = lr.start;
                    cursor.pending_discontinuity = Some(TimeDiscontinuity::LoopWrap {
                        loop_start_frame: lr.start,
                        loop_end_frame: lr.end,
                    });
                    continue;
                }
            }
            cursor.song_frame = song_end;
            if let Some(next_seg) = proj.segments.get(seg_idx + 1) {
                if i128::from(song_end) == next_seg.start_frame_ceil {
                    let active = proj.segment_at_frame(song_end);
                    cursor.pending_discontinuity = Some(TimeDiscontinuity::TempoStep {
                        new_milli_bpm: active.milli_bpm,
                    });
                }
            }
        }
        Some(())
    }

    fn current(&self) -> Option<&RateMap> {
        self.rate.and(self.map.as_ref())
    }

    fn current_projection(&self) -> Option<&ExactBeatProjection> {
        self.rate.and(self.projection.as_ref())
    }

    fn ensure(&mut self) -> bool {
        let Some(rate) = self.rate else {
            return false;
        };
        if self.map.as_ref().is_some_and(|map| map.rate() == rate) && self.projection.is_some() {
            return false;
        }
        self.map = self.tempo.at_rate(rate).ok();
        self.projection = self
            .map
            .as_ref()
            .and_then(|_| ExactBeatProjection::from_tempo_map(&self.tempo, rate));
        self.rebuilds += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use purloom_core::{Tempo, MAX_TEMPO_CHANGES, MAX_TIME};

    use super::*;

    fn mbpm(milli_bpm: u32) -> Tempo {
        Tempo::from_milli_bpm(milli_bpm).unwrap()
    }

    fn bpm(bpm_val: u32) -> Tempo {
        Tempo::from_bpm(bpm_val).unwrap()
    }

    #[test]
    fn q96_dense_tempo_map_has_zero_fractional_drift() {
        let rate = 44_100;
        let tempo_val = mbpm(98_466);
        let mut changes = Vec::with_capacity(1_000);
        for t in 1..=1_000_i64 {
            changes.push((Tick(t), tempo_val));
        }
        let dense = TempoMap::new(tempo_val, &changes).unwrap();
        let flat = TempoMap::constant(tempo_val);

        let mut dense_map = TimeMap::new(dense);
        let mut flat_map = TimeMap::new(flat);
        dense_map.set_rate(Some(rate));
        flat_map.set_rate(Some(rate));

        assert_eq!(dense_map.segment_count(), 1_001);
        for frame in [0, 1, 22, 23, 100, 1_000, 22_968, 44_100, 100_000] {
            let db = dense_map.beats_at_frame(frame).unwrap();
            let fb = flat_map.beats_at_frame(frame).unwrap();
            assert!(
                (db - fb).abs() < 1e-12,
                "frame {frame}: dense={db} flat={fb} diff={}",
                (db - fb).abs()
            );
        }
    }

    #[test]
    fn exact_rational_boundaries_snap_to_zero_phase() {
        let mut map = TimeMap::new(TempoMap::constant(bpm(120)));
        map.set_rate(Some(44_100));
        assert_eq!(map.exact_frame_at(Tick(96)), Some(2_205.0));
        assert_eq!(map.fractional_phase_at(Tick(96)), Some(0.0));

        map.set_rate(Some(48_000));
        assert_eq!(map.exact_frame_at(Tick(3_840)), Some(96_000.0));
        assert_eq!(map.fractional_phase_at(Tick(3_840)), Some(0.0));
    }

    #[test]
    fn large_tick_fractional_phase_preserves_precision() {
        let mut map = TimeMap::new(TempoMap::constant(mbpm(123_456)));
        map.set_rate(Some(48_000));
        let large_tick = Tick(1_i64 << 40);
        let phase = map.fractional_phase_at(large_tick).unwrap();
        assert!((0.0..1.0).contains(&phase));
        let floored = map.frame_at(large_tick).unwrap();
        let exact = map.exact_frame_at(large_tick).unwrap();
        assert!((exact - (floored as f64 + phase)).abs() <= 16.0);
    }

    #[test]
    fn monotonic_beats_across_rates_and_multi_tempo_maps() {
        let tempo = TempoMap::new(
            mbpm(72_500),
            &[
                (Tick(1), mbpm(133_333)),
                (Tick(2), mbpm(240_000)),
                (Tick(3), mbpm(60_000)),
                (Tick(480), mbpm(187_250)),
                (Tick(961), mbpm(95_123)),
                (Tick(2_400), mbpm(120_000)),
            ],
        )
        .unwrap();
        for rate in [8_000, 44_100, 48_000, 88_200, 96_000, 192_000, 384_000] {
            let mut map = TimeMap::new(tempo.clone());
            assert!(map.set_rate(Some(rate)));
            let mut prev = map.beats_at_frame(-10).unwrap();
            for frame in -9..=2_000 {
                let b = map.beats_at_frame(frame).unwrap();
                assert!(
                    b > prev,
                    "rate {rate} frame {frame}: beats {b} <= prev {prev}"
                );
                prev = b;
            }
        }
    }

    #[test]
    fn max_tempo_changes_at_high_rate_does_not_overflow() {
        let mut changes = Vec::with_capacity(MAX_TEMPO_CHANGES);
        for i in 1..=MAX_TEMPO_CHANGES as i64 {
            changes.push((Tick(i * 10), mbpm(110_000 + (i as u32 % 50_000))));
        }
        let tempo = TempoMap::new(bpm(120), &changes).unwrap();
        let mut map = TimeMap::new(tempo);
        map.set_rate(Some(384_000));
        assert_eq!(map.segment_count(), MAX_TEMPO_CHANGES + 1);
        assert!(map.beats_at_frame(1_000_000).unwrap().is_finite());
        assert!(map.exact_frame_at(Tick(MAX_TIME)).unwrap().is_finite());
    }

    #[test]
    fn slice_block_handles_start_seek_tempo_step_and_loop_wrap_overshoot() {
        // 120 BPM at 48 kHz -> 2 beats/sec = 96_000 frames for 4 beats (3840 ticks).
        // Tempo change at tick 4 (exact: 4 * 48000 / 1920 = 100 frames) to 240 BPM.
        let tempo = TempoMap::new(bpm(120), &[(Tick(4), bpm(240))]).unwrap();
        let mut map = TimeMap::new(tempo);
        map.set_rate(Some(48_000));

        // Start at frame 80, loop 20..120, block 64 frames -> crosses TempoStep at 100 and LoopWrap at 120!
        let mut cursor = TimeCursor::start_at(80);
        let slices = map
            .slice_block(&mut cursor, 64, Some(20..120), GRAPH_PERIOD_FRAMES)
            .unwrap();

        assert_eq!(
            slices.iter().map(BlockTimeSlice::len_frames).sum::<usize>(),
            64
        );
        assert!(slices
            .iter()
            .all(|s| (1..=GRAPH_PERIOD_FRAMES).contains(&s.len_frames())));

        // Slice 0: 80..100 (20 frames), Start
        assert_eq!(slices[0].song_start_frame, 80);
        assert_eq!(slices[0].song_end_frame, 100);
        assert_eq!(slices[0].discontinuity, Some(TimeDiscontinuity::Start));

        // Slice 1: 100..120 (20 frames), TempoStep(240_000)
        assert_eq!(slices[1].song_start_frame, 100);
        assert_eq!(slices[1].song_end_frame, 120);
        assert_eq!(
            slices[1].discontinuity,
            Some(TimeDiscontinuity::TempoStep {
                new_milli_bpm: 240_000
            })
        );

        // Slice 2: 20..44 (24 frames), LoopWrap(20..120) — 64 - 40 = 24 overshoot frames preserved!
        assert_eq!(slices[2].song_start_frame, 20);
        assert_eq!(slices[2].song_end_frame, 44);
        assert_eq!(
            slices[2].discontinuity,
            Some(TimeDiscontinuity::LoopWrap {
                loop_start_frame: 20,
                loop_end_frame: 120,
            })
        );
        assert_eq!(cursor.song_frame, 44);

        // work_beats strictly monotonic across all slices including LoopWrap!
        for pair in slices.windows(2) {
            assert!(
                (pair[0].work_beats_end() - pair[1].work_beats_start).abs() < 1e-12,
                "work_beats gap: {} vs {}",
                pair[0].work_beats_end(),
                pair[1].work_beats_start
            );
            assert!(pair[1].work_beats_end() > pair[0].work_beats_start);
        }
        // song_beats jumped backward on LoopWrap
        assert!(slices[2].song_beats_start < slices[1].song_beats_end());

        // Seek forward: work_beats continues monotonically while song_beats jumps!
        let prev_work = cursor.work_beats;
        cursor.seek_to(500);
        let after_seek = map
            .slice_block(&mut cursor, 16, Some(20..120), GRAPH_PERIOD_FRAMES)
            .unwrap();
        assert_eq!(after_seek.len(), 1);
        assert_eq!(
            after_seek[0].discontinuity,
            Some(TimeDiscontinuity::Seek {
                from_frame: 44,
                to_frame: 500
            })
        );
        assert!((after_seek[0].work_beats_start - prev_work).abs() < 1e-12);
        assert_eq!(after_seek[0].song_start_frame, 500);
        assert_eq!(after_seek[0].song_end_frame, 516);
        // song_frame >= loop_end does NOT wrap backward!
        assert_eq!(cursor.song_frame, 516);
    }

    #[test]
    fn slice_block_handles_short_multi_wrap_declick_stopped_and_zero_frames() {
        let mut map = TimeMap::new(TempoMap::constant(bpm(120)));
        map.set_rate(Some(48_000));

        // Zero-length block preserves pending_discontinuity
        let mut cursor = TimeCursor::start_at(0);
        let mut out = Vec::new();
        map.slice_block_into(&mut cursor, 0, None, GRAPH_PERIOD_FRAMES, &[], &mut out)
            .unwrap();
        assert!(out.is_empty());
        assert_eq!(cursor.pending_discontinuity, Some(TimeDiscontinuity::Start));

        // Short loop 10..20 over 25 frames with declick split at offset 5
        map.slice_block_into(
            &mut cursor,
            25,
            Some(10..20),
            GRAPH_PERIOD_FRAMES,
            &[5],
            &mut out,
        )
        .unwrap();
        assert_eq!(out.iter().map(|s| s.frames).sum::<usize>(), 25);
        assert_eq!(out[0].frames, 5);
        assert_eq!(out[0].slice.song_start_frame, 0);
        assert_eq!(out[0].slice.song_end_frame, 5);
        assert_eq!(out[0].slice.discontinuity, Some(TimeDiscontinuity::Start));
        assert_eq!(cursor.song_frame, 15);

        // Stopped cursor keeps song_start == song_end, song_beats_per_frame == 0, work_beats advances
        let mut stopped = TimeCursor::stopped_at(100);
        map.slice_block_into(
            &mut stopped,
            50,
            Some(0..200),
            GRAPH_PERIOD_FRAMES,
            &[10],
            &mut out,
        )
        .unwrap();
        assert_eq!(out.iter().map(|s| s.frames).sum::<usize>(), 50);
        assert_eq!(
            out.iter().map(|s| s.frames).collect::<Vec<_>>(),
            [10, 32, 8]
        );
        for entry in &out {
            assert_eq!(entry.slice.song_start_frame, 100);
            assert_eq!(entry.slice.song_end_frame, 100);
            assert_eq!(entry.slice.song_beats_per_frame, 0.0);
            assert!(entry.slice.work_beats_per_frame > 0.0);
            assert!(entry.work_beats_end() > entry.slice.work_beats_start);
        }
        assert!(stopped.work_beats > 0.0);

        // Transition stopped -> playing -> stopped via set_playing
        stopped.set_playing(true);
        assert_eq!(
            stopped.pending_discontinuity,
            Some(TimeDiscontinuity::Start)
        );
        stopped.set_playing(false);
        assert_eq!(stopped.pending_discontinuity, None);
    }

    #[test]
    fn wrap_loop_overshoot_preserves_multi_wrap_remainder() {
        assert_eq!(TimeMap::wrap_loop_overshoot(50, 20, 100), 50);
        assert_eq!(TimeMap::wrap_loop_overshoot(100, 20, 100), 20);
        assert_eq!(TimeMap::wrap_loop_overshoot(105, 20, 100), 25);
        assert_eq!(TimeMap::wrap_loop_overshoot(265, 20, 100), 25);
        assert_eq!(TimeMap::wrap_loop_overshoot(50, 100, 100), 50);
    }
}
