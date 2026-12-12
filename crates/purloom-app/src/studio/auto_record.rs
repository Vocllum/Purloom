use std::collections::BTreeMap;

use purloom_core::{
    Command, Lane, LaneId, LanePoint, Project, SegmentCurve, Shape, Target, Tick, MAX_GAIN,
    MAX_TIME, PPQ,
};

use super::{refused, Studio};
use crate::editor::Applied;

pub const DEFAULT_RDP_EPSILON: f64 = 0.005;
pub const DEFAULT_TOUCH_RETURN_TICKS: i64 = PPQ / 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AutoWriteMode {
    Off,
    #[default]
    Read,
    Touch,
    Latch,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoRecordConfig {
    /// Maximum vertical interpolation error in normalized units preserved by Ramer-Douglas-Peucker.
    pub rdp_epsilon: f64,
    /// Duration in ticks for the smooth return ramp after `Touch` release.
    pub touch_return_ticks: i64,
}

impl Default for AutoRecordConfig {
    fn default() -> Self {
        Self {
            rdp_epsilon: DEFAULT_RDP_EPSILON,
            touch_return_ticks: DEFAULT_TOUCH_RETURN_TICKS,
        }
    }
}

#[derive(Clone, Debug)]
struct PriorRecording {
    stream: Option<TargetStream>,
    armed: Option<f64>,
}

#[derive(Clone, Debug)]
struct TargetStream {
    touched: bool,
    latched: bool,
    start_tick: Tick,
    last_tick: Tick,
    last_value: f64,
    samples: Vec<(Tick, f64)>,
}

impl TargetStream {
    fn new(tick: Tick, value: f64, touched: bool, latched: bool) -> Self {
        Self {
            touched,
            latched,
            start_tick: tick,
            last_tick: tick,
            last_value: value,
            samples: vec![(tick, value)],
        }
    }

    fn push(&mut self, tick: Tick, value: f64) {
        if tick < self.start_tick {
            self.start_tick = tick;
        }
        if tick >= self.last_tick {
            self.last_tick = tick;
            self.last_value = value;
        }
        if let Some(last) = self.samples.last_mut() {
            if last.0 == tick {
                last.1 = value;
                return;
            }
        }
        self.samples.push((tick, value));
    }
}

fn normalize_f64(value: f64) -> f64 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

fn sanitize_tick(tick: Tick) -> Tick {
    Tick(tick.0.clamp(0, MAX_TIME))
}

fn sanitize_target_value(target: &Target, value: f32) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let clamped = match target {
        Target::Param(_) => f64::from(value).clamp(0.0, 1.0),
        Target::Gain(_) => f64::from(value).clamp(0.0, f64::from(MAX_GAIN)),
        Target::Pan(_) => f64::from(value).clamp(-1.0, 1.0),
    };
    Some(normalize_f64(clamped))
}

fn dedup_sorted_samples(samples: &[(Tick, f64)]) -> Vec<(Tick, f64)> {
    let mut ordered: BTreeMap<Tick, f64> = BTreeMap::new();
    for &(tick, value) in samples {
        if value.is_finite() {
            ordered.insert(sanitize_tick(tick), normalize_f64(value));
        }
    }
    ordered.into_iter().collect()
}

