use std::path::PathBuf;

use purloom_app::legacy_domain::timeline::{GridMode, Viewport};
use purloom_app::legacy_domain::views::ArrangementAction as Act;
use purloom_app::legacy_domain::views::{
    ClipEdge, ContextTarget, ControlPhase, DragPhase, LoopGrab,
};
use purloom_app::legacy_domain::Modifiers;
use purloom_app::lifecycle::Choice;
use purloom_app::{AppAction as A, ExportRequest, ViewContext};
use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{AssetId, ClipId, Command, LoopRange, Project, Tick, TrackId, TrackMix};
use purloom_engine::{ExportRange, ExportRate};
use purloom_gfx::Point;

use super::Dice;
use crate::studio_e2e_support::gestures::ctx;

pub const ACTIONS: [A; 30] = [
    A::Undo,
    A::Redo,
    A::SelectAll,
    A::Escape,
    A::SelectClipPrev { extend: false },
    A::SelectClipNext { extend: true },
    A::SelectTrackAbove,
    A::SelectTrackBelow,
    A::DeleteSelection,
    A::DuplicateSelection,
    A::SplitAtPlayStart,
    A::NudgeLeft { fine: false },
    A::NudgeRight { fine: true },
    A::AddAudioTrack,
    A::MoveTrackUp,
    A::MoveTrackDown,
    A::PlayStop,
    A::StopOrHome,
    A::ToggleLoop,
    A::ZoomIn,
    A::ZoomOut,
    A::GridFiner,
    A::GridCoarser,
    A::ToggleAdaptiveGrid,
    A::ToggleSnap,
    A::NewProject,
    A::OpenProject,
    A::SaveProject,
    A::ImportAudio,
    A::ExportAudio,
];

const HOSTILE: [f64; 8] = [
    f64::NAN,
    f64::INFINITY,
    f64::NEG_INFINITY,
    -1.0,
    0.0,
    1e300,
    -1e300,
    9.0e18,
];

const WIDE: [i64; 6] = [i64::MIN, i64::MAX, i64::MAX - 1, -1, 0, i64::MAX / 2];

const NAMES: [&str; 7] = [
    "",
    "Lead",
    "a\u{7}b",
    "项目",
    "  padded  ",
    "Audio 1",
    "a very long name",
];

pub fn context(dice: &mut Dice) -> ViewContext {
    if !dice.chance(30) {
        return ctx();
    }
    let scale = [0.0, 1e-9, 0.5, 4.0, 1e6, -2.0, f64::NAN, f64::INFINITY];
    let left = [0.0, -1e9, 12_345.5, 9.0e18, f64::NAN, f64::NEG_INFINITY];
    let width = [0.0, 1_200.0, 1.0, -5.0, 1e12, f64::NAN];
    let step = [0, 1, 15, 960, -4, i64::MAX, i64::MIN];
    ViewContext {
        viewport: Viewport {
            left: dice.pick(&left),
            scale: dice.pick(&scale),
        },
        width_px: dice.pick(&width),
        grid: GridMode {
            adaptive: dice.chance(50),
            step: dice.pick(&step),
        },
        mac: dice.chance(50),
    }
}

fn row(dice: &mut Dice) -> usize {
    if dice.chance(8) {
        return dice.pick(&[7, 64, usize::MAX]);
    }
    dice.below(7)
}

fn level(dice: &mut Dice, tenths: usize, low: f32) -> f32 {
    if dice.chance(8) {
        let hostile = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1e30,
            -1e30,
            4.5,
            -0.5,
        ];
        return dice.pick(&hostile);
    }
    dice.below(tenths) as f32 / 10.0 + low
}

fn wide_range(dice: &mut Dice, low: i64, high: i64) -> i64 {
    if dice.chance(8) {
        return dice.pick(&WIDE);
    }
    dice.range(low, high)
}

pub fn tick(dice: &mut Dice) -> f64 {
    if dice.chance(5) {
        return dice.pick(&HOSTILE);
    }
    dice.range(-200, 9_000) as f64 + dice.below(4) as f64 / 4.0
}

fn modifiers(dice: &mut Dice) -> Modifiers {
    Modifiers {
        shift: dice.chance(30),
        control: dice.chance(30),
        alt: dice.chance(10),
        meta: dice.chance(10),
    }
}

fn some<T: Copy>(dice: &mut Dice, items: &[T], make: fn(u64) -> T) -> T {
    if items.is_empty() || dice.chance(10) {
        let id = if dice.chance(20) {
            dice.pick(&[0, u64::MAX])
        } else {
            1 + dice.below(60) as u64
        };
        make(id)
    } else {
        dice.pick(items)
    }
}

pub fn choice(dice: &mut Dice) -> Choice {
    dice.pick(&[Choice::Save, Choice::Discard, Choice::Cancel])
}

pub fn action(dice: &mut Dice) -> A {
    dice.pick(&ACTIONS)
}

