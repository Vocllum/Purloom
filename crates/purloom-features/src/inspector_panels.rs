use super::*;
use purloom_widgets::{draw_pill_button, Icon, PillVariant};

const PANES: [WidgetId; 2] = [
    WidgetId::named("inspector.upper"),
    WidgetId::named("inspector.lower"),
];
const RESET: WidgetId = WidgetId::named("inspector.reset");
const COLLAPSE: WidgetId = WidgetId::named("inspector.collapse");
const SECTIONS: [(WidgetId, &str); 4] = [
    (WidgetId::named("inspector.routing"), "路由"),
    (WidgetId::named("inspector.devices"), "设备"),
    (WidgetId::named("inspector.sends"), "发送"),
    (WidgetId::named("inspector.automation"), "自动化"),
];

pub(crate) fn panel_hint(id: WidgetId) -> Option<String> {
    match id {
        RESET => Some("恢复默认分区".into()),
        COLLAPSE => Some("折叠或展开下方轨道面板".into()),
        _ => SECTIONS
            .iter()
            .find(|s| s.0 == id)
            .map(|(_, label)| format!("添加或移除{label}区块")),
    }
}

fn section_heights(vm: &StudioViewModel, ws: &Workspace, hybrid: bool) -> [f32; 4] {
    let heights = [
        if hybrid { 102.0 } else { 66.0 },
        56.0 + vm.devices.len() as f32 * 28.0,
        56.0 + vm.sends.len() as f32 * 28.0,
        62.0,
    ];
    std::array::from_fn(|i| {
        if ws.inspector_sections[i] {
            heights[i]
        } else {
            0.0
        }
    })
}

pub(crate) fn handle_panel_click(id: WidgetId, ws: &mut Workspace, vm: &StudioViewModel) -> bool {
    if id == ID_TAB_TRACK || id == ID_TAB_INSPECTOR {
        ws.left_tab = if id == ID_TAB_TRACK {
            LeftTab::Track
        } else {
            LeftTab::Inspector
        };
        ws.inspector_scroll[0] = 0.0;
    } else if id == RESET {
        ws.left_tab = LeftTab::Inspector;
        ws.inspector_sections = [true; 4];
        ws.inspector_scroll = [0.0; 2];
        ws.inspector_collapsed = false;
    } else if id == COLLAPSE {
        if !ws.inspector_sections.contains(&true) {
            ws.inspector_sections = [true; 4];
        }
        ws.inspector_collapsed = !ws.inspector_collapsed;
    } else if let Some(i) = SECTIONS.iter().position(|s| s.0 == id) {
        ws.inspector_sections[i] = !ws.inspector_sections[i];
        ws.inspector_collapsed = !ws.inspector_sections.contains(&true);
        let hybrid = vm.effective_selected_track_ids().len() <= 1
            && vm
                .selected_track()
                .is_some_and(|t| t.kind == TrackKindVm::AudioOrInstrument);
        ws.inspector_scroll[1] = section_heights(vm, ws, hybrid)[..i].iter().sum();
    } else {
        return false;
    }
    true
}

#[derive(Clone, Debug, Default)]
pub(super) struct Panels {
    pub upper: Rect,
    pub lower: Rect,
    pub section_y: [f32; 4],
    pub offset: [f32; 2],
    max: [f32; 2],
    buttons: [Rect; 4],
    collapse: Rect,
    reset: Rect,
}

impl InspectorHits {
    pub(crate) fn scroll(&self, ws: &mut Workspace, id: WidgetId, dy: f32) -> bool {
        let Some(i) = PANES.iter().position(|p| *p == id) else {
            return false;
        };
        let max = self.panels.max[i];
        ws.inspector_scroll[i] = (ws.inspector_scroll[i].clamp(0.0, max) - dy).clamp(0.0, max);
        true
    }
}

