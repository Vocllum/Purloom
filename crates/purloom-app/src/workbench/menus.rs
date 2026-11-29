use purloom_ui::views::{ContextTarget, MenuTitle, NotesTool, NotesToolSet};
use purloom_ui::MenuItem;

use crate::editor::{AppAction as A, Keymap, SHORTCUT_COMMANDS};
use crate::studio::{RecordingActivity, Studio};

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
    Tempo,
    CustomizeTools,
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

const FILE: [Row; 8] = [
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
    row(
        "Project Settings\u{2026}",
        Command::App(A::ProjectSettings),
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

const VIEW: [Row; 13] = [
    row("Command Bar…", Command::App(A::OpenCommandBar), true),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Window,
    Project,
}

type Meta = (&'static str, &'static str);

#[derive(Clone, Copy)]
pub(super) struct Definition {
    pub(super) command: Command,
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) group: &'static str,
    pub(super) scope: Scope,
    pub(super) aliases: &'static [&'static str],
}

impl Command {
    pub(super) fn shortcut(self) -> Option<A> {
        match self {
            Self::App(action) => Some(action),
            _ => None,
        }
    }

    fn menu_row(self) -> Option<(&'static str, &'static Row)> {
        MENUS.iter().find_map(|&(group, rows)| {
            rows.iter()
                .find(|row| row.command == self)
                .map(|row| (group, row))
        })
    }

    fn meta(self) -> Option<Meta> {
        if let Some((group, row)) = self.menu_row() {
            return Some((row.label, group));
        }
        let meta = match self {
            Self::App(A::Escape) => ("Clear selection or cancel edit", "Edit"),
            Self::App(A::SelectClipPrev { extend: false }) => ("Select previous clip", "Edit"),
            Self::App(A::SelectClipPrev { extend: true }) => {
                ("Extend selection to previous clip", "Edit")
            }
            Self::App(A::SelectClipNext { extend: false }) => ("Select next clip", "Edit"),
            Self::App(A::SelectClipNext { extend: true }) => {
                ("Extend selection to next clip", "Edit")
            }
            Self::App(A::SelectTrackAbove) => ("Select track above", "Edit"),
            Self::App(A::SelectTrackBelow) => ("Select track below", "Edit"),
            Self::App(A::NudgeLeft { fine: false }) => ("Nudge left", "Edit"),
            Self::App(A::NudgeLeft { fine: true }) => ("Nudge left (fine)", "Edit"),
            Self::App(A::NudgeRight { fine: false }) => ("Nudge right", "Edit"),
            Self::App(A::NudgeRight { fine: true }) => ("Nudge right (fine)", "Edit"),
            Self::App(A::PlayStop) => ("Play / Stop", "Transport"),
            Self::App(A::StopOrHome) => ("Stop or return to start", "Transport"),
            Self::App(A::PreviewVolumeUp) => ("Preview Volume Up", "Browser"),
            Self::App(A::PreviewVolumeDown) => ("Preview Volume Down", "Browser"),
            Self::App(A::ResetPreviewVolume) => ("Reset Preview Volume", "Browser"),
            Self::App(A::MutePreview) => ("Mute Preview", "Browser"),
            Self::App(A::SetNotesTool(NotesTool::Select)) => ("Tool: Select", "Piano Roll"),
            Self::App(A::SetNotesTool(NotesTool::Draw)) => ("Tool: Draw", "Piano Roll"),
            Self::App(A::SetNotesTool(NotesTool::Erase)) => ("Tool: Erase", "Piano Roll"),
            Self::App(A::KeyboardShortcuts) => ("Keyboard Shortcuts…", "View"),
            Self::Tempo => ("Tempo", "Transport"),
            Self::CustomizeTools => ("Customize Tools…", "Piano Roll"),
            _ => return None,
        };
        Some(meta)
    }

    fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::Tempo => &["bpm", "tempo", "speed"],
            Self::App(A::ProjectSettings) => &["fade", "fades", "edge fade"],
            _ => &[],
        }
    }

    pub(super) fn definition(self) -> Option<Definition> {
        self.define(Self::meta)
    }

    fn define(self, meta: fn(Self) -> Option<Meta>) -> Option<Definition> {
        let (label, group) = meta(self)?;
        let (id, scope) = match self {
            Self::App(action) => {
                let window = action.works_without_project()
                    || action.view_level()
                    || action.preview_volume().is_some();
                let scope = if window {
                    Scope::Window
                } else {
                    Scope::Project
                };
                (action.shortcut_id()?, scope)
            }
            Self::AddProjectMedia => ("add_project_media", Scope::Project),
            Self::AddNoteClip => ("add_note_clip", Scope::Project),
            Self::Quit => ("quit", Scope::Window),
            Self::ToggleFollow => ("toggle_follow", Scope::Window),
            Self::ToggleBrowser => ("toggle_browser", Scope::Window),
            Self::ToggleInspector => ("toggle_inspector", Scope::Window),
            Self::RestartAudio => ("restart_audio", Scope::Window),
            Self::Tempo => ("tempo", Scope::Project),
            Self::CustomizeTools => ("customize_tools", Scope::Window),
        };
        Some(Definition {
            command: self,
            id,
            label,
            group,
            scope,
            aliases: self.aliases(),
        })
    }
}

