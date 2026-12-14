use super::*;
use crate::track_identity::{TrackIdentity, GAP, WIDTH};

pub const ID_RACK_PREV: WidgetId = WidgetId::named("dock.rack.prev");
pub const ID_RACK_NEXT: WidgetId = WidgetId::named("dock.rack.next");
pub const ID_RACK_POSITION: WidgetId = WidgetId::named("dock.rack.position");
pub const ID_RACK_JUMP_BASE: WidgetId = WidgetId::named("dock.rack.jump");

pub(crate) fn rack_target(vm: &StudioViewModel, id: WidgetId) -> Option<u64> {
    let devices = &vm.devices;
    let slot = || devices.iter().position(|d| d.id == vm.selected_device_id);
    let target = match id {
        ID_RACK_PREV => devices.get(slot()?.checked_sub(1)?),
        ID_RACK_NEXT => devices.get(slot().map_or(0, |n| n + 1)),
        ID_RACK_POSITION => vm.selected_device().or_else(|| devices.first()),
        _ => devices.iter().find(|d| id == ID_RACK_JUMP_BASE.child(d.id)),
    }?;
    Some(target.id)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RackHeader {
    title: Rect,
    previous: Rect,
    next: Rect,
    position: Rect,
    chain: Rect,
    selected: Option<usize>,
    count: usize,
}

impl RackHeader {
    pub(super) fn layout(
        header: Rect,
        tabs: Rect,
        lanes: Rect,
        mods: Rect,
        vm: &StudioViewModel,
    ) -> Self {
        let start = tabs.right() + 8.0;
        let right = [lanes, mods]
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| r.x - 6.0)
            .fold(header.right() - 10.0, f32::min);
        let y = header.center().y - 11.0;
        let count = vm.devices.len();
        let mut nav = Self {
            title: Rect::new(start, y, (right - start).max(0.0), 22.0),
            count,
            selected: vm
                .devices
                .iter()
                .position(|d| d.id == vm.selected_device_id),
            ..Self::default()
        };
        if count < 2 {
            return nav;
        }
        let digits = count.ilog10() as f32 + 1.0;
        let center_w = 22.0 + digits * 14.0;
        let nav_width = center_w + 48.0;
        if right - start < nav_width {
            return nav;
        }
        nav.next = Rect::new(right - 24.0, y, 24.0, 22.0);
        nav.position = Rect::new(nav.next.x - center_w, y, center_w, 22.0);
        nav.previous = Rect::new(right - nav_width, y, 24.0, 22.0);
        nav.title.width = (nav.previous.x - start - 4.0).max(0.0);
        let map_width = count as f32 * 22.0;
        if nav.title.width >= 168.0 + map_width {
            nav.chain = Rect::new(nav.title.right() - map_width, y, map_width, 22.0);
            nav.title.width -= map_width + 8.0;
        }
        nav
    }

    fn steps(&self) -> [(WidgetId, Icon, Rect, bool); 2] {
        [
            (
                ID_RACK_PREV,
                Icon::ChevronLeft,
                self.previous,
                self.selected.is_some_and(|i| i > 0),
            ),
            (
                ID_RACK_NEXT,
                Icon::Expand,
                self.next,
                self.selected.is_none_or(|i| i + 1 < self.count),
            ),
        ]
    }

    fn marker(&self, i: usize) -> Rect {
        Rect::new(
            self.chain.x + i as f32 * 22.0,
            self.chain.y,
            22.0,
            self.chain.height,
        )
    }

    pub(super) fn register(&self, cards: &[DeviceCardLayout], hits: &mut HitStack) {
        if self.position.is_empty() {
            return;
        }
        for (id, _, rect, enabled) in self.steps() {
            if enabled {
                hits.add(HitRegion::new(id, rect, Sense::CLICK).cursor(CursorIcon::Pointer));
            }
        }
        hits.add(
            HitRegion::new(ID_RACK_POSITION, self.position, Sense::CLICK | Sense::FOCUS)
                .cursor(CursorIcon::Pointer),
        );
        if !self.chain.is_empty() {
            for (i, card) in cards.iter().enumerate() {
                hits.add(
                    HitRegion::new(
                        ID_RACK_JUMP_BASE.child(card.device_id),
                        self.marker(i),
                        Sense::CLICK,
                    )
                    .cursor(CursorIcon::Pointer),
                );
            }
        }
    }

    pub(super) fn paint(&self, ctx: &mut PaintCtx<'_>, vm: &StudioViewModel, input: &InputState) {
        paint_track_title(ctx, self.title, vm, None);
        if self.position.is_empty() {
            return;
        }
        for (id, icon, rect, enabled) in self.steps() {
            draw_pill_button(
                ctx,
                rect,
                None,
                Some(icon),
                PillVariant::Ghost,
                WidgetState::from_input(id, input).disabled(!enabled),
            );
        }
        let pal = ctx.palette;
        let count = vm.devices.len();
        let position = self
            .selected
            .map_or_else(|| format!("–/{count}"), |i| format!("{}/{count}", i + 1));
        let state = WidgetState::from_input(ID_RACK_POSITION, input);
        draw_pill_button(ctx, self.position, None, None, PillVariant::Ghost, state);
        ctx.text.draw_label(
            &position,
            &type_scale::READOUT_11,
            self.position,
            TextAlign::Center,
            pal.ink,
            ctx.cmds,
        );
        if self.chain.is_empty() {
            return;
        }
        for (i, device) in vm.devices.iter().enumerate() {
            let id = ID_RACK_JUMP_BASE.child(device.id);
            let rect = self.marker(i);
            let active = vm.selected_device_id == device.id;
            let hovered = input.hovered() == Some(id);
            let ink = if active {
                pal.select
            } else if hovered {
                pal.ink
            } else {
                pal.muted
            };
            let h = if active || hovered { 10.0 } else { 6.0 };
            let step = Rect::new(rect.x + 2.0, rect.center().y - h * 0.5, rect.width - 4.0, h);
            ctx.cmds.push(Command::RoundedRect {
                rect: step,
                radii: [2.0; 4],
                fill: if device.enabled {
                    ink.with_alpha(if active || hovered { 1.0 } else { 0.5 })
                } else {
                    Color::TRANSPARENT
                },
                border_color: ink,
                border_width: if device.enabled { 0.0 } else { 1.0 },
            });
            if active {
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(step.center().x - 3.0, step.bottom() + 2.0, 6.0, 1.5),
                    color: ink,
                    radius: 0.75,
                });
            }
        }
    }
}

