use std::collections::BTreeSet;

use purloom_core::{AssetId, DeviceId, Project, TrackId};

use crate::mix::audible;
use crate::{Diagnostic, Severity, Subject};

/// The Error-level diagnostics whose subject can be heard, judged with the mixer's own `audible`.
pub fn audible_errors<'a>(project: &Project, diagnostics: &'a [Diagnostic]) -> Vec<&'a Diagnostic> {
    let any_solo = project.tracks().iter().any(|track| track.mix.solo);
    let heard: Vec<_> = project
        .tracks()
        .iter()
        .filter(|track| audible(any_solo, track.mix.solo, track.mix.mute))
        .collect();
    let tracks: BTreeSet<TrackId> = heard.iter().map(|track| track.id).collect();
    let devices: BTreeSet<DeviceId> = heard
        .iter()
        .flat_map(|track| track.devices.iter().map(|device| device.id))
        .collect();
    let assets: BTreeSet<AssetId> = project
        .clips()
        .values()
        .filter(|clip| tracks.contains(&clip.track))
        .map(|clip| clip.asset)
        .collect();
    diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.severity == Severity::Error
                && match diagnostic.subject {
                    Subject::Track(id) => tracks.contains(&id),
                    Subject::Clip(id) => project
                        .clips()
                        .get(&id)
                        .is_some_and(|clip| tracks.contains(&clip.track)),
                    Subject::Asset(id) => assets.contains(&id),
                    Subject::Device(id) => devices.contains(&id),
                }
        })
        .collect()
}