impl Panels {
    pub fn new(
        rect: Rect,
        vm: &StudioViewModel,
        ws: &Workspace,
        hybrid: bool,
        upper_content: f32,
    ) -> Self {
        let heights = section_heights(vm, ws, hybrid);
        let available = (rect.height - 74.0).max(0.0);
        let collapsed = ws.inspector_collapsed || !ws.inspector_sections.contains(&true);
        let h = if collapsed {
            available
        } else {
            upper_content.min((available * 0.52).max(available - 120.0))
        };
        let upper = Rect::new(rect.x, rect.y + 38.0, rect.width, h);
        let lower = Rect::new(rect.x, upper.bottom() + 36.0, rect.width, available - h);
        let max = [
            (upper_content - h).max(0.0),
            (heights.iter().sum::<f32>() - lower.height).max(0.0),
        ];
        let offset = std::array::from_fn(|i| ws.inspector_scroll[i].clamp(0.0, max[i]));
        let mut y = lower.y - offset[1];
        let section_y = heights.map(|height| {
            let top = y;
            y += height;
            top
        });
        let cy = upper.bottom() + 6.0;
        let width = (rect.width - 60.0) / 4.0;
        Self {
            upper,
            lower,
            section_y,
            offset,
            max,
            buttons: std::array::from_fn(|i| {
                Rect::new(
                    rect.x + 8.0 + (width + 2.0) * i as f32,
                    cy,
                    width + if i == 3 { 12.0 } else { 0.0 },
                    24.0,
                )
            }),
            collapse: Rect::new(rect.right() - 32.0, cy, 24.0, 24.0),
            reset: Rect::new(rect.right() - 74.0, rect.y + 8.0, 64.0, 24.0),
        }
    }

    pub fn register(&self, hits: &mut HitStack) {
        for (id, rect) in PANES.into_iter().zip([self.upper, self.lower]) {
            hits.add(HitRegion::new(id, rect, Sense::SCROLL).layer(ZLayer::Base));
        }
        for (id, rect) in SECTIONS
            .map(|s| s.0)
            .into_iter()
            .zip(self.buttons)
            .chain([(COLLAPSE, self.collapse), (RESET, self.reset)])
        {
            hits.add(
                HitRegion::new(id, rect, Sense::CLICK | Sense::FOCUS)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }

    pub fn paint(&self, ctx: &mut PaintCtx<'_>, ws: &Workspace, input: &InputState) {
        let pal = ctx.palette;
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(self.upper.x, self.upper.bottom(), self.upper.width, 1.0),
            radius: 0.0,
            color: pal.line,
        });
        for (i, (id, label)) in SECTIONS.into_iter().enumerate() {
            draw_pill_button(
                ctx,
                self.buttons[i],
                Some(label),
                None,
                PillVariant::Ghost,
                WidgetState::from_input(id, input).active(ws.inspector_sections[i]),
            );
        }
        draw_pill_button(
            ctx,
            self.reset,
            Some("恢复默认"),
            None,
            PillVariant::Ghost,
            WidgetState::from_input(RESET, input),
        );
        draw_pill_button(
            ctx,
            self.collapse,
            None,
            Some(if ws.inspector_collapsed {
                Icon::Plus
            } else {
                Icon::Minus
            }),
            PillVariant::Ghost,
            WidgetState::from_input(COLLAPSE, input),
        );
        for (i, pane) in [self.upper, self.lower].into_iter().enumerate() {
            if self.max[i] <= 0.0 || pane.is_empty() {
                continue;
            }
            let h = (pane.height.powi(2) / (pane.height + self.max[i]))
                .max(16.0)
                .min(pane.height);
            let y = pane.y + (pane.height - h) * self.offset[i] / self.max[i];
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(pane.right() - 6.0, y, 3.0, h),
                radius: 1.5,
                color: pal.muted.with_alpha(0.54),
            });
        }
    }
}

pub(super) fn finish_pane(ctx: &mut PaintCtx<'_>, start: usize, viewport: Rect) {
    let bounds = viewport.to_device(ctx.text.scale());
    let mut keep = start;
    for index in start..ctx.cmds.len() {
        if let Command::Mask { y, mask, .. } = &mut ctx.cmds[index] {
            let height = mask.height() as i32;
            let first = (bounds.y - *y).max(0);
            let end = (bounds.bottom() as i32 - *y).min(height);
            if first >= end {
                continue;
            }
            if first > 0 || end < height {
                let stride = mask.width() as usize;
                let rows = &mask.coverage()[first as usize * stride..end as usize * stride];
                let cropped =
                    purloom_gfx::Mask::new(mask.width(), (end - first) as u32, rows.to_vec())
                        .expect("whole glyph rows");
                *mask = cropped.into();
                *y += first;
            }
        }
        if keep != index {
            ctx.cmds.swap(keep, index);
        }
        keep += 1;
    }
    ctx.cmds.truncate(keep);
    ctx.cmds.push(Command::PopClip);
}
