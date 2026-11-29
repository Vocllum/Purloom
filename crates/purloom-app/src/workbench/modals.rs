use std::path::{Path, PathBuf};

use purloom_core::{ClipId, DeviceId, Tick, TrackId};
use purloom_gfx::{Point, Rect};
use purloom_ui::views::{
    header_name_rect, ArrangementAction, ArrangementOutput, ConfirmButton, ConfirmView,
    ContextTarget, ExportAction, PeekCardState, PeekTarget, ShellLayout, Tone,
};
use purloom_ui::{
    ButtonKind, Event, MenuItem, MenuOptions, MenuState, Scroll, TextField, Ui, WidgetId,
};

use super::chooser::{start_directory, Chooser, Chosen, Outcome, Purpose};
use super::export::ExportDraft;
use super::feedback::Report;
use super::format::format_tempo;
use super::menus::Pick;
use super::names::display_text;
use super::preferences_modal::PreferencesModal;
use super::project_settings::ProjectSettingsDraft;
use super::view::export_end;
use super::{ask, devices, launcher, menus, note_clips, Dialog, Workbench};
use crate::editor::Applied;
use crate::lifecycle::{Choice, DeviceAssetImport, Intent};
use crate::studio::{Question, Request, SuiteInsertTarget};

pub(super) const DIALOG: WidgetId = WidgetId::new("workbench.dialog");
const QUESTION: WidgetId = WidgetId::new("workbench.question");
const CONTEXT: WidgetId = WidgetId::new("workbench.context");
const DEVICE_REPORT: WidgetId = WidgetId::new("workbench.device-replacement-report");
pub(super) const RENAME: WidgetId = WidgetId::new("workbench.rename");

pub(super) enum Overlay {
    Chooser(Box<Chooser>),
    Export(Box<ExportDraft>),
    Report(Report),
    ReplacementReport { report: Report, scroll: Scroll },
    Recording,
    ProjectSettings(Box<ProjectSettingsDraft>),
    Preferences(Box<PreferencesModal>),
}

pub(super) struct ContextMenu {
    pub(super) state: MenuState,
    pub(super) items: Vec<MenuItem>,
    pub(super) picks: Vec<Pick>,
    pub(super) keep_open: bool,
}

#[derive(Default)]
pub(super) struct OverlayStack {
    pub(super) overlays: Vec<Overlay>,
    pub(super) context: Option<ContextMenu>,
    pub(super) rename: TextField,
    pub(super) suite_request: Option<devices::SuiteRequest>,
    pub(super) sample_request: Option<DeviceAssetImport>,
    pub(super) last_dir: Option<PathBuf>,
    pub(super) had_dialog: bool,
    pub(super) shown_modal: Option<(Dialog, usize)>,
}

impl Workbench {
    pub(super) fn push_chooser(&mut self, purpose: Purpose, dir: &Path, name: &str) {
        self.modals
            .overlays
            .push(Overlay::Chooser(Box::new(Chooser::new(purpose, dir, name))));
    }

    pub(super) fn begin_project_media(&mut self) {
        self.frame_state.touched += 1;
        if let Some(message) = menus::project_media_blocked(&self.studio) {
            self.feedback
                .note(message, Tone::Warning, self.frame_state.now);
            return;
        }
        let generation = self.studio.generation();
        let dir = start_directory(self.modals.last_dir.as_deref().or(self.studio.folder()));
        self.push_chooser(Purpose::ProjectMedia(generation), &dir, "");
    }

    pub(super) fn begin_export(&mut self) {
        let Some(folder) = self.studio.folder().map(Path::to_path_buf) else {
            return;
        };
        let project = self.studio.project();
        let rate = self.studio.audio().and_then(|status| status.rate);
        let end = export_end(project);
        let seconds = rate.and_then(|rate| {
            let map = project.tempo_map().at_rate(rate).ok()?;
            let frames = map.frame_at(end?);
            Some(frames as f64 / f64::from(rate))
        });
        let tempo = format_tempo(project.tempo_map().tempo_at(Tick(0)).bpm());
        let draft = ExportDraft::new(&folder, rate, seconds, end.is_none(), &tempo, project);
        self.modals.overlays.push(Overlay::Export(Box::new(draft)));
    }

