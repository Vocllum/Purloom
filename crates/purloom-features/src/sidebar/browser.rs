use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_icon, draw_pill_button, draw_well, split_inline_pair, Icon, PaintCtx, PillVariant,
    WidgetState,
};

use crate::snapshot::{BrowserCategory, BrowserItemVm, StudioViewModel};

use super::{
    clamp_browser_scroll, filtered_browser_items, is_auditionable_item, SidebarHits, ID_CAT_BASE,
    ID_ITEM_AUDITION_BASE, ID_ITEM_BASE, ID_SUBCAT_ALL, ID_SUBCAT_EFFECTS,
    ID_SUBCAT_INSTRUMENTS,
};

const CUE_FOOTER_H: f32 = 54.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BadgeTone {
    Select,
    Run,
    Playhead,
    Muted,
}

struct ItemPresentation {
    icon: Icon,
    is_clap: bool,
    badge: Option<(&'static str, BadgeTone)>,
}

pub(super) fn paint_browser(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &SidebarHits,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let cats = [
        (BrowserCategory::Devices, "设备"),
        (BrowserCategory::Presets, "预设"),
        (BrowserCategory::Samples, "采样"),
        (BrowserCategory::Clips, "片段"),
        (BrowserCategory::Files, "文件"),
    ];
    for (i, &(cat, label)) in cats.iter().enumerate() {
        let cr = layout.cat_rects[i];
        let wid = ID_CAT_BASE.child(i as u64);
        let hovered = input.hovered() == Some(wid);
        let active = vm.browser_category == cat
            || (cat == BrowserCategory::Devices
                && matches!(
                    vm.browser_category,
                    BrowserCategory::Instruments | BrowserCategory::Effects
                ));
        if active {
            ctx.cmds.push(Command::RoundedRect {
                rect: cr.inflate_xy(-1.5, -1.0),
                radii: [radius::CHIP; 4],
                fill: pal.raised,
                border_width: 0.75,
                border_color: pal.line,
            });
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(cr.x + 6.0, cr.bottom() - 2.0, (cr.width - 12.0).max(0.0), 2.0),
                radius: 1.0,
                color: pal.select,
            });
        } else if hovered {
            ctx.cmds.push(Command::RoundedRect {
                rect: cr.inflate_xy(-2.0, -1.0),
                radii: [radius::CHIP; 4],
                fill: pal.sheet_2,
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
        }
        ctx.text.draw_label(
            label,
            if active {
                &type_scale::LABEL_12
            } else {
                &type_scale::BODY_12
            },
            cr,
            TextAlign::Center,
            if active || hovered {
                pal.ink
            } else {
                pal.muted
            },
            ctx.cmds,
        );
    }

    // Subtle hairline under category tabs
    let line_y = layout.cat_rects[0].bottom() + 1.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x + 10.0, line_y),
        to: Point::new(rect.right() - 10.0, line_y),
        width: 1.0,
        color: pal.line,
    });

    if let Some(subs) = layout.subcat_rects {
        for (id, r, lbl, active) in [
            (
                ID_SUBCAT_ALL,
                subs[0],
                "全部",
                vm.browser_category == BrowserCategory::Devices,
            ),
            (
                ID_SUBCAT_INSTRUMENTS,
                subs[1],
                "乐器",
                vm.browser_category == BrowserCategory::Instruments,
            ),
            (
                ID_SUBCAT_EFFECTS,
                subs[2],
                "效果",
                vm.browser_category == BrowserCategory::Effects,
            ),
        ] {
            draw_pill_button(
                ctx,
                r,
                Some(lbl),
                None,
                if active {
                    PillVariant::Tinted(pal.select)
                } else {
                    PillVariant::Ghost
                },
                WidgetState::from_input(id, input).active(active),
            );
        }
    }

    let vp = layout.list_viewport;
    let show_cue_footer = vp.height >= 120.0 && rect.width >= 160.0;
    let footer_r = if show_cue_footer {
        Rect::new(
            vp.x,
            (rect.bottom() - CUE_FOOTER_H - 8.0).max(vp.y + 48.0),
            vp.width,
            CUE_FOOTER_H,
        )
    } else {
        Rect::ZERO
    };
    let items_vp = if show_cue_footer {
        Rect::new(vp.x, vp.y, vp.width, (footer_r.y - 6.0 - vp.y).max(24.0))
    } else {
        vp
    };

    ctx.cmds.push(Command::PushClip(items_vp));

    let items = filtered_browser_items(vm);
    if items.is_empty() {
        let empty_r = Rect::new(items_vp.x, items_vp.y + 8.0, items_vp.width, 68.0);
        ctx.cmds.push(Command::RoundedRect {
            rect: empty_r,
            radii: [radius::CARD; 4],
            fill: pal.sheet_2.with_alpha(0.65),
            border_width: 1.0,
            border_color: pal.line,
        });
        let msg = if !vm.browser_query.trim().is_empty() {
            format!("未找到匹配「{}」的条目", vm.browser_query.trim())
        } else {
            empty_category_hint(vm.browser_category).to_owned()
        };
        let shaped = ctx.text.shape_wrapped(
            &msg,
            &type_scale::SMALL_10_5,
            (empty_r.width - 18.0).max(40.0),
        );
        let ty = empty_r.y + ((empty_r.height - shaped.height) * 0.5).max(8.0);
        ctx.text.draw(
            &shaped,
            Point::new(empty_r.x + 9.0, ty),
            pal.muted,
            ctx.cmds,
        );
        ctx.cmds.push(Command::PopClip);
        if show_cue_footer {
            paint_cue_footer(ctx, footer_r, vm, &items, input);
        }
        return;
    }

    // Grouped section headers
    for (sec_label, count, hdr_r) in &layout.section_headers {
        if hdr_r.y < items_vp.y || hdr_r.bottom() > items_vp.bottom() {
            continue;
        }
        ctx.cmds.push(Command::RoundedRect {
            rect: Rect::new(hdr_r.x, hdr_r.y + 2.0, hdr_r.width, hdr_r.height - 4.0),
            radii: [radius::CHIP; 4],
            fill: pal.sheet_2.with_alpha(0.65),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        let cnt_str = format!("{count}");
        let cnt_w = ctx.text.measure(&cnt_str, &type_scale::MONO_10_5).0;
        let (title_r, count_r) = split_inline_pair(*hdr_r, 6.0, 4.0, cnt_w, 18.0);
        ctx.text.draw_label(
            sec_label,
            &type_scale::CAPTION_10,
            title_r,
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &cnt_str,
            &type_scale::MONO_10_5,
            count_r,
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }

    // Drag-ready item rows with category/CLAP badges, high-contrast selection ink, and CueBus audition
    let sel_tint = if ctx.theme.is_dark() { 0.24 } else { 0.16 };
    for (idx, item) in items.iter().enumerate() {
        let Some(&(_, row)) = layout.item_rects.get(idx) else {
            break;
        };
        if row.bottom() <= items_vp.y {
            continue;
        }
        if row.y >= items_vp.bottom() {
            break;
        }
        let wid = ID_ITEM_BASE.child(item.id);
        let aud_wid = ID_ITEM_AUDITION_BASE.child(item.id);
        let aud_hovered = input.hovered() == Some(aud_wid);
        let aud_pressed = input.is_pressed(aud_wid);
        let dragging = input.is_dragging(wid);
        let hovered = input.hovered() == Some(wid) || aud_hovered;
        let selected = item.selected;

        // High-contrast Lake selection wash + dark ink/sub guarantees >=5.6:1 subtitle legibility
        // across Tide, Day, Meadow, Aluminum, and Night (fixes Tide dark-Lake unreadable subtitles).
        let (bg, fg, sub_fg, border, border_w) = if selected {
            (
                pal.sheet.mix(pal.select, sel_tint),
                pal.ink,
                pal.sub,
                if dragging { pal.ink } else { pal.select },
                1.25,
            )
        } else if dragging {
            (pal.sheet_3, pal.ink, pal.sub, pal.select, 1.0)
        } else if hovered {
            (pal.sheet_2, pal.ink, pal.sub, pal.line, 1.0)
        } else {
            (
                Color::TRANSPARENT,
                pal.ink,
                pal.muted,
                Color::TRANSPARENT,
                0.0,
            )
        };
        if bg.a > 0.001 || border.a > 0.001 {
            ctx.cmds.push(Command::RoundedRect {
                rect: row,
                radii: [radius::CONTROL; 4],
                fill: bg,
                border_width: border_w,
                border_color: border,
            });
        }
        if selected {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(row.x + 2.0, row.y + 6.0, 2.5, (row.height - 12.0).max(4.0)),
                radius: 1.25,
                color: pal.select,
            });
        }

        let pres = classify_browser_item(item, vm.browser_category);
        let icon_col = if selected {
            pal.select
        } else if pres.is_clap {
            pal.playhead
        } else if hovered {
            pal.sub
        } else {
            pal.muted
        };
        let icon_rect = Rect::new(row.x + 7.0, row.y + 11.0, 14.0, 14.0);
        if pres.is_clap {
            draw_clap_plugin_glyph(icon_rect, icon_col, ctx.cmds);
        } else {
            draw_icon(pres.icon, icon_rect, icon_col, ctx.cmds);
        }

        let auditionable = is_auditionable_item(item, vm.browser_category);
        let show_audition = auditionable && (hovered || selected);
        let right_reserve = if show_audition {
            30.0
        } else if hovered || dragging {
            16.0
        } else {
            8.0
        };

        let text_x = row.x + 26.0;
        let full_text_w = (row.right() - right_reserve - text_x).max(0.0);
        let title_w = if let Some((badge_txt, tone)) = pres.badge.filter(|_| row.width >= 170.0) {
            let bw = (ctx.text.measure(badge_txt, &type_scale::CAPTION_10).0 + 10.0)
                .clamp(28.0, 44.0);
            if full_text_w > bw + 36.0 {
                let badge_r = Rect::new(row.right() - right_reserve - bw, row.y + 4.0, bw, 14.0);
                draw_item_badge(ctx, badge_r, badge_txt, tone);
                (badge_r.x - 4.0 - text_x).max(0.0)
            } else {
                full_text_w
            }
        } else {
            full_text_w
        };

        let title_r = Rect::new(text_x, row.y + 3.0, title_w, 16.0);
        if title_r.y >= items_vp.y && title_r.bottom() <= items_vp.bottom() {
            ctx.text.draw_label(
                &item.name,
                &type_scale::LABEL_12,
                title_r,
                TextAlign::Start,
                fg,
                ctx.cmds,
            );
        }
        let sub_r = Rect::new(text_x, row.y + 19.0, full_text_w, 14.0);
        if sub_r.y >= items_vp.y && sub_r.bottom() <= items_vp.bottom() {
            ctx.text.draw_label(
                &item.subtitle,
                &type_scale::CAPTION_10,
                sub_r,
                TextAlign::Start,
                sub_fg,
                ctx.cmds,
            );
        }

        if show_audition {
            let aud_r = layout
                .audition_rects
                .iter()
                .find(|&&(id, _)| id == item.id)
                .map_or_else(
                    || Rect::new(row.right() - 24.0, row.center().y - 10.0, 20.0, 20.0),
                    |&(_, r)| r,
                );
            draw_audition_speaker(ctx, aud_r, selected, aud_hovered, aud_pressed);
        } else if hovered || dragging {
            // Subtle drag-grip indicator communicating drag-to-insert capability
            let gx = row.right() - 10.0;
            let gy = row.center().y;
            let dot_col = if selected {
                pal.select.with_alpha(0.75)
            } else {
                pal.muted.with_alpha(0.60)
            };
            for dy in [-4.0_f32, 0.0, 4.0] {
                for dx in [-2.0_f32, 2.0] {
                    ctx.cmds.push(Command::Circle {
                        center: Point::new(gx + dx, gy + dy),
                        radius: 1.0,
                        color: dot_col,
                    });
                }
            }
        }
    }

    // Vertical scrollbar when content exceeds viewport
    if layout.max_scroll_y > 1.0 && items_vp.height >= 20.0 {
        let track = Rect::new(
            items_vp.right() - 4.0,
            items_vp.y + 2.0,
            3.0,
            (items_vp.height - 4.0).max(12.0),
        );
        ctx.cmds.push(Command::Rect {
            rect: track,
            radius: 1.5,
            color: pal.line.with_alpha(0.45),
        });
        let ratio = (items_vp.height / layout.list_content_h.max(1.0)).clamp(0.12, 1.0);
        let thumb_h = (track.height * ratio).max(18.0).min(track.height);
        let scroll_t = (clamp_browser_scroll(layout, vm.browser_scroll_y) / layout.max_scroll_y)
            .clamp(0.0, 1.0);
        let thumb_y = track.y + (track.height - thumb_h) * scroll_t;
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(track.x, thumb_y, track.width, thumb_h),
            radius: 1.5,
            color: pal.line_strong.with_alpha(0.85),
        });
    }

    ctx.cmds.push(Command::PopClip);

    if show_cue_footer {
        paint_cue_footer(ctx, footer_r, vm, &items, input);
    }
}

