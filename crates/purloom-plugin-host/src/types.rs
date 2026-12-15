use std::cmp::Ordering;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PluginId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WorkerGeneration(pub u64);

impl WorkerGeneration {
    pub const INITIAL: Self = Self(1);

    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PluginFormat {
    Clap,
    Vst3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PluginStatus {
    Ready,
    Bypassed,
    Crashed,
    Respawning,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginParamInfo {
    pub id: u32,
    pub name: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub is_modulatable: bool,
    pub cookie: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDescriptor {
    pub id: PluginId,
    pub stable_id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub format: PluginFormat,
    pub path: PathBuf,
    pub audio_inputs: u16,
    pub audio_outputs: u16,
    pub supports_note_input: bool,
    pub supports_param_mod: bool,
    pub has_gui: bool,
    pub default_latency_frames: u32,
}

impl PluginDescriptor {
    /// Binds a local scan action to the full native path, verified binary, class and caller scope.
    pub fn local_scan_token(&self, binary: [u8; 32], scope: [u64; 3]) -> [u8; 32] {
        let mut digest = blake3::Hasher::new();
        digest.update(b"lotus.scanned-insert.v1");
        for generation in scope {
            digest.update(&generation.to_le_bytes());
        }
        digest.update(&binary);
        digest.update(&self.id.0.to_le_bytes());
        digest.update(&[match self.format {
            PluginFormat::Clap => 1,
            PluginFormat::Vst3 => 2,
        }]);
        for bytes in [
            self.path.as_os_str().as_encoded_bytes(),
            self.stable_id.as_bytes(),
            self.version.as_bytes(),
        ] {
            digest.update(&(bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
        *digest.finalize().as_bytes()
    }
}

pub fn sort_descriptors(descriptors: &mut [PluginDescriptor]) {
    descriptors.sort_by(|a, b| {
        a.format
            .cmp(&b.format)
            .then_with(|| a.stable_id.cmp(&b.stable_id))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.version.cmp(&b.version))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.id.cmp(&b.id))
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RawWindowHandle {
    WindowsHwnd(isize),
    MacOsNsView(usize),
    LinuxX11Window(u64),
    LinuxWaylandSurface(usize),
    Headless(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HiDpiScale {
    pub factor: f32,
}

impl HiDpiScale {
    pub fn new(factor: f32) -> Result<Self, PluginError> {
        if factor.is_finite() && factor > 0.0 {
            Ok(Self { factor })
        } else {
            Err(PluginError::EditorError(format!(
                "invalid HiDPI scale factor: {factor}"
            )))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EventKind {
    NoteOn {
        channel: u16,
        key: u16,
        note_id: i32,
        velocity: f64,
    },
    NoteOff {
        channel: u16,
        key: u16,
        note_id: i32,
        velocity: f64,
    },
    NoteChoke {
        channel: u16,
        key: u16,
        note_id: i32,
    },
    ParamValue {
        param_id: u32,
        cookie: usize,
        note_id: i32,
        port_index: i16,
        channel: i16,
        key: i16,
        value: f64,
    },
    Midi {
        port_index: u16,
        data: [u8; 3],
    },
    AllNotesOff,
    AllSoundOff,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub sample_offset: u32,
    pub flags: u32,
    pub kind: EventKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamModEvent {
    pub sample_offset: u32,
    pub param_id: u32,
    pub cookie: usize,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    pub amount: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SortedPluginEvent {
    HostEvent(Event),
    ParamMod(ParamModEvent),
}

impl SortedPluginEvent {
    #[must_use]
    pub const fn sample_offset(&self) -> u32 {
        match self {
            Self::HostEvent(e) => e.sample_offset,
            Self::ParamMod(m) => m.sample_offset,
        }
    }

    #[must_use]
    pub const fn priority_tier(&self) -> u8 {
        match self {
            Self::HostEvent(e) => match e.kind {
                EventKind::ParamValue { .. } => 1,
                EventKind::NoteOn { .. }
                | EventKind::NoteOff { .. }
                | EventKind::NoteChoke { .. }
                | EventKind::Midi { .. }
                | EventKind::AllNotesOff
                | EventKind::AllSoundOff => 0,
            },
            Self::ParamMod(_) => 2,
        }
    }
}

pub fn sort_events_in_place(events: &mut [Event]) {
    events.sort_by(|a, b| {
        let tier_a = match a.kind {
            EventKind::ParamValue { .. } => 1_u8,
            _ => 0_u8,
        };
        let tier_b = match b.kind {
            EventKind::ParamValue { .. } => 1_u8,
            _ => 0_u8,
        };
        a.sample_offset
            .cmp(&b.sample_offset)
            .then_with(|| tier_a.cmp(&tier_b))
    });
}

#[must_use]
pub fn sort_combined_events(
    events: &[Event],
    param_mods: &[ParamModEvent],
) -> Vec<SortedPluginEvent> {
    let mut combined = Vec::with_capacity(events.len() + param_mods.len());
    for event in events {
        combined.push(SortedPluginEvent::HostEvent(*event));
    }
    for param_mod in param_mods {
        combined.push(SortedPluginEvent::ParamMod(*param_mod));
    }
    combined.sort_by(|a, b| match a.sample_offset().cmp(&b.sample_offset()) {
        Ordering::Equal => a.priority_tier().cmp(&b.priority_tier()),
        ord => ord,
    });
    combined
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginError {
    InvalidFormat(String),
    InvalidState {
        expected: &'static str,
        actual: String,
    },
    LoadFailed(String),
    SymbolMissing(&'static str),
    InitFailed(String),
    ActivationFailed {
        rate: u32,
        min_frames: u32,
        max_frames: u32,
        reason: String,
    },
    StartProcessingFailed,
    NotActivated,
    InvalidBufferLayout(String),
    ProcessFailed(String),
    AudioHang,
    ProcessDied(Option<i32>),
    WorkerCrashed {
        generation: WorkerGeneration,
        reason: String,
    },
    WorkerTimedOut {
        generation: WorkerGeneration,
    },
    StaleGeneration {
        expected: WorkerGeneration,
        got: WorkerGeneration,
    },
    StateSaveFailed(String),
    StateLoadFailed(String),
    EditorError(String),
    Unsupported(String),
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFormat(msg) => write!(f, "invalid plugin format: {msg}"),
            Self::InvalidState { expected, actual } => {
                write!(f, "invalid lifecycle state: expected {expected}, got {actual}")
            }
            Self::LoadFailed(msg) => write!(f, "plugin load failed: {msg}"),
            Self::SymbolMissing(sym) => write!(f, "missing plugin symbol: {sym}"),
            Self::InitFailed(msg) => write!(f, "plugin init failed: {msg}"),
            Self::ActivationFailed {
                rate,
                min_frames,
                max_frames,
                reason,
            } => write!(
                f,
                "plugin activation failed (rate={rate}, min={min_frames}, max={max_frames}): {reason}"
            ),
            Self::StartProcessingFailed => write!(f, "plugin start_processing failed"),
            Self::NotActivated => write!(f, "plugin is not activated"),
            Self::InvalidBufferLayout(msg) => write!(f, "invalid audio buffer layout: {msg}"),
            Self::ProcessFailed(msg) => write!(f, "plugin process failed: {msg}"),
            Self::AudioHang => write!(f, "plugin worker audio timeout"),
            Self::ProcessDied(code) => write!(f, "plugin worker process died (exit={code:?})"),
            Self::WorkerCrashed { generation, reason } => {
                write!(f, "worker generation {} crashed: {reason}", generation.0)
            }
            Self::WorkerTimedOut { generation } => {
                write!(f, "worker generation {} timed out", generation.0)
            }
            Self::StaleGeneration { expected, got } => write!(
                f,
                "stale worker generation: expected {}, got {}",
                expected.0, got.0
            ),
            Self::StateSaveFailed(msg) => write!(f, "plugin state save failed: {msg}"),
            Self::StateLoadFailed(msg) => write!(f, "plugin state load failed: {msg}"),
            Self::EditorError(msg) => write!(f, "plugin editor error: {msg}"),
            Self::Unsupported(msg) => write!(f, "unsupported plugin operation: {msg}"),
        }
    }
}

impl std::error::Error for PluginError {}

pub trait PluginHostBackend: Send {
    fn scan(&mut self, paths: &[PathBuf]) -> Vec<PluginDescriptor>;
    fn instantiate(
        &mut self,
        desc: &PluginDescriptor,
        rate: u32,
        max_frames: u32,
    ) -> Result<Box<dyn PluginInstance>, PluginError>;
}

pub trait PluginInstance: Send {
    fn latency_frames(&self) -> u32;
    fn process(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> Result<(), PluginError>;
    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError>;
    fn load_opaque_state(&mut self, bytes: &[u8]) -> Result<(), PluginError>;
    fn open_editor(&mut self, parent: RawWindowHandle, scale: f32) -> Result<(), PluginError>;
    fn close_editor(&mut self);
}
