use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};

use purloom_gfx::{rasterize, Rect, Scene};
use purloom_ui::theme::TRACK_INSTRUMENTS;
use purloom_ui::views::{
    ChannelView, ComponentView, DeviceChainView, DeviceView, ModulatorShape, ModulatorView,
    ParamView, Target,
};
use purloom_ui::{TextSystem, Ui};

use crate::workbench::{open_workbench_for_snapshot, Workbench};
use crate::DemoError;

pub const SNAPSHOT_WIDTH: u32 = 1_440;
pub const SNAPSHOT_HEIGHT: u32 = 560;
const ARRANGEMENT_SNAPSHOT_HEIGHT: u32 = 800;
pub const SNAPSHOT_USAGE: &str = "usage: purloom ui-snapshot <output-dir> [--project <folder>]";

fn param(label: &str, value: f32, display: &str) -> ParamView {
    ParamView {
        label: label.to_owned(),
        value,
        default: value,
        bipolar: false,
        modulation: None,
        display: display.to_owned(),
    }
}

fn modulated(label: &str, value: f32, range: (f32, f32), display: &str) -> ParamView {
    ParamView {
        modulation: Some(range),
        ..param(label, value, display)
    }
}

fn bipolar(label: &str, value: f32, display: &str) -> ParamView {
    ParamView {
        bipolar: true,
        default: 0.5,
        ..param(label, value, display)
    }
}

fn device(name: &str, kind: &str, columns: usize, params: Vec<ParamView>) -> DeviceView {
    DeviceView {
        name: name.to_owned(),
        kind: kind.to_owned(),
        enabled: true,
        columns,
        params,
    }
}

fn modulator(
    name: &str,
    detail: &str,
    shape: ModulatorShape,
    targets: Vec<Target>,
) -> ModulatorView {
    ModulatorView {
        name: name.to_owned(),
        detail: detail.to_owned(),
        shape,
        targets,
    }
}

/// Illustrative data for the device chain view; not read from a project.
pub fn sample_chain() -> DeviceChainView {
    let cutoff = Target::Param {
        device: 0,
        param: 2,
    };
    DeviceChainView {
        track: "Night Bass".to_owned(),
        color: TRACK_INSTRUMENTS,
        component: Some(ComponentView {
            name: "Night Bass".to_owned(),
            variations: ["A", "B", "C", "D"].map(str::to_owned).to_vec(),
            selected: 1,
            morph: modulated("Morph", 0.42, (0.3, 0.62), "B 42%"),
            macros: vec![
                param("Tone", 0.62, "62%"),
                modulated("Motion", 0.35, (0.2, 0.55), "35%"),
                param("Width", 0.5, "50%"),
                param("Drive", 0.2, "20%"),
                param("Space", 0.4, "40%"),
                param("Glide", 0.1, "40 ms"),
            ],
        }),
        devices: vec![
            device(
                "Polysynth",
                "Instrument",
                4,
                vec![
                    modulated("Shape", 0.3, (0.22, 0.4), "Saw\u{2192}Sq"),
                    param("Detune", 0.18, "12 ct"),
                    modulated("Cutoff", 0.55, (0.38, 0.78), "1.20 kHz"),
                    param("Resonance", 0.32, "0.32"),
                    bipolar("Env Amt", 0.74, "+48%"),
                    param("Attack", 0.05, "4 ms"),
                    param("Decay", 0.35, "320 ms"),
                    param("Release", 0.28, "180 ms"),
                ],
            ),
            device(
                "Tape Delay",
                "Effect",
                2,
                vec![
                    param("Time", 0.5, "1/8 D"),
                    param("Feedback", 0.42, "42%"),
                    modulated("Wow", 0.25, (0.12, 0.46), "0.25"),
                    param("Mix", 0.3, "30%"),
                ],
            ),
            device(
                "Glue",
                "Dynamics",
                2,
                vec![
                    param("Threshold", 0.6, "-18 dB"),
                    param("Ratio", 0.3, "3:1"),
                    param("Attack", 0.2, "10 ms"),
                    param("Makeup", 0.5, "+3.0 dB"),
                ],
            ),
        ],
        modulators: vec![
            modulator(
                "LFO 1",
                "Sine 1/4",
                ModulatorShape::Sine,
                vec![
                    cutoff,
                    Target::Morph,
                    Target::Param {
                        device: 1,
                        param: 2,
                    },
                ],
            ),
            modulator(
                "Env 2",
                "ADSR",
                ModulatorShape::Envelope,
                vec![cutoff, Target::Macro(1)],
            ),
            modulator(
                "Random 3",
                "S&H 1/16",
                ModulatorShape::Random,
                vec![Target::Param {
                    device: 0,
                    param: 0,
                }],
            ),
            modulator(
                "Steps 4",
                "8 steps",
                ModulatorShape::Steps,
                vec![Target::Macro(1)],
            ),
        ],
        selected_modulator: Some(0),
        channel: ChannelView {
            volume: 0.72,
            volume_default: 0.75,
            volume_display: "-4.5 dB".to_owned(),
            pan: bipolar("Pan", 0.5, "C"),
            meter_db: [-9.0, -7.5],
        },
    }
}

