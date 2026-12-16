use std::cmp::Ordering;
use std::mem::ManuallyDrop;
use std::ops::Range;

use arrayvec::ArrayVec;
use purloom_devices::modulator::Tick;
use purloom_devices::{
    Conversion, Dir, Domain, Event, Frame, Io, Modulation, ModuleRuntime, PortIn, PortOut, Slope,
    MAX_MODULE_PORTS,
};

use super::build::{
    ExecUnit, GraphPlan, GraphStats, InPort, Node, OutPort, Period, PortInfo, Route, Src,
    TemporalBlockBuf, TemporalSampleBuf, TemporalTarget, PERIOD,
};
use super::params::LaneTable;
use super::voices::{flatten_controls, paused, slot_of, Region, State};
use super::{BeatMap, MAX_FAN_IN, MAX_PLAN_COST, STEAL_FADE_FRAMES};
use crate::pdc_delay::PdcDelay;

const FRAME_LIMIT: i64 = 1 << 62;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestartKind {
    None,
    Seek,
    LoopWrap,
}

#[derive(Clone, Copy, Debug)]
pub struct RunAt<'a> {
    pub frame: i64,
    pub timeline: i64,
    pub playing: bool,
    pub restart: bool,
    pub anchor_end: i64,
    pub beats: &'a BeatMap,
}

fn clean(samples: &mut [f32]) -> u64 {
    debug_assert!(samples.len() <= PERIOD);
    let mut bad = 0_u32;
    for sample in samples {
        let invalid = !sample.is_finite();
        bad += u32::from(invalid);
        *sample = if invalid || sample.abs() < 1e-30 {
            0.0
        } else {
            *sample
        };
    }
    u64::from(bad)
}

fn ramp(slope: Slope, offset: u32, length: u32, i: usize) -> f32 {
    let length = u64::from(length.max(1));
    let step = (u64::from(offset) + i as u64 + 1).min(length);
    let (from, to) = (f64::from(slope.from), f64::from(slope.to));
    (from + (to - from) * step as f64 / length as f64) as f32
}

fn span<'a>(list: &'a [Route], bounds: Option<&(usize, usize)>) -> &'a [Route] {
    bounds
        .and_then(|&(start, end)| list.get(start..end))
        .unwrap_or_default()
}

fn slope_of(before: &[Node], src: Src) -> Slope {
    match src {
        Src::Node(node, port) => before
            .get(node as usize)
            .and_then(|node| node.outputs.get(usize::from(port)))
            .map_or_else(Slope::default, |out| out.slope),
        Src::RootAudio => Slope::default(),
    }
}

pub(super) fn push_sorted(queue: &mut Vec<Event>, event: Event, limit: usize) -> bool {
    if queue.len() >= limit.min(queue.capacity()) {
        return false;
    }
    let at = queue.partition_point(|queued| queued.frame <= event.frame);
    queue.insert(at, event);
    true
}

fn add(to: &mut [f32], from: &[f32], amount: f32, gains: Option<&[f32; PERIOD]>, frames: usize) {
    match gains {
        None => {
            for (sum, sample) in to.iter_mut().zip(from).take(frames) {
                *sum += *sample * amount;
            }
        }
        Some(gains) => {
            let pairs = to.iter_mut().zip(from).zip(gains).take(frames);
            for ((sum, sample), gain) in pairs {
                *sum += *sample * amount * *gain;
            }
        }
    }
}

fn window(samples: &[f32], live: bool, frames: usize) -> &[f32] {
    if live {
        samples.get(..frames).unwrap_or_default()
    } else {
        Default::default()
    }
}

fn window_mut(samples: &mut [f32], live: bool, frames: usize) -> &mut [f32] {
    if live {
        samples.get_mut(..frames).unwrap_or_default()
    } else {
        Default::default()
    }
}

impl InPort {
    fn view(&mut self, frames: usize, now: i64) -> PortIn<'_> {
        if !self.queue.is_empty() {
            self.due = self.queue.partition_point(|queued| queued.frame <= now);
        }
        let [left, right] = &self.audio;
        PortIn {
            audio: [
                window(left, self.channels >= 1, frames),
                window(right, self.channels >= 2, frames),
            ],
            control: self.slope,
            events: self.queue.get(..self.due).unwrap_or_default(),
        }
    }

    fn view_sample(&mut self, now: i64, accept_events: bool) -> PortIn<'_> {
        if accept_events && !self.queue.is_empty() {
            self.due = self.queue.partition_point(|queued| queued.frame <= now);
        }
        let [left, right] = &self.audio;
        PortIn {
            audio: [
                window(left, self.channels >= 1, 1),
                window(right, self.channels >= 2, 1),
            ],
            control: self.slope,
            events: if accept_events {
                self.queue.get(..self.due).unwrap_or_default()
            } else {
                &[]
            },
        }
    }
}

impl OutPort {
    fn view(&mut self, frames: usize) -> PortOut<'_> {
        let channels = self.channels;
        let [left, right] = &mut self.audio;
        PortOut {
            audio: [
                window_mut(left, channels >= 1, frames),
                window_mut(right, channels >= 2, frames),
            ],
            control: self.last,
            events: &mut self.events,
        }
    }

    fn view_sample(&mut self, sample_idx: usize) -> PortOut<'_> {
        let channels = self.channels;
        let [left, right] = &mut self.audio;
        let left_slice = if channels >= 1 {
            left.get_mut(sample_idx..sample_idx + 1).unwrap_or_default()
        } else {
            &mut []
        };
        let right_slice = if channels >= 2 {
            right
                .get_mut(sample_idx..sample_idx + 1)
                .unwrap_or_default()
        } else {
            &mut []
        };
        PortOut {
            audio: [left_slice, right_slice],
            control: self.last,
            events: &mut self.events,
        }
    }
}

fn settle(ports: &[PortInfo], outputs: &mut [OutPort], written: &[f32], frames: usize) -> u64 {
    let mut bad = 0;
    for (port, (info, out)) in ports.iter().zip(outputs).enumerate() {
        match (info.dir, info.domain) {
            (Dir::Out, Domain::Audio) => {
                for samples in out.audio.iter_mut().take(usize::from(out.channels)) {
                    bad += clean(samples.get_mut(..frames).unwrap_or_default());
                }
                let last = frames.checked_sub(1).and_then(|i| out.audio[0].get(i));
                out.last = last.copied().unwrap_or(0.0);
            }
            (Dir::Out, Domain::Control) => {
                let mut value = [written.get(port).copied().unwrap_or(0.0)];
                bad += clean(&mut value);
                out.last = value[0];
            }
            _ => {}
        }
    }
    bad
}

fn settle_sample(
    ports: &[PortInfo],
    outputs: &mut [OutPort],
    written: &[f32],
    sample_idx: usize,
) -> u64 {
    let mut bad = 0;
    for (port, (info, out)) in ports.iter().zip(outputs).enumerate() {
        match (info.dir, info.domain) {
            (Dir::Out, Domain::Audio) => {
                for samples in out.audio.iter_mut().take(usize::from(out.channels)) {
                    bad += clean(
                        samples
                            .get_mut(sample_idx..sample_idx + 1)
                            .unwrap_or_default(),
                    );
                }
                out.last = out.audio[0].get(sample_idx).copied().unwrap_or(0.0);
            }
            (Dir::Out, Domain::Control) => {
                let mut value = [written.get(port).copied().unwrap_or(0.0)];
                bad += clean(&mut value);
                out.last = value[0];
            }
            _ => {}
        }
    }
    bad
}

