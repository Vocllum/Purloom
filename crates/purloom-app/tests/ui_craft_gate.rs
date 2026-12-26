//! UI Craft Gate & Regression Audit Suite (`ui_craft_gate`).
//!
//! Enforces three deterministic release-quality craft invariants across the V2 workbench:
//! 1. 6 canonical views × 3 resolutions/scales:
//!    - Zero missing glyphs (`ShapedText::missing_glyphs == 0` + rendered `.notdef` mask check)
//!    - `Command::Mask` clip-containment inside the active `PushClip` intersection / viewport
//!    - Zero sibling leaf interactive control overlaps (`>= 0.5 px²`) on the same `ZLayer`
//!    - Non-empty scene with strictly finite geometry & color channels
//! 2. WCAG 2.1 contrast ratios across all 4 built-in themes (`Day`, `Night`, `Meadow`, `Tide`)
//!    plus the external `anodized_aluminum.json` custom theme fixture (`ink` >= 7.0 AAA,
//!    `sub` >= 4.5 AA against both `desk` and `sheet`).
//! 3. Repository hygiene: zero `"Quiet Hours"`, `fn showcase(`, or `// WIRE(` slop/stubs under `crates/`,
//!    and no line under `crates/` or in `docs/tasks/board.md` that names another product.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Once};

use purloom_app::studio::{Services, Studio};
use purloom_app::{QueuedV2Dialogs, V2Controller};
use purloom_features::shell::ShellDialogSlot;
use purloom_features::{
    actions_menu, device_dock, piano_roll, selection_bar, ClipKindVm, SettingsTab, StudioViewModel,
    V2Action, V2Workbench, ViewMode,
};
use purloom_gfx::{Color, Command, PathVerb, Point, Rect, Scene};
use purloom_ui_core::{
    type_scale, BottomTab, CursorIcon, HitRegion, HitStack, Locale, Palette, TextEngine, ThemeId,
    TypeStyle, UiStr, WidgetId,
};

const DT: f32 = 1.0 / 60.0;
const CLIP_TOLERANCE_PX: f32 = 1.0;
const OVERLAP_THRESHOLD_PX2: f32 = 0.5;

fn ensure_silent_audio_env() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        std::env::set_var("PURLOOM_AUDIO", "null");
    });
}

