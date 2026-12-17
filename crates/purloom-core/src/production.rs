use std::collections::{BTreeMap, BTreeSet};

use crate::model::{within_cap, Device};
use crate::{
    ClipId, DeviceId, Error, InvariantViolation, LaneId, LauncherClip, NoteId, Panel, PanelId,
    ParamKey, Project, RateMap, Result, Shape, Target, Tick, TrackId, MAX_CLIPS, MAX_LANES,
    MAX_NOTES_PER_PROJECT, MAX_NOTE_VELOCITY, MAX_TIME, MAX_TRACKS, PPQ,
};

pub const CLIP_GAIN_MIN_DB: f32 = -60.0;
pub const CLIP_GAIN_MAX_DB: f32 = 24.0;
pub const CLIP_PITCH_MIN_SEMITONES: f32 = -48.0;
pub const CLIP_PITCH_MAX_SEMITONES: f32 = 48.0;

pub const NOTE_PITCH_BEND_MIN_CENTS: f32 = -4_800.0;
pub const NOTE_PITCH_BEND_MAX_CENTS: f32 = 4_800.0;
pub const NOTE_GAIN_MIN_DB: f32 = -60.0;
pub const NOTE_GAIN_MAX_DB: f32 = 24.0;
pub const MAX_EXPR_BREAKPOINTS: usize = 256;

pub const MAX_WARP_PINS_PER_CLIP: usize = 4_096;

pub const MAX_SURFACE_COLUMNS: u16 = 64;
pub const MAX_SURFACE_ROWS: u16 = 64;
pub const MAX_SURFACE_CONTROLS: usize = 256;
pub const MAX_SURFACE_LABEL_BYTES: usize = 128;
pub const MAX_CURVE_SEGMENTS_PER_LANE: usize = 65_536;
pub const MAX_PRODUCTION_SURFACES: usize = 4_096;

fn normalize_f32(value: f32) -> f32 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

fn sanitize_range_f32(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        normalize_f32(value.clamp(min, max))
    } else {
        normalize_f32(fallback)
    }
}

fn validate_range_f32(value: f32, min: f32, max: f32, violation: InvariantViolation) -> Result<()> {
    if !value.is_finite() || !(min..=max).contains(&value) {
        return Err(Error::InvariantViolation(violation));
    }
    if normalize_f32(value).to_bits() != value.to_bits() {
        return Err(Error::InvariantViolation(violation));
    }
    Ok(())
}

/// Clamps fade curvature to `[-1.0, 1.0]`, replacing non-finite values with `0.0`.
pub fn clamp_fade_curve(curve: f32) -> f32 {
    sanitize_range_f32(curve, -1.0, 1.0, 0.0)
}

/// Evaluates clip fade gain in `[0.0, 1.0]` for normalized fade progress `t` in `[0.0, 1.0]`.
/// Matches `purloom-ui` fade curvature math (`2.0^(-2.5 * k)`).
pub fn eval_fade_gain(t: f32, curve: f32) -> f32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let k = clamp_fade_curve(curve);
    if k.abs() <= 1.0e-6 {
        return t;
    }
    let exp = 2.0_f32.powf(-2.5 * k);
    t.powf(exp).clamp(0.0, 1.0)
}

/// G2: Non-destructive per-clip mix, mute, fade, loop, reverse, and pitch properties.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipMixProps {
    pub fade_in_ticks: Tick,
    pub fade_out_ticks: Tick,
    pub fade_in_curve: f32,
    pub fade_out_curve: f32,
    pub gain_db: f32,
    pub loop_enabled: bool,
    pub loop_length_ticks: Option<Tick>,
    pub reverse: bool,
    pub pitch_semitones: f32,
    pub muted: bool,
}

impl Default for ClipMixProps {
    fn default() -> Self {
        Self {
            fade_in_ticks: Tick(0),
            fade_out_ticks: Tick(0),
            fade_in_curve: 0.0,
            fade_out_curve: 0.0,
            gain_db: 0.0,
            loop_enabled: false,
            loop_length_ticks: None,
            reverse: false,
            pitch_semitones: 0.0,
            muted: false,
        }
    }
}

impl ClipMixProps {
    pub fn is_default(&self) -> bool {
        self.fade_in_ticks == Tick(0)
            && self.fade_out_ticks == Tick(0)
            && self.fade_in_curve == 0.0
            && self.fade_out_curve == 0.0
            && self.gain_db == 0.0
            && !self.loop_enabled
            && self.loop_length_ticks.is_none()
            && !self.reverse
            && self.pitch_semitones == 0.0
            && !self.muted
    }

    pub fn with_fades_clamped_to(mut self, length: Tick) -> Self {
        let cap = length.0.max(0);
        self.fade_in_ticks.0 = self.fade_in_ticks.0.clamp(0, cap);
        self.fade_out_ticks.0 = self.fade_out_ticks.0.clamp(0, cap);
        self
    }

    pub fn split_at_lengths(self, left_len: Tick, right_len: Tick) -> (Self, Self) {
        let mut left = self.with_fades_clamped_to(left_len);
        left.fade_out_ticks = Tick(
            self.fade_out_ticks
                .0
                .saturating_sub(right_len.0.max(0))
                .clamp(0, left_len.0.max(0)),
        );
        let mut right = self.with_fades_clamped_to(right_len);
        right.fade_in_ticks = Tick(
            self.fade_in_ticks
                .0
                .saturating_sub(left_len.0.max(0))
                .clamp(0, right_len.0.max(0)),
        );
        (left, right)
    }

    pub fn sanitized(self) -> Self {
        Self {
            fade_in_ticks: Tick(self.fade_in_ticks.0.clamp(0, MAX_TIME)),
            fade_out_ticks: Tick(self.fade_out_ticks.0.clamp(0, MAX_TIME)),
            fade_in_curve: sanitize_range_f32(self.fade_in_curve, -1.0, 1.0, 0.0),
            fade_out_curve: sanitize_range_f32(self.fade_out_curve, -1.0, 1.0, 0.0),
            gain_db: sanitize_range_f32(self.gain_db, CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB, 0.0),
            loop_enabled: self.loop_enabled,
            loop_length_ticks: self
                .loop_length_ticks
                .filter(|len| len.0 > 0)
                .map(|len| Tick(len.0.min(MAX_TIME))),
            reverse: self.reverse,
            pitch_semitones: sanitize_range_f32(
                self.pitch_semitones,
                CLIP_PITCH_MIN_SEMITONES,
                CLIP_PITCH_MAX_SEMITONES,
                0.0,
            ),
            muted: self.muted,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !(0..=MAX_TIME).contains(&self.fade_in_ticks.0)
            || !(0..=MAX_TIME).contains(&self.fade_out_ticks.0)
        {
            return Err(Error::InvariantViolation(InvariantViolation::ClipMixProps));
        }
        if let Some(loop_len) = self.loop_length_ticks {
            if !(1..=MAX_TIME).contains(&loop_len.0) {
                return Err(Error::InvariantViolation(InvariantViolation::ClipMixProps));
            }
        }
        validate_range_f32(
            self.fade_in_curve,
            -1.0,
            1.0,
            InvariantViolation::ClipMixProps,
        )?;
        validate_range_f32(
            self.fade_out_curve,
            -1.0,
            1.0,
            InvariantViolation::ClipMixProps,
        )?;
        validate_range_f32(
            self.gain_db,
            CLIP_GAIN_MIN_DB,
            CLIP_GAIN_MAX_DB,
            InvariantViolation::ClipMixProps,
        )?;
        validate_range_f32(
            self.pitch_semitones,
            CLIP_PITCH_MIN_SEMITONES,
            CLIP_PITCH_MAX_SEMITONES,
            InvariantViolation::ClipMixProps,
        )?;
        Ok(())
    }
}

/// Clamps segment curve tension to `[-1.0, 1.0]`, replacing non-finite values with `0.0`.
pub fn clamp_curve_tension(tension: f32) -> f32 {
    sanitize_range_f32(tension, -1.0, 1.0, 0.0)
}

/// G12: Automation and expression segment interpolation curve.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SegmentCurve {
    #[default]
    Linear,
    Hold,
    /// Power/exponential curve with tension in `[-1.0, 1.0]`.
    Curve {
        tension: f32,
    },
    /// Symmetric S-curve easing with tension in `[-1.0, 1.0]`.
    SCurve {
        tension: f32,
    },
}

