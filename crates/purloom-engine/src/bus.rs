use purloom_audio_io::Pcm;

use crate::graph::RunAt;
use crate::plan::{PlanBus, PlanClip, PlanError, MAX_OVERLAP, MAX_PLAN_FRAMES};
use crate::processor::ProcessStats;

const FLUSH_BELOW: f32 = 1e-30;

/// Which clips of one bus sound at each frame, as a pure function of the frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipMap {
    bounds: Box<[i64]>,
    offsets: Box<[u32]>,
    active: Box<[u32]>,
}

impl ClipMap {
    pub fn build(clips: &[PlanClip]) -> Result<Self, PlanError> {
        for clip in clips {
            check_clip(clip)?;
        }
        let count = u32::try_from(clips.len()).map_err(|_| PlanError::ClipRange)?;
        let mut bounds: Vec<i64> = clips
            .iter()
            .flat_map(|clip| [clip.start, clip.end()])
            .collect();
        bounds.sort_unstable();
        bounds.dedup();
        let mut by_start: Vec<u32> = (0..count).collect();
        by_start.sort_unstable_by_key(|&index| (clips[index as usize].start, index));
        let mut upcoming = by_start.into_iter().peekable();
        let mut live: Vec<u32> = Vec::new();
        let mut offsets: Vec<u32> = vec![0, 0];
        let mut active: Vec<u32> = Vec::new();
        for &bound in &bounds {
            live.retain(|&index| clips[index as usize].end() > bound);
            while let Some(index) = upcoming.next_if(|&index| clips[index as usize].start == bound)
            {
                live.push(index);
            }
            live.sort_unstable();
            if live.len() > MAX_OVERLAP {
                return Err(PlanError::BusOverlap);
            }
            active.extend_from_slice(&live);
            offsets.push(u32::try_from(active.len()).map_err(|_| PlanError::ClipRange)?);
        }
        Ok(Self {
            bounds: bounds.into_boxed_slice(),
            offsets: offsets.into_boxed_slice(),
            active: active.into_boxed_slice(),
        })
    }

    /// Indices into the bus's clips, in summation order, of the clips sounding at `frame`.
    pub fn active_at(&self, frame: i64) -> &[u32] {
        self.active_in(self.locate(frame))
    }

    pub fn bounds(&self) -> &[i64] {
        &self.bounds
    }

    pub fn intervals(&self) -> usize {
        self.bounds.len() + 1
    }

    pub fn entries(&self) -> usize {
        self.active.len()
    }

    pub fn max_active(&self) -> usize {
        self.offsets
            .windows(2)
            .map(|pair| (pair[1] - pair[0]) as usize)
            .max()
            .unwrap_or(0)
    }

    fn locate(&self, frame: i64) -> usize {
        self.bounds.partition_point(|bound| *bound <= frame)
    }

    fn end_of(&self, interval: usize) -> Option<i64> {
        self.bounds.get(interval).copied()
    }

    fn active_in(&self, interval: usize) -> &[u32] {
        &self.active[self.offsets[interval] as usize..self.offsets[interval + 1] as usize]
    }
}

fn check_clip(clip: &PlanClip) -> Result<(), PlanError> {
    let pcm: &Pcm = &clip.pcm;
    let channels = usize::from(pcm.channels);
    if !matches!(channels, 1 | 2) {
        return Err(PlanError::ClipRange);
    }
    let available = pcm.frames.min((pcm.samples.len() / channels) as u64);
    let inside_audio = clip
        .pcm_start
        .checked_add(clip.frames)
        .is_some_and(|end| end <= available);
    let inside_timeline = clip.start >= 0
        && clip.frames <= MAX_PLAN_FRAMES as u64
        && clip.start <= MAX_PLAN_FRAMES - clip.frames as i64;
    if clip.frames == 0 || !inside_audio || !inside_timeline {
        return Err(PlanError::ClipRange);
    }
    if u64::from(clip.fade_in) + u64::from(clip.fade_out) > clip.frames {
        return Err(PlanError::ClipFade);
    }
    Ok(())
}

/// Multipliers of one bus; a fade is the linear ramp of `purloom_dsp::Ramp` run on both sides at once.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BusState {
    value: [f32; 2],
    target: [f32; 2],
    step: [f32; 2],
    remaining: u32,
}

impl BusState {
    pub(crate) fn new(target: [f32; 2]) -> Self {
        Self {
            value: target,
            target,
            step: [0.0; 2],
            remaining: 0,
        }
    }

    fn fade_from(&mut self, from: [f32; 2], frames: u32) {
        if frames == 0 {
            *self = Self::new(self.target);
            return;
        }
        self.value = from;
        self.step = [
            (self.target[0] - from[0]) / frames as f32,
            (self.target[1] - from[1]) / frames as f32,
        ];
        self.remaining = frames;
    }

    pub(crate) fn retarget(&mut self, target: [f32; 2], frames: u32) {
        if target != self.target {
            self.target = target;
            self.fade_from(self.value, frames);
        }
    }

