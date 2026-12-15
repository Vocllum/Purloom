use std::collections::BTreeSet;

use purloom_core::{AssetId, Clip, Project, TrackId};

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
    let audible_clip = |clip: &Clip| {
        tracks.contains(&clip.track)
            && !project
                .clip_mix_props(clip.id)
                .is_some_and(|props| props.muted)
    };
    let assets: BTreeSet<AssetId> = project
        .clips()
        .values()
        .filter(|clip| audible_clip(clip))
        .map(|clip| clip.asset)
        .collect();
    diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.severity == Severity::Error
                && match diagnostic.subject {
                    Subject::Track(id) => tracks.contains(&id),
                    Subject::Clip(id) => project.clips().get(&id).is_some_and(audible_clip),
                    Subject::Asset(id) => assets.contains(&id),
                    Subject::Device(id) => project
                        .owner_track(id)
                        .is_some_and(|track| tracks.contains(&track)),
                }
        })
        .collect()
}
