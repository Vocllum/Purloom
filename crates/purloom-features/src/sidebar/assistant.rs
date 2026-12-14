use crate::snapshot::StudioViewModel;
use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, WidgetId,
};
use purloom_widgets::{
    draw_icon, draw_pill_button, draw_well, Icon, PaintCtx, PillVariant, WidgetState,
};

pub const ID_ASSISTANT_EXPAND: WidgetId = WidgetId::named("sidebar.assistant.expand");
pub const ID_ASSISTANT_INPUT: WidgetId = WidgetId::named("sidebar.assistant.input");
pub const ID_ASSISTANT_SEND: WidgetId = WidgetId::named("sidebar.assistant.send");
pub const ID_ASSISTANT_CLEAR: WidgetId = WidgetId::named("sidebar.assistant.clear");
pub const ID_ASSISTANT_QUICK: WidgetId = WidgetId::named("sidebar.assistant.quick");
pub const QUICK_PROMPTS: [&str; 4] = ["工程概览", "和弦分析", "混音响度", "延迟检查"];

#[derive(Clone, Debug, Default)]
pub(super) struct Layout {
    status: Rect,
    context: Rect,
    field: Rect,
    clear: Option<Rect>,
    send: Rect,
    quick: [Rect; QUICK_PROMPTS.len()],
    expand: Option<Rect>,
    output: Rect,
}

impl Layout {
    pub(super) fn new(rect: Rect, vm: &StudioViewModel) -> Self {
        let status = Rect::new(rect.x, rect.y, rect.width, 20.0);
        let context = Rect::new(
            rect.x,
            status.bottom() + 3.0,
            rect.width,
            if rect.height >= 290.0 { 44.0 } else { 20.0 },
        );
        let field = Rect::new(
            rect.x,
            context.bottom() + 8.0,
            (rect.width - 54.0).max(0.0),
            28.0,
        );
        let clear = (!vm.assistant_prompt.is_empty())
            .then(|| Rect::new(field.right() - 24.0, field.y + 3.0, 22.0, 22.0));
        let send = Rect::new(field.right() + 6.0, field.y, 48.0, field.height);
        let w = (rect.width - 6.0) * 0.5;
        let quick = std::array::from_fn(|i| {
            Rect::new(
                rect.x + (i % 2) as f32 * (w + 6.0),
                field.bottom() + 8.0 + (i / 2) as f32 * 30.0,
                w,
                24.0,
            )
        });
        let y = quick[3].bottom() + 8.0;
        let expand = (!vm.assistant_response.is_empty())
            .then(|| Rect::new(rect.right() - 64.0, y, 64.0, 22.0));
        let y = expand.map_or(y, |button| button.bottom() + 4.0);
        let output = Rect::new(rect.x, y, rect.width, (rect.bottom() - y).max(0.0));
        Self {
            status,
            context,
            field,
            clear,
            send,
            quick,
            expand,
            output,
        }
    }

    pub(super) fn register(&self, hits: &mut HitStack) {
        hits.add(
            HitRegion::new(ID_ASSISTANT_INPUT, self.field, Sense::CLICK | Sense::FOCUS)
                .cursor(CursorIcon::Text),
        );
        let mut button = |id, rect| {
            hits.add(
                HitRegion::new(id, rect, Sense::CLICK | Sense::HOVER | Sense::FOCUS)
                    .cursor(CursorIcon::Pointer),
            )
        };
        if let Some(r) = self.clear {
            button(ID_ASSISTANT_CLEAR, r);
        }
        button(ID_ASSISTANT_SEND, self.send);
        if let Some(r) = self.expand {
            button(ID_ASSISTANT_EXPAND, r);
        }
        for (i, r) in self.quick.iter().enumerate() {
            button(ID_ASSISTANT_QUICK.child(i as u64), *r);
        }
    }

