use std::path::PathBuf;

use purloom_gfx::Color;
use purloom_ui_core::{ClipHue, ThemeId, ViewPreset};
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
    Cancel,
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
