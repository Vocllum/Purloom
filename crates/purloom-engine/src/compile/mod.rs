use std::collections::BTreeMap;
use std::fmt;

use purloom_audio_io::Pcm;
use purloom_core::{EdgeFadeMode, EdgeFades, Track, TrackId, TrackKind};

use crate::graph::LiveHandle;
#[cfg(test)]
use crate::launcher::LaunchGrid;
use crate::plan::{PlanBus, MAX_ENGINE_RATE, MIN_ENGINE_RATE};
use crate::RenderPlan;

mod chain;
mod comping;
mod connection;
mod diagnostics;
mod events;
mod flatten;
mod graph;
mod lanes;
mod launcher_warp;
mod origins;
mod overlap;
mod pass;
pub(crate) mod pdc;
mod prepare;
#[cfg(test)]
mod prepared_warp;
mod seam;
mod sources;
mod stretch;
mod time;
mod upgrade;

use crate::bus::clip_switch::ClipOrigins;
pub use connection::check_connection;
pub use diagnostics::{Diagnostic, DiagnosticKind, Severity, Subject};
pub use events::{compile_events, compile_events_within, note_take_spans};
pub use flatten::{
    compile_sidechain_plan, compile_sidechain_plan_with_taps, compute_flat_pdc, flatten,
    flatten_with_cross_mod, CompiledMixerMod, CompiledSidechainPlan, CompiledSidechainRoute,
    CrossDeviceModRoute, CrossModFlattenResult, FlatPdcPlan, MixerModTarget, SidechainTap,
    SidechainTapOverride, SidechainTargetKind, TrackPdcBreakdown,
};
pub use graph::Budget;
pub use lanes::{compile_lanes, LanePlan};
pub(crate) use pass::compile_with_insert_layout;
pub use pass::{
    compile, compile_live, compile_live_with_insert_layout, compile_live_with_plugin_latencies,
    compile_track, compile_with_plugin_latencies, compile_with_policy,
};
#[doc(hidden)]
pub use pass::{compile_with_edge_fade, compile_with_event_limit};
use pdc::GraphCompileSummary;
pub use prepare::prepare_assets;
pub use seam::keeps_arrangement_edges;
pub(in crate::compile) use sources::Sources;
pub use sources::{playback_clip_end, OfflineLoopEnd, OfflineTakeEnd};
pub use time::{place_clip, Placement};
pub use upgrade::{
    drum_kit, factory_def, factory_definitions, plan_expand, plan_expand_report, plan_upgrade,
    plan_upgrade_report, plan_upgrade_to, plan_upgrade_with, template_def, Dropped, Planned,
    UpgradeError,
};

fn solo_safe(kind: TrackKind) -> bool {
    matches!(
        kind,
        TrackKind::Master | TrackKind::Return | TrackKind::Group
    )
}

pub(crate) fn routed_audible(track: &Track, any_solo: bool) -> bool {
    if solo_safe(track.kind) {
        !track.mix.mute
    } else {
        crate::mix::audible(any_solo, track.mix.solo, track.mix.mute)
    }
}

pub const EDGE_FADE_MS: f64 = EdgeFades::LEGACY.length_us as f64 / 1_000.0;

#[derive(Clone, Copy)]
enum ClipFades {
    Project(EdgeFades),
    OverrideMs(f64),
}

impl ClipFades {
    fn for_slice(self, rate: u32, pcm: &Pcm, slice: Placement) -> (u32, u32) {
        self.for_edges(rate, slice.frames, |at| {
            needs_edge_fade(pcm, slice.pcm_start + at)
        })
    }

    fn for_edges(self, rate: u32, len: u64, needs: impl Fn(u64) -> bool) -> (u32, u32) {
        let (frames, mode) = match self {
            Self::Project(fades) => (
                time::edge_fade_frames(rate, fades.length_us, len),
                fades.mode,
            ),
            Self::OverrideMs(ms) => (
                time::edge_fade_override_frames(rate, ms, len),
                EdgeFadeMode::Always,
            ),
        };
        match mode {
            EdgeFadeMode::OnDemand if frames > 0 => {
                let fade = |frame| {
                    if needs(frame) {
                        frames
                    } else {
                        0
                    }
                };
                (fade(0), fade(len - 1))
            }
            EdgeFadeMode::Always | EdgeFadeMode::OnDemand => (frames, frames),
        }
    }

