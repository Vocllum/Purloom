use purloom_core::{Project, Track, TrackId};
use purloom_gfx::{Color, Rect};
use purloom_ui::views::{
    shell_layout_for, ConfirmButton, ConfirmView, InputView, InspectorPanelAction,
    InspectorPanelView, RecordPhase, SelectionView, ShellParts, Tone,
};
use purloom_ui::{ButtonKind, MenuItem, ToastKind, Ui, MAX_MENU_ITEMS};

use super::names::{display_text, track_color, track_color_name, track_name};
use super::{plural, Overlay, Workbench, DIALOG};
use crate::studio::{
    FolderUse, InputChannels, InputRoute, Need, RecordingActivity, RecordingError,
    RecordingInputChoice, RecordingInputChoices, RecordingPhase, Request, Studio, StudioEvent,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wiring {
    Mono(u16),
    Stereo(u16, u16),
}

impl Wiring {
    fn channels(self) -> InputChannels {
        match self {
            Self::Mono(channel) => InputChannels::Mono(channel),
            Self::Stereo(left, right) => InputChannels::Stereo([left, right]),
        }
    }

    fn label(self) -> String {
        match self {
            Self::Mono(channel) => format!("Mono {}", u32::from(channel) + 1),
            Self::Stereo(left, right) => {
                format!("Stereo {}+{}", u32::from(left) + 1, u32::from(right) + 1)
            }
        }
    }
}

fn wirings(channels: u16) -> Vec<Wiring> {
    let pairs = (0..channels / 2).map(|pair| Wiring::Stereo(2 * pair, 2 * pair + 1));
    let singles = (0..channels).map(Wiring::Mono);
    pairs.chain(singles).take(MAX_MENU_ITEMS).collect()
}

fn usable(device: &&RecordingInputChoice) -> bool {
    device.channels.is_ok()
}

fn channel_count(device: &RecordingInputChoice) -> Option<u16> {
    device.channels.as_ref().ok().copied()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reach {
    #[default]
    Shown,
    Widen,
    CloseBrowser,
    ShowFromView,
    CloseBrowserThenView,
    WidenThenView,
}

impl Reach {
    fn point(self, shown: &str, cause: &str) -> String {
        let how = match self {
            Self::Shown => return shown.to_owned(),
            Self::Widen => "Widen the window to show the Inspector.",
            Self::CloseBrowser => "Close the Browser to show the Inspector.",
            Self::ShowFromView => "Choose View > Inspector.",
            Self::CloseBrowserThenView => "Close the Browser, then choose View > Inspector.",
            Self::WidenThenView => "Widen the window, then choose View > Inspector.",
        };
        format!("{cause} {how}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    NotListed,
    NotBuilt,
    Unavailable(String),
    NoDevice,
    CannotRecord { device: String, reason: String },
    ChooseInput,
}

impl Refusal {
    pub(super) fn text(&self, reach: Reach) -> String {
        match self {
            Self::NotListed => reach.point(
                "The audio inputs have not been listed yet. Press Refresh in the Inspector.",
                "Inputs not listed yet.",
            ),
            Self::NotBuilt => "This build has no audio input, so it cannot record.".to_owned(),
            Self::Unavailable(reason) => {
                format!("Audio input is unavailable: {}", display_text(reason))
            }
            Self::NoDevice => reach.point(
                "No audio input device was found. Connect one and press Refresh.",
                "No audio input.",
            ),
            Self::CannotRecord { device, reason } => format!(
                "No audio input can record ({}: {}).",
                display_text(device),
                display_text(reason)
            ),
            Self::ChooseInput => reach.point(
                "Choose an audio input in the Inspector.",
                "Choose an input.",
            ),
        }
    }
}

const NO_TARGET: &str = "Select exactly one track to record into.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Text(String),
    Input,
    Target,
}

pub(super) struct Shown {
    pub device: String,
    pub devices: Vec<MenuItem>,
    pub channels: String,
    pub channel_choices: Vec<MenuItem>,
}

#[derive(Default)]
pub(super) struct Input {
    choices: Option<RecordingInputChoices>,
    device: Option<String>,
    wiring: Option<Wiring>,
}

impl Input {
    pub(super) fn loaded(&self) -> bool {
        self.choices.is_some()
    }

    pub(super) fn refresh(&mut self, studio: &mut Studio) {
        self.choices = Some(studio.recording_input_choices());
        self.settle();
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    fn listed(&self) -> &[RecordingInputChoice] {
        match &self.choices {
            Some(RecordingInputChoices::Devices(devices)) => devices,
            _ => &[],
        }
    }

    fn chosen(&self) -> Option<&RecordingInputChoice> {
        let id = self.device.as_ref()?;
        self.listed().iter().find(|device| &device.id == id)
    }

    fn settle(&mut self) {
        let devices = self.listed();
        let kept = self.device.as_ref().and_then(|id| {
            devices
                .iter()
                .filter(usable)
                .find(|device| &device.id == id)
        });
        let found = kept
            .or_else(|| {
                devices
                    .iter()
                    .filter(usable)
                    .find(|device| device.is_default)
            })
            .or_else(|| devices.iter().find(|device| device.channels.is_ok()));
        let (device, count) = match found {
            Some(found) => (Some(found.id.clone()), channel_count(found)),
            None => (None, None),
        };
        if device != self.device {
            self.wiring = None;
        }
        self.device = device;
        let current = self.wiring;
        self.wiring = count.and_then(|count| {
            let options = wirings(count);
            current
                .filter(|wiring| options.contains(wiring))
                .or_else(|| options.first().copied())
        });
    }

    pub(super) fn pick_device(&mut self, index: usize) {
        let Some(device) = self
            .listed()
            .get(index)
            .filter(|device| device.channels.is_ok())
        else {
            return;
        };
        let id = device.id.clone();
        self.device = Some(id);
        self.wiring = None;
        self.settle();
    }

    pub(super) fn pick_wiring(&mut self, index: usize) {
        let count = self.chosen().and_then(channel_count);
        if let Some(wiring) = count.and_then(|count| wirings(count).get(index).copied()) {
            self.wiring = Some(wiring);
        }
    }

    pub(super) fn route(&self) -> Result<InputRoute, Refusal> {
        match &self.choices {
            None => Err(Refusal::NotListed),
            Some(RecordingInputChoices::NotBuilt) => Err(Refusal::NotBuilt),
            Some(RecordingInputChoices::Unavailable(reason)) => {
                Err(Refusal::Unavailable(reason.clone()))
            }
            Some(RecordingInputChoices::Devices(_)) => {
                let (Some(device), Some(wiring)) = (self.chosen(), self.wiring) else {
                    return Err(self.no_usable_input());
                };
                Ok(InputRoute {
                    device_id: device.id.clone(),
                    channels: wiring.channels(),
                })
            }
        }
    }

    fn no_usable_input(&self) -> Refusal {
        let Some(first) = self.listed().first() else {
            return Refusal::NoDevice;
        };
        match &first.channels {
            Err(reason) => Refusal::CannotRecord {
                device: first.description.clone(),
                reason: reason.clone(),
            },
            Ok(_) => Refusal::ChooseInput,
        }
    }

    pub(super) fn device_name(&self) -> Option<String> {
        self.chosen()
            .map(|device| display_text(&device.description))
    }

    pub(super) fn wiring_label(&self) -> Option<String> {
        self.wiring.map(Wiring::label)
    }

    pub(super) fn shown(&self) -> Shown {
        let selected = self.device.as_deref();
        let devices = self
            .listed()
            .iter()
            .map(|device| {
                let name = display_text(&device.description);
                let label = match (&device.channels, device.is_default) {
                    (Err(reason), _) => format!("{name} ({})", display_text(reason)),
                    (Ok(_), true) => format!("{name} (default)"),
                    (Ok(_), false) => name,
                };
                MenuItem {
                    label,
                    shortcut: None,
                    enabled: device.channels.is_ok(),
                    checked: Some(selected == Some(device.id.as_str())),
                    separator_after: false,
                }
            })
            .collect();
        let device = match (&self.choices, self.device_name()) {
            (_, Some(name)) => name,
            (None, None) => "Not listed yet".to_owned(),
            (Some(RecordingInputChoices::NotBuilt), None) => {
                "No audio input in this build".to_owned()
            }
            (Some(RecordingInputChoices::Unavailable(_)), None) => {
                "Audio input unavailable".to_owned()
            }
            (Some(RecordingInputChoices::Devices(devices)), None) if devices.is_empty() => {
                "No input device".to_owned()
            }
            (Some(_), None) => "No usable input".to_owned(),
        };
        let options = self
            .chosen()
            .and_then(channel_count)
            .map(wirings)
            .unwrap_or_default();
        let channel_choices = options
            .iter()
            .map(|wiring| MenuItem {
                label: wiring.label(),
                shortcut: None,
                enabled: true,
                checked: Some(Some(*wiring) == self.wiring),
                separator_after: false,
            })
            .collect();
        Shown {
            device,
            devices,
            channels: self.wiring_label().unwrap_or_else(|| "-".to_owned()),
            channel_choices,
        }
    }
}

pub(super) fn phase_of(activity: RecordingActivity) -> RecordPhase {
    match activity {
        RecordingActivity::Idle => RecordPhase::Idle,
        RecordingActivity::Discarding => RecordPhase::Discarding,
        RecordingActivity::Active(status) => match status.phase {
            RecordingPhase::Starting => RecordPhase::Starting,
            RecordingPhase::Recording => RecordPhase::Recording,
            RecordingPhase::Stopping => RecordPhase::Stopping,
            RecordingPhase::Finalizing => RecordPhase::Finalizing,
        },
    }
}

pub(super) fn elapsed_text(frames: u64, rate: u32) -> String {
    if rate == 0 {
        return String::new();
    }
    let tenths = frames.saturating_mul(10) / u64::from(rate);
    format!("{}:{:02}.{}", tenths / 600, (tenths / 10) % 60, tenths % 10)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Then {
    Need(Need),
    Request(Request),
    Close,
}

impl Then {
    pub(super) fn prompt(&self) -> &'static str {
        match self {
            Self::Need(Need::Folder(FolderUse::New)) | Self::Request(Request::New { .. }) => {
                "A recording is running. Stop and keep it, or discard it, before you start a new project."
            }
            Self::Need(_) | Self::Request(Request::Open { .. }) => {
                "A recording is running. Stop and keep it, or discard it, before you open another project."
            }
            Self::Request(_) | Self::Close => {
                "A recording is running. Stop and keep it, or discard it, before Purloom closes."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Asking,
    Waiting,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Gate {
    pub then: Then,
    pub stage: Stage,
}

pub(super) struct InspectorData {
    title: String,
    detail: String,
    swatch: Option<Color>,
    input: Option<Shown>,
    note: String,
    tone: Tone,
}

impl InspectorData {
    pub(super) fn view(&self) -> InspectorPanelView<'_> {
        InspectorPanelView {
            selection: SelectionView {
                title: &self.title,
                detail: &self.detail,
                swatch: self.swatch,
            },
            input: self.input.as_ref().map(|shown| InputView {
                device: &shown.device,
                devices: &shown.devices,
                channels: &shown.channels,
                channel_choices: &shown.channel_choices,
            }),
            note: &self.note,
            tone: self.tone,
        }
    }
}

fn selection_texts(
    project: &Project,
    track: Option<&Track>,
    count: usize,
) -> (String, String, Option<Color>) {
    match (track, count) {
        (Some(track), _) => {
            let audio = project
                .clips()
                .values()
                .filter(|clip| clip.track == track.id)
                .count();
            let notes = project
                .note_clips()
                .values()
                .filter(|clip| clip.track == track.id)
                .count();
            (
                track_name(&track.name),
                format!(
                    "{} \u{b7} {}",
                    track_color_name(track.id),
                    plural(audio + notes, "clip")
                ),
                Some(track_color(track.id)),
            )
        }
        (None, 0) => (
            "No track selected".to_owned(),
            "Click a track name to select it".to_owned(),
            None,
        ),
        (None, count) => (
            format!("{count} tracks selected"),
            "Recording needs exactly one track".to_owned(),
            None,
        ),
    }
}

#[derive(Default)]
pub(super) struct RecordingState {
    pub(super) input: Input,
    pub(super) failure: Option<Failure>,
    pub(super) gate: Option<Gate>,
}

impl Workbench {
    pub(super) fn inspector_data(&mut self, open: bool) -> Option<InspectorData> {
        self.settle_target_refusal();
        if !(open && self.nav.inspector_open) {
            return None;
        }
        let selected = self.single_selected_track();
        if selected.is_some() && !self.recording.input.loaded() {
            self.recording.input.refresh(&mut self.studio);
        }
        let project = self.studio.project();
        let count = self.studio.editor().selection().tracks.len();
        let track = selected.and_then(|id| project.tracks().iter().find(|found| found.id == id));
        let (title, detail, swatch) = selection_texts(project, track, count);
        let (note, tone) = self.recording_note(track);
        Some(InspectorData {
            title,
            detail,
            swatch,
            input: selected.map(|_| self.recording.input.shown()),
            note,
            tone,
        })
    }

    pub fn inspector_selection(&self) -> (String, String) {
        let project = self.studio.project();
        let count = self.studio.editor().selection().tracks.len();
        let track = self
            .single_selected_track()
            .and_then(|id| project.tracks().iter().find(|found| found.id == id));
        let (title, detail, _) = selection_texts(project, track, count);
        (title, detail)
    }

    fn settle_target_refusal(&mut self) {
        if self.recording.failure == Some(Failure::Target) && self.single_selected_track().is_some()
        {
            self.recording.failure = None;
        }
    }

    fn recording_note(&self, track: Option<&Track>) -> (String, Tone) {
        match self.studio.recording_activity() {
            RecordingActivity::Active(status) => {
                let target = self.track_label(status.track);
                let text = match status.phase {
                    RecordingPhase::Starting => {
                        format!("Starting. Waiting for the first audio for {target}.")
                    }
                    RecordingPhase::Recording => {
                        format!("Recording to {target}. Stop keeps the take; Discard drops it.")
                    }
                    RecordingPhase::Stopping | RecordingPhase::Finalizing => {
                        format!("Saving the take to {target}. Discard still drops it.")
                    }
                };
                return (text, Tone::Info);
            }
            RecordingActivity::Discarding => {
                let text =
                    "Discarding the take. Recording and project changes wait until it is gone.";
                return (text.to_owned(), Tone::Info);
            }
            RecordingActivity::Idle => {}
        }
        match &self.recording.failure {
            Some(Failure::Text(text)) => return (text.clone(), Tone::Error),
            Some(Failure::Target) => return (NO_TARGET.to_owned(), Tone::Error),
            Some(Failure::Input) => {
                if let Err(refusal) = self.recording.input.route() {
                    return (refusal.text(self.nav.inspector_reach), Tone::Error);
                }
            }
            None => {}
        }
        let Some(track) = track else {
            let text = "Recording goes to the selected track. Select exactly one track first.";
            return (text.to_owned(), Tone::Info);
        };
        if self.studio.editor().loop_enabled() && self.studio.project().loop_range().is_some() {
            let text = "Turn off the Arranger Loop to record audio.";
            return (text.to_owned(), Tone::Warning);
        }
        match self.recording.input.route() {
            Ok(_) => {
                let device = self.recording.input.device_name().unwrap_or_default();
                let wiring = self.recording.input.wiring_label().unwrap_or_default();
                let target = track_name(&track.name);
                let text =
                    format!("Ready. Record adds a take to {target} from {device}, {wiring}.");
                (text, Tone::Info)
            }
            Err(refusal) => (refusal.text(self.nav.inspector_reach), Tone::Warning),
        }
    }

    pub(super) fn reach_of(&self, area: Rect, open: bool) -> Reach {
        let parts = self.shell_parts(open, self.nav.tab.is_some());
        let fits = |browser: bool| {
            let wanted = ShellParts {
                inspector: true,
                browser,
                ..parts
            };
            shell_layout_for(area, wanted).inspector.width > 0.0
        };
        let shown = parts.inspector && shell_layout_for(area, parts).inspector.width > 0.0;
        let browser_helps = parts.browser && fits(false);
        match (self.nav.inspector_open, shown) {
            (true, true) => Reach::Shown,
            (true, false) if browser_helps => Reach::CloseBrowser,
            (true, false) => Reach::Widen,
            (false, _) if fits(parts.browser) => Reach::ShowFromView,
            (false, _) if browser_helps => Reach::CloseBrowserThenView,
            (false, _) => Reach::WidenThenView,
        }
    }

    pub fn inspector_note(&self) -> String {
        let track = self.single_selected_track().and_then(|id| {
            self.studio
                .project()
                .tracks()
                .iter()
                .find(|found| found.id == id)
        });
        self.recording_note(track).0
    }

    pub fn recording_input_text(&self) -> (String, String) {
        let shown = self.recording.input.shown();
        (shown.device, shown.channels)
    }

    fn track_label(&self, id: TrackId) -> String {
        self.studio
            .project()
            .tracks()
            .iter()
            .find(|track| track.id == id)
            .map_or_else(|| "the track".to_owned(), |track| track_name(&track.name))
    }

    pub(super) fn inspector_action(&mut self, action: InspectorPanelAction) {
        self.frame_state.touched += 1;
        self.recording.failure = None;
        match action {
            InspectorPanelAction::Close => self.nav.inspector_open = false,
            InspectorPanelAction::Device(index) => self.recording.input.pick_device(index),
            InspectorPanelAction::Channels(index) => self.recording.input.pick_wiring(index),
            InspectorPanelAction::Refresh => self.recording.input.refresh(&mut self.studio),
        }
    }

    pub(super) fn toggle_recording(&mut self) {
        self.frame_state.touched += 1;
        match self.studio.recording_activity() {
            RecordingActivity::Idle => self.start_recording_from_inspector(),
            RecordingActivity::Active(status) => {
                if matches!(
                    status.phase,
                    RecordingPhase::Starting | RecordingPhase::Recording
                ) {
                    let _ = self.stop_recording();
                }
            }
            RecordingActivity::Discarding => {
                let text = "The discarded take is still being removed.";
                self.feedback.note(text, Tone::Info, self.frame_state.now);
            }
        }
    }

    pub(super) fn discard_recording(&mut self) {
        self.cancel_recording();
    }

    fn start_recording_from_inspector(&mut self) {
        self.recording.failure = None;
        let Some(track) = self.single_selected_track() else {
            self.recording.failure = Some(Failure::Target);
            self.refusal_shown(NO_TARGET.to_owned());
            return;
        };
        if !self.recording.input.loaded() {
            self.recording.input.refresh(&mut self.studio);
        }
        let route = match self.recording.input.route() {
            Ok(route) => route,
            Err(refusal) => {
                self.input_refused(&refusal);
                return;
            }
        };
        let generation = self.studio.generation();
        if let Err(error) = self.start_recording(generation, track, route) {
            let stale = matches!(
                error,
                RecordingError::InputUnavailable(_) | RecordingError::InvalidInput
            );
            self.recording_refused(&format!("Recording did not start: {error}."));
            if stale {
                self.recording.input.refresh(&mut self.studio);
            }
        }
    }

    fn recording_refused(&mut self, text: &str) {
        let text = display_text(text);
        self.recording.failure = Some(Failure::Text(text.clone()));
        self.refusal_shown(text);
    }

    fn input_refused(&mut self, refusal: &Refusal) {
        let text = display_text(&refusal.text(self.nav.inspector_reach));
        self.recording.failure = Some(Failure::Input);
        self.refusal_shown(text);
    }

    fn refusal_shown(&mut self, text: String) {
        self.feedback
            .toast(&text, ToastKind::Error, self.frame_state.now);
        self.feedback
            .note(text, Tone::Warning, self.frame_state.now);
    }

    pub(super) fn recording_events(&mut self, events: &[StudioEvent]) {
        for event in events {
            let StudioEvent::RecordingFinished {
                generation,
                track,
                result,
            } = event
            else {
                continue;
            };
            if *generation != self.studio.generation() {
                continue;
            }
            self.frame_state.touched += 1;
            match result {
                Ok(clip) => {
                    let seconds = clip.frames as f64 / f64::from(clip.sample_rate.max(1));
                    let text = format!("Recorded {seconds:.1} s on {}", self.track_label(*track));
                    self.recording.failure = None;
                    self.feedback
                        .toast(&text, ToastKind::Info, self.frame_state.now);
                    self.feedback.note(text, Tone::Info, self.frame_state.now);
                }
                Err(RecordingError::Cancelled) => {
                    self.recording.failure = None;
                    let text = "Recording discarded";
                    self.feedback
                        .toast(text, ToastKind::Info, self.frame_state.now);
                    self.feedback.note(text, Tone::Info, self.frame_state.now);
                }
                Err(error) => {
                    let text = display_text(&format!("Recording failed: {error}."));
                    self.recording.failure = Some(Failure::Text(text.clone()));
                    self.feedback
                        .toast(&text, ToastKind::Error, self.frame_state.now);
                    self.feedback.note(text, Tone::Error, self.frame_state.now);
                }
            }
        }
    }

    pub(super) fn recording_blocks(&mut self, then: Then) -> bool {
        let activity = self.studio.recording_activity();
        if activity == RecordingActivity::Idle {
            return false;
        }
        self.frame_state.touched += 1;
        if self.recording.gate.is_some() {
            let text = "Finish the recording first.";
            self.feedback.note(text, Tone::Info, self.frame_state.now);
            return true;
        }
        let stage = if matches!(activity, RecordingActivity::Active(_)) {
            self.modals.overlays.push(Overlay::Recording);
            Stage::Asking
        } else {
            Stage::Waiting
        };
        self.recording.gate = Some(Gate { then, stage });
        true
    }

    pub(super) fn advance_gate(&mut self) -> bool {
        if self.recording.gate.is_none()
            || self.studio.recording_activity() != RecordingActivity::Idle
        {
            return false;
        }
        self.modals
            .overlays
            .retain(|overlay| !matches!(overlay, Overlay::Recording));
        let Some(gate) = self.recording.gate.take() else {
            return false;
        };
        self.frame_state.touched += 1;
        match gate.then {
            Then::Need(need) => self.begin(need),
            Then::Request(request) => {
                self.request(request);
            }
            Then::Close => {
                self.request_close();
            }
        }
        true
    }

    pub(super) fn recording_prompt(&mut self, ui: &mut Ui) {
        let Some(gate) = self
            .recording
            .gate
            .as_ref()
            .filter(|gate| gate.stage == Stage::Asking)
        else {
            return;
        };
        let buttons = [
            ConfirmButton {
                label: "Stop and keep",
                kind: ButtonKind::Primary,
            },
            ConfirmButton {
                label: "Discard",
                kind: ButtonKind::Plain,
            },
            ConfirmButton {
                label: "Keep recording",
                kind: ButtonKind::Plain,
            },
        ];
        let view = ConfirmView {
            title: "Recording in progress",
            body: gate.then.prompt(),
            buttons: &buttons,
            default: 0,
            cancel: 2,
        };
        let Some(chosen) = ui.confirm(DIALOG, &view) else {
            self.modals.overlays.push(Overlay::Recording);
            return;
        };
        self.frame_state.touched += 1;
        match chosen {
            0 => {
                let _ = self.stop_recording();
            }
            1 => {
                self.cancel_recording();
            }
            _ => {
                self.recording.gate = None;
                return;
            }
        }
        if let Some(gate) = &mut self.recording.gate {
            gate.stage = Stage::Waiting;
        }
        let text = "Finishing the recording first.";
        self.feedback.note(text, Tone::Info, self.frame_state.now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: &str, is_default: bool, channels: Result<u16, &str>) -> RecordingInputChoice {
        RecordingInputChoice {
            id: id.to_owned(),
            description: format!("Device {id}"),
            is_default,
            channels: channels.map_err(str::to_owned),
        }
    }

    fn listed(devices: Vec<RecordingInputChoice>) -> Input {
        let mut input = Input {
            choices: Some(RecordingInputChoices::Devices(devices)),
            ..Input::default()
        };
        input.settle();
        input
    }

    #[test]
    fn wirings_offer_the_stereo_pairs_first_and_then_each_mono_input_up_to_the_menu_limit() {
        assert!(wirings(0).is_empty());
        assert_eq!(wirings(1), [Wiring::Mono(0)]);
        assert_eq!(
            wirings(2),
            [Wiring::Stereo(0, 1), Wiring::Mono(0), Wiring::Mono(1)]
        );
        assert_eq!(
            wirings(3),
            [
                Wiring::Stereo(0, 1),
                Wiring::Mono(0),
                Wiring::Mono(1),
                Wiring::Mono(2)
            ]
        );
        assert_eq!(
            wirings(4)[..2],
            [Wiring::Stereo(0, 1), Wiring::Stereo(2, 3)]
        );
        let many = wirings(u16::MAX);
        assert_eq!(many.len(), MAX_MENU_ITEMS);
        assert_eq!(many[0], Wiring::Stereo(0, 1));
    }

    #[test]
    fn wiring_labels_count_channels_from_one() {
        assert_eq!(Wiring::Mono(0).label(), "Mono 1");
        assert_eq!(Wiring::Stereo(2, 3).label(), "Stereo 3+4");
        assert_eq!(Wiring::Mono(u16::MAX).label(), "Mono 65536");
        assert_eq!(
            Wiring::Stereo(1, 0).channels(),
            InputChannels::Stereo([1, 0])
        );
    }

    #[test]
    fn the_default_device_that_can_record_is_chosen_with_its_first_wiring() {
        let input = listed(vec![
            choice("a", false, Ok(2)),
            choice("b", true, Ok(4)),
            choice("c", false, Err("no format")),
        ]);
        let route = input.route().unwrap();
        assert_eq!(route.device_id, "b");
        assert_eq!(route.channels, InputChannels::Stereo([0, 1]));
        let broken_default = listed(vec![choice("a", false, Ok(1)), choice("b", true, Err("x"))]);
        let route = broken_default.route().unwrap();
        assert_eq!(
            (route.device_id.as_str(), route.channels),
            ("a", InputChannels::Mono(0))
        );
    }

    #[test]
    fn a_kept_choice_survives_a_new_listing_until_it_stops_existing_or_fitting() {
        let mut input = listed(vec![choice("a", false, Ok(4)), choice("b", true, Ok(2))]);
        input.pick_device(0);
        input.pick_wiring(3);
        assert_eq!(input.route().unwrap().channels, InputChannels::Mono(1));
        input.choices = Some(RecordingInputChoices::Devices(vec![
            choice("b", true, Ok(2)),
            choice("a", false, Ok(4)),
        ]));
        input.settle();
        let route = input.route().unwrap();
        assert_eq!(
            (route.device_id.as_str(), route.channels),
            ("a", InputChannels::Mono(1))
        );
        input.choices = Some(RecordingInputChoices::Devices(vec![choice(
            "a",
            false,
            Ok(1),
        )]));
        input.settle();
        assert_eq!(input.route().unwrap().channels, InputChannels::Mono(0));
        input.choices = Some(RecordingInputChoices::Devices(vec![choice(
            "z",
            false,
            Ok(2),
        )]));
        input.settle();
        assert_eq!(input.route().unwrap().device_id, "z");
    }

    #[test]
    fn a_device_that_cannot_record_is_not_picked_and_the_choice_stays() {
        let mut input = listed(vec![choice("a", true, Ok(2)), choice("b", false, Err("x"))]);
        input.pick_device(1);
        input.pick_device(7);
        assert_eq!(input.route().unwrap().device_id, "a");
        input.pick_wiring(99);
        assert_eq!(
            input.route().unwrap().channels,
            InputChannels::Stereo([0, 1])
        );
    }

    #[test]
    fn every_kind_of_listing_that_cannot_record_has_its_own_reason() {
        assert!(Input::default()
            .route()
            .unwrap_err()
            .text(Reach::Shown)
            .contains("not been listed"));
        let reason = |choices| {
            Input {
                choices: Some(choices),
                ..Input::default()
            }
            .route()
            .unwrap_err()
            .text(Reach::Shown)
        };
        assert!(reason(RecordingInputChoices::NotBuilt).contains("no audio input"));
        assert!(reason(RecordingInputChoices::Unavailable("x".to_owned())).ends_with("x"));
        assert!(
            reason(RecordingInputChoices::Devices(Vec::new())).contains("No audio input device")
        );
        let broken = RecordingInputChoices::Devices(vec![choice("a", true, Err("no format"))]);
        assert!(reason(broken).contains("Device a: no format"));
    }

    #[test]
    fn a_refusal_that_needs_the_inspector_names_a_way_to_reach_it_when_it_is_not_on_screen() {
        let hidden = [
            Reach::Widen,
            Reach::CloseBrowser,
            Reach::ShowFromView,
            Reach::CloseBrowserThenView,
            Reach::WidenThenView,
        ];
        for refusal in [Refusal::NotListed, Refusal::NoDevice, Refusal::ChooseInput] {
            let shown = refusal.text(Reach::Shown);
            assert!(shown.contains("Inspector") || shown.contains("Refresh"));
            for reach in hidden {
                let text = refusal.text(reach);
                assert!(!text.contains("Refresh"), "{text}");
                assert!(text.contains("Inspector"), "{text}");
                assert!(
                    ["Widen the window", "Close the Browser", "View > Inspector"]
                        .iter()
                        .any(|way| text.contains(way)),
                    "{text}"
                );
            }
        }
        let others = [
            Refusal::NotBuilt,
            Refusal::Unavailable("x".to_owned()),
            Refusal::CannotRecord {
                device: "d".to_owned(),
                reason: "r".to_owned(),
            },
        ];
        for refusal in others {
            for reach in hidden {
                assert_eq!(refusal.text(reach), refusal.text(Reach::Shown));
            }
        }
    }

    #[test]
    fn the_menus_mark_the_current_choice_and_disable_what_cannot_record() {
        let input = listed(vec![
            choice("a", true, Ok(2)),
            choice("b", false, Err("no format")),
        ]);
        let shown = input.shown();
        assert_eq!(shown.device, "Device a");
        assert_eq!(shown.channels, "Stereo 1+2");
        let labels: Vec<_> = shown
            .devices
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["Device a (default)", "Device b (no format)"]);
        let enabled: Vec<_> = shown.devices.iter().map(|item| item.enabled).collect();
        assert_eq!(enabled, [true, false]);
        let checked: Vec<_> = shown
            .channel_choices
            .iter()
            .map(|item| item.checked)
            .collect();
        assert_eq!(checked, [Some(true), Some(false), Some(false)]);
    }

    #[test]
    fn the_elapsed_time_counts_tenths_without_rounding_up() {
        assert_eq!(elapsed_text(0, 44_100), "0:00.0");
        assert_eq!(elapsed_text(44_100 * 3 + 4_410, 44_100), "0:03.1");
        assert_eq!(elapsed_text(44_100 * 61 + 22_050, 44_100), "1:01.5");
        assert_eq!(elapsed_text(44_100 * 60 - 1, 44_100), "0:59.9");
        assert!(elapsed_text(u64::MAX, 1).ends_with(".5"));
        assert_eq!(elapsed_text(10, 0), "");
    }

    #[test]
    fn the_prompt_names_what_waits_for_the_recording() {
        let folder = std::path::PathBuf::from("x");
        let new = Then::Request(Request::New {
            folder: folder.clone(),
        });
        assert!(new.prompt().ends_with("start a new project."));
        assert!(Then::Need(Need::Folder(FolderUse::New))
            .prompt()
            .ends_with("start a new project."));
        assert!(Then::Need(Need::Folder(FolderUse::Open))
            .prompt()
            .ends_with("open another project."));
        assert!(Then::Request(Request::Open { folder })
            .prompt()
            .ends_with("open another project."));
        assert!(Then::Close.prompt().ends_with("before Purloom closes."));
        assert!(Then::Request(Request::Close)
            .prompt()
            .ends_with("before Purloom closes."));
    }
}
