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

fn find_track_id(project: &purloom_core::Project, name: &str) -> Option<purloom_core::TrackId> {
    project
        .tracks()
        .iter()
        .find(|t| t.kind != purloom_core::TrackKind::Master && t.name.eq_ignore_ascii_case(name))
        .map(|t| t.id)
}

fn build_ladder24_suite_init() -> Option<purloom_core::SuiteInit> {
    use purloom_core::{
        Binding, Device, DeviceId, End, Exposed, ModuleKind, Panel, PanelId, ParamKey, PortDir,
        PortDomain, Preset, PresetId, Suite, SuiteInit, SuitePort, SuiteRef, Wire, WireId,
    };

    let mut lowpass_params = std::collections::BTreeMap::new();
    lowpass_params.insert(ParamKey::new("cutoff").ok()?, 0.58);
    lowpass_params.insert(ParamKey::new("q").ok()?, 0.34);

    let mut lfo_params = std::collections::BTreeMap::new();
    lfo_params.insert(ParamKey::new("rate").ok()?, 0.45);
    lfo_params.insert(ParamKey::new("sync").ok()?, 1.0);
    lfo_params.insert(ParamKey::new("beats").ok()?, 0.35);

    let mut p_init = std::collections::BTreeMap::new();
    p_init.insert(ParamKey::new("cutoff").ok()?, 0.58);
    p_init.insert(ParamKey::new("q").ok()?, 0.34);
    p_init.insert(ParamKey::new("lfo_rate").ok()?, 0.45);

    let mut p_warm = std::collections::BTreeMap::new();
    p_warm.insert(ParamKey::new("cutoff").ok()?, 0.44);
    p_warm.insert(ParamKey::new("q").ok()?, 0.28);
    p_warm.insert(ParamKey::new("lfo_rate").ok()?, 0.35);

    let mut p_sweep = std::collections::BTreeMap::new();
    p_sweep.insert(ParamKey::new("cutoff").ok()?, 0.66);
    p_sweep.insert(ParamKey::new("q").ok()?, 0.62);
    p_sweep.insert(ParamKey::new("lfo_rate").ok()?, 0.58);

    let mut p_sub = std::collections::BTreeMap::new();
    p_sub.insert(ParamKey::new("cutoff").ok()?, 0.32);
    p_sub.insert(ParamKey::new("q").ok()?, 0.22);
    p_sub.insert(ParamKey::new("lfo_rate").ok()?, 0.25);

    let cutoff_key = ParamKey::new("cutoff").ok()?;
    let q_key = ParamKey::new("q").ok()?;
    let lfo_rate_key = ParamKey::new("lfo_rate").ok()?;

    Some(SuiteInit(Suite {
        name: "Ladder 24".to_owned(),
        nodes: vec![
            Device {
                id: DeviceId(1),
                kind: ModuleKind::new("purloom.lowpass").ok()?,
                module_version: 1,
                enabled: true,
                params: lowpass_params,
                assets: std::collections::BTreeMap::new(),
                def: 1,
                inner: None,
            },
            Device {
                id: DeviceId(2),
                kind: ModuleKind::new("purloom.lfo").ok()?,
                module_version: 1,
                enabled: true,
                params: lfo_params,
                assets: std::collections::BTreeMap::new(),
                def: 2,
                inner: None,
            },
        ],
        node_positions: std::collections::BTreeMap::new(),
        wires: vec![
            Wire {
                id: WireId(10),
                from: End {
                    node: None,
                    key: ParamKey::new("audio_in").ok()?,
                },
                to: End {
                    node: Some(DeviceId(1)),
                    key: ParamKey::new("in").ok()?,
                },
                amount: 1.0,
            },
            Wire {
                id: WireId(11),
                from: End {
                    node: Some(DeviceId(1)),
                    key: ParamKey::new("out").ok()?,
                },
                to: End {
                    node: None,
                    key: ParamKey::new("audio_out").ok()?,
                },
                amount: 1.0,
            },
            Wire {
                id: WireId(12),
                from: End {
                    node: Some(DeviceId(2)),
                    key: ParamKey::new("out").ok()?,
                },
                to: End {
                    node: Some(DeviceId(1)),
                    key: cutoff_key.clone(),
                },
                amount: 0.35,
            },
        ],
        ports: vec![
            SuitePort {
                key: ParamKey::new("audio_in").ok()?,
                domain: PortDomain::Audio,
                dir: PortDir::In,
                channels: 2,
            },
            SuitePort {
                key: ParamKey::new("audio_out").ok()?,
                domain: PortDomain::Audio,
                dir: PortDir::Out,
                channels: 2,
            },
        ],
        exposed: vec![
            Exposed {
                key: cutoff_key.clone(),
                name: "Cutoff".to_owned(),
                node: DeviceId(1),
                target: cutoff_key.clone(),
            },
            Exposed {
                key: q_key.clone(),
                name: "Resonance".to_owned(),
                node: DeviceId(1),
                target: q_key.clone(),
            },
            Exposed {
                key: lfo_rate_key.clone(),
                name: "LFO Rate".to_owned(),
                node: DeviceId(2),
                target: ParamKey::new("rate").ok()?,
            },
        ],
        panels: vec![Panel {
            id: PanelId(20),
            name: "Ladder 24".to_owned(),
            schema: 1,
            bindings: vec![
                Binding {
                    control: "cutoff".to_owned(),
                    exposed: cutoff_key,
                },
                Binding {
                    control: "q".to_owned(),
                    exposed: q_key,
                },
                Binding {
                    control: "lfo_rate".to_owned(),
                    exposed: lfo_rate_key,
                },
            ],
            blob: serde_json::json!({"layout": "row"}),
        }],
        presets: vec![
            Preset {
                id: PresetId(21),
                name: "Init".to_owned(),
                values: p_init,
            },
            Preset {
                id: PresetId(22),
                name: "Warm 24dB".to_owned(),
                values: p_warm,
            },
            Preset {
                id: PresetId(23),
                name: "Resonant Sweep".to_owned(),
                values: p_sweep,
            },
            Preset {
                id: PresetId(24),
                name: "Sub Cut".to_owned(),
                values: p_sub,
            },
        ],
        origin: Some(SuiteRef {
            kind: ModuleKind::new("purloom.lowpass").ok()?,
            version: 1,
        }),
    }))
}

