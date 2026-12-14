use std::collections::BTreeSet;

use crate::clip_pool::{validate_clip_pools, validate_containers, validate_take_lanes};
use crate::index::Placed;
use crate::lanes::{check_project_lane_counts, validate_lanes};
use crate::model::{
    check_unique_paths, validate_asset, validate_cue_routing_fields, validate_loop_range,
    validate_preferred_rate, validate_track_contents, validate_tracks_routing_slice, within_cap,
    RateViews,
};
use crate::notes::{check_project_note_counts, validate_note_clips};
use crate::production::validate_production;
use crate::suite_index::{device_entries, nested_count, Place};
use crate::{
    validate_track_name, EdgeFades, Error, InvariantViolation, LauncherClip, Project, Result,
    MAX_ASSETS, MAX_ASSET_RATES, MAX_CLIPS, MAX_LAUNCHER_SLOTS, MAX_NODES_PER_PROJECT, MAX_TRACKS,
};

const MAX_EDGE_FADE_US: u32 = 50_000;

pub(crate) fn validate_edge_fades(fades: EdgeFades) -> Result<()> {
    if fades.length_us > MAX_EDGE_FADE_US {
        return Err(Error::InvariantViolation(
            InvariantViolation::EdgeFadeLength,
        ));
    }
    Ok(())
}

pub(crate) fn check_ids(ids: impl Iterator<Item = u64>, next_id: u64) -> Result<()> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(Error::DuplicateId { id });
        }
        if id >= next_id {
            return Err(Error::IdNotBelowNextId { id, next_id });
        }
    }
    Ok(())
}

pub(crate) fn validate_entities(project: &Project, mut placed: impl FnMut(Placed)) -> Result<()> {
    validate_preferred_rate(project.preferred_sample_rate)?;
    validate_edge_fades(project.edge_fades)?;
    within_cap(
        project.tracks.len(),
        MAX_TRACKS,
        InvariantViolation::TrackCount,
    )?;
    within_cap(
        project.assets.len(),
        MAX_ASSETS,
        InvariantViolation::AssetCount,
    )?;
    within_cap(
        project.clips.len(),
        MAX_CLIPS,
        InvariantViolation::ClipCount,
    )?;
    if project.launcher_slots().len() > MAX_LAUNCHER_SLOTS {
        return Err(Error::LimitExceeded("launcher slots"));
    }
    check_project_note_counts(project)?;
    check_project_lane_counts(project)?;
    let mut entries = Vec::new();
    for track in &project.tracks {
        for device in &track.devices {
            device_entries(device, Place::Track(track.id), &mut entries);
        }
    }
    let ids = project
        .assets
        .values()
        .map(|asset| asset.id.0)
        .chain(project.tracks.iter().map(|track| track.id.0))
        .chain(entries.iter().map(|(id, _)| *id))
        .chain(project.clips.values().map(|clip| clip.id.0))
        .chain(project.note_clips.values().flat_map(|clip| {
            std::iter::once(clip.id.0).chain(clip.notes.iter().map(|note| note.id.0))
        }))
        .chain(project.lanes.values().map(|lane| lane.id.0))
        .chain(project.clip_pools.keys().map(|id| id.0))
        .chain(project.containers.keys().map(|id| id.0))
        .chain(project.take_lanes.keys().map(|id| id.0))
        .chain(
            project
                .launcher_slots()
                .values()
                .flat_map(LauncherClip::ids),
        );
    check_ids(ids, project.next_id)?;
    if nested_count(&entries) > MAX_NODES_PER_PROJECT {
        return Err(Error::LimitExceeded("nodes per project"));
    }
    project.loop_range.map(validate_loop_range).transpose()?;
    let mut rates = BTreeSet::new();
    for asset in project.assets.values() {
        validate_asset(asset)?;
        if rates.insert(asset.sample_rate) && rates.len() > MAX_ASSET_RATES {
            return Err(Error::InvariantViolation(
                InvariantViolation::AssetRateCount,
            ));
        }
    }
    check_unique_paths(project.assets.values())?;
    for track in &project.tracks {
        validate_track_name(&track.name)?;
        validate_track_contents(track)?;
        track
            .devices
            .iter()
            .try_for_each(|device| project.validate_device_assets(device))?;
    }
    let mut views = RateViews::default();
    for clip in project.clips.values() {
        let end = project.checked_end(clip, &mut views)?;
        placed(Placed {
            clip: *clip,
            end: end.0,
        });
    }
    validate_note_clips(project)?;
    for (&slot, clip) in project.launcher_slots() {
        project.validate_launcher_clip(slot, clip)?;
    }
    validate_lanes(project)?;
    validate_tracks_routing_slice(&project.tracks)?;
    let normalized_cue = validate_cue_routing_fields(&project.cue_routing)?;
    if normalized_cue.gain.to_bits() != project.cue_routing.gain.to_bits() {
        return Err(Error::InvariantViolation(InvariantViolation::CueRouting));
    }
    if let Some(bus) = project.cue_routing.output_bus {
        if !project.index.contains_key(&bus) {
            return Err(Error::MissingTrack(bus));
        }
    }
    for &cued in &project.cue_routing.cued_tracks {
        if !project.index.contains_key(&cued) {
            return Err(Error::MissingTrack(cued));
        }
    }
    validate_clip_pools(project)?;
    validate_containers(project)?;
    validate_take_lanes(project)?;
    project.validate_saved_inserts()?;
    validate_production(project)
}