    fn for_print(self) -> Self {
        match self {
            Self::Project(fades) => Self::Project(EdgeFades {
                mode: EdgeFadeMode::OnDemand,
                ..fades
            }),
            Self::OverrideMs(_) => self,
        }
    }

    fn for_launcher(self) -> Self {
        match self {
            Self::Project(fades) => Self::Project(EdgeFades {
                length_us: fades.length_us.min(EdgeFades::LEGACY.length_us),
                ..fades
            }),
            Self::OverrideMs(_) => self,
        }
    }
}

const EDGE_FADE_PEAK: f32 = 1.0 / 4_096.0;

fn needs_edge_fade(pcm: &Pcm, frame: u64) -> bool {
    let channels = usize::from(pcm.channels);
    let first = frame as usize * channels;
    let peak = pcm.samples[first..first + channels]
        .iter()
        .map(|sample| sample.abs())
        .fold(0.0_f32, f32::max);
    peak > EDGE_FADE_PEAK
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileError {
    Rate(u32),
    UnknownTrack(TrackId),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rate(rate) => write!(
                f,
                "the engine rate {rate} Hz is outside {MIN_ENGINE_RATE} to {MAX_ENGINE_RATE} Hz"
            ),
            Self::UnknownTrack(track) => write!(f, "the project has no track {}", track.0),
        }
    }
}

impl std::error::Error for CompileError {}

#[derive(Debug)]
pub struct Compiled {
    pub plan: RenderPlan,
    pub diagnostics: Vec<Diagnostic>,
    pub live: BTreeMap<u64, LiveHandle>,
    /// Budget bytes `TrackBuild::cost` reports for each bus in `live`.
    pub costs: BTreeMap<u64, u64>,
    pub content_end: i64,
    pub tail_frames: u64,
    pub(crate) summary: GraphCompileSummary,
}

impl Compiled {
    pub fn summary(&self) -> &GraphCompileSummary {
        &self.summary
    }
}

#[derive(Debug)]
pub struct TrackBuild {
    pub bus: PlanBus,
    pub live: Option<LiveHandle>,
    pub diagnostics: Vec<Diagnostic>,
    pub end: i64,
    pub tail: u64,
    /// Estimated graph runtime bytes charged, or 0 for a bypass or legacy chain.
    pub cost: u64,
    /// Flat mixer audibility, before group, return and master routing.
    pub heard: bool,
    pub(crate) bypass_chain_latency: u32,
    pub(crate) summary: GraphCompileSummary,
}

impl TrackBuild {
    pub fn summary(&self) -> &GraphCompileSummary {
        &self.summary
    }
}