fn apply_named_preset(
    studio: &mut crate::studio::Studio,
    track: purloom_core::TrackId,
    dev_id: purloom_core::DeviceId,
    preset_name: &str,
) {
    let presets = studio.list_device_presets(dev_id);
    if let Some(preset_ref) = presets
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(preset_name))
    {
        let _ = studio.load_device_preset_ref(track, dev_id, preset_ref);
    }
}

fn insert_suite_with_preset(
    studio: &mut crate::studio::Studio,
    track: purloom_core::TrackId,
    kind: &str,
    preset_name: Option<&str>,
) -> Option<purloom_core::DeviceId> {
    let applied = studio.insert_factory_device(kind, track, None);
    let dev_id = applied
        .changes
        .created
        .first()
        .copied()
        .map(purloom_core::DeviceId)?;
    if let Some(name) = preset_name {
        apply_named_preset(studio, track, dev_id, name);
    }
    Some(dev_id)
}

fn insert_ladder24_suite(
    studio: &mut crate::studio::Studio,
    track: purloom_core::TrackId,
    preset_name: Option<&str>,
) -> Option<purloom_core::DeviceId> {
    let inner = build_ladder24_suite_init()?;
    let suite_kind = purloom_core::ModuleKind::new(purloom_core::SUITE_KIND).ok()?;
    let pos = studio.project().track(track)?.devices.len();
    let applied = studio.commit(purloom_core::Command::AddSuiteDevice {
        track,
        position: pos,
        kind: suite_kind,
        module_version: 1,
        params: std::collections::BTreeMap::new(),
        inner,
    });
    let dev_id = applied
        .changes
        .created
        .first()
        .copied()
        .map(purloom_core::DeviceId)?;
    if let Some(name) = preset_name {
        apply_named_preset(studio, track, dev_id, name);
    }
    Some(dev_id)
}

