use std::collections::HashMap;

use purloom_gfx::{Color, Rect};

use super::super::grip::Held;
use super::super::ControlPhase;
use crate::theme::{TRACK_MASTER, TRACK_TEAL};
use crate::{Modifiers, Scroll};

/// Duration in seconds that a real meter peak-hold marker holds before decaying.
pub const PEAK_HOLD_SECONDS: f64 = 1.5;
/// Peak-hold fall rate in dB per second after `PEAK_HOLD_SECONDS`.
pub const PEAK_HOLD_DECAY_DB_PER_SEC: f32 = 18.0;

#[derive(Clone, Debug, PartialEq)]
pub struct MixStrip {
    pub name: String,
    pub color: Color,
    pub selected: bool,
    pub gain: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub armed: bool,
    pub can_arm: bool,
    pub arm_note: Option<String>,
    pub devices: Vec<String>,
    pub level_db: Option<[f32; 2]>,
}

impl MixStrip {
    /// Projects a legacy `MixStrip` into a commercial `ChannelStripView` with stable key `key`.
    pub fn to_channel_strip(&self, key: MixerTrackKey) -> ChannelStripView {
        let kind = if self.can_arm {
            StripKind::Instrument
        } else {
            StripKind::Audio
        };
        let inserts = self
            .devices
            .iter()
            .enumerate()
            .map(|(idx, name)| {
                let device = MixerDeviceKey(key.0.wrapping_mul(1024).wrapping_add(idx as u64 + 1));
                InsertSlotView::new(device, name.clone())
            })
            .collect();
        ChannelStripView {
            key,
            kind,
            name: self.name.clone(),
            color: self.color,
            color_label: None,
            selected: self.selected,
            depth: 0,
            parent: None,
            group_color: None,
            folded: false,
            child_count: 0,
            gain: self.gain,
            pan: self.pan,
            stereo_width: 1.0,
            mute: self.mute,
            solo: self.solo,
            armed: self.armed,
            can_arm: self.can_arm,
            arm_note: self.arm_note.clone(),
            monitor: MonitorMode::Off,
            cue_listen: false,
            allows_sends: true,
            inserts,
            sends: Vec::new(),
            latency: None,
            meter: self.level_db.map(MeterTelemetry::peak),
            io_in: None,
            io_out: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixerView<'a> {
    pub strips: &'a [MixStrip],
    pub master: Option<[f32; 2]>,
}

impl MixerView<'_> {
    /// Projects all legacy strips into commercial `ChannelStripView` rows with deterministic keys.
    pub fn to_console_strips(&self) -> Vec<ChannelStripView> {
        self.strips
            .iter()
            .enumerate()
            .map(|(index, strip)| strip.to_channel_strip(MixerTrackKey(index as u64 + 1)))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MixerAction {
    Select {
        track: usize,
        modifiers: Modifiers,
    },
    Gain {
        track: usize,
        gain: f32,
        phase: ControlPhase,
    },
    Pan {
        track: usize,
        pan: f32,
        phase: ControlPhase,
    },
    Mute(usize),
    Solo {
        track: usize,
        modifiers: Modifiers,
    },
    Arm(usize),
    Devices(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LegacyControl {
    Gain(usize),
    Pan(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixerState {
    pub(super) held: Option<Held<LegacyControl>>,
    pub scroll: Scroll,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripGeometry {
    pub name: Rect,
    pub mute: Rect,
    pub solo: Rect,
    pub arm: Rect,
    pub note: Rect,
    pub pan: Rect,
    pub pan_text: Rect,
    pub devices: Rect,
    pub fader: Rect,
    pub meter: Rect,
}

/// Stable track/bus identifier for mixer actions and widget IDs (maps `TrackId.0`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MixerTrackKey(pub u64);

impl MixerTrackKey {
    pub const MASTER: Self = Self(u64::MAX);
    pub const CUE: Self = Self(u64::MAX - 1);

    pub const fn new(id: u64) -> Self {
        Self(id)
    }
}

/// Stable device/insert identifier for mixer insert actions and widget IDs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MixerDeviceKey(pub u64);

impl MixerDeviceKey {
    pub const fn new(id: u64) -> Self {
        Self(id)
    }
}

/// Dual mixer channel strip density modes solving 15-channel overflow across 1440px / 2560px displays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StripDensity {
    /// Standard console strip width (`100 px`, Master `124 px`, Cue `88 px`).
    #[default]
    Normal,
    /// Compact console strip width (`72 px`, Master `96 px`, Cue `72 px`).
    Compact,
}

impl StripDensity {
    pub const NORMAL_STRIP_WIDTH: f32 = 100.0;
    pub const NORMAL_MASTER_WIDTH: f32 = 124.0;
    pub const NORMAL_CUE_WIDTH: f32 = 88.0;

    pub const COMPACT_STRIP_WIDTH: f32 = 72.0;
    pub const COMPACT_MASTER_WIDTH: f32 = 96.0;
    pub const COMPACT_CUE_WIDTH: f32 = 72.0;

    pub const STRIP_GAP: f32 = 4.0;

    pub const fn strip_width(self) -> f32 {
        match self {
            Self::Normal => Self::NORMAL_STRIP_WIDTH,
            Self::Compact => Self::COMPACT_STRIP_WIDTH,
        }
    }

    pub const fn master_width(self) -> f32 {
        match self {
            Self::Normal => Self::NORMAL_MASTER_WIDTH,
            Self::Compact => Self::COMPACT_MASTER_WIDTH,
        }
    }

    pub const fn cue_width(self) -> f32 {
        match self {
            Self::Normal => Self::NORMAL_CUE_WIDTH,
            Self::Compact => Self::COMPACT_CUE_WIDTH,
        }
    }

    pub const fn strip_gap(self) -> f32 {
        Self::STRIP_GAP
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Compact => "Compact",
        }
    }

    pub const fn is_compact(self) -> bool {
        matches!(self, Self::Compact)
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Normal => Self::Compact,
            Self::Compact => Self::Normal,
        }
    }

    /// Computes total horizontal width required to show `visible_strips` channels plus pinned Master (and optional Cue).
    pub fn total_required_width(
        self,
        visible_strips: usize,
        has_returns_divider: bool,
        has_cue: bool,
    ) -> f32 {
        let gap = self.strip_gap();
        let channels = visible_strips as f32 * (self.strip_width() + gap) + gap;
        let sep = if has_returns_divider { 10.0 } else { 0.0 };
        let cue = if has_cue { self.cue_width() + gap } else { 0.0 };
        channels + sep + cue + self.master_width() + 2.0 * gap + 2.0
    }

    /// Chooses `Normal` if all channels fit within `viewport_width`, otherwise `Compact`.
    pub fn auto_for_viewport(
        viewport_width: f32,
        visible_strips: usize,
        has_returns_divider: bool,
        has_cue: bool,
    ) -> Self {
        if !viewport_width.is_finite() {
            return Self::Normal;
        }
        if Self::Normal.total_required_width(visible_strips, has_returns_divider, has_cue)
            <= viewport_width
        {
            Self::Normal
        } else {
            Self::Compact
        }
    }
}

/// Visual and functional channel classification in the mixer console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StripKind {
    #[default]
    Audio,
    Instrument,
    Group,
    Return,
    FxBus,
    Cue,
    Master,
}

impl StripKind {
    /// Mandatory short text badge (color is never the sole differentiator, D31).
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Audio => "AUD",
            Self::Instrument => "INS",
            Self::Group => "GRP",
            Self::Return => "RET",
            Self::FxBus => "FX",
            Self::Cue => "CUE",
            Self::Master => "MST",
        }
    }

    pub const fn is_group(self) -> bool {
        matches!(self, Self::Group)
    }

    pub const fn is_return_like(self) -> bool {
        matches!(self, Self::Return | Self::FxBus)
    }

    pub const fn default_allows_sends(self) -> bool {
        matches!(
            self,
            Self::Audio | Self::Instrument | Self::Group | Self::Return | Self::FxBus
        )
    }

    pub const fn default_can_arm(self) -> bool {
        matches!(self, Self::Audio | Self::Instrument)
    }
}

/// Input monitoring state for a channel strip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MonitorMode {
    #[default]
    Off,
    Auto,
    In,
}

impl MonitorMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Auto => "Auto",
            Self::In => "In",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Off => "-",
            Self::Auto => "A",
            Self::In => "I",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Auto,
            Self::Auto => Self::In,
            Self::In => Self::Off,
        }
    }

    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// Send tap point relative to the channel fader (mirrors `purloom_core` R2-C02 contract).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SendTap {
    PreFader,
    #[default]
    PostFader,
}

