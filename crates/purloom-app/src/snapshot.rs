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
const ARRANGEMENT_SNAPSHOT_HEIGHT: u32 = 800;
pub const SNAPSHOT_USAGE: &str = "usage: purloom ui-snapshot <output-dir> [--project <folder>]";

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

pub fn snapshot_command(
    args: &[impl AsRef<OsStr>],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let args: Vec<&OsStr> = args.iter().map(|arg| arg.as_ref()).collect();
    let (dir, project, use_gpu) = match args.as_slice() {
        [dir] => (dir, None, false),
        [dir, flag] if *flag == "--gpu" => (dir, None, true),
        [dir, option, folder] if *option == "--project" => (dir, Some(Path::new(folder)), false),
        [dir, option, folder, flag] if *option == "--project" && *flag == "--gpu" => {
            (dir, Some(Path::new(folder)), true)
        }
        [dir, flag, option, folder] if *flag == "--gpu" && *option == "--project" => {
            (dir, Some(Path::new(folder)), true)
        }
        _ => {
            let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
            return 2;
        }
    };
    match write_pictures(Path::new(dir), project, use_gpu, stdout) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(stderr, "ui snapshot failed: {error}");
            1
        }
    }
}
