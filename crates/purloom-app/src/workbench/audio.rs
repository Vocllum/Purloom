use std::collections::BTreeSet;

use purloom_core::{Clip, ClipId, Project, Tick};
use purloom_gfx::Rect;
use purloom_ui::timeline::{fit_scale, MeterEntry, Viewport};
use purloom_ui::views::{
    audio_clip_layout, ArrangementAction, ArrangementView, AudioAction, AudioState, AudioView,
    ClipEdge, DragPhase, ShellLayout, WaveLook,
};
use purloom_ui::Modifiers;

use super::dock::{dock_data, source_span, DockData};
use super::view::left_meter;
use super::{Tab, Waves, Workbench};
use crate::editor::{AppAction, Applied, ViewContext};
use crate::meters_for_ui;

const MIN_FIT_PX: f64 = 16.0;
const MARGIN_DIVISOR: i64 = 8;
const DEFAULT_SCALE: f64 = 0.1;

#[derive(Default)]
struct Shown {
    facts: Vec<(String, String)>,
    can_split: bool,
    missing: bool,
    preview: Option<(i64, i64)>,
    context: (usize, usize),
}

fn inked(look: &WaveLook) -> usize {
    match look {
        WaveLook::Columns { values, .. } => values.iter().flatten().count(),
        _ => 0,
    }
}

pub(super) struct AudioEditor {
    clip: Option<ClipId>,
    viewport: Viewport,
    width: f64,
    fitted: bool,
    gesture: Option<(ClipId, ClipEdge)>,
    shown: Shown,
}

impl AudioEditor {
    pub(super) fn new() -> Self {
        Self {
            clip: None,
            viewport: Viewport {
                left: 0.0,
                scale: DEFAULT_SCALE,
            },
            width: 0.0,
            fitted: false,
            gesture: None,
            shown: Shown::default(),
        }
    }

    fn follow(&mut self, clip: ClipId) {
        if self.clip != Some(clip) {
            self.clip = Some(clip);
            self.fitted = false;
        }
    }

    fn fit(&mut self, project: &Project, found: &Clip) {
        let content = content_of(project, found);
        if !self.fitted && self.width >= MIN_FIT_PX {
            let start = found.start.0;
            let end = project.clip_end(found.id).map_or(start, |end| end.0);
            let margin = ((end - start) / MARGIN_DIVISOR).max(1);
            let left = (start - margin).max(0);
            let scale = fit_scale((end + margin - left) as f64, self.width);
            self.viewport = Viewport {
                left: left as f64,
                scale,
            };
            self.fitted = true;
        }
        self.viewport = self.viewport.clamped(content, self.width);
    }
}

pub(super) struct AudioDock {
    pub(super) data: DockData,
    clip: (i64, i64),
    viewport: Viewport,
    content: f64,
    meters: Vec<MeterEntry>,
    step: i64,
    play_start: i64,
    playhead: Option<i64>,
    can_split: bool,
}

#[derive(Default)]
pub(super) struct Preview {
    span: Option<(i64, i64)>,
    guide: Option<i64>,
}

impl AudioDock {
    pub(super) fn view(&self, preview: &Preview) -> AudioView<'_> {
        AudioView {
            facts: &self.data.facts,
            wave: &self.data.wave,
            lead: &self.data.lead,
            tail: &self.data.tail,
            missing: self.data.missing,
            clip: self.clip,
            preview: preview.span,
            guide: preview.guide,
            viewport: self.viewport,
            content_ticks: self.content,
            meters: &self.meters,
            grid_step: self.step,
            play_start: self.play_start,
            playhead: self.playhead,
            color: self.data.color,
            can_split: self.can_split,
        }
    }
}

fn content_of(project: &Project, found: &Clip) -> f64 {
    let end = project
        .clip_end(found.id)
        .map_or(found.start.0, |end| end.0);
    let reach = source_span(project, found).map_or(end, |(_, last)| last.max(end));
    let pad = ((end - found.start.0) / MARGIN_DIVISOR).max(1);
    reach.saturating_add(pad) as f64
}

