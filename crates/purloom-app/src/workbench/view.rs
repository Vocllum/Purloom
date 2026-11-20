use std::collections::{BTreeMap, HashMap};

use purloom_core::{AssetId, AssetStatus, Clip, Meter, NoteClip, Project, RateMap, Tick};
use purloom_ui::timeline::Viewport;
use purloom_ui::views::{
    ArrangementView, ClipLook, ClipView, NoteMark, NotesLook, TrackView, WaveLook,
};
use purloom_ui::waveform::{clip_columns, ClipSpan, ColumnCache};

use super::names::{asset_name, track_color, track_name};
use super::state::ViewState;
use crate::{content_ticks, meters_for_ui, source_frame_at, AssetPeaks, PyramidState};

pub trait WaveSource {
    fn state(&self, asset: AssetId) -> Option<PyramidState>;
    fn cache(&mut self) -> &mut ColumnCache;
}

fn note_clip_end(clip: &NoteClip) -> Tick {
    Tick(clip.start.0.saturating_add(clip.length.0))
}

fn audio_ends(project: &Project) -> impl Iterator<Item = Tick> + '_ {
    project
        .clips()
        .keys()
        .filter_map(|id| project.clip_end(*id))
}

fn project_end(project: &Project) -> Tick {
    let notes = project.note_clips().values().map(note_clip_end);
    audio_ends(project).chain(notes).max().unwrap_or(Tick::ZERO)
}

fn sounding_end(clip: &NoteClip) -> Option<Tick> {
    let ends = clip
        .notes()
        .iter()
        .take_while(|note| note.start < clip.length)
        .map(|note| {
            let held = note
                .start
                .0
                .saturating_add(note.length.0)
                .min(clip.length.0);
            Tick(clip.start.0.saturating_add(held))
        });
    ends.max()
}

pub fn export_end(project: &Project) -> Option<Tick> {
    let notes = project.note_clips().values().filter_map(sounding_end);
    audio_ends(project).chain(notes).max()
}

pub fn content_of(project: &Project) -> f64 {
    content_ticks(project_end(project), Tick::ZERO)
}

pub fn left_meter(project: &Project, viewport: Viewport) -> Meter {
    project
        .meter_map()
        .meter_at(Tick(viewport.px_to_tick(0.0) as i64))
}

fn clip_look(statuses: &BTreeMap<AssetId, AssetStatus>, asset: AssetId) -> ClipLook {
    match statuses.get(&asset) {
        Some(AssetStatus::Ok) => ClipLook::Normal,
        _ => ClipLook::Missing,
    }
}

fn track_views(project: &Project) -> Vec<TrackView> {
    let view = |track: &purloom_core::Track| TrackView {
        id: track.id.0,
        name: track_name(&track.name),
        color: track_color(track.id),
        selected: false,
        mute: track.mix.mute,
        solo: track.mix.solo,
        gain: track.mix.gain,
        pan: track.mix.pan,
    };
    project.tracks().iter().map(view).collect()
}

pub(super) fn clip_wave(
    project: &Project,
    source: &mut dyn WaveSource,
    clip: &Clip,
    viewport: Viewport,
    width_px: f64,
) -> WaveLook {
    let (Some(end), Some(asset)) = (project.clip_end(clip.id), project.assets().get(&clip.asset))
    else {
        return WaveLook::Absent;
    };
    let mut waves = ClipWaves {
        project,
        source,
        natives: HashMap::new(),
        viewport,
        width_px,
    };
    waves.look(clip, end, asset.sample_rate)
}

struct ClipWaves<'a> {
    project: &'a Project,
    source: &'a mut dyn WaveSource,
    natives: HashMap<u32, Option<RateMap>>,
    viewport: Viewport,
    width_px: f64,
}

