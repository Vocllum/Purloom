use std::collections::BTreeMap;

use purloom_core::{AssetId, AssetStatus, ClipId, Project};
use purloom_gfx::Color;
use purloom_ui::timeline::{position_text, Viewport};
use purloom_ui::views::WaveLook;

use super::names::{asset_name, track_color};
use super::view::{clip_wave, WaveSource};
use crate::meters_for_ui;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct DockData {
    pub title: String,
    pub color: Color,
    pub facts: Vec<(String, String)>,
    pub wave: WaveLook,
    pub missing: bool,
}

fn seconds_text(seconds: f64) -> String {
    if seconds >= 60.0 {
        format!(
            "{}:{:05.2}",
            (seconds / 60.0).floor() as u64,
            seconds % 60.0
        )
    } else {
        format!("{seconds:.2} s")
    }
}

fn channels_text(channels: u16) -> String {
    match channels {
        1 => "mono".to_owned(),
        2 => "stereo".to_owned(),
        count => format!("{count} channels"),
    }
}

pub(super) fn dock_data(
    project: &Project,
    statuses: &BTreeMap<AssetId, AssetStatus>,
    clip: ClipId,
    width_px: f64,
    waves: &mut dyn WaveSource,
) -> Option<DockData> {
    let found = project.clips().get(&clip)?;
    let asset = project.assets().get(&found.asset)?;
    let end = project.clip_end(clip)?;
    let track = project
        .tracks()
        .iter()
        .find(|track| track.id == found.track)?;
    let ticks = (end.0 - found.start.0) as f64;
    let rate = f64::from(asset.sample_rate.max(1));
    let length = found.source_frames as f64 / rate;
    let offset = found.source_offset as f64 / rate;
    let meters = meters_for_ui(project.meter_map());
    let missing = statuses.get(&found.asset) != Some(&AssetStatus::Ok);
    let wave = if missing || ticks <= 0.0 || width_px < 1.0 {
        WaveLook::Absent
    } else {
        let viewport = Viewport {
            left: found.start.0 as f64,
            scale: width_px / ticks,
        };
        clip_wave(project, waves, found, viewport, width_px)
    };
    let facts = vec![
        ("Start".to_owned(), position_text(found.start.0, &meters)),
        ("Length".to_owned(), seconds_text(length)),
        ("Offset".to_owned(), seconds_text(offset)),
        (
            "Source".to_owned(),
            format!(
                "{} kHz {}",
                f64::from(asset.sample_rate) / 1000.0,
                channels_text(asset.channels)
            ),
        ),
    ];
    Some(DockData {
        title: asset_name(&asset.rel_path),
        color: track_color(track.id),
        facts,
        wave,
        missing,
    })
}
