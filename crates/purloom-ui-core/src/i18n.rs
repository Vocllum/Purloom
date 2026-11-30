//! UI string table (zh-CN default, matching the Figma frames; en-US secondary).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Locale {
    #[default]
    ZhCn,
    EnUs,
}

impl Locale {
    pub const fn tag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }
}

macro_rules! ui_strings {
    ($($key:ident => $zh:literal, $en:literal;)*) => {
        /// Translatable chrome labels. Product nouns (Arrange / Mix / Edit, device names) stay
        /// English in both locales, as in the Figma frames.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum UiStr { $($key,)* }

        impl UiStr {
            pub const ALL: &'static [UiStr] = &[$(UiStr::$key,)*];

            pub const fn get(self, locale: Locale) -> &'static str {
                match (self, locale) {
                    $((UiStr::$key, Locale::ZhCn) => $zh, (UiStr::$key, Locale::EnUs) => $en,)*
                }
            }
        }
    };
}

ui_strings! {
    Inspector => "检查器", "Inspector";
    Track => "轨道", "Track";
    Clip => "片段", "Clip";
    Devices => "设备", "Devices";
    Mixer => "混音台", "Mixer";
    Sends => "发送", "Sends";
    Automation => "自动化", "Automation";
    Export => "导出", "Export";
    Browser => "浏览器", "Browser";
    Assistant => "助手", "Assistant";
    Project => "项目", "Project";
    Groove => "律动", "Groove";
    Follow => "跟随", "Follow";
    DrumKit => "鼓组", "Drum kit";
    Notes => "音符", "Notes";
    Inserts => "插入", "Inserts";
    Snap => "吸附", "Snap";
    Grid => "网格", "Grid";
    Saved => "已保存", "Saved";
    AddDevice => "添加设备", "Add device";
    AddSend => "添加发送", "Add send";
    Presets => "预设", "Presets";
    Samples => "采样", "Samples";
    Files => "文件", "Files";
    Search => "搜索设备、预设、采样", "Search devices, presets, samples";
    Arrange => "Arrange", "Arrange";
    Mix => "Mix", "Mix";
    Edit => "Edit", "Edit";
    Theme => "主题", "Theme";
    ThemeDay => "Day", "Day";
    ThemeNight => "Night", "Night";
    ThemeMeadow => "Meadow", "Meadow";
    ThemeTide => "Tide", "Tide";
    ThemeAluminum => "Aluminum", "Aluminum";
    AnodizedAluminum => "阳极氧化铝", "Anodized Aluminum";
    AmbientMode => "环境氛围", "Ambient mode";
    AmbientOff => "关闭", "Off";
    AmbientStatic => "静态", "Static";
    AmbientCalm => "柔和", "Calm";
    ReducedMotion => "减弱动态效果", "Reduced motion";
    ReduceTransparency => "降低透明度", "Reduce transparency";
    AudioSettings => "音频引擎设置", "Audio engine settings";
    AudioDevice => "音频设备", "Audio device";
    SampleRate => "采样率", "Sample rate";
    BufferSize => "缓冲区大小", "Buffer size";
    AudioReady => "音频就绪", "Audio ready";
    AudioOffline => "音频离线", "Audio offline";
    Engine => "音频引擎", "Audio engine";
    Ready => "就绪", "Ready";
    Split => "分割", "Split";
    Duplicate => "复制", "Duplicate";
    Consolidate => "合并", "Consolidate";
    Quantize => "量化", "Quantize";
    Bounce => "并轨", "Bounce";
    Delete => "删除", "Delete";
    Undo => "撤销", "Undo";
    Redo => "重做", "Redo";
    Save => "保存", "Save";
    Audition => "试听", "Audition";
    Trim => "修剪", "Trim";
    Crossfade => "交叉淡化", "Crossfade";
    AutoCrossfade => "自动交叉淡化", "Auto crossfade";
    HideUnused => "隐藏未用", "Hide unused";
    FlattenComp => "固化拼接", "Flatten comp";
    BounceNewClip => "拼接为新片段", "Bounce to new clip";
    InputsOutputs => "输入/输出", "I/O";
    Bypassed => "已旁通", "Bypassed";
    All => "全部", "All";
}

impl UiStr {
    pub const fn zh(self) -> &'static str {
        self.get(Locale::ZhCn)
    }
}