fn invoke(
    node: &mut Node,
    frame: Frame,
    sidechain: Option<(&[f32], &[f32])>,
    stats: &mut GraphStats,
) {
    let Node {
        module,
        ports,
        inputs,
        outputs,
        params,
        ..
    } = node;
    let Some(module) = module.as_mut() else {
        return;
    };
    let (frames, now) = (frame.frames as usize, frame.grid);
    let inputs = &mut inputs[..ports.len()];
    let outputs = &mut outputs[..ports.len()];
    let mut written = [0.0; MAX_MODULE_PORTS];
    {
        let mut ins = ArrayVec::<_, MAX_MODULE_PORTS>::new();
        ins.extend(inputs.iter_mut().map(|port| port.view(frames, now)));
        let mut outs = ManuallyDrop::new(ArrayVec::<_, MAX_MODULE_PORTS>::new());
        outs.extend(outputs.iter_mut().map(|port| port.view(frames)));
        let mut io = Io::new(frame, &ins, &mut outs, params).with_sidechain(sidechain);
        module.process(&mut io);
        for (port, value) in written.iter_mut().enumerate().take(ports.len()) {
            *value = io.control_written(port);
        }
    }
    let bad = settle(ports, outputs, &written, frames);
    if bad > 0 {
        module.reset();
        stats.sanitized += bad;
        stats.resets += 1;
    }
    stats.module_calls += 1;
    for input in inputs.iter_mut().filter(|input| input.due != 0) {
        input.queue.drain(..input.due);
        input.due = 0;
    }
}

fn invoke_sample(
    node: &mut Node,
    frame: Frame,
    sample_idx: usize,
    accept_events: bool,
    sidechain: Option<(&[f32], &[f32])>,
    stats: &mut GraphStats,
) {
    let Node {
        module,
        ports,
        inputs,
        outputs,
        params,
        ..
    } = node;
    let Some(module) = module.as_mut() else {
        return;
    };
    let now = frame.grid;
    let inputs = &mut inputs[..ports.len()];
    let outputs = &mut outputs[..ports.len()];
    let mut written = [0.0; MAX_MODULE_PORTS];
    {
        let mut ins = ArrayVec::<_, MAX_MODULE_PORTS>::new();
        ins.extend(
            inputs
                .iter_mut()
                .map(|port| port.view_sample(now, accept_events)),
        );
        let mut outs = ManuallyDrop::new(ArrayVec::<_, MAX_MODULE_PORTS>::new());
        outs.extend(outputs.iter_mut().map(|port| port.view_sample(sample_idx)));
        let mut io = Io::new(frame, &ins, &mut outs, params).with_sidechain(sidechain);
        module.process(&mut io);
        for (port, value) in written.iter_mut().enumerate().take(ports.len()) {
            *value = io.control_written(port);
        }
    }
    let bad = settle_sample(ports, outputs, &written, sample_idx);
    if bad > 0 {
        module.reset();
        stats.sanitized += bad;
        stats.resets += 1;
    }
    stats.module_calls += 1;
    if accept_events {
        for input in inputs.iter_mut().filter(|input| input.due != 0) {
            input.queue.drain(..input.due);
            input.due = 0;
        }
    }
}

struct Sources<'a> {
    before: &'a [Node],
    root: &'a [[f32; PERIOD]; 2],
    regions: &'a [Region],
    temporal_blocks: &'a [TemporalBlockBuf],
    temporal_samples: &'a [TemporalSampleBuf],
    pdc_delays: &'a mut [PdcDelay],
    temp_audio: [[f32; PERIOD]; 2],
}

struct Cut {
    frames: usize,
    offset: u32,
    length: u32,
    frame: i64,
}

enum Cross {
    Skip,
    Full,
    Fade([f32; PERIOD]),
}

fn cross(regions: &[Region], origin: &Node, cut: &Cut) -> Cross {
    match slot_of(regions, origin.voice) {
        Some(slot) if slot.state == State::Free => Cross::Skip,
        Some(slot) if slot.state == State::Stealing => {
            let fade = i64::from(STEAL_FADE_FRAMES);
            let mut gains = [0.0; PERIOD];
            for (i, gain) in gains.iter_mut().enumerate().take(cut.frames) {
                let k = cut
                    .frame
                    .saturating_add(i as i64)
                    .saturating_sub(slot.since);
                *gain = if k < 0 {
                    1.0
                } else if k < fade {
                    (fade - 1 - k) as f32 / fade as f32
                } else {
                    0.0
                };
            }
            Cross::Fade(gains)
        }
        _ => Cross::Full,
    }
}

