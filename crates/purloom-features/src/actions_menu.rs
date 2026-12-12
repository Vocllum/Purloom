use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{
    place_popover, radius, type_scale, BottomTab, CursorIcon, Elevation, HitRegion, HitStack,
    InputState, OverlayId, Sense, Side, TextAlign, WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{draw_float_glass, draw_icon, FloatGlassOptions, Icon, PaintCtx};

use crate::snapshot::{EditTool, StudioViewModel};
use crate::topbar::is_selected_track_frozen;

pub const OVL_ACTIONS_MENU: OverlayId = OverlayId(1_000_023);
pub const ID_ACTIONS_MENU_BG: WidgetId = WidgetId::named("actions_menu.bg");
pub const ID_ACTION_TILE_BASE: WidgetId = WidgetId::named("actions_menu.tile");
pub const ID_ACTION_PIN_BASE: WidgetId = WidgetId::named("actions_menu.pin");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActionsMenuZone {
    #[default]
    Transport,
    Arrange,
}

#[derive(Clone, Copy, Debug)]
pub struct ActionTileDef {
    pub id: &'static str,
    pub section: &'static str,
    pub label: &'static str,
    pub icon: Icon,
}

pub fn can_pin(action: &str) -> bool {
    crate::topbar::is_topbar_pin_domain(action)
        || matches!(
            action,
            "split"
                | "duplicate"
                | "consolidate"
                | "quantize"
                | "reverse"
                | "normalize"
                | "octave_up"
                | "bounce"
        )
}

pub const ACTION_TILES: &[ActionTileDef] = &[
    ActionTileDef {
        id: "select",
        section: "TOOLS",
        label: "选择",
        icon: Icon::Pointer,
    },
    ActionTileDef {
        id: "range",
        section: "TOOLS",
        label: "框选区间",
        icon: Icon::Range,
    },
    ActionTileDef {
        id: "draw",
        section: "TOOLS",
        label: "绘制",
        icon: Icon::Draw,
    },
    ActionTileDef {
        id: "slice",
        section: "TOOLS",
        label: "切分",
        icon: Icon::Slice,
    },
    ActionTileDef {
        id: "snap",
        section: "TOOLS",
        label: "吸附开关",
        icon: Icon::Link,
    },
    ActionTileDef {
        id: "undo",
        section: "EDIT",
        label: "撤销",
        icon: Icon::Undo,
    },
    ActionTileDef {
        id: "redo",
        section: "EDIT",
        label: "重做",
        icon: Icon::Redo,
    },
    ActionTileDef {
        id: "split",
        section: "EDIT",
        label: "分割",
        icon: Icon::Split,
    },
    ActionTileDef {
        id: "duplicate",
        section: "EDIT",
        label: "复制",
        icon: Icon::Duplicate,
    },
    ActionTileDef {
        id: "consolidate",
        section: "EDIT",
        label: "合并",
        icon: Icon::Consolidate,
    },
    ActionTileDef {
        id: "quantize",
        section: "EDIT",
        label: "量化",
        icon: Icon::Quantize,
    },
    ActionTileDef {
        id: "reverse",
        section: "EDIT",
        label: "反转",
        icon: Icon::Reverse,
    },
    ActionTileDef {
        id: "normalize",
        section: "EDIT",
        label: "归一化",
        icon: Icon::Bounce,
    },
    ActionTileDef {
        id: "octave_up",
        section: "EDIT",
        label: "升八度 +12",
        icon: Icon::ChevronUp,
    },
    ActionTileDef {
        id: "bounce",
        section: "EDIT",
        label: "并轨",
        icon: Icon::Export,
    },
    ActionTileDef {
        id: "freeze",
        section: "PRODUCTION",
        label: "冻结轨道",
        icon: Icon::Layers,
    },
    ActionTileDef {
        id: "capture_midi",
        section: "PRODUCTION",
        label: "捕获 MIDI",
        icon: Icon::TrackMidi,
    },
    ActionTileDef {
        id: "metronome",
        section: "PRODUCTION",
        label: "节拍器",
        icon: Icon::Metronome,
    },
    ActionTileDef {
        id: "loop",
        section: "PRODUCTION",
        label: "循环开关",
        icon: Icon::Loop,
    },
    ActionTileDef {
        id: "mixer",
        section: "VIEW",
        label: "混音台",
        icon: Icon::PanelBottom,
    },
    ActionTileDef {
        id: "launcher",
        section: "VIEW",
        label: "启动台",
        icon: Icon::Grid,
    },
    ActionTileDef {
        id: "browser",
        section: "VIEW",
        label: "浏览器",
        icon: Icon::Folder,
    },
    ActionTileDef {
        id: "theme",
        section: "VIEW",
        label: "亮/暗切换",
        icon: Icon::Synth,
    },
    ActionTileDef {
        id: "settings",
        section: "VIEW",
        label: "设置中心",
        icon: Icon::Gear,
    },
];

const TRANSPORT_SECTIONS: &[(&str, &str)] = &[("PRODUCTION", "全局与制作"), ("VIEW", "工作区面板")];

const ARRANGE_SECTIONS: &[(&str, &str)] = &[("TOOLS", "编排工具"), ("EDIT", "片段与区间快捷动作")];

#[derive(Clone, Copy, Debug)]
pub struct ActionTileLayout {
    pub index: usize,
    pub card_rect: Rect,
    pub click_rect: Rect,
    pub pin_rect: Rect,
}

#[derive(Clone, Debug)]
pub struct ActionsMenuLayout {
    pub rect: Rect,
    pub anchor: Rect,
    pub zone: ActionsMenuZone,
    pub header_rect: Rect,
    pub sections: Vec<(&'static str, Rect)>,
    pub tiles: Vec<ActionTileLayout>,
}

pub fn layout_actions_menu(anchor: Rect, viewport: Rect) -> ActionsMenuLayout {
    layout_actions_menu_for_zone(anchor, viewport, ActionsMenuZone::Transport)
}

pub fn layout_actions_menu_for_zone(
    anchor: Rect,
    viewport: Rect,
    zone: ActionsMenuZone,
) -> ActionsMenuLayout {
    let active_sections = match zone {
        ActionsMenuZone::Transport => TRANSPORT_SECTIONS,
        ActionsMenuZone::Arrange => ARRANGE_SECTIONS,
    };
    let cols = 4usize;
    let pad = 12.0;
    let gap = 7.0;
    let tile_w = 92.0;
    let tile_h = 48.0;
    let header_h = 30.0;
    let sec_h = 16.0;

    let mut content_h = pad + header_h + 6.0;
    for &(sec_key, _) in active_sections {
        let count = ACTION_TILES.iter().filter(|t| t.section == sec_key).count();
        let rows = count.div_ceil(cols);
        content_h += sec_h + 4.0 + rows as f32 * tile_h + rows.saturating_sub(1) as f32 * gap + 8.0;
    }
    content_h += 4.0;

    let menu_w = (pad * 2.0 + cols as f32 * tile_w + (cols - 1) as f32 * gap)
        .min((viewport.width - 16.0).max(260.0));
    let menu_h = content_h.min((viewport.height - 24.0).max(180.0));
    let placed = place_popover(anchor, (menu_w, menu_h), viewport, Side::Below, 6.0, 8.0);
    let rect = placed.rect;
    let header_rect = Rect::new(
        rect.x + pad,
        rect.y + 8.0,
        (rect.width - pad * 2.0).max(0.0),
        header_h,
    );

    let eff_tile_w = ((rect.width - pad * 2.0 - (cols - 1) as f32 * gap) / cols as f32).max(52.0);
    let mut y = header_rect.bottom() + 6.0;
    let mut sections = Vec::with_capacity(active_sections.len());
    let mut tiles = Vec::with_capacity(ACTION_TILES.len());

    for &(sec_key, sec_title) in active_sections {
        if y + sec_h > rect.bottom() - 8.0 {
            break;
        }
        sections.push((
            sec_title,
            Rect::new(rect.x + pad, y, rect.width - pad * 2.0, sec_h),
        ));
        y += sec_h + 4.0;
        let mut col = 0usize;
        for (idx, def) in ACTION_TILES.iter().enumerate() {
            if def.section != sec_key {
                continue;
            }
            if y + tile_h > rect.bottom() - 8.0 {
                break;
            }
            let tx = rect.x + pad + col as f32 * (eff_tile_w + gap);
            let card_rect = Rect::new(tx, y, eff_tile_w, tile_h);
            let (click_rect, pin_rect) = if can_pin(def.id) {
                let pin_w = 22.0;
                (
                    Rect::new(
                        card_rect.x,
                        card_rect.y,
                        (card_rect.width - pin_w - 1.0).max(16.0),
                        card_rect.height,
                    ),
                    Rect::new(card_rect.right() - pin_w, card_rect.y, pin_w, 22.0),
                )
            } else {
                (card_rect, Rect::ZERO)
            };
            tiles.push(ActionTileLayout {
                index: idx,
                card_rect,
                click_rect,
                pin_rect,
            });
            col += 1;
            if col >= cols {
                col = 0;
                y += tile_h + gap;
            }
        }
        if col > 0 {
            y += tile_h + gap;
        }
        y += 5.0;
    }

    ActionsMenuLayout {
        rect,
        anchor,
        zone,
        header_rect,
        sections,
        tiles,
    }
}

pub fn register_actions_menu_hits(layout: &ActionsMenuLayout, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_ACTIONS_MENU_BG, layout.rect, Sense::CLICK).layer(ZLayer::Popover));
    for tile in &layout.tiles {
        hits.add(
            HitRegion::new(
                ID_ACTION_TILE_BASE.child(tile.index as u64),
                tile.click_rect,
                Sense::CLICK,
            )
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
        );
        if tile.pin_rect.is_empty() {
            continue;
        }
        hits.add(
            HitRegion::new(
                ID_ACTION_PIN_BASE.child(tile.index as u64),
                tile.pin_rect,
                Sense::CLICK,
            )
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
        );
    }
}

