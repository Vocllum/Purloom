use std::collections::BTreeSet;

use purloom_core::AssetId;
use purloom_gfx::Rect;
use purloom_ui::views::Tone;
use purloom_ui::{Event, Ui};

use super::nav::{Page, Tab};
use super::{FrameOutput, Workbench};
use crate::editor::{ActionId, AppAction};
use crate::lifecycle::Generation;
use crate::studio::{BrowserId, Polled, PreviewState, StudioEvent};
use crate::PlaybackState;

#[derive(Default)]
pub(super) struct InputGate {
    pub(super) reported_shortcut_notices: BTreeSet<String>,
    pub(super) lost_file_drop: bool,
    pub(super) drop_capture: bool,
    pub(super) hovering: usize,
    pub(super) backlog: Vec<Event>,
    pub(super) handed: Vec<StudioEvent>,
}

pub(super) struct FrameState {
    pub(super) content: f64,
    pub(super) seen: (Generation, u64),
    pub(super) opening: Option<String>,
    pub(super) noted_until: Option<f64>,
    pub(super) shown_chip: Option<(String, Tone)>,
    pub(super) shown_preview: Option<(AssetId, PreviewState)>,
    pub(super) shown_pins: Vec<ActionId>,
    pub(super) hovered_note_tool: Option<purloom_ui::views::NotesTool>,
    pub(super) esc_pressed: bool,
    pub(super) drag_cancelled_on_escape: bool,
    pub(super) touched: u64,
    pub(super) now: f64,
    pub(super) last: Option<FrameOutput>,
}

impl FrameState {
    pub(super) fn new(content: f64, seen: (Generation, u64)) -> Self {
        Self {
            content,
            seen,
            opening: None,
            noted_until: None,
            shown_chip: None,
            shown_preview: None,
            shown_pins: Vec::new(),
            hovered_note_tool: None,
            esc_pressed: false,
            drag_cancelled_on_escape: false,
            touched: 0,
            now: 0.0,
            last: None,
        }
    }
}

impl Workbench {
    pub(super) fn mixer_visible(&self) -> bool {
        self.studio.is_open()
            && self.nav.page == Page::Mixer
            && !(self.nav.tab.is_some() && self.nav.full)
    }

    pub(super) fn arrange_visible(&self) -> bool {
        self.studio.is_open()
            && self.nav.page == Page::Arrange
            && !(self.nav.tab.is_some() && self.nav.full)
    }

    fn audio_playing(&self) -> bool {
        self.studio.audio().is_some_and(|status| status.playing)
    }

    fn metering(&self) -> bool {
        let running = self
            .studio
            .audio()
            .is_some_and(|status| status.state == PlaybackState::Running);
        if !running {
            return false;
        }
        self.mixer_visible() || (self.arrange_visible() && self.audio_playing())
    }

    fn meter_wake(&mut self, now: f64) -> Option<f64> {
        if !self.metering() {
            if !self.arrange_visible() || !self.feedback.tracks.moving() {
                self.feedback.tracks.clear();
            }
            return None;
        }
        let studio = &self.studio;
        Some(self.feedback.tracks.watch(now, || studio.track_peaks()))
    }

    fn feed_track_meters(&mut self) {
        let should_feed = self.mixer_visible()
            || (self.arrange_visible() && (self.audio_playing() || self.feedback.tracks.moving()));
        if !should_feed {
            self.feedback.tracks.clear();
            return;
        }
        let readings = self.studio.track_peaks();
        self.feedback.tracks.feed(self.frame_state.now, &readings);
    }

    pub fn poll(&mut self, now: f64) -> Polled {
        self.frame_state.now = now;
        let mut polled = self.studio.poll(now);
        if self.advance_gate() {
            polled = self.studio.poll(now);
        }
        self.sync_after_poll();
        self.save_due_preferences(now);
        if polled.exit {
            self.flush_preferences();
        }
        let wake_at = self
            .meter_wake(now)
            .into_iter()
            .chain(polled.wake_at)
            .chain(self.frame_state.noted_until.filter(|until| *until > now))
            .chain(self.preference_deadline())
            .reduce(f64::min);
        Polled {
            wants_frame: polled.wants_frame || self.animating(),
            wake_at,
            ..polled
        }
    }

    pub(super) fn sync_after_poll(&mut self) {
        self.follow();
        self.pump();
        self.sync_auto_record_transport();
        if !self.studio.jobs().opening {
            self.frame_state.opening = None;
        }
    }

