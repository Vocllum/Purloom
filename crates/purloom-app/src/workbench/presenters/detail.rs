use purloom_core::ClipId;
use purloom_ui::theme::DOCK_TALL;
use purloom_ui::views::{
    dock_body, notes_layout, AutomationView, DevicesView, DockBody, DockView, GraphView, LaneLook,
    LayoutView, NotesTool, NotesToolSet, NotesView, PanelGrid, ShellLayout,
};
use purloom_ui::WidgetId;

use crate::timeline_map::meters_for_ui;
use crate::workbench::format::tool_id;
use crate::workbench::names::{self, track_color};
use crate::workbench::nav::Tab;
use crate::workbench::view::left_meter;
use crate::workbench::{audio, automation, devices, note_clips, notes, Workbench};

pub(in crate::workbench) struct DetailState {
    pub(in crate::workbench) devices: devices::Devices,
    pub(in crate::workbench) note_clips: note_clips::NoteClips,
    pub(in crate::workbench) note_editor: notes::NoteEditor,
    pub(in crate::workbench) pending_note_tool: Option<NotesTool>,
    pub(in crate::workbench) shown_note_tool: NotesTool,
    pub(in crate::workbench) notes_have_capture: bool,
    pub(in crate::workbench) audio: audio::AudioEditor,
    pub(in crate::workbench) notes_width: f64,
    pub(in crate::workbench) automation: automation::Automation,
    pub(in crate::workbench) automation_width: f64,
}

impl DetailState {
    pub(in crate::workbench) fn new() -> Self {
        Self {
            devices: devices::Devices::new(),
            note_clips: note_clips::NoteClips::default(),
            note_editor: notes::NoteEditor::new(),
            pending_note_tool: None,
            shown_note_tool: NotesTool::default(),
            notes_have_capture: false,
            audio: audio::AudioEditor::new(),
            notes_width: 0.0,
            automation: automation::Automation::new(),
            automation_width: 0.0,
        }
    }
}

pub(super) struct DeviceDock {
    pub(super) title: String,
    pub(super) color: purloom_gfx::Color,
    pub(super) rack: WidgetId,
    pub(super) shown: devices::Shown,
}

pub(super) struct AutomationDock {
    pub(super) title: String,
    pub(super) color: purloom_gfx::Color,
    pub(super) shown: automation::Shown,
    pub(super) meters: Vec<purloom_ui::timeline::MeterEntry>,
    pub(super) step: i64,
    pub(super) content: f64,
}

pub(super) struct NoteDock {
    pub(super) title: String,
    pub(super) color: purloom_gfx::Color,
    pub(super) looks: Vec<purloom_ui::views::NoteLook>,
    pub(super) clip: (i64, i64),
    pub(super) meters: Vec<purloom_ui::timeline::MeterEntry>,
    pub(super) step: i64,
    pub(super) playhead: Option<i64>,
    pub(super) hint: Option<&'static str>,
    pub(super) content: f64,
}

pub(super) struct PreparedDocks {
    pub(super) audio: Option<audio::AudioDock>,
    pub(super) note: Option<NoteDock>,
    pub(super) device: Option<DeviceDock>,
    pub(super) automation: Option<AutomationDock>,
}

impl Workbench {
    pub(in crate::workbench) fn note_env(&self) -> notes::Env {
        notes::Env {
            snap: self.studio.editor().snap,
            grid: self.view.grid,
            mac: cfg!(target_os = "macos"),
            width: self.detail.notes_width,
        }
    }

    pub(in crate::workbench) fn shown_tools(&self) -> NotesToolSet {
        let hidden = self.preferences().notes_tools_hidden().unwrap_or_default();
        NotesTool::ALL
            .into_iter()
            .fold(NotesToolSet::NONE, |shown, tool| {
                let hide = tool_id(tool).is_some_and(|id| hidden.iter().any(|found| found == id));
                shown.with(tool, !hide)
            })
    }

