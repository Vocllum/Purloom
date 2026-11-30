use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};

use purloom_gfx::{rasterize, Rect, Scene};
use purloom_ui::theme::{TRACK_DRUMS, TRACK_INSTRUMENTS, TRACK_TEXTURE, TRACK_VOCAL};
use purloom_ui::views::{
    AutoLatch, ChainOwner, DeviceCardView, DeviceKey, DeviceKindView, DeviceMode, DeviceRackState,
    DeviceRackView, ModRate, ModRingView, ModRouteKey, ModRouteRef, ModScope, ModSourceKey,
    ModSourceSlot, ModulatorShape, ParamControlView, ParamKeyView, VoiceAggregation, WidthClass,
};
use purloom_ui::{TextSystem, Ui, WidgetId};

use crate::chain_state::DeviceRackModel;
use crate::workbench::{open_workbench, Workbench};
use crate::DemoError;

pub const SNAPSHOT_WIDTH: u32 = 1_440;
pub const SNAPSHOT_HEIGHT: u32 = 560;
pub const V2_SNAPSHOT_WIDTH: u32 = 1_920;
pub const V2_SNAPSHOT_HEIGHT: u32 = 1_080;
const ARRANGEMENT_SNAPSHOT_HEIGHT: u32 = 800;
pub const SNAPSHOT_USAGE: &str = "usage: purloom ui-snapshot <output-dir|out.png> [--project <folder>] [--gpu] [--v2 [--theme day|night|meadow|tide|aluminum] [--view arrange|mix|edit|comp] [--peek]]";

fn param(id: u64, label: &str, value: f32, display: &str) -> ParamControlView {
    ParamControlView {
        key: ParamKeyView(id),
        label: label.to_owned(),
        value,
        default: value,
        display: display.to_owned(),
        bipolar: false,
        available: true,
        routes: Vec::new(),
        live_effective: None,
        telemetry_slot: None,
        automation: AutoLatch::None,
    }
}

fn modulated(
    id: u64,
    label: &str,
    value: f32,
    display: &str,
    routes: Vec<ModRingView>,
) -> ParamControlView {
    ParamControlView {
        routes,
        ..param(id, label, value, display)
    }
}

fn bipolar(id: u64, label: &str, value: f32, display: &str) -> ParamControlView {
    ParamControlView {
        bipolar: true,
        default: 0.5,
        ..param(id, label, value, display)
    }
}

fn device(
    id: u64,
    name: &str,
    kind: DeviceKindView,
    selected: bool,
    width: WidthClass,
    controls: Vec<ParamControlView>,
) -> DeviceCardView {
    DeviceCardView {
        key: DeviceKey(id),
        name: name.to_owned(),
        kind,
        enabled: true,
        selected,
        collapsed: false,
        can_edit: false,
        width,
        mode: DeviceMode::Panel,
        controls,
        latency: None,
        rev: None,
        presets: Vec::new(),
        grid: None,
    }
}

fn modulator(
    id: u64,
    name: &str,
    detail: &str,
    shape: ModulatorShape,
    color: purloom_gfx::Color,
    routes: Vec<ModRouteRef>,
) -> ModSourceSlot {
    ModSourceSlot {
        key: ModSourceKey(id),
        name: name.to_owned(),
        detail: detail.to_owned(),
        shape,
        color,
        scope: ModScope::Global,
        rate: ModRate::ControlBlock,
        aggregation: VoiceAggregation::MeanContributing,
        enabled: true,
        live_output: None,
        telemetry_slot: None,
        routes,
    }
}