/// Simplifies a `(Tick, f64)` automation stream using iterative Ramer-Douglas-Peucker reduction
/// measured by exact vertical interpolation error, preserving endpoints and inflection peaks within
/// `epsilon`.
pub fn rdp_thin(points: &[(Tick, f64)], epsilon: f64) -> Vec<(Tick, f64)> {
    let cleaned = dedup_sorted_samples(points);
    let len = cleaned.len();
    if len <= 2 {
        return cleaned;
    }
    let eps = if epsilon.is_finite() {
        epsilon.max(0.0)
    } else {
        0.0
    };

    let mut keep = vec![false; len];
    keep[0] = true;
    keep[len - 1] = true;

    let mut stack = vec![(0_usize, len - 1)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let (t0, v0) = cleaned[start];
        let (t1, v1) = cleaned[end];
        let dt = (t1.0 - t0.0) as f64;

        let mut max_err = -1.0_f64;
        let mut max_idx = start;
        for (idx, &(t, v)) in cleaned.iter().enumerate().take(end).skip(start + 1) {
            let err = if dt <= 0.0 {
                (v - v0).abs()
            } else {
                let frac = (t.0 - t0.0) as f64 / dt;
                let interp = v0 + (v1 - v0) * frac;
                (v - interp).abs()
            };
            if err > max_err {
                max_err = err;
                max_idx = idx;
            }
        }

        if max_err > eps && max_idx > start && max_idx < end {
            keep[max_idx] = true;
            stack.push((start, max_idx));
            stack.push((max_idx, end));
        }
    }

    cleaned
        .into_iter()
        .enumerate()
        .filter_map(|(idx, point)| keep[idx].then_some(point))
        .collect()
}

fn leaf_target(project: &Project, target: &Target) -> Option<Target> {
    match target {
        Target::Param(addr) => project.resolve(addr).map(Target::Param),
        Target::Gain(id) | Target::Pan(id) => project.track(*id).map(|_| target.clone()),
    }
}

fn lane_for_target(project: &Project, target: &Target) -> Option<LaneId> {
    let leaf = leaf_target(project, target)?;
    project
        .lanes()
        .keys()
        .copied()
        .find(|&id| project.lane_leaf(id).as_ref() == Some(&leaf))
}

const CUSTOM_CURVE: &str = "未写入此段：录制会改变原有曲线。请在直线段内录制。";

fn touch_boundary(
    studio: &Studio,
    target: &Target,
    lane: Option<&Lane>,
    tick: Tick,
) -> Result<LanePoint, &'static str> {
    let project = studio.project();
    let point = |value: f64, shape: Shape| LanePoint {
        tick,
        value: normalize_f64(value),
        shape,
    };
    let Some(lane) = lane.filter(|l| !l.points().is_empty()) else {
        let value = match target {
            Target::Gain(id) => project.track(*id).map(|t| f64::from(t.mix.gain)),
            Target::Pan(id) => project.track(*id).map(|t| f64::from(t.mix.pan)),
            Target::Param(addr) => studio.device_param_value(addr),
        }
        .ok_or("自动化目标不可用，未写入此段。")?;
        return Ok(point(value, Shape::Linear));
    };
    let existing = lane.points();
    let next = existing.partition_point(|p| p.tick <= tick);
    if next == 0 {
        return Ok(point(existing[0].value, Shape::Linear));
    }
    let left = existing[next - 1];
    if left.tick == tick {
        return Ok(left);
    }
    let Some(right) = existing.get(next) else {
        return Ok(point(left.value, Shape::Linear));
    };
    let curve = project
        .segment_curve(&lane.target, left.tick)
        .unwrap_or_default();
    if left.shape == Shape::Hold || curve == SegmentCurve::Hold {
        return Ok(point(left.value, Shape::Hold));
    }
    if curve.tension().abs() > 1.0e-6 && left.value != right.value {
        return Err(CUSTOM_CURVE);
    }
    // Audio ramps interpolate in frames, not ticks, even across tempo changes.
    let rate = studio
        .audio()
        .and_then(|s| s.rate)
        .unwrap_or_else(|| project.preferred_sample_rate());
    let rates = project
        .tempo_map()
        .at_rate(rate)
        .map_err(|_| "采样率不可用，未写入此段。")?;
    let first = rates.frame_at(left.tick);
    let duration = rates.frame_at(right.tick) - first;
    if duration <= 0 {
        return Ok(point(left.value, Shape::Linear));
    }
    let progress = (rates.frame_at(tick) - first) as f64 / duration as f64;
    Ok(point(
        left.value + (right.value - left.value) * progress,
        Shape::Linear,
    ))
}

fn recorded_points(stream: &TargetStream, epsilon: f64) -> Vec<LanePoint> {
    rdp_thin(&stream.samples, epsilon)
        .into_iter()
        .map(|(tick, value)| LanePoint {
            tick,
            value: normalize_f64(value),
            shape: Shape::Linear,
        })
        .collect()
}