pub(super) fn paint_track_title(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    vm: &StudioViewModel,
    prompt: Option<&str>,
) {
    if rect.width < WIDTH {
        return;
    }
    let pal = ctx.palette;
    let mut x = rect.x;
    let title = if let Some(mark) = TrackIdentity::find(vm, vm.selected_track_id) {
        mark.paint(
            ctx,
            Rect::new(x, rect.center().y - 10.0, WIDTH, 20.0),
            true,
            false,
        );
        x += WIDTH + GAP;
        &mark.track.name[..]
    } else {
        "未选择轨道"
    };
    let remaining = (rect.right() - x).max(0.0);
    if remaining < 20.0 {
        return;
    }
    let width = ctx
        .text
        .measure(title, &type_scale::LABEL_12)
        .0
        .ceil()
        .clamp(20.0, 116.0)
        .min(if remaining >= 120.0 {
            remaining * 0.52
        } else {
            remaining
        });
    ctx.text.draw_label(
        title,
        &type_scale::LABEL_12,
        Rect::new(x, rect.y, width, rect.height),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    x += width + 4.0;
    if rect.right() - x < 52.0 {
        return;
    }
    let device = vm
        .selected_device()
        .or_else(|| vm.devices.first().filter(|_| vm.devices.len() == 1));
    draw_icon(
        Icon::Expand,
        Rect::new(x, rect.center().y - 6.0, 12.0, 12.0),
        pal.muted,
        ctx.cmds,
    );
    x += 16.0;
    let name = prompt.unwrap_or_else(|| device.map_or("设备链", |d| d.name.as_str()));
    let mut right = rect.right();
    if prompt.is_none() && device.is_some_and(|d| !d.enabled) && right - x >= 65.0 {
        let name_width = ctx.text.measure(name, &type_scale::BODY_12).0.ceil();
        right = (x + name_width + 6.0).min(right - 30.0);
        ctx.text.draw_label(
            "旁通",
            &type_scale::SMALL_10_5,
            Rect::new(right, rect.y, 30.0, rect.height),
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
        right -= 4.0;
    }
    ctx.text.draw_label(
        name,
        &type_scale::BODY_12,
        Rect::new(x, rect.y, right - x, rect.height),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_is_stationary_and_actionable_at_the_end_of_a_long_chain() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.devices[1].kind = DeviceKindVm::Gain;
        vm.playing = false;
        let ws = Workspace {
            bottom_tab: BottomTab::Devices,
            ..Workspace::default()
        };
        for width in [464.0, 844.0] {
            let rect = Rect::new(112.0, 379.0, width, 412.0);
            vm.dock_scroll_x = 0.0;
            let start = layout_dock(rect, &vm, &ws);
            vm.dock_scroll_x = 1e5;
            let end = layout_dock(rect, &vm, &ws);
            assert!(end.scroll_x > 0.0);
            assert_eq!(
                start.parallel_add_btn, end.parallel_add_btn,
                "the route action is not a chain insert"
            );
            assert!(end.body.contains(end.parallel_add_btn.center()));
            let mut hits = HitStack::default();
            register_dock_hits(&end, &mut hits);
            assert_eq!(
                hits.get(ID_DOCK_ADD_PARALLEL_LANE).unwrap().rect,
                end.parallel_add_btn
            );
        }
    }
    #[test]
    fn navigator_yields_space_to_track_identity_and_commands_as_width_changes() {
        let vm = crate::snapshot::test_fixture_vm();
        let ws = Workspace {
            bottom_tab: BottomTab::Devices,
            ..Default::default()
        };
        for width in [260.0, 301.0, 380.0, 464.0, 500.0, 848.0, 1248.0] {
            let dock = layout_dock(Rect::new(10.0, 88.0, width, 264.0), &vm, &ws);
            let nav = dock.rack_header;
            if width >= 464.0 {
                assert!(!nav.position.is_empty());
            }
            if width >= 848.0 {
                assert!(!nav.chain.is_empty());
            }
            let boxes = [
                dock.tab_bar,
                nav.title,
                nav.chain,
                nav.previous,
                nav.position,
                nav.next,
                dock.lanes_toggle_btn,
                dock.mod_header_btn,
            ];
            for (i, area) in boxes.iter().enumerate().filter(|(_, r)| !r.is_empty()) {
                assert!(
                    dock.header.contains(area.center()),
                    "outside {width} {area:?}"
                );
                for other in boxes.iter().skip(i + 1).filter(|r| !r.is_empty()) {
                    assert!(
                        !area.intersects(*other),
                        "overlap at {width}: {area:?} vs {other:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn no_selection_and_both_chain_edges_have_no_phantom_neighbors() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.selected_device_id = 0;
        assert_eq!(rack_target(&vm, ID_RACK_PREV), None);
        assert_eq!(rack_target(&vm, ID_RACK_NEXT), Some(vm.devices[0].id));
        assert_eq!(rack_target(&vm, ID_RACK_POSITION), Some(vm.devices[0].id));
        vm.selected_device_id = vm.devices[0].id;
        assert_eq!(rack_target(&vm, ID_RACK_PREV), None);
        vm.selected_device_id = vm.devices.last().unwrap().id;
        assert_eq!(rack_target(&vm, ID_RACK_NEXT), None);
        vm.devices.clear();
        assert_eq!(rack_target(&vm, ID_RACK_NEXT), None);
        assert_eq!(rack_target(&vm, ID_RACK_POSITION), None);
    }
}
