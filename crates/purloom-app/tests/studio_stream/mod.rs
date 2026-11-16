#![allow(dead_code)]

use std::collections::BTreeMap;

use purloom_app::studio::{Services, Studio};
use purloom_app::{AppAction, ViewContext};
use purloom_core::{ClipId, Project, MAX_TIME};
use purloom_gfx::Point;
use purloom_ui::views::{ArrangementAction as Act, ClipEdge, ContextTarget, ControlPhase};
use purloom_ui::views::{DragPhase, LoopGrab};

use crate::editor_common as ec;

pub struct Dice(pub u64);

impl Dice {
    pub fn below(&mut self, bound: usize) -> usize {
        let mut mix = ec::SplitMix64(self.0);
        let value = mix.below(bound);
        self.0 = mix.0;
        value
    }

    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

pub const SEEDS: [u64; 8] = [1, 7, 42, 99, 2_024, 31_337, 1_000_003, 0xDEAD_BEEF];

pub const ACTIONS: [AppAction; 32] = [
    AppAction::Undo,
    AppAction::Redo,
    AppAction::SelectAll,
    AppAction::Escape,
    AppAction::SelectClipPrev { extend: false },
    AppAction::SelectClipPrev { extend: true },
    AppAction::SelectClipNext { extend: false },
    AppAction::SelectClipNext { extend: true },
    AppAction::SelectTrackAbove,
    AppAction::SelectTrackBelow,
    AppAction::DeleteSelection,
    AppAction::DuplicateSelection,
    AppAction::SplitAtPlayStart,
    AppAction::NudgeLeft { fine: false },
    AppAction::NudgeLeft { fine: true },
    AppAction::NudgeRight { fine: false },
    AppAction::NudgeRight { fine: true },
    AppAction::AddAudioTrack,
    AppAction::MoveTrackUp,
    AppAction::MoveTrackDown,
    AppAction::PlayStop,
    AppAction::StopOrHome,
    AppAction::ToggleLoop,
    AppAction::ZoomIn,
    AppAction::ZoomOut,
    AppAction::GridFiner,
    AppAction::GridCoarser,
    AppAction::ToggleAdaptiveGrid,
    AppAction::ToggleSnap,
    AppAction::NewProject,
    AppAction::OpenProject,
    AppAction::SaveProject,
];

pub fn view_level(action: AppAction) -> bool {
    matches!(
        action,
        AppAction::ZoomIn
            | AppAction::ZoomOut
            | AppAction::GridFiner
            | AppAction::GridCoarser
            | AppAction::ToggleAdaptiveGrid
    )
}

pub fn context() -> ViewContext {
    ec::Rig::new(Project::new()).ctx
}

pub fn open(project: Project) -> Studio {
    let services = Services::headless();
    Studio::from_project(project, BTreeMap::new(), "folder".into(), services)
}

pub fn studio(with_clips: bool) -> Studio {
    let (mut project, asset, tracks) = ec::project(48_000, 480_000, 2);
    if with_clips {
        ec::clip_at(&mut project, tracks[0], asset, [960, 0, 24_000]);
        ec::clip_at(&mut project, tracks[1], asset, [1_920, 0, 12_000]);
    }
    open(project)
}

pub fn first_clip(studio: &Studio) -> u64 {
    studio.project().clips().keys().next().unwrap().0
}

pub fn click(clip: u64) -> Act {
    ec::click(ClipId(clip), ec::NONE)
}

pub fn drag(clip: u64, phase: DragPhase, ticks: f64) -> Act {
    ec::drag(ClipId(clip), phase, (ticks, 0), ec::NONE)
}

pub fn random_project(dice: &mut Dice) -> Project {
    let frames = 48_000 * (1 + dice.below(8)) as i64;
    let (mut project, asset, tracks) = ec::project(48_000, frames, 1 + dice.below(4));
    for _ in 0..dice.below(14) {
        let at = [dice.below(40_000) as i64, dice.below(24_000) as i64];
        ec::clip_at(
            &mut project,
            dice.pick(&tracks),
            asset,
            [at[0], at[1], 1 + dice.below(24_000) as i64],
        );
    }
    if project.clips().is_empty() {
        ec::clip_at(&mut project, tracks[0], asset, [960, 0, 24_000]);
    }
    project
}

pub fn real(dice: &mut Dice) -> f64 {
    let nasty = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e30,
        -1e30,
        0.0,
        MAX_TIME as f64,
    ];
    if dice.chance(60) {
        dice.pick(&nasty)
    } else {
        dice.below(40_000) as f64 - 100.0
    }
}