    pub(in crate::workbench) fn toggle_tool_shown(&mut self, tool: NotesTool) {
        let shown = self.shown_tools();
        let next = shown.with(tool, !shown.contains(tool));
        if next.count() == 0 {
            return;
        }
        let known = |id: &str| {
            NotesTool::ALL
                .into_iter()
                .any(|tool| tool_id(tool) == Some(id))
        };
        let unknown = self
            .preferences()
            .notes_tools_hidden()
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !known(id));
        let ids: Vec<String> = NotesTool::ALL
            .into_iter()
            .filter(|tool| !next.contains(*tool))
            .filter_map(tool_id)
            .map(str::to_owned)
            .chain(unknown)
            .collect();
        self.edit_preferences(|preferences| preferences.set_notes_tools_hidden(&ids));
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn automation_env(&self) -> automation::Env {
        automation::Env {
            snap: self.studio.editor().snap,
            grid: self.view.grid,
            width: self.detail.automation_width,
            content: automation::Automation::content(
                self.studio.project(),
                automation::Automation::far_tick(&self.studio, self.current_track()),
            ),
        }
    }

    pub(super) fn prepare_docks(
        &mut self,
        dock_clip: Option<ClipId>,
        layout: &ShellLayout,
        full: bool,
    ) -> PreparedDocks {
        let note = dock_clip
            .filter(|id| self.studio.project().note_clip(*id).is_some())
            .and_then(|id| self.note_dock(id, layout, full));
        let device = (self.nav.tab == Some(Tab::Devices)).then(|| self.device_dock());
        let automation =
            (self.nav.tab == Some(Tab::Automation)).then(|| self.automation_dock(layout, full));
        let audio = self.audio_dock(dock_clip, layout, full);
        PreparedDocks {
            audio,
            note,
            device,
            automation,
        }
    }