fn listed() -> impl Iterator<Item = Command> {
    let menu_commands = MENUS
        .iter()
        .flat_map(|&(_, rows)| rows)
        .map(|row| row.command);
    let remaining = SHORTCUT_COMMANDS
        .iter()
        .map(|&(action, _)| Command::App(action))
        .filter(|command| command.menu_row().is_none());
    menu_commands.chain(remaining)
}

fn describe(
    commands: impl Iterator<Item = Command>,
    meta: fn(Command) -> Option<Meta>,
) -> impl Iterator<Item = Definition> {
    commands.filter_map(move |command| command.define(meta))
}

pub(super) fn commands() -> impl Iterator<Item = Definition> {
    describe(listed(), Command::meta)
}

const BAR_ONLY: [Command; 2] = [Command::Tempo, Command::CustomizeTools];

pub(super) fn bar_commands() -> impl Iterator<Item = Definition> {
    commands().chain(describe(BAR_ONLY.into_iter(), Command::meta))
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Toggles {
    pub adaptive_grid: bool,
    pub snap: bool,
    pub follow: bool,
    pub looping: bool,
    pub browser: bool,
    pub inspector: bool,
    pub notes_selected: bool,
    pub notes_tools: bool,
    pub notes_dock: bool,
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
        Command::App(A::OpenCommandBar | A::KeyboardShortcuts) => true,
        Command::App(action @ (A::DeleteSelection | A::DuplicateSelection)) => {
            studio.can(action) || toggles.notes_selected
        }
        Command::App(A::SetNotesTool(_)) => toggles.notes_tools,
        Command::App(action) => studio.can(action),
        Command::AddNoteClip | Command::Tempo => studio.is_open(),
        Command::CustomizeTools => toggles.notes_dock,
        Command::RestartAudio => studio.can_restart_audio(),
        Command::Quit
        | Command::ToggleFollow
        | Command::ToggleBrowser
        | Command::ToggleInspector => true,
    }
}

impl Definition {
    pub(super) fn disabled_reason(self, studio: &Studio, toggles: Toggles) -> Option<&'static str> {
        if enabled(studio, self.command, toggles) {
            return None;
        }
        if self.command == Command::AddProjectMedia {
            return project_media_blocked(studio);
        }
        if self.command == Command::App(A::ProjectSettings) {
            return studio.project_settings_blocked();
        }
        if self.command == Command::CustomizeTools {
            return Some("Open a note clip to customize its tools.");
        }
        if self.scope == Scope::Project && !studio.is_open() {
            return Some("Open a project to use this command.");
        }
        if matches!(self.command, Command::App(A::SetNotesTool(_))) {
            return Some("Focus the piano roll to use this command.");
        }
        if matches!(studio.recording_activity(), RecordingActivity::Active(_)) {
            return Some("Stop recording to use this command.");
        }
        let jobs = studio.jobs();
        if jobs.opening || jobs.saving || jobs.asking {
            return Some("Another project operation is in progress.");
        }
        let selection = studio.editor().selection();
        let reason = match self.command {
            Command::App(A::Undo) if studio.history().undo_len() == 0 => "Nothing to undo.",
            Command::App(A::Redo) if studio.history().redo_len() == 0 => "Nothing to redo.",
            Command::App(A::PlayStop | A::StopOrHome) => "Audio is not running.",
            Command::App(A::ExportAudio) if jobs.export.is_some() => "An export is in progress.",
            Command::App(
                A::DeleteSelection
                | A::DuplicateSelection
                | A::NudgeLeft { .. }
                | A::NudgeRight { .. },
            ) if selection.clips.is_empty()
                && selection.tracks.is_empty()
                && !toggles.notes_selected =>
            {
                "Select something to edit first."
            }
            _ => "Not available right now.",
        };
        Some(reason)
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
                    shortcut: row
                        .command
                        .shortcut()
                        .and_then(|action| shortcut_text(keys, action, mac)),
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
    Ask(Option<super::ask::Target>),
    ToolShown(NotesTool),
    Unpin(String),
}

