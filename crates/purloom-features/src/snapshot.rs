//! Immutable `StudioViewModel` projected from `purloom_core::Project` (with `showcase()`
//! strictly isolated for explicit showcase mode) and `V2Action` mutations back to `Studio`.

#[path = "snapshot_showcase.rs"]
mod showcase;

pub use showcase::synth_waveform;

use std::path::PathBuf;

use purloom_core::{
    ClipId, Device, KeySignatureSpec, PortDir, PortDomain, Project, Target, Tick, TrackId,
    TrackInputSource, TrackKind, TrackOutputDest,
};
use purloom_gfx::Color;
use purloom_ui_core::{ClipHue, ThemeId, ViewPreset, PPQ};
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
    Return,
    Master,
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
    Generic {
        suite_id: String,
        category: String,
    },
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

#[derive(Clone, Debug, Default)]
pub struct AutoPointVm {
    pub tick: f64,
    pub value: f32,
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
    pub gain_db: f32,
    pub transpose: i32,
    pub source_offset_ticks: i64,
    pub loop_enabled: bool,
    pub stretch_mode: String,
    pub peaks: Vec<(f32, f32)>,
    pub mini_notes: Vec<MiniMidiNote>,
}

impl ClipVm {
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
    pub mpe_curve: Vec<(f32, f32)>,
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
            timbre: 0.5,
            pressure: 0.0,
            pitch_bend_cents: 0.0,
            selected: false,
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

/// Complete view snapshot for rendering and editing in `V2Workbench`.
#[derive(Clone, Debug)]
pub struct StudioViewModel {
    pub project_title: String,
    pub save_status: String,
    pub is_dirty: bool,
    pub playing: bool,
    pub recording: bool,
    pub loop_enabled: bool,
    pub metronome: bool,
    pub automation_arm: bool,
    pub follow_playhead: bool,
    pub groove_pct: u32,
    pub bpm: f64,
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
    pub sections: Vec<SectionMarkerVm>,
    pub tracks: Vec<TrackVm>,
    pub clips: Vec<ClipVm>,
    pub devices: Vec<DeviceVm>,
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
    pub mixer_scroll_x: f32,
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
    pub color_picker_open: bool,
    pub color_apply_to_track: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlPhase {
    Begin,
    Update,
    End,
}

/// Actions emitted by `V2Workbench` to mutate the real `Studio` / `Project`.
#[derive(Clone, Debug, PartialEq)]
pub enum V2Action {
    // Project Lifecycle & Interchange (R1)
    NewProject { folder: Option<PathBuf> },
    OpenProject { folder: Option<PathBuf> },
    Save,
    SaveAs { folder: Option<PathBuf> },
    ImportAudio { files: Vec<PathBuf> },
    ImportMidi { path: Option<PathBuf> },
    ImportDawproject { path: Option<PathBuf> },
    Export,
    ExportWav { path: Option<PathBuf> },
    ExportMidi { path: Option<PathBuf> },
    ExportDawproject { path: Option<PathBuf> },

    // Transport & Global Timing (R2, R3, M4)
    TogglePlay,
    Stop,
    ToggleRecord,
    ToggleLoop,
    ToggleMetronome,
    ToggleAutomationArm,
    SetPlayheadTick(f64),
    SetBpm { bpm: f64, phase: ControlPhase },
    SetGroovePct { pct: u32, phase: ControlPhase },
    SetTimeSignature { num: u8, den: u8 },
    SetKeySignature(Option<String>),
    SetSnapDivision(String),
    SetGridDivision(String),

    // History (R2)
    Undo,
    Redo,

    // Tracks, Routing & Mixer (R2, M4)
    AddTrack { kind: TrackKindVm, name: Option<String> },
    DeleteSelectedTrack,
    SelectTrack(u64),
    ToggleTrackMute(u64),
    ToggleTrackSolo(u64),
    ToggleTrackArm(u64),
    SetTrackGainDb { track_id: u64, db: f32, phase: ControlPhase },
    SetTrackPan { track_id: u64, pan: f32, phase: ControlPhase },
    SetSendGainDb { track_id: u64, send_idx: usize, db: f32, phase: ControlPhase },
    AddSend { track_id: u64, target_track_id: Option<u64> },
    SetTrackInput { track_id: u64, input_label: String },
    SetTrackOutput { track_id: u64, output_label: String },
    SetTrackColor { track_id: u64, hue_index: Option<u8>, custom_color: Option<[u8; 4]> },
    ToggleGroupFold(u64),
    ToggleTrackAutomation(u64),
    SelectTrackAutomationTarget { track_id: u64, param: String },
    SetTrackAutoPoint { track_id: u64, tick: f64, value: f32, phase: ControlPhase },
    ClearTrackClip(u64),
    ClearMasterClip,
    ToggleTrackDeviceBypass { track_id: u64, device_id: u64 },

    // Clips, Arranger Ops & Comping (R2, M4)
    SelectClip(u64),
    MoveClip { clip_id: u64, start_tick: f64, phase: ControlPhase },
    CreateClip { track_id: u64, start_tick: f64, length_ticks: f64 },
    SetClipColor { clip_id: u64, custom_color: Option<[u8; 4]> },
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
    DuplicateSelectedClip,
    ConsolidateSelectedClips,
    QuantizeSelection,
    BounceSelectionOrTrack,
    DeleteSelectedClip,
    OpenClipInDock(u64),
    OpenClipPeek(u64),
    FlattenComp,
    BounceCompNewClip,
    SwipeCompRange { track_id: u64, lane_index: usize, start_tick: f64, end_tick: f64 },
    AuditionTakeLane { track_id: u64, lane_index: Option<usize> },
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
    AddNote { clip_id: u64, start_tick: i64, length_ticks: i64, key: u8, velocity: u8 },
    EditNote { clip_id: u64, note_id: u64, start_tick: i64, length_ticks: i64, key: u8, phase: ControlPhase },
    RemoveNote { clip_id: u64, note_id: u64 },
    SetNoteVelocity { clip_id: u64, note_id: u64, velocity: u8, phase: ControlPhase },
    SetNoteExpression { clip_id: u64, note_id: u64, lane: ExprLaneKind, value: f32, phase: ControlPhase },
    SetPianoRollAutoPoint { clip_id: u64, tick: f64, value: f32, phase: ControlPhase },
    QuantizeNotes { clip_id: u64 },
    ToggleScaleLock(bool),

