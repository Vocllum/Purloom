use purloom_core::{
    Addr, Command, Device, DeviceId, End, ModuleKind, ParamKey, SurfaceControlDef, SurfaceDef,
    SurfaceWidgetKind as CoreSurfaceWidgetKind, Target, TrackId,
};
use purloom_gfx::{Color, Rect};
use purloom_ui::layout::inset;
use purloom_ui::theme::{SPACE_1, TEXT_12, TRACK_MASTER};
use purloom_ui::views::{
    AutoInsertKind, AutoLatch, CellSpan, CompileStateView, ControlPhase, DeviceAction,
    DeviceCardView, DeviceChooserEntry, DeviceGraphAction, DeviceKey, DeviceKindView, DeviceMode,
    DeviceRackAction, DeviceRackView, ExposeTrayItem, GraphAction, GraphCompileSummaryView,
    GraphNodeKind, GraphView, LatencyView, ModAction, ModRate, ModRingView, ModRouteKey,
    ModRouteRef, ModScope, ModSourceKey, ModSourceSlot, ModulatorShape, NodeKey, NodeKind,
    NodeView, ParamControlView, ParamKeyView, PeekTarget, PortDir, PortRef, PortView, RateView,
    RevChip, ShellLayout, SuiteCrumb, SurfaceAction, SurfaceCellKey, SurfaceDesignerView,
    SurfaceSlot, SurfaceTelemetry, SurfaceWidgetKind, TelemetrySlot, Tone, VoiceAggregation,
    WidthClass, WireKey, WireView,
};
use purloom_ui::{Align, Ui, WidgetId};

use super::editors::DeviceDock;
use super::shell::WorkbenchPaneHost;
use crate::studio::{
    AutoWeaveSurface, CommitTiming, GraphCompileSummary, ModTelemetryBank, Studio,
};
use crate::workbench::graph::GraphModel;
use crate::workbench::names::display_text;
use crate::workbench::{devices, Workbench};

const MOD_TELEMETRY_SLOT_TAG: u64 = 0x4D4F_4400_0000_0000;
const MOD_TELEMETRY_SLOT_MASK: u64 = 0xFFFF_FF00_0000_0000;

pub(super) fn mod_telemetry_slot_id(wire_id: u64) -> u64 {
    MOD_TELEMETRY_SLOT_TAG | (wire_id & !MOD_TELEMETRY_SLOT_MASK)
}
fn to_ui_widget_kind(kind: CoreSurfaceWidgetKind) -> SurfaceWidgetKind {
    match kind {
        CoreSurfaceWidgetKind::Knob => SurfaceWidgetKind::Knob,
        CoreSurfaceWidgetKind::BipolarKnob => SurfaceWidgetKind::BipolarKnob,
        CoreSurfaceWidgetKind::VerticalFader => SurfaceWidgetKind::VerticalFader,
        CoreSurfaceWidgetKind::Toggle => SurfaceWidgetKind::Toggle,
        CoreSurfaceWidgetKind::SteppedSelector => SurfaceWidgetKind::SteppedSelector,
        CoreSurfaceWidgetKind::XyPad => SurfaceWidgetKind::XyPad { y_param: None },
        CoreSurfaceWidgetKind::Meter => SurfaceWidgetKind::Meter,
        CoreSurfaceWidgetKind::Label => SurfaceWidgetKind::Label,
        CoreSurfaceWidgetKind::Divider => SurfaceWidgetKind::Divider,
    }
}

fn to_core_widget_kind(kind: SurfaceWidgetKind) -> CoreSurfaceWidgetKind {
    match kind {
        SurfaceWidgetKind::Knob => CoreSurfaceWidgetKind::Knob,
        SurfaceWidgetKind::BipolarKnob => CoreSurfaceWidgetKind::BipolarKnob,
        SurfaceWidgetKind::VerticalFader => CoreSurfaceWidgetKind::VerticalFader,
        SurfaceWidgetKind::Toggle => CoreSurfaceWidgetKind::Toggle,
        SurfaceWidgetKind::SteppedSelector => CoreSurfaceWidgetKind::SteppedSelector,
        SurfaceWidgetKind::XyPad { .. } => CoreSurfaceWidgetKind::XyPad,
        SurfaceWidgetKind::Meter => CoreSurfaceWidgetKind::Meter,
        SurfaceWidgetKind::Label => CoreSurfaceWidgetKind::Label,
        SurfaceWidgetKind::Divider => CoreSurfaceWidgetKind::Divider,
    }
}

pub(super) fn compile_summary_for_device(
    workbench: &Workbench,
    device_id: DeviceId,
    compile_summary: Option<&GraphCompileSummary>,
) -> GraphCompileSummaryView {
    let base_rev = workbench.studio.revision();
    let sample_rate = compile_summary
        .map(|s| s.sample_rate)
        .unwrap_or_else(|| workbench.studio.project().preferred_sample_rate());
    let total_latency_frames = compile_summary.map_or(0, |s| s.total_pdc_latency_frames);
    let mut diagnostics: Vec<String> = compile_summary
        .map(|s| {
            s.diagnostics
                .iter()
                .take(4)
                .map(|diag| format!("{:?}", diag.kind))
                .collect()
        })
        .unwrap_or_default();

    if let Some(err) = workbench.nav.workspace.graph_errors.get(&device_id) {
        diagnostics.insert(0, err.clone());
        return GraphCompileSummaryView {
            state: CompileStateView::Failed,
            editing_rev: base_rev,
            playing_rev: base_rev,
            total_latency_frames,
            sample_rate,
            diagnostics,
        };
    }

    if let Some(stage) = workbench.nav.workspace.graph_stages.get(&device_id) {
        let playing_rev = stage.playing_revision();
        let pending =
            stage.staged_commands().len() as u64 + u64::from(stage.staged_surface().is_some());
        let editing_rev = playing_rev + pending;
        if stage.is_stale(base_rev) {
            diagnostics.insert(
                0,
                format!("Stale graph stage: expected rev {playing_rev}, live rev {base_rev}"),
            );
            return GraphCompileSummaryView {
                state: CompileStateView::Failed,
                editing_rev,
                playing_rev,
                total_latency_frames,
                sample_rate,
                diagnostics,
            };
        }
        let state = if pending > 0 {
            diagnostics.insert(
                0,
                format!("{pending} staged change(s) pending NextBar swap"),
            );
            CompileStateView::Compiled
        } else if compile_summary.is_some_and(|s| s.has_errors) {
            CompileStateView::Failed
        } else {
            CompileStateView::Playing
        };
        return GraphCompileSummaryView {
            state,
            editing_rev,
            playing_rev,
            total_latency_frames,
            sample_rate,
            diagnostics,
        };
    }

    if let Some(swap_tick) = workbench.nav.workspace.last_swap_tick.get(&device_id) {
        diagnostics.push(format!("Last NextBar swap tick {swap_tick}"));
    }
    let state = if compile_summary.is_some_and(|s| s.has_errors) {
        CompileStateView::Failed
    } else if compile_summary.is_some_and(|s| s.live_compiling) {
        CompileStateView::Compiled
    } else {
        CompileStateView::Playing
    };
    GraphCompileSummaryView {
        state,
        editing_rev: base_rev,
        playing_rev: base_rev,
        total_latency_frames,
        sample_rate,
        diagnostics,
    }
}