impl SegmentCurve {
    pub fn tension(self) -> f32 {
        match self {
            Self::Linear | Self::Hold => 0.0,
            Self::Curve { tension } | Self::SCurve { tension } => clamp_curve_tension(tension),
        }
    }

    pub fn sanitized(self) -> Self {
        match self {
            Self::Linear => Self::Linear,
            Self::Hold => Self::Hold,
            Self::Curve { tension } => Self::Curve {
                tension: clamp_curve_tension(tension),
            },
            Self::SCurve { tension } => Self::SCurve {
                tension: clamp_curve_tension(tension),
            },
        }
    }

    pub fn validate(self) -> Result<()> {
        match self {
            Self::Linear | Self::Hold => Ok(()),
            Self::Curve { tension } | Self::SCurve { tension } => {
                validate_range_f32(tension, -1.0, 1.0, InvariantViolation::SegmentCurve)
            }
        }
    }
}

/// Evaluates normalized curve progress `u ∈ [0.0, 1.0]` at normalized segment position `t ∈ [0.0, 1.0]`.
/// Matches `purloom-ui` `eval_segment` math.
pub fn eval_curve_progress(t: f64, curve: SegmentCurve) -> f64 {
    if !t.is_finite() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    match curve {
        SegmentCurve::Linear => t,
        SegmentCurve::Hold => 0.0,
        SegmentCurve::Curve { tension } => {
            let k = f64::from(clamp_curve_tension(tension));
            if k.abs() <= 1.0e-6 {
                return t;
            }
            let exp = 2.0_f64.powf(-3.0 * k);
            t.powf(exp).clamp(0.0, 1.0)
        }
        SegmentCurve::SCurve { tension } => {
            let k = f64::from(clamp_curve_tension(tension));
            if k.abs() <= 1.0e-6 {
                return t;
            }
            let p = 2.0_f64.powf(3.0 * k);
            if t <= 0.5 {
                (0.5 * (2.0 * t).powf(p)).clamp(0.0, 1.0)
            } else {
                (1.0 - 0.5 * (2.0 * (1.0 - t)).powf(p)).clamp(0.0, 1.0)
            }
        }
    }
}

/// Evaluates an automation segment between `y0` and `y1` at normalized position `t ∈ [0.0, 1.0]`.
/// Guaranteed monotonic, bounded to `[min(y0, y1), max(y0, y1)]`, and NaN/Inf safe.
pub fn eval_curve_segment(t: f64, y0: f64, y1: f64, curve: SegmentCurve) -> f64 {
    let a = if y0.is_finite() { y0 } else { 0.0 };
    let b = if y1.is_finite() { y1 } else { 0.0 };
    if !t.is_finite() || t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    match curve {
        SegmentCurve::Hold => a,
        _ => {
            let u = eval_curve_progress(t, curve);
            let value = a + (b - a) * u;
            value.clamp(a.min(b), a.max(b))
        }
    }
}

/// G12: Companion curve shape table for an automation target, keyed by segment start tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CurveLaneExt {
    pub segments: BTreeMap<Tick, SegmentCurve>,
}

impl CurveLaneExt {
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        if self.segments.len() > MAX_CURVE_SEGMENTS_PER_LANE {
            return Err(Error::LimitExceeded("curve segments per lane"));
        }
        for (&tick, &curve) in &self.segments {
            if !(0..=MAX_TIME).contains(&tick.0) {
                return Err(Error::InvariantViolation(InvariantViolation::SegmentCurve));
            }
            curve.validate()?;
        }
        Ok(())
    }
}

/// G11: A single time-offset breakpoint in a per-note MPE expression envelope.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExprBreakpoint {
    pub offset_ticks: Tick,
    pub value: f32,
    pub curve: SegmentCurve,
}

impl ExprBreakpoint {
    pub fn new(offset_ticks: Tick, value: f32) -> Self {
        Self {
            offset_ticks,
            value,
            curve: SegmentCurve::Linear,
        }
    }
}

fn sanitize_envelope(
    mut points: Vec<ExprBreakpoint>,
    min: f32,
    max: f32,
    fallback: f32,
) -> Vec<ExprBreakpoint> {
    for point in &mut points {
        point.offset_ticks = Tick(point.offset_ticks.0.clamp(0, MAX_TIME));
        point.value = sanitize_range_f32(point.value, min, max, fallback);
        point.curve = point.curve.sanitized();
    }
    points.sort_by_key(|point| point.offset_ticks);
    let mut deduped: Vec<ExprBreakpoint> = Vec::with_capacity(points.len());
    for point in points {
        if let Some(last) = deduped.last_mut() {
            if last.offset_ticks == point.offset_ticks {
                *last = point;
                continue;
            }
        }
        deduped.push(point);
    }
    deduped.truncate(MAX_EXPR_BREAKPOINTS);
    deduped
}

fn validate_envelope(points: &[ExprBreakpoint], min: f32, max: f32) -> Result<()> {
    if points.len() > MAX_EXPR_BREAKPOINTS {
        return Err(Error::LimitExceeded("expression breakpoints per note"));
    }
    let mut prev: Option<Tick> = None;
    for point in points {
        if !(0..=MAX_TIME).contains(&point.offset_ticks.0) {
            return Err(Error::InvariantViolation(
                InvariantViolation::NoteExpression,
            ));
        }
        if prev.is_some_and(|tick| tick >= point.offset_ticks) {
            return Err(Error::InvariantViolation(
                InvariantViolation::NoteExpression,
            ));
        }
        validate_range_f32(point.value, min, max, InvariantViolation::NoteExpression)?;
        point.curve.validate()?;
        prev = Some(point.offset_ticks);
    }
    Ok(())
}

type EnvelopeContinuation = (Vec<ExprBreakpoint>, bool);

const MIN_EXPR_SPLIT_TICK_GAP: i64 = {
    let ticks_per_minute = PPQ * crate::Tempo::MAX_MILLI_BPM as i64;
    let frames_per_minute = 60_000 * crate::MIN_SAMPLE_RATE as i64;
    (ticks_per_minute + frames_per_minute - 1) / frames_per_minute
};

