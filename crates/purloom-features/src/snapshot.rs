//! Immutable `StudioViewModel` projected from `purloom_core::Project` (enriched with musical
//! showcase defaults when opening empty projects) and `V2Action` mutations back to `Studio`.

#[path = "snapshot_showcase.rs"]
mod showcase;

pub use showcase::synth_waveform;

use purloom_core::{Project, TrackKind};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKindVm {
    Group,
    Audio,
    Midi,
    Return,
    Master,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipKindVm {
    Audio,
    Midi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKindVm {
    PolySynth,
    Ladder24,
    ParallelRack,
    TiltEq,
}

#[derive(Clone, Debug)]
pub struct SectionMarkerVm {
    pub name: String,
    pub range_label: String,
    pub start_tick: f64,
    pub end_tick: f64,
}

#[derive(Clone, Debug)]
pub struct AutoPointVm {
    pub tick: f64,
    pub value: f32,
}

#[derive(Clone, Debug)]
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
    pub peaks: Vec<(f32, f32)>,
    pub mini_notes: Vec<MiniMidiNote>,
}

impl ClipVm {
    pub fn color(&self, theme: ThemeId) -> Color {
        self.custom_color.unwrap_or_else(|| self.hue.color(theme))
    }
}

#[derive(Clone, Debug)]
pub struct SendVm {
    pub id: u64,
    pub name: String,
    pub db: f32,
    pub norm: f32,
}

#[derive(Clone, Debug)]
pub struct TrackVm {
    pub id: u64,
    pub name: String,
    pub kind: TrackKindVm,
    pub parent_group: Option<u64>,
    pub routing_label: String,
    pub hue: ClipHue,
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
    pub auto_points: Vec<AutoPointVm>,
    pub meter_l: f32,
    pub meter_r: f32,
    pub peak_db: f32,
    pub inserts: Vec<String>,
    pub child_count: usize,
}

#[derive(Clone, Debug)]
pub struct DeviceParamVm {
    pub id: u64,
    pub name: String,
    pub value: f32,
    pub default_value: f32,
    pub bipolar: bool,
    pub mod_range: Option<f32>,
    pub readout: String,
}

#[derive(Clone, Debug)]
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
}

#[derive(Clone, Debug)]
pub struct MidiNoteVm {
    pub id: u64,
    pub start_beat: f32,
    pub len_beats: f32,
    pub pitch: i32,
    pub velocity: u8,
    pub selected: bool,
    pub mpe_curve: Vec<(f32, f32)>,
}

#[derive(Clone, Debug)]
pub struct ChordVm {
    pub name: String,
    pub roman: String,
    pub start_beat: f32,
    pub len_beats: f32,
}

#[derive(Clone, Debug)]
pub struct CompTakeVm {
    pub id: u64,
    pub index: usize,
    pub label: String,
    pub subtitle: String,
    pub usage_label: String,
    pub solo: bool,
    pub active_ranges: Vec<(f32, f32)>,
    pub peaks: Vec<(f32, f32)>,
}

#[derive(Clone, Debug)]
pub struct BrowserItemVm {
    pub id: u64,
    pub section: String,
    pub name: String,
    pub subtitle: String,
    pub icon_kind: u8,
    pub selected: bool,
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
    pub browser_query: String,
    pub browser_category: BrowserCategory,
    pub browser_items: Vec<BrowserItemVm>,
    pub cpu_pct: u32,
    pub latency_ms: f32,
    pub master_lufs: f32,
    pub short_lufs: f32,
    pub true_peak_db: f32,
    pub color_picker_open: bool,
    pub color_apply_to_track: bool,
}

/// Actions emitted by `V2Workbench` to mutate the real `Studio` / `Project`.
#[derive(Clone, Debug, PartialEq)]
pub enum V2Action {
    TogglePlay,
    Stop,
    ToggleRecord,
    ToggleLoop,
    SetPlayheadTick(f64),
    SetBpm(f64),
    Undo,
    Redo,
    Save,
    Export,
    SelectTrack(u64),
    ToggleTrackMute(u64),
    ToggleTrackSolo(u64),
    ToggleTrackArm(u64),
    SetTrackGainDb {
        track_id: u64,
        db: f32,
    },
    SetTrackPan {
        track_id: u64,
        pan: f32,
    },
    ToggleGroupFold(u64),
    ToggleTrackAutomation(u64),
    SelectClip(u64),
    MoveClip {
        clip_id: u64,
        start_tick: f64,
    },
    SplitSelectedClip,
    DuplicateSelectedClip,
    OpenClipInDock(u64),
    OpenClipPeek(u64),
    OpenDevicePeek(u64),
    SelectDevice(u64),
    ToggleDeviceBypass(u64),
    SetDeviceParam {
        device_id: u64,
        param_id: u64,
        value: f32,
    },
    SetTheme(ThemeId),
    SetViewMode(ViewMode),
    FlattenComp,
    BounceCompNewClip,
}

impl Default for StudioViewModel {
    fn default() -> Self {
        Self::showcase()
    }
}

