use std::fmt;

use purloom_ui::views::NotesTool;
use purloom_ui::{Event, Key, Modifiers};

use super::AppAction as A;

mod config;
mod shortcut;

pub use config::shortcut_path;
pub use shortcut::{Shortcut, ShortcutParseError};
pub(crate) use shortcut::{DIGITS, LETTERS};

pub const SHORTCUT_COMMANDS: &[(A, &str)] = &[
    (A::Undo, "undo"),
    (A::Redo, "redo"),
    (A::SelectAll, "select_all"),
    (A::Escape, "escape"),
    (A::SelectClipPrev { extend: false }, "select_previous_clip"),
    (
        A::SelectClipPrev { extend: true },
        "extend_selection_previous_clip",
    ),
    (A::SelectClipNext { extend: false }, "select_next_clip"),
    (
        A::SelectClipNext { extend: true },
        "extend_selection_next_clip",
    ),
    (A::SelectTrackAbove, "select_track_above"),
    (A::SelectTrackBelow, "select_track_below"),
    (A::DeleteSelection, "delete_selection"),
    (A::DuplicateSelection, "duplicate_selection"),
    (A::SplitAtPlayStart, "split_at_play_start"),
    (A::NudgeLeft { fine: false }, "nudge_left"),
    (A::NudgeLeft { fine: true }, "nudge_left_fine"),
    (A::NudgeRight { fine: false }, "nudge_right"),
    (A::NudgeRight { fine: true }, "nudge_right_fine"),
    (A::AddAudioTrack, "add_audio_track"),
    (A::MoveTrackUp, "move_track_up"),
    (A::MoveTrackDown, "move_track_down"),
    (A::PlayStop, "play_stop"),
    (A::StopOrHome, "stop_or_home"),
    (A::ToggleLoop, "toggle_loop"),
    (A::ZoomIn, "zoom_in"),
    (A::ZoomOut, "zoom_out"),
    (A::ZoomFit, "zoom_fit"),
    (A::GridFiner, "grid_finer"),
    (A::GridCoarser, "grid_coarser"),
    (A::ToggleAdaptiveGrid, "toggle_adaptive_grid"),
    (A::ToggleSnap, "toggle_snap"),
    (A::NewProject, "new_project"),
    (A::OpenProject, "open_project"),
    (A::SaveProject, "save_project"),
    (A::ImportAudio, "import_audio"),
    (A::ExportAudio, "export_audio"),
    (A::PreviewVolumeUp, "preview_volume_up"),
    (A::PreviewVolumeDown, "preview_volume_down"),
    (A::ResetPreviewVolume, "preview_volume_reset"),
    (A::MutePreview, "preview_volume_mute"),
    (A::SetNotesTool(NotesTool::Select), "notes_tool_select"),
    (A::SetNotesTool(NotesTool::Draw), "notes_tool_draw"),
    (A::SetNotesTool(NotesTool::Erase), "notes_tool_erase"),
];