fn split_envelope_exact(
    points: &[ExprBreakpoint],
    base: f32,
    cut: Tick,
    end: Tick,
) -> Option<EnvelopeContinuation> {
    let gap = MIN_EXPR_SPLIT_TICK_GAP;
    let first = points.partition_point(|point| point.offset_ticks < cut);
    if points
        .windows(2)
        .any(|pair| pair[1].offset_ticks.0 - pair[0].offset_ticks.0 < gap)
        || points.iter().any(|point| {
            let distance = (point.offset_ticks.0 - cut.0).abs();
            distance != 0 && distance < gap
        })
    {
        return None;
    }

    let clear_left = first == 0 && points.len() == 1;
    if clear_left && (base != 0.0 || end.0 - points[0].offset_ticks.0 < gap) {
        return None;
    }
    let next = points.get(first);
    let seed = if first > 0 && next.is_none_or(|point| point.offset_ticks != cut) {
        let previous = points[first - 1];
        if next.is_some() && previous.curve != SegmentCurve::Hold {
            return None;
        }
        Some(ExprBreakpoint {
            offset_ticks: Tick::ZERO,
            ..previous
        })
    } else {
        None
    };
    let right = seed
        .into_iter()
        .chain(points[first..].iter().map(|point| ExprBreakpoint {
            offset_ticks: point.offset_ticks - cut,
            ..*point
        }))
        .collect();
    Some((right, clear_left))
}

/// G11: Per-note MPE & expression metadata keyed by `NoteId`.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteExpression {
    pub release_velocity: u8,
    pub pitch_bend_cents: f32,
    pub timbre: f32,
    pub pressure: f32,
    pub pan: f32,
    pub gain_db: f32,
    pub chance: f32,
    pub pitch_envelope: Vec<ExprBreakpoint>,
    pub pressure_envelope: Vec<ExprBreakpoint>,
    pub timbre_envelope: Vec<ExprBreakpoint>,
}

impl Default for NoteExpression {
    fn default() -> Self {
        Self {
            release_velocity: 64,
            pitch_bend_cents: 0.0,
            timbre: 0.0,
            pressure: 0.0,
            pan: 0.0,
            gain_db: 0.0,
            chance: 1.0,
            pitch_envelope: Vec::new(),
            pressure_envelope: Vec::new(),
            timbre_envelope: Vec::new(),
        }
    }
}

impl NoteExpression {
    /// Keeps the original curves when a continuation cannot be represented without changing them.
    pub(crate) fn split_at_exact(&self, cut: Tick, end: Tick) -> Option<(Option<Self>, Self)> {
        if cut.0 < MIN_EXPR_SPLIT_TICK_GAP || end.0 - cut.0 < MIN_EXPR_SPLIT_TICK_GAP {
            return None;
        }
        let (pitch_envelope, clear_pitch) =
            split_envelope_exact(&self.pitch_envelope, self.pitch_bend_cents, cut, end)?;
        let (pressure_envelope, clear_pressure) =
            split_envelope_exact(&self.pressure_envelope, self.pressure, cut, end)?;
        let (timbre_envelope, clear_timbre) =
            split_envelope_exact(&self.timbre_envelope, self.timbre, cut, end)?;
        let left = (clear_pitch || clear_pressure || clear_timbre).then(|| {
            let mut left = self.clone();
            if clear_pitch {
                left.pitch_envelope.clear();
            }
            if clear_pressure {
                left.pressure_envelope.clear();
            }
            if clear_timbre {
                left.timbre_envelope.clear();
            }
            left
        });
        let mut right = self.clone();
        right.pitch_envelope = pitch_envelope;
        right.pressure_envelope = pressure_envelope;
        right.timbre_envelope = timbre_envelope;
        Some((left, right))
    }

    pub fn is_default(&self) -> bool {
        self.release_velocity == 64
            && self.pitch_bend_cents == 0.0
            && self.timbre == 0.0
            && self.pressure == 0.0
            && self.pan == 0.0
            && self.gain_db == 0.0
            && self.chance == 1.0
            && self.pitch_envelope.is_empty()
            && self.pressure_envelope.is_empty()
            && self.timbre_envelope.is_empty()
    }

    pub fn sanitized(self) -> Self {
        Self {
            release_velocity: self.release_velocity.min(MAX_NOTE_VELOCITY),
            pitch_bend_cents: sanitize_range_f32(
                self.pitch_bend_cents,
                NOTE_PITCH_BEND_MIN_CENTS,
                NOTE_PITCH_BEND_MAX_CENTS,
                0.0,
            ),
            timbre: sanitize_range_f32(self.timbre, 0.0, 1.0, 0.0),
            pressure: sanitize_range_f32(self.pressure, 0.0, 1.0, 0.0),
            pan: sanitize_range_f32(self.pan, -1.0, 1.0, 0.0),
            gain_db: sanitize_range_f32(self.gain_db, NOTE_GAIN_MIN_DB, NOTE_GAIN_MAX_DB, 0.0),
            chance: sanitize_range_f32(self.chance, 0.0, 1.0, 1.0),
            pitch_envelope: sanitize_envelope(
                self.pitch_envelope,
                NOTE_PITCH_BEND_MIN_CENTS,
                NOTE_PITCH_BEND_MAX_CENTS,
                0.0,
            ),
            pressure_envelope: sanitize_envelope(self.pressure_envelope, 0.0, 1.0, 0.0),
            timbre_envelope: sanitize_envelope(self.timbre_envelope, 0.0, 1.0, 0.0),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.release_velocity > MAX_NOTE_VELOCITY {
            return Err(Error::InvariantViolation(
                InvariantViolation::NoteExpression,
            ));
        }
        validate_range_f32(
            self.pitch_bend_cents,
            NOTE_PITCH_BEND_MIN_CENTS,
            NOTE_PITCH_BEND_MAX_CENTS,
            InvariantViolation::NoteExpression,
        )?;
        validate_range_f32(self.timbre, 0.0, 1.0, InvariantViolation::NoteExpression)?;
        validate_range_f32(self.pressure, 0.0, 1.0, InvariantViolation::NoteExpression)?;
        validate_range_f32(self.pan, -1.0, 1.0, InvariantViolation::NoteExpression)?;
        validate_range_f32(
            self.gain_db,
            NOTE_GAIN_MIN_DB,
            NOTE_GAIN_MAX_DB,
            InvariantViolation::NoteExpression,
        )?;
        validate_range_f32(self.chance, 0.0, 1.0, InvariantViolation::NoteExpression)?;
        validate_envelope(
            &self.pitch_envelope,
            NOTE_PITCH_BEND_MIN_CENTS,
            NOTE_PITCH_BEND_MAX_CENTS,
        )?;
        validate_envelope(&self.pressure_envelope, 0.0, 1.0)?;
        validate_envelope(&self.timbre_envelope, 0.0, 1.0)?;
        Ok(())
    }
}

/// G13: Time-stretch / warp algorithm selector for an audio clip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WarpStretchMode {
    #[default]
    Off,
    Uniform,
    RePitch,
    Beats,
    Monophonic,
    Polyphonic,
    Texture,
}

/// G13: Anchors a source audio frame to a musical song tick inside a clip warp map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WarpPin {
    pub source_frame: u64,
    pub song_tick: Tick,
    pub locked: bool,
}

/// G13: Serializable audio clip warp specification and monotonic warp pins.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipWarpSpec {
    pub mode: WarpStretchMode,
    pub pins: Vec<WarpPin>,
}