pub fn arrangement(dice: &mut Dice, project: &Project) -> Act {
    let ids: Vec<u64> = project.clips().keys().map(|id| id.0).collect();
    let clip = some(dice, &ids, |n| n);
    let (track, tick, m) = (row(dice), tick(dice), modifiers(dice));
    let phase = dice.pick(&[
        DragPhase::Begin,
        DragPhase::Update,
        DragPhase::End,
        DragPhase::Cancel,
    ]);
    let control = dice.pick(&[ControlPhase::Begin, ControlPhase::Update, ControlPhase::End]);
    let control = if dice.chance(10) {
        ControlPhase::Instant
    } else {
        control
    };
    match dice.below(20) {
        0 | 1 => Act::ClickClip { clip, modifiers: m },
        2 => Act::ClickEmpty {
            track: Some(track),
            tick,
            modifiers: m,
        },
        3 => Act::Marquee {
            tick_from: tick,
            tick_to: tick + 5_000.0,
            row_from: track,
            row_to: row(dice),
            modifiers: m,
        },
        4..=6 => Act::ClipDrag {
            clip,
            phase,
            delta_ticks: tick,
            delta_rows: dice.below(5) as i32 - 2,
            modifiers: m,
        },
        7 => Act::Trim {
            clip,
            edge: dice.pick(&[ClipEdge::Start, ClipEdge::End]),
            phase,
            tick,
            modifiers: m,
        },
        8 => Act::Loop {
            grab: dice.pick(&[
                LoopGrab::New,
                LoopGrab::Move,
                LoopGrab::Start,
                LoopGrab::End,
            ]),
            phase,
            from_tick: tick,
            to_tick: tick + 960.0,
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
            gain: level(dice, 45, -0.2),
            phase: control,
        },
        14 => Act::SetPan {
            track,
            pan: level(dice, 23, -1.1),
            phase: control,
        },
        15 => Act::ContextMenu {
            target: dice.pick(&[
                ContextTarget::Clip(clip),
                ContextTarget::Track(track),
                ContextTarget::Empty {
                    track: Some(track),
                    tick,
                },
                ContextTarget::Empty { track: None, tick },
            ]),
            at: Point::new(level(dice, 100, 0.0), level(dice, 100, 0.0)),
        },
        16 => Act::SetPlayStart { tick },
        17 => Act::ScrollTimeline { left_ticks: tick },
        18 => Act::Zoom {
            anchor_px: level(dice, 15_000, -100.0),
            factor: dice.pick(&[0.5, 2.0, f64::NAN, 0.0]),
        },
        _ => Act::ScrollRows {
            top_px: level(dice, 4_000, -100.0),
        },
    }
}

pub fn name(dice: &mut Dice) -> String {
    if dice.chance(5) {
        return dice.pick(&["é".repeat(5_000), "x".repeat(70_000), "\u{0}".repeat(300)]);
    }
    dice.pick(&NAMES).to_owned()
}

pub fn command(dice: &mut Dice, project: &Project) -> Command {
    let tracks: Vec<TrackId> = project.tracks().iter().map(|track| track.id).collect();
    let clips: Vec<ClipId> = project.clips().keys().copied().collect();
    let assets: Vec<AssetId> = project.assets().keys().copied().collect();
    let (track, clip, asset) = (
        some(dice, &tracks, TrackId),
        some(dice, &clips, ClipId),
        some(dice, &assets, AssetId),
    );
    let start = Tick(wide_range(dice, -50, 8_000));
    let frames = wide_range(dice, -5, 6_000);
    let offset = wide_range(dice, 0, 300);
    match dice.below(14) {
        0 if tracks.len() < 24 => Command::AddTrack { name: name(dice) },
        1 => Command::RemoveTrack { id: track },
        2 | 0 => Command::RenameTrack {
            id: track,
            name: name(dice),
        },
        3 => Command::MoveTrack {
            id: track,
            position: if dice.chance(8) {
                usize::MAX
            } else {
                dice.below(8)
            },
        },
        4 => Command::SetTrackMix {
            id: track,
            mix: TrackMix {
                gain: level(dice, 30, 0.0),
                pan: level(dice, 21, -1.0),
                mute: dice.chance(20),
                solo: dice.chance(20),
            },
        },
        5 | 6 => Command::AddClip {
            track,
            asset,
            start,
            source_offset: offset,
            source_frames: frames,
        },
        7 => Command::RemoveClip { id: clip },
        8 | 9 => Command::MoveClip {
            id: clip,
            track,
            start,
        },
        10 => Command::TrimClip {
            id: clip,
            start,
            source_offset: offset,
            source_frames: frames,
        },
        11 => {
            let end = Tick(start.0.saturating_add(dice.range(-100, 4_000)));
            Command::SetLoopRange(dice.chance(80).then_some(LoopRange { start, end }))
        }
        12 => Command::RemoveAsset { id: asset },
        _ => Command::AddAsset {
            rel_path: "media/ghost.wav".to_owned(),
            content_hash: "0".repeat(64),
            channels: 1,
            sample_rate: 44_100,
            frames: 4_410,
        },
    }
}

pub fn export_request(dice: &mut Dice, output: PathBuf) -> ExportRequest {
    let current = dice.chance(50);
    let rate = dice.pick(&[22_050, 44_100, 48_000, 96_000]);
    ExportRequest {
        output,
        engine_rate: dice.pick(&[44_100, 48_000]),
        rate: if current {
            ExportRate::Current
        } else {
            ExportRate::Hz(rate)
        },
        format: dice.pick(&[
            OutputFormat::Pcm16,
            OutputFormat::Pcm24,
            OutputFormat::Float32,
        ]),
        dither: dice.chance(30).then_some(Dither::Tpdf),
        range: ExportRange::Arrangement,
    }
}
