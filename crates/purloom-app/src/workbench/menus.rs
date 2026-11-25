use purloom_ui::views::{ContextTarget, MenuTitle};
use purloom_ui::MenuItem;

use crate::editor::{AppAction as A, Keymap};
use crate::studio::Studio;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    App(A),
    AddProjectMedia,
    AddNoteClip,
    Quit,
    ToggleFollow,
    ToggleBrowser,
    ToggleInspector,
    RestartAudio,
}

struct Row {
    label: &'static str,
    command: Command,
    rule: bool,
}

const fn row(label: &'static str, command: Command, rule: bool) -> Row {
    Row {
        label,
        command,
        rule,
    }
}

const FILE: [Row; 7] = [
    row("New project\u{2026}", Command::App(A::NewProject), false),
    row("Open project\u{2026}", Command::App(A::OpenProject), true),
    row("Save", Command::App(A::SaveProject), true),
    row("Import audio\u{2026}", Command::App(A::ImportAudio), false),
    row("Export audio\u{2026}", Command::App(A::ExportAudio), false),
    row(
        "Add Audio to Project Media\u{2026}",
        Command::AddProjectMedia,
        true,
    ),
    row("Quit", Command::Quit, false),
];

const EDIT: [Row; 8] = [
    row("Undo", Command::App(A::Undo), false),
    row("Redo", Command::App(A::Redo), true),
    row("Select all", Command::App(A::SelectAll), false),
    row("Duplicate", Command::App(A::DuplicateSelection), false),
    row(
        "Split at start marker",
        Command::App(A::SplitAtPlayStart),
        false,
    ),
    row("Delete", Command::App(A::DeleteSelection), true),
    row("Move track up", Command::App(A::MoveTrackUp), false),
    row("Move track down", Command::App(A::MoveTrackDown), false),
];

const ADD: [Row; 2] = [
    row("Audio track", Command::App(A::AddAudioTrack), false),
    row("Note clip", Command::AddNoteClip, false),
];

const VIEW: [Row; 11] = [
    row("Zoom in", Command::App(A::ZoomIn), false),
    row("Zoom out", Command::App(A::ZoomOut), false),
    row("Zoom to fit", Command::App(A::ZoomFit), true),
    row("Finer grid", Command::App(A::GridFiner), false),
    row("Coarser grid", Command::App(A::GridCoarser), false),
    row("Adaptive grid", Command::App(A::ToggleAdaptiveGrid), true),
    row("Snap to grid", Command::App(A::ToggleSnap), false),
    row("Follow playhead", Command::ToggleFollow, false),
    row("Loop", Command::App(A::ToggleLoop), true),
    row("Browser", Command::ToggleBrowser, false),
    row("Inspector", Command::ToggleInspector, true),
    row("Restart Audio Output", Command::RestartAudio, false),
];

const MENUS: [(&str, &[Row]); 4] = [
    ("File", &FILE),
    ("Edit", &EDIT),
    ("Add", &ADD),
    ("View", &VIEW),
];

#[derive(Clone, Copy, Debug)]
pub(super) struct Toggles {
    pub adaptive_grid: bool,
    pub snap: bool,
    pub follow: bool,
    pub looping: bool,
    pub browser: bool,
    pub inspector: bool,
    pub notes_selected: bool,
}

pub(super) fn shortcut_text(keys: &Keymap, action: A, mac: bool) -> Option<String> {
    keys.bindings(action, mac)
        .next()
        .map(|binding| binding.label(mac))
}

fn checked(command: Command, toggles: Toggles) -> Option<bool> {
    match command {
        Command::App(A::ToggleAdaptiveGrid) => Some(toggles.adaptive_grid),
        Command::App(A::ToggleSnap) => Some(toggles.snap),
        Command::App(A::ToggleLoop) => Some(toggles.looping),
        Command::ToggleFollow => Some(toggles.follow),
        Command::ToggleBrowser => Some(toggles.browser),
        Command::ToggleInspector => Some(toggles.inspector),
        _ => None,
    }
}

pub(super) fn project_media_blocked(studio: &Studio) -> Option<&'static str> {
    if !studio.can(A::ImportAudio) {
        return Some("Open a project before adding audio to project media.");
    }
    let jobs = studio.jobs();
    (jobs.opening || jobs.saving || jobs.asking)
        .then_some("Another project operation is in progress.")
}

