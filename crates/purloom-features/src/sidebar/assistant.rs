use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_icon, draw_pill_button, draw_well, split_inline_pair, Icon, PaintCtx, PillVariant,
    WidgetState,
};

use crate::snapshot::{StudioViewModel, TrackKindVm};

use super::{
    SidebarHits, ASSISTANT_QUICK_PROMPTS, ID_ASSISTANT_ACTION_BASE, ID_ASSISTANT_APPLY,
    ID_ASSISTANT_DISMISS, ID_ASSISTANT_INPUT, ID_ASSISTANT_SEND,
};

pub(super) fn paint_assistant_tab(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    y: f32,
    layout: &SidebarHits,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let pad = 10.0;
    let inner_w = (rect.width - pad * 2.0).max(0.0);

    let has_proposal = !vm.assistant_response.trim().is_empty();
    let has_prompt = !vm.assistant_prompt.trim().is_empty();
    let has_target = vm.selected_track().is_some() || vm.selected_clip().is_some();

    // 1. Live LoomStage Context & Revision Freshness Header Card
    let status_r = Rect::new(rect.x + pad, y, inner_w, 66.0);
    ctx.cmds.push(Command::RoundedRect {
        rect: status_r,
        radii: [radius::CARD; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });

    let (status_col, status_txt) = if has_proposal {
        (
            if vm.is_dirty { pal.playhead } else { pal.run },
            "本地分析就绪",
        )
    } else if has_prompt {
        (pal.playhead, "待运行")
    } else if has_target {
        (pal.playhead, "AskUnavailable")
    } else {
        (pal.record, "无选区")
    };
    ctx.cmds.push(Command::Circle {
        center: Point::new(status_r.x + 13.0, status_r.y + 17.0),
        radius: 3.5,
        color: status_col,
    });

    let hdr_row = Rect::new(
        status_r.x + 21.0,
        status_r.y + 8.0,
        (inner_w - 30.0).max(0.0),
        18.0,
    );
    let badge_w = (ctx.text.measure(status_txt, &type_scale::CAPTION_10).0 + 12.0).clamp(64.0, 96.0);
    let (title_r, badge_r) = split_inline_pair(hdr_row, 0.0, 6.0, badge_w, 56.0);
    ctx.text.draw_label(
        "LoomStage 暂存",
        &type_scale::LABEL_12,
        title_r,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let badge_box = Rect::new(badge_r.x, badge_r.y + 1.0, badge_r.width, 16.0);
    ctx.cmds.push(Command::RoundedRect {
        rect: badge_box,
        radii: [radius::CHIP; 4],
        fill: status_col.with_alpha(0.16),
        border_width: 0.75,
        border_color: status_col.with_alpha(0.45),
    });
    ctx.text.draw_label(
        status_txt,
        &type_scale::CAPTION_10,
        badge_box,
        TextAlign::Center,
        status_col,
        ctx.cmds,
    );

    let tr_name = vm.selected_track().map_or("未选轨道", |t| t.name.as_str());
    let clip_name = vm
        .selected_clip()
        .map_or("无选中片段", |c| c.title.as_str());
    let ctx_line1 = format!("范围：{tr_name} › {clip_name}");
    let rev_txt = if vm.is_dirty {
        "rev 待同步"
    } else {
        "rev 基线同步"
    };
    let rev_col = if vm.is_dirty { pal.playhead } else { pal.run };
    let rev_w = (ctx.text.measure(rev_txt, &type_scale::MONO_10_5).0 + 4.0).clamp(52.0, 78.0);
    let scope_row = Rect::new(
        status_r.x + 10.0,
        status_r.y + 29.0,
        (inner_w - 20.0).max(0.0),
        15.0,
    );
    let (scope_r, rev_r) = split_inline_pair(scope_row, 0.0, 6.0, rev_w, 52.0);
    ctx.text.draw_label(
        &ctx_line1,
        &type_scale::CAPTION_10,
        scope_r,
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    ctx.text.draw_label(
        rev_txt,
        &type_scale::MONO_10_5,
        rev_r,
        TextAlign::End,
        rev_col,
        ctx.cmds,
    );

    let key_lbl = if vm.key_signature.is_empty() {
        "未定调"
    } else {
        vm.key_signature.as_str()
    };
    let ctx_line2 = format!(
        "{:.0} BPM · {}/{} · {} · {:.1} LUFS",
        vm.bpm, vm.meter_num, vm.meter_den, key_lbl, vm.master_lufs
    );
    ctx.text.draw_label(
        &ctx_line2,
        &type_scale::MONO_10_5,
        Rect::new(
            status_r.x + 10.0,
            status_r.y + 46.0,
            (inner_w - 20.0).max(0.0),
            14.0,
        ),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    // 2. Interactive Prompt Input + Run button
    let in_state = WidgetState::from_input(ID_ASSISTANT_INPUT, input);
    draw_well(layout.assistant_input, radius::CONTROL, None, pal, ctx.cmds);
    if in_state.focused {
        ctx.cmds.push(Command::Outline {
            rect: layout.assistant_input,
            radius: radius::CONTROL,
            width: 1.5,
            color: pal.select,
        });
    } else if in_state.hovered {
        ctx.cmds.push(Command::Outline {
            rect: layout.assistant_input,
            radius: radius::CONTROL,
            width: 1.0,
            color: pal.line_strong,
        });
    }
    let (prompt_display, prompt_fg) = if has_prompt {
        (vm.assistant_prompt.as_str(), pal.ink)
    } else {
        ("输入分析指令 (无 LLM 时仅本地检查)...", pal.muted)
    };
    ctx.text.draw_label(
        prompt_display,
        &type_scale::SMALL_10_5,
        layout.assistant_input.inflate_xy(-7.0, 0.0),
        TextAlign::Start,
        prompt_fg,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.assistant_send,
        Some("分析"),
        None,
        if has_prompt {
            PillVariant::Tinted(pal.select)
        } else {
            PillVariant::Neutral
        },
        WidgetState::from_input(ID_ASSISTANT_SEND, input).active(has_prompt),
    );

    // 3. Actionable Quick-Action Scopes
    ctx.text.draw_label(
        "快捷分析与暂存",
        &type_scale::CAPTION_10,
        Rect::new(
            rect.x + pad,
            layout.assistant_input.bottom() + 8.0,
            inner_w,
            14.0,
        ),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    for (idx, &(lbl, _)) in ASSISTANT_QUICK_PROMPTS.iter().enumerate() {
        let wid = ID_ASSISTANT_ACTION_BASE.child(idx as u64);
        draw_pill_button(
            ctx,
            layout.assistant_actions[idx],
            Some(lbl),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(wid, input),
        );
    }

    // 4. LoomStage SuggestionProposal & AskUnavailable Card (non-permanent, non-IDE per D28)
    let prop_top = layout.assistant_actions[2].bottom() + 8.0;
    let prop_h = (rect.bottom() - prop_top - 10.0).max(96.0);
    let prop_r = Rect::new(rect.x + pad, prop_top, inner_w, prop_h);
    ctx.cmds.push(Command::RoundedRect {
        rect: prop_r,
        radii: [radius::CARD; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: if has_proposal {
            pal.run.with_alpha(0.55)
        } else {
            pal.line
        },
    });

    let prop_hdr_row = Rect::new(
        prop_r.x + 10.0,
        prop_r.y + 8.0,
        (prop_r.width - 20.0).max(0.0),
        18.0,
    );
    let card_title = if has_proposal {
        "SuggestionProposal · 摘要"
    } else {
        "LoomStage · 提案卡"
    };
    let tag_txt = if has_proposal {
        if vm.is_dirty {
            "基线待保存"
        } else {
            "只读诊断"
        }
    } else {
        "LLM 未配置"
    };
    let tag_col = if has_proposal {
        if vm.is_dirty {
            pal.playhead
        } else {
            pal.run
        }
    } else {
        pal.muted
    };
    let tag_w = (ctx.text.measure(tag_txt, &type_scale::CAPTION_10).0 + 8.0).clamp(48.0, 76.0);
    let (card_title_r, card_tag_r) = split_inline_pair(prop_hdr_row, 0.0, 6.0, tag_w, 48.0);
    ctx.text.draw_label(
        card_title,
        &type_scale::LABEL_12,
        card_title_r,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        tag_txt,
        &type_scale::CAPTION_10,
        card_tag_r,
        TextAlign::End,
        tag_col,
        ctx.cmds,
    );

    let body_zone = Rect::new(
        prop_r.x + 10.0,
        prop_r.y + 29.0,
        (prop_r.width - 20.0).max(20.0),
        (layout.assistant_apply.y - (prop_r.y + 29.0) - 6.0).max(16.0),
    );
    ctx.cmds.push(Command::PushClip(body_zone));

    let mut cur_y = body_zone.y;

    // Explicit AskUnavailable banner when no external LLM backend is configured (zero fake replies)
    if body_zone.height >= 90.0 {
        let unavail_r = Rect::new(body_zone.x, cur_y, body_zone.width, 38.0);
        let accent = if has_target { pal.playhead } else { pal.record };
        draw_well(unavail_r, radius::CONTROL, Some(pal.well), pal, ctx.cmds);
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(unavail_r.x + 2.0, unavail_r.y + 6.0, 2.5, unavail_r.height - 12.0),
            radius: 1.25,
            color: accent,
        });
        let unavail_title = if has_target {
            "AskUnavailable · 未配置模型后端"
        } else {
            "AskUnavailable · 未选择目标"
        };
        let unavail_sub = if has_target {
            "无外部 LLM 连接 · 零伪造回复，仅展示真实工程诊断"
        } else {
            "请先选择轨道或片段 · 未配置 LLM 时仅支持本地检查"
        };
        ctx.text.draw_label(
            unavail_title,
            &type_scale::CAPTION_10,
            Rect::new(unavail_r.x + 10.0, unavail_r.y + 4.0, (unavail_r.width - 16.0).max(0.0), 14.0),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            unavail_sub,
            &type_scale::CAPTION_10,
            Rect::new(unavail_r.x + 10.0, unavail_r.y + 19.0, (unavail_r.width - 16.0).max(0.0), 14.0),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        cur_y = unavail_r.bottom() + 6.0;
    }

    // Reserve bottom Audition A/B & Apply Timing (NextBar / Now) strip when height permits
    let show_ab_strip = body_zone.bottom() - cur_y >= 88.0;
    let diff_bottom = if show_ab_strip {
        body_zone.bottom() - 40.0
    } else {
        body_zone.bottom()
    };

    if diff_bottom > cur_y + 10.0 {
        let mut text_y = cur_y;
        if diff_bottom - cur_y >= 46.0 {
            let scope_summary = format!(
                "受影响：{tr_name} ({} 设备) › {clip_name}",
                vm.devices.len()
            );
            ctx.text.draw_label(
                &scope_summary,
                &type_scale::CAPTION_10,
                Rect::new(body_zone.x, text_y, body_zone.width, 14.0),
                TextAlign::Start,
                pal.sub,
                ctx.cmds,
            );
            text_y += 15.0;

            let save_lbl = if vm.save_status.trim().is_empty() {
                if vm.is_dirty { "未保存" } else { "已同步" }
            } else {
                vm.save_status.as_str()
            };
            let freshness_line = format!(
                "base_revision: {} · {}",
                save_lbl,
                if has_proposal {
                    "Δ 0 核心命令"
                } else {
                    "等待暂存提案"
                }
            );
            ctx.text.draw_label(
                &freshness_line,
                &type_scale::MONO_10_5,
                Rect::new(body_zone.x, text_y, body_zone.width, 14.0),
                TextAlign::Start,
                rev_col,
                ctx.cmds,
            );
            text_y += 17.0;
        }

        let body_text = if has_proposal {
            vm.assistant_response.clone()
        } else {
            let lufs_delta = vm.master_lufs - vm.lufs_target;
            let non_master = vm
                .tracks
                .iter()
                .filter(|t| t.kind != TrackKindVm::Master)
                .count();
            let takes_hint = if vm.comp_takes.is_empty() {
                String::new()
            } else {
                format!(" · Comp {} 条录音", vm.comp_takes.len())
            };
            format!(
                "工程「{}」含 {} 条轨道、{} 个片段，当前轨道挂载 {} 台设备{}。主总线 {:+.1} dB 偏离目标 {:.0} LUFS。Loom 提案在离轨会话暂存，确认后原子提交并支持撤销。",
                vm.project_title,
                non_master,
                vm.clips.len(),
                vm.devices.len(),
                takes_hint,
                lufs_delta,
                vm.lufs_target
            )
        };

        let text_clip = Rect::new(
            body_zone.x,
            text_y,
            body_zone.width,
            (diff_bottom - text_y).max(0.0),
        );
        if text_clip.height >= 12.0 {
            ctx.cmds.push(Command::PushClip(text_clip));
            let shaped = ctx
                .text
                .shape_wrapped(&body_text, &type_scale::SMALL_10_5, text_clip.width);
            ctx.text.draw(
                &shaped,
                Point::new(text_clip.x, text_clip.y),
                if has_proposal { pal.ink } else { pal.sub },
                ctx.cmds,
            );
            ctx.cmds.push(Command::PopClip);
        }
    }

    if show_ab_strip {
        let ab_y = body_zone.bottom() - 34.0;
        let gap = 6.0;
        let half_w = ((body_zone.width - gap) * 0.5).max(40.0);
        let ab_left = Rect::new(body_zone.x, ab_y, half_w, 30.0);
        let ab_right = Rect::new(ab_left.right() + gap, ab_y, half_w, 30.0);

        draw_staging_chip(
            ctx,
            ab_left,
            Icon::Loop,
            "Audition A/B",
            if has_proposal { "A 原轨 · 无变更" } else { "需暂存提案" },
            has_proposal,
            pal.select,
        );
        draw_staging_chip(
            ctx,
            ab_right,
            Icon::Follow,
            "Apply 时机",
            "NextBar / Now",
            has_proposal,
            pal.playhead,
        );
    }

    ctx.cmds.push(Command::PopClip);

    let apply_lbl = if has_proposal {
        "Apply (NextBar)"
    } else {
        "本地诊断"
    };
    let dismiss_lbl = if has_proposal {
        "Discard"
    } else {
        "清空"
    };
    draw_pill_button(
        ctx,
        layout.assistant_apply,
        Some(apply_lbl),
        None,
        PillVariant::Tinted(if has_proposal { pal.run } else { pal.select }),
        WidgetState::from_input(ID_ASSISTANT_APPLY, input).active(has_proposal),
    );
    draw_pill_button(
        ctx,
        layout.assistant_dismiss,
        Some(dismiss_lbl),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_ASSISTANT_DISMISS, input),
    );
}

fn draw_staging_chip(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    icon: Icon,
    title: &str,
    sub: &str,
    enabled: bool,
    accent: Color,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::RoundedRect {
        rect,
        radii: [radius::CONTROL; 4],
        fill: if enabled {
            pal.sheet_3
        } else {
            pal.well.with_alpha(0.75)
        },
        border_width: 0.75,
        border_color: if enabled {
            accent.with_alpha(0.45)
        } else {
            pal.line
        },
    });
    let icon_r = Rect::new(rect.x + 6.0, rect.y + 8.0, 12.0, 12.0);
    draw_icon(
        icon,
        icon_r,
        if enabled { accent } else { pal.muted },
        ctx.cmds,
    );
    let tx = icon_r.right() + 5.0;
    let tw = (rect.right() - 5.0 - tx).max(0.0);
    ctx.text.draw_label(
        title,
        &type_scale::CAPTION_10,
        Rect::new(tx, rect.y + 2.0, tw, 13.0),
        TextAlign::Start,
        if enabled { pal.ink } else { pal.sub },
        ctx.cmds,
    );
    ctx.text.draw_label(
        sub,
        &type_scale::CAPTION_10,
        Rect::new(tx, rect.y + 15.0, tw, 12.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
}
