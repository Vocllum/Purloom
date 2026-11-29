use std::path::Path;

use purloom_core::ClipId;
use purloom_gfx::Rect;
use purloom_ui::views::{
    shell_layout_for, AudioChip, BrowserAsk, BrowserView, DetailTab, FooterPanelToggles,
    LauncherView, MixerView, NotesTool, PageView, PagesView, PinButton, PinGlyph, ShellOutput,
    ShellView, StartView, StatusView, StripView, Tone,
};
use purloom_ui::{Icon, SlotId, TelemetrySlotKind, Ui};

use crate::editor::{ActionHandlerKind, ActionId, AppAction, WorkbenchAction};
use crate::studio::{Jobs, RecordingActivity};
use crate::workbench::format::{folder_name, format_khz, plural, visible_note};
use crate::workbench::names::{self, display_text};
use crate::workbench::nav::{Page, Tab};
use crate::workbench::{browser, launcher, menus, record, Workbench};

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

impl Workbench {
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

    pub(in crate::workbench) fn paint(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        dock_clip: Option<ClipId>,
        open: bool,
        width: f64,
    ) -> ShellOutput {
        self.sync_ui_theme(ui);
        let mac = cfg!(target_os = "macos");
        let key_texts: Vec<Option<String>> = NotesTool::ALL
            .into_iter()
            .map(|tool| menus::shortcut_text(&self.keymap, AppAction::SetNotesTool(tool), mac))
            .collect();
        let tool_keys: Vec<Option<&str>> = key_texts.iter().map(Option::as_deref).collect();
        let inspector = self.inspector_data(open);
        let activity = self.studio.recording_activity();
        let record_elapsed = match activity {
            RecordingActivity::Active(status) => {
                record::elapsed_text(status.frames, status.sample_rate)
            }
            _ => String::new(),
        };
        let toggles = self.command_toggles();
        let menus = menus::build(&self.studio, &self.keymap, toggles, mac);
        let project_name = if open {
            folder_name(self.studio.folder().unwrap_or(Path::new("")))
        } else {
            String::new()
        };
        let layout = shell_layout_for(area, self.shell_parts(open, self.nav.tab.is_some()));
        let full = open && self.nav.tab.is_some() && self.nav.full;
        let prepared_docks = self.prepare_docks(dock_clip, &layout, full);
        let arrangement = self.build_arrangement_view(width);
        let audio_preview = self.audio_preview(&arrangement);
        let texts = self.transport_texts(&arrangement);
        let jobs = self.studio.jobs();
        let busy = self.busy_text(jobs);
        let audio = self.audio_text();
        let note = visible_note(
            self.feedback.current_note(self.frame_state.now),
            audio.as_ref(),
        );
        self.frame_state.noted_until = note.and(self.feedback.note_deadline());
        let primary = if mac { "Cmd" } else { "Ctrl" };
        let opening = self.frame_state.opening.as_deref().filter(|_| jobs.opening);
        let details = [
            DetailTab {
                label: "Clip",
                active: self.nav.tab == Some(Tab::Clip),
                enabled: self.nav.dock.is_some() || self.single_selected_clip().is_some(),
            },
            DetailTab {
                label: "Devices",
                active: self.nav.tab == Some(Tab::Devices),
                enabled: self.current_track().is_some(),
            },
            DetailTab {
                label: "Automation",
                active: self.nav.tab == Some(Tab::Automation),
                enabled: self.current_track().is_some(),
            },
        ];
        let selected_track = self.single_selected_track();
        let track_name = selected_track.and_then(|id| {
            let tracks = self.studio.project().tracks();
            tracks
                .iter()
                .find(|track| track.id == id)
                .map(|track| names::track_name(&track.name))
        });
        self.frame_state.shown_preview = self.studio.preview();
        let start_notice = self.studio.take_preview_start_notice(self.frame_state.now);
        let browser_rows = self.browser.rows(
            self.frame_state.shown_preview,
            self.studio.generation(),
            self.studio.preview_request(),
        );
        let browser_target = self
            .browser
            .target_text(selected_track.zip(track_name.as_deref()));
        let dock_view = self.build_dock_view(&prepared_docks, &audio_preview, &tool_keys, full);
        let strips = self.mixer_strips();
        let mixer_view = MixerView {
            strips: &strips,
            master: self.studio.audio().map(|_| self.feedback.meter.levels()),
        };
        let grid =
            (open && self.nav.page == Page::Launcher).then(|| launcher::Grid::build(&self.studio));
        let hint = self
            .studio
            .audio()
            .is_none()
            .then_some("Audio is not running, so clips cannot be launched.");
        let launcher_view = grid.as_ref().map(|grid| LauncherView {
            tracks: &grid.tracks,
            rows: &grid.rows,
            hint,
        });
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
        let view = ShellView {
            strip: StripView {
                menus: &menus,
                project: &project_name,
                dirty: self.studio.is_dirty(),
                pins: &pin_buttons,
            },
            page: if let (true, Some(detail)) = (full, dock_view.as_ref()) {
                PageView::Detail(detail)
            } else if open && self.nav.page == Page::Mixer {
                PageView::Mixer(&mixer_view)
            } else if let (true, Some(launcher_view)) = (
                open && self.nav.page == Page::Launcher,
                launcher_view.as_ref(),
            ) {
                PageView::Launcher(launcher_view)
            } else if open {
                PageView::Arrangement(&arrangement)
            } else {
                PageView::Start(StartView {
                    opening,
                    primary_key: primary,
                })
            },
            transport: open.then(|| self.transport_view(&texts, &record_elapsed, activity)),
            pages: open.then_some(PagesView {
                pages: &["Arrange", "Mixer", "Launcher"],
                current: match self.nav.page {
                    Page::Arrange => 0,
                    Page::Mixer => 1,
                    Page::Launcher => 2,
                },
                details: &details,
                browser: self.browser.open,
            }),
            inspector: inspector.as_ref().map(record::InspectorData::view),
            browser: (open && self.browser.open).then(|| BrowserView {
                rows: &browser_rows,
                target: &browser_target,
                can_insert: self.browser.can_insert(selected_track),
                can_sample: self.browser.chosen_asset().is_some()
                    && self.detail.devices.sample_target().is_some(),
                earlier: self.browser.has_earlier(),
                later: self.browser.has_later(),
                message: self.studio.preview_volume_notice().or(start_notice),
                volume: browser::preview_volume(&self.studio),
            }),
            dock: dock_view.filter(|_| !full),
            status: StatusView {
                project: if open {
                    &project_name
                } else {
                    "No project open"
                },
                busy: busy.as_ref().map(|(text, _, _)| text.as_str()),
                progress: busy.as_ref().and_then(|(_, progress, _)| *progress),
                cancelable: busy.as_ref().is_some_and(|(_, _, cancelable)| *cancelable),
                message: note,
                audio: audio
                    .as_ref()
                    .map(|(text, tone)| AudioChip { text, tone: *tone }),
            },
        };
        let covered = !self.modals.overlays.is_empty()
            || self.modals.context.is_some()
            || self.shell.strip.open.is_some()
            || self.command_bar.is_open();
        ui.gate_wheel(!covered);
        self.shell.browser.ask = Some(if open {
            BrowserAsk::NotConfigured
        } else {
            BrowserAsk::NoProject
        });
        let output = ui.shell(area, &view, &mut self.shell, &mut self.view.state);
        self.frame_state.shown_chip.clone_from(&audio);
        if let Some(arranged) = &output.arrangement {
            for &(row, rect) in &arranged.headers {
                if let Some(track) = self.studio.project().tracks().get(row) {
                    let meter_rect = Rect::new(
                        (rect.right() - 10.0).max(rect.x),
                        rect.y + 4.0,
                        6.0_f32.min(rect.width),
                        (rect.height - 8.0).max(0.0),
                    );
                    ui.register_telemetry_slot(
                        SlotId(track.id.0),
                        meter_rect,
                        TelemetrySlotKind::MeterVertical,
                    );
                }
            }
            self.draw_rename(ui, arranged);
        }
        output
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
            let files = plural(jobs.importing as usize, "import");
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
            let late = plural(status.deadline_misses as usize, "late callback");
            return Some((format!("{rate}, {late}"), Tone::Warning));
        }
        Some((format!("Audio {rate}").trim().to_owned(), Tone::Info))
    }
}
