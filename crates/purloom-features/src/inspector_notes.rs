use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, WidgetId, ZLayer,
    PPQ,
};
use purloom_widgets::PaintCtx;

use crate::piano_roll::pitch_label;
use crate::snapshot::{
    ExprLaneKind, HistogramSummaryVm, NoteMultiSelectSummaryVm, StudioViewModel,
};

pub(super) const HEIGHT: f32 = 100.;
pub const ID_INSP_PITCH_BASE: WidgetId = WidgetId::named("inspector.pitch.bin");
pub const ID_INSP_NOTE_BASE: WidgetId = WidgetId::named("inspector.note.readout");

const FIELDS: [(&str, Option<ExprLaneKind>); 6] = [
    ("力度", Some(ExprLaneKind::Velocity)),
    ("释放力度", None),
    ("概率", Some(ExprLaneKind::Chance)),
    ("弯音 st", Some(ExprLaneKind::Pitch)),
    ("压力", Some(ExprLaneKind::Pressure)),
    ("音色", Some(ExprLaneKind::Timbre)),
];

pub(crate) fn inspector_expression(id: WidgetId) -> Option<ExprLaneKind> {
    FIELDS
        .iter()
        .enumerate()
        .find(|(i, _)| id == ID_INSP_NOTE_BASE.child(*i as u64))
        .and_then(|(_, f)| f.1)
}

pub(crate) fn inspector_pitch(id: WidgetId) -> Option<i32> {
    (0..128)
        .find(|&key| id == ID_INSP_PITCH_BASE.child(key))
        .map(|n| n as i32)
}

#[derive(Clone, Debug)]
struct PitchBin {
    pitch: usize,
    count: usize,
    x: f32,
    bar: Rect,
    hit: Rect,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Notes {
    area: Rect,
    fields: Vec<Rect>,
    bins: Vec<PitchBin>,
    octaves: Vec<(usize, f32)>,
}

impl Notes {
    pub(super) fn new(area: Rect, vm: &StudioViewModel, selected: usize) -> Self {
        let mut panel = Self {
            area,
            ..Self::default()
        };
        if area.width < 16. || area.height < HEIGHT {
            return panel;
        }
        if selected > 0 {
            let width = (area.width - 10.) / 3.;
            for i in 0..6 {
                let x = area.x + (i % 3) as f32 * (width + 5.);
                let y = area.y + 22. + (i / 3) as f32 * 35.;
                panel.fields.push(Rect::new(x, y, width, 33.));
            }
            return panel;
        }
        let mut counts = [0_usize; 128];
        for note in &vm.midi_notes {
            if let Some(count) = counts.get_mut(note.pitch as usize) {
                *count += 1;
            }
        }
        let Some(lo) = counts.iter().position(|&n| n > 0) else {
            return panel;
        };
        let hi = counts.iter().rposition(|&n| n > 0).unwrap_or(lo);
        let mut first = lo / 12 * 12;
        let mut end = ((hi / 12 + 1) * 12).min(128);
        if end - first < 24 {
            if end >= 120 || (lo % 12 < 6 && first > 0) {
                first = first.saturating_sub(12);
            } else {
                end = (end + 12).min(128);
            }
        }
        let step = area.width / (end - first) as f32;
        let center = |i: usize| area.x + ((i - first) as f32 + 0.5) * step;
        let stride = if step * 12. >= 33. { 12 } else { 24 };
        for pitch in (first..end).step_by(stride) {
            panel.octaves.push((pitch, center(pitch)));
        }
        let top = area.y + 24.;
        let h = 46.;
        let peak = counts.iter().max().copied().unwrap_or(1).max(1) as f32;
        let w = (step * 0.74).clamp(1., 9.);
        for (pitch, &count) in counts.iter().enumerate().filter(|(_, n)| **n > 0) {
            let height = (count as f32 / peak * h).max(2.);
            let x = center(pitch);
            let bar = Rect::new(x - w * 0.5, top + h - height, w, height);
            panel.bins.push(PitchBin {
                pitch,
                count,
                x,
                bar,
                hit: Rect::ZERO,
            });
        }
        for i in 0..panel.bins.len() {
            let x = panel.bins[i].x;
            let left = if i == 0 {
                area.x
            } else {
                (panel.bins[i - 1].x + x) * 0.5
            };
            let right = panel
                .bins
                .get(i + 1)
                .map_or(area.right(), |next| (next.x + x) * 0.5);
            let a = left.max(x - 8.);
            let b = right.min(x + 8.);
            panel.bins[i].hit = Rect::new(a, top, b - a, h);
        }
        panel
    }

    pub(super) fn register(&self, hits: &mut HitStack) {
        for bin in &self.bins {
            hits.add(
                HitRegion::new(
                    ID_INSP_PITCH_BASE.child(bin.pitch as u64),
                    bin.hit,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
            );
        }
        for (i, &r) in self.fields.iter().enumerate() {
            if FIELDS[i].1.is_some() {
                hits.add(
                    HitRegion::new(ID_INSP_NOTE_BASE.child(i as u64), r, Sense::CLICK)
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::Pointer),
                );
            }
        }
    }