pub(super) fn build_device_cards(
    workbench: &Workbench,
    track: TrackId,
    mod_bank: &ModTelemetryBank,
    mod_accent: Color,
    compile_summary: Option<&GraphCompileSummary>,
) -> (Vec<DeviceCardView>, Vec<ModSourceSlot>) {
    let project = workbench.studio.project();
    let Some(found) = project.tracks().iter().find(|t| t.id == track) else {
        return (Vec::new(), Vec::new());
    };
    let active_idx = workbench
        .detail
        .devices
        .active_index(project, track)
        .unwrap_or_default();

    let mut modulators: Vec<ModSourceSlot> = Vec::new();
    let cards = found
        .devices
        .iter()
        .enumerate()
        .map(|(idx, device)| {
            let device_mod_entries: Vec<_> = mod_bank
                .entries
                .iter()
                .filter(|entry| entry.track == track && entry.owner_device == device.id)
                .collect();
            let controls: Vec<ParamControlView> = devices::control_addrs(&workbench.studio, device)
                .into_iter()
                .enumerate()
                .map(|(ctrl_idx, (addr, label))| {
                    let view = match addr.as_ref() {
                        Some(addr) => devices::control_view(&workbench.studio, addr, &label),
                        None => purloom_ui::views::ControlView {
                            label: display_text(&label),
                            value: 0.0,
                            default: 0.0,
                            display: String::new(),
                            bipolar: false,
                            available: false,
                        },
                    };
                    let key_id = addr.as_ref().map_or(ctrl_idx as u64 + 1, |a| {
                        a.device.0.wrapping_mul(1024).wrapping_add(ctrl_idx as u64)
                    });
                    let mut matched: Vec<_> = device_mod_entries
                        .iter()
                        .copied()
                        .filter(|entry| {
                            addr.as_ref().is_some_and(|a| {
                                entry.target_device == Some(a.device)
                                    && (entry.target_port == a.key.as_str()
                                        || entry.target_port.is_empty())
                            })
                        })
                        .collect();
                    if matched.is_empty() {
                        matched = device_mod_entries
                            .iter()
                            .copied()
                            .filter(|entry| {
                                addr.as_ref()
                                    .is_some_and(|a| entry.target_device == Some(a.device))
                            })
                            .collect();
                    }
                    if matched.is_empty() && ctrl_idx == 0 && !device_mod_entries.is_empty() {
                        matched.push(device_mod_entries[0]);
                    }
                    let routes: Vec<ModRingView> = matched
                        .iter()
                        .map(|entry| {
                            let src_raw = entry.source_device.map_or(entry.wire_id.0, |d| d.0);
                            let mut ring = ModRingView::new(
                                ModRouteKey(entry.wire_id.0),
                                ModSourceKey(src_raw),
                                mod_accent,
                                entry.depth,
                            );
                            ring.enabled = entry.active;
                            ring
                        })
                        .collect();
                    let primary = matched.first().copied();
                    let live_effective = primary.and_then(|entry| {
                        entry
                            .live_value
                            .filter(|v| v.is_finite())
                            .map(|live| (view.value + live * entry.depth).clamp(0.0, 1.0))
                    });
                    let telemetry_slot =
                        primary.map(|entry| TelemetrySlot(mod_telemetry_slot_id(entry.wire_id.0)));
                    ParamControlView {
                        key: ParamKeyView(key_id),
                        label: view.label,
                        value: view.value,
                        default: view.default,
                        display: view.display,
                        bipolar: view.bipolar,
                        available: view.available,
                        routes,
                        live_effective,
                        telemetry_slot,
                        automation: AutoLatch::None,
                    }
                })
                .collect();

            for entry in &device_mod_entries {
                let fallback_target = entry.target_device.map_or(entry.wire_id.0, |d| d.0);
                let target_param = controls
                    .iter()
                    .find(|c| {
                        c.routes
                            .iter()
                            .any(|r| r.route == ModRouteKey(entry.wire_id.0))
                    })
                    .map_or(ParamKeyView(fallback_target), |c| c.key);
                let route_ref = ModRouteRef {
                    route: ModRouteKey(entry.wire_id.0),
                    target: target_param,
                    depth: entry.depth,
                    bipolar: false,
                    enabled: entry.active,
                };
                let src_raw = entry.source_device.map_or(entry.wire_id.0, |d| d.0);
                let src_key = ModSourceKey(src_raw);
                if let Some(existing) = modulators.iter_mut().find(|m| m.key == src_key) {
                    existing.routes.push(route_ref);
                } else {
                    let live = entry
                        .live_value
                        .filter(|v| v.is_finite())
                        .map(|v| v.clamp(0.0, 1.0));
                    modulators.push(ModSourceSlot {
                        key: src_key,
                        name: format!("Mod {src_raw}"),
                        detail: entry.source_port.clone(),
                        shape: ModulatorShape::Sine,
                        color: mod_accent,
                        scope: ModScope::Global,
                        rate: ModRate::ControlBlock,
                        aggregation: VoiceAggregation::MeanContributing,
                        enabled: entry.active,
                        live_output: live,
                        telemetry_slot: Some(TelemetrySlot(mod_telemetry_slot_id(entry.wire_id.0))),
                        routes: vec![route_ref],
                    });
                }
            }

            let presets = device
                .inner
                .as_ref()
                .map(|suite| {
                    suite
                        .presets
                        .iter()
                        .map(|preset| display_text(&preset.name))
                        .collect()
                })
                .unwrap_or_default();
            let dev_summary = compile_summary_for_device(workbench, device.id, compile_summary);
            let grid = devices::panel_cells(device);
            let width = if controls.len() >= 5 || grid.as_ref().is_some_and(|(cols, _)| *cols >= 4)
            {
                WidthClass::ExtraWide
            } else if controls.len() >= 3 || grid.as_ref().is_some_and(|(cols, _)| *cols >= 3) {
                WidthClass::Wide
            } else {
                WidthClass::Standard
            };
            let latency = (dev_summary.total_latency_frames > 0).then_some(LatencyView {
                intrinsic_samples: dev_summary.total_latency_frames,
                pdc_align_samples: 0,
                sample_rate: dev_summary.sample_rate,
                constrained: false,
                worst_contributor: None,
            });
            DeviceCardView {
                key: DeviceKey(device.id.0),
                name: devices::device_name(device),
                kind: if device.inner.is_some() {
                    DeviceKindView::Suite
                } else {
                    DeviceKindView::Builtin
                },
                enabled: device.enabled,
                selected: idx == active_idx,
                collapsed: workbench
                    .nav
                    .workspace
                    .collapsed_devices
                    .contains(&device.id),
                can_edit: device.inner.is_some(),
                width,
                mode: workbench.detail.devices.mode,
                controls,
                latency,
                rev: Some(RevChip {
                    editing_rev: dev_summary.editing_rev,
                    playing_rev: dev_summary.playing_rev,
                    state: dev_summary.state,
                }),
                presets,
                grid,
            }
        })
        .collect();
    (cards, modulators)
}

pub(super) struct OwnedGraph {
    pub(super) epoch: u64,
    pub(super) device: DeviceKey,
    pub(super) crumbs: Vec<SuiteCrumb>,
    pub(super) nodes: Vec<NodeView>,
    pub(super) wires: Vec<WireView>,
    pub(super) summary: GraphCompileSummaryView,
    pub(super) inspector: purloom_ui::views::Inspector,
    pub(super) catalogue: Vec<purloom_ui::MenuItem>,
    pub(super) assets: Vec<purloom_ui::MenuItem>,
}

pub(super) fn build_graph(
    workbench: &Workbench,
    dock: &DeviceDock,
    active_device: Option<DeviceId>,
    compile_summary: Option<&GraphCompileSummary>,
) -> Option<OwnedGraph> {
    let staged_model = active_device.and_then(|dev_id| {
        let stage = workbench.nav.workspace.graph_stages.get(&dev_id)?;
        if stage.is_stale(workbench.studio.revision()) {
            return None;
        }
        let owner = stage.editing_scratch().device(dev_id)?;
        GraphModel::build(
            &workbench.studio,
            owner,
            &workbench.detail.devices.selection,
            workbench.detail.devices.session,
        )
    });
    let model = staged_model.as_ref().or(dock.shown.graph.as_ref())?;
    let device_id = active_device.unwrap_or(DeviceId(1));
    let device = DeviceKey(device_id.0);
    let cycle_cut_nodes: &[DeviceId] = compile_summary
        .map(|s| s.cycle_cut_nodes.as_slice())
        .unwrap_or(&[]);
    let nodes: Vec<NodeView> = model
        .nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| {
            let kind = match node.kind {
                NodeKind::Source => GraphNodeKind::Source,
                NodeKind::Sink => GraphNodeKind::Sink,
                NodeKind::Suite => GraphNodeKind::Suite,
                NodeKind::Module => GraphNodeKind::Module,
            };
            let is_cycle_cut = model
                .node_at(idx)
                .is_some_and(|nid| cycle_cut_nodes.contains(&nid));
            let inputs = node
                .inputs
                .iter()
                .enumerate()
                .map(|(p_idx, port)| PortView {
                    port: p_idx as u32,
                    label: port.label.clone(),
                    dir: PortDir::Input,
                    signal: port.signal,
                    rate: RateView::AudioRate,
                    poly: false,
                    connected_count: model.wires.iter().filter(|w| w.to == (idx, p_idx)).count()
                        as u16,
                    max_inputs: Some(1),
                })
                .collect();
            let outputs = node
                .outputs
                .iter()
                .enumerate()
                .map(|(p_idx, port)| PortView {
                    port: p_idx as u32,
                    label: port.label.clone(),
                    dir: PortDir::Output,
                    signal: port.signal,
                    rate: RateView::AudioRate,
                    poly: false,
                    connected_count: model
                        .wires
                        .iter()
                        .filter(|w| w.from == (idx, p_idx))
                        .count() as u16,
                    max_inputs: None,
                })
                .collect();
            NodeView {
                key: NodeKey(idx as u64 + 1),
                name: node.name.clone(),
                detail: node.detail.clone(),
                kind,
                column: node.column,
                inputs,
                outputs,
                selected: node.selected,
                enabled: true,
                position: node.position,
                audio_rate: true,
                sample_and_hold: false,
                latency: None,
                cycle_cut: is_cycle_cut,
                cycle_cut_samples: None,
                diagnostic: None,
            }
        })
        .collect();
    let wires: Vec<WireView> = model
        .wires
        .iter()
        .enumerate()
        .map(|(idx, wire)| WireView {
            key: WireKey(idx as u64 + 1),
            from: PortRef {
                node: NodeKey(wire.from.0 as u64 + 1),
                port: wire.from.1 as u32,
            },
            to: PortRef {
                node: NodeKey(wire.to.0 as u64 + 1),
                port: wire.to.1 as u32,
            },
            signal: wire.signal,
            rate: RateView::AudioRate,
            amount: wire.amount,
            bipolar: wire.amount < 0.0,
            selected: wire.selected,
            conversion: None,
        })
        .collect();
    let summary = compile_summary_for_device(workbench, device_id, compile_summary);
    Some(OwnedGraph {
        epoch: model.epoch,
        device,
        crumbs: vec![SuiteCrumb {
            device,
            label: if dock.shown.name.is_empty() {
                "Suite Graph".to_owned()
            } else {
                dock.shown.name.clone()
            },
        }],
        nodes,
        wires,
        summary,
        inspector: model.inspector.clone(),
        catalogue: model.catalogue.clone(),
        assets: model.assets.clone(),
    })
}