impl A {
    pub fn shortcut_id(self) -> Option<&'static str> {
        SHORTCUT_COMMANDS
            .iter()
            .find_map(|&(action, id)| (action == self).then_some(id))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Binding {
    pub key: Key,
    pub primary: bool,
    pub shift: Option<bool>,
    pub alt: bool,
    pub off_mac: bool,
    pub action: A,
}

const P: u8 = 1;
const S: u8 = 2;
const ALT: u8 = 4;
const ANY_SHIFT: u8 = 8;
const OFF_MAC: u8 = 16;

const fn row(key: Key, held: u8, action: A) -> Binding {
    Binding {
        key,
        primary: held & P != 0,
        shift: if held & ANY_SHIFT != 0 {
            None
        } else {
            Some(held & S != 0)
        },
        alt: held & ALT != 0,
        off_mac: held & OFF_MAC != 0,
        action,
    }
}

pub const BINDINGS: [Binding; 33] = [
    row(Key::Z, P, A::Undo),
    row(Key::Z, P | S, A::Redo),
    row(Key::Y, P | OFF_MAC, A::Redo),
    row(Key::A, P, A::SelectAll),
    row(Key::Escape, 0, A::Escape),
    row(Key::Delete, 0, A::DeleteSelection),
    row(Key::Backspace, 0, A::DeleteSelection),
    row(Key::D, P, A::DuplicateSelection),
    row(Key::E, P, A::SplitAtPlayStart),
    row(Key::Left, 0, A::SelectClipPrev { extend: false }),
    row(Key::Left, S, A::SelectClipPrev { extend: true }),
    row(Key::Right, 0, A::SelectClipNext { extend: false }),
    row(Key::Right, S, A::SelectClipNext { extend: true }),
    row(Key::Up, 0, A::SelectTrackAbove),
    row(Key::Down, 0, A::SelectTrackBelow),
    row(Key::Left, ALT, A::NudgeLeft { fine: false }),
    row(Key::Left, ALT | S, A::NudgeLeft { fine: true }),
    row(Key::Right, ALT, A::NudgeRight { fine: false }),
    row(Key::Right, ALT | S, A::NudgeRight { fine: true }),
    row(Key::Space, 0, A::PlayStop),
    row(Key::P, 0, A::PlayStop),
    row(Key::Home, 0, A::StopOrHome),
    row(Key::Plus, ANY_SHIFT, A::ZoomIn),
    row(Key::Minus, ANY_SHIFT, A::ZoomOut),
    row(Key::Comma, ANY_SHIFT, A::GridFiner),
    row(Key::Period, ANY_SHIFT, A::GridCoarser),
    row(Key::Slash, ANY_SHIFT, A::ToggleAdaptiveGrid),
    row(Key::N, P, A::NewProject),
    row(Key::O, P, A::OpenProject),
    row(Key::S, P, A::SaveProject),
    row(Key::Digit1, 0, A::SetNotesTool(NotesTool::Select)),
    row(Key::Digit2, 0, A::SetNotesTool(NotesTool::Draw)),
    row(Key::Digit3, 0, A::SetNotesTool(NotesTool::Erase)),
];

impl Binding {
    fn matches(&self, key: Key, mac: bool, modifiers: Modifiers) -> bool {
        self.key == key
            && !(self.off_mac && mac)
            && !modifiers.primary_for(!mac)
            && modifiers.primary_for(mac) == self.primary
            && modifiers.alt == self.alt
            && self.shift.is_none_or(|shift| shift == modifiers.shift)
    }

    fn overlaps(self, other: Self) -> bool {
        self.key == other.key
            && self.primary == other.primary
            && self.alt == other.alt
            && self.shift.zip(other.shift).is_none_or(|(a, b)| a == b)
    }

    pub fn label(self, mac: bool) -> String {
        let primary = if mac { "Cmd" } else { "Ctrl" };
        let alt = if mac { "Opt" } else { "Alt" };
        self.chord().format(primary, alt, true)
    }

