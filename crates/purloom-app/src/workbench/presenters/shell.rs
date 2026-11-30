use std::path::Path;

use purloom_core::{ClipId, Tick, TrackId};
use purloom_gfx::{Color, Command as GfxCommand, Rect};
use purloom_ui::backdrop::draw_shell_backdrop;
use purloom_ui::icons::draw_icon;
use purloom_ui::layout::{inset, split_left, split_right, split_top};
use purloom_ui::paint::{frosted_surface, tactile_pill};
use purloom_ui::theme::{
    ControlCraft, Theme, ISLAND_RADIUS, RADIUS_CONTROL, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3,
    TEXT_10, TEXT_11, TEXT_12, TEXT_13, TEXT_18,
};
use purloom_ui::views::{
    ArrangementAction, ArrangementOutput, ArrangementState, ArrangementView, AudioClipAction,
    AudioState, AutomationAction, AutomationState, BrowserState, BrowserView, ChainOwner,
    ChannelStripView, ChromeAction, CrumbView, CueStripView, CurvedAutomationAction, DeviceAction,
    DeviceCardView, DeviceChooserAction, DeviceChooserEntry, DeviceMode, DeviceRackAction,
    DockAction, DockedArrangementAction, DockedClipView, DockedLauncherAction, DockedTrackView,
    EngineInfoView, FooterAction, FooterExtensionSlot, FooterPanelToggles, FooterView, GraphAction,
    InspectorPanelAction, LauncherDockMode, MasterStripView, MeterTelemetry, MixerConsoleAction,
    ModSourceSlot, NavAction, NotesOutput, NotesState, NotesTool, PageCrumb, PaneHeader, PaneHost,
    PaneId, PaneKind, PeekCardState, PianoRollAction, PinButton, PinGlyph, PreferencesTab,
    SceneColumn, ShellAction, ShellChrome, ShellLayout, StartAction, StripView, SurfaceAction,
    Tone, WarpMarker,
};
use purloom_ui::{Align, ButtonKind, Icon, MenuState, Modifiers, Ui, WidgetId};

use super::arrange::{
    build_docked_clips, build_docked_tracks, build_scene_columns, track_color_label,
};
use super::devices::{build_device_cards, build_graph, build_surface, OwnedGraph, OwnedSurface};
use super::editors::{build_piano_data, build_stacked_lanes, to_ui_stretch};
use super::editors::{
    OwnedAudioDetail, OwnedPianoData, OwnedProposalSummary, OwnedStackedLane, PreparedDocks,
    ProposalUiAction,
};
use super::mixer::build_mixer_strips;
use crate::editor::{ActionHandlerKind, ActionId, AppAction, WorkbenchAction};
use crate::studio::{Jobs, RecordingActivity};
use crate::workbench::extension_host::{ExtensionHost, ExtensionPaneRender};
use crate::workbench::format::{folder_name, format_khz, visible_note};
use crate::workbench::names::{self, asset_name, display_text};
use crate::workbench::nav::{Tab, WorkspaceState};
use crate::workbench::{audio, menus, notes, record, Workbench};

pub(super) const WORKBENCH_ROOT: WidgetId = WidgetId::new("workbench");
pub(super) const SWITCHER_ROOT: WidgetId = WORKBENCH_ROOT.child(1);
pub(super) const DETAIL_BAR_ROOT: WidgetId = WORKBENCH_ROOT.child(2);
pub(super) const INSPECTOR_ROOT: WidgetId = WORKBENCH_ROOT.child(3);
pub(super) const START_ROOT: WidgetId = WORKBENCH_ROOT.child(5);
pub(super) const LAUNCHER_FULL_ROOT: WidgetId = WORKBENCH_ROOT.child(6);
pub(super) const PROPOSAL_BAR_ROOT: WidgetId = WORKBENCH_ROOT.child(7);
pub(super) const PROPOSAL_PANE_ROOT: WidgetId = WORKBENCH_ROOT.child(8);
pub(super) const EXTENSION_PANE_ROOT: WidgetId = WORKBENCH_ROOT.child(9);

pub(super) const SWITCHER_HEIGHT: f32 = 28.0;
pub(super) const DETAIL_BAR_HEIGHT: f32 = 24.0;
pub(super) struct InspectorSnapshot {
    heading: String,
    subtitle: String,
    lines: Vec<(String, String)>,
    track: Option<(usize, TrackId, bool, bool, bool)>,
}

fn build_inspector_snapshot(workbench: &Workbench, open: bool) -> InspectorSnapshot {
    if !open {
        return InspectorSnapshot {
            heading: "Inspector".to_owned(),
            subtitle: "No project open".to_owned(),
            lines: Vec::new(),
            track: None,
        };
    }
    let project = workbench.studio.project();
    let armed = workbench.studio.armed_midi_track();
    if let Some(clip_id) = workbench.single_selected_clip() {
        if let Some(clip) = project.note_clip(clip_id) {
            return InspectorSnapshot {
                heading: format!("Note Clip #{}", clip_id.0),
                subtitle: format!("{} notes", clip.notes().len()),
                lines: vec![
                    ("Start".to_owned(), format!("{} ticks", clip.start.0)),
                    ("Length".to_owned(), format!("{} ticks", clip.length.0)),
                ],
                track: None,
            };
        }
        if let Some(clip) = project.clips().get(&clip_id) {
            let name = project.assets().get(&clip.asset).map_or_else(
                || format!("Clip #{}", clip_id.0),
                |a| asset_name(&a.rel_path),
            );
            return InspectorSnapshot {
                heading: name,
                subtitle: "Audio Clip".to_owned(),
                lines: vec![
                    ("Start".to_owned(), format!("{} ticks", clip.start.0)),
                    ("Frames".to_owned(), format!("{}", clip.source_frames)),
                ],
                track: None,
            };
        }
    }
    if let Some(track_id) = workbench.current_track() {
        if let Some((row, track)) = project
            .tracks()
            .iter()
            .enumerate()
            .find(|(_, t)| t.id == track_id)
        {
            return InspectorSnapshot {
                heading: names::track_name(&track.name),
                subtitle: if notes::has_instrument(project, track.id) {
                    "Instrument Track".to_owned()
                } else {
                    "Audio Track".to_owned()
                },
                lines: vec![
                    ("Gain".to_owned(), format!("{:.0}%", track.mix.gain * 100.0)),
                    ("Pan".to_owned(), format!("{:+.2}", track.mix.pan)),
                    ("Devices".to_owned(), format!("{}", track.devices.len())),
                    ("Color".to_owned(), track_color_label(track.id).to_owned()),
                ],
                track: Some((
                    row,
                    track.id,
                    track.mix.mute,
                    track.mix.solo,
                    armed == Some(track.id),
                )),
            };
        }
    }
    InspectorSnapshot {
        heading: folder_name(workbench.studio.folder().unwrap_or(Path::new(""))),
        subtitle: format!("{} tracks", project.tracks().len()),
        lines: vec![
            (
                "Audio Clips".to_owned(),
                format!("{}", project.clips().len()),
            ),
            (
                "Note Clips".to_owned(),
                format!("{}", project.note_clips().len()),
            ),
        ],
        track: None,
    }
}

#[derive(Default)]
pub(super) struct FrameActions {
    pub(super) docked_arrangement: Vec<DockedArrangementAction>,
    pub(super) docked_launcher: Vec<DockedLauncherAction>,
    pub(super) mixer_console: Vec<MixerConsoleAction>,
    pub(super) device_rack: Vec<DeviceRackAction>,
    pub(super) device_chooser: Option<DeviceChooserAction>,
    pub(super) graph: Vec<GraphAction>,
    pub(super) surface: Vec<SurfaceAction>,
    pub(super) piano_roll: Vec<PianoRollAction>,
    pub(super) stacked_automation: Vec<CurvedAutomationAction>,
    pub(super) base_automation: Vec<AutomationAction>,
    pub(super) device_actions: Vec<DeviceAction>,
    pub(super) audio_clip: Vec<AudioClipAction>,
    pub(super) shell_actions: Vec<ShellAction>,
    pub(super) proposals: Vec<ProposalUiAction>,
    pub(super) extension_actions: Vec<String>,
    pub(super) open_preferences: bool,
    pub(super) toggle_launcher_dock: bool,
    pub(super) select_device_mode: Option<DeviceMode>,
    pub(super) expand_detail: bool,
    pub(super) arrangement_output: Option<ArrangementOutput>,
    pub(super) notes_output: Option<NotesOutput>,
    pub(super) hovered_note_tool: Option<NotesTool>,
}