pub(super) struct OwnedSurface {
    pub(super) epoch: u64,
    pub(super) columns: u16,
    pub(super) rows: u16,
    pub(super) editable: bool,
    pub(super) has_panel: bool,
    pub(super) slots: Vec<SurfaceSlot>,
    pub(super) tray: Vec<ExposeTrayItem>,
    pub(super) slot_addrs: Vec<Option<Addr>>,
    pub(super) tray_params: Vec<(ParamKey, String)>,
}

fn resolve_device_param_addr(device: &Device, param: &ParamKey) -> Option<Addr> {
    if let Some(suite) = device.inner.as_deref() {
        if let Some(exposed) = suite.exposed.iter().find(|e| &e.key == param) {
            return Some(Addr {
                device: exposed.node,
                key: exposed.target.clone(),
            });
        }
    }
    Some(Addr {
        device: device.id,
        key: param.clone(),
    })
}

fn collect_device_param_candidates(
    studio: &Studio,
    device: &Device,
) -> Vec<(ParamKey, Addr, String, bool)> {
    if let Some(suite) = device.inner.as_deref() {
        return suite
            .exposed
            .iter()
            .map(|exposed| {
                let addr = Addr {
                    device: exposed.node,
                    key: exposed.target.clone(),
                };
                let label = display_text(&exposed.name);
                let ctrl = devices::control_view(studio, &addr, &label);
                (exposed.key.clone(), addr, label, ctrl.bipolar)
            })
            .collect();
    }
    let Some(module) = studio.graph_module(device.kind.as_str(), device.module_version) else {
        return Vec::new();
    };
    module
        .params
        .definitions()
        .iter()
        .filter_map(|def| {
            let key = ParamKey::new(def.id().as_str()).ok()?;
            let addr = Addr {
                device: device.id,
                key: key.clone(),
            };
            let label = def.name().to_owned();
            let ctrl = devices::control_view(studio, &addr, &label);
            Some((key, addr, label, ctrl.bipolar))
        })
        .collect()
}

pub(super) fn build_surface(
    workbench: &Workbench,
    dock: &DeviceDock,
    active_device: Option<DeviceId>,
) -> OwnedSurface {
    let edits = workbench.studio.revision();
    let staged_project = active_device.and_then(|dev_id| {
        workbench
            .nav
            .workspace
            .graph_stages
            .get(&dev_id)
            .filter(|s| !s.is_stale(edits))
            .map(|s| s.editing_scratch())
    });
    let project = staged_project.unwrap_or_else(|| workbench.studio.project());

    if let Some(dev_id) = active_device {
        if let (Some(surface_def), Some(device)) =
            (project.device_surface(dev_id), project.device(dev_id))
        {
            let candidates = collect_device_param_candidates(&workbench.studio, device);
            let mut placed_keys: Vec<ParamKey> = Vec::new();
            let mut slot_addrs: Vec<Option<Addr>> = Vec::with_capacity(surface_def.controls.len());
            let slots: Vec<SurfaceSlot> = surface_def
                .controls
                .iter()
                .enumerate()
                .map(|(idx, ctrl_def)| {
                    let addr = ctrl_def.target_param.as_ref().and_then(|key| {
                        placed_keys.push(key.clone());
                        resolve_device_param_addr(device, key)
                    });
                    let ctrl = addr
                        .as_ref()
                        .map(|a| devices::control_view(&workbench.studio, a, &ctrl_def.label));
                    let target_text = ctrl_def
                        .target_param
                        .as_ref()
                        .map_or_else(|| ctrl_def.kind.label_fallback(), |k| k.as_str().to_owned());
                    slot_addrs.push(addr);
                    SurfaceSlot {
                        key: SurfaceCellKey(idx as u64 + 1),
                        param: ctrl_def
                            .target_param
                            .as_ref()
                            .map(|_| ParamKeyView(idx as u64 + 1)),
                        label: ctrl_def.label.clone(),
                        target: target_text,
                        available: ctrl.as_ref().is_none_or(|c| c.available),
                        kind: to_ui_widget_kind(ctrl_def.kind),
                        span: CellSpan::new(
                            ctrl_def.col,
                            ctrl_def.row,
                            ctrl_def.col_span,
                            ctrl_def.row_span,
                        ),
                        telemetry: SurfaceTelemetry {
                            base: ctrl.as_ref().map_or(0.5, |c| c.value),
                            default: ctrl.as_ref().map_or(0.5, |c| c.default),
                            display: ctrl
                                .as_ref()
                                .map_or_else(|| ctrl_def.label.clone(), |c| c.display.clone()),
                            ..SurfaceTelemetry::default()
                        },
                    }
                })
                .collect();

            let mut tray_params = Vec::new();
            let mut tray = Vec::new();
            for (key, _addr, label, bipolar) in candidates {
                if placed_keys.contains(&key) {
                    continue;
                }
                let tray_idx = tray_params.len();
                tray_params.push((key.clone(), label.clone()));
                tray.push(ExposeTrayItem {
                    param: ParamKeyView(10_000 + tray_idx as u64),
                    label,
                    target: key.as_str().to_owned(),
                    suggested_kind: if bipolar {
                        SurfaceWidgetKind::BipolarKnob
                    } else {
                        SurfaceWidgetKind::Knob
                    },
                    bipolar,
                });
            }

            return OwnedSurface {
                epoch: edits,
                columns: surface_def.columns.max(1),
                rows: surface_def.rows.max(1),
                editable: true,
                has_panel: true,
                slots,
                tray,
                slot_addrs,
                tray_params,
            };
        }
    }

    let Some(layout) = dock.shown.layout.as_ref() else {
        return OwnedSurface {
            epoch: edits,
            columns: 4,
            rows: 3,
            editable: active_device.is_some(),
            has_panel: false,
            slots: Vec::new(),
            tray: Vec::new(),
            slot_addrs: Vec::new(),
            tray_params: Vec::new(),
        };
    };
    let columns = layout.columns.max(4);
    let slots: Vec<SurfaceSlot> = layout
        .slots
        .iter()
        .enumerate()
        .map(|(idx, slot)| {
            let (col, row) = slot
                .cell
                .unwrap_or(((idx as u16) % columns, (idx as u16) / columns));
            let ctrl = dock.shown.controls.get(idx);
            SurfaceSlot {
                key: SurfaceCellKey(idx as u64 + 1),
                param: Some(ParamKeyView(idx as u64 + 1)),
                label: slot.label.clone(),
                target: slot.target.clone(),
                available: slot.available,
                kind: if ctrl.is_some_and(|c| c.bipolar) {
                    SurfaceWidgetKind::BipolarKnob
                } else {
                    SurfaceWidgetKind::Knob
                },
                span: CellSpan::new(col, row, 1, 1),
                telemetry: SurfaceTelemetry {
                    base: ctrl.map_or(0.5, |c| c.value),
                    default: ctrl.map_or(0.5, |c| c.default),
                    display: ctrl.map_or_else(String::new, |c| c.display.clone()),
                    ..SurfaceTelemetry::default()
                },
            }
        })
        .collect();
    let tray: Vec<ExposeTrayItem> = layout
        .spare
        .iter()
        .enumerate()
        .map(|(idx, spare)| ExposeTrayItem {
            param: ParamKeyView(10_000 + idx as u64),
            label: spare.label.clone(),
            target: spare.target.clone(),
            suggested_kind: SurfaceWidgetKind::Knob,
            bipolar: false,
        })
        .collect();
    let max_row = slots.iter().map(|s| s.span.bottom_row()).max().unwrap_or(2);
    OwnedSurface {
        epoch: edits,
        columns,
        rows: max_row.max(3),
        editable: layout.editable,
        has_panel: layout.has_panel,
        slots,
        tray,
        slot_addrs: Vec::new(),
        tray_params: Vec::new(),
    }
}

