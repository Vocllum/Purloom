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
use purloom_widgets::{draw_icon, draw_pill_button, draw_well, Icon, PaintCtx, PillVariant, WidgetState};

use crate::snapshot::{DeviceGraphVm, GraphPortDomainVm};

pub const ID_GRAPH_BACK_TO_SURFACE: WidgetId = WidgetId::named("graph.back_surface");
pub const ID_GRAPH_CANVAS: WidgetId = WidgetId::named("graph.canvas");
pub const ID_GRAPH_ADD_BASE: WidgetId = WidgetId::named("graph.add_module");
pub const ID_GRAPH_NODE_BASE: WidgetId = WidgetId::named("graph.node");
pub const ID_GRAPH_NODE_DEL_BASE: WidgetId = WidgetId::named("graph.node.del");
pub const ID_GRAPH_PORT_BASE: WidgetId = WidgetId::named("graph.port");
pub const ID_GRAPH_WIRE_BASE: WidgetId = WidgetId::named("graph.wire");

pub const GRAPH_QUICK_MODULES: &[(&str, &str)] = &[
    ("+ 低通", "purloom.lowpass"),
    ("+ LFO", "purloom.lfo"),
    ("+ 增益", "purloom.gain"),
    ("+ 延迟", "purloom.feedback_delay"),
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
        GraphPortDomainVm::Audio => Color::rgb(0xD9, 0x5F, 0x43),   // Coral
        GraphPortDomainVm::Event => Color::rgb(0xD4, 0x9B, 0x2A),   // Gold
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

pub fn layout_modular_graph(rect: Rect, graph: &DeviceGraphVm) -> ModularGraphLayout {
    let toolbar = Rect::new(rect.x, rect.y, rect.width, 28.0);
    let back_btn = Rect::new(toolbar.x + 6.0, toolbar.y + 3.0, 84.0, 22.0);

    let mut add_btns = Vec::new();
    let mut rx = toolbar.right() - 6.0;
    for (idx, (lbl, _)) in GRAPH_QUICK_MODULES.iter().enumerate().rev() {
        let bw = if lbl.len() > 6 { 64.0 } else { 54.0 };
        if rx - bw < back_btn.right() + 140.0 {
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

    // Compute gentle fit transform so every node is visible inside the dock canvas.
    let rail_w = 72.0_f32.min(canvas.width * 0.14);
    let inner_x = canvas.x + rail_w + 42.0;
    let inner_w = (canvas.width - rail_w * 2.0 - 84.0).max(120.0);
    let inner_y = canvas.y + 10.0;
    let inner_h = (canvas.height - 20.0).max(60.0);

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for n in &graph.nodes {
        min_x = min_x.min(n.x);
        min_y = min_y.min(n.y);
        max_x = max_x.max(n.x + 144.0);
        max_y = max_y.max(n.y + 84.0);
    }
    if !min_x.is_finite() {
        min_x = 0.0;
        min_y = 0.0;
        max_x = inner_w;
        max_y = inner_h;
    }
    let span_w = (max_x - min_x).max(160.0);
    let span_h = (max_y - min_y).max(90.0);
    let scale = (inner_w / span_w).min(inner_h / span_h).clamp(0.65, 1.0);
    let origin = Point::new(inner_x - min_x * scale, inner_y - min_y * scale);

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

    // Internal module nodes.
    for n in &graph.nodes {
        let rows = n.inputs.len().max(n.outputs.len()).max(1);
        let nw = (138.0 * scale).clamp(98.0, 152.0);
        let nh = (24.0 + rows as f32 * 18.0 + 10.0).min((canvas.height - 12.0).max(46.0));
        let nx = (origin.x + n.x * scale).clamp(inner_x, (canvas.right() - rail_w - nw).max(inner_x));
        let ny = (origin.y + n.y * scale).clamp(canvas.y + 4.0, (canvas.bottom() - nh - 4.0).max(canvas.y + 4.0));
        let nr = Rect::new(nx, ny, nw, nh);
        let header_rect = Rect::new(nr.x, nr.y, (nr.width - 20.0).max(24.0), 22.0);
        let delete_btn = Rect::new(nr.right() - 18.0, nr.y + 4.0, 14.0, 14.0);

        let port_top = header_rect.bottom() + 9.0;
        let port_step = ((nr.bottom() - port_top - 4.0) / rows as f32).clamp(12.0, 18.0);
        for (idx, p) in n.inputs.iter().enumerate() {
            let cy = (port_top + idx as f32 * port_step).min(nr.bottom() - 6.0);
            let cx = nr.x;
            ports.push(GraphPortLayout {
                widget_id: port_widget_id(Some(n.id), false, idx),
                node_id: Some(n.id),
                port_key: p.key.clone(),
                label: p.label.clone(),
                is_output: false,
                domain: p.domain,
                center: Point::new(cx, cy),
                hit_rect: Rect::new(cx - 8.0, cy - 7.0, 16.0, 14.0),
            });
        }
        for (idx, p) in n.outputs.iter().enumerate() {
            let cy = (port_top + idx as f32 * port_step).min(nr.bottom() - 6.0);
            let cx = nr.right();
            ports.push(GraphPortLayout {
                widget_id: port_widget_id(Some(n.id), true, idx),
                node_id: Some(n.id),
                port_key: p.key.clone(),
                label: p.label.clone(),
                is_output: true,
                domain: p.domain,
                center: Point::new(cx, cy),
                hit_rect: Rect::new(cx - 8.0, cy - 7.0, 16.0, 14.0),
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
        });
    }

    let find_port_pt = |node_id: Option<u64>, port_key: &str, is_output: bool| -> Option<Point> {
        ports
            .iter()
            .find(|p| p.node_id == node_id && p.is_output == is_output && p.port_key == port_key)
            .or_else(|| ports.iter().find(|p| p.node_id == node_id && p.is_output == is_output))
            .map(|p| p.center)
    };

    let mut wires: Vec<GraphWireLayout> = Vec::with_capacity(graph.wires.len());
    for w in &graph.wires {
        let Some(from) = find_port_pt(w.from_node, &w.from_port, true) else {
            continue;
        };
        let Some(to) = find_port_pt(w.to_node, &w.to_port, false) else {
            continue;
        };
        let mid = Point::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
        let candidate = Rect::new(mid.x - 8.0, mid.y - 7.0, 16.0, 14.0);
        let collides = ports.iter().any(|p| p.hit_rect.intersects(candidate))
            || nodes
                .iter()
                .any(|n| n.header_rect.intersects(candidate) || n.delete_btn.intersects(candidate))
            || wires
                .iter()
                .any(|ow| !ow.mid_rect.is_empty() && ow.mid_rect.intersects(candidate));
        let mid_rect = if collides { Rect::ZERO } else { candidate };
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
        add_btns,
        canvas,
        scale,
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
                HitRegion::new(ID_GRAPH_WIRE_BASE.child(w.wire_id), w.mid_rect, Sense::CLICK)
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
            HitRegion::new(ID_GRAPH_NODE_DEL_BASE.child(n.node_id), n.delete_btn, Sense::CLICK)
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

fn bezier_cable_path(from: Point, to: Point) -> PathData {
    let dx = (to.x - from.x).abs().max(44.0) * 0.45;
    let c1 = Point::new(from.x + dx, from.y);
    let c2 = Point::new(to.x - dx, to.y);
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
    draw_well(layout.rect, 0.0, Some(pal.well), pal, ctx.cmds);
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
        Some("← 返回面板"),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_GRAPH_BACK_TO_SURFACE, input),
    );
    let title = format!(
        "{} · {} 模块 · {} 连线",
        graph.name,
        graph.nodes.len(),
        graph.wires.len()
    );
    let add_left = layout
        .add_btns
        .first()
        .map_or(layout.toolbar.right() - 8.0, |(_, r)| r.x - 8.0);
    ctx.text.draw_label(
        &title,
        &type_scale::LABEL_12,
        Rect::new(
            layout.back_btn.right() + 10.0,
            layout.toolbar.y,
            (add_left - layout.back_btn.right() - 14.0).max(40.0),
            layout.toolbar.height,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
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
    let rail_w = 72.0_f32.min(layout.canvas.width * 0.14);
    let left_rail = Rect::new(layout.canvas.x, layout.canvas.y, rail_w, layout.canvas.height);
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
        if hovered || (w.amount - 1.0).abs() > 0.01 {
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
                format!("{:+.2}", w.amount)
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
        ctx.cmds.push(Command::RoundedRect {
            rect: n.rect,
            radii: [radius::CONTROL; 4],
            fill: pal.sheet,
            border_width: 1.0,
            border_color: if hovered { pal.select } else { pal.line_strong },
        });
        ctx.cmds.push(Command::Rect {
            rect: n.header_rect,
            radius: 0.0,
            color: pal.raised,
        });
        ctx.cmds.push(Command::Line {
            from: Point::new(n.header_rect.x, n.header_rect.bottom()),
            to: Point::new(n.header_rect.right(), n.header_rect.bottom()),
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
        let lbl_rect = if p.is_output {
            Rect::new(p.center.x - 56.0, p.center.y - 7.0, 48.0, 14.0)
        } else {
            Rect::new(p.center.x + 8.0, p.center.y - 7.0, 48.0, 14.0)
        };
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
}