fn null_services() -> Services {
    ensure_silent_audio_env();
    Services::null(Arc::new(|| {}))
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "purloom-ui-craft-gate-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { path: dir }
    }

    fn child(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Known static `WidgetId::named(...)` names for human-readable diagnostic output.
const KNOWN_WIDGET_NAMES: &[&str] = &[
    "actions_menu.bg",
    "actions_menu.pin",
    "actions_menu.tile",
    "arr.add_track",
    "arr.arm",
    "arr.auto",
    "arr.auto_lane",
    "arr.bounce",
    "arr.clip",
    "arr.consolidate",
    "arr.del_clip",
    "arr.del_track",
    "arr.dup",
    "arr.fold",
    "arr.follow",
    "arr.gain",
    "arr.grid",
    "arr.header_col",
    "arr.launcher_toggle",
    "arr.minimap",
    "arr.mute",
    "arr.quantize",
    "arr.ruler",
    "arr.snap",
    "arr.solo",
    "arr.split",
    "arr.timeline",
    "arr.tool.draw",
    "arr.tool.ptr",
    "arr.tool.range",
    "arr.tool.slice",
    "arr.track",
    "arr.zoom_in",
    "arr.zoom_out",
    "dock.lanes.add_parallel",
    "dock.lanes_toggle",
    "selbar.customize",
    "selbar.loop_range",
    "selbar.normalize",
    "selbar.octave_up",
    "selbar.open_editor",
    "selbar.open_fx",
    "selbar.reverse",
    "topbar.actions",
    "topbar.assistant",
    "topbar.command_bar",
    "topbar.pinned",
    "clap_banner.bg",
    "clap_banner.bypass",
    "clap_banner.details",
    "clap_banner.dismiss",
    "clap_banner.reload",
    "comp.flatten",
    "comp.mode.audition",
    "comp.mode.comp",
    "comp.mode.trim",
    "comp.new_clip",
    "comp.ruler",
    "comp.scrub.fade_in",
    "comp.scrub.fade_out",
    "comp.scrub.gain",
    "comp.scrub.xfade",
    "comp.take",
    "comp.take.solo",
    "comp.toolbar.audition",
    "comp.toolbar.auto_xfade",
    "comp.toolbar.follow",
    "comp.toolbar.hide_unused",
    "comp.xfade_badge",
    "comp.xfade_badge.seam",
    "comp.zoom.spectrum",
    "comp.zoom.transient",
    "comp.zoom.wave",
    "comp.zoom.zero",
    "dock.clip.comp_lane",
    "dock.clip.env_link",
    "dock.clip.fade_in",
    "dock.clip.fade_out",
    "dock.clip.follow_action",
    "dock.clip.gain",
    "dock.clip.loop",
    "dock.clip.loop_len",
    "dock.clip.loop_start",
    "dock.clip.mute",
    "dock.clip.open_edit",
    "dock.clip.pitch_fine",
    "dock.clip.preview_strip",
    "dock.clip.stretch_ratio",
    "dock.clip.transpose",
    "dock.clip.warp_mode",
    "dock.clip.warp_ratio_chip",
    "dock.container.add_layer",
    "dock.container.add_stage",
    "dock.container.cell",
    "dock.dev.all_params",
    "dock.dev.bypass",
    "dock.dev.card",
    "dock.dev.chain_insert",
    "dock.dev.graph_toggle",
    "dock.dev.mod_toggle",
    "dock.dev.param",
    "dock.dev.preset",
    "dock.dev.wrap_container",
    "dock.eq.curve",
    "dock.eq.node",
    "dock.filter",
    "dock.mix.inserts",
    "dock.mix.io",
    "dock.mix.sends",
    "dock.mod.add",
    "dock.mod.assign",
    "dock.mod.chip",
    "dock.mod.depth",
    "dock.mod.header_toggle",
    "dock.mod.map",
    "dock.mod.remove",
    "dock.mod.slot",
    "dock.mod.strip",
    "dock.tab.clip",
    "dock.tab.devices",
    "dock.tab.mixer",
    "dock.wave",
    "footer.engine.gear",
    "footer.toast.card",
    "footer.toast.dismiss",
    "footer.toggle.bottom",
    "footer.toggle.comp",
    "footer.toggle.layout_edit",
    "footer.toggle.left",
    "footer.toggle.right",
    "footer.view.arrange",
    "footer.view.edit",
    "footer.view.mix",
    "graph.add_module",
    "graph.auto_layout",
    "graph.back_surface",
    "graph.canvas",
    "graph.node",
    "graph.node.del",
    "graph.port",
    "graph.wire",
    "inspector.add_device",
    "inspector.add_send",
    "inspector.routing",
    "inspector.devices",
    "inspector.sends",
    "inspector.automation",
    "inspector.collapse",
    "inspector.reset",
    "inspector.clip.gain",
    "inspector.track.gain",
    "inspector.clip.groove",
    "inspector.clip.loop",
    "inspector.clip.quantize",
    "inspector.clip.swatch",
    "inspector.clip.transpose",
    "inspector.device",
    "inspector.upper",
    "inspector.lower",
    "inspector.hist.canvas",
    "inspector.hist.chance",
    "inspector.hist.humanize",
    "inspector.hist.offset",
    "inspector.hist.spread",
    "inspector.hist.target",
    "inspector.hist.timing",
    "inspector.hist.velocity",
    "inspector.send",
    "inspector.tab.inspector",
    "inspector.tab.track",
    "inspector.track.auto_mode",
    "inspector.track.auto_target",
    "inspector.track.io_audio_in",
    "inspector.track.io_in",
    "inspector.track.io_midi_in",
    "inspector.track.io_out",
    "launcher.add_scene",
    "launcher.back_to_arranger",
    "launcher.body",
    "launcher.follow_action",
    "launcher.quantize",
    "launcher.return_all",
    "launcher.return_track",
    "launcher.scene",
    "launcher.slot",
    "launcher.stop_all",
    "launcher.track_stop",
    "mix.arm",
    "mix.fader",
    "mix.fx",
    "mix.gain.value",
    "mix.insert",
    "mix.master_meter",
    "mix.meter",
    "mix.mute",
    "mix.pan",
    "mix.room",
    "mix.scroll",
    "mix.solo",
    "mix.strip",
    "peek.body",
    "peek.close",
    "peek.header",
    "peek.knob",
    "peek.next",
    "peek.previous",
    "peek.pin",
    "peek.promote",
    "peek.xfade.eq",
    "peek.xfade.len",
    "peek.xfade.lin",
    "peek.xfade.zero",
    "pr.audition",
    "pr.auto_plot",
    "pr.expr",
    "pr.expr.plot",
    "pr.expr.point",
    "pr.expr.stem",
    "pr.expr_toggle",
    "pr.fold",
    "pr.follow",
    "pr.ghost",
    "pr.grid",
    "pr.note",
    "pr.scale",
    "pr.selbar.delete",
    "pr.selbar.half_time",
    "pr.selbar.humanize",
    "pr.selbar.legato",
    "pr.selbar.oct_down",
    "pr.selbar.oct_up",
    "pr.selbar.quantize",
    "pr.snap",
    "pr.tool.draw",
    "pr.tool.select",
    "pr.tool.slice",
    "recovery.modal.bg",
    "recovery.modal.discard",
    "recovery.modal.recover",
    "settings.audio.buf",
    "settings.audio.count_in",
    "settings.audio.dag_workers",
    "settings.audio.device",
    "settings.audio.driver",
    "settings.audio.met_down",
    "settings.audio.met_mute",
    "settings.audio.met_routing",
    "settings.audio.met_up",
    "settings.audio.sr",
    "settings.clap.default_paths",
    "settings.clap.reload",
    "settings.clap.remove_path",
    "settings.clap.rescan",
    "settings.clap.unquarantine",
    "settings.general.autosave",
    "settings.general.clip_fades",
    "settings.general.interval",
    "settings.general.recovery",
    "settings.general.welcome",
    "settings.modal.bg",
    "settings.modal.close",
    "settings.modal.done",
    "settings.shortcuts.rebind",
    "settings.shortcuts.reset",
    "settings.shortcuts.reset_all",
    "settings.shortcuts.scope",
    "settings.shortcuts.search",
    "settings.shortcuts.search_clear",
    "settings.tab",
    "settings.theme.ambient",
    "settings.theme.backdrop_image",
    "settings.theme.backdrop_preset",
    "settings.theme.card",
    "settings.theme.craft",
    "settings.theme.create_from_current",
    "settings.theme.import_json",
    "settings.theme.reduce_transparency",
    "settings.theme.reduced_motion",
    "shell.clap_banner.dismiss",
    "shell.clap_banner.reload",
    "shell.color.apply_track",
    "shell.color.default",
    "shell.color.swatch",
    "shell.command_bar.action",
    "shell.command_bar.bg",
    "shell.command_bar.close",
    "shell.command_bar.input",
    "shell.command_bar.send",
    "shell.context_menu.bg",
    "shell.context_menu.item",
    "shell.dialog.close",
    "shell.dialog.primary",
    "shell.dialog.secondary",
    "shell.inline_numeric_edit",
    "shell.mod_map.done",
    "shell.popover.bg",
    "shell.popover.item",
    "shell.split.bottom",
    "shell.split.left",
    "shell.split.right",
    "shell.toast.dismiss",
    "sidebar.assistant.clear",
    "sidebar.assistant.expand",
    "sidebar.assistant.input",
    "sidebar.assistant.quick",
    "sidebar.assistant.send",
    "sidebar.browser.list",
    "sidebar.cat",
    "sidebar.item",
    "sidebar.item.audition",
    "sidebar.project.device",
    "sidebar.project.device.bypass",
    "sidebar.project.export.dawproject",
    "sidebar.project.export.midi",
    "sidebar.project.export.wav",
    "sidebar.project.save",
    "sidebar.project.track",
    "sidebar.search",
    "sidebar.search.clear",
    "sidebar.subcat.all",
    "sidebar.subcat.effects",
    "sidebar.subcat.instruments",
    "sidebar.tab.assistant",
    "sidebar.tab.browser",
    "sidebar.tab.project",
    "topbar.auto_mode",
    "topbar.automation",
    "topbar.bpm",
    "topbar.capture_midi",
    "topbar.export",
    "topbar.freeze_track",
    "topbar.groove",
    "topbar.layout_preset",
    "topbar.loop",
    "topbar.menu",
    "topbar.metronome",
    "topbar.play",
    "topbar.pos",
    "topbar.project",
    "topbar.record",
    "topbar.redo",
    "topbar.rewind",
    "topbar.save",
    "topbar.settings",
    "topbar.stop",
    "topbar.theme_menu",
    "topbar.undo",
    "topbar.win_close",
    "topbar.win_max",
    "topbar.win_min",
];

/// Full-panel, canvas, scroll-area, and modal/popover backdrop container IDs that intentionally
/// sit behind leaf interactive controls on the same layer.
const CONTAINER_WIDGET_NAMES: &[&str] = &[
    "arr.timeline",
    "arr.grid",
    "arr.header_col",
    "arr.minimap",
    "arr.auto_lane",
    "pr.grid",
    "pr.auto_plot",
    "pr.expr.plot",
    "graph.canvas",
    "mix.scroll",
    "mix.room",
    "sidebar.browser.list",
    "launcher.body",
    "peek.body",
    "inspector.upper",
    "inspector.lower",
    "inspector.hist.canvas",
    "dock.eq.curve",
    "dock.mod.strip",
    "shell.popover.bg",
    "shell.command_bar.bg",
    "shell.context_menu.bg",
    "settings.modal.bg",
    "recovery.modal.bg",
    "clap_banner.bg",
    "footer.toast.card",
];

fn build_widget_name_map(vm: &StudioViewModel) -> HashMap<WidgetId, String> {
    let mut map = HashMap::new();
    let mut child_keys: Vec<u64> = (0..64).collect();
    for tr in &vm.tracks {
        child_keys.push(tr.id);
    }
    for c in &vm.clips {
        child_keys.push(c.id);
    }
    for d in &vm.devices {
        child_keys.push(d.id);
        for p in &d.params {
            child_keys.push(p.id);
            child_keys.push((d.id << 32) ^ p.id);
        }
    }
    for n in &vm.midi_notes {
        child_keys.push(n.id);
    }
    for item in &vm.browser_items {
        child_keys.push(item.id);
    }
    for g in &vm.device_graphs {
        child_keys.push(g.owner_device_id);
        for node in &g.nodes {
            child_keys.push(node.id);
        }
        for wire in &g.wires {
            child_keys.push(wire.id);
        }
    }
    child_keys.sort_unstable();
    child_keys.dedup();

    for &name in KNOWN_WIDGET_NAMES {
        let base = WidgetId::named(name);
        map.insert(base, name.to_owned());
        for &k in &child_keys {
            map.entry(base.child(k))
                .or_insert_with(|| format!("{name}[{k}]"));
        }
    }
    map
}

fn build_container_id_set(vm: &StudioViewModel) -> HashSet<WidgetId> {
    let mut set = HashSet::new();
    for &name in CONTAINER_WIDGET_NAMES {
        let base = WidgetId::named(name);
        set.insert(base);
        for i in 0..32u64 {
            set.insert(base.child(i));
        }
        for tr in &vm.tracks {
            set.insert(base.child(tr.id));
        }
        for d in &vm.devices {
            set.insert(base.child(d.id));
        }
    }
    set
}

fn format_widget_id(id: WidgetId, names: &HashMap<WidgetId, String>) -> String {
    match names.get(&id) {
        Some(name) => format!("{name} (0x{:016x})", id.0),
        None => format!("WidgetId(0x{:016x})", id.0),
    }
}

#[derive(Clone, Copy, Debug)]
enum CanonicalView {
    ArrangeDay,
    ArrangeNight,
    ArrangeModularGraph,
    ArrangePianoRollDock,
    MixerNight,
    PreferencesDay,
}

impl CanonicalView {
    const ALL: [Self; 6] = [
        Self::ArrangeDay,
        Self::ArrangeNight,
        Self::ArrangeModularGraph,
        Self::ArrangePianoRollDock,
        Self::MixerNight,
        Self::PreferencesDay,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::ArrangeDay => "Arrange + Day",
            Self::ArrangeNight => "Arrange + Night",
            Self::ArrangeModularGraph => "Arrange + ModularGraph",
            Self::ArrangePianoRollDock => "Arrange + PianoRollDock",
            Self::MixerNight => "Mixer + Night",
            Self::PreferencesDay => "Preferences + Day",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum ResolutionSpec {
    Logical {
        width: u32,
        height: u32,
        scale: f32,
    },
    Physical {
        phys_w: u32,
        phys_h: u32,
        scale: f32,
    },
}

impl ResolutionSpec {
    const ALL: [Self; 3] = [
        Self::Logical {
            width: 1280,
            height: 800,
            scale: 1.0,
        },
        Self::Logical {
            width: 1440,
            height: 900,
            scale: 1.0,
        },
        Self::Physical {
            phys_w: 2560,
            phys_h: 1440,
            scale: 1.5,
        },
    ];

    fn label(self) -> String {
        match self {
            Self::Logical {
                width,
                height,
                scale,
            } => format!("{width}x{height}@{scale:.1}x (logical)"),
            Self::Physical {
                phys_w,
                phys_h,
                scale,
            } => format!("{phys_w}x{phys_h}@{scale:.1}x (physical)"),
        }
    }
}

fn configure_view(ctrl: &mut V2Controller, view: CanonicalView) {
    // Reset transient shell state cleanly between views.
    {
        let wb = ctrl.workbench_mut();
        wb.workspace = purloom_ui_core::Workspace::default();
        wb.workspace.reduced_motion = true;
        wb.launcher_open = false;
        wb.clear_clap_crash_banner();
        wb.clear_notice();
        wb.close_dialog();
        wb.vm.open_device_graph_id = None;
    }

    match view {
        CanonicalView::ArrangeDay => {
            let wb = ctrl.workbench_mut();
            wb.set_theme(ThemeId::Day);
            wb.set_custom_palette(None);
            wb.set_view_mode(ViewMode::Arrange);
            wb.workspace.bottom_open = true;
            wb.workspace.bottom_tab = BottomTab::Devices;
        }
        CanonicalView::ArrangeNight => {
            let wb = ctrl.workbench_mut();
            wb.set_theme(ThemeId::Night);
            wb.set_custom_palette(None);
            wb.set_view_mode(ViewMode::Arrange);
            wb.workspace.bottom_open = true;
            wb.workspace.bottom_tab = BottomTab::Devices;
        }
        CanonicalView::ArrangeModularGraph => {
            let suite_track_id = ctrl
                .studio()
                .project()
                .tracks()
                .iter()
                .find(|t| t.devices.iter().any(|d| d.inner.is_some()))
                .map(|t| t.id)
                .expect("reference project must contain a track with a Suite device");
            ctrl.dispatch_actions(&[V2Action::SelectTrack(suite_track_id.0)]);
            let _ = ctrl.poll_and_sync(0.0);

            let wb = ctrl.workbench_mut();
            wb.set_theme(ThemeId::Day);
            wb.set_custom_palette(None);
            wb.set_view_mode(ViewMode::Arrange);
            let suite_id = wb
                .vm
                .device_graphs
                .first()
                .map(|g| g.owner_device_id)
                .expect("selected Suite track must expose at least one device_graph");
            wb.vm.open_device_graph_id = Some(suite_id);
            wb.vm.selected_device_id = suite_id;
            wb.workspace.bottom_open = true;
            wb.workspace.bottom_tab = BottomTab::Devices;
            wb.workspace.bottom_height = 300.0;
        }
        CanonicalView::ArrangePianoRollDock => {
            let midi_clip = ctrl
                .vm()
                .clips
                .iter()
                .find(|c| c.kind == ClipKindVm::Midi)
                .expect("reference project must contain a MIDI clip")
                .clone();
            ctrl.dispatch_actions(&[
                V2Action::SelectTrack(midi_clip.track_id),
                V2Action::SelectClip(midi_clip.id),
            ]);
            let _ = ctrl.poll_and_sync(0.0);

            let wb = ctrl.workbench_mut();
            wb.set_theme(ThemeId::Day);
            wb.set_custom_palette(None);
            wb.set_view_mode(ViewMode::Arrange);
            wb.vm.selected_track_id = midi_clip.track_id;
            wb.vm.selected_clip_id = midi_clip.id;
            wb.workspace.bottom_open = true;
            wb.workspace.bottom_tab = BottomTab::Clip;
            wb.workspace.bottom_height = 290.0;
        }
        CanonicalView::MixerNight => {
            let wb = ctrl.workbench_mut();
            wb.set_theme(ThemeId::Night);
            wb.set_custom_palette(None);
            wb.set_view_mode(ViewMode::Mix);
        }
        CanonicalView::PreferencesDay => {
            let _ = ctrl.poll_and_sync(0.0);
            let wb = ctrl.workbench_mut();
            wb.set_theme(ThemeId::Day);
            wb.set_custom_palette(None);
            wb.set_view_mode(ViewMode::Arrange);
            wb.open_preferences_tab(SettingsTab::Theme);
            assert!(
                matches!(wb.active_dialog, Some(ShellDialogSlot::Preferences { .. })),
                "Preferences dialog must be open"
            );
            assert_eq!(wb.settings_state.tab, SettingsTab::Theme);
        }
    }
}

fn render_frame(wb: &mut V2Workbench, res: ResolutionSpec) -> purloom_features::V2FrameOutput {
    match res {
        ResolutionSpec::Logical {
            width,
            height,
            scale,
        } => wb.frame(width, height, scale, DT, &[]),
        ResolutionSpec::Physical {
            phys_w,
            phys_h,
            scale,
        } => wb.frame_physical(phys_w, phys_h, scale, DT, &[]),
    }
}

fn check_point_finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn check_rect_finite(r: Rect) -> bool {
    r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite()
}

fn check_color_finite(c: Color) -> bool {
    c.r.is_finite() && c.g.is_finite() && c.b.is_finite() && c.a.is_finite()
}

fn verify_scene_finite_and_non_empty(scene: &Scene, context: &str, failures: &mut Vec<String>) {
    if scene.commands().is_empty() {
        failures.push(format!("[{context}] flattened scene is empty"));
        return;
    }
    if !scene.scale().is_finite() || scene.scale() <= 0.0 {
        failures.push(format!(
            "[{context}] non-finite/invalid scene scale: {}",
            scene.scale()
        ));
    }
    if !check_color_finite(scene.background()) {
        failures.push(format!(
            "[{context}] non-finite scene background: {:?}",
            scene.background()
        ));
    }
    for (idx, cmd) in scene.commands().iter().enumerate() {
        let ok = match cmd {
            Command::Rect {
                rect,
                radius,
                color,
            } => check_rect_finite(*rect) && radius.is_finite() && check_color_finite(*color),
            Command::Outline {
                rect,
                radius,
                width,
                color,
            } => {
                check_rect_finite(*rect)
                    && radius.is_finite()
                    && width.is_finite()
                    && check_color_finite(*color)
            }
            Command::Gradient {
                rect,
                radius,
                top,
                bottom,
            } => {
                check_rect_finite(*rect)
                    && radius.is_finite()
                    && check_color_finite(*top)
                    && check_color_finite(*bottom)
            }
            Command::Line {
                from,
                to,
                width,
                color,
            } => {
                check_point_finite(*from)
                    && check_point_finite(*to)
                    && width.is_finite()
                    && check_color_finite(*color)
            }
            Command::Circle {
                center,
                radius,
                color,
            } => check_point_finite(*center) && radius.is_finite() && check_color_finite(*color),
            Command::Arc {
                center,
                radius,
                start,
                sweep,
                width,
                color,
            } => {
                check_point_finite(*center)
                    && radius.is_finite()
                    && start.is_finite()
                    && sweep.is_finite()
                    && width.is_finite()
                    && check_color_finite(*color)
            }
            Command::Ribbon { points, color } => {
                check_color_finite(*color)
                    && points
                        .iter()
                        .all(|rp| check_point_finite(rp.at) && rp.width.is_finite())
            }
            Command::Polygon { points, color } => {
                check_color_finite(*color) && points.iter().all(|&p| check_point_finite(p))
            }
            Command::Mask { color, .. } => check_color_finite(*color),
            Command::Tile { rect, color, .. } => {
                check_rect_finite(*rect) && check_color_finite(*color)
            }
            Command::PushClip(rect) => check_rect_finite(*rect),
            Command::PopClip | Command::PopLayer => true,
            Command::Shadow {
                rect,
                radius,
                blur,
                spread,
                offset,
                color,
            }
            | Command::InnerShadow {
                rect,
                radius,
                blur,
                spread,
                offset,
                color,
            } => {
                check_rect_finite(*rect)
                    && radius.is_finite()
                    && blur.is_finite()
                    && spread.is_finite()
                    && check_point_finite(*offset)
                    && check_color_finite(*color)
            }
            Command::LinearGradient {
                rect,
                radius,
                from,
                to,
                stops,
            } => {
                check_rect_finite(*rect)
                    && radius.is_finite()
                    && check_point_finite(*from)
                    && check_point_finite(*to)
                    && stops
                        .iter()
                        .all(|(pos, c)| pos.is_finite() && check_color_finite(*c))
            }
            Command::Path { path, fill, stroke } => {
                let verbs_ok = path.verbs().iter().all(|v| match *v {
                    PathVerb::MoveTo(p) | PathVerb::LineTo(p) => check_point_finite(p),
                    PathVerb::QuadTo(c, p) => check_point_finite(c) && check_point_finite(p),
                    PathVerb::CubicTo(c1, c2, p) => {
                        check_point_finite(c1) && check_point_finite(c2) && check_point_finite(p)
                    }
                    PathVerb::Close => true,
                });
                let fill_ok = fill.is_none_or(check_color_finite);
                let stroke_ok = stroke.as_ref().is_none_or(|s| {
                    s.width.is_finite()
                        && check_color_finite(s.color)
                        && s.dash
                            .as_ref()
                            .is_none_or(|d| d.iter().all(|v| v.is_finite()))
                });
                verbs_ok && fill_ok && stroke_ok
            }
            Command::Image { rect, .. } => check_rect_finite(*rect),
            Command::PushRoundedClip { rect, radius } => {
                check_rect_finite(*rect) && radius.is_finite()
            }
            Command::PushLayer {
                bounds,
                opacity,
                backdrop,
            } => {
                check_rect_finite(*bounds)
                    && opacity.is_finite()
                    && backdrop.is_none_or(|b| match b {
                        purloom_gfx::Backdrop::Blur { radius } => radius.is_finite(),
                    })
            }
            Command::RoundedRect {
                rect,
                radii,
                fill,
                border_width,
                border_color,
            } => {
                check_rect_finite(*rect)
                    && radii.iter().all(|r| r.is_finite())
                    && check_color_finite(*fill)
                    && border_width.is_finite()
                    && check_color_finite(*border_color)
            }
            Command::BackdropShader {
                rect,
                radius,
                time_sec,
                primary,
                secondary,
                ..
            } => {
                check_rect_finite(*rect)
                    && radius.is_finite()
                    && time_sec.is_finite()
                    && check_color_finite(*primary)
                    && check_color_finite(*secondary)
            }
            Command::BrushedMetal {
                rect,
                radius,
                base,
                tint,
                chamfer_light,
                chamfer_shade,
                grain_strength,
            } => {
                check_rect_finite(*rect)
                    && radius.iter().all(|r| r.is_finite())
                    && check_color_finite(*base)
                    && check_color_finite(*tint)
                    && check_color_finite(*chamfer_light)
                    && check_color_finite(*chamfer_shade)
                    && grain_strength.is_finite()
            }
            Command::CeramicCap {
                rect,
                radii,
                base,
                highlight,
                rim_light,
                rim_shade,
                gloss,
                warmth,
            } => {
                check_rect_finite(*rect)
                    && radii.iter().all(|r| r.is_finite())
                    && check_color_finite(*base)
                    && check_color_finite(*highlight)
                    && check_color_finite(*rim_light)
                    && check_color_finite(*rim_shade)
                    && gloss.is_finite()
                    && warmth.is_finite()
            }
            Command::ImageStyled {
                rect,
                fit,
                radii,
                tint,
                ..
            } => {
                let fit_ok = match fit {
                    purloom_gfx::ImageFit::Tile { tile_w, tile_h } => {
                        tile_w.is_finite() && tile_h.is_finite()
                    }
                    _ => true,
                };
                check_rect_finite(*rect)
                    && fit_ok
                    && radii.iter().all(|r| r.is_finite())
                    && check_color_finite(*tint)
            }
            Command::ClipSandHeader {
                rect,
                radii,
                base_sand,
                track_color,
                grain_strength,
                shoreline_foam,
            } => {
                check_rect_finite(*rect)
                    && radii.iter().all(|r| r.is_finite())
                    && check_color_finite(*base_sand)
                    && check_color_finite(*track_color)
                    && grain_strength.is_finite()
                    && shoreline_foam.is_finite()
            }
            Command::ClipSeaGlassBody {
                rect,
                radii,
                track_color,
                glass_tint,
                body_opacity,
                rim_alpha,
            } => {
                check_rect_finite(*rect)
                    && radii.iter().all(|r| r.is_finite())
                    && check_color_finite(*track_color)
                    && check_color_finite(*glass_tint)
                    && body_opacity.is_finite()
                    && rim_alpha.is_finite()
            }
        };
        if !ok {
            failures.push(format!("[{context}] non-finite command #{idx}: {cmd:?}"));
            break;
        }
        if let Some(b) = cmd.bounds(scene.scale()) {
            if !check_rect_finite(b) {
                failures.push(format!(
                    "[{context}] non-finite bounds for command #{idx}: {b:?}"
                ));
                break;
            }
        }
    }
}

/// Builds a set of exact `(width, height, coverage)` signatures for `.notdef` tofu glyphs
/// produced by `TextEngine::new()` at `scale`, excluding any signature that also matches a
/// legitimate character so there are zero false positives.
fn collect_notdef_signatures(te: &mut TextEngine, scale: f32) -> HashSet<(u32, u32, Vec<u8>)> {
    te.set_scale(scale);
    let styles: &[TypeStyle] = &[
        type_scale::TITLE_15,
        type_scale::DISPLAY_SERIF_13,
        type_scale::TRANSPORT_LCD_17,
        type_scale::LABEL_13,
        type_scale::LABEL_12,
        type_scale::BODY_12,
        type_scale::READOUT_11,
        type_scale::MONO_10_5,
        type_scale::SMALL_10_5,
        type_scale::CAPTION_10,
    ];
    let mut notdef_sigs = HashSet::new();
    let mut cmds = Vec::new();
    for style in styles {
        // Private Use Area codepoint guaranteed not mapped in Geist/system UI fonts.
        let shaped = te.shape_line("\u{E000}", style, None);
        if shaped.missing_glyphs > 0 {
            cmds.clear();
            te.draw(
                &shaped,
                Point::new(0.0, 0.0),
                Color::rgb(255, 255, 255),
                &mut cmds,
            );
            for cmd in &cmds {
                if let Command::Mask { mask, .. } = cmd {
                    notdef_sigs.insert((mask.width(), mask.height(), mask.coverage().to_vec()));
                }
            }
        }
    }
    // Remove any signature that could legitimately match an ordinary box-like glyph.
    for valid_ch in ["O", "0", "口", "□", "■", "回", "日", "目"] {
        for style in styles {
            let shaped = te.shape_line(valid_ch, style, None);
            if shaped.missing_glyphs == 0 {
                cmds.clear();
                te.draw(
                    &shaped,
                    Point::new(0.0, 0.0),
                    Color::rgb(255, 255, 255),
                    &mut cmds,
                );
                for cmd in &cmds {
                    if let Command::Mask { mask, .. } = cmd {
                        notdef_sigs.remove(&(
                            mask.width(),
                            mask.height(),
                            mask.coverage().to_vec(),
                        ));
                    }
                }
            }
        }
    }
    notdef_sigs
}

fn verify_zero_missing_glyphs_for_vm(
    te: &mut TextEngine,
    vm: &StudioViewModel,
    context: &str,
    failures: &mut Vec<String>,
) {
    let mut labels: Vec<(&'static str, &str, TypeStyle)> = Vec::new();
    for &u in UiStr::ALL {
        labels.push(("UiStr::zh", u.get(Locale::ZhCn), type_scale::LABEL_12));
        labels.push(("UiStr::en", u.get(Locale::EnUs), type_scale::LABEL_12));
    }
    labels.push(("project_title", &vm.project_title, type_scale::TITLE_15));
    labels.push(("snap_label", &vm.snap_label, type_scale::READOUT_11));
    labels.push(("grid_label", &vm.grid_label, type_scale::READOUT_11));
    labels.push(("key_signature", &vm.key_signature, type_scale::MONO_10_5));
    for tr in &vm.tracks {
        labels.push(("track.name", &tr.name, type_scale::LABEL_12));
    }
    for c in &vm.clips {
        labels.push(("clip.title", &c.title, type_scale::SMALL_10_5));
    }
    for d in &vm.devices {
        labels.push(("device.name", &d.name, type_scale::LABEL_12));
        labels.push(("device.preset", &d.preset, type_scale::SMALL_10_5));
        for p in &d.params {
            labels.push(("param.label", &p.label, type_scale::CAPTION_10));
            labels.push(("param.unit", &p.unit, type_scale::MONO_10_5));
        }
    }
    for g in &vm.device_graphs {
        labels.push(("graph.name", &g.name, type_scale::LABEL_12));
        for node in &g.nodes {
            labels.push(("graph.node", &node.label, type_scale::SMALL_10_5));
        }
    }
    for item in &vm.browser_items {
        labels.push(("browser.name", &item.name, type_scale::BODY_12));
        labels.push(("browser.section", &item.section, type_scale::CAPTION_10));
    }
    for sec in &vm.sections {
        labels.push(("section.name", &sec.name, type_scale::CAPTION_10));
    }
    for sc in vm.settings.shortcuts.iter() {
        labels.push(("shortcut.label", &sc.label, type_scale::BODY_12));
        labels.push(("shortcut.binding", &sc.binding, type_scale::MONO_10_5));
    }

    let mut missing_samples = Vec::new();
    for (src, text, style) in labels {
        if text.is_empty() {
            continue;
        }
        let shaped = te.shape_line(text, &style, None);
        if shaped.missing_glyphs > 0 {
            missing_samples.push(format!(
                "{src}='{text}' (missing={})",
                shaped.missing_glyphs
            ));
            if missing_samples.len() >= 10 {
                break;
            }
        }
    }
    if !missing_samples.is_empty() {
        failures.push(format!(
            "[{context}] missing glyphs detected during TextEngine shaping: {}",
            missing_samples.join(", ")
        ));
    }
}

fn sideways_scroll_clips(hits: &HitStack) -> Vec<Rect> {
    hits.get(device_dock::ID_DOCK_SCROLL_AREA)
        .map(|region| region.rect)
        .into_iter()
        .collect()
}

fn verify_masks_clip_containment_and_notdef(
    scene: &Scene,
    notdef_sigs: &HashSet<(u32, u32, Vec<u8>)>,
    sideways_scroll_clips: &[Rect],
    context: &str,
    failures: &mut Vec<String>,
) {
    let scale = scene.scale();
    let viewport_phys = Rect::new(0.0, 0.0, scene.width() as f32, scene.height() as f32);
    let mut clip_stack: Vec<Rect> = Vec::new();
    let mut sideways_stack: Vec<bool> = Vec::new();
    let mut mask_count = 0usize;
    let mut notdef_hits = 0usize;
    let mut escape_samples: Vec<String> = Vec::new();

    for (cmd_idx, cmd) in scene.commands().iter().enumerate() {
        match cmd {
            Command::PushClip(rect) | Command::PushRoundedClip { rect, .. } => {
                let next = clip_stack
                    .last()
                    .map_or(*rect, |outer| outer.intersect(*rect));
                clip_stack.push(next);
                let scrolls_sideways = sideways_scroll_clips.iter().any(|viewport| {
                    rect_contains_with_tol(*viewport, *rect, 0.5)
                        && rect_contains_with_tol(*rect, *viewport, 0.5)
                });
                sideways_stack
                    .push(scrolls_sideways || sideways_stack.last().copied().unwrap_or(false));
            }
            Command::PopClip => {
                clip_stack.pop();
                sideways_stack.pop();
            }
            Command::Mask { x, y, mask, .. } => {
                mask_count += 1;
                if !notdef_sigs.is_empty()
                    && notdef_sigs.contains(&(
                        mask.width(),
                        mask.height(),
                        mask.coverage().to_vec(),
                    ))
                {
                    notdef_hits += 1;
                }

                let m_left = *x as f32;
                let m_top = *y as f32;
                let m_right = m_left + mask.width() as f32;
                let m_bottom = m_top + mask.height() as f32;

                let (bound_left, bound_top, bound_right, bound_bottom, clip_desc) = if let Some(
                    &clip,
                ) =
                    clip_stack.last()
                {
                    (
                            clip.x * scale,
                            clip.y * scale,
                            clip.right() * scale,
                            clip.bottom() * scale,
                            format!(
                                "clip_logical=({:.1},{:.1},{:.1}x{:.1}) clip_phys=({:.1},{:.1}..{:.1},{:.1})",
                                clip.x,
                                clip.y,
                                clip.width,
                                clip.height,
                                clip.x * scale,
                                clip.y * scale,
                                clip.right() * scale,
                                clip.bottom() * scale,
                            ),
                        )
                } else {
                    (
                        viewport_phys.x,
                        viewport_phys.y,
                        viewport_phys.right(),
                        viewport_phys.bottom(),
                        format!("viewport_phys=(0,0..{},{})", scene.width(), scene.height()),
                    )
                };

                let tol = CLIP_TOLERANCE_PX;
                let crosses_sides = !sideways_stack.last().copied().unwrap_or(false)
                    && (m_left < bound_left - tol || m_right > bound_right + tol);
                if (crosses_sides || m_top < bound_top - tol || m_bottom > bound_bottom + tol)
                    && escape_samples.len() < 8
                {
                    escape_samples.push(format!(
                        "cmd#{cmd_idx} mask_phys=({m_left:.1},{m_top:.1}..{m_right:.1},{m_bottom:.1}) outside {clip_desc}"
                    ));
                }
            }
            _ => {}
        }
    }

    if mask_count == 0 {
        failures.push(format!("[{context}] rendered 0 Command::Mask text glyphs"));
    }
    if notdef_hits > 0 {
        failures.push(format!(
            "[{context}] detected {notdef_hits} rendered .notdef tofu glyph mask(s)"
        ));
    }
    if !escape_samples.is_empty() {
        failures.push(format!(
            "[{context}] Command::Mask clip-containment violation(s) ({} shown):\n  {}",
            escape_samples.len(),
            escape_samples.join("\n  ")
        ));
    }
}

fn rect_contains_with_tol(outer: Rect, inner: Rect, tol: f32) -> bool {
    inner.x >= outer.x - tol
        && inner.y >= outer.y - tol
        && inner.right() <= outer.right() + tol
        && inner.bottom() <= outer.bottom() + tol
}

fn is_splitter(region: &HitRegion) -> bool {
    matches!(region.cursor, CursorIcon::ResizeEw | CursorIcon::ResizeNs)
}

fn verify_sibling_control_overlaps(
    regions: &[HitRegion],
    vm: &StudioViewModel,
    context: &str,
    failures: &mut Vec<String>,
) {
    let names = build_widget_name_map(vm);
    let container_ids = build_container_id_set(vm);

    // Filter out straddling splitters and explicit backdrop/panel containers.
    let candidates: Vec<&HitRegion> = regions
        .iter()
        .filter(|r| !is_splitter(r) && !container_ids.contains(&r.id) && !r.rect.is_empty())
        .collect();

    let mut overlaps: Vec<String> = Vec::new();
    for i in 0..candidates.len() {
        let a = candidates[i];
        let area_a = a.rect.area();
        for b in &candidates[(i + 1)..] {
            if a.layer != b.layer || a.id == b.id {
                continue;
            }
            let inter = a.rect.intersect(b.rect);
            if inter.is_empty() {
                continue;
            }
            let overlap_area = inter.width * inter.height;
            if overlap_area < OVERLAP_THRESHOLD_PX2 {
                continue;
            }
            let area_b = b.rect.area();
            // Exclude parent/container -> child nesting where one rect strictly contains the
            // other with area ratio > 3.0x.
            let a_contains_b = rect_contains_with_tol(a.rect, b.rect, 1.0)
                && area_b > 0.0
                && (area_a / area_b) > 3.0;
            let b_contains_a = rect_contains_with_tol(b.rect, a.rect, 1.0)
                && area_a > 0.0
                && (area_b / area_a) > 3.0;
            if a_contains_b || b_contains_a {
                continue;
            }

            overlaps.push(format!(
                "layer={:?} overlap={overlap_area:.1}px² A={} rect=({:.1},{:.1},{:.1}x{:.1}) B={} rect=({:.1},{:.1},{:.1}x{:.1})",
                a.layer,
                format_widget_id(a.id, &names),
                a.rect.x,
                a.rect.y,
                a.rect.width,
                a.rect.height,
                format_widget_id(b.id, &names),
                b.rect.x,
                b.rect.y,
                b.rect.width,
                b.rect.height,
            ));
        }
    }

    if !overlaps.is_empty() {
        let shown = overlaps.len().min(12);
        failures.push(format!(
            "[{context}] sibling leaf control overlap(s) ({} total, showing {shown}):\n  {}",
            overlaps.len(),
            overlaps[..shown].join("\n  ")
        ));
    }
}

#[test]
fn craft_gate_6_canonical_views_x_3_resolutions() {
    ensure_silent_audio_env();
    let tmp = TempDir::new("views");
    let proj_dir = tmp.child("ref_proj");
    let studio =
        Studio::create_reference(proj_dir.clone(), null_services()).expect("create reference");
    // Use `bundled_text = false` so the workbench loads OS CJK fonts via `TextEngine::new()`,
    // matching real desktop rendering and verifying zero CJK tofu across all 6 views.
    let mut ctrl = V2Controller::new(studio, None, false, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);

    let mut te = TextEngine::new();
    let mut notdef_cache: HashMap<u32, HashSet<(u32, u32, Vec<u8>)>> = HashMap::new();
    let mut failures: Vec<String> = Vec::new();
    let mut checked_pairs = 0usize;

    for view in CanonicalView::ALL {
        configure_view(&mut ctrl, view);
        for res in ResolutionSpec::ALL {
            let context = format!("{} @ {}", view.label(), res.label());
            let out = render_frame(ctrl.workbench_mut(), res);

            // View-specific sanity assertions so we prove each view actually rendered.
            match view {
                CanonicalView::ArrangeModularGraph => {
                    assert!(
                        ctrl.vm().open_device_graph_id.is_some(),
                        "[{context}] modular graph must remain open"
                    );
                }
                CanonicalView::ArrangePianoRollDock => {
                    assert!(
                        ctrl.workbench()
                            .hit_stack()
                            .get(piano_roll::ID_PR_GRID)
                            .is_some(),
                        "[{context}] docked PianoRoll must register ID_PR_GRID"
                    );
                }
                CanonicalView::MixerNight => {
                    assert_eq!(ctrl.vm().view_mode, ViewMode::Mix);
                }
                CanonicalView::PreferencesDay => {
                    assert!(matches!(
                        ctrl.workbench().active_dialog,
                        Some(ShellDialogSlot::Preferences { .. })
                    ));
                }
                _ => {}
            }

            let flat = out.frame.flatten(out.playhead_color);
            verify_scene_finite_and_non_empty(&flat, &context, &mut failures);

            let scale_bits = flat.scale().to_bits();
            let notdef_sigs = notdef_cache
                .entry(scale_bits)
                .or_insert_with(|| collect_notdef_signatures(&mut te, flat.scale()));

            verify_zero_missing_glyphs_for_vm(&mut te, ctrl.vm(), &context, &mut failures);
            verify_masks_clip_containment_and_notdef(
                &flat,
                notdef_sigs,
                &sideways_scroll_clips(ctrl.workbench().hit_stack()),
                &context,
                &mut failures,
            );
            verify_sibling_control_overlaps(
                ctrl.workbench().hit_stack().regions(),
                ctrl.vm(),
                &context,
                &mut failures,
            );

            eprintln!(
                "[ui_craft_gate] checked {context}: cmds={}, hit_regions={}",
                flat.commands().len(),
                ctrl.workbench().hit_stack().regions().len()
            );
            checked_pairs += 1;
        }
    }

    assert_eq!(checked_pairs, 18, "must verify all 6 views x 3 resolutions");
    assert!(
        failures.is_empty(),
        "UI Craft Gate detected {} defect(s):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

#[test]
fn craft_gate_all_7_themes_craft_closure() {
    ensure_silent_audio_env();
    let tmp = TempDir::new("all_themes");
    let proj_dir = tmp.child("ref_proj");
    let studio =
        Studio::create_reference(proj_dir.clone(), null_services()).expect("create reference");
    let mut ctrl = V2Controller::new(studio, None, false, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);

    let mut te = TextEngine::new();
    let mut notdef_cache: HashMap<u32, HashSet<(u32, u32, Vec<u8>)>> = HashMap::new();
    let mut failures: Vec<String> = Vec::new();

    #[derive(Clone, Copy)]
    enum ThemeTarget {
        Builtin(ThemeId),
        Curated(purloom_ui_core::CuratedThemeKind),
    }

    impl ThemeTarget {
        const ALL: [Self; 7] = [
            Self::Builtin(ThemeId::Day),
            Self::Builtin(ThemeId::Night),
            Self::Builtin(ThemeId::Meadow),
            Self::Builtin(ThemeId::Tide),
            Self::Curated(purloom_ui_core::CuratedThemeKind::AnodizedAluminum),
            Self::Curated(purloom_ui_core::CuratedThemeKind::LetterpressCotton),
            Self::Curated(purloom_ui_core::CuratedThemeKind::FrostGlass),
        ];

        fn label(self) -> &'static str {
            match self {
                Self::Builtin(t) => t.name(),
                Self::Curated(c) => c.title(),
            }
        }

        fn apply(self, wb: &mut V2Workbench) {
            match self {
                Self::Builtin(t) => {
                    wb.set_theme_pack(None);
                    wb.set_theme(t);
                }
                Self::Curated(c) => {
                    let pack = c.load();
                    wb.set_theme(pack.effective_theme_id());
                    wb.set_theme_pack(Some(pack));
                }
            }
        }
    }

    let resolutions = [
        ResolutionSpec::Logical {
            width: 1280,
            height: 800,
            scale: 1.0,
        },
        ResolutionSpec::Logical {
            width: 1920,
            height: 1080,
            scale: 1.0,
        },
        ResolutionSpec::Physical {
            phys_w: 2560,
            phys_h: 1440,
            scale: 1.5,
        },
    ];

    let mut checked = 0usize;
    for target in ThemeTarget::ALL {
        for view_kind in ["arrange", "settings_theme", "mix"] {
            {
                let wb = ctrl.workbench_mut();
                wb.workspace = purloom_ui_core::Workspace::default();
                wb.workspace.reduced_motion = true;
                wb.launcher_open = false;
                wb.clear_clap_crash_banner();
                wb.clear_notice();
                wb.close_dialog();
                wb.vm.open_device_graph_id = None;
                target.apply(wb);
                match view_kind {
                    "arrange" => {
                        wb.set_view_mode(ViewMode::Arrange);
                        wb.workspace.bottom_open = true;
                        wb.workspace.bottom_tab = BottomTab::Devices;
                    }
                    "settings_theme" => {
                        wb.set_view_mode(ViewMode::Arrange);
                        wb.open_preferences_tab(SettingsTab::Theme);
                    }
                    _ => {
                        wb.set_view_mode(ViewMode::Mix);
                    }
                }
            }
            for res in resolutions {
                let context = format!("{} / {view_kind} @ {}", target.label(), res.label());
                let out = render_frame(ctrl.workbench_mut(), res);
                let flat = out.frame.flatten(out.playhead_color);
                verify_scene_finite_and_non_empty(&flat, &context, &mut failures);

                let scale_bits = flat.scale().to_bits();
                let notdef_sigs = notdef_cache
                    .entry(scale_bits)
                    .or_insert_with(|| collect_notdef_signatures(&mut te, flat.scale()));
                verify_zero_missing_glyphs_for_vm(&mut te, ctrl.vm(), &context, &mut failures);
                verify_masks_clip_containment_and_notdef(
                    &flat,
                    notdef_sigs,
                    &sideways_scroll_clips(ctrl.workbench().hit_stack()),
                    &context,
                    &mut failures,
                );
                verify_sibling_control_overlaps(
                    ctrl.workbench().hit_stack().regions(),
                    ctrl.vm(),
                    &context,
                    &mut failures,
                );
                checked += 1;
            }
        }
    }

    assert_eq!(
        checked, 63,
        "7 themes x 3 views x 3 resolutions = 63 checks"
    );
    assert!(
        failures.is_empty(),
        "7-theme craft gate detected {} defect(s):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

// ============================================================================
// WCAG 2.1 Contrast Gate (4 Built-In Themes + External Anodized Aluminum JSON)
// ============================================================================

fn srgb_channel_to_linear(c: f32) -> f64 {
    let c = f64::from(c.clamp(0.0, 1.0));
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn wcag_relative_luminance(color: Color) -> f64 {
    0.2126 * srgb_channel_to_linear(color.r)
        + 0.7152 * srgb_channel_to_linear(color.g)
        + 0.0722 * srgb_channel_to_linear(color.b)
}

fn wcag_contrast_ratio(a: Color, b: Color) -> f64 {
    let la = wcag_relative_luminance(a);
    let lb = wcag_relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn verify_palette_contrast(name: &str, pal: &Palette, failures: &mut Vec<String>) {
    let surfaces = [
        ("sheet", pal.sheet),
        ("sheet_2", pal.sheet_2),
        ("canvas", pal.canvas),
        ("raised", pal.raised),
        ("footer_bg", pal.footer_bg),
    ];
    for (surf_name, surf_col) in surfaces {
        let ink_cr = wcag_contrast_ratio(pal.ink, surf_col);
        let sub_cr = wcag_contrast_ratio(pal.sub, surf_col);
        if ink_cr < 7.0 {
            failures.push(format!(
                "{name}: ink vs {surf_name} contrast {ink_cr:.2}:1 < 7.0 (AAA)"
            ));
        }
        if sub_cr < 4.5 {
            failures.push(format!(
                "{name}: sub vs {surf_name} contrast {sub_cr:.2}:1 < 4.5 (AA)"
            ));
        }
    }
    let ink_sheet = wcag_contrast_ratio(pal.ink, pal.sheet);
    let sub_sheet = wcag_contrast_ratio(pal.sub, pal.sheet);
    let ink_footer = wcag_contrast_ratio(pal.ink, pal.footer_bg);
    eprintln!(
        "[wcag_contrast] {name:<18} ink/sheet={ink_sheet:.2}:1 sub/sheet={sub_sheet:.2}:1 ink/footer={ink_footer:.2}:1"
    );
}

#[test]
fn craft_gate_wcag_contrast_all_4_builtin_themes() {
    let mut failures = Vec::new();

    for theme in ThemeId::ALL {
        verify_palette_contrast(theme.name(), theme.palette(), &mut failures);
    }

    let themes_dir = workspace_root()
        .join("crates")
        .join("purloom-app")
        .join("tests")
        .join("fixtures")
        .join("themes");
    for (label, filename) in [
        ("AnodizedAluminum", "anodized_aluminum.json"),
        ("LetterpressCotton", "letterpress_cotton.json"),
        ("FrostGlass", "frost_glass.json"),
    ] {
        let path = themes_dir.join(filename);
        let loaded = purloom_ui_core::ThemeManifest::load_from_path(&path)
            .unwrap_or_else(|e| panic!("failed to load {}: {e}", path.display()));
        verify_palette_contrast(label, &loaded.palette, &mut failures);
    }

    // Verify Tide sand-header text contrast >= 4.5:1 across all 16 ClipHue values.
    let tide_pal = ThemeId::Tide.palette();
    let tide_craft = purloom_ui_core::ThemeCraft::for_theme(ThemeId::Tide);
    let sand_base = tide_craft
        .clip_material
        .sand_tint
        .unwrap_or(Color::rgb(0xE6, 0xD4, 0xAE));
    let header_a = tide_craft.clip_material.header_opacity;
    for hue in purloom_ui_core::ClipHue::ALL {
        let blended = sand_base.mix(hue.color(ThemeId::Tide), 0.17);
        let fg = purloom_widgets::best_header_text_color(blended, tide_pal.canvas, header_a);
        let composited = tide_pal.canvas.mix(blended, header_a);
        let cr = wcag_contrast_ratio(fg, composited);
        if cr < 4.5 {
            failures.push(format!(
                "Tide sand-header contrast for {hue:?}: {cr:.2}:1 < 4.5 (AA)"
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "WCAG 2.1 contrast gate failed:\n  {}",
        failures.join("\n  ")
    );
}

#[test]
fn craft_gate_wave3_themepack_security_large_backdrop_and_tide_ocean_rendering() {
    use purloom_gfx::{
        rasterize, Bitmap, FrameScene, GpuContext, GpuRenderer, ImageFit, Scene,
        WgpuPowerPreference,
    };
    use purloom_ui_core::{
        AmbientClock, AmbientMode, ThemeManifest, ThemePack, ThemePackError, TransportMood,
    };

    // 1. ThemePack security & bounds enforcement
    assert!(matches!(
        ThemePack::from_json_str(r#"{"schema_version":99,"id":"x","name":"X"}"#),
        Err(ThemePackError::UnsupportedSchemaVersion(99))
    ));
    assert!(matches!(
        ThemeManifest::from_json_str(
            r#"{"schema_version":1,"id":"x","name":"X","craft_params":{"gloss_exponent":NaN}}"#
        ),
        Err(ThemePackError::Parse(_)) | Err(ThemePackError::NonFiniteFloat(_))
    ));
    assert!(matches!(
        ThemePack::from_json_str(
            r#"{"schema_version":1,"id":"x","name":"X","backdrop":{"kind":"image","path":"../escape.png"}}"#
        ),
        Err(ThemePackError::UnsafeImagePath(_))
    ));

    // Reject oversized file (>32 MiB) & oversized decoded pixel dimensions (>4096px)
    let tmp = std::env::temp_dir().join(format!("purloom-gate-w3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let big_png = tmp.join("too_wide.png");
    let mut ihdr = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    ihdr.extend(4097_u32.to_be_bytes());
    ihdr.extend(4097_u32.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    std::fs::write(&big_png, &ihdr).unwrap();
    let big_json = tmp.join("too_wide.json");
    std::fs::write(
        &big_json,
        r#"{"schema_version":1,"id":"big","name":"Big","backdrop":{"kind":"image","path":"too_wide.png"}}"#,
    )
    .unwrap();
    assert!(matches!(
        ThemeManifest::load_from_path(&big_json),
        Err(ThemePackError::Decode(_))
    ));
    let _ = std::fs::remove_dir_all(&tmp);

    // 2. AmbientClock holds backdrop_time_sec constant under Static / Recording / reduced_motion
    let tide_craft = purloom_ui_core::ThemeCraft::for_theme(ThemeId::Tide);
    let mut clock = AmbientClock::default();
    assert_eq!(
        clock.advance_with_mode(
            &tide_craft,
            AmbientMode::Static,
            0.016,
            120.0,
            TransportMood::Idle,
            false
        ),
        Some(0.0)
    );
    let t0 = clock.advance_with_mode(
        &tide_craft,
        AmbientMode::Calm,
        0.016,
        120.0,
        TransportMood::Recording,
        false,
    );
    let t1 = clock.advance_with_mode(
        &tide_craft,
        AmbientMode::Calm,
        0.016,
        120.0,
        TransportMood::Recording,
        false,
    );
    assert_eq!(t0, t1, "Recording must freeze backdrop_time_sec");
    let r0 = clock.advance_with_mode(
        &tide_craft,
        AmbientMode::Calm,
        0.016,
        120.0,
        TransportMood::Idle,
        true,
    );
    let r1 = clock.advance_with_mode(
        &tide_craft,
        AmbientMode::Calm,
        0.016,
        120.0,
        TransportMood::Idle,
        true,
    );
    assert_eq!(r0, r1, "reduced_motion must freeze backdrop_time_sec");

    // 3. Tide ocean + sand header + sea-glass body + >2048px custom image backdrop on GPU & CPU
    let tmp_ref = TempDir::new("w3_tide_ref");
    let studio = Studio::create_reference(tmp_ref.child("ref_proj"), null_services())
        .expect("create reference");
    let mut ctrl = V2Controller::new(studio, None, false, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);
    ctrl.workbench_mut().workspace.reduced_motion = true;
    ctrl.workbench_mut().set_theme(ThemeId::Tide);
    ctrl.workbench_mut().vm.visible_bars = 24;
    let out_tide = ctrl.workbench_mut().frame(1280, 720, 1.0, 1.0 / 60.0, &[]);
    let flat_tide = out_tide.frame.flatten(out_tide.playhead_color);
    assert!(
        flat_tide
            .commands()
            .iter()
            .any(|c| matches!(c, Command::ClipSandHeader { .. })),
        "Tide Arranger must emit Command::ClipSandHeader"
    );
    assert!(
        flat_tide
            .commands()
            .iter()
            .any(|c| matches!(c, Command::ClipSeaGlassBody { .. })),
        "Tide Arranger must emit Command::ClipSeaGlassBody"
    );
    let cpu_tide = rasterize(&flat_tide).expect("cpu tide frame");
    assert_ne!(
        cpu_tide.pixel(2, 2),
        cpu_tide.pixel(1276, 716),
        "Tide CPU ocean backdrop must show depth/caustic variation in desk margin"
    );
    let cpu_tl_a = cpu_tide
        .pixel(740, 210)
        .expect("cpu timeline ocean pixel A");
    let cpu_tl_b = cpu_tide
        .pixel(880, 290)
        .expect("cpu timeline ocean pixel B");
    for (label, px) in [("A(740,210)", cpu_tl_a), ("B(880,290)", cpu_tl_b)] {
        assert!(
            px[2] > px[0].saturating_add(25) && px[1] > px[0].saturating_add(15) && px[0] < 95,
            "Tide CPU open Arranger timeline {label} must reveal deep ocean teal, got {px:?}"
        );
    }
    assert_ne!(
        cpu_tl_a, cpu_tl_b,
        "Tide CPU open Arranger timeline must show ocean depth/caustic variation"
    );

    if let Ok(ctx) = GpuContext::new(WgpuPowerPreference::HighPerformance)
        .or_else(|_| GpuContext::new(WgpuPowerPreference::LowPower))
    {
        let mut gpu = GpuRenderer::new(std::sync::Arc::new(ctx));
        let (gpu_tide, _) = gpu
            .render_headless(
                &out_tide.frame,
                out_tide.theme_epoch,
                out_tide.playhead_color,
            )
            .expect("gpu tide frame");
        assert_ne!(
            gpu_tide.pixel(2, 2),
            gpu_tide.pixel(1276, 716),
            "Tide GPU ocean backdrop must show depth/caustic variation"
        );
        let gpu_tl_a = gpu_tide
            .pixel(740, 210)
            .expect("gpu timeline ocean pixel A");
        let gpu_tl_b = gpu_tide
            .pixel(880, 290)
            .expect("gpu timeline ocean pixel B");
        for (label, px) in [("A(740,210)", gpu_tl_a), ("B(880,290)", gpu_tl_b)] {
            assert!(
                px[2] > px[0].saturating_add(25) && px[1] > px[0].saturating_add(15) && px[0] < 95,
                "Tide GPU open Arranger timeline {label} must reveal deep ocean teal, got {px:?}"
            );
        }
        assert_ne!(
            gpu_tl_a, gpu_tl_b,
            "Tide GPU open Arranger timeline must show ocean depth/caustic variation"
        );

        let bmp = std::sync::Arc::new(
            Bitmap::new(2400, 1350, [0x38_u8, 0x38, 0x38, 0xFF].repeat(2400 * 1350))
                .expect("2400x1350 bmp"),
        );
        let mut img_scene = Scene::with_scale(320, 180, 1.0, Color::rgb(0x10, 0x10, 0x10));
        img_scene.push(Command::ImageStyled {
            rect: purloom_gfx::Rect::new(0.0, 0.0, 320.0, 180.0),
            image: bmp,
            fit: ImageFit::Cover,
            radii: [0.0; 4],
            tint: Color::rgb(0xFF, 0xFF, 0xFF),
        });
        let (gpu_big, _) = gpu
            .render_headless(
                &FrameScene::new(img_scene),
                99,
                Color::rgb(0xFF, 0xFF, 0xFF),
            )
            .expect("gpu >2048px backdrop");
        assert_eq!(gpu_big.pixel(100, 90), Some([0x38, 0x38, 0x38, 0xFF]));
    }
}

#[test]
fn craft_gate_dark_themepack_matches_builtin_night_polarity() {
    let tmp = TempDir::new("w3_dark_pack_polarity");
    let studio =
        Studio::create_reference(tmp.child("ref_proj"), null_services()).expect("create reference");
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);

    // 1. Render built-in Night frame (CPU raster).
    ctrl.workbench_mut().workspace.reduced_motion = true;
    ctrl.workbench_mut().set_theme(ThemeId::Night);
    let out_night = ctrl.workbench_mut().frame(1280, 720, 1.0, 1.0 / 60.0, &[]);
    let flat_night = out_night.frame.flatten(out_night.playhead_color);
    let img_night = purloom_gfx::rasterize(&flat_night).expect("rasterize builtin Night");

    // 2. Reset back to Day, then import a Night-based ThemePack via V2Action::ImportCustomTheme.
    ctrl.workbench_mut().set_theme(ThemeId::Day);
    assert_eq!(ctrl.workbench().workspace.theme, ThemeId::Day);

    let pack_path = tmp.child("dark_night_pack.json");
    std::fs::write(
        &pack_path,
        r#"{
  "schema_version": 1,
  "id": "dark_night",
  "name": "Night",
  "base_preset": "Night",
  "backdrop": {
    "kind": "shader",
    "shader": "night_moonlit"
  }
}"#,
    )
    .expect("write dark_night_pack.json");

    ctrl.dispatch_actions(&[V2Action::ImportCustomTheme {
        path: Some(pack_path),
    }]);
    assert!(
        ctrl.notices()
            .iter()
            .any(|n| n.contains("Imported custom theme: Night")),
        "expected ImportCustomTheme notice"
    );
    ctrl.workbench_mut().clear_notice();
    assert_eq!(ctrl.workbench().workspace.theme, ThemeId::Night);
    assert!(ctrl.workbench().workspace.theme.is_dark());

    let out_pack = ctrl.workbench_mut().frame(1280, 720, 1.0, 1.0 / 60.0, &[]);
    let flat_pack = out_pack.frame.flatten(out_pack.playhead_color);
    let img_pack = purloom_gfx::rasterize(&flat_pack).expect("rasterize Night ThemePack");

    // Minimal Night ThemePack (default craft_params) matches built-in Night within warmth clamp (<= 2 RGB).
    let mut max_diff = 0_u8;
    for y in 0..720 {
        for x in 0..1280 {
            let a = img_night.pixel(x, y).unwrap();
            let b = img_pack.pixel(x, y).unwrap();
            for c in 0..4 {
                max_diff = max_diff.max(a[c].abs_diff(b[c]));
            }
        }
    }
    assert!(
        max_diff <= 2,
        "Night-based ThemePack must match built-in Night polarity (got max_diff={max_diff}, would be ~221 on Day fallback)"
    );

    // With Night's exact craft_params.warmth (-0.20), it matches built-in Night pixel-for-pixel.
    let exact_pack_path = tmp.child("dark_night_exact.json");
    std::fs::write(
        &exact_pack_path,
        r#"{
  "schema_version": 1,
  "id": "dark_night_exact",
  "name": "Night",
  "base_preset": "Night",
  "craft_params": { "warmth": -0.20 },
  "backdrop": {
    "kind": "shader",
    "shader": "night_moonlit"
  }
}"#,
    )
    .expect("write dark_night_exact.json");
    ctrl.dispatch_actions(&[V2Action::ImportCustomTheme {
        path: Some(exact_pack_path),
    }]);
    ctrl.workbench_mut().clear_notice();
    let out_exact = ctrl.workbench_mut().frame(1280, 720, 1.0, 1.0 / 60.0, &[]);
    let flat_exact = out_exact.frame.flatten(out_exact.playhead_color);
    let img_exact = purloom_gfx::rasterize(&flat_exact).expect("rasterize exact Night ThemePack");
    assert_eq!(
        img_night.encode_png().expect("encode night png"),
        img_exact.encode_png().expect("encode exact png"),
        "Night-based ThemePack with Night warmth must match built-in Night pixel-for-pixel"
    );

    // 3. Loading frost_glass.json afterwards restores light polarity.
    let frost_path = workspace_root()
        .join("crates")
        .join("purloom-app")
        .join("tests")
        .join("fixtures")
        .join("themes")
        .join("frost_glass.json");
    ctrl.dispatch_actions(&[V2Action::ImportCustomTheme {
        path: Some(frost_path),
    }]);
    assert_eq!(ctrl.workbench().workspace.theme, ThemeId::Day);
    assert!(!ctrl.workbench().workspace.theme.is_dark());
}

#[test]
fn craft_gate_minimal_tide_themepack_preserves_ocean_clips_and_topbar_contrast() {
    let tmp = TempDir::new("w3_tide_min_pack");
    let studio =
        Studio::create_reference(tmp.child("ref_proj"), null_services()).expect("create reference");
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);

    ctrl.workbench_mut().workspace.reduced_motion = true;
    ctrl.workbench_mut().set_theme(ThemeId::Tide);
    let out_tide = ctrl.workbench_mut().frame(1280, 720, 1.0, 1.0 / 60.0, &[]);
    let flat_tide = out_tide.frame.flatten(out_tide.playhead_color);
    let img_tide = purloom_gfx::rasterize(&flat_tide).expect("rasterize builtin Tide");

    ctrl.workbench_mut().set_theme(ThemeId::Day);
    let pack_path = tmp.child("tide_min.json");
    std::fs::write(
        &pack_path,
        r#"{
  "schema_version": 1,
  "id": "tide_min",
  "name": "Tide",
  "base_preset": "Tide"
}"#,
    )
    .expect("write tide_min.json");

    ctrl.dispatch_actions(&[V2Action::ImportCustomTheme {
        path: Some(pack_path),
    }]);
    ctrl.workbench_mut().clear_notice();
    assert_eq!(ctrl.workbench().workspace.theme, ThemeId::Tide);
    assert!(!ctrl.workbench().workspace.theme.is_dark());

    let out_pack = ctrl.workbench_mut().frame(1280, 720, 1.0, 1.0 / 60.0, &[]);
    let flat_pack = out_pack.frame.flatten(out_pack.playhead_color);
    assert!(
        flat_pack
            .commands()
            .iter()
            .any(|c| matches!(c, Command::ClipSandHeader { .. })),
        "minimal Tide ThemePack must inherit SandGrain clip header"
    );
    assert!(
        flat_pack
            .commands()
            .iter()
            .any(|c| matches!(c, Command::ClipSeaGlassBody { .. })),
        "minimal Tide ThemePack must inherit SeaGlass clip body"
    );

    let img_pack = purloom_gfx::rasterize(&flat_pack).expect("rasterize minimal Tide ThemePack");
    assert_ne!(
        img_pack.pixel(2, 2),
        img_pack.pixel(1276, 716),
        "minimal Tide ThemePack must preserve TideOcean desk depth/caustic variation"
    );
    assert_eq!(
        img_tide.encode_png().expect("encode builtin Tide png"),
        img_pack.encode_png().expect("encode minimal Tide png"),
        "minimal Tide ThemePack must match built-in Tide pixel-for-pixel"
    );

    // Measure actual rendered topbar contrast on the frosted pal.sheet backing (Purloom label region).
    let bg_px = img_pack.pixel(50, 14).expect("topbar backing pixel");
    let bg = Color::rgb(bg_px[0], bg_px[1], bg_px[2]);
    let mut best_cr = 0.0_f64;
    for y in 14..38 {
        for x in 54..130 {
            let p = img_pack.pixel(x, y).expect("topbar text pixel");
            let fg = Color::rgb(p[0], p[1], p[2]);
            best_cr = best_cr.max(wcag_contrast_ratio(fg, bg));
        }
    }
    assert!(
        best_cr >= 7.0,
        "minimal Tide ThemePack topbar text contrast {best_cr:.2}:1 < 7.0:1 (AAA)"
    );
}

// ============================================================================
// Repo Hygiene Gate (Zero Slop / Dead Stubs)
// ============================================================================

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read directory {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[test]
fn craft_gate_v5_actions_menu_selection_bar_card_settings_and_2d_containers() {
    ensure_silent_audio_env();
    let tmp = TempDir::new("v5_craft");
    let studio =
        Studio::create_reference(tmp.child("ref_proj"), null_services()).expect("create reference");
    let mut ctrl = V2Controller::new(studio, None, false, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);

    let mut te = TextEngine::new();
    let mut notdef_cache: HashMap<u32, HashSet<(u32, u32, Vec<u8>)>> = HashMap::new();
    let mut failures: Vec<String> = Vec::new();

    let res_1920 = ResolutionSpec::Logical {
        width: 1920,
        height: 1080,
        scale: 1.0,
    };
    let res_1280 = ResolutionSpec::Logical {
        width: 1280,
        height: 720,
        scale: 1.0,
    };
    let res_960 = ResolutionSpec::Logical {
        width: 960,
        height: 600,
        scale: 1.0,
    };

    let mut check = |ctrl: &mut V2Controller, res: ResolutionSpec, ctx: &str| {
        let out = render_frame(ctrl.workbench_mut(), res);
        let flat = out.frame.flatten(out.playhead_color);
        verify_scene_finite_and_non_empty(&flat, ctx, &mut failures);
        let scale_bits = flat.scale().to_bits();
        let notdef_sigs = notdef_cache
            .entry(scale_bits)
            .or_insert_with(|| collect_notdef_signatures(&mut te, flat.scale()));
        verify_zero_missing_glyphs_for_vm(&mut te, ctrl.vm(), ctx, &mut failures);
        verify_masks_clip_containment_and_notdef(
            &flat,
            notdef_sigs,
            &sideways_scroll_clips(ctrl.workbench().hit_stack()),
            ctx,
            &mut failures,
        );
        verify_sibling_control_overlaps(
            ctrl.workbench().hit_stack().regions(),
            ctrl.vm(),
            ctx,
            &mut failures,
        );
    };

    ctrl.workbench_mut().set_theme(ThemeId::Day);
    ctrl.workbench_mut().vm.view_mode = ViewMode::Arrange;
    for zone in [
        actions_menu::ActionsMenuZone::Transport,
        actions_menu::ActionsMenuZone::Arrange,
    ] {
        ctrl.workbench_mut().actions_menu_open = true;
        ctrl.workbench_mut().actions_menu_zone = zone;
        for res in [res_1920, res_1280] {
            check(
                &mut ctrl,
                res,
                &format!("V6 ActionsMenu {zone:?} @ {}", res.label()),
            );
            assert!(
                ctrl.workbench()
                    .hit_stack()
                    .get(actions_menu::ID_ACTIONS_MENU_BG)
                    .is_some(),
                "Actions popover backdrop must register hit region"
            );
        }
    }

    ctrl.workbench_mut().actions_menu_open = false;
    let clip = ctrl
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Midi)
        .cloned()
        .expect("reference project has a MIDI clip");
    ctrl.dispatch_actions(&[
        V2Action::SelectTrack(clip.track_id),
        V2Action::SelectClip(clip.id),
    ]);
    check(
        &mut ctrl,
        res_1920,
        "V6 SelectionBar Clip Inline @ 1920x1080",
    );
    let sel_customize = ctrl
        .workbench()
        .hit_stack()
        .get(selection_bar::ID_SELBAR_CUSTOMIZE)
        .expect("inline clip selection bar must expose customize pin button")
        .rect;
    for reg in ctrl.workbench().hit_stack().regions() {
        if reg.rect.height >= 44.0 && reg.rect.y > sel_customize.bottom() + 4.0 {
            assert!(
                !sel_customize.intersects(reg.rect),
                "inline selection bar must never occlude arranger lanes"
            );
        }
    }

    let first_tid = ctrl.vm().tracks.first().map_or(1, |t| t.id);
    ctrl.workbench_mut().arranger_range = Some((first_tid, 0.0, 3840.0));
    for res in [res_1920, res_1280] {
        check(
            &mut ctrl,
            res,
            &format!("V5 SelectionBar Range @ {}", res.label()),
        );
        assert!(
            ctrl.workbench()
                .hit_stack()
                .get(selection_bar::ID_SELBAR_LOOP_RANGE)
                .is_some(),
            "Range selection bar must expose Loop Range button"
        );
    }
    ctrl.workbench_mut().arranger_range = None;

    ctrl.workbench_mut().set_theme(ThemeId::Night);
    ctrl.workbench_mut().workspace.bottom_open = true;
    ctrl.workbench_mut().workspace.bottom_tab = BottomTab::Devices;
    ctrl.workbench_mut().workspace.bottom_height = 412.0;
    check(&mut ctrl, res_1920, "V6 Parallel Lane @ 1920x1080");
    assert!(
        ctrl.workbench()
            .hit_stack()
            .get(device_dock::ID_DOCK_ADD_PARALLEL_LANE)
            .is_some(),
        "2-lane dock without container must expose parallel route insert button"
    );
    ctrl.workbench_mut().workspace.bottom_height = 264.0;
    ctrl.workbench_mut().set_theme(ThemeId::Day);

    // 3. All 5 mini-card Settings tabs at 1920x1080 and 960x600
    for tab in [
        SettingsTab::General,
        SettingsTab::Audio,
        SettingsTab::Shortcuts,
        SettingsTab::Theme,
        SettingsTab::Extensions,
    ] {
        ctrl.workbench_mut().open_preferences_tab(tab);
        for res in [res_1920, res_960] {
            check(
                &mut ctrl,
                res,
                &format!("V5 CardSettings {tab:?} @ {}", res.label()),
            );
        }
    }
    ctrl.workbench_mut().active_dialog = None;

    // 4. Expandable 2D Device Container in Device Dock
    let tid = ctrl.vm().selected_track_id;
    ctrl.dispatch_actions(&[V2Action::AddDevice {
        track_id: tid,
        kind: "purloom.fx-layer".to_owned(),
    }]);
    let cid = ctrl.vm().selected_device_id;
    ctrl.dispatch_actions(&[
        V2Action::AppendContainerSerialStage {
            owner_id: cid,
            layer_index: 0,
            module_kind: "purloom.peq".to_owned(),
        },
        V2Action::AddContainerParallelLayer {
            owner_id: cid,
            module_kind: "purloom.chorus".to_owned(),
        },
    ]);
    let _ = ctrl.poll_and_sync(0.0);
    ctrl.workbench_mut().set_theme(ThemeId::Night);
    ctrl.workbench_mut().workspace.bottom_open = true;
    ctrl.workbench_mut().workspace.bottom_tab = BottomTab::Devices;
    for dock_h in [264.0, 412.0] {
        ctrl.workbench_mut().workspace.bottom_height = dock_h;
        check(
            &mut ctrl,
            res_1920,
            &format!("V6 2D DeviceContainer h={dock_h} @ 1920x1080"),
        );
        assert!(
            ctrl.workbench()
                .hit_stack()
                .get(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(cid))
                .is_some(),
            "2D container card must expose add-layer button"
        );
    }
    ctrl.workbench_mut().workspace.bottom_height = 264.0;

    // 5. Piano Roll + Selected-Note Quick-Edit Bar
    if let Some(mc) = ctrl
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Midi)
        .cloned()
    {
        ctrl.dispatch_actions(&[
            V2Action::SelectTrack(mc.track_id),
            V2Action::SelectClip(mc.id),
        ]);
        let _ = ctrl.poll_and_sync(0.0);
    }
    ctrl.workbench_mut().set_theme(ThemeId::Day);
    ctrl.workbench_mut().vm.view_mode = ViewMode::Edit;
    for note in ctrl.workbench_mut().vm.midi_notes.iter_mut().take(4) {
        note.selected = true;
    }
    for res in [res_1920, res_1280] {
        check(
            &mut ctrl,
            res,
            &format!("V5 PianoRoll NoteSelBar @ {}", res.label()),
        );
        assert!(
            ctrl.workbench()
                .hit_stack()
                .get(piano_roll::ID_PR_SELBAR_QUANTIZE)
                .is_some(),
            "Piano Roll selection bar must expose Quantize button"
        );
        assert!(
            ctrl.workbench()
                .hit_stack()
                .get(piano_roll::ID_PR_SELBAR_LEGATO)
                .is_some(),
            "Piano Roll selection bar must expose Legato button"
        );
    }

    assert!(
        failures.is_empty(),
        "V5 Craft Gate detected {} defect(s):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

#[test]
fn craft_gate_repo_hygiene_zero_slop_stubs() {
    let crates_dir = workspace_root().join("crates");
    let self_file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("ui_craft_gate.rs");

    let mut rs_files = Vec::new();
    collect_rs_files(&crates_dir, &mut rs_files);
    rs_files.sort();
    assert!(
        !rs_files.is_empty(),
        "expected .rs files under {}",
        crates_dir.display()
    );

    let forbidden: [(&str, String); 3] = [
        ("Quiet Hours", format!("{}{}", "Quiet ", "Hours")),
        ("fn showcase(", format!("{}{}", "fn show", "case(")),
        ("// WIRE(", format!("{}{}", "// WI", "RE(")),
    ];

    let mut hits: Vec<String> = Vec::new();
    let mut scanned = 0usize;

    for path in &rs_files {
        if path == &self_file {
            continue;
        }
        scanned += 1;
        let content = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        for (line_idx, line) in content.lines().enumerate() {
            for (label, needle) in &forbidden {
                if line.contains(needle.as_str()) {
                    hits.push(format!(
                        "{}:{} contains `{label}`: {}",
                        path.display(),
                        line_idx + 1,
                        line.trim()
                    ));
                }
            }
        }
    }

    eprintln!("[repo_hygiene] scanned {scanned} .rs files under crates/ (0 slop stubs)");
    assert!(
        hits.is_empty(),
        "Repository hygiene gate found {} forbidden stub/slop occurrence(s):\n  {}",
        hits.len(),
        hits.join("\n  ")
    );
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

enum WordEnd {
    Any,
    Boundary,
    UpperCase,
}

struct WordingRule {
    template: &'static str,
    separators: &'static [&'static str],
    ignore_case: bool,
    word_start: bool,
    end: WordEnd,
}

impl WordingRule {
    fn needles(&self) -> Vec<String> {
        let bare = self.template.replace('|', "");
        self.separators
            .iter()
            .map(|separator| bare.replace('~', separator))
            .collect()
    }
}

const fn rule(
    template: &'static str,
    separators: &'static [&'static str],
    ignore_case: bool,
    word_start: bool,
    end: WordEnd,
) -> WordingRule {
    WordingRule {
        template,
        separators,
        ignore_case,
        word_start,
        end,
    }
}

const NO_SEPARATOR: &[&str] = &[""];
const ANY_SEPARATOR: &[&str] = &["", " ", "_", "-"];
const SPACE_OR_HYPHEN: &[&str] = &[" ", "-"];

const WORDING_RULES: &[WordingRule] = &[
    rule("bit|wig", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("able|ton", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("rea|per", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("cu|base", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("nu|endo", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("mas|chine", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("kon|takt", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("cake|walk", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("reno|ise", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("stu|dio one", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("fl~stu|dio", ANY_SEPARATOR, true, false, WordEnd::Any),
    rule("pro~to|ols", ANY_SEPARATOR, true, false, WordEnd::Any),
    rule("garage~ba|nd", ANY_SEPARATOR, true, false, WordEnd::Any),
    rule("lo|gic~pro", ANY_SEPARATOR, true, false, WordEnd::Boundary),
    rule("fl~sty|le", SPACE_OR_HYPHEN, true, true, WordEnd::Any),
    rule("fl~insp|ired", SPACE_OR_HYPHEN, true, true, WordEnd::Any),
    rule("Mix|bus", NO_SEPARATOR, false, true, WordEnd::Boundary),
    rule("DX|7", NO_SEPARATOR, false, true, WordEnd::Boundary),
    rule("DX~sty|le", SPACE_OR_HYPHEN, false, true, WordEnd::Boundary),
    rule("DX~li|ke", SPACE_OR_HYPHEN, false, true, WordEnd::Boundary),
    rule("Ser|um", NO_SEPARATOR, false, true, WordEnd::Boundary),
    rule("Di|a", NO_SEPARATOR, false, true, WordEnd::Boundary),
    rule("Di|a", NO_SEPARATOR, false, true, WordEnd::UpperCase),
    rule("di|a", NO_SEPARATOR, false, true, WordEnd::UpperCase),
    rule("di|a_hint", NO_SEPARATOR, false, true, WordEnd::Any),
    rule("_di|a_hint", NO_SEPARATOR, false, false, WordEnd::Any),
    rule("be|am", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("ar|c~ben|to", ANY_SEPARATOR, true, false, WordEnd::Any),
    rule("ar|c~set|tings", ANY_SEPARATOR, true, false, WordEnd::Any),
    rule("ar|c~sty|le", SPACE_OR_HYPHEN, true, false, WordEnd::Any),
    rule("ar|c 风格", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("ar|c 式", NO_SEPARATOR, true, false, WordEnd::Any),
    rule("ar|c 设置页", NO_SEPARATOR, true, false, WordEnd::Any),
];

fn comparison_wording_hit(line: &str) -> Option<String> {
    let folded = line.to_ascii_lowercase().replace("crossbeam", "");
    for rule in WORDING_RULES {
        let text = if rule.ignore_case {
            folded.as_str()
        } else {
            line
        };
        for needle in rule.needles() {
            for (at, _) in text.match_indices(needle.as_str()) {
                let bytes = text.as_bytes();
                let before = at.checked_sub(1).map(|index| bytes[index]);
                let after = bytes.get(at + needle.len()).copied();
                let start_ok = !rule.word_start || !before.is_some_and(is_word_byte);
                let end_ok = match rule.end {
                    WordEnd::Any => true,
                    WordEnd::Boundary => !after.is_some_and(is_word_byte),
                    WordEnd::UpperCase => after.is_some_and(|byte| byte.is_ascii_uppercase()),
                };
                if start_ok && end_ok {
                    return Some(needle);
                }
            }
        }
    }
    None
}

#[test]
fn craft_gate_wording_rules_catch_the_old_identifier_spellings_and_spare_look_alikes() {
    let old = concat!("di", "a_hint");
    let hits = [
        (format!("fn {old}() {{}}"), old.to_owned()),
        (format!("self.{old}"), old.to_owned()),
        (old.to_owned(), old.to_owned()),
        (format!("{old}s"), old.to_owned()),
        (format!("// {old} was renamed"), old.to_owned()),
        (format!("fn paint_{old}()"), format!("_{old}")),
        (format!("x_{old}"), format!("_{old}")),
    ];
    for (line, needle) in &hits {
        assert_eq!(
            comparison_wording_hit(line).as_deref(),
            Some(needle.as_str()),
            "{line}"
        );
    }

    let spared = [
        format!("me{old}"),
        format!("stu{old}"),
        format!("// me{old} is a different word"),
        concat!("di", "al_hint").to_owned(),
        concat!("di", "agram_hint").to_owned(),
        concat!("di", "a_hin").to_owned(),
        concat!("di", "a hint").to_owned(),
        concat!("hint_", "dia").to_owned(),
        "crossbeam_hint".to_owned(),
    ];
    for line in &spared {
        assert_eq!(comparison_wording_hit(line), None, "{line}");
    }
}

#[test]
fn craft_gate_repo_hygiene_zero_comparison_wording() {
    let root = workspace_root();
    let mut files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut files);
    files.sort();
    files.push(root.join("docs").join("tasks").join("board.md"));

    let guard_files: Vec<PathBuf> = [
        "crates/purloom-mcp/src/cleanroom.rs",
        "crates/purloom-app/tests/e2e_r2_support/mod.rs",
        "crates/purloom-app/tests/app_cases/e2e_r2_governance.rs",
        "crates/purloom-app/tests/app_cases/playback_r2_cli.rs",
    ]
    .iter()
    .map(|relative| root.join(relative))
    .collect();

    let mut hits: Vec<String> = Vec::new();
    for path in &files {
        let guard = guard_files.contains(path);
        let content = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        for (line_idx, line) in content.lines().enumerate() {
            if guard && !line.trim_start().starts_with("//") {
                continue;
            }
            if let Some(found) = comparison_wording_hit(line) {
                hits.push(format!(
                    "{}:{} names `{found}`: {}",
                    path.display(),
                    line_idx + 1,
                    line.trim()
                ));
            }
        }
    }

    eprintln!(
        "[repo_hygiene] scanned {} files for comparison wording ({} hits)",
        files.len(),
        hits.len()
    );
    assert!(
        hits.is_empty(),
        "Repository hygiene gate found {} line(s) that name another product:\n  {}",
        hits.len(),
        hits.join("\n  ")
    );
}

fn forbidden_comment_marker(line: &str) -> Option<&'static str> {
    let trimmed = line.trim_start();
    let comment = if let Some((_, rest)) = line.split_once("//") {
        rest
    } else if trimmed.starts_with("/*") || trimmed.starts_with('*') {
        trimmed
    } else {
        return None;
    };

    let bytes = comment.as_bytes();
    for tag in ["TODO", "FIXME"] {
        for (at, _) in comment.match_indices(tag) {
            let before = at.checked_sub(1).map(|i| bytes[i]);
            let after = bytes.get(at + tag.len()).copied();
            if !before.is_some_and(is_word_byte) && !after.is_some_and(is_word_byte) {
                return Some(tag);
            }
        }
    }

    let lower = comment.to_ascii_lowercase();
    ["temporary workaround", "do not remove"]
        .into_iter()
        .find(|&phrase| lower.contains(phrase))
}

#[test]
fn craft_gate_forbidden_comment_rules_catch_violations_and_spare_code() {
    let bad_todo = concat!("// ", "TO", "DO: clean up");
    let bad_fixme = concat!("let x = 1; // ", "FIX", "ME later");
    let bad_temp = concat!("// ", "temporary ", "workaround for driver");
    let bad_keep = concat!("// ", "Do Not ", "Remove this line");
    assert_eq!(forbidden_comment_marker(bad_todo), Some("TODO"));
    assert_eq!(forbidden_comment_marker(bad_fixme), Some("FIXME"));
    assert_eq!(
        forbidden_comment_marker(bad_temp),
        Some("temporary workaround")
    );
    assert_eq!(forbidden_comment_marker(bad_keep), Some("do not remove"));

    assert_eq!(forbidden_comment_marker("let todo_count = 1;"), None);
    assert_eq!(
        forbidden_comment_marker("// SAFETY: pointer is valid and aligned"),
        None
    );
}

#[test]
fn craft_gate_repo_hygiene_zero_forbidden_comments() {
    let crates_dir = workspace_root().join("crates");
    let self_file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("ui_craft_gate.rs");

    let mut rs_files = Vec::new();
    collect_rs_files(&crates_dir, &mut rs_files);
    rs_files.sort();

    let mut hits = Vec::new();
    for path in &rs_files {
        if path == &self_file {
            continue;
        }
        let content = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        for (line_idx, line) in content.lines().enumerate() {
            if let Some(marker) = forbidden_comment_marker(line) {
                hits.push(format!(
                    "{}:{} contains forbidden comment marker `{marker}`: {}",
                    path.display(),
                    line_idx + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "Repository hygiene gate found {} forbidden comment marker(s):\n  {}",
        hits.len(),
        hits.join("\n  ")
    );
}

fn collect_matching_files(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_matching_files(&path, exts, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if exts.iter().any(|wanted| ext.eq_ignore_ascii_case(wanted)) {
                out.push(path);
            }
        }
    }
}

#[test]
fn craft_gate_repo_hygiene_zero_figma_secrets_and_nested_agent_rules() {
    let root = workspace_root();
    let self_file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("ui_craft_gate.rs");

    let mut files = Vec::new();
    collect_matching_files(&root.join("crates"), &["rs"], &mut files);
    collect_matching_files(&root.join("docs"), &["md"], &mut files);
    files.sort();

    let secret_needles = [
        concat!("figma.com/", "file/"),
        concat!("figma.com/", "design/"),
        concat!("file", "Key="),
    ];

    let mut secret_hits = Vec::new();
    let mut nested_agent_hits = Vec::new();
    for path in &files {
        if path == &self_file {
            continue;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.eq_ignore_ascii_case("AGENTS.md") || name.eq_ignore_ascii_case("CLAUDE.md") {
                nested_agent_hits.push(path.display().to_string());
            }
        }
        let content = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        for (line_idx, line) in content.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            for needle in &secret_needles {
                if lower.contains(&needle.to_ascii_lowercase()) {
                    secret_hits.push(format!(
                        "{}:{} contains secret marker `{needle}`",
                        path.display(),
                        line_idx + 1
                    ));
                }
            }
        }
    }

    assert!(
        secret_hits.is_empty(),
        "Repository hygiene gate found {} Figma secret link(s):\n  {}",
        secret_hits.len(),
        secret_hits.join("\n  ")
    );
    assert!(
        nested_agent_hits.is_empty(),
        "Repository hygiene gate found {} nested AGENTS.md/CLAUDE.md file(s) outside repo root:\n  {}",
        nested_agent_hits.len(),
        nested_agent_hits.join("\n  ")
    );
}

#[test]
fn craft_gate_repo_hygiene_workspace_lints_and_d25_mute_defaults() {
    let root = workspace_root();

    let root_toml = fs::read_to_string(root.join("Cargo.toml")).expect("read root Cargo.toml");
    assert!(
        root_toml.contains("undocumented_unsafe_blocks = \"deny\""),
        "root Cargo.toml must deny clippy::undocumented_unsafe_blocks"
    );
    assert!(
        root_toml.contains("todo = \"deny\""),
        "root Cargo.toml must deny clippy::todo"
    );

    let mut crate_tomls = Vec::new();
    for entry in fs::read_dir(root.join("crates"))
        .expect("read crates/")
        .flatten()
    {
        let manifest = entry.path().join("Cargo.toml");
        if manifest.is_file() {
            crate_tomls.push(manifest);
        }
    }
    crate_tomls.sort();
    assert!(!crate_tomls.is_empty(), "expected workspace crates");
    for manifest in &crate_tomls {
        let text = fs::read_to_string(manifest)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", manifest.display()));
        assert!(
            text.contains("[lints]") && text.contains("workspace = true"),
            "{} must inherit workspace lints via `[lints] workspace = true`",
            manifest.display()
        );
    }

    for rel in [
        ".cargo/config.toml",
        "scripts/gate.sh",
        ".github/workflows/ci.yml",
        ".github/workflows/macos.yml",
    ] {
        let text = fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
        assert!(
            text.contains("PURLOOM_AUDIO") && text.contains("null"),
            "{rel} must enforce D25 mute default PURLOOM_AUDIO=null"
        );
    }
}
