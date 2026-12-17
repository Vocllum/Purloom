use std::collections::BTreeSet;

use purloom_audio_io::AssetStore;
use purloom_core::{AssetId, Clip, Device, LauncherClip, Project, WarpStretchMode};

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
    let mut usable = |clip: &Clip, slot: bool| {
        if clip_muted(project, clip.id) {
            return false;
        }
        if project
            .clip_warp_spec(clip.id)
            .is_some_and(|w| w.mode != WarpStretchMode::Off)
        {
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
    let ordered = arranger_assets
        .iter()
        .chain(device_assets.difference(&arranger_assets))
        .chain(launcher_only)
        .chain(warp_only);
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

fn collect_device_assets(devices: &[Device], assets: &mut BTreeSet<AssetId>) {
    for device in devices.iter().filter(|device| device.enabled) {
        assets.extend(device.assets.values().copied());
        if let Some(suite) = &device.inner {
            collect_device_assets(&suite.nodes, assets);
        }
    }
}