pub(super) struct WorkbenchPaneHost<'a> {
    open: bool,
    pub(super) dock_clip: Option<ClipId>,
    pub(super) active_tab: Option<Tab>,
    pub(super) device_mode: DeviceMode,
    pub(super) full: bool,
    primary_key: &'static str,
    opening: Option<&'a str>,
    pub(super) arrangement_view: &'a ArrangementView,
    pub(super) tracks: &'a [DockedTrackView],
    pub(super) clips: &'a [DockedClipView],
    pub(super) scenes: &'a [SceneColumn],
    pub(super) launcher_hint: Option<&'a str>,
    pub(super) mixer_strips: &'a [ChannelStripView],
    pub(super) cue_strip: &'a CueStripView,
    pub(super) master_strip: &'a MasterStripView,
    pub(super) prepared_docks: &'a PreparedDocks,
    pub(super) audio_preview: &'a audio::Preview,
    pub(super) audio_detail: Option<&'a OwnedAudioDetail>,
    pub(super) tool_keys: &'a [Option<&'a str>],
    pub(super) device_cards: &'a [DeviceCardView],
    pub(super) device_modulators: &'a [ModSourceSlot],
    pub(super) device_owner: ChainOwner,
    pub(super) device_epoch: u64,
    pub(super) device_chooser_entries: &'a [DeviceChooserEntry<'a>],
    pub(super) graph: Option<&'a OwnedGraph>,
    pub(super) surface: &'a OwnedSurface,
    pub(super) piano_data: Option<&'a OwnedPianoData>,
    pub(super) stacked_lanes: &'a [OwnedStackedLane],
    pub(super) pending_proposals: &'a [OwnedProposalSummary],
    extension_host: &'a ExtensionHost,
    pub(super) inspector: &'a InspectorSnapshot,
    pub(super) inspector_data: Option<&'a record::InspectorData>,
    pub(super) inspector_device_menu: &'a mut MenuState,
    pub(super) inspector_channels_menu: &'a mut MenuState,
    pub(super) browser_view: BrowserView<'a>,
    pub(super) browser_state: &'a mut BrowserState,
    peeks_meta: &'a [(u64, String, String)],
    hovered_note_tool_title: Option<String>,
    pub(super) note_tools: purloom_ui::views::NotesTools,
    pub(super) note_viewport: purloom_ui::timeline::Viewport,
    pub(super) auto_viewport: purloom_ui::timeline::Viewport,
    pub(super) arrangement_state: &'a mut ArrangementState,
    pub(super) workspace: &'a mut WorkspaceState,
    pub(super) notes_state: &'a mut NotesState,
    pub(super) audio_state: &'a mut AudioState,
    pub(super) automation_state: &'a mut AutomationState,
    pub(super) actions: FrameActions,
}

fn presenter_pill_ink(theme: &Theme, active: bool) -> Color {
    let p = &theme.palette;
    if active {
        match theme.craft {
            ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => p.text_on_primary,
            ControlCraft::SeaGlass => p.accent_primary,
            ControlCraft::MoonlitGlass | ControlCraft::AnodizedAluminum => p.text_primary,
        }
    } else {
        p.text_secondary
    }
}

fn draw_chrome_pill(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    icon: Option<Icon>,
    label: &str,
    active: bool,
) -> purloom_ui::Interaction {
    let hit = ui.interact(id, rect);
    let hover = if hit.hovered || hit.active { 1.0 } else { 0.0 };
    let theme = ui.theme().clone();
    let p = theme.palette;
    let face = inset(rect, 0.0, 1.0);
    if active {
        tactile_pill(ui.scene(), face, 7.0, true, hover, &theme);
    } else if hover > 0.0 {
        ui.scene().push(GfxCommand::Rect {
            rect: face,
            radius: theme.radius(7.0),
            color: if hit.active {
                p.surface_active
            } else {
                p.surface_hover
            },
        });
    }
    let ink = presenter_pill_ink(&theme, active);
    if let Some(icon) = icon {
        let inner = inset(face, 6.0, 0.0);
        let side = 11.0_f32.min(inner.height - 4.0);
        let box_r = Rect::new(inner.x, (inner.center().y - side * 0.5).round(), side, side);
        draw_icon(ui.scene(), icon, box_r, ink);
        let (_, text_r) = split_left(inner, side + 4.0);
        ui.label(text_r, label, TEXT_11.medium(), ink, Align::Start);
    } else {
        ui.label(
            inset(face, 5.0, 0.0),
            label,
            TEXT_11.medium(),
            ink,
            Align::Center,
        );
    }
    hit
}

