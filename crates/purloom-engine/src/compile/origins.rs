use purloom_audio_io::ContentDigest;
use purloom_core::{Project, TrackId, MAX_CLIPS, MAX_COMP_REGIONS, MAX_TAKE_LANES};

use crate::bus::clip_switch::{ClipOrigins, ClipSwitches, Source};
use crate::plan::{BusWarpClip, WarpVoice, MAX_OVERLAP};
use crate::warp_player::{ClipWarpSource, WarpedAudioPlayer};

const _: () = assert!(MAX_CLIPS + MAX_COMP_REGIONS * MAX_TAKE_LANES < u32::MAX as usize);

pub(super) fn prepare(project: &Project, track: TrackId, rows: ClipOrigins) -> ClipSwitches {
    let mut sources = project
        .clips_on_track(track)
        .filter_map(|clip| {
            let asset = project.assets().get(&clip.asset)?;
            let mut key = [0; 104];
            let digest: &[u8; 64] = asset.content_hash.as_bytes().try_into().ok()?;
            key[..64].copy_from_slice(digest);
            let fields = [
                clip.asset.0,
                clip.start.0 as u64,
                clip.source_offset as u64,
                clip.source_frames as u64,
                clip.stretch_length.map_or(0, |len| len.0 as u64),
            ];
            for (slot, value) in key[64..].chunks_exact_mut(8).zip(fields) {
                slot.copy_from_slice(&value.to_le_bytes());
            }
            Some(Source {
                id: clip.id.0,
                placement: *ContentDigest::from_bytes(&key).as_bytes(),
                muted: project.clip_mix_props(clip.id).is_some_and(|mix| mix.muted),
            })
        })
        .collect::<Vec<_>>();
    sources.sort_unstable_by_key(|source| source.id);
    let count = sources
        .iter()
        .filter(|source| source.muted)
        .count()
        .min(2 * MAX_OVERLAP);

    let count = if count != 0
        && project
            .take_lanes()
            .values()
            .any(|lane| lane.track == track)
    {
        2 * MAX_OVERLAP
    } else {
        count
    };
    ClipSwitches::new(sources.into_boxed_slice(), rows, count)
}

impl BusWarpClip {
    pub(super) fn new(clip_index: u32, player: WarpedAudioPlayer<ClipWarpSource>) -> Self {
        let map = player.warp_map();
        let mut anchors = Vec::with_capacity(map.anchors().len() * 16);
        for anchor in map.anchors() {
            anchors.extend_from_slice(&anchor.source_frame.to_le_bytes());
            anchors.extend_from_slice(&anchor.beat.to_bits().to_le_bytes());
        }
        let key =
            crate::warp_key::WarpKey::new(&player, *ContentDigest::from_bytes(&anchors).as_bytes());
        Self {
            clip_index,
            voice: Some(Box::new(WarpVoice {
                player,
                key,
                last_timeline: None,
            })),
        }
    }
}