fn mix(input: &mut InPort, route: &Route, from: &mut Sources<'_>, cut: &Cut) {
    let mut gains = None;
    let mut use_temp = false;
    let mut direct_src: Option<usize> = None;
    let mut direct_port: usize = 0;
    let mut is_root = false;

    if let Some(tb_idx) = route.temporal_block {
        if let Some(tb) = from.temporal_blocks.get(tb_idx as usize) {
            let off = cut.offset as usize;
            let len = cut.frames.min(PERIOD.saturating_sub(off));
            from.temp_audio[0][..len].copy_from_slice(&tb.read_audio[0][off..off + len]);
            from.temp_audio[1][..len].copy_from_slice(&tb.read_audio[1][off..off + len]);
            if len < cut.frames {
                from.temp_audio[0][len..cut.frames].fill(0.0);
                from.temp_audio[1][len..cut.frames].fill(0.0);
            }
            use_temp = true;
        }
    } else if let Some(ts_idx) = route.temporal_sample {
        if let Some(ts) = from.temporal_samples.get(ts_idx as usize) {
            from.temp_audio[0][..cut.frames].fill(ts.prev_audio[0]);
            from.temp_audio[1][..cut.frames].fill(ts.prev_audio[1]);
            use_temp = true;
        }
    } else {
        match route.src {
            Src::RootAudio => is_root = true,
            Src::Node(node, port) => {
                let Some(origin) = from.before.get(node as usize) else {
                    return;
                };
                if origin.outputs.get(usize::from(port)).is_none() {
                    return;
                }
                match route.cross.then(|| cross(from.regions, origin, cut)) {
                    Some(Cross::Skip) => {
                        if let Some(delay_idx) = route.pdc_delay {
                            if let Some(delay) = from.pdc_delays.get_mut(delay_idx as usize) {
                                for _ in 0..cut.frames {
                                    delay.process_sample(0.0, 0.0);
                                }
                            }
                        }
                        return;
                    }
                    Some(Cross::Fade(g)) => gains = Some(g),
                    Some(Cross::Full) | None => {}
                }
                direct_src = Some(node as usize);
                direct_port = usize::from(port);
            }
        }
    }

    if let Some(delay_idx) = route.pdc_delay {
        if let Some(delay) = from.pdc_delays.get_mut(delay_idx as usize) {
            if use_temp {
                let [temp_l, temp_r] = &mut from.temp_audio;
                delay.process_stereo_in_place(&mut temp_l[..cut.frames], &mut temp_r[..cut.frames]);
            } else if is_root {
                for i in 0..cut.frames {
                    let [dl, dr] = delay.process_sample(from.root[0][i], from.root[1][i]);
                    from.temp_audio[0][i] = dl;
                    from.temp_audio[1][i] = dr;
                }
                use_temp = true;
            } else if let Some(src_idx) = direct_src {
                let audio = &from.before[src_idx].outputs[direct_port].audio;
                for i in 0..cut.frames {
                    let [dl, dr] = delay.process_sample(audio[0][i], audio[1][i]);
                    from.temp_audio[0][i] = dl;
                    from.temp_audio[1][i] = dr;
                }
                use_temp = true;
            }
        }
    }

    let source: &[[f32; PERIOD]; 2] = if use_temp {
        &from.temp_audio
    } else if is_root {
        from.root
    } else if let Some(src_idx) = direct_src {
        &from.before[src_idx].outputs[direct_port].audio
    } else {
        return;
    };

    let (amount, gains) = (route.amount, gains.as_ref());
    let [to_left, to_right] = &mut input.audio;
    let [from_left, from_right] = source;
    match route.conv {
        Conversion::Direct => {
            add(to_left, from_left, amount, gains, cut.frames);
            if input.channels > 1 {
                add(to_right, from_right, amount, gains, cut.frames);
            }
        }
        Conversion::Duplicate => {
            add(to_left, from_left, amount, gains, cut.frames);
            add(to_right, from_left, amount, gains, cut.frames);
        }
        Conversion::Mean => {
            let pairs = to_left.iter_mut().zip(from_left).zip(from_right);
            for (i, ((sum, left), right)) in pairs.take(cut.frames).enumerate() {
                let gain = gains.and_then(|gains| gains.get(i)).copied().unwrap_or(1.0);
                *sum += (*left + *right) * 0.5 * amount * gain;
            }
        }
        Conversion::Ramp => {
            let slope = if let Some(tb_idx) = route.temporal_block {
                let v = from
                    .temporal_blocks
                    .get(tb_idx as usize)
                    .map_or(0.0, |tb| tb.read_control);
                Slope { from: v, to: v }
            } else if let Some(ts_idx) = route.temporal_sample {
                let v = from
                    .temporal_samples
                    .get(ts_idx as usize)
                    .map_or(0.0, |ts| ts.prev_control);
                Slope { from: v, to: v }
            } else {
                slope_of(from.before, route.src)
            };
            for (i, sum) in to_left.iter_mut().take(cut.frames).enumerate() {
                *sum += ramp(slope, cut.offset, cut.length, i) * amount;
            }
        }
        Conversion::Sample => {}
    }
}

fn gather(
    input: &mut InPort,
    routes: &[Route],
    fallback: Option<Slope>,
    from: &mut Sources<'_>,
    cut: &Cut,
) {
    let channels = usize::from(input.channels);
    for (channel, samples) in input.audio.iter_mut().enumerate() {
        let filled = samples.iter_mut().take(cut.frames).enumerate();
        for (i, sample) in filled {
            *sample = match fallback.filter(|_| routes.is_empty() && channel < channels) {
                Some(slope) => ramp(slope, cut.offset, cut.length, i),
                None => 0.0,
            };
        }
    }
    for route in routes {
        mix(input, route, from, cut);
    }
}

impl GraphPlan {
    pub fn run(&mut self, at: RunAt<'_>, events: &[Event], left: &mut [f32], right: &mut [f32]) {
        let kind = if at.restart {
            RestartKind::Seek
        } else {
            RestartKind::None
        };
        self.run_with_restart(at, kind, events, left, right);
    }

    pub(crate) fn run_with_restart(
        &mut self,
        at: RunAt<'_>,
        restart_kind: RestartKind,
        events: &[Event],
        left: &mut [f32],
        right: &mut [f32],
    ) {
        self.run_with_restart_and_sidechain(at, restart_kind, events, left, right, None);
    }

    pub(crate) fn run_with_restart_and_sidechain(
        &mut self,
        at: RunAt<'_>,
        restart_kind: RestartKind,
        events: &[Event],
        left: &mut [f32],
        right: &mut [f32],
        sidechain: Option<(&[f32], &[f32])>,
    ) {
        // Real-time: no allocation, locks or system calls; every index was checked when the plan was built.
        let at = RunAt {
            frame: at.frame.clamp(-FRAME_LIMIT, FRAME_LIMIT),
            restart: restart_kind != RestartKind::None,
            ..at
        };
        if restart_kind != RestartKind::None {
            self.period.end = at.frame;
            self.period.jump = true;
            self.clear_events();
            for node in self.nodes.iter_mut().filter(|node| node.voice.is_none()) {
                for out in &mut node.outputs[..node.ports.len()] {
                    out.last = 0.0;
                }
            }
            for tb in self.temporal_blocks.iter_mut() {
                tb.reset();
            }
            for ts in self.temporal_samples.iter_mut() {
                ts.reset();
            }
            if restart_kind == RestartKind::Seek {
                for delay in self.pdc_delays.iter_mut() {
                    delay.reset();
                }
                if let Some(delay) = self.root_in_delay.as_mut() {
                    delay.reset();
                }
            }
        }
        if at.restart || self.release_due {
            self.voices_release(at.frame, at.restart);
        }
        self.begin_voices();
        let total = left.len().min(right.len());
        let (mut done, mut frame, mut next) = (0, at.frame, 0);
        while done < total {
            self.voices_fade(frame);
            let ahead = events.get(next..).unwrap_or_default();
            let due = ahead
                .iter()
                .take_while(|event| event.frame <= frame)
                .count();
            let batch = ahead.get(..due).unwrap_or_default();
            batch.iter().for_each(|event| self.deliver(event));
            next += due;
            if frame >= self.period.end || frame < self.period.start {
                self.begin_period(&at, frame);
            }
            self.voices_host(batch, frame);
            self.voices_track();
            let mut end = self.period.end.min(frame + (total - done) as i64);
            if let Some(event) = events.get(next) {
                end = end.min(event.frame);
            }
            end = end
                .min(self.next_queued(frame))
                .min(self.voices_next_fade());
            let frames = (end - frame).max(1) as usize;
            let sc_seg = sidechain.and_then(|(sl, sr)| {
                Some((sl.get(done..done + frames)?, sr.get(done..done + frames)?))
            });
            self.segment(frame, done..done + frames, left, right, sc_seg);
            self.voices_end_first_segment();
            done += frames;
            frame = end;
        }
        self.cursor = frame;
    }

    pub(crate) fn node_gr_db(&self, index: usize) -> Option<f32> {
        self.nodes.get(index)?.module.as_ref()?.gain_reduction_db()
    }

    pub fn release_all(&mut self) {
        self.clear_events();
        self.release_due = true;
    }

    pub fn stats(&self) -> GraphStats {
        self.stats
    }

    pub(crate) fn count_dropped(&mut self, count: u64) {
        self.stats.dropped_events = self.stats.dropped_events.saturating_add(count);
    }

    pub fn tail_frames(&self) -> u64 {
        self.longest_tail(|_, module| module.tail_frames())
    }