    pub(super) fn paint(
        &self,
        ctx: &mut PaintCtx<'_>,
        vm: &StudioViewModel,
        summary: &NoteMultiSelectSummaryVm,
        track: Color,
        input: &InputState,
    ) {
        if self.area.is_empty() {
            return;
        }
        if summary.count == 0 {
            self.paint_overview(ctx, track, input);
            return;
        }
        let r = self.area;
        let pal = ctx.palette;
        let mut title = format!("{} 个音符", summary.count);
        let mut span = range_title(summary.pitch.min as i32, summary.pitch.max as i32);
        if summary.count == 1 {
            title = span;
            span = vm
                .midi_notes
                .iter()
                .find(|n| n.selected || vm.selected_note_ids.contains(&n.id))
                .map(|n| {
                    let start = vm.selected_clip().map_or(0., |c| c.start_tick)
                        + (f64::from(n.start_beat) * PPQ).round();
                    let end = start + (f64::from(n.len_beats) * PPQ).round();
                    let first = super::clip_position(vm, start);
                    let last = super::clip_position(vm, end);
                    if first == last {
                        format!("{first} · {:.0} tick", end - start)
                    } else {
                        format!("{first} → {last}")
                    }
                })
                .unwrap_or_default();
        }
        let w = if summary.count == 1 {
            52.
        } else {
            r.width * 0.48
        };
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(r.x, r.y + 2., 3., 14.),
            radius: 1.,
            color: track,
        });
        ctx.text.draw_label(
            &title,
            &type_scale::LABEL_13.with_weight(600),
            Rect::new(r.x + 8., r.y, w - 8., 18.),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &span,
            &type_scale::MONO_10_5,
            Rect::new(r.x + w, r.y, r.width - w, 18.),
            TextAlign::End,
            pal.sub,
            ctx.cmds,
        );
        let values = [
            &summary.velocity,
            &summary.release_velocity,
            &summary.chance,
            &summary.pitch_bend_cents,
            &summary.pressure,
            &summary.timbre,
        ];
        for (i, &rect) in self.fields.iter().enumerate() {
            let (label, lane) = FIELDS[i];
            let id = ID_INSP_NOTE_BASE.child(i as u64);
            let hovered = lane.is_some() && (input.hovered() == Some(id) || input.is_pressed(id));
            let active = vm.pr_expr_visible && lane == Some(vm.expr_lane);
            if active || hovered {
                ctx.cmds.push(Command::Rect {
                    rect,
                    radius: 3.,
                    color: pal.select.with_alpha(if hovered { 0.16 } else { 0.10 }),
                });
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(rect.x, rect.y + 3., 2., rect.height - 6.),
                    radius: 1.,
                    color: pal.select,
                });
            }
            let tx = rect.x + 5.;
            let width = rect.width - 7.;
            ctx.text.draw_label(
                label,
                &type_scale::SMALL_10_5,
                Rect::new(tx, rect.y + 1., width, 13.),
                TextAlign::Start,
                if active || hovered {
                    pal.ink
                } else {
                    pal.muted
                },
                ctx.cmds,
            );
            let value = reading(values[i], i);
            ctx.text.draw_label(
                &value,
                &type_scale::READOUT_11,
                Rect::new(tx, rect.y + 15., width, 16.),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
        }
    }

    fn paint_overview(&self, ctx: &mut PaintCtx<'_>, track: Color, input: &InputState) {
        let r = self.area;
        let pal = ctx.palette;
        let (Some(low), Some(high)) = (self.bins.first(), self.bins.last()) else {
            super::draw_section_header(ctx, r.x, r.y, r.width, "音符", Some("空白片段"));
            ctx.text.draw_label(
                "双击网格添加音符",
                &type_scale::LABEL_12,
                Rect::new(r.x, r.y + 27., r.width, 32.),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            return;
        };
        let hovered = self
            .bins
            .iter()
            .find(|b| input.hovered() == Some(ID_INSP_PITCH_BASE.child(b.pitch as u64)));
        let header = hovered.map_or_else(
            || range_title(low.pitch as i32, high.pitch as i32),
            |b| {
                format!(
                    "{} · {} 个",
                    pitch_label(b.pitch as i32).unwrap_or_default(),
                    b.count
                )
            },
        );
        super::draw_section_header(ctx, r.x, r.y, r.width, "音高分布", Some(&header));
        let floor = r.y + 70.;
        let guide = pal.line.with_alpha(0.7);
        for &(pitch, x) in &self.octaves {
            ctx.cmds.push(Command::Line {
                from: Point::new(x, r.y + 22.),
                to: Point::new(x, floor),
                width: 1.,
                color: guide,
            });
            if let Some(label) = pitch_label(pitch as i32) {
                let px = (x - 10.).clamp(r.x, (r.right() - 22.).max(r.x));
                ctx.text.draw_label(
                    &label,
                    &type_scale::MONO_10_5,
                    Rect::new(px, floor + 2., 22., 14.),
                    TextAlign::Center,
                    pal.muted,
                    ctx.cmds,
                );
            }
        }
        ctx.cmds.push(Command::Line {
            from: Point::new(r.x, floor),
            to: Point::new(r.right(), floor),
            width: 1.,
            color: pal.line_strong,
        });
        let bg = pal.desk.mix(
            pal.sheet,
            pal.sheet.a * ctx.craft.sheet_material.sheet_opacity,
        );
        let bar_color = super::chart_ink(bg, track, pal.ink);
        for bin in &self.bins {
            let is_hovered = hovered.is_some_and(|b| b.pitch == bin.pitch);
            if is_hovered {
                ctx.cmds.push(Command::Rect {
                    rect: bin.hit,
                    radius: 2.,
                    color: pal.select.with_alpha(0.13),
                });
            }
            ctx.cmds.push(Command::Rect {
                rect: bin.bar,
                radius: bin.bar.width.min(2.) * 0.5,
                color: if is_hovered { pal.ink } else { bar_color },
            });
        }
    }
}