/// Pre-populates sparse `sample-project` tracks (`Drums`, `Bass`, `Lead`) in memory with
/// idiomatic built-in device chains, LFO filter modulation, and initial Launcher scene slots
/// when the opened project only has minimal leaf stubs (`<= 2` leaf devices, no suite devices).
pub(crate) fn populate_sample_project_devices(studio: &mut crate::studio::Studio) -> bool {
    if !studio.is_open() {
        return false;
    }
    let tracks = studio.project().tracks();
    if tracks.is_empty() {
        return false;
    }
    let has_suite = tracks
        .iter()
        .any(|t| t.devices.iter().any(|d| d.inner.is_some()));
    let total_devices: usize = tracks.iter().map(|t| t.devices.len()).sum();
    if has_suite || total_devices > 2 {
        return false;
    }

    let drums_id = find_track_id(studio.project(), "Drums");
    let bass_id = find_track_id(studio.project(), "Bass");
    let lead_id = find_track_id(studio.project(), "Lead");

    // Clear minimal leaf stubs (`purloom.gain` on Bass, `purloom.peq` on Lead) so the
    // real idiomatic suite chains render cleanly without duplicate single-node cards.
    let existing_ids: Vec<purloom_core::DeviceId> = studio
        .project()
        .tracks()
        .iter()
        .flat_map(|t| t.devices.iter().map(|d| d.id))
        .collect();
    for dev_id in existing_ids {
        let _ = studio.commit(purloom_core::Command::RemoveDevice { id: dev_id });
    }

    if let Some(tid) = drums_id {
        let _ = insert_suite_with_preset(studio, tid, "purloom.compressor", Some("Percussion Punch"));
        let _ = insert_suite_with_preset(studio, tid, "purloom.peak-eq", Some("Mud Cut 250 Hz"));
    }

    if let Some(tid) = bass_id {
        let _ = insert_ladder24_suite(studio, tid, Some("Warm 24dB"));
        let _ = insert_suite_with_preset(studio, tid, "purloom.compressor", Some("Mix Bus Glue"));
    }

    if let Some(tid) = lead_id {
        let _ = insert_suite_with_preset(studio, tid, "purloom.basic-synth", Some("Pluck Lead"));
        let _ = insert_ladder24_suite(studio, tid, Some("Init"));
        let _ = insert_suite_with_preset(studio, tid, "purloom.peak-eq", Some("Air Boost 8k"));
        let _ = insert_suite_with_preset(studio, tid, "purloom.compressor", Some("Vocal Control"));
        let _ = insert_suite_with_preset(
            studio,
            tid,
            "purloom.delay",
            Some("Dotted Eighth Ping-Pong"),
        );
    }

    if studio.project().launcher_slots().is_empty() {
        let track_ids: Vec<purloom_core::TrackId> = [drums_id, bass_id, lead_id]
            .into_iter()
            .flatten()
            .collect();
        for tid in track_ids {
            let mut clip_ids: Vec<purloom_core::ClipId> = studio
                .project()
                .clips()
                .values()
                .filter(|c| c.track == tid)
                .map(|c| c.id)
                .collect();
            if clip_ids.is_empty() {
                clip_ids = studio
                    .project()
                    .note_clips()
                    .values()
                    .filter(|c| c.track == tid)
                    .map(|c| c.id)
                    .collect();
            }
            for (scene, cid) in clip_ids.into_iter().take(2).enumerate() {
                let _ = studio.commit(purloom_core::Command::CopyToLauncher {
                    clip: cid,
                    slot: purloom_core::LauncherSlot {
                        track: tid,
                        scene: scene as u32,
                    },
                });
            }
        }
    }

    true
}