pub fn sample_chain() -> DeviceRackModel {
    let lfo = ModSourceKey(1);
    let env = ModSourceKey(2);
    let rnd = ModSourceKey(3);
    let _stp = ModSourceKey(4);
    let shape_id = ParamKeyView(101);
    let cutoff_id = ParamKeyView(103);
    let wow_id = ParamKeyView(203);

    let r1 = ModRouteKey(1);
    let r2 = ModRouteKey(2);
    let r3 = ModRouteKey(3);
    let r4 = ModRouteKey(4);

    let cards = vec![
        device(
            1,
            "Polysynth",
            DeviceKindView::Suite,
            true,
            WidthClass::Wide,
            vec![
                modulated(
                    101,
                    "Shape",
                    0.3,
                    "Saw\u{2192}Sq",
                    vec![ModRingView::new(r1, rnd, TRACK_TEXTURE, 0.18)],
                ),
                param(102, "Detune", 0.18, "12 ct"),
                modulated(
                    103,
                    "Cutoff",
                    0.55,
                    "1.20 kHz",
                    vec![
                        ModRingView::new(r2, lfo, TRACK_INSTRUMENTS, 0.35),
                        ModRingView::new(r3, env, TRACK_DRUMS, 0.22),
                    ],
                ),
                param(104, "Resonance", 0.32, "0.32"),
                bipolar(105, "Env Amt", 0.74, "+48%"),
                param(106, "Attack", 0.05, "4 ms"),
                param(107, "Decay", 0.35, "320 ms"),
                param(108, "Release", 0.28, "180 ms"),
            ],
        ),
        device(
            2,
            "Tape Delay",
            DeviceKindView::Builtin,
            false,
            WidthClass::Standard,
            vec![
                param(201, "Time", 0.5, "1/8 D"),
                param(202, "Feedback", 0.42, "42%"),
                modulated(
                    203,
                    "Wow",
                    0.25,
                    "0.25",
                    vec![ModRingView::new(r4, lfo, TRACK_INSTRUMENTS, 0.28)],
                ),
                param(204, "Mix", 0.3, "30%"),
            ],
        ),
        device(
            3,
            "Glue",
            DeviceKindView::Builtin,
            false,
            WidthClass::Standard,
            vec![
                param(301, "Threshold", 0.6, "-18 dB"),
                param(302, "Ratio", 0.3, "3:1"),
                param(303, "Attack", 0.2, "10 ms"),
                param(304, "Makeup", 0.5, "+3.0 dB"),
            ],
        ),
    ];

    let modulators = vec![
        modulator(
            1,
            "LFO 1",
            "Sine 1/4",
            ModulatorShape::Sine,
            TRACK_INSTRUMENTS,
            vec![
                ModRouteRef {
                    route: r2,
                    target: cutoff_id,
                    depth: 0.35,
                    bipolar: false,
                    enabled: true,
                },
                ModRouteRef {
                    route: r4,
                    target: wow_id,
                    depth: 0.28,
                    bipolar: false,
                    enabled: true,
                },
            ],
        ),
        modulator(
            2,
            "Env 2",
            "ADSR",
            ModulatorShape::Envelope,
            TRACK_DRUMS,
            vec![ModRouteRef {
                route: r3,
                target: cutoff_id,
                depth: 0.22,
                bipolar: false,
                enabled: true,
            }],
        ),
        modulator(
            3,
            "Random 3",
            "S&H 1/16",
            ModulatorShape::Random,
            TRACK_TEXTURE,
            vec![ModRouteRef {
                route: r1,
                target: shape_id,
                depth: 0.18,
                bipolar: false,
                enabled: true,
            }],
        ),
        modulator(
            4,
            "Steps 4",
            "8 steps",
            ModulatorShape::Steps,
            TRACK_VOCAL,
            Vec::new(),
        ),
    ];

    let mut state = DeviceRackState::default();
    state.selected_modulator = Some(lfo);

    DeviceRackModel {
        owner: ChainOwner::Track(1),
        epoch: 1,
        color: TRACK_INSTRUMENTS,
        rack: WidgetId::new("snapshot.device_rack"),
        cards,
        modulators,
        state,
    }
}

pub fn render_device_chain(model: &mut DeviceRackModel) -> Scene {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT, 0.0, &[]);
    let view = DeviceRackView {
        owner: &model.owner,
        epoch: model.epoch,
        color: model.color,
        rack: model.rack,
        cards: &model.cards,
        modulators: &model.modulators,
        insert_caret: None,
        empty: model.cards.is_empty().then_some("No devices"),
    };
    ui.device_rack(
        Rect::new(0.0, 0.0, SNAPSHOT_WIDTH as f32, SNAPSHOT_HEIGHT as f32),
        &view,
        &mut model.state,
    );
    ui.end_frame()
}

fn rasterize_snapshot_scene(scene: &Scene, use_gpu: bool) -> Result<purloom_gfx::Image, DemoError> {
    if use_gpu {
        let ctx = std::sync::Arc::new(
            purloom_gfx::GpuContext::new(purloom_gfx::WgpuPowerPreference::HighPerformance)
                .or_else(|_| {
                    purloom_gfx::GpuContext::new(purloom_gfx::WgpuPowerPreference::LowPower)
                })
                .map_err(DemoError::Raster)?,
        );
        let mut renderer = purloom_gfx::GpuRenderer::new(ctx);
        let frame = purloom_gfx::FrameScene::new(scene.clone());
        let (img, _) = renderer
            .render_headless(
                &frame,
                1,
                purloom_gfx::HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR,
            )
            .map_err(DemoError::Raster)?;
        return Ok(img);
    }
    rasterize(scene).map_err(DemoError::Raster)
}

pub fn write_ui_snapshot(dir: &Path) -> Result<PathBuf, DemoError> {
    write_ui_snapshot_with_backend(dir, false)
}