    // Devices, Presets & Parameters (R2, M4)
    AddDevice { track_id: u64, kind: String },
    SelectDevice(u64),
    ToggleDeviceBypass(u64),
    OpenDevicePeek(u64),
    SetDeviceParam { device_id: u64, param_id: u64, param_key: String, value: f32, phase: ControlPhase },
    SetDeviceParamModRange {
        device_id: u64,
        param_id: u64,
        param_key: String,
        mod_range: Option<f32>,
        phase: ControlPhase,
    },
    LoadDevicePreset { track_id: u64, device_id: u64, preset_name: String },

    // Browser, Search & Assistant (R2, M4)
    SetBrowserQuery(String),
    SetBrowserCategory(BrowserCategory),
    TriggerBrowserItem(u64),
    InsertBrowserItemAt { item_id: u64, track_id: u64, tick: f64 },
    RunAssistantPrompt(String),

    // View, Theme, Audio Settings & Window Controls (R2, M4)
    SetTheme(ThemeId),
    SetViewMode(ViewMode),
    SetAudioSampleRate(u32),
    SetAudioBufferSize(u32),
    MinimizeWindow,
    MaximizeWindow,
    CloseWindow,
}

impl Default for StudioViewModel {
    fn default() -> Self {
        Self::empty(None)
    }
}

fn gain_to_db(gain: f32) -> f32 {
    if gain <= 1e-4 {
        -60.0
    } else {
        (20.0 * gain.log10()).clamp(-60.0, 6.0)
    }
}

fn short_kind_name(kind: &str) -> String {
    let tail = kind.rsplit('.').next().unwrap_or(kind);
    let mut out = String::new();
    for (i, part) in tail.split(['-', '_']).filter(|s| !s.is_empty()).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        kind.to_owned()
    } else {
        out
    }
}

fn device_category(device: &Device) -> &'static str {
    if let Some(suite) = device.inner.as_deref() {
        let has_event_in = suite
            .ports
            .iter()
            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Event);
        if has_event_in {
            return "Instrument";
        }
        let has_audio_in = suite
            .ports
            .iter()
            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Audio);
        if has_audio_in {
            return "Effect";
        }
        "Utility"
    } else {
        "Module"
    }
}

fn find_suite_node(suite: &purloom_core::Suite, id: purloom_core::DeviceId) -> Option<&Device> {
    for node in &suite.nodes {
        if node.id == id {
            return Some(node);
        }
        if let Some(sub) = node.inner.as_deref() {
            if let Some(found) = find_suite_node(sub, id) {
                return Some(found);
            }
        }
    }
    None
}

pub fn project_devices_for_track(project: &Project, track_id: u64) -> Vec<DeviceVm> {
    let Some(track) = project.track(TrackId(track_id)) else {
        return Vec::new();
    };
    track
        .devices
        .iter()
        .map(|d| {
            let category = device_category(d).to_owned();
            if let Some(suite) = d.inner.as_deref() {
                let suite_id = suite
                    .origin
                    .as_ref()
                    .map_or_else(|| d.kind.as_str().to_owned(), |o| o.kind.as_str().to_owned());
                let name = if suite.name.is_empty() {
                    short_kind_name(&suite_id)
                } else {
                    suite.name.clone()
                };
                let panel_order: Vec<&purloom_core::Exposed> = suite
                    .panels
                    .first()
                    .filter(|p| !p.bindings.is_empty())
                    .map(|p| {
                        p.bindings
                            .iter()
                            .filter_map(|b| suite.exposed.iter().find(|e| e.key == b.exposed))
                            .collect()
                    })
                    .unwrap_or_else(|| suite.exposed.iter().collect());
                let mut params = Vec::with_capacity(panel_order.len());
                for (idx, exp) in panel_order.into_iter().enumerate() {
                    let norm = find_suite_node(suite, exp.node)
                        .and_then(|node| node.params.get(&exp.target).copied())
                        .unwrap_or(0.5)
                        .clamp(0.0, 1.0) as f32;
                    let mod_sum: f32 = suite
                        .wires
                        .iter()
                        .filter(|w| w.to.node == Some(exp.node) && w.to.key == exp.target)
                        .map(|w| w.amount as f32)
                        .sum();
                    let mod_range = (mod_sum.abs() > 1e-4).then(|| mod_sum.clamp(-1.0, 1.0));
                    params.push(DeviceParamVm {
                        id: d.id.0.wrapping_mul(1024).wrapping_add(idx as u64),
                        key: exp.key.as_str().to_owned(),
                        label: if exp.name.is_empty() {
                            exp.key.as_str().to_owned()
                        } else {
                            exp.name.clone()
                        },
                        unit: "%".to_owned(),
                        min: 0.0,
                        max: 1.0,
                        default: 0.5,
                        value: norm,
                        bipolar: false,
                        mod_range,
                        readout: format!("{:.0}%", norm * 100.0),
                    });
                }
                let kind = device_kind_from_id(&suite_id, &category);
                DeviceVm {
                    id: d.id.0,
                    name,
                    preset: "Default".to_owned(),
                    subtitle: category.clone(),
                    kind,
                    enabled: d.enabled,
                    osc_wave: OscWave::Saw,
                    filter_mode: FilterMode::LowPass24,
                    tilt_linear: true,
                    params,
                    presets: vec![DevicePresetVm {
                        name: "Default".to_owned(),
                        is_user: false,
                        category,
                    }],
                    active_param_page: 0,
                }
            } else {
                let kind_str = d.kind.as_str().to_owned();
                let params = d
                    .params
                    .iter()
                    .enumerate()
                    .map(|(idx, (k, v))| {
                        let norm = (*v).clamp(0.0, 1.0) as f32;
                        DeviceParamVm {
                            id: d.id.0.wrapping_mul(1024).wrapping_add(idx as u64),
                            key: k.as_str().to_owned(),
                            label: short_kind_name(k.as_str()),
                            unit: "%".to_owned(),
                            min: 0.0,
                            max: 1.0,
                            default: 0.5,
                            value: norm,
                            bipolar: false,
                            mod_range: None,
                            readout: format!("{:.0}%", norm * 100.0),
                        }
                    })
                    .collect();
                let kind = device_kind_from_id(&kind_str, &category);
                DeviceVm {
                    id: d.id.0,
                    name: short_kind_name(&kind_str),
                    preset: "Default".to_owned(),
                    subtitle: category.clone(),
                    kind,
                    enabled: d.enabled,
                    osc_wave: OscWave::Saw,
                    filter_mode: FilterMode::LowPass24,
                    tilt_linear: true,
                    params,
                    presets: vec![DevicePresetVm {
                        name: "Default".to_owned(),
                        is_user: false,
                        category,
                    }],
                    active_param_page: 0,
                }
            }
        })
        .collect()
}

