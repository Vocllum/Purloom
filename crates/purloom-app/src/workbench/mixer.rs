use std::collections::BTreeSet;

use purloom_core::{Project, TrackId};
use purloom_ui::views::{ArrangementAction, MixStrip, MixerAction};

use super::devices::device_name;
use super::feedback::TrackMeters;
use super::names::{track_color, track_name};
use super::notes::has_instrument;
use crate::studio::Studio;
use crate::MidiRouting;

fn arm_note(routing: MidiRouting) -> Option<&'static str> {
    match routing {
        MidiRouting::Unarmed => None,
        MidiRouting::Pending => Some("MIDI waiting"),
        MidiRouting::NoInstrument => Some("MIDI: no instrument"),
        MidiRouting::Routed => Some("MIDI routed"),
        MidiRouting::Unavailable => Some("MIDI: no input"),
    }
}

pub(super) fn strips(
    studio: &Studio,
    selected: &BTreeSet<TrackId>,
    meters: &TrackMeters,
) -> Vec<MixStrip> {
    let project = studio.project();
    let armed = studio.armed_midi_track();
    let routing = studio.midi_routing();
    project
        .tracks()
        .iter()
        .map(|track| {
            let is_armed = armed == Some(track.id);
            MixStrip {
                name: track_name(&track.name),
                color: track_color(track.id),
                selected: selected.contains(&track.id),
                gain: track.mix.gain,
                pan: track.mix.pan,
                mute: track.mix.mute,
                solo: track.mix.solo,
                armed: is_armed,
                can_arm: has_instrument(project, track.id),
                arm_note: is_armed
                    .then(|| arm_note(routing))
                    .flatten()
                    .map(str::to_owned),
                devices: track.devices.iter().map(device_name).collect(),
                level_db: meters.levels(track.id),
            }
        })
        .collect()
}

pub(super) fn arrangement_action(action: MixerAction) -> Option<ArrangementAction> {
    Some(match action {
        MixerAction::Select { track, modifiers } => {
            ArrangementAction::ClickTrack { track, modifiers }
        }
        MixerAction::Gain { track, gain, phase } => {
            ArrangementAction::SetGain { track, gain, phase }
        }
        MixerAction::Pan { track, pan, phase } => ArrangementAction::SetPan { track, pan, phase },
        MixerAction::Mute(track) => ArrangementAction::ToggleMute { track },
        MixerAction::Solo { track, modifiers } => {
            ArrangementAction::ToggleSolo { track, modifiers }
        }
        MixerAction::Arm(_) | MixerAction::Devices(_) => return None,
    })
}

pub(super) fn track_at(project: &Project, row: usize) -> Option<TrackId> {
    project.tracks().get(row).map(|track| track.id)
}
