//! D04 / D17 Inline Surface <-> Modular Graph View for `Suite` devices.
//!
//! Renders real `Suite` `nodes`, `ports`, `wires`, and `NodePosition`s inside the
//! bottom device dock with domain-colored ports (`Audio` coral, `Event` gold,
//! `Control` teal), cubic Bezier cables, node drag-repositioning, port-to-port
//! wiring, wire disconnection, and quick module insertion — all backed by
//! `Studio::commit` with 1-step Undo.

use purloom_gfx::{Color, Command, LineCapStyle, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Palette, Sense, TextAlign,
    WidgetId, ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_icon, draw_pill_button, draw_sheet, draw_well_crafted, Icon, PaintCtx, PillVariant,
    WidgetState,
};

use crate::snapshot::{DeviceGraphVm, GraphPortDomainVm};

pub const ID_GRAPH_BACK_TO_SURFACE: WidgetId = WidgetId::named("graph.back_surface");
pub const ID_GRAPH_AUTO_LAYOUT: WidgetId = WidgetId::named("graph.auto_layout");
pub const ID_GRAPH_CANVAS: WidgetId = WidgetId::named("graph.canvas");
pub const ID_GRAPH_ADD_BASE: WidgetId = WidgetId::named("graph.add_module");
pub const ID_GRAPH_NODE_BASE: WidgetId = WidgetId::named("graph.node");
pub const ID_GRAPH_NODE_DEL_BASE: WidgetId = WidgetId::named("graph.node.del");
pub const ID_GRAPH_PORT_BASE: WidgetId = WidgetId::named("graph.port");
pub const ID_GRAPH_WIRE_BASE: WidgetId = WidgetId::named("graph.wire");

pub const GRAPH_QUICK_MODULES: &[(&str, &str)] = &[
    ("+ 低通", "purloom.lowpass"),
    ("+ 峰值EQ", "purloom.peq"),
    ("+ 合唱", "purloom.chorus"),
    ("+ 延迟", "purloom.feedback_delay"),
    ("+ LFO", "purloom.lfo"),
    ("+ 混音", "purloom.audio-math"),
];

pub const fn port_widget_id(node_id: Option<u64>, is_output: bool, idx: usize) -> WidgetId {
    let nid = match node_id {
        Some(n) => n,
        None => 0,
    };
    let dir_bit = if is_output { 1_u64 << 48 } else { 0 };
    ID_GRAPH_PORT_BASE.child(dir_bit | ((nid & 0xFFFF_FFFF) << 12) | (idx as u64 & 0xFFF))
}

pub fn domain_color(domain: GraphPortDomainVm, _pal: &Palette) -> Color {
    match domain {
        GraphPortDomainVm::Audio => Color::rgb(0xD9, 0x5F, 0x43), // Coral
        GraphPortDomainVm::Event => Color::rgb(0xD4, 0x9B, 0x2A), // Gold
        GraphPortDomainVm::Control => Color::rgb(0x2A, 0x9D, 0x8F), // Teal
    }
}

#[derive(Clone, Debug)]
pub struct GraphPortLayout {
    pub widget_id: WidgetId,
    pub node_id: Option<u64>,
    pub port_key: String,
    pub label: String,
    pub is_output: bool,
    pub domain: GraphPortDomainVm,
    pub center: Point,
    pub hit_rect: Rect,
}

#[derive(Clone, Debug)]
pub struct GraphNodeLayout {
    pub node_id: u64,
    pub label: String,
    pub kind: String,
    pub rect: Rect,
    pub header_rect: Rect,
    pub delete_btn: Rect,
    pub world_x: f32,
    pub world_y: f32,
    pub params: Vec<(String, f32)>,
    pub show_params: bool,
}

#[derive(Clone, Debug)]
pub struct GraphWireLayout {
    pub wire_id: u64,
    pub from: Point,
    pub to: Point,
    pub mid_rect: Rect,
    pub amount: f32,
    pub domain: GraphPortDomainVm,
}

#[derive(Clone, Debug)]
pub struct ModularGraphLayout {
    pub owner_device_id: u64,
    pub rect: Rect,
    pub toolbar: Rect,
    pub back_btn: Rect,
    pub auto_layout_btn: Rect,
    pub add_btns: Vec<(usize, Rect)>,
    pub canvas: Rect,
    pub scale: f32,
    pub origin: Point,
    pub nodes: Vec<GraphNodeLayout>,
    pub ports: Vec<GraphPortLayout>,
    pub wires: Vec<GraphWireLayout>,
}

#[derive(Clone, Debug, Default)]
pub struct ModularGraphInteraction {
    pub connecting: Option<PendingGraphWire>,
    pub dragging_node: Option<DraggingGraphNode>,
}

#[derive(Clone, Debug)]
pub struct PendingGraphWire {
    pub owner_device_id: u64,
    pub from_node: Option<u64>,
    pub from_port: String,
    pub from_pos: Point,
    pub domain: GraphPortDomainVm,
    pub cursor_pos: Point,
}

#[derive(Clone, Debug)]
pub struct DraggingGraphNode {
    pub owner_device_id: u64,
    pub node_id: u64,
    pub start_world: Point,
    pub start_pointer: Point,
    pub current_world: Point,
}

fn rail_width(canvas_w: f32) -> f32 {
    68.0_f32
        .min(canvas_w * 0.12)
        .max(44.0_f32.min(canvas_w * 0.25))
}