fn splits_at(project: &Project, found: &Clip, at: Tick) -> bool {
    let Some(end) = project.clip_end(found.id) else {
        return false;
    };
    if !(found.start < at && at < end) {
        return false;
    }
    let Some(asset) = project.assets().get(&found.asset) else {
        return false;
    };
    let Ok(native) = project.tempo_map().at_rate(asset.sample_rate) else {
        return false;
    };
    let first = native.frame_at(at) - native.frame_at(found.start);
    first > 0 && found.source_frames - first > 0
}

impl Workbench {
    pub fn audio_viewport(&self) -> Viewport {
        self.detail.audio.viewport
    }

    pub fn audio_open(&self) -> bool {
        self.nav.tab == Some(Tab::Clip)
            && self
                .nav
                .dock
                .is_some_and(|id| self.studio.project().clips().contains_key(&id))
    }

    pub fn audio_gesture(&self) -> bool {
        self.detail.audio.gesture.is_some()
    }

    pub fn audio_facts(&self) -> &[(String, String)] {
        &self.detail.audio.shown.facts
    }

    pub fn audio_can_split(&self) -> bool {
        self.detail.audio.shown.can_split
    }

    pub fn audio_missing(&self) -> bool {
        self.detail.audio.shown.missing
    }

    pub fn audio_preview_span(&self) -> Option<(i64, i64)> {
        self.detail.audio.shown.preview
    }

    pub fn audio_context_columns(&self) -> (usize, usize) {
        self.detail.audio.shown.context
    }

    pub(super) fn audio_dock(
        &mut self,
        dock: Option<ClipId>,
        layout: &ShellLayout,
        full: bool,
    ) -> Option<AudioDock> {
        self.detail.audio.shown = Shown::default();
        let id = dock?;
        let found = *self.studio.project().clips().get(&id)?;
        let room = if full { layout.page } else { layout.dock };
        let top_cut = if full { 52.0 } else { 28.0 };
        let body = Rect::new(
            room.x,
            room.y + top_cut,
            room.width,
            (room.height - top_cut).max(0.0),
        );
        let wave = audio_clip_layout(body).wave;
        self.detail.audio.follow(id);
        self.detail.audio.width = f64::from(wave.width);
        let project = self.studio.project();
        self.detail.audio.fit(project, &found);
        let viewport = self.detail.audio.viewport;
        let mut waves = Waves {
            studio: &self.studio,
            cache: &mut self.cache,
        };
        let data = dock_data(
            project,
            self.studio.statuses(),
            id,
            viewport,
            self.detail.audio.width,
            &mut waves,
        )?;
        let meter = left_meter(project, viewport);
        let idle = !self.studio.editor().busy();
        let play_start = self.studio.editor().play_start();
        let can_split = idle && splits_at(project, &found, play_start);
        self.detail.audio.shown = Shown {
            facts: data.facts.clone(),
            can_split,
            missing: data.missing,
            preview: None,
            context: (inked(&data.lead), inked(&data.tail)),
        };
        Some(AudioDock {
            data,
            clip: (found.start.0, project.clip_end(id)?.0),
            viewport,
            content: content_of(project, &found),
            meters: meters_for_ui(project.meter_map()),
            step: self
                .view
                .grid
                .effective(meter.beat().0, meter.bar().0, viewport.scale),
            play_start: play_start.0,
            playhead: self.playhead(),
            can_split,
        })
    }

    pub(super) fn audio_preview(&mut self, arrangement: &ArrangementView) -> Preview {
        let running = self.detail.audio.gesture.is_some();
        let span = arrangement
            .ghosts
            .first()
            .filter(|_| running)
            .map(|ghost| (ghost.start, ghost.end));
        self.detail.audio.shown.preview = span;
        Preview {
            span,
            guide: arrangement.guide.filter(|_| running),
        }
    }

