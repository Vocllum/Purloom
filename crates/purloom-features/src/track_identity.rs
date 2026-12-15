use purloom_gfx::{Color, Command, Rect};
use purloom_ui_core::{type_scale, wcag_contrast_ratio, InputState, Palette, TextAlign, WidgetId};
use purloom_widgets::{draw_icon, Icon, MsrSlot, PaintCtx, TrackMsrState};

use crate::snapshot::{StudioViewModel, TrackKindVm, TrackVm};

pub(crate) const WIDTH: f32 = 24.0;
pub(crate) const GAP: f32 = 6.0;

#[derive(Clone, Copy)]
pub(crate) struct TrackIdentity<'a> {
    pub track: &'a TrackVm,
    ordinal: usize,
}

impl<'a> TrackIdentity<'a> {
    pub fn find(vm: &'a StudioViewModel, id: u64) -> Option<Self> {
        vm.tracks
            .iter()
            .enumerate()
            .find(|(_, t)| t.id == id)
            .map(|(slot, track)| Self {
                track,
                ordinal: slot + 1,
            })
    }

    pub fn master(track: &'a TrackVm) -> Self {
        Self { track, ordinal: 0 }
    }

    pub fn paint(&self, ctx: &mut PaintCtx<'_>, rect: Rect, selected: bool, focused: bool) {
        let accent = self
            .track
            .custom_color
            .unwrap_or_else(|| self.track.hue.color(ctx.theme));
        paint_mark(
            ctx,
            rect,
            self.track.kind,
            self.ordinal,
            accent,
            selected,
            focused,
        )
    }
}

pub(crate) fn paint_master_mark(ctx: &mut PaintCtx<'_>, rect: Rect) {
    let accent = purloom_ui_core::ClipHue::Slate.color(ctx.theme);
    paint_mark(ctx, rect, TrackKindVm::Master, 0, accent, false, false);
}

fn mark_colors(pal: &Palette, accent: Color, selected: bool) -> (Color, Color) {
    let fill = pal
        .sheet
        .mix(accent, if selected { 0.26 } else { 0.12 })
        .with_alpha(1.0);
    let ink = pal.ink.mix(accent, 0.28).with_alpha(1.0);
    let foreground = if wcag_contrast_ratio(ink, fill) >= 4.5 {
        ink
    } else if wcag_contrast_ratio(pal.ink, fill) >= 4.5 {
        pal.ink
    } else if wcag_contrast_ratio(Color::rgb(0, 0, 0), fill) >= 4.5 {
        Color::rgb(0, 0, 0)
    } else {
        Color::rgb(255, 255, 255)
    };
    (fill, foreground)
}

fn paint_mark(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    kind: TrackKindVm,
    ordinal: usize,
    accent: Color,
    selected: bool,
    focused: bool,
) {
    let pal = ctx.palette;
    let (fill, ink) = mark_colors(pal, accent, selected);
    let tall = rect.height >= 32.0;
    ctx.cmds.push(Command::Rect {
        rect,
        radius: 3.5,
        color: fill,
    });
    ctx.cmds.push(Command::Rect {
        rect: Rect::new(rect.x, rect.y, 2.5, rect.height),
        radius: 1.25,
        color: accent,
    });
    let body = Rect::new(rect.x + 2.0, rect.y, rect.width - 2.0, rect.height);
    if kind != TrackKindVm::Master {
        let text = format!("{ordinal:02}");
        let style = type_scale::MONO_10_5
            .with_weight(600)
            .with_size(if ordinal > 999 { 8.5 } else { 10.5 });
        let digits = if tall {
            Rect::new(body.x, body.y + 1.0, body.width, body.height * 0.5 - 1.0)
        } else {
            body
        };
        ctx.text
            .draw_label(&text, &style, digits, TextAlign::Center, ink, ctx.cmds);
    }
    if tall || kind == TrackKindVm::Master {
        let icon = match kind {
            TrackKindVm::Audio => Icon::TrackAudio,
            TrackKindVm::Midi => Icon::TrackMidi,
            TrackKindVm::AudioOrInstrument => Icon::Synth,
            TrackKindVm::Group => Icon::Folder,
            TrackKindVm::Return => Icon::Reverse,
            TrackKindVm::Master => Icon::Layers,
        };
        let y = if tall && kind != TrackKindVm::Master {
            body.y + body.height * 0.75 - 1.0
        } else {
            body.center().y
        };
        draw_icon(
            icon,
            Rect::new(body.center().x - 7.0, y - 7.0, 14.0, 14.0),
            ink,
            ctx.cmds,
        );
    }
    if focused {
        ctx.cmds.push(Command::Outline {
            rect: rect.inflate(1.0),
            radius: 4.5,
            width: 1.25,
            color: pal.select,
        });
    }
}

pub(crate) fn msr_state(
    track: &TrackVm,
    input: &InputState,
    buttons: [WidgetId; 3],
) -> TrackMsrState {
    let slots = [MsrSlot::Mute, MsrSlot::Solo, MsrSlot::Arm];
    let ids = buttons.map(|base| base.child(track.id));
    let hovered = ids
        .iter()
        .position(|&id| input.hovered() == Some(id))
        .map(|n| slots[n]);
    let pressed = ids
        .iter()
        .position(|&id| input.is_pressed(id))
        .map(|n| slots[n]);
    TrackMsrState {
        mute: track.mute,
        solo: track.solo,
        arm: track.arm,
        auto_open: None,
        hovered,
        pressed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_ui_core::{ClipHue, ThemeId};

    #[test]
    fn track_mark_ink_is_readable_in_every_palette_including_user_extremes() {
        for theme in ThemeId::ALL {
            for accent in ClipHue::ALL.into_iter().map(|h| h.color(theme)).chain([
                Color::rgb(0, 0, 0),
                Color::rgb(255, 255, 255),
                Color::rgb(255, 255, 0),
            ]) {
                for selected in [false, true] {
                    let (fill, ink) = mark_colors(theme.palette(), accent, selected);
                    assert!(
                        wcag_contrast_ratio(fill, ink) >= 4.5,
                        "{theme:?} {accent:?} {selected}"
                    );
                }
            }
        }
    }
    #[test]
    fn track_number_uses_project_order_even_for_collapsed_children_and_reordered_strips() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let group = vm
            .tracks
            .iter_mut()
            .find(|t| t.kind == TrackKindVm::Group)
            .unwrap();
        group.folded = true;
        let group_id = group.id;
        let child = vm
            .tracks
            .iter()
            .position(|t| t.parent_group == Some(group_id))
            .unwrap();
        let child_id = vm.tracks[child].id;
        let a = crate::arranger::layout_arranger(Rect::new(0.0, 0.0, 1200.0, 800.0), &vm);
        assert!(!a.rows.iter().any(|r| r.track_id == child_id));
        let m = crate::mixer::layout_mixer(Rect::new(0.0, 0.0, 1200.0, 400.0), &vm);
        let child_strip = m
            .strips
            .iter()
            .position(|s| s.track_id == child_id)
            .unwrap();
        let group_strip = m
            .strips
            .iter()
            .position(|s| s.track_id == group_id)
            .unwrap();
        assert!(child_strip < group_strip);
        assert_eq!(
            TrackIdentity::find(&vm, child_id).unwrap().ordinal,
            child + 1
        );
        vm.tracks
            .iter_mut()
            .find(|t| t.id == group_id)
            .unwrap()
            .folded = false;
        assert_eq!(
            TrackIdentity::find(&vm, child_id).unwrap().ordinal,
            child + 1
        );
    }
}