fn empty_category_hint(cat: BrowserCategory) -> &'static str {
    match cat {
        BrowserCategory::Devices | BrowserCategory::Instruments | BrowserCategory::Effects => {
            "当前分类暂无设备 · 请检查内置模块或扫描 CLAP 插件"
        }
        BrowserCategory::Presets => "当前暂无预设 · 可在设备机架加载或保存用户预设",
        BrowserCategory::Samples => "当前暂无采样 · 请导入音频文件或添加媒体目录",
        BrowserCategory::Clips => "当前工程暂无可用片段 · 请在编排或录音后查看",
        BrowserCategory::Files => "当前工程目录暂无 .mid / .purloom 文件",
    }
}

fn classify_browser_item(item: &BrowserItemVm, active_cat: BrowserCategory) -> ItemPresentation {
    let is_clap = item.entry_key.starts_with("plugin:")
        || item.subtitle.starts_with("CLAP")
        || item.subtitle.contains("CLAP ·");
    let is_vst3 = item.subtitle.starts_with("VST3") || item.subtitle.contains("VST3 ·");
    if is_clap {
        return ItemPresentation {
            icon: Icon::Remote,
            is_clap: true,
            badge: Some(("CLAP", BadgeTone::Select)),
        };
    }
    if is_vst3 {
        return ItemPresentation {
            icon: Icon::Remote,
            is_clap: false,
            badge: Some(("VST3", BadgeTone::Muted)),
        };
    }
    if item.entry_key.starts_with("mod:") || item.section.contains("调制") {
        return ItemPresentation {
            icon: Icon::WaveSine,
            is_clap: false,
            badge: Some(("MOD", BadgeTone::Playhead)),
        };
    }
    if item.entry_key.starts_with("preset:user:") || item.section.contains("用户预设") {
        return ItemPresentation {
            icon: Icon::Synth,
            is_clap: false,
            badge: Some(("用户", BadgeTone::Select)),
        };
    }
    if item.entry_key.starts_with("preset:")
        || item.category == BrowserCategory::Presets
        || active_cat == BrowserCategory::Presets
    {
        return ItemPresentation {
            icon: match item.icon_kind {
                0 => Icon::Synth,
                1 => Icon::Filter,
                _ => Icon::Reverb,
            },
            is_clap: false,
            badge: Some(("预设", BadgeTone::Muted)),
        };
    }
    if item.entry_key.starts_with("asset:") || item.section.contains("工程采样") {
        return ItemPresentation {
            icon: Icon::TrackAudio,
            is_clap: false,
            badge: Some(("工程", BadgeTone::Run)),
        };
    }
    if item.entry_key.starts_with("sample:")
        || item.category == BrowserCategory::Samples
        || active_cat == BrowserCategory::Samples
    {
        return ItemPresentation {
            icon: Icon::TrackAudio,
            is_clap: false,
            badge: Some(("采样", BadgeTone::Muted)),
        };
    }
    if item.entry_key.starts_with("clip:")
        || item.category == BrowserCategory::Clips
        || active_cat == BrowserCategory::Clips
    {
        let is_midi = item.icon_kind == 0;
        return ItemPresentation {
            icon: if is_midi {
                Icon::TrackMidi
            } else {
                Icon::TrackAudio
            },
            is_clap: false,
            badge: Some((if is_midi { "MIDI" } else { "音频" }, BadgeTone::Muted)),
        };
    }
    if item.entry_key.starts_with("file:")
        || item.category == BrowserCategory::Files
        || active_cat == BrowserCategory::Files
    {
        let is_midi = item.entry_key.starts_with("file:midi:") || item.icon_kind == 0;
        return ItemPresentation {
            icon: if is_midi {
                Icon::TrackMidi
            } else {
                Icon::Folder
            },
            is_clap: false,
            badge: Some((if is_midi { "MIDI" } else { "文件" }, BadgeTone::Muted)),
        };
    }
    let icon = match item.category {
        BrowserCategory::Instruments => Icon::Synth,
        BrowserCategory::Effects => {
            if item.icon_kind == 1 {
                Icon::Filter
            } else {
                Icon::Reverb
            }
        }
        _ => match item.icon_kind {
            0 => Icon::Synth,
            1 => Icon::Filter,
            _ => Icon::Reverb,
        },
    };
    ItemPresentation {
        icon,
        is_clap: false,
        badge: None,
    }
}