    pub(super) fn paint(&self, ctx: &mut PaintCtx<'_>, vm: &StudioViewModel, input: &InputState) {
        let pal = ctx.palette;
        let row = |y| Rect::new(self.context.x, y, self.context.width, 20.0);
        ctx.text.draw_label(
            "本地分析 · AI 模型未连接",
            &type_scale::LABEL_12,
            self.status,
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        if self.context.height > 20.0 {
            ctx.text.draw_label(
                &vm.project_title,
                &type_scale::LABEL_13,
                row(self.context.y),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
        }
        let track = vm.selected_track().map_or("未选轨道", |t| t.name.as_str());
        let clip = vm.selected_clip().map_or("未选片段", |c| c.title.as_str());
        ctx.text.draw_label(
            &format!("{track} · {clip}"),
            &type_scale::BODY_12,
            row(self.context.bottom() - 20.0),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        draw_well(self.field, radius::CONTROL, Some(pal.well), pal, ctx.cmds);
        let focus = input.focus() == Some(ID_ASSISTANT_INPUT);
        if focus {
            ctx.cmds.push(Command::Outline {
                rect: self.field,
                radius: radius::CONTROL,
                width: 1.5,
                color: pal.select,
            });
        }
        let mut text = self.field.inflate_xy(-8.0, 0.0);
        if let Some(r) = self.clear {
            text.width = (r.x - text.x - 2.0).max(0.0);
            draw_icon(
                Icon::Close,
                r.inflate(-5.0),
                if input.hovered() == Some(ID_ASSISTANT_CLEAR) {
                    pal.ink
                } else {
                    pal.muted
                },
                ctx.cmds,
            );
        }
        let mut caret = text.x;
        if vm.assistant_prompt.is_empty() {
            ctx.text.draw_label(
                "输入分析指令",
                &type_scale::BODY_12,
                text,
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        } else {
            let line = ctx
                .text
                .shape_line(&vm.assistant_prompt, &type_scale::BODY_12, None);
            caret = (text.x + line.width).min(text.right());
            ctx.cmds.push(Command::PushClip(text));
            ctx.text.draw(
                &line,
                Point::new(
                    (text.right() - line.width).min(text.x),
                    text.center().y - line.height * 0.5,
                ),
                pal.ink,
                ctx.cmds,
            );
            ctx.cmds.push(Command::PopClip);
        }
        if focus {
            ctx.cmds.push(Command::Line {
                from: Point::new(caret, text.y + 6.0),
                to: Point::new(caret, text.bottom() - 6.0),
                width: 1.0,
                color: pal.select,
            });
        }
        draw_pill_button(
            ctx,
            self.send,
            Some("执行"),
            None,
            PillVariant::Primary,
            WidgetState::from_input(ID_ASSISTANT_SEND, input)
                .disabled(vm.assistant_prompt.trim().is_empty()),
        );
        for (i, label) in QUICK_PROMPTS.iter().enumerate() {
            draw_pill_button(
                ctx,
                self.quick[i],
                Some(label),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_ASSISTANT_QUICK.child(i as u64), input),
            );
        }
        if let Some(button) = self.expand {
            let title = Rect::new(
                self.output.x,
                button.y,
                (self.output.width - button.width - 4.0).max(0.0),
                button.height,
            );
            ctx.text.draw_label(
                "上次分析",
                &type_scale::LABEL_12,
                title,
                TextAlign::Start,
                pal.sub,
                ctx.cmds,
            );
            draw_pill_button(
                ctx,
                button,
                Some("展开"),
                Some(Icon::Expand),
                PillVariant::Ghost,
                WidgetState::from_input(ID_ASSISTANT_EXPAND, input),
            );
        }
        let r = self.output;
        if r.height < 18.0 {
            return;
        }
        let empty = vm.assistant_response.is_empty();
        let message = if empty {
            "选择上方工具，或输入工程、和弦、混音、延迟后按回车。分析仅在本机运行，不修改工程。"
        } else {
            &vm.assistant_response
        };
        let lines =
            ctx.text
                .shape_wrapped(message, &type_scale::BODY_12, (r.width - 16.0).max(1.0));
        let height = (lines.height + 16.0).min(r.height);
        let well = Rect::new(r.x, r.y, r.width, height);
        draw_well(well, radius::CONTROL, Some(pal.well), pal, ctx.cmds);
        ctx.cmds.push(Command::PushClip(well));
        ctx.text.draw(
            &lines,
            Point::new(r.x + 8.0, r.y + 8.0),
            if empty { pal.sub } else { pal.ink },
            ctx.cmds,
        );
        ctx.cmds.push(Command::PopClip);
    }
}