pub fn project_sends_for_track(project: &Project, track_id: u64) -> Vec<SendVm> {
    let Some(track) = project.track(TrackId(track_id)) else {
        return Vec::new();
    };
    track
        .sends
        .iter()
        .map(|s| {
            let name = project
                .track(s.target)
                .map_or_else(|| format!("Track {}", s.target.0), |t| t.name.clone());
            let db = gain_to_db(s.gain);
            let norm = (s.gain / 1.0).clamp(0.0, 1.0);
            SendVm {
                id: s.target.0,
                name,
                db,
                norm,
            }
        })
        .collect()
}

pub fn project_notes_for_clip(project: &Project, clip_id: u64) -> Vec<MidiNoteVm> {
    let Some(nc) = project.note_clip(ClipId(clip_id)) else {
        return Vec::new();
    };
    nc.notes()
        .iter()
        .map(|n| {
            let expr = project.note_expression(n.id);
            let note_len = n.length.0.max(1) as f32;
            let mpe_curve = expr
                .map(|e| {
                    e.timbre_envelope
                        .iter()
                        .map(|bp| ((bp.offset_ticks.0 as f32 / note_len).clamp(0.0, 1.0), bp.value))
                        .collect()
                })
                .unwrap_or_default();
            MidiNoteVm {
                id: n.id.0,
                start_beat: (n.start.0 as f64 / PPQ) as f32,
                len_beats: ((n.length.0 as f64) / PPQ).max(0.01) as f32,
                pitch: i32::from(n.key),
                velocity: n.velocity,
                release_velocity: expr.map_or(64, |e| e.release_velocity),
                chance: expr.map_or(1.0, |e| e.chance),
                gain_db: expr.map_or(0.0, |e| e.gain_db),
                pan: expr.map_or(0.0, |e| e.pan),
                timbre: expr.map_or(0.5, |e| e.timbre),
                pressure: expr.map_or(0.0, |e| e.pressure),
                pitch_bend_cents: expr.map_or(0.0, |e| e.pitch_bend_cents),
                selected: false,
                mpe_curve,
            }
        })
        .collect()
}

pub fn project_comp_takes_for_track(project: &Project, track_id: u64) -> Vec<CompTakeVm> {
    project
        .take_lanes()
        .values()
        .filter(|lane| lane.track.0 == track_id)
        .enumerate()
        .map(|(index, lane)| {
            let source_clip = lane
                .source_clip
                .or_else(|| lane.active_ranges.first().map(|&(_, _, cid)| cid));
            let peaks = source_clip
                .and_then(|cid| project.clips().get(&cid))
                .and_then(|c| project.assets().get(&c.asset).map(|a| (c, a)))
                .map(|(c, a)| {
                    if c.source_frames == 0 || a.frames == 0 {
                        Vec::new()
                    } else {
                        let cols = 128_usize;
                        let mut out = Vec::with_capacity(cols);
                        let seed = c.id.0 ^ lane.id.0.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                        for i in 0..cols {
                            let t = i as f32 / cols as f32;
                            let env = (0.35 + 0.45 * (t * std::f32::consts::TAU * 4.0 + (seed % 7) as f32).sin().abs()).clamp(0.1, 0.9);
                            out.push((-env, env));
                        }
                        out
                    }
                })
                .unwrap_or_default();
            CompTakeVm {
                id: lane.id.0,
                index: index + 1,
                label: lane.name.clone(),
                subtitle: format!("Take {}", index + 1),
                usage_label: if lane.active_ranges.is_empty() {
                    "未使用".to_owned()
                } else {
                    format!("{} 段", lane.active_ranges.len())
                },
                solo: false,
                source_clip_id: source_clip.map(|c| c.0),
                active_ranges: lane
                    .active_ranges
                    .iter()
                    .map(|(s, e, _)| ((s.0 as f64 / PPQ) as f32, (e.0 as f64 / PPQ) as f32))
                    .collect(),
                peaks,
            }
        })
        .collect()
}