fn write_ui_snapshot_with_backend(dir: &Path, use_gpu: bool) -> Result<PathBuf, DemoError> {
    std::fs::create_dir_all(dir).map_err(DemoError::Io)?;
    let mut model = sample_chain();
    let image = rasterize_snapshot_scene(&render_device_chain(&mut model), use_gpu)?;
    let path = dir.join("device-chain.png");
    std::fs::write(&path, image.encode_png().map_err(DemoError::Raster)?).map_err(DemoError::Io)?;
    Ok(path)
}

pub fn render_workbench(workbench: &mut Workbench, width: u32, height: u32, scale: f32) -> Scene {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_theme(workbench.theme().clone());
    ui.set_scale(scale);
    ui.begin_frame(width, height, 0.0, &[]);
    let area = Rect::new(0.0, 0.0, width as f32, height as f32);
    workbench.frame(&mut ui, area, &[]);
    ui.end_frame()
}

fn write_workbench_snapshot(
    dir: &Path,
    workbench: &mut Workbench,
    use_gpu: bool,
) -> Result<PathBuf, DemoError> {
    let scene = render_workbench(workbench, SNAPSHOT_WIDTH, ARRANGEMENT_SNAPSHOT_HEIGHT, 1.0);
    let image = rasterize_snapshot_scene(&scene, use_gpu)?;
    let path = dir.join("arrangement.png");
    std::fs::write(&path, image.encode_png().map_err(DemoError::Raster)?).map_err(DemoError::Io)?;
    Ok(path)
}

fn write_pictures(
    dir: &Path,
    project: Option<&Path>,
    use_gpu: bool,
    stdout: &mut dyn Write,
) -> Result<(), DemoError> {
    let mut workbench = project
        .map(open_workbench)
        .transpose()
        .map_err(DemoError::Workbench)?;
    if let Some(workbench) = workbench.as_mut() {
        workbench.load_waveforms(|| {});
        workbench.wait_waveforms();
    }
    let path = write_ui_snapshot_with_backend(dir, use_gpu)?;
    let _ = writeln!(stdout, "picture: {}", path.display());
    if let Some(workbench) = workbench.as_mut() {
        let path = write_workbench_snapshot(dir, workbench, use_gpu)?;
        let _ = writeln!(stdout, "picture: {}", path.display());
    }
    Ok(())
}

struct V2SnapshotOpts {
    theme: purloom_ui_core::ThemeId,
    view: purloom_features::ViewMode,
    peek: bool,
    width: u32,
    height: u32,
    scale: f32,
    use_cpu: bool,
}

fn write_v2_snapshot(
    target: &Path,
    project: Option<&Path>,
    opts: &V2SnapshotOpts,
    stdout: &mut dyn Write,
) -> Result<(), DemoError> {
    let mut live_studio = if let Some(folder) = project {
        let mut studio =
            crate::studio::Studio::open_folder(folder, crate::studio::Services::headless())
                .map_err(DemoError::Workbench)?;
        studio.start_waveforms();
        studio.wait_waveforms();
        let _ = studio.poll(0.0);
        let mut sync = crate::v2_sync::V2SyncState::default();
        let mut vm = purloom_features::StudioViewModel::empty(None);
        crate::v2_sync::sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);
        Some((studio, sync, vm))
    } else {
        None
    };

    let initial_vm = match live_studio.as_mut() {
        Some((_, _, vm)) => std::mem::take(vm),
        None => purloom_features::StudioViewModel::showcase(),
    };
    let mut wb = purloom_features::V2Workbench::new(initial_vm);
    // Snap theme palette and optional peek spring immediately so frame 1 does not capture a
    // mid-lerp blend from the default Day theme.
    wb.workspace.reduced_motion = true;
    wb.set_theme(opts.theme);
    wb.set_view_mode(opts.view);
    if let Some((studio, sync, _)) = live_studio.as_mut() {
        if opts.view == purloom_features::ViewMode::Comp && wb.vm.comp_takes.is_empty() {
            if let Some(comp_tid) = studio
                .project()
                .tracks()
                .iter()
                .find(|t| !studio.take_lanes(t.id).is_empty())
                .map(|t| t.id.0)
            {
                wb.vm.selected_track_id = comp_tid;
            }
        }
        crate::v2_sync::sync_from_studio(studio, &mut wb.vm, sync, 0.0);
    }
    if opts.peek {
        wb.open_showcase_peek();
    }
    wb.workspace.reduced_motion = false;
    let out = wb.frame(opts.width, opts.height, opts.scale, 1.0 / 60.0, &[]);

    let image = if opts.use_cpu {
        let flat = out.frame.flatten(out.playhead_color);
        rasterize(&flat).map_err(DemoError::Raster)?
    } else {
        let ctx = std::sync::Arc::new(
            purloom_gfx::GpuContext::new(purloom_gfx::WgpuPowerPreference::HighPerformance)
                .or_else(|_| {
                    purloom_gfx::GpuContext::new(purloom_gfx::WgpuPowerPreference::LowPower)
                })
                .map_err(DemoError::Raster)?,
        );
        let mut renderer = purloom_gfx::GpuRenderer::new(ctx);
        let (img, _) = renderer
            .render_headless(&out.frame, out.theme_epoch, out.playhead_color)
            .map_err(DemoError::Raster)?;
        img
    };

    let path = if target
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(DemoError::Io)?;
        }
        target.to_path_buf()
    } else {
        std::fs::create_dir_all(target).map_err(DemoError::Io)?;
        let view_s = match opts.view {
            purloom_features::ViewMode::Arrange => "arrange",
            purloom_features::ViewMode::Mix => "mix",
            purloom_features::ViewMode::Edit => "edit",
            purloom_features::ViewMode::Comp => "comp",
        };
        let theme_s = match opts.theme {
            purloom_ui_core::ThemeId::Day => "day",
            purloom_ui_core::ThemeId::Night => "night",
            purloom_ui_core::ThemeId::Meadow => "meadow",
            purloom_ui_core::ThemeId::Tide => "tide",
            purloom_ui_core::ThemeId::Aluminum => "aluminum",
        };
        target.join(format!("v2_{view_s}_{theme_s}.png"))
    };
    std::fs::write(&path, image.encode_png().map_err(DemoError::Raster)?).map_err(DemoError::Io)?;
    let _ = writeln!(stdout, "picture: {}", path.display());
    Ok(())
}