fn draw_item_badge(ctx: &mut PaintCtx<'_>, rect: Rect, label: &str, tone: BadgeTone) {
    let pal = ctx.palette;
    let accent = match tone {
        BadgeTone::Select => pal.select,
        BadgeTone::Run => pal.run,
        BadgeTone::Playhead => pal.playhead,
        BadgeTone::Muted => pal.muted,
    };
    let fill = if tone == BadgeTone::Muted {
        pal.sheet_2
    } else {
        accent.with_alpha(0.14)
    };
    let border = if tone == BadgeTone::Muted {
        pal.line
    } else {
        accent.with_alpha(0.42)
    };
    let fg = if tone == BadgeTone::Muted {
        pal.sub
    } else {
        accent
    };
    ctx.cmds.push(Command::RoundedRect {
        rect,
        radii: [radius::CHIP; 4],
        fill,
        border_width: 0.75,
        border_color: border,
    });
    ctx.text.draw_label(
        label,
        &type_scale::CAPTION_10,
        rect,
        TextAlign::Center,
        fg,
        ctx.cmds,
    );
}

fn draw_clap_plugin_glyph(rect: Rect, color: Color, cmds: &mut Vec<Command>) {
    let c = rect.center();
    let box_r = Rect::new(rect.x + 2.0, rect.y + 3.0, rect.width - 4.0, rect.height - 6.0);
    cmds.push(Command::Outline {
        rect: box_r,
        radius: 2.5,
        width: 1.25,
        color,
    });
    cmds.push(Command::Circle {
        center: Point::new(c.x - 2.0, c.y),
        radius: 1.2,
        color,
    });
    cmds.push(Command::Circle {
        center: Point::new(c.x + 2.0, c.y),
        radius: 1.2,
        color,
    });
}