impl WorkbenchPaneHost<'_> {
    fn draw_page_switcher(&mut self, ui: &mut Ui, rect: Rect, active_crumb: &PageCrumb) {
        let theme = ui.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let sep_pad = SPACE_2.min(rect.width * 0.1);
        ui.scene().push(GfxCommand::Rect {
            rect: Rect::new(
                rect.x + sep_pad,
                rect.bottom() - 1.0,
                (rect.width - sep_pad * 2.0).max(0.0),
                1.0,
            ),
            radius: 0.0,
            color: p.border_subtle.with_alpha(if dark { 0.40 } else { 0.55 }),
        });
        let inner = inset(rect, SPACE_2, 2.0);
        let mut cursor = inner;
        let pages = [
            (
                0usize,
                "Arrange",
                72.0_f32,
                matches!(
                    active_crumb,
                    PageCrumb::Arrangement | PageCrumb::ContainerClip(_)
                ),
                "Arrangement + Docked Clip Launcher",
            ),
            (
                1usize,
                "Mixer",
                62.0_f32,
                matches!(active_crumb, PageCrumb::Mixer),
                "Mixer Console",
            ),
            (
                2usize,
                "Launcher",
                80.0_f32,
                matches!(active_crumb, PageCrumb::LauncherFull),
                "Full-Page Scene = Column Clip Launcher",
            ),
        ];
        // Subtle segmented group backdrop for Arrange / Mixer / Launcher.
        let group_w = (72.0 + 62.0 + 80.0 + SPACE_1 * 2.0 + 4.0).min(cursor.width);
        if group_w >= 80.0 {
            ui.scene().push(GfxCommand::Rect {
                rect: Rect::new(cursor.x - 2.0, cursor.y, group_w, cursor.height),
                radius: theme.radius(8.0),
                color: p.shell_inset.with_alpha(if dark { 0.72 } else { 0.65 }),
            });
        }
        for (idx, label, width_wanted, active, tip) in pages {
            let w = width_wanted.min(cursor.width);
            if w < 24.0 {
                break;
            }
            let (slot, rest) = split_left(cursor, w);
            let reply = draw_chrome_pill(
                ui,
                SWITCHER_ROOT.child(10 + idx as u64),
                slot,
                None,
                label,
                active,
            );
            if reply.hovered {
                ui.hint(tip);
            }
            if reply.clicked {
                self.actions.shell_actions.push(ShellAction::Pages(
                    purloom_ui::views::PagesAction::Page(idx),
                ));
            }
            let (_, after) = split_left(rest, SPACE_1);
            cursor = after;
        }
        if matches!(
            active_crumb,
            PageCrumb::Arrangement | PageCrumb::ContainerClip(_)
        ) && cursor.width >= 96.0
        {
            let (_, after_sep) = split_left(cursor, SPACE_1);
            cursor = after_sep;
            let dock_on = self.arrangement_state.launcher().mode != LauncherDockMode::Hidden;
            let (slot, rest) = split_left(cursor, 92.0);
            let reply = draw_chrome_pill(
                ui,
                SWITCHER_ROOT.child(30),
                slot,
                Some(Icon::Grid),
                "Clips Dock",
                dock_on,
            );
            if reply.hovered {
                ui.hint("Toggle Docked Scene = Column Clip Launcher beside Arranger");
            }
            if reply.clicked {
                self.actions.toggle_launcher_dock = true;
            }
            let (_, after) = split_left(rest, SPACE_2);
            cursor = after;
        }

        // Right-aligned Detail tabs + Preferences button
        let mut right = cursor;
        if right.width >= 68.0 {
            let (slot, rest) = split_right(right, 64.0);
            let reply = draw_chrome_pill(
                ui,
                SWITCHER_ROOT.child(40),
                slot,
                Some(Icon::Settings),
                "Prefs",
                false,
            );
            if reply.hovered {
                ui.hint("Open Preferences & Themes");
            }
            if reply.clicked {
                self.actions.open_preferences = true;
            }
            right = Rect::new(rest.x, rest.y, (rest.width - SPACE_2).max(0.0), rest.height);
        }
        let details = [
            (
                2usize,
                Icon::Automation,
                "Auto",
                64.0_f32,
                self.active_tab == Some(Tab::Automation),
                "Toggle Stacked Curved Automation Editor",
            ),
            (
                1usize,
                Icon::Sliders,
                "Devices",
                80.0_f32,
                self.active_tab == Some(Tab::Devices),
                "Toggle Device Rack / Modular Graph / Surface Designer",
            ),
            (
                0usize,
                Icon::Piano,
                "Clip",
                60.0_f32,
                self.active_tab == Some(Tab::Clip),
                "Toggle Piano Roll / Audio Clip Editor",
            ),
        ];
        for (idx, icon, label, w, active, tip) in details {
            if right.width < w {
                break;
            }
            let (slot, rest) = split_right(right, w);
            let reply = draw_chrome_pill(
                ui,
                SWITCHER_ROOT.child(50 + idx as u64),
                slot,
                Some(icon),
                label,
                active,
            );
            if reply.hovered {
                ui.hint(tip);
            }
            if reply.clicked {
                self.actions.shell_actions.push(ShellAction::Pages(
                    purloom_ui::views::PagesAction::Detail(idx),
                ));
            }
            right = Rect::new(rest.x, rest.y, (rest.width - SPACE_1).max(0.0), rest.height);
        }
    }

    fn draw_start_screen(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = ui.theme().clone();
        let p = theme.palette;
        let time_sec = ui.frame_time();
        let reduced_motion = ui.reduced_motion();
        let reduced_transparency = ui.reduced_transparency();
        draw_shell_backdrop(ui.scene(), rect, &theme, time_sec, reduced_motion, false);
        let card_w = 440.0_f32.min((rect.width - 32.0).max(160.0));
        let card_h = 196.0_f32.min((rect.height - 32.0).max(120.0));
        let card = Rect::new(
            (rect.center().x - card_w * 0.5).round(),
            (rect.center().y - card_h * 0.5).round(),
            card_w,
            card_h,
        );
        frosted_surface(
            ui.scene(),
            card,
            ISLAND_RADIUS,
            &theme,
            reduced_transparency,
        );
        let inner = inset(card, SPACE_3 + 4.0, SPACE_3 + 4.0);
        let (title_r, rest) = split_top(inner, 32.0);
        ui.label(
            title_r,
            "Purloom Studio",
            TEXT_18.medium(),
            p.text_primary,
            Align::Center,
        );
        let subtitle = self.opening.map_or_else(
            || {
                format!(
                    "Create or open a project ({}+N / {}+O)",
                    self.primary_key, self.primary_key
                )
            },
            |name| format!("Opening {name}..."),
        );
        let (sub_r, rest) = split_top(rest, 28.0);
        ui.label(sub_r, &subtitle, TEXT_12, p.text_secondary, Align::Center);
        let btn_y = (rest.center().y - 16.0).round();
        let btn_w = 144.0;
        let total_w = btn_w * 2.0 + SPACE_2;
        let x0 = (rest.center().x - total_w * 0.5).round();
        let new_r = Rect::new(x0, btn_y, btn_w, 34.0);
        let open_r = Rect::new(x0 + btn_w + SPACE_2, btn_y, btn_w, 34.0);
        if ui
            .action_button(
                START_ROOT.child(1),
                new_r,
                "New Project",
                ButtonKind::Primary,
                self.opening.is_none(),
            )
            .clicked
        {
            self.actions
                .shell_actions
                .push(ShellAction::Start(StartAction::New));
        }
        if ui
            .action_button(
                START_ROOT.child(2),
                open_r,
                "Open Project",
                ButtonKind::Plain,
                self.opening.is_none(),
            )
            .clicked
        {
            self.actions
                .shell_actions
                .push(ShellAction::Start(StartAction::Open));
        }
    }

    fn draw_extension_pane(&mut self, ui: &mut Ui, ext_pane_id: u32, rect: Rect) {
        let Some(render): Option<ExtensionPaneRender> =
            self.extension_host.render_pane_summary(ext_pane_id)
        else {
            return;
        };
        let p = ui.theme().palette;
        ui.scene().push(GfxCommand::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        let mut inner = inset(rect, SPACE_2, SPACE_2);
        let (title_r, rest) = split_top(inner, 20.0);
        inner = rest;
        ui.label(
            title_r,
            &render.title,
            TEXT_12.medium(),
            p.text_primary,
            Align::Start,
        );
        if !render.subtitle.is_empty() {
            let (sub_r, rest) = split_top(inner, 16.0);
            inner = rest;
            ui.label(
                sub_r,
                &render.subtitle,
                TEXT_11,
                p.text_secondary,
                Align::Start,
            );
        }
        for line in &render.lines {
            let (line_r, rest) = split_top(inner, 16.0);
            inner = rest;
            ui.label(line_r, line, TEXT_11, p.text_primary, Align::Start);
        }
        if let (Some(action_id), Some(action_label)) =
            (render.action_id.as_deref(), render.action_label.as_deref())
        {
            let (btn_r, _) = split_top(inner, 24.0);
            let (btn_r, _) = split_left(btn_r, 140.0_f32.min(btn_r.width));
            if ui
                .action_button(
                    EXTENSION_PANE_ROOT.child(u64::from(ext_pane_id) + 1),
                    btn_r,
                    action_label,
                    ButtonKind::Primary,
                    true,
                )
                .clicked
            {
                self.actions.extension_actions.push(action_id.to_owned());
            }
        }
    }

    fn draw_detail_editor(&mut self, ui: &mut Ui, rect: Rect) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let theme = ui.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let show_bar = self.full || self.active_tab == Some(Tab::Devices);
        let body = if show_bar {
            let (bar, body) = split_top(rect, DETAIL_BAR_HEIGHT);
            let sep_pad = SPACE_2.min(bar.width * 0.1);
            ui.scene().push(GfxCommand::Rect {
                rect: Rect::new(
                    bar.x + sep_pad,
                    bar.bottom() - 1.0,
                    (bar.width - sep_pad * 2.0).max(0.0),
                    1.0,
                ),
                radius: 0.0,
                color: p.border_subtle.with_alpha(if dark { 0.42 } else { 0.55 }),
            });
            let inner = inset(bar, SPACE_2, 2.0);
            let left_bar = if self.full {
                let (expand_slot, rest) = split_right(inner, 64.0);
                let expand_reply = draw_chrome_pill(
                    ui,
                    DETAIL_BAR_ROOT.child(1),
                    expand_slot,
                    Some(Icon::Collapse),
                    "Dock",
                    false,
                );
                if expand_reply.hovered {
                    ui.hint("Dock detail editor");
                }
                if expand_reply.clicked {
                    self.actions.expand_detail = true;
                }
                rest
            } else {
                inner
            };

            if self.active_tab == Some(Tab::Devices) {
                let mut cursor = left_bar;
                let modes = [
                    (
                        DeviceMode::Panel,
                        Icon::Sliders,
                        "Rack",
                        "Horizontal Device Rack",
                    ),
                    (
                        DeviceMode::Graph,
                        Icon::GraphNodes,
                        "Graph",
                        "Modular Signal Graph Editor",
                    ),
                    (
                        DeviceMode::Layout,
                        Icon::Grid,
                        "Surface",
                        "Declarative Surface Designer",
                    ),
                ];
                for (idx, (mode, icon, label, tip)) in modes.into_iter().enumerate() {
                    let w = 72.0_f32.min(cursor.width);
                    if w < 24.0 {
                        break;
                    }
                    let (slot, rest) = split_left(cursor, w);
                    let reply = draw_chrome_pill(
                        ui,
                        DETAIL_BAR_ROOT.child(10 + idx as u64),
                        slot,
                        Some(icon),
                        label,
                        self.device_mode == mode,
                    );
                    if reply.hovered {
                        ui.hint(tip);
                    }
                    if reply.clicked {
                        self.actions.select_device_mode = Some(mode);
                    }
                    let (_, after) = split_left(rest, SPACE_1);
                    cursor = after;
                }
                if !self.device_cards.is_empty() {
                    let (_, after_gap) = split_left(cursor, SPACE_2);
                    cursor = after_gap;
                    let selected_card = self.device_cards.iter().find(|c| c.selected);
                    let enabled = selected_card.is_some_and(|c| c.enabled);
                    let has_presets = selected_card.is_some_and(|c| !c.presets.is_empty());
                    let is_suite = selected_card.is_some_and(|c| c.can_edit);
                    struct DeviceBarButton {
                        label: &'static str,
                        icon: Option<Icon>,
                        width: f32,
                        kind: ButtonKind,
                        active: bool,
                        action: DeviceAction,
                    }
                    let buttons = [
                        DeviceBarButton {
                            label: "Bypass",
                            icon: None,
                            width: 58.0,
                            kind: if enabled {
                                ButtonKind::Plain
                            } else {
                                ButtonKind::Selected
                            },
                            active: true,
                            action: DeviceAction::Bypass,
                        },
                        DeviceBarButton {
                            label: "",
                            icon: Some(Icon::ChevronLeft),
                            width: 26.0,
                            kind: ButtonKind::Plain,
                            active: true,
                            action: DeviceAction::MoveLeft,
                        },
                        DeviceBarButton {
                            label: "",
                            icon: Some(Icon::ChevronRight),
                            width: 26.0,
                            kind: ButtonKind::Plain,
                            active: true,
                            action: DeviceAction::MoveRight,
                        },
                        DeviceBarButton {
                            label: "Duplicate",
                            icon: None,
                            width: 74.0,
                            kind: ButtonKind::Plain,
                            active: true,
                            action: DeviceAction::Duplicate,
                        },
                        DeviceBarButton {
                            label: "Save Suite",
                            icon: None,
                            width: 82.0,
                            kind: ButtonKind::Plain,
                            active: is_suite,
                            action: DeviceAction::SaveSuite,
                        },
                        DeviceBarButton {
                            label: "Remove",
                            icon: None,
                            width: 66.0,
                            kind: ButtonKind::Plain,
                            active: true,
                            action: DeviceAction::Remove,
                        },
                        DeviceBarButton {
                            label: "Preset",
                            icon: None,
                            width: 58.0,
                            kind: ButtonKind::Plain,
                            active: has_presets,
                            action: DeviceAction::Preset(0),
                        },
                    ];
                    for (idx, btn) in buttons.into_iter().enumerate() {
                        if cursor.width < btn.width {
                            break;
                        }
                        let (slot, rest) = split_left(cursor, btn.width);
                        let reply = if let Some(ic) = btn.icon {
                            ui.icon_button(DETAIL_BAR_ROOT.child(20 + idx as u64), slot, ic)
                        } else {
                            ui.action_button(
                                DETAIL_BAR_ROOT.child(20 + idx as u64),
                                slot,
                                btn.label,
                                btn.kind,
                                btn.active,
                            )
                        };
                        if reply.clicked && btn.active {
                            self.actions.device_actions.push(btn.action);
                        }
                        let (_, after) = split_left(rest, SPACE_1);
                        cursor = after;
                    }
                }
            } else {
                let label = match self.active_tab {
                    Some(Tab::Clip) if self.prepared_docks.note.is_some() => "Piano Roll",
                    Some(Tab::Clip) if self.prepared_docks.audio.is_some() => "Audio Clip Editor",
                    Some(Tab::Automation) => "Automation",
                    _ => "Detail",
                };
                ui.label(
                    left_bar,
                    label,
                    TEXT_12.medium(),
                    p.text_primary,
                    Align::Start,
                );
            }
            body
        } else {
            rect
        };

        match self.active_tab {
            Some(Tab::Clip) => {
                super::editors::draw_clip_detail(self, ui, body);
            }
            Some(Tab::Devices) => super::devices::draw_devices_detail(self, ui, body),
            Some(Tab::Automation) => {
                super::editors::draw_automation_detail(self, ui, body);
            }
            None => {}
        }
    }
    fn draw_inspector_pane(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = ui.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let inner = inset(rect, SPACE_2, SPACE_2);
        let (header_card, mut rest) = split_top(inner, 40.0);
        let card_r = theme.radius(RADIUS_PANEL);
        ui.scene().push(GfxCommand::Rect {
            rect: header_card,
            radius: card_r,
            color: p.surface_canvas,
        });
        ui.scene().push(GfxCommand::Outline {
            rect: header_card,
            radius: card_r,
            width: 1.0,
            color: p.border_subtle.with_alpha(if dark { 0.48 } else { 0.65 }),
        });
        let card_inner = inset(header_card, SPACE_2, 2.0);
        let (title_r, sub_r) = split_top(card_inner, 20.0);
        ui.label(
            title_r,
            &self.inspector.heading,
            TEXT_13.medium(),
            p.text_primary,
            Align::Start,
        );
        ui.label(
            sub_r,
            &self.inspector.subtitle,
            TEXT_11,
            p.text_muted,
            Align::Start,
        );
        let (_, next) = split_top(rest, SPACE_2);
        rest = next;
        for (idx, (key, val)) in self.inspector.lines.iter().enumerate() {
            if rest.height < 20.0 {
                break;
            }
            let (row, rem) = split_top(rest, 20.0);
            if idx % 2 == 0 {
                ui.scene().push(GfxCommand::Rect {
                    rect: row,
                    radius: theme.radius(RADIUS_CONTROL),
                    color: p.surface_canvas.with_alpha(if dark { 0.55 } else { 0.65 }),
                });
            }
            let row_inner = inset(row, SPACE_1 + 2.0, 0.0);
            let (k_r, v_r) = split_left(row_inner, (row_inner.width * 0.48).floor());
            ui.label(k_r, key, TEXT_11, p.text_muted, Align::Start);
            ui.label(
                v_r,
                val,
                TEXT_11.mono().tabular(),
                p.text_primary,
                Align::End,
            );
            rest = rem;
        }
        if let Some((row, _track_id, mute, solo, arm)) = self.inspector.track {
            let (_, rem) = split_top(rest, SPACE_2);
            if rem.height >= 26.0 {
                let (btn_row, after_btns) = split_top(rem, 24.0);
                let w = ((btn_row.width - SPACE_1 * 2.0) / 3.0).floor().max(24.0);
                let mut cur = btn_row;
                let specs = [
                    (
                        0u64,
                        "M",
                        mute,
                        p.accent_playhead,
                        ShellAction::Arrangement(ArrangementAction::ToggleMute { track: row }),
                    ),
                    (
                        1u64,
                        "S",
                        solo,
                        p.accent_selection,
                        ShellAction::Arrangement(ArrangementAction::ToggleSolo {
                            track: row,
                            modifiers: Modifiers::default(),
                        }),
                    ),
                    (
                        2u64,
                        "Arm",
                        arm,
                        p.accent_record,
                        ShellAction::Mixer(purloom_ui::views::MixerAction::Arm(row)),
                    ),
                ];
                for (i, label, on, accent, act) in specs {
                    let (slot, next_r) = split_left(cur, w);
                    let id = INSPECTOR_ROOT.child(10 + i);
                    let hit = ui.interact(id, slot);
                    let r = theme.radius(RADIUS_CONTROL);
                    if on {
                        ui.scene().push(GfxCommand::Rect {
                            rect: slot,
                            radius: r,
                            color: accent.with_alpha(if dark { 0.28 } else { 0.18 }),
                        });
                        ui.scene().push(GfxCommand::Outline {
                            rect: slot,
                            radius: r,
                            width: 1.0,
                            color: accent.with_alpha(0.75),
                        });
                    } else {
                        tactile_pill(
                            ui.scene(),
                            slot,
                            RADIUS_CONTROL,
                            false,
                            if hit.hovered { 1.0 } else { 0.0 },
                            &theme,
                        );
                    }
                    let ink = if on {
                        accent.mix(p.text_primary, if dark { 0.40 } else { 0.30 })
                    } else {
                        p.text_secondary
                    };
                    ui.label(slot, label, TEXT_11.medium(), ink, Align::Center);
                    if hit.clicked {
                        self.actions.shell_actions.push(act);
                    }
                    let (_, after) = split_left(next_r, SPACE_1);
                    cur = after;
                }
                rest = after_btns;
            } else {
                rest = rem;
            }
        }
        if let Some(inspector_data) = self.inspector_data {
            let (_, rem) = split_top(rest, SPACE_2);
            rest = rem;
            if let Some(input) = &inspector_data.input {
                if rest.height >= 80.0 {
                    let (hdr_r, rem) = split_top(rest, 18.0);
                    ui.label(hdr_r, "INPUT", TEXT_10.medium(), p.text_muted, Align::Start);
                    let (dev_r, rem) = split_top(rem, 26.0);
                    let (refresh_r, dev_slot) = split_right(dev_r, 64.0);
                    let (_, dev_drop_r) = split_right(dev_slot, SPACE_1);
                    if let Some(choice) = ui.dropdown(
                        INSPECTOR_ROOT.child(20),
                        dev_drop_r,
                        &input.device,
                        &input.devices,
                        self.inspector_device_menu,
                    ) {
                        self.actions
                            .shell_actions
                            .push(ShellAction::Inspector(InspectorPanelAction::Device(choice)));
                    }
                    if ui
                        .action_button(
                            INSPECTOR_ROOT.child(22),
                            refresh_r,
                            "Refresh",
                            ButtonKind::Plain,
                            true,
                        )
                        .clicked
                    {
                        self.actions
                            .shell_actions
                            .push(ShellAction::Inspector(InspectorPanelAction::Refresh));
                    }
                    let (_, rem) = split_top(rem, SPACE_1);
                    let (ch_r, rem) = split_top(rem, 26.0);
                    if let Some(choice) = ui.dropdown(
                        INSPECTOR_ROOT.child(21),
                        ch_r,
                        &input.channels,
                        &input.channel_choices,
                        self.inspector_channels_menu,
                    ) {
                        self.actions.shell_actions.push(ShellAction::Inspector(
                            InspectorPanelAction::Channels(choice),
                        ));
                    }
                    rest = rem;
                }
            }
            if !inspector_data.note.is_empty() && rest.height >= 20.0 {
                let (_, note_r) = split_top(rest, SPACE_1);
                let color = match inspector_data.tone {
                    Tone::Info => p.text_secondary,
                    Tone::Warning => p.accent_automation_override,
                    Tone::Error => p.accent_record,
                };
                ui.label(note_r, &inspector_data.note, TEXT_11, color, Align::Start);
            }
        }
    }

    fn draw_library_pane(&mut self, ui: &mut Ui, rect: Rect) {
        for action in ui.browser_panel(rect, &self.browser_view, self.browser_state) {
            self.actions
                .shell_actions
                .push(ShellAction::Browser(action));
        }
    }
}

