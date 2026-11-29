mod common;

use std::fs;
use std::process::Command;

use common::TestDirectory;
use purloom_core::{
    Addr, Applied, Asset, AssetId, Binding, Clip, ClipCopyMode, ClipId, ClipMixProps, ClipPool,
    ClipPoolId, ClipPoolKind, ClipWarpSpec, Command as EditCommand, ContainerChild, ContainerClip,
    ContainerId, CueRouting, CurveLaneExt, Dangling, DanglingItem, Device, DeviceId, End, Exposed,
    ExprBreakpoint, IdMap, IdMode, IndexStats, LoopRange, Meter, MeterMap, ModuleKind, NewNote,
    Note, NoteClip, NoteExpression, NoteId, OpenedProject, Panel, PanelId, ParamKey, PortDir,
    PortDomain, Preset, PresetId, ProductionMeta, Project, SegmentCurve, SendSpec, SendTap,
    ShareMode, Suite, SuiteInit, SuitePort, SuiteRef, SurfaceControlDef, SurfaceDef,
    SurfaceWidgetKind, TakeLane, Target, Tempo, TempoMap, Tick, Track, TrackId, TrackKind,
    TrackMix, WarpPin, WarpStretchMode, Wire, WireId,
};
use purloom_core::{DanglingLane, Lane, LaneId, LanePoint, Shape};

macro_rules! implements {
    ($type:ty: $($bound:tt)+) => {{
        #[allow(dead_code)]
        trait DoesNotImplement {
            const IMPLEMENTS: bool = false;
        }
        impl<T: ?Sized> DoesNotImplement for T {}
        struct Probe<T: ?Sized>(std::marker::PhantomData<T>);
        #[allow(dead_code)]
        impl<T: ?Sized + $($bound)+> Probe<T> {
            const IMPLEMENTS: bool = true;
        }
        <Probe<$type>>::IMPLEMENTS
    }};
}

macro_rules! assert_not_serializable {
    ($($type:ty),+ $(,)?) => {$(
        assert!(
            !implements!($type: serde::Serialize),
            concat!(stringify!($type), " must not implement Serialize")
        );
        assert!(
            !implements!($type: serde::de::DeserializeOwned),
            concat!(stringify!($type), " must not implement Deserialize")
        );
    )+};
}

#[test]
fn the_probe_detects_serialization_when_a_type_has_it() {
    assert!(implements!(String: serde::Serialize));
    assert!(implements!(String: serde::de::DeserializeOwned));
    assert!(!implements!(std::fs::File: serde::Serialize));
}

#[test]
fn domain_types_are_not_serializable_because_the_file_format_has_its_own_dto() {
    assert_not_serializable!(
        Project,
        Asset,
        Track,
        TrackMix,
        Device,
        Clip,
        Note,
        NewNote,
        NoteClip,
        NoteId,
        TrackId,
        AssetId,
        ClipId,
        DeviceId,
        Tick,
        Tempo,
        TempoMap,
        Meter,
        MeterMap,
        ModuleKind,
        ParamKey,
        EditCommand,
        LoopRange,
        Lane,
        LaneId,
        LanePoint,
        Shape,
        DanglingLane,
        ClipPoolId,
        ShareMode,
        ClipCopyMode,
        ClipPoolKind,
        ClipPool,
        ContainerId,
        ContainerChild,
        ContainerClip,
        TakeLane,
        TrackKind,
        SendTap,
        SendSpec,
        CueRouting,
        ClipMixProps,
        ExprBreakpoint,
        NoteExpression,
        SegmentCurve,
        CurveLaneExt,
        WarpStretchMode,
        WarpPin,
        ClipWarpSpec,
        SurfaceWidgetKind,
        SurfaceControlDef,
        SurfaceDef,
        ProductionMeta,
    );
}

