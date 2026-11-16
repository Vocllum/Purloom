#![allow(dead_code)]

use std::collections::BTreeMap;

use purloom_app::{arrangement_view, content_of, Applied, Editor, ViewContext, ViewState};
use purloom_core::{AssetId, Clip, ClipId, History, Project, Tick, TrackId};
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::{ArrangementAction as Act, ArrangementView, ClipEdge, DragPhase};
use purloom_ui::Modifiers;

use crate::workbench_common::Doubles;

pub const fn mods(shift: bool, control: bool, alt: bool, meta: bool) -> Modifiers {
    Modifiers {
        shift,
        control,
        alt,
        meta,
    }
}

pub const NONE: Modifiers = mods(false, false, false, false);
pub const SHIFT: Modifiers = mods(true, false, false, false);
pub const CTRL: Modifiers = mods(false, true, false, false);
pub const ALT: Modifiers = mods(false, false, true, false);
pub const META: Modifiers = mods(false, false, false, true);

pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn below(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % bound as u64) as usize
    }
}

pub fn click(clip: ClipId, modifiers: Modifiers) -> Act {
    Act::ClickClip {
        clip: clip.0,
        modifiers,
    }
}

pub fn empty(modifiers: Modifiers) -> Act {
    Act::ClickEmpty {
        track: Some(0),
        tick: 10.0,
        modifiers,
    }
}

pub fn marquee(ticks: (f64, f64), rows: (usize, usize), modifiers: Modifiers) -> Act {
    let (tick_from, tick_to, row_from, row_to) = (ticks.0, ticks.1, rows.0, rows.1);
    Act::Marquee {
        tick_from,
        tick_to,
        row_from,
        row_to,
        modifiers,
    }
}

pub fn drag(clip: ClipId, phase: DragPhase, at: (f64, i32), modifiers: Modifiers) -> Act {
    let (delta_ticks, delta_rows) = at;
    Act::ClipDrag {
        clip: clip.0,
        phase,
        delta_ticks,
        delta_rows,
        modifiers,
    }
}

pub fn trim(clip: ClipId, edge: ClipEdge, phase: DragPhase, tick: f64, m: Modifiers) -> Act {
    Act::Trim {
        clip: clip.0,
        edge,
        phase,
        tick,
        modifiers: m,
    }
}

pub fn project(rate: u32, asset_frames: i64, tracks: usize) -> (Project, AssetId, Vec<TrackId>) {
    let mut project = Project::new();
    let asset = project.add_asset("media/a.wav", "0".repeat(64), 1, rate, asset_frames);
    let tracks = (0..tracks).map(|n| project.add_track(format!("T{n}")).unwrap());
    let tracks = tracks.collect();
    (project, asset.unwrap(), tracks)
}

pub fn clip_at(project: &mut Project, track: TrackId, asset: AssetId, at: [i64; 3]) -> ClipId {
    project
        .add_clip(track, asset, Tick(at[0]), at[1], at[2])
        .unwrap()
}

pub struct Rig {
    pub project: Project,
    pub history: History,
    pub editor: Editor,
    pub ctx: ViewContext,
}

pub fn scene() -> (Rig, [ClipId; 4]) {
    let (mut p, asset, t) = project(48_000, 480_000, 3);
    let clips = [
        clip_at(&mut p, t[0], asset, [960, 0, 24_000]),
        clip_at(&mut p, t[0], asset, [3_840, 24_000, 24_000]),
        clip_at(&mut p, t[1], asset, [1_920, 100, 12_000]),
        clip_at(&mut p, t[2], asset, [4_001, 0, 2_500]),
    ];
    (Rig::new(p), clips)
}

impl Rig {
    pub fn new(project: Project) -> Self {
        let (viewport, grid) = (
            Viewport {
                left: 0.0,
                scale: 4.0,
            },
            GridMode {
                adaptive: false,
                step: 15,
            },
        );
        let ctx = ViewContext {
            viewport,
            width_px: 1_200.0,
            grid,
            mac: false,
        };
        Self {
            project,
            history: History::new(),
            editor: Editor::default(),
            ctx,
        }
    }

    pub fn act(&mut self, action: Act) -> Applied {
        let (project, history) = (&mut self.project, &mut self.history);
        self.editor.apply(project, history, action, self.ctx)
    }

    pub fn click(&mut self, clip: ClipId, modifiers: Modifiers) {
        self.act(click(clip, modifiers));
    }

    pub fn drag(
        &mut self,
        clip: ClipId,
        phase: DragPhase,
        at: (f64, i32),
        m: Modifiers,
    ) -> Applied {
        self.act(drag(clip, phase, at, m))
    }

    pub fn whole_drag(&mut self, clip: ClipId, at: (f64, i32), m: Modifiers) -> Applied {
        self.drag(clip, DragPhase::Begin, at, m);
        self.drag(clip, DragPhase::Update, at, m);
        self.drag(clip, DragPhase::End, at, m)
    }

    pub fn trim(&mut self, clip: ClipId, edge: ClipEdge, phase: DragPhase, tick: f64) -> Applied {
        self.act(trim(clip, edge, phase, tick, NONE))
    }

    pub fn whole_trim(&mut self, clip: ClipId, edge: ClipEdge, tick: f64) -> Applied {
        self.trim(clip, edge, DragPhase::Begin, tick);
        self.trim(clip, edge, DragPhase::Update, tick);
        self.trim(clip, edge, DragPhase::End, tick)
    }

    pub fn undo_len(&self) -> usize {
        self.history.undo_len()
    }

    pub fn undo(&mut self) -> Applied {
        self.editor.undo(&mut self.project, &mut self.history)
    }

    pub fn redo(&mut self) -> Applied {
        self.editor.redo(&mut self.project, &mut self.history)
    }

    pub fn clip(&self, id: ClipId) -> Clip {
        self.project.clips()[&id]
    }

    pub fn place(&self, id: ClipId) -> (usize, i64, i64) {
        let clip = self.clip(id);
        let row = self
            .project
            .tracks()
            .iter()
            .position(|t| t.id == clip.track);
        (
            row.unwrap(),
            clip.start.0,
            self.project.clip_end(id).unwrap().0,
        )
    }

    pub fn selected(&self) -> Vec<u64> {
        self.editor
            .selection()
            .clips
            .iter()
            .map(|id| id.0)
            .collect()
    }

    pub fn view(&self) -> ArrangementView {
        let (viewport, grid) = (self.ctx.viewport, self.ctx.grid);
        let state = ViewState {
            viewport,
            grid,
            ..ViewState::default()
        };
        let mut waves = Doubles::new();
        let width = self.ctx.width_px;
        let content = content_of(&self.project);
        let mut view = arrangement_view(
            &self.project,
            &BTreeMap::new(),
            &state,
            content,
            width,
            &mut waves,
        );
        self.editor.overlay(&mut view);
        view
    }
}