    // Compile only: the realtime query must not walk automation points.
    pub(crate) fn compiled_tail_frames(&self) -> u64 {
        self.longest_tail(|node, module| {
            module.tail_frames_with_controls(&|param| {
                node.params.get(param)?;
                let slot = self.slots.get(node.slot0 + param)?;
                let inputs = span(&node.sinks, node.sink_spans.get(param));
                slot.compiled_maximum(inputs.iter().any(|route| route.amount != 0.0))
            })
        })
    }

    fn longest_tail(&self, duration: impl Fn(&Node, &dyn ModuleRuntime) -> u64) -> u64 {
        let mut reach = [0u64; MAX_PLAN_COST];
        let mut longest = 0;
        for (at, node) in self.nodes.iter().enumerate() {
            let sources = node.routes.iter().chain(node.sinks.iter());
            let upstream = sources
                .filter(|route| route.temporal_block.is_none() && route.temporal_sample.is_none())
                .filter_map(|route| match route.src {
                    Src::Node(from, _) => reach.get(from as usize).copied(),
                    Src::RootAudio => None,
                });
            let own = node
                .module
                .as_deref()
                .map_or(0, |module| duration(node, module));
            let tail = upstream.max().unwrap_or(0).saturating_add(own);
            if let Some(cell) = reach.get_mut(at) {
                *cell = tail;
            }
            longest = longest.max(tail);
        }
        longest
    }

    pub(crate) fn has_slot(&self, slot: u32) -> bool {
        (slot as usize) < self.slots.len()
    }

    pub fn set_lane(&mut self, slot: u32, table: Option<Box<LaneTable>>) -> Option<Box<LaneTable>> {
        match self.slots.get_mut(slot as usize) {
            Some(slot) => slot.swap_lane(table),
            None => table,
        }
    }

    pub fn adopt(&mut self, old: &mut GraphPlan) {
        let (mut old_i, mut new_i) = (0, 0);
        while old_i < old.node_order.len() && new_i < self.node_order.len() {
            let old_idx = old.node_order[old_i] as usize;
            let new_idx = self.node_order[new_i] as usize;
            let (Some(previous), Some(node)) =
                (old.nodes.get_mut(old_idx), self.nodes.get_mut(new_idx))
            else {
                break;
            };
            let old_key = (previous.id, previous.voice.map(|at| at.voice));
            let new_key = (node.id, node.voice.map(|at| at.voice));
            match old_key.cmp(&new_key) {
                Ordering::Less => old_i += 1,
                Ordering::Greater => new_i += 1,
                Ordering::Equal => {
                    if (node.kind, node.version) == (previous.kind, previous.version) {
                        if let Some(module) = node.module.as_mut() {
                            let moved = previous
                                .module
                                .as_mut()
                                .is_some_and(|previous| module.adopt(&mut **previous));
                            if !moved {
                                module.reset();
                            }
                        }
                        for (to, from) in node.params.iter_mut().zip(previous.params.iter()) {
                            *to = *from;
                        }
                        for (to, from) in node
                            .period_params
                            .iter_mut()
                            .zip(previous.period_params.iter())
                        {
                            *to = *from;
                        }
                        let count = node.ports.len();
                        for (to, from) in node.outputs[..count]
                            .iter_mut()
                            .zip(previous.outputs.iter())
                        {
                            to.slope = from.slope;
                            to.last = from.last;
                            for event in from.events.as_slice() {
                                to.events.push(*event);
                            }
                        }
                        for (to, from) in
                            node.inputs[..count].iter_mut().zip(previous.inputs.iter())
                        {
                            to.slope = from.slope;
                            for event in &from.queue {
                                push_sorted(&mut to.queue, *event, to.limit + 1);
                            }
                        }
                        for index in 0..node.params.len() {
                            let pair = (
                                self.slots.get_mut(node.slot0 + index),
                                old.slots.get(previous.slot0 + index),
                            );
                            if let (Some(to), Some(from)) = pair {
                                to.jump_to(from.current());
                            }
                        }
                    }
                    old_i += 1;
                    new_i += 1;
                }
            }
        }
        self.adopt_regions(old);
        let (mut old_i, mut new_i) = (0, 0);
        while old_i < old.temporal_block_order.len() && new_i < self.temporal_block_order.len() {
            let old_idx = old.temporal_block_order[old_i] as usize;
            let new_idx = self.temporal_block_order[new_i] as usize;
            let (Some(prev), Some(tb)) = (
                old.temporal_blocks.get_mut(old_idx),
                self.temporal_blocks.get_mut(new_idx),
            ) else {
                break;
            };
            let old_key = (prev.src_id, prev.dst_id, prev.src_port);
            let new_key = (tb.src_id, tb.dst_id, tb.src_port);
            match old_key.cmp(&new_key) {
                Ordering::Less => old_i += 1,
                Ordering::Greater => new_i += 1,
                Ordering::Equal => {
                    tb.adopt(prev);
                    old_i += 1;
                    new_i += 1;
                }
            }
        }
        let (mut old_i, mut new_i) = (0, 0);
        while old_i < old.temporal_sample_order.len() && new_i < self.temporal_sample_order.len() {
            let old_idx = old.temporal_sample_order[old_i] as usize;
            let new_idx = self.temporal_sample_order[new_i] as usize;
            let (Some(prev), Some(ts)) = (
                old.temporal_samples.get_mut(old_idx),
                self.temporal_samples.get_mut(new_idx),
            ) else {
                break;
            };
            let old_key = (prev.src_id, prev.dst_id, prev.src_port);
            let new_key = (ts.src_id, ts.dst_id, ts.src_port);
            match old_key.cmp(&new_key) {
                Ordering::Less => old_i += 1,
                Ordering::Greater => new_i += 1,
                Ordering::Equal => {
                    ts.adopt(prev);
                    old_i += 1;
                    new_i += 1;
                }
            }
        }
        let (mut old_i, mut new_i) = (0, 0);
        while old_i < old.pdc_order.len() && new_i < self.pdc_order.len() {
            let old_idx = old.pdc_order[old_i] as usize;
            let new_idx = self.pdc_order[new_i] as usize;
            let (Some(old_key), Some(new_key)) =
                (old.pdc_keys.get(old_idx), self.pdc_keys.get(new_idx))
            else {
                break;
            };
            match (old_key.0, old_key.1).cmp(&(new_key.0, new_key.1)) {
                Ordering::Less => old_i += 1,
                Ordering::Greater => new_i += 1,
                Ordering::Equal => {
                    if let (Some(to), Some(from)) = (
                        self.pdc_delays.get_mut(new_idx),
                        old.pdc_delays.get_mut(old_idx),
                    ) {
                        to.adopt(from);
                    }
                    old_i += 1;
                    new_i += 1;
                }
            }
        }
        crate::pdc_delay::adopt_delay_slot(
            &mut self.root_in_delay,
            &mut old.root_in_delay,
            crate::pdc_delay::DEFAULT_PDC_CROSSFADE_FRAMES,
        );
        self.release_due = old.release_due;
        self.cursor = old.cursor;
        self.period = old.period;
        self.stats = old.stats;
        for out in old
            .nodes
            .iter()
            .flat_map(|node| &node.outputs[..node.ports.len()])
        {
            self.stats.dropped_events += u64::from(out.events.dropped());
        }
    }