pub fn layout_modular_graph(rect: Rect, graph: &DeviceGraphVm) -> ModularGraphLayout {
    let toolbar = Rect::new(rect.x, rect.y, rect.width, 28.0);
    let back_btn = Rect::new(toolbar.x + 6.0, toolbar.y + 3.0, 92.0, 22.0);
    let auto_layout_btn = if toolbar.width >= 380.0 {
        Rect::new(back_btn.right() + 6.0, toolbar.y + 3.0, 68.0, 22.0)
    } else {
        Rect::ZERO
    };
    let left_anchor = if auto_layout_btn.width > 0.0 {
        auto_layout_btn.right()
    } else {
        back_btn.right()
    };

    let mut add_btns = Vec::new();
    let mut rx = toolbar.right() - 6.0;
    for (idx, (lbl, _)) in GRAPH_QUICK_MODULES.iter().enumerate().rev() {
        let bw = if lbl.len() > 7 { 66.0 } else { 54.0 };
        if rx - bw < left_anchor + 140.0 {
            break;
        }
        rx -= bw;
        add_btns.push((idx, Rect::new(rx, toolbar.y + 3.0, bw, 22.0)));
        rx -= 5.0;
    }
    add_btns.reverse();

    let canvas = Rect::new(
        rect.x,
        toolbar.bottom(),
        rect.width,
        (rect.height - toolbar.height).max(40.0),
    );

    let rail_w = rail_width(canvas.width);
    let rail_gap = if canvas.width < 600.0 { 12.0 } else { 20.0 };
    let inner_x = canvas.x + rail_w + rail_gap;
    let inner_right = (canvas.right() - rail_w - rail_gap).max(inner_x + 80.0);
    let inner_w = (inner_right - inner_x).max(80.0);
    let inner_y = canvas.y + 8.0;
    let inner_bottom = (canvas.bottom() - 6.0).max(inner_y + 48.0);
    let inner_h = (inner_bottom - inner_y).max(48.0);

    let compact_v = inner_h < 230.0;
    let header_h = if compact_v { 20.0 } else { 22.0 };
    let row_step = if compact_v { 14.0 } else { 16.0 };
    let param_step = if compact_v { 12.0 } else { 13.0 };
    let base_nw = (144.0 * (inner_w / 680.0).clamp(0.68, 1.0)).clamp(64.0, inner_w.min(144.0));
    let desired_cols = if graph.nodes.len() <= 3 {
        graph.nodes.len().max(1)
    } else if inner_w >= 4.0 * 78.0 + 3.0 * 18.0 {
        4
    } else {
        3.min(graph.nodes.len().max(1))
    };
    let max_nw_for_cols =
        ((inner_w - (desired_cols.saturating_sub(1) as f32) * 18.0) / desired_cols as f32).floor();
    let nw = if desired_cols >= 2 && base_nw > max_nw_for_cols {
        max_nw_for_cols.clamp(56.0, base_nw)
    } else {
        base_nw
    };

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for n in &graph.nodes {
        min_x = min_x.min(n.x);
        min_y = min_y.min(n.y);
        max_x = max_x.max(n.x);
        max_y = max_y.max(n.y);
    }
    if !min_x.is_finite() {
        min_x = 0.0;
        min_y = 0.0;
        max_x = 0.0;
        max_y = 0.0;
    }

    let node_heights: Vec<f32> = graph
        .nodes
        .iter()
        .map(|n| {
            let rows = n.inputs.len().max(n.outputs.len()).max(1);
            let param_rows = n.params.len().min(2);
            let base_h = header_h
                + rows as f32 * row_step
                + if param_rows > 0 {
                    3.0 + param_rows as f32 * param_step + 3.0
                } else {
                    4.0
                };
            base_h.min(inner_h.max(44.0))
        })
        .collect();

    let max_bottom_nh = graph
        .nodes
        .iter()
        .zip(node_heights.iter())
        .filter(|(n, _)| n.y >= max_y - 1.0)
        .map(|(_, &h)| h)
        .fold(64.0_f32, f32::max);

    let world_dx = (max_x - min_x).max(0.0);
    let world_dy = (max_y - min_y).max(0.0);
    let scale_x = if world_dx > 1.0 {
        ((inner_w - nw).max(0.0) / world_dx).clamp(0.42, 1.0)
    } else {
        1.0
    };
    let scale_y = if world_dy > 1.0 {
        ((inner_h - max_bottom_nh).max(0.0) / world_dy).clamp(0.65, 1.25)
    } else {
        1.0
    };
    let origin = Point::new(inner_x - min_x * scale_x, inner_y - min_y * scale_y);

    let mut ports = Vec::new();
    let mut nodes = Vec::with_capacity(graph.nodes.len());

    // Suite boundary input ports (left rail, act as source outputs inside the suite).
    let in_count = graph.suite_inputs.len().max(1);
    let in_step = (canvas.height / (in_count + 1) as f32).clamp(20.0, 44.0);
    for (idx, p) in graph.suite_inputs.iter().enumerate() {
        let cy = canvas.y + in_step * (idx + 1) as f32;
        let cx = canvas.x + rail_w - 8.0;
        ports.push(GraphPortLayout {
            widget_id: port_widget_id(None, true, idx),
            node_id: None,
            port_key: p.key.clone(),
            label: p.label.clone(),
            is_output: true,
            domain: p.domain,
            center: Point::new(cx, cy),
            hit_rect: Rect::new(cx - 8.0, cy - 8.0, 16.0, 16.0),
        });
    }

    // Suite boundary output ports (right rail, act as sink inputs inside the suite).
    let out_count = graph.suite_outputs.len().max(1);
    let out_step = (canvas.height / (out_count + 1) as f32).clamp(20.0, 44.0);
    for (idx, p) in graph.suite_outputs.iter().enumerate() {
        let cy = canvas.y + out_step * (idx + 1) as f32;
        let cx = canvas.right() - rail_w + 8.0;
        ports.push(GraphPortLayout {
            widget_id: port_widget_id(None, false, idx),
            node_id: None,
            port_key: p.key.clone(),
            label: p.label.clone(),
            is_output: false,
            domain: p.domain,
            center: Point::new(cx, cy),
            hit_rect: Rect::new(cx - 8.0, cy - 8.0, 16.0, 16.0),
        });
    }

    // Initial screen coordinates for internal nodes, preserving world order.
    let mut placed_rects: Vec<Rect> = graph
        .nodes
        .iter()
        .zip(node_heights.iter())
        .map(|(n, &nh)| {
            let nx = (origin.x + n.x * scale_x).clamp(inner_x, (inner_right - nw).max(inner_x));
            let ny = (origin.y + n.y * scale_y).clamp(inner_y, (inner_bottom - nh).max(inner_y));
            Rect::new(nx, ny, nw, nh)
        })
        .collect();

    // Resolve node-to-node / port-clearance collisions inside inner bounds.
    const PORT_GAP_X: f32 = 18.0;
    let node_gap_y: f32 = if compact_v && graph.nodes.len() >= 8 {
        6.0
    } else {
        8.0
    };
    let mut order: Vec<usize> = (0..placed_rects.len()).collect();
    order.sort_by(|&a, &b| {
        graph.nodes[a]
            .y
            .total_cmp(&graph.nodes[b].y)
            .then_with(|| graph.nodes[a].x.total_cmp(&graph.nodes[b].x))
    });

    let fits_bounds = |r: Rect| -> bool {
        r.x >= inner_x - 0.5
            && r.right() <= inner_right + 0.5
            && r.y >= inner_y - 0.5
            && r.bottom() <= inner_bottom + 0.5
    };
    let collides_placed = |r: Rect, placed: &[usize], rects: &[Rect]| -> bool {
        placed.iter().any(|&i| {
            let other = rects[i];
            r.x < other.right() + PORT_GAP_X
                && r.right() + PORT_GAP_X > other.x
                && r.y < other.bottom() + node_gap_y
                && r.bottom() + node_gap_y > other.y
        })
    };

    let mut needs_compact_pack = false;
    for oi in 0..order.len() {
        let j = order[oi];
        let cur = placed_rects[j];
        let placed = &order[..oi];
        if fits_bounds(cur) && !collides_placed(cur, placed, &placed_rects) {
            continue;
        }
        let max_cx = (inner_right - cur.width).max(inner_x);
        let max_cy = (inner_bottom - cur.height).max(inner_y);
        let mut cand_xs = vec![cur.x.clamp(inner_x, max_cx), inner_x];
        let mut cand_ys = vec![cur.y.clamp(inner_y, max_cy), inner_y];
        for &i in placed {
            let other = placed_rects[i];
            let rx = other.right() + PORT_GAP_X;
            if rx + cur.width <= inner_right + 0.5 {
                cand_xs.push(rx);
            }
            let by = other.bottom() + node_gap_y;
            if by + cur.height <= inner_bottom + 0.5 {
                cand_ys.push(by);
            }
        }
        cand_xs.sort_by(f32::total_cmp);
        cand_xs.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        cand_ys.sort_by(f32::total_cmp);
        cand_ys.dedup_by(|a, b| (*a - *b).abs() < 0.5);

        let mut found: Option<Rect> = None;
        for &cy in cand_ys.iter().filter(|&&y| y >= cur.y - 1.0) {
            for &cx in &cand_xs {
                let cand = Rect::new(cx, cy, cur.width, cur.height);
                if fits_bounds(cand) && !collides_placed(cand, placed, &placed_rects) {
                    found = Some(cand);
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        if found.is_none() {
            for &cy in &cand_ys {
                for &cx in &cand_xs {
                    let cand = Rect::new(cx, cy, cur.width, cur.height);
                    if fits_bounds(cand) && !collides_placed(cand, placed, &placed_rects) {
                        found = Some(cand);
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
        }
        if let Some(r) = found {
            placed_rects[j] = r;
        } else {
            needs_compact_pack = true;
            break;
        }
    }

    if needs_compact_pack && !graph.nodes.is_empty() {
        let max_cols = ((inner_w + PORT_GAP_X) / (56.0 + PORT_GAP_X))
            .floor()
            .max(1.0) as usize;
        let cols = desired_cols.clamp(1, max_cols.min(graph.nodes.len()));
        let pack_nw = ((inner_w - (cols.saturating_sub(1) as f32) * PORT_GAP_X) / cols as f32)
            .floor()
            .clamp(56.0, nw);
        let mut col_items: Vec<Vec<usize>> = vec![Vec::new(); cols];
        let mut col_heights: Vec<f32> = vec![0.0; cols];
        for &j in &order {
            let mut best_col = 0;
            for c in 1..cols {
                if col_heights[c] + 1.0 < col_heights[best_col] {
                    best_col = c;
                }
            }
            let nh = node_heights[j];
            if !col_items[best_col].is_empty() {
                col_heights[best_col] += node_gap_y;
            }
            col_heights[best_col] += nh;
            col_items[best_col].push(j);
        }
        for (c, items) in col_items.iter().enumerate() {
            if items.is_empty() {
                continue;
            }
            let col_x = inner_x + c as f32 * (pack_nw + PORT_GAP_X);
            let gaps = items.len().saturating_sub(1) as f32;
            let sum_nh: f32 = items.iter().map(|&j| node_heights[j]).sum();
            let gap_y = if gaps > 0.0 && sum_nh + gaps * node_gap_y > inner_h {
                ((inner_h - sum_nh) / gaps).clamp(4.0, node_gap_y)
            } else {
                node_gap_y
            };
            let avail_nh = (inner_h - gaps * gap_y).max(items.len() as f32 * 18.0);
            let min_nh = 24.0_f32.min(avail_nh / items.len() as f32);
            let slack_sum: f32 = items
                .iter()
                .map(|&j| (node_heights[j] - min_nh).max(0.0))
                .sum();
            let extra_avail = (avail_nh - items.len() as f32 * min_nh).max(0.0);
            let mut cy = inner_y;
            for &j in items {
                let nh = if sum_nh <= avail_nh {
                    node_heights[j]
                } else if slack_sum > 0.0 {
                    min_nh + extra_avail * ((node_heights[j] - min_nh).max(0.0) / slack_sum)
                } else {
                    min_nh + extra_avail / items.len() as f32
                };
                placed_rects[j] = Rect::new(col_x, cy, pack_nw, nh);
                cy += nh + gap_y;
            }
        }
    }

    // Internal module nodes + ports.
    for (idx, n) in graph.nodes.iter().enumerate() {
        let nr = placed_rects[idx];
        let rows = n.inputs.len().max(n.outputs.len()).max(1);
        let param_rows = n.params.len().min(2);
        let eff_header_h = header_h.min((nr.height * 0.45).max(14.0));
        let header_rect = Rect::new(nr.x, nr.y, (nr.width - 20.0).max(24.0), eff_header_h);
        let delete_btn = Rect::new(
            nr.right() - 18.0,
            nr.y + (eff_header_h - 14.0) * 0.5,
            14.0,
            14.0,
        );

        let bar_start_y = nr.bottom() - (param_rows as f32 * param_step) - 3.0;
        let port_area_top = header_rect.bottom();
        let port_avail_with_params = (bar_start_y - 2.0) - port_area_top;
        let show_params = param_rows > 0
            && bar_start_y >= port_area_top + 14.0
            && port_avail_with_params >= rows as f32 * 6.0
            && nr.width >= 64.0;
        let port_area_bottom = if show_params {
            bar_start_y - 2.0
        } else {
            nr.bottom() - 3.0
        };
        let port_avail = (port_area_bottom - port_area_top).max(1.0);
        let port_step = (port_avail / rows as f32).min(row_step);
        let hit_h = if rows > 1 {
            (port_step - 0.5)
                .clamp(1.0, 14.0)
                .min((port_step - 0.25).max(1.0))
        } else {
            port_avail.clamp(1.0, 14.0)
        };
        for (pidx, p) in n.inputs.iter().enumerate() {
            let cy = port_area_top + (pidx as f32 + 0.5) * port_step;
            let cx = nr.x;
            ports.push(GraphPortLayout {
                widget_id: port_widget_id(Some(n.id), false, pidx),
                node_id: Some(n.id),
                port_key: p.key.clone(),
                label: p.label.clone(),
                is_output: false,
                domain: p.domain,
                center: Point::new(cx, cy),
                hit_rect: Rect::new(cx - 8.0, cy - hit_h * 0.5, 16.0, hit_h),
            });
        }
        for (pidx, p) in n.outputs.iter().enumerate() {
            let cy = port_area_top + (pidx as f32 + 0.5) * port_step;
            let cx = nr.right();
            ports.push(GraphPortLayout {
                widget_id: port_widget_id(Some(n.id), true, pidx),
                node_id: Some(n.id),
                port_key: p.key.clone(),
                label: p.label.clone(),
                is_output: true,
                domain: p.domain,
                center: Point::new(cx, cy),
                hit_rect: Rect::new(cx - 8.0, cy - hit_h * 0.5, 16.0, hit_h),
            });
        }

        nodes.push(GraphNodeLayout {
            node_id: n.id,
            label: n.label.clone(),
            kind: n.kind.clone(),
            rect: nr,
            header_rect,
            delete_btn,
            world_x: n.x,
            world_y: n.y,
            params: n.params.iter().take(2).cloned().collect(),
            show_params,
        });
    }

    let find_port_pt = |node_id: Option<u64>, port_key: &str, is_output: bool| -> Option<Point> {
        ports
            .iter()
            .find(|p| p.node_id == node_id && p.is_output == is_output && p.port_key == port_key)
            .or_else(|| {
                ports
                    .iter()
                    .find(|p| p.node_id == node_id && p.is_output == is_output)
            })
            .map(|p| p.center)
    };

    let mut wires: Vec<GraphWireLayout> = Vec::with_capacity(graph.wires.len());
    const BADGE_SIZES: &[(f32, f32)] = &[(28.0, 14.0), (18.0, 14.0)];
    const CURVE_TS: &[f32] = &[0.5, 0.35, 0.65, 0.25, 0.75, 0.15, 0.85];
    for w in &graph.wires {
        let Some(from) = find_port_pt(w.from_node, &w.from_port, true) else {
            continue;
        };
        let Some(to) = find_port_pt(w.to_node, &w.to_port, false) else {
            continue;
        };
        let mut mid_rect = Rect::ZERO;
        'badge: for &(bw, bh) in BADGE_SIZES {
            for &t in CURVE_TS {
                let pt = bezier_cable_point(from, to, t);
                let candidate = Rect::new(pt.x - bw * 0.5, pt.y - bh * 0.5, bw, bh);
                let in_canvas = candidate.x >= canvas.x
                    && candidate.right() <= canvas.right()
                    && candidate.y >= canvas.y
                    && candidate.bottom() <= canvas.bottom();
                if !in_canvas {
                    continue;
                }
                let collides = ports.iter().any(|p| {
                    p.hit_rect.intersects(candidate)
                        || port_label_rect_with(&nodes, canvas.width, p).intersects(candidate)
                }) || nodes.iter().any(|n| {
                    n.rect.intersects(candidate)
                        || n.header_rect.intersects(candidate)
                        || n.delete_btn.intersects(candidate)
                }) || wires
                    .iter()
                    .any(|ow| !ow.mid_rect.is_empty() && ow.mid_rect.intersects(candidate));
                if !collides {
                    mid_rect = candidate;
                    break 'badge;
                }
            }
        }
        wires.push(GraphWireLayout {
            wire_id: w.id,
            from,
            to,
            mid_rect,
            amount: w.amount,
            domain: w.domain,
        });
    }

    ModularGraphLayout {
        owner_device_id: graph.owner_device_id,
        rect,
        toolbar,
        back_btn,
        auto_layout_btn,
        add_btns,
        canvas,
        scale: scale_x,
        origin,
        nodes,
        ports,
        wires,
    }
}

pub fn register_modular_graph_hits(layout: &ModularGraphLayout, hits: &mut HitStack) {
    hits.add(
        HitRegion::new(ID_GRAPH_CANVAS, layout.canvas, Sense::CLICK)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Default),
    );
    hits.add(
        HitRegion::new(ID_GRAPH_BACK_TO_SURFACE, layout.back_btn, Sense::CLICK)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
    );
    if !layout.auto_layout_btn.is_empty() {
        hits.add(
            HitRegion::new(ID_GRAPH_AUTO_LAYOUT, layout.auto_layout_btn, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    for &(idx, r) in &layout.add_btns {
        hits.add(
            HitRegion::new(ID_GRAPH_ADD_BASE.child(idx as u64), r, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    for w in &layout.wires {
        if !w.mid_rect.is_empty() {
            hits.add(
                HitRegion::new(
                    ID_GRAPH_WIRE_BASE.child(w.wire_id),
                    w.mid_rect,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .slop(SMALL_TARGET_SLOP),
            );
        }
    }
    for n in &layout.nodes {
        hits.add(
            HitRegion::new(
                ID_GRAPH_NODE_BASE.child(n.node_id),
                n.header_rect,
                Sense::CLICK | Sense::DRAG,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Grab),
        );
        hits.add(
            HitRegion::new(
                ID_GRAPH_NODE_DEL_BASE.child(n.node_id),
                n.delete_btn,
                Sense::CLICK,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .slop(SMALL_TARGET_SLOP),
        );
    }
    for p in &layout.ports {
        hits.add(
            HitRegion::new(p.widget_id, p.hit_rect, Sense::CLICK | Sense::DRAG)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Crosshair)
                .slop(SMALL_TARGET_SLOP),
        );
    }
}

fn port_label_rect_with(nodes: &[GraphNodeLayout], canvas_w: f32, p: &GraphPortLayout) -> Rect {
    let lbl_w = if let Some(nid) = p.node_id {
        nodes
            .iter()
            .find(|n| n.node_id == nid)
            .map_or(48.0, |n| ((n.rect.width - 20.0) * 0.5).clamp(14.0, 48.0))
    } else {
        (rail_width(canvas_w) - 16.0).clamp(20.0, 48.0)
    };
    let lbl_h = p.hit_rect.height;
    let lbl_y = p.center.y - lbl_h * 0.5;
    if p.is_output {
        Rect::new(p.center.x - lbl_w - 8.0, lbl_y, lbl_w, lbl_h)
    } else {
        Rect::new(p.center.x + 8.0, lbl_y, lbl_w, lbl_h)
    }
}

pub fn port_label_rect(layout: &ModularGraphLayout, p: &GraphPortLayout) -> Rect {
    port_label_rect_with(&layout.nodes, layout.canvas.width, p)
}

fn bezier_cable_controls(from: Point, to: Point) -> (Point, Point) {
    let dx = (to.x - from.x).abs().max(44.0) * 0.45;
    (Point::new(from.x + dx, from.y), Point::new(to.x - dx, to.y))
}

fn bezier_cable_point(from: Point, to: Point, t: f32) -> Point {
    let (c1, c2) = bezier_cable_controls(from, to);
    let u = 1.0 - t;
    let b0 = u * u * u;
    let b1 = 3.0 * u * u * t;
    let b2 = 3.0 * u * t * t;
    let b3 = t * t * t;
    Point::new(
        b0 * from.x + b1 * c1.x + b2 * c2.x + b3 * to.x,
        b0 * from.y + b1 * c1.y + b2 * c2.y + b3 * to.y,
    )
}

fn bezier_cable_path(from: Point, to: Point) -> PathData {
    let (c1, c2) = bezier_cable_controls(from, to);
    let mut path = PathData::new();
    path.move_to(from);
    path.cubic_to(c1, c2, to);
    path
}

pub fn paint_modular_graph(
    ctx: &mut PaintCtx<'_>,
    layout: &ModularGraphLayout,
    graph: &DeviceGraphVm,
    interaction: &ModularGraphInteraction,
    input: &InputState,
) {
    let pal = ctx.palette;
    draw_well_crafted(
        layout.rect,
        radius::CONTROL,
        Some(pal.well),
        pal,
        ctx.craft,
        ctx.cmds,
    );
    ctx.cmds.push(Command::PushClip(layout.rect));

    // Toolbar
    ctx.cmds.push(Command::Rect {
        rect: layout.toolbar,
        radius: 0.0,
        color: pal.sheet,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(layout.toolbar.x, layout.toolbar.bottom()),
        to: Point::new(layout.toolbar.right(), layout.toolbar.bottom()),
        width: 1.0,
        color: pal.line,
    });
    draw_pill_button(
        ctx,
        layout.back_btn,
        Some("← 返回层格"),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_GRAPH_BACK_TO_SURFACE, input),
    );
    if !layout.auto_layout_btn.is_empty() {
        draw_pill_button(
            ctx,
            layout.auto_layout_btn,
            Some("自动排布"),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_GRAPH_AUTO_LAYOUT, input),
        );
    }
    let left_title_x = if !layout.auto_layout_btn.is_empty() {
        layout.auto_layout_btn.right() + 10.0
    } else {
        layout.back_btn.right() + 10.0
    };
    let full_title = format!(
        "高级自由模组 · {} ({} 节点 · {} 连线)",
        graph.name,
        graph.nodes.len(),
        graph.wires.len()
    );
    let add_left = layout
        .add_btns
        .first()
        .map_or(layout.toolbar.right() - 8.0, |(_, r)| r.x - 8.0);
    let legend_w = 132.0;
    let title_w = (add_left - left_title_x - 4.0).max(40.0);
    let show_legend = title_w >= 260.0;
    let eff_title_w = if show_legend {
        title_w - legend_w - 8.0
    } else {
        title_w
    };
    let title = if ctx.text.measure(&full_title, &type_scale::LABEL_12).0 <= eff_title_w {
        full_title
    } else {
        let compact = format!(
            "{} · {}/{}",
            graph.name,
            graph.nodes.len(),
            graph.wires.len()
        );
        if ctx.text.measure(&compact, &type_scale::LABEL_12).0 <= eff_title_w {
            compact
        } else {
            graph.name.clone()
        }
    };
    ctx.text.draw_label(
        &title,
        &type_scale::LABEL_12,
        Rect::new(
            left_title_x,
            layout.toolbar.y,
            eff_title_w,
            layout.toolbar.height,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    let dot_step = 24.0;
    let dot_col = pal.line.with_alpha(0.35);
    let mut gy = layout.canvas.y + 12.0;
    while gy < layout.canvas.bottom() - 6.0 {
        let mut gx = layout.canvas.x + 14.0;
        while gx < layout.canvas.right() - 8.0 {
            ctx.cmds.push(Command::Circle {
                center: Point::new(gx, gy),
                radius: 0.9,
                color: dot_col,
            });
            gx += dot_step;
        }
        gy += dot_step;
    }
    if show_legend {
        let mut lx = left_title_x + eff_title_w + 6.0;
        let cy = layout.toolbar.center().y;
        for (domain, name) in [
            (GraphPortDomainVm::Audio, "音频"),
            (GraphPortDomainVm::Event, "音符"),
            (GraphPortDomainVm::Control, "调制"),
        ] {
            ctx.cmds.push(Command::Circle {
                center: Point::new(lx + 4.0, cy),
                radius: 3.0,
                color: domain_color(domain, pal),
            });
            ctx.text.draw_label(
                name,
                &type_scale::CAPTION_10,
                Rect::new(lx + 10.0, layout.toolbar.y, 28.0, layout.toolbar.height),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            lx += 42.0;
        }
    }
    for &(idx, r) in &layout.add_btns {
        let lbl = GRAPH_QUICK_MODULES[idx].0;
        draw_pill_button(
            ctx,
            r,
            Some(lbl),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_GRAPH_ADD_BASE.child(idx as u64), input),
        );
    }

    // Subtle architectural dot grid on canvas
    ctx.cmds.push(Command::PushClip(layout.canvas));
    let dot_col = pal.line.with_alpha(0.32);
    let mut gx = layout.canvas.x + 16.0;
    while gx < layout.canvas.right() - 8.0 {
        let mut gy = layout.canvas.y + 14.0;
        while gy < layout.canvas.bottom() - 8.0 {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(gx, gy, 1.5, 1.5),
                radius: 0.0,
                color: dot_col,
            });
            gy += 24.0;
        }
        gx += 24.0;
    }

    // Suite boundary rails (In on left, Out on right)
    let rail_w = rail_width(layout.canvas.width);
    let left_rail = Rect::new(
        layout.canvas.x,
        layout.canvas.y,
        rail_w,
        layout.canvas.height,
    );
    let right_rail = Rect::new(
        layout.canvas.right() - rail_w,
        layout.canvas.y,
        rail_w,
        layout.canvas.height,
    );
    for (rail, lbl) in [(left_rail, "输入"), (right_rail, "输出")] {
        ctx.cmds.push(Command::Rect {
            rect: rail,
            radius: 0.0,
            color: pal.sheet.with_alpha(0.62),
        });
        ctx.text.draw_label(
            lbl,
            &type_scale::CAPTION_10,
            Rect::new(rail.x + 4.0, rail.y + 4.0, rail.width - 8.0, 14.0),
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
    }

    // Bezier cables
    for w in &layout.wires {
        let wid = ID_GRAPH_WIRE_BASE.child(w.wire_id);
        let hovered = input.hovered() == Some(wid);
        let col = if hovered {
            pal.record
        } else {
            domain_color(w.domain, pal)
        };
        let mut stroke = StrokeStyle::new(
            if hovered { 2.6 } else { 1.8 },
            col.with_alpha(if hovered { 0.96 } else { 0.82 }),
        );
        stroke.cap = LineCapStyle::Round;
        ctx.cmds.push(Command::Path {
            path: std::sync::Arc::new(bezier_cable_path(w.from, w.to)),
            fill: None,
            stroke: Some(stroke),
        });
        if !w.mid_rect.is_empty() && (hovered || (w.amount - 1.0).abs() > 0.01) {
            ctx.cmds.push(Command::RoundedRect {
                rect: w.mid_rect,
                radii: [radius::CHIP; 4],
                fill: pal.raised,
                border_width: 1.0,
                border_color: col,
            });
            let txt = if hovered {
                "断开".to_owned()
            } else {
                let full = format!("{:+.2}", w.amount);
                if ctx.text.measure(&full, &type_scale::CAPTION_10).0 <= w.mid_rect.width - 2.0 {
                    full
                } else {
                    full.replacen("0.", ".", 1)
                }
            };
            ctx.text.draw_label(
                &txt,
                &type_scale::CAPTION_10,
                w.mid_rect,
                TextAlign::Center,
                if hovered { pal.record } else { pal.ink },
                ctx.cmds,
            );
        }
    }

    // Internal module nodes
    for n in &layout.nodes {
        let hovered = input.hovered() == Some(ID_GRAPH_NODE_BASE.child(n.node_id));
        draw_sheet(
            n.rect,
            radius::CONTROL,
            Some(pal.sheet),
            pal,
            ctx.craft,
            ctx.cmds,
        );
        ctx.cmds.push(Command::Outline {
            rect: n.rect,
            radius: radius::CONTROL,
            width: if hovered { 1.5 } else { 1.0 },
            color: if hovered { pal.select } else { pal.line_strong },
        });
        ctx.cmds.push(Command::PushRoundedClip {
            rect: n.rect,
            radius: radius::CONTROL,
        });
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(
                n.rect.x,
                n.header_rect.y,
                n.rect.width,
                n.header_rect.height,
            ),
            radius: 0.0,
            color: pal.raised,
        });
        ctx.cmds.push(Command::Line {
            from: Point::new(n.rect.x, n.header_rect.bottom()),
            to: Point::new(n.rect.right(), n.header_rect.bottom()),
            width: 1.0,
            color: pal.line,
        });
        ctx.text.draw_label(
            &n.label,
            &type_scale::SMALL_10_5,
            Rect::new(
                n.header_rect.x + 6.0,
                n.header_rect.y,
                (n.delete_btn.x - n.header_rect.x - 8.0).max(20.0),
                n.header_rect.height,
            ),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        let del_hov = input.hovered() == Some(ID_GRAPH_NODE_DEL_BASE.child(n.node_id));
        draw_icon(
            Icon::Close,
            n.delete_btn.inflate(-2.0),
            if del_hov { pal.record } else { pal.muted },
            ctx.cmds,
        );

        let compact_v = (layout.canvas.height - 14.0) < 230.0;
        let param_step = if compact_v { 12.0 } else { 13.0 };
        let bar_start_y = n.rect.bottom() - (n.params.len() as f32 * param_step) - 3.0;
        if n.show_params {
            for (p_idx, (pkey, pval)) in n.params.iter().enumerate() {
                let py = bar_start_y + p_idx as f32 * param_step;
                let bar_r = Rect::new(n.rect.x + 6.0, py + 1.0, n.rect.width - 12.0, 10.0);
                ctx.cmds.push(Command::RoundedRect {
                    rect: bar_r,
                    radii: [2.5; 4],
                    fill: pal.well,
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                });
                let fill_w = (bar_r.width * pval.clamp(0.0, 1.0)).max(2.0);
                ctx.cmds.push(Command::RoundedRect {
                    rect: Rect::new(bar_r.x, bar_r.y, fill_w, bar_r.height),
                    radii: [2.5; 4],
                    fill: pal.select.with_alpha(0.24),
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                });
                let pct = (pval.clamp(0.0, 1.0) * 100.0).round() as i32;
                let mut bar_lbl = format!("{pkey} {pct}%");
                let max_lbl_w = (bar_r.width - 6.0).max(16.0);
                if ctx.text.measure(&bar_lbl, &type_scale::CAPTION_10).0 > max_lbl_w {
                    let short_key = pkey.split('_').next().unwrap_or(pkey);
                    bar_lbl = format!("{short_key} {pct}%");
                }
                ctx.text.draw_label(
                    &bar_lbl,
                    &type_scale::CAPTION_10,
                    Rect::new(bar_r.x + 3.0, bar_r.y - 1.0, max_lbl_w, 11.0),
                    TextAlign::Start,
                    pal.sub,
                    ctx.cmds,
                );
            }
        }
        ctx.cmds.push(Command::PopClip);
    }

    // Ports + labels
    for p in &layout.ports {
        let hovered = input.hovered() == Some(p.widget_id);
        let col = domain_color(p.domain, pal);
        ctx.cmds.push(Command::Circle {
            center: p.center,
            radius: if hovered { 5.5 } else { 4.2 },
            color: col,
        });
        ctx.cmds.push(Command::Circle {
            center: p.center,
            radius: 1.8,
            color: pal.sheet,
        });
        let lbl_rect = port_label_rect(layout, p);
        ctx.text.draw_label(
            &p.label,
            &type_scale::CAPTION_10,
            lbl_rect,
            if p.is_output {
                TextAlign::End
            } else {
                TextAlign::Start
            },
            pal.sub,
            ctx.cmds,
        );
    }

    // Live cable preview while dragging port -> port
    if let Some(pending) = &interaction.connecting {
        if pending.owner_device_id == layout.owner_device_id {
            let col = domain_color(pending.domain, pal);
            let mut stroke = StrokeStyle::new(2.4, col);
            stroke.cap = LineCapStyle::Round;
            ctx.cmds.push(Command::Path {
                path: std::sync::Arc::new(bezier_cable_path(pending.from_pos, pending.cursor_pos)),
                fill: None,
                stroke: Some(stroke),
            });
        }
    }

    ctx.cmds.push(Command::PopClip);
    ctx.cmds.push(Command::PopClip);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{GraphNodeVm, GraphPortVm, GraphWireVm};
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};

    #[test]
    fn modular_graph_layout_hits_and_paint_cover_all_domains() {
        let graph = DeviceGraphVm {
            owner_device_id: 42,
            name: "Ladder 24".into(),
            suite_inputs: vec![GraphPortVm {
                key: "in".into(),
                label: "in".into(),
                is_output: false,
                domain: GraphPortDomainVm::Audio,
            }],
            suite_outputs: vec![GraphPortVm {
                key: "out".into(),
                label: "out".into(),
                is_output: true,
                domain: GraphPortDomainVm::Audio,
            }],
            nodes: vec![
                GraphNodeVm {
                    id: 1,
                    kind: "purloom.lfo".into(),
                    label: "Lfo".into(),
                    x: 80.0,
                    y: 20.0,
                    inputs: vec![],
                    outputs: vec![GraphPortVm {
                        key: "out".into(),
                        label: "out".into(),
                        is_output: true,
                        domain: GraphPortDomainVm::Control,
                    }],
                    params: vec![("rate".into(), 0.45)],
                },
                GraphNodeVm {
                    id: 2,
                    kind: "purloom.lowpass".into(),
                    label: "Lowpass".into(),
                    x: 260.0,
                    y: 20.0,
                    inputs: vec![
                        GraphPortVm {
                            key: "in".into(),
                            label: "in".into(),
                            is_output: false,
                            domain: GraphPortDomainVm::Audio,
                        },
                        GraphPortVm {
                            key: "cutoff".into(),
                            label: "cutoff".into(),
                            is_output: false,
                            domain: GraphPortDomainVm::Control,
                        },
                    ],
                    outputs: vec![GraphPortVm {
                        key: "out".into(),
                        label: "out".into(),
                        is_output: true,
                        domain: GraphPortDomainVm::Audio,
                    }],
                    params: vec![("cutoff".into(), 0.58)],
                },
            ],
            wires: vec![
                GraphWireVm {
                    id: 10,
                    from_node: None,
                    from_port: "in".into(),
                    to_node: Some(2),
                    to_port: "in".into(),
                    amount: 1.0,
                    domain: GraphPortDomainVm::Audio,
                },
                GraphWireVm {
                    id: 11,
                    from_node: Some(1),
                    from_port: "out".into(),
                    to_node: Some(2),
                    to_port: "cutoff".into(),
                    amount: 0.35,
                    domain: GraphPortDomainVm::Control,
                },
                GraphWireVm {
                    id: 12,
                    from_node: Some(2),
                    from_port: "out".into(),
                    to_node: None,
                    to_port: "out".into(),
                    amount: 1.0,
                    domain: GraphPortDomainVm::Audio,
                },
            ],
            exposed_keys: vec!["cutoff".into(), "q".into()],
        };
        let rect = Rect::new(0.0, 0.0, 920.0, 220.0);
        let layout = layout_modular_graph(rect, &graph);
        assert_eq!(layout.nodes.len(), 2);
        assert_eq!(layout.wires.len(), 3);
        let mut hits = HitStack::new();
        hits.begin_frame();
        register_modular_graph_hits(&layout, &mut hits);
        assert!(hits.get(ID_GRAPH_BACK_TO_SURFACE).is_some());
        assert!(hits.get(ID_GRAPH_WIRE_BASE.child(11)).is_some());
        assert!(hits.get(ID_GRAPH_NODE_BASE.child(2)).is_some());

        let mut text = TextEngine::bundled_only();
        let input = InputState::new();
        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            paint_modular_graph(
                &mut ctx,
                &layout,
                &graph,
                &ModularGraphInteraction::default(),
                &input,
            );
            assert!(cmds.iter().any(|c| matches!(c, Command::Path { .. })));
        }
    }

    #[test]
    fn wavetable_synth_layout_has_zero_port_and_label_overlaps_across_widths() {
        let port = |k: &str, is_output: bool, domain: GraphPortDomainVm| GraphPortVm {
            key: k.into(),
            label: k.into(),
            is_output,
            domain,
        };
        let graph = DeviceGraphVm {
            owner_device_id: 30,
            name: "Wavetable Synth".into(),
            suite_inputs: vec![port("notes", false, GraphPortDomainVm::Event)],
            suite_outputs: vec![port("audio_out", true, GraphPortDomainVm::Audio)],
            nodes: vec![
                GraphNodeVm {
                    id: 1,
                    kind: "purloom.note".into(),
                    label: "Note".into(),
                    x: 110.0,
                    y: 24.0,
                    inputs: vec![port("events", false, GraphPortDomainVm::Event)],
                    outputs: vec![
                        port("pitch", true, GraphPortDomainVm::Control),
                        port("gate", true, GraphPortDomainVm::Control),
                        port("velocity", true, GraphPortDomainVm::Control),
                    ],
                    params: vec![("voices".into(), 0.11)],
                },
                GraphNodeVm {
                    id: 2,
                    kind: "purloom.wavetable-osc".into(),
                    label: "Wavetable Osc".into(),
                    x: 314.0,
                    y: 24.0,
                    inputs: vec![
                        port("pitch", false, GraphPortDomainVm::Control),
                        port("gain", false, GraphPortDomainVm::Control),
                        port("morph", false, GraphPortDomainVm::Control),
                    ],
                    outputs: vec![port("out", true, GraphPortDomainVm::Audio)],
                    params: vec![("bank".into(), 0.0), ("detune".into(), 0.14)],
                },
                GraphNodeVm {
                    id: 3,
                    kind: "purloom.adsr".into(),
                    label: "Adsr".into(),
                    x: 518.0,
                    y: 24.0,
                    inputs: vec![port("gate", false, GraphPortDomainVm::Event)],
                    outputs: vec![port("env", true, GraphPortDomainVm::Control)],
                    params: vec![("attack".into(), 0.17), ("decay".into(), 0.5)],
                },
                GraphNodeVm {
                    id: 4,
                    kind: "purloom.lfo".into(),
                    label: "Lfo".into(),
                    x: 722.0,
                    y: 24.0,
                    inputs: vec![port("in", false, GraphPortDomainVm::Audio)],
                    outputs: vec![port("out", true, GraphPortDomainVm::Control)],
                    params: vec![("rate".into(), 0.5)],
                },
                GraphNodeVm {
                    id: 5,
                    kind: "purloom.audio-math".into(),
                    label: "Audio Math".into(),
                    x: 110.0,
                    y: 126.0,
                    inputs: vec![
                        port("a", false, GraphPortDomainVm::Audio),
                        port("b", false, GraphPortDomainVm::Audio),
                    ],
                    outputs: vec![port("out", true, GraphPortDomainVm::Audio)],
                    params: vec![("clamp_mode".into(), 1.0), ("op".into(), 0.4)],
                },
                GraphNodeVm {
                    id: 6,
                    kind: "purloom.stereo-voice-sum".into(),
                    label: "Stereo Voice Sum".into(),
                    x: 314.0,
                    y: 126.0,
                    inputs: vec![port("in", false, GraphPortDomainVm::Audio)],
                    outputs: vec![port("out", true, GraphPortDomainVm::Audio)],
                    params: vec![],
                },
            ],
            wires: vec![
                GraphWireVm {
                    id: 10,
                    from_node: None,
                    from_port: "notes".into(),
                    to_node: Some(1),
                    to_port: "events".into(),
                    amount: 1.0,
                    domain: GraphPortDomainVm::Event,
                },
                GraphWireVm {
                    id: 11,
                    from_node: Some(1),
                    from_port: "pitch".into(),
                    to_node: Some(2),
                    to_port: "pitch".into(),
                    amount: 1.0,
                    domain: GraphPortDomainVm::Control,
                },
                GraphWireVm {
                    id: 16,
                    from_node: Some(4),
                    from_port: "out".into(),
                    to_node: Some(2),
                    to_port: "morph".into(),
                    amount: 0.15,
                    domain: GraphPortDomainVm::Control,
                },
                GraphWireVm {
                    id: 18,
                    from_node: Some(6),
                    from_port: "out".into(),
                    to_node: None,
                    to_port: "audio_out".into(),
                    amount: 1.0,
                    domain: GraphPortDomainVm::Audio,
                },
            ],
            exposed_keys: vec!["bank".into(), "morph".into()],
        };

        for (w, h) in [
            (374.0, 254.0),
            (417.0, 254.0),
            (540.0, 254.0),
            (668.0, 254.0),
            (828.0, 254.0),
            (1308.0, 254.0),
        ] {
            let layout = layout_modular_graph(Rect::new(0.0, 0.0, w, h), &graph);
            for (i, a) in layout.nodes.iter().enumerate() {
                assert!(
                    a.rect.x >= layout.canvas.x
                        && a.rect.right() <= layout.canvas.right()
                        && a.rect.y >= layout.canvas.y
                        && a.rect.bottom() <= layout.canvas.bottom(),
                    "node {} out of canvas bounds at {w}x{h}: {:?} vs {:?}",
                    a.label,
                    a.rect,
                    layout.canvas
                );
                for b in &layout.nodes[i + 1..] {
                    assert!(
                        !a.rect.intersects(b.rect),
                        "node overlap at {w}x{h}: {} {:?} vs {} {:?}",
                        a.label,
                        a.rect,
                        b.label,
                        b.rect
                    );
                }
                if !a.params.is_empty() {
                    let compact_v = (layout.canvas.height - 14.0) < 230.0;
                    let param_step = if compact_v { 12.0 } else { 13.0 };
                    let bar_start_y = a.rect.bottom() - (a.params.len() as f32 * param_step) - 3.0;
                    assert!(
                        bar_start_y >= a.header_rect.bottom() + 14.0,
                        "param bars hidden at {w}x{h} for {}: bar_start_y={bar_start_y}, hdr_bot={}",
                        a.label,
                        a.header_rect.bottom()
                    );
                }
            }
            for (i, pa) in layout.ports.iter().enumerate() {
                let la = port_label_rect(&layout, pa);
                for pb in &layout.ports[i + 1..] {
                    assert!(
                        !pa.hit_rect.intersects(pb.hit_rect),
                        "port hit_rect overlap at {w}x{h}: ({:?},{}) {:?} vs ({:?},{}) {:?}",
                        pa.node_id,
                        pa.port_key,
                        pa.hit_rect,
                        pb.node_id,
                        pb.port_key,
                        pb.hit_rect
                    );
                    let lb = port_label_rect(&layout, pb);
                    assert!(
                        !la.intersects(lb),
                        "port label overlap at {w}x{h}: ({:?},{}) {:?} vs ({:?},{}) {:?}",
                        pa.node_id,
                        pa.port_key,
                        la,
                        pb.node_id,
                        pb.port_key,
                        lb
                    );
                }
            }
        }
    }

    #[test]
    fn zero_param_multi_port_and_nine_node_graphs_fit_canvas_without_overlaps() {
        let port = |k: &str, is_output: bool, domain: GraphPortDomainVm| GraphPortVm {
            key: k.into(),
            label: k.into(),
            is_output,
            domain,
        };
        let node = |id: u64,
                    label: &str,
                    col: f32,
                    row: f32,
                    ins: Vec<GraphPortVm>,
                    outs: Vec<GraphPortVm>,
                    params: Vec<(&str, f32)>| GraphNodeVm {
            id,
            kind: format!("purloom.{label}"),
            label: label.into(),
            x: 110.0 + col * 204.0,
            y: 24.0 + row * 102.0,
            inputs: ins,
            outputs: outs,
            params: params.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        };
        let graph = DeviceGraphVm {
            owner_device_id: 200,
            name: "Basic Synth".into(),
            suite_inputs: vec![port("notes", false, GraphPortDomainVm::Event)],
            suite_outputs: vec![port("audio_out", true, GraphPortDomainVm::Audio)],
            nodes: vec![
                node(
                    1,
                    "Note",
                    0.0,
                    0.0,
                    vec![port("events", false, GraphPortDomainVm::Event)],
                    vec![
                        port("pitch", true, GraphPortDomainVm::Control),
                        port("gate", true, GraphPortDomainVm::Control),
                        port("velocity", true, GraphPortDomainVm::Control),
                    ],
                    vec![("voices", 0.11)],
                ),
                node(
                    2,
                    "Osc",
                    1.0,
                    0.0,
                    vec![port("pitch", false, GraphPortDomainVm::Control)],
                    vec![port("out", true, GraphPortDomainVm::Audio)],
                    vec![("wave", 0.33)],
                ),
                node(
                    3,
                    "Lowpass",
                    2.0,
                    0.0,
                    vec![
                        port("in", false, GraphPortDomainVm::Audio),
                        port("cutoff", false, GraphPortDomainVm::Control),
                    ],
                    vec![port("out", true, GraphPortDomainVm::Audio)],
                    vec![("cutoff", 0.57)],
                ),
                node(
                    4,
                    "Vca1",
                    3.0,
                    0.0,
                    vec![
                        port("in", false, GraphPortDomainVm::Audio),
                        port("gain", false, GraphPortDomainVm::Control),
                    ],
                    vec![port("out", true, GraphPortDomainVm::Audio)],
                    vec![],
                ),
                node(
                    5,
                    "Adsr",
                    0.0,
                    1.0,
                    vec![port("gate", false, GraphPortDomainVm::Event)],
                    vec![port("env", true, GraphPortDomainVm::Control)],
                    vec![("attack", 0.17), ("decay", 0.5)],
                ),
                node(
                    6,
                    "Lfo",
                    1.0,
                    1.0,
                    vec![port("in", false, GraphPortDomainVm::Audio)],
                    vec![port("out", true, GraphPortDomainVm::Control)],
                    vec![("rate", 0.62)],
                ),
                node(
                    7,
                    "Math",
                    2.0,
                    1.0,
                    vec![
                        port("a", false, GraphPortDomainVm::Control),
                        port("b", false, GraphPortDomainVm::Control),
                    ],
                    vec![port("out", true, GraphPortDomainVm::Control)],
                    vec![("op", 0.4), ("scale", 0.52)],
                ),
                node(
                    8,
                    "Vca2",
                    3.0,
                    1.0,
                    vec![
                        port("in", false, GraphPortDomainVm::Audio),
                        port("gain", false, GraphPortDomainVm::Control),
                    ],
                    vec![port("out", true, GraphPortDomainVm::Audio)],
                    vec![],
                ),
                node(
                    9,
                    "Voice Sum",
                    0.0,
                    2.0,
                    vec![port("in", false, GraphPortDomainVm::Audio)],
                    vec![port("out", true, GraphPortDomainVm::Audio)],
                    vec![],
                ),
            ],
            wires: vec![],
            exposed_keys: vec![],
        };

        for (w, h) in [
            (374.0, 254.0),
            (417.0, 254.0),
            (540.0, 254.0),
            (668.0, 254.0),
            (828.0, 254.0),
            (1308.0, 254.0),
        ] {
            let layout = layout_modular_graph(Rect::new(0.0, 0.0, w, h), &graph);
            for (i, a) in layout.nodes.iter().enumerate() {
                assert!(
                    a.rect.x >= layout.canvas.x
                        && a.rect.right() <= layout.canvas.right()
                        && a.rect.y >= layout.canvas.y
                        && a.rect.bottom() <= layout.canvas.bottom(),
                    "node {} out of canvas at {w}x{h}: {:?} vs {:?}",
                    a.label,
                    a.rect,
                    layout.canvas
                );
                for b in &layout.nodes[i + 1..] {
                    assert!(
                        !a.rect.intersects(b.rect),
                        "node overlap at {w}x{h}: {} {:?} vs {} {:?}",
                        a.label,
                        a.rect,
                        b.label,
                        b.rect
                    );
                }
            }
            for (i, pa) in layout.ports.iter().enumerate() {
                let la = port_label_rect(&layout, pa);
                for pb in &layout.ports[i + 1..] {
                    assert!(
                        !pa.hit_rect.intersects(pb.hit_rect),
                        "port hit_rect overlap at {w}x{h}: ({:?},{}) {:?} vs ({:?},{}) {:?}",
                        pa.node_id,
                        pa.port_key,
                        pa.hit_rect,
                        pb.node_id,
                        pb.port_key,
                        pb.hit_rect
                    );
                    let lb = port_label_rect(&layout, pb);
                    assert!(
                        !la.intersects(lb),
                        "port label overlap at {w}x{h}: ({:?},{}) {:?} vs ({:?},{}) {:?}",
                        pa.node_id,
                        pa.port_key,
                        la,
                        pb.node_id,
                        pb.port_key,
                        lb
                    );
                }
            }
        }
    }

    #[test]
    fn nine_node_four_port_with_and_without_params_has_zero_overlaps_or_intrusion() {
        let port = |k: &str, is_output: bool, domain: GraphPortDomainVm| GraphPortVm {
            key: k.into(),
            label: k.into(),
            is_output,
            domain,
        };
        let make_synth9x4 = |with_params: bool| -> DeviceGraphVm {
            let mut nodes = Vec::new();
            let mut wires = Vec::new();
            for i in 0..9_u64 {
                let id = 100 + i;
                let col = (i % 3) as f32;
                let row = (i / 3) as f32;
                let params = if with_params {
                    vec![("attack".into(), 0.25), ("decay".into(), 0.6)]
                } else {
                    vec![]
                };
                nodes.push(GraphNodeVm {
                    id,
                    kind: "purloom.stress".into(),
                    label: format!("Mod{i}"),
                    x: 80.0 + col * 204.0,
                    y: 20.0 + row * 110.0,
                    inputs: vec![
                        port("in_a", false, GraphPortDomainVm::Audio),
                        port("in_b", false, GraphPortDomainVm::Control),
                        port("in_c", false, GraphPortDomainVm::Control),
                        port("in_d", false, GraphPortDomainVm::Event),
                    ],
                    outputs: vec![
                        port("out_a", true, GraphPortDomainVm::Audio),
                        port("out_b", true, GraphPortDomainVm::Control),
                        port("out_c", true, GraphPortDomainVm::Control),
                        port("out_d", true, GraphPortDomainVm::Event),
                    ],
                    params,
                });
                if i > 0 {
                    wires.push(GraphWireVm {
                        id: 500 + i,
                        from_node: Some(100 + i - 1),
                        from_port: "out_b".into(),
                        to_node: Some(id),
                        to_port: "in_b".into(),
                        amount: 0.35,
                        domain: GraphPortDomainVm::Control,
                    });
                }
            }
            DeviceGraphVm {
                owner_device_id: 777,
                name: "Stress 9x4".into(),
                suite_inputs: vec![port("notes", false, GraphPortDomainVm::Event)],
                suite_outputs: vec![port("audio_out", true, GraphPortDomainVm::Audio)],
                nodes,
                wires,
                exposed_keys: vec![],
            }
        };

        for with_params in [true, false] {
            let graph = make_synth9x4(with_params);
            for (w, h) in [
                (374.0, 254.0),
                (417.0, 254.0),
                (540.0, 254.0),
                (668.0, 254.0),
                (828.0, 254.0),
                (988.0, 254.0),
                (1308.0, 254.0),
            ] {
                let layout = layout_modular_graph(Rect::new(0.0, 0.0, w, h), &graph);
                let compact_v = (layout.canvas.height - 14.0) < 230.0;
                let param_step = if compact_v { 12.0 } else { 13.0 };

                for (i, a) in layout.nodes.iter().enumerate() {
                    assert!(
                        a.rect.x >= layout.canvas.x - 0.01
                            && a.rect.right() <= layout.canvas.right() + 0.01
                            && a.rect.y >= layout.canvas.y - 0.01
                            && a.rect.bottom() <= layout.canvas.bottom() + 0.01,
                        "params={with_params}@{w}x{h}: node {} {:?} OOB canvas {:?}",
                        a.label,
                        a.rect,
                        layout.canvas
                    );
                    for b in &layout.nodes[i + 1..] {
                        assert!(
                            !a.rect.intersects(b.rect),
                            "params={with_params}@{w}x{h}: node overlap {} {:?} vs {} {:?}",
                            a.label,
                            a.rect,
                            b.label,
                            b.rect
                        );
                    }
                }

                for (i, pa) in layout.ports.iter().enumerate() {
                    let la = port_label_rect(&layout, pa);
                    if let Some(nid) = pa.node_id {
                        let node = layout
                            .nodes
                            .iter()
                            .find(|n| n.node_id == nid)
                            .expect("port owner node");
                        let body_bot = if node.show_params {
                            node.rect.bottom() - (node.params.len() as f32 * param_step) - 3.0
                        } else {
                            node.rect.bottom()
                        };
                        assert!(
                            pa.hit_rect.y >= node.header_rect.bottom() - 0.01,
                            "params={with_params}@{w}x{h}: port hit intrudes header ({:?},{}) {:?} hdr_bot={}",
                            pa.node_id,
                            pa.port_key,
                            pa.hit_rect,
                            node.header_rect.bottom()
                        );
                        assert!(
                            pa.hit_rect.bottom() <= body_bot + 0.01,
                            "params={with_params}@{w}x{h}: port hit overflows body ({:?},{}) {:?} body_bot={}",
                            pa.node_id,
                            pa.port_key,
                            pa.hit_rect,
                            body_bot
                        );
                        assert!(
                            la.y >= node.header_rect.bottom() - 0.01
                                && la.bottom() <= body_bot + 0.01,
                            "params={with_params}@{w}x{h}: port label outside body ({:?},{}) {:?} hdr_bot={} body_bot={}",
                            pa.node_id,
                            pa.port_key,
                            la,
                            node.header_rect.bottom(),
                            body_bot
                        );
                    }
                    for pb in &layout.ports[i + 1..] {
                        assert!(
                            !pa.hit_rect.intersects(pb.hit_rect),
                            "params={with_params}@{w}x{h}: port hit overlap ({:?},{}) {:?} vs ({:?},{}) {:?}",
                            pa.node_id,
                            pa.port_key,
                            pa.hit_rect,
                            pb.node_id,
                            pb.port_key,
                            pb.hit_rect
                        );
                        let lb = port_label_rect(&layout, pb);
                        assert!(
                            !la.intersects(lb),
                            "params={with_params}@{w}x{h}: port label overlap ({:?},{}) {:?} vs ({:?},{}) {:?}",
                            pa.node_id,
                            pa.port_key,
                            la,
                            pb.node_id,
                            pb.port_key,
                            lb
                        );
                    }
                }

                for (i, wa) in layout.wires.iter().enumerate() {
                    if wa.mid_rect.is_empty() {
                        continue;
                    }
                    for n in &layout.nodes {
                        assert!(
                            !n.rect.intersects(wa.mid_rect),
                            "params={with_params}@{w}x{h}: wire {} mid_rect {:?} occluded by node {} {:?}",
                            wa.wire_id,
                            wa.mid_rect,
                            n.label,
                            n.rect
                        );
                    }
                    for wb in &layout.wires[i + 1..] {
                        if !wb.mid_rect.is_empty() {
                            assert!(
                                !wa.mid_rect.intersects(wb.mid_rect),
                                "params={with_params}@{w}x{h}: wire mid_rect overlap {} {:?} vs {} {:?}",
                                wa.wire_id,
                                wa.mid_rect,
                                wb.wire_id,
                                wb.mid_rect
                            );
                        }
                    }
                }
            }
        }
    }
}
