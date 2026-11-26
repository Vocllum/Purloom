use purloom_core::{ClipId, DeviceId, LoopRange, Project, Tick, Track, TrackId};
use purloom_ui::timeline::position_text;
use purloom_ui::views::{AskQuestion, AskUnavailable, AskView, ContextTarget};

use super::{devices, format_tempo, names, notes, plural, Tab, Workbench};
use crate::studio::Studio;
use crate::timeline_map::meters_for_ui;

pub(super) enum Ask {
    CommandBarSelection,
    ContextTarget(Option<Target>),
    BrowserSearch { question: String },
}

impl Ask {
    pub(super) fn question(&self) -> AskQuestion<'_> {
        match self {
            Self::BrowserSearch { question } => AskQuestion::Browser(question),
            _ => AskQuestion::Editable,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    Track(TrackId),
    Clip(ClipId),
    Range(LoopRange),
    Device(DeviceId),
}

impl Target {
    pub(super) fn context(project: &Project, target: ContextTarget) -> Option<Self> {
        match target {
            ContextTarget::Clip(id) => Some(Self::Clip(ClipId(id))),
            ContextTarget::Track(row) => Some(Self::Track(project.tracks().get(row)?.id)),
            ContextTarget::Empty { .. } => None,
        }
    }
}

pub(super) struct Preview {
    scope: String,
    sends: String,
    unavailable: AskUnavailable,
}

impl Preview {
    pub(super) fn view<'a>(&'a self, question: AskQuestion<'a>) -> AskView<'a> {
        AskView {
            question,
            scope: &self.scope,
            sends: &self.sends,
            unavailable: self.unavailable,
        }
    }
}

fn track(project: &Project, id: TrackId) -> Option<&Track> {
    project.tracks().iter().find(|track| track.id == id)
}

fn bars(project: &Project, start: Tick, end: Tick) -> String {
    let meters = meters_for_ui(project.meter_map());
    let start = position_text(start.0, &meters);
    let end = position_text(end.0.saturating_sub(1), &meters);
    let first = start.split('.').next().unwrap_or(&start);
    let last = end.split('.').next().unwrap_or(&end);
    format!("bars {first}–{last}")
}

impl Workbench {
    fn selected_ask_target(&self) -> Option<Target> {
        let project = self.project();
        if self.focus_dock {
            if self.tab == Some(Tab::Devices) {
                if let Some(id) = self
                    .devices
                    .active
                    .filter(|id| project.device(*id).is_some())
                {
                    return Some(Target::Device(id));
                }
            } else if self.dock_is_notes() {
                let clip = self.dock.and_then(|id| project.note_clip(id))?;
                if clip
                    .notes()
                    .iter()
                    .any(|note| self.note_editor.selection.contains(&note.id))
                {
                    return Some(Target::Clip(clip.id));
                }
            }
        }
        let selection = self.editor().selection();
        if !selection.clips.is_empty() || !self.note_clips.is_clear() {
            return self.single_selected_clip().map(Target::Clip);
        }
        if !selection.tracks.is_empty() {
            return self.single_selected_track().map(Target::Track);
        }
        if self.editor().loop_enabled() {
            return project.loop_range().map(Target::Range);
        }
        None
    }

    fn ask_scope(&self, target: Target) -> Option<(String, bool)> {
        let project = self.project();
        match target {
            Target::Track(id) => Some((
                format!("Track: {}", names::track_name(&track(project, id)?.name)),
                false,
            )),
            Target::Clip(id) => {
                if let Some(clip) = project.note_clip(id) {
                    let name = names::track_name(&track(project, clip.track)?.name);
                    let span = bars(project, clip.start, Tick(clip.start.0 + clip.length.0));
                    let count = clip.notes().len();
                    return Some((
                        format!("{name} › Note clip · {span} · {}", plural(count, "note")),
                        true,
                    ));
                }
                let clip = project.clips().get(&id)?;
                let name = names::track_name(&track(project, clip.track)?.name);
                let span = bars(project, clip.start, project.clip_end(id)?);
                Some((format!("{name} › Audio clip · {span}"), false))
            }
            Target::Range(range) => Some((bars(project, range.start, range.end), false)),
            Target::Device(id) => Some((devices::device_name(project.device(id)?), false)),
        }
    }

    pub(super) fn ask_unavailable(&self) -> AskUnavailable {
        if self.studio.is_open()
            && self
                .selected_ask_target()
                .and_then(|target| self.ask_scope(target))
                .is_some()
        {
            AskUnavailable::NotConfigured
        } else {
            AskUnavailable::NoSelection
        }
    }

    pub(super) fn ask_preview(&self, ask: &Ask) -> Preview {
        let project = self.project();
        let mut sends = "Question".to_owned();
        if self.studio.is_open() {
            let bpm = format_tempo(project.tempo_map().tempo_at(Tick::ZERO).bpm());
            sends.push_str(&format!(" · tempo {bpm} BPM"));
        }
        if matches!(ask, Ask::BrowserSearch { .. }) {
            let scope = self
                .single_selected_track()
                .filter(|id| {
                    self.editor().selection().clips.is_empty()
                        && (self.note_clips.is_clear()
                            || self.note_clips.implicit_track() != Some(*id))
                })
                .and_then(|id| track(project, id))
                .map_or_else(
                    || "Target: a new track".to_owned(),
                    |target| {
                        let kind = if notes::has_instrument(project, target.id) {
                            "instrument track"
                        } else {
                            "audio track"
                        };
                        sends.push_str(&format!(" · {kind}"));
                        format!("Target: {}", names::track_name(&target.name))
                    },
                );
            let (devices, presets) = Studio::ask_factory_catalogue();
            if !devices.is_empty() {
                sends.push_str(&format!(" · {devices}"));
            }
            if !presets.is_empty() {
                sends.push_str(&format!(" · presets: {presets}"));
            }
            return Preview {
                scope,
                sends,
                unavailable: AskUnavailable::NotConfigured,
            };
        }
        let target = match ask {
            Ask::CommandBarSelection => self.selected_ask_target(),
            Ask::ContextTarget(target) => *target,
            Ask::BrowserSearch { .. } => None,
        };
        if let Some((scope, midi)) = target.and_then(|target| self.ask_scope(target)) {
            if midi {
                sends.push_str(" · MIDI notes");
            }
            Preview {
                scope,
                sends,
                unavailable: AskUnavailable::NotConfigured,
            }
        } else {
            Preview {
                scope: "No selection".to_owned(),
                sends,
                unavailable: AskUnavailable::NoSelection,
            }
        }
    }
}