fn range_title(lo: i32, hi: i32) -> String {
    let a = pitch_label(lo).unwrap_or_default();
    if lo == hi {
        a
    } else {
        format!("{a} – {}", pitch_label(hi).unwrap_or_default())
    }
}
fn reading(value: &HistogramSummaryVm, index: usize) -> String {
    if value.is_mixed {
        return if index < 2 {
            format!("{:.0}–{:.0}", value.min, value.max)
        } else {
            "混合".to_owned()
        };
    }
    match index {
        0 | 1 => format!("{:.0}", value.mean),
        3 if value.mean.abs() < 5. => "0.0".to_owned(),
        3 => format!("{:+.1}", value.mean / 100.),
        _ => format!("{:.0}%", value.mean),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{HistogramTargetKind, MidiNoteVm};
    use purloom_ui_core::{wcag_contrast_ratio, ClipHue, TextEngine, ThemeCraft, ThemeId};

    fn overview(pitches: impl IntoIterator<Item = i32>, width: f32) -> Notes {
        let vm = StudioViewModel {
            midi_notes: pitches
                .into_iter()
                .map(|pitch| MidiNoteVm {
                    pitch,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        Notes::new(Rect::new(18., 158., width, HEIGHT), &vm, 0)
    }

    #[test]
    fn every_displayed_pitch_has_one_distinct_target_even_at_the_midi_limits() {
        for width in [202., 252., 360.] {
            assert!(overview([-1, 128], width).bins.is_empty());
            for range in [0..=0, 127..=127, 0..=127, 43..=79, 1..=95] {
                let panel = overview(range.clone(), width);
                let mut hits = HitStack::default();
                panel.register(&mut hits);
                assert_eq!(panel.bins.len(), range.count());
                let mut prev = panel.area.x;
                for b in &panel.bins {
                    assert!(b.hit.x >= prev - 1e-4 && b.hit.right() <= panel.area.right() + 1e-4);
                    assert!(b.hit.x <= b.bar.x + 1e-4 && b.hit.right() >= b.bar.right() - 1e-4);
                    let id = hits.hit(b.bar.center(), Sense::CLICK).unwrap().id;
                    assert_eq!(inspector_pitch(id), Some(b.pitch as i32));
                    prev = b.hit.right();
                }
            }
        }
        let sparse = overview([60, 60, 74], 202.);
        assert_eq!(sparse.bins[0].count, 2);
        assert!(sparse.bins[0].hit.right() < sparse.bins[1].hit.x);
    }

    #[test]
    fn displayed_pitch_names_match_the_keyboard_including_flats() {
        for pitch in 0..128 {
            assert_eq!(
                super::super::sections::format_hist_value(
                    pitch as f32,
                    HistogramTargetKind::NotePitch
                ),
                pitch_label(pitch).unwrap()
            );
        }
    }

    #[test]
    fn pitch_bars_remain_visible_on_all_five_sheets() {
        let notes = overview([60], 202.);
        let mut text = TextEngine::bundled_only();
        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            let pal = theme.palette();
            let bg = pal
                .desk
                .mix(pal.sheet, pal.sheet.a * craft.sheet_material.sheet_opacity);
            for hue in ClipHue::ALL {
                let mut commands = vec![];
                let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut commands);
                notes.paint_overview(&mut ctx, hue.color(theme), &InputState::default());
                let Some(Command::Rect { color, .. }) = commands.last() else {
                    panic!()
                };
                let ratio = wcag_contrast_ratio(bg, bg.mix(*color, color.a));
                assert!(ratio >= 3., "{theme:?} {hue:?}: {ratio}");
            }
        }
    }
}
