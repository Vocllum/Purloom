use std::path::PathBuf;

use purloom_gfx::Color;
use purloom_ui_core::{ClipHue, ControlCraft, Key, Modifiers, ThemeId, ViewPreset, PPQ};
use purloom_widgets::{FilterMode, MiniMidiNote, OscWave};

/// High-level view mode (3 Figma presets + Comp sub-mode for Take Lane comping).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewMode {
    #[default]
    Arrange,
    Mix,
    Edit,
    Comp,
}

impl ViewMode {
    pub const fn to_preset(self) -> ViewPreset {
        match self {
            Self::Arrange => ViewPreset::Arrange,
            Self::Mix => ViewPreset::Mix,
            Self::Edit | Self::Comp => ViewPreset::Edit,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EditTool {
    #[default]
    Pointer,
    Range,
    Draw,
    Slice,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BrowserCategory {
    #[default]
    Devices,
    Instruments,
    Effects,
    Presets,
    Samples,
    Clips,
    Files,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExprLaneKind {
    #[default]
    Velocity,
    Chance,
    Gain,
    Pan,
    Timbre,
    Pressure,
    Pitch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CrossfadeCurve {
    #[default]
    EqualPower,
    Linear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CompToolMode {
    #[default]
    Comp,
    Audition,
    Trim,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CompZoomTab {
    Transient,
    #[default]
    ZeroCrossing,
    Spectrum,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrackKindVm {
    Group,
    #[default]
    Audio,
    Midi,
    /// Hybrid track capable of simultaneous MIDI/Instrument and Audio routing.
    AudioOrInstrument,
    Return,
    Master,
}

impl TrackKindVm {
    pub const fn is_hybrid(self) -> bool {
        matches!(self, Self::AudioOrInstrument)
    }

    pub const fn accepts_midi(self) -> bool {
        matches!(self, Self::Midi | Self::AudioOrInstrument)
    }

    pub const fn accepts_audio(self) -> bool {
        matches!(self, Self::Audio | Self::AudioOrInstrument)
    }

    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::AudioOrInstrument => "Hybrid",
            Self::Midi => "MIDI",
            Self::Audio => "Audio",
            Self::Group => "Group",
            Self::Return => "Return",
            Self::Master => "Master",
        }
    }

    pub const fn default_input_label(self) -> &'static str {
        match self {
            Self::AudioOrInstrument => "MIDI 1 + 立体声 1–2",
            Self::Midi => "全部 MIDI · 通道 1",
            Self::Audio => "立体声输入 1–2",
            Self::Group => "编组总线",
            Self::Return => "效果返回",
            Self::Master => "内部总线",
        }
    }
}

/// Splits a hybrid track input label (e.g. `"MIDI 1 + 立体声 1–2"`) into `(midi_in, audio_in)`.
pub fn split_hybrid_input_labels(input_label: &str) -> (String, String) {
    let trimmed = input_label.trim();
    if trimmed.is_empty() {
        return ("全部 MIDI · 通道 1".to_owned(), "立体声输入 1–2".to_owned());
    }
    if let Some((left, right)) = trimmed.split_once('+').or_else(|| trimmed.split_once('|')) {
        let l = left.trim();
        let r = right.trim();
        return (
            if l.is_empty() {
                "全部 MIDI · 通道 1".to_owned()
            } else {
                l.to_owned()
            },
            if r.is_empty() {
                "立体声输入 1–2".to_owned()
            } else {
                r.to_owned()
            },
        );
    }
    if trimmed.contains("MIDI") || trimmed.contains("midi") {
        (trimmed.to_owned(), "立体声输入 1–2".to_owned())
    } else if trimmed == "无输入" {
        ("无输入".to_owned(), "无输入".to_owned())
    } else {
        ("全部 MIDI · 通道 1".to_owned(), trimmed.to_owned())
    }
}

pub fn format_hybrid_input_label(midi_in: &str, audio_in: &str) -> String {
    format!("{} + {}", midi_in.trim(), audio_in.trim())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipKindVm {
    #[default]
    Audio,
    Midi,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceKindVm {
    PolySynth,
    Ladder24,
    ParallelRack,
    TiltEq,
    BasicSynth,
    WavetableSynth,
    FmSynth,
    AudioRateFm,
    ModMatrixVoice,
    DrumKit,
    DrumMachine,
    PeakEq,
    Compressor,
    Reverb,
    FeedbackEcho,
    Delay,
    Chorus,
    Gain,
    Generic { suite_id: String, category: String },
}

impl Default for DeviceKindVm {
    fn default() -> Self {
        Self::Generic {
            suite_id: String::new(),
            category: String::new(),
        }
    }
}

/// Maps a factory device id or suite id (e.g. `"purloom.compressor"` / `"compressor"`) to a
/// specialized `DeviceKindVm`, falling back to `Generic` for custom/unknown suites.
pub fn device_kind_from_id(id: &str, category: &str) -> DeviceKindVm {
    let tail = id.rsplit('.').next().unwrap_or(id);
    match tail {
        "basic-synth" => DeviceKindVm::BasicSynth,
        "wavetable-synth" => DeviceKindVm::WavetableSynth,
        "fm-synth" => DeviceKindVm::FmSynth,
        "audio-rate-fm" => DeviceKindVm::AudioRateFm,
        "mod-matrix-voice" => DeviceKindVm::ModMatrixVoice,
        "drum-kit" => DeviceKindVm::DrumKit,
        "drum-machine" => DeviceKindVm::DrumMachine,
        "peak-eq" => DeviceKindVm::PeakEq,
        "compressor" => DeviceKindVm::Compressor,
        "reverb" => DeviceKindVm::Reverb,
        "feedback-echo" => DeviceKindVm::FeedbackEcho,
        "delay" => DeviceKindVm::Delay,
        "chorus" => DeviceKindVm::Chorus,
        "gain" | "gain-effect" => DeviceKindVm::Gain,
        _ => DeviceKindVm::Generic {
            suite_id: id.to_owned(),
            category: category.to_owned(),
        },
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevicePresetVm {
    pub name: String,
    pub is_user: bool,
    pub category: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioEngineSummaryVm {
    pub driver: String,
    pub device_name: String,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub latency_ms: f32,
    pub cpu_pct: f32,
    pub available_rates: Vec<u32>,
    pub available_buffers: Vec<u32>,
    pub active: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SectionMarkerVm {
    pub name: String,
    pub range_label: String,
    pub start_tick: f64,
    pub end_tick: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AutoPointVm {
    pub tick: f64,
    pub value: f32,
    pub hold: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ClipVm {
    pub id: u64,
    pub track_id: u64,
    pub title: String,
    pub kind: ClipKindVm,
    pub start_tick: f64,
    pub length_ticks: f64,
    pub hue: ClipHue,
    pub custom_color: Option<Color>,
    pub muted: bool,
    pub fade_in_ticks: f64,
    pub fade_out_ticks: f64,
    pub loop_bars: f32,
    pub loop_length_ticks: Option<i64>,
    pub gain_db: f32,
    pub transpose: i32,
    pub fine_pitch_cents: i32,
    pub source_offset_ticks: i64,
    pub source_rate_hz: u32,
    pub audio_trim: Option<super::AudioTrimVm>,
    pub loop_enabled: bool,
    pub stretch_mode: String,
    pub peaks: Vec<(f32, f32)>,
    pub mini_notes: Vec<MiniMidiNote>,
}

impl ClipVm {
    pub(crate) fn source_offset_label(&self) -> String {
        let frames = self.source_offset_ticks.max(0);
        if frames == 0 {
            return "0 ms".into();
        }
        if self.source_rate_hz == 0 {
            return format!("{frames} fr");
        }
        let seconds = frames as f64 / self.source_rate_hz as f64;
        if seconds < 0.001 {
            format!("{frames} fr")
        } else if seconds < 1. {
            format!("{:.0} ms", seconds * 1000.)
        } else if seconds < 60. {
            format!("{seconds:.3} s")
        } else {
            let tenths = (seconds * 10.).round() as u64;
            if tenths < 36000 {
                format!(
                    "{:02}:{:02}.{}",
                    tenths / 600,
                    tenths / 10 % 60,
                    tenths % 10
                )
            } else {
                format!(
                    "{}:{:02}:{:02}",
                    tenths / 36000,
                    tenths / 600 % 60,
                    tenths / 10 % 60
                )
            }
        }
    }

    fn same_offset_as(&self, other: &Self) -> bool {
        if self.source_rate_hz == 0 || other.source_rate_hz == 0 {
            return self.source_offset_ticks == other.source_offset_ticks
                && (self.source_offset_ticks == 0 || self.source_rate_hz == other.source_rate_hz);
        }
        i128::from(self.source_offset_ticks) * i128::from(other.source_rate_hz)
            == i128::from(other.source_offset_ticks) * i128::from(self.source_rate_hz)
    }

    pub fn pitch_parts(pitch: f32) -> (i32, i32) {
        let cents = (pitch.clamp(
            purloom_core::CLIP_PITCH_MIN_SEMITONES,
            purloom_core::CLIP_PITCH_MAX_SEMITONES,
        ) * 100.)
            .round() as i32;
        let semitones = (cents + 50).div_euclid(100);
        (semitones, cents - semitones * 100)
    }

    pub(crate) fn pitch(&self) -> f32 {
        self.transpose as f32 + self.fine_pitch_cents as f32 * 0.01
    }

    pub(crate) fn transpose_limit(&self) -> f32 {
        if self.kind == ClipKindVm::Audio {
            purloom_core::CLIP_PITCH_MAX_SEMITONES
        } else {
            24.
        }
    }

    pub(crate) fn transpose_norm(&self) -> f32 {
        (0.5 + 0.5 * self.transpose as f32 / self.transpose_limit()).clamp(0., 1.)
    }
    pub(crate) fn loop_ticks(&self) -> i64 {
        let limit = (self.length_ticks.round() as i64).max(1);
        self.loop_length_ticks.unwrap_or(limit).clamp(1, limit)
    }

    pub(crate) fn loop_label(&self, vm: &StudioViewModel, ticks: i64) -> String {
        let step = (vm.measure_at(self.start_tick).beat * 0.25).max(1.) as i64;
        if ticks < step || (ticks != self.length_ticks.round() as i64 && ticks % step != 0) {
            format!("{ticks} tk")
        } else {
            vm.musical_duration(self.start_tick, ticks as f64)
        }
    }

    pub(crate) fn overlaps(&self, track: u64, a: f64, b: f64) -> bool {
        self.track_id == track
            && self.start_tick < a.max(b)
            && self.start_tick + self.length_ticks > a.min(b)
    }

    pub fn color(&self, theme: ThemeId) -> Color {
        self.custom_color.unwrap_or_else(|| self.hue.color(theme))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SendVm {
    pub id: u64,
    pub name: String,
    pub db: f32,
    pub norm: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutoScale {
    Gain,
    Pan,
    Param,
}

impl AutoScale {
    pub(crate) fn norm(self, raw: f32) -> f32 {
        let raw = if raw.is_finite() { raw } else { 0. };
        match self {
            Self::Gain => (raw.clamp(0., purloom_core::MAX_GAIN) / purloom_core::MAX_GAIN).sqrt(),
            Self::Pan => raw.clamp(-1., 1.) * 0.5 + 0.5,
            Self::Param => raw.clamp(0., 1.),
        }
    }

    pub(crate) fn value(self, norm: f32) -> f32 {
        let n = if (norm - 0.5).abs() < 1e-5 {
            0.5
        } else {
            norm.clamp(0., 1.)
        };
        match self {
            Self::Gain => n * n * purloom_core::MAX_GAIN,
            Self::Pan => n * 2. - 1.,
            Self::Param => n,
        }
    }

    pub(crate) fn reading(self, value: f32) -> String {
        match self {
            Self::Gain if value <= 0. => "−∞ dB".to_owned(),
            Self::Gain => format!("{:+.1} dB", 20. * value.log10()),
            Self::Pan if value.abs() < 0.005 => "C".to_owned(),
            Self::Pan if value < 0. => format!("L{:.0}", -value * 100.),
            Self::Pan => format!("R{:.0}", value * 100.),
            Self::Param => format!("{:.0}%", value * 100.),
        }
    }
}

impl TrackVm {
    pub(crate) fn auto_scale(&self) -> AutoScale {
        match self.auto_target.as_ref() {
            Some(purloom_core::Target::Pan(_)) => AutoScale::Pan,
            Some(purloom_core::Target::Param(_)) => AutoScale::Param,
            _ => AutoScale::Gain,
        }
    }
}

pub(crate) fn automation_label(target: &str) -> &str {
    match target {
        "Volume" => "音量",
        "Pan" => "声像",
        other => other,
    }
}

#[derive(Clone, Debug, Default)]
pub struct TrackVm {
    pub id: u64,
    pub name: String,
    pub kind: TrackKindVm,
    pub parent_group: Option<u64>,
    pub routing_label: String,
    pub input_label: String,
    pub sidechain_label: String,
    pub hue: ClipHue,
    pub custom_color: Option<Color>,
    pub gain_db: f32,
    pub pan: f32,
    pub fx_send: f32,
    pub room_send: f32,
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    pub folded: bool,
    pub auto_open: bool,
    pub auto_label: String,
    pub auto_target: Option<purloom_core::Target>,
    pub auto_source: String,
    pub auto_readout: String,
    pub auto_targets: Vec<String>,
    pub auto_points: Vec<AutoPointVm>,
    pub meter_l: f32,
    pub meter_r: f32,
    pub peak_hold_l: f32,
    pub peak_hold_r: f32,
    pub clip_l: bool,
    pub clip_r: bool,
    pub peak_db: f32,
    pub inserts: Vec<String>,
    pub insert_states: Vec<(u64, String, bool)>,
    pub child_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceParamAddress {
    pub generation: u64,
    pub leaf: u64,
    pub kind: &'static str,
    pub version: u32,
    pub key: &'static str,
}

pub trait DeviceUnit: std::fmt::Debug + Send + Sync {
    fn reading(&self, normalized: f32) -> String;
    fn address(&self) -> DeviceParamAddress;
    fn entry(&self, normalized: f32) -> (purloom_widgets::field::NumericDomain, f32);
    fn normalize(&self, displayed: f32) -> Option<f32>;
}

pub type DeviceUnits = std::collections::BTreeMap<(u64, u64), std::sync::Arc<dyn DeviceUnit>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceParamVm {
    pub id: u64,
    pub key: String,
    pub label: String,
    pub unit: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub value: f32,
    pub bipolar: bool,
    pub mod_range: Option<f32>,
    pub readout: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SurfaceWidgetKindVm {
    #[default]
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DeviceViewportKind {
    #[default]
    Summary,
    OscillatorAdsr,
    FilterEq,
    CompressorDynamics,
    TimeScope,
    DrumPads,
    GainMeter,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceControlVm {
    pub kind: SurfaceWidgetKindVm,
    pub col: u16,
    pub row: u16,
    pub col_span: u16,
    pub row_span: u16,
    pub target_param_key: Option<String>,
    pub target_param_id: Option<u64>,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceSurfaceVm {
    pub columns: u16,
    pub rows: u16,
    pub controls: Vec<SurfaceControlVm>,
    pub viewport: DeviceViewportKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContainerCellVm {
    pub node_id: u64,
    pub kind: String,
    pub label: String,
    pub enabled: bool,
    pub domain_badge: &'static str,
    pub primary_readout: String,
    pub(crate) controls: Vec<LayerControlVm>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LayerControlVm {
    pub key: &'static str,
    pub label: &'static str,
    pub binding: String,
}

impl ContainerCellVm {
    pub(crate) fn parameter<'a>(
        &self,
        device: &'a DeviceVm,
        key: &str,
    ) -> Option<&'a DeviceParamVm> {
        let control = self.controls.iter().find(|c| c.key == key)?;
        device.params.iter().find(|p| p.key == control.binding)
    }

    pub(crate) fn readout<'a>(
        &'a self,
        device: &'a DeviceVm,
        mut fits: impl FnMut(&str) -> bool,
    ) -> std::borrow::Cow<'a, str> {
        use std::borrow::Cow;
        let Some(primary) = self
            .controls
            .first()
            .filter(|c| matches!(c.key, "cutoff" | "freq"))
            .and_then(|c| self.parameter(device, c.key))
            .filter(|p| !p.readout.is_empty())
        else {
            return Cow::Borrowed(&self.primary_readout);
        };
        let mut result = Cow::Borrowed(primary.readout.as_str());
        for ctrl in self.controls.iter().skip(1) {
            let Some(p) = self.parameter(device, ctrl.key) else {
                continue;
            };
            let prefix = if ctrl.key == "q" { "Q " } else { "" };
            let candidate = format!("{result} · {prefix}{}", p.readout);
            if !fits(&candidate) {
                break;
            }
            result = Cow::Owned(candidate);
        }
        result
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContainerLayerVm {
    pub index: usize,
    pub name: String,
    pub cells: Vec<ContainerCellVm>,
    pub gain_node_id: Option<u64>,
    pub gain_norm: f32,
    /// The unique root-level FX layer tail we can safely insert a processor before.
    pub effect_target: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstrumentVoiceTarget {
    pub note_id: u64,
    pub feed_wire_id: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceContainerVm {
    pub owner_device_id: u64,
    pub mode_label: String,
    pub is_instrument: bool,
    pub voice_target: Option<InstrumentVoiceTarget>,
    pub layers: Vec<ContainerLayerVm>,
    pub selected_node_id: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceVm {
    pub id: u64,
    pub name: String,
    pub preset: String,
    pub subtitle: String,
    pub kind: DeviceKindVm,
    pub enabled: bool,
    pub osc_wave: OscWave,
    pub filter_mode: FilterMode,
    pub tilt_linear: bool,
    pub params: Vec<DeviceParamVm>,
    pub presets: Vec<DevicePresetVm>,
    pub active_param_page: usize,
    pub surface: Option<DeviceSurfaceVm>,
    pub show_all_params: bool,
    pub container: Option<DeviceContainerVm>,
}

#[derive(Clone, Debug)]
pub struct NoteEnvelopesVm {
    pub(crate) length_ticks: i64,
    pub(crate) timbre: Vec<purloom_core::ExprBreakpoint>,
    pub(crate) pressure: Vec<purloom_core::ExprBreakpoint>,
    pub(crate) pitch: Vec<purloom_core::ExprBreakpoint>,
}

impl NoteEnvelopesVm {
    pub(crate) fn points(&self, lane: ExprLaneKind) -> &[purloom_core::ExprBreakpoint] {
        match lane {
            ExprLaneKind::Timbre => &self.timbre,
            ExprLaneKind::Pressure => &self.pressure,
            ExprLaneKind::Pitch => &self.pitch,
            _ => &[],
        }
    }
}

#[derive(Clone, Debug)]
pub struct MidiNoteVm {
    pub id: u64,
    pub start_beat: f32,
    pub len_beats: f32,
    pub pitch: i32,
    pub velocity: u8,
    pub release_velocity: u8,
    pub chance: f32,
    pub gain_db: f32,
    pub pan: f32,
    pub timbre: f32,
    pub pressure: f32,
    pub pitch_bend_cents: f32,
    pub selected: bool,
    pub envelopes: Option<Box<NoteEnvelopesVm>>,
    /// Editable normalized breakpoints for the active expression lane only.
    pub mpe_curve: Vec<(f32, f32)>,
}

impl MidiNoteVm {
    pub(crate) fn project_curve(&mut self, lane: ExprLaneKind) {
        self.mpe_curve.clear();
        let Some(source) = self.envelopes.as_deref() else {
            return;
        };
        let len = source.length_ticks as f32;
        self.mpe_curve.extend(source.points(lane).iter().map(|bp| {
            let norm = if lane == ExprLaneKind::Pitch {
                bp.value / (2. * crate::piano_roll::EXPR_PITCH_MAX_CENTS) + 0.5
            } else {
                bp.value
            };
            (
                (bp.offset_ticks.0 as f32 / len).clamp(0., 1.),
                norm.clamp(0., 1.),
            )
        }));
    }
}

impl Default for MidiNoteVm {
    fn default() -> Self {
        Self {
            id: 0,
            start_beat: 0.0,
            len_beats: 0.5,
            pitch: 60,
            velocity: 100,
            release_velocity: 64,
            chance: 1.0,
            gain_db: 0.0,
            pan: 0.0,
            timbre: 0.0,
            pressure: 0.0,
            pitch_bend_cents: 0.0,
            selected: false,
            envelopes: None,
            mpe_curve: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChordVm {
    pub name: String,
    pub roman: String,
    pub start_beat: f32,
    pub len_beats: f32,
}

#[derive(Clone, Debug, Default)]
pub struct CompTakeVm {
    pub id: u64,
    pub index: usize,
    pub label: String,
    pub subtitle: String,
    pub usage_label: String,
    pub solo: bool,
    pub source_clip_id: Option<u64>,
    pub active_ranges: Vec<(f32, f32)>,
    pub peaks: Vec<(f32, f32)>,
}

#[derive(Clone, Debug, Default)]
pub struct BrowserItemVm {
    pub id: u64,
    pub entry_key: String,
    pub section: String,
    pub name: String,
    pub subtitle: String,
    pub icon_kind: u8,
    pub selected: bool,
    pub category: BrowserCategory,
}

pub const HISTOGRAM_BINS: usize = 16;

/// Target parameter displayed in the multi-selection Context Inspector histogram.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HistogramTargetKind {
    #[default]
    NoteVelocity,
    NotePitch,
    NoteTimingOffset,
    NoteDuration,
    ClipGain,
    ClipTranspose,
    ClipPan,
    ClipFades,
    TrackGain,
    TrackPan,
}

impl HistogramTargetKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::NoteVelocity => "Velocity",
            Self::NotePitch => "Pitch",
            Self::NoteTimingOffset => "Timing",
            Self::NoteDuration => "Duration",
            Self::ClipGain => "Gain",
            Self::ClipTranspose => "Transpose",
            Self::ClipPan => "Pan",
            Self::ClipFades => "Fades",
            Self::TrackGain => "Gain",
            Self::TrackPan => "Pan",
        }
    }

    pub const fn short_tab(self) -> &'static str {
        match self {
            Self::NoteVelocity => "力度",
            Self::NotePitch => "音高",
            Self::NoteTimingOffset => "时间",
            Self::NoteDuration => "时长",
            Self::ClipGain => "增益",
            Self::ClipTranspose => "音高",
            Self::ClipPan => "声像",
            Self::ClipFades => "淡化",
            Self::TrackGain => "增益",
            Self::TrackPan => "声像",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::NoteVelocity => "",
            Self::NotePitch | Self::ClipTranspose => "st",
            Self::NoteTimingOffset | Self::NoteDuration | Self::ClipFades => "bt",
            Self::ClipGain | Self::TrackGain => "dB",
            Self::ClipPan | Self::TrackPan => "%",
        }
    }
}

/// Precomputed statistical distribution for one scalar property across a multi-selection.
#[derive(Clone, Debug, PartialEq)]
pub struct HistogramSummaryVm {
    pub count: usize,
    pub min: f32,
    pub max: f32,
    pub mean: f32,
    pub is_mixed: bool,
    pub domain_min: f32,
    pub domain_max: f32,
    /// Normalized heights in `[0.0, 1.0]` across [`HISTOGRAM_BINS`] buckets.
    pub buckets: [f32; HISTOGRAM_BINS],
    /// Raw counts per bucket.
    pub bin_counts: [u32; HISTOGRAM_BINS],
}

impl Default for HistogramSummaryVm {
    fn default() -> Self {
        Self {
            count: 0,
            min: 0.0,
            max: 0.0,
            mean: 0.0,
            is_mixed: false,
            domain_min: 0.0,
            domain_max: 1.0,
            buckets: [0.0; HISTOGRAM_BINS],
            bin_counts: [0; HISTOGRAM_BINS],
        }
    }
}

impl HistogramSummaryVm {
    /// Computes min, max, mean, mixed flag, and `HISTOGRAM_BINS` distribution from `samples`.
    /// When `domain_max > domain_min`, bins span `[domain_min.min(min), domain_max.max(max)]`;
    /// otherwise bins span `[min, max]` automatically.
    pub fn from_samples(samples: &[f32], domain_min: f32, domain_max: f32) -> Self {
        let mut count = 0usize;
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0_f64;
        for &v in samples {
            if !v.is_finite() {
                continue;
            }
            count += 1;
            if v < min {
                min = v;
            }
            if v > max {
                max = v;
            }
            sum += f64::from(v);
        }
        if count == 0 {
            return Self::default();
        }
        let mean = (sum / count as f64) as f32;
        let is_mixed = count > 1 && (max - min).abs() > 1e-4;

        let (eff_min, eff_max) = if domain_max > domain_min {
            (domain_min.min(min), domain_max.max(max))
        } else if (max - min).abs() > 1e-6 {
            (min, max)
        } else {
            (min - 0.5, max + 0.5)
        };

        let span = (eff_max - eff_min).max(1e-6);
        let mut bin_counts = [0_u32; HISTOGRAM_BINS];
        for &v in samples {
            if !v.is_finite() {
                continue;
            }
            let norm = ((v - eff_min) / span).clamp(0.0, 1.0);
            let idx = ((norm * HISTOGRAM_BINS as f32).floor() as usize).min(HISTOGRAM_BINS - 1);
            bin_counts[idx] = bin_counts[idx].saturating_add(1);
        }
        let peak = bin_counts.iter().copied().max().unwrap_or(0).max(1) as f32;
        let mut buckets = [0.0_f32; HISTOGRAM_BINS];
        for (dst, &c) in buckets.iter_mut().zip(bin_counts.iter()) {
            *dst = c as f32 / peak;
        }
        Self {
            count,
            min,
            max,
            mean,
            is_mixed,
            domain_min: eff_min,
            domain_max: eff_max,
            buckets,
            bin_counts,
        }
    }

    pub fn from_values_auto(samples: &[f32]) -> Self {
        Self::from_samples(samples, 0.0, 0.0)
    }

    pub fn mean_norm(&self) -> f32 {
        if self.count == 0 {
            return 0.5;
        }
        let span = (self.domain_max - self.domain_min).max(1e-6);
        ((self.mean - self.domain_min) / span).clamp(0.0, 1.0)
    }
}

/// Shifts all finite samples by `delta` and clamps into `[clamp_min, clamp_max]`.
pub fn histogram_apply_offset(
    samples: &[f32],
    delta: f32,
    clamp_min: f32,
    clamp_max: f32,
) -> Vec<f32> {
    samples
        .iter()
        .map(|&v| {
            if v.is_finite() {
                (v + delta).clamp(clamp_min, clamp_max)
            } else {
                v
            }
        })
        .collect()
}

/// Scales spread around the sample mean (`mean + (v - mean) * scale`), clamped to `[clamp_min, clamp_max]`.
pub fn histogram_apply_spread(
    samples: &[f32],
    scale: f32,
    clamp_min: f32,
    clamp_max: f32,
) -> Vec<f32> {
    let summary = HistogramSummaryVm::from_values_auto(samples);
    if summary.count == 0 {
        return samples.to_vec();
    }
    let mean = summary.mean;
    samples
        .iter()
        .map(|&v| {
            if v.is_finite() {
                (mean + (v - mean) * scale).clamp(clamp_min, clamp_max)
            } else {
                v
            }
        })
        .collect()
}

/// Applies deterministic bipolar humanization (`[-amount, +amount]`) per sample index.
pub fn histogram_apply_humanize(
    samples: &[f32],
    amount: f32,
    seed: u64,
    clamp_min: f32,
    clamp_max: f32,
) -> Vec<f32> {
    samples
        .iter()
        .enumerate()
        .map(|(idx, &v)| {
            if !v.is_finite() {
                return v;
            }
            let mut x = seed
                ^ ((idx as u64)
                    .wrapping_add(1)
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15));
            x ^= x >> 30;
            x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x ^= x >> 27;
            x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^= x >> 31;
            let unit = ((x >> 40) as f32 / ((1_u32 << 24) as f32)) * 2.0 - 1.0;
            (v + unit * amount).clamp(clamp_min, clamp_max)
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoteMultiSelectSummaryVm {
    pub count: usize,
    pub velocity: HistogramSummaryVm,
    pub pitch: HistogramSummaryVm,
    pub timing_offset: HistogramSummaryVm,
    pub duration: HistogramSummaryVm,
    pub release_velocity: HistogramSummaryVm,
    pub chance: HistogramSummaryVm,
    pub pressure: HistogramSummaryVm,
    pub timbre: HistogramSummaryVm,
    pub pitch_bend_cents: HistogramSummaryVm,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipMultiSelectSummaryVm {
    pub count: usize,
    pub start_mixed: bool,
    pub length_mixed: bool,
    pub offset_mixed: bool,
    pub loop_enabled_mixed: bool,
    pub loop_bars_mixed: bool,
    pub kind_mixed: bool,
    pub gain_db: HistogramSummaryVm,
    pub transpose: HistogramSummaryVm,
    pub pan: HistogramSummaryVm,
    pub fade_in_beats: HistogramSummaryVm,
    pub fade_out_beats: HistogramSummaryVm,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackMultiSelectSummaryVm {
    pub count: usize,
    pub gain_db: HistogramSummaryVm,
    pub pan: HistogramSummaryVm,
    pub kind_mixed: bool,
    pub mute_mixed: bool,
    pub solo_mixed: bool,
    pub arm_mixed: bool,
    pub input_mixed: bool,
    pub output_mixed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MultiSelectSummaryVm {
    pub active_histogram: HistogramTargetKind,
    pub hist_offset_delta: f32,
    pub hist_spread_pct: f32,
    pub hist_humanize_pct: f32,
    pub notes: NoteMultiSelectSummaryVm,
    pub clips: ClipMultiSelectSummaryVm,
    pub tracks: TrackMultiSelectSummaryVm,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipWarpVm {
    pub clip_id: u64,
    pub mode: String,
    pub ratio: f32,
    pub markers: Vec<(f64, i64)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GraphPortDomainVm {
    #[default]
    Audio,
    Event,
    Control,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphPortVm {
    pub key: String,
    pub label: String,
    pub is_output: bool,
    pub domain: GraphPortDomainVm,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphNodeVm {
    pub id: u64,
    pub kind: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub inputs: Vec<GraphPortVm>,
    pub outputs: Vec<GraphPortVm>,
    pub params: Vec<(String, f32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphWireVm {
    pub id: u64,
    pub from_node: Option<u64>,
    pub from_port: String,
    pub to_node: Option<u64>,
    pub to_port: String,
    pub amount: f32,
    pub domain: GraphPortDomainVm,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceGraphVm {
    pub owner_device_id: u64,
    pub name: String,
    pub suite_inputs: Vec<GraphPortVm>,
    pub suite_outputs: Vec<GraphPortVm>,
    pub nodes: Vec<GraphNodeVm>,
    pub wires: Vec<GraphWireVm>,
    pub exposed_keys: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceTelemetryVm {
    pub device_id: u64,
    pub pdc_frames: u32,
    pub pdc_ms: f32,
    pub gr_db: Option<f32>,
    pub spectrum_db: Vec<f32>,
    pub mod_live_values: Vec<(u64, f32)>,
}

/// Complete view snapshot for rendering and editing in `V2Workbench`.
#[derive(Clone, Debug)]
pub struct StudioViewModel {
    pub project_title: String,
    /// Studio generation and revision that produced the clip geometry.
    pub audio_edge_scope: (u64, u64),
    pub save_status: String,
    pub is_dirty: bool,
    pub playing: bool,
    pub recording: bool,
    pub loop_enabled: bool,
    pub metronome: bool,
    pub automation_arm: bool,
    pub auto_write_mode: crate::topbar::TopBarAutoMode,
    pub follow_playhead: bool,
    pub groove_pct: u32,
    pub bpm: f64,
    pub timeline: super::TimelineMap,
    pub meter_num: u8,
    pub meter_den: u8,
    pub key_signature: String,
    pub playhead_tick: f64,
    pub loop_start_tick: f64,
    pub loop_end_tick: f64,
    pub visible_bars: u32,
    pub arranger_origin_tick: f64,
    pub arranger_overscroll_tick: f64,
    pub arranger_scroll_y: f32,
    pub arr_snap_enabled: bool,
    pub snap_label: String,
    pub grid_label: String,
    pub edit_tool: EditTool,
    pub view_mode: ViewMode,
    pub selected_track_id: u64,
    pub selected_clip_id: u64,
    pub selected_device_id: u64,
    pub selected_track_ids: Vec<u64>,
    pub selected_clip_ids: Vec<u64>,
    pub selected_note_ids: Vec<u64>,
    pub multi_select: MultiSelectSummaryVm,
    pub launcher: crate::launcher::LauncherPanelVm,
    pub sections: Vec<SectionMarkerVm>,
    pub tracks: Vec<TrackVm>,
    pub clips: Vec<ClipVm>,
    pub devices: Vec<DeviceVm>,
    pub device_units: DeviceUnits,
    pub sends: Vec<SendVm>,
    pub midi_notes: Vec<MidiNoteVm>,
    pub chords: Vec<ChordVm>,
    pub expr_lane: ExprLaneKind,
    pub comp_takes: Vec<CompTakeVm>,
    pub comp_crossfade_ms: f32,
    pub comp_curve: CrossfadeCurve,
    pub comp_zero_cross: bool,
    pub comp_auto_xfade: bool,
    pub comp_hide_unused: bool,
    pub comp_mode: CompToolMode,
    pub comp_follow: bool,
    pub comp_audition: bool,
    pub comp_zoom_tab: CompZoomTab,
    pub comp_clip_gain_db: f32,
    pub comp_fade_in_ms: f32,
    pub comp_fade_out_ms: f32,
    pub browser_query: String,
    pub browser_category: BrowserCategory,
    pub browser_items: Vec<BrowserItemVm>,
    pub browser_scroll_y: f32,
    pub assistant_prompt: String,
    pub assistant_response: String,
    pub cpu_pct: f32,
    pub buffer_frames: Option<u32>,
    pub latency_ms: f32,
    pub audio_summary: AudioEngineSummaryVm,
    pub master_lufs: f32,
    pub momentary_lufs: f32,
    pub short_lufs: f32,
    pub lufs_target: f32,
    pub true_peak_db: f32,
    pub master_clip_l: bool,
    pub master_clip_r: bool,
    pub master_peak_hold_l: f32,
    pub master_peak_hold_r: f32,
    pub master_peaks: Vec<(f32, f32)>,
    pub master_rms_db: [f32; 2],
    pub master_spectrum_bins: Vec<f32>,
    pub device_telemetry: Vec<DeviceTelemetryVm>,
    pub device_graphs: Vec<DeviceGraphVm>,
    pub open_device_graph_id: Option<u64>,
    pub clip_warps: Vec<ClipWarpVm>,
    pub mixer_scroll_x: f32,
    pub dock_scroll_x: f32,
    pub mixer_show_inserts: bool,
    pub mixer_show_sends: bool,
    pub mixer_show_io: bool,
    pub pr_scale_lock: bool,
    pub pr_fold: bool,
    pub pr_ghost_notes: bool,
    pub pr_expr_visible: bool,
    pub pr_follow: bool,
    pub pr_audition: bool,
    pub piano_roll_auto: Vec<AutoPointVm>,
    pub pr_auto_drag_index: Option<usize>,
    pub arranger_auto_preview: Option<(u64, usize, AutoPointVm)>,
    pub color_picker_open: bool,
    pub color_apply_to_track: bool,
    pub settings: crate::dialogs_settings::SettingsDialogVm,
    pub crash_recovery: crate::dialogs_settings::CrashRecoveryPromptVm,
    pub clap_crash_banner: crate::dialogs_settings::ClapCrashBannerVm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlPhase {
    Begin,
    Update,
    End,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceGap {
    pub track_id: u64,
    pub position: usize,
    generation: u64,
    left: Option<u64>,
    right: Option<u64>,
}

impl DeviceGap {
    pub fn capture(vm: &StudioViewModel, position: usize) -> Option<Self> {
        (position <= vm.devices.len() && vm.selected_track_id != 0).then(|| Self {
            track_id: vm.selected_track_id,
            generation: vm.audio_edge_scope.0,
            position,
            left: position.checked_sub(1).map(|i| vm.devices[i].id),
            right: vm.devices.get(position).map(|d| d.id),
        })
    }

    pub fn matches_project(self, project: &purloom_core::Project, generation: u64) -> bool {
        generation == self.generation
            && project
                .track(purloom_core::TrackId(self.track_id))
                .is_some_and(|track| {
                    let ids = &track.devices;
                    self.position <= ids.len()
                        && self.position.checked_sub(1).map(|i| ids[i].id.0) == self.left
                        && ids.get(self.position).map(|device| device.id.0) == self.right
                })
    }
}

/// Actions emitted by `V2Workbench` to mutate the real `Studio` / `Project`.
#[derive(Clone, Debug, PartialEq)]
pub enum V2Action {
    // Project Lifecycle & Interchange (R1)
    NewProject {
        folder: Option<PathBuf>,
    },
    OpenProject {
        folder: Option<PathBuf>,
    },
    Save,
    AnswerUnsaved(UnsavedChoice),
    SaveAs {
        folder: Option<PathBuf>,
    },
    ImportAudio {
        files: Vec<PathBuf>,
    },
    ImportMidi {
        path: Option<PathBuf>,
    },
    ImportDawproject {
        path: Option<PathBuf>,
    },
    Export,
    ExportWav {
        path: Option<PathBuf>,
    },
    ExportWavAtRate {
        path: Option<PathBuf>,
        sample_rate: u32,
    },
    ExportMidi {
        path: Option<PathBuf>,
    },
    ExportDawproject {
        path: Option<PathBuf>,
    },

    // Transport & Global Timing (R2, R3, M4)
    TogglePlay,
    Stop,
    ToggleRecord,
    ToggleLoop,
    ToggleMetronome,
    ToggleAutomationArm,
    SetPlayheadTick(f64),
    SetBpm {
        bpm: f64,
        phase: ControlPhase,
    },
    SetGroovePct {
        pct: u32,
        phase: ControlPhase,
    },
    SetTimeSignature {
        num: u8,
        den: u8,
    },
    SetKeySignature(Option<String>),
    SetSnapDivision(String),
    SetGridDivision(String),

    // History (R2)
    Undo,
    Redo,

    // Tracks, Routing & Mixer (R2, M4)
    AddTrack {
        kind: TrackKindVm,
        name: Option<String>,
    },
    DeleteSelectedTrack,
    SelectTrack(u64),
    RenameTrack {
        track_id: u64,
        name: String,
    },
    ToggleTrackMute(u64),
    ToggleTrackSolo(u64),
    ToggleTrackArm(u64),
    SetTrackGainDb {
        track_id: u64,
        db: f32,
        phase: ControlPhase,
    },
    SetTrackPan {
        track_id: u64,
        pan: f32,
        phase: ControlPhase,
    },
    SetSendGainDb {
        track_id: u64,
        send_idx: usize,
        db: f32,
        phase: ControlPhase,
    },
    AddSend {
        track_id: u64,
        target_track_id: Option<u64>,
    },
    SetTrackInput {
        track_id: u64,
        input_label: String,
    },
    SetTrackOutput {
        track_id: u64,
        output_label: String,
    },
    SetTrackColor {
        track_id: u64,
        hue_index: Option<u8>,
        custom_color: Option<[u8; 4]>,
    },
    ToggleGroupFold(u64),
    ToggleTrackAutomation(u64),
    SelectTrackAutomationTarget {
        track_id: u64,
        param: String,
    },
    MoveTrackAutoPoint {
        track_id: u64,
        target: purloom_core::Target,
        from: AutoPointVm,
        to: AutoPointVm,
    },
    SetTrackAutoPoint {
        track_id: u64,
        tick: f64,
        value: f32,
        phase: ControlPhase,
    },
    ClearTrackClip(u64),
    ClearMasterClip,
    ToggleTrackDeviceBypass {
        track_id: u64,
        device_id: u64,
    },

    // Clips, Arranger Ops & Comping (R2, M4)
    SelectClip(u64),
    SelectClipForCommand(u64),
    SetClipSelection(Vec<u64>),
    MoveClip {
        clip_id: u64,
        start_tick: f64,
        phase: ControlPhase,
    },
    CreateClip {
        track_id: u64,
        start_tick: f64,
        length_ticks: f64,
    },
    SetClipColor {
        clip_id: u64,
        custom_color: Option<[u8; 4]>,
    },
    SetAudioClipMuted {
        clip_id: u64,
        muted: bool,
    },
    TrimAudioEdge {
        source: purloom_core::Clip,
        scope: (u64, u64),
        left: bool,
        at_tick: i64,
    },
    SetClipProperties {
        clip_id: u64,
        start_tick: Option<f64>,
        length_ticks: Option<f64>,
        source_offset_ticks: Option<i64>,
        loop_enabled: Option<bool>,
        loop_bars: Option<f32>,
        gain_db: Option<f32>,
        transpose: Option<i32>,
        phase: ControlPhase,
    },
    SplitSelectedClip,
    SplitSelectedAt(i64),
    DuplicateSelectedClip,
    DropClips {
        anchor: u64,
        track: u64,
        delta: i64,
        copy: bool,
    },
    ConsolidateSelectedClips,
    QuantizeSelection,
    BounceSelectionOrTrack,
    BounceWholeTrack(u64),
    DeleteSelectedClip,
    OpenClipInDock(u64),
    OpenClipPeek(u64),
    FlattenComp,
    BounceCompNewClip,
    SwipeCompRange {
        track_id: u64,
        lane_index: usize,
        start_tick: f64,
        end_tick: f64,
    },
    AuditionTakeLane {
        track_id: u64,
        lane_index: Option<usize>,
    },
    SetCompSettings {
        crossfade_ms: f32,
        curve: CrossfadeCurve,
        zero_cross: bool,
        auto_xfade: bool,
        hide_unused: bool,
    },
    SetCompClipFades {
        clip_id: u64,
        gain_db: f32,
        fade_in_ticks: f64,
        fade_out_ticks: f64,
        phase: ControlPhase,
    },

    // Piano Roll Notes & Expression (R2, M4)
    AddNote {
        clip_id: u64,
        start_tick: i64,
        length_ticks: i64,
        key: u8,
        velocity: u8,
    },
    EditNote {
        clip_id: u64,
        note_id: u64,
        start_tick: i64,
        length_ticks: i64,
        key: u8,
        phase: ControlPhase,
    },
    RemoveNote {
        clip_id: u64,
        note_id: u64,
    },
    SetNoteVelocity {
        clip_id: u64,
        note_id: u64,
        velocity: u8,
        phase: ControlPhase,
    },
    SetNoteExpression {
        clip_id: u64,
        note_id: u64,
        lane: ExprLaneKind,
        value: f32,
        phase: ControlPhase,
    },
    MovePianoRollAutoPoint {
        clip_id: u64,
        target: purloom_core::Target,
        from: AutoPointVm,
        to: AutoPointVm,
    },
    SetPianoRollAutoPoint {
        clip_id: u64,
        tick: f64,
        value: f32,
        phase: ControlPhase,
    },
    QuantizeNotes {
        clip_id: u64,
    },
    ToggleScaleLock(bool),

    // Devices, Presets & Parameters (R2, M4)
    AddDevice {
        track_id: u64,
        kind: String,
    },
    InsertDeviceAt {
        target: DeviceGap,
        kind: String,
    },
    SelectDevice(u64),
    ToggleDeviceBypass(u64),
    OpenDevicePeek(u64),
    BeginEqBandDrag(u64),
    EndEqBandDrag {
        device_id: u64,
        cancel: bool,
    },
    SetDeviceParam {
        device_id: u64,
        param_id: u64,
        param_key: String,
        value: f32,
        phase: ControlPhase,
    },
    SetDeviceParamModRange {
        device_id: u64,
        param_id: u64,
        param_key: String,
        mod_range: Option<f32>,
        phase: ControlPhase,
    },
    LoadDevicePreset {
        track_id: u64,
        device_id: u64,
        preset_name: String,
    },

    // Browser, Search & Assistant (R2, M4)
    SetBrowserQuery(String),
    SetBrowserCategory(BrowserCategory),
    TriggerBrowserItem(u64),
    DropBrowserDevice {
        target: DeviceGap,
        item_id: u64,
        entry_key: String,
    },
    InsertBrowserItemAt {
        item_id: u64,
        track_id: u64,
        tick: f64,
    },
    RunAssistantPrompt(String),

    // View, Theme, Audio Settings & Window Controls (R2, M4)
    SetTheme(ThemeId),
    ApplyCuratedTheme(purloom_ui_core::CuratedThemeKind),
    SetControlCraft(Option<ControlCraft>),
    SetBackdropPreset(crate::dialogs_settings::BackdropPresetKind),
    SetCustomBackdropImage {
        path: Option<PathBuf>,
    },
    ImportCustomTheme {
        path: Option<PathBuf>,
    },
    CreateThemeFromCurrent,
    SetViewMode(ViewMode),
    SetAudioSampleRate(u32),
    SetAudioBufferSize(u32),
    MinimizeWindow,
    MaximizeWindow,
    CloseWindow,

    // Mega-Wave 2: Clip Launcher, Arbitration & Transport (A1, C6, C4)
    LaunchLauncherSlot {
        track_id: u64,
        scene: u32,
    },
    StopLauncherTrack(u64),
    LaunchLauncherScene(u32),
    StopAllLauncherClips,
    ReturnTrackToArranger(u64),
    ReturnAllToArranger,
    CopyClipToLauncher {
        clip_id: u64,
        track_id: u64,
        scene: u32,
    },
    CopyLauncherSlotToArranger {
        slot_track_id: u64,
        scene: u32,
        dest_track_id: u64,
        start_tick: f64,
    },
    ClearLauncherSlot {
        track_id: u64,
        scene: u32,
    },
    SetLaunchQuantize(String),
    SetSlotFollowAction {
        track_id: u64,
        scene: u32,
        enabled: bool,
        action_a: String,
        action_b: String,
        chance_a_pct: u8,
        after_bars: f32,
    },
    SetMetronomeEnabled(bool),
    TriggerCountInRecord {
        bars: u8,
    },
    CaptureMidi,

    // Mega-Wave 2: Modulators, Sidechain, CLAP & Audition (A3, C7, A6)
    AssignModulator {
        device_id: u64,
        mod_kind: String,
        param_key: String,
        depth: f32,
    },
    RemoveModulatorSlot {
        device_id: u64,
        mod_node_id: u64,
    },
    ClearModulatorRoute {
        device_id: u64,
        wire_id: Option<u64>,
        param_key: String,
    },
    SetModulatorDepth {
        device_id: u64,
        wire_id: Option<u64>,
        param_key: String,
        depth: f32,
        phase: ControlPhase,
    },
    SetSidechainSource {
        track_id: u64,
        source_label: String,
    },
    InsertClapPlugin {
        track_id: u64,
        uid_or_path: String,
    },
    StartBrowserAudition(u64),
    StopBrowserAudition,

    // Mega-Wave 2: Automation Write Mode, Freeze, Groove & Chords (A7, A8, A9)
    CycleAutoWriteMode,
    SetAutoWriteMode(crate::topbar::TopBarAutoMode),
    ToggleFreezeSelectedTrack,
    BounceTrackInPlace {
        replace_on_track: bool,
    },
    ApplyGroove(Option<u32>),
    DetectClipChords(u64),

    // Mega-Wave 2: Settings, Crash Recovery & CLAP UX (A12, A13)
    OpenSettings(crate::dialogs_settings::SettingsTab),
    ToggleAutosave(bool),
    CycleAutosaveInterval,
    ToggleAutoRecovery(bool),
    ToggleWelcomeOnStartup(bool),
    ToggleDefaultClipFades(bool),
    CycleAudioDriver,
    CycleOutputDevice,
    AdjustMetronomeVolumeDb(f32),
    ToggleMetronomeMute,
    CycleMetronomeRouting,
    CycleCountInBars,
    CycleDagWorkers,
    CycleAmbientMode,
    ToggleReducedMotion,
    ToggleReduceTransparency,
    RebindShortcut {
        action_id: String,
        key: Key,
        mods: Modifiers,
    },
    ResetShortcut(String),
    ResetAllShortcuts,
    ToggleDefaultClapPaths,
    RemoveClapSearchPath(usize),
    AddPluginSearchPath,
    RemovePluginSearchPath {
        index: usize,
        path: String,
    },
    RescanClapPlugins,
    SnapshotExternalInsert {
        track: u64,
        slot_id: u64,
    },
    RestoreSavedInsert {
        track: u64,
        slot_id: u64,
    },
    ForgetSavedInsert {
        track: u64,
        slot_id: u64,
    },
    ReleaseInsertConflict {
        track: u64,
        slot_id: u64,
        live_track: u64,
        live_slot: u64,
        epoch: u64,
        revision: u64,
    },
    InsertScannedPlugin(crate::dialogs_settings::ScannedInsertVm),
    ReloadClapWorker(u64),
    UnquarantineClapPlugin(String),
    BypassClapSlot(u64),
    RecoverLastSession,
    DiscardRecovery,

    // Phase 2: Audio Warp & D04/D17 Inline Modular Graph
    SetClipFinePitch {
        clip_id: u64,
        cents: i32,
    },
    SetClipLoopLength {
        clip_id: u64,
        length_ticks: Option<i64>,
        activate: bool,
    },
    SetClipWarpMode {
        clip_id: u64,
        mode: String,
    },
    SetClipWarpRatio {
        clip_id: u64,
        ratio: f32,
        phase: ControlPhase,
    },
    UpsertWarpMarker {
        clip_id: u64,
        beat: f64,
        source_frame: i64,
    },
    RemoveWarpMarker {
        clip_id: u64,
        index: usize,
    },
    ToggleDeviceGraphView(u64),
    SetDeviceGraphView(Option<u64>),
    ConnectGraphPorts {
        owner_id: u64,
        from_node: Option<u64>,
        from_port: String,
        to_node: Option<u64>,
        to_port: String,
        amount: f32,
    },
    DisconnectGraphPorts {
        owner_id: u64,
        wire_id: u64,
    },
    AddGraphNode {
        owner_id: u64,
        kind: String,
        x: f32,
        y: f32,
    },
    RemoveGraphNode {
        owner_id: u64,
        node_id: u64,
    },
    MoveGraphNode {
        owner_id: u64,
        node_id: u64,
        x: f32,
        y: f32,
        phase: ControlPhase,
    },

    SaveInspectorLayout,
    TogglePinnedAction(String),
    LoopSelectedRange {
        start_tick: f64,
        end_tick: f64,
    },
    ReverseAudioClip(u64),
    NormalizeAudioClip {
        clip_id: u64,
        target_db: f32,
    },
    TransposeSelectedNotes {
        clip_id: u64,
        semitones: i32,
    },
    LegatoNotes {
        clip_id: u64,
    },
    HumanizeNotes {
        clip_id: u64,
        timing_ticks: i64,
        velocity_delta: u8,
    },
    ScaleNoteTiming {
        clip_id: u64,
        factor: f32,
    },
    AppendContainerSerialStage {
        owner_id: u64,
        layer_index: usize,
        module_kind: String,
    },
    AppendLayerEffect {
        owner_id: u64,
        layer_index: usize,
        gain_node_id: u64,
        module_kind: &'static str,
    },
    AddContainerVoice {
        owner_id: u64,
        target: InstrumentVoiceTarget,
        wave: OscWave,
    },
    AddContainerParallelLayer {
        owner_id: u64,
        module_kind: String,
    },
    ToggleContainerCellBypass {
        owner_id: u64,
        node_id: u64,
    },
    RemoveContainerCell {
        owner_id: u64,
        node_id: u64,
    },
    WrapDeviceInContainer {
        track_id: u64,
        device_id: u64,
    },
}

impl StudioViewModel {
    pub fn device_graph(&self, device_id: u64) -> Option<&DeviceGraphVm> {
        self.device_graphs
            .iter()
            .find(|g| g.owner_device_id == device_id)
    }

    pub fn clip_warp(&self, clip_id: u64) -> Option<&ClipWarpVm> {
        self.clip_warps.iter().find(|w| w.clip_id == clip_id)
    }
    /// Returns all currently selected track IDs, falling back to `selected_track_id` when
    /// `selected_track_ids` is empty.
    pub fn effective_selected_track_ids(&self) -> Vec<u64> {
        self.track_selection().to_vec()
    }

    pub(crate) fn track_selection(&self) -> &[u64] {
        if !self.selected_track_ids.is_empty() {
            &self.selected_track_ids
        } else if self.selected_track_id != 0 {
            std::slice::from_ref(&self.selected_track_id)
        } else {
            &[]
        }
    }

    /// Selected clip IDs; `selected_clip_ids` counts only while it holds `selected_clip_id`.
    pub fn effective_selected_clip_ids(&self) -> Vec<u64> {
        self.clip_selection().to_vec()
    }

    pub(crate) fn clip_selection(&self) -> &[u64] {
        if self.selected_clip_id == 0 {
            &[]
        } else if self.selected_clip_ids.contains(&self.selected_clip_id) {
            &self.selected_clip_ids
        } else {
            std::slice::from_ref(&self.selected_clip_id)
        }
    }

    /// A restored ID list seeds an empty selection; visible highlights win over stale IDs.
    pub(crate) fn resolve_note_selection(&mut self) {
        if self.selected_note_ids.is_empty() || self.midi_notes.is_empty() {
            return;
        }
        let mut ids = std::mem::take(&mut self.selected_note_ids);
        if !self.midi_notes.iter().any(|n| n.selected) {
            ids.sort_unstable();
            for note in &mut self.midi_notes {
                note.selected = ids.binary_search(&note.id).is_ok();
            }
        }
        self.refresh_multi_select_summary();
    }

    /// Returns all currently selected note IDs from `selected_note_ids` or `midi_notes[i].selected`.
    pub fn effective_selected_note_ids(&self) -> Vec<u64> {
        if !self.selected_note_ids.is_empty() {
            self.selected_note_ids.clone()
        } else {
            self.midi_notes
                .iter()
                .filter(|n| n.selected)
                .map(|n| n.id)
                .collect()
        }
    }

    /// Computes live statistical summaries & mixed-state flags for the active multi-selection.
    pub fn compute_multi_select_summary(&self) -> MultiSelectSummaryVm {
        let note_ids = self.effective_selected_note_ids();
        let sel_notes: Vec<&MidiNoteVm> = if self.selected_note_ids.is_empty() {
            self.midi_notes.iter().filter(|n| n.selected).collect()
        } else {
            self.midi_notes
                .iter()
                .filter(|n| note_ids.contains(&n.id) || n.selected)
                .collect()
        };

        let mut note_vel = Vec::with_capacity(sel_notes.len());
        let mut note_pitch = Vec::with_capacity(sel_notes.len());
        let mut note_offset = Vec::with_capacity(sel_notes.len());
        let mut note_dur = Vec::with_capacity(sel_notes.len());
        let mut note_rel = Vec::with_capacity(sel_notes.len());
        let mut note_chance = Vec::with_capacity(sel_notes.len());
        let mut note_press = Vec::with_capacity(sel_notes.len());
        let mut note_timbre = Vec::with_capacity(sel_notes.len());
        let mut note_bend = Vec::with_capacity(sel_notes.len());

        for n in &sel_notes {
            note_vel.push(f32::from(n.velocity));
            note_pitch.push(n.pitch as f32);
            let grid_step = 0.25_f32;
            let snapped = (n.start_beat / grid_step).round() * grid_step;
            note_offset.push(n.start_beat - snapped);
            note_dur.push(n.len_beats);
            note_rel.push(f32::from(n.release_velocity));
            note_chance.push(n.chance * 100.0);
            note_press.push(n.pressure * 100.0);
            note_timbre.push(n.timbre.clamp(0., 1.) * 100.0);
            note_bend.push(n.pitch_bend_cents);
        }

        let notes_summary = NoteMultiSelectSummaryVm {
            count: sel_notes.len(),
            velocity: HistogramSummaryVm::from_samples(&note_vel, 0.0, 127.0),
            pitch: HistogramSummaryVm::from_samples(&note_pitch, 0.0, 127.0),
            timing_offset: HistogramSummaryVm::from_samples(&note_offset, -0.125, 0.125),
            duration: HistogramSummaryVm::from_values_auto(&note_dur),
            release_velocity: HistogramSummaryVm::from_samples(&note_rel, 0.0, 127.0),
            chance: HistogramSummaryVm::from_samples(&note_chance, 0.0, 100.0),
            pressure: HistogramSummaryVm::from_samples(&note_press, 0.0, 100.0),
            timbre: HistogramSummaryVm::from_samples(&note_timbre, 0.0, 100.0),
            pitch_bend_cents: HistogramSummaryVm::from_values_auto(&note_bend),
        };

        let clip_ids = self.clip_selection();
        let sel_clips: Vec<&ClipVm> = self
            .clips
            .iter()
            .filter(|c| clip_ids.contains(&c.id))
            .collect();
        let beat_ticks = (PPQ * 4.0 / f64::from(self.meter_den.max(1))).max(1.0);
        let mut clip_gain = Vec::with_capacity(sel_clips.len());
        let mut clip_transpose = Vec::with_capacity(sel_clips.len());
        let mut clip_pan = Vec::with_capacity(sel_clips.len());
        let mut clip_fi = Vec::with_capacity(sel_clips.len());
        let mut clip_fo = Vec::with_capacity(sel_clips.len());
        for c in &sel_clips {
            clip_gain.push(c.gain_db);
            clip_transpose.push(c.pitch());
            let tr_pan = self
                .tracks
                .iter()
                .find(|t| t.id == c.track_id)
                .map_or(0.0, |t| t.pan * 100.0);
            clip_pan.push(tr_pan);
            clip_fi.push((c.fade_in_ticks / beat_ticks) as f32);
            clip_fo.push((c.fade_out_ticks / beat_ticks) as f32);
        }
        let first_clip = sel_clips.first().copied();
        let clips_summary = ClipMultiSelectSummaryVm {
            count: sel_clips.len(),
            start_mixed: first_clip.is_some_and(|f| {
                sel_clips
                    .iter()
                    .any(|c| (c.start_tick - f.start_tick).abs() > 1e-2)
            }),
            length_mixed: first_clip.is_some_and(|f| {
                sel_clips
                    .iter()
                    .any(|c| (c.length_ticks - f.length_ticks).abs() > 1e-2)
            }),
            offset_mixed: first_clip
                .is_some_and(|f| sel_clips.iter().any(|c| !c.same_offset_as(f))),
            loop_enabled_mixed: first_clip
                .is_some_and(|f| sel_clips.iter().any(|c| c.loop_enabled != f.loop_enabled)),
            loop_bars_mixed: first_clip
                .is_some_and(|f| sel_clips.iter().any(|c| c.loop_ticks() != f.loop_ticks())),
            kind_mixed: first_clip.is_some_and(|f| sel_clips.iter().any(|c| c.kind != f.kind)),
            gain_db: HistogramSummaryVm::from_samples(&clip_gain, -24.0, 12.0),
            transpose: HistogramSummaryVm::from_samples(
                &clip_transpose,
                purloom_core::CLIP_PITCH_MIN_SEMITONES,
                purloom_core::CLIP_PITCH_MAX_SEMITONES,
            ),
            pan: HistogramSummaryVm::from_samples(&clip_pan, -100.0, 100.0),
            fade_in_beats: HistogramSummaryVm::from_values_auto(&clip_fi),
            fade_out_beats: HistogramSummaryVm::from_values_auto(&clip_fo),
        };

        let track_ids = self.track_selection();
        let sel_tracks: Vec<&TrackVm> = self
            .tracks
            .iter()
            .filter(|t| track_ids.contains(&t.id))
            .collect();
        let mut tr_gain = Vec::with_capacity(sel_tracks.len());
        let mut tr_pan = Vec::with_capacity(sel_tracks.len());
        for t in &sel_tracks {
            tr_gain.push(t.gain_db);
            tr_pan.push(t.pan * 100.0);
        }
        let first_tr = sel_tracks.first().copied();
        let tracks_summary = TrackMultiSelectSummaryVm {
            count: sel_tracks.len(),
            gain_db: HistogramSummaryVm::from_samples(&tr_gain, -60.0, 6.0),
            pan: HistogramSummaryVm::from_samples(&tr_pan, -100.0, 100.0),
            kind_mixed: first_tr.is_some_and(|f| sel_tracks.iter().any(|t| t.kind != f.kind)),
            mute_mixed: first_tr.is_some_and(|f| sel_tracks.iter().any(|t| t.mute != f.mute)),
            solo_mixed: first_tr.is_some_and(|f| sel_tracks.iter().any(|t| t.solo != f.solo)),
            arm_mixed: first_tr.is_some_and(|f| sel_tracks.iter().any(|t| t.arm != f.arm)),
            input_mixed: first_tr
                .is_some_and(|f| sel_tracks.iter().any(|t| t.input_label != f.input_label)),
            output_mixed: first_tr.is_some_and(|f| {
                sel_tracks
                    .iter()
                    .any(|t| t.routing_label != f.routing_label)
            }),
        };

        MultiSelectSummaryVm {
            active_histogram: self.multi_select.active_histogram,
            hist_offset_delta: self.multi_select.hist_offset_delta,
            hist_spread_pct: if self.multi_select.hist_spread_pct == 0.0 {
                100.0
            } else {
                self.multi_select.hist_spread_pct
            },
            hist_humanize_pct: self.multi_select.hist_humanize_pct,
            notes: notes_summary,
            clips: clips_summary,
            tracks: tracks_summary,
        }
    }

    pub fn refresh_multi_select_summary(&mut self) {
        self.multi_select = self.compute_multi_select_summary();
    }
}
