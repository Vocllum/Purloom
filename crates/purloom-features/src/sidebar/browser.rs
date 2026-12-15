use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_icon, draw_pill_button, split_inline_pair, Icon, PaintCtx, PillVariant, WidgetState,
};

use crate::snapshot::{BrowserCategory, BrowserItemVm, StudioViewModel};

use super::{
    clamp_browser_scroll, is_auditionable_item, SidebarHits, ID_CAT_BASE, ID_ITEM_AUDITION_BASE,
    ID_ITEM_BASE, ID_SUBCAT_ALL, ID_SUBCAT_EFFECTS, ID_SUBCAT_INSTRUMENTS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BadgeTone {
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
    for (i, &(cat, label)) in super::catalog::CATEGORIES.iter().enumerate() {
        let cr = layout.cat_rects[i];
        let wid = ID_CAT_BASE.child(i as u64);
        let hovered = input.hovered() == Some(wid);
        if input.focus() == Some(wid) {
            ctx.cmds.push(Command::Outline {
                rect: cr.inflate(-1.0),
                radius: radius::CHIP,
                width: 1.0,
                color: pal.select,
            });
        }
        let active = vm.browser_category == cat
            || (cat == BrowserCategory::Devices
                && matches!(
                    vm.browser_category,
                    BrowserCategory::Instruments | BrowserCategory::Effects
                ));
        if active {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(
                    cr.x + 8.0,
                    cr.bottom() - 2.0,
                    (cr.width - 16.0).max(0.0),
                    2.0,
                ),
                radius: 1.0,
                color: pal.ink,
            });
        } else if hovered {
            ctx.cmds.push(Command::RoundedRect {
                rect: cr.inflate_xy(-2.0, -2.0),
                radii: [radius::CHIP; 4],
                fill: pal.sheet_2.with_alpha(0.55),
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
                    PillVariant::Neutral
                } else {
                    PillVariant::Ghost
                },
                WidgetState::from_input(id, input).active(active),
            );
        }
    }

    let items_vp = layout.list_viewport;
    ctx.cmds.push(Command::PushClip(items_vp));

    let items = layout.items(vm).collect::<Vec<_>>();
    if items.is_empty() {
        if items_vp.height >= 32.0 {
            let top = items_vp.y + (items_vp.height * 0.20).clamp(6.0, 44.0);
            let query = vm.browser_query.trim();
            let title = if query.is_empty() {
                "暂无内容".to_owned()
            } else {
                format!("未找到「{query}」")
            };
            ctx.text.draw_label(
                &title,
                &type_scale::LABEL_12,
                Rect::new(items_vp.x + 5.0, top, items_vp.width - 10.0, 20.0),
                TextAlign::Center,
                pal.ink,
                ctx.cmds,
            );
            if top + 58.0 <= items_vp.bottom() {
                let msg = if query.is_empty() {
                    empty_category_hint(vm.browser_category)
                } else {
                    "清空搜索词，或换一个分类"
                };
                let label = ctx.text.shape_wrapped(
                    msg,
                    &type_scale::SMALL_10_5,
                    (items_vp.width - 30.0).max(20.0),
                );
                if top + 24.0 + label.height <= items_vp.bottom() {
                    ctx.text.draw(
                        &label,
                        Point::new(
                            items_vp.x + ((items_vp.width - label.width) * 0.5).max(2.0),
                            top + 24.0,
                        ),
                        pal.muted,
                        ctx.cmds,
                    );
                }
            }
        }
        ctx.cmds.push(Command::PopClip);
        return;
    }

    // Grouped section headers
    for (sec_label, count, hdr_r) in &layout.section_headers {
        if hdr_r.y < items_vp.y || hdr_r.bottom() > items_vp.bottom() {
            continue;
        }
        let count_text = count.to_string();
        let cap = type_scale::SMALL_10_5.with_weight(600);
        let title_w = ctx.text.measure(sec_label, &cap).0;
        let count_w = ctx.text.measure(&count_text, &type_scale::MONO_10_5).0;
        let (title_r, count_r) = split_inline_pair(*hdr_r, 6.0, 4.0, count_w, 18.0);
        let line_start = title_r.x + title_w + 8.0;
        let line_end = count_r.x - 6.0;
        if line_end > line_start + 8.0 {
            let y = hdr_r.center().y;
            ctx.cmds.push(Command::Line {
                from: Point::new(line_start, y),
                to: Point::new(line_end, y),
                width: 0.8,
                color: pal.line,
            });
        }
        ctx.text.draw_label(
            sec_label,
            &cap,
            title_r,
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &count_text,
            &type_scale::MONO_10_5,
            count_r,
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }

    // Drag-ready item rows with category/CLAP badges, high-contrast selection ink, and CueBus audition
    let sel_tint = if ctx.is_dark() { 0.24 } else { 0.16 };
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
        let focused = input.focus() == Some(wid);

        // High-contrast Lake selection wash + dark ink/sub guarantees >=5.6:1 subtitle legibility
        // across Tide, Day, Meadow, Aluminum, and Night (fixes Tide dark-Lake unreadable subtitles).
        let (bg, fg, sub_fg, border, border_w) = if selected {
            (
                pal.sheet.mix(pal.select, sel_tint),
                pal.ink,
                pal.sub,
                if dragging { pal.ink } else { pal.select },
                if dragging { 1.25 } else { 0.0 },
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
        if focused {
            ctx.cmds.push(Command::Outline {
                rect: row.inflate(-0.6),
                radius: radius::CONTROL,
                width: 1.2,
                color: pal.select,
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
        let icon_col = if selected || focused {
            pal.select
        } else if pres.is_clap {
            pal.playhead
        } else if hovered {
            pal.sub
        } else {
            let tone = match item.category {
                BrowserCategory::Instruments => pal.select,
                BrowserCategory::Effects if item.entry_key.starts_with("mod:") => pal.playhead,
                BrowserCategory::Effects => pal.run,
                _ => pal.sub,
            };
            pal.sub.mix(tone, 0.48)
        };
        let icon_rect = Rect::new(row.x + 8.0, row.center().y - 8.0, 16.0, 16.0);
        if icon_rect.y >= items_vp.y && icon_rect.bottom() <= items_vp.bottom() {
            if pres.is_clap {
                draw_clap_plugin_glyph(icon_rect, icon_col, ctx.cmds);
            } else {
                draw_icon(pres.icon, icon_rect, icon_col, ctx.cmds);
            }
        }

        let auditionable = is_auditionable_item(item, vm.browser_category);
        let show_audition = auditionable && row.width >= 60.0;
        let right_reserve = if show_audition { 29.0 } else { 16.0 };
        let text_x = row.x + 30.0;
        let full_text_w = (row.right() - right_reserve - text_x).max(0.0);
        let title_w = if let Some((badge_txt, tone)) = pres.badge.filter(|_| row.width >= 170.0) {
            let bw =
                (ctx.text.measure(badge_txt, &type_scale::CAPTION_10).0 + 10.0).clamp(28.0, 44.0);
            if full_text_w > bw + 36.0 {
                let badge_r = Rect::new(row.right() - right_reserve - bw, row.y + 4.0, bw, 14.0);
                if badge_r.y >= items_vp.y && badge_r.bottom() <= items_vp.bottom() {
                    draw_item_badge(ctx, badge_r, badge_txt, tone);
                }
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
                &type_scale::SMALL_10_5,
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
            draw_audition_speaker(
                ctx,
                aud_r,
                selected,
                aud_hovered,
                aud_pressed,
                layout.cue_target == Some(item.id),
            );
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

    if let Some(footer_r) = layout.cue_footer {
        paint_cue_footer(ctx, footer_r, vm, &items, input, layout.cue_target);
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
            badge: Some(("CLAP", BadgeTone::Playhead)),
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
            badge: Some(("用户", BadgeTone::Muted)),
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
    let kind = item.entry_key.split(':').nth(1).unwrap_or_default();
    let icon = match kind.strip_prefix("purloom.").unwrap_or(kind) {
        "basic-synth" => Icon::WaveSaw,
        "drum-kit" | "drum-machine" => Icon::Grid,
        "mod-matrix-voice" | "fx-selector" => Icon::Remote,
        "audio-rate-fm" | "fm-synth" | "chorus" => Icon::WaveSine,
        "wavetable-synth" => Icon::WaveSquare,
        "sampler" => Icon::TrackAudio,
        "instrument-layer" | "fx-layer" => Icon::Layers,
        "compressor" => Icon::Normalize,
        "gain" | "gain-effect" => Icon::TrackAudio,
        "feedback-echo" | "delay" => Icon::Duplicate,
        "lfo" => Icon::WaveTriangle,
        "step" => Icon::Grid,
        "macro" => Icon::Remote,
        "follower" => Icon::Normalize,
        "adsr" => Icon::Automation,
        "note" => Icon::TrackMidi,
        "peak-eq" | "lowpass" => Icon::Filter,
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
    let box_r = Rect::new(
        rect.x + 2.0,
        rect.y + 3.0,
        rect.width - 4.0,
        rect.height - 6.0,
    );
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
    footer: Rect,
    vm: &StudioViewModel,
    items: &[&BrowserItemVm],
    input: &InputState,
    cue_target: Option<u64>,
) {
    let pal = ctx.palette;
    let current = items
        .iter()
        .position(|item| input.focus() == Some(ID_ITEM_BASE.child(item.id)))
        .or_else(|| items.iter().position(|item| item.selected))
        .unwrap_or(0);
    let Some(item) = items.get(current) else {
        return;
    };
    ctx.cmds.push(Command::Line {
        from: Point::new(footer.x, footer.y + 0.5),
        to: Point::new(footer.right(), footer.y + 0.5),
        width: 1.0,
        color: pal.line,
    });
    let top = Rect::new(footer.x + 5.0, footer.y + 6.0, footer.width - 10.0, 18.0);
    let count = format!("{} / {}", current + 1, items.len());
    let count_width = ctx.text.measure(&count, &type_scale::MONO_10_5).0 + 3.0;
    let (title_r, count_r) = split_inline_pair(top, 0.0, 6.0, count_width, 40.0);
    ctx.text.draw_label(
        &item.name,
        &type_scale::LABEL_12,
        title_r,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &count,
        &type_scale::MONO_10_5,
        count_r,
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    let audible = is_auditionable_item(item, vm.browser_category);
    let help = if item.category == BrowserCategory::Clips {
        if !audible {
            "↑↓ 选择 · 回车选中片段"
        } else if cue_target == Some(item.id) {
            "→ 停止试听 · 回车选中片段"
        } else {
            "→ 试听原音频 · 回车选中并试听"
        }
    } else if audible && item.category == BrowserCategory::Presets {
        if cue_target == Some(item.id) {
            "→ 停止试听 · 回车加载预设"
        } else {
            "→ 试听 · 回车加载预设"
        }
    } else if audible {
        if cue_target == Some(item.id) {
            "↑↓ 选择 · → 停止试听 · 回车插入"
        } else {
            "↑↓ 选择 · → 试听 · 回车插入"
        }
    } else if item.entry_key.starts_with("file:proj:") {
        "↑↓ 选择 · 回车打开工程"
    } else if item.entry_key.starts_with("file:midi:") {
        "↑↓ 选择 · 回车导入 MIDI"
    } else if item.category == BrowserCategory::Presets {
        "↑↓ 选择 · 回车加载预设"
    } else {
        "↑↓ 选择 · 回车插入 · 拖入轨道"
    };
    let secondary = Rect::new(top.x, footer.y + 26.0, top.width, 18.0);
    ctx.text.draw_label(
        help,
        &type_scale::SMALL_10_5,
        secondary,
        TextAlign::Start,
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
    stop: bool,
) {
    let pal = ctx.palette;
    let fill = if pressed || stop {
        pal.run.with_alpha(0.24)
    } else if selected_row {
        pal.select.with_alpha(0.16)
    } else if hovered {
        pal.sheet_3
    } else {
        Color::TRANSPARENT
    };
    let border = if pressed || stop {
        pal.run.with_alpha(0.75)
    } else if selected_row {
        pal.select.with_alpha(0.55)
    } else if hovered {
        pal.line_strong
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
    let fg = if pressed || stop {
        pal.run
    } else if selected_row {
        pal.select
    } else {
        pal.muted
    };
    let c = rect.center();
    if stop {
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
