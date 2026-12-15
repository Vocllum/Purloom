use super::ClipDockLayout;
use crate::arranger::time::{guides_for_grid, BarGuide};
use crate::snapshot::{ClipKindVm, ClipVm, StudioViewModel};
use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{type_scale, CanvasViewport, TextAlign};
use purloom_widgets::PaintCtx;

impl ClipDockLayout {
    pub(super) fn preview_time_bounds(&self, kind: ClipKindVm) -> Rect {
        let r = self.preview_rect;
        if kind == ClipKindVm::Midi && self.docked_piano_roll.is_none() {
            Rect::new(r.x + 4., r.y, (r.width - 8.).max(0.), r.height)
        } else {
            r
        }
    }

    pub(crate) fn tick_at(&self, clip: &ClipVm, x: f32) -> f64 {
        let r = self.preview_time_bounds(clip.kind);
        let frac = ((x - r.x) / r.width.max(1.)).clamp(0., 1.);
        (clip.start_tick + f64::from(frac) * clip.length_ticks.max(1.))
            .round()
            .max(0.)
    }
}

fn timing(vm: &StudioViewModel, clip: &ClipVm) -> [(&'static str, String); 3] {
    [
        ("起", vm.musical_position(clip.start_tick)),
        (
            "长",
            vm.musical_duration(clip.start_tick, clip.length_ticks),
        ),
        (
            "时长",
            vm.timecode_between(clip.start_tick, clip.start_tick + clip.length_ticks),
        ),
    ]
}

pub(super) fn paint_title(ctx: &mut PaintCtx<'_>, vm: &StudioViewModel, clip: &ClipVm, r: Rect) {
    let pal = ctx.palette;
    let name = clip.title.trim();
    let usable = ctx.text.measure(name, &type_scale::LABEL_12).0.ceil() + 2.;
    let keep = usable.clamp(42., (r.width * 0.38).clamp(52., 148.));
    let meta = timing(vm, clip);
    let numeric = type_scale::MONO_10_5.with_size(11.5);
    let mut fields = [(0., 0.); 3];
    let mut reserved = 0.;
    for ((label, value), slot) in meta.iter().zip(fields.iter_mut()) {
        let tag = ctx.text.measure(label, &type_scale::CAPTION_10).0.ceil() + 1.;
        let num = ctx.text.measure(value, &numeric).0.ceil() + 2.;
        let needed = 12. + tag + 4. + num;
        if needed + reserved + keep > r.width {
            break;
        }
        *slot = (tag, num);
        reserved += needed;
    }
    let title_w = usable.min(r.width - reserved);
    ctx.text.draw_label(
        name,
        &type_scale::LABEL_12,
        Rect::new(r.x, r.y, title_w, r.height),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let mut x = r.x + title_w;
    for ((label, value), (tag, num)) in meta.iter().zip(fields) {
        if tag == 0. {
            break;
        }
        x += 12.;
        ctx.text.draw_label(
            label,
            &type_scale::CAPTION_10,
            Rect::new(x, r.y, tag, r.height),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        x += tag + 4.;
        ctx.text.draw_label(
            value,
            &numeric,
            Rect::new(x, r.y, num, r.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        x += num;
    }
}

fn preview_bars(vm: &StudioViewModel, clip: &ClipVm, bounds: Rect) -> Vec<BarGuide> {
    let vp = CanvasViewport {
        origin_tick: clip.start_tick,
        px_per_tick: f64::from(bounds.width) / clip.length_ticks.max(1.),
        ..CanvasViewport::new(bounds)
    };
    guides_for_grid(vm, vp, "1 小节")
}

pub(super) fn paint_ruler(
    ctx: &mut PaintCtx<'_>,
    vm: &StudioViewModel,
    clip: &ClipVm,
    pr: Rect,
    ruler: Rect,
) {
    let pal = ctx.palette;
    let mut next_label = pr.x;
    for bar in preview_bars(vm, clip, pr) {
        if bar.x >= pr.right() {
            break;
        }
        if bar.x > pr.x + 0.5 {
            ctx.cmds.push(Command::Line {
                from: Point::new(bar.x, pr.y),
                to: Point::new(bar.x, pr.bottom()),
                width: if bar.strong() { 1. } else { 0.75 },
                color: pal.line.with_alpha(if bar.strong() { 0.8 } else { 0.5 }),
            });
        }
        let x = bar.x.max(pr.x) + 4.;
        if x < next_label {
            continue;
        }
        let label = if bar.tick < clip.start_tick {
            vm.musical_position(clip.start_tick)
        } else {
            (bar.index + 1).to_string()
        };
        let width = ctx.text.measure(&label, &type_scale::MONO_10_5).0.ceil() + 2.;
        if x + width > pr.right() {
            continue;
        }
        ctx.text.draw_label(
            &label,
            &type_scale::MONO_10_5,
            Rect::new(x, ruler.y, width, ruler.height),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        next_label = x + width + 9.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_core::{Command as Edit, History, Meter, MeterMap, Project, Tick};
    use purloom_ui_core::PPQ;
    fn mixed() -> StudioViewModel {
        let mut project = Project::new();
        let meter_map = MeterMap::new(&[
            (Tick::ZERO, Meter::new(4, 4).unwrap()),
            (Tick(7680), Meter::new(3, 4).unwrap()),
            (Tick(13440), Meter::new(6, 8).unwrap()),
        ])
        .unwrap();
        History::new()
            .do_(&mut project, Edit::SetMeterMap { meter_map })
            .unwrap();
        StudioViewModel::from_project(&project, None)
    }
    #[test]
    fn clip_title_and_preview_share_the_project_meter_and_nonzero_origin() {
        let vm = mixed();
        let clip = ClipVm {
            length_ticks: 20. * PPQ,
            ..Default::default()
        };
        let meta = timing(&vm, &clip);
        assert_eq!(meta[0].1, "1.1.1");
        assert_eq!(meta[1].1, "6.0.0");
        let bounds = Rect::new(30., 80., 200., 120.);
        let bars = preview_bars(&vm, &clip, bounds);
        assert_eq!(
            bars.iter()
                .map(|bar| (bar.index, bar.x))
                .collect::<Vec<_>>(),
            [
                (0, 30.),
                (1, 70.),
                (2, 110.),
                (3, 140.),
                (4, 170.),
                (5, 200.)
            ]
        );
        let partial = ClipVm {
            start_tick: 11.5 * PPQ,
            length_ticks: 4. * PPQ,
            ..Default::default()
        };
        assert_eq!(timing(&vm, &partial)[0].1, "4.1.3");
        let bars = preview_bars(&vm, &partial, bounds);
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].x, 5.);
        assert_eq!(bars[1].x, 155.);
        assert_eq!(bars[1].signature, (6, 8));
    }
    #[test]
    fn clip_seek_respects_inset_midi_edges_and_full_audio_width() {
        let layout = ClipDockLayout {
            preview_rect: Rect::new(10., 20., 200., 80.),
            ..Default::default()
        };
        let mut clip = ClipVm {
            kind: ClipKindVm::Midi,
            start_tick: 300.,
            length_ticks: 2000.,
            ..Default::default()
        };
        assert_eq!(layout.tick_at(&clip, 14.), 300.);
        assert_eq!(layout.tick_at(&clip, 206.), 2300.);
        clip.kind = ClipKindVm::Audio;
        assert_eq!(layout.tick_at(&clip, 14.), 340.);
        assert_eq!(layout.tick_at(&clip, 206.), 2260.);
    }

    #[test]
    fn hourly_overviews_bound_work_by_visible_pixels_not_material_length() {
        let vm = mixed();
        let clip = ClipVm {
            length_ticks: 300_000. * PPQ,
            ..Default::default()
        };
        let bars = preview_bars(&vm, &clip, Rect::new(0., 0., 160., 125.));
        assert!(!bars.is_empty() && bars.len() <= 43);
    }
}