    fn clear_events(&mut self) {
        for node in self.nodes.iter_mut() {
            let count = node.ports.len();
            for input in &mut node.inputs[..count] {
                input.queue.clear();
                input.due = 0;
            }
            for out in &mut node.outputs[..count] {
                self.stats.dropped_events += u64::from(out.events.dropped());
                out.events.clear();
            }
        }
    }

    fn deliver(&mut self, event: &Event) {
        for &(node, port) in self.notes.iter() {
            let node = self.nodes.get_mut(node as usize);
            let Some(input) = node.and_then(|node| node.inputs.get_mut(usize::from(port))) else {
                continue;
            };
            if !push_sorted(&mut input.queue, *event, input.limit) {
                self.stats.dropped_events += 1;
            }
        }
    }

    fn next_queued(&self, frame: i64) -> i64 {
        let heads = self.watch.iter().filter_map(|&(node, port)| {
            let node = self.nodes.get(node as usize)?;
            let queue = &node.inputs.get(usize::from(port))?.queue;
            let head = queue.get(queue.partition_point(|queued| queued.frame <= frame));
            head.map(|queued| queued.frame)
        });
        heads.min().unwrap_or(i64::MAX)
    }

    fn route_events(&mut self, now: i64) {
        self.voices_routed(now);
        for link in self.links.iter() {
            let (before, rest) = self.nodes.split_at_mut(link.dst as usize);
            let Some(source) = before.get(link.src as usize) else {
                continue;
            };
            let from = source.outputs.get(usize::from(link.src_port));
            let to = rest
                .first_mut()
                .and_then(|n| n.inputs.get_mut(usize::from(link.port)));
            let (Some(from), Some(to)) = (from, to) else {
                continue;
            };
            for event in from.events.as_slice() {
                if !push_sorted(&mut to.queue, *event, to.limit) {
                    self.stats.dropped_events += 1;
                }
            }
        }
        for out in self
            .nodes
            .iter_mut()
            .flat_map(|node| &mut node.outputs[..node.ports.len()])
        {
            let dropped = out.events.dropped();
            if dropped != 0 || !out.events.as_slice().is_empty() {
                self.stats.dropped_events += u64::from(dropped);
                out.events.clear();
            }
        }
    }

    fn begin_period(&mut self, at: &RunAt<'_>, frame: i64) {
        let prev_len = (self.period.len as usize).min(PERIOD);
        let jump = self.period.jump;
        if !jump && !self.temporal_blocks.is_empty() {
            for tb in self.temporal_blocks.iter_mut() {
                tb.read_audio[0][..prev_len].copy_from_slice(&tb.write_audio[0][..prev_len]);
                tb.read_audio[1][..prev_len].copy_from_slice(&tb.write_audio[1][..prev_len]);
                self.stats.sanitized += clean(&mut tb.read_audio[0][..prev_len]);
                self.stats.sanitized += clean(&mut tb.read_audio[1][..prev_len]);
                tb.write_audio[0].fill(0.0);
                tb.write_audio[1].fill(0.0);
                let mut ctrl = [tb.write_control];
                self.stats.sanitized += clean(&mut ctrl);
                tb.read_control = ctrl[0];
                tb.write_control = 0.0;
            }
        }
        let to_edge = at.anchor_end.saturating_sub(frame);
        let to_edge = if to_edge > 0 { to_edge } else { i64::MAX };
        let len = (PERIOD as i64 - frame.rem_euclid(PERIOD as i64)).min(to_edge);
        let end = frame + len;
        let timeline = if at.playing {
            at.timeline.saturating_add(end - at.frame)
        } else {
            at.timeline
        };
        self.period = Period {
            start: frame,
            end,
            len: len as u32,
            beats: at.beats.at(timeline),
            jump,
        };
        self.voices_free_idle(frame);
        self.route_events(frame);
        let regions = &self.regions;
        for node in self.nodes.iter_mut() {
            if paused(regions, node.voice) {
                continue;
            }
            for out in &mut node.outputs[..node.ports.len()] {
                out.slope.from = out.slope.to;
                out.slope.to = out.last;
                if jump {
                    out.slope.from = out.slope.to;
                }
            }
        }
        let slots = &mut self.slots;
        self.bank.drain(|slot, value| {
            if let Some(slot) = slots.get_mut(slot) {
                slot.set_target(value);
            }
        });
        for slot in self.slots.iter_mut() {
            slot.advance(timeline, self.period.len, self.rate);
        }
        for index in 0..self.nodes.len() {
            let voice = self.nodes.get(index).and_then(|node| node.voice);
            if paused(&self.regions, voice) {
                continue;
            }
            self.prepare(index, jump, false);
            if self.nodes.get(index).is_some_and(|node| !node.audio) {
                self.run_control(index, jump);
            }
        }
        self.period.jump = false;
    }

    fn prepare(&mut self, index: usize, jump: bool, force: bool) {
        let (before, rest) = self.nodes.split_at_mut(index);
        let Some(node) = rest.first_mut() else {
            return;
        };
        let Node {
            ports,
            inputs,
            params,
            period_params,
            routes,
            route_spans,
            sinks,
            sink_spans,
            slot0,
            ..
        } = node;
        for (param, slope) in params.iter_mut().enumerate() {
            let Some(slot) = self.slots.get(*slot0 + param) else {
                continue;
            };
            let list = span(sinks, sink_spans.get(param));
            slope.from = slope.to;
            if list.is_empty() {
                if slot.changed || force {
                    slope.to = slot.actual(&[]);
                }
            } else {
                let mut modulations = [Modulation {
                    source: 0.0,
                    amount: 0.0,
                }; MAX_FAN_IN];
                for (modulation, route) in modulations.iter_mut().zip(list) {
                    modulation.source = if let Some(tb_idx) = route.temporal_block {
                        self.temporal_blocks
                            .get(tb_idx as usize)
                            .map_or(0.0, |tb| tb.read_control)
                    } else if let Some(ts_idx) = route.temporal_sample {
                        self.temporal_samples
                            .get(ts_idx as usize)
                            .map_or(0.0, |ts| ts.prev_control)
                    } else {
                        slope_of(before, route.src).to
                    };
                    modulation.amount = route.amount;
                }
                slope.to = slot.actual(&modulations[..list.len().min(MAX_FAN_IN)]);
            }
            if jump {
                slope.from = slope.to;
            }
            if let Some(saved) = period_params.get_mut(param) {
                *saved = *slope;
            }
        }
        for (port, info) in ports.iter().enumerate() {
            if info.dir != Dir::In || info.domain != Domain::Control {
                continue;
            }
            let list = span(routes, route_spans.get(port));
            let value = if list.is_empty() {
                let fallback = info.fallback.and_then(|i| params.get(usize::from(i)));
                fallback.copied().unwrap_or_default()
            } else {
                list.iter().fold(Slope::default(), |sum, route| {
                    let source = if let Some(tb_idx) = route.temporal_block {
                        let v = self
                            .temporal_blocks
                            .get(tb_idx as usize)
                            .map_or(0.0, |tb| tb.read_control);
                        Slope { from: v, to: v }
                    } else if let Some(ts_idx) = route.temporal_sample {
                        let v = self
                            .temporal_samples
                            .get(ts_idx as usize)
                            .map_or(0.0, |ts| ts.prev_control);
                        Slope { from: v, to: v }
                    } else {
                        slope_of(before, route.src)
                    };
                    Slope {
                        from: sum.from + source.from * route.amount,
                        to: sum.to + source.to * route.amount,
                    }
                })
            };
            if let Some(input) = inputs.get_mut(port) {
                input.slope = value;
            }
        }
    }

