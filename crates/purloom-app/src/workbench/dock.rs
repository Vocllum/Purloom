use std::collections::BTreeMap;

use purloom_core::{AssetId, AssetStatus, Clip, ClipId, Project, Tick, MAX_TIME};
use purloom_gfx::Color;
use purloom_ui::timeline::{position_text, Viewport};
use purloom_ui::views::WaveLook;
use purloom_ui::waveform::{clip_columns, ClipSpan};

use super::names::{asset_name, track_color};
use super::view::{clip_wave, WaveSource};
use crate::{meters_for_ui, source_frame_at, AssetPeaks, PyramidState};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct DockData {
    pub title: String,
    pub color: Color,
    pub facts: Vec<(String, String)>,
    pub wave: WaveLook,
    pub lead: WaveLook,
    pub tail: WaveLook,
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

fn asset_text(status: Option<&AssetStatus>, seconds: f64) -> String {
    match status {
        Some(AssetStatus::Ok) => seconds_text(seconds),
        Some(AssetStatus::Missing) | None => "missing".to_owned(),
        Some(AssetStatus::HashMismatch) => "changed on disk".to_owned(),
        Some(AssetStatus::Unreadable(_)) => "unreadable".to_owned(),
    }
}

pub(super) fn source_span(project: &Project, clip: &Clip) -> Option<(i64, i64)> {
    let asset = project.assets().get(&clip.asset)?;
    let native = project.tempo_map().at_rate(asset.sample_rate).ok()?;
    let first = native.frame_at_wide(clip.start.0) - i128::from(clip.source_offset);
    let last = first + i128::from(asset.frames);
    let tick = |frame: i128| {
        native
            .ceil_tick_at_wide(frame)
            .clamp(0, i128::from(MAX_TIME)) as i64
    };
    Some((tick(first), tick(last)))
}

fn context_waves(
    project: &Project,
    waves: &mut dyn WaveSource,
    found: &Clip,
    viewport: Viewport,
    width_px: f64,
) -> (WaveLook, WaveLook) {
    let absent = || (WaveLook::Absent, WaveLook::Absent);
    let (Some(asset), Some(end), Some((first, last))) = (
        project.assets().get(&found.asset),
        project.clip_end(found.id),
        source_span(project, found),
    ) else {
        return absent();
    };
    let Some(PyramidState::Ready(pyramid)) = waves.state(found.asset) else {
        return absent();
    };
    let Ok(native) = project.tempo_map().at_rate(asset.sample_rate) else {
        return absent();
    };
    let peaks = AssetPeaks(pyramid);
    let source_frame =
        |tick: i64| source_frame_at(&native, found.start, found.source_offset, Tick(tick));
    let reached = found.source_offset.saturating_add(found.source_frames);
    let spans = [
        ClipSpan {
            start: first,
            end: found.start.0,
            source_offset: 0,
            source_frames: found.source_offset,
        },
        ClipSpan {
            start: end.0,
            end: last,
            source_offset: reached,
            source_frames: (asset.frames - reached).max(0),
        },
    ];
    let [lead, tail] = spans.map(|span| {
        let wave = clip_columns(
            waves.cache(),
            found.asset.0,
            &peaks,
            span,
            viewport,
            width_px,
            &source_frame,
        );
        WaveLook::Columns {
            first: wave.first_column,
            values: wave.columns,
        }
    });
    (lead, tail)
}

pub(super) fn dock_data(
    project: &Project,
    statuses: &BTreeMap<AssetId, AssetStatus>,
    clip: ClipId,
    viewport: Viewport,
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
    let total = asset.frames as f64 / rate;
    let meters = meters_for_ui(project.meter_map());
    let missing = statuses.get(&found.asset) != Some(&AssetStatus::Ok);
    let drawable = !missing && ticks > 0.0 && width_px >= 1.0;
    let wave = if drawable {
        clip_wave(project, waves, found, viewport, width_px)
    } else {
        WaveLook::Absent
    };
    let (lead, tail) = if drawable {
        context_waves(project, waves, found, viewport, width_px)
    } else {
        (WaveLook::Absent, WaveLook::Absent)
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
        (
            "Asset".to_owned(),
            asset_text(statuses.get(&found.asset), total),
        ),
    ];
    Some(DockData {
        title: asset_name(&asset.rel_path),
        color: track_color(track.id),
        facts,
        wave,
        lead,
        tail,
        missing,
    })
}