impl PaneHost for WorkbenchPaneHost<'_> {
    fn header(&self, pane: PaneId) -> PaneHeader<'_> {
        match pane.kind {
            PaneKind::Inspector => {
                if self.open {
                    PaneHeader::new("Inspector")
                } else {
                    PaneHeader::empty("Inspector")
                }
            }
            PaneKind::Library => {
                if self.open {
                    PaneHeader::new("Library")
                } else {
                    PaneHeader::empty("Library")
                }
            }
            PaneKind::Detail => {
                if self.open && !self.full && self.active_tab.is_some() {
                    let title = match self.active_tab {
                        Some(Tab::Clip) if self.prepared_docks.note.is_some() => self
                            .hovered_note_tool_title
                            .as_deref()
                            .unwrap_or("Piano Roll"),
                        Some(Tab::Clip) => "Audio Clip",
                        Some(Tab::Devices) => match self.device_mode {
                            DeviceMode::Panel => "Device Rack",
                            DeviceMode::Graph => "Modular Graph",
                            DeviceMode::Layout => "Surface Designer",
                        },
                        Some(Tab::Automation) => "Automation",
                        None => "Detail",
                    };
                    PaneHeader::new(title).with_expand(self.full)
                } else {
                    PaneHeader::empty("Detail")
                }
            }
            PaneKind::Assistant => {
                if self.pending_proposals.is_empty() {
                    PaneHeader::empty("Assistant")
                } else {
                    PaneHeader::new("Proposal Review")
                }
            }
            PaneKind::LauncherDetached => PaneHeader::empty("Launcher"),
            PaneKind::MixerDock => PaneHeader::empty("Mixer"),
            PaneKind::Peek(id) => {
                let title = self
                    .peeks_meta
                    .iter()
                    .find(|(pid, _, _)| *pid == id.0)
                    .map_or("Peek", |(_, t, _)| t.as_str());
                PaneHeader::new(title)
            }
            PaneKind::Extension(ext_pane_id) => self.extension_host.pane_header(ext_pane_id),
        }
    }

    fn crumb_view(&self, crumb: &PageCrumb) -> CrumbView<'_> {
        CrumbView::new(crumb.default_label())
    }

    fn peek_title(&self, card: &PeekCardState) -> &str {
        self.peeks_meta
            .iter()
            .find(|(id, _, _)| *id == card.id.0)
            .map_or_else(|| card.target.kind_label(), |(_, title, _)| title.as_str())
    }

    fn draw_pane(&mut self, ui: &mut Ui, pane: PaneId, rect: Rect) {
        match pane.kind {
            PaneKind::Inspector => self.draw_inspector_pane(ui, rect),
            PaneKind::Library => self.draw_library_pane(ui, rect),
            PaneKind::Detail => self.draw_detail_editor(ui, rect),
            PaneKind::Assistant => self.draw_proposal_review_pane(ui, rect),
            PaneKind::Extension(ext_pane_id) => self.draw_extension_pane(ui, ext_pane_id, rect),
            PaneKind::Peek(id) => {
                let summary = self
                    .peeks_meta
                    .iter()
                    .find(|(pid, _, _)| *pid == id.0)
                    .map_or("", |(_, _, s)| s.as_str());
                let palette = ui.theme().palette;
                ui.label(
                    inset(rect, SPACE_2, SPACE_2),
                    summary,
                    TEXT_12,
                    palette.text_secondary,
                    Align::Start,
                );
            }
            _ => {}
        }
    }

    fn draw_page(&mut self, ui: &mut Ui, crumb: &PageCrumb, rect: Rect) {
        if !self.open {
            self.draw_start_screen(ui, rect);
            return;
        }
        let (switcher, body) = split_top(rect, SWITCHER_HEIGHT);
        self.draw_page_switcher(ui, switcher, crumb);
        if self.full && self.active_tab.is_some() {
            self.draw_detail_editor(ui, body);
            return;
        }
        match crumb {
            PageCrumb::Arrangement | PageCrumb::ContainerClip(_) => {
                self.draw_arrangement_page(ui, body);
            }
            PageCrumb::Mixer => {
                self.draw_mixer_page(ui, body);
            }
            PageCrumb::LauncherFull => {
                self.draw_launcher_full_page(ui, body);
            }
            PageCrumb::ClipDetail(_) | PageCrumb::AudioClip(_) | PageCrumb::NoteClip(_) => {
                self.draw_detail_editor(ui, body);
            }
            PageCrumb::DeviceGraph { .. } => {
                self.draw_detail_editor(ui, body);
            }
        }
    }

    fn draw_peek(&mut self, ui: &mut Ui, card: &PeekCardState, rect: Rect) {
        let summary = self
            .peeks_meta
            .iter()
            .find(|(pid, _, _)| *pid == card.id.0)
            .map_or("", |(_, _, s)| s.as_str());
        let palette = ui.theme().palette;
        ui.label(
            inset(rect, SPACE_2, SPACE_2),
            summary,
            TEXT_12,
            palette.text_secondary,
            Align::Start,
        );
    }
}