/// Groups browser items contiguously by `section` in first-seen order so category headers
/// never repeat in the Browser list.
pub fn group_browser_items_by_section(items: Vec<BrowserItemVm>) -> Vec<BrowserItemVm> {
    let mut section_order: Vec<String> = Vec::new();
    for item in &items {
        if !section_order.iter().any(|s| s == &item.section) {
            section_order.push(item.section.clone());
        }
    }
    let mut out = Vec::with_capacity(items.len());
    for sec in section_order {
        for item in &items {
            if item.section == sec {
                out.push(item.clone());
            }
        }
    }
    out
}

fn format_key_signature(spec: KeySignatureSpec) -> String {
    const ROOTS: [&str; 12] = [
        "C", "C#", "D", "E\u{266D}", "E", "F", "F#", "G", "A\u{266D}", "A", "B\u{266D}", "B",
    ];
    let root = ROOTS.get(usize::from(spec.root_pitch_class)).copied().unwrap_or("C");
    let scale = match spec.scale_code {
        0 => "大调",
        1 => "小调",
        2 => "Dorian",
        3 => "Phrygian",
        4 => "Lydian",
        5 => "Mixolydian",
        6 => "Locrian",
        _ => "调式",
    };
    format!("{root} {scale}")
}

fn format_track_input_label(input: TrackInputSource, project: &Project, kind: TrackKindVm) -> String {
    match input {
        TrackInputSource::None => match kind {
            TrackKindVm::Midi => "全部 MIDI · 通道 1".to_owned(),
            TrackKindVm::Audio => "立体声输入 1–2".to_owned(),
            TrackKindVm::Group => "编组总线".to_owned(),
            TrackKindVm::Return => "效果返回".to_owned(),
            TrackKindVm::Master => "内部总线".to_owned(),
        },
        TrackInputSource::AllMidi { channel: Some(ch) } => format!("全部 MIDI · 通道 {ch}"),
        TrackInputSource::AllMidi { channel: None } => "全部 MIDI".to_owned(),
        TrackInputSource::StereoAudio { pair } => {
            let ch1 = pair.saturating_mul(2).saturating_add(1);
            format!("立体声输入 {ch1}–{}", ch1 + 1)
        }
        TrackInputSource::MonoAudio { channel } => format!("单声道输入 {}", channel + 1),
        TrackInputSource::TrackOutput { track } => project
            .track(track)
            .map_or_else(|| format!("轨道 {}", track.0), |t| t.name.clone()),
    }
}

fn format_track_output_label(
    output: TrackOutputDest,
    parent_group: Option<TrackId>,
    project: &Project,
    kind: TrackKindVm,
) -> String {
    match output {
        TrackOutputDest::ParentOrMaster => {
            if kind == TrackKindVm::Master {
                "输出 1–2".to_owned()
            } else if let Some(pid) = parent_group {
                project
                    .track(pid)
                    .map_or_else(|| "Master".to_owned(), |p| p.name.clone())
            } else {
                "Master".to_owned()
            }
        }
        TrackOutputDest::Master => "Master".to_owned(),
        TrackOutputDest::Track(tid) => project
            .track(tid)
            .map_or_else(|| format!("轨道 {}", tid.0), |t| t.name.clone()),
        TrackOutputDest::HardwareStereo { pair } => {
            let ch1 = pair.saturating_mul(2).saturating_add(1);
            format!("输出 {ch1}–{}", ch1 + 1)
        }
        TrackOutputDest::None => "无输出".to_owned(),
    }
}

impl StudioViewModel {
    pub fn empty(title: Option<&str>) -> Self {
        Self {
            project_title: title
                .filter(|s| !s.is_empty())
                .unwrap_or("未命名工程")
                .to_owned(),
            save_status: String::new(),
            is_dirty: false,
            playing: false,
            recording: false,
            loop_enabled: false,
            metronome: false,
            automation_arm: false,
            follow_playhead: false,
            groove_pct: 0,
            bpm: 120.0,
            meter_num: 4,
            meter_den: 4,
            key_signature: String::new(),
            playhead_tick: 0.0,
            loop_start_tick: 0.0,
            loop_end_tick: 0.0,
            visible_bars: 24,
            arranger_origin_tick: 0.0,
            arranger_overscroll_tick: 0.0,
            arranger_scroll_y: 0.0,
            arr_snap_enabled: true,
            snap_label: "1/16".to_owned(),
            grid_label: "自适应".to_owned(),
            edit_tool: EditTool::Pointer,
            view_mode: ViewMode::Arrange,
            selected_track_id: 0,
            selected_clip_id: 0,
            selected_device_id: 0,
            sections: Vec::new(),
            tracks: Vec::new(),
            clips: Vec::new(),
            devices: Vec::new(),
            sends: Vec::new(),
            midi_notes: Vec::new(),
            chords: Vec::new(),
            expr_lane: ExprLaneKind::Velocity,
            comp_takes: Vec::new(),
            comp_crossfade_ms: 12.0,
            comp_curve: CrossfadeCurve::EqualPower,
            comp_zero_cross: true,
            comp_auto_xfade: true,
            comp_hide_unused: false,
            comp_mode: CompToolMode::Comp,
            comp_follow: true,
            comp_audition: false,
            comp_zoom_tab: CompZoomTab::ZeroCrossing,
            comp_clip_gain_db: 0.0,
            comp_fade_in_ms: 0.0,
            comp_fade_out_ms: 0.0,
            browser_query: String::new(),
            browser_category: BrowserCategory::Devices,
            browser_items: Vec::new(),
            browser_scroll_y: 0.0,
            assistant_prompt: String::new(),
            assistant_response: String::new(),
            cpu_pct: 0.0,
            buffer_frames: None,
            latency_ms: 0.0,
            audio_summary: AudioEngineSummaryVm {
                driver: "Null".to_owned(),
                device_name: "Default Output".to_owned(),
                sample_rate: 48_000,
                buffer_size: 256,
                latency_ms: 0.0,
                cpu_pct: 0.0,
                available_rates: vec![44_100, 48_000, 88_200, 96_000],
                available_buffers: vec![64, 128, 256, 512, 1024],
                active: false,
            },
            master_lufs: -60.0,
            momentary_lufs: -60.0,
            short_lufs: -60.0,
            lufs_target: -14.0,
            true_peak_db: -60.0,
            master_clip_l: false,
            master_clip_r: false,
            master_peak_hold_l: 0.0,
            master_peak_hold_r: 0.0,
            master_peaks: Vec::new(),
            mixer_scroll_x: 0.0,
            mixer_show_inserts: true,
            mixer_show_sends: true,
            mixer_show_io: true,
            pr_scale_lock: false,
            pr_fold: false,
            pr_ghost_notes: false,
            pr_expr_visible: true,
            pr_follow: true,
            pr_audition: false,
            piano_roll_auto: Vec::new(),
            color_picker_open: false,
            color_apply_to_track: true,
        }
    }

