pub(crate) mod clip_switch;

use clip_switch::TakeRead;

use purloom_audio_io::Pcm;
use purloom_devices::modulator::CONTROL_FRAMES;
use purloom_devices::{Event, EventKind};

use crate::arm::{stage, LIVE_NOTE_BIT};
use crate::graph::{RestartKind, RunAt, EVENT_CAP_GLOBAL};
use crate::launcher::{Content, Launcher};
use crate::mix::bus_target;
use crate::pdc_delay::PdcDelay;
use crate::plan::{
    BusLanes, BusWarpClip, EventTable, PlanBus, PlanClip, PlanError, PlanNoteEvent, MAX_OVERLAP,
    MAX_PLAN_FRAMES,
};
use crate::processor::ProcessStats;

const FLUSH_BELOW: f32 = 1e-30;
const RELEASE_SCAN: usize = EVENT_CAP_GLOBAL;

/// Which clips of one bus sound at each frame, as a pure function of the frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipMap {
    bounds: Box<[i64]>,
    offsets: Box<[u32]>,
    active: Box<[u32]>,
}

impl ClipMap {
    pub fn build(clips: &[PlanClip]) -> Result<Self, PlanError> {
        clip_map_alloc::build(clips, &[], None)
    }

    pub(crate) fn build_with_warps(
        clips: &[PlanClip],
        warps: &[BusWarpClip],
    ) -> Result<Self, PlanError> {
        clip_map_alloc::build(clips, warps, None)
    }