impl Pick {
    pub(super) fn action(&self) -> Option<A> {
        match self {
            Pick::Command(Command::App(action)) => Some(*action),
            Pick::DeleteTracks => Some(A::DeleteSelection),
            Pick::ToolShown(tool) => Some(A::SetNotesTool(*tool)),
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

pub(super) fn tool_items(
    keys: &Keymap,
    shown: NotesToolSet,
    mac: bool,
) -> (Vec<MenuItem>, Vec<Pick>) {
    let last = shown.count() == 1;
    NotesTool::ALL
        .into_iter()
        .map(|tool| {
            let on = shown.contains(tool);
            let row = MenuItem {
                label: tool.name().to_owned(),
                shortcut: shortcut_text(keys, A::SetNotesTool(tool), mac),
                enabled: !(on && last),
                checked: Some(on),
                separator_after: false,
            };
            (row, Pick::ToolShown(tool))
        })
        .unzip()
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
    let mut rows = match target {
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
    if matches!(target, ContextTarget::Track(_) | ContextTarget::Clip(_)) {
        rows.push((
            item("Ask Assistant…", true, None, false),
            Pick::Ask(super::ask::Target::context(studio.project(), target)),
        ));
    }
    rows.into_iter().unzip()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::Services;

    fn stable() -> impl Iterator<Item = Command> {
        SHORTCUT_COMMANDS
            .iter()
            .map(|&(action, _)| Command::App(action))
    }

    fn without_play_stop(command: Command) -> Option<Meta> {
        if command == Command::App(A::PlayStop) {
            None
        } else {
            command.meta()
        }
    }

    #[test]
    fn every_stable_id_is_listed_with_its_metadata_or_skipped() {
        let shown: Vec<Command> = commands().map(|found| found.command).collect();
        for command in stable() {
            assert_eq!(
                shown.contains(&command),
                command.definition().is_some(),
                "{command:?}"
            );
        }
        for found in commands() {
            assert!(!found.id.is_empty() && !found.label.is_empty() && !found.group.is_empty());
        }
    }

    #[test]
    fn a_command_without_metadata_is_skipped_and_the_rest_stay_listed() {
        let missing = Command::App(A::PlayStop);
        assert!(missing.define(without_play_stop).is_none());
        let kept: Vec<Command> = describe(listed(), without_play_stop)
            .map(|found| found.command)
            .collect();
        assert_eq!(kept.len(), listed().count() - 1);
        assert!(!kept.contains(&missing));
        assert!(kept.contains(&Command::App(A::StopOrHome)));
    }

    #[test]
    fn tempo_is_a_bar_only_command_without_a_stable_id() {
        assert!(commands().all(|found| found.command != Command::Tempo));
        let tempo = bar_commands()
            .find(|found| found.command == Command::Tempo)
            .unwrap();
        assert_eq!(tempo.aliases, ["bpm", "tempo", "speed"]);
        assert_eq!(tempo.command.shortcut(), None);
        assert!(!SHORTCUT_COMMANDS.iter().any(|&(_, id)| id == tempo.id));
        assert_eq!(bar_commands().count(), commands().count() + BAR_ONLY.len());
    }

    fn toggles(notes_dock: bool) -> Toggles {
        Toggles {
            adaptive_grid: false,
            snap: false,
            follow: false,
            looping: false,
            browser: false,
            inspector: false,
            notes_selected: false,
            notes_tools: false,
            notes_dock,
        }
    }

    #[test]
    fn customize_tools_is_a_bar_only_command_with_a_stable_id_and_no_key() {
        assert!(commands().all(|found| found.command != Command::CustomizeTools));
        let found = bar_commands()
            .find(|found| found.command == Command::CustomizeTools)
            .unwrap();
        assert_eq!(
            (found.id, found.label, found.group),
            ("customize_tools", "Customize Tools…", "Piano Roll")
        );
        assert_eq!(found.command.shortcut(), None);
        assert!(!SHORTCUT_COMMANDS.iter().any(|&(_, id)| id == found.id));
    }

    #[test]
    fn customize_tools_needs_the_piano_roll_and_says_to_open_a_note_clip() {
        let studio = Studio::empty(Services::headless());
        let found = Command::CustomizeTools.definition().unwrap();
        assert_eq!(found.disabled_reason(&studio, toggles(true)), None);
        assert_eq!(
            found.disabled_reason(&studio, toggles(false)),
            Some("Open a note clip to customize its tools.")
        );
    }

    #[test]
    fn tool_rows_follow_the_tool_order_with_checks_keys_and_a_greyed_last_tool() {
        let keys = Keymap::default();
        let all = NotesToolSet::ALL;
        let (items, picks) = tool_items(&keys, all, false);
        let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["Select", "Draw", "Erase"]);
        assert!(items.iter().all(|item| item.enabled));
        assert!(items.iter().all(|item| item.checked == Some(true)));
        for (item, tool) in items.iter().zip(NotesTool::ALL) {
            assert_eq!(
                item.shortcut,
                shortcut_text(&keys, A::SetNotesTool(tool), false)
            );
            assert!(item.shortcut.is_some());
        }
        assert!(picks
            .iter()
            .zip(NotesTool::ALL)
            .all(|(pick, tool)| matches!(pick, Pick::ToolShown(found) if *found == tool)));

        let only_draw = NotesToolSet::NONE.with(NotesTool::Draw, true);
        let (items, _) = tool_items(&keys, only_draw, false);
        let state: Vec<_> = items
            .iter()
            .map(|item| (item.enabled, item.checked))
            .collect();
        assert_eq!(
            state,
            [
                (true, Some(false)),
                (false, Some(true)),
                (true, Some(false))
            ]
        );
    }

    #[test]
    fn a_tool_row_names_the_action_whose_key_it_shows() {
        assert_eq!(
            Pick::ToolShown(NotesTool::Erase).action(),
            Some(A::SetNotesTool(NotesTool::Erase))
        );
    }
}
