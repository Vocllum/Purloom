use super::*;
use crate::snapshot::V2Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParallelDraft {
    Empty,
    Wrap(u64),
    Unavailable(&'static str),
}

pub(super) fn can_wrap(device: &DeviceVm, has_graph: bool) -> bool {
    !has_graph
        && device.container.is_none()
        && (matches!(device.kind, DeviceKindVm::Gain | DeviceKindVm::PeakEq)
            || matches!(&device.kind, DeviceKindVm::Generic{suite_id,..} if suite_id=="purloom.lowpass"))
}

impl ParallelDraft {
    pub(crate) fn for_chain(vm: &StudioViewModel) -> Self {
        if vm.selected_track().is_none() {
            return Self::Unavailable("请先选择轨道");
        }
        if vm.devices.iter().any(|d| d.container.is_some()) {
            return Self::Unavailable("在现有容器中添加并行层");
        }
        let Some(target) = vm.selected_device().or_else(|| vm.devices.last()) else {
            return Self::Empty;
        };
        if !can_wrap(target, vm.device_graph(target.id).is_some()) {
            return Self::Unavailable("请选择单独的增益、峰值均衡或低通");
        }
        if !target.enabled {
            return Self::Unavailable("请先启用这台设备");
        }
        if vm.playing || vm.recording {
            return Self::Unavailable("停止播放或录音后再封装");
        }
        Self::Wrap(target.id)
    }

    pub(crate) fn action(self, track_id: u64) -> Option<V2Action> {
        match self {
            Self::Wrap(device_id) => Some(V2Action::WrapDeviceInContainer {
                track_id,
                device_id,
            }),
            Self::Empty => Some(V2Action::AddDevice {
                track_id,
                kind: "purloom.fx-layer".to_owned(),
            }),
            Self::Unavailable(_) => None,
        }
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            Self::Wrap(_) => "保留原声，调高第 2 层可混入干声",
            Self::Empty => "在当前轨道添加 FX Layer",
            Self::Unavailable(reason) => reason,
        }
    }

    pub(super) fn enabled(self) -> bool {
        !matches!(self, Self::Unavailable(_))
    }

    pub(super) fn paint(
        self,
        ctx: &mut PaintCtx<'_>,
        lane: Rect,
        button: Rect,
        vm: &StudioViewModel,
        input: &InputState,
    ) {
        let pal = ctx.palette;
        let cy = lane.center().y;
        let width = (button.x - lane.x - 28.0).max(0.0);
        let show_detail = width >= 180.0;
        ctx.cmds.push(Command::RoundedRect {
            rect: lane,
            radii: [radius::CARD; 4],
            fill: pal.well.with_alpha(0.30),
            border_color: pal.line.with_alpha(0.52),
            border_width: 1.0,
        });
        let mut x = lane.x + 12.0;
        if width >= 240.0 {
            draw_icon(
                Icon::Layers,
                Rect::new(x, cy - 11.0, 22.0, 22.0),
                pal.muted,
                ctx.cmds,
            );
            x += 31.0;
        }
        let w = (button.x - x - 12.0).max(0.0);
        let label = vm
            .selected_device()
            .or_else(|| vm.devices.last())
            .map_or("空设备链", |dev| dev.name.as_str());
        let heading = if self.enabled() || show_detail {
            label
        } else {
            self.hint()
        };
        ctx.text.draw_label(
            heading,
            &type_scale::LABEL_12,
            Rect::new(x, cy - 9.0 - if show_detail { 9.0 } else { 0.0 }, w, 18.0),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        if show_detail {
            ctx.text.draw_label(
                self.hint(),
                &type_scale::SMALL_10_5,
                Rect::new(x, cy + 1.0, w, 18.0),
                TextAlign::Start,
                pal.sub,
                ctx.cmds,
            );
        }
        draw_pill_button(
            ctx,
            button,
            Some(if matches!(self, Self::Empty) {
                "添加 FX Layer"
            } else {
                "转为并行层"
            }),
            Some(Icon::Layers),
            PillVariant::Neutral,
            WidgetState::from_input(ID_DOCK_ADD_PARALLEL_LANE, input).disabled(!self.enabled()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_audio_leaf_targets_offer_a_parallel_conversion() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.playing = false;
        vm.recording = false;
        let control = vm.selected_device_id;
        let slot = vm.devices.iter().position(|d| d.id == control).unwrap();
        assert!(ParallelDraft::for_chain(&vm)
            .action(vm.selected_track_id)
            .is_none());
        for kind in [
            DeviceKindVm::Gain,
            DeviceKindVm::PeakEq,
            DeviceKindVm::Generic {
                suite_id: "purloom.lowpass".into(),
                category: "effects".into(),
            },
        ] {
            vm.devices[slot].kind = kind;
            assert!(
                matches!(ParallelDraft::for_chain(&vm).action(vm.selected_track_id),
                Some(V2Action::WrapDeviceInContainer { device_id,track_id }) if device_id==control && track_id==vm.selected_track_id)
            );
        }
        vm.devices[slot].enabled = false;
        assert!(!ParallelDraft::for_chain(&vm).enabled());
        vm.devices[slot].enabled = true;
        vm.playing = true;
        assert!(!ParallelDraft::for_chain(&vm).enabled());
        vm.playing = false;
        vm.devices.clear();
        assert_eq!(ParallelDraft::for_chain(&vm), ParallelDraft::Empty);
        vm.selected_track_id = 0;
        assert!(!ParallelDraft::for_chain(&vm).enabled());
    }
}
