use crate::arranger::time::SelectedTime;
use crate::snapshot::StudioViewModel;
use purloom_gfx::{Command, Rect};
use purloom_ui_core::{type_scale, TextAlign};
use purloom_widgets::PaintCtx;

pub(super) const HEIGHT: f32 = 75.;

pub(super) fn header(vm: &StudioViewModel, span: SelectedTime) -> (String, String) {
    let name = vm
        .tracks
        .iter()
        .find(|t| t.id == span.track)
        .map_or("未选择轨道", |t| t.name.as_str());
    let count = span.clips(vm).count();
    let contents = if count == 0 {
        "空白".to_owned()
    } else {
        format!("{count} 个片段")
    };
    (
        name.to_owned(),
        format!(
            "{contents} · 时长 {}",
            vm.timecode_between(span.start, span.end)
        ),
    )
}

pub(super) fn paint(ctx: &mut PaintCtx<'_>, vm: &StudioViewModel, span: SelectedTime, body: Rect) {
    let pal = ctx.palette;
    let col = (body.width * 0.5 - 4.).max(0.);
    let pos_style = type_scale::MONO_10_5.with_size(13.).with_weight(600);
    for (x, label, tick, align) in [
        (body.x, "起点", span.start, TextAlign::Start),
        (body.right() - col, "终点", span.end, TextAlign::End),
    ] {
        ctx.text.draw_label(
            label,
            &type_scale::CAPTION_10,
            Rect::new(x, body.y, col, 13.),
            align,
            pal.muted,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &vm.musical_position(tick),
            &pos_style,
            Rect::new(x, body.y + 13., col, 19.),
            align,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &vm.timecode_at(tick),
            &type_scale::MONO_10_5,
            Rect::new(x, body.y + 32., col, 15.),
            align,
            pal.sub,
            ctx.cmds,
        );
    }
    let accent = vm.track_color(span.track, ctx.theme);
    let guide = Rect::new(body.x, body.y + 54., body.width, 10.);
    if guide.width < 3. {
        return;
    }
    ctx.cmds.push(Command::Rect {
        rect: guide,
        radius: 1.,
        color: pal.line.with_alpha(0.46),
    });
    let x_at = |tick: f64| {
        guide.x + guide.width * ((tick - span.start) / (span.end - span.start)).clamp(0., 1.) as f32
    };
    for clip in span.clips(vm) {
        let x = x_at(clip.start_tick).min(guide.right() - 1.);
        let end = x_at(clip.start_tick + clip.length_ticks);
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(x, guide.y, (end - x - 1.).max(1.), guide.height),
            radius: 1.,
            color: accent.mix(pal.ink, 0.21).with_alpha(1.),
        });
    }
    for x in [guide.x, guide.right() - 1.] {
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(x, guide.y - 2., 1., guide.height + 4.),
            radius: 0.,
            color: pal.ink,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{ClipVm, TrackVm, ViewMode};
    #[test]
    fn preview_shows_the_range_track_only_and_treats_the_right_boundary_as_exclusive() {
        let mut vm = StudioViewModel::empty(None);
        vm.view_mode = ViewMode::Arrange;
        vm.selected_track_id = 1;
        vm.bpm = 120.;
        vm.tracks = vec![
            TrackVm {
                id: 1,
                name: "Piano".into(),
                ..TrackVm::default()
            },
            TrackVm {
                id: 2,
                name: "Bass".into(),
                ..TrackVm::default()
            },
        ];
        vm.clips = [(1, 0.), (2, 0.), (2, 960.), (2, 1920.)]
            .into_iter()
            .enumerate()
            .map(|(i, (track_id, start_tick))| ClipVm {
                id: (i + 1) as u64,
                track_id,
                start_tick,
                length_ticks: 960.,
                ..ClipVm::default()
            })
            .collect();
        for (a, b) in [(960., 1920.), (1920., 960.)] {
            let span = SelectedTime::in_arrangement(&vm, Some((2, a, b))).unwrap();
            assert_eq!(
                header(&vm, span),
                ("Bass".into(), "1 个片段 · 时长 00:00.500".into())
            );
        }
        let span = SelectedTime::in_arrangement(&vm, Some((2, 2880., 3840.))).unwrap();
        assert_eq!(
            header(&vm, span),
            ("Bass".into(), "空白 · 时长 00:00.500".into())
        );
        assert!(SelectedTime::in_arrangement(&vm, Some((2, 960., 960.))).is_none());
        vm.view_mode = ViewMode::Edit;
        assert!(SelectedTime::in_arrangement(&vm, Some((2, 0., 960.))).is_none());
    }
}
