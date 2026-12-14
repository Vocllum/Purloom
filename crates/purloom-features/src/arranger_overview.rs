use std::collections::HashMap;

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{type_scale, TextAlign};
use purloom_widgets::PaintCtx;

use super::{ArrangerLayout, StudioViewModel, TRACK_HEADER_W};

pub(crate) struct Overview {
    plot: Rect,
    content_end: f64,
    extent: f64,
}

impl ArrangerLayout {
    pub(super) fn overview_hit_area(&self) -> Rect {
        let strip = self.minimap_rect;
        Rect::new(
            strip.x + TRACK_HEADER_W + 6.0,
            strip.y,
            (strip.width - TRACK_HEADER_W - 12.0).max(0.0),
            strip.height,
        )
    }

    pub(crate) fn overview(&self, vm: &StudioViewModel) -> Overview {
        let hit = self.overview_hit_area();
        let content_end = vm
            .clips
            .iter()
            .map(|c| c.start_tick + c.length_ticks)
            .fold(0.0_f64, f64::max);
        Overview {
            plot: Rect::new(hit.x, hit.y + 4.0, hit.width, hit.height - 8.0),
            content_end,
            extent: content_end
                .max(f64::from(vm.visible_bars.max(8)) * vm.bar_ticks())
                .max(vm.loop_end_tick),
        }
    }
}

impl Overview {
    pub(crate) fn tick_at(&self, x: f32) -> Option<f64> {
        (!self.plot.is_empty())
            .then(|| self.extent * f64::from(((x - self.plot.x) / self.plot.width).clamp(0.0, 1.0)))
    }

    fn x_at(&self, tick: f64) -> f32 {
        self.plot.x + (tick / self.extent).clamp(0.0, 1.0) as f32 * self.plot.width
    }

    fn view(&self, layout: &ArrangerLayout) -> Rect {
        let start = self.x_at(layout.viewport.origin_tick);
        let end = self.x_at(layout.viewport.x_to_tick(layout.timeline_rect.right()));
        Rect::new(start, self.plot.y, (end - start).max(0.0), self.plot.height)
    }

    fn duration(&self, vm: &StudioViewModel) -> String {
        if self.content_end <= 0.0 {
            return "尚无片段".into();
        }
        let bars = vm
            .measure_at((self.content_end.ceil() - 1.0).max(0.0))
            .index
            + 1;
        format!("{bars} 小节 · {}", vm.timecode_at(self.content_end))
    }

    fn paint_events(&self, ctx: &mut PaintCtx<'_>, vm: &StudioViewModel) {
        let tracks: HashMap<_, _> = vm
            .tracks
            .iter()
            .filter(|tr| tr.kind.accepts_audio() || tr.kind.accepts_midi())
            .enumerate()
            .map(|(i, tr)| (tr.id, (i, tr.mute)))
            .collect();
        if tracks.is_empty() {
            return;
        }
        let n = tracks.len() as f32;
        let step = ((self.plot.height - 4.0) / n).min(4.0);
        let first = self.plot.center().y - (n - 1.0) * step * 0.5;
        for clip in &vm.clips {
            let Some(&(row, muted)) = tracks.get(&clip.track_id) else {
                continue;
            };
            let x0 = self.x_at(clip.start_tick);
            let x1 = self.x_at(clip.start_tick + clip.length_ticks);
            if x1 <= x0 {
                continue;
            }
            let cy = first + row as f32 * step;
            ctx.cmds.push(Command::Line {
                from: Point::new(x0, cy),
                to: Point::new(x1.max(x0 + 1.5).min(self.plot.right()), cy),
                width: (step * 0.67).clamp(1.0, 2.5),
                color: clip.color(ctx.theme).with_alpha(if clip.muted || muted {
                    0.34
                } else {
                    0.9
                }),
            });
        }
    }
}