fn enabled(studio: &Studio, command: Command, toggles: Toggles) -> bool {
    match command {
        Command::AddProjectMedia => project_media_blocked(studio).is_none(),
        Command::App(action @ (A::DeleteSelection | A::DuplicateSelection)) => {
            studio.can(action) || toggles.notes_selected
        }
        Command::App(action) => studio.can(action),
        Command::AddNoteClip => studio.is_open(),
        Command::RestartAudio => studio.can_restart_audio(),
        Command::Quit
        | Command::ToggleFollow
        | Command::ToggleBrowser
        | Command::ToggleInspector => true,
    }
}

pub(super) fn build(studio: &Studio, keys: &Keymap, toggles: Toggles, mac: bool) -> Vec<MenuTitle> {
    MENUS
        .iter()
        .map(|(label, rows)| MenuTitle {
            label: (*label).to_owned(),
            items: rows
                .iter()
                .map(|row| MenuItem {
                    label: row.label.to_owned(),
                    shortcut: match row.command {
                        Command::App(action) => shortcut_text(keys, action, mac),
                        _ => None,
                    },
                    enabled: enabled(studio, row.command, toggles),
                    checked: checked(row.command, toggles),
                    separator_after: row.rule,
                })
                .collect(),
        })
        .collect()
}

pub(super) fn find(menu: &str, item: &str) -> Option<Command> {
    let (_, rows) = MENUS.iter().find(|(label, _)| *label == menu)?;
    rows.iter()
        .find(|row| row.label == item)
        .map(|row| row.command)
}

pub(super) fn command_at(menu: usize, item: usize) -> Option<Command> {
    MENUS.get(menu)?.1.get(item).map(|row| row.command)
}

pub(super) enum Pick {
    Command(Command),
    DeleteTracks,
    Rename(usize),
    NoteClipAt { track: Option<usize>, tick: i64 },
    Slot(super::launcher::SlotPick),
    ReplaceDevice(super::devices::Replacement),
}

impl Pick {
    pub(super) fn action(&self) -> Option<A> {
        match self {
            Pick::Command(Command::App(action)) => Some(*action),
            Pick::DeleteTracks => Some(A::DeleteSelection),
            _ => None,
        }
    }
}

fn item(label: &str, enabled: bool, shortcut: Option<String>, rule: bool) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        shortcut,
        enabled,
        checked: None,
        separator_after: rule,
    }
}

pub(super) fn context_items(
    studio: &Studio,
    keys: &Keymap,
    target: ContextTarget,
    mac: bool,
    note_clip: bool,
) -> (Vec<MenuItem>, Vec<Pick>) {
    let action = |label: &str, action: A, rule: bool| {
        let shown = item(
            label,
            studio.can(action),
            shortcut_text(keys, action, mac),
            rule,
        );
        (shown, Pick::Command(Command::App(action)))
    };
    let own = |label: &str, action: A, rule: bool| {
        let shown = item(label, true, shortcut_text(keys, action, mac), rule);
        (shown, Pick::Command(Command::App(action)))
    };
    let rows = match target {
        ContextTarget::Clip(_) if note_clip => vec![
            own("Duplicate", A::DuplicateSelection, false),
            own("Delete", A::DeleteSelection, false),
        ],
        ContextTarget::Clip(_) => vec![
            action("Duplicate", A::DuplicateSelection, false),
            action("Split at start marker", A::SplitAtPlayStart, true),
            action("Delete", A::DeleteSelection, false),
        ],
        ContextTarget::Track(row) => vec![
            (item("Rename", true, None, true), Pick::Rename(row)),
            action("Move up", A::MoveTrackUp, false),
            action("Move down", A::MoveTrackDown, true),
            (
                item(
                    "Delete track",
                    studio.can(A::DeleteSelection),
                    shortcut_text(keys, A::DeleteSelection, mac),
                    false,
                ),
                Pick::DeleteTracks,
            ),
        ],
        ContextTarget::Empty { track, tick } => vec![
            (
                item("Add note clip here", studio.is_open(), None, false),
                Pick::NoteClipAt {
                    track,
                    tick: tick.round().clamp(0.0, purloom_core::MAX_TIME as f64) as i64,
                },
            ),
            action("Add audio track", A::AddAudioTrack, false),
            action("Import audio\u{2026}", A::ImportAudio, false),
        ],
    };
    rows.into_iter().unzip()
}