trait SurfaceWidgetFallbackLabel {
    fn label_fallback(self) -> String;
}

impl SurfaceWidgetFallbackLabel for CoreSurfaceWidgetKind {
    fn label_fallback(self) -> String {
        match self {
            Self::Meter => "meter".to_owned(),
            Self::Label => "label".to_owned(),
            Self::Divider => "divider".to_owned(),
            _ => String::new(),
        }
    }
}

pub(super) fn draw_devices_detail(host: &mut WorkbenchPaneHost<'_>, ui: &mut Ui, body: Rect) {
    let p = ui.theme().palette;
    match host.device_mode {
        DeviceMode::Panel => {
            let color = host
                .prepared_docks
                .device
                .as_ref()
                .map_or(TRACK_MASTER, |d| d.color);
            let rack_id = host
                .prepared_docks
                .device
                .as_ref()
                .map_or(WidgetId::new("devices.rack"), |d| d.rack);
            let empty = host
                .prepared_docks
                .device
                .as_ref()
                .and_then(|d| d.shown.empty.as_deref())
                .or_else(|| {
                    host.device_cards
                        .is_empty()
                        .then_some("No devices on this track yet")
                });
            let view = DeviceRackView {
                owner: &host.device_owner,
                epoch: host.device_epoch,
                color,
                rack: rack_id,
                cards: host.device_cards,
                modulators: host.device_modulators,
                insert_caret: None,
                empty,
            };
            let rack_rect = inset(body, SPACE_1, 2.0);
            let out = ui.device_rack(rack_rect, &view, &mut host.workspace.device_rack);
            host.actions.device_rack.extend(out.actions);
            if host.workspace.device_rack.chooser_open {
                let entries: Vec<DeviceChooserEntry<'_>> = host.device_chooser_entries.to_vec();
                if let Some(action) =
                    ui.device_chooser(rack_rect, &entries, &mut host.workspace.device_rack)
                {
                    host.actions.device_chooser = Some(action);
                }
            }
        }
        DeviceMode::Graph => {
            if let Some(graph) = host.graph {
                let view = GraphView {
                    epoch: graph.epoch,
                    device: graph.device,
                    suite_path: &[],
                    crumbs: &graph.crumbs,
                    nodes: &graph.nodes,
                    wires: &graph.wires,
                    summary: Some(&graph.summary),
                    inspector: Some(&graph.inspector),
                    catalogue: &graph.catalogue,
                    assets: &graph.assets,
                };
                let out = ui.graph_editor(body, &view, &mut host.workspace.graph);
                host.actions.graph.extend(out.actions);
            } else {
                ui.label(
                    body,
                    "Select a Suite device to open the modular Graph Editor",
                    TEXT_12,
                    p.text_muted,
                    Align::Center,
                );
            }
        }
        DeviceMode::Layout => {
            let accent = host
                .prepared_docks
                .device
                .as_ref()
                .map_or(p.accent_selection, |d| d.color);
            let view = SurfaceDesignerView {
                epoch: host.surface.epoch,
                mode: host.workspace.surface_mode,
                columns: host.surface.columns,
                rows: host.surface.rows,
                editable: host.surface.editable,
                has_panel: host.surface.has_panel,
                accent,
                slots: &host.surface.slots,
                tray: &host.surface.tray,
            };
            let out = ui.surface_designer(body, &view, &mut host.workspace.surface);
            host.actions.surface.extend(out.actions);
        }
    }
}