    fn chord(self) -> Shortcut {
        Shortcut {
            key: self.key,
            primary: self.primary,
            shift: self.shift == Some(true),
            alt: self.alt,
        }
    }
}

#[derive(Debug)]
pub enum KeymapError {
    UnsupportedCommand(A),
    DuplicateCommand(A),
    UnsupportedKey(Key),
    Conflict { first: Binding, second: Binding },
    InvalidFile(String),
    Io(std::io::Error),
}

impl fmt::Display for KeymapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedCommand(action) => write!(f, "Cannot assign shortcuts to {action:?}"),
            Self::DuplicateCommand(action) => write!(f, "Multiple overrides for {action:?}"),
            Self::UnsupportedKey(key) => write!(f, "Cannot assign key {key:?}"),
            Self::Conflict { first, second } => write!(
                f,
                "{} overlaps an assignment for {:?} with one for {:?}",
                second.chord(),
                first.action,
                second.action
            ),
            Self::InvalidFile(reason) => f.write_str(reason),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for KeymapError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Keymap {
    overrides: Vec<(A, Vec<Shortcut>)>,
    effective: Vec<Binding>,
    notices: Vec<String>,
}

impl Keymap {
    pub fn new(overrides: Vec<(A, Vec<Shortcut>)>) -> Result<Self, KeymapError> {
        if overrides.is_empty() {
            return Ok(Self::default());
        }
        let defaults = BINDINGS.iter().copied().filter(|binding| {
            !overrides
                .iter()
                .any(|(action, _)| *action == binding.action)
        });
        let mut effective: Vec<_> = defaults
            .clone()
            .filter(|binding| !matches!(binding.action, A::SetNotesTool(_)))
            .collect();
        for (index, (action, chords)) in overrides.iter().enumerate() {
            if action.shortcut_id().is_none() {
                return Err(KeymapError::UnsupportedCommand(*action));
            }
            if overrides[..index]
                .iter()
                .any(|(earlier, _)| earlier == action)
            {
                return Err(KeymapError::DuplicateCommand(*action));
            }
            for &chord in chords {
                if matches!(chord.key, Key::Other(_)) {
                    return Err(KeymapError::UnsupportedKey(chord.key));
                }
                let second = Binding {
                    key: chord.key,
                    primary: chord.primary,
                    shift: Some(chord.shift),
                    alt: chord.alt,
                    off_mac: false,
                    action: *action,
                };
                if let Some(&first) = effective.iter().find(|first| first.overlaps(second)) {
                    return Err(KeymapError::Conflict { first, second });
                }
                effective.push(second);
            }
        }
        let mut notices = Vec::new();
        for binding in defaults {
            let A::SetNotesTool(tool) = binding.action else {
                continue;
            };
            if effective.iter().any(|other| other.overlaps(binding)) {
                let command = match tool {
                    NotesTool::Select => "Tool: Select",
                    NotesTool::Draw => "Tool: Draw",
                    NotesTool::Erase => "Tool: Erase",
                };
                notices.push(format!(
                    "\"{}\" is used by your shortcuts file, so \"{command}\" has no default key.",
                    binding.chord()
                ));
            } else {
                effective.push(binding);
            }
        }
        Ok(Self {
            overrides,
            effective,
            notices,
        })
    }

    pub(crate) fn notices(&self) -> &[String] {
        &self.notices
    }

    pub fn overrides(&self) -> &[(A, Vec<Shortcut>)] {
        &self.overrides
    }

    fn effective(&self) -> &[Binding] {
        if self.overrides.is_empty() {
            &BINDINGS
        } else {
            &self.effective
        }
    }

    pub fn bindings(&self, action: A, mac: bool) -> impl Iterator<Item = Binding> + '_ {
        self.effective()
            .iter()
            .copied()
            .filter(move |binding| binding.action == action && !(binding.off_mac && mac))
    }

    pub fn resolve(
        &self,
        mac: bool,
        key: Key,
        modifiers: Modifiers,
        text_focus: bool,
    ) -> Option<A> {
        resolve_in(self.effective(), mac, key, modifiers, text_focus)
    }

    pub fn action_for_event(&self, event: &Event, text_focus: bool) -> Option<A> {
        action_for_event(self.effective(), event, text_focus)
    }
}

fn resolve_in(
    bindings: &[Binding],
    mac: bool,
    key: Key,
    modifiers: Modifiers,
    text_focus: bool,
) -> Option<A> {
    if text_focus {
        return None;
    }
    bindings
        .iter()
        .find(|binding| binding.matches(key, mac, modifiers))
        .map(|binding| binding.action)
}

pub fn resolve_for(mac: bool, key: Key, modifiers: Modifiers, text_focus: bool) -> Option<A> {
    resolve_in(&BINDINGS, mac, key, modifiers, text_focus)
}

pub fn resolve(key: Key, modifiers: Modifiers, text_focus: bool) -> Option<A> {
    resolve_for(cfg!(target_os = "macos"), key, modifiers, text_focus)
}

pub fn key_actions(events: &[Event], text_focus: bool) -> impl Iterator<Item = A> + '_ {
    events
        .iter()
        .filter_map(move |event| action_for_event(&BINDINGS, event, text_focus))
}

fn action_for_event(bindings: &[Binding], event: &Event, text_focus: bool) -> Option<A> {
    match event {
        Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
        } => resolve_in(
            bindings,
            cfg!(target_os = "macos"),
            *key,
            *modifiers,
            text_focus,
        )
        .filter(|action| !*repeat || action.repeats()),
        _ => None,
    }
}
