use std::collections::BTreeSet;

use purloom_core::{AssetId, Clip, Project, TrackId};

use crate::{routed_audible, Diagnostic, Severity, Subject};

/// The Error-level diagnostics whose subject can be heard, including solo-safe buses unless explicitly muted.
pub fn audible_errors<'a>(project: &Project, diagnostics: &'a [Diagnostic]) -> Vec<&'a Diagnostic> {
    if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return Vec::new();
    }
    let mut unpicked: BTreeSet<_> = project
        .take_lanes()
        .values()
        .filter_map(|lane| lane.source_clip)
        .collect();
    for lane in project.take_lanes().values() {
        for &(start, end, clip) in &lane.active_ranges {
            if start < end {
                unpicked.remove(&clip);
            }
        }
    }
    let any_solo = project.tracks().iter().any(|track| track.mix.solo);
    let heard: Vec<_> = project
        .tracks()
        .iter()
        .filter(|track| routed_audible(track, any_solo))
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
        .filter(|clip| audible_clip(clip) && !unpicked.contains(&clip.id))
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