    fn audio_context(&self) -> ViewContext {
        ViewContext {
            viewport: self.detail.audio.viewport,
            width_px: self.detail.audio.width,
            grid: self.view.grid,
            mac: cfg!(target_os = "macos"),
        }
    }

    pub(super) fn audio_action(&mut self, action: AudioAction) {
        let Some(id) = self.nav.dock.filter(|_| self.audio_open()) else {
            return;
        };
        let ctx = self.audio_context();
        self.frame_state.touched += 1;
        let applied = match action {
            AudioAction::Trim {
                edge,
                phase,
                tick,
                modifiers,
            } => {
                let trim = ArrangementAction::Trim {
                    clip: id.0,
                    edge,
                    phase,
                    tick,
                    modifiers,
                };
                let applied = self.apply(trim, ctx);
                let running = matches!(phase, DragPhase::Begin | DragPhase::Update);
                self.detail.audio.gesture = running.then_some((id, edge));
                applied
            }
            AudioAction::SetPlayStart { tick } => {
                self.apply(ArrangementAction::SetPlayStart { tick }, ctx)
            }
            AudioAction::Split => self.split_dock_clip(id),
            AudioAction::Fit => {
                self.detail.audio.fitted = false;
                Applied::default()
            }
            AudioAction::Zoom { anchor_px, factor } => {
                if let Some(content) = self.audio_content(id) {
                    let zoomed = self.detail.audio.viewport.zoom_at(
                        f64::from(anchor_px),
                        factor,
                        content,
                        self.detail.audio.width,
                    );
                    self.detail.audio.viewport = zoomed;
                }
                Applied::default()
            }
            AudioAction::ScrollTimeline { left_ticks } => {
                if let Some(content) = self.audio_content(id) {
                    let moved = Viewport {
                        left: left_ticks,
                        scale: self.detail.audio.viewport.scale,
                    };
                    self.detail.audio.viewport = moved.clamped(content, self.detail.audio.width);
                }
                Applied::default()
            }
        };
        self.after(applied);
    }

    fn audio_content(&self, id: ClipId) -> Option<f64> {
        let project = self.studio.project();
        Some(content_of(project, project.clips().get(&id)?))
    }

    fn split_dock_clip(&mut self, id: ClipId) -> Applied {
        let ctx = self.audio_context();
        let only = BTreeSet::from([id]);
        let picked = self.studio.editor().selection().clips == only;
        if !picked && !self.studio.editor().busy() {
            let play_start = self.studio.editor().play_start();
            let click = ArrangementAction::ClickClip {
                clip: id.0,
                modifiers: Modifiers::default(),
            };
            self.apply(click, ctx);
            self.studio.set_play_start(play_start.0 as f64);
        }
        self.perform(AppAction::SplitAtPlayStart, ctx)
    }

    pub(super) fn audio_keys(&mut self, action: AppAction) -> Option<Applied> {
        let id = self.nav.dock.filter(|_| self.audio_open())?;
        (action == AppAction::SplitAtPlayStart && self.nav.focus_dock)
            .then(|| self.split_dock_clip(id))
    }

    pub(super) fn guard_audio(&mut self, open: bool, layout: &ShellLayout) {
        if !self.studio.editor().busy() {
            self.detail.audio.gesture = None;
        }
        let Some((clip, edge)) = self.detail.audio.gesture else {
            return;
        };
        let full = open && self.nav.tab.is_some() && self.nav.full;
        let room = if full { layout.page } else { layout.dock };
        let drawn = room.width > 0.0 && room.height > 0.0;
        if open && drawn && self.audio_open() && self.nav.dock == Some(clip) {
            return;
        }
        let cancel = ArrangementAction::Trim {
            clip: clip.0,
            edge,
            phase: DragPhase::Cancel,
            tick: 0.0,
            modifiers: Modifiers::default(),
        };
        let ctx = self.audio_context();
        let applied = self.apply(cancel, ctx);
        self.detail.audio.gesture = None;
        self.workspace_ui.audio = AudioState::default();
        self.after(applied);
    }
}