    fn run_control(&mut self, index: usize, jump: bool) {
        let Period {
            start, len, beats, ..
        } = self.period;
        let frame = Frame {
            frames: len,
            offset: 0,
            length: len,
            tick: Some(Tick::new(len, beats)),
            grid: start,
        };
        let Some(node) = self.nodes.get_mut(index) else {
            return;
        };
        invoke(node, frame, None, &mut self.stats);
        for out in &mut node.outputs[..node.ports.len()] {
            out.slope.to = out.last;
            if jump {
                out.slope.from = out.slope.to;
            }
        }
        for &(port, target) in node.temporal_writes.iter() {
            if let TemporalTarget::Block(tb_idx) = target {
                if let (Some(tb), Some(out)) = (
                    self.temporal_blocks.get_mut(tb_idx as usize),
                    node.outputs.get(usize::from(port)),
                ) {
                    tb.write_control = out.last;
                }
            }
        }
    }

    fn run_block_node(
        &mut self,
        index: usize,
        cut: &Cut,
        tick: Tick,
        sidechain: Option<(&[f32], &[f32])>,
    ) {
        let voice = self.nodes.get(index).and_then(|node| node.voice);
        let slot = slot_of(&self.regions, voice).copied();
        if slot.is_some_and(|slot| slot.state == State::Free) {
            return;
        }
        let fresh = slot.is_some_and(|slot| slot.fresh);
        if fresh {
            self.prepare(index, true, true);
            if self.nodes.get(index).is_some_and(|node| !node.audio) {
                self.run_control(index, true);
                return;
            }
        }
        let (before, rest) = self.nodes.split_at_mut(index);
        let Some(node) = rest.first_mut() else {
            return;
        };
        if !node.audio {
            return;
        }
        let mut sources = Sources {
            before,
            root: &self.root_in,
            regions: &self.regions,
            temporal_blocks: &self.temporal_blocks,
            temporal_samples: &self.temporal_samples,
            pdc_delays: &mut self.pdc_delays,
            temp_audio: [[0.0; PERIOD]; 2],
        };
        gather_ports(node, &mut sources, cut);
        if let Some((input, output)) = node.reduce {
            pass(node, (input, output), cut.frames, &mut self.stats);
        } else {
            let io_frame = Frame {
                frames: cut.frames as u32,
                offset: cut.offset,
                length: cut.length,
                tick: (cut.offset == 0 || fresh).then_some(tick),
                grid: cut.frame,
            };
            invoke(node, io_frame, sidechain, &mut self.stats);
            if fresh {
                flatten_controls(node);
            }
        }
        for &(port, target) in node.temporal_writes.iter() {
            let Some(out) = node.outputs.get(usize::from(port)) else {
                continue;
            };
            match target {
                TemporalTarget::Block(tb_idx) => {
                    if let Some(tb) = self.temporal_blocks.get_mut(tb_idx as usize) {
                        if tb.is_control {
                            tb.write_control = out.last;
                        } else {
                            let off = cut.offset as usize;
                            let len = cut.frames.min(PERIOD.saturating_sub(off));
                            tb.write_audio[0][off..off + len].copy_from_slice(&out.audio[0][..len]);
                            tb.write_audio[1][off..off + len].copy_from_slice(&out.audio[1][..len]);
                        }
                    }
                }
                TemporalTarget::Sample(ts_idx) => {
                    if let Some(ts) = self.temporal_samples.get_mut(ts_idx as usize) {
                        let last_i = cut.frames.saturating_sub(1);
                        ts.prev_audio = [out.audio[0][last_i], out.audio[1][last_i]];
                        ts.prev_control = out.last;
                    }
                }
            }
        }
    }

