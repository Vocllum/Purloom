use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};

use purloom_gfx::rasterize;

use crate::DemoError;

pub const SNAPSHOT_WIDTH: u32 = 1_440;
pub const SNAPSHOT_HEIGHT: u32 = 900;
pub const V2_SNAPSHOT_WIDTH: u32 = 1_920;
pub const V2_SNAPSHOT_HEIGHT: u32 = 1_080;
pub const SNAPSHOT_USAGE: &str = "usage: purloom ui-snapshot <output-dir|out.png> [--project <folder>] [--gpu] [--cpu] [--theme day|night|meadow|tide|anodized|letterpress|frost|<path.json>] [--view arrange|mix|edit|comp] [--graph] [--clip-dock] [--settings general|audio|shortcuts|theme|extensions] [--width W] [--height H] [--scale S]";

/// Renders a headless V2 UI PNG snapshot for any real `purloom_core::Project` (used by `purloom-mcp`).
pub fn render_v2_snapshot_png(
    project: purloom_core::Project,
    services: fn() -> crate::studio::Services,
    width: u32,
    height: u32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let mut studio = crate::studio::Studio::from_project(
        project,
        Default::default(),
        PathBuf::new(),
        services(),
    );
    let _ = studio.poll(0.0);
    let mut sync = crate::v2_sync::V2SyncState::default();
    let mut vm = purloom_features::StudioViewModel::empty(None);
    crate::v2_sync::sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);
    let mut wb = purloom_features::V2Workbench::new(vm);
    wb.workspace.reduced_motion = true;
    let w = width.max(320);
    let h = height.max(240);
    let out = wb.frame(w, h, 1.0, 1.0 / 60.0, &[]);
    let flat = out.frame.flatten(out.playhead_color);
    let image = rasterize(&flat).map_err(|e| e.to_string())?;
    let bytes = image.encode_png().map_err(|e| e.to_string())?;
    Ok((image.width(), image.height(), bytes))
}