    pub fn frame(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) -> FrameOutput {
        self.frame_state.now = ui.now();
        self.frame_state.esc_pressed = events.iter().any(|event| {
            matches!(
                event,
                Event::Key {
                    key: purloom_ui::Key::Escape,
                    pressed: true,
                    ..
                }
            )
        });
        self.frame_state.drag_cancelled_on_escape = false;
        self.sync_ui_theme(ui);
        self.show_preference_notices();
        let modal = self.command_bar.begin_frame();
        let before = self.frame_state.touched;
        self.studio.poll_waveforms();
        self.follow();
        self.sync_auto_record_transport();
        self.prune_shell_nav();
        if self
            .modals
            .context
            .as_ref()
            .is_some_and(|menu| menu.keep_open)
            && !self.dock_is_notes()
        {
            self.modals.context = None;
        }
        let open = self.studio.is_open();
        let dock_clip = self
            .nav
            .dock
            .filter(|_| self.nav.tab == Some(Tab::Clip))
            .filter(|id| {
                let project = self.studio.project();
                project.clips().contains_key(id) || project.note_clip(*id).is_some()
            });
        if self.nav.tab == Some(Tab::Clip) && dock_clip.is_none() {
            if self
                .frame_state
                .last
                .as_ref()
                .is_some_and(|frame| frame.notes.is_some())
            {
                self.release_notes_capture();
            }
            self.nav.dock = None;
            self.nav.tab = None;
            self.nav.full = false;
            self.detail.note_editor.close();
        }
        if let Some(track) = self.current_track() {
            self.nav.last_track = Some(track);
        }
        self.detail.note_clips.prune(self.studio.project());
        self.detail.note_editor.prune(self.studio.project());
        if open && self.browser.open {
            self.browser.refresh(&self.studio, &self.plugins);
        }
        self.end_unreachable_preview(open);
        let layout = self.solve_shell_layout(area, open);
        self.nav.inspector_reach = self.reach_of(area, open);
        self.guard_devices(open, &layout);
        self.guard_audio(open, &layout);
        let arrange_rows = self.arrange_rows_rect(ui, layout.page);
        let width = f64::from(arrange_rows.width.max(1.0));
        self.view.fit(self.frame_state.content, width);
        self.hold_playhead(width);
        self.reveal(arrange_rows.height);
        if self.studio.audio().is_some() {
            let peaks = self.studio.take_peaks();
            self.feedback.meter.feed(self.frame_state.now, peaks);
        }
        self.feed_track_meters();
        let finishing_tool_change = self.detail.pending_note_tool.is_some();
        if !modal {
            self.route_dock_focus(ui, events);
        }
        let frame_out = self.paint_shell(ui, area, dock_clip, open, width, finishing_tool_change);
        self.frame_state.hovered_note_tool = frame_out.hovered_note_tool;
        self.detail.shown_note_tool = self.detail.note_editor.tool;
        let shown_clip = dock_clip.filter(|_| frame_out.notes.is_some());
        self.detail.notes_have_capture =
            shown_clip.is_some() && ui.notes_grid_or_lane_has_capture();
        let arrangement = frame_out.arrangement;
        let notes = frame_out.notes;
        let layout = frame_out.layout;
        let button_tool = frame_out.button_tool;
        if shown_clip.is_some() && shown_clip != self.notes_clip() {
            self.release_notes_capture();
        } else if let Some(tool) = button_tool {
            self.perform(AppAction::SetNotesTool(tool), self.context(width));
        }
        if modal {
            self.command_bar_pass(ui, layout.transport.bottom(), events, width);
        } else {
            self.drops(events);
        }
        self.overlay_pass(ui, area, layout, events, width, modal);
        if !modal {
            self.route_keys(ui, events, width);
        }
        self.pump();
        if finishing_tool_change {
            if let Some(tool) = self.detail.pending_note_tool.take() {
                self.detail.note_editor.tool = tool;
                self.frame_state.touched += 1;
            }
        } else if self.detail.pending_note_tool.is_some() {
            ui.cancel_capture();
        }
        if std::mem::take(&mut self.input_gate.drop_capture) {
            ui.cancel_capture();
        }
        self.sync_preferences();
        let frame = FrameOutput {
            changed: self.frame_state.touched != before,
            arrangement,
            notes,
            layout,
        };
        self.frame_state.last = Some(frame.clone());
        frame
    }

    fn end_unreachable_preview(&mut self, open: bool) {
        if let Some((asset, _)) = self.studio.preview() {
            let listed = open
                && self.browser.open
                && self
                    .browser
                    .entries()
                    .iter()
                    .any(|entry| entry.id == BrowserId::Asset(asset));
            if !listed {
                self.studio.stop_preview();
                self.frame_state.touched += 1;
            }
            return;
        }
        if let Some((path, _)) = self.studio.preview_file_path() {
            let listed = open && self.browser.open && self.browser.has_local_sample(path);
            if !listed {
                self.studio.stop_preview();
                self.frame_state.touched += 1;
            }
        }
    }

    fn hold_playhead(&mut self, width: f64) {
        if !self.nav.follow {
            return;
        }
        if let Some(status) = self.studio.audio().filter(|status| status.playing) {
            let tick = status.position.0 as f64;
            self.view.viewport = self.view.viewport.follow(tick, width);
        }
    }
}