pub(in crate::workbench) struct WorkbenchFrameOutput {
    pub(in crate::workbench) arrangement: Option<ArrangementOutput>,
    pub(in crate::workbench) notes: Option<NotesOutput>,
    pub(in crate::workbench) layout: ShellLayout,
    pub(in crate::workbench) button_tool: Option<NotesTool>,
    pub(in crate::workbench) hovered_note_tool: Option<NotesTool>,
}

impl Workbench {
    pub(in crate::workbench) fn paint_shell(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        dock_clip: Option<ClipId>,
        open: bool,
        width: f64,
        finishing_tool_change: bool,
    ) -> WorkbenchFrameOutput {
        self.sync_ui_theme(ui);
        self.sync_dock_from_flags();
        self.sync_page_from_crumb();

        let mac = cfg!(target_os = "macos");
        let key_texts: Vec<Option<String>> = NotesTool::ALL
            .into_iter()
            .map(|tool| menus::shortcut_text(&self.registry, AppAction::SetNotesTool(tool), mac))
            .collect();
        let tool_keys: Vec<Option<&str>> = key_texts.iter().map(Option::as_deref).collect();
        let activity = self.studio.recording_activity();
        let record_elapsed = match activity {
            RecordingActivity::Active(status) => {
                record::elapsed_text(status.frames, status.sample_rate)
            }
            _ => String::new(),
        };
        let action_ctx = self.action_context();
        let menu_titles = menus::build(&self.registry, &action_ctx, mac);
        let project_name = if open {
            folder_name(self.studio.folder().unwrap_or(Path::new("")))
        } else {
            String::new()
        };

        let probe_dock = self.nav.shell_nav.dock.solve(
            Rect::new(
                area.x,
                area.y + 114.0,
                area.width,
                (area.height - 140.0).max(0.0),
            ),
            |pane| match pane.kind {
                PaneKind::Inspector => open && self.nav.inspector_open,
                PaneKind::Library => open && self.browser.open,
                PaneKind::Detail => open && !self.nav.full && self.nav.tab.is_some(),
                _ => false,
            },
            self.nav.shell_nav.edit_layout,
        );
        let approx_layout = ShellLayout {
            strip: Rect::new(area.x, area.y, area.width, 30.0),
            transport: Rect::new(area.x, area.y + 30.0, area.width, 52.0),
            pages: Rect::new(area.x, area.y + 82.0, area.width, 32.0),
            inspector: probe_dock
                .pane_kind_rect(PaneKind::Inspector)
                .unwrap_or_default(),
            browser: probe_dock
                .pane_kind_rect(PaneKind::Library)
                .unwrap_or_default(),
            page: probe_dock.center,
            dock: probe_dock
                .pane_kind_rect(PaneKind::Detail)
                .unwrap_or_default(),
            status: Rect::new(area.x, area.bottom() - 26.0, area.width, 26.0),
        };
        let full = open && self.nav.tab.is_some() && self.nav.full;

        let docked_rows_w = f64::from(self.arrange_rows_rect(ui, probe_dock.center).width.max(1.0));
        let arrange_width = if docked_rows_w > 1.0 {
            docked_rows_w
        } else {
            width
        };

        let inspector_data = self.inspector_data(open);
        let prepared_docks = self.prepare_docks(dock_clip, &approx_layout, full);
        let base_arrangement = self.build_arrangement_view(arrange_width);
        let audio_preview = self.audio_preview(&base_arrangement);
        let texts = self.transport_texts(&base_arrangement);
        let jobs = self.studio.jobs();
        let busy = self.busy_text(jobs);
        let audio_info = self.audio_text();
        let note = visible_note(
            self.feedback.current_note(self.frame_state.now),
            audio_info.as_ref(),
        );
        self.frame_state.noted_until = note.and(self.feedback.note_deadline());
        let primary_key = if mac { "Cmd" } else { "Ctrl" };
        let opening = self.frame_state.opening.as_deref().filter(|_| jobs.opening);

        let current_gen = self.studio.generation();
        let current_rev = self.studio.revision();
        if open {
            let needs_refresh = !matches!(
                &self.nav.workspace.cached_compile_summary,
                Some((g, r, _)) if *g == current_gen && *r == current_rev
            );
            if needs_refresh {
                let summary = self.studio.graph_compile_summary();
                self.nav.workspace.cached_compile_summary =
                    Some((current_gen, current_rev, summary));
            }
        } else {
            self.nav.workspace.cached_compile_summary = None;
        }
        let compile_summary = self
            .nav
            .workspace
            .cached_compile_summary
            .as_ref()
            .and_then(|(_, _, res)| res.as_ref().ok());

        let tracks = build_docked_tracks(self, &base_arrangement, compile_summary);
        let clips = build_docked_clips(self, &base_arrangement, &tracks);
        let scenes = build_scene_columns(&self.studio, &tracks);
        let launcher_hint = self
            .studio
            .audio()
            .is_none()
            .then_some("Audio is not running, so clips cannot be launched.");

        let mixer_strips = build_mixer_strips(self);
        let cue_routing = self.studio.cue_routing();
        let cue_strip = CueStripView::default()
            .with_gain(cue_routing.gain)
            .muted(cue_routing.mute);
        let mut master_strip = MasterStripView::default()
            .with_gain(self.nav.workspace.master_gain)
            .with_monitor_flags(
                self.nav.workspace.master_dim,
                self.nav.workspace.master_mono,
                self.nav.workspace.master_mute,
            )
            .with_cue(cue_routing.gain, cue_routing.mute);
        if let Some(levels) = self.master_meter_levels() {
            master_strip = master_strip.with_meter(MeterTelemetry::peak(levels));
        }

        let current_track = self.current_track();
        let active_device = current_track.and_then(|track| {
            self.detail
                .devices
                .active_device_id(self.studio.project(), track)
        });
        let mod_bank = self.studio.mod_telemetry_bank();
        let mod_accent = ui.theme().palette.accent_modulation;
        let (device_cards, device_modulators) = current_track
            .map(|track| build_device_cards(self, track, &mod_bank, mod_accent, compile_summary))
            .unwrap_or_default();
        let device_owner = ChainOwner::Track(current_track.map_or(0, |t| t.0));
        let device_epoch = self
            .studio
            .generation()
            .0
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(self.detail.devices.session)
            .wrapping_add(current_track.map_or(0, |t| t.0));
        let graph = prepared_docks
            .device
            .as_ref()
            .and_then(|dock| build_graph(self, dock, active_device, compile_summary));
        let surface = prepared_docks
            .device
            .as_ref()
            .map(|dock| build_surface(self, dock, active_device))
            .unwrap_or(OwnedSurface {
                epoch: device_epoch,
                columns: 4,
                rows: 3,
                editable: active_device.is_some(),
                has_panel: false,
                slots: Vec::new(),
                tray: Vec::new(),
                slot_addrs: Vec::new(),
                tray_params: Vec::new(),
            });
        let piano_data = dock_clip
            .zip(prepared_docks.note.as_ref())
            .map(|(clip_id, dock)| build_piano_data(self, clip_id, dock));
        let stacked_lanes = prepared_docks
            .automation
            .as_ref()
            .map(|dock| build_stacked_lanes(self, dock, current_track))
            .unwrap_or_default();
        let audio_detail = dock_clip.map(|clip_id| {
            let mix = self.studio.clip_mix_props(clip_id);
            let warp_spec = self.studio.clip_warp_spec(clip_id);
            let selected_warp = self.workspace_ui.audio.selected_warp_marker();
            let warp_markers = warp_spec
                .pins
                .iter()
                .enumerate()
                .map(|(idx, pin)| {
                    let marker_id = idx as u64 + 1;
                    WarpMarker {
                        id: marker_id,
                        source_frame: pin.source_frame as i64,
                        tick: pin.song_tick.0,
                        selected: selected_warp == Some(marker_id),
                    }
                })
                .collect();
            OwnedAudioDetail {
                has_audio_clip: self.studio.project().clips().contains_key(&clip_id),
                mix,
                warp_markers,
                stretch_algorithm: to_ui_stretch(warp_spec.mode),
                detected_bpm: Some(
                    self.studio.project().tempo_map().tempo_at(Tick::ZERO).bpm() as f32
                ),
            }
        });
        let pending_proposals: Vec<OwnedProposalSummary> = self
            .studio
            .pending_proposals()
            .iter()
            .map(|(&id, session)| {
                let diff = session.diff_summary();
                let stale = diff.is_stale(current_rev);
                OwnedProposalSummary {
                    id,
                    diff: diff.clone(),
                    stale,
                }
            })
            .collect();

        let inspector = build_inspector_snapshot(self, open);
        let selected_track = self.single_selected_track();
        let track_name = selected_track.and_then(|id| {
            self.studio
                .project()
                .tracks()
                .iter()
                .find(|t| t.id == id)
                .map(|t| names::track_name(&t.name))
        });
        let chooser_items = self.browser.chooser_items(&self.plugins);
        let chooser_entries: Vec<DeviceChooserEntry<'_>> = chooser_items
            .iter()
            .map(|item| DeviceChooserEntry {
                id: &item.id,
                name: &item.name,
                kind_label: &item.kind_label,
                detail: &item.detail,
            })
            .collect();
        self.frame_state.shown_preview = self.studio.preview();
        let file_preview = self
            .studio
            .preview_file_path()
            .map(|(path, state)| (path.to_path_buf(), state));
        let start_notice = self.studio.take_preview_start_notice(self.frame_state.now);
        let browser_rows = self.browser.rows(
            self.frame_state.shown_preview,
            file_preview
                .as_ref()
                .map(|(path, state)| (path.as_path(), *state)),
            self.studio.generation(),
            self.studio.preview_request(),
        );
        let browser_target = self
            .browser
            .target_text(selected_track.zip(track_name.as_deref()));
        let browser_can_insert = self.browser.can_insert(selected_track);
        let browser_can_sample =
            self.browser.chosen_asset().is_some() && self.detail.devices.sample_target().is_some();
        let browser_can_save_preset = selected_track.is_some() && active_device.is_some();
        let browser_earlier = self.browser.has_earlier();
        let browser_later = self.browser.has_later();
        let browser_message = self.studio.preview_volume_notice().or(start_notice);
        let browser_volume = crate::workbench::browser::preview_volume(&self.studio);
        let scan_summary = self.plugins.scan_summary();
        let vst3_status = crate::workbench::plugins::PluginScannerState::vst3_status_label();
        let browser_view = BrowserView {
            rows: &browser_rows,
            target: &browser_target,
            can_insert: browser_can_insert,
            can_sample: browser_can_sample,
            can_save_preset: browser_can_save_preset,
            earlier: browser_earlier,
            later: browser_later,
            message: browser_message,
            volume: browser_volume,
            category: Some(self.browser.category()),
            scan_summary: scan_summary.as_deref(),
            vst3_status: Some(&vst3_status),
        };
        self.workspace_ui.browser.ask = Some(if open {
            purloom_ui::views::BrowserAsk::NotConfigured
        } else {
            purloom_ui::views::BrowserAsk::NoProject
        });

        let peeks_meta: Vec<(u64, String, String)> = self
            .nav
            .shell_nav
            .peeks
            .cards()
            .iter()
            .map(|card| (card.id.0, self.peek_title(card), self.peek_summary(card)))
            .collect();

        let owned_pins = self.resolve_top_bar_pins(mac);
        self.frame_state.shown_pins = owned_pins.iter().map(|pin| pin.id.clone()).collect();
        let pin_buttons: Vec<PinButton<'_>> = owned_pins
            .iter()
            .map(|pin| PinButton {
                label: &pin.label,
                shortcut: pin.shortcut.as_deref(),
                glyph: match pin.glyph_icon {
                    Some(icon) => PinGlyph::Icon(icon),
                    None => PinGlyph::Text(&pin.glyph_text),
                },
                enabled: pin.enabled,
                on: pin.on,
            })
            .collect();

        let engine_rate_text = self.studio.audio().map_or_else(
            || "Audio Off".to_owned(),
            |status| {
                status
                    .rate
                    .map_or_else(|| "Audio Ready".to_owned(), format_khz)
            },
        );
        let engine_tone = audio_info.as_ref().map_or(Tone::Info, |(_, tone)| *tone);
        let engine_view = EngineInfoView {
            sample_rate: &engine_rate_text,
            buffer_size: if self.studio.audio().is_some() {
                "Live"
            } else {
                "Idle"
            },
            load_pct: None,
            tone: engine_tone,
        };
        let fallback_hint = busy
            .as_ref()
            .map(|(text, _, _)| text.as_str())
            .or_else(|| note.map(|(text, _)| text));
        let ext_slots: Vec<FooterExtensionSlot<'_>> = self.extension_host.footer_slots();
        let footer_view = FooterView {
            view_word: if open {
                self.footer_view_word()
            } else {
                "Start"
            },
            panels: self.footer_panel_toggles(),
            // When `None`, `footer_bar` automatically reads `ui.current_hint()`; fall back to
            // status note only when no hover hint was set by any widget.
            hint: if ui.current_hint().is_some() {
                None
            } else {
                fallback_hint
            },
            extensions: &ext_slots,
            engine: Some(engine_view),
        };
        let transport_view = open.then(|| self.transport_view(&texts, &record_elapsed, activity));
        let chrome = ShellChrome {
            strip: StripView {
                menus: &menu_titles,
                project: &project_name,
                dirty: self.studio.is_dirty(),
                pins: &pin_buttons,
            },
            transport: transport_view,
            show_breadcrumbs: open,
            footer: Some(footer_view),
        };

        let covered = !self.modals.overlays.is_empty()
            || self.modals.context.is_some()
            || self.nav.shell_nav.strip.open.is_some()
            || self.command_bar.is_open();
        ui.gate_wheel(!covered);

        let note_tools = self
            .detail
            .note_editor
            .view_tools(self.studio.editor().snap.enabled, self.shown_tools());
        let note_viewport = self.detail.note_editor.viewport;
        let auto_viewport = self.detail.automation.viewport;
        let active_tab = self.nav.tab;
        let device_mode = self.detail.devices.mode;

        let mut shell_nav = std::mem::take(&mut self.nav.shell_nav);
        let hovered_note_tool_title = self
            .frame_state
            .hovered_note_tool
            .filter(|_| open && self.nav.tab == Some(Tab::Clip) && dock_clip.is_some())
            .map(|tool| {
                match menus::shortcut_text(&self.registry, AppAction::SetNotesTool(tool), mac) {
                    Some(key) => format!("{} ({key})", tool.name()),
                    None => tool.name().to_owned(),
                }
            });

        let (nav_output, collected) = {
            let mut host = WorkbenchPaneHost {
                open,
                dock_clip,
                active_tab,
                device_mode,
                full,
                primary_key,
                opening,
                arrangement_view: &base_arrangement,
                tracks: &tracks,
                clips: &clips,
                scenes: &scenes,
                launcher_hint,
                mixer_strips: &mixer_strips,
                cue_strip: &cue_strip,
                master_strip: &master_strip,
                prepared_docks: &prepared_docks,
                audio_preview: &audio_preview,
                audio_detail: audio_detail.as_ref(),
                tool_keys: &tool_keys,
                device_cards: &device_cards,
                device_modulators: &device_modulators,
                device_owner,
                device_epoch,
                device_chooser_entries: &chooser_entries,
                graph: graph.as_ref(),
                surface: &surface,
                piano_data: piano_data.as_ref(),
                stacked_lanes: &stacked_lanes,
                pending_proposals: &pending_proposals,
                extension_host: &self.extension_host,
                inspector: &inspector,
                inspector_data: inspector_data.as_ref(),
                inspector_device_menu: &mut self.workspace_ui.inspector_device_menu,
                inspector_channels_menu: &mut self.workspace_ui.inspector_channels_menu,
                browser_view,
                browser_state: &mut self.workspace_ui.browser,
                peeks_meta: &peeks_meta,
                hovered_note_tool_title,
                note_tools,
                note_viewport,
                auto_viewport,
                arrangement_state: &mut self.view.state,
                workspace: &mut self.nav.workspace,
                notes_state: &mut self.workspace_ui.notes,
                audio_state: &mut self.workspace_ui.audio,
                automation_state: &mut self.workspace_ui.automation,
                actions: FrameActions::default(),
            };
            let out = ui.shell(area, &chrome, &mut shell_nav, &mut host);
            (out, host.actions)
        };
        self.nav.shell_nav = shell_nav;
        self.frame_state.shown_chip = audio_info;

        let layout = nav_output.layout.to_shell_layout();
        if let Some(arranged) = &collected.arrangement_output {
            self.draw_rename(ui, arranged);
        }

        for nav_action in nav_output.nav {
            match nav_action {
                NavAction::ToggleLeftPane => {
                    self.nav.inspector_open = !self.nav.inspector_open;
                    self.sync_dock_from_flags();
                    self.persist_dock_preferences();
                    self.frame_state.touched += 1;
                }
                NavAction::ToggleBottomPane => {
                    if self.nav.tab.is_some() {
                        self.nav.tab = None;
                        self.nav.full = false;
                    } else if self.current_track().is_some() {
                        self.nav.tab = Some(Tab::Devices);
                    }
                    self.sync_dock_from_flags();
                    self.frame_state.touched += 1;
                }
                NavAction::ToggleRightPane => {
                    self.browser.open = !self.browser.open;
                    self.sync_dock_from_flags();
                    self.persist_dock_preferences();
                    self.frame_state.touched += 1;
                }
                NavAction::ToggleDetailExpand => {
                    self.shell_action(ShellAction::Dock(DockAction::Expand), arrange_width, layout);
                }
                other => self.apply_nav_action(other, area),
            }
        }
        for chrome_action in nav_output.chrome {
            match chrome_action {
                ChromeAction::Menu { menu, item } => {
                    self.shell_action(ShellAction::Menu { menu, item }, arrange_width, layout);
                }
                ChromeAction::Pin(pin) => {
                    self.shell_action(ShellAction::Pin(pin), arrange_width, layout);
                }
                ChromeAction::Transport(tr) => {
                    self.shell_action(ShellAction::Transport(tr), arrange_width, layout);
                }
                ChromeAction::Footer(FooterAction::EngineInfo) => {
                    self.open_preferences(PreferencesTab::AudioMidi);
                }
                ChromeAction::Footer(FooterAction::ExtensionSlot(idx)) => {
                    if let Some(action_id) = self.extension_host.trigger_footer_slot(idx) {
                        let _ = self.run_action_id(&action_id);
                    }
                    self.frame_state.touched += 1;
                }
                ChromeAction::Footer(_) => {}
                ChromeAction::Status(st) => {
                    self.shell_action(ShellAction::Status(st), arrange_width, layout);
                }
            }
        }

        if collected.open_preferences {
            self.open_preferences(PreferencesTab::General);
        }
        if collected.toggle_launcher_dock {
            let next = match self.view.state.launcher().mode {
                LauncherDockMode::Hidden => LauncherDockMode::Columns(3),
                _ => LauncherDockMode::Hidden,
            };
            self.set_launcher_dock_mode(next);
        }
        if let Some(mode) = collected.select_device_mode {
            self.set_device_mode(mode);
        }
        if collected.expand_detail {
            self.shell_action(ShellAction::Dock(DockAction::Expand), arrange_width, layout);
        }
        for action in collected.shell_actions {
            self.shell_action(action, arrange_width, layout);
        }
        for action_id in collected.extension_actions {
            let _ = self.run_action_id(&action_id);
        }
        self.dispatch_proposal_actions(collected.proposals);

        self.dispatch_docked_arrangement(collected.docked_arrangement, arrange_width, area);
        self.dispatch_docked_launcher(collected.docked_launcher);
        self.dispatch_mixer_console(collected.mixer_console, arrange_width);
        self.dispatch_device_rack(collected.device_rack, layout, area);
        if let Some(chooser_action) = collected.device_chooser {
            match chooser_action {
                DeviceChooserAction::Close => {
                    self.nav.workspace.device_rack.chooser_open = false;
                    self.frame_state.touched += 1;
                }
                DeviceChooserAction::Pick(idx) => {
                    if let (Some(track), Some(item)) =
                        (self.current_track(), chooser_items.get(idx))
                    {
                        let active_device = self
                            .detail
                            .devices
                            .active_device_id(self.studio.project(), track);
                        let applied = crate::workbench::browser::insert_chooser_item(
                            &mut self.studio,
                            item,
                            track,
                            active_device,
                        );
                        self.nav.workspace.device_rack.chooser_open = false;
                        self.after(applied);
                        self.frame_state.touched += 1;
                    }
                }
            }
        }
        for act in collected.device_actions {
            self.devices_action(act, Some(layout));
        }
        self.dispatch_graph(collected.graph, layout);
        self.dispatch_surface(collected.surface, &surface, layout);
        let button_tool =
            self.dispatch_piano_roll(collected.piano_roll, dock_clip, finishing_tool_change);
        for act in collected.base_automation {
            self.automation_action(act);
        }
        self.dispatch_stacked_automation(collected.stacked_automation, &stacked_lanes);
        self.dispatch_audio_clip(collected.audio_clip, dock_clip);

        WorkbenchFrameOutput {
            arrangement: collected.arrangement_output,
            notes: collected.notes_output,
            layout,
            button_tool,
            hovered_note_tool: collected.hovered_note_tool,
        }
    }

