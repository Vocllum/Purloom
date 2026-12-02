//! Pure domain and input types decoupled from the retired V1 `purloom-ui` crate.
//! Keeps `editor/`, `studio/`, `extensions/`, `timeline_map.rs`, `waveforms.rs`, and `v2_app/`
//! free of any legacy UI rendering dependency.

pub mod timeline;

use std::path::PathBuf;

use purloom_gfx::{Color, Point};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    pub fn primary(self) -> bool {
        self.primary_for(cfg!(target_os = "macos"))
    }

    pub fn primary_for(self, mac: bool) -> bool {
        if mac {
            self.meta
        } else {
            self.control
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Primary,
    Secondary,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Space,
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Comma,
    Period,
    Slash,
    Plus,
    Minus,
    Other(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeEvent {
    Enabled,
    Preedit {
        text: String,
        cursor: Option<(usize, usize)>,
    },
    Commit(String),
    Disabled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    PointerMoved(Point),
    PointerPressed {
        at: Point,
        modifiers: Modifiers,
    },
    PointerReleased {
        at: Point,
    },
    ButtonPressed {
        button: Button,
        at: Point,
        modifiers: Modifiers,
    },
    ButtonReleased {
        button: Button,
        at: Point,
    },
    Wheel {
        at: Point,
        dx: f32,
        dy: f32,
        modifiers: Modifiers,
    },
    ModifiersChanged(Modifiers),
    PointerLeft,
    Key {
        key: Key,
        pressed: bool,
        repeat: bool,
        modifiers: Modifiers,
    },
    Text(String),
    Ime(ImeEvent),
    Focus(bool),
    FilesHovered(Vec<PathBuf>),
    FilesDropped(Vec<PathBuf>),
    FilesCancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionPaneRender {
    pub title: String,
    pub subtitle: String,
    pub lines: Vec<String>,
    pub action_id: Option<String>,
    pub action_label: Option<String>,
}

pub mod waveform {
    pub trait PeakSource {
        fn channels(&self) -> usize;
        fn frames(&self) -> i64;
        fn levels(&self) -> usize;
        fn bucket_frames(&self, level: usize) -> i64;
        fn buckets(&self, level: usize) -> usize;
        fn peak(&self, level: usize, bucket: usize, channel: usize) -> (f32, f32);
    }
}

pub mod views {
    use super::{Color, Modifiers, Point};

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum NotesTool {
        Select,
        #[default]
        Draw,
        Erase,
    }

    impl NotesTool {
        pub const ALL: [NotesTool; 3] = [NotesTool::Select, NotesTool::Draw, NotesTool::Erase];

        pub fn name(self) -> &'static str {
            match self {
                NotesTool::Select => "Select",
                NotesTool::Draw => "Draw",
                NotesTool::Erase => "Erase",
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Ghost {
        pub track: usize,
        pub start: i64,
        pub end: i64,
        pub copy: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DragPhase {
        Begin,
        Update,
        End,
        Cancel,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ClipEdge {
        Start,
        End,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum LoopGrab {
        New,
        Move,
        Start,
        End,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ControlPhase {
        Begin,
        Update,
        End,
        Cancel,
        Instant,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum ContextTarget {
        Clip(u64),
        Empty { track: Option<usize>, tick: f64 },
        Track(usize),
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum ArrangementAction {
        Zoom {
            anchor_px: f32,
            factor: f64,
        },
        ScrollTimeline {
            left_ticks: f64,
        },
        ScrollRows {
            top_px: f32,
        },
        ClickClip {
            clip: u64,
            modifiers: Modifiers,
        },
        ClickEmpty {
            track: Option<usize>,
            tick: f64,
            modifiers: Modifiers,
        },
        ClipDrag {
            clip: u64,
            phase: DragPhase,
            delta_ticks: f64,
            delta_rows: i32,
            modifiers: Modifiers,
        },
        Trim {
            clip: u64,
            edge: ClipEdge,
            phase: DragPhase,
            tick: f64,
            modifiers: Modifiers,
        },
        Marquee {
            tick_from: f64,
            tick_to: f64,
            row_from: usize,
            row_to: usize,
            modifiers: Modifiers,
        },
        ContextMenu {
            target: ContextTarget,
            at: Point,
        },
        SetPlayStart {
            tick: f64,
        },
        Loop {
            grab: LoopGrab,
            phase: DragPhase,
            from_tick: f64,
            to_tick: f64,
            modifiers: Modifiers,
        },
        ClickTrack {
            track: usize,
            modifiers: Modifiers,
        },
        RenameTrack {
            track: usize,
        },
        ToggleMute {
            track: usize,
        },
        ToggleSolo {
            track: usize,
            modifiers: Modifiers,
        },
        SetGain {
            track: usize,
            gain: f32,
            phase: ControlPhase,
        },
        SetPan {
            track: usize,
            pan: f32,
            phase: ControlPhase,
        },
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum ExtensionStatus {
        Active,
        Disabled,
        Retiring,
        Error,
    }

    impl ExtensionStatus {
        pub const fn label(self) -> &'static str {
            match self {
                Self::Active => "Active",
                Self::Disabled => "Disabled",
                Self::Retiring => "Retiring",
                Self::Error => "Error",
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum ExtensionContribution {
        Theme,
        FooterWidget,
        Panel,
        ContextMenu,
        Command,
        ExternalBridge,
    }

    impl ExtensionContribution {
        pub const fn label(self) -> &'static str {
            match self {
                Self::Theme => "Theme",
                Self::FooterWidget => "Footer Widget",
                Self::Panel => "Panel",
                Self::ContextMenu => "Context Menu",
                Self::Command => "Command",
                Self::ExternalBridge => "External Bridge",
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct PaneHeader<'a> {
        pub title: &'a str,
        pub swatch: Option<(Color, &'a str)>,
        pub badge: Option<&'a str>,
        pub closable: bool,
        pub expand: Option<bool>,
        pub has_content: bool,
    }

    impl<'a> PaneHeader<'a> {
        pub const fn new(title: &'a str) -> Self {
            Self {
                title,
                swatch: None,
                badge: None,
                closable: true,
                expand: None,
                has_content: true,
            }
        }

        pub const fn empty(title: &'a str) -> Self {
            Self {
                title,
                swatch: None,
                badge: None,
                closable: true,
                expand: None,
                has_content: false,
            }
        }

        pub const fn with_swatch(mut self, color: Color, label: &'a str) -> Self {
            self.swatch = Some((color, label));
            self
        }

        pub const fn with_badge(mut self, badge: &'a str) -> Self {
            self.badge = Some(badge);
            self
        }

        pub const fn with_closable(mut self, closable: bool) -> Self {
            self.closable = closable;
            self
        }

        pub const fn with_expand(mut self, expanded: bool) -> Self {
            self.expand = Some(expanded);
            self
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct FooterExtensionSlot<'a> {
        pub id: &'a str,
        pub label: &'a str,
        pub value: &'a str,
        pub active: bool,
    }
}

#[derive(Debug)]
pub enum WorkbenchError {
    NoFolder(std::path::PathBuf),
    NotAFolder(std::path::PathBuf),
    NoProject(std::path::PathBuf),
    Open {
        folder: std::path::PathBuf,
        source: purloom_core::Error,
    },
}

impl std::fmt::Display for WorkbenchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (folder, reason) = match self {
            Self::NoFolder(folder) => (folder, "no such folder".to_owned()),
            Self::NotAFolder(folder) => (folder, "not a folder".to_owned()),
            Self::NoProject(folder) => (
                folder,
                format!("no {} in the folder", crate::lifecycle::PROJECT_FILE),
            ),
            Self::Open { folder, source } => (folder, source.to_string()),
        };
        let line = format!("cannot open {}: {reason}", folder.display());
        f.write_str(&display_text(&line))
    }
}

impl std::error::Error for WorkbenchError {}

pub(crate) fn locate(folder: &std::path::Path) -> Result<std::path::PathBuf, WorkbenchError> {
    let owned = || folder.to_path_buf();
    if !folder.exists() {
        return Err(WorkbenchError::NoFolder(owned()));
    }
    if !folder.is_dir() {
        return Err(WorkbenchError::NotAFolder(owned()));
    }
    let file = folder.join(crate::lifecycle::PROJECT_FILE);
    if file.is_file() {
        Ok(file)
    } else {
        Err(WorkbenchError::NoProject(owned()))
    }
}

fn clean_char(c: char) -> char {
    let hostile = c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        );
    if hostile {
        '\u{FFFD}'
    } else {
        c
    }
}

pub fn display_text(text: &str) -> String {
    text.chars().map(clean_char).collect()
}

pub fn asset_name(rel_path: &str) -> String {
    display_text(rel_path.rsplit('/').next().unwrap_or(rel_path))
}

pub(crate) fn blit_image_full(
    image: &purloom_gfx::Image,
    dst: &mut [u32],
    dst_size: (u32, u32),
    fill: u32,
) {
    let (dst_width, dst_height) = dst_size;
    if dst_width == 0 || dst_height == 0 || dst.is_empty() {
        return;
    }
    let copy_width = image.width().min(dst_width);
    let copy_height = image.height().min(dst_height);
    if copy_width > 0 && copy_height > 0 {
        let mut full = purloom_gfx::DeviceDamage::new();
        full.mark_full((copy_width, copy_height));
        image.write_xrgb_dirty(&full, dst, dst_width as usize);
    }
    let stride = dst_width as usize;
    let copy_w = copy_width as usize;
    let copy_h = copy_height as usize;
    let dst_len = dst.len();
    if copy_w < stride {
        for y in 0..copy_h {
            let start = y.saturating_mul(stride).saturating_add(copy_w);
            let end = y.saturating_mul(stride).saturating_add(stride).min(dst_len);
            if start >= dst_len {
                break;
            }
            dst[start..end].fill(fill);
        }
    }
    if copy_h < dst_height as usize {
        let start = copy_h.saturating_mul(stride);
        let end = (dst_height as usize).saturating_mul(stride).min(dst_len);
        if start < dst_len {
            dst[start..end].fill(fill);
        }
    }
}

pub fn xrgb(color: purloom_gfx::Color) -> u32 {
    let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(color.r) << 16) | (byte(color.g) << 8) | byte(color.b)
}