fn build_lane_command(
    project: &Project,
    target: Target,
    splice_start: Tick,
    splice_end: Tick,
    mut lane_points: Vec<LanePoint>,
) -> Option<Command> {
    if lane_points.is_empty() {
        return None;
    }

    if let Some(lane_id) = lane_for_target(project, &target) {
        if let Some(lane) = project.lane(lane_id) {
            let existing = lane.points();
            let remove_start = existing.partition_point(|p| p.tick < splice_start);
            let remove_end = existing.partition_point(|p| p.tick <= splice_end);

            if remove_start > 0 && splice_start.0 > 0 && lane_points[0].tick >= splice_start {
                let anchor_tick = Tick(splice_start.0 - 1);
                let prev = existing[remove_start - 1];
                if prev.tick < anchor_tick {
                    if let Some(base) = lane.value_at(anchor_tick).map(normalize_f64) {
                        if lane_points
                            .first()
                            .is_some_and(|first| (first.value - base).abs() > 1.0e-6)
                        {
                            lane_points.insert(
                                0,
                                LanePoint {
                                    tick: anchor_tick,
                                    value: base,
                                    shape: Shape::Linear,
                                },
                            );
                        }
                    }
                }
            }

            return Some(Command::EditLane {
                id: lane_id,
                remove: remove_start..remove_end,
                insert: lane_points,
            });
        }
    }

    Some(Command::AddLane {
        target,
        points: lane_points,
    })
}

/// Real-time automation recording session supporting `Off`, `Read`, `Touch`, `Latch`, and `Write`
/// modes with Ramer-Douglas-Peucker point thinning and single-step undoable commits.
#[derive(Clone, Debug)]
pub struct AutoRecordSession {
    mode: AutoWriteMode,
    config: AutoRecordConfig,
    transport_running: bool,
    transport_start: Option<Tick>,
    transport_stop: Option<Tick>,
    current_tick: Tick,
    armed_targets: BTreeMap<Target, f64>,
    streams: BTreeMap<Target, TargetStream>,
    prior_recordings: BTreeMap<Target, PriorRecording>,
}

impl AutoRecordSession {
    pub fn new(mode: AutoWriteMode) -> Self {
        Self::with_config(mode, AutoRecordConfig::default())
    }

    pub fn with_config(mode: AutoWriteMode, config: AutoRecordConfig) -> Self {
        Self {
            mode,
            config: AutoRecordConfig {
                rdp_epsilon: if config.rdp_epsilon.is_finite() {
                    config.rdp_epsilon.max(0.0)
                } else {
                    DEFAULT_RDP_EPSILON
                },
                touch_return_ticks: config.touch_return_ticks.max(0),
            },
            transport_running: false,
            transport_start: None,
            transport_stop: None,
            current_tick: Tick::ZERO,
            armed_targets: BTreeMap::new(),
            streams: BTreeMap::new(),
            prior_recordings: BTreeMap::new(),
        }
    }

