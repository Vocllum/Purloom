//! Structured hover/focus hint resolution (`[B1]`) and `ToastQueue` / `ToastNotice`
//! real error/notice routing helpers (`[B11]`) for `V2Workbench`.

use purloom_gfx::{Point, Rect};
use purloom_ui_core::{CursorIcon, WidgetId, PPQ};

use crate::arranger::{self, SmartClipZone};
use crate::comping;
use crate::device_dock;
use crate::footer::{
    self, classify_notice, ToastCategory, ToastNoticeEntry, ToastQueue, ToastSeverity,
};
use crate::inspector;
use crate::mixer;
use crate::peek;
use crate::piano_roll;
use crate::selection_bar;
use crate::shell::{
    ToastNotice, V2Workbench, ID_PEEK_XFADE_LEN, ID_SPLIT_BOTTOM, ID_SPLIT_LEFT, ID_SPLIT_RIGHT,
    ID_TOAST_DISMISS,
};
use crate::sidebar;
use crate::snapshot::{ClipKindVm, ClipVm, EditTool, StudioViewModel, TrackKindVm};
use crate::topbar;

/// Structured contextual hint metadata rendered in `footer.rs`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContextHint {
    pub target_path: String,
    pub control_name: String,
    pub formatted_value: String,
    pub mod_summary: Option<String>,
    pub modifier_keys: String,
}

impl ContextHint {
    pub fn new(target_path: impl Into<String>, control_name: impl Into<String>) -> Self {
        Self {
            target_path: target_path.into(),
            control_name: control_name.into(),
            formatted_value: String::new(),
            mod_summary: None,
            modifier_keys: String::new(),
        }
    }

    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.formatted_value = value.into();
        self
    }

    pub fn mod_summary(mut self, mod_summary: impl Into<String>) -> Self {
        let s = mod_summary.into();
        self.mod_summary = (!s.is_empty()).then_some(s);
        self
    }

    pub fn modifiers(mut self, modifiers: impl Into<String>) -> Self {
        self.modifier_keys = modifiers.into();
        self
    }

    /// Formats into the canonical footer line parsed by `footer::parse_hint_line`.
    pub fn format_display(&self) -> String {
        let mut out = String::new();
        if !self.target_path.is_empty() {
            out.push_str(&self.target_path);
            out.push_str(" › ");
        }
        out.push_str(&self.control_name);
        if !self.formatted_value.is_empty() {
            out.push_str(" · ");
            out.push_str(&self.formatted_value);
        }
        if let Some(m) = &self.mod_summary {
            if !m.is_empty() {
                out.push_str(" · ");
                out.push_str(m);
            }
        }
        if !self.modifier_keys.is_empty() {
            out.push_str(" · ");
            out.push_str(&self.modifier_keys);
        }
        out
    }
}

fn detect_hover_clip_zone(clip: &ClipVm, cr: Rect, pos: Option<Point>) -> SmartClipZone {
    let Some(pos) = pos.filter(|_| !cr.is_empty()) else {
        return SmartClipZone::Move;
    };
    let ppt = if clip.length_ticks > 1.0 && cr.width > 6.0 {
        f64::from(cr.width) / clip.length_ticks
    } else {
        180.0 / (PPQ * 4.0)
    };
    arranger::hit_smart_clip_zone(
        clip.kind,
        cr,
        pos,
        (clip.fade_in_ticks * ppt) as f32,
        (clip.fade_out_ticks * ppt) as f32,
    )
}

fn clip_hint(vm: &StudioViewModel, clip: &ClipVm, zone: SmartClipZone) -> ContextHint {
    let (track, title) = vm.clip_path(clip);
    let path = format!("{track} / {title}");
    let start = vm.musical_position(clip.start_tick);
    let clip_end = clip.start_tick + clip.length_ticks;
    let end = vm.musical_position(clip_end);
    let length = vm.musical_duration(clip.start_tick, clip.length_ticks);
    if vm.edit_tool == EditTool::Range {
        return ContextHint::new(path, "时间选区")
            .value(format!("{start} – {end}"))
            .modifiers("拖动选区 · Shift 精调 · Esc 取消");
    }
    if vm.edit_tool == EditTool::Slice {
        return ContextHint::new(path, "切片分割")
            .value(format!("{start} – {end}"))
            .modifiers("单击或拖动分割 · Shift 精调 · Esc 取消");
    }
    match zone {
        SmartClipZone::TrimLeft => ContextHint::new(path, "左边缘裁剪")
            .value(format!("起点 {start} · 长 {length}"))
            .modifiers("拖动裁剪 · Shift 精调 · Esc 取消"),
        SmartClipZone::TrimRight => ContextHint::new(path, "右边缘裁剪")
            .value(format!("终点 {end} · 长 {length}"))
            .modifiers("拖动裁剪 · Shift 精调 · Esc 取消"),
        SmartClipZone::FadeIn => ContextHint::new(path, "淡入")
            .value(format!(
                "{} ms",
                vm.elapsed_ms(clip.start_tick + clip.fade_in_ticks)
                    .abs_diff(vm.elapsed_ms(clip.start_tick))
            ))
            .modifiers("拖动调整 · Shift 精调 · Esc 取消"),
        SmartClipZone::FadeOut => ContextHint::new(path, "淡出")
            .value(format!(
                "{} ms",
                vm.elapsed_ms(clip_end - clip.fade_out_ticks)
                    .abs_diff(vm.elapsed_ms(clip_end))
            ))
            .modifiers("拖动调整 · Shift 精调 · Esc 取消"),
        SmartClipZone::LoopBrace => ContextHint::new(path, "片段循环")
            .value(format!(
                "长 {} · {}",
                clip.loop_label(vm, clip.loop_ticks()),
                if clip.loop_enabled { "开" } else { "关" }
            ))
            .modifiers("拖动调整并开启循环 · Shift 精调 · Esc 取消"),
        SmartClipZone::TimeSelect => ContextHint::new(path, "片段时间选区")
            .value(format!("{start} – {end}"))
            .modifiers("拖动设置走带循环 · 双击编辑"),
        SmartClipZone::Move => {
            let kind = match clip.kind {
                ClipKindVm::Audio => "音频",
                ClipKindVm::Midi => "MIDI",
            };
            let pos = format!("{start} · 长 {length}");
            ContextHint::new(track, title)
                .value(if track.starts_with(kind) {
                    pos
                } else {
                    format!("{kind} · {pos}")
                })
                .modifiers("拖动移动 · Alt 拖动复制 · 双击编辑")
        }
    }
}

fn format_pan_label(pan: f32) -> String {
    if pan.abs() < 0.02 {
        "C".to_owned()
    } else if pan < 0.0 {
        format!("L{:.0}", pan.abs() * 50.0)
    } else {
        format!("R{:.0}", pan * 50.0)
    }
}

// Canonical deterministic WidgetId anchors for parallel Mega-Wave 2 modules
// (Launcher, Modulator Strip, Inspector Histograms, Automation Modes / Capture MIDI).
const ID_LAUNCHER_BACK_TO_ARRANGER: WidgetId = WidgetId::named("launcher.back_to_arranger");
const ID_LAUNCHER_STOP_ALL: WidgetId = WidgetId::named("launcher.stop_all");
const ID_LAUNCHER_QUANTIZE: WidgetId = WidgetId::named("launcher.quantize");
const ID_LAUNCHER_SLOT_BASE: WidgetId = WidgetId::named("launcher.slot");
const ID_LAUNCHER_SCENE_BASE: WidgetId = WidgetId::named("launcher.scene");
const ID_LAUNCHER_TRACK_STOP_BASE: WidgetId = WidgetId::named("launcher.track_stop");

const ID_MOD_STRIP_BASE: WidgetId = WidgetId::named("dock.mod.strip");
const ID_MOD_ADD_BASE: WidgetId = WidgetId::named("dock.mod.add");
const ID_MOD_SLOT_BASE: WidgetId = WidgetId::named("dock.mod.slot");
const ID_MOD_ASSIGN_BASE: WidgetId = WidgetId::named("dock.mod.assign");

const ID_INSP_HIST_OFFSET: WidgetId = WidgetId::named("inspector.hist.offset");
const ID_INSP_HIST_SPREAD: WidgetId = WidgetId::named("inspector.hist.spread");
const ID_INSP_HIST_HUMANIZE: WidgetId = WidgetId::named("inspector.hist.humanize");
const ID_INSP_HIST_VELOCITY: WidgetId = WidgetId::named("inspector.hist.velocity");
const ID_INSP_HIST_CHANCE: WidgetId = WidgetId::named("inspector.hist.chance");
const ID_INSP_HIST_TIMING: WidgetId = WidgetId::named("inspector.hist.timing");

const ID_TOPBAR_CAPTURE_MIDI: WidgetId = WidgetId::named("topbar.capture_midi");
const ID_TOPBAR_AUTO_MODE: WidgetId = WidgetId::named("topbar.auto_mode");

const SELECTION_BAR_PATH: &str = "编排快捷栏";

fn selection_bar_hint(control: &str, value: &str, modifiers: &str) -> ContextHint {
    ContextHint::new(SELECTION_BAR_PATH, control)
        .value(value)
        .modifiers(modifiers)
}

fn with_selected_clip_count(vm: &StudioViewModel, lead: &str) -> String {
    let selected = vm.effective_selected_clip_ids().len();
    match (lead.is_empty(), selected >= 2) {
        (_, false) => lead.to_owned(),
        (true, true) => format!("{selected} 个片段"),
        (false, true) => format!("{lead} · {selected} 个片段"),
    }
}

fn for_the_current_clip(vm: &StudioViewModel, one: &str, many: &str) -> String {
    if vm.effective_selected_clip_ids().len() >= 2 {
        many.to_owned()
    } else {
        one.to_owned()
    }
}