pub fn snapshot_command(
    args: &[impl AsRef<OsStr>],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let args: Vec<&OsStr> = args.iter().map(|arg| arg.as_ref()).collect();
    if args.is_empty() {
        let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
        return 2;
    }

    let mut target: Option<&Path> = None;
    let mut project: Option<&Path> = None;
    let mut use_gpu = false;
    let mut is_v2 = false;
    let mut theme = purloom_ui_core::ThemeId::Day;
    let mut view = purloom_features::ViewMode::Arrange;
    let mut peek = false;
    let mut width = V2_SNAPSHOT_WIDTH;
    let mut height = V2_SNAPSHOT_HEIGHT;
    let mut scale = 1.0_f32;
    let mut use_cpu = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].to_str() {
            Some("--gpu") => use_gpu = true,
            Some("--cpu") => use_cpu = true,
            Some("--v2") => is_v2 = true,
            Some("--peek") => peek = true,
            Some("--project") => {
                i += 1;
                let Some(val) = args.get(i) else {
                    let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                    return 2;
                };
                project = Some(Path::new(val));
            }
            Some("--theme") => {
                i += 1;
                match args
                    .get(i)
                    .and_then(|s| s.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("day") => theme = purloom_ui_core::ThemeId::Day,
                    Some("night") => theme = purloom_ui_core::ThemeId::Night,
                    Some("meadow") => theme = purloom_ui_core::ThemeId::Meadow,
                    Some("tide") => theme = purloom_ui_core::ThemeId::Tide,
                    Some("aluminum" | "aluminium") => {
                        theme = purloom_ui_core::ThemeId::Aluminum;
                    }
                    _ => {
                        let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                        return 2;
                    }
                }
            }
            Some("--view") => {
                i += 1;
                match args
                    .get(i)
                    .and_then(|s| s.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("arrange") => view = purloom_features::ViewMode::Arrange,
                    Some("mix") => view = purloom_features::ViewMode::Mix,
                    Some("edit") => view = purloom_features::ViewMode::Edit,
                    Some("comp") => view = purloom_features::ViewMode::Comp,
                    _ => {
                        let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                        return 2;
                    }
                }
            }
            Some("--width") => {
                i += 1;
                let Some(w) = args
                    .get(i)
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|&n| n > 0)
                else {
                    let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                    return 2;
                };
                width = w;
            }
            Some("--height") => {
                i += 1;
                let Some(h) = args
                    .get(i)
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|&n| n > 0)
                else {
                    let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                    return 2;
                };
                height = h;
            }
            Some("--scale") => {
                i += 1;
                let Some(s) = args
                    .get(i)
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<f32>().ok())
                    .filter(|v| v.is_finite() && *v > 0.0)
                else {
                    let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                    return 2;
                };
                scale = s;
            }
            Some(flag) if flag.starts_with('-') => {
                let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                return 2;
            }
            _ => {
                if target.replace(Path::new(args[i])).is_some() {
                    let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                    return 2;
                }
            }
        }
        i += 1;
    }

    let Some(dir) = target else {
        let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
        return 2;
    };

    let res = if is_v2 {
        write_v2_snapshot(
            dir,
            project,
            &V2SnapshotOpts {
                theme,
                view,
                peek,
                width,
                height,
                scale,
                use_cpu,
            },
            stdout,
        )
    } else {
        write_pictures(dir, project, use_gpu, stdout)
    };
    match res {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(stderr, "ui snapshot failed: {error}");
            1
        }
    }
}