impl SendTap {
    pub const fn label(self) -> &'static str {
        match self {
            Self::PreFader => "PRE",
            Self::PostFader => "PST",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::PreFader => "P",
            Self::PostFader => "F",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::PreFader => Self::PostFader,
            Self::PostFader => Self::PreFader,
        }
    }
}

/// Collapsible mixer strip sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MixerSection {
    Inserts,
    Sends,
    Pan,
    Pdc,
}

impl MixerSection {
    pub const ALL: [Self; 4] = [Self::Inserts, Self::Sends, Self::Pan, Self::Pdc];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Inserts => "Ins",
            Self::Sends => "Sends",
            Self::Pan => "Pan",
            Self::Pdc => "PDC",
        }
    }
}

/// Visibility toggles for collapsible sections across the mixer console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionVisibility {
    pub inserts: bool,
    pub sends: bool,
    pub pan: bool,
    pub pdc: bool,
}

impl Default for SectionVisibility {
    fn default() -> Self {
        Self {
            inserts: true,
            sends: true,
            pan: true,
            pdc: true,
        }
    }
}

impl SectionVisibility {
    pub const fn all() -> Self {
        Self {
            inserts: true,
            sends: true,
            pan: true,
            pdc: true,
        }
    }

    pub const fn minimal() -> Self {
        Self {
            inserts: false,
            sends: false,
            pan: true,
            pdc: true,
        }
    }