    /// Build an offline input map, retaining each clip's original phase and fade lengths.
    pub(crate) fn build_with_ends(bus: &PlanBus, ends: &[i64]) -> Result<Self, PlanError> {
        if ends.len() != bus.clips.len() {
            return Err(PlanError::ClipRange);
        }
        clip_map_alloc::build(&bus.clips, &bus.warps, Some(ends))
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

mod clip_map_alloc {
    use super::*;

    pub(super) fn build(
        clips: &[PlanClip],
        warps: &[BusWarpClip],
        ends: Option<&[i64]>,
    ) -> Result<ClipMap, PlanError> {
        for (idx, clip) in clips.iter().enumerate() {
            let warped = warps
                .binary_search_by_key(&(idx as u32), |w| w.clip_index)
                .is_ok();
            check_clip(clip, warped)?;
        }
        let count = u32::try_from(clips.len()).map_err(|_| PlanError::ClipRange)?;
        let end = |i: u32| {
            let full = clips[i as usize].end();
            ends.map_or(full, |stops| full.min(stops[i as usize]))
        };
        let mut by_start: Vec<u32> = (0..count)
            .filter(|&i| clips[i as usize].start < end(i))
            .collect();
        let mut bounds: Vec<i64> = by_start
            .iter()
            .flat_map(|&i| [clips[i as usize].start, end(i)])
            .collect();
        bounds.sort_unstable();
        bounds.dedup();
        by_start.sort_unstable_by_key(|&index| (clips[index as usize].start, index));
        let mut upcoming = by_start.into_iter().peekable();
        let mut live: Vec<u32> = Vec::new();
        let mut offsets: Vec<u32> = vec![0, 0];
        let mut active: Vec<u32> = Vec::new();
        for &bound in &bounds {
            live.retain(|&index| end(index) > bound);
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
        Ok(ClipMap {
            bounds: bounds.into_boxed_slice(),
            offsets: offsets.into_boxed_slice(),
            active: active.into_boxed_slice(),
        })
    }
}

#[inline]
fn eval_fade_gain(t: f32, curve: f32) -> f32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let k = if curve.is_finite() {
        curve.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    if k.abs() <= 1.0e-6 {
        return t;
    }
    t.powf(2.0_f32.powf(-2.5 * k)).clamp(0.0, 1.0)
}

fn check_clip(clip: &PlanClip, is_warped: bool) -> Result<(), PlanError> {
    let pcm: &Pcm = &clip.pcm;
    let channels = usize::from(pcm.channels);
    if !matches!(channels, 1 | 2) {
        return Err(PlanError::ClipRange);
    }
    if !clip.gain.is_finite()
        || clip.gain < 0.0
        || !clip.fade_in_curve.is_finite()
        || !clip.fade_out_curve.is_finite()
        || !clip.pitch_semitones.is_finite()
    {
        return Err(PlanError::ClipRange);
    }
    let available = pcm.frames.min((pcm.samples.len() / channels) as u64);
    let inside_audio = if is_warped {
        clip.pcm_start <= available
    } else if let Some(loop_len) = clip.loop_frames {
        loop_len > 0
            && clip
                .pcm_start
                .checked_add(loop_len)
                .is_some_and(|end| end <= available)
    } else {
        clip.pcm_start
            .checked_add(clip.frames)
            .is_some_and(|end| end <= available)
    };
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

#[derive(Clone, Copy, Debug)]
struct LaneLoop {
    start: i64,
    end: i64,
    first_wrap: i64,
}

/// Multipliers of one bus; a fade is the linear ramp of `purloom_dsp::Ramp` run on both sides at once.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BusState {
    value: [f32; 2],
    target: [f32; 2],
    step: [f32; 2],
    remaining: u32,
    lane_ramp: bool,
    lane_restart: Option<i64>,
    lane_loop: Option<LaneLoop>,
    pub(crate) peaks: [f32; 2],
}

impl BusState {
    pub(crate) fn new(target: [f32; 2]) -> Self {
        Self {
            value: target,
            target,
            step: [0.0; 2],
            remaining: 0,
            lane_ramp: false,
            lane_restart: None,
            lane_loop: None,
            peaks: [0.0; 2],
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
        self.lane_ramp = false;
    }

    pub(crate) fn follow(&mut self, target: [f32; 2], frames: u32, restart: bool) {
        if restart && (self.remaining == 0 || self.lane_ramp) {
            *self = Self {
                value: target,
                target,
                step: [0.0; 2],
                remaining: 0,
                lane_ramp: false,
                lane_restart: None,
                lane_loop: self.lane_loop,
                peaks: self.peaks,
            };
            return;
        }
        if target == self.target {
            return;
        }
        if self.remaining == 0 {
            self.target = target;
            self.fade_from(self.value, frames);
            self.lane_ramp = true;
        } else {
            self.reaim(target);
        }
    }

    // Inserts precede the fader. Ramp boundaries and the first sample after a seek
    // must follow the delayed audio, not the input currently entering the insert.
    fn fader_time<'a>(&mut self, bus: &PlanBus, time: &BusAt<'a>) -> RunAt<'a> {
        let at = &time.run;
        let delay = if at.playing {
            let input = i64::from(bus.upstream_latency_frames)
                + i64::from(bus.native_insert_latency_frames);
            bus.plugin_slots.iter().fold(input, |sum, slot| {
                sum.saturating_add(i64::from(slot.latency_samples()))
            })
        } else {
            0
        };
        if delay == 0 {
            self.lane_restart = None;
            self.lane_loop = None;
            return *at;
        }
        if time.restart == RestartKind::Seek {
            self.lane_restart = Some(at.frame);
            self.lane_loop = None;
        }
        if self
            .lane_loop
            .is_some_and(|cycle| cycle.end != at.anchor_end)
        {
            self.lane_loop = None;
        }
        if time.restart == RestartKind::LoopWrap
            && at.anchor_end > at.frame
            && self.lane_loop.is_none_or(|cycle| cycle.start != at.frame)
        {
            self.lane_loop = Some(LaneLoop {
                start: at.frame,
                end: at.anchor_end,
                first_wrap: time.rendered,
            });
        }
        let source = self
            .lane_loop
            .map_or(at.frame, |cycle| {
                cycle
                    .end
                    .saturating_add(time.rendered.saturating_sub(cycle.first_wrap))
            })
            .saturating_sub(delay);
        RunAt {
            frame: source,
            timeline: at.timeline.saturating_add(source.saturating_sub(at.frame)),
            restart: time.restart == RestartKind::Seek,
            ..*at
        }
    }

    fn follow_lane(
        &mut self,
        lanes: &BusLanes,
        audible: bool,
        at: &RunAt<'_>,
        done: usize,
        frames: usize,
    ) -> usize {
        let frame = at.frame.saturating_add(done as i64);
        if let Some(start) = self.lane_restart {
            if frame < start {
                let priming = usize::try_from(start.saturating_sub(frame)).unwrap_or(usize::MAX);
                return frames.min(done.saturating_add(priming));
            }
        }
        let (frame, wrapped) = match self.lane_loop {
            Some(cycle) if frame >= cycle.end => {
                let phase = (frame - cycle.end).rem_euclid(cycle.end - cycle.start);
                (cycle.start + phase, phase == 0)
            }
            _ => (frame, false),
        };
        let restart = self.lane_restart.take().is_some() || wrapped || (at.restart && done == 0);
        let length = control_period_frames(frame, at.anchor_end);
        let timeline = if at.playing {
            at.timeline
                .saturating_add(frame.saturating_sub(at.frame))
                .saturating_add(length)
        } else {
            at.timeline
        };
        let period = u32::try_from(length).unwrap_or(CONTROL_FRAMES);
        self.follow(lane_target_for(lanes, timeline, audible), period, restart);
        frames.min(done.saturating_add(usize::try_from(length).unwrap_or(usize::MAX)))
    }

    pub(crate) fn follow_manual(&mut self, target: [f32; 2]) {
        if target == self.target {
            return;
        }
        if self.remaining == 0 {
            self.target = target;
            self.value = target;
        } else {
            self.reaim(target);
        }
    }

    fn reaim(&mut self, target: [f32; 2]) {
        self.target = target;
        let left = self.remaining as f32;
        self.step = [
            (target[0] - self.value[0]) / left,
            (target[1] - self.value[1]) / left,
        ];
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

    fn accumulate<const METER: bool>(&mut self, out: &mut [f32], left: &[f32], right: &[f32]) {
        let mut frames = out.chunks_exact_mut(2).zip(left).zip(right);
        let mut peaks = self.peaks;
        for ((out, &l), &r) in frames.by_ref().take(self.remaining as usize) {
            let [gain_left, gain_right] = self.next_frame();
            add_frame::<METER>(out, [l * gain_left, r * gain_right], &mut peaks);
        }
        let [gain_left, gain_right] = self.value;
        for ((out, &l), &r) in frames {
            add_frame::<METER>(out, [l * gain_left, r * gain_right], &mut peaks);
        }
        if METER {
            self.peaks = peaks;
        }
    }

    fn accumulate_split<const METER: bool>(
        &mut self,
        dst_left: &mut [f32],
        dst_right: &mut [f32],
        left: &[f32],
        right: &[f32],
    ) {
        let mut peaks = self.peaks;
        let mut frames = dst_left
            .iter_mut()
            .zip(dst_right.iter_mut())
            .zip(left.iter().zip(right.iter()));
        for ((dl, dr), (&l, &r)) in frames.by_ref().take(self.remaining as usize) {
            let [gl, gr] = self.next_frame();
            let cl = l * gl;
            let cr = r * gr;
            *dl = cl;
            *dr = cr;
            if METER {
                if cl.is_finite() {
                    peaks[0] = peaks[0].max(cl.abs());
                }
                if cr.is_finite() {
                    peaks[1] = peaks[1].max(cr.abs());
                }
            }
        }
        let [gl, gr] = self.value;
        for ((dl, dr), (&l, &r)) in frames {
            let cl = l * gl;
            let cr = r * gr;
            *dl = cl;
            *dr = cr;
            if METER {
                if cl.is_finite() {
                    peaks[0] = peaks[0].max(cl.abs());
                }
                if cr.is_finite() {
                    peaks[1] = peaks[1].max(cr.abs());
                }
            }
        }
        if METER {
            self.peaks = peaks;
        }
    }

    pub(crate) fn current_gains(&self) -> [f32; 2] {
        self.value
    }
}

#[inline]
fn add_frame<const METER: bool>(out: &mut [f32], contribution: [f32; 2], peaks: &mut [f32; 2]) {
    out[0] += contribution[0];
    out[1] += contribution[1];
    if METER {
        for (peak, sample) in peaks.iter_mut().zip(contribution) {
            if sample.is_finite() {
                *peak = peak.max(sample.abs());
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct BusAt<'a> {
    pub(crate) run: RunAt<'a>,
    pub(crate) restart: RestartKind,
    pub(crate) launcher_frame: i64,
    pub(crate) rendered: i64,
}

fn note_source<'a>(
    arranger: &'a EventTable,
    launcher: &'a Launcher,
    timeline: i64,
    launcher_frame: i64,
) -> (Option<&'a EventTable>, i64) {
    if launcher.is_arranger() {
        return (Some(arranger), timeline);
    }
    if let Some(clip) = launcher.current() {
        if let Content::Notes(notes) = &clip.content {
            return (Some(notes), launcher.position(launcher_frame, clip));
        }
    }
    (None, timeline)
}

pub(crate) fn expression_room(
    bus: &PlanBus,
    playing: bool,
    timeline: i64,
    launcher_frame: i64,
    frames: usize,
) -> usize {
    let (events, at) = note_source(&bus.events, &bus.launcher, timeline, launcher_frame);
    let arranged = events
        .filter(|_| playing)
        .map_or(0, |table| window(table, at, frames).len());
    crate::arm::expression_room(
        &bus.staged,
        bus.feed.capacity().min(EVENT_CAP_GLOBAL),
        arranged,
    )
}

// Real-time: use the same sorted, bounded event feed for the built-in graph and hosted instruments.
fn prepare_notes(
    bus: &mut PlanBus,
    at: RunAt<'_>,
    launcher_frame: i64,
    frames: usize,
    stats: &mut ProcessStats,
) -> u64 {
    if bus.graph.is_none() && !bus.hosts_notes() {
        return 0;
    }
    let in_arranger = bus.launcher.is_arranger();
    let (events, timeline) = note_source(&bus.events, &bus.launcher, at.timeline, launcher_frame);
    let time = RunAt { timeline, ..at };
    let dropped = fill_feed_from(
        events,
        &mut bus.feed,
        &mut bus.staged,
        &time,
        frames,
        &mut stats.feed_steps,
    );
    stats.feed_dropped += dropped;

    let chase = bus
        .hosted_notes
        .as_ref()
        .filter(|_| in_arranger && at.playing && at.restart && at.timeline > 0);
    for slot in &mut bus.plugin_slots {
        if !slot.descriptor().supports_note_input {
            continue;
        }
        if let Some(index) = chase {
            let split = bus.feed.partition_point(|event| {
                event.frame == at.frame && event.kind != EventKind::NoteOn
            });
            let (resets, attacks) = bus.feed.split_at(split);
            slot.stage_notes(resets, at.frame, dropped);
            index.held_before(&bus.events, at.timeline, |e| slot.chase(e));
            slot.stage_notes(attacks, at.frame, 0);
        } else {
            slot.stage_notes(&bus.feed, at.frame, dropped);
        }
    }
    dropped
}

fn mix_launcher_audio(launcher: &mut Launcher, frame: i64, left: &mut [f32], right: &mut [f32]) {
    if let Some((audio, position, gain)) = launcher.audio_at(frame) {
        let clip = &audio.clip;
        match (audio.tail.as_deref(), gain) {
            (Some(tail), Some(gain)) => {
                clip_switch::mix_ramped(position, left, right, gain, |at, l, r| {
                    add_split_slot(clip, tail, at, l, r);
                });
            }
            (Some(tail), None) => add_split_slot(clip, tail, position, left, right),
            (None, Some(gain)) => clip_switch::mix_transition(
                (clip, None),
                None,
                (&mut [], &mut []),
                position,
                left,
                right,
                gain,
            ),
            (None, None) => add_clip(clip, None, position, left, right),
        }
    }
}

fn add_split_slot(clip: &PlanClip, tail: &Pcm, at: i64, left: &mut [f32], right: &mut [f32]) {
    let offset = (at - clip.start) as u64;
    let split = clip.pcm.available_frames();
    let head = split.saturating_sub(offset).min(left.len() as u64) as usize;
    if head != 0 {
        add_slot_segment(
            clip,
            &clip.pcm,
            offset as usize,
            offset,
            &mut left[..head],
            &mut right[..head],
        );
    }
    if head < left.len() {
        let relative = offset + head as u64;
        add_slot_segment(
            clip,
            tail,
            (relative - split) as usize,
            relative,
            &mut left[head..],
            &mut right[head..],
        );
    }
}

fn add_slot_segment(
    clip: &PlanClip,
    pcm: &Pcm,
    first: usize,
    offset: u64,
    left: &mut [f32],
    right: &mut [f32],
) {
    if is_plain_mix(clip) {
        add_linear_clip(clip, pcm, first, offset, left, right);
    } else {
        for i in 0..left.len() {
            let env = clip_envelope_gain(clip, offset + i as u64);
            if env != 0.0 {
                let (l, r) = read_pcm_frame(pcm, (first + i) as u64);
                left[i] += l * env;
                right[i] += r * env;
            }
        }
    }
}

/// Real-time: audio thread. Mixes one bus into `out`; no allocation, locks or Arc clones, and work is bounded by frames × (MAX_OVERLAP + MAX_PLAN_NODES + MAX_PLAN_WIRES) plus the event feed (a binary search per frame that holds table events and at most EVENT_CAP_GLOBAL events read one by one).
pub(crate) fn render<const METER: bool>(
    bus: &mut PlanBus,
    state: &mut BusState,
    time: BusAt<'_>,
    out: &mut [f32],
    left: &mut [f32],
    right: &mut [f32],
    stats: &mut ProcessStats,
) {
    left.fill(0.0);
    right.fill(0.0);
    let mut at = time.run;
    let mut restart_kind = time.restart;
    let in_arranger = bus.launcher.is_arranger();
    if let Some(frame) = bus.launcher.graph_frame(time.rendered) {
        at.anchor_end = frame.saturating_add(at.anchor_end.saturating_sub(at.frame));
        at.frame = frame;
        at.restart &= in_arranger;
        if !in_arranger {
            restart_kind = RestartKind::None;
        }
    }
    if at.playing {
        if in_arranger {
            sum_clips(bus, at.timeline, left, right, stats);
        } else {
            bus.switches.reset();
            mix_launcher_audio(&mut bus.launcher, time.launcher_frame, left, right);
        }
    }
    let dropped = prepare_notes(bus, at, time.launcher_frame, left.len(), stats);
    match bus.graph.as_deref_mut() {
        Some(graph) => {
            graph.count_dropped(dropped);
            graph.run_with_restart(at, restart_kind, &bus.feed, left, right);
        }
        None => {
            for effect in &mut bus.chain {
                effect.process(left, right);
                flush(left);
                flush(right);
            }
        }
    }
    for slot in &mut bus.plugin_slots {
        let _ = slot.process_stereo(left, right);
        flush(left);
        flush(right);
    }
    accumulate_bus::<METER>(bus, state, &time, out, left, right);
}

pub(crate) fn accumulate_bus<const METER: bool>(
    bus: &PlanBus,
    state: &mut BusState,
    time: &BusAt<'_>,
    out: &mut [f32],
    left: &[f32],
    right: &[f32],
) {
    match &bus.lanes {
        Some(lanes) => {
            let at = state.fader_time(bus, time);
            accumulate_lanes::<METER>(state, lanes, &at, out, left, right)
        }
        None => state.accumulate::<METER>(out, left, right),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_pre_fader(
    bus: &mut PlanBus,
    time: BusAt<'_>,
    left: &mut [f32],
    right: &mut [f32],
    accum_left: &[f32],
    accum_right: &[f32],
    root_delay: Option<&mut PdcDelay>,
    stats: &mut ProcessStats,
) {
    render_pre_fader_with_sidechain(
        bus,
        time,
        left,
        right,
        accum_left,
        accum_right,
        None,
        root_delay,
        stats,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_pre_fader_with_sidechain(
    bus: &mut PlanBus,
    time: BusAt<'_>,
    left: &mut [f32],
    right: &mut [f32],
    accum_left: &[f32],
    accum_right: &[f32],
    sc_in: Option<(&[f32], &[f32])>,
    root_delay: Option<&mut PdcDelay>,
    stats: &mut ProcessStats,
) {
    left.fill(0.0);
    right.fill(0.0);
    let mut at = time.run;
    let mut restart_kind = time.restart;
    let in_arranger = bus.launcher.is_arranger();
    if let Some(frame) = bus.launcher.graph_frame(time.rendered) {
        at.anchor_end = frame.saturating_add(at.anchor_end.saturating_sub(at.frame));
        at.frame = frame;
        at.restart &= in_arranger;
        if !in_arranger {
            restart_kind = RestartKind::None;
        }
    }
    if at.playing {
        if in_arranger {
            sum_clips(bus, at.timeline, left, right, stats);
        } else {
            bus.switches.reset();
            mix_launcher_audio(&mut bus.launcher, time.launcher_frame, left, right);
        }
    }
    if let Some(delay) = root_delay {
        delay.process_stereo_in_place(left, right);
    }
    for (l, &al) in left.iter_mut().zip(accum_left.iter()) {
        *l += al;
    }
    for (r, &ar) in right.iter_mut().zip(accum_right.iter()) {
        *r += ar;
    }
    let dropped = prepare_notes(bus, at, time.launcher_frame, left.len(), stats);
    match bus.graph.as_deref_mut() {
        Some(graph) => {
            graph.count_dropped(dropped);
            graph.run_with_restart_and_sidechain(at, restart_kind, &bus.feed, left, right, sc_in);
        }
        None => {
            for effect in &mut bus.chain {
                effect.process_with_sidechain(left, right, sc_in);
                flush(left);
                flush(right);
            }
        }
    }
    for slot in &mut bus.plugin_slots {
        let _ = slot.process_stereo(left, right);
        flush(left);
        flush(right);
    }
}

pub(crate) fn apply_fader_split<const METER: bool>(
    bus: &PlanBus,
    state: &mut BusState,
    time: &BusAt<'_>,
    [post_left, post_right]: [&mut [f32]; 2],
    [left, right]: [&[f32]; 2],
    lane_gate: bool,
) {
    match &bus.lanes {
        Some(lanes) => {
            let at = state.fader_time(bus, time);
            let frames = left
                .len()
                .min(right.len())
                .min(post_left.len())
                .min(post_right.len());
            let mut done = 0;
            while done < frames {
                let end = state.follow_lane(lanes, lane_gate, &at, done, frames);
                let (Some(dl), Some(dr), Some(sl), Some(sr)) = (
                    post_left.get_mut(done..end),
                    post_right.get_mut(done..end),
                    left.get(done..end),
                    right.get(done..end),
                ) else {
                    return;
                };
                state.accumulate_split::<METER>(dl, dr, sl, sr);
                done = end;
            }
        }
        None => state.accumulate_split::<METER>(post_left, post_right, left, right),
    }
}

pub(crate) fn steady_target(bus: &PlanBus, timeline: i64) -> [f32; 2] {
    bus.lanes
        .as_ref()
        .map_or(bus.target, |lanes| lane_target(lanes, timeline))
}

pub(crate) fn lane_target(lanes: &BusLanes, timeline: i64) -> [f32; 2] {
    lane_target_for(lanes, timeline, lanes.audible)
}

pub(crate) fn lane_target_for(lanes: &BusLanes, timeline: i64, audible: bool) -> [f32; 2] {
    let value = |index: usize| {
        let table = lanes.tables.get(index).and_then(Option::as_ref);
        let base = lanes.base.get(index).copied().unwrap_or_default();
        table
            .and_then(|table| table.value_at(timeline))
            .unwrap_or(base)
    };
    bus_target(f64::from(value(0)), f64::from(value(1)), audible)
}

pub(crate) fn control_period_frames(frame: i64, anchor_end: i64) -> i64 {
    let period = i64::from(CONTROL_FRAMES);
    let to_edge = anchor_end.saturating_sub(frame);
    let to_edge = if to_edge > 0 { to_edge } else { i64::MAX };
    (period - frame.rem_euclid(period)).min(to_edge)
}

/// Real-time: audio thread. Sets the multipliers once per control period of the grid, at the timeline of the period end; no allocation.
fn accumulate_lanes<const METER: bool>(
    state: &mut BusState,
    lanes: &BusLanes,
    at: &RunAt<'_>,
    out: &mut [f32],
    left: &[f32],
    right: &[f32],
) {
    let frames = left.len().min(right.len()).min(out.len() / 2);
    let mut done = 0;
    while done < frames {
        let end = state.follow_lane(lanes, lanes.audible, at, done, frames);
        let (Some(out), Some(left), Some(right)) = (
            out.get_mut(done * 2..end * 2),
            left.get(done..end),
            right.get(done..end),
        ) else {
            return;
        };
        state.accumulate::<METER>(out, left, right);
        done = end;
    }
}

fn window(table: &EventTable, from: i64, frames: usize) -> &[PlanNoteEvent] {
    between(table, from, from.saturating_add(frames as i64))
}

fn between(table: &EventTable, from: i64, until: i64) -> &[PlanNoteEvent] {
    let first = table.events.partition_point(|event| event.frame < from);
    let rest = table.events.get(first..).unwrap_or_default();
    let last = first + rest.partition_point(|event| event.frame < until);
    table.events.get(first..last).unwrap_or_default()
}

// Real-time: audio thread. Binary searches plus a scan of at most RELEASE_SCAN events from the playhead; no allocation.
fn in_progress(table: &EventTable, note: u64, position: i64, steps: &mut u64) -> bool {
    let Some(off) = table.off_at_or_after(note, position) else {
        return false;
    };
    let ahead = between(table, position, off.saturating_add(1));
    let started_ahead = ahead.iter().take(RELEASE_SCAN).position(|event| {
        *steps += 1;
        event.kind == EventKind::NoteOn && event.note == note
    });
    started_ahead.is_none()
}

// Real-time: audio thread. One pass over the voice slots plus `in_progress` per sounding clip note; stages into the preallocated list and allocates nothing.
pub(crate) fn release_unheld(
    bus: &mut PlanBus,
    position: i64,
    launcher_frame: i64,
    steps: &mut u64,
) {
    let held = if bus.launcher.is_arranger() {
        Some((&bus.events, position))
    } else {
        bus.launcher.current().and_then(|clip| match &clip.content {
            Content::Notes(events) => Some((events, bus.launcher.position(launcher_frame, clip))),
            Content::Audio(_) | Content::Silent => None,
        })
    };
    let mut release =
        |note| !held.is_some_and(|(table, position)| in_progress(table, note, position, steps));
    for slot in &mut bus.plugin_slots {
        slot.release_clip_notes(&mut release);
    }
    release_matching(&mut bus.graph, &mut bus.staged, release);
}

pub(crate) fn release_clip_notes(bus: &mut PlanBus) {
    for slot in &mut bus.plugin_slots {
        slot.release_clip_notes(|_| true);
    }
    release_matching(&mut bus.graph, &mut bus.staged, |_| true);
}

fn release_matching(
    graph: &mut Option<Box<crate::GraphPlan>>,
    staged: &mut Vec<Event>,
    mut release: impl FnMut(u64) -> bool,
) {
    let Some(graph) = graph.as_deref_mut() else {
        return;
    };
    let mut dropped = 0;
    for (note, key) in graph.sounding_notes() {
        if note & LIVE_NOTE_BIT == 0 && release(note) {
            let off = Event {
                frame: 0,
                kind: EventKind::NoteOff,
                note,
                key,
                value: 0.0,
            };
            dropped += u64::from(!stage(staged, off));
        }
    }
    graph.count_dropped(dropped);
}

// Real-time: audio thread. Bounded by the staged events of the old bus; fills only the preallocated list of the new one and allocates nothing.
pub(crate) fn carry_staged(new: &mut PlanBus, old: &mut PlanBus) -> u64 {
    let mut lost = 0;
    for event in old.staged.drain(..) {
        if new.staged.len() < new.staged.capacity() {
            new.staged.push(event);
        } else {
            lost += 1;
        }
    }
    lost
}

/// Real-time: audio thread. Counts the NoteOffs of the sorted `events` up to `cap` with two binary searches per frame that holds events, not one step per event.
fn ends_up_to(mut events: &[PlanNoteEvent], cap: usize, steps: &mut u64) -> usize {
    let mut ends = 0;
    while ends < cap {
        let Some(head) = events.first() else { break };
        let frame = head.frame;
        let same = events.partition_point(|event| event.frame == frame).max(1);
        let (group, later) = events.split_at(same);
        ends += group.partition_point(|event| event.kind != EventKind::NoteOn);
        events = later;
        *steps += 1;
    }
    ends
}

/// Real-time: audio thread. Skips the NoteOns that follow at `frame` with one binary search and returns how many.
fn skip_starts(clip: &mut std::slice::Iter<'_, PlanNoteEvent>, frame: i64, steps: &mut u64) -> u64 {
    let rest = clip.as_slice();
    let same = rest.partition_point(|event| event.frame == frame);
    *clip = rest.get(same..).unwrap_or_default().iter();
    *steps += 1;
    same as u64
}

/// Real-time: audio thread. Merges the table's events of this call with the due staged live events into `feed` without allocating, keeps the staged events that wait for a later call, and returns the events that did not fit; its steps are bounded by the frames of the call and the capacity of `feed`, not by the events of the table.
pub fn fill_feed(
    table: &EventTable,
    feed: &mut Vec<Event>,
    staged: &mut Vec<Event>,
    at: &RunAt<'_>,
    frames: usize,
    steps: &mut u64,
) -> u64 {
    fill_feed_from(Some(table), feed, staged, at, frames, steps)
}

fn fill_feed_from(
    table: Option<&EventTable>,
    feed: &mut Vec<Event>,
    staged: &mut Vec<Event>,
    at: &RunAt<'_>,
    frames: usize,
    steps: &mut u64,
) -> u64 {
    feed.clear();
    let clip = table
        .filter(|_| at.playing)
        .map_or(&[][..], |table| window(table, at.timeline, frames));
    let limit = feed.capacity().min(EVENT_CAP_GLOBAL);
    let due = |event: &&Event| event.frame == 0;
    let ends = ends_up_to(clip, limit, steps)
        + staged
            .iter()
            .filter(due)
            .filter(|event| event.kind != EventKind::NoteOn)
            .count();
    let mut starts = limit.saturating_sub(ends);
    let mut dropped = 0;
    let grid = |frame: i64| at.frame.saturating_add(frame.saturating_sub(at.timeline));
    let rank = |frame: i64, kind: EventKind| (frame, kind == EventKind::NoteOn);
    let (mut clip, mut live) = (clip.iter(), staged.iter().filter(due).peekable());
    loop {
        if feed.len() >= limit {
            dropped += (clip.len() + live.count()) as u64;
            break;
        }
        let from_clip = match (clip.as_slice().first(), live.peek()) {
            (Some(c), Some(l)) => rank(grid(c.frame), c.kind) <= rank(at.frame, l.kind),
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        *steps += 1;
        let (table_frame, event) = if from_clip {
            let Some(c) = clip.next() else { break };
            let event = Event {
                frame: grid(c.frame),
                kind: c.kind,
                note: c.note,
                key: c.key,
                value: c.velocity,
            };
            (Some(c.frame), event)
        } else {
            let Some(l) = live.next() else { break };
            (
                None,
                Event {
                    frame: at.frame,
                    ..*l
                },
            )
        };
        if event.kind == EventKind::NoteOn && !take(&mut starts) {
            dropped += 1;
            if let Some(frame) = table_frame {
                dropped += skip_starts(&mut clip, frame, steps);
            }
        } else {
            feed.push(event);
        }
    }
    staged.retain_mut(|event| match event.frame {
        0 => false,
        later => {
            event.frame = later - 1;
            true
        }
    });
    dropped
}

fn take(budget: &mut usize) -> bool {
    let left = budget.checked_sub(1);
    *budget = left.unwrap_or(0);
    left.is_some()
}

fn flush(samples: &mut [f32]) {
    for sample in samples {
        if sample.abs() < FLUSH_BELOW {
            *sample = 0.0;
        }
    }
}

pub(crate) fn sync_warps_play(bus: &mut PlanBus, timeline: i64) {
    bus.switches.reset();
    for slot in bus.warps.iter_mut() {
        let Some(warp) = slot.voice.as_deref_mut() else {
            continue;
        };
        let Some(clip) = bus.clips.get(slot.clip_index as usize) else {
            continue;
        };
        let rel = timeline
            .saturating_sub(clip.start)
            .clamp(0, clip.frames as i64) as u64;
        if warp.player.position() != rel {
            warp.player.seek(rel);
        }
        warp.player.play();
        warp.last_timeline = None;
    }
}

pub(crate) fn sync_warps_stop(bus: &mut PlanBus) {
    bus.switches.reset();
    for warp in bus
        .warps
        .iter_mut()
        .filter_map(|slot| slot.voice.as_deref_mut())
    {
        warp.player.stop();
        warp.last_timeline = None;
    }
}

pub(crate) fn sync_warps_seek(bus: &mut PlanBus, timeline: i64) {
    bus.switches.reset();
    for slot in bus.warps.iter_mut() {
        let Some(warp) = slot.voice.as_deref_mut() else {
            continue;
        };
        let Some(clip) = bus.clips.get(slot.clip_index as usize) else {
            continue;
        };
        let rel = timeline
            .saturating_sub(clip.start)
            .clamp(0, clip.frames as i64) as u64;
        warp.player.seek(rel);
        warp.last_timeline = None;
    }
}

fn sum_clips(
    bus: &mut PlanBus,
    position: i64,
    left: &mut [f32],
    right: &mut [f32],
    stats: &mut ProcessStats,
) {
    if bus.switches.discontinuous(position) {
        bus.switches.reset();
    }
    if bus.clips.is_empty() {
        clip_switch::finish(bus, position, left, right);
        return;
    }
    let end = position + left.len() as i64;
    let mut interval = bus.map.locate(position);
    stats.lookups += 1;
    let mut at = position;
    let mut active_buf = [0_u32; MAX_OVERLAP];
    while at < end {
        let until = bus.map.end_of(interval).map_or(end, |bound| bound.min(end));
        let active = bus.map.active_in(interval);
        let count = active.len().min(MAX_OVERLAP);
        active_buf[..count].copy_from_slice(&active[..count]);
        stats.max_active = stats.max_active.max(active.len() as u32);
        let (from, to) = ((at - position) as usize, (until - position) as usize);
        for &index in &active_buf[..count] {
            clip_switch::attack(bus, index, at, &mut left[from..to], &mut right[from..to]);
        }
        at = until;
        interval += 1;
    }
    clip_switch::finish(bus, position, left, right);
}

fn clip_envelope_gain(clip: &PlanClip, timeline_off: u64) -> f32 {
    if clip.fade_in > 0 && timeline_off < u64::from(clip.fade_in) {
        let t = timeline_off as f32 / clip.fade_in as f32;
        clip.gain * eval_fade_gain(t, clip.fade_in_curve)
    } else if clip.fade_out > 0 && timeline_off >= clip.frames - u64::from(clip.fade_out) {
        let rem = clip.frames - 1 - timeline_off;
        let t = rem as f32 / clip.fade_out as f32;
        clip.gain * eval_fade_gain(t, clip.fade_out_curve)
    } else {
        clip.gain
    }
}

fn add_warped_clip(
    clip: &PlanClip,
    warp: &mut crate::plan::WarpVoice,
    scratch_l: &mut [f32],
    scratch_r: &mut [f32],
    at: i64,
    left: &mut [f32],
    right: &mut [f32],
) {
    let block = left.len();
    if block == 0 {
        return;
    }
    let rel = (at - clip.start) as u64;
    if !warp.player.is_playing() {
        warp.player.play();
    }
    if warp.last_timeline != Some(at) && warp.player.position() != rel {
        warp.player.seek(rel);
    }
    let max_chunk = scratch_l.len().min(scratch_r.len()).max(1);
    let mut done = 0;
    while done < block {
        let step = (block - done).min(max_chunk);
        let sl = &mut scratch_l[..step];
        let sr = &mut scratch_r[..step];
        let produced = warp.player.render_block(sl, sr);
        for i in 0..produced {
            let env = clip_envelope_gain(clip, rel + done as u64 + i as u64);
            left[done + i] += sl[i] * env;
            right[done + i] += sr[i] * env;
        }
        done += step;
    }
    warp.last_timeline = Some(at.saturating_add(block as i64));
}

fn is_plain_mix(clip: &PlanClip) -> bool {
    clip.gain == 1.0
        && clip.fade_in_curve == 0.0
        && clip.fade_out_curve == 0.0
        && !clip.reverse
        && clip.loop_frames.is_none()
        && clip.pitch_semitones == 0.0
}

fn add_clip(clip: &PlanClip, read: Option<TakeRead>, at: i64, left: &mut [f32], right: &mut [f32]) {
    if read.is_some() || !is_plain_mix(clip) {
        add_clip_mixed(clip, read, at, left, right);
        return;
    }
    let offset = (at - clip.start) as u64;
    let first = clip.pcm_start as usize + offset as usize;
    add_linear_clip(clip, &clip.pcm, first, offset, left, right);
}

fn add_linear_clip(
    clip: &PlanClip,
    pcm: &Pcm,
    first: usize,
    offset: u64,
    left: &mut [f32],
    right: &mut [f32],
) {
    let block = left.len();
    let rise = u64::from(clip.fade_in)
        .saturating_sub(offset)
        .min(block as u64) as usize;
    let fall = (clip.frames - u64::from(clip.fade_out))
        .saturating_sub(offset)
        .min(block as u64) as usize;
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

fn read_pcm_frame(pcm: &Pcm, frame: u64) -> (f32, f32) {
    let idx = frame as usize;
    if pcm.channels == 1 {
        let s = pcm.samples[idx];
        (s, s)
    } else {
        let base = idx * 2;
        (pcm.samples[base], pcm.samples[base + 1])
    }
}

pub(crate) fn mixed_edge_peak(clip: &PlanClip, read: Option<TakeRead>, offset: u64) -> f32 {
    let (mut left, mut right) = ([0.0], [0.0]);
    add_clip_mixed(
        clip,
        read,
        clip.start + offset as i64,
        &mut left,
        &mut right,
    );
    left[0].abs().max(right[0].abs())
}

fn add_clip_mixed(
    clip: &PlanClip,
    read: Option<TakeRead>,
    at: i64,
    left: &mut [f32],
    right: &mut [f32],
) {
    let offset = (at - clip.start) as u64;
    let (phase, source_frames) = read.map_or((0, clip.frames), |r| (r.offset, r.frames.get()));
    let block = left.len();
    let available = clip.pcm.available_frames();
    let source_span = clip
        .loop_frames
        .unwrap_or(source_frames)
        .min(available.saturating_sub(clip.pcm_start));
    if source_span == 0 {
        return;
    }
    let pitch_ratio = if clip.pitch_semitones == 0.0 {
        1.0_f64
    } else {
        2.0_f64.powf(f64::from(clip.pitch_semitones) / 12.0)
    };
    for i in 0..block {
        let timeline_off = phase + offset + i as u64;
        let env = clip_envelope_gain(clip, offset + i as u64);
        if env == 0.0 {
            continue;
        }
        let (sl, sr) = if clip.pitch_semitones == 0.0 {
            let mut idx = timeline_off;
            if let Some(loop_len) = clip.loop_frames {
                idx %= loop_len.min(source_span).max(1);
            }
            if idx >= source_span {
                continue;
            }
            if clip.reverse {
                idx = source_span - 1 - idx;
            }
            read_pcm_frame(&clip.pcm, clip.pcm_start + idx)
        } else {
            let mut pos = (timeline_off as f64) * pitch_ratio;
            if let Some(loop_len) = clip.loop_frames {
                let wrap = loop_len.min(source_span).max(1) as f64;
                pos = pos.rem_euclid(wrap);
            } else if pos >= source_span as f64 {
                continue;
            }
            let raw0 = (pos.floor() as u64).min(source_span - 1);
            let frac = (pos - raw0 as f64) as f32;
            let raw1 = if clip.loop_frames.is_some() {
                (raw0 + 1) % source_span
            } else {
                (raw0 + 1).min(source_span - 1)
            };
            let idx0 = if clip.reverse {
                source_span - 1 - raw0
            } else {
                raw0
            };
            let idx1 = if clip.reverse {
                source_span - 1 - raw1
            } else {
                raw1
            };
            let (l0, r0) = read_pcm_frame(&clip.pcm, clip.pcm_start + idx0);
            let (l1, r1) = read_pcm_frame(&clip.pcm, clip.pcm_start + idx1);
            (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
        };
        left[i] += sl * env;
        right[i] += sr * env;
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