#[test]
fn suite_types_are_not_serializable_because_the_file_format_has_its_own_dto() {
    assert_not_serializable!(
        Suite,
        SuiteInit,
        SuiteRef,
        Wire,
        End,
        SuitePort,
        PortDomain,
        PortDir,
        Exposed,
        Binding,
        Panel,
        Preset,
        Dangling,
        DanglingItem,
        IdMap,
        IdMode,
        Addr,
        Target,
        WireId,
        PanelId,
        PresetId,
    );
}

#[test]
fn loop_ranges_are_plain_values_and_snapshots_move_to_other_threads() {
    assert!(implements!(LoopRange: Copy + Send + Sync));
    let mut project = Project::new();
    let range = LoopRange {
        start: Tick(0),
        end: Tick(960),
    };
    project
        .apply(EditCommand::SetLoopRange(Some(range)))
        .unwrap();
    let snapshot = project.snapshot();
    let moved = std::thread::spawn(move || snapshot.loop_range())
        .join()
        .unwrap();
    assert_eq!(moved, Some(range));
}

#[test]
fn the_probe_detects_clone_and_thread_bounds_when_a_type_has_them() {
    assert!(implements!(String: Clone));
    assert!(implements!(String: Send + Sync));
    assert!(!implements!(std::rc::Rc<u8>: Send));
    assert!(!implements!(std::cell::Cell<u8>: Sync));
}

#[test]
fn project_cannot_be_cloned_so_undo_cannot_stage_whole_project_copies() {
    assert!(!implements!(Project: Clone));
    assert!(!implements!(OpenedProject: Clone));
    assert!(implements!(EditCommand: Clone));
    assert!(implements!(Applied: Clone));
}

#[test]
fn project_stays_shareable_between_threads_with_its_diagnostic_counters() {
    assert!(implements!(Project: Send + Sync));
    assert!(implements!(IndexStats: Send + Sync + Copy));

    let mut project = Project::new();
    let asset = project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 48_000)
        .unwrap();
    let track = project.add_track("Shared").unwrap();
    for position in 0..50 {
        project
            .add_clip(track, asset, Tick(position * 100), 0, 2_500)
            .unwrap();
    }
    let before = project.index_stats();
    let found: Vec<usize> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| project.visible_clips(track, Tick(0), Tick(1_000)).len()))
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect()
    });
    assert_eq!(found, vec![10; 4]);
    let spent = project.index_stats().since(before);
    assert_eq!(spent.queries, 4);
    assert_eq!((spent.inserts, spent.removes, spent.rebuilds), (0, 0, 0));
    assert!(spent.visits >= 4 * 10);
    project.check_index().unwrap();
}

#[test]
fn public_opening_requires_asset_checks() {
    let directory = TestDirectory::new();
    let executable = std::env::current_exe().unwrap();
    let dependencies = executable.parent().unwrap();
    let library = fs::read_dir(dependencies)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("libpurloom_core-")
                && path
                    .extension()
                    .is_some_and(|extension| extension == "rlib")
        })
        .max_by_key(|path| fs::metadata(path).unwrap().modified().unwrap())
        .unwrap();
    let source = directory.path().join("opening.rs");
    let compile = |code| {
        fs::write(&source, code).unwrap();
        Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .arg("--edition=2021")
            .arg("--emit=metadata")
            .arg("--extern")
            .arg(format!("purloom_core={}", library.display()))
            .arg("-L")
            .arg(format!("dependency={}", dependencies.display()))
            .arg("--out-dir")
            .arg(directory.path())
            .arg(&source)
            .output()
            .unwrap()
    };
    let public = compile("fn main() { let _ = purloom_core::open_project(std::path::Path::new(\"project.purloom\")); }");
    assert!(
        public.status.success(),
        "{}",
        String::from_utf8_lossy(&public.stderr)
    );
    let unchecked = compile("fn main() { let _ = purloom_core::load_from_str(\"{}\"); }");
    assert!(
        !unchecked.status.success(),
        "unchecked public opening compiled successfully"
    );
    assert!(String::from_utf8_lossy(&unchecked.stderr).contains("E0603"));
}
