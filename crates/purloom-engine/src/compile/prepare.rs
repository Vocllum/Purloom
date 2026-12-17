use std::collections::{BTreeMap, BTreeSet};

use purloom_audio_io::AssetStore;
use purloom_core::{
    AssetId, Clip, ClipId, Device, LauncherClip, Project, RateMap, Tick, WarpStretchMode,
};

use super::sources::clip_muted;
use super::stretch::Stretch;
use super::{check_rate, CompileError};

/// Prepares clip and device audio together so that loading one cannot evict another.
pub fn prepare_assets(
    project: &Project,
    store: &mut AssetStore,
    rate: u32,
) -> Result<(), CompileError> {
    prepare(project, store, rate, false)
}

pub(super) fn prepare(
    project: &Project,
    store: &mut AssetStore,
    rate: u32,
    launcher: bool,
) -> Result<(), CompileError> {
    check_rate(rate)?;
    let mut view = None;
    let picks = take_picks(project);
    let mut overlong = BTreeSet::new();
    let mut idle = BTreeSet::new();
    let mut usable = |clip: &Clip, slot: bool| {
        if clip_muted(project, clip.id) {
            return false;
        }
        let warped = project
            .clip_warp_spec(clip.id)
            .is_some_and(|w| w.mode != WarpStretchMode::Off);
        if let Some(ranges) = picks.get(&clip.id) {
            let view =
                view.get_or_insert_with(|| project.tempo_map().at_rate(rate).expect("valid rate"));
            return match super::sources::take_extent(project, view, clip, ranges) {
                Ok(n) if warped && super::launcher_warp::pcm_failure(n).is_some() => {
                    overlong.insert(clip.asset);
                    false
                }
                Ok(0) => {
                    idle.insert(clip.asset);
                    false
                }
                Ok(_) => true,
                Err(_) => false,
            };
        }
        if warped {
            return !slot
                || super::launcher_warp::rejection(
                    project,
                    view.get_or_insert_with(|| {
                        project.tempo_map().at_rate(rate).expect("valid rate")
                    }),
                    clip,
                )
                .is_none();
        }
        let Some(length) = clip.stretch_length else {
            return true;
        };
        let Some(asset) = project.assets().get(&clip.asset) else {
            return false;
        };
        let view = view.get_or_insert_with(|| {
            project
                .tempo_map()
                .at_rate(rate)
                .expect("the rate is valid")
        });
        Stretch::plan(project.tempo_map(), view, clip, asset, length).is_ok()
    };
    let arranger_assets: BTreeSet<_> = project
        .clips()
        .values()
        .filter(|clip| usable(clip, false))
        .map(|clip| clip.asset)
        .collect();
    let mut launcher_assets = BTreeSet::new();
    let mut warp_assets = BTreeSet::new();
    if launcher {
        for source in project.launcher_slots().values() {
            let LauncherClip::Audio(clip) = source else {
                continue;
            };
            if !usable(clip, true) {
                continue;
            }
            if project
                .clip_warp_spec(clip.id)
                .is_some_and(|w| w.mode != WarpStretchMode::Off)
            {
                warp_assets.insert(clip.asset);
            } else {
                launcher_assets.insert(clip.asset);
            }
        }
    }
    let mut device_assets = BTreeSet::new();
    for track in project.tracks() {
        collect_device_assets(&track.devices, &mut device_assets);
    }
    let launcher_only = launcher_assets
        .difference(&arranger_assets)
        .filter(|id| !device_assets.contains(id));
    let warp_only = warp_assets
        .difference(&launcher_assets)
        .filter(|id| !device_assets.contains(id) && !arranger_assets.contains(id));
    let reserve_only = |id: &&AssetId| {
        !arranger_assets.contains(id)
            && !device_assets.contains(id)
            && !launcher_assets.contains(id)
            && !warp_assets.contains(id)
    };
    let ordered = arranger_assets
        .iter()
        .chain(device_assets.difference(&arranger_assets))
        .chain(launcher_only)
        .chain(warp_only)
        .chain(overlong.iter().filter(reserve_only))
        .chain(idle.difference(&overlong).filter(reserve_only));
    let mut held = Vec::new();
    for asset in ordered.filter_map(|id| project.assets().get(id)) {
        let pcm = if device_assets.contains(&asset.id) {
            store.ensure_verified(asset, rate).or_else(|failure| {
                if arranger_assets.contains(&asset.id)
                    || launcher_assets.contains(&asset.id)
                    || warp_assets.contains(&asset.id)
                {
                    store.get(asset, rate)
                } else {
                    Err(failure)
                }
            })
        } else {
            store.ensure(asset, rate)
        };
        held.extend(pcm.ok());
    }
    Ok(())
}

fn take_picks(project: &Project) -> BTreeMap<ClipId, Vec<(Tick, Tick)>> {
    let mut picks = BTreeMap::<_, Vec<_>>::new();
    for lane in project.take_lanes().values() {
        if let Some(id) = lane.source_clip {
            picks.entry(id).or_default();
        }
        for &(lo, hi, id) in &lane.active_ranges {
            picks.entry(id).or_default().push((lo, hi));
        }
    }
    picks
}

/// Keep pre-existing stretches ahead of optional take analysis regardless of track order.
pub(super) fn reserve_stretches(
    sources: &mut super::sources::Sources<'_>,
    view: &RateMap,
    launcher: bool,
) {
    let project = sources.project;
    let timing = sources.take_context.map_or(project, |c| c.timing);
    let warped = |id| {
        project
            .clip_warp_spec(id)
            .is_some_and(|spec| spec.mode != WarpStretchMode::Off)
    };
    if !timing.take_lanes().values().any(|lane| {
        lane.active_ranges
            .iter()
            .any(|&(_, _, id)| warped(id) && !clip_muted(project, id))
    }) {
        return;
    }
    let picks = take_picks(timing);
    let mut reserve = |group, clip: &Clip| {
        let Some(length) = clip.stretch_length else {
            return;
        };
        if warped(clip.id) || clip_muted(project, clip.id) {
            return;
        }
        let Some(asset) = project.assets().get(&clip.asset) else {
            return;
        };
        let Ok(stretch) = Stretch::plan(project.tempo_map(), view, clip, asset, length) else {
            return;
        };
        if stretch.map.is_identity() {
            return;
        }
        if let Some(ranges) = picks.get(&clip.id) {
            let a = stretch.slice.start;
            let b = a + stretch.slice.frames as i64;
            if !ranges
                .iter()
                .any(|&(start, end)| view.frame_at(start).max(a) < view.frame_at(end).min(b))
            {
                return;
            }
        }
        if let Ok(pcm) = sources.store.get(asset, view.rate()) {
            sources
                .stretches
                .reserve(group, asset, pcm.channels, stretch.map);
        }
    };
    for track in project.tracks() {
        for clip in project.clips_on_track(track.id) {
            reserve(Some(track.id), clip);
        }
    }
    if launcher {
        for clip in project.launcher_slots().values() {
            if let LauncherClip::Audio(clip) = clip {
                reserve(None, clip);
            }
        }
    }
}

fn collect_device_assets(devices: &[Device], assets: &mut BTreeSet<AssetId>) {
    for device in devices.iter().filter(|device| device.enabled) {
        assets.extend(device.assets.values().copied());
        if let Some(suite) = &device.inner {
            collect_device_assets(&suite.nodes, assets);
        }
    }
}