    pub const fn is_visible(self, section: MixerSection) -> bool {
        match section {
            MixerSection::Inserts => self.inserts,
            MixerSection::Sends => self.sends,
            MixerSection::Pan => self.pan,
            MixerSection::Pdc => self.pdc,
        }
    }

    pub fn toggle(&mut self, section: MixerSection) {
        match section {
            MixerSection::Inserts => self.inserts = !self.inserts,
            MixerSection::Sends => self.sends = !self.sends,
            MixerSection::Pan => self.pan = !self.pan,
            MixerSection::Pdc => self.pdc = !self.pdc,
        }
    }

    pub const fn toggled(self, section: MixerSection) -> Self {
        let mut next = self;
        match section {
            MixerSection::Inserts => next.inserts = !next.inserts,
            MixerSection::Sends => next.sends = !next.sends,
            MixerSection::Pan => next.pan = !next.pan,
            MixerSection::Pdc => next.pdc = !next.pdc,
        }
        next
    }
}

/// Three-part Plugin Delay Compensation (PDC) latency summary for a strip or insert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdcLatency {
    /// Intrinsic lookahead / DSP latency in samples.
    pub intrinsic_samples: u32,
    /// Alignment delay added by the PDC solver at bus/parallel fan-in in samples.
    pub pdc_align_samples: u32,
    /// Explicit cycle-cut feedback delay in samples (if any).
    pub feedback_cut_samples: u32,
    /// Session sample rate in Hz (defaults to `48_000` if zero).
    pub sample_rate: u32,
    /// Highlight in warning amber when track exceeds budget or compensation is constrained.
    pub constrained: bool,
    /// Optional name of the highest-latency device contributing to this strip's delay.
    pub worst_contributor: Option<String>,
}

impl Default for PdcLatency {
    fn default() -> Self {
        Self {
            intrinsic_samples: 0,
            pdc_align_samples: 0,
            feedback_cut_samples: 0,
            sample_rate: 48_000,
            constrained: false,
            worst_contributor: None,
        }
    }
}