fn prime_real_project_metering(studio: &mut crate::studio::Studio, folder: &Path) {
    if !studio.is_open() {
        return;
    }
    if studio.master_meter().integrated_lufs > -59.0 {
        return;
    }
    if studio.project().clips().is_empty() && studio.project().note_clips().is_empty() {
        return;
    }
    let rate = studio.project().preferred_sample_rate().max(8_000);
    let mut store = purloom_audio_io::AssetStore::new(
        folder.to_path_buf(),
        purloom_audio_io::DEFAULT_BUDGET_BYTES,
    );
    let registry = purloom_devices::ModuleRegistry::builtin();
    if purloom_engine::prepare_assets(studio.project(), &mut store, rate).is_err() {
        return;
    }
    let Ok(compiled) =
        purloom_engine::compile_with_project_fades(studio.project(), &store, &registry, rate)
    else {
        return;
    };
    let bar_ticks = studio.bar_ticks().max(960);
    let target_tick = purloom_core::Tick(bar_ticks * 2);
    let start_frame = studio
        .project()
        .tempo_map()
        .at_rate(rate)
        .ok()
        .map_or(0, |view| view.frame_at(target_tick).max(0));
    let start = if start_frame < compiled.content_end {
        start_frame
    } else {
        0
    };
    let frames = (rate as u64 / 2).clamp(2_048, 24_000);
    let mut stereo = Vec::with_capacity(frames as usize * 2);
    let config = purloom_engine::EngineConfig::new(rate);
    if purloom_engine::render_blocks::<std::convert::Infallible>(
        config,
        compiled.plan,
        start,
        frames,
        512,
        |block| {
            stereo.extend_from_slice(block);
            Ok(())
        },
    )
    .is_ok()
        && !stereo.is_empty()
    {
        studio.analyze_master_stereo_block(&stereo, rate);
    }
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
        let populated = populate_sample_project_devices(&mut studio);
        if populated || studio.editor().selection().tracks.is_empty() {
            let preferred = find_track_id(studio.project(), "Lead").or_else(|| {
                studio
                    .project()
                    .tracks()
                    .iter()
                    .filter(|t| t.kind != purloom_core::TrackKind::Master && !t.devices.is_empty())
                    .max_by_key(|t| t.devices.len())
                    .map(|t| t.id)
            });
            if let Some(tid) = preferred {
                studio.select_v2_track(tid);
            }
        }
        prime_real_project_metering(&mut studio, folder);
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestScratch(PathBuf);

    impl TestScratch {
        fn new(name: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "purloom-snapshot-test-{}-{}-{seq}",
                std::process::id(),
                name
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create snapshot test dir");
            Self(dir)
        }
    }

    impl Drop for TestScratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn populate_sample_project_devices_builds_idiomatic_chains_and_telemetry() {
        let scratch = TestScratch::new("sample-devices");
        let proj_dir = scratch.0.join("sample");
        crate::sample::write_sample_project(&proj_dir).expect("write sample project");

        let mut studio =
            crate::studio::Studio::open_folder(&proj_dir, crate::studio::Services::headless())
                .expect("open sample project");

        assert!(populate_sample_project_devices(&mut studio));
        assert!(!populate_sample_project_devices(&mut studio));
        assert!(purloom_core::validate_project(studio.project()).is_ok());

        let drums = find_track_id(studio.project(), "Drums").expect("Drums track");
        let bass = find_track_id(studio.project(), "Bass").expect("Bass track");
        let lead = find_track_id(studio.project(), "Lead").expect("Lead track");

        let drums_track = studio.project().track(drums).unwrap();
        let bass_track = studio.project().track(bass).unwrap();
        let lead_track = studio.project().track(lead).unwrap();

        assert_eq!(drums_track.devices.len(), 2);
        assert_eq!(bass_track.devices.len(), 2);
        assert_eq!(lead_track.devices.len(), 5);
        assert!(lead_track.devices.iter().all(|d| d.inner.is_some()));

        let lead_names: Vec<&str> = lead_track
            .devices
            .iter()
            .filter_map(|d| d.inner.as_deref().map(|s| s.name.as_str()))
            .collect();
        assert_eq!(
            lead_names,
            vec!["Basic Synth", "Ladder 24", "Peak EQ", "Compressor", "Delay"]
        );

        let lead_ladder_id = lead_track.devices[1].id;
        let routes = studio.device_mod_routes(lead_ladder_id);
        assert!(
            routes
                .iter()
                .any(|r| r.target_key == "cutoff" && (r.amount - 0.35).abs() < 1.0e-4),
            "expected LFO cutoff modulation wire on Lead Ladder 24, got {routes:?}"
        );

        assert!(
            !studio.project().launcher_slots().is_empty(),
            "expected initial Launcher slots for sample-project"
        );

        prime_real_project_metering(&mut studio, &proj_dir);
        assert!(
            studio.master_meter().integrated_lufs > -59.0,
            "expected real compiled audio metering telemetry, got {} LUFS",
            studio.master_meter().integrated_lufs
        );

        studio.select_v2_track(lead);
        let mut sync = crate::v2_sync::V2SyncState::default();
        let mut vm = purloom_features::StudioViewModel::empty(None);
        crate::v2_sync::sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);

        assert_eq!(vm.devices.len(), 5);
        let ladder_vm = &vm.devices[1];
        assert_eq!(ladder_vm.name, "Ladder 24");
        let cutoff_vm = ladder_vm
            .params
            .iter()
            .find(|p| p.key == "cutoff")
            .expect("Ladder 24 cutoff parameter");
        assert!(
            cutoff_vm.mod_range.is_some(),
            "expected cutoff mod_range ring in synced DeviceVm"
        );
    }

    #[test]
    fn populate_sample_project_devices_preserves_starter_project() {
        let scratch = TestScratch::new("starter-noop");
        let proj_dir = scratch.0.join("starter");
        std::fs::create_dir_all(&proj_dir).expect("create starter dir");
        let mut studio =
            crate::studio::Studio::create_starter(proj_dir, crate::studio::Services::headless())
                .expect("create starter project");
        assert!(!populate_sample_project_devices(&mut studio));
    }

    #[test]
    fn write_v2_snapshot_sample_project_renders_png_without_mutating_disk() {
        let scratch = TestScratch::new("v2-png");
        let proj_dir = scratch.0.join("sample");
        let out_png = scratch.0.join("06_devices_real_project.png");
        crate::sample::write_sample_project(&proj_dir).expect("write sample project");
        let disk_before = std::fs::read(proj_dir.join("project.purloom")).expect("read project");

        let mut stdout = Vec::new();
        write_v2_snapshot(
            &out_png,
            Some(&proj_dir),
            &V2SnapshotOpts {
                theme: purloom_ui_core::ThemeId::Night,
                view: purloom_features::ViewMode::Arrange,
                peek: false,
                width: 800,
                height: 500,
                scale: 1.0,
                use_cpu: true,
            },
            &mut stdout,
        )
        .expect("render v2 snapshot");

        let png_bytes = std::fs::read(&out_png).expect("read rendered png");
        assert!(png_bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));
        let disk_after = std::fs::read(proj_dir.join("project.purloom")).expect("re-read project");
        assert_eq!(disk_before, disk_after);
    }
}