/// Renders the default V2 project snapshot into `dir/ui-snapshot.png` using CPU rasterization.
pub fn write_ui_snapshot(dir: &Path) -> Result<PathBuf, DemoError> {
    let mut sink = Vec::new();
    let out_path = dir.join("ui-snapshot.png");
    write_v2_snapshot(
        &out_path,
        None,
        &V2SnapshotOpts {
            theme: purloom_ui_core::ThemeId::Day,
            custom_theme: None,
            view: purloom_features::ViewMode::Arrange,
            peek: false,
            graph: false,
            clip_dock: false,
            actions_menu: false,
            actions_arrange: false,
            container: false,
            two_lane: false,
            all_devices: false,
            dock_scroll: None,
            selection: None,
            bar_more: false,
            settings_tab: None,
            width: SNAPSHOT_WIDTH,
            height: SNAPSHOT_HEIGHT,
            scale: 1.0,
            use_cpu: true,
        },
        &mut sink,
    )?;
    Ok(out_path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SnapshotSelectionKind {
    Midi,
    Audio,
    Multi,
    Range,
    None,
}

struct V2SnapshotOpts {
    theme: purloom_ui_core::ThemeId,
    custom_theme: Option<purloom_ui_core::LoadedThemePack>,
    view: purloom_features::ViewMode,
    peek: bool,
    graph: bool,
    clip_dock: bool,
    actions_menu: bool,
    actions_arrange: bool,
    container: bool,
    two_lane: bool,
    all_devices: bool,
    dock_scroll: Option<f32>,
    selection: Option<SnapshotSelectionKind>,
    bar_more: bool,
    settings_tab: Option<purloom_features::SettingsTab>,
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
        let _ =
            insert_suite_with_preset(studio, tid, "purloom.compressor", Some("Percussion Punch"));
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
        let track_ids: Vec<purloom_core::TrackId> =
            [drums_id, bass_id, lead_id].into_iter().flatten().collect();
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

fn snapshot_controller(
    studio: crate::studio::Studio,
    owned: Option<PathBuf>,
) -> crate::v2_app::V2Controller {
    let mut controller = crate::v2_app::V2Controller::new(
        studio,
        owned,
        true,
        Box::new(crate::QueuedV2Dialogs::default()),
    );
    controller.startup_probe = false;
    controller.settings_runtime.profile.autosave_enabled = false;
    controller.settings_runtime.profile.auto_recovery_enabled = false;
    controller
}

fn write_v2_snapshot(
    target: &Path,
    project: Option<&Path>,
    opts: &V2SnapshotOpts,
    stdout: &mut dyn Write,
) -> Result<(), DemoError> {
    let mut owned_temp_dir: Option<PathBuf> = None;
    let (mut studio, mut sync, initial_vm) = if let Some(folder) = project {
        let mut studio =
            crate::studio::Studio::open_folder(folder, crate::studio::Services::headless())
                .map_err(|e| DemoError::Workbench(e.to_string()))?;
        let populated = populate_sample_project_devices(&mut studio);
        if populated || studio.editor().selection().tracks.is_empty() {
            let preferred = find_track_id(studio.project(), "Lead")
                .or_else(|| find_track_id(studio.project(), "Keys"))
                .or_else(|| {
                    studio
                        .project()
                        .tracks()
                        .iter()
                        .filter(|t| {
                            t.kind != purloom_core::TrackKind::Master && !t.devices.is_empty()
                        })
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
        (studio, sync, vm)
    } else {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp_root =
            std::env::temp_dir().join(format!("purloom-ref-snap-{}-{stamp}", std::process::id()));
        let proj_dir = tmp_root.join("Solstice Drift");
        let mut studio = crate::studio::Studio::create_reference(
            proj_dir.clone(),
            crate::studio::Services::headless(),
        )
        .map_err(|e| DemoError::Workbench(e.to_string()))?;
        owned_temp_dir = Some(tmp_root);
        if let Some(tid) = find_track_id(studio.project(), "Keys")
            .or_else(|| find_track_id(studio.project(), "Lead"))
        {
            studio.select_v2_track(tid);
        }
        prime_real_project_metering(&mut studio, &proj_dir);
        studio.start_waveforms();
        studio.wait_waveforms();
        let _ = studio.poll(0.0);
        let mut sync = crate::v2_sync::V2SyncState::default();
        let mut vm = purloom_features::StudioViewModel::empty(None);
        crate::v2_sync::sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);
        (studio, sync, vm)
    };

    let mut wb = purloom_features::V2Workbench::new(initial_vm);
    // Snap theme palette and optional peek spring immediately so frame 1 does not capture a
    // mid-lerp blend from the default Day theme.
    wb.workspace.reduced_motion = true;
    wb.set_theme(opts.theme);
    if let Some(pack) = &opts.custom_theme {
        wb.set_theme_pack(Some(pack.clone()));
    }
    wb.set_view_mode(opts.view);
    if opts.view == purloom_features::ViewMode::Comp && wb.vm.comp_takes.is_empty() {
        if let Some(comp_tid) = studio
            .project()
            .tracks()
            .iter()
            .find(|t| !studio.take_lanes(t.id).is_empty())
            .map(|t| t.id.0)
        {
            wb.vm.selected_track_id = comp_tid;
            wb.vm.selected_clip_id = wb
                .vm
                .clips
                .iter()
                .find(|c| c.track_id == comp_tid)
                .map_or(0, |c| c.id);
            studio.select_v2_track(purloom_core::TrackId(comp_tid));
        }
    }
    crate::v2_sync::sync_from_studio(&mut studio, &mut wb.vm, &mut sync, 0.0);
    if opts.view == purloom_features::ViewMode::Edit
        && !wb.vm.midi_notes.is_empty()
        && !wb.vm.midi_notes.iter().any(|n| n.selected)
    {
        for note in wb.vm.midi_notes.iter_mut().take(4) {
            note.selected = true;
        }
    }
    if opts.graph {
        if wb.vm.device_graphs.is_empty() {
            if let Some(suite_tid) = studio
                .project()
                .tracks()
                .iter()
                .find(|t| t.devices.iter().any(|d| d.inner.is_some()))
                .map(|t| t.id)
            {
                studio.select_v2_track(suite_tid);
                wb.vm.selected_track_id = suite_tid.0;
                crate::v2_sync::sync_from_studio(&mut studio, &mut wb.vm, &mut sync, 0.0);
            }
        }
        if let Some(g) = wb.vm.device_graphs.first() {
            wb.vm.open_device_graph_id = Some(g.owner_device_id);
            wb.vm.selected_device_id = g.owner_device_id;
        }
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
        wb.workspace.bottom_height = wb.workspace.bottom_height.max(300.0);
    }
    if opts.clip_dock {
        if let Some(mc) = wb
            .vm
            .clips
            .iter()
            .find(|c| {
                c.kind == purloom_features::ClipKindVm::Midi
                    && c.track_id == wb.vm.selected_track_id
            })
            .or_else(|| {
                wb.vm
                    .clips
                    .iter()
                    .find(|c| c.kind == purloom_features::ClipKindVm::Midi)
            })
            .cloned()
        {
            wb.vm.selected_track_id = mc.track_id;
            wb.vm.selected_clip_id = mc.id;
            studio.select_v2_track(purloom_core::TrackId(mc.track_id));
            crate::v2_sync::sync_from_studio(&mut studio, &mut wb.vm, &mut sync, 0.0);
            wb.vm.selected_clip_id = mc.id;
        }
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = purloom_ui_core::BottomTab::Clip;
        wb.workspace.bottom_height = wb.workspace.bottom_height.max(290.0);
    }
    if let Some(tab) = opts.settings_tab {
        let mut settings_rt = crate::v2_app::V2SettingsRuntime::in_memory();
        settings_rt.profile.theme = opts.theme;
        if let Some(pack) = &opts.custom_theme {
            settings_rt.profile.custom_theme_id = Some(pack.pack.id.clone());
            settings_rt.profile.control_craft = pack.pack.control_craft;
            wb.vm.settings.custom_theme_name = Some(pack.pack.name.clone());
        }
        settings_rt.sync_to_vm(&mut wb.vm, &[]);
        wb.open_preferences_tab(tab);
    }
    if opts.peek {
        wb.open_context_peek();
    }
    if opts.actions_menu || opts.actions_arrange {
        wb.actions_menu_open = true;
        wb.actions_menu_zone = if opts.actions_arrange {
            purloom_features::actions_menu::ActionsMenuZone::Arrange
        } else {
            purloom_features::actions_menu::ActionsMenuZone::Transport
        };
    }
    if opts.container {
        let mut ctrl = snapshot_controller(studio, owned_temp_dir.take());
        let tid = ctrl.vm().selected_track_id;
        ctrl.dispatch_actions(&[purloom_features::V2Action::AddDevice {
            track_id: tid,
            kind: "purloom.fx-layer".to_owned(),
        }]);
        let cid = ctrl.vm().selected_device_id;
        ctrl.dispatch_actions(&[
            purloom_features::V2Action::AppendContainerSerialStage {
                owner_id: cid,
                layer_index: 0,
                module_kind: "purloom.peq".to_owned(),
            },
            purloom_features::V2Action::AddContainerParallelLayer {
                owner_id: cid,
                module_kind: "purloom.chorus".to_owned(),
            },
        ]);
        let _ = ctrl.poll_and_sync(0.0);
        wb = purloom_features::V2Workbench::new(ctrl.vm().clone());
        wb.workspace.reduced_motion = true;
        wb.set_theme(opts.theme);
        if let Some(pack) = &opts.custom_theme {
            wb.set_theme_pack(Some(pack.clone()));
        }
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
        wb.workspace.bottom_height = wb.workspace.bottom_height.max(264.0);
    } else if opts.all_devices {
        let mut ctrl = snapshot_controller(studio, owned_temp_dir.take());
        ctrl.dispatch_actions(&[purloom_features::V2Action::AddTrack {
            kind: purloom_features::TrackKindVm::Midi,
            name: Some("SoundDesign".to_owned()),
        }]);
        let tid = ctrl.vm().selected_track_id;
        for template in purloom_devices::factory::TEMPLATES {
            ctrl.dispatch_actions(&[purloom_features::V2Action::AddDevice {
                track_id: tid,
                kind: template.kind.to_owned(),
            }]);
        }
        let _ = ctrl.poll_and_sync(0.0);
        wb = purloom_features::V2Workbench::new(ctrl.vm().clone());
        wb.workspace.reduced_motion = true;
        wb.set_theme(opts.theme);
        if let Some(pack) = &opts.custom_theme {
            wb.set_theme_pack(Some(pack.clone()));
        }
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
        wb.workspace.bottom_height = wb.workspace.bottom_height.max(264.0);
    }
    if opts.two_lane {
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
        wb.workspace.bottom_height = 412.0;
    }
    if let Some(sel) = opts.selection {
        wb.arranger_range = None;
        match sel {
            SnapshotSelectionKind::None => {
                wb.vm.selected_clip_id = 0;
                wb.vm.selected_clip_ids.clear();
            }
            SnapshotSelectionKind::Midi => {
                if let Some(c) = wb
                    .vm
                    .clips
                    .iter()
                    .find(|c| c.kind == purloom_features::ClipKindVm::Midi)
                    .cloned()
                {
                    wb.vm.selected_track_id = c.track_id;
                    wb.vm.selected_clip_id = c.id;
                    wb.vm.selected_clip_ids = vec![c.id];
                }
            }
            SnapshotSelectionKind::Audio => {
                if let Some(c) = wb
                    .vm
                    .clips
                    .iter()
                    .find(|c| c.kind == purloom_features::ClipKindVm::Audio)
                    .cloned()
                {
                    wb.vm.selected_track_id = c.track_id;
                    wb.vm.selected_clip_id = c.id;
                    wb.vm.selected_clip_ids = vec![c.id];
                }
            }
            SnapshotSelectionKind::Multi => {
                let ids: Vec<u64> = wb.vm.clips.iter().take(2).map(|c| c.id).collect();
                if let Some(&first) = ids.first() {
                    wb.vm.selected_clip_id = first;
                    wb.vm.selected_clip_ids = ids;
                }
            }
            SnapshotSelectionKind::Range => {
                let tid = wb.vm.selected_track_id;
                let bar = wb.vm.bar_ticks();
                wb.arranger_range = Some((tid, 0.0, bar * 2.0));
            }
        }
    }
    if opts.bar_more {
        wb.open_selection_bar_more();
    }
    if let Some(offset) = opts.dock_scroll {
        wb.workspace.reduced_motion = true;
        let _ = wb.frame(opts.width, opts.height, opts.scale, 1.0 / 60.0, &[]);
        wb.vm.dock_scroll_x = offset;
    }
    wb.workspace.reduced_motion = false;
    let out = wb.frame(opts.width, opts.height, opts.scale, 1.0 / 60.0, &[]);
    if let Some(tmp) = owned_temp_dir {
        let _ = std::fs::remove_dir_all(tmp);
    }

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
        let theme_s: String = if let Some(pack) = &opts.custom_theme {
            pack.pack
                .id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c.to_ascii_lowercase()
                    } else {
                        '_'
                    }
                })
                .collect()
        } else {
            match opts.theme {
                purloom_ui_core::ThemeId::Day => "day",
                purloom_ui_core::ThemeId::Night => "night",
                purloom_ui_core::ThemeId::Meadow => "meadow",
                purloom_ui_core::ThemeId::Tide => "tide",
            }
            .to_owned()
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
    let mut custom_theme: Option<purloom_ui_core::LoadedThemePack> = None;
    let mut view = purloom_features::ViewMode::Arrange;
    let mut peek = false;
    let mut graph = false;
    let mut clip_dock = false;
    let mut actions_menu = false;
    let mut actions_arrange = false;
    let mut container = false;
    let mut two_lane = false;
    let mut all_devices = false;
    let mut dock_scroll: Option<f32> = None;
    let mut selection: Option<SnapshotSelectionKind> = None;
    let mut bar_more = false;
    let mut settings_tab: Option<purloom_features::SettingsTab> = None;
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
            Some("--graph") => graph = true,
            Some("--clip-dock") => clip_dock = true,
            Some("--actions-menu") => actions_menu = true,
            Some("--actions-arrange") => actions_arrange = true,
            Some("--container") => container = true,
            Some("--two-lane") => two_lane = true,
            Some("--all-devices") => all_devices = true,
            Some("--bar-more") => bar_more = true,
            Some("--selection") => {
                i += 1;
                let Some(kind) = args.get(i).and_then(|s| s.to_str()).and_then(|s| {
                    match s.to_ascii_lowercase().as_str() {
                        "midi" => Some(SnapshotSelectionKind::Midi),
                        "audio" => Some(SnapshotSelectionKind::Audio),
                        "multi" => Some(SnapshotSelectionKind::Multi),
                        "range" => Some(SnapshotSelectionKind::Range),
                        "none" => Some(SnapshotSelectionKind::None),
                        _ => None,
                    }
                }) else {
                    let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                    return 2;
                };
                selection = Some(kind);
            }
            Some("--dock-scroll") => {
                i += 1;
                let Some(offset) = args.get(i).and_then(|s| s.to_str()).and_then(|s| {
                    if s.eq_ignore_ascii_case("end") {
                        Some(f32::MAX)
                    } else {
                        s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0)
                    }
                }) else {
                    let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                    return 2;
                };
                dock_scroll = Some(offset);
            }
            Some("--settings") => {
                if let Some(next_str) = args
                    .get(i + 1)
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.starts_with('-'))
                {
                    match next_str.to_ascii_lowercase().as_str() {
                        "general" => {
                            settings_tab = Some(purloom_features::SettingsTab::General);
                            i += 1;
                        }
                        "audio" => {
                            settings_tab = Some(purloom_features::SettingsTab::Audio);
                            i += 1;
                        }
                        "shortcuts" => {
                            settings_tab = Some(purloom_features::SettingsTab::Shortcuts);
                            i += 1;
                        }
                        "theme" => {
                            settings_tab = Some(purloom_features::SettingsTab::Theme);
                            i += 1;
                        }
                        "extensions" => {
                            settings_tab = Some(purloom_features::SettingsTab::Extensions);
                            i += 1;
                        }
                        _ => {
                            settings_tab = Some(purloom_features::SettingsTab::Theme);
                        }
                    }
                } else {
                    settings_tab = Some(purloom_features::SettingsTab::Theme);
                }
            }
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
                let Some(raw) = args.get(i) else {
                    let _ = writeln!(stderr, "{SNAPSHOT_USAGE}");
                    return 2;
                };
                match raw.to_str().map(str::to_ascii_lowercase).as_deref() {
                    Some("day") => {
                        theme = purloom_ui_core::ThemeId::Day;
                        custom_theme = None;
                    }
                    Some("night") => {
                        theme = purloom_ui_core::ThemeId::Night;
                        custom_theme = None;
                    }
                    Some("meadow") => {
                        theme = purloom_ui_core::ThemeId::Meadow;
                        custom_theme = None;
                    }
                    Some("tide") => {
                        theme = purloom_ui_core::ThemeId::Tide;
                        custom_theme = None;
                    }
                    Some("anodized" | "anodized_aluminum" | "anodized-aluminum") => {
                        let loaded = purloom_ui_core::CuratedThemeKind::AnodizedAluminum.load();
                        theme = loaded.effective_theme_id();
                        custom_theme = Some(loaded);
                    }
                    Some("letterpress" | "letterpress_cotton" | "letterpress-cotton") => {
                        let loaded = purloom_ui_core::CuratedThemeKind::LetterpressCotton.load();
                        theme = loaded.effective_theme_id();
                        custom_theme = Some(loaded);
                    }
                    Some("frost" | "frost_glass" | "frost-glass") => {
                        let loaded = purloom_ui_core::CuratedThemeKind::FrostGlass.load();
                        theme = loaded.effective_theme_id();
                        custom_theme = Some(loaded);
                    }
                    _ => {
                        let theme_path = Path::new(raw);
                        match purloom_ui_core::ThemeManifest::load_from_path(theme_path) {
                            Ok(loaded) => {
                                theme = loaded.effective_theme_id();
                                custom_theme = Some(loaded);
                            }
                            Err(err) => {
                                let _ = writeln!(
                                    stderr,
                                    "failed to load custom theme {}: {err}\n{SNAPSHOT_USAGE}",
                                    theme_path.display()
                                );
                                return 2;
                            }
                        }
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

    let _ = is_v2;
    let res = write_v2_snapshot(
        dir,
        project,
        &V2SnapshotOpts {
            theme,
            custom_theme,
            view,
            peek,
            graph,
            clip_dock,
            actions_menu,
            actions_arrange,
            container,
            two_lane,
            all_devices,
            dock_scroll,
            selection,
            bar_more,
            settings_tab,
            width,
            height,
            scale,
            use_cpu: use_cpu || !use_gpu,
        },
        stdout,
    );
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
                custom_theme: None,
                view: purloom_features::ViewMode::Arrange,
                peek: false,
                graph: false,
                clip_dock: false,
                actions_menu: false,
                actions_arrange: false,
                container: false,
                two_lane: false,
                all_devices: false,
                dock_scroll: None,
                selection: None,
                bar_more: false,
                settings_tab: None,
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

    #[test]
    fn snapshot_cli_dark_themepack_matches_builtin_night() {
        let scratch = TestScratch::new("cli-dark-pack");
        let proj_dir = scratch.0.join("sample");
        crate::sample::write_sample_project(&proj_dir).expect("write sample project");

        let pack_path = scratch.0.join("dark_night.json");
        std::fs::write(
            &pack_path,
            r#"{
  "schema_version": 1,
  "id": "dark_night",
  "name": "Night",
  "base_preset": "Night",
  "craft_params": { "warmth": -0.20 },
  "backdrop": {
    "kind": "shader",
    "shader": "night_moonlit"
  }
}"#,
        )
        .expect("write dark pack");

        let png_night = scratch.0.join("night.png");
        let png_pack = scratch.0.join("pack.png");
        let mut out = Vec::new();
        let mut err = Vec::new();

        let rc_night = snapshot_command(
            &[
                png_night.to_str().unwrap(),
                "--project",
                proj_dir.to_str().unwrap(),
                "--v2",
                "--cpu",
                "--theme",
                "night",
                "--view",
                "arrange",
                "--width",
                "800",
                "--height",
                "500",
            ],
            &mut out,
            &mut err,
        );
        assert_eq!(
            rc_night,
            0,
            "night snapshot stderr: {}",
            String::from_utf8_lossy(&err)
        );

        let rc_pack = snapshot_command(
            &[
                png_pack.to_str().unwrap(),
                "--project",
                proj_dir.to_str().unwrap(),
                "--v2",
                "--cpu",
                "--theme",
                pack_path.to_str().unwrap(),
                "--view",
                "arrange",
                "--width",
                "800",
                "--height",
                "500",
            ],
            &mut out,
            &mut err,
        );
        assert_eq!(
            rc_pack,
            0,
            "pack snapshot stderr: {}",
            String::from_utf8_lossy(&err)
        );

        let bytes_night = std::fs::read(&png_night).expect("read night.png");
        let bytes_pack = std::fs::read(&png_pack).expect("read pack.png");
        assert_eq!(
            bytes_night, bytes_pack,
            "CLI --theme dark_night.json must produce identical pixels to --theme night"
        );
    }

    #[test]
    fn snapshot_cli_supports_meadow_and_curated_craft_themes() {
        let scratch = TestScratch::new("cli-curated-themes");
        let proj_dir = scratch.0.join("sample");
        crate::sample::write_sample_project(&proj_dir).expect("write sample project");

        for theme_arg in ["meadow", "anodized", "letterpress", "frost"] {
            let png = scratch.0.join(format!("{theme_arg}.png"));
            let mut out = Vec::new();
            let mut err = Vec::new();
            let rc = snapshot_command(
                &[
                    png.to_str().unwrap(),
                    "--project",
                    proj_dir.to_str().unwrap(),
                    "--v2",
                    "--cpu",
                    "--theme",
                    theme_arg,
                    "--width",
                    "800",
                    "--height",
                    "500",
                ],
                &mut out,
                &mut err,
            );
            assert_eq!(
                rc,
                0,
                "theme {theme_arg} failed: {}",
                String::from_utf8_lossy(&err)
            );
            let bytes = std::fs::read(&png).expect("read rendered png");
            assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));
        }
    }

    #[test]
    fn snapshot_shows_all_devices_and_scrolls_the_dock() {
        let scratch = TestScratch::new("dock-scroll");
        let render = |name: &str, extra: &[&str]| {
            let png = scratch.0.join(name);
            let mut args = vec![
                png.to_str().unwrap(),
                "--v2",
                "--cpu",
                "--width",
                "1280",
                "--height",
                "720",
            ];
            args.extend_from_slice(extra);
            let mut out = Vec::new();
            let mut err = Vec::new();
            let rc = snapshot_command(&args, &mut out, &mut err);
            (
                rc,
                String::from_utf8_lossy(&err).into_owned(),
                std::fs::read(&png).ok(),
            )
        };

        let (rc, err, start) = render("start.png", &["--all-devices", "--dock-scroll", "0"]);
        assert_eq!(rc, 0, "{err}");
        let (rc, err, end) = render("end.png", &["--all-devices", "--dock-scroll", "end"]);
        assert_eq!(rc, 0, "{err}");
        let (rc, err, plain) = render("plain.png", &[]);
        assert_eq!(rc, 0, "{err}");
        assert_ne!(start, end, "scrolling the dock changed nothing");
        assert_ne!(start, plain, "--all-devices changed nothing");
        let (rc, _, _) = render("bad.png", &["--dock-scroll", "sideways"]);
        assert_eq!(rc, 2);
    }
}