    fn run_sample_unit(
        &mut self,
        unit_nodes: &[usize],
        cut: &Cut,
        tick: Tick,
        sidechain: Option<(&[f32], &[f32])>,
    ) {
        let mut any_active = false;
        let mut any_fresh = false;
        for &index in unit_nodes {
            let voice = self.nodes.get(index).and_then(|node| node.voice);
            let slot = slot_of(&self.regions, voice).copied();
            if !slot.is_some_and(|slot| slot.state == State::Free) {
                any_active = true;
            }
            if slot.is_some_and(|slot| slot.fresh) {
                any_fresh = true;
                self.prepare(index, true, true);
            }
        }
        if !any_active {
            return;
        }
        for s in 0..cut.frames {
            let step_offset = cut.offset + s as u32;
            let step_frame = cut.frame + s as i64;
            for &index in unit_nodes {
                let voice = self.nodes.get(index).and_then(|node| node.voice);
                if slot_of(&self.regions, voice).is_some_and(|slot| slot.state == State::Free) {
                    continue;
                }
                let (before, rest) = self.nodes.split_at_mut(index);
                let Some(node) = rest.first_mut() else {
                    continue;
                };
                // 1. Gather sample s for Audio & Control input ports.
                let Node {
                    ports,
                    inputs,
                    outputs,
                    params,
                    period_params,
                    routes,
                    route_spans,
                    sinks,
                    sink_spans,
                    slot0,
                    ..
                } = node;

                for (port_idx, info) in ports.iter().enumerate() {
                    if info.dir != Dir::In {
                        continue;
                    }
                    let Some(input) = inputs.get_mut(port_idx) else {
                        continue;
                    };
                    let route_list = span(routes, route_spans.get(port_idx));
                    match info.domain {
                        Domain::Audio => {
                            let fallback = info
                                .fallback
                                .and_then(|i| period_params.get(usize::from(i)))
                                .copied();
                            let channels = usize::from(input.channels);
                            for ch in 0..2 {
                                input.audio[ch][0] = match fallback
                                    .filter(|_| route_list.is_empty() && ch < channels)
                                {
                                    Some(slope) => ramp(slope, step_offset, cut.length, 0),
                                    None => 0.0,
                                };
                            }
                            for route in route_list {
                                let mut sample = [0.0_f32; 2];
                                let mut gain = 1.0_f32;
                                let mut skip = false;
                                if let Some(tb_idx) = route.temporal_block {
                                    if let Some(tb) = self.temporal_blocks.get(tb_idx as usize) {
                                        let off = step_offset as usize;
                                        if off < PERIOD {
                                            sample = [tb.read_audio[0][off], tb.read_audio[1][off]];
                                        }
                                    }
                                } else if let Some(ts_idx) = route.temporal_sample {
                                    if let Some(ts) = self.temporal_samples.get(ts_idx as usize) {
                                        sample = ts.prev_audio;
                                    }
                                } else {
                                    match route.src {
                                        Src::RootAudio => {
                                            sample = [self.root_in[0][s], self.root_in[1][s]];
                                        }
                                        Src::Node(src_idx, src_port) => {
                                            if let Some(origin) = before.get(src_idx as usize) {
                                                if let Some(out) =
                                                    origin.outputs.get(usize::from(src_port))
                                                {
                                                    if route.cross {
                                                        match slot_of(&self.regions, origin.voice) {
                                                            Some(slot)
                                                                if slot.state == State::Free =>
                                                            {
                                                                skip = true;
                                                            }
                                                            Some(slot)
                                                                if slot.state
                                                                    == State::Stealing =>
                                                            {
                                                                let fade =
                                                                    i64::from(STEAL_FADE_FRAMES);
                                                                let k = step_frame
                                                                    .saturating_sub(slot.since);
                                                                gain = if k < 0 {
                                                                    1.0
                                                                } else if k < fade {
                                                                    (fade - 1 - k) as f32
                                                                        / fade as f32
                                                                } else {
                                                                    0.0
                                                                };
                                                            }
                                                            _ => {}
                                                        }
                                                    }
                                                    sample = [out.audio[0][s], out.audio[1][s]];
                                                } else {
                                                    skip = true;
                                                }
                                            } else {
                                                skip = true;
                                            }
                                        }
                                    }
                                }
                                if skip {
                                    if let Some(delay_idx) = route.pdc_delay {
                                        if let Some(d) = self.pdc_delays.get_mut(delay_idx as usize)
                                        {
                                            d.process_sample(0.0, 0.0);
                                        }
                                    }
                                    continue;
                                }
                                if let Some(delay_idx) = route.pdc_delay {
                                    if let Some(d) = self.pdc_delays.get_mut(delay_idx as usize) {
                                        sample = d.process_sample(sample[0], sample[1]);
                                    }
                                }
                                let amt = route.amount * gain;
                                match route.conv {
                                    Conversion::Direct => {
                                        input.audio[0][0] += sample[0] * amt;
                                        if input.channels > 1 {
                                            input.audio[1][0] += sample[1] * amt;
                                        }
                                    }
                                    Conversion::Duplicate => {
                                        input.audio[0][0] += sample[0] * amt;
                                        input.audio[1][0] += sample[0] * amt;
                                    }
                                    Conversion::Mean => {
                                        input.audio[0][0] += (sample[0] + sample[1]) * 0.5 * amt;
                                    }
                                    Conversion::Ramp => {
                                        let v = if let Some(tb_idx) = route.temporal_block {
                                            self.temporal_blocks
                                                .get(tb_idx as usize)
                                                .map_or(0.0, |tb| tb.read_control)
                                        } else if let Some(ts_idx) = route.temporal_sample {
                                            self.temporal_samples
                                                .get(ts_idx as usize)
                                                .map_or(0.0, |ts| ts.prev_control)
                                        } else {
                                            ramp(
                                                slope_of(before, route.src),
                                                step_offset,
                                                cut.length,
                                                0,
                                            )
                                        };
                                        input.audio[0][0] += v * route.amount;
                                    }
                                    Conversion::Sample => {}
                                }
                            }
                        }
                        Domain::Control => {
                            let val = if route_list.is_empty() {
                                let fallback = info
                                    .fallback
                                    .and_then(|i| period_params.get(usize::from(i)))
                                    .copied()
                                    .unwrap_or_default();
                                ramp(fallback, step_offset, cut.length, 0)
                            } else {
                                let mut sum = 0.0_f32;
                                for route in route_list {
                                    let v = if let Some(ts_idx) = route.temporal_sample {
                                        self.temporal_samples
                                            .get(ts_idx as usize)
                                            .map_or(0.0, |ts| ts.prev_control)
                                    } else if let Some(tb_idx) = route.temporal_block {
                                        self.temporal_blocks
                                            .get(tb_idx as usize)
                                            .map_or(0.0, |tb| tb.read_control)
                                    } else if route.audio_rate_mod {
                                        match route.src {
                                            Src::RootAudio => self.root_in[0][s],
                                            Src::Node(src_idx, src_port) => before
                                                .get(src_idx as usize)
                                                .and_then(|n| n.outputs.get(usize::from(src_port)))
                                                .map_or(0.0, |out| out.audio[0][s]),
                                        }
                                    } else {
                                        ramp(
                                            slope_of(before, route.src),
                                            step_offset,
                                            cut.length,
                                            0,
                                        )
                                    };
                                    sum += v * route.amount;
                                }
                                sum
                            };
                            input.slope = Slope { from: val, to: val };
                        }
                        Domain::Event => {}
                    }
                }

                // 2. Evaluate node.params at sample s.
                for (param_idx, slope) in params.iter_mut().enumerate() {
                    let list = span(sinks, sink_spans.get(param_idx));
                    let has_fast = list
                        .iter()
                        .any(|r| r.audio_rate_mod || r.temporal_sample.is_some());
                    if has_fast {
                        if let Some(slot) = self.slots.get(*slot0 + param_idx) {
                            let mut modulations = [Modulation {
                                source: 0.0,
                                amount: 0.0,
                            }; MAX_FAN_IN];
                            for (modulation, route) in modulations.iter_mut().zip(list) {
                                modulation.source = if let Some(ts_idx) = route.temporal_sample {
                                    self.temporal_samples
                                        .get(ts_idx as usize)
                                        .map_or(0.0, |ts| ts.prev_control)
                                } else if let Some(tb_idx) = route.temporal_block {
                                    self.temporal_blocks
                                        .get(tb_idx as usize)
                                        .map_or(0.0, |tb| tb.read_control)
                                } else if route.audio_rate_mod {
                                    match route.src {
                                        Src::RootAudio => self.root_in[0][s],
                                        Src::Node(src_idx, src_port) => before
                                            .get(src_idx as usize)
                                            .and_then(|n| n.outputs.get(usize::from(src_port)))
                                            .map_or(0.0, |out| out.audio[0][s]),
                                    }
                                } else {
                                    ramp(slope_of(before, route.src), step_offset, cut.length, 0)
                                };
                                modulation.amount = route.amount;
                            }
                            let val = slot.actual_at_sample(
                                step_offset,
                                cut.length,
                                &modulations[..list.len().min(MAX_FAN_IN)],
                            );
                            *slope = Slope { from: val, to: val };
                        }
                    } else if let Some(&p_slope) = period_params.get(param_idx) {
                        let val = ramp(p_slope, step_offset, cut.length, 0);
                        *slope = Slope { from: val, to: val };
                    }
                }

                // 3. Invoke 1 sample directly into outputs[port].audio[ch][s].
                if let Some((input_p, output_p)) = node.reduce {
                    let pair = (
                        inputs.get(usize::from(input_p)),
                        outputs.get_mut(usize::from(output_p)),
                    );
                    if let (Some(from_in), Some(to_out)) = pair {
                        let top = usize::from(from_in.channels.saturating_sub(1));
                        let channels = usize::from(to_out.channels);
                        for ch in 0..channels {
                            to_out.audio[ch][s] = from_in.audio[ch.min(top)][0];
                        }
                    }
                    self.stats.sanitized += settle_sample(ports, &mut outputs[..], &[], s);
                } else {
                    let io_frame = Frame {
                        frames: 1,
                        offset: 0,
                        length: 1,
                        tick: Some(Tick::new(1, tick.beats)),
                        grid: step_frame,
                    };
                    let sc_s =
                        sidechain.and_then(|(sl, sr)| Some((sl.get(s..s + 1)?, sr.get(s..s + 1)?)));
                    invoke_sample(node, io_frame, s, s == 0, sc_s, &mut self.stats);
                }
                for out in &mut node.outputs[..node.ports.len()] {
                    out.slope = Slope {
                        from: out.last,
                        to: out.last,
                    };
                }

                // 4. Write temporal targets for sample s.
                for &(port, target) in node.temporal_writes.iter() {
                    let Some(out) = node.outputs.get(usize::from(port)) else {
                        continue;
                    };
                    match target {
                        TemporalTarget::Sample(ts_idx) => {
                            if let Some(ts) = self.temporal_samples.get_mut(ts_idx as usize) {
                                ts.prev_audio = [out.audio[0][s], out.audio[1][s]];
                                ts.prev_control = out.last;
                            }
                        }
                        TemporalTarget::Block(tb_idx) => {
                            if let Some(tb) = self.temporal_blocks.get_mut(tb_idx as usize) {
                                let off = step_offset as usize;
                                if off < PERIOD {
                                    tb.write_audio[0][off] = out.audio[0][s];
                                    tb.write_audio[1][off] = out.audio[1][s];
                                }
                                tb.write_control = out.last;
                            }
                        }
                    }
                }
            }
        }
        if any_fresh {
            for &index in unit_nodes {
                let voice = self.nodes.get(index).and_then(|node| node.voice);
                if slot_of(&self.regions, voice).is_some_and(|slot| slot.fresh) {
                    if let Some(node) = self.nodes.get_mut(index) {
                        flatten_controls(node);
                    }
                }
            }
        }
    }