impl ClipWarpSpec {
    pub fn is_default(&self) -> bool {
        self.mode == WarpStretchMode::Off && self.pins.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        if self.pins.len() > MAX_WARP_PINS_PER_CLIP {
            return Err(Error::LimitExceeded("warp pins per clip"));
        }
        let mut prev: Option<WarpPin> = None;
        for &pin in &self.pins {
            if !(0..=MAX_TIME).contains(&pin.song_tick.0) || pin.source_frame > MAX_TIME as u64 {
                return Err(Error::InvariantViolation(InvariantViolation::WarpPinOrder));
            }
            if let Some(last) = prev {
                if pin.source_frame <= last.source_frame || pin.song_tick <= last.song_tick {
                    return Err(Error::InvariantViolation(InvariantViolation::WarpPinOrder));
                }
            }
            prev = Some(pin);
        }
        Ok(())
    }

    /// Piecewise-linear mapping from musical tick to source audio frame when >= 2 pins exist.
    pub fn map_tick_to_source_frame(&self, tick: Tick) -> Option<f64> {
        if self.pins.len() < 2 {
            return self.pins.first().map(|pin| pin.source_frame as f64);
        }
        if tick <= self.pins[0].song_tick {
            return Some(self.pins[0].source_frame as f64);
        }
        let last = self.pins[self.pins.len() - 1];
        if tick >= last.song_tick {
            return Some(last.source_frame as f64);
        }
        let idx = self.pins.partition_point(|pin| pin.song_tick <= tick);
        let left = self.pins[idx - 1];
        let right = self.pins[idx];
        let span = (right.song_tick.0 - left.song_tick.0) as f64;
        if span <= 0.0 {
            return Some(left.source_frame as f64);
        }
        let t = (tick.0 - left.song_tick.0) as f64 / span;
        let frame = left.source_frame as f64 + (right.source_frame - left.source_frame) as f64 * t;
        Some(frame.clamp(left.source_frame as f64, right.source_frame as f64))
    }
}

/// G10: Widget kinds supported by a typed device/panel `SurfaceDef`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceWidgetKind {
    Knob,
    BipolarKnob,
    VerticalFader,
    Toggle,
    SteppedSelector,
    XyPad,
    Meter,
    Label,
    Divider,
}

/// G10: One grid-placed control inside a `SurfaceDef`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceControlDef {
    pub kind: SurfaceWidgetKind,
    pub col: u16,
    pub row: u16,
    pub col_span: u16,
    pub row_span: u16,
    pub target_param: Option<ParamKey>,
    pub label: String,
}

/// G10: Typed grid surface definition coexisting with legacy `Panel.blob`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceDef {
    pub columns: u16,
    pub rows: u16,
    pub controls: Vec<SurfaceControlDef>,
}

impl SurfaceDef {
    pub fn new(columns: u16, rows: u16, controls: Vec<SurfaceControlDef>) -> Result<Self> {
        let surface = Self {
            columns,
            rows,
            controls,
        };
        surface.validate()?;
        Ok(surface)
    }

    pub fn validate(&self) -> Result<()> {
        if self.columns == 0
            || self.columns > MAX_SURFACE_COLUMNS
            || self.rows == 0
            || self.rows > MAX_SURFACE_ROWS
        {
            return Err(Error::InvariantViolation(InvariantViolation::SurfaceDef));
        }
        if self.controls.len() > MAX_SURFACE_CONTROLS {
            return Err(Error::LimitExceeded("surface controls"));
        }
        let total_cells = usize::from(self.columns) * usize::from(self.rows);
        let mut occupied = vec![false; total_cells];
        for control in &self.controls {
            if control.col_span == 0 || control.row_span == 0 {
                return Err(Error::InvariantViolation(InvariantViolation::SurfaceDef));
            }
            let Some(col_end) = control.col.checked_add(control.col_span) else {
                return Err(Error::InvariantViolation(InvariantViolation::SurfaceDef));
            };
            let Some(row_end) = control.row.checked_add(control.row_span) else {
                return Err(Error::InvariantViolation(InvariantViolation::SurfaceDef));
            };
            if col_end > self.columns || row_end > self.rows {
                return Err(Error::InvariantViolation(InvariantViolation::SurfaceDef));
            }
            if control.label.len() > MAX_SURFACE_LABEL_BYTES
                || control.label.chars().any(char::is_control)
            {
                return Err(Error::InvariantViolation(InvariantViolation::SurfaceDef));
            }
            for row in control.row..row_end {
                for col in control.col..col_end {
                    let cell = usize::from(row) * usize::from(self.columns) + usize::from(col);
                    if occupied[cell] {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::SurfaceOverlap,
                        ));
                    }
                    occupied[cell] = true;
                }
            }
        }
        Ok(())
    }

    /// Safely upgrades a legacy `Panel` (including v1 `grid` blobs or embedded typed `surface` blobs)
    /// into a validated `SurfaceDef`. Returns `Ok(None)` when the panel holds no recognized layout.
    pub fn from_panel(panel: &Panel) -> Result<Option<Self>> {
        crate::production_dto::surface_from_panel(panel)
    }

    /// Converts this typed `SurfaceDef` into a JSON value compatible with `Panel.blob`.
    pub fn to_panel_blob(&self) -> serde_json::Value {
        crate::production_dto::surface_to_panel_blob(self)
    }
}

pub const MAX_STUDIO_LABEL_BYTES: usize = 64;
pub const COMP_CROSSFADE_MAX_MS: f32 = 500.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeySignatureSpec {
    pub root_pitch_class: u8,
    pub scale_code: u8,
}

impl KeySignatureSpec {
    pub fn validate(&self) -> Result<()> {
        if self.root_pitch_class >= 12 || self.scale_code > 7 {
            return Err(Error::InvariantViolation(InvariantViolation::StudioState));
        }
        Ok(())
    }