impl Workbench {
    pub(crate) fn mod_telemetry_value(&self, slot_id: u64) -> Option<f32> {
        if (slot_id & MOD_TELEMETRY_SLOT_MASK) != MOD_TELEMETRY_SLOT_TAG {
            return None;
        }
        let wire_raw = slot_id & !MOD_TELEMETRY_SLOT_MASK;
        let bank = self.studio.mod_telemetry_bank();
        bank.entries
            .iter()
            .find(|entry| entry.wire_id.0 == wire_raw && entry.active)
            .and_then(|entry| entry.live_value)
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0))
    }

    pub(super) fn dispatch_device_rack(
        &mut self,
        actions: Vec<DeviceRackAction>,
        layout: ShellLayout,
        viewport: Rect,
    ) {
        let Some(track) = self.current_track() else {
            return;
        };
        for action in actions {
            match action {
                DeviceRackAction::SelectDevice { device, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                    }
                }
                DeviceRackAction::PeekDevice { device, .. } => {
                    let _ =
                        self.open_peek(PeekTarget::Device(device.0), viewport.center(), viewport);
                }
                DeviceRackAction::ToggleBypass { device, .. } => {
                    let dev_id = DeviceId(device.0);
                    if let Some(found) = self.studio.project().device(dev_id) {
                        let applied = self.commit(Command::SetDeviceEnabled {
                            id: dev_id,
                            enabled: !found.enabled,
                        });
                        self.after(applied);
                    }
                }
                DeviceRackAction::ToggleCollapse { device, .. } => {
                    let id = DeviceId(device.0);
                    if !self.nav.workspace.collapsed_devices.remove(&id) {
                        self.nav.workspace.collapsed_devices.insert(id);
                    }
                    self.frame_state.touched += 1;
                }
                DeviceRackAction::DuplicateDevice { device, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::Duplicate, Some(layout));
                    }
                }
                DeviceRackAction::RemoveDevice { device, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::Remove, Some(layout));
                    }
                }
                DeviceRackAction::SetMode { device, mode, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::Mode(mode), Some(layout));
                    }
                }
                DeviceRackAction::SaveSuite { device, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::SaveSuite, Some(layout));
                    }
                }
                DeviceRackAction::SelectPreset { device, preset, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::Preset(preset), Some(layout));
                    }
                }
                DeviceRackAction::OpenChooser => {
                    self.nav.workspace.device_rack.chooser_open = true;
                    self.frame_state.touched += 1;
                }
                DeviceRackAction::SavePreset { device, .. } => {
                    self.begin_suite(devices::SuiteRequest::SavePreset(track, DeviceId(device.0)));
                }
                DeviceRackAction::LoadPreset { device, .. } => {
                    self.begin_suite(devices::SuiteRequest::LoadPreset(track, DeviceId(device.0)));
                }
                DeviceRackAction::Param {
                    device,
                    param,
                    phase,
                    value,
                    ..
                } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        let dev_id = DeviceId(device.0);
                        if self
                            .detail
                            .devices
                            .active_device_id(self.studio.project(), track)
                            != Some(dev_id)
                        {
                            self.devices_action(DeviceAction::Select(idx), Some(layout));
                        }
                        let control = (param.0 % 1024) as usize;
                        self.devices_action(
                            DeviceAction::Param {
                                control,
                                phase,
                                value,
                            },
                            Some(layout),
                        );
                    }
                }
                DeviceRackAction::CardMenu { device, at, .. } => {
                    let rack = devices::rack_id(self.studio.generation(), track);
                    self.devices_action(
                        DeviceAction::ChipMenu {
                            rack,
                            device: device.0,
                            at,
                        },
                        Some(layout),
                    );
                }
                _ => {}
            }
        }
    }

    fn device_index_on(&self, track: TrackId, device: DeviceId) -> Option<usize> {
        self.studio
            .project()
            .tracks()
            .iter()
            .find(|t| t.id == track)?
            .devices
            .iter()
            .position(|d| d.id == device)
    }

    fn ensure_graph_stage(&mut self) -> Option<(TrackId, DeviceId)> {
        let track = self.current_track()?;
        let device_id = self
            .detail
            .devices
            .active_device_id(self.studio.project(), track)?;
        let rev = self.studio.revision();
        let needs_new = self
            .nav
            .workspace
            .graph_stages
            .get(&device_id)
            .is_none_or(|stage| stage.is_stale(rev));
        if needs_new {
            match self.studio.begin_graph_stage(track, device_id) {
                Ok(session) => {
                    self.nav.workspace.graph_stages.insert(device_id, session);
                    self.nav.workspace.graph_errors.remove(&device_id);
                }
                Err(err) => {
                    self.nav
                        .workspace
                        .graph_errors
                        .insert(device_id, err.to_string());
                    return None;
                }
            }
        }
        Some((track, device_id))
    }

    fn active_graph_model_for(&self, device_id: DeviceId) -> Option<GraphModel> {
        let owner = self
            .nav
            .workspace
            .graph_stages
            .get(&device_id)
            .filter(|stage| !stage.is_stale(self.studio.revision()))
            .and_then(|stage| stage.editing_scratch().device(device_id))
            .or_else(|| self.studio.project().device(device_id))?;
        GraphModel::build(
            &self.studio,
            owner,
            &self.detail.devices.selection,
            self.detail.devices.session,
        )
    }

    fn stage_graph_command(&mut self, device_id: DeviceId, cmd: Command) -> bool {
        let Some(stage) = self.nav.workspace.graph_stages.get_mut(&device_id) else {
            return false;
        };
        match stage.stage_command(cmd) {
            Ok(()) => {
                self.nav.workspace.graph_errors.remove(&device_id);
                self.frame_state.touched += 1;
                true
            }
            Err(err) => {
                self.nav
                    .workspace
                    .graph_errors
                    .insert(device_id, err.to_string());
                self.frame_state.touched += 1;
                false
            }
        }
    }

    fn mutate_device_surface(
        &mut self,
        layout: ShellLayout,
        mutate: impl FnOnce(&mut SurfaceDef, &Device) -> bool,
    ) {
        let Some(track) = self.current_track() else {
            return;
        };
        let Some(device_id) = self
            .detail
            .devices
            .active_device_id(self.studio.project(), track)
        else {
            return;
        };

        let staged_project = self
            .nav
            .workspace
            .graph_stages
            .get(&device_id)
            .filter(|s| !s.is_stale(self.studio.revision()))
            .map(|s| s.editing_scratch());
        let project_ref = staged_project.unwrap_or_else(|| self.studio.project());
        let Some(device) = project_ref.device(device_id).cloned() else {
            return;
        };
        let mut surface = match project_ref.device_surface(device_id).cloned() {
            Some(existing) => existing,
            None => match AutoWeaveSurface::synthesize(project_ref, device_id, 4) {
                Ok(synthesized) => synthesized,
                Err(_) => {
                    self.devices_action(
                        DeviceAction::Layout(purloom_ui::views::LayoutAction::Create),
                        Some(layout),
                    );
                    return;
                }
            },
        };
        if !mutate(&mut surface, &device) {
            return;
        }
        if surface.validate().is_err() {
            return;
        }
        if let Some(stage) = self
            .nav
            .workspace
            .graph_stages
            .get_mut(&device_id)
            .filter(|s| !s.is_stale(self.studio.revision()))
        {
            let _ = stage.stage_command(Command::SetDeviceSurface {
                device: device_id,
                surface: Some(surface),
            });
            self.frame_state.touched += 1;
        } else {
            let applied = self.studio.set_device_surface(device_id, Some(surface));
            self.after(applied);
        }
    }

    fn active_staged_graph_device(&self) -> Option<DeviceId> {
        let track = self.current_track()?;
        let device_id = self
            .detail
            .devices
            .active_device_id(self.studio.project(), track)?;
        self.nav
            .workspace
            .graph_stages
            .get(&device_id)
            .filter(|stage| !stage.is_stale(self.studio.revision()))
            .map(|_| device_id)
    }

    pub(super) fn dispatch_graph(&mut self, actions: Vec<GraphAction>, layout: ShellLayout) {
        for action in actions {
            match action {
                GraphAction::SelectNodes { nodes, .. } => {
                    let node = nodes
                        .first()
                        .and_then(|k| k.0.checked_sub(1))
                        .map(|i| i as usize);
                    if let Some((_, device_id)) = self.current_track().and_then(|t| {
                        self.detail
                            .devices
                            .active_device_id(self.studio.project(), t)
                            .map(|d| (t, d))
                    }) {
                        self.detail.devices.selection.node = node.and_then(|idx| {
                            self.active_graph_model_for(device_id)
                                .and_then(|m| m.node_at(idx))
                        });
                    }
                    self.devices_action(
                        DeviceAction::Graph(DeviceGraphAction::Select(node)),
                        Some(layout),
                    );
                }
                GraphAction::SelectWire { wire, .. } => {
                    if let Some(idx) = wire.0.checked_sub(1) {
                        if let Some(device_id) = self.current_track().and_then(|t| {
                            self.detail
                                .devices
                                .active_device_id(self.studio.project(), t)
                        }) {
                            self.detail.devices.selection.wire = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.wire_id(idx as usize));
                        }
                        self.devices_action(
                            DeviceAction::Graph(DeviceGraphAction::SelectWire(idx as usize)),
                            Some(layout),
                        );
                    }
                }
                GraphAction::Connect { from, to, epoch } => {
                    if let (Some(fn_idx), Some(tn_idx)) =
                        (from.node.0.checked_sub(1), to.node.0.checked_sub(1))
                    {
                        if let Some(device_id) = self.active_staged_graph_device() {
                            if let Some(cmd) =
                                self.active_graph_model_for(device_id).and_then(|m| {
                                    m.connect(
                                        device_id,
                                        (fn_idx as usize, from.port as usize),
                                        (tn_idx as usize, to.port as usize),
                                    )
                                })
                            {
                                self.stage_graph_command(device_id, cmd);
                            }
                        } else {
                            self.devices_action(
                                DeviceAction::Graph(DeviceGraphAction::Connect {
                                    from: (fn_idx as usize, from.port as usize),
                                    to: (tn_idx as usize, to.port as usize),
                                    epoch,
                                }),
                                Some(layout),
                            );
                        }
                    }
                }
                GraphAction::ConnectAutoInsert {
                    kind,
                    from,
                    to,
                    ghost_pos,
                    ..
                } => {
                    if let (Some(fn_idx), Some(tn_idx), Some((_, device_id))) = (
                        from.node.0.checked_sub(1),
                        to.node.0.checked_sub(1),
                        self.ensure_graph_stage(),
                    ) {
                        if let Some(model) = self.active_graph_model_for(device_id) {
                            let from_end = model.end(fn_idx as usize, from.port as usize, true);
                            let to_end = model.end(tn_idx as usize, to.port as usize, false);
                            let is_audio = model
                                .nodes
                                .get(tn_idx as usize)
                                .and_then(|n| n.inputs.get(to.port as usize))
                                .is_some_and(|p| p.signal == purloom_ui::views::Signal::Audio);
                            let mod_kind = if is_audio {
                                "purloom.audio-math"
                            } else {
                                "purloom.math"
                            };
                            if let (Some(from_end), Some(to_end), Ok(mk)) =
                                (from_end, to_end, ModuleKind::new(mod_kind))
                            {
                                let before_ids: std::collections::BTreeSet<DeviceId> = self
                                    .nav
                                    .workspace
                                    .graph_stages
                                    .get(&device_id)
                                    .and_then(|s| s.editing_scratch().device(device_id))
                                    .and_then(|d| d.inner.as_deref())
                                    .map(|suite| suite.nodes.iter().map(|n| n.id).collect())
                                    .unwrap_or_default();
                                if self.stage_graph_command(
                                    device_id,
                                    Command::AddNode {
                                        owner: device_id,
                                        kind: mk,
                                        module_version: 1,
                                        params: std::collections::BTreeMap::new(),
                                        inner: None,
                                    },
                                ) {
                                    let new_node = self
                                        .nav
                                        .workspace
                                        .graph_stages
                                        .get(&device_id)
                                        .and_then(|s| s.editing_scratch().device(device_id))
                                        .and_then(|d| d.inner.as_deref())
                                        .and_then(|suite| {
                                            suite
                                                .nodes
                                                .iter()
                                                .find(|n| !before_ids.contains(&n.id))
                                                .map(|n| n.id)
                                        });
                                    if let Some(new_node_id) = new_node {
                                        let _ = self.stage_graph_command(
                                            device_id,
                                            Command::SetNodePosition {
                                                owner: device_id,
                                                node: new_node_id,
                                                position: purloom_core::NodePosition::new(
                                                    ghost_pos.x,
                                                    ghost_pos.y,
                                                )
                                                .ok(),
                                            },
                                        );
                                        if let (Ok(ka), Ok(kb), Ok(ko)) = (
                                            ParamKey::new("a"),
                                            ParamKey::new("b"),
                                            ParamKey::new("out"),
                                        ) {
                                            if kind == AutoInsertKind::Sum {
                                                let existing_wire = self
                                                    .nav
                                                    .workspace
                                                    .graph_stages
                                                    .get(&device_id)
                                                    .and_then(|s| {
                                                        s.editing_scratch().device(device_id)
                                                    })
                                                    .and_then(|d| d.inner.as_deref())
                                                    .and_then(|suite| {
                                                        suite
                                                            .wires
                                                            .iter()
                                                            .find(|w| w.to == to_end)
                                                            .map(|w| {
                                                                (w.id, w.from.clone(), w.amount)
                                                            })
                                                    });
                                                if let Some((wid, old_from, old_amt)) =
                                                    existing_wire
                                                {
                                                    let _ = self.stage_graph_command(
                                                        device_id,
                                                        Command::Disconnect { id: wid },
                                                    );
                                                    let _ = self.stage_graph_command(
                                                        device_id,
                                                        Command::Connect {
                                                            owner: device_id,
                                                            from: old_from,
                                                            to: End {
                                                                node: Some(new_node_id),
                                                                key: ka.clone(),
                                                            },
                                                            amount: old_amt,
                                                        },
                                                    );
                                                }
                                                let _ = self.stage_graph_command(
                                                    device_id,
                                                    Command::Connect {
                                                        owner: device_id,
                                                        from: from_end,
                                                        to: End {
                                                            node: Some(new_node_id),
                                                            key: kb,
                                                        },
                                                        amount: 1.0,
                                                    },
                                                );
                                            } else {
                                                let _ = self.stage_graph_command(
                                                    device_id,
                                                    Command::Connect {
                                                        owner: device_id,
                                                        from: from_end,
                                                        to: End {
                                                            node: Some(new_node_id),
                                                            key: ka,
                                                        },
                                                        amount: 1.0,
                                                    },
                                                );
                                            }
                                            let _ = self.stage_graph_command(
                                                device_id,
                                                Command::Connect {
                                                    owner: device_id,
                                                    from: End {
                                                        node: Some(new_node_id),
                                                        key: ko,
                                                    },
                                                    to: to_end,
                                                    amount: 1.0,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                GraphAction::SetWireDepth {
                    wire,
                    phase,
                    amount,
                    ..
                } => {
                    if let Some(idx) = wire.0.checked_sub(1) {
                        if let Some(device_id) = self.active_staged_graph_device() {
                            if let Some(wire_id) = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.wire_id(idx as usize))
                            {
                                if matches!(phase, ControlPhase::End | ControlPhase::Instant) {
                                    let clamped = f64::from(amount).clamp(-1.0, 1.0);
                                    self.stage_graph_command(
                                        device_id,
                                        Command::SetWireAmount {
                                            id: wire_id,
                                            amount: clamped,
                                        },
                                    );
                                }
                            }
                        } else {
                            self.devices_action(
                                DeviceAction::Graph(DeviceGraphAction::SelectWire(idx as usize)),
                                Some(layout),
                            );
                            self.devices_action(
                                DeviceAction::Graph(DeviceGraphAction::Amount {
                                    phase,
                                    value: amount,
                                }),
                                Some(layout),
                            );
                        }
                    }
                }
                GraphAction::ToggleWireBipolar { wire, .. } => {
                    if let Some(idx) = wire.0.checked_sub(1) {
                        if let Some(device_id) = self.active_staged_graph_device() {
                            if let Some(wire_id) = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.wire_id(idx as usize))
                            {
                                let current = self
                                    .nav
                                    .workspace
                                    .graph_stages
                                    .get(&device_id)
                                    .and_then(|s| s.editing_scratch().device(device_id))
                                    .and_then(|d| d.inner.as_deref())
                                    .and_then(|suite| suite.wires.iter().find(|w| w.id == wire_id))
                                    .map_or(1.0, |w| w.amount);
                                let next = if current < 0.0 {
                                    current.abs().max(0.5)
                                } else {
                                    -current.abs().max(0.5)
                                };
                                self.stage_graph_command(
                                    device_id,
                                    Command::SetWireAmount {
                                        id: wire_id,
                                        amount: next,
                                    },
                                );
                            }
                        } else if let Some(device_id) = self.current_track().and_then(|t| {
                            self.detail
                                .devices
                                .active_device_id(self.studio.project(), t)
                        }) {
                            if let Some(wire_id) = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.wire_id(idx as usize))
                            {
                                let current = self
                                    .studio
                                    .project()
                                    .device(device_id)
                                    .and_then(|d| d.inner.as_deref())
                                    .and_then(|suite| suite.wires.iter().find(|w| w.id == wire_id))
                                    .map_or(1.0, |w| w.amount);
                                let next = if current < 0.0 {
                                    current.abs().max(0.5)
                                } else {
                                    -current.abs().max(0.5)
                                };
                                let applied = self.studio.commit(Command::SetWireAmount {
                                    id: wire_id,
                                    amount: next,
                                });
                                self.after(applied);
                            }
                        }
                    }
                }
                GraphAction::Disconnect { wire, .. } => {
                    if let Some(idx) = wire.0.checked_sub(1) {
                        if let Some(device_id) = self.active_staged_graph_device() {
                            if let Some(wire_id) = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.wire_id(idx as usize))
                            {
                                self.stage_graph_command(
                                    device_id,
                                    Command::Disconnect { id: wire_id },
                                );
                            }
                        } else if let Some(device_id) = self.current_track().and_then(|t| {
                            self.detail
                                .devices
                                .active_device_id(self.studio.project(), t)
                        }) {
                            if let Some(wire_id) = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.wire_id(idx as usize))
                            {
                                self.detail.devices.selection.wire = None;
                                self.detail.devices.selection.amount = None;
                                let applied =
                                    self.studio.commit(Command::Disconnect { id: wire_id });
                                self.after(applied);
                            }
                        }
                    }
                }
                GraphAction::RemoveNodes { nodes, .. } => {
                    if let Some(device_id) = self.active_staged_graph_device() {
                        let node_ids: Vec<DeviceId> = nodes
                            .iter()
                            .filter_map(|key| key.0.checked_sub(1))
                            .filter_map(|idx| {
                                self.active_graph_model_for(device_id)
                                    .and_then(|m| m.node_at(idx as usize))
                            })
                            .collect();
                        for node_id in node_ids {
                            self.stage_graph_command(
                                device_id,
                                Command::RemoveNode { id: node_id },
                            );
                        }
                    } else if let Some(device_id) = self.current_track().and_then(|t| {
                        self.detail
                            .devices
                            .active_device_id(self.studio.project(), t)
                    }) {
                        let node_ids: Vec<DeviceId> = nodes
                            .iter()
                            .filter_map(|key| key.0.checked_sub(1))
                            .filter_map(|idx| {
                                self.active_graph_model_for(device_id)
                                    .and_then(|m| m.node_at(idx as usize))
                            })
                            .collect();
                        for node_id in node_ids {
                            if self.detail.devices.selection.node == Some(node_id) {
                                self.detail.devices.selection.node = None;
                            }
                            let applied = self.studio.commit(Command::RemoveNode { id: node_id });
                            self.after(applied);
                        }
                    }
                }
                GraphAction::MoveNodes { moves, epoch } => {
                    if let Some(device_id) = self.active_staged_graph_device() {
                        for mv in moves {
                            if let Some(idx) = mv.node.0.checked_sub(1) {
                                if let Some(node_id) = self
                                    .active_graph_model_for(device_id)
                                    .and_then(|m| m.node_at(idx as usize))
                                {
                                    self.stage_graph_command(
                                        device_id,
                                        Command::SetNodePosition {
                                            owner: device_id,
                                            node: node_id,
                                            position: purloom_core::NodePosition::new(
                                                mv.to.x, mv.to.y,
                                            )
                                            .ok(),
                                        },
                                    );
                                }
                            }
                        }
                    } else {
                        for mv in moves {
                            if let Some(idx) = mv.node.0.checked_sub(1) {
                                self.devices_action(
                                    DeviceAction::Graph(DeviceGraphAction::Move {
                                        node: idx as usize,
                                        from: mv.from,
                                        to: mv.to,
                                        epoch,
                                    }),
                                    Some(layout),
                                );
                            }
                        }
                    }
                }
                GraphAction::ResetPositions { nodes, epoch } => {
                    if let Some(device_id) = self.active_staged_graph_device() {
                        for key in nodes {
                            if let Some(idx) = key.0.checked_sub(1) {
                                if let Some(node_id) = self
                                    .active_graph_model_for(device_id)
                                    .and_then(|m| m.node_at(idx as usize))
                                {
                                    self.stage_graph_command(
                                        device_id,
                                        Command::SetNodePosition {
                                            owner: device_id,
                                            node: node_id,
                                            position: None,
                                        },
                                    );
                                }
                            }
                        }
                    } else {
                        for key in nodes {
                            if let Some(idx) = key.0.checked_sub(1) {
                                self.devices_action(
                                    DeviceAction::Graph(DeviceGraphAction::ResetPosition {
                                        node: idx as usize,
                                        epoch,
                                    }),
                                    Some(layout),
                                );
                            }
                        }
                    }
                }
                GraphAction::EnterNestedGraph { device, node, .. } => {
                    self.nav.shell_nav.pages.step_into_suite(device.0, node.0);
                    self.frame_state.touched += 1;
                }
                GraphAction::NavigateCrumb(idx) => {
                    let _ = self.nav.shell_nav.pages.pop_to(idx);
                    self.sync_page_from_crumb();
                    self.frame_state.touched += 1;
                }
                GraphAction::ApplySwapRevision { .. } => {
                    if let Some(device_id) = self.current_track().and_then(|t| {
                        self.detail
                            .devices
                            .active_device_id(self.studio.project(), t)
                    }) {
                        if let Some(session) = self.nav.workspace.graph_stages.remove(&device_id) {
                            let bar_ticks = self.studio.bar_ticks();
                            let timing = if bar_ticks > 0 {
                                CommitTiming::NextBar {
                                    current_tick: self.studio.playhead_tick(),
                                    bar_ticks,
                                }
                            } else {
                                CommitTiming::Immediate
                            };
                            match self.studio.commit_graph_stage(session, timing) {
                                Ok(report) => {
                                    self.nav
                                        .workspace
                                        .last_swap_tick
                                        .insert(device_id, report.swap_tick.0);
                                    self.nav.workspace.graph_errors.remove(&device_id);
                                    self.nav.workspace.cached_compile_summary = None;
                                    self.frame_state.touched += 1;
                                    self.feedback.note(
                                        format!(
                                            "Swapped graph rev {} at tick {}",
                                            report.new_revision, report.swap_tick.0
                                        ),
                                        Tone::Info,
                                        self.frame_state.now,
                                    );
                                }
                                Err(err) => {
                                    self.nav
                                        .workspace
                                        .graph_errors
                                        .insert(device_id, err.to_string());
                                    self.feedback.note(
                                        format!("Graph swap refused: {err}"),
                                        Tone::Warning,
                                        self.frame_state.now,
                                    );
                                }
                            }
                        }
                    }
                }
                GraphAction::Param {
                    node,
                    param,
                    phase,
                    value,
                    ..
                } => {
                    if let Some(idx) = node.0.checked_sub(1) {
                        let control = param.0.saturating_sub(1) as usize;
                        self.devices_action(
                            DeviceAction::Graph(DeviceGraphAction::Select(Some(idx as usize))),
                            Some(layout),
                        );
                        self.devices_action(
                            DeviceAction::Graph(DeviceGraphAction::Param {
                                control,
                                phase,
                                value,
                            }),
                            Some(layout),
                        );
                    }
                }
                GraphAction::ExposeParam { node, param, .. } => {
                    if let Some(idx) = node.0.checked_sub(1) {
                        if let Some(device_id) = self.active_staged_graph_device() {
                            if let Some(node_id) = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.node_at(idx as usize))
                            {
                                let staged_owner = self
                                    .nav
                                    .workspace
                                    .graph_stages
                                    .get(&device_id)
                                    .and_then(|s| s.editing_scratch().device(device_id))
                                    .cloned();
                                if let Some(owner) = staged_owner {
                                    if let Some(target_node) = owner
                                        .inner
                                        .as_deref()
                                        .and_then(|s| s.nodes.iter().find(|n| n.id == node_id))
                                    {
                                        let candidates = collect_device_param_candidates(
                                            &self.studio,
                                            target_node,
                                        );
                                        let chosen = param
                                            .0
                                            .checked_sub(1)
                                            .and_then(|p| candidates.get(p as usize))
                                            .or_else(|| candidates.first());
                                        if let Some((key, addr, label, _)) = chosen {
                                            if let Some(cmd) = crate::workbench::graph::expose(
                                                &self.studio,
                                                &owner,
                                                node_id,
                                                addr,
                                                label,
                                            ) {
                                                self.stage_graph_command(device_id, cmd);
                                            } else if let Some(mut suite) = owner.inner.clone() {
                                                if !suite
                                                    .exposed
                                                    .iter()
                                                    .any(|e| e.node == node_id && &e.target == key)
                                                {
                                                    suite.exposed.push(purloom_core::Exposed {
                                                        key: key.clone(),
                                                        node: node_id,
                                                        target: key.clone(),
                                                        name: label.clone(),
                                                    });
                                                    self.stage_graph_command(
                                                        device_id,
                                                        Command::SetExposed {
                                                            owner: device_id,
                                                            exposed: suite.exposed,
                                                        },
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else if let Some(device_id) = self.current_track().and_then(|t| {
                            self.detail
                                .devices
                                .active_device_id(self.studio.project(), t)
                        }) {
                            if let Some(node_id) = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.node_at(idx as usize))
                            {
                                let owner = self.studio.project().device(device_id).cloned();
                                if let Some(owner) = owner {
                                    if let Some(target_node) = owner
                                        .inner
                                        .as_deref()
                                        .and_then(|s| s.nodes.iter().find(|n| n.id == node_id))
                                    {
                                        let candidates = collect_device_param_candidates(
                                            &self.studio,
                                            target_node,
                                        );
                                        let chosen = param
                                            .0
                                            .checked_sub(1)
                                            .and_then(|p| candidates.get(p as usize))
                                            .or_else(|| candidates.first());
                                        if let Some((key, addr, label, _)) = chosen {
                                            if let Some(cmd) = crate::workbench::graph::expose(
                                                &self.studio,
                                                &owner,
                                                node_id,
                                                addr,
                                                label,
                                            ) {
                                                let applied = self.studio.commit(cmd);
                                                self.after(applied);
                                            } else if let Some(mut suite) = owner.inner.clone() {
                                                if !suite
                                                    .exposed
                                                    .iter()
                                                    .any(|e| e.node == node_id && &e.target == key)
                                                {
                                                    suite.exposed.push(purloom_core::Exposed {
                                                        key: key.clone(),
                                                        node: node_id,
                                                        target: key.clone(),
                                                        name: label.clone(),
                                                    });
                                                    let applied =
                                                        self.studio.commit(Command::SetExposed {
                                                            owner: device_id,
                                                            exposed: suite.exposed,
                                                        });
                                                    self.after(applied);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                GraphAction::RestoreAutomation { .. } => {
                    self.frame_state.touched += 1;
                }
                GraphAction::Add(index) => {
                    self.devices_action(
                        DeviceAction::Graph(DeviceGraphAction::Add(index)),
                        Some(layout),
                    );
                }
                GraphAction::Amount { phase, value } => {
                    self.devices_action(
                        DeviceAction::Graph(DeviceGraphAction::Amount { phase, value }),
                        Some(layout),
                    );
                }
                GraphAction::InspectorParam {
                    control,
                    phase,
                    value,
                } => {
                    self.devices_action(
                        DeviceAction::Graph(DeviceGraphAction::Param {
                            control,
                            phase,
                            value,
                        }),
                        Some(layout),
                    );
                }
                GraphAction::Expose(control) => {
                    self.devices_action(
                        DeviceAction::Graph(DeviceGraphAction::Expose(control)),
                        Some(layout),
                    );
                }
                GraphAction::PickSample(slot) => {
                    self.devices_action(
                        DeviceAction::Graph(DeviceGraphAction::PickSample(slot)),
                        Some(layout),
                    );
                }
                GraphAction::UseAsset { slot, asset } => {
                    self.devices_action(
                        DeviceAction::Graph(DeviceGraphAction::UseAsset { slot, asset }),
                        Some(layout),
                    );
                }
                GraphAction::ClearSample(slot) => {
                    self.devices_action(
                        DeviceAction::Graph(DeviceGraphAction::ClearSample(slot)),
                        Some(layout),
                    );
                }
                GraphAction::Mod(mod_action) => {
                    self.dispatch_mod_action(mod_action, layout);
                }
            }
        }
    }

    pub(super) fn dispatch_mod_action(&mut self, action: ModAction, _layout: ShellLayout) {
        let Some(track) = self.current_track() else {
            return;
        };
        let Some(owner_device) = self
            .detail
            .devices
            .active_device_id(self.studio.project(), track)
        else {
            return;
        };
        match action {
            ModAction::AssignRoute {
                source,
                param,
                depth,
                bipolar,
            } => {
                let effective_depth = if bipolar {
                    -depth.abs().max(0.25)
                } else {
                    depth.abs().max(0.25)
                };
                if let Some(target_dev) = self.studio.project().device(owner_device) {
                    let candidates = collect_device_param_candidates(&self.studio, target_dev);
                    if let Some((_, addr, _, _)) = param
                        .0
                        .checked_sub(1)
                        .and_then(|i| candidates.get(i as usize))
                    {
                        if let Ok(out_key) = ParamKey::new("out") {
                            let applied = self.studio.commit(Command::Connect {
                                owner: owner_device,
                                from: End {
                                    node: Some(DeviceId(source.0)),
                                    key: out_key,
                                },
                                to: End {
                                    node: Some(addr.device),
                                    key: addr.key.clone(),
                                },
                                amount: f64::from(effective_depth),
                            });
                            self.after(applied);
                        }
                    }
                }
            }
            ModAction::SetDepth {
                route,
                phase,
                depth,
            } => {
                if matches!(phase, ControlPhase::End | ControlPhase::Instant) {
                    let applied = self.studio.commit(Command::SetWireAmount {
                        id: purloom_core::WireId(route.0),
                        amount: f64::from(depth).clamp(-1.0, 1.0),
                    });
                    self.after(applied);
                }
            }
            ModAction::TogglePolarity { route } => {
                if let Some(dev) = self.studio.project().device(owner_device) {
                    if let Some(wire) = dev
                        .inner
                        .as_deref()
                        .and_then(|s| s.wires.iter().find(|w| w.id.0 == route.0))
                    {
                        let next = if wire.amount < 0.0 {
                            wire.amount.abs().max(0.25)
                        } else {
                            -wire.amount.abs().max(0.25)
                        };
                        let applied = self.studio.commit(Command::SetWireAmount {
                            id: wire.id,
                            amount: next,
                        });
                        self.after(applied);
                    }
                }
            }
            ModAction::RemoveRoute { route } => {
                let applied = self.studio.commit(Command::Disconnect {
                    id: purloom_core::WireId(route.0),
                });
                self.after(applied);
            }
            ModAction::ToggleAssign { .. }
            | ModAction::CancelAssign
            | ModAction::SelectRoute { .. }
            | ModAction::ToggleRouteEnabled { .. }
            | ModAction::SetCurve { .. } => {
                self.frame_state.touched += 1;
            }
        }
    }

    pub(super) fn dispatch_surface(
        &mut self,
        actions: Vec<SurfaceAction>,
        surface: &OwnedSurface,
        layout: ShellLayout,
    ) {
        for action in actions {
            match action {
                SurfaceAction::CreatePanel => {
                    if let Some((_, device_id)) = self.ensure_graph_stage() {
                        if let Some(stage) = self.nav.workspace.graph_stages.get_mut(&device_id) {
                            match stage.auto_weave_surface(4) {
                                Ok(_) => {
                                    self.frame_state.touched += 1;
                                }
                                Err(_) => {
                                    let _ = self.nav.workspace.graph_stages.remove(&device_id);
                                }
                            }
                        }
                    } else if let Some(track) = self.current_track() {
                        if let Some(device_id) = self
                            .detail
                            .devices
                            .active_device_id(self.studio.project(), track)
                        {
                            if let Ok(surface) =
                                AutoWeaveSurface::synthesize(self.studio.project(), device_id, 4)
                            {
                                let applied =
                                    self.studio.set_device_surface(device_id, Some(surface));
                                self.after(applied);
                            }
                        }
                    }
                }
                SurfaceAction::SetMode(mode) => {
                    self.nav.workspace.surface_mode = mode;
                    self.frame_state.touched += 1;
                }
                SurfaceAction::PlaceFromTray {
                    param,
                    col,
                    row,
                    col_span,
                    row_span,
                    kind,
                    ..
                } => {
                    if let Some(spare) = param.0.checked_sub(10_000) {
                        if let Some((key, label)) = surface.tray_params.get(spare as usize) {
                            let key = key.clone();
                            let label = label.clone();
                            self.mutate_device_surface(layout, |surface, _| {
                                let w = col_span.max(1);
                                let h = row_span.max(1);
                                surface.columns = surface.columns.max(col.saturating_add(w));
                                surface.rows = surface.rows.max(row.saturating_add(h));
                                surface.controls.push(SurfaceControlDef {
                                    kind: to_core_widget_kind(kind),
                                    col,
                                    row,
                                    col_span: w,
                                    row_span: h,
                                    target_param: Some(key),
                                    label,
                                });
                                true
                            });
                        }
                    }
                }
                SurfaceAction::MoveSlot { cell, col, row, .. } => {
                    if let Some(idx) = cell.0.checked_sub(1) {
                        if surface.slot_addrs.is_empty() {
                            self.devices_action(
                                DeviceAction::Layout(purloom_ui::views::LayoutAction::Place {
                                    slot: idx as usize,
                                    x: col,
                                    y: row,
                                    columns: surface.columns,
                                }),
                                Some(layout),
                            );
                        } else {
                            self.mutate_device_surface(layout, |surface, _| {
                                let Some(ctrl) = surface.controls.get_mut(idx as usize) else {
                                    return false;
                                };
                                ctrl.col = col;
                                ctrl.row = row;
                                surface.columns =
                                    surface.columns.max(ctrl.col.saturating_add(ctrl.col_span));
                                surface.rows =
                                    surface.rows.max(ctrl.row.saturating_add(ctrl.row_span));
                                true
                            });
                        }
                    }
                }
                SurfaceAction::ResizeSlot {
                    cell,
                    col_span,
                    row_span,
                    ..
                } => {
                    if let Some(idx) = cell.0.checked_sub(1) {
                        self.mutate_device_surface(layout, |surface, _| {
                            let Some(ctrl) = surface.controls.get_mut(idx as usize) else {
                                return false;
                            };
                            ctrl.col_span = col_span.max(1);
                            ctrl.row_span = row_span.max(1);
                            surface.columns =
                                surface.columns.max(ctrl.col.saturating_add(ctrl.col_span));
                            surface.rows = surface.rows.max(ctrl.row.saturating_add(ctrl.row_span));
                            true
                        });
                    }
                }
                SurfaceAction::SetWidgetKind { cell, kind, .. } => {
                    if let Some(idx) = cell.0.checked_sub(1) {
                        self.mutate_device_surface(layout, |surface, _| {
                            let Some(ctrl) = surface.controls.get_mut(idx as usize) else {
                                return false;
                            };
                            ctrl.kind = to_core_widget_kind(kind);
                            true
                        });
                    }
                }
                SurfaceAction::RemoveSlot { cell, .. } => {
                    if let Some(idx) = cell.0.checked_sub(1) {
                        self.mutate_device_surface(layout, |surface, _| {
                            if (idx as usize) >= surface.controls.len() {
                                return false;
                            }
                            surface.controls.remove(idx as usize);
                            true
                        });
                    }
                }
                SurfaceAction::Param {
                    param,
                    phase,
                    value,
                    ..
                } => {
                    if let Some(idx) = param.0.checked_sub(1) {
                        if let Some(Some(addr)) = surface.slot_addrs.get(idx as usize) {
                            let resolved = self.studio.project().resolve(addr);
                            let applied = self.studio.edit_device_param(
                                addr.clone(),
                                phase,
                                f64::from(value),
                            );
                            if let Some(leaf) = resolved {
                                self.record_automation_gesture(Target::Param(leaf), phase, value);
                            }
                            self.after(applied);
                        } else {
                            self.devices_action(
                                DeviceAction::Param {
                                    control: idx as usize,
                                    phase,
                                    value,
                                },
                                Some(layout),
                            );
                        }
                    }
                }
                SurfaceAction::XyParam {
                    x_param,
                    y_param,
                    phase,
                    x,
                    y,
                    ..
                } => {
                    if let Some(idx) = x_param.0.checked_sub(1) {
                        if let Some(Some(addr)) = surface.slot_addrs.get(idx as usize) {
                            let resolved = self.studio.project().resolve(addr);
                            let applied =
                                self.studio
                                    .edit_device_param(addr.clone(), phase, f64::from(x));
                            if let Some(leaf) = resolved {
                                self.record_automation_gesture(Target::Param(leaf), phase, x);
                            }
                            self.after(applied);
                        }
                    }
                    if let Some(yp) = y_param {
                        if let Some(idx) = yp.0.checked_sub(1) {
                            if let Some(Some(addr)) = surface.slot_addrs.get(idx as usize) {
                                let resolved = self.studio.project().resolve(addr);
                                let applied = self.studio.edit_device_param(
                                    addr.clone(),
                                    phase,
                                    f64::from(y),
                                );
                                if let Some(leaf) = resolved {
                                    self.record_automation_gesture(Target::Param(leaf), phase, y);
                                }
                                self.after(applied);
                            }
                        }
                    }
                }
                SurfaceAction::RestoreAutomation { .. } => {
                    self.frame_state.touched += 1;
                }
                SurfaceAction::Mod(mod_action) => {
                    self.dispatch_mod_action(mod_action, layout);
                }
            }
        }
    }
}