    pub fn set_detail_full(&mut self, full: bool) {
        self.nav.full = full;
        self.sync_dock_from_flags();
        self.frame_state.touched += 1;
    }

    pub fn footer_panel_toggles(&self) -> FooterPanelToggles {
        FooterPanelToggles {
            left_open: self.nav.inspector_open,
            bottom_open: self.nav.tab.is_some(),
            right_open: self.browser.open,
            edit_layout: self.nav.shell_nav.edit_layout,
        }
    }

    pub fn footer_view_word(&self) -> &'static str {
        self.nav.shell_nav.pages.current().default_label()
    }

    pub(super) fn resolve_top_bar_pins(&self, mac: bool) -> Vec<OwnedPin> {
        let configured = self
            .preferences()
            .top_bar_pins()
            .ok()
            .flatten()
            .unwrap_or_else(|| self.preferences().dock().deduped_pinned_actions());
        if configured.is_empty() {
            return Vec::new();
        }
        let ctx = self.action_context();
        let mut pins = Vec::new();
        for raw_id in configured {
            let Some(desc) = self.registry.get_str(&raw_id) else {
                continue;
            };
            let availability = self.registry.availability(&desc.id, &ctx);
            if !availability.is_visible() {
                continue;
            }
            pins.push(OwnedPin {
                shortcut: self.registry.primary_shortcut_label(&desc.id, mac),
                glyph_icon: pin_icon_for(&desc.handler),
                glyph_text: pin_abbrev(&desc.label),
                enabled: availability.is_enabled(),
                on: self.registry.checked(&desc.id, &ctx),
                id: desc.id.clone(),
                label: desc.label.to_string(),
            });
        }
        pins
    }

    pub(super) fn busy_text(&self, jobs: Jobs) -> Option<(String, Option<Option<f32>>, bool)> {
        if let Some(progress) = jobs.export {
            let fraction = progress
                .total
                .filter(|total| *total > 0)
                .map(|total| (progress.written as f64 / total as f64) as f32);
            let text = match fraction {
                Some(done) => format!("Exporting {:.0}%", done.clamp(0.0, 1.0) * 100.0),
                None => "Exporting".to_owned(),
            };
            return Some((text, Some(fraction), true));
        }
        if jobs.opening {
            return Some(("Opening".to_owned(), Some(None), false));
        }
        if jobs.saving {
            return Some(("Saving".to_owned(), Some(None), false));
        }
        (jobs.importing > 0).then(|| {
            let files = crate::workbench::format::plural(jobs.importing as usize, "import");
            (format!("Importing, {files} running"), Some(None), false)
        })
    }

    pub(in crate::workbench) fn audio_text(&self) -> Option<(String, Tone)> {
        let status = self.studio.audio()?;
        if let Some(banner) = status.banner.as_deref() {
            return Some((display_text(banner), Tone::Error));
        }
        let rate = status.rate.map_or_else(String::new, format_khz);
        if status.deadline_misses > 0 {
            let late =
                crate::workbench::format::plural(status.deadline_misses as usize, "late callback");
            return Some((format!("{rate}, {late}"), Tone::Warning));
        }
        Some((format!("Audio {rate}").trim().to_owned(), Tone::Info))
    }
}