impl ClipWaves<'_> {
    fn look(&mut self, clip: &Clip, end: Tick, rate: u32) -> WaveLook {
        match self.source.state(clip.asset) {
            None | Some(PyramidState::Loading) => WaveLook::Loading,
            Some(PyramidState::Failed(_)) => WaveLook::Absent,
            Some(PyramidState::Ready(pyramid)) => {
                self.columns(clip, end, rate, &AssetPeaks(pyramid))
            }
        }
    }

    fn columns(&mut self, clip: &Clip, end: Tick, rate: u32, peaks: &AssetPeaks) -> WaveLook {
        let tempo = self.project.tempo_map();
        let native = self
            .natives
            .entry(rate)
            .or_insert_with(|| tempo.at_rate(rate).ok());
        let Some(native) = native.as_ref() else {
            return WaveLook::Absent;
        };
        let span = ClipSpan {
            start: clip.start.0,
            end: end.0,
            source_offset: clip.source_offset,
            source_frames: clip.source_frames,
        };
        let source_frame =
            |tick: i64| source_frame_at(native, clip.start, clip.source_offset, Tick(tick));
        let wave = clip_columns(
            self.source.cache(),
            clip.asset.0,
            peaks,
            span,
            self.viewport,
            self.width_px,
            &source_frame,
        );
        WaveLook::Columns {
            first: wave.first_column,
            values: wave.columns,
        }
    }
}

fn notes_look(clip: &NoteClip) -> NotesLook {
    let origin = clip.start.0;
    let limit = origin.saturating_add(clip.length.0);
    let marks = clip
        .notes()
        .iter()
        .take_while(|note| note.start < clip.length)
        .map(|note| NoteMark {
            start: origin.saturating_add(note.start.0),
            end: origin
                .saturating_add(note.start.0)
                .saturating_add(note.length.0)
                .min(limit),
            key: note.key,
        })
        .collect();
    NotesLook { marks }
}

fn visible_ticks(viewport: Viewport, width_px: f64) -> (Tick, Tick) {
    let left = viewport.px_to_tick(-1.0).floor();
    let right = viewport.px_to_tick(width_px + 1.0).ceil();
    (Tick(left as i64), Tick(right as i64))
}

fn clip_views(
    project: &Project,
    statuses: &BTreeMap<AssetId, AssetStatus>,
    viewport: Viewport,
    width_px: f64,
    source: &mut dyn WaveSource,
) -> Vec<ClipView> {
    let (t0, t1) = visible_ticks(viewport, width_px);
    let mut waves = ClipWaves {
        project,
        source,
        natives: HashMap::new(),
        viewport,
        width_px,
    };
    let mut views = Vec::new();
    for (row, track) in project.tracks().iter().enumerate() {
        for clip in project.visible_clips(track.id, t0, t1) {
            let (Some(end), Some(asset)) =
                (project.clip_end(clip.id), project.assets().get(&clip.asset))
            else {
                continue;
            };
            let look = clip_look(statuses, clip.asset);
            let wave = match look {
                ClipLook::Normal => waves.look(clip, end, asset.sample_rate),
                ClipLook::Missing => WaveLook::Absent,
            };
            views.push(ClipView {
                id: clip.id.0,
                track: row,
                start: clip.start.0,
                end: end.0,
                name: asset_name(&asset.rel_path),
                selected: false,
                look,
                wave,
                dimmed: false,
            });
        }
        for clip in project.track_note_clips(track.id) {
            let end = clip.start.0.saturating_add(clip.length.0);
            if clip.start.0 > t1.0 || end < t0.0 {
                continue;
            }
            views.push(ClipView {
                id: clip.id.0,
                track: row,
                start: clip.start.0,
                end,
                name: "Notes".to_owned(),
                selected: false,
                look: ClipLook::Normal,
                wave: WaveLook::Notes(notes_look(clip)),
                dimmed: false,
            });
        }
    }
    views
}

pub fn arrangement_view(
    project: &Project,
    statuses: &BTreeMap<AssetId, AssetStatus>,
    state: &ViewState,
    content: f64,
    width_px: f64,
    waves: &mut dyn WaveSource,
) -> ArrangementView {
    let viewport = state.viewport;
    let meter = left_meter(project, viewport);
    let grid_step = state
        .grid
        .effective(meter.beat().0, meter.bar().0, viewport.scale);
    ArrangementView {
        tracks: track_views(project),
        clips: clip_views(project, statuses, viewport, width_px, waves),
        viewport,
        meters: meters_for_ui(project.meter_map()),
        grid_step,
        playhead: None,
        play_start: 0,
        loop_range: project
            .loop_range()
            .map(|range| (range.start.0, range.end.0)),
        loop_enabled: false,
        content_ticks: content,
        ghosts: Vec::new(),
        guide: None,
        loop_preview: None,
    }
}