    pub fn mode(&self) -> AutoWriteMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: AutoWriteMode) {
        if self.mode != mode {
            self.mode = mode;
            if matches!(mode, AutoWriteMode::Off | AutoWriteMode::Read) {
                self.streams.clear();
                self.prior_recordings.clear();
            }
        }
    }

    pub fn config(&self) -> AutoRecordConfig {
        self.config
    }

    pub fn set_config(&mut self, config: AutoRecordConfig) {
        self.config = AutoRecordConfig {
            rdp_epsilon: if config.rdp_epsilon.is_finite() {
                config.rdp_epsilon.max(0.0)
            } else {
                DEFAULT_RDP_EPSILON
            },
            touch_return_ticks: config.touch_return_ticks.max(0),
        };
    }

    /// Arms `target` with `initial_value` (clamped to the target's valid domain) for continuous `Write` capture.
    pub fn arm_target(&mut self, target: Target, initial_value: f32) {
        let Some(value) = sanitize_target_value(&target, initial_value) else {
            return;
        };
        self.armed_targets.insert(target.clone(), value);
        if self.mode == AutoWriteMode::Write && self.transport_running {
            let tick = self.current_tick;
            self.streams
                .entry(target)
                .or_insert_with(|| TargetStream::new(tick, value, false, true));
        }
    }

    pub fn disarm_target(&mut self, target: &Target) {
        self.armed_targets.remove(target);
    }

    pub(crate) fn disarm_missing_targets(&mut self, project: &Project) {
        self.armed_targets
            .retain(|target, _| leaf_target(project, target).is_some());
    }

    pub fn is_armed(&self, target: &Target) -> bool {
        self.armed_targets.contains_key(target)
    }

    pub(crate) fn begin_group_target(&mut self, target: &Target) {
        self.prior_recordings
            .entry(target.clone())
            .or_insert_with(|| PriorRecording {
                stream: self.streams.remove(target),
                armed: self.armed_targets.get(target).copied(),
            });
    }

    pub(crate) fn finish_group_targets(&mut self, cancel: bool) {
        for (target, before) in std::mem::take(&mut self.prior_recordings) {
            if cancel {
                self.streams.remove(&target);
                if let Some(value) = before.armed {
                    self.armed_targets.insert(target.clone(), value);
                } else {
                    self.armed_targets.remove(&target);
                }
            }
            if let Some(mut stream) = before.stream {
                if let Some(gesture) = self.streams.remove(&target) {
                    stream.touched = gesture.touched;
                    stream.latched |= gesture.latched;
                    for (tick, value) in gesture.samples {
                        stream.push(tick, value);
                    }
                }
                self.streams.insert(target, stream);
            }
        }
    }

    pub fn is_touched(&self, target: &Target) -> bool {
        self.streams
            .get(target)
            .is_some_and(|stream| stream.touched)
    }

    pub(crate) fn discard_touch(&mut self, target: &Target) {
        self.streams.remove(target);
    }

    pub fn is_latched(&self, target: &Target) -> bool {
        self.streams
            .get(target)
            .is_some_and(|stream| stream.latched)
    }

    pub(crate) fn has_pending_target(&self, matches: impl Fn(&Target) -> bool) -> bool {
        self.streams.keys().any(matches)
    }

    pub fn pending_sample_count(&self, target: &Target) -> usize {
        self.streams
            .get(target)
            .map_or(0, |stream| stream.samples.len())
    }

    pub fn clear(&mut self) {
        self.streams.clear();
        self.prior_recordings.clear();
        self.transport_running = false;
        self.transport_start = None;
        self.transport_stop = None;
    }

    pub fn start_transport(&mut self, tick: Tick) {
        let start = sanitize_tick(tick);
        self.transport_running = true;
        self.transport_start = Some(start);
        self.transport_stop = None;
        self.current_tick = start;
        if self.mode == AutoWriteMode::Write {
            for (target, &initial) in &self.armed_targets {
                self.streams
                    .entry(target.clone())
                    .or_insert_with(|| TargetStream::new(start, initial, false, true));
            }
        }
    }

    pub fn advance_transport(&mut self, tick: Tick) {
        let tick = sanitize_tick(tick);
        if tick > self.current_tick {
            self.current_tick = tick;
        }
    }

    pub fn stop_transport(&mut self, tick: Tick) {
        let stop = sanitize_tick(tick);
        self.transport_running = false;
        self.transport_stop = Some(stop);
        if stop > self.current_tick {
            self.current_tick = stop;
        }
    }

    pub fn begin_touch(&mut self, target: Target, tick: Tick, value: f32) {
        if matches!(self.mode, AutoWriteMode::Off | AutoWriteMode::Read) {
            return;
        }
        let Some(clamped) = sanitize_target_value(&target, value) else {
            return;
        };
        let tick = sanitize_tick(tick);
        if tick > self.current_tick {
            self.current_tick = tick;
        }
        let latched = matches!(self.mode, AutoWriteMode::Latch | AutoWriteMode::Write);
        match self.streams.get_mut(&target) {
            Some(stream) => {
                stream.touched = true;
                stream.latched |= latched;
                stream.push(tick, clamped);
            }
            None => {
                self.streams
                    .insert(target, TargetStream::new(tick, clamped, true, latched));
            }
        }
    }

    pub fn record_sample(&mut self, target: Target, tick: Tick, value: f32) {
        if matches!(self.mode, AutoWriteMode::Off | AutoWriteMode::Read) {
            return;
        }
        let Some(clamped) = sanitize_target_value(&target, value) else {
            return;
        };
        let tick = sanitize_tick(tick);
        if tick > self.current_tick {
            self.current_tick = tick;
        }

        match self.mode {
            AutoWriteMode::Off | AutoWriteMode::Read => {}
            AutoWriteMode::Touch => {
                if let Some(stream) = self.streams.get_mut(&target) {
                    if stream.touched {
                        stream.push(tick, clamped);
                    }
                }
            }
            AutoWriteMode::Latch => match self.streams.get_mut(&target) {
                Some(stream) => {
                    stream.latched = true;
                    stream.push(tick, clamped);
                }
                None => {
                    self.streams
                        .insert(target, TargetStream::new(tick, clamped, true, true));
                }
            },
            AutoWriteMode::Write => {
                if let Some(entry) = self.armed_targets.get_mut(&target) {
                    *entry = clamped;
                }
                match self.streams.get_mut(&target) {
                    Some(stream) => {
                        stream.latched = true;
                        stream.push(tick, clamped);
                    }
                    None => {
                        self.streams
                            .insert(target, TargetStream::new(tick, clamped, true, true));
                    }
                }
            }
        }
    }

    /// Ends touch on `target` at `tick`.
    /// - In `Touch` mode, appends a smooth return ramp back to the underlying lane value,
    ///   runs `rdp_thin`, and commits the gesture as one atomic undoable `Command::Batch`.
    /// - In `Latch` / `Write` modes, releases touch while holding the last written value until
    ///   `flush_to_studio`.
    /// - In `Off` / `Read` modes, performs no mutation.
    pub fn end_touch(&mut self, studio: &mut Studio, target: &Target, tick: Tick) -> Applied {
        let tick = sanitize_tick(tick);
        if tick > self.current_tick {
            self.current_tick = tick;
        }
        match self.mode {
            AutoWriteMode::Off | AutoWriteMode::Read => Applied::default(),
            AutoWriteMode::Latch | AutoWriteMode::Write => {
                if let Some(stream) = self.streams.get_mut(target) {
                    stream.touched = false;
                    if tick > stream.last_tick {
                        stream.push(tick, stream.last_value);
                    }
                }
                Applied::default()
            }
            AutoWriteMode::Touch => {
                let Some(mut stream) = self.streams.remove(target) else {
                    return Applied::default();
                };
                if !studio.is_open() {
                    return refused();
                }
                let end_tick = tick.max(stream.last_tick);
                if end_tick > stream.last_tick {
                    stream.push(end_tick, stream.last_value);
                }
                match self.build_touch_command(studio, target.clone(), &stream, end_tick) {
                    Ok(Some(command)) => studio.commit(Command::Batch(vec![command])),
                    Ok(None) => Applied::default(),
                    Err(error) => Applied::failed(&error),
                }
            }
        }
    }

    /// Flushes all pending recorded streams (`Latch`, `Write`, or active `Touch`) to `studio`
    /// as ONE atomic undoable `Command::Batch`.
    pub fn flush_to_studio(&mut self, studio: &mut Studio) -> Applied {
        if matches!(self.mode, AutoWriteMode::Off | AutoWriteMode::Read) {
            self.streams.clear();
            return Applied::default();
        }
        if !studio.is_open() {
            return refused();
        }

        let stop_tick = self.effective_stop_tick();
        if self.mode == AutoWriteMode::Write {
            if let Some(start_tick) = self.transport_start {
                for (target, &initial) in &self.armed_targets {
                    self.streams
                        .entry(target.clone())
                        .or_insert_with(|| TargetStream::new(start_tick, initial, false, true));
                }
            }
        }

        self.transport_running = false;
        self.transport_start = None;
        self.transport_stop = None;
        for stream in self.streams.values_mut() {
            if stop_tick > stream.last_tick {
                stream.push(stop_tick, stream.last_value);
            }
        }

        let mut commands = Vec::with_capacity(self.streams.len());
        for (target, stream) in &self.streams {
            let cmd = match self.mode {
                AutoWriteMode::Off | AutoWriteMode::Read => None,
                AutoWriteMode::Touch => {
                    match self.build_touch_command(studio, target.clone(), stream, stream.last_tick)
                    {
                        Ok(command) => command,
                        Err(error) => return Applied::failed(&error),
                    }
                }
                AutoWriteMode::Latch | AutoWriteMode::Write => build_lane_command(
                    studio.project(),
                    target.clone(),
                    stream.start_tick,
                    stream.last_tick,
                    recorded_points(stream, self.config.rdp_epsilon),
                ),
            };
            if let Some(command) = cmd {
                commands.push(command);
            }
        }

        let applied = if commands.is_empty() {
            Applied::default()
        } else {
            studio.commit(Command::Batch(commands))
        };
        if applied.changed || applied.message.is_none() {
            self.streams.clear();
        }
        applied
    }

    fn effective_stop_tick(&self) -> Tick {
        self.transport_stop
            .unwrap_or(self.current_tick)
            .max(self.current_tick)
    }

    fn build_touch_command(
        &self,
        studio: &Studio,
        target: Target,
        stream: &TargetStream,
        end_tick: Tick,
    ) -> Result<Option<Command>, &'static str> {
        let mut points = recorded_points(stream, self.config.rdp_epsilon);
        if points.is_empty() {
            return Ok(None);
        }
        let project = studio.project();
        let lane = lane_for_target(project, &target).and_then(|id| project.lane(id));
        let start = stream.start_tick;
        let end = Tick(
            end_tick
                .0
                .saturating_add(self.config.touch_return_ticks)
                .min(MAX_TIME),
        );
        let effective = lane.map_or(&target, |l| &l.target);
        if project.curve_lane(effective).is_some_and(|ext| {
            ext.segments
                .range(start..end)
                .any(|(_, curve)| *curve != SegmentCurve::Linear)
        }) {
            return Err(CUSTOM_CURVE);
        }
        if start.0 > 0 {
            let anchor = Tick(start.0 - 1);
            let exists = lane.is_some_and(|lane| {
                lane.points()
                    .binary_search_by_key(&anchor, |p| p.tick)
                    .is_ok()
            });
            if !exists {
                points.insert(0, touch_boundary(studio, &target, lane, anchor)?);
            }
        }
        if end > end_tick {
            points.push(touch_boundary(studio, &target, lane, end)?);
        }
        Ok(build_lane_command(project, target, start, end, points))
    }
}

impl Studio {
    pub(crate) fn cancel_parameter_group(&mut self, targets: &[purloom_core::Addr]) -> Applied {
        self.edit(|_, project, history| {
            if let Err(error) = history.cancel_group(project) {
                return Applied::failed(&error);
            }
            let mut result = Applied::default();
            for addr in targets {
                if let Some((leaf, value)) = crate::device_params::resolve(project, addr) {
                    result.changes.params.push((Target::Param(leaf), value));
                }
            }
            result.changed = !result.changes.params.is_empty();
            result
        })
    }

    /// Creates a new automation recording session in `mode`.
    pub fn begin_auto_record(&self, mode: AutoWriteMode) -> AutoRecordSession {
        AutoRecordSession::new(mode)
    }

    /// Flushes an active `AutoRecordSession` into this studio as one atomic undoable batch.
    pub fn flush_auto_record(&mut self, session: &mut AutoRecordSession) -> Applied {
        session.flush_to_studio(self)
    }
}