pub(super) struct OwnedPin {
    pub(super) id: ActionId,
    pub(super) label: String,
    pub(super) shortcut: Option<String>,
    pub(super) glyph_icon: Option<Icon>,
    pub(super) glyph_text: String,
    pub(super) enabled: bool,
    pub(super) on: Option<bool>,
}

fn pin_icon_for(handler: &ActionHandlerKind) -> Option<Icon> {
    match handler {
        ActionHandlerKind::App(AppAction::Undo) => Some(Icon::Undo),
        ActionHandlerKind::App(AppAction::Redo) => Some(Icon::Redo),
        ActionHandlerKind::App(AppAction::SaveProject) => Some(Icon::Save),
        ActionHandlerKind::App(AppAction::ImportAudio) => Some(Icon::Import),
        ActionHandlerKind::App(AppAction::AddAudioTrack) => Some(Icon::AddTrack),
        ActionHandlerKind::App(AppAction::ZoomFit) => Some(Icon::ZoomFit),
        ActionHandlerKind::App(AppAction::ZoomIn) => Some(Icon::Plus),
        ActionHandlerKind::App(AppAction::ZoomOut) => Some(Icon::Minus),
        ActionHandlerKind::App(AppAction::PlayStop) => Some(Icon::Play),
        ActionHandlerKind::App(AppAction::StopOrHome) => Some(Icon::Stop),
        ActionHandlerKind::App(AppAction::ToggleLoop) => Some(Icon::Loop),
        ActionHandlerKind::Workbench(WorkbenchAction::PageBack) => Some(Icon::ArrowLeft),
        ActionHandlerKind::Workbench(WorkbenchAction::PageForward) => Some(Icon::ArrowRight),
        ActionHandlerKind::Workbench(WorkbenchAction::SelectToolPointer) => Some(Icon::Pointer),
        ActionHandlerKind::Workbench(WorkbenchAction::SelectToolDraw) => Some(Icon::Pencil),
        ActionHandlerKind::Workbench(WorkbenchAction::SelectToolErase) => Some(Icon::Eraser),
        ActionHandlerKind::Workbench(WorkbenchAction::TogglePeek) => Some(Icon::Pin),
        _ => None,
    }
}

fn pin_abbrev(label: &str) -> String {
    let mut out = String::new();
    for word in label.split_whitespace() {
        if let Some(ch) = word.chars().find(|c| c.is_alphanumeric()) {
            out.push(ch.to_ascii_uppercase());
            if out.len() >= 2 {
                break;
            }
        }
    }
    if out.is_empty() {
        "·".to_owned()
    } else {
        out
    }
}
