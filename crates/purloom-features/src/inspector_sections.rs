//! Lower sections of the Left Inspector Sheet: Devices, Sends, and Automation.

use purloom_gfx::{Color, Command, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_knob, draw_pill_button, draw_select_chip, Icon, KnobSpec, KnobStyle, PaintCtx,
    PillVariant, WidgetState,
};

use crate::inspector::{
    draw_section_header, InspectorHits, ID_ADD_DEVICE, ID_ADD_SEND, ID_DEVICE_ROW_BASE,
    ID_INSP_AUTO_MODE, ID_INSP_AUTO_TARGET, ID_SEND_KNOB_BASE,
};
use crate::snapshot::{StudioViewModel, ViewMode};

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_lower_sections(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    pad: f32,
    inner_w: f32,
    half: f32,
    y: f32,
    track_color: Color,
    layout: &InspectorHits,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let dev_hdr = if vm.view_mode == ViewMode::Comp {
        "插入"
    } else {
        "设备"
    };
    let dev_cnt_lbl = format!("{} 个设备", vm.devices.len());
    draw_section_header(ctx, rect.x + pad, y, inner_w, dev_hdr, Some(&dev_cnt_lbl));

    for &(dev_id, row) in &layout.device_rows {
        let (d_name, d_preset) = if let Some(d) = vm.devices.iter().find(|d| d.id == dev_id) {
            (d.name.as_str(), d.preset.as_str())
        } else {
            ("Device", "")
        };
        let is_sel = vm.selected_device_id == dev_id;
        let hov = input.hovered() == Some(ID_DEVICE_ROW_BASE.child(dev_id));
        ctx.cmds.push(Command::RoundedRect {
            rect: row,
            radii: [radius::CONTROL; 4],
            fill: if is_sel {
                pal.raised
            } else if hov {
                pal.sheet_3
            } else {
                pal.sheet_2
            },
            border_width: if is_sel { 1.25 } else { 1.0 },
            border_color: if is_sel { pal.select } else { pal.line },
        });
        ctx.text.draw_label(
            d_name,
            &type_scale::LABEL_12,
            Rect::new(row.x + 8.0, row.y, row.width * 0.54, row.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            d_preset,
            &type_scale::SMALL_10_5,
            Rect::new(
                row.x + row.width * 0.52,
                row.y,
                row.width * 0.44,
                row.height,
            ),
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }
    draw_pill_button(
        ctx,
        layout.add_device,
        Some("添加设备"),
        Some(Icon::Plus),
        PillVariant::Neutral,
        WidgetState::from_input(ID_ADD_DEVICE, input),
    );

    let send_hdr_y = layout.add_device.bottom() + 12.0;
    if send_hdr_y + 40.0 >= rect.bottom() {
        return;
    }
    draw_section_header(ctx, rect.x + pad, send_hdr_y, inner_w, "发送", None);
    for (i, &(sid, knob_r)) in layout.send_knobs.iter().enumerate() {
        if let Some(s) = vm.sends.get(i) {
            let row = Rect::new(rect.x + pad, knob_r.y - 2.0, inner_w, 26.0);
            ctx.cmds.push(Command::RoundedRect {
                rect: row,
                radii: [radius::CONTROL; 4],
                fill: pal.sheet_2,
                border_width: 1.0,
                border_color: pal.line,
            });
            ctx.text.draw_label(
                &s.name,
                &type_scale::LABEL_12,
                Rect::new(row.x + 8.0, row.y, row.width - 90.0, row.height),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            let spec = KnobSpec::new(s.norm, track_color).style(KnobStyle::Mini);
            let _ = draw_knob(
                ctx,
                knob_r,
                &spec,
                WidgetState::from_input(ID_SEND_KNOB_BASE.child(sid), input),
            );
            let db_txt = format!("{:.1} dB", s.db);
            ctx.text.draw_label(
                &db_txt,
                &type_scale::MONO_10_5,
                Rect::new(knob_r.right() + 4.0, row.y, 58.0, row.height),
                TextAlign::End,
                pal.sub,
                ctx.cmds,
            );
        }
    }
    draw_pill_button(
        ctx,
        layout.add_send,
        Some("添加发送"),
        Some(Icon::Plus),
        PillVariant::Neutral,
        WidgetState::from_input(ID_ADD_SEND, input),
    );

    let auto_y = layout.add_send.bottom() + 12.0;
    if auto_y + 52.0 < rect.bottom() {
        draw_section_header(ctx, rect.x + pad, auto_y, inner_w, "自动化", None);
        let fy = auto_y + 18.0;
        let tr = vm.selected_track();
        let auto_lbl = tr
            .map(|t| t.auto_label.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("未启用");
        let auto_state = tr.map_or("关闭", |t| if t.auto_open { "读取" } else { "关闭" });
        let auto_mode = if vm.automation_arm {
            "锁存"
        } else {
            "只读"
        };
        ctx.text.draw_label(
            auto_lbl,
            &type_scale::CAPTION_10,
            Rect::new(rect.x + pad, fy, half, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_select_chip(
            ctx,
            Rect::new(rect.x + pad, fy + 14.0, half, 22.0),
            auto_state,
            WidgetState::from_input(ID_INSP_AUTO_TARGET, input),
        );
        ctx.text.draw_label(
            "模式",
            &type_scale::CAPTION_10,
            Rect::new(rect.x + pad + half + 6.0, fy, half, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_select_chip(
            ctx,
            Rect::new(rect.x + pad + half + 6.0, fy + 14.0, half, 22.0),
            auto_mode,
            WidgetState::from_input(ID_INSP_AUTO_MODE, input),
        );
    }
}
