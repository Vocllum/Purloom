use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign, WidgetId};
use purloom_widgets::{draw_pill_button, Icon, PaintCtx, PillVariant, WidgetState};

use crate::snapshot::{StudioViewModel, TrackKindVm};

use super::{
    SidebarHits, ID_PROJ_DEVICE_BASE, ID_PROJ_DEVICE_BYPASS_BASE, ID_PROJ_EXPORT_DAWPROJECT,
    ID_PROJ_EXPORT_MIDI, ID_PROJ_EXPORT_WAV, ID_PROJ_SAVE, ID_PROJ_TRACK_BASE,
};

#[derive(Default)]
pub(crate) struct ProjectScroll {
    pub(super) track_id: u64,
    pub(super) tracks: ListScroll,
    pub(super) devices: ListScroll,
}

impl ProjectScroll {
    pub(crate) fn scroll(&mut self, id: WidgetId, delta_y: f32) -> bool {
        let pane = if id == super::ID_PROJ_TRACK_LIST {
            &mut self.tracks
        } else if id == super::ID_PROJ_DEVICE_LIST {
            &mut self.devices
        } else {
            return false;
        };
        if delta_y.is_finite() {
            pane.offset = (pane.offset - delta_y).clamp(0.0, pane.limit);
        }
        true
    }
}

#[derive(Default)]
pub(super) struct ListScroll {
    pub(super) offset: f32,
    limit: f32,
}

impl ListScroll {
    pub(super) fn layout(
        &mut self,
        viewport: Rect,
        ids: impl ExactSizeIterator<Item = u64>,
    ) -> (Vec<(u64, Rect)>, Option<Rect>) {
        const STEP: f32 = 26.0;
        const HEIGHT: f32 = 24.0;
        let content = (ids.len() as f32 * STEP - (STEP - HEIGHT)).max(0.0);
        self.limit = (content - viewport.height).max(0.0);
        self.offset = self.offset.clamp(0.0, self.limit);
        let thumb = (self.limit > 0.0).then(|| {
            let h = (viewport.height * viewport.height / content)
                .max(18.0)
                .min(viewport.height);
            Rect::new(
                viewport.right() - 4.0,
                viewport.y + (viewport.height - h) * (self.offset / self.limit),
                3.0,
                h,
            )
        });
        let width = (viewport.width - if thumb.is_some() { 7.0 } else { 0.0 }).max(0.0);
        let rows = ids
            .enumerate()
            .skip((self.offset / STEP) as usize)
            .map(|(i, id)| {
                let y = viewport.y + (i as f32 * STEP - self.offset);
                (id, Rect::new(viewport.x, y, width, HEIGHT))
            })
            .take_while(|(_, r)| r.y < viewport.bottom())
            .filter(|(_, r)| r.bottom() > viewport.y)
            .collect();
        (rows, thumb)
    }
}