    pub(super) fn build_dock_view<'a>(
        &self,
        prepared: &'a PreparedDocks,
        audio_preview: &'a audio::Preview,
        tool_keys: &'a [Option<&'a str>],
        full: bool,
    ) -> Option<DockView<'a>> {
        match (&prepared.audio, &prepared.note) {
            (Some(data), _) => Some(DockView {
                title: &data.data.title,
                color: data.data.color,
                body: DockBody::Audio(data.view(audio_preview)),
                height: DOCK_TALL,
                expanded: full,
            }),
            (None, Some(data)) => Some(DockView {
                title: &data.title,
                color: data.color,
                body: DockBody::Notes(NotesView {
                    notes: &data.looks,
                    clip: data.clip,
                    viewport: self.detail.note_editor.viewport,
                    content_ticks: data.content,
                    meters: &data.meters,
                    grid_step: data.step,
                    playhead: data.playhead,
                    color: data.color,
                    hint: data.hint,
                    tools: self
                        .detail
                        .note_editor
                        .view_tools(self.studio.editor().snap.enabled, self.shown_tools()),
                    tool_keys,
                }),
                height: DOCK_TALL,
                expanded: full,
            }),
            (None, None) => prepared
                .device
                .as_ref()
                .map(|data| DockView {
                    title: &data.title,
                    color: data.color,
                    body: DockBody::Devices(DevicesView {
                        mode: data.shown.mode,
                        graph: data.shown.graph.as_ref().map(|model| GraphView {
                            nodes: &model.nodes,
                            wires: &model.wires,
                            inspector: &model.inspector,
                            catalogue: &model.catalogue,
                            assets: &model.assets,
                            epoch: model.epoch,
                        }),
                        layout: data.shown.layout.as_ref().map(|model| LayoutView {
                            slots: &model.slots,
                            spare: &model.spare,
                            has_panel: model.has_panel,
                            columns: model.columns,
                            editable: model.editable,
                        }),
                        grid: data.shown.grid.as_ref().map(|(columns, cells)| PanelGrid {
                            columns: *columns,
                            cells,
                        }),
                        can_edit: data.shown.can_edit,
                        color: data.color,
                        rack: data.rack,
                        chain: &data.shown.chain,
                        name: &data.shown.name,
                        enabled: data.shown.enabled,
                        position: data.shown.position,
                        controls: &data.shown.controls,
                        presets: &data.shown.presets,
                        empty: data.shown.empty.as_deref(),
                    }),
                    height: DOCK_TALL,
                    expanded: full,
                })
                .or_else(|| {
                    prepared.automation.as_ref().map(|data| DockView {
                        title: &data.title,
                        color: data.color,
                        body: DockBody::Automation(AutomationView {
                            targets: &data.shown.targets,
                            lane: data.shown.lane.then_some(LaneLook {
                                points: &data.shown.points,
                                base_unit: data.shown.base_unit,
                                base_text: &data.shown.base_text,
                                top: &data.shown.top,
                                bottom: &data.shown.bottom,
                            }),
                            viewport: self.detail.automation.viewport,
                            content_ticks: data.content,
                            meters: &data.meters,
                            grid_step: data.step,
                            playhead: self.playhead(),
                            color: data.color,
                        }),
                        height: DOCK_TALL,
                        expanded: full,
                    })
                }),
        }
    }

    fn device_dock(&mut self) -> DeviceDock {
        let track = self.current_track();
        let (title, color) = track
            .and_then(|id| {
                let found = self
                    .studio
                    .project()
                    .tracks()
                    .iter()
                    .find(|candidate| candidate.id == id)?;
                Some((
                    format!("Devices - {}", names::track_name(&found.name)),
                    track_color(id),
                ))
            })
            .unwrap_or_else(|| ("Devices".to_owned(), purloom_ui::theme::TRACK_MASTER));
        DeviceDock {
            title,
            color,
            rack: track.map_or(WidgetId::new("devices.empty-rack"), |track| {
                devices::rack_id(self.studio.generation(), track)
            }),
            shown: self.detail.devices.shown(&self.studio, track),
        }
    }

    fn automation_dock(&mut self, layout: &ShellLayout, full: bool) -> AutomationDock {
        let room = if full { layout.page } else { layout.dock };
        let canvas = purloom_ui::views::automation_layout(dock_body(room)).canvas;
        self.detail.automation_width = f64::from(canvas.width);
        let track = self.current_track();
        self.detail.automation.sync(&self.studio, track);
        let far = automation::Automation::far_tick(&self.studio, track);
        let project = self.studio.project();
        let content = automation::Automation::content(project, far);
        self.detail
            .automation
            .fit(content, self.detail.automation_width);
        let (title, color) = track
            .and_then(|id| {
                let found = project
                    .tracks()
                    .iter()
                    .find(|candidate| candidate.id == id)?;
                Some((
                    format!("Automation - {}", names::track_name(&found.name)),
                    track_color(id),
                ))
            })
            .unwrap_or_else(|| ("Automation".to_owned(), purloom_ui::theme::TRACK_MASTER));
        let meter = left_meter(project, self.detail.automation.viewport);
        let step = self.view.grid.effective(
            meter.beat().0,
            meter.bar().0,
            self.detail.automation.viewport.scale,
        );
        AutomationDock {
            title,
            color,
            shown: self.detail.automation.shown(&self.studio, track),
            meters: meters_for_ui(project.meter_map()),
            step,
            content,
        }
    }

    fn note_dock(&mut self, id: ClipId, layout: &ShellLayout, full: bool) -> Option<NoteDock> {
        let room = if full { layout.page } else { layout.dock };
        let grid = notes_layout(dock_body(room)).grid;
        self.detail.notes_width = f64::from(grid.width);
        let project = self.studio.project();
        self.detail.note_editor.open(project, id);
        self.detail
            .note_editor
            .fit(project, self.detail.notes_width);
        if let Some(key) = self.detail.note_editor.take_center() {
            let offset = f32::from(127 - key) * purloom_ui::views::KEY_ROW - grid.height / 2.0;
            self.shell.notes.scroll.offset = offset.max(0.0);
        }
        let env = self.note_env();
        let project = self.studio.project();
        let clip = project.note_clip(id)?;
        let track = project
            .tracks()
            .iter()
            .find(|found| found.id == clip.track)?;
        let name = names::track_name(&track.name);
        Some(NoteDock {
            title: format!("Notes - {name}"),
            color: track_color(track.id),
            looks: self.detail.note_editor.looks(clip),
            clip: (clip.start.0, clip.start.0.saturating_add(clip.length.0)),
            meters: meters_for_ui(project.meter_map()),
            step: self.detail.note_editor.step(project, &env, clip.start.0),
            playhead: self.playhead(),
            hint: notes::NoteEditor::hint(project, clip),
            content: self.detail.note_editor.content(project),
        })
    }
}