pub(super) fn paint(ctx: &mut PaintCtx<'_>, layout: &ArrangerLayout, vm: &StudioViewModel) {
    let pal = ctx.palette;
    let mm = layout.minimap_rect;
    ctx.cmds.push(Command::Rect {
        rect: mm,
        radius: 0.0,
        color: pal.sheet,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(mm.x, mm.y + 0.5),
        to: Point::new(mm.right(), mm.y + 0.5),
        width: 1.0,
        color: pal.line,
    });
    let overview = layout.overview(vm);
    ctx.text.draw_label(
        &overview.duration(vm),
        &type_scale::MONO_10_5,
        Rect::new(
            mm.x + 12.0,
            mm.y,
            (TRACK_HEADER_W.min(mm.width) - 20.0).max(0.0),
            mm.height,
        ),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    let plot = overview.plot;
    if plot.is_empty() {
        return;
    }
    ctx.cmds.push(Command::RoundedRect {
        rect: plot,
        radii: [3.0; 4],
        fill: pal.well,
        border_width: 1.0,
        border_color: pal.line,
    });
    let view = overview.view(layout);
    let partial = view.width + 0.5 < plot.width;
    if partial && !view.is_empty() {
        ctx.cmds.push(Command::Rect {
            rect: view,
            radius: 2.0,
            color: pal.select.with_alpha(0.12),
        });
    }
    overview.paint_events(ctx, vm);
    if partial && !view.is_empty() {
        ctx.cmds.push(Command::Outline {
            rect: view,
            radius: 2.0,
            width: 1.0,
            color: pal.select.with_alpha(0.75),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout_arranger;
    use super::*;
    use crate::snapshot::{test_fixture_vm, ClipVm, TrackVm};
    use purloom_gfx::Color;
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};

    #[test]
    fn duration_does_not_change_with_zoom_and_viewport_stays_on_the_map() {
        let mut vm = test_fixture_vm();
        let rect = Rect::new(70.0, 50.0, 464.0, 380.0);
        vm.visible_bars = 4;
        vm.clips = vec![ClipVm {
            length_ticks: vm.bar_ticks() * 5.0,
            ..ClipVm::default()
        }];
        let overview = layout_arranger(rect, &vm).overview(&vm);
        let duration = overview.duration(&vm);
        assert!(duration.starts_with("5 小节"));
        for (zoom, origin) in [(8, -0.5), (16, 20.0), (64, 2.0)] {
            vm.visible_bars = zoom;
            vm.arranger_origin_tick = origin * vm.bar_ticks();
            vm.arranger_overscroll_tick = vm.arranger_origin_tick.min(0.0);
            vm.follow_playhead = false;
            let layout = layout_arranger(rect, &vm);
            let overview = layout.overview(&vm);
            assert_eq!(duration, overview.duration(&vm));
            let view = overview.view(&layout);
            assert!(view.x >= overview.plot.x && view.right() <= overview.plot.right() + 0.001);
            let q = overview.extent * 0.33;
            assert!((overview.tick_at(overview.x_at(q)).unwrap() - q).abs() < 0.1);
        }
        let tiny = layout_arranger(Rect::new(0.0, 0.0, 220.0, 440.0), &vm);
        assert_eq!(tiny.overview(&vm).tick_at(128.0), None);
        vm.clips.clear();
        assert_eq!(tiny.overview(&vm).duration(&vm), "尚无片段");
    }

    #[test]
    fn later_tracks_and_custom_clip_colors_survive_overview_compression() {
        let mut vm = test_fixture_vm();
        vm.tracks = (1..=24)
            .map(|id| TrackVm {
                id,
                ..TrackVm::default()
            })
            .collect();
        let color = Color::rgb(0x7E, 0x66, 0xBF);
        vm.clips = vec![ClipVm {
            track_id: 24,
            custom_color: Some(color),
            start_tick: vm.bar_ticks() * 128.0 - 1.0,
            length_ticks: 1.0,
            ..ClipVm::default()
        }];
        let overview = layout_arranger(Rect::new(10.0, 10.0, 800.0, 520.0), &vm).overview(&vm);
        let theme = ThemeId::Day;
        let craft = ThemeCraft::for_theme(theme);
        let mut text = TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        overview.paint_events(&mut ctx, &vm);
        assert!(
            matches!(cmds.as_slice(), [Command::Line {from,to,color:col,..}] if overview.plot.contains(*from) && to.x<=overview.plot.right() && *col==color.with_alpha(0.9))
        );
    }
}
