use serde::Deserialize;
use serde_json::Value;

use crate::dto::{
    AssetDto, ClipDto, FileV1, MeterChangeDto, MixDto, TempoMapDto, TrackDto, TrackKindDto,
};
use crate::model::within_cap;
use crate::{tree_cost, Error, InvariantViolation, Result, MAX_ASSETS, MAX_CLIPS, MAX_TRACKS, PPQ};

pub(crate) const CURRENT_VERSION: u64 = 1;
pub(crate) const READER_VERSION: u64 = crate::SAVED_INSERT_READER_VERSION;

const V0_SAMPLE_RATE: u32 = 48_000;
const V0_MILLI_BPM: u32 = 120_000;

type Migration = fn(Value) -> Result<Value>;

const MIGRATIONS: [Migration; 1] = [v0_to_v1];

pub(crate) fn migrate(mut value: Value, from: u64) -> Result<Value> {
    let steps = usize::try_from(from)
        .ok()
        .and_then(|from| MIGRATIONS.get(from..))
        .unwrap_or_default();
    for step in steps {
        value = step(value)?;
    }
    Ok(value)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V0File {
    format: String,
    version: u64,
    sample_rate: u32,
    next_id: u64,
    assets: Vec<V0Asset>,
    tracks: Vec<V0Track>,
    clips: Vec<V0Clip>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V0Asset {
    id: u64,
    rel_path: String,
    content_hash: String,
    channels: u16,
    frames: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V0Track {
    id: u64,
    name: String,
    order: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V0Clip {
    id: u64,
    track: u64,
    asset: u64,
    start: i64,
    src_offset: i64,
    length: i64,
}

fn v0_frames_to_ticks(frame: i64) -> i64 {
    let ticks = (i128::from(frame) * i128::from(PPQ) * i128::from(V0_MILLI_BPM))
        .div_euclid(60_000 * i128::from(V0_SAMPLE_RATE));
    i64::try_from(ticks).unwrap_or(if ticks < 0 { i64::MIN } else { i64::MAX })
}

pub(crate) fn v0_to_v1(value: Value) -> Result<Value> {
    let file: V0File = serde_json::from_value(value)?;
    if file.version != 0 {
        return Err(Error::Migration {
            from: 0,
            reason: "not a version 0 file",
        });
    }
    if file.sample_rate != V0_SAMPLE_RATE {
        return Err(Error::InvariantViolation(InvariantViolation::SampleRate));
    }
    let mut tracks = file.tracks;
    tracks.sort_unstable_by_key(|track| track.order);
    if tracks
        .iter()
        .enumerate()
        .any(|(order, track)| track.order != order as u64)
    {
        return Err(Error::InvariantViolation(InvariantViolation::TrackOrder));
    }
    within_cap(tracks.len(), MAX_TRACKS, InvariantViolation::TrackCount)?;
    within_cap(
        file.assets.len(),
        MAX_ASSETS,
        InvariantViolation::AssetCount,
    )?;
    within_cap(file.clips.len(), MAX_CLIPS, InvariantViolation::ClipCount)?;
    let migrated = FileV1 {
        format: file.format,
        version: 1,
        min_reader: 1,
        preferred_sample_rate: V0_SAMPLE_RATE,
        next_id: file.next_id,
        tempo_map: TempoMapDto {
            initial_milli_bpm: V0_MILLI_BPM,
            changes: Vec::new(),
        },
        meter_map: vec![MeterChangeDto {
            tick: 0,
            numerator: 4,
            denominator: 4,
        }],
        loop_range: None,
        edge_fades: None,
        assets: file
            .assets
            .into_iter()
            .map(|asset| AssetDto {
                id: asset.id,
                rel_path: asset.rel_path,
                content_hash: asset.content_hash,
                channels: asset.channels,
                sample_rate: V0_SAMPLE_RATE,
                frames: asset.frames,
            })
            .collect(),
        tracks: tracks
            .into_iter()
            .map(|track| TrackDto {
                id: track.id,
                name: track.name,
                mix: MixDto {
                    gain: 1.0,
                    pan: 0.0,
                    mute: false,
                    solo: false,
                },
                devices: Vec::new(),
                kind: TrackKindDto::AudioOrInstrument,
                parent_group: None,
                sends: Vec::new(),
            })
            .collect(),
        clips: file
            .clips
            .into_iter()
            .map(|clip| ClipDto {
                id: clip.id,
                track: clip.track,
                asset: clip.asset,
                start: v0_frames_to_ticks(clip.start),
                source_offset: clip.src_offset,
                source_frames: clip.length,
                stretch_length: None,
            })
            .collect(),
        note_clips: Vec::new(),
        lanes: Vec::new(),
        launcher_slots: Vec::new(),
        cue_routing: None,
        clip_pools: Vec::new(),
        clip_links: Vec::new(),
        containers: Vec::new(),
        take_lanes: Vec::new(),
        production: None,
        saved_inserts: Default::default(),
    };
    tree_cost::check_migration(&serde_json::to_string(&migrated)?, 0)?;
    Ok(serde_json::to_value(migrated)?)
}