    pub(super) fn open_context(&mut self, target: ContextTarget, at: Point) {
        let notes = matches!(target, ContextTarget::Clip(id)
            if note_clips::NoteClips::owns(self.studio.project(), id));
        let (items, picks) = menus::context_items(
            &self.studio,
            &self.registry,
            target,
            cfg!(target_os = "macos"),
            notes,
        );
        let state = MenuState {
            open: true,
            anchor: Rect::new(at.x, at.y, 0.0, 0.0),
            highlighted: None,
        };
        self.modals.context = Some(ContextMenu {
            state,
            items,
            picks,
            keep_open: false,
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn open_pin_menu(&mut self, action_id: String, anchor: Rect) {
        let items = vec![MenuItem {
            label: "Remove from top bar".to_owned(),
            shortcut: None,
            enabled: true,
            checked: None,
            separator_after: false,
        }];
        let picks = vec![Pick::Unpin(action_id)];
        self.modals.context = Some(ContextMenu {
            state: MenuState {
                open: true,
                anchor,
                highlighted: None,
            },
            items,
            picks,
            keep_open: false,
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn open_slot_menu(
        &mut self,
        grid: &launcher::Grid,
        (track, scene): (u64, u32),
        at: Point,
    ) {
        let Some(slot) = grid.slot(track, scene) else {
            return;
        };
        let occupied = self.studio.project().launcher_slots().contains_key(&slot);
        let selected = self.single_selected_clip();
        let item = |label: &str, enabled: bool| MenuItem {
            label: label.to_owned(),
            shortcut: None,
            enabled,
            checked: None,
            separator_after: false,
        };
        let items = vec![
            item("Copy selected clip here", selected.is_some()),
            item("Copy to arranger at the start marker", occupied),
            item("Clear slot", occupied),
        ];
        let picks = vec![
            Pick::Slot(launcher::SlotPick::CopyIn(
                slot,
                selected.unwrap_or(ClipId(0)),
            )),
            Pick::Slot(launcher::SlotPick::ToArranger(slot)),
            Pick::Slot(launcher::SlotPick::Clear(slot)),
        ];
        let state = MenuState {
            open: true,
            anchor: Rect::new(at.x, at.y, 0.0, 0.0),
            highlighted: None,
        };
        self.modals.context = Some(ContextMenu {
            state,
            items,
            picks,
            keep_open: false,
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn open_tool_menu(&mut self, anchor: Rect) {
        let mac = cfg!(target_os = "macos");
        let (items, picks) = menus::tool_items(&self.registry, self.shown_tools(), mac);
        self.modals.context = Some(ContextMenu {
            state: MenuState {
                open: true,
                anchor,
                highlighted: None,
            },
            items,
            picks,
            keep_open: true,
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn draw_rename(&mut self, ui: &mut Ui, output: &ArrangementOutput) {
        let Some(track) = self.studio.editor().renaming() else {
            self.modals.rename = TextField::default();
            return;
        };
        let row = self
            .studio
            .project()
            .tracks()
            .iter()
            .position(|candidate| candidate.id == track);
        let cell = row.and_then(|row| output.headers.iter().find(|(index, _)| *index == row));
        let Some((_, cell)) = cell else {
            return;
        };
        if !ui.has_focus(RENAME) && self.modals.rename.edit.text().is_empty() {
            let name = self
                .studio
                .project()
                .tracks()
                .get(row.unwrap_or_default())
                .map(|track| track.name.clone())
                .unwrap_or_default();
            self.modals.rename.edit.set_text(&name);
            self.modals.rename.edit.select_all();
            ui.focus(RENAME);
        }
        let reply = ui.text_field(RENAME, header_name_rect(*cell), &mut self.modals.rename);
        let text = self.modals.rename.edit.text().to_owned();
        if reply.submitted {
            ui.blur();
            self.finish_rename(Some(text));
        } else if reply.cancelled {
            ui.blur();
            self.finish_rename(None);
        } else if !reply.focused && !ui.has_focus(RENAME) && !text.is_empty() {
            self.finish_rename(Some(text));
        }
    }

    fn finish_rename(&mut self, name: Option<String>) {
        self.modals.rename = TextField::default();
        let applied = match name {
            Some(name) => self.commit_rename(name),
            None => {
                self.cancel_rename();
                Applied::default()
            }
        };
        self.after(applied);
    }

    pub(super) fn overlay_pass(
        &mut self,
        ui: &mut Ui,
        _area: Rect,
        layout: ShellLayout,
        events: &[Event],
        width: f64,
        reserved: bool,
    ) {
        self.context_pass(ui, width, layout);
        let page = layout.page;
        if let Some(question) = self.studio.question() {
            self.question_pass(ui, question);
        } else {
            self.dialog_pass(ui, events, reserved);
        }
        let open = self.dialog() != Dialog::None;
        if self.modals.had_dialog && !open {
            ui.blur();
        }
        self.modals.had_dialog = open;
        if self.input_gate.hovering > 0 && self.studio.is_open() {
            ui.drop_hint(page, "Drop audio files or a project folder");
        } else if self.input_gate.hovering > 0 {
            ui.drop_hint(page, "Create or open a project first");
        }
        ui.toasts_to(&mut self.feedback.toasts, page.right());
    }

    pub(super) fn peek_title(&self, card: &PeekCardState) -> String {
        let project = self.studio.project();
        match card.target {
            PeekTarget::Track(id) => project
                .tracks()
                .iter()
                .find(|track| track.id == TrackId(id))
                .map_or_else(
                    || format!("Track #{id}"),
                    |track| format!("Track · {}", super::names::track_name(&track.name)),
                ),
            PeekTarget::Clip(id) => {
                let clip_id = ClipId(id);
                if project.note_clip(clip_id).is_some() {
                    format!("Note Clip #{id}")
                } else if let Some(clip) = project.clips().get(&clip_id) {
                    project.assets().get(&clip.asset).map_or_else(
                        || format!("Clip #{id}"),
                        |asset| super::asset_name(&asset.rel_path),
                    )
                } else {
                    format!("Clip #{id}")
                }
            }
            PeekTarget::Device(id) => project
                .device(DeviceId(id))
                .map_or_else(|| format!("Device #{id}"), devices::device_name),
        }
    }

    pub(super) fn peek_summary(&self, card: &PeekCardState) -> String {
        let project = self.studio.project();
        match card.target {
            PeekTarget::Track(id) => project
                .tracks()
                .iter()
                .find(|track| track.id == TrackId(id))
                .map_or_else(
                    || "Track no longer exists in project.".to_owned(),
                    |track| {
                        format!(
                            "Gain {:.0}% · Pan {:+.2} · {} devices",
                            track.mix.gain * 100.0,
                            track.mix.pan,
                            track.devices.len()
                        )
                    },
                ),
            PeekTarget::Clip(id) => {
                let clip_id = ClipId(id);
                if let Some(clip) = project.note_clip(clip_id) {
                    format!(
                        "Notes · {} notes · start {} ticks · length {} ticks",
                        clip.notes().len(),
                        clip.start.0,
                        clip.length.0
                    )
                } else if let Some(clip) = project.clips().get(&clip_id) {
                    format!(
                        "Audio clip · start {} ticks · {} frames",
                        clip.start.0, clip.source_frames
                    )
                } else {
                    "Clip no longer exists in project.".to_owned()
                }
            }
            PeekTarget::Device(id) => project.device(DeviceId(id)).map_or_else(
                || "Device no longer exists in project.".to_owned(),
                |device| {
                    format!(
                        "{} · {} ({} parameters)",
                        devices::device_name(device),
                        device.kind.as_str(),
                        device.params.len()
                    )
                },
            ),
        }
    }

    fn context_pass(&mut self, ui: &mut Ui, width: f64, layout: ShellLayout) {
        let Some(mut menu) = self.modals.context.take() else {
            ui.menu(CONTEXT, &[], &mut MenuState::default());
            return;
        };
        let options = MenuOptions {
            keep_open: menu.keep_open,
        };
        let reply = ui.menu_with(CONTEXT, &menu.items, &mut menu.state, options);
        if let Some(chosen) = reply.chosen {
            match menu.picks.get(chosen) {
                Some(Pick::App(action)) => self.run_context_command(*action, width),
                Some(Pick::Rename(row)) => {
                    self.arrange(ArrangementAction::RenameTrack { track: *row }, width);
                }
                Some(Pick::DeleteTracks) => self.delete_menu_tracks(width),
                Some(Pick::Slot(slot)) => self.slot_pick(*slot),
                Some(Pick::ReplaceDevice(request)) => self.replace_device(request, layout),
                Some(Pick::Ask(target)) => self.open_ask(ask::Ask::ContextTarget(*target), None),
                Some(Pick::NoteClipAt { track, tick }) => {
                    let row = track.and_then(|row| self.studio.project().tracks().get(row));
                    let track = row.map(|found| found.id);
                    self.add_note_clip(track, *tick, width);
                }
                Some(Pick::ToolShown(tool)) => {
                    self.toggle_tool_shown(*tool);
                    let mac = cfg!(target_os = "macos");
                    menu.items = menus::tool_items(&self.registry, self.shown_tools(), mac).0;
                }
                Some(Pick::Unpin(action_id)) => {
                    self.unpin_top_bar_action(action_id);
                }
                None => {}
            }
            self.frame_state.touched += 1;
            if !menu.keep_open {
                return;
            }
        }
        if reply.dismissed {
            self.frame_state.touched += 1;
        }
        if !reply.dismissed && menu.state.open {
            self.modals.context = Some(menu);
        }
    }

    fn question_pass(&mut self, ui: &mut Ui, question: Question) {
        let Question::SaveChanges { then } = question;
        let (title, body) = match then {
            Intent::New => (
                "Save changes?",
                "The project has changes that are not saved. Save them before you start a new project?",
            ),
            Intent::Open => (
                "Save changes?",
                "The project has changes that are not saved. Save them before you open another project?",
            ),
            Intent::Close => (
                "Save changes?",
                "The project has changes that are not saved. Save them before Purloom closes?",
            ),
        };
        let buttons = [
            ConfirmButton {
                label: "Save",
                kind: ButtonKind::Primary,
            },
            ConfirmButton {
                label: "Don't save",
                kind: ButtonKind::Plain,
            },
            ConfirmButton {
                label: "Cancel",
                kind: ButtonKind::Plain,
            },
        ];
        let view = ConfirmView {
            title,
            body,
            buttons: &buttons,
            default: 0,
            cancel: 2,
        };
        let Some(chosen) = ui.confirm(QUESTION, &view) else {
            return;
        };
        let choice = match chosen {
            0 => Choice::Save,
            1 => Choice::Discard,
            _ => Choice::Cancel,
        };
        self.answer(choice);
    }

    fn dialog_pass(&mut self, ui: &mut Ui, events: &[Event], reserved: bool) {
        let Some(overlay) = self.modals.overlays.pop() else {
            return;
        };
        match overlay {
            Overlay::Chooser(mut chooser) => {
                let action = {
                    let (view, state) = chooser.parts();
                    ui.file_chooser(DIALOG, &view, state)
                };
                match action.map(|action| chooser.handle(action)) {
                    None | Some(Outcome::Stay) => {
                        self.modals.overlays.push(Overlay::Chooser(chooser));
                    }
                    Some(Outcome::Cancel(purpose)) => {
                        if matches!(purpose, Purpose::ProjectMedia(_)) {
                            self.feedback.note(
                                "Project media import cancelled.",
                                Tone::Info,
                                self.frame_state.now,
                            );
                        } else {
                            self.modals.suite_request = None;
                            self.modals.sample_request = None;
                        }
                        self.frame_state.touched += 1;
                    }
                    Some(Outcome::Done(chosen)) => {
                        self.frame_state.touched += 1;
                        let dir = chooser.directory().to_path_buf();
                        self.chosen(chosen, &dir);
                    }
                }
            }
            Overlay::Export(mut draft) => {
                let action = {
                    let (view, state) = draft.parts();
                    ui.export_dialog(DIALOG, &view, state)
                };
                self.export_action(action, draft);
            }
            Overlay::Recording => self.recording_prompt(ui),
            Overlay::ProjectSettings(draft) if reserved => {
                self.modals.overlays.push(Overlay::ProjectSettings(draft));
            }
            Overlay::ProjectSettings(draft) => self.project_settings_pass(ui, draft),
            Overlay::Preferences(modal) if reserved => {
                self.modals.overlays.push(Overlay::Preferences(modal));
            }
            Overlay::Preferences(modal) => self.preferences_pass(ui, modal, events),
            Overlay::ReplacementReport { report, mut scroll } => {
                if ui.device_replacement_report(
                    DEVICE_REPORT,
                    &report.title,
                    &report.lines.join("\n"),
                    &mut scroll,
                ) {
                    self.frame_state.touched += 1;
                } else {
                    self.modals
                        .overlays
                        .push(Overlay::ReplacementReport { report, scroll });
                }
            }
            Overlay::Report(report) => {
                let buttons = [ConfirmButton {
                    label: "OK",
                    kind: ButtonKind::Primary,
                }];
                let body = report.lines.join("\n");
                let view = ConfirmView {
                    title: &report.title,
                    body: &body,
                    buttons: &buttons,
                    default: 0,
                    cancel: 0,
                };
                if ui.confirm(DIALOG, &view).is_some() {
                    self.frame_state.touched += 1;
                } else {
                    self.modals.overlays.push(Overlay::Report(report));
                }
            }
        }
    }

    fn chosen(&mut self, chosen: Chosen, dir: &Path) {
        self.modals.last_dir = Some(dir.to_path_buf());
        match chosen {
            Chosen::NewProject(folder) => {
                self.remember(&folder);
                self.request(Request::New { folder });
            }
            Chosen::OpenProject(folder) => self.open_in_background(folder),
            Chosen::Files(files) => match self.modals.sample_request.take() {
                Some(token) => self.import_sample(token, files),
                None => {
                    self.request(Request::Import { files });
                }
            },
            Chosen::ProjectMedia { generation, files } => {
                let applied = self.studio.import_project_audio(generation, files);
                self.after(applied);
            }
            Chosen::Target(path) => {
                if let Some(Overlay::Export(draft)) = self.modals.overlays.last_mut() {
                    draft.set_path(&path);
                }
            }
            Chosen::SuiteTarget(path) => {
                if let Some(devices::SuiteRequest::Save(source)) = self.modals.suite_request.take()
                {
                    let applied = self.studio.save_suite(source, path);
                    self.after(applied);
                }
            }
            Chosen::SuiteFile(path) => {
                let target = match self.modals.suite_request.take() {
                    Some(devices::SuiteRequest::Nest(owner)) => {
                        Some(SuiteInsertTarget::Suite { owner })
                    }
                    Some(devices::SuiteRequest::Insert(track, position)) => {
                        Some(SuiteInsertTarget::Track { track, position })
                    }
                    _ => None,
                };
                if let Some(target) = target {
                    let applied = self.studio.insert_suite(target, path);
                    self.after(applied);
                }
            }
            Chosen::PresetTarget(path) => {
                if let Some(devices::SuiteRequest::SavePreset(track, device)) =
                    self.modals.suite_request.take()
                {
                    let name = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Preset")
                        .to_owned();
                    match self
                        .studio
                        .save_device_preset(track, device, &path, &name, Vec::new())
                    {
                        Ok(preset) => {
                            self.browser.refresh_library(&self.studio, &self.plugins);
                            self.feedback.note(
                                format!("Saved preset '{}'.", preset.name),
                                Tone::Info,
                                self.frame_state.now,
                            );
                        }
                        Err(err) => {
                            self.feedback.note(
                                display_text(&err.to_string()),
                                Tone::Warning,
                                self.frame_state.now,
                            );
                        }
                    }
                }
            }
            Chosen::PresetFile(path) => {
                if let Some(devices::SuiteRequest::LoadPreset(track, device)) =
                    self.modals.suite_request.take()
                {
                    match self.studio.load_device_preset(track, device, &path) {
                        Ok(preset) => {
                            self.feedback.note(
                                format!("Loaded preset '{}'.", preset.name),
                                Tone::Info,
                                self.frame_state.now,
                            );
                        }
                        Err(err) => {
                            self.feedback.note(
                                display_text(&err.to_string()),
                                Tone::Warning,
                                self.frame_state.now,
                            );
                        }
                    }
                }
            }
        }
    }

    fn export_action(&mut self, action: Option<ExportAction>, mut draft: Box<ExportDraft>) {
        match action {
            None => {}
            Some(ExportAction::Range(index)) => {
                draft.choose_range(index);
                self.frame_state.touched += 1;
            }
            Some(ExportAction::Rate(index)) => {
                draft.choose_rate(index);
                self.frame_state.touched += 1;
            }
            Some(ExportAction::Depth(index)) => {
                draft.choose_depth(index);
                self.frame_state.touched += 1;
            }
            Some(ExportAction::Dither(on)) => {
                draft.set_dither(on);
                self.frame_state.touched += 1;
            }
            Some(ExportAction::Browse) => {
                let path = draft.path();
                let dir = start_directory(path.parent().or(self.modals.last_dir.as_deref()));
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.modals.overlays.push(Overlay::Export(draft));
                self.push_chooser(Purpose::ExportTarget, &dir, &name);
                self.frame_state.touched += 1;
                return;
            }
            Some(ExportAction::Cancel) => {
                self.frame_state.touched += 1;
                return;
            }
            Some(ExportAction::Submit) => match draft.request(self.studio.project().loop_range()) {
                Ok(mut request) => {
                    let rewritten = request.output.extension().is_some_and(|extension| {
                        !extension.is_empty()
                            && !extension.eq_ignore_ascii_case("wav")
                            && request
                                .output
                                .as_os_str()
                                .as_encoded_bytes()
                                .ends_with(extension.as_encoded_bytes())
                    });
                    let applied = if rewritten {
                        request.output.set_extension("wav");
                        self.studio.start_new_export(request)
                    } else {
                        self.studio.start_export(request)
                    };
                    match applied.message {
                        None => {
                            if rewritten {
                                let message = "Only WAV export is available.";
                                self.feedback
                                    .note(message, Tone::Warning, self.frame_state.now);
                                self.feedback.toast(
                                    message,
                                    purloom_ui::ToastKind::Info,
                                    self.frame_state.now,
                                );
                            }
                            self.frame_state.touched += 1;
                            return;
                        }
                        Some(message)
                            if rewritten && message == crate::export::REWRITTEN_WAV_EXISTS =>
                        {
                            self.feedback
                                .note(message, Tone::Warning, self.frame_state.now);
                            draft.problem = Some(
                                "The .wav file already exists. Choose another name.".to_owned(),
                            );
                            self.frame_state.touched += 1;
                        }
                        Some(message) => draft.problem = Some(display_text(&message)),
                    }
                }
                Err(message) => draft.problem = Some(message),
            },
        }
        self.modals.overlays.push(Overlay::Export(draft));
    }
}