impl PdcLatency {
    pub fn from_samples(intrinsic_samples: u32, sample_rate: u32) -> Self {
        Self {
            intrinsic_samples,
            sample_rate: sample_rate.max(1),
            ..Self::default()
        }
    }

    pub fn from_ms(ms: f32, sample_rate: u32) -> Self {
        let rate = sample_rate.max(1);
        let samples = if ms.is_finite() && ms > 0.0 {
            ((ms / 1000.0) * rate as f32).round().max(0.0) as u32
        } else {
            0
        };
        Self::from_samples(samples, rate)
    }

    pub fn with_pdc_align(mut self, samples: u32) -> Self {
        self.pdc_align_samples = samples;
        self
    }

    pub fn with_feedback_cut(mut self, samples: u32) -> Self {
        self.feedback_cut_samples = samples;
        self
    }

    pub fn with_constrained(mut self, constrained: bool) -> Self {
        self.constrained = constrained;
        self
    }

    pub fn with_worst_contributor(mut self, contributor: impl Into<String>) -> Self {
        self.worst_contributor = Some(contributor.into());
        self
    }

    pub const fn total_samples(&self) -> u32 {
        self.intrinsic_samples
            .saturating_add(self.pdc_align_samples)
            .saturating_add(self.feedback_cut_samples)
    }

    pub fn total_ms(&self) -> f32 {
        let rate = self.sample_rate.max(1) as f32;
        self.total_samples() as f32 * 1000.0 / rate
    }

    pub const fn is_zero(&self) -> bool {
        self.total_samples() == 0
    }
}

/// Clickable insert slot in a channel or master strip's Inserts rack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InsertSlotView {
    pub device: MixerDeviceKey,
    pub name: String,
    pub bypassed: bool,
    pub kind_tag: Option<String>,
    pub latency: Option<PdcLatency>,
    pub active: bool,
}

impl InsertSlotView {
    pub fn new(device: MixerDeviceKey, name: impl Into<String>) -> Self {
        Self {
            device,
            name: name.into(),
            bypassed: false,
            kind_tag: None,
            latency: None,
            active: false,
        }
    }

    pub fn bypassed(mut self, bypassed: bool) -> Self {
        self.bypassed = bypassed;
        self
    }

    pub fn with_kind_tag(mut self, tag: impl Into<String>) -> Self {
        self.kind_tag = Some(tag.into());
        self
    }

    pub fn with_latency(mut self, latency: PdcLatency) -> Self {
        self.latency = Some(latency);
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
}

/// Dynamic send routing slot targeting a Return / FX Bus / Cue bus.
#[derive(Clone, Debug, PartialEq)]
pub struct SendSlotView {
    pub target: MixerTrackKey,
    pub target_name: String,
    pub target_color: Color,
    /// Linear send gain (`0.0` = `-inf`, `1.0` = `0 dB`, `~1.995` = `+6 dB`).
    pub gain: f32,
    pub tap: SendTap,
    pub enabled: bool,
}

impl SendSlotView {
    pub fn new(target: MixerTrackKey, target_name: impl Into<String>, target_color: Color) -> Self {
        Self {
            target,
            target_name: target_name.into(),
            target_color,
            gain: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        }
    }

    pub fn with_gain(mut self, gain: f32) -> Self {
        self.gain = gain;
        self
    }