pub fn is_action_active(
    action_id: &str,
    vm: &StudioViewModel,
    ws: &Workspace,
    launcher_open: bool,
) -> bool {
    match action_id {
        "select" => vm.edit_tool == EditTool::Pointer,
        "range" => vm.edit_tool == EditTool::Range,
        "draw" => vm.edit_tool == EditTool::Draw,
        "slice" => vm.edit_tool == EditTool::Slice,
        "snap" => vm.arr_snap_enabled,
        "freeze" => is_selected_track_frozen(vm),
        "metronome" => vm.metronome,
        "loop" => vm.loop_enabled,
        "mixer" => ws.bottom_open && ws.bottom_tab == BottomTab::Mixer,
        "launcher" => launcher_open,
        "browser" => ws.right_open,
        "theme" => ws.theme.is_dark(),
        _ => false,
    }
}

pub fn paint_actions_menu(
    ctx: &mut PaintCtx<'_>,
    layout: &ActionsMenuLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    launcher_open: bool,
    input: &InputState,
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    draw_float_glass(
        layout.rect,
        FloatGlassOptions {
            radius: radius::SHEET,
            opaque_over_glass,
            reduce_transparency: ctx.reduce_transparency,
            ..FloatGlassOptions::default()
        },
        pal,
        ctx.craft,
        ctx.cmds,
    );

    let (hdr_title, hdr_sub) = match layout.zone {
        ActionsMenuZone::Transport => ("顶栏定制", "点击执行 · 图钉固定顶栏"),
        ActionsMenuZone::Arrange => ("编排快捷栏", "点击执行 · 图钉定制快捷栏"),
    };
    ctx.text.draw_label(
        hdr_title,
        &type_scale::LABEL_13.with_weight(600).with_size(14.0),
        Rect::new(
            layout.header_rect.x,
            layout.header_rect.y,
            110.0,
            layout.header_rect.height,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        hdr_sub,
        &type_scale::SMALL_10_5,
        Rect::new(
            layout.header_rect.x + 114.0,
            layout.header_rect.y,
            (layout.header_rect.width - 118.0).max(0.0),
            layout.header_rect.height,
        ),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );
    ctx.cmds.push(Command::Line {
        from: Point::new(layout.header_rect.x, layout.header_rect.bottom()),
        to: Point::new(layout.header_rect.right(), layout.header_rect.bottom()),
        width: 1.0,
        color: pal.line.with_alpha(0.65),
    });

    for &(title, sr) in &layout.sections {
        ctx.text.draw_label(
            title,
            &type_scale::CAPTION_10,
            sr,
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }

    for tile in &layout.tiles {
        let def = ACTION_TILES[tile.index];
        let tile_wid = ID_ACTION_TILE_BASE.child(tile.index as u64);
        let pin_wid = ID_ACTION_PIN_BASE.child(tile.index as u64);
        let hovered = input.hovered() == Some(tile_wid) || input.hovered() == Some(pin_wid);
        let pin_hovered = input.hovered() == Some(pin_wid);
        let active = is_action_active(def.id, vm, ws, launcher_open);
        let pinned = ws.pinned_actions.iter().any(|p| p == def.id);

        let r = 8.0;
        let fill = if active {
            pal.sheet
                .mix(pal.select, if ctx.is_dark() { 0.28 } else { 0.14 })
        } else if hovered {
            pal.raised
        } else {
            pal.sheet_2.mix(pal.raised, 0.35)
        };
        let border = if active {
            pal.select.with_alpha(0.65)
        } else if hovered {
            pal.line_strong.with_alpha(0.85)
        } else {
            pal.line.with_alpha(0.55)
        };
        if active || hovered {
            Elevation::E1Raised.emit(tile.card_rect, r, fill, pal, ctx.cmds);
        } else {
            ctx.cmds.push(Command::RoundedRect {
                rect: tile.card_rect,
                radii: [r; 4],
                fill,
                border_width: 0.75,
                border_color: border,
            });
        }
        if active || hovered {
            ctx.cmds.push(Command::Outline {
                rect: tile.card_rect,
                radius: r,
                width: if active { 1.0 } else { 0.75 },
                color: border,
            });
        }

        let fg = if active { pal.select } else { pal.ink };
        let icon_s = 15.0;
        let icon_r = Rect::new(
            tile.card_rect.center().x - icon_s * 0.5,
            tile.card_rect.y + 10.0,
            icon_s,
            icon_s,
        );
        draw_icon(def.icon, icon_r, fg, ctx.cmds);
        ctx.text.draw_label(
            def.label,
            &type_scale::SMALL_10_5,
            Rect::new(
                tile.card_rect.x + 4.0,
                tile.card_rect.bottom() - 20.0,
                tile.card_rect.width - 8.0,
                16.0,
            ),
            TextAlign::Center,
            if active { pal.ink } else { pal.sub },
            ctx.cmds,
        );

        if tile.pin_rect.is_empty() {
            continue;
        }
        let pin_col = if pinned {
            pal.select
        } else if pin_hovered {
            pal.ink
        } else {
            pal.muted.with_alpha(0.45)
        };
        let pin_icon_r = Rect::new(
            tile.pin_rect.center().x - 5.0,
            tile.pin_rect.center().y - 5.0,
            10.0,
            10.0,
        );
        draw_icon(Icon::Pin, pin_icon_r, pin_col, ctx.cmds);
    }
}