fn paint_cue_footer(
    ctx: &mut PaintCtx<'_>,
    footer_r: Rect,
    vm: &StudioViewModel,
    items: &[&BrowserItemVm],
    input: &InputState,
) {
    let pal = ctx.palette;
    draw_well(footer_r, radius::CARD, Some(pal.sheet_2), pal, ctx.cmds);

    let selected_item = items
        .iter()
        .copied()
        .find(|it| it.selected)
        .or_else(|| vm.browser_items.iter().find(|it| it.selected));
    let auditionable =
        selected_item.is_some_and(|it| is_auditionable_item(it, vm.browser_category));
    let aud_pressed = selected_item.is_some_and(|it| {
        let wid = ID_ITEM_AUDITION_BASE.child(it.id);
        input.is_pressed(wid) || input.hovered() == Some(wid)
    });

    let top_row = Rect::new(footer_r.x + 8.0, footer_r.y + 6.0, (footer_r.width - 16.0).max(0.0), 20.0);
    let cue_txt = if auditionable {
        "Cue 0.0 dB · 自动"
    } else {
        "Cue 0.0 dB"
    };
    let cue_w = (ctx.text.measure(cue_txt, &type_scale::MONO_10_5).0 + 12.0).min(126.0);
    let (left_top, right_top) = split_inline_pair(top_row, 0.0, 6.0, cue_w, 64.0);

    // Play/Stop status icon pill on left of CueBus bar
    let icon_r = Rect::new(left_top.x, left_top.y + 2.0, 16.0, 16.0);
    let cue_col = if aud_pressed {
        pal.run
    } else if auditionable {
        pal.select
    } else {
        pal.muted
    };
    ctx.cmds.push(Command::RoundedRect {
        rect: icon_r,
        radii: [radius::CHIP; 4],
        fill: cue_col.with_alpha(0.16),
        border_width: 0.75,
        border_color: cue_col.with_alpha(0.45),
    });
    draw_icon(
        if aud_pressed { Icon::Stop } else { Icon::Play },
        icon_r.inflate_xy(-3.0, -3.0),
        cue_col,
        ctx.cmds,
    );

    let sel_title = match selected_item {
        Some(it) if auditionable => format!("Cue试听 · {}", it.name),
        Some(it) => format!("已选 · {}", it.name),
        None => "CueBus · 选定条目试听".to_owned(),
    };
    let title_r = Rect::new(
        icon_r.right() + 6.0,
        left_top.y,
        (left_top.right() - icon_r.right() - 6.0).max(0.0),
        left_top.height,
    );
    ctx.text.draw_label(
        &sel_title,
        &type_scale::SMALL_10_5,
        title_r,
        TextAlign::Start,
        if selected_item.is_some() {
            pal.ink
        } else {
            pal.muted
        },
        ctx.cmds,
    );

    // Cue volume + auto-audition badge on right
    let cue_badge = Rect::new(right_top.x, right_top.y + 2.0, right_top.width, 16.0);
    ctx.cmds.push(Command::RoundedRect {
        rect: cue_badge,
        radii: [radius::CHIP; 4],
        fill: if auditionable {
            pal.select.with_alpha(0.12)
        } else {
            pal.well
        },
        border_width: 0.75,
        border_color: if auditionable {
            pal.select.with_alpha(0.35)
        } else {
            pal.line
        },
    });
    ctx.text.draw_label(
        cue_txt,
        &type_scale::MONO_10_5,
        cue_badge,
        TextAlign::Center,
        if auditionable { pal.select } else { pal.muted },
        ctx.cmds,
    );

    // Bottom row: drag/insert guidance + item count
    let bot_row = Rect::new(footer_r.x + 8.0, footer_r.y + 29.0, (footer_r.width - 16.0).max(0.0), 18.0);
    let cnt_lbl = format!("{} 项", items.len());
    let cnt_w = ctx.text.measure(&cnt_lbl, &type_scale::MONO_10_5).0 + 4.0;
    let (hint_r, count_r) = split_inline_pair(bot_row, 0.0, 6.0, cnt_w, 28.0);
    let hint = match vm.browser_category {
        BrowserCategory::Samples | BrowserCategory::Clips => "点右侧喇叭试听 · 拖拽入轨插入",
        BrowserCategory::Presets => "双击加载至当前设备 · 点喇叭预览",
        BrowserCategory::Files => "双击打开工程或导入 MIDI 轨",
        _ => "双击插入当前轨 · 拖拽至轨或机架",
    };
    ctx.text.draw_label(
        hint,
        &type_scale::CAPTION_10,
        hint_r,
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &cnt_lbl,
        &type_scale::MONO_10_5,
        count_r,
        TextAlign::End,
        pal.sub,
        ctx.cmds,
    );
}