/// Checks every invariant a loaded project meets, then that the clip indexes and asset counts match the clips.
pub fn validate_project(project: &Project) -> Result<()> {
    validate_entities(project, drop)?;
    project
        .check_index()
        .map_err(|_| Error::InvariantViolation(InvariantViolation::IndexMismatch))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::index::TrackIndex;
    use crate::lanes::Lane;
    use crate::notes::{NewNote, NoteClip};
    use crate::suite_index::IdIndex;
    use crate::{
        Addr, Asset, AssetId, Clip, ClipId, Command, DeviceId, LaneId, LanePoint, LoopRange,
        ModuleKind, NoteId, ParamKey, Shape, Target, Tick, Track, TrackId, TrackMix, MAX_CLIPS,
        MAX_LANES, MAX_NOTES_PER_CLIP, MAX_NOTE_CLIPS, MAX_TIME,
    };

    fn valid() -> Project {
        let mut project = Project::new();
        let asset = project
            .add_asset("audio/a.wav", "a".repeat(64), 2, 48_000, 1_000)
            .unwrap();
        let track = project.add_track("Main").unwrap();
        project.add_clip(track, asset, Tick(0), 0, 100).unwrap();
        let kind = ModuleKind::new("gain").unwrap();
        project
            .add_device(track, 0, kind, 1, true, BTreeMap::new())
            .unwrap();
        let clip = ClipId(project.next_id);
        let note = |start| NewNote {
            start: Tick(start),
            length: Tick(10),
            key: 60,
            velocity: 100,
        };
        let add = Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(100),
        };
        let notes = vec![note(0), note(20)];
        project.apply(add).unwrap();
        project.apply(Command::AddNotes { clip, notes }).unwrap();
        let point = |tick, value| LanePoint {
            tick: Tick(tick),
            value,
            shape: Shape::Linear,
        };
        let lane = Command::AddLane {
            target: Target::Gain(track),
            points: vec![point(0, 1.0), point(10, 2.0)],
        };
        project.apply(lane).unwrap();
        project.next_id += 1_000_000;
        project
    }

    fn first_note_clip(project: &mut Project) -> &mut NoteClip {
        project.note_clips.values_mut().next().unwrap()
    }

    fn first_lane(project: &mut Project) -> &mut Lane {
        project.lanes.values_mut().next().unwrap()
    }

    fn add_asset(project: &mut Project, id: u64, path: &str, sample_rate: u32) {
        let asset = Asset {
            id: AssetId(id),
            rel_path: path.into(),
            content_hash: "b".repeat(64),
            channels: 1,
            sample_rate,
            frames: 10,
        };
        project.assets.insert(asset.id, asset);
    }

    fn first_asset(project: &mut Project) -> &mut Asset {
        project.assets.values_mut().next().unwrap()
    }

    fn first_clip(project: &mut Project) -> &mut Clip {
        project.clips.values_mut().next().unwrap()
    }

    type Mutation = fn(&mut Project);

    #[test]
    fn a_valid_project_passes() {
        validate_project(&valid()).unwrap();
        validate_project(&Project::new()).unwrap();
    }

    #[test]
    fn a_lane_whose_target_is_gone_is_valid_data() {
        let mut project = valid();
        let addr = Addr {
            device: DeviceId(999_999),
            key: ParamKey::new("x").unwrap(),
        };
        first_lane(&mut project).target = Target::Param(addr);
        first_lane(&mut project).points.truncate(1);
        first_lane(&mut project).points[0].value = 0.5;
        validate_project(&project).unwrap();
        first_lane(&mut project).target = Target::Pan(TrackId(999_999));
        validate_project(&project).unwrap();
        assert_eq!(project.dangling_lanes().len(), 1);
    }

    #[test]
    fn every_broken_invariant_is_named() {
        #[rustfmt::skip]
        let cases: Vec<(&str, Mutation, &str)> = vec![
            ("next_id", |p| p.next_id = 1, "IdNotBelowNextId"),
            ("track id", |p| p.tracks.push(p.tracks[0].clone()), "DuplicateId"),
            ("device id", |p| p.tracks[0].devices[0].id = DeviceId(p.tracks[0].id.0), "DuplicateId"),
            ("asset id", |p| first_asset(p).id = AssetId(p.tracks[0].id.0), "DuplicateId"),
            ("clip id", |p| first_clip(p).id = ClipId(p.tracks[0].id.0), "DuplicateId"),
            ("clip id too high", |p| { let next = p.next_id; first_clip(p).id = ClipId(next); }, "IdNotBelowNextId"),
            ("preferred rate", |p| p.preferred_sample_rate = 7_999, "InvariantViolation(SampleRate)"),
            ("loop", |p| p.loop_range = Some(LoopRange { start: Tick(5), end: Tick(5) }), "InvariantViolation(LoopRange)"),
            ("edge fade length", |p| p.edge_fades.length_us = 50_001, "InvariantViolation(EdgeFadeLength)"),
            ("channels", |p| first_asset(p).channels = 0, "InvariantViolation(AssetChannels)"),
            ("hash", |p| first_asset(p).content_hash = "x".into(), "InvariantViolation(ContentHash)"),
            ("frames", |p| first_asset(p).frames = -1, "InvariantViolation(AssetFrames)"),
            ("path", |p| first_asset(p).rel_path = "../a.wav".into(), "InvariantViolation(AssetPath)"),
            ("asset rate", |p| first_asset(p).sample_rate = 1, "InvariantViolation(SampleRate)"),
            ("same path", |p| add_asset(p, 900, "audio/a.wav", 48_000), "InvariantViolation(AssetPathDuplicate)"),
            ("rate count", |p| (0..64).for_each(|i| add_asset(p, 1_000 + i, &format!("audio/{i}.wav"), 8_001 + i as u32)), "InvariantViolation(AssetRateCount)"),
            ("blank name", |p| p.tracks[0].name = String::new(), "InvariantViolation(TrackName)"),
            ("control name", |p| p.tracks[0].name = "a\tb".into(), "InvariantViolation(TrackName)"),
            ("gain", |p| p.tracks[0].mix.gain = 4.5, "InvariantViolation(MixGain)"),
            ("pan", |p| p.tracks[0].mix.pan = -1.5, "InvariantViolation(MixPan)"),
            ("negative zero", |p| p.tracks[0].mix.gain = -0.0, "InvariantViolation(MixGain)"),
            ("device count", |p| (0..256).for_each(|i| { let mut device = p.tracks[0].devices[0].clone(); device.id = DeviceId(2_000 + i); p.tracks[0].devices.push(device); }), "InvariantViolation(DeviceCount)"),
            ("param count", |p| (0..1_025).for_each(|i| { p.tracks[0].devices[0].params.insert(ParamKey::new(format!("p{i}")).unwrap(), 0.5); }), "InvariantViolation(ParamCount)"),
            ("param value", |p| { p.tracks[0].devices[0].params.insert(ParamKey::new("p").unwrap(), 2.0); }, "InvariantViolation(ParamValue)"),
            ("clip track", |p| first_clip(p).track = TrackId(999_999), "MissingTrack"),
            ("clip asset", |p| first_clip(p).asset = AssetId(999_999), "MissingAsset"),
            ("clip start", |p| first_clip(p).start = Tick(-1), "InvariantViolation(ClipStart)"),
            ("clip length", |p| first_clip(p).source_frames = 0, "InvariantViolation(ClipLength)"),
            ("clip offset", |p| first_clip(p).source_offset = -1, "InvariantViolation(SourceOffset)"),
            ("clip range", |p| first_clip(p).source_frames = 2_000, "InvariantViolation(SourceRange)"),
            ("clip end", |p| first_clip(p).start = Tick(MAX_TIME), "InvariantViolation(ClipEnd)"),
            ("track cap", |p| (0..MAX_TRACKS as u64).for_each(|i| p.tracks.push(Track { id: TrackId(3_000 + i), name: "t".into(), mix: TrackMix::default(), devices: Vec::new(), kind: crate::TrackKind::AudioOrInstrument, parent_group: None, sends: Vec::new() })), "InvariantViolation(TrackCount)"),
            ("asset cap", |p| (0..MAX_ASSETS as u64).for_each(|i| add_asset(p, 10_000 + i, &format!("a/{i}.wav"), 48_000)), "InvariantViolation(AssetCount)"),
            ("note clip id", |p| first_note_clip(p).id = ClipId(p.tracks[0].id.0), "DuplicateId"),
            ("note id", |p| first_note_clip(p).notes[0].id = NoteId(p.tracks[0].id.0), "DuplicateId"),
            ("note id too high", |p| { let next = p.next_id; first_note_clip(p).notes[0].id = NoteId(next); }, "IdNotBelowNextId"),
            ("note clip track", |p| first_note_clip(p).track = TrackId(999_999), "MissingTrack"),
            ("note clip start", |p| first_note_clip(p).start = Tick(-1), "LimitExceeded(\"clip start\")"),
            ("note clip end", |p| first_note_clip(p).start = Tick(MAX_TIME), "LimitExceeded(\"clip end\")"),
            ("note key", |p| first_note_clip(p).notes[0].key = 128, "LimitExceeded(\"note key\")"),
            ("note order", |p| first_note_clip(p).notes.reverse(), "InvariantViolation(NoteOrder)"),
            ("note clip cap", |p| (0..=MAX_NOTE_CLIPS as u64).for_each(|i| { let clip = NoteClip { id: ClipId(100_000 + i), ..first_note_clip(p).clone() }; p.note_clips.insert(clip.id, clip); }), "LimitExceeded(\"note clips\")"),
            ("notes per clip", |p| { let note = first_note_clip(p).notes[0]; first_note_clip(p).notes = vec![note; MAX_NOTES_PER_CLIP + 1]; }, "LimitExceeded(\"notes per clip\")"),
            ("notes per project", |p| { let note = first_note_clip(p).notes[0]; (0..21).for_each(|i| { let clip = NoteClip { id: ClipId(200_000 + i), notes: vec![note; MAX_NOTES_PER_CLIP], ..first_note_clip(p).clone() }; p.note_clips.insert(clip.id, clip); }); }, "LimitExceeded(\"notes per project\")"),
            ("lane id", |p| first_lane(p).id = LaneId(p.tracks[0].id.0), "DuplicateId"),
            ("lane id too high", |p| { let next = p.next_id; first_lane(p).id = LaneId(next); }, "IdNotBelowNextId"),
            ("lane tick", |p| first_lane(p).points[0].tick = Tick(-1), "InvariantViolation(LaneTick)"),
            ("lane tick end", |p| first_lane(p).points[1].tick = Tick(MAX_TIME + 1), "InvariantViolation(LaneTick)"),
            ("lane order", |p| first_lane(p).points.reverse(), "InvariantViolation(LaneOrder)"),
            ("lane equal ticks", |p| { let lane = first_lane(p); lane.points[1].tick = lane.points[0].tick; }, "InvariantViolation(LaneOrder)"),
            ("lane nan", |p| first_lane(p).points[0].value = f64::NAN, "InvariantViolation(MixGain)"),
            ("lane negative zero", |p| first_lane(p).points[0].value = -0.0, "InvariantViolation(MixGain)"),
            ("lane gain", |p| first_lane(p).points[1].value = 4.5, "InvariantViolation(MixGain)"),
            ("lane value for its target", |p| { let lane = first_lane(p); lane.target = Target::Pan(TrackId(1)); }, "InvariantViolation(MixPan)"),
            ("lane cap", |p| (0..=MAX_LANES as u64).for_each(|i| { let lane = Lane { id: LaneId(200_000 + i), ..first_lane(p).clone() }; p.lanes.insert(lane.id, lane); }), "LimitExceeded(\"lanes\")"),
            ("lane points cap", |p| { let point = first_lane(p).points[0]; first_lane(p).points = vec![point; 65_537]; }, "LimitExceeded(\"points per lane\")"),
            ("lane points total", |p| { let points = (0..65_536).map(|tick| LanePoint { tick: Tick(tick), value: 1.0, shape: Shape::Linear }).collect(); let full = Lane { points, ..first_lane(p).clone() }; (0..62).for_each(|i| { p.lanes.insert(LaneId(300_000 + i), Lane { id: LaneId(300_000 + i), ..full.clone() }); }); }, "LimitExceeded(\"points per project\")"),
            ("clip cap", |p| { let clip = *first_clip(p); (0..MAX_CLIPS as u64).for_each(|i| { p.clips.insert(ClipId(100_000 + i), Clip { id: ClipId(100_000 + i), ..clip }); }); }, "InvariantViolation(ClipCount)"),
            ("emptied index", |p| { let track = p.tracks[0].id; p.index.insert(track, TrackIndex::default()); }, "InvariantViolation(IndexMismatch)"),
            ("reference counts", |p| p.asset_refs.clear(), "InvariantViolation(IndexMismatch)"),
            ("emptied id index", |p| p.ids = IdIndex::default(), "InvariantViolation(IndexMismatch)"),
            ("misplaced device", |p| { let id = p.tracks[0].devices[0].id; p.ids.set_place(id, Place::Track(TrackId(999))); }, "InvariantViolation(IndexMismatch)"),
            ("unindexed clip", |p| { let clip = Clip { id: ClipId(500), ..*first_clip(p) }; p.clips.insert(clip.id, clip); }, "InvariantViolation(IndexMismatch)"),
            ("stale end", |p| { let clip = *first_clip(p); let index = p.index.get_mut(&clip.track).unwrap(); let mut placed = index.remove(clip.start.0, clip.id).0.unwrap(); placed.end += 1; index.insert(placed); }, "InvariantViolation(IndexMismatch)"),
        ];
        for (label, mutate, expected) in cases {
            let mut project = valid();
            mutate(&mut project);
            let error = validate_project(&project).unwrap_err();
            assert!(
                format!("{error:?}").starts_with(expected),
                "{label}: {error:?}"
            );
        }
    }
}
