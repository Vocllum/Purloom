//! Hover enter/leave and `hover_hint` formatting helpers for `V2Workbench`.

use purloom_ui_core::WidgetId;

use crate::arranger;
use crate::comping;
use crate::device_dock;
use crate::footer;
use crate::inspector;
use crate::mixer;
use crate::peek;
use crate::shell::{V2Workbench, ID_TOAST_DISMISS};
use crate::sidebar;
use crate::topbar;

impl V2Workbench {
    pub(super) fn handle_hover_enter(&mut self, id: WidgetId) {
        if !self.drag_active {
            self.workspace.hover_hint = self.hover_hint_for_widget(id);
        }
    }

    pub(super) fn handle_hover_leave(&mut self) {
        if !self.drag_active {
            self.workspace.hover_hint = None;
        }
    }

    fn hover_hint_for_widget(&self, id: WidgetId) -> Option<String> {
        if id == topbar::ID_MENU {
            return Some("工程菜单 · 新建 / 打开 / 保存 / 导入".to_owned());
        }
        if id == topbar::ID_UNDO {
            return Some("撤销  Ctrl+Z".to_owned());
        }
        if id == topbar::ID_REDO {
            return Some("重做  Ctrl+Shift+Z".to_owned());
        }
        if id == topbar::ID_SAVE {
            return Some("保存工程  Ctrl+S".to_owned());
        }
        if id == topbar::ID_EXPORT {
            return Some("导出音频 / MIDI / DAWproject".to_owned());
        }
        if id == topbar::ID_PLAY {
            return Some("播放 / 暂停  Space".to_owned());
        }
        if id == topbar::ID_STOP {
            return Some("停止".to_owned());
        }
        if id == topbar::ID_RECORD {
            return Some("录制".to_owned());
        }
        if id == topbar::ID_LOOP {
            return Some("循环区间开关".to_owned());
        }
        if id == topbar::ID_METRONOME {
            return Some("节拍器开关".to_owned());
        }
        if id == topbar::ID_AUTOMATION {
            return Some("自动化写入待命".to_owned());
        }
        if id == topbar::ID_BPM_FIELD {
            return Some(format!(
                "速度  {:.2} BPM · 拖拽 / 滚轮调节，Shift 精调，双击重置",
                self.vm.bpm
            ));
        }
        if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
            return Some(format!(
                "全局律动  {}% · 点击切换 / 拖拽调节 / 双击归零",
                self.vm.groove_pct
            ));
        }
        if id == topbar::ID_POS_FIELD {
            return Some("播放头位置 · 上下拖拽微调".to_owned());
        }
        if id == topbar::ID_LAYOUT_PRESET {
            return Some("切换主题 (Day / Night / Meadow / Tide / Aluminum)  T".to_owned());
        }
        if id == topbar::ID_THEME_MENU_BTN {
            return Some("打开主题选择菜单".to_owned());
        }
        if id == footer::ID_ENGINE_GEAR {
            return Some("音频引擎与渲染偏好设置 (采样率 / 缓冲 / 动效)".to_owned());
        }
        if id == footer::ID_VIEW_ARRANGE {
            return Some("编排视图 (Arrange)  1".to_owned());
        }
        if id == footer::ID_VIEW_MIX {
            return Some("混音视图 (Mix)  2".to_owned());
        }
        if id == footer::ID_VIEW_EDIT {
            return Some("钢琴卷帘 (Edit)  3".to_owned());
        }
        if id == footer::ID_TOGGLE_COMP {
            return Some("多轨拼接视图 (Comp)  4".to_owned());
        }
        if id == footer::ID_TOGGLE_LEFT {
            return Some("切换左侧检查器".to_owned());
        }
        if id == footer::ID_TOGGLE_BOTTOM {
            return Some("切换底部设备/混音栏".to_owned());
        }
        if id == footer::ID_TOGGLE_RIGHT {
            return Some("切换右侧浏览器/助手栏".to_owned());
        }
        if id == arranger::ID_SNAP_TOGGLE {
            return Some(format!(
                "吸附网格 {} · 点击开关 / Shift+点击切换精度",
                self.vm.snap_label
            ));
        }
        if id == arranger::ID_GRID_CYCLE {
            return Some(format!("时间轴网格 {} · 点击切换", self.vm.grid_label));
        }
        if id == arranger::ID_CONSOLIDATE {
            return Some("整合选中片段".to_owned());
        }
        if id == arranger::ID_QUANTIZE {
            return Some("量化选中片段或音符".to_owned());
        }
        if id == arranger::ID_BOUNCE {
            return Some("并轨选中片段或轨道".to_owned());
        }
        if id == arranger::ID_MINIMAP {
            return Some("工程缩略图 · 点击或拖拽快速定位".to_owned());
        }
        if id == arranger::ID_TIMELINE {
            return Some("时间轴 · 中键拖拽平移 / Ctrl+滚轮锚点缩放 / Shift+滚轮横向滚动".to_owned());
        }
        if id == inspector::ID_ADD_DEVICE {
            return Some("向当前轨道添加设备".to_owned());
        }
        if id == inspector::ID_ADD_SEND {
            return Some("为当前轨道新建发送总线".to_owned());
        }
        if id == ID_TOAST_DISMISS {
            return Some("点击关闭提示".to_owned());
        }
        for dev in &self.vm.devices {
            for p in &dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    return Some(format!(
                        "{} › {}  {} · 拖拽调节 / Shift 精调 / Alt 调制 / 双击重置",
                        dev.name, p.label, p.readout
                    ));
                }
            }
            if id == device_dock::ID_DEV_PRESET_BASE.child(dev.id) {
                return Some(format!("{} 预设: {} · 点击切换", dev.name, dev.preset));
            }
            if id == device_dock::ID_DEV_BYPASS_BASE.child(dev.id) {
                return Some(format!("{} 旁通开关", dev.name));
            }
        }
        for tr in &self.vm.tracks {
            if id == mixer::ID_MIX_FADER_BASE.child(tr.id)
                || id == arranger::ID_GAIN_BASE.child(tr.id)
            {
                return Some(format!(
                    "{} › 音量  {:.1} dB · 拖拽调节 / Shift 精调 / 双击归零",
                    tr.name, tr.gain_db
                ));
            }
            if id == mixer::ID_MIX_PAN_BASE.child(tr.id) {
                return Some(format!(
                    "{} › 声像  {:+.2} · 拖拽调节 / Shift 精调 / 双击居中",
                    tr.name, tr.pan
                ));
            }
            if id == mixer::ID_MIX_METER_BASE.child(tr.id) {
                return Some(format!("{} 电平表 · 点击清除削波指示", tr.name));
            }
        }
        if id == mixer::ID_MIX_MASTER_METER {
            return Some("主总线响度与削波表 · 点击清除削波指示".to_owned());
        }
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                return Some(format!(
                    "片段 {} · 拖拽移动 / Alt+拖拽复制 / Shift+点击浮窗 / 双击编辑",
                    clip.title
                ));
            }
        }
        for take in &self.vm.comp_takes {
            if id == comping::ID_COMP_TAKE_BASE.child(take.id) {
                return Some(format!(
                    "{} · 水平划选拼接区间 / 点击独奏试听",
                    take.label
                ));
            }
            if id == comping::ID_COMP_TAKE_SOLO_BASE.child(take.id) {
                return Some(format!("{} 独奏试听开关", take.label));
            }
        }
        for item in &self.vm.browser_items {
            if id == sidebar::ID_ITEM_BASE.child(item.id) {
                return Some(format!(
                    "{} ({}) · 单击试听 / 双击或拖拽插入",
                    item.name, item.subtitle
                ));
            }
        }
        None
    }
}