/// Resolves a rich structured contextual hint for any hovered or focused `WidgetId`.
pub(crate) fn resolve_context_hint(
    vm: &StudioViewModel,
    id: WidgetId,
    pointer: Option<Point>,
    clip_rect: Option<Rect>,
) -> Option<ContextHint> {
    // --- Transport & Topbar controls ---
    if id == topbar::ID_TOPBAR_ACTIONS {
        return Some(
            ContextHint::new("顶栏", "定制快捷操作")
                .value("展开全部工具并可固定到顶栏")
                .modifiers("单击切换"),
        );
    }
    if id == topbar::ID_ASSISTANT {
        return Some(ContextHint::new("顶栏", "AI 助手").modifiers("单击打开或收起右侧助手"));
    }
    if id == topbar::ID_TOPBAR_COMMAND_BAR {
        return Some(
            ContextHint::new("顶栏", "命令面板")
                .value("展开本地分析和结果")
                .modifiers("Ctrl+K"),
        );
    }
    if id == arranger::ID_TOOL_RANGE {
        return Some(
            ContextHint::new("编排", "时间区间工具")
                .value("框选轨道时间片段并循环或编辑")
                .modifiers("单击选择"),
        );
    }
    if id == arranger::ID_LAUNCHER_TOGGLE {
        return Some(
            ContextHint::new("编排", "触发器面板")
                .value("展开/收起混合触发网格")
                .modifiers("单击切换"),
        );
    }
    if id == topbar::ID_PROJECT {
        return Some(
            ContextHint::new("工程", &vm.project_title)
                .value(&vm.save_status)
                .modifiers("打开工程菜单查看完整名称"),
        );
    }
    if id == topbar::ID_MENU {
        return Some(
            ContextHint::new("顶栏", "工程菜单")
                .value("新建 / 打开 / 保存 / 导入 / 导出 / 布局")
                .modifiers("Ctrl+N 新建 · Ctrl+O 打开"),
        );
    }
    if id == topbar::ID_UNDO {
        return Some(ContextHint::new("历史", "撤销").modifiers("Ctrl+Z"));
    }
    if id == topbar::ID_REDO {
        return Some(ContextHint::new("历史", "重做").modifiers("Ctrl+Shift+Z / Ctrl+Y"));
    }
    if id == topbar::ID_SAVE {
        return Some(
            ContextHint::new("工程", "保存工程")
                .value(if vm.is_dirty {
                    "有未保存更改"
                } else {
                    "已同步"
                })
                .modifiers("Ctrl+S"),
        );
    }
    if id == topbar::ID_EXPORT {
        return Some(
            ContextHint::new("工程", "导出")
                .value("WAV / MIDI / DAWproject")
                .modifiers("单击打开菜单"),
        );
    }
    if id == topbar::ID_REWIND {
        return Some(
            ContextHint::new("走带", "回到起点")
                .value("1.1.1")
                .modifiers("单击回到起点"),
        );
    }
    if id == topbar::ID_STOP {
        return Some(
            ContextHint::new("走带", "停止")
                .value(if vm.playing { "运行中" } else { "已停止" })
                .modifiers("单击停止 · Space 播放或暂停"),
        );
    }
    if id == topbar::ID_PLAY {
        return Some(
            ContextHint::new("走带", "播放 / 暂停")
                .value(if vm.playing { "播放中" } else { "已暂停" })
                .modifiers("Space 播放或暂停"),
        );
    }
    if id == topbar::ID_RECORD {
        return Some(
            ContextHint::new("走带", "录音")
                .value(if vm.recording {
                    "录音中"
                } else {
                    "未录音"
                })
                .modifiers(if vm.recording {
                    "单击停止，预备拍期间单击取消".to_owned()
                } else if vm.settings.count_in_bars == 0 {
                    "单击录音 · 音频设置中可开启预备拍".to_owned()
                } else {
                    format!(
                        "单击录音 · Shift+单击预备 {} 小节",
                        vm.settings.count_in_bars
                    )
                }),
        );
    }
    if id == topbar::ID_LOOP {
        let hint = ContextHint::new("走带", "循环区间");
        if vm.loop_end_tick <= vm.loop_start_tick {
            return Some(hint.value("未设置").modifiers("单击循环前四小节"));
        }
        return Some(
            hint.value(format!(
                "{} – {} · {}",
                vm.musical_position(vm.loop_start_tick),
                vm.musical_position(vm.loop_end_tick),
                if vm.loop_enabled { "开" } else { "关" }
            ))
            .modifiers("单击切换循环"),
        );
    }
    if id == topbar::ID_METRONOME {
        return Some(
            ContextHint::new("走带", "节拍器")
                .value(if vm.metronome { "开" } else { "关" })
                .modifiers("单击切换"),
        );
    }
    if id == topbar::ID_AUTOMATION {
        let mode = topbar::TopBarAutoMode::from_vm(vm);
        return Some(
            ContextHint::new("走带", "自动化写入开关")
                .value(if vm.automation_arm {
                    format!("已启用 · {}", mode.label())
                } else {
                    "读取".to_owned()
                })
                .modifiers("单击切换写入"),
        );
    }
    if id == ID_TOPBAR_AUTO_MODE {
        let mode = topbar::TopBarAutoMode::from_vm(vm);
        return Some(
            ContextHint::new("走带", "自动化写入模式")
                .value(mode.label())
                .modifiers("单击打开菜单"),
        );
    }
    if id == ID_TOPBAR_CAPTURE_MIDI {
        return Some(
            ContextHint::new("走带", "回溯捕获 MIDI")
                .value("常驻环形缓冲")
                .modifiers("单击捕获最近演奏"),
        );
    }
    if id == topbar::ID_BPM_FIELD {
        let (num, den) = vm.measure_at(vm.playhead_tick).signature;
        let mut line = format!("{:.2} BPM · {num}/{den}", vm.playhead_bpm());
        if vm.tempo_clock().is_some() {
            line.push_str(&format!(" · 起始 {:.2} BPM", vm.bpm));
        }
        return Some(ContextHint::new("走带", "当前速度").value(line).modifiers(
            if vm.tempo_clock().is_some() {
                "拖动或双击调整起始速度 · Shift 精调"
            } else {
                "拖动调整 · Shift 精调 · 双击输入"
            },
        ));
    }
    if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
        return Some(
            ContextHint::new("走带", "全局律动")
                .value(format!("{}%", vm.groove_pct))
                .modifiers("单击步进 · 拖拽调整 · Shift 精调 · 双击输入或重置"),
        );
    }
    if id == topbar::ID_POS_FIELD {
        return Some(
            ContextHint::new("走带", "播放头位置")
                .value(format!(
                    "{} · {}",
                    vm.format_playhead_bar_beat(),
                    vm.timecode_at(vm.playhead_tick)
                ))
                .modifiers("拖动按拍移动 · Shift 精调"),
        );
    }
    if id == topbar::ID_LAYOUT_PRESET {
        return Some(
            ContextHint::new("外观", "切换主题")
                .value("Day / Night / Meadow / Tide")
                .modifiers("单击切换 · T"),
        );
    }
    if id == topbar::ID_THEME_MENU_BTN {
        return Some(ContextHint::new("外观", "主题选择菜单").modifiers("单击选择主题"));
    }
    if id == topbar::ID_WIN_MIN || id == topbar::ID_WIN_MAX || id == topbar::ID_WIN_CLOSE {
        let name = if id == topbar::ID_WIN_MIN {
            "最小化窗口"
        } else if id == topbar::ID_WIN_MAX {
            "最大化 / 还原窗口"
        } else {
            "关闭工程窗口"
        };
        return Some(ContextHint::new("Window", name).modifiers("Click"));
    }

    // --- Footer & Splitters ---
    if id == footer::ID_ENGINE_GEAR {
        return Some(
            ContextHint::new("音频", "音频引擎与 PDC 状态")
                .value(footer::extract_engine_status(vm).hint_value())
                .modifiers("单击打开音频菜单"),
        );
    }
    if id == footer::ID_VIEW_ARRANGE {
        return Some(ContextHint::new("视图", "编排").modifiers("单击 / 1"));
    }
    if id == footer::ID_VIEW_MIX {
        return Some(ContextHint::new("视图", "混音台").modifiers("单击 / 2"));
    }
    if id == footer::ID_VIEW_EDIT {
        return Some(ContextHint::new("视图", "编辑").modifiers("单击 / 3"));
    }
    if id == footer::ID_TOGGLE_COMP {
        return Some(ContextHint::new("视图", "拼接").modifiers("单击 / 4"));
    }
    if id == footer::ID_TOGGLE_LEFT {
        return Some(ContextHint::new("面板", "左侧检查器").modifiers("单击切换"));
    }
    if id == footer::ID_TOGGLE_BOTTOM {
        return Some(ContextHint::new("面板", "底部设备 / 片段 / 混音栏").modifiers("单击切换"));
    }
    if id == footer::ID_TOGGLE_RIGHT {
        return Some(ContextHint::new("面板", "右侧浏览器 / 助手栏").modifiers("单击切换"));
    }
    if id == footer::ID_TOGGLE_LAYOUT_EDIT {
        return Some(ContextHint::new("面板", "面板布局调整模式").modifiers("单击切换"));
    }
    if id == ID_SPLIT_LEFT || id == ID_SPLIT_RIGHT || id == ID_SPLIT_BOTTOM {
        return Some(ContextHint::new("布局", "面板分割线").modifiers("拖动调整大小 · Esc 取消"));
    }

    // --- Toast Dismiss ---
    if id == ID_TOAST_DISMISS {
        return Some(ContextHint::new("Notice", "关闭通知").modifiers("Click Dismiss"));
    }
    for idx in 1..=64_u64 {
        if id == footer::ID_TOAST_STACK_DISMISS_BASE.child(idx)
            || id == footer::ID_TOAST_STACK_CARD_BASE.child(idx)
        {
            return Some(ContextHint::new("Notice", "浮动通知卡片").modifiers("Click Dismiss"));
        }
    }

    // --- Arranger Toolbar, Timeline & Smart Clip Zones ---
    if id == arranger::ID_TOOL_PTR {
        return Some(ContextHint::new("编排", "智能指针工具").modifiers("单击选择"));
    }
    if id == arranger::ID_TOOL_DRAW {
        return Some(ContextHint::new("编排", "绘制片段工具").modifiers("在时间轴上拖动绘制片段"));
    }
    if id == arranger::ID_TOOL_SLICE {
        return Some(
            ContextHint::new("编排", "切片工具").modifiers("单击分割 · 按住 Shift 暂停吸附"),
        );
    }
    if id == arranger::ID_SNAP_TOGGLE {
        return Some(
            ContextHint::new("编排", "吸附网格")
                .value(format!(
                    "{} ({})",
                    vm.snap_label,
                    if vm.arr_snap_enabled { "开" } else { "关" }
                ))
                .modifiers("单击开关 · Shift+单击或右键切换精度"),
        );
    }
    if id == arranger::ID_GRID_CYCLE {
        return Some(
            ContextHint::new("编排", "时间轴网格")
                .value(vm.grid_label.clone())
                .modifiers("单击切换网格间距"),
        );
    }
    if id == arranger::ID_SPLIT {
        return Some(selection_bar_hint(
            "分割",
            &with_selected_clip_count(vm, ""),
            "单击 在播放头处分割全部选中的片段",
        ));
    }
    if id == arranger::ID_DUP {
        return Some(selection_bar_hint(
            "复制",
            &with_selected_clip_count(vm, ""),
            "单击 复制全部选中的片段",
        ));
    }
    if id == arranger::ID_CONSOLIDATE {
        return Some(selection_bar_hint(
            "合并",
            &with_selected_clip_count(vm, ""),
            "单击 合并全部选中的片段",
        ));
    }
    if id == arranger::ID_QUANTIZE {
        return Some(selection_bar_hint(
            "量化",
            &with_selected_clip_count(vm, &vm.snap_label),
            "单击 按吸附网格量化全部选中的片段",
        ));
    }
    if id == arranger::ID_BOUNCE {
        return Some(selection_bar_hint(
            "并轨",
            "",
            "单击 按源轨将所选内容并轨到新音频轨",
        ));
    }
    if id == selection_bar::ID_SELBAR_OPEN_EDITOR {
        let control = if vm
            .selected_clip()
            .is_some_and(|c| c.kind == ClipKindVm::Midi)
        {
            "编辑 MIDI 片段"
        } else {
            "编辑采样"
        };
        return Some(selection_bar_hint(
            control,
            "",
            &for_the_current_clip(
                vm,
                "单击 在底部面板展开片段属性编辑器",
                "单击 在底部面板展开当前片段的属性编辑器",
            ),
        ));
    }
    if id == selection_bar::ID_SELBAR_LOOP_RANGE {
        return Some(selection_bar_hint(
            "设为循环区间",
            "",
            "单击 把选中的区间设为循环范围并开启循环",
        ));
    }
    if id == selection_bar::ID_SELBAR_REVERSE {
        return Some(selection_bar_hint(
            "反转音频片段",
            "",
            &for_the_current_clip(
                vm,
                "单击 切换倒放，再单击一次恢复正向",
                "单击 切换所选音频片段的倒放",
            ),
        ));
    }
    if id == selection_bar::ID_SELBAR_NORMALIZE {
        return Some(selection_bar_hint(
            "归一化音频片段",
            "峰值 -0.3 dBFS",
            &for_the_current_clip(
                vm,
                "单击 调整片段增益，不改动原文件",
                "单击 分别调整所选音频片段的增益",
            ),
        ));
    }
    if id == selection_bar::ID_SELBAR_OCTAVE_UP {
        return Some(selection_bar_hint(
            "升高八度",
            "+12 st",
            &for_the_current_clip(
                vm,
                "单击 转调所选音符，没选音符时转调整个片段",
                "单击 将所选 MIDI 片段升高八度",
            ),
        ));
    }
    if id == selection_bar::ID_SELBAR_CUSTOMIZE {
        return Some(selection_bar_hint(
            "定制显示的操作",
            "",
            "单击 打开 Actions 菜单，用图钉选择快捷栏上显示的操作",
        ));
    }
    if id == device_dock::ID_DOCK_ADD_PARALLEL_LANE {
        let draft = device_dock::ParallelDraft::for_chain(vm);
        let target = vm
            .selected_device()
            .or_else(|| vm.devices.last())
            .map_or("设备链", |d| d.name.as_str());
        return Some(ContextHint::new(target, "并行层").modifiers(draft.hint()));
    }
    if id == device_dock::ID_DOCK_LANES_TOGGLE {
        return Some(
            ContextHint::new("设备栏", "展开并行")
                .modifiers("单击 展开或收起设备栏的第二条通路，不改变音频路由"),
        );
    }
    for dev in &vm.devices {
        if let Some(cont) = &dev.container {
            if id == device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(dev.id) {
                let hint = if cont.is_instrument {
                    "选择波形，新声部共用滤波器和包络"
                } else {
                    "单击 添加 0 dB 直通层，信号会与现有层相加"
                };
                return Some(ContextHint::new(dev.name.clone(), "添加并行层").modifiers(hint));
            }
            if id == device_dock::ID_CONTAINER_PREV_LAYERS_BASE.child(dev.id)
                || id == device_dock::ID_CONTAINER_NEXT_LAYERS_BASE.child(dev.id)
            {
                return Some(
                    ContextHint::new(dev.name.clone(), "翻看并行层")
                        .value(format!("共 {} 层", cont.layers.len())),
                );
            }
            for (li, layer) in cont.layers.iter().enumerate() {
                let key = (dev.id << 8) | li as u64;
                if id == device_dock::ID_CONTAINER_ADD_STAGE_BASE.child(key) {
                    let hint = if layer.effect_target.is_some() {
                        "单击 添加空直通槽 · 右键 选择效果"
                    } else {
                        "单击 在层末尾添加空直通槽"
                    };
                    return Some(
                        ContextHint::new(dev.name.clone(), format!("{} 串行槽", layer.name))
                            .modifiers(hint),
                    );
                }
                if layer.effect_target.is_some_and(|gid| {
                    id == device_dock::ID_CONTAINER_LAYER_FX_BASE.child((dev.id << 24) ^ gid)
                }) {
                    return Some(
                        ContextHint::new(dev.name.clone(), format!("{} 追加效果", layer.name))
                            .modifiers("选择低通或均衡，在本层增益之前串联"),
                    );
                }
                for cell in &layer.cells {
                    if id
                        == device_dock::ID_CONTAINER_CELL_BASE.child((dev.id << 24) ^ cell.node_id)
                    {
                        let status = if cell.enabled {
                            "单击 旁通"
                        } else {
                            "已旁通 · 单击 启用"
                        };
                        let hint = if layer.effect_target.is_some() {
                            format!("{status} · 右键或 Enter 管理")
                        } else {
                            status.to_owned()
                        };
                        return Some(
                            ContextHint::new(
                                dev.name.clone(),
                                format!("{} · {}", layer.name, cell.label),
                            )
                            .value(cell.readout(dev, |_| true))
                            .modifiers(hint),
                        );
                    }
                }
                if id == device_dock::ID_CONTAINER_PREV_STAGES_BASE.child(key)
                    || id == device_dock::ID_CONTAINER_NEXT_STAGES_BASE.child(key)
                {
                    return Some(
                        ContextHint::new(dev.name.clone(), format!("{} 串行槽", layer.name))
                            .value(format!("共 {} 格", layer.cells.len())),
                    );
                }
                if let Some(gid) = layer.gain_node_id {
                    if id == device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((dev.id << 24) ^ gid) {
                        return Some(
                            ContextHint::new(dev.name.clone(), format!("{} 增益", layer.name))
                                .value(crate::snapshot::format_container_layer_gain_db(
                                    layer.gain_norm,
                                ))
                                .modifiers(
                                    "上下拖拽 · Shift 精调 · Ctrl/Cmd 单击输入 dB · 双击复位",
                                ),
                        );
                    }
                }
            }
        }
    }
    if id == arranger::ID_FOLLOW {
        return Some(
            ContextHint::new("编排", "跟随播放头")
                .value(if vm.follow_playhead { "开" } else { "关" })
                .modifiers("单击切换"),
        );
    }
    if id == arranger::ID_ZOOM_IN || id == arranger::ID_ZOOM_OUT {
        return Some(
            ContextHint::new("编排", "时间轴缩放")
                .value(format!("{} 小节", vm.visible_bars))
                .modifiers("单击缩放 · Ctrl+滚轮按指针位置缩放"),
        );
    }
    if id == arranger::ID_ADD_TRACK {
        return Some(ContextHint::new("编排", "添加轨道").modifiers("单击打开轨道菜单"));
    }
    if id == arranger::ID_DEL_TRACK {
        return Some(ContextHint::new("编排", "删除选中轨道").modifiers("单击删除"));
    }
    if id == arranger::ID_DEL_CLIP {
        return Some(selection_bar_hint(
            "删除",
            &with_selected_clip_count(vm, ""),
            "单击 / Delete 键 删除全部选中的片段",
        ));
    }
    if id == arranger::ID_RULER {
        return Some(
            ContextHint::new("编排", "标尺")
                .value(vm.format_playhead_bar_beat())
                .modifiers("单击或拖动播放头 · 中键拖动平移"),
        );
    }
    if id == arranger::ID_MINIMAP {
        return Some(ContextHint::new("编排", "工程缩略图").modifiers("单击或拖动定位时间轴"));
    }
    if id == arranger::ID_TIMELINE || id == arranger::ID_ARR_HEADER_COL {
        return Some(
            ContextHint::new("编排", "编排时间轴")
                .value(format!("{} 小节可视", vm.visible_bars))
                .modifiers("Ctrl+滚轮缩放 · 中键拖动平移 · Shift+滚轮横移"),
        );
    }

    // Smart Clip Zones
    for clip in &vm.clips {
        if id == arranger::ID_CLIP_BASE.child(clip.id) {
            let zone = detect_hover_clip_zone(clip, clip_rect.unwrap_or(Rect::ZERO), pointer);
            return Some(clip_hint(vm, clip, zone));
        }
    }

    // --- Docked Clip Launcher Slots & Arbitration ---
    if id == ID_LAUNCHER_BACK_TO_ARRANGER {
        return Some(
            ContextHint::new("Launcher", "返回编排时间轴 (Back to Arranger)")
                .modifiers("Click Return All Tracks to Arranger"),
        );
    }
    if id == ID_LAUNCHER_STOP_ALL {
        return Some(
            ContextHint::new("Launcher", "停止全部 Launcher 片段").modifiers("Click Stop All"),
        );
    }
    if id == ID_LAUNCHER_QUANTIZE {
        return Some(
            ContextHint::new("Launcher", "触发量化 (Launch Quantize)")
                .value(vm.snap_label.clone())
                .modifiers("Click Cycle Sub-Bar Quantization"),
        );
    }
    for scene_idx in 0..16_u64 {
        if id == ID_LAUNCHER_SCENE_BASE.child(scene_idx) {
            return Some(
                ContextHint::new("Launcher", format!("场景 Scene {}", scene_idx + 1))
                    .modifiers("Click Launch Scene · Alt+Click Queue · RClick Follow Action"),
            );
        }
    }
    for (ti, tr) in vm.tracks.iter().enumerate() {
        if id == ID_LAUNCHER_TRACK_STOP_BASE.child(tr.id)
            || id == ID_LAUNCHER_TRACK_STOP_BASE.child(ti as u64)
        {
            return Some(
                ContextHint::new(format!("Launcher / {}", tr.name), "停止轨道片段")
                    .modifiers("Click Stop Quantized · DblClick Immediate"),
            );
        }
        for scene_idx in 0..16_u64 {
            let slot_idx = (ti as u64) * 32 + scene_idx;
            let track_slot_idx = tr.id.wrapping_mul(32).wrapping_add(scene_idx);
            if id == ID_LAUNCHER_SLOT_BASE.child(slot_idx)
                || id == ID_LAUNCHER_SLOT_BASE.child(track_slot_idx)
            {
                return Some(
                    ContextHint::new(
                        format!("Launcher / {}", tr.name),
                        format!("Launcher Slot {}", scene_idx + 1),
                    )
                    .value("Ready")
                    .modifiers("Click Launch/Stop · Alt+Click Record/Clear · RClick Follow Action"),
                );
            }
        }
    }

    // --- Device Dock, Device Cards, Knobs, EQ, Modulator Strips & Clip Dock ---
    if id == device_dock::ID_TAB_DEVICES {
        return Some(ContextHint::new("设备栏", "设备机架").modifiers("单击或回车切换"));
    }
    if id == device_dock::ID_TAB_CLIP {
        return Some(ContextHint::new("设备栏", "片段属性编辑器").modifiers("单击或回车切换"));
    }
    if id == device_dock::ID_TAB_MIXER {
        return Some(ContextHint::new("设备栏", "混音台").modifiers("单击或回车切换"));
    }
    if matches!(
        id,
        device_dock::ID_RACK_PREV | device_dock::ID_RACK_NEXT | device_dock::ID_RACK_POSITION
    ) {
        let did = device_dock::rack_target(vm, id)?;
        let dev = vm.devices.iter().find(|d| d.id == did)?;
        let label = match id {
            device_dock::ID_RACK_PREV => "上一台设备",
            device_dock::ID_RACK_NEXT => "下一台设备",
            _ => "定位到设备",
        };
        return Some(
            ContextHint::new("设备链", label)
                .value(dev.name.clone())
                .modifiers("单击定位 · ← → 切换设备"),
        );
    }
    if id == device_dock::ID_DOCK_SCROLLBAR {
        return Some(
            ContextHint::new("设备栏", "设备链")
                .value(format!("{} 个设备", vm.devices.len()))
                .modifiers("滚轮、触控板左右滑或拖动滚动条查看其余"),
        );
    }
    if id == device_dock::ID_MIX_TOGGLE_IO {
        return Some(
            ContextHint::new("Mixer", "输入 / 输出显示")
                .value(if vm.mixer_show_io { "显示" } else { "隐藏" })
                .modifiers("Click Toggle"),
        );
    }
    if id == device_dock::ID_MIX_TOGGLE_SENDS {
        return Some(
            ContextHint::new("Mixer", "发送旋钮显示")
                .value(if vm.mixer_show_sends {
                    "显示"
                } else {
                    "隐藏"
                })
                .modifiers("Click Toggle"),
        );
    }
    if id == device_dock::ID_MIX_TOGGLE_INSERTS {
        return Some(
            ContextHint::new("Mixer", "插入效果槽显示")
                .value(if vm.mixer_show_inserts {
                    "显示"
                } else {
                    "隐藏"
                })
                .modifiers("Click Toggle"),
        );
    }
    if id == inspector::ID_INSP_CLIP_OFFSET {
        let clip = vm
            .clip_edit_target()
            .filter(|clip| clip.kind == ClipKindVm::Audio)?;
        let hint = ContextHint::new("片段", "源偏移");
        if vm.multi_select.clips.count > 1 && vm.multi_select.clips.offset_mixed {
            return Some(hint.value("多种偏移"));
        }
        let value = if clip.source_rate_hz > 0 {
            format!(
                "{} · {} 帧 · {} Hz",
                clip.source_offset_label(),
                clip.source_offset_ticks,
                clip.source_rate_hz
            )
        } else {
            format!("{} 帧", clip.source_offset_ticks)
        };
        return Some(hint.value(value));
    }
    if id == device_dock::ID_CLIP_DOCK_GAIN || id == inspector::ID_INSP_CLIP_GAIN {
        let val = vm
            .clip_edit_target()
            .map_or_else(|| "—".to_owned(), |c| format!("{:+.1} dB", c.gain_db));
        return Some(
            ContextHint::new("片段", "片段增益")
                .value(val)
                .modifiers("Drag Adjust · Shift Fine · DblClick Type/Reset"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_TRANSPOSE || id == inspector::ID_INSP_CLIP_TRANSPOSE {
        let val = vm.clip_edit_target().map_or_else(
            || "—".to_owned(),
            |c| {
                if c.fine_pitch_cents == 0 || id == device_dock::ID_CLIP_DOCK_TRANSPOSE {
                    format!("{:+} 半音", c.transpose)
                } else {
                    format!("{:+.2} 半音", c.pitch())
                }
            },
        );
        return Some(
            ContextHint::new("片段", "片段移调")
                .value(val)
                .modifiers("拖动调整 · 滚轮步进 · 双击输入"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_FADE_IN || id == comping::ID_COMP_SCRUB_FADE_IN {
        return Some(
            ContextHint::new("Clip", "淡入时长 (Fade In)")
                .modifiers("Drag Adjust · Shift Fine · DblClick Type"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_FADE_OUT || id == comping::ID_COMP_SCRUB_FADE_OUT {
        return Some(
            ContextHint::new("Clip", "淡出时长 (Fade Out)")
                .modifiers("Drag Adjust · Shift Fine · DblClick Type"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_PITCH_FINE {
        let clip = vm.clip_edit_target()?;
        return Some(
            ContextHint::new("片段", "音高微调")
                .value(format!("{:+} 音分", clip.fine_pitch_cents))
                .modifiers("上下拖动 · Shift 精调 · 双击归零 · Esc 取消"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_WARP_MODE {
        return Some(ContextHint::new("片段", "变速模式").modifiers("点击切换处理方式"));
    }
    if id == device_dock::ID_CLIP_DOCK_STRETCH_RATIO {
        return Some(
            ContextHint::new("片段", "拉伸比例")
                .modifiers("上下拖动 · Shift 精调 · 双击还原 · Esc 取消"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_LOOP_START {
        return Some(
            ContextHint::new("片段", "循环起点")
                .value("固定在片头")
                .modifiers("不改变源文件偏移"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_LOOP_LEN {
        let clip = vm.clip_edit_target()?;
        return Some(
            ContextHint::new("片段", "循环长度")
                .value(format!("{} tick", clip.loop_ticks()))
                .modifiers("上下拖动 · Shift 微调 · 双击跟随片段 · Esc 取消"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_MUTE {
        let clip = vm
            .selected_clip()
            .filter(|clip| clip.kind == ClipKindVm::Audio)?;
        return Some(
            ContextHint::new("片段", "片段静音")
                .value(if clip.muted { "开启" } else { "关闭" })
                .modifiers(if clip.muted {
                    "单击 恢复当前片段"
                } else {
                    "单击 仅静音当前片段"
                }),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_ENV_LINK || id == device_dock::ID_CLIP_DOCK_FOLLOW_ACTION {
        let name = if id == device_dock::ID_CLIP_DOCK_ENV_LINK {
            "包络关联草稿"
        } else {
            "后续动作草稿"
        };
        return Some(
            ContextHint::new("片段", name).modifiers("仅保留在当前界面，不影响回放或导出"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_LOOP || id == inspector::ID_INSP_CLIP_LOOP {
        let val =
            vm.selected_clip()
                .map_or("—", |c| if c.loop_enabled { "开启" } else { "关闭" });
        return Some(
            ContextHint::new("片段", "片段循环")
                .value(val)
                .modifiers("点击切换"),
        );
    }
    if id == device_dock::ID_CLIP_DOCK_OPEN_EDIT {
        return Some(ContextHint::new("Clip", "在完整编辑器中打开").modifiers("Click Open"));
    }

    let sel_tr_name = vm.selected_track().map_or("Track", |t| t.name.as_str());
    for dev in &vm.devices {
        if id == device_dock::ID_RACK_JUMP_BASE.child(dev.id) {
            return Some(
                ContextHint::new("设备链", dev.name.clone())
                    .value(if dev.enabled { "启用" } else { "旁通" })
                    .modifiers("点击定位 · ← → 切换设备"),
            );
        }
        if id == device_dock::ID_DEV_CARD_BASE.child(dev.id)
            || id == inspector::ID_DEVICE_ROW_BASE.child(dev.id)
        {
            return Some(
                ContextHint::new(sel_tr_name, dev.name.clone())
                    .value(format!(
                        "{} · {}",
                        dev.preset,
                        if dev.enabled { "启用" } else { "旁通" }
                    ))
                    .modifiers("点击选中 · Shift+单击查看详情 · 右键菜单"),
            );
        }
        if id == device_dock::ID_DEV_PRESET_BASE.child(dev.id) {
            return Some(
                ContextHint::new(format!("{sel_tr_name} / {}", dev.name), "预设")
                    .value(dev.preset.clone())
                    .modifiers("单击选择预设"),
            );
        }
        if id == device_dock::ID_DEV_BYPASS_BASE.child(dev.id) {
            return Some(
                ContextHint::new(format!("{sel_tr_name} / {}", dev.name), "设备旁通")
                    .value(if dev.enabled { "启用" } else { "已旁通" })
                    .modifiers("单击切换旁通"),
            );
        }
        if id == device_dock::ID_DEV_ALL_PARAMS_BASE.child(dev.id) {
            return Some(
                ContextHint::new(format!("{sel_tr_name} / {}", dev.name), "参数视图切换")
                    .value(if dev.show_all_params {
                        "全部参数"
                    } else {
                        "精选面板"
                    })
                    .modifiers("单击切换参数视图"),
            );
        }
        if id == device_dock::ID_DEV_WRAP_CONTAINER_BASE.child(dev.id) {
            return Some(
                ContextHint::new(dev.name.clone(), "封装为 FX Layer")
                    .modifiers("保留原声 · 调高 L2 音量可混入干声"),
            );
        }
        if id == device_dock::ID_DEV_GRAPH_TOGGLE_BASE.child(dev.id) {
            return Some(
                ContextHint::new(format!("{sel_tr_name} / {}", dev.name), "模块连线图")
                    .value("查看内部走线")
                    .modifiers("单击打开模块图"),
            );
        }
        if id == device_dock::ID_EQ_CURVE_BASE.child(dev.id)
            || (0..16_u64).any(|b| id == device_dock::ID_EQ_NODE_BASE.child(dev.id * 16 + b))
        {
            return Some(
                ContextHint::new(
                    format!("{sel_tr_name} / {}", dev.name),
                    "交互式 EQ 频段节点",
                )
                .value("Freq / Gain / Q")
                .modifiers("Drag Freq/Gain · Scroll Q · Shift Fine · DblClick Reset · Esc Cancel"),
            );
        }
        if (0..16_u64).any(|m| {
            id == device_dock::ID_WAVE_BASE.child(dev.id * 16 + m)
                || id == device_dock::ID_FILTER_BASE.child(dev.id * 16 + m)
        }) {
            return Some(
                ContextHint::new(format!("{sel_tr_name} / {}", dev.name), "模式 / 波形切换")
                    .modifiers("Click Select Mode"),
            );
        }
        if id == ID_MOD_STRIP_BASE.child(dev.id) {
            return Some(
                ContextHint::new(format!("{sel_tr_name} / {}", dev.name), "调制器槽位条")
                    .modifiers("Click Expand · + Add Modulator"),
            );
        }
        if id == ID_MOD_ADD_BASE.child(dev.id) {
            return Some(
                ContextHint::new(format!("{sel_tr_name} / {}", dev.name), "添加调制器")
                    .value("LFO / Env / Macro / Random / Step / Sidechain")
                    .modifiers("Click Insert Modulator"),
            );
        }
        for slot_i in 0..8_u64 {
            let mid = dev.id.wrapping_mul(16).wrapping_add(slot_i);
            if id == ID_MOD_SLOT_BASE.child(mid) || id == ID_MOD_ASSIGN_BASE.child(mid) {
                return Some(
                    ContextHint::new(
                        format!("{sel_tr_name} / {}", dev.name),
                        format!("调制器槽 #{}", slot_i + 1),
                    )
                    .modifiers("Click Assign Target · Drag Depth · Alt+Knob Map · RClick Remove"),
                );
            }
        }
        for p in &dev.params {
            if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
            {
                let mut hint =
                    ContextHint::new(format!("{sel_tr_name} / {}", dev.name), p.label.clone())
                        .value(p.readout.clone())
                        .modifiers(crate::footer::DEVICE_KNOB_HINT);
                if let Some(mr) = p.mod_range {
                    hint = hint.mod_summary(format!("Mod {:+.0}%", mr * 100.0));
                }
                return Some(hint);
            }
        }
    }
    for slot_pos in 0..=vm.devices.len() {
        if id == device_dock::ID_DEV_CHAIN_INSERT_BASE.child(slot_pos as u64) {
            return Some(
                ContextHint::new(sel_tr_name.to_owned(), "在此位置插入设备")
                    .value(
                        match (
                            slot_pos.checked_sub(1).and_then(|i| vm.devices.get(i)),
                            vm.devices.get(slot_pos),
                        ) {
                            (Some(prev), Some(next)) => {
                                format!("{} 与 {} 之间", prev.name, next.name)
                            }
                            (None, Some(next)) => format!("{} 之前", next.name),
                            (Some(prev), None) => format!("{} 之后", prev.name),
                            (None, None) => "空设备链".to_owned(),
                        },
                    )
                    .modifiers("单击或按 Enter 选择设备"),
            );
        }
    }

    // --- Mixer Faders, Pans, Sends, Meters & Track Header Controls ---
    for tr in &vm.tracks {
        if mixer::gain_control(id, tr.id) {
            return Some(
                ContextHint::new(format!("混音台 / {}", tr.name), "音量")
                    .value(mixer::gain_text(tr.gain_db))
                    .modifiers(if mixer::gain_value_id(id, tr.id) {
                        "单击输入 · 拖动或滚轮调节 · Shift 精调"
                    } else if id == arranger::ID_GAIN_BASE.child(tr.id) {
                        "上拖或右拖增大 · Shift 精调 · 双击归零 · 回车输入"
                    } else {
                        "上下拖动 · Shift 精调 · 双击归零 · 回车输入"
                    }),
            );
        }
        if id == mixer::ID_MIX_PAN_BASE.child(tr.id) {
            return Some(
                ContextHint::new(format!("Mixer / {}", tr.name), "声像 (Pan)")
                    .value(format_pan_label(tr.pan))
                    .modifiers("Drag Pan · Shift Fine · DblClick Center · RClick Menu"),
            );
        }
        if id == mixer::ID_MIX_FX_BASE.child(tr.id) {
            return Some(
                ContextHint::new(format!("Mixer / {}", tr.name), "FX 发送")
                    .value(format!("{:.0}%", tr.fx_send * 100.0))
                    .modifiers("Drag Send · Shift Fine · DblClick Reset · RClick Menu"),
            );
        }
        if id == mixer::ID_MIX_ROOM_BASE.child(tr.id) {
            return Some(
                ContextHint::new(format!("Mixer / {}", tr.name), "Room 发送")
                    .value(format!("{:.0}%", tr.room_send * 100.0))
                    .modifiers("Drag Send · Shift Fine · DblClick Reset · RClick Menu"),
            );
        }
        if id == mixer::ID_MIX_METER_BASE.child(tr.id) {
            return Some(
                ContextHint::new(format!("Mixer / {}", tr.name), "立体声电平表")
                    .value(format!("Pk {:.1} dB", tr.peak_db))
                    .modifiers("Click Clear Clip LED"),
            );
        }
        if id == mixer::ID_MIX_MUTE_BASE.child(tr.id) || id == arranger::ID_MUTE_BASE.child(tr.id) {
            return Some(
                ContextHint::new(tr.name.clone(), "静音 (Mute)")
                    .value(if tr.mute { "已静音" } else { "正常" })
                    .modifiers("Click Toggle"),
            );
        }
        if id == mixer::ID_MIX_SOLO_BASE.child(tr.id) || id == arranger::ID_SOLO_BASE.child(tr.id) {
            return Some(
                ContextHint::new(tr.name.clone(), "独奏 (Solo)")
                    .value(if tr.solo { "独奏中" } else { "关闭" })
                    .modifiers("Click Toggle"),
            );
        }
        if id == mixer::ID_MIX_ARM_BASE.child(tr.id) || id == arranger::ID_ARM_BASE.child(tr.id) {
            return Some(
                ContextHint::new(tr.name.clone(), "录音待命 (Arm)")
                    .value(if tr.arm { "已待命" } else { "关闭" })
                    .modifiers("Click Toggle MIDI/Audio Arm"),
            );
        }
        if id == arranger::ID_FOLD_BASE.child(tr.id) {
            return Some(
                ContextHint::new(tr.name.clone(), "折叠编组")
                    .value(if tr.folded { "已折叠" } else { "已展开" })
                    .modifiers("Click Toggle"),
            );
        }
        if id == arranger::ID_AUTO_BASE.child(tr.id)
            || id == arranger::ID_AUTO_CLOSE_BASE.child(tr.id)
        {
            return Some(
                ContextHint::new(
                    tr.name.clone(),
                    if tr.auto_open {
                        "收起自动化"
                    } else {
                        "展开自动化"
                    },
                )
                .modifiers("单击切换"),
            );
        }
        if id == arranger::ID_AUTO_LANE_BASE.child(tr.id) {
            let target = if tr.auto_label.is_empty() {
                "Volume"
            } else {
                tr.auto_label.as_str()
            };
            return Some(
                ContextHint::new(
                    format!("自动化 / {}", tr.name),
                    crate::snapshot::automation_label(target),
                )
                .value(format!("{} 点", tr.auto_points.len()))
                .modifiers("拖动节点移动 · Shift 精调 · 空白处绘制 · Esc 取消"),
            );
        }
        if id == arranger::ID_TRACK_BASE.child(tr.id) || id == mixer::ID_MIX_STRIP_BASE.child(tr.id)
        {
            let kind = match tr.kind {
                TrackKindVm::Group => "Group",
                TrackKindVm::Audio => "Audio",
                TrackKindVm::Midi => "MIDI",
                TrackKindVm::AudioOrInstrument => "Hybrid",
                TrackKindVm::Return => "Return",
                TrackKindVm::Master => "Master",
            };
            return Some(
                ContextHint::new(format!("Track / {kind}"), tr.name.clone())
                    .value(format!("{:.1} dB · {}", tr.gain_db, tr.routing_label))
                    .modifiers("Click Select · RClick Track Menu (Freeze/Color/Delete)"),
            );
        }
        for &(dev_id, ref dev_name, enabled) in &tr.insert_states {
            if id == mixer::ID_MIX_INSERT_BASE.child(dev_id) {
                return Some(
                    ContextHint::new(format!("Mixer / {}", tr.name), dev_name.clone())
                        .value(if enabled { "Active" } else { "Bypassed" })
                        .modifiers("Click Bypass / Select"),
                );
            }
        }
    }
    if id == mixer::ID_MIX_MASTER_METER {
        return Some(
            ContextHint::new("Mixer / Master", "ITU-R BS.1770-4 响度与真峰值")
                .value(format!(
                    "I {:.1} LUFS · TP {:.1} dBTP",
                    vm.master_lufs, vm.true_peak_db
                ))
                .modifiers("Click Clear Master Clip LED"),
        );
    }
    for s in &vm.sends {
        if id == inspector::ID_SEND_KNOB_BASE.child(s.id) {
            return Some(
                ContextHint::new(format!("{sel_tr_name} / Send"), s.name.clone())
                    .value(format!("{:.1} dB", s.db))
                    .modifiers("Drag Send · Shift Fine · DblClick Type/Reset · RClick Menu"),
            );
        }
    }

    // --- Piano Roll Notes, MPE Expression Lanes & Clip Automation ---
    if id == piano_roll::ID_PR_DRAW {
        return Some(ContextHint::new("钢琴卷帘", "画笔").modifiers("单击添加音符 · 拖拽设定长度"));
    }
    if id == piano_roll::ID_PR_SELECT {
        return Some(
            ContextHint::new("钢琴卷帘", "选择")
                .modifiers("单击选择音符 · 拖拽移动 · 拖拽右缘改长度"),
        );
    }
    if id == piano_roll::ID_PR_SLICE {
        return Some(ContextHint::new("钢琴卷帘", "擦除").modifiers("单击删除一个音符"));
    }
    if id == piano_roll::ID_PR_SNAP {
        return Some(
            ContextHint::new("钢琴卷帘", "网格吸附")
                .value(vm.snap_label.clone())
                .modifiers("单击切换网格"),
        );
    }
    if id == piano_roll::ID_PR_SCALE {
        return Some(
            ContextHint::new("钢琴卷帘", "音阶锁定")
                .value(if vm.pr_scale_lock {
                    format!("开 ({})", vm.key_signature)
                } else {
                    "关".to_owned()
                })
                .modifiers("单击切换"),
        );
    }
    for (target, label, on) in [
        (piano_roll::ID_PR_FOLD, "折叠音高行", vm.pr_fold),
        (piano_roll::ID_PR_GHOST, "幽灵音符", vm.pr_ghost_notes),
        (
            piano_roll::ID_PR_EXPR_TOGGLE,
            "表情编辑",
            vm.pr_expr_visible,
        ),
        (piano_roll::ID_PR_FOLLOW, "跟随播放头", vm.pr_follow),
    ] {
        if target == id {
            return Some(
                ContextHint::new("钢琴卷帘", label)
                    .value(if on { "开" } else { "关" })
                    .modifiers("单击切换"),
            );
        }
    }
    if id == piano_roll::ID_PR_AUDITION {
        return Some(ContextHint::new("钢琴卷帘", "音符试听").value("当前不可用"));
    }
    if id == piano_roll::ID_PR_GRID {
        return Some(
            ContextHint::new("钢琴卷帘", "音符网格")
                .value(format!("{} 个音符", vm.midi_notes.len()))
                .modifiers(piano_roll::tool_hint(vm.edit_tool)),
        );
    }
    if id == piano_roll::ID_PR_AUTO_PLOT {
        return Some(
            ContextHint::new("钢琴卷帘", "轨道自动化")
                .value(format!("{} 个点", vm.piano_roll_auto.len()))
                .modifiers("单击加点 · 拖动移点 · Shift 精调 · Esc 取消"),
        );
    }
    if id == piano_roll::ID_PR_EXPR_PLOT {
        return Some(
            ContextHint::new("表情", piano_roll::lane_label(vm.expr_lane))
                .modifiers("拖拽调整数值 · Esc 取消"),
        );
    }
    for (idx, lane) in piano_roll::EXPR_LANES.iter().enumerate() {
        if id == piano_roll::ID_PR_EXPR_BASE.child(idx as u64) {
            return Some(
                ContextHint::new("表情", piano_roll::lane_label(*lane)).modifiers("单击切换表情轨"),
            );
        }
    }
    for (idx, chord) in vm.chords.iter().enumerate() {
        if id == piano_roll::ID_PR_CHORD_BASE.child(idx as u64) {
            return Some(ContextHint::new("和弦", &chord.name).value(&chord.roman));
        }
    }
    let lane = piano_roll::lane_label(vm.expr_lane);
    for note in &vm.midi_notes {
        let pitch_name =
            || piano_roll::pitch_label(note.pitch).unwrap_or_else(|| format!("#{}", note.pitch));
        if id == piano_roll::ID_PR_NOTE_BASE.child(note.id) {
            let expr_val = piano_roll::note_expr_reading(vm.expr_lane, note);
            let modifiers = if vm.edit_tool == EditTool::Slice {
                "单击擦除音符"
            } else {
                "拖拽移动 · 拖拽右缘改长度 · Shift+单击多选 · Del 删除"
            };
            return Some(
                ContextHint::new("钢琴卷帘", pitch_name())
                    .value(format!("{:.2} 拍 · {lane} {expr_val}", note.len_beats))
                    .modifiers(modifiers),
            );
        }
        if id == piano_roll::ID_PR_EXPR_STEM_BASE.child(note.id) {
            return Some(
                ContextHint::new(pitch_name(), lane)
                    .value(note.mpe_curve.first().map_or_else(
                        || piano_roll::note_expr_reading(vm.expr_lane, note),
                        |&(_, norm)| piano_roll::breakpoint_reading(vm.expr_lane, norm),
                    ))
                    .modifiers("拖拽调整数值 · Esc 取消"),
            );
        }
        for (pt_idx, &(_, val)) in note.mpe_curve.iter().enumerate() {
            if id
                == piano_roll::ID_PR_EXPR_POINT_BASE
                    .child(piano_roll::expr_point_child_id(note.id, pt_idx))
            {
                return Some(
                    ContextHint::new(pitch_name(), format!("{lane} · 控制点 {}", pt_idx + 1))
                        .value(piano_roll::breakpoint_reading(vm.expr_lane, val))
                        .modifiers("拖拽编辑控制点 · Esc 取消"),
                );
            }
        }
    }

    // --- Inspector & Multi-Selection Histograms ---
    if vm.view_mode == crate::snapshot::ViewMode::Edit {
        if let Some(pitch) = inspector::inspector_pitch(id) {
            let count = vm.midi_notes.iter().filter(|n| n.pitch == pitch).count();
            return Some(
                ContextHint::new(
                    "音高分布",
                    piano_roll::pitch_label(pitch).unwrap_or_default(),
                )
                .value(format!("{count} 个音符"))
                .modifiers("单击选中同音高音符"),
            );
        }
        if let Some(lane) = inspector::inspector_expression(id) {
            return Some(
                ContextHint::new("音符", piano_roll::lane_label(lane))
                    .modifiers("单击打开下方表情编辑器"),
            );
        }
    }
    if let Some(label) = inspector::panel_hint(id) {
        return Some(ContextHint::new("检查器", label));
    }
    if id == inspector::ID_TAB_INSPECTOR {
        return Some(ContextHint::new("检查器", "选区").modifiers("单击切换"));
    }
    if id == inspector::ID_TAB_TRACK {
        return Some(ContextHint::new("检查器", "轨道概览").modifiers("单击切换"));
    }
    if id == inspector::ID_CLIP_SWATCH {
        return Some(ContextHint::new("检查器", "轨道 / 片段颜色").modifiers("单击选色"));
    }
    if id == inspector::ID_ADD_DEVICE {
        return Some(ContextHint::new("检查器", "向轨道添加设备").modifiers("单击打开设备菜单"));
    }
    if id == inspector::ID_ADD_SEND {
        return Some(ContextHint::new("检查器", "新建发送总线").modifiers("单击添加发送"));
    }
    if id == inspector::ID_INSP_QUANTIZE {
        return Some(
            ContextHint::new("检查器", "量化步进")
                .value(vm.snap_label.clone())
                .modifiers("单击打开菜单"),
        );
    }
    if id == inspector::ID_INSP_IO_IN
        || id == inspector::ID_INSP_IO_MIDI_IN
        || id == inspector::ID_INSP_IO_AUDIO_IN
    {
        let in_lbl = vm.selected_track().map_or("—", |t| t.input_label.as_str());
        return Some(
            ContextHint::new("检查器 / 路由", "轨道输入")
                .value(in_lbl)
                .modifiers("单击打开菜单"),
        );
    }
    if id == inspector::ID_INSP_IO_OUT {
        let out_lbl = vm
            .selected_track()
            .map_or("—", |t| t.routing_label.as_str());
        return Some(
            ContextHint::new("检查器 / 路由", "轨道输出 / PDC")
                .value(out_lbl)
                .modifiers("单击打开菜单"),
        );
    }
    if id == inspector::ID_INSP_AUTO_TARGET {
        let target = vm.selected_track().map_or("Volume", |t| {
            if t.auto_label.is_empty() {
                "Volume"
            } else {
                t.auto_label.as_str()
            }
        });
        return Some(
            ContextHint::new("检查器 / 自动化", "自动化目标参数")
                .value(crate::snapshot::automation_label(target))
                .modifiers("单击打开菜单"),
        );
    }
    if id == inspector::ID_INSP_AUTO_MODE {
        let mode = topbar::TopBarAutoMode::from_vm(vm);
        return Some(
            ContextHint::new("检查器 / 自动化", "自动化写入")
                .value(if vm.automation_arm {
                    format!("写入已启用（{}）", mode.label())
                } else {
                    "读取".to_owned()
                })
                .modifiers("单击打开菜单"),
        );
    }
    for (hist_id, label) in [
        (ID_INSP_HIST_OFFSET, "直方图 · 相对偏移 (Offset)"),
        (ID_INSP_HIST_SPREAD, "直方图 · 离散展开 (Spread)"),
        (ID_INSP_HIST_HUMANIZE, "直方图 · 人性化随机 (Humanize)"),
        (ID_INSP_HIST_VELOCITY, "音符力度分布直方图"),
        (ID_INSP_HIST_CHANCE, "概率分布直方图"),
        (ID_INSP_HIST_TIMING, "时值偏移直方图"),
    ] {
        if id == hist_id {
            let sel_notes = vm.midi_notes.iter().filter(|n| n.selected).count();
            return Some(
                ContextHint::new("Inspector / 多选直方图", label)
                    .value(format!("{sel_notes} 选中项"))
                    .modifiers("Drag Adjust Distribution · Shift Fine · DblClick Reset"),
            );
        }
    }

    // --- Comping ---
    if id == comping::ID_COMP_FLATTEN {
        return Some(ContextHint::new("Comping", "固化拼接").modifiers("Click Flatten Comp"));
    }
    if id == comping::ID_COMP_NEW_CLIP {
        return Some(ContextHint::new("Comping", "拼接为新片段").modifiers("Click Bounce Comp"));
    }
    if id == comping::ID_COMP_MODE_COMP
        || id == comping::ID_COMP_MODE_AUDITION
        || id == comping::ID_COMP_MODE_TRIM
    {
        return Some(ContextHint::new("Comping", "拼接模式切换").modifiers("Click Switch Mode"));
    }
    if id == comping::ID_COMP_AUTO_XFADE {
        return Some(
            ContextHint::new("Comping", "自动交叉淡化")
                .value(if vm.comp_auto_xfade { "开" } else { "关" })
                .modifiers("Click Toggle"),
        );
    }
    if id == comping::ID_COMP_HIDE_UNUSED {
        return Some(
            ContextHint::new("Comping", "隐藏未使用录音遍")
                .value(if vm.comp_hide_unused { "开" } else { "关" })
                .modifiers("Click Toggle"),
        );
    }
    if id == comping::ID_COMP_FOLLOW {
        return Some(ContextHint::new("Comping", "跟随播放头").modifiers("Click Toggle"));
    }
    if id == comping::ID_COMP_AUDITION {
        return Some(ContextHint::new("Comping", "独奏试听").modifiers("Click Toggle"));
    }
    if id == comping::ID_COMP_RULER || id == comping::ID_COMP_ZOOM_WAVE {
        return Some(
            ContextHint::new("Comping", "接缝波形定位").modifiers("Click / Drag Scrub Playhead"),
        );
    }
    if id == comping::ID_COMP_ZOOM_TRANSIENT
        || id == comping::ID_COMP_ZOOM_ZERO
        || id == comping::ID_COMP_ZOOM_SPECTRUM
    {
        return Some(ContextHint::new("Comping", "放大视图分析模式").modifiers("Click Switch Tab"));
    }
    if id == comping::ID_COMP_SCRUB_GAIN {
        return Some(
            ContextHint::new("Comping", "片段增益")
                .value(format!("{:+.1} dB", vm.comp_clip_gain_db))
                .modifiers("Drag Adjust · Shift Fine · DblClick Type/Reset"),
        );
    }
    if id == comping::ID_COMP_SCRUB_XFADE || id == ID_PEEK_XFADE_LEN {
        return Some(
            ContextHint::new("Comping", "交叉淡化时长")
                .value(format!("{:.1} ms", vm.comp_crossfade_ms))
                .modifiers("Drag Adjust · Shift Fine · DblClick Type"),
        );
    }
    if id == comping::ID_COMP_XFADE_BADGE
        || (0..32_u64).any(|i| id == comping::ID_COMP_XFADE_BADGE_BASE.child(i))
    {
        return Some(
            ContextHint::new("Comping", "接缝交叉淡化")
                .value(format!("{:.1} ms", vm.comp_crossfade_ms))
                .modifiers("Click Open Crossfade Peek"),
        );
    }
    for take in &vm.comp_takes {
        if id == comping::ID_COMP_TAKE_BASE.child(take.id) {
            return Some(
                ContextHint::new("Comping", take.label.clone())
                    .value(take.usage_label.clone())
                    .modifiers("Drag Swipe Active Range · Esc Cancel"),
            );
        }
        if id == comping::ID_COMP_TAKE_SOLO_BASE.child(take.id) {
            return Some(
                ContextHint::new("Comping", format!("{} 独奏试听", take.label))
                    .value(if take.solo { "Solo" } else { "Off" })
                    .modifiers("Click Toggle Solo"),
            );
        }
    }

    // --- Sidebar (Browser / Project) & Command Bar ---
    if id == sidebar::ID_SEARCH || id == sidebar::ID_SEARCH_CLEAR {
        return Some(
            ContextHint::new("资源浏览器", "搜索设备、预设与采样")
                .modifiers("↑↓ 选择 · 回车确认 · Esc 退出搜索"),
        );
    }
    if id == sidebar::ID_TAB_ASSISTANT {
        return Some(ContextHint::new(
            "AI 助手",
            "使用本地工具分析当前工程和选区",
        ));
    }
    if id == sidebar::ID_ASSISTANT_INPUT || id == sidebar::ID_ASSISTANT_SEND {
        return Some(ContextHint::new(
            "本地分析",
            "输入工程、和弦、混音或延迟，按回车执行",
        ));
    }
    if id == sidebar::ID_TAB_BROWSER {
        return Some(ContextHint::new("侧栏", "资源浏览器").modifiers("单击切换"));
    }
    if id == sidebar::ID_TAB_PROJECT {
        return Some(ContextHint::new("侧栏", "工程概览与导出").modifiers("单击切换"));
    }
    if sidebar::category_for_button(id).is_some() {
        return Some(
            ContextHint::new("资源浏览器", "切换分类").modifiers("单击或回车确认 · ↑↓ 选择条目"),
        );
    }
    for item in &vm.browser_items {
        if id == sidebar::ID_ITEM_BASE.child(item.id) {
            return Some(
                ContextHint::new("资源浏览器", item.name.clone())
                    .value(item.subtitle.clone())
                    .modifiers(
                        if sidebar::is_auditionable_item(item, vm.browser_category) {
                            "右方向键试听或停止 · 双击插入"
                        } else if item.entry_key.starts_with("file:proj:") {
                            "双击打开工程"
                        } else if item.entry_key.starts_with("file:midi:") {
                            "双击导入 MIDI"
                        } else if item.category == crate::snapshot::BrowserCategory::Presets {
                            "双击加载预设"
                        } else {
                            "双击插入当前轨 · 拖到轨道或机架"
                        },
                    ),
            );
        }
        if id == sidebar::ID_ITEM_AUDITION_BASE.child(item.id) {
            return Some(
                ContextHint::new("独立试听", item.name.clone()).modifiers("单击试听或停止"),
            );
        }
    }
    if id == crate::shell::ID_COMMAND_BAR_INPUT || id == crate::shell::ID_COMMAND_BAR_SEND {
        return Some(
            ContextHint::new("助手命令栏", "执行本地分析").modifiers("Enter 执行 · Esc 关闭"),
        );
    }
    if id == crate::shell::ID_COMMAND_BAR_CLOSE {
        return Some(ContextHint::new("助手命令栏", "关闭命令栏").modifiers("单击关闭 / Esc"));
    }
    for idx in 0..4_u64 {
        if id == crate::shell::ID_COMMAND_BAR_ACTION_BASE.child(idx) {
            return Some(ContextHint::new("助手命令栏", "快捷分析指令").modifiers("单击执行"));
        }
    }
    if id == sidebar::ID_PROJ_SAVE {
        return Some(ContextHint::new("Project", "保存工程").modifiers("Click / Ctrl+S"));
    }
    if id == sidebar::ID_PROJ_EXPORT_WAV
        || id == sidebar::ID_PROJ_EXPORT_MIDI
        || id == sidebar::ID_PROJ_EXPORT_DAWPROJECT
    {
        return Some(ContextHint::new("Project", "导出工程").modifiers("Click Export"));
    }

    // --- Floating Peek Chrome ---
    for pid in 1..=16_u64 {
        if id == peek::ID_PEEK_HEADER_BASE.child(pid) {
            return Some(ContextHint::new("Peek", "浮动检视窗").modifiers("Drag Move · Esc Close"));
        }
        if id == peek::ID_PEEK_PIN_BASE.child(pid) {
            return Some(ContextHint::new("Peek", "固定悬浮窗").modifiers("Click Pin/Unpin"));
        }
        if id == peek::ID_PEEK_PROMOTE_BASE.child(pid) {
            return Some(ContextHint::new("Peek", "停靠至主视图").modifiers("Click Promote"));
        }
        if id == peek::ID_PEEK_CLOSE_BASE.child(pid) {
            return Some(ContextHint::new("Peek", "关闭悬浮窗").modifiers("Click / Esc"));
        }
    }
    if id == peek::ID_XFADE_CURVE_EQ || id == peek::ID_XFADE_CURVE_LIN || id == peek::ID_XFADE_ZERO
    {
        return Some(
            ContextHint::new("Crossfade Peek", "接缝淡化曲线设置").modifiers("Click Toggle"),
        );
    }

    None
}

impl V2Workbench {
    pub(crate) fn update_clip_feedback(
        &mut self,
        layout: Option<&mut arranger::ArrangerLayout>,
    ) -> Option<CursorIcon> {
        let previous = self.clip_hover.take();
        if let Some(hint) = self
            .inline_edit
            .as_ref()
            .and_then(|edit| edit.knob_hint(&self.vm))
        {
            self.workspace.hover_hint = Some(hint);
            return None;
        }
        if !self.drag_active {
            if let Some(id @ (topbar::ID_LOOP | topbar::ID_POS_FIELD | topbar::ID_BPM_FIELD)) =
                self.input.hovered()
            {
                self.workspace.hover_hint = self.hover_hint_for_widget(id);
            }
        }
        let layout = layout?;
        if let Some(super::ActiveDrag::Clip { cur_tick, .. }) = self.drag {
            if let Some(session) = self.clip_gesture.as_ref().filter(|_| self.drag_active) {
                let preview = session.preview(&self.vm, cur_tick)?;
                layout.clip_preview = Some(preview);
                return Some(if preview.slice.is_some() {
                    CursorIcon::Crosshair
                } else {
                    preview.zone.cursor(true)
                });
            }
        }
        let id = self.input.hovered()?;
        let pos = self.input.pointer?;
        if !layout.timeline_rect.contains(pos) || self.input.cursor(&self.hits) != CursorIcon::Grab
        {
            return None;
        }
        let (slot, &(cid, cr)) = layout
            .clip_rects
            .iter()
            .enumerate()
            .find(|(_, (cid, _))| id == arranger::ID_CLIP_BASE.child(*cid))?;
        let clip = layout.matching_clip(&self.vm, slot, cid)?;
        let zone = detect_hover_clip_zone(clip, cr, Some(pos));
        if !self.drag_active {
            self.clip_hover = Some((id, zone, self.vm.edit_tool));
            if previous != self.clip_hover {
                self.workspace.hover_hint = Some(clip_hint(&self.vm, clip, zone).format_display());
            }
        }
        Some(
            if matches!(self.vm.edit_tool, EditTool::Range | EditTool::Slice) {
                CursorIcon::Crosshair
            } else {
                zone.cursor(false)
            },
        )
    }

    pub(crate) fn handle_hover_enter(&mut self, id: WidgetId) {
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
        if id == footer::ID_TOGGLE_LEFT && self.launcher_in_left_slot {
            return Some("左侧检查器 › 单击切回检查器并收起启动台".to_owned());
        }
        for peek in &self.workspace.peeks {
            if id == peek::ID_PEEK_PREV.child(peek.id) {
                return Some("设备链 › 上一个设备 · 单击或按 Enter".to_owned());
            }
            if id == peek::ID_PEEK_NEXT.child(peek.id) {
                return Some("设备链 › 下一个设备 · 单击或按 Enter".to_owned());
            }
        }
        let clip_rect = self.hits.get(id).map(|r| r.rect);
        if id == selection_bar::ID_SELBAR_MORE {
            let n = self.selbar_folded_items.len();
            return Some(
                ContextHint::new("编排快捷栏", format!("更多操作 · {n} 项"))
                    .modifiers("单击 展开被收起的操作")
                    .format_display(),
            );
        }
        let mut action = id;
        if self.popover == crate::shell::ActivePopover::SelectionBarMore {
            for (idx, item) in self.selbar_folded_items.iter().enumerate() {
                if id == crate::shell::ID_MENU_ITEM_BASE.child(idx as u64) {
                    action = item.id;
                    break;
                }
            }
        }
        let mut hint = resolve_context_hint(&self.vm, action, self.input.pointer, clip_rect)?;
        if self
            .arranger_range
            .is_some_and(|(_, a, b)| (b - a).abs() > 1.0)
            && self.vm.view_mode == crate::ViewMode::Arrange
        {
            if action == arranger::ID_SPLIT {
                hint.modifier_keys = "单击 沿区间两端分割片段".to_owned();
            } else if action == arranger::ID_DUP {
                hint.modifier_keys = "单击 复制区间内的内容和空白".to_owned();
            } else if action == arranger::ID_DEL_CLIP {
                hint.modifier_keys = "单击 / Delete 键 只删除区间内的内容".to_owned();
            }
        }
        Some(hint.format_display())
    }
}

/// Builds a `shell::ToastNotice` with severity-aware TTL from a backend error/notice message.
#[allow(dead_code)]
pub(crate) fn build_toast_notice(message: impl Into<String>, is_error: bool) -> ToastNotice {
    let msg = message.into();
    let (severity, _cat, _title) = classify_notice(&msg, is_error);
    ToastNotice {
        message: msg,
        is_error: matches!(severity, ToastSeverity::Error | ToastSeverity::Warning),
        remaining_sec: severity.default_ttl_sec(),
    }
}

/// Routes a raw backend notice/error string into `ToastQueue` with automatic category/severity classification.
#[allow(dead_code)]
pub(crate) fn route_notice_to_queue(
    queue: &mut ToastQueue,
    message: impl Into<String>,
    is_error: bool,
) -> u64 {
    queue.push_classified(message, is_error)
}

/// Routes an explicit domain toast (e.g., Freeze progress, CLAP crash/reload, missing audio device) into `ToastQueue`.
#[allow(dead_code)]
pub(crate) fn route_domain_notice(
    queue: &mut ToastQueue,
    severity: ToastSeverity,
    category: ToastCategory,
    title: &str,
    message: &str,
) -> u64 {
    queue.push(severity, category, title, message)
}

/// Formats a `ToastNoticeEntry` for single-line legacy toast surfaces (`[Title] Message (×N)`).
#[allow(dead_code)]
pub(crate) fn format_toast_banner_text(entry: &ToastNoticeEntry) -> String {
    if entry.count > 1 {
        format!("{} · {} (×{})", entry.title, entry.message, entry.count)
    } else if entry.title.is_empty() {
        entry.message.clone()
    } else {
        format!("{} · {}", entry.title, entry.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::footer::parse_hint_line;

    #[test]
    fn n3y_footer_hover_uses_only_current_output_measurements() {
        use crate::dialogs_settings::{CurrentOutputVm, OutputStateVm};

        let mut vm = crate::snapshot::test_fixture_vm();
        vm.audio_summary.sample_rate = 192_000;
        vm.audio_summary.buffer_size = 1024;
        vm.buffer_frames = Some(1024);
        vm.latency_ms = 15.;
        vm.cpu_pct = 80.;
        let value = |vm: &StudioViewModel| {
            resolve_context_hint(vm, footer::ID_ENGINE_GEAR, None, None)
                .unwrap()
                .formatted_value
        };
        assert_eq!(value(&vm), "无输出");
        vm.settings.output = CurrentOutputVm {
            state: OutputStateVm::Running,
            sample_rate: Some(44_100),
            buffer_frames: None,
        };
        assert_eq!(value(&vm), "等待参数 · 44.1k / —");
        vm.settings.output.buffer_frames = Some(192);
        vm.latency_ms = 7.25;
        vm.cpu_pct = 32.;
        assert!(value(&vm).contains("CPU 32% · 44.1k / 192 · 7."));
        vm.settings.output.state = OutputStateVm::Rebuilding;
        assert_eq!(value(&vm), "重连中");
    }

    #[test]
    fn arranger_hints_share_ruler_positions_and_do_not_repeat_a_track_name() {
        use purloom_core::{Command, History, Meter, MeterMap, Project, Tick};
        let mut project = Project::new();
        let meter_map = MeterMap::new(&[
            (Tick::ZERO, Meter::COMMON),
            (Tick(3840), Meter::new(3, 4).unwrap()),
            (Tick(6720), Meter::new(6, 8).unwrap()),
        ])
        .unwrap();
        History::new()
            .do_(&mut project, Command::SetMeterMap { meter_map })
            .unwrap();
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.timeline = StudioViewModel::from_project(&project, None).timeline;
        let mut clip = vm.clips[0].clone();
        clip.kind = ClipKindVm::Midi;
        clip.title = "Nocturne".into();
        vm.tracks
            .iter_mut()
            .find(|t| t.id == clip.track_id)
            .unwrap()
            .name = clip.title.clone();
        clip.start_tick = 6720.;
        clip.length_ticks = 2880.;
        for zone in [
            SmartClipZone::TrimLeft,
            SmartClipZone::TrimRight,
            SmartClipZone::TimeSelect,
            SmartClipZone::Move,
        ] {
            let h = clip_hint(&vm, &clip, zone);
            let line = h.format_display();
            assert_eq!(line.matches("Nocturne").count(), 1, "{line}");
            assert!(
                !line.contains("2.75") && !line.contains("0.75") && !line.contains("Fade"),
                "{line}"
            );
            let need = match zone {
                SmartClipZone::TimeSelect => ["3.1.1", "4.1.1"],
                SmartClipZone::TrimRight => ["4.1.1", "1.0.0"],
                _ => ["3.1.1", "1.0.0"],
            };
            for field in need {
                assert!(line.contains(field), "{field} in {line}");
            }
        }
        vm.loop_start_tick = 6720.;
        vm.loop_end_tick = 9600.;
        let loop_hint = resolve_context_hint(&vm, topbar::ID_LOOP, None, None).unwrap();
        assert!(
            loop_hint.formatted_value.contains("3.1.1")
                && loop_hint.formatted_value.contains("4.1.1"),
            "{loop_hint:?}"
        );
        vm.edit_tool = EditTool::Slice;
        let h = clip_hint(&vm, &clip, SmartClipZone::Move);
        assert!(h.formatted_value.contains("3.1.1") && h.formatted_value.contains("4.1.1"));
    }

    #[test]
    fn resolves_rich_hints_across_all_daw_surfaces() {
        let vm = crate::snapshot::test_fixture_vm();

        // 1. Device knob with Shift/Alt/DblClick modifiers
        let dev_hint =
            resolve_context_hint(&vm, device_dock::ID_DEV_PARAM_BASE.child(201), None, None)
                .expect("Cutoff knob hint");
        assert_eq!(dev_hint.control_name, "Cutoff");
        assert!(dev_hint.modifier_keys.contains("Shift"));
        assert!(dev_hint.modifier_keys.contains("Alt"));
        assert!(dev_hint.modifier_keys.contains("+单击输入"));
        assert!(dev_hint.modifier_keys.contains("双击重置"));
        let parsed = parse_hint_line(&dev_hint.format_display());
        assert_eq!(parsed.control_name, "Cutoff");
        assert!(!parsed.value_mod.is_empty());

        // 2. Smart Clip Zones (TrimLeft, TrimRight, FadeIn, FadeOut, LoopBrace, TimeSelect, Move)
        let clip_id = vm.clips[0].id;
        let cr = Rect::new(200.0, 100.0, 160.0, 48.0);
        let trim_l = resolve_context_hint(
            &vm,
            arranger::ID_CLIP_BASE.child(clip_id),
            Some(Point::new(cr.x + 2.0, cr.center().y)),
            Some(cr),
        )
        .expect("TrimLeft hint");
        assert!(trim_l.control_name.contains("左边缘裁剪"));

        let fade_in = resolve_context_hint(
            &vm,
            arranger::ID_CLIP_BASE.child(clip_id),
            Some(Point::new(cr.x + 9.0, cr.y + 19.0)),
            Some(cr),
        )
        .expect("FadeIn hint");
        assert!(fade_in.control_name.contains("淡入"));

        let time_sel = resolve_context_hint(
            &vm,
            arranger::ID_CLIP_BASE.child(clip_id),
            Some(Point::new(cr.center().x, cr.bottom() - 6.0)),
            Some(cr),
        )
        .expect("TimeSelect hint");
        assert!(time_sel.control_name.contains("时间选区"));

        // 3. Launcher slots & Back to Arranger
        let back_hint = resolve_context_hint(&vm, ID_LAUNCHER_BACK_TO_ARRANGER, None, None)
            .expect("Back to Arranger hint");
        assert_eq!(back_hint.target_path, "Launcher");
        let slot_hint = resolve_context_hint(&vm, ID_LAUNCHER_SLOT_BASE.child(0), None, None)
            .expect("Launcher slot 0 hint");
        assert!(slot_hint.control_name.contains("Launcher Slot 1"));

        // 4. Piano Roll note & MPE lane
        let note_id = vm.midi_notes[0].id;
        let note_hint =
            resolve_context_hint(&vm, piano_roll::ID_PR_NOTE_BASE.child(note_id), None, None)
                .expect("Piano roll note hint");
        assert_eq!(
            note_hint.control_name,
            piano_roll::pitch_label(vm.midi_notes[0].pitch).unwrap()
        );
        assert_eq!(note_hint.target_path, "钢琴卷帘");
        assert_eq!(note_hint.formatted_value.matches("力度").count(), 1);
        let mpe_hint = resolve_context_hint(&vm, piano_roll::ID_PR_EXPR_BASE.child(5), None, None)
            .expect("MPE Pressure tab hint");
        assert_eq!(mpe_hint.control_name, "压力");

        // 5. Mixer fader & send
        let tid = vm.tracks[0].id;
        let fader_hint = resolve_context_hint(&vm, mixer::ID_MIX_FADER_BASE.child(tid), None, None)
            .expect("Mixer fader hint");
        assert!(fader_hint.formatted_value.contains("dB"));

        // 6. Inspector Histogram
        let hist_hint = resolve_context_hint(&vm, ID_INSP_HIST_OFFSET, None, None)
            .expect("Inspector histogram hint");
        assert!(hist_hint.target_path.contains("直方图"));

        // 7. Transport BPM
        let bpm_hint =
            resolve_context_hint(&vm, topbar::ID_BPM_FIELD, None, None).expect("BPM hint");
        assert!(bpm_hint.formatted_value.contains("BPM"));
    }

    #[test]
    fn toast_routing_helpers_classify_real_errors_and_notices() {
        let mut queue = ToastQueue::new();
        let _ = route_notice_to_queue(&mut queue, "Audio device missing: ASIO fallback", true);
        let _ = route_domain_notice(
            &mut queue,
            ToastSeverity::Info,
            ToastCategory::Automation,
            "自动化录制",
            "Touch 写入完成 (14 点)",
        );
        let _ = route_notice_to_queue(&mut queue, "Track freeze complete", false);
        assert_eq!(queue.len(), 3);
        let banner = format_toast_banner_text(queue.latest().unwrap());
        assert!(banner.contains("Track freeze complete"));

        let legacy = build_toast_notice("Save failed: permission denied", true);
        assert!(legacy.is_error);
        assert!((legacy.remaining_sec - 6.0).abs() < 1e-4);
    }

    use crate::selection_bar::{
        ID_SELBAR_CUSTOMIZE, ID_SELBAR_LOOP_RANGE, ID_SELBAR_NORMALIZE, ID_SELBAR_OCTAVE_UP,
        ID_SELBAR_OPEN_EDITOR, ID_SELBAR_REVERSE,
    };

    const BAR_PATH: &str = "编排快捷栏";

    fn bar_keys() -> [(&'static str, WidgetId); 12] {
        [
            ("编辑/采样", ID_SELBAR_OPEN_EDITOR),
            ("循环", ID_SELBAR_LOOP_RANGE),
            ("反转", ID_SELBAR_REVERSE),
            ("归一", ID_SELBAR_NORMALIZE),
            ("+12", ID_SELBAR_OCTAVE_UP),
            ("定制", ID_SELBAR_CUSTOMIZE),
            ("分割", arranger::ID_SPLIT),
            ("复制", arranger::ID_DUP),
            ("合并", arranger::ID_CONSOLIDATE),
            ("量化", arranger::ID_QUANTIZE),
            ("并轨", arranger::ID_BOUNCE),
            ("删除", arranger::ID_DEL_CLIP),
        ]
    }

    fn vm_selecting(lead_kind: ClipKindVm, count: usize) -> StudioViewModel {
        let mut vm = crate::snapshot::test_fixture_vm();
        let lead = vm
            .clips
            .iter()
            .find(|c| c.kind == lead_kind)
            .expect("the fixture has audio and MIDI clips")
            .id;
        let mut ids = vec![lead];
        ids.extend(
            vm.clips
                .iter()
                .map(|c| c.id)
                .filter(|&id| id != lead)
                .take(count - 1),
        );
        vm.selected_clip_id = lead;
        vm.selected_clip_ids = ids;
        vm
    }

    fn footer_segments(vm: &StudioViewModel, id: WidgetId) -> Option<[String; 4]> {
        let hint = resolve_context_hint(vm, id, None, None)?;
        let parsed = parse_hint_line(&hint.format_display());
        Some([
            parsed.target_path,
            parsed.control_name,
            parsed.value_mod,
            parsed.modifiers,
        ])
    }

    fn bar_problems(
        vm: &StudioViewModel,
        rows: &[(&str, WidgetId, &str, &str, &str)],
    ) -> Vec<String> {
        let mut problems = Vec::new();
        for &(name, id, control, value, modifiers) in rows {
            let want = [BAR_PATH, control, value, modifiers];
            match footer_segments(vm, id) {
                None => problems.push(format!("{name}: no hover hint")),
                Some(got) if got != want => {
                    problems.push(format!("{name}: footer shows {got:?}, wanted {want:?}"));
                }
                Some(_) => {}
            }
        }
        problems
    }

    fn bar_rows<'a>(
        open_editor: &'a str,
        count: &'a str,
        quantize: &'a str,
        many: bool,
    ) -> Vec<(&'a str, WidgetId, &'a str, &'a str, &'a str)> {
        let pick = |one: &'a str, multi: &'a str| if many { multi } else { one };
        vec![
            (
                "编辑/采样",
                ID_SELBAR_OPEN_EDITOR,
                open_editor,
                "",
                pick(
                    "单击 在底部面板展开片段属性编辑器",
                    "单击 在底部面板展开当前片段的属性编辑器",
                ),
            ),
            (
                "循环",
                ID_SELBAR_LOOP_RANGE,
                "设为循环区间",
                "",
                "单击 把选中的区间设为循环范围并开启循环",
            ),
            (
                "反转",
                ID_SELBAR_REVERSE,
                "反转音频片段",
                "",
                pick(
                    "单击 切换倒放，再单击一次恢复正向",
                    "单击 切换所选音频片段的倒放",
                ),
            ),
            (
                "归一",
                ID_SELBAR_NORMALIZE,
                "归一化音频片段",
                "峰值 -0.3 dBFS",
                pick(
                    "单击 调整片段增益，不改动原文件",
                    "单击 分别调整所选音频片段的增益",
                ),
            ),
            (
                "+12",
                ID_SELBAR_OCTAVE_UP,
                "升高八度",
                "+12 st",
                pick(
                    "单击 转调所选音符，没选音符时转调整个片段",
                    "单击 将所选 MIDI 片段升高八度",
                ),
            ),
            (
                "定制",
                ID_SELBAR_CUSTOMIZE,
                "定制显示的操作",
                "",
                "单击 打开 Actions 菜单，用图钉选择快捷栏上显示的操作",
            ),
            (
                "分割",
                arranger::ID_SPLIT,
                "分割",
                count,
                "单击 在播放头处分割全部选中的片段",
            ),
            (
                "复制",
                arranger::ID_DUP,
                "复制",
                count,
                "单击 复制全部选中的片段",
            ),
            (
                "合并",
                arranger::ID_CONSOLIDATE,
                "合并",
                count,
                "单击 合并全部选中的片段",
            ),
            (
                "量化",
                arranger::ID_QUANTIZE,
                "量化",
                quantize,
                "单击 按吸附网格量化全部选中的片段",
            ),
            (
                "并轨",
                arranger::ID_BOUNCE,
                "并轨",
                "",
                "单击 按源轨将所选内容并轨到新音频轨",
            ),
            (
                "删除",
                arranger::ID_DEL_CLIP,
                "删除",
                count,
                "单击 / Delete 键 删除全部选中的片段",
            ),
        ]
    }

    #[test]
    fn mute_audio_clip_hint_identifies_the_primary_clip_only() {
        let mut vm = vm_selecting(ClipKindVm::Audio, 3);
        let id = device_dock::ID_CLIP_DOCK_MUTE;
        for (muted, label, action) in [
            (false, "关闭", "单击 仅静音当前片段"),
            (true, "开启", "单击 恢复当前片段"),
        ] {
            vm.clips
                .iter_mut()
                .find(|clip| clip.id == vm.selected_clip_id)
                .unwrap()
                .muted = muted;
            let values = footer_segments(&vm, id).unwrap();
            assert_eq!(&values[1..], ["片段静音", label, action]);
        }
        let midi = vm_selecting(ClipKindVm::Midi, 1);
        assert!(footer_segments(&midi, id).is_none());
        vm.selected_clip_id = u64::MAX;
        assert!(footer_segments(&vm, id).is_none());
    }

    #[test]
    fn selection_bar_hints_name_the_action_for_one_selected_clip() {
        let audio = vm_selecting(ClipKindVm::Audio, 1);
        let midi = vm_selecting(ClipKindVm::Midi, 1);
        let mut problems = bar_problems(&audio, &bar_rows("编辑采样", "", "1/16", false));
        problems.extend(bar_problems(
            &midi,
            &bar_rows("编辑 MIDI 片段", "", "1/16", false),
        ));
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn selection_bar_hints_count_the_clips_they_act_on() {
        let three = vm_selecting(ClipKindVm::Audio, 3);
        let problems = bar_problems(
            &three,
            &bar_rows("编辑采样", "3 个片段", "1/16 · 3 个片段", true),
        );
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn selection_bar_hints_read_back_whole_through_the_footer_parser() {
        let mut problems = Vec::new();
        for vm in [
            vm_selecting(ClipKindVm::Audio, 1),
            vm_selecting(ClipKindVm::Midi, 1),
            vm_selecting(ClipKindVm::Audio, 3),
        ] {
            for (name, id) in bar_keys() {
                let Some(hint) = resolve_context_hint(&vm, id, None, None) else {
                    problems.push(format!("{name}: no hover hint"));
                    continue;
                };
                let parsed = parse_hint_line(&hint.format_display());
                let same = parsed.target_path == hint.target_path
                    && parsed.control_name == hint.control_name
                    && parsed.value_mod == hint.formatted_value
                    && parsed.modifiers == hint.modifier_keys
                    && !parsed.is_modulated;
                if !same {
                    problems.push(format!(
                        "{name}: the footer reads {parsed:?} back from {hint:?}"
                    ));
                }
            }
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn selection_bar_hints_are_chinese_apart_from_names_keys_and_units() {
        const ALLOWED: [&str; 5] = ["MIDI", "Delete", "Actions", "dBFS", "st"];
        let mut problems = Vec::new();
        for vm in [
            vm_selecting(ClipKindVm::Audio, 1),
            vm_selecting(ClipKindVm::Midi, 1),
            vm_selecting(ClipKindVm::Audio, 3),
        ] {
            for (name, id) in bar_keys() {
                let Some(hint) = resolve_context_hint(&vm, id, None, None) else {
                    problems.push(format!("{name}: no hover hint"));
                    continue;
                };
                let text = hint.format_display();
                for word in text
                    .split(|c: char| !c.is_ascii_alphabetic())
                    .filter(|w| !w.is_empty() && !ALLOWED.contains(w))
                {
                    problems.push(format!("{name}: '{word}' in '{text}'"));
                }
            }
        }
        assert!(
            problems.is_empty(),
            "words that are not Chinese text, a name, a key or a unit: {problems:#?}"
        );
    }

    #[test]
    fn selection_bar_quantize_hint_names_the_grid_in_use() {
        let mut one = vm_selecting(ClipKindVm::Midi, 1);
        one.snap_label = "1/8".to_owned();
        let mut three = vm_selecting(ClipKindVm::Audio, 3);
        three.snap_label = "1/8".to_owned();
        for (vm, want) in [(&one, "1/8"), (&three, "1/8 · 3 个片段")] {
            let got = footer_segments(vm, arranger::ID_QUANTIZE).expect("a hint");
            assert_eq!(got[2], want);
        }
    }
}