    fn next_frame(&mut self) -> [f32; 2] {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.value = if self.remaining == 0 {
                self.target
            } else {
                [self.value[0] + self.step[0], self.value[1] + self.step[1]]
            };
        }
        self.value
    }

    fn accumulate(&mut self, out: &mut [f32], left: &[f32], right: &[f32]) {
        let mut frames = out.chunks_exact_mut(2).zip(left).zip(right);
        for ((out, &l), &r) in frames.by_ref().take(self.remaining as usize) {
            let [gain_left, gain_right] = self.next_frame();
            out[0] += l * gain_left;
            out[1] += r * gain_right;
        }
        let [gain_left, gain_right] = self.value;
        for ((out, &l), &r) in frames {
            out[0] += l * gain_left;
            out[1] += r * gain_right;
        }
    }
}

/// Real-time: audio thread. Mixes one bus into `out`; no allocation, locks or Arc clones, and work is bounded by frames × (MAX_OVERLAP + MAX_PLAN_NODES + MAX_PLAN_WIRES).
pub(crate) fn render(
    bus: &mut PlanBus,
    state: &mut BusState,
    at: RunAt<'_>,
    out: &mut [f32],
    left: &mut [f32],
    right: &mut [f32],
    stats: &mut ProcessStats,
) {
    left.fill(0.0);
    right.fill(0.0);
    if at.playing {
        sum_clips(bus, at.timeline, left, right, stats);
    }
    match bus.graph.as_deref_mut() {
        Some(graph) => graph.run(at, &[], left, right),
        None => {
            for effect in &mut bus.chain {
                effect.process(left, right);
                flush(left);
                flush(right);
            }
        }
    }
    state.accumulate(out, left, right);
}

fn flush(samples: &mut [f32]) {
    for sample in samples {
        if sample.abs() < FLUSH_BELOW {
            *sample = 0.0;
        }
    }
}

fn sum_clips(
    bus: &PlanBus,
    position: i64,
    left: &mut [f32],
    right: &mut [f32],
    stats: &mut ProcessStats,
) {
    if bus.clips.is_empty() {
        return;
    }
    let end = position + left.len() as i64;
    let mut interval = bus.map.locate(position);
    stats.lookups += 1;
    let mut at = position;
    while at < end {
        let until = bus.map.end_of(interval).map_or(end, |bound| bound.min(end));
        let active = bus.map.active_in(interval);
        stats.max_active = stats.max_active.max(active.len() as u32);
        let (from, to) = ((at - position) as usize, (until - position) as usize);
        for &index in active {
            add_clip(
                &bus.clips[index as usize],
                at,
                &mut left[from..to],
                &mut right[from..to],
            );
        }
        at = until;
        interval += 1;
    }
}

fn add_clip(clip: &PlanClip, at: i64, left: &mut [f32], right: &mut [f32]) {
    let offset = (at - clip.start) as u64;
    let block = left.len();
    let rise = u64::from(clip.fade_in)
        .saturating_sub(offset)
        .min(block as u64) as usize;
    let fall = (clip.frames - u64::from(clip.fade_out))
        .saturating_sub(offset)
        .min(block as u64) as usize;
    let first = clip.pcm_start as usize + offset as usize;
    let pcm = &clip.pcm;
    if rise > 0 {
        let ramp = Ramp {
            numerator: offset,
            rising: true,
            length: clip.fade_in,
        };
        add_ramped(pcm, first, &mut left[..rise], &mut right[..rise], ramp);
    }
    add_plain(
        pcm,
        first + rise,
        &mut left[rise..fall],
        &mut right[rise..fall],
    );
    if fall < block {
        let ramp = Ramp {
            numerator: clip.frames - 1 - offset - fall as u64,
            rising: false,
            length: clip.fade_out,
        };
        add_ramped(
            pcm,
            first + fall,
            &mut left[fall..],
            &mut right[fall..],
            ramp,
        );
    }
}

#[derive(Clone, Copy)]
struct Ramp {
    numerator: u64,
    rising: bool,
    length: u32,
}

impl Ramp {
    fn gain(self, index: usize) -> f32 {
        let step = index as u64;
        let numerator = if self.rising {
            self.numerator + step
        } else {
            self.numerator - step
        };
        numerator as f32 / self.length as f32
    }
}

fn add_plain(pcm: &Pcm, first: usize, left: &mut [f32], right: &mut [f32]) {
    let frames = left.len();
    let samples = &pcm.samples;
    if pcm.channels == 1 {
        for ((l, r), &sample) in left
            .iter_mut()
            .zip(right.iter_mut())
            .zip(&samples[first..first + frames])
        {
            *l += sample;
            *r += sample;
        }
    } else {
        for ((l, r), frame) in left
            .iter_mut()
            .zip(right.iter_mut())
            .zip(samples[first * 2..(first + frames) * 2].chunks_exact(2))
        {
            *l += frame[0];
            *r += frame[1];
        }
    }
}

fn add_ramped(pcm: &Pcm, first: usize, left: &mut [f32], right: &mut [f32], ramp: Ramp) {
    let frames = left.len();
    let samples = &pcm.samples;
    if pcm.channels == 1 {
        for (index, ((l, r), &sample)) in left
            .iter_mut()
            .zip(right.iter_mut())
            .zip(&samples[first..first + frames])
            .enumerate()
        {
            let value = sample * ramp.gain(index);
            *l += value;
            *r += value;
        }
    } else {
        for (index, ((l, r), frame)) in left
            .iter_mut()
            .zip(right.iter_mut())
            .zip(samples[first * 2..(first + frames) * 2].chunks_exact(2))
            .enumerate()
        {
            let gain = ramp.gain(index);
            *l += frame[0] * gain;
            *r += frame[1] * gain;
        }
    }
}