    fn segment(
        &mut self,
        frame: i64,
        range: Range<usize>,
        left: &mut [f32],
        right: &mut [f32],
        sidechain: Option<(&[f32], &[f32])>,
    ) {
        let cut = Cut {
            frames: range.len(),
            offset: (frame - self.period.start) as u32,
            length: self.period.len,
            frame,
        };
        if let (Some(l), Some(r)) = (left.get(range.clone()), right.get(range.clone())) {
            for (copy, source) in self.root_in.iter_mut().zip([l, r]) {
                copy.iter_mut()
                    .zip(source)
                    .for_each(|(to, from)| *to = *from);
            }
        }
        if let Some(delay) = self.root_in_delay.as_mut() {
            let [root_l, root_r] = &mut self.root_in;
            delay.process_stereo_in_place(&mut root_l[..cut.frames], &mut root_r[..cut.frames]);
        }
        let tick = Tick::new(self.period.len, self.period.beats);
        if !self.has_sample_exec && self.temporal_blocks.is_empty() && self.pdc_delays.is_empty() {
            for index in 0..self.nodes.len() {
                self.run_block_node(index, &cut, tick, sidechain);
            }
        } else {
            for unit_idx in 0..self.exec_units.len() {
                match &self.exec_units[unit_idx] {
                    ExecUnit::Block { node } => {
                        let node = *node;
                        self.run_block_node(node, &cut, tick, sidechain);
                    }
                    ExecUnit::SampleNode { node } => {
                        let node = *node;
                        self.run_sample_unit(&[node], &cut, tick, sidechain);
                    }
                    ExecUnit::SampleScc { .. } => {
                        let nodes = std::mem::replace(
                            &mut self.exec_units[unit_idx],
                            ExecUnit::Block { node: 0 },
                        );
                        if let ExecUnit::SampleScc { nodes: list } = &nodes {
                            self.run_sample_unit(list, &cut, tick, sidechain);
                        }
                        self.exec_units[unit_idx] = nodes;
                    }
                }
            }
        }
        let mut from = Sources {
            before: &self.nodes,
            root: &self.root_in,
            regions: &self.regions,
            temporal_blocks: &self.temporal_blocks,
            temporal_samples: &self.temporal_samples,
            pdc_delays: &mut self.pdc_delays,
            temp_audio: [[0.0; PERIOD]; 2],
        };
        gather(&mut self.sink_in, &self.sink, None, &mut from, &cut);
        for (target, source) in [left, right].into_iter().zip(self.sink_in.audio.iter()) {
            if let Some(window) = target.get_mut(range.clone()) {
                window
                    .iter_mut()
                    .zip(source)
                    .for_each(|(to, from)| *to = *from);
                self.stats.sanitized += clean(window);
            }
        }
    }
}

fn gather_ports(node: &mut Node, from: &mut Sources<'_>, cut: &Cut) {
    let Node {
        ports,
        inputs,
        routes,
        route_spans,
        params,
        ..
    } = node;
    for (index, info) in ports.iter().enumerate() {
        if info.dir != Dir::In || info.domain != Domain::Audio {
            continue;
        }
        let Some(input) = inputs.get_mut(index) else {
            continue;
        };
        let fallback = info
            .fallback
            .and_then(|i| params.get(usize::from(i)))
            .copied();
        gather(
            input,
            span(routes, route_spans.get(index)),
            fallback,
            from,
            cut,
        );
    }
}

fn pass(node: &mut Node, (input, output): (u16, u16), frames: usize, stats: &mut GraphStats) {
    let Node {
        ports,
        inputs,
        outputs,
        ..
    } = node;
    let pair = (
        inputs.get(usize::from(input)),
        outputs.get_mut(usize::from(output)),
    );
    if let (Some(from), Some(to)) = pair {
        let top = usize::from(from.channels.saturating_sub(1));
        let channels = usize::from(to.channels);
        for (channel, samples) in to.audio.iter_mut().enumerate().take(channels) {
            if let Some(source) = from.audio.get(channel.min(top)) {
                let copy = samples.iter_mut().zip(source).take(frames);
                copy.for_each(|(to, from)| *to = *from);
            }
        }
    }
    stats.sanitized += settle(ports, &mut outputs[..], &[], frames);
}

#[test]
fn sanitize_partial_periods_preserves_threshold_bits_and_reset_counts() {
    let small = 1.0e-30_f32.to_bits();
    let cases = [
        0,
        1,
        small - 1,
        small,
        small + 1,
        0.25_f32.to_bits(),
        f32::MAX.to_bits(),
        f32::INFINITY.to_bits(),
        0x7f80_0001,
        0x7fc0_0033,
    ];
    for guarded in [false, true] {
        let _guard = guarded.then(purloom_dsp::DenormalGuard::enter);
        for offset in 0..2 * cases.len() {
            let input: [f32; PERIOD] = std::array::from_fn(|i| {
                let index = i + offset;
                let sign = (index as u32 & 1) << 31;
                f32::from_bits(cases[(index / 2) % cases.len()] | sign)
            });
            for len in 0..=PERIOD {
                let mut actual = input;
                let hits = clean(&mut actual[..len]);
                let mut expected = input.map(f32::to_bits);
                let mut bad = 0;
                for bits in &mut expected[..len] {
                    let magnitude = *bits & 0x7fff_ffff;
                    if magnitude >= f32::INFINITY.to_bits() {
                        bad += 1;
                        *bits = 0;
                    } else if magnitude < small {
                        *bits = 0;
                    }
                }
                assert_eq!(hits, bad);
                assert_eq!(actual.map(f32::to_bits), expected);
            }
        }
    }
}