pub fn render_device_chain(view: &DeviceChainView) -> Scene {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT, 0.0, &[]);
    ui.device_chain(
        Rect::new(0.0, 0.0, SNAPSHOT_WIDTH as f32, SNAPSHOT_HEIGHT as f32),
        view,
    );
    ui.end_frame()
}

pub fn write_ui_snapshot(dir: &Path) -> Result<PathBuf, DemoError> {
    std::fs::create_dir_all(dir).map_err(DemoError::Io)?;
    let image = rasterize(&render_device_chain(&sample_chain())).map_err(DemoError::Raster)?;
    let path = dir.join("device-chain.png");
    std::fs::write(&path, image.encode_png().map_err(DemoError::Raster)?).map_err(DemoError::Io)?;
    Ok(path)
}

pub fn render_workbench(workbench: &mut Workbench, width: u32, height: u32, scale: f32) -> Scene {
    let mut ui = Ui::new(TextSystem::bundled());
    if workbench.is_commercial_v2() {
        ui.set_theme(workbench.theme().clone());
    }
    ui.set_scale(scale);
    ui.begin_frame(width, height, 0.0, &[]);
    let area = Rect::new(0.0, 0.0, width as f32, height as f32);
    workbench.frame(&mut ui, area, &[]);
    ui.end_frame()
}

#[allow(dead_code)]
pub fn render_commercial_v2(
    workbench: &mut Workbench,
    width: u32,
    height: u32,
    scale: f32,
) -> Scene {
    let prev_mode = workbench.surface_mode();
    workbench.set_surface_mode(crate::workbench::ShellSurfaceMode::CommercialV2);
    let scene = render_workbench(workbench, width, height, scale);
    workbench.set_surface_mode(prev_mode);
    scene
}

#[allow(dead_code)]
pub fn write_commercial_v2_png(
    workbench: &mut Workbench,
    path: &Path,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, DemoError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(DemoError::Io)?;
    }
    let scene = render_commercial_v2(workbench, width, height, 1.0);
    let image = rasterize(&scene).map_err(DemoError::Raster)?;
    let png = image.encode_png().map_err(DemoError::Raster)?;
    std::fs::write(path, &png).map_err(DemoError::Io)?;
    Ok(png)
}

fn write_workbench_snapshot(dir: &Path, workbench: &mut Workbench) -> Result<PathBuf, DemoError> {
    let scene = render_workbench(workbench, SNAPSHOT_WIDTH, ARRANGEMENT_SNAPSHOT_HEIGHT, 1.0);
    let image = rasterize(&scene).map_err(DemoError::Raster)?;
    let path = dir.join("arrangement.png");
    std::fs::write(&path, image.encode_png().map_err(DemoError::Raster)?).map_err(DemoError::Io)?;
    Ok(path)
}

fn write_pictures(
    dir: &Path,
    project: Option<&Path>,
    stdout: &mut dyn Write,
) -> Result<(), DemoError> {
    let workbench = project.map(open_workbench_for_snapshot).transpose();
    let mut workbench = workbench.map_err(DemoError::Workbench)?;
    let path = write_ui_snapshot(dir)?;
    let _ = writeln!(stdout, "picture: {}", path.display());
    if let Some(workbench) = workbench.as_mut() {
        let path = write_workbench_snapshot(dir, workbench)?;
        let _ = writeln!(stdout, "picture: {}", path.display());
    }
    Ok(())
}

/// Runs `purloom ui-snapshot`; returns the process exit code: 0 written, 1 failed, 2 usage.
pub fn snapshot_command(
    args: &[impl AsRef<OsStr>],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let args: Vec<&OsStr> = args.iter().map(|arg| arg.as_ref()).collect();
    let (dir, project) = match args.as_slice() {
        [dir] => (dir, None),
        [dir, option, folder] if *option == "--project" => (dir, Some(Path::new(folder))),
        _ => {
            let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
            return 2;
        }
    };
    match write_pictures(Path::new(dir), project, stdout) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(stderr, "ui snapshot failed: {error}");
            1
        }
    }
}