pub fn hostile(dice: &mut Dice, project: &Project) -> Vec<Act> {
    let ids: Vec<ClipId> = project.clips().keys().copied().collect();
    let clip = ids.first().map_or(ClipId(1), |_| dice.pick(&ids));
    let (a, b) = (real(dice), real(dice));
    let drags = [DragPhase::Begin, DragPhase::Update, DragPhase::End];
    let controls = [ControlPhase::Begin, ControlPhase::Update, ControlPhase::End];
    match dice.below(6) {
        0 => drags.map(|p| ec::drag(clip, p, (a, 0), ec::NONE)).into(),
        1 => drags
            .map(|p| ec::trim(clip, ClipEdge::End, p, a, ec::NONE))
            .into(),
        2 => drags
            .map(|phase| Act::Loop {
                grab: LoopGrab::New,
                phase,
                from_tick: a,
                to_tick: b,
                modifiers: ec::NONE,
            })
            .into(),
        3 => controls
            .map(|phase| Act::SetGain {
                track: 0,
                gain: a as f32,
                phase,
            })
            .into(),
        4 => vec![ec::marquee((a, b), (0, dice.below(5)), ec::NONE)],
        _ => vec![
            Act::SetPlayStart { tick: a },
            Act::ScrollTimeline { left_ticks: b },
        ],
    }
}

pub fn arrangement(dice: &mut Dice, project: &Project) -> Act {
    let ids: Vec<ClipId> = project.clips().keys().copied().collect();
    let clip = if ids.is_empty() || dice.chance(8) {
        ClipId(1 + dice.below(40) as u64)
    } else {
        dice.pick(&ids)
    };
    let (track, row_to, tick) = (
        dice.below(5),
        dice.below(5),
        dice.below(40_000) as f64 - 100.0,
    );
    let m = ec::mods(
        dice.chance(30),
        dice.chance(30),
        dice.chance(10),
        dice.chance(10),
    );
    let phase = dice.pick(&[DragPhase::Begin, DragPhase::Update, DragPhase::End]);
    let control = dice.pick(&[ControlPhase::Begin, ControlPhase::Update, ControlPhase::End]);
    let edge = dice.pick(&[ClipEdge::Start, ClipEdge::End]);
    let (gain, pan) = (
        dice.below(41) as f32 / 10.0,
        dice.below(21) as f32 / 10.0 - 1.0,
    );
    match dice.below(18) {
        0 | 1 => ec::click(clip, m),
        2 => ec::empty(m),
        3 => ec::marquee((tick, tick + 9_000.0), (track, row_to), m),
        4..=6 => ec::drag(clip, phase, (tick, dice.below(3) as i32 - 1), m),
        7 => ec::trim(clip, edge, phase, tick, m),
        8 => Act::Loop {
            grab: LoopGrab::New,
            phase,
            from_tick: tick.abs(),
            to_tick: tick.abs() + 960.0,
            modifiers: m,
        },
        9 => Act::ClickTrack {
            track,
            modifiers: m,
        },
        10 => Act::RenameTrack { track },
        11 => Act::ToggleMute { track },
        12 => Act::ToggleSolo {
            track,
            modifiers: m,
        },
        13 => Act::SetGain {
            track,
            gain,
            phase: control,
        },
        14 => Act::SetPan {
            track,
            pan,
            phase: control,
        },
        15 => Act::ContextMenu {
            target: ContextTarget::Clip(clip.0),
            at: Point::new(5.0, 6.0),
        },
        16 => Act::SetPlayStart { tick },
        _ => Act::ScrollTimeline { left_ticks: tick },
    }
}