impl StudioViewModel {
    pub fn showcase() -> Self {
        showcase::build_showcase()
    }

    pub fn from_project(project: &Project, title: Option<&str>) -> Self {
        let mut vm = Self::showcase();
        if let Some(t) = title.filter(|s| !s.is_empty()) {
            vm.project_title = t.to_owned();
        }
        vm.bpm = project.tempo_map().tempo_at(purloom_core::Tick(0)).bpm();
        if let Some(lr) = project.loop_range() {
            vm.loop_start_tick = lr.start.0 as f64;
            vm.loop_end_tick = lr.end.0 as f64;
            vm.loop_enabled = true;
        }
        if project.tracks().is_empty() {
            return vm;
        }
        let hues = ClipHue::ALL;
        let mut tracks = Vec::new();
        for (idx, tr) in project.tracks().iter().enumerate() {
            let kind = match tr.kind {
                TrackKind::Group => TrackKindVm::Group,
                TrackKind::Return => TrackKindVm::Return,
                TrackKind::Master => TrackKindVm::Master,
                TrackKind::AudioOrInstrument => {
                    if project.note_clips().values().any(|c| c.track == tr.id) {
                        TrackKindVm::Midi
                    } else {
                        TrackKindVm::Audio
                    }
                }
            };
            let db = if tr.mix.gain <= 1e-4 {
                -60.0
            } else {
                (20.0 * tr.mix.gain.log10()).clamp(-60.0, 6.0)
            };
            tracks.push(TrackVm {
                id: tr.id.0,
                name: tr.name.clone(),
                kind,
                parent_group: tr.parent_group.map(|g| g.0),
                routing_label: if kind == TrackKindVm::Master {
                    "输出 1–2"
                } else {
                    "Master"
                }
                .into(),
                hue: hues[idx % hues.len()],
                gain_db: db,
                pan: tr.mix.pan,
                fx_send: 0.35,
                room_send: 0.25,
                mute: tr.mix.mute,
                solo: tr.mix.solo,
                arm: false,
                folded: false,
                auto_open: false,
                auto_label: "Filter Cutoff".into(),
                auto_source: "Ladder 24 · Read".into(),
                auto_readout: "1.12 kHz".into(),
                auto_points: showcase::default_auto_points(),
                meter_l: 0.48,
                meter_r: 0.44,
                peak_db: (db - 12.0).clamp(-48.0, 0.0),
                inserts: tr
                    .devices
                    .iter()
                    .map(|d| d.kind.as_str().to_owned())
                    .collect(),
                child_count: 0,
            });
        }
        let mut clips = Vec::new();
        for clip in project.clips().values() {
            let hue = tracks
                .iter()
                .find(|t| t.id == clip.track.0)
                .map_or(ClipHue::Blue, |t| t.hue);
            let len = clip
                .stretch_length
                .map_or(PPQ * 16.0, |t| (t.0 as f64).max(PPQ));
            clips.push(ClipVm {
                id: clip.id.0,
                track_id: clip.track.0,
                title: format!("Audio {}", clip.id.0),
                kind: ClipKindVm::Audio,
                start_tick: clip.start.0 as f64,
                length_ticks: len,
                hue,
                custom_color: None,
                muted: false,
                fade_in_ticks: 0.0,
                fade_out_ticks: 0.0,
                loop_bars: 4.0,
                gain_db: 0.0,
                transpose: 0,
                peaks: synth_waveform(clip.id.0, 64, 0.72),
                mini_notes: Vec::new(),
            });
        }
        for nc in project.note_clips().values() {
            let hue = tracks
                .iter()
                .find(|t| t.id == nc.track.0)
                .map_or(ClipHue::Ochre, |t| t.hue);
            let len = (nc.length.0 as f64).max(PPQ);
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
                title: format!("MIDI {}", nc.id.0),
                kind: ClipKindVm::Midi,
                start_tick: nc.start.0 as f64,
                length_ticks: len,
                hue,
                custom_color: None,
                muted: false,
                fade_in_ticks: 0.0,
                fade_out_ticks: 0.0,
                loop_bars: 4.0,
                gain_db: 0.0,
                transpose: 0,
                peaks: Vec::new(),
                mini_notes,
            });
        }
        if !tracks.is_empty() {
            vm.selected_track_id = tracks[0].id;
            vm.tracks = tracks;
        }
        if !clips.is_empty() {
            vm.selected_clip_id = clips[0].id;
            vm.clips = clips;
        }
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
            .map_or(ClipHue::Ochre.color(theme), |t| t.hue.color(theme))
    }

    pub fn format_playhead_bar_beat(&self) -> String {
        let beats = (self.playhead_tick / PPQ).max(0.0);
        let bar = (beats / f64::from(self.meter_num)).floor() as u32 + 1;
        let rem_beats = beats % f64::from(self.meter_num);
        let beat = rem_beats.floor() as u32 + 1;
        let sub = ((rem_beats.fract() * 4.0).floor() as u32) + 1;
        format!("{bar}.{beat}.{sub}")
    }
}