pub(super) fn paint_project_tab(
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

    // 1. Borderless Project Metadata Block + Save action
    let meta_r = Rect::new(rect.x + pad, y, inner_w, 74.0);
    ctx.cmds.push(Command::Line {
        from: Point::new(meta_r.x, meta_r.bottom() - 4.0),
        to: Point::new(meta_r.right(), meta_r.bottom() - 4.0),
        width: 1.0,
        color: pal.line.with_alpha(0.65),
    });
    ctx.text.draw_label(
        &vm.project_title,
        &type_scale::LABEL_13,
        Rect::new(
            meta_r.x,
            meta_r.y + 4.0,
            (layout.project_save.x - meta_r.x - 8.0).max(40.0),
            20.0,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.project_save,
        Some("保存"),
        Some(Icon::Save),
        if vm.is_dirty {
            PillVariant::Tinted(pal.playhead)
        } else {
            PillVariant::Neutral
        },
        WidgetState::from_input(ID_PROJ_SAVE, input).active(vm.is_dirty),
    );

    let status_str = if !vm.save_status.is_empty() {
        vm.save_status.as_str()
    } else if vm.is_dirty {
        "未保存"
    } else {
        "已保存"
    };
    let key_str = if vm.key_signature.is_empty() {
        "未定调"
    } else {
        vm.key_signature.as_str()
    };
    let tempo_line = format!(
        "{status_str} · {:.1} BPM · {}/{} · {key_str}",
        vm.bpm, vm.meter_num, vm.meter_den
    );
    ctx.text.draw_label(
        &tempo_line,
        &type_scale::CAPTION_10,
        Rect::new(meta_r.x, meta_r.y + 30.0, inner_w, 14.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    let stats_line = format!(
        "{} 轨道 · {} 片段 · 主输出 {:.1} LUFS",
        vm.tracks.len(),
        vm.clips.len(),
        vm.master_lufs
    );
    ctx.text.draw_label(
        &stats_line,
        &type_scale::MONO_10_5,
        Rect::new(meta_r.x, meta_r.y + 48.0, inner_w, 14.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    // 2. Active Tracks Section
    let tr_hdr_y = layout.project_tracks_viewport.y - 18.0;
    ctx.text.draw_label(
        "活动轨道",
        &type_scale::CAPTION_10,
        Rect::new(rect.x + pad, tr_hdr_y, inner_w - 36.0, 16.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    let tr_cnt = format!("{}", vm.tracks.len());
    ctx.text.draw_label(
        &tr_cnt,
        &type_scale::MONO_10_5,
        Rect::new(rect.right() - pad - 32.0, tr_hdr_y, 32.0, 16.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    ctx.cmds
        .push(Command::PushClip(layout.project_tracks_viewport));
    if layout.project_tracks.is_empty() {
        ctx.text.draw_label(
            "工程暂无轨道",
            &type_scale::SMALL_10_5,
            layout.project_tracks_viewport,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
    } else {
        for &(tid, r) in &layout.project_tracks {
            let Some(tr) = vm.tracks.iter().find(|t| t.id == tid) else {
                continue;
            };
            let wid = ID_PROJ_TRACK_BASE.child(tid);
            let selected = tid == vm.selected_track_id;
            let hovered = input.hovered() == Some(wid);
            if selected || hovered {
                ctx.cmds.push(Command::RoundedRect {
                    rect: r,
                    radii: [radius::CHIP; 4],
                    fill: if selected {
                        pal.select.with_alpha(0.14)
                    } else {
                        pal.sheet_2
                    },
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                });
            }
            if selected {
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(r.x + 1.0, r.y + 4.0, 2.5, (r.height - 8.0).max(4.0)),
                    radius: 1.25,
                    color: pal.select,
                });
            }
            let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
            ctx.cmds.push(Command::Circle {
                center: Point::new(r.x + 10.0, r.center().y),
                radius: 3.5,
                color: tcol,
            });
            let kind_tag = match tr.kind {
                TrackKindVm::Midi => "MIDI",
                TrackKindVm::Audio => "音频",
                TrackKindVm::AudioOrInstrument => "混合",
                TrackKindVm::Group => "编组",
                TrackKindVm::Return => "返回",
                TrackKindVm::Master => "主输出",
            };
            ctx.text.draw_label(
                &tr.name,
                &type_scale::SMALL_10_5,
                Rect::new(
                    r.x + 20.0,
                    r.y,
                    (r.right() - 92.0 - (r.x + 20.0)).max(0.0),
                    r.height,
                ),
                TextAlign::Start,
                if tr.mute { pal.muted } else { pal.ink },
                ctx.cmds,
            );
            let ms_tag = match (tr.mute, tr.solo) {
                (true, true) => "M/S ",
                (true, false) => "M ",
                (false, true) => "S ",
                (false, false) => "",
            };
            let right_lbl = format!("{ms_tag}{kind_tag} · {:+.1}", tr.gain_db);
            ctx.text.draw_label(
                &right_lbl,
                &type_scale::MONO_10_5,
                Rect::new(r.right() - 88.0, r.y, 82.0, r.height),
                TextAlign::End,
                if tr.solo { pal.playhead } else { pal.muted },
                ctx.cmds,
            );
        }
    }
    ctx.cmds.push(Command::PopClip);

    // 3. Active Track Devices Section
    let dev_hdr_y = layout.project_devices_viewport.y - 18.0;
    let sel_tr_name = vm.selected_track().map_or("当前轨道", |t| t.name.as_str());
    let dev_hdr = format!("设备链 · {sel_tr_name}");
    ctx.text.draw_label(
        &dev_hdr,
        &type_scale::CAPTION_10,
        Rect::new(rect.x + pad, dev_hdr_y, inner_w - 36.0, 16.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    let dev_cnt = format!("{}", vm.devices.len());
    ctx.text.draw_label(
        &dev_cnt,
        &type_scale::MONO_10_5,
        Rect::new(rect.right() - pad - 32.0, dev_hdr_y, 32.0, 16.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    ctx.cmds
        .push(Command::PushClip(layout.project_devices_viewport));
    if layout.project_devices.is_empty() {
        ctx.text.draw_label(
            "当前轨道暂无挂载设备",
            &type_scale::SMALL_10_5,
            layout.project_devices_viewport,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
    } else {
        for (idx, &(did, r)) in layout.project_devices.iter().enumerate() {
            let Some(dev) = vm.devices.iter().find(|d| d.id == did) else {
                continue;
            };
            let wid = ID_PROJ_DEVICE_BASE.child(did);
            let byp_wid = ID_PROJ_DEVICE_BYPASS_BASE.child(did);
            let selected = did == vm.selected_device_id;
            let hovered = input.hovered() == Some(wid) || input.hovered() == Some(byp_wid);
            if selected || hovered {
                ctx.cmds.push(Command::RoundedRect {
                    rect: r,
                    radii: [radius::CHIP; 4],
                    fill: if selected {
                        pal.select.with_alpha(0.14)
                    } else {
                        pal.sheet_2
                    },
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                });
            }
            if selected {
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(r.x + 1.0, r.y + 4.0, 2.5, (r.height - 8.0).max(4.0)),
                    radius: 1.25,
                    color: pal.select,
                });
            }
            let dot_center = layout
                .project_device_bypasses
                .get(idx)
                .map_or(Point::new(r.x + 12.0, r.center().y), |&(_, br)| br.center());
            ctx.cmds.push(Command::Circle {
                center: dot_center,
                radius: 3.5,
                color: if dev.enabled { pal.run } else { pal.muted },
            });
            ctx.text.draw_label(
                &dev.name,
                &type_scale::SMALL_10_5,
                Rect::new(
                    r.x + 22.0,
                    r.y,
                    (r.right() - 76.0 - (r.x + 22.0)).max(0.0),
                    r.height,
                ),
                TextAlign::Start,
                if dev.enabled { pal.ink } else { pal.muted },
                ctx.cmds,
            );
            ctx.text.draw_label(
                &dev.preset,
                &type_scale::CAPTION_10,
                Rect::new(r.right() - 72.0, r.y, 66.0, r.height),
                TextAlign::End,
                pal.muted,
                ctx.cmds,
            );
        }
    }
    ctx.cmds.push(Command::PopClip);

    for thumb in [layout.project_tracks_thumb, layout.project_devices_thumb]
        .into_iter()
        .flatten()
    {
        ctx.cmds.push(Command::Rect {
            rect: thumb,
            radius: 1.5,
            color: pal.line_strong.with_alpha(0.85),
        });
    }

    // 4. Export Actions Footer
    let exp_hdr_y = layout.project_export_wav.y - 18.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x + pad, exp_hdr_y - 4.0),
        to: Point::new(rect.right() - pad, exp_hdr_y - 4.0),
        width: 1.0,
        color: pal.line,
    });
    ctx.text.draw_label(
        "导出与归档",
        &type_scale::CAPTION_10,
        Rect::new(rect.x + pad, exp_hdr_y, inner_w, 16.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.project_export_wav,
        Some("导出 WAV 音频"),
        Some(Icon::Export),
        PillVariant::Primary,
        WidgetState::from_input(ID_PROJ_EXPORT_WAV, input),
    );
    draw_pill_button(
        ctx,
        layout.project_export_midi,
        Some("导出 MIDI"),
        Some(Icon::TrackMidi),
        PillVariant::Neutral,
        WidgetState::from_input(ID_PROJ_EXPORT_MIDI, input),
    );
    draw_pill_button(
        ctx,
        layout.project_export_dawproject,
        Some("DAWproject"),
        Some(Icon::Folder),
        PillVariant::Neutral,
        WidgetState::from_input(ID_PROJ_EXPORT_DAWPROJECT, input),
    );
}