    pub fn sanitized(self) -> Self {
        Self {
            root_pitch_class: self.root_pitch_class % 12,
            scale_code: self.scale_code.min(7),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompSettings {
    pub crossfade_ms: f32,
    pub curve: f32,
    pub zero_cross: bool,
    pub auto_xfade: bool,
    pub hide_unused: bool,
}

impl Default for CompSettings {
    fn default() -> Self {
        Self {
            crossfade_ms: 12.0,
            curve: 0.0,
            zero_cross: true,
            auto_xfade: true,
            hide_unused: false,
        }
    }
}

impl CompSettings {
    pub fn is_default(&self) -> bool {
        self.crossfade_ms == 12.0
            && self.curve == 0.0
            && self.zero_cross
            && self.auto_xfade
            && !self.hide_unused
    }

    pub fn sanitized(self) -> Self {
        Self {
            crossfade_ms: sanitize_range_f32(self.crossfade_ms, 0.0, COMP_CROSSFADE_MAX_MS, 12.0),
            curve: clamp_fade_curve(self.curve),
            zero_cross: self.zero_cross,
            auto_xfade: self.auto_xfade,
            hide_unused: self.hide_unused,
        }
    }

    pub fn validate(&self) -> Result<()> {
        validate_range_f32(
            self.crossfade_ms,
            0.0,
            COMP_CROSSFADE_MAX_MS,
            InvariantViolation::StudioState,
        )?;
        validate_range_f32(self.curve, -1.0, 1.0, InvariantViolation::StudioState)?;
        Ok(())
    }
}

fn validate_studio_label(label: &str) -> Result<()> {
    if label.is_empty()
        || label.len() > MAX_STUDIO_LABEL_BYTES
        || label.chars().any(char::is_control)
    {
        return Err(Error::InvariantViolation(InvariantViolation::StudioState));
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectStudioFlags {
    pub metronome_enabled: bool,
    pub automation_write_enabled: bool,
    pub groove_pct: u32,
    pub key_signature: Option<KeySignatureSpec>,
    pub snap_division: Option<String>,
    pub grid_division: Option<String>,
    pub comp_settings: CompSettings,
}

impl ProjectStudioFlags {
    pub fn is_default(&self) -> bool {
        !self.metronome_enabled
            && !self.automation_write_enabled
            && self.groove_pct == 0
            && self.key_signature.is_none()
            && self.snap_division.is_none()
            && self.grid_division.is_none()
            && self.comp_settings.is_default()
    }

    pub fn sanitized(mut self) -> Self {
        self.groove_pct = self.groove_pct.min(100);
        self.key_signature = self.key_signature.map(KeySignatureSpec::sanitized);
        self.snap_division = self
            .snap_division
            .map(|s| {
                let trimmed = s.trim();
                trimmed
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_STUDIO_LABEL_BYTES)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty());
        self.grid_division = self
            .grid_division
            .map(|s| {
                let trimmed = s.trim();
                trimmed
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_STUDIO_LABEL_BYTES)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty());
        self.comp_settings = self.comp_settings.sanitized();
        self
    }

    pub fn validate(&self) -> Result<()> {
        if self.groove_pct > 100 {
            return Err(Error::InvariantViolation(InvariantViolation::StudioState));
        }
        if let Some(key) = &self.key_signature {
            key.validate()?;
        }
        if let Some(snap) = &self.snap_division {
            validate_studio_label(snap)?;
        }
        if let Some(grid) = &self.grid_division {
            validate_studio_label(grid)?;
        }
        self.comp_settings.validate()?;
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackUiMeta {
    pub hue_index: Option<u8>,
    pub custom_color: Option<[u8; 4]>,
    pub folded: bool,
    pub automation_open: bool,
    pub active_automation_target: Option<Target>,
}

impl TrackUiMeta {
    pub fn is_default(&self) -> bool {
        self.hue_index.is_none()
            && self.custom_color.is_none()
            && !self.folded
            && !self.automation_open
            && self.active_automation_target.is_none()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrackInputSource {
    #[default]
    None,
    AllMidi {
        channel: Option<u8>,
    },
    StereoAudio {
        pair: u16,
    },
    MonoAudio {
        channel: u16,
    },
    TrackOutput {
        track: TrackId,
    },
}

impl TrackInputSource {
    pub fn validate(&self) -> Result<()> {
        if let Self::AllMidi { channel: Some(ch) } = self {
            if *ch == 0 || *ch > 16 {
                return Err(Error::InvariantViolation(InvariantViolation::TrackIo));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrackOutputDest {
    #[default]
    ParentOrMaster,
    Master,
    Track(TrackId),
    HardwareStereo {
        pair: u16,
    },
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrackIoRoute {
    pub input: TrackInputSource,
    pub output: TrackOutputDest,
    pub sidechain_source: Option<TrackId>,
}

impl TrackIoRoute {
    pub fn is_default(&self) -> bool {
        self.input == TrackInputSource::None
            && self.output == TrackOutputDest::ParentOrMaster
            && self.sidechain_source.is_none()
    }

    pub fn validate(&self) -> Result<()> {
        self.input.validate()
    }
}

/// Companion R3/M3 production metadata container attached to `Project`.
/// Empty by default so `v1..v9` projects serialize byte-for-byte identically.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProductionMeta {
    pub clip_mix: BTreeMap<ClipId, ClipMixProps>,
    pub note_expressions: BTreeMap<NoteId, NoteExpression>,
    pub curve_lanes: BTreeMap<Target, CurveLaneExt>,
    pub clip_warps: BTreeMap<ClipId, ClipWarpSpec>,
    pub device_surfaces: BTreeMap<DeviceId, SurfaceDef>,
    pub panel_surfaces: BTreeMap<PanelId, SurfaceDef>,
    pub studio_flags: ProjectStudioFlags,
    pub track_ui: BTreeMap<TrackId, TrackUiMeta>,
    pub track_io: BTreeMap<TrackId, TrackIoRoute>,
    pub clip_colors: BTreeMap<ClipId, [u8; 4]>,
}

impl ProductionMeta {
    pub fn is_v10_only(&self) -> bool {
        !self.has_studio_state() && !self.has_muted_clips()
    }

    pub(crate) fn has_studio_state(&self) -> bool {
        !self.studio_flags.is_default()
            || !self.track_ui.is_empty()
            || !self.track_io.is_empty()
            || !self.clip_colors.is_empty()
    }

    pub(crate) fn has_muted_clips(&self) -> bool {
        self.clip_mix.values().any(|props| props.muted)
    }

    pub fn is_empty(&self) -> bool {
        self.clip_mix.is_empty()
            && self.note_expressions.is_empty()
            && self.curve_lanes.is_empty()
            && self.clip_warps.is_empty()
            && self.device_surfaces.is_empty()
            && self.panel_surfaces.is_empty()
            && !self.has_studio_state()
    }

    pub fn validate(&self) -> Result<()> {
        within_cap(
            self.clip_mix.len(),
            MAX_CLIPS,
            InvariantViolation::ClipCount,
        )?;
        within_cap(
            self.clip_warps.len(),
            MAX_CLIPS,
            InvariantViolation::ClipCount,
        )?;
        within_cap(
            self.clip_colors.len(),
            MAX_CLIPS,
            InvariantViolation::ClipCount,
        )?;
        within_cap(
            self.track_ui.len(),
            MAX_TRACKS,
            InvariantViolation::TrackCount,
        )?;
        within_cap(
            self.track_io.len(),
            MAX_TRACKS,
            InvariantViolation::TrackCount,
        )?;
        if self.note_expressions.len() > MAX_NOTES_PER_PROJECT {
            return Err(Error::LimitExceeded("note expressions"));
        }
        if self.curve_lanes.len() > MAX_LANES {
            return Err(Error::LimitExceeded("curve lanes"));
        }
        if self
            .device_surfaces
            .len()
            .saturating_add(self.panel_surfaces.len())
            > MAX_PRODUCTION_SURFACES
        {
            return Err(Error::LimitExceeded("production surfaces"));
        }
        for props in self.clip_mix.values() {
            props.validate()?;
        }
        for expr in self.note_expressions.values() {
            expr.validate()?;
        }
        for curves in self.curve_lanes.values() {
            curves.validate()?;
        }
        for warp in self.clip_warps.values() {
            warp.validate()?;
        }
        for surface in self.device_surfaces.values() {
            surface.validate()?;
        }
        for surface in self.panel_surfaces.values() {
            surface.validate()?;
        }
        self.studio_flags.validate()?;
        for io in self.track_io.values() {
            io.validate()?;
        }
        Ok(())
    }
}

pub(crate) fn validate_production(project: &Project) -> Result<()> {
    project.production.validate()?;
    project.validate_muted_clips(&project.production)?;
    for &track in project.production.track_ui.keys() {
        if project.track(track).is_none() {
            return Err(Error::MissingTrack(track));
        }
    }
    for (&track, io) in &project.production.track_io {
        if project.track(track).is_none() {
            return Err(Error::MissingTrack(track));
        }
        project.validate_track_io_route(track, io)?;
    }
    for &clip in project.production.clip_colors.keys() {
        if !project.has_any_clip(clip) {
            return Err(Error::MissingClip(clip));
        }
    }
    Ok(())
}

fn collect_device_and_panel_ids(
    device: &Device,
    devices: &mut BTreeSet<DeviceId>,
    panels: &mut BTreeSet<PanelId>,
) {
    devices.insert(device.id);
    if let Some(suite) = device.inner.as_deref() {
        for panel in &suite.panels {
            panels.insert(panel.id);
        }
        for node in &suite.nodes {
            collect_device_and_panel_ids(node, devices, panels);
        }
    }
}

impl Project {
    pub fn production(&self) -> &ProductionMeta {
        &self.production
    }

    pub fn production_snapshot(&self) -> ProductionMeta {
        self.production.clone()
    }

    pub fn restore_production_snapshot(
        &mut self,
        snapshot: ProductionMeta,
    ) -> Result<ProductionMeta> {
        snapshot.validate()?;
        self.validate_muted_clips(&snapshot)?;
        Ok(std::mem::replace(&mut self.production, snapshot))
    }

    fn validate_muted_clips(&self, production: &ProductionMeta) -> Result<()> {
        let mut launcher_audio = None;
        for (&id, props) in &production.clip_mix {
            if !props.muted || self.clips.contains_key(&id) {
                continue;
            }
            if !self.launcher_ids.contains(&id.0)
                || !launcher_audio
                    .get_or_insert_with(|| {
                        self.launcher_slots
                            .values()
                            .filter_map(|clip| match clip {
                                LauncherClip::Audio(audio) => Some(audio.id),
                                LauncherClip::Notes(_) => None,
                            })
                            .collect::<BTreeSet<_>>()
                    })
                    .contains(&id)
            {
                return Err(Error::InvariantViolation(InvariantViolation::ClipMixProps));
            }
        }
        Ok(())
    }

    pub fn clip_mix_props(&self, clip: ClipId) -> Option<&ClipMixProps> {
        self.production.clip_mix.get(&clip)
    }

    pub fn set_clip_mix_props(
        &mut self,
        clip: ClipId,
        props: Option<ClipMixProps>,
    ) -> Result<Option<ClipMixProps>> {
        match props {
            Some(props) => {
                if !self.has_any_clip(clip) {
                    return Err(Error::MissingClip(clip));
                }
                if props.muted && self.audio_clip(clip).is_none() {
                    return Err(Error::InvariantViolation(InvariantViolation::ClipMixProps));
                }
                props.validate()?;
                within_cap(
                    self.production.clip_mix.len()
                        + usize::from(!self.production.clip_mix.contains_key(&clip)),
                    MAX_CLIPS,
                    InvariantViolation::ClipCount,
                )?;
                Ok(self.production.clip_mix.insert(clip, props))
            }
            None => Ok(self.production.clip_mix.remove(&clip)),
        }
    }

    pub fn note_expression(&self, note: NoteId) -> Option<&NoteExpression> {
        self.production.note_expressions.get(&note)
    }

    pub fn set_note_expression(
        &mut self,
        note: NoteId,
        expression: Option<NoteExpression>,
    ) -> Result<Option<NoteExpression>> {
        match expression {
            Some(expr) => {
                if !self.has_any_note(note) {
                    return Err(Error::MissingNote(note));
                }
                expr.validate()?;
                Ok(self.production.note_expressions.insert(note, expr))
            }
            None => Ok(self.production.note_expressions.remove(&note)),
        }
    }

    pub fn curve_lane(&self, target: &Target) -> Option<&CurveLaneExt> {
        self.production.curve_lanes.get(target)
    }

    pub fn segment_curve(&self, target: &Target, start_tick: Tick) -> Option<SegmentCurve> {
        self.production
            .curve_lanes
            .get(target)
            .and_then(|ext| ext.segments.get(&start_tick).copied())
    }

    pub fn set_segment_curve(
        &mut self,
        target: Target,
        start_tick: Tick,
        curve: Option<SegmentCurve>,
    ) -> Result<Option<SegmentCurve>> {
        if !(0..=MAX_TIME).contains(&start_tick.0) {
            return Err(Error::InvariantViolation(InvariantViolation::SegmentCurve));
        }
        match curve {
            Some(curve) => {
                curve.validate()?;
                let existing = self.production.curve_lanes.get(&target);
                let replacing = existing.is_some_and(|ext| ext.segments.contains_key(&start_tick));
                if !replacing {
                    if existing.is_none() && self.production.curve_lanes.len() >= MAX_LANES {
                        return Err(Error::LimitExceeded("curve lanes"));
                    }
                    if existing.is_some_and(|ext| ext.segments.len() >= MAX_CURVE_SEGMENTS_PER_LANE)
                    {
                        return Err(Error::LimitExceeded("curve segments per lane"));
                    }
                }
                let entry = self.production.curve_lanes.entry(target).or_default();
                Ok(entry.segments.insert(start_tick, curve))
            }
            None => {
                let old = self
                    .production
                    .curve_lanes
                    .get_mut(&target)
                    .and_then(|ext| ext.segments.remove(&start_tick));
                if self
                    .production
                    .curve_lanes
                    .get(&target)
                    .is_some_and(CurveLaneExt::is_empty)
                {
                    self.production.curve_lanes.remove(&target);
                }
                Ok(old)
            }
        }
    }

    pub fn set_curve_lane(
        &mut self,
        target: Target,
        curves: Option<CurveLaneExt>,
    ) -> Result<Option<CurveLaneExt>> {
        match curves {
            Some(ext) if !ext.is_empty() => {
                ext.validate()?;
                if !self.production.curve_lanes.contains_key(&target)
                    && self.production.curve_lanes.len() >= MAX_LANES
                {
                    return Err(Error::LimitExceeded("curve lanes"));
                }
                Ok(self.production.curve_lanes.insert(target, ext))
            }
            Some(_) | None => Ok(self.production.curve_lanes.remove(&target)),
        }
    }

    /// Evaluates a lane at `tick` using its companion `CurveLaneExt` segment curve when present,
    /// falling back to the base `LanePoint::shape` (`Linear` / `Hold`).
    pub fn lane_value_at_curved(&self, id: LaneId, tick: Tick) -> Option<f64> {
        let lane = self.lanes.get(&id)?;
        let points = lane.points();
        let next = points.partition_point(|point| point.tick <= tick);
        let Some(left) = next.checked_sub(1).and_then(|index| points.get(index)) else {
            return points.first().map(|point| point.value);
        };
        let Some(right) = points.get(next) else {
            return Some(left.value);
        };
        let curve = self
            .segment_curve(&lane.target, left.tick)
            .unwrap_or(match left.shape {
                Shape::Linear => SegmentCurve::Linear,
                Shape::Hold => SegmentCurve::Hold,
            });
        let span = (right.tick.0 - left.tick.0) as f64;
        if span <= 0.0 {
            return Some(left.value);
        }
        let t = (tick.0 - left.tick.0) as f64 / span;
        Some(eval_curve_segment(t, left.value, right.value, curve))
    }

    pub fn clip_warp_spec(&self, clip: ClipId) -> Option<&ClipWarpSpec> {
        self.production.clip_warps.get(&clip)
    }

    /// Timeline end for an unstretched audio clip with explicit pins at both source edges.
    pub fn complete_warp_clip_end(&self, id: ClipId, clock: Option<&RateMap>) -> Option<Tick> {
        let clip = self.clips.get(&id)?;
        if clip.stretch_length.is_some() {
            return None;
        }
        let spec = self
            .clip_warp_spec(id)
            .filter(|spec| spec.mode != WarpStretchMode::Off)?;
        let offset = u64::try_from(clip.source_offset).ok()?;
        let len = u64::try_from(clip.source_frames).ok()?;
        let absolute = offset > 0
            && (spec.pins.first()?.source_frame >= offset || spec.pins.last()?.source_frame > len);
        let start = if absolute { offset } else { 0 };
        let end = start.checked_add(len)?;
        let pin_at = |source_frame| {
            let at = spec
                .pins
                .binary_search_by_key(&source_frame, |pin| pin.source_frame)
                .ok()?;
            Some(spec.pins[at].song_tick)
        };
        let span = pin_at(end)?.0 - pin_at(start)?.0;
        if span <= 0 {
            return None;
        }

        let owned_clock;
        let clock = match clock {
            Some(clock) => clock,
            None => {
                owned_clock = self.tempo_map.at_rate(self.preferred_sample_rate()).ok()?;
                &owned_clock
            }
        };
        let nominal_bpm = self.tempo_map.tempo_at(clip.start).bpm();
        let frames_per_beat = (60.0 / nominal_bpm) * f64::from(clock.rate());
        let duration_frames = (span as f64 / PPQ as f64 * frames_per_beat).round().max(1.) as i128;
        let end_frame = clock.frame_at_wide(clip.start.0) + duration_frames;
        Some(Tick(
            clock
                .ceil_tick_at_wide(end_frame)
                .clamp(i128::from(clip.start.0 + 1), i128::from(MAX_TIME)) as i64,
        ))
    }

    pub fn set_clip_warp_spec(
        &mut self,
        clip: ClipId,
        warp: Option<ClipWarpSpec>,
    ) -> Result<Option<ClipWarpSpec>> {
        match warp {
            Some(warp) => {
                if !self.has_audio_clip(clip) {
                    return Err(Error::MissingClip(clip));
                }
                warp.validate()?;
                Ok(self.production.clip_warps.insert(clip, warp))
            }
            None => Ok(self.production.clip_warps.remove(&clip)),
        }
    }

    pub fn device_surface(&self, device: DeviceId) -> Option<&SurfaceDef> {
        self.production.device_surfaces.get(&device)
    }

    pub fn set_device_surface(
        &mut self,
        device: DeviceId,
        surface: Option<SurfaceDef>,
    ) -> Result<Option<SurfaceDef>> {
        match surface {
            Some(surface) => {
                if self.device(device).is_none() {
                    return Err(Error::MissingDevice(device));
                }
                surface.validate()?;
                if !self.production.device_surfaces.contains_key(&device)
                    && self
                        .production
                        .device_surfaces
                        .len()
                        .saturating_add(self.production.panel_surfaces.len())
                        >= MAX_PRODUCTION_SURFACES
                {
                    return Err(Error::LimitExceeded("production surfaces"));
                }
                Ok(self.production.device_surfaces.insert(device, surface))
            }
            None => Ok(self.production.device_surfaces.remove(&device)),
        }
    }

    pub fn panel_surface(&self, panel: PanelId) -> Option<&SurfaceDef> {
        self.production.panel_surfaces.get(&panel)
    }

    pub fn set_panel_surface(
        &mut self,
        panel: PanelId,
        surface: Option<SurfaceDef>,
    ) -> Result<Option<SurfaceDef>> {
        match surface {
            Some(surface) => {
                if !self.has_panel(panel) {
                    return Err(Error::MissingPanel(panel));
                }
                surface.validate()?;
                if !self.production.panel_surfaces.contains_key(&panel)
                    && self
                        .production
                        .device_surfaces
                        .len()
                        .saturating_add(self.production.panel_surfaces.len())
                        >= MAX_PRODUCTION_SURFACES
                {
                    return Err(Error::LimitExceeded("production surfaces"));
                }
                Ok(self.production.panel_surfaces.insert(panel, surface))
            }
            None => Ok(self.production.panel_surfaces.remove(&panel)),
        }
    }

    pub fn studio_flags(&self) -> &ProjectStudioFlags {
        &self.production.studio_flags
    }

    pub fn set_studio_flags(&mut self, flags: ProjectStudioFlags) -> Result<ProjectStudioFlags> {
        flags.validate()?;
        Ok(std::mem::replace(&mut self.production.studio_flags, flags))
    }

    pub fn track_ui_meta(&self, track: TrackId) -> Option<&TrackUiMeta> {
        self.production.track_ui.get(&track)
    }

    pub fn set_track_ui_meta(
        &mut self,
        track: TrackId,
        meta: Option<TrackUiMeta>,
    ) -> Result<Option<TrackUiMeta>> {
        match meta {
            Some(meta) if !meta.is_default() => {
                if self.track(track).is_none() {
                    return Err(Error::MissingTrack(track));
                }
                if self.production.track_ui.len() >= MAX_TRACKS
                    && !self.production.track_ui.contains_key(&track)
                {
                    return Err(Error::InvariantViolation(InvariantViolation::TrackCount));
                }
                Ok(self.production.track_ui.insert(track, meta))
            }
            Some(_) | None => Ok(self.production.track_ui.remove(&track)),
        }
    }

    pub fn track_io_route(&self, track: TrackId) -> Option<&TrackIoRoute> {
        self.production.track_io.get(&track)
    }

    pub fn validate_track_io_route(&self, track: TrackId, io: &TrackIoRoute) -> Result<()> {
        io.validate()?;
        if let TrackInputSource::TrackOutput { track: src } = io.input {
            if src == track {
                return Err(Error::InvariantViolation(InvariantViolation::TrackIo));
            }
            if self.track(src).is_none() {
                return Err(Error::MissingTrack(src));
            }
        }
        if let Some(sc) = io.sidechain_source {
            if sc == track {
                return Err(Error::InvariantViolation(InvariantViolation::TrackIo));
            }
            if self.track(sc).is_none() {
                return Err(Error::MissingTrack(sc));
            }
        }
        if let TrackOutputDest::Track(dst) = io.output {
            if dst == track {
                return Err(Error::InvariantViolation(
                    InvariantViolation::TrackRoutingCycle,
                ));
            }
            if self.track(dst).is_none() {
                return Err(Error::MissingTrack(dst));
            }
            let mut cursor = Some(dst);
            let mut visited = BTreeSet::from([track]);
            while let Some(cur) = cursor {
                if !visited.insert(cur) {
                    return Err(Error::InvariantViolation(
                        InvariantViolation::TrackRoutingCycle,
                    ));
                }
                cursor = self
                    .production
                    .track_io
                    .get(&cur)
                    .and_then(|route| match route.output {
                        TrackOutputDest::Track(next) => Some(next),
                        _ => None,
                    });
            }
        }
        Ok(())
    }

    pub fn set_track_io_route(
        &mut self,
        track: TrackId,
        io: Option<TrackIoRoute>,
    ) -> Result<Option<TrackIoRoute>> {
        match io {
            Some(io) if !io.is_default() => {
                if self.track(track).is_none() {
                    return Err(Error::MissingTrack(track));
                }
                self.validate_track_io_route(track, &io)?;
                if self.production.track_io.len() >= MAX_TRACKS
                    && !self.production.track_io.contains_key(&track)
                {
                    return Err(Error::InvariantViolation(InvariantViolation::TrackCount));
                }
                Ok(self.production.track_io.insert(track, io))
            }
            Some(_) | None => Ok(self.production.track_io.remove(&track)),
        }
    }

    pub fn clip_color(&self, clip: ClipId) -> Option<[u8; 4]> {
        self.production.clip_colors.get(&clip).copied()
    }

    pub fn set_clip_color(
        &mut self,
        clip: ClipId,
        color: Option<[u8; 4]>,
    ) -> Result<Option<[u8; 4]>> {
        match color {
            Some(rgba) => {
                if !self.has_any_clip(clip) {
                    return Err(Error::MissingClip(clip));
                }
                Ok(self.production.clip_colors.insert(clip, rgba))
            }
            None => Ok(self.production.clip_colors.remove(&clip)),
        }
    }

    /// Removes orphaned R3/M3 production metadata entries whose referenced clip, note, lane target,
    /// track, device, or panel no longer exists in the project. Returns the number of removed entries.
    pub fn prune_orphans(&mut self) -> usize {
        let mut live_audio_clips = BTreeSet::new();
        let mut live_any_clips = BTreeSet::new();
        let mut live_notes = BTreeSet::new();
        for &id in self.clips.keys() {
            live_audio_clips.insert(id);
            live_any_clips.insert(id);
        }
        for (&id, clip) in &self.note_clips {
            live_any_clips.insert(id);
            for note in clip.notes() {
                live_notes.insert(note.id);
            }
        }
        for clip in self.launcher_slots.values() {
            match clip {
                LauncherClip::Audio(audio) => {
                    live_audio_clips.insert(audio.id);
                    live_any_clips.insert(audio.id);
                }
                LauncherClip::Notes(notes) => {
                    live_any_clips.insert(notes.id);
                    for note in notes.notes() {
                        live_notes.insert(note.id);
                    }
                }
            }
        }

        let live_targets: BTreeSet<&Target> =
            self.lanes.values().map(|lane| &lane.target).collect();

        let mut live_tracks = BTreeSet::new();
        let mut live_devices = BTreeSet::new();
        let mut live_panels = BTreeSet::new();
        for track in &self.tracks {
            live_tracks.insert(track.id);
            for device in &track.devices {
                collect_device_and_panel_ids(device, &mut live_devices, &mut live_panels);
            }
        }

        let mut pruned = 0_usize;

        let before = self.production.clip_mix.len();
        self.production.clip_mix.retain(|id, props| {
            if props.muted {
                live_audio_clips.contains(id)
            } else {
                live_any_clips.contains(id)
            }
        });
        pruned += before - self.production.clip_mix.len();

        let before = self.production.clip_warps.len();
        self.production
            .clip_warps
            .retain(|id, _| live_audio_clips.contains(id));
        pruned += before - self.production.clip_warps.len();

        let before = self.production.note_expressions.len();
        self.production
            .note_expressions
            .retain(|id, _| live_notes.contains(id));
        pruned += before - self.production.note_expressions.len();

        let before = self.production.curve_lanes.len();
        self.production
            .curve_lanes
            .retain(|target, ext| !ext.is_empty() && live_targets.contains(target));
        pruned += before - self.production.curve_lanes.len();

        let before = self.production.device_surfaces.len();
        self.production
            .device_surfaces
            .retain(|id, _| live_devices.contains(id));
        pruned += before - self.production.device_surfaces.len();

        let before = self.production.panel_surfaces.len();
        self.production
            .panel_surfaces
            .retain(|id, _| live_panels.contains(id));
        pruned += before - self.production.panel_surfaces.len();

        let before = self.production.clip_colors.len();
        self.production
            .clip_colors
            .retain(|id, _| live_any_clips.contains(id));
        pruned += before - self.production.clip_colors.len();

        let before = self.production.track_ui.len();
        self.production.track_ui.retain(|id, meta| {
            if !live_tracks.contains(id) {
                return false;
            }
            if let Some(target) = &meta.active_automation_target {
                let target_alive = match target {
                    Target::Gain(t) | Target::Pan(t) => live_tracks.contains(t),
                    Target::Param(addr) => live_devices.contains(&addr.device),
                };
                if !target_alive {
                    meta.active_automation_target = None;
                    pruned += 1;
                }
            }
            !meta.is_default()
        });
        pruned += before - self.production.track_ui.len();

        let before = self.production.track_io.len();
        self.production.track_io.retain(|id, io| {
            if !live_tracks.contains(id) {
                return false;
            }
            if let TrackInputSource::TrackOutput { track } = io.input {
                if !live_tracks.contains(&track) {
                    io.input = TrackInputSource::None;
                    pruned += 1;
                }
            }
            if let TrackOutputDest::Track(track) = io.output {
                if !live_tracks.contains(&track) {
                    io.output = TrackOutputDest::ParentOrMaster;
                    pruned += 1;
                }
            }
            if let Some(sc) = io.sidechain_source {
                if !live_tracks.contains(&sc) {
                    io.sidechain_source = None;
                    pruned += 1;
                }
            }
            !io.is_default()
        });
        pruned += before - self.production.track_io.len();

        pruned
    }

    pub(crate) fn has_audio_clip(&self, clip: ClipId) -> bool {
        self.clips.contains_key(&clip)
            || self
                .launcher_slots
                .values()
                .any(|slot| matches!(slot, LauncherClip::Audio(audio) if audio.id == clip))
    }

    pub(crate) fn has_any_clip(&self, clip: ClipId) -> bool {
        self.clips.contains_key(&clip)
            || self.note_clips.contains_key(&clip)
            || self.launcher_slots.values().any(|slot| match slot {
                LauncherClip::Audio(audio) => audio.id == clip,
                LauncherClip::Notes(notes) => notes.id == clip,
            })
    }

    pub(crate) fn has_any_note(&self, note: NoteId) -> bool {
        self.note_clips
            .values()
            .any(|clip| clip.notes().iter().any(|item| item.id == note))
            || self.launcher_slots.values().any(|slot| match slot {
                LauncherClip::Notes(clip) => clip.notes().iter().any(|item| item.id == note),
                LauncherClip::Audio(_) => false,
            })
    }

    pub(crate) fn has_panel(&self, panel: PanelId) -> bool {
        fn device_has_panel(device: &Device, target: PanelId) -> bool {
            device.inner.as_deref().is_some_and(|suite| {
                suite.panels.iter().any(|item| item.id == target)
                    || suite
                        .nodes
                        .iter()
                        .any(|node| device_has_panel(node, target))
            })
        }
        self.tracks
            .iter()
            .flat_map(|track| &track.devices)
            .any(|device| device_has_panel(device, panel))
    }

    pub(crate) fn clip_track(&self, clip: ClipId) -> Option<crate::TrackId> {
        if let Some(audio) = self.clips.get(&clip) {
            return Some(audio.track);
        }
        if let Some(notes) = self.note_clips.get(&clip) {
            return Some(notes.track);
        }
        self.launcher_slots.iter().find_map(|(slot, entry)| {
            let matches = match entry {
                LauncherClip::Audio(audio) => audio.id == clip,
                LauncherClip::Notes(notes) => notes.id == clip,
            };
            matches.then_some(slot.track)
        })
    }

    pub(crate) fn device_subtree_ids(&self, device: &Device) -> (Vec<DeviceId>, Vec<PanelId>) {
        let mut devices = BTreeSet::new();
        let mut panels = BTreeSet::new();
        collect_device_and_panel_ids(device, &mut devices, &mut panels);
        (devices.into_iter().collect(), panels.into_iter().collect())
    }
}