    pub fn showcase() -> Self {
        showcase::build_showcase()
    }

    pub fn reproject_selection(&mut self, project: &Project) {
        self.devices = project_devices_for_track(project, self.selected_track_id);
        if !self.devices.iter().any(|d| d.id == self.selected_device_id) {
            self.selected_device_id = self.devices.first().map_or(0, |d| d.id);
        }
        self.sends = project_sends_for_track(project, self.selected_track_id);
        self.midi_notes = project_notes_for_clip(project, self.selected_clip_id);
        self.comp_takes = project_comp_takes_for_track(project, self.selected_track_id);
    }

    pub fn from_project(project: &Project, title: Option<&str>) -> Self {
        let mut vm = Self::empty(title);
        vm.bpm = project.tempo_map().tempo_at(Tick(0)).bpm();
        let meter = project.meter_map().meter_at(Tick(0));
        vm.meter_num = meter.numerator();
        vm.meter_den = meter.denominator();
        let flags = project.studio_flags();
        vm.metronome = flags.metronome_enabled;
        vm.automation_arm = flags.automation_write_enabled;
        vm.groove_pct = flags.groove_pct;
        vm.key_signature = flags
            .key_signature
            .map(format_key_signature)
            .unwrap_or_default();
        if let Some(snap) = &flags.snap_division {
            vm.snap_label = snap.clone();
        }
        if let Some(grid) = &flags.grid_division {
            vm.grid_label = grid.clone();
        }
        vm.comp_crossfade_ms = flags.comp_settings.crossfade_ms;
        vm.comp_curve = if flags.comp_settings.curve <= -0.25 {
            CrossfadeCurve::Linear
        } else {
            CrossfadeCurve::EqualPower
        };
        vm.comp_zero_cross = flags.comp_settings.zero_cross;
        vm.comp_auto_xfade = flags.comp_settings.auto_xfade;
        vm.comp_hide_unused = flags.comp_settings.hide_unused;
        vm.audio_summary.sample_rate = project.preferred_sample_rate();

        if let Some(lr) = project.loop_range() {
            vm.loop_start_tick = lr.start.0 as f64;
            vm.loop_end_tick = lr.end.0 as f64;
            vm.loop_enabled = true;
        }
        if project.tracks().is_empty() {
            return vm;
        }
        let hues = ClipHue::ALL;
        let mut tracks = Vec::with_capacity(project.tracks().len());
        for (idx, tr) in project.tracks().iter().enumerate() {
            let has_midi_input = project.note_clips().values().any(|c| c.track == tr.id)
                || tr.devices.iter().any(|d| {
                    d.inner.as_deref().is_some_and(|s| {
                        s.ports
                            .iter()
                            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Event)
                    })
                });
            let kind = match tr.kind {
                TrackKind::Group => TrackKindVm::Group,
                TrackKind::Return => TrackKindVm::Return,
                TrackKind::Master => TrackKindVm::Master,
                TrackKind::AudioOrInstrument => {
                    if has_midi_input {
                        TrackKindVm::Midi
                    } else {
                        TrackKindVm::Audio
                    }
                }
            };
            let ui_meta = project.track_ui_meta(tr.id);
            let hue = ui_meta
                .and_then(|m| m.hue_index)
                .map_or(hues[idx % hues.len()], |hi| hues[usize::from(hi) % hues.len()]);
            let custom_color = ui_meta
                .and_then(|m| m.custom_color)
                .map(|[r, g, b, a]| Color::rgba(r, g, b, a));
            let io_route = project.track_io_route(tr.id);
            let routing_label = match io_route {
                Some(io) => format_track_output_label(io.output, tr.parent_group, project, kind),
                None => format_track_output_label(
                    TrackOutputDest::ParentOrMaster,
                    tr.parent_group,
                    project,
                    kind,
                ),
            };
            let input_label = match io_route {
                Some(io) => format_track_input_label(io.input, project, kind),
                None => format_track_input_label(TrackInputSource::None, project, kind),
            };
            let sidechain_label = io_route
                .and_then(|io| io.sidechain_source)
                .and_then(|tid| project.track(tid))
                .map_or_else(String::new, |t| t.name.clone());

            let db = gain_to_db(tr.mix.gain);
            let fx_send = tr.sends.first().map_or(0.0, |s| s.gain.clamp(0.0, 1.0));
            let room_send = tr.sends.get(1).map_or(0.0, |s| s.gain.clamp(0.0, 1.0));
            let active_target = ui_meta.and_then(|m| m.active_automation_target.as_ref());
            let track_lane = active_target
                .and_then(|t| project.lanes().values().find(|l| &l.target == t))
                .or_else(|| {
                    project.lanes().values().find(|lane| match &lane.target {
                        Target::Gain(tid) | Target::Pan(tid) => *tid == tr.id,
                        Target::Param(addr) => tr.devices.iter().any(|d| d.id == addr.device),
                    })
                });
            let (auto_label, auto_source, auto_points) = match track_lane {
                Some(lane) => {
                    let label = match &lane.target {
                        Target::Gain(_) => "Volume".to_owned(),
                        Target::Pan(_) => "Pan".to_owned(),
                        Target::Param(addr) => addr.key.as_str().to_owned(),
                    };
                    let pts: Vec<AutoPointVm> = lane
                        .points()
                        .iter()
                        .map(|pt| AutoPointVm {
                            tick: pt.tick.0 as f64,
                            value: pt.value as f32,
                        })
                        .collect();
                    (label, "Automation".to_owned(), pts)
                }
                None => (String::new(), String::new(), Vec::new()),
            };
            let mut auto_targets = vec!["Volume".to_owned(), "Pan".to_owned()];
            for dev in &tr.devices {
                if let Some(suite) = dev.inner.as_deref() {
                    for exp in suite.exposed.iter().take(4) {
                        let lbl = if exp.name.is_empty() {
                            exp.key.as_str().to_owned()
                        } else {
                            exp.name.clone()
                        };
                        if !auto_targets.contains(&lbl) {
                            auto_targets.push(lbl);
                        }
                    }
                }
            }
            let insert_states: Vec<(u64, String, bool)> = tr
                .devices
                .iter()
                .map(|d| {
                    let name = d
                        .inner
                        .as_deref()
                        .filter(|s| !s.name.is_empty())
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| short_kind_name(d.kind.as_str()));
                    (d.id.0, name, d.enabled)
                })
                .collect();
            let inserts = insert_states.iter().map(|(_, n, _)| n.clone()).collect();
            tracks.push(TrackVm {
                id: tr.id.0,
                name: tr.name.clone(),
                kind,
                parent_group: tr.parent_group.map(|g| g.0),
                routing_label,
                input_label,
                sidechain_label,
                hue,
                custom_color,
                gain_db: db,
                pan: tr.mix.pan,
                fx_send,
                room_send,
                mute: tr.mix.mute,
                solo: tr.mix.solo,
                arm: false,
                folded: ui_meta.is_some_and(|m| m.folded),
                auto_open: ui_meta.is_some_and(|m| m.automation_open) || !auto_points.is_empty(),
                auto_label,
                auto_source,
                auto_readout: String::new(),
                auto_targets,
                auto_points,
                meter_l: 0.0,
                meter_r: 0.0,
                peak_hold_l: 0.0,
                peak_hold_r: 0.0,
                clip_l: false,
                clip_r: false,
                peak_db: -60.0,
                inserts,
                insert_states,
                child_count: project.child_tracks(tr.id).count(),
            });
        }
        let mut clips = Vec::new();
        for clip in project.clips().values() {
            let tr_vm = tracks.iter().find(|t| t.id == clip.track.0);
            let hue = tr_vm.map_or(ClipHue::Blue, |t| t.hue);
            let len = project
                .clip_end(clip.id)
                .map(|end| (end.0 - clip.start.0).max(1) as f64)
                .unwrap_or_else(|| {
                    clip.stretch_length
                        .map_or(PPQ * 4.0, |t| (t.0 as f64).max(1.0))
                });
            let title = project
                .assets()
                .get(&clip.asset)
                .and_then(|a| {
                    std::path::Path::new(&a.rel_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_owned)
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Audio {}", clip.id.0));
            let mix = project.clip_mix_props(clip.id);
            let clip_custom = project
                .clip_color(clip.id)
                .map(|[r, g, b, a]| Color::rgba(r, g, b, a))
                .or_else(|| tr_vm.and_then(|t| t.custom_color));
            let stretch_mode = project
                .clip_warp_spec(clip.id)
                .map_or_else(|| "Elastic · Mono".to_owned(), |w| format!("{:?}", w.mode));
            clips.push(ClipVm {
                id: clip.id.0,
                track_id: clip.track.0,
                title,
                kind: ClipKindVm::Audio,
                start_tick: clip.start.0 as f64,
                length_ticks: len,
                hue,
                custom_color: clip_custom,
                muted: false,
                fade_in_ticks: mix.map_or(0.0, |m| m.fade_in_ticks.0 as f64),
                fade_out_ticks: mix.map_or(0.0, |m| m.fade_out_ticks.0 as f64),
                loop_bars: mix
                    .and_then(|m| m.loop_length_ticks)
                    .map_or((len / vm.bar_ticks()) as f32, |lt| {
                        (lt.0 as f64 / vm.bar_ticks()) as f32
                    }),
                gain_db: mix.map_or(0.0, |m| m.gain_db),
                transpose: mix.map_or(0, |m| m.pitch_semitones.round() as i32),
                source_offset_ticks: clip.source_offset,
                loop_enabled: mix.is_some_and(|m| m.loop_enabled),
                stretch_mode,
                peaks: Vec::new(),
                mini_notes: Vec::new(),
            });
        }
        for nc in project.note_clips().values() {
            let track_vm = tracks.iter().find(|t| t.id == nc.track.0);
            let hue = track_vm.map_or(ClipHue::Ochre, |t| t.hue);
            let title = track_vm
                .map(|t| t.name.clone())
                .unwrap_or_else(|| format!("MIDI {}", nc.id.0));
            let len = (nc.length.0 as f64).max(1.0);
            let mix = project.clip_mix_props(nc.id);
            let clip_custom = project
                .clip_color(nc.id)
                .map(|[r, g, b, a]| Color::rgba(r, g, b, a))
                .or_else(|| track_vm.and_then(|t| t.custom_color));
            let mini_notes = nc
                .notes()
                .iter()
                .map(|n| MiniMidiNote {
                    start_norm: (n.start.0 as f64 / len) as f32,
                    len_norm: (n.length.0 as f64 / len) as f32,
                    pitch_norm: ((n.key as f32 - 36.0) / 48.0).clamp(0.0, 1.0),
                })
                .collect();
            clips.push(ClipVm {
                id: nc.id.0,
                track_id: nc.track.0,
                title,
                kind: ClipKindVm::Midi,
                start_tick: nc.start.0 as f64,
                length_ticks: len,
                hue,
                custom_color: clip_custom,
                muted: false,
                fade_in_ticks: mix.map_or(0.0, |m| m.fade_in_ticks.0 as f64),
                fade_out_ticks: mix.map_or(0.0, |m| m.fade_out_ticks.0 as f64),
                loop_bars: mix
                    .and_then(|m| m.loop_length_ticks)
                    .map_or((len / vm.bar_ticks()) as f32, |lt| {
                        (lt.0 as f64 / vm.bar_ticks()) as f32
                    }),
                gain_db: mix.map_or(0.0, |m| m.gain_db),
                transpose: mix.map_or(0, |m| m.pitch_semitones.round() as i32),
                source_offset_ticks: 0,
                loop_enabled: mix.is_some_and(|m| m.loop_enabled),
                stretch_mode: String::new(),
                peaks: Vec::new(),
                mini_notes,
            });
        }
        vm.selected_track_id = tracks
            .iter()
            .find(|t| t.kind != TrackKindVm::Master)
            .or_else(|| tracks.first())
            .map_or(0, |t| t.id);
        vm.selected_clip_id = clips
            .iter()
            .find(|c| c.track_id == vm.selected_track_id)
            .or_else(|| clips.first())
            .map_or(0, |c| c.id);
        vm.tracks = tracks;
        vm.clips = clips;
        vm.reproject_selection(project);
        vm
    }

    pub fn selected_track(&self) -> Option<&TrackVm> {
        self.tracks.iter().find(|t| t.id == self.selected_track_id)
    }

    pub fn selected_clip(&self) -> Option<&ClipVm> {
        self.clips.iter().find(|c| c.id == self.selected_clip_id)
    }

    pub fn selected_device(&self) -> Option<&DeviceVm> {
        self.devices
            .iter()
            .find(|d| d.id == self.selected_device_id)
    }

    pub fn track_color(&self, track_id: u64, theme: ThemeId) -> Color {
        self.tracks
            .iter()
            .find(|t| t.id == track_id)
            .map_or(ClipHue::Ochre.color(theme), |t| {
                t.custom_color.unwrap_or_else(|| t.hue.color(theme))
            })
    }

    pub fn beat_ticks(&self) -> f64 {
        PPQ * 4.0 / f64::from(self.meter_den.max(1))
    }

    pub fn bar_ticks(&self) -> f64 {
        self.beat_ticks() * f64::from(self.meter_num.max(1))
    }

    pub fn format_playhead_bar_beat(&self) -> String {
        let beats = (self.playhead_tick / self.beat_ticks()).max(0.0);
        let meter = f64::from(self.meter_num.max(1));
        let bar = (beats / meter).floor() as u32 + 1;
        let rem_beats = beats % meter;
        let beat = rem_beats.floor() as u32 + 1;
        let sub = ((rem_beats.fract() * 4.0).floor() as u32) + 1;
        format!("{bar}.{beat}.{sub}")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use purloom_core::{
        Command, Device, DeviceId, Exposed, ModuleKind, NewNote, ParamKey, PortDir, PortDomain,
        Project, Suite, SuiteInit, SuitePort, Tick, TrackId, SUITE_KIND,
    };

    use super::*;

    #[test]
    fn default_and_empty_from_project_never_leak_showcase() {
        let def = StudioViewModel::default();
        assert_ne!(def.project_title, "Quiet Hours");
        assert!(def.tracks.is_empty());
        assert!(def.clips.is_empty());
        assert!(def.devices.is_empty());
        assert!(def.sends.is_empty());
        assert!(def.midi_notes.is_empty());
        assert!(def.browser_items.is_empty());
        assert_eq!(def.buffer_frames, None);
        assert_eq!(def.cpu_pct, 0.0);
        assert_eq!(def.latency_ms, 0.0);

        let empty_proj = Project::new();
        let vm = StudioViewModel::from_project(&empty_proj, Some("My Blank Song"));
        assert_eq!(vm.project_title, "My Blank Song");
        assert!(vm.tracks.is_empty());
        assert!(vm.clips.is_empty());
        assert!(vm.devices.is_empty());
        assert!(!vm.loop_enabled);

        let sc = StudioViewModel::showcase();
        assert_eq!(sc.project_title, "Quiet Hours");
        assert!(!sc.tracks.is_empty());
        assert!(!sc.devices.is_empty());
    }

    #[test]
    fn from_project_projects_real_tracks_devices_notes_and_reprojects_selection() {
        let mut project = Project::new();
        let t_keys = project.add_track("Keys").unwrap();
        let t_audio = project.add_track("Audio").unwrap();
        let asset = project
            .add_asset("media/kick.wav", "a".repeat(64), 2, 48_000, 24_000)
            .unwrap();
        let audio_clip = project.add_clip(t_audio, asset, Tick(0), 0, 24_000).unwrap();

        let nc = ClipId(project.next_id());
        project
            .apply(Command::AddNoteClip {
                track: t_keys,
                start: Tick(0),
                length: Tick(3_840),
            })
            .unwrap();
        project
            .apply(Command::AddNotes {
                clip: nc,
                notes: vec![
                    NewNote {
                        start: Tick(0),
                        length: Tick(960),
                        key: 60,
                        velocity: 100,
                    },
                    NewNote {
                        start: Tick(960),
                        length: Tick(960),
                        key: 64,
                        velocity: 90,
                    },
                ],
            })
            .unwrap();

        let leaf_id = DeviceId(99);
        let target_key = ParamKey::new("cutoff").unwrap();
        let exposed_key = ParamKey::new("cutoff").unwrap();
        let suite = Suite {
            name: "Warm Synth".into(),
            nodes: vec![Device {
                id: leaf_id,
                kind: ModuleKind::new("purloom.svf").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::from([(target_key.clone(), 0.72)]),
                assets: BTreeMap::new(),
                def: 0,
                inner: None,
            }],
            ports: vec![SuitePort {
                key: ParamKey::new("in").unwrap(),
                dir: PortDir::In,
                domain: PortDomain::Event,
                channels: 1,
            }],
            exposed: vec![Exposed {
                key: exposed_key,
                name: "Cutoff".into(),
                node: leaf_id,
                target: target_key,
            }],
            ..Suite::default()
        };
        project
            .apply(Command::AddSuiteDevice {
                track: t_keys,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: 1,
                params: BTreeMap::new(),
                inner: SuiteInit(suite),
            })
            .unwrap();

        let mut vm = StudioViewModel::from_project(&project, Some("Real Song"));
        assert_eq!(vm.project_title, "Real Song");
        assert_eq!(vm.tracks.len(), 2);
        assert_eq!(vm.tracks[0].kind, TrackKindVm::Midi);
        assert_eq!(vm.tracks[0].auto_label, "");
        assert!(vm.tracks[0].auto_points.is_empty());
        assert_eq!(vm.tracks[0].inserts, vec!["Warm Synth"]);
        assert_eq!(vm.tracks[1].kind, TrackKindVm::Audio);

        assert_eq!(vm.clips.len(), 2);
        let ac = vm.clips.iter().find(|c| c.id == audio_clip.0).unwrap();
        assert_eq!(ac.title, "kick");
        assert!(ac.peaks.is_empty());

        assert_eq!(vm.selected_track_id, t_keys.0);
        assert_eq!(vm.devices.len(), 1);
        assert_eq!(
            vm.devices[0].kind,
            DeviceKindVm::Generic {
                suite_id: SUITE_KIND.into(),
                category: "Instrument".into(),
            }
        );
        assert_eq!(vm.devices[0].params.len(), 1);
        assert_eq!(vm.devices[0].params[0].key, "cutoff");
        assert_eq!(vm.devices[0].params[0].label, "Cutoff");
        assert!((vm.devices[0].params[0].value - 0.72).abs() < 1e-5);
        assert_eq!(vm.midi_notes.len(), 2);

        // Switching selected track to Audio clears Keys devices & midi_notes
        vm.selected_track_id = t_audio.0;
        vm.selected_clip_id = audio_clip.0;
        vm.reproject_selection(&project);
        assert!(vm.devices.is_empty());
        assert!(vm.midi_notes.is_empty());
        let _ = TrackId(0);
    }

    #[test]
    fn v2_action_and_control_phase_variants_construct_cleanly() {
        let actions = vec![
            V2Action::NewProject { folder: None },
            V2Action::OpenProject { folder: None },
            V2Action::ImportAudio { files: Vec::new() },
            V2Action::ImportMidi { path: None },
            V2Action::ImportDawproject { path: None },
            V2Action::ExportWav { path: None },
            V2Action::ExportMidi { path: None },
            V2Action::ExportDawproject { path: None },
            V2Action::AddTrack {
                kind: TrackKindVm::Midi,
                name: Some("Lead".into()),
            },
            V2Action::DeleteSelectedTrack,
            V2Action::DeleteSelectedClip,
            V2Action::AddNote {
                clip_id: 1,
                start_tick: 0,
                length_ticks: 480,
                key: 60,
                velocity: 100,
            },
            V2Action::EditNote {
                clip_id: 1,
                note_id: 2,
                start_tick: 480,
                length_ticks: 480,
                key: 62,
                phase: ControlPhase::End,
            },
            V2Action::RemoveNote {
                clip_id: 1,
                note_id: 2,
            },
            V2Action::SetNoteVelocity {
                clip_id: 1,
                note_id: 2,
                velocity: 110,
                phase: ControlPhase::End,
            },
            V2Action::AddDevice {
                track_id: 1,
                kind: "purloom.reverb".into(),
            },
            V2Action::SetDeviceParam {
                device_id: 1,
                param_id: 1024,
                param_key: "mix".into(),
                value: 0.4,
                phase: ControlPhase::Update,
            },
            V2Action::SetBrowserQuery("reverb".into()),
            V2Action::TriggerBrowserItem(1),
            V2Action::MinimizeWindow,
            V2Action::MaximizeWindow,
            V2Action::CloseWindow,
        ];
        assert_eq!(actions.len(), 22);
    }

    #[test]
    fn non_four_four_meter_den_calculates_exact_beat_and_bar_ticks() {
        let mut vm = StudioViewModel::empty(Some("Odd Meter"));
        vm.meter_num = 7;
        vm.meter_den = 8;
        assert!((vm.beat_ticks() - 480.0).abs() < 1e-6);
        assert!((vm.bar_ticks() - 3_360.0).abs() < 1e-6);
        vm.playhead_tick = 0.0;
        assert_eq!(vm.format_playhead_bar_beat(), "1.1.1");
        vm.playhead_tick = 3_360.0;
        assert_eq!(vm.format_playhead_bar_beat(), "2.1.1");
        vm.playhead_tick = 480.0;
        assert_eq!(vm.format_playhead_bar_beat(), "1.2.1");

        vm.meter_num = 4;
        vm.meter_den = 4;
        assert!((vm.beat_ticks() - 960.0).abs() < 1e-6);
        assert!((vm.bar_ticks() - 3_840.0).abs() < 1e-6);
        vm.playhead_tick = 3_840.0;
        assert_eq!(vm.format_playhead_bar_beat(), "2.1.1");
    }
}