fn check_rate(rate: u32) -> Result<(), CompileError> {
    if (MIN_ENGINE_RATE..=MAX_ENGINE_RATE).contains(&rate) {
        Ok(())
    } else {
        Err(CompileError::Rate(rate))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use purloom_audio_io::{encode_wav, AssetStore, Dither, OutputFormat};
    use purloom_core::{
        hash_file, AssetId, ClipId, Command, CompSettings, History, LaneId, Meter, MeterMap,
        Project, ProjectStudioFlags, Tempo, TempoMap, Tick, TrackId, PPQ,
    };
    use purloom_devices::ModuleRegistry;

    use super::{compile, prepare_assets, LaunchGrid};
    use crate::{render_offline, EngineConfig};

    struct TempMediaDir(PathBuf);

    impl TempMediaDir {
        fn new(label: &str) -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "purloom-compile-comp-{label}-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempMediaDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const TEST_RATE: u32 = 48_000;

    fn write_constant_asset(
        project: &mut Project,
        history: &mut History,
        dir: &TempMediaDir,
        name: &str,
        frames: usize,
        value: f32,
    ) -> AssetId {
        let samples = vec![value; frames * 2];
        let bytes =
            encode_wav(&samples, 2, TEST_RATE, OutputFormat::Float32, Dither::None).unwrap();
        let path = dir.0.join(name);
        fs::write(&path, bytes).unwrap();
        let hash = hash_file(&path).unwrap();
        let changes = history
            .do_changes(
                project,
                Command::AddAsset {
                    rel_path: name.to_owned(),
                    content_hash: hash,
                    channels: 2,
                    sample_rate: TEST_RATE,
                    frames: frames as i64,
                },
            )
            .unwrap();
        AssetId(changes.created[0])
    }

    #[test]
    fn quantization_uses_meter_change_boundaries_and_the_engine_rate_map() {
        let changes = [(Tick(PPQ), Tempo::from_milli_bpm(90_000).unwrap())];
        let tempo = TempoMap::new(Tempo::DEFAULT, &changes).unwrap();
        let triple = Meter::new(3, 4).unwrap();
        let meter = MeterMap::new(&[(Tick::ZERO, Meter::COMMON), (Tick(2 * PPQ), triple)]).unwrap();
        let grid = LaunchGrid {
            rate: tempo.at_rate(44_100).unwrap(),
            meter,
        };
        let frame = |ticks| grid.rate.frame_at(Tick(ticks));
        assert_eq!(grid.next_bar(frame(PPQ) + 9), frame(2 * PPQ));
        assert_eq!(grid.next_bar(frame(2 * PPQ) - 1), frame(2 * PPQ));
        assert_eq!(grid.next_bar(frame(2 * PPQ)), frame(5 * PPQ));
        assert_eq!(grid.next_bar(frame(5 * PPQ) + 1), frame(8 * PPQ));
    }

    #[test]
    fn unused_take_source_clips_never_bleed_over_active_comp() {
        const RATE: u32 = 48_000;
        const FRAMES: usize = 2_400; // 96 ticks @ 120 BPM (25 frames/tick)
        let dir = TempMediaDir::new("take-bleed");
        let mut project = Project::new();
        let mut history = History::new();

        let track = TrackId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTrack {
                        name: "Vox".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        let a1 = write_constant_asset(&mut project, &mut history, &dir, "t1.wav", FRAMES, 0.2);
        let a2 = write_constant_asset(&mut project, &mut history, &dir, "t2.wav", FRAMES, 0.4);
        let a3 = write_constant_asset(&mut project, &mut history, &dir, "t3.wav", FRAMES, 0.6);

        let mut add_take = |asset: AssetId, name: &str| -> (ClipId, LaneId) {
            let clip = ClipId(
                history
                    .do_changes(
                        &mut project,
                        Command::AddClip {
                            track,
                            asset,
                            start: Tick(0),
                            source_offset: 0,
                            source_frames: FRAMES as i64,
                        },
                    )
                    .unwrap()
                    .created[0],
            );
            let lane = LaneId(
                history
                    .do_changes(
                        &mut project,
                        Command::AddTakeLane {
                            track,
                            name: name.to_owned(),
                        },
                    )
                    .unwrap()
                    .created[0],
            );
            history
                .do_(
                    &mut project,
                    Command::SetTakeLaneSourceClip {
                        id: lane,
                        source_clip: Some(clip),
                    },
                )
                .unwrap();
            (clip, lane)
        };

        let (c1, l1) = add_take(a1, "Take 1");
        let (_c2, _l2) = add_take(a2, "Take 2");
        let (c3, l3) = add_take(a3, "Take 3");

        // Only Take 3 is active over [0, 96); Take 1 and Take 2 have empty active_ranges.
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l3,
                    active_ranges: vec![(Tick(0), Tick(96), c3)],
                },
            )
            .unwrap();

        let mut store = AssetStore::new(dir.0.clone(), 1 << 24);
        let reg = ModuleRegistry::builtin();
        prepare_assets(&project, &mut store, RATE).unwrap();
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        assert_eq!(compiled.plan.buses()[0].clips.len(), 1);
        let out = render_offline(EngineConfig::new(RATE), compiled.plan, FRAMES).unwrap();
        let mid = out[1_200 * 2];
        assert!(
            (mid - 0.6).abs() < 1e-4,
            "expected only active Take 3 (0.6) without unused take bleed, got {mid}"
        );

        // Partial comp: Take 1 owns [0, 48), Take 3 owns [48, 96), Take 2 remains completely inactive.
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l1,
                    active_ranges: vec![(Tick(0), Tick(48), c1)],
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l3,
                    active_ranges: vec![(Tick(48), Tick(96), c3)],
                },
            )
            .unwrap();

        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        assert_eq!(compiled.plan.buses()[0].clips.len(), 2);
        let out = render_offline(EngineConfig::new(RATE), compiled.plan, FRAMES).unwrap();
        assert!(
            (out[400 * 2] - 0.2).abs() < 1e-4,
            "expected Take 1 (0.2) in first half, got {}",
            out[400 * 2]
        );
        assert!(
            (out[2_000 * 2] - 0.6).abs() < 1e-4,
            "expected Take 3 (0.6) in second half, got {}",
            out[2_000 * 2]
        );
    }

    #[test]
    fn live_comp_compilation_applies_project_comp_settings_crossfade() {
        const RATE: u32 = 48_000;
        const FRAMES: usize = 2_400; // 96 ticks @ 120 BPM
        let dir = TempMediaDir::new("comp-xfade");
        let mut project = Project::new();
        let mut history = History::new();

        let track = TrackId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTrack {
                        name: "Vox".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        let a1 = write_constant_asset(&mut project, &mut history, &dir, "a.wav", FRAMES, 1.0);
        let a2 = write_constant_asset(&mut project, &mut history, &dir, "b.wav", FRAMES, 1.0);
        let c1 = ClipId(
            history
                .do_changes(
                    &mut project,
                    Command::AddClip {
                        track,
                        asset: a1,
                        start: Tick(0),
                        source_offset: 0,
                        source_frames: FRAMES as i64,
                    },
                )
                .unwrap()
                .created[0],
        );
        let c2 = ClipId(
            history
                .do_changes(
                    &mut project,
                    Command::AddClip {
                        track,
                        asset: a2,
                        start: Tick(0),
                        source_offset: 0,
                        source_frames: FRAMES as i64,
                    },
                )
                .unwrap()
                .created[0],
        );
        let l1 = LaneId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTakeLane {
                        track,
                        name: "Take 1".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        let l2 = LaneId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTakeLane {
                        track,
                        name: "Take 2".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        history
            .do_(
                &mut project,
                Command::SetTakeLaneSourceClip {
                    id: l1,
                    source_clip: Some(c1),
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetTakeLaneSourceClip {
                    id: l2,
                    source_clip: Some(c2),
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l1,
                    active_ranges: vec![(Tick(0), Tick(48), c1)],
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l2,
                    active_ranges: vec![(Tick(48), Tick(96), c2)],
                },
            )
            .unwrap();

        // 10 ms at 48 kHz = 480 frames (+/-240 frames around seam at frame 1200), linear curve.
        project
            .set_studio_flags(ProjectStudioFlags {
                comp_settings: CompSettings {
                    crossfade_ms: 10.0,
                    curve: 0.0,
                    auto_xfade: true,
                    ..CompSettings::default()
                },
                ..ProjectStudioFlags::default()
            })
            .unwrap();

        let mut store = AssetStore::new(dir.0.clone(), 1 << 24);
        let reg = ModuleRegistry::builtin();
        prepare_assets(&project, &mut store, RATE).unwrap();
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        let clips = &compiled.plan.buses()[0].clips;
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].start, 0);
        assert_eq!(clips[0].end(), 1_440);
        assert_eq!(clips[0].fade_out, 480);
        assert_eq!(clips[1].start, 960);
        assert_eq!(clips[1].end(), 2_400);
        assert_eq!(clips[1].fade_in, 480);

        let out = render_offline(EngineConfig::new(RATE), compiled.plan, FRAMES).unwrap();
        let seam_sample = out[1_200 * 2];
        assert!(
            (seam_sample - 1.0).abs() < 0.01,
            "linear overlapping crossfade at seam must stay near 1.0 instead of dipping to 0, got {seam_sample}"
        );

        // Equal-power curve (0.4 -> sqrt(t)) preserves curve metadata on seam clips.
        project
            .set_studio_flags(ProjectStudioFlags {
                comp_settings: CompSettings {
                    crossfade_ms: 10.0,
                    curve: 0.4,
                    auto_xfade: true,
                    ..CompSettings::default()
                },
                ..ProjectStudioFlags::default()
            })
            .unwrap();
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        let clips = &compiled.plan.buses()[0].clips;
        assert!((clips[0].fade_out_curve - 0.4).abs() < 1e-6);
        assert!((clips[1].fade_in_curve - 0.4).abs() < 1e-6);

        // Disabling auto_xfade restores non-overlapping abutting boundaries.
        project
            .set_studio_flags(ProjectStudioFlags {
                comp_settings: CompSettings {
                    crossfade_ms: 10.0,
                    curve: 0.0,
                    auto_xfade: false,
                    ..CompSettings::default()
                },
                ..ProjectStudioFlags::default()
            })
            .unwrap();
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        let clips = &compiled.plan.buses()[0].clips;
        assert_eq!(clips[0].end(), 1_200);
        assert_eq!(clips[1].start, 1_200);
    }
}