fn draw_audition_speaker(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    selected_row: bool,
    hovered: bool,
    pressed: bool,
) {
    let pal = ctx.palette;
    let fill = if pressed {
        pal.run.with_alpha(0.24)
    } else if hovered {
        pal.select.with_alpha(0.22)
    } else if selected_row {
        pal.select.with_alpha(0.14)
    } else {
        pal.sheet_3.with_alpha(0.85)
    };
    let border = if pressed {
        pal.run.with_alpha(0.75)
    } else if hovered || selected_row {
        pal.select.with_alpha(0.55)
    } else {
        Color::TRANSPARENT
    };
    ctx.cmds.push(Command::RoundedRect {
        rect,
        radii: [radius::CHIP; 4],
        fill,
        border_width: if border.a > 0.001 { 1.0 } else { 0.0 },
        border_color: border,
    });
    let fg = if pressed {
        pal.run
    } else if hovered || selected_row {
        pal.select
    } else {
        pal.ink
    };
    let c = rect.center();
    if pressed {
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(c.x - 4.0, c.y - 4.0, 8.0, 8.0),
            radius: 1.5,
            color: fg,
        });
        return;
    }
    // Play / speaker cone
    ctx.cmds.push(Command::Polygon {
        points: vec![
            Point::new(c.x - 5.0, c.y - 3.5),
            Point::new(c.x + 0.5, c.y),
            Point::new(c.x - 5.0, c.y + 3.5),
        ],
        color: fg,
    });
    // Concentric acoustic wave arcs
    ctx.cmds.push(Command::Arc {
        center: Point::new(c.x + 0.5, c.y),
        radius: 3.2,
        start: -0.75,
        sweep: 1.5,
        width: 1.15,
        color: fg.with_alpha(0.9),
    });
    ctx.cmds.push(Command::Arc {
        center: Point::new(c.x + 0.5, c.y),
        radius: 5.5,
        start: -0.70,
        sweep: 1.4,
        width: 1.0,
        color: fg.with_alpha(0.65),
    });
}