    pub fn with_tap(mut self, tap: SendTap) -> Self {
        self.tap = tap;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Real audio metering telemetry snapshot from the engine (NEVER fabricated or randomized).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterTelemetry {
    /// Stereo instantaneous peak levels in dBFS (`[left, right]`).
    pub peak_db: [f32; 2],
    /// Optional stereo RMS levels in dBFS (`[left, right]`).
    pub rms_db: Option<[f32; 2]>,
    /// Optional engine-computed peak-hold levels in dBFS (falls back to deterministic UI hold).
    pub peak_hold_db: Option<[f32; 2]>,
    /// Latched clip indicators (`[left, right]`).
    pub clipped: [bool; 2],
    /// Optional momentary loudness in LUFS (typically Master bus).
    pub momentary_lufs: Option<f32>,
    /// Optional integrated loudness in LUFS (typically Master bus).
    pub integrated_lufs: Option<f32>,
}

impl MeterTelemetry {
    pub const fn peak(peak_db: [f32; 2]) -> Self {
        Self {
            peak_db,
            rms_db: None,
            peak_hold_db: None,
            clipped: [peak_db[0] > 0.0, peak_db[1] > 0.0],
            momentary_lufs: None,
            integrated_lufs: None,
        }
    }

    pub const fn stereo(peak_db: [f32; 2], rms_db: [f32; 2]) -> Self {
        Self {
            peak_db,
            rms_db: Some(rms_db),
            peak_hold_db: None,
            clipped: [peak_db[0] > 0.0, peak_db[1] > 0.0],
            momentary_lufs: None,
            integrated_lufs: None,
        }
    }

    pub const fn with_peak_hold(mut self, hold_db: [f32; 2]) -> Self {
        self.peak_hold_db = Some(hold_db);
        self
    }

    pub const fn with_clipped(mut self, clipped: [bool; 2]) -> Self {
        self.clipped = clipped;
        self
    }

    pub const fn with_lufs(mut self, momentary: Option<f32>, integrated: Option<f32>) -> Self {
        self.momentary_lufs = momentary;
        self.integrated_lufs = integrated;
        self
    }

    pub fn max_peak_db(&self) -> f32 {
        match (self.peak_db[0].is_finite(), self.peak_db[1].is_finite()) {
            (true, true) => self.peak_db[0].max(self.peak_db[1]),
            (true, false) => self.peak_db[0],
            (false, true) => self.peak_db[1],
            (false, false) => f32::NEG_INFINITY,
        }
    }

    pub fn channel_clipped(&self, ch: usize) -> bool {
        let idx = ch.min(1);
        self.clipped[idx] || (self.peak_db[idx].is_finite() && self.peak_db[idx] > 0.0)
    }

    pub fn has_clip(&self) -> bool {
        self.channel_clipped(0) || self.channel_clipped(1)
    }
}

/// Commercial-grade channel strip data model (Audio, Instrument, Group, Return/FX Bus).
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelStripView {
    pub key: MixerTrackKey,
    pub kind: StripKind,
    pub name: String,
    pub color: Color,
    pub color_label: Option<String>,
    pub selected: bool,
    pub depth: u8,
    pub parent: Option<MixerTrackKey>,
    pub group_color: Option<Color>,
    pub folded: bool,
    pub child_count: usize,
    pub gain: f32,
    pub pan: f32,
    /// Stereo width factor (`0.0` = mono, `1.0` = normal 100%, `2.0` = wide 200%).
    pub stereo_width: f32,
    pub mute: bool,
    pub solo: bool,
    pub armed: bool,
    pub can_arm: bool,
    pub arm_note: Option<String>,
    pub monitor: MonitorMode,
    pub cue_listen: bool,
    pub allows_sends: bool,
    pub inserts: Vec<InsertSlotView>,
    pub sends: Vec<SendSlotView>,
    pub latency: Option<PdcLatency>,
    pub meter: Option<MeterTelemetry>,
    pub io_in: Option<String>,
    pub io_out: Option<String>,
}

impl ChannelStripView {
    pub fn new(key: MixerTrackKey, kind: StripKind, name: impl Into<String>, color: Color) -> Self {
        Self {
            key,
            kind,
            name: name.into(),
            color,
            color_label: None,
            selected: false,
            depth: 0,
            parent: None,
            group_color: None,
            folded: false,
            child_count: 0,
            gain: 1.0,
            pan: 0.0,
            stereo_width: 1.0,
            mute: false,
            solo: false,
            armed: false,
            can_arm: kind.default_can_arm(),
            arm_note: None,
            monitor: MonitorMode::Off,
            cue_listen: false,
            allows_sends: kind.default_allows_sends(),
            inserts: Vec::new(),
            sends: Vec::new(),
            latency: None,
            meter: None,
            io_in: None,
            io_out: None,
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn in_group(mut self, parent: MixerTrackKey, depth: u8, group_color: Color) -> Self {
        self.parent = Some(parent);
        self.depth = depth.max(1);
        self.group_color = Some(group_color);
        self
    }

    pub fn folded(mut self, folded: bool, child_count: usize) -> Self {
        self.folded = folded;
        self.child_count = child_count;
        self
    }

    pub fn with_mix(mut self, gain: f32, pan: f32) -> Self {
        self.gain = gain;
        self.pan = pan;
        self
    }

    pub fn with_stereo_width(mut self, width: f32) -> Self {
        self.stereo_width = width;
        self
    }

    pub fn with_mute_solo(mut self, mute: bool, solo: bool) -> Self {
        self.mute = mute;
        self.solo = solo;
        self
    }

    pub fn with_arm(mut self, can_arm: bool, armed: bool, arm_note: Option<String>) -> Self {
        self.can_arm = can_arm;
        self.armed = armed;
        self.arm_note = arm_note;
        self
    }

    pub fn with_monitor(mut self, monitor: MonitorMode) -> Self {
        self.monitor = monitor;
        self
    }

    pub fn with_cue_listen(mut self, cue_listen: bool) -> Self {
        self.cue_listen = cue_listen;
        self
    }

    pub fn with_inserts(mut self, inserts: Vec<InsertSlotView>) -> Self {
        self.inserts = inserts;
        self
    }

    pub fn with_sends(mut self, sends: Vec<SendSlotView>) -> Self {
        self.sends = sends;
        self
    }

    pub fn with_latency(mut self, latency: PdcLatency) -> Self {
        self.latency = Some(latency);
        self
    }

    pub fn with_meter(mut self, meter: MeterTelemetry) -> Self {
        self.meter = Some(meter);
        self
    }

    pub fn with_io(mut self, io_in: Option<String>, io_out: Option<String>) -> Self {
        self.io_in = io_in;
        self.io_out = io_out;
        self
    }
}

/// Dedicated isolated Cue / Audition Bus channel strip (R2-C02, PV-2/3).
#[derive(Clone, Debug, PartialEq)]
pub struct CueStripView {
    pub key: MixerTrackKey,
    pub name: String,
    pub color: Color,
    pub gain: f32,
    pub mute: bool,
    pub meter: Option<MeterTelemetry>,
    pub source_label: Option<String>,
}

impl Default for CueStripView {
    fn default() -> Self {
        Self {
            key: MixerTrackKey::CUE,
            name: "Cue".to_owned(),
            color: TRACK_TEAL,
            gain: 1.0,
            mute: false,
            meter: None,
            source_label: Some("Audition / PFL".to_owned()),
        }
    }
}

impl CueStripView {
    pub fn with_gain(mut self, gain: f32) -> Self {
        self.gain = gain;
        self
    }

    pub fn muted(mut self, mute: bool) -> Self {
        self.mute = mute;
        self
    }

    pub fn with_meter(mut self, meter: MeterTelemetry) -> Self {
        self.meter = Some(meter);
        self
    }

    pub fn with_source_label(mut self, label: impl Into<String>) -> Self {
        self.source_label = Some(label.into());
        self
    }
}

/// Full commercial Master channel strip with real fader, peak/RMS/LUFS telemetry, and Cue/Audition control.
#[derive(Clone, Debug, PartialEq)]
pub struct MasterStripView {
    pub key: MixerTrackKey,
    pub name: String,
    pub color: Color,
    pub selected: bool,
    pub gain: f32,
    pub mute: bool,
    pub dim: bool,
    pub mono: bool,
    pub inserts: Vec<InsertSlotView>,
    pub latency: Option<PdcLatency>,
    pub meter: Option<MeterTelemetry>,
    /// Integrated Cue/Audition bus level control on the Master strip.
    pub cue_gain: f32,
    pub cue_mute: bool,
    pub cue_label: Option<String>,
}

impl Default for MasterStripView {
    fn default() -> Self {
        Self {
            key: MixerTrackKey::MASTER,
            name: "Master".to_owned(),
            color: TRACK_MASTER,
            selected: false,
            gain: 1.0,
            mute: false,
            dim: false,
            mono: false,
            inserts: Vec::new(),
            latency: None,
            meter: None,
            cue_gain: 1.0,
            cue_mute: false,
            cue_label: Some("Cue".to_owned()),
        }
    }
}

impl MasterStripView {
    pub fn with_gain(mut self, gain: f32) -> Self {
        self.gain = gain;
        self
    }

    pub fn with_meter(mut self, meter: MeterTelemetry) -> Self {
        self.meter = Some(meter);
        self
    }

    pub fn with_inserts(mut self, inserts: Vec<InsertSlotView>) -> Self {
        self.inserts = inserts;
        self
    }

    pub fn with_latency(mut self, latency: PdcLatency) -> Self {
        self.latency = Some(latency);
        self
    }

    pub fn with_cue(mut self, cue_gain: f32, cue_mute: bool) -> Self {
        self.cue_gain = cue_gain;
        self.cue_mute = cue_mute;
        self
    }

    pub fn with_monitor_flags(mut self, dim: bool, mono: bool, mute: bool) -> Self {
        self.dim = dim;
        self.mono = mono;
        self.mute = mute;
        self
    }
}

/// Complete commercial DAW Mixer Console view snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixerConsoleView<'a> {
    pub strips: &'a [ChannelStripView],
    pub returns: &'a [ChannelStripView],
    pub cue: Option<&'a CueStripView>,
    pub master: &'a MasterStripView,
    /// Optional host-controlled density override; when `None`, uses `MixerConsoleState.density`.
    pub density: Option<StripDensity>,
    /// Optional host-controlled section visibility; when `None`, uses `MixerConsoleState.sections`.
    pub sections: Option<SectionVisibility>,
    /// Show the top console control bar (density toggle, section visibility pills, total PDC).
    pub show_toolbar: bool,
}

impl<'a> MixerConsoleView<'a> {
    pub fn new(strips: &'a [ChannelStripView], master: &'a MasterStripView) -> Self {
        Self {
            strips,
            returns: &[],
            cue: None,
            master,
            density: None,
            sections: None,
            show_toolbar: true,
        }
    }

    pub fn with_returns(mut self, returns: &'a [ChannelStripView]) -> Self {
        self.returns = returns;
        self
    }

    pub fn with_cue(mut self, cue: &'a CueStripView) -> Self {
        self.cue = Some(cue);
        self
    }

    pub fn with_density(mut self, density: StripDensity) -> Self {
        self.density = Some(density);
        self
    }

    pub fn with_sections(mut self, sections: SectionVisibility) -> Self {
        self.sections = Some(sections);
        self
    }

    pub fn with_toolbar(mut self, show: bool) -> Self {
        self.show_toolbar = show;
        self
    }
}

/// Key-based actions emitted by `Ui::mixer_console_page`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MixerConsoleAction {
    SetDensity(StripDensity),
    ToggleSection(MixerSection),
    Select {
        track: MixerTrackKey,
        modifiers: Modifiers,
    },
    ToggleGroupFold(MixerTrackKey),
    SetGain {
        track: MixerTrackKey,
        gain: f32,
        phase: ControlPhase,
    },
    SetPan {
        track: MixerTrackKey,
        pan: f32,
        phase: ControlPhase,
    },
    SetStereoWidth {
        track: MixerTrackKey,
        width: f32,
        phase: ControlPhase,
    },
    ToggleMute(MixerTrackKey),
    ToggleSolo {
        track: MixerTrackKey,
        modifiers: Modifiers,
    },
    ToggleArm(MixerTrackKey),
    CycleMonitor(MixerTrackKey),
    ToggleCueListen(MixerTrackKey),
    OpenInsert {
        track: MixerTrackKey,
        device: MixerDeviceKey,
    },
    ToggleInsertBypass {
        track: MixerTrackKey,
        device: MixerDeviceKey,
    },
    AddInsert {
        track: MixerTrackKey,
    },
    OpenDeviceChain(MixerTrackKey),
    SetSendGain {
        track: MixerTrackKey,
        target: MixerTrackKey,
        gain: f32,
        phase: ControlPhase,
    },
    ToggleSendTap {
        track: MixerTrackKey,
        target: MixerTrackKey,
    },
    ToggleSendEnabled {
        track: MixerTrackKey,
        target: MixerTrackKey,
    },
    AddSend {
        track: MixerTrackKey,
    },
    ClearClip(MixerTrackKey),
    SetCueGain {
        gain: f32,
        phase: ControlPhase,
    },
    ToggleCueMute,
    SetMasterGain {
        gain: f32,
        phase: ControlPhase,
    },
    ToggleMasterMute,
    ToggleMasterDim,
    ToggleMasterMono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConsoleControl {
    Gain(MixerTrackKey),
    Pan(MixerTrackKey),
    Width(MixerTrackKey),
    Send(MixerTrackKey, MixerTrackKey),
    CueGain,
    MasterGain,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PeakHoldEntry {
    pub(super) hold_db: [f32; 2],
    pub(super) peak_time: [f64; 2],
    pub(super) last_now: f64,
}

impl PeakHoldEntry {
    pub(super) fn update(&mut self, peak_db: [f32; 2], now: f64) -> [f32; 2] {
        let dt = (now - self.last_now).max(0.0) as f32;
        self.last_now = now;
        for (ch, &raw_peak) in peak_db.iter().enumerate() {
            let level = if raw_peak.is_finite() {
                raw_peak
            } else {
                super::taper::FADER_MIN_DB
            };
            if level >= self.hold_db[ch] {
                self.hold_db[ch] = level;
                self.peak_time[ch] = now;
            } else if now - self.peak_time[ch] >= PEAK_HOLD_SECONDS {
                self.hold_db[ch] = (self.hold_db[ch] - PEAK_HOLD_DECAY_DB_PER_SEC * dt).max(level);
            }
        }
        self.hold_db
    }
}

/// Persistent view-side UI interaction state for the commercial Mixer Console.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixerConsoleState {
    pub density: StripDensity,
    pub sections: SectionVisibility,
    pub scroll: Scroll,
    pub(super) held: Option<Held<ConsoleControl>>,
    pub(super) send_scroll: HashMap<MixerTrackKey, usize>,
    pub(super) peak_holds: HashMap<MixerTrackKey, PeakHoldEntry>,
}

impl MixerConsoleState {
    pub fn new(density: StripDensity) -> Self {
        Self {
            density,
            ..Self::default()
        }
    }

    pub fn set_density(&mut self, density: StripDensity) {
        self.density = density;
    }

    pub fn density(&self) -> StripDensity {
        self.density
    }

    pub fn send_offset(&self, track: MixerTrackKey) -> usize {
        self.send_scroll.get(&track).copied().unwrap_or(0)
    }

    pub fn set_send_offset(&mut self, track: MixerTrackKey, offset: usize) {
        self.send_scroll.insert(track, offset);
    }

    pub fn clear_peak_hold(&mut self, track: MixerTrackKey) {
        self.peak_holds.remove(&track);
    }

    pub fn clear_all_peak_holds(&mut self) {
        self.peak_holds.clear();
    }

    /// Deterministically updates the peak-hold marker from real telemetry and frame timestamp.
    pub(super) fn resolve_peak_hold(
        &mut self,
        track: MixerTrackKey,
        telemetry: &MeterTelemetry,
        now: f64,
    ) -> [f32; 2] {
        if let Some(hold) = telemetry.peak_hold_db {
            return hold;
        }
        let entry = self
            .peak_holds
            .entry(track)
            .or_insert_with(|| PeakHoldEntry {
                hold_db: [
                    if telemetry.peak_db[0].is_finite() {
                        telemetry.peak_db[0]
                    } else {
                        super::taper::FADER_MIN_DB
                    },
                    if telemetry.peak_db[1].is_finite() {
                        telemetry.peak_db[1]
                    } else {
                        super::taper::FADER_MIN_DB
                    },
                ],
                peak_time: [now, now],
                last_now: now,
            });
        entry.update(telemetry.peak_db, now)
    }
}
