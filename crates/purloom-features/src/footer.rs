//! 28px Footer bar + `ZLayer::Toast` floating notice stack:
//! - Left: `Arrange | Mix | Edit` segmented switcher + panel dock toggles
//! - Center: segmented dynamic contextual hint (`[Target Path] › [Control] · [Value/Mod] · [Modifiers]`)
//! - Right: Unified borderless `I1Well` Audio Engine telemetry strip (DSP CPU %, PDC, SampleRate/Buffer)
//! - Overlay helper: `ToastQueue` + `layout_toast_stack` / `register_toast_stack_hits` / `paint_toast_stack` (`ZLayer::Toast`)

use crate::dialogs_settings::OutputStateVm;
use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::sty::StyleExt;
use purloom_ui_core::{
    radius, space, sty, type_scale, CursorIcon, HitRegion, HitStack, InputState, LayoutTree,
    Palette, Sense, TextAlign, TextEngine, WidgetId, Workspace, ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_float_glass, draw_icon, draw_pill_button, draw_segmented_control, draw_well,
    FloatGlassOptions, Icon, PaintCtx, PillVariant, SegmentItem, WidgetState,
};

use crate::snapshot::{StudioViewModel, ViewMode};

pub const FOOTER_H: f32 = space::FOOTER_H;

pub const ID_VIEW_ARRANGE: WidgetId = WidgetId::named("footer.view.arrange");
pub const ID_VIEW_MIX: WidgetId = WidgetId::named("footer.view.mix");
pub const ID_VIEW_EDIT: WidgetId = WidgetId::named("footer.view.edit");
pub const ID_TOGGLE_LEFT: WidgetId = WidgetId::named("footer.toggle.left");
pub const ID_TOGGLE_BOTTOM: WidgetId = WidgetId::named("footer.toggle.bottom");
pub const ID_TOGGLE_RIGHT: WidgetId = WidgetId::named("footer.toggle.right");
pub const ID_TOGGLE_COMP: WidgetId = WidgetId::named("footer.toggle.comp");
pub const ID_TOGGLE_LAYOUT_EDIT: WidgetId = WidgetId::named("footer.toggle.layout_edit");
pub const ID_ENGINE_GEAR: WidgetId = WidgetId::named("footer.engine.gear");

pub const ID_TOAST_STACK_CARD_BASE: WidgetId = WidgetId::named("footer.toast.card");
pub const ID_TOAST_STACK_DISMISS_BASE: WidgetId = WidgetId::named("footer.toast.dismiss");

#[derive(Clone, Copy, Debug)]
pub struct FooterLayout {
    pub launcher_in_left_slot: bool,
    pub view_seg: Rect,
    pub view_rects: [Rect; 3],
    pub toggle_left: Rect,
    pub toggle_bottom: Rect,
    pub toggle_right: Rect,
    pub toggle_comp: Rect,
    pub toggle_layout_edit: Rect,
    pub hint_rect: Rect,
    pub pass_badge: Option<Rect>,
    pub master_meter: Rect,
    pub engine_rect: Rect,
    pub cpu_badge: Rect,
    pub pdc_badge: Rect,
    pub rate_badge: Rect,
}

/// Structured segments parsed for the contextual footer hint bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HintSegments {
    pub target_path: String,
    pub control_name: String,
    pub value_mod: String,
    pub is_modulated: bool,
    pub modifiers: String,
}

/// Real-time audio engine status readout extracted from `StudioViewModel` for footer badges.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineStatusReadout {
    pub cpu_pct: Option<f32>,
    pub total_latency_ms: Option<f32>,
    pub pdc_ms: f32,
    pub pdc_samples: u32,
    pub sample_rate: Option<u32>,
    pub buffer_size: Option<u32>,
    pub active: bool,
    pub driver: String,
    state: OutputStateVm,
}

impl EngineStatusReadout {
    fn status_label(&self) -> &'static str {
        match self.state {
            OutputStateVm::Offline => "无输出",
            OutputStateVm::Starting => "启动中",
            OutputStateVm::Rebuilding => "重连中",
            OutputStateVm::Failed => "输出出错",
            OutputStateVm::Muted => "静音",
            OutputStateVm::Running => "等待参数",
        }
    }

    fn rate_text(&self, compact: bool) -> String {
        let hz = self
            .sample_rate
            .map_or_else(|| "—".to_owned(), format_sample_rate_khz);
        let frames = self
            .buffer_size
            .map_or_else(|| "—".to_owned(), |frames| frames.to_string());
        if self.sample_rate.is_none() && self.buffer_size.is_none() {
            self.status_label().to_owned()
        } else if compact {
            format!("{hz}/{frames}")
        } else {
            format!("{hz} / {frames}")
        }
    }

    fn cpu_text(&self) -> String {
        self.cpu_pct
            .map_or_else(|| "—".to_owned(), |pct| format!("{pct:.0}%"))
    }

    fn latency_text(&self) -> String {
        self.total_latency_ms
            .map_or_else(|| "—".to_owned(), |ms| format!("{ms:.1} ms"))
    }

    pub fn hint_value(&self) -> String {
        if self.active {
            format!(
                "CPU {} · {} · {}",
                self.cpu_text(),
                self.rate_text(false),
                self.latency_text()
            )
        } else if self.sample_rate.is_some() || self.buffer_size.is_some() {
            format!("{} · {}", self.status_label(), self.rate_text(false))
        } else {
            self.status_label().to_owned()
        }
    }
}

/// Severity level for `ZLayer::Toast` notices (`B11`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToastSeverity {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl ToastSeverity {
    pub const fn default_ttl_sec(self) -> f32 {
        match self {
            Self::Info => 3.0,
            Self::Success => 3.0,
            Self::Warning => 4.5,
            Self::Error => 6.0,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Info => "提示",
            Self::Success => "完成",
            Self::Warning => "警告",
            Self::Error => "错误",
        }
    }

    pub fn accent(self, pal: &Palette) -> Color {
        match self {
            Self::Info => pal.sub,
            Self::Success => pal.run,
            Self::Warning => pal.playhead,
            Self::Error => pal.record,
        }
    }
}

/// Domain category for routed DAW errors and operational notices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToastCategory {
    #[default]
    General,
    SaveExport,
    Freeze,
    Plugin,
    AudioDevice,
    MidiCapture,
    Automation,
}

impl ToastCategory {
    pub const fn title(self, severity: ToastSeverity) -> &'static str {
        match (self, severity) {
            (Self::SaveExport, ToastSeverity::Error) => "保存 / 导出失败",
            (Self::SaveExport, ToastSeverity::Warning) => "保存 / 导出提醒",
            (Self::SaveExport, _) => "工程保存 / 导出",
            (Self::Freeze, ToastSeverity::Error) => "冻结 / 并轨失败",
            (Self::Freeze, _) => "轨道冻结 / 并轨",
            (Self::Plugin, ToastSeverity::Error) => "CLAP 插件异常",
            (Self::Plugin, ToastSeverity::Warning) => "CLAP 插件状态",
            (Self::Plugin, _) => "CLAP 插件",
            (Self::AudioDevice, ToastSeverity::Error) => "音频设备异常",
            (Self::AudioDevice, ToastSeverity::Warning) => "音频引擎警告",
            (Self::AudioDevice, _) => "音频引擎",
            (Self::MidiCapture, ToastSeverity::Error) => "MIDI 捕获失败",
            (Self::MidiCapture, _) => "Capture MIDI",
            (Self::Automation, ToastSeverity::Error) => "自动化录制失败",
            (Self::Automation, _) => "自动化录制",
            (Self::General, _) => severity.label(),
        }
    }
}

/// Individual toast item managed by `ToastQueue`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastNoticeEntry {
    pub id: u64,
    pub category: ToastCategory,
    pub severity: ToastSeverity,
    pub title: String,
    pub message: String,
    pub dedup_key: String,
    pub count: u32,
    pub remaining_sec: f32,
    pub total_sec: f32,
    pub anim_t: f32,
}

impl ToastNoticeEntry {
    pub fn ttl_fraction(&self) -> f32 {
        if self.total_sec > 0.0 {
            (self.remaining_sec / self.total_sec).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Deduplicating, TTL-decaying floating toast queue for `ZLayer::Toast`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastQueue {
    entries: Vec<ToastNoticeEntry>,
    next_id: u64,
    max_visible: usize,
    max_queued: usize,
}

impl Default for ToastQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl ToastQueue {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_id: 1,
            max_visible: 3,
            max_queued: 8,
        }
    }

    pub fn with_limits(max_visible: usize, max_queued: usize) -> Self {
        Self {
            entries: Vec::new(),
            next_id: 1,
            max_visible: max_visible.max(1),
            max_queued: max_queued.max(1),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn visible(&self) -> Vec<&ToastNoticeEntry> {
        let len = self.entries.len();
        let start = len.saturating_sub(self.max_visible);
        self.entries[start..].iter().rev().collect()
    }

    pub fn latest(&self) -> Option<&ToastNoticeEntry> {
        self.entries.last()
    }

    pub fn push(
        &mut self,
        severity: ToastSeverity,
        category: ToastCategory,
        title: impl Into<String>,
        message: impl Into<String>,
    ) -> u64 {
        let title = title.into();
        let message = message.into();
        let key = format!(
            "{category:?}:{severity:?}:{}",
            message.trim().to_ascii_lowercase()
        );
        self.push_with_dedup(severity, category, title, message, key, None)
    }

    pub fn push_with_dedup(
        &mut self,
        severity: ToastSeverity,
        category: ToastCategory,
        title: impl Into<String>,
        message: impl Into<String>,
        dedup_key: impl Into<String>,
        ttl_override: Option<f32>,
    ) -> u64 {
        let title = title.into();
        let message = message.into();
        let trimmed_msg = message.trim();
        if trimmed_msg.is_empty() {
            return 0;
        }
        let dedup_key = dedup_key.into();
        let ttl = ttl_override
            .filter(|t| t.is_finite() && *t > 0.0)
            .unwrap_or_else(|| severity.default_ttl_sec());

        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| e.severity == severity && e.dedup_key == dedup_key)
        {
            let mut existing = self.entries.remove(pos);
            existing.title = if title.is_empty() {
                category.title(severity).to_owned()
            } else {
                title
            };
            existing.message = message;
            existing.count = existing.count.saturating_add(1);
            existing.remaining_sec = ttl;
            existing.total_sec = ttl;
            let id = existing.id;
            self.entries.push(existing);
            return id;
        }

        while self.entries.len() >= self.max_queued {
            // Evict oldest non-error notice first so critical errors stay visible.
            let evict_idx = self
                .entries
                .iter()
                .position(|e| e.severity != ToastSeverity::Error)
                .unwrap_or(0);
            self.entries.remove(evict_idx);
        }

        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.entries.push(ToastNoticeEntry {
            id,
            category,
            severity,
            title: if title.is_empty() {
                category.title(severity).to_owned()
            } else {
                title
            },
            message,
            dedup_key,
            count: 1,
            remaining_sec: ttl,
            total_sec: ttl,
            anim_t: 0.0,
        });
        id
    }

    /// Classifies a backend error/notice string into severity + category and enqueues it.
    pub fn push_classified(&mut self, message: impl Into<String>, is_error: bool) -> u64 {
        let msg = message.into();
        let (severity, category, title) = classify_notice(&msg, is_error);
        let key = format!("{category:?}:{}", msg.trim().to_ascii_lowercase());
        self.push_with_dedup(severity, category, title, msg, key, None)
    }

    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn dismiss_latest(&mut self) -> bool {
        self.entries.pop().is_some()
    }

    /// Advances TTL decay and entrance animation progress. Returns `true` while any toast remains active.
    pub fn tick(&mut self, dt_sec: f32, reduced_motion: bool) -> bool {
        let safe_dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec.min(0.25)
        } else {
            0.0
        };
        for entry in &mut self.entries {
            entry.remaining_sec -= safe_dt;
            if reduced_motion || safe_dt <= 0.0 {
                entry.anim_t = 1.0;
            } else {
                entry.anim_t = (entry.anim_t + safe_dt * 8.0).clamp(0.0, 1.0);
            }
        }
        self.entries.retain(|e| e.remaining_sec > 0.0);
        !self.entries.is_empty()
    }
}

/// Classifies raw `Studio` / `V2Controller` messages into structured severity, domain category, and title.
pub fn classify_notice(
    message: &str,
    is_error_flag: bool,
) -> (ToastSeverity, ToastCategory, &'static str) {
    let lower = message.to_ascii_lowercase();

    let category = if lower.contains("clap")
        || lower.contains("plugin")
        || lower.contains("crash")
        || message.contains("插件")
        || message.contains("崩溃")
        || message.contains("重载")
    {
        ToastCategory::Plugin
    } else if lower.contains("audio device")
        || lower.contains("sample rate")
        || lower.contains("buffer")
        || lower.contains("underrun")
        || lower.contains("xrun")
        || lower.contains("missing device")
        || message.contains("音频设备")
        || message.contains("采样率")
        || message.contains("缓冲区")
    {
        ToastCategory::AudioDevice
    } else if lower.contains("freeze")
        || lower.contains("unfreeze")
        || lower.contains("consolidat")
        || lower.contains("bounce")
        || message.contains("冻结")
        || message.contains("解冻")
        || message.contains("并轨")
        || message.contains("整合")
    {
        ToastCategory::Freeze
    } else if lower.contains("capture") || lower.contains("midi") || message.contains("捕获") {
        ToastCategory::MidiCapture
    } else if lower.contains("automation") || lower.contains("rdp") || message.contains("自动化")
    {
        ToastCategory::Automation
    } else if lower.contains("save")
        || lower.contains("export")
        || lower.contains("import")
        || lower.contains("dawproject")
        || message.contains("保存")
        || message.contains("导出")
        || message.contains("导入")
    {
        ToastCategory::SaveExport
    } else {
        ToastCategory::General
    };

    let has_error_kw = lower.contains("fail")
        || lower.contains("error")
        || lower.contains("crash")
        || lower.contains("missing")
        || lower.contains("unable")
        || lower.contains("denied")
        || message.contains("失败")
        || message.contains("错误")
        || message.contains("崩溃")
        || message.contains("丢失")
        || message.contains("未找到");
    let has_warn_kw = lower.contains("warn")
        || lower.contains("bypass")
        || lower.contains("cancel")
        || lower.contains("offline")
        || lower.contains("xrun")
        || lower.contains("fallback")
        || message.contains("警告")
        || message.contains("旁通")
        || message.contains("取消")
        || message.contains("离线")
        || message.contains("回退");
    let has_success_kw = lower.contains("saved")
        || lower.contains("exported")
        || lower.contains("imported")
        || lower.contains("frozen")
        || lower.contains("unfrozen")
        || lower.contains("reloaded")
        || lower.contains("captured")
        || lower.contains("complete")
        || message.contains("已保存")
        || message.contains("已导出")
        || message.contains("已导入")
        || message.contains("已完成")
        || message.contains("已冻结")
        || message.contains("已重载")
        || message.contains("已捕获");

    let severity = if is_error_flag || has_error_kw {
        if has_warn_kw && !has_error_kw && !is_error_flag {
            ToastSeverity::Warning
        } else {
            ToastSeverity::Error
        }
    } else if has_warn_kw {
        ToastSeverity::Warning
    } else if has_success_kw {
        ToastSeverity::Success
    } else {
        ToastSeverity::Info
    };

    (severity, category, category.title(severity))
}

#[derive(Clone, Copy, Debug)]
pub struct ToastCardLayout {
    pub id: u64,
    pub rect: Rect,
    pub accent_rect: Rect,
    pub dismiss_rect: Rect,
}

#[derive(Clone, Debug, Default)]
pub struct ToastStackLayout {
    pub bounds: Rect,
    pub cards: Vec<ToastCardLayout>,
}

pub fn layout_toast_stack(
    win: Rect,
    footer: Rect,
    queue: &ToastQueue,
    text: &mut TextEngine,
) -> ToastStackLayout {
    let visible = queue.visible();
    if visible.is_empty() || win.is_empty() {
        return ToastStackLayout::default();
    }

    let max_w = (win.width - 28.0).clamp(180.0, 400.0);
    let min_w = 220.0_f32.min(max_w);
    let gap = 6.0;
    let margin_r = 14.0;
    let mut y_bottom =
        (footer.y - 10.0).clamp(win.y + 44.0, (win.bottom() - 8.0).max(win.y + 44.0));
    let mut cards = Vec::with_capacity(visible.len());
    let mut bounds = Rect::ZERO;

    for entry in visible {
        let title_w = text.measure(&entry.title, &type_scale::LABEL_12).0;
        let msg_w = text.measure(&entry.message, &type_scale::SMALL_10_5).0;
        let count_pad = if entry.count > 1 { 34.0 } else { 0.0 };
        let w = (title_w.max(msg_w) + 64.0 + count_pad).clamp(min_w, max_w);
        let h = 44.0;
        let slide_y = (1.0 - entry.anim_t.clamp(0.0, 1.0)) * 10.0;
        let card_y = y_bottom - h + slide_y;
        if card_y < win.y + 8.0 && !cards.is_empty() {
            break;
        }
        let card_x = (win.right() - w - margin_r).max(win.x + 8.0);
        let rect = Rect::new(card_x, card_y.max(win.y + 8.0), w, h);
        let accent_rect = Rect::new(
            rect.x + 1.0,
            rect.y + 5.0,
            3.0,
            (rect.height - 10.0).max(4.0),
        );
        let dismiss_rect = Rect::new(rect.right() - 24.0, rect.y + 6.0, 18.0, 18.0);
        bounds = bounds.union(rect);
        cards.push(ToastCardLayout {
            id: entry.id,
            rect,
            accent_rect,
            dismiss_rect,
        });
        y_bottom = rect.y - gap;
    }

    ToastStackLayout { bounds, cards }
}

pub fn register_toast_stack_hits(layout: &ToastStackLayout, hits: &mut HitStack) {
    for card in &layout.cards {
        hits.add(
            HitRegion::new(
                ID_TOAST_STACK_CARD_BASE.child(card.id),
                card.rect,
                Sense::CLICK,
            )
            .layer(ZLayer::Toast),
        );
        hits.add(
            HitRegion::new(
                ID_TOAST_STACK_DISMISS_BASE.child(card.id),
                card.dismiss_rect,
                Sense::CLICK,
            )
            .layer(ZLayer::Toast)
            .cursor(CursorIcon::Pointer)
            .slop(SMALL_TARGET_SLOP),
        );
    }
}

pub fn paint_toast_stack(
    ctx: &mut PaintCtx<'_>,
    layout: &ToastStackLayout,
    queue: &ToastQueue,
    input: &InputState,
    opaque_over_glass: bool,
) {
    if layout.cards.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let visible = queue.visible();
    for card in &layout.cards {
        let Some(entry) = visible.iter().find(|e| e.id == card.id) else {
            continue;
        };
        let accent = entry.severity.accent(pal);
        let opts = FloatGlassOptions {
            radius: radius::CARD,
            border_color: Some(accent.with_alpha(0.72)),
            opaque_over_glass,
            reduce_transparency: ctx.reduce_transparency,
            ..FloatGlassOptions::default()
        };
        draw_float_glass(card.rect, opts, pal, ctx.craft, ctx.cmds);

        // Severity accent bar on left edge
        ctx.cmds.push(Command::Rect {
            rect: card.accent_rect,
            radius: 1.5,
            color: accent,
        });

        // Severity glyph badge
        let badge_r = Rect::new(card.rect.x + 11.0, card.rect.y + 8.0, 12.0, 12.0);
        match entry.severity {
            ToastSeverity::Success => {
                draw_icon(Icon::Check, badge_r, accent, ctx.cmds);
            }
            ToastSeverity::Error => {
                ctx.cmds.push(Command::Circle {
                    center: badge_r.center(),
                    radius: 4.0,
                    color: accent,
                });
            }
            ToastSeverity::Warning | ToastSeverity::Info => {
                ctx.cmds.push(Command::Circle {
                    center: badge_r.center(),
                    radius: 3.5,
                    color: accent,
                });
            }
        }

        // Title + optional deduplication count pill
        let count_label = (entry.count > 1).then(|| format!("×{}", entry.count));
        let count_w = count_label.as_deref().map_or(0.0, |lbl| {
            ctx.text.measure(lbl, &type_scale::MONO_10_5).0 + 12.0
        });
        let title_x = badge_r.right() + 6.0;
        let title_max_right = (card.dismiss_rect.x - 6.0 - count_w).max(title_x + 20.0);
        let title_r = Rect::new(title_x, card.rect.y + 5.0, title_max_right - title_x, 16.0);
        ctx.text.draw_label(
            &entry.title,
            &type_scale::LABEL_12,
            title_r,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );

        if let Some(lbl) = count_label {
            let pill_r = Rect::new(
                card.dismiss_rect.x - count_w - 4.0,
                card.rect.y + 6.0,
                count_w,
                14.0,
            );
            ctx.cmds.push(Command::RoundedRect {
                rect: pill_r,
                radii: [radius::CHIP; 4],
                fill: accent.with_alpha(0.18),
                border_width: 1.0,
                border_color: accent.with_alpha(0.45),
            });
            ctx.text.draw_label(
                &lbl,
                &type_scale::MONO_10_5,
                pill_r,
                TextAlign::Center,
                pal.ink,
                ctx.cmds,
            );
        }

        // Body message
        let msg_r = Rect::new(
            title_x,
            card.rect.y + 22.0,
            (card.rect.right() - title_x - 10.0).max(20.0),
            16.0,
        );
        ctx.text.draw_label(
            &entry.message,
            &type_scale::SMALL_10_5,
            msg_r,
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );

        // TTL decay hairline along bottom
        let frac = entry.ttl_fraction();
        if frac > 0.01 {
            let bar_w = ((card.rect.width - 12.0) * frac).max(2.0);
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(card.rect.x + 6.0, card.rect.bottom() - 2.5, bar_w, 1.5),
                radius: 0.75,
                color: accent.with_alpha(0.55),
            });
        }

        // Dismiss button
        let dismiss_id = ID_TOAST_STACK_DISMISS_BASE.child(card.id);
        let close_hov = input.hovered() == Some(dismiss_id);
        if close_hov {
            ctx.cmds.push(Command::RoundedRect {
                rect: card.dismiss_rect,
                radii: [radius::CHIP; 4],
                fill: pal.sheet_3,
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
        }
        let icon_r = Rect::new(
            card.dismiss_rect.center().x - 5.5,
            card.dismiss_rect.center().y - 5.5,
            11.0,
            11.0,
        );
        draw_icon(
            Icon::Close,
            icon_r,
            if close_hov { pal.ink } else { pal.muted },
            ctx.cmds,
        );
    }
}

pub fn layout_footer(rect: Rect, _is_comp: bool) -> FooterLayout {
    let h = (rect.height - 6.0).clamp(18.0, 22.0);
    let y = rect.center().y - h * 0.5;
    let engine_w = if rect.width >= 960.0 {
        236.0
    } else if rect.width >= 680.0 {
        184.0
    } else {
        100.0
    };
    let meter_width = if rect.width >= 1120.0 {
        64.0
    } else if rect.width >= 960.0 {
        36.0
    } else {
        0.0
    };
    let left_w = 172.0 + 10.0 + 5.0 * 22.0 + 18.0;

    let mut tree = LayoutTree::new();
    let left_n = tree.leaf(sty::basis(left_w)).expect("footer_left");
    let mid_n = tree.leaf(sty::grow()).expect("footer_mid");
    let right_n = tree
        .leaf(sty::basis(engine_w + meter_width))
        .expect("footer_right");
    let root = tree
        .node(
            sty::row().pad_xy(8.0, 0.0).gap(8.0),
            &[left_n, mid_n, right_n],
        )
        .expect("footer_root");
    let _ = tree.compute(root, rect);

    let left_r = tree.rect(left_n);
    let hint_rect = tree.rect(mid_n);
    let right_r = tree.rect(right_n);

    let view_seg = Rect::new(left_r.x, y, 172.0, h);
    let sw = (view_seg.width - 4.0) / 3.0;
    let view_rects = [
        Rect::new(view_seg.x + 2.0, view_seg.y + 1.5, sw, h - 3.0),
        Rect::new(view_seg.x + 2.0 + sw, view_seg.y + 1.5, sw, h - 3.0),
        Rect::new(view_seg.x + 2.0 + sw * 2.0, view_seg.y + 1.5, sw, h - 3.0),
    ];

    let mut x = view_seg.right() + 10.0;
    let btn_w = 22.0;
    let toggle_left = Rect::new(x, y, btn_w, h);
    x += btn_w + 2.0;
    let toggle_bottom = Rect::new(x, y, btn_w, h);
    x += btn_w + 2.0;
    let toggle_right = Rect::new(x, y, btn_w, h);
    x += btn_w + 6.0;
    let toggle_comp = Rect::new(x, y, btn_w, h);
    x += btn_w + 2.0;
    let toggle_layout_edit = Rect::new(x, y, btn_w, h);

    let engine_rect = Rect::new(
        right_r.right() - engine_w - meter_width,
        rect.y,
        engine_w,
        rect.height,
    );
    let master_meter = if meter_width > 0.0 {
        Rect::new(
            engine_rect.right() + 8.0,
            rect.center().y - 5.0,
            meter_width - 8.0,
            10.0,
        )
    } else {
        Rect::ZERO
    };
    let (cpu_badge, pdc_badge, rate_badge) = if rect.width >= 960.0 {
        let cpu_w = 60.0;
        let pdc_w = 88.0;
        let rate_w = 80.0;
        let ex = engine_rect.x;
        (
            Rect::new(ex, y, cpu_w, h),
            Rect::new(ex + cpu_w + 4.0, y, pdc_w, h),
            Rect::new(ex + cpu_w + 4.0 + pdc_w + 4.0, y, rate_w, h),
        )
    } else if rect.width >= 680.0 {
        let cpu_w = 48.0;
        let pdc_w = 62.0;
        let rate_w = 66.0;
        let ex = engine_rect.x;
        (
            Rect::new(ex, y, cpu_w, h),
            Rect::new(ex + cpu_w + 4.0, y, pdc_w, h),
            Rect::new(ex + cpu_w + 4.0 + pdc_w + 4.0, y, rate_w, h),
        )
    } else {
        (
            Rect::ZERO,
            Rect::ZERO,
            Rect::new(engine_rect.x, y, engine_w, h),
        )
    };

    FooterLayout {
        launcher_in_left_slot: false,
        view_seg,
        view_rects,
        toggle_left,
        toggle_bottom,
        toggle_right,
        toggle_comp,
        toggle_layout_edit,
        hint_rect,
        pass_badge: None,
        engine_rect,
        master_meter,
        cpu_badge,
        pdc_badge,
        rate_badge,
    }
}

pub fn register_footer_hits(layout: &FooterLayout, hits: &mut HitStack) {
    let add = |id: WidgetId, r: Rect, hits: &mut HitStack| {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    };
    let add_small = |id: WidgetId, r: Rect, hits: &mut HitStack| {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .slop(SMALL_TARGET_SLOP),
        );
    };
    add(ID_VIEW_ARRANGE, layout.view_rects[0], hits);
    add(ID_VIEW_MIX, layout.view_rects[1], hits);
    add(ID_VIEW_EDIT, layout.view_rects[2], hits);
    add_small(ID_TOGGLE_LEFT, layout.toggle_left, hits);
    add_small(ID_TOGGLE_BOTTOM, layout.toggle_bottom, hits);
    add_small(ID_TOGGLE_RIGHT, layout.toggle_right, hits);
    add_small(ID_TOGGLE_COMP, layout.toggle_comp, hits);
    add_small(ID_TOGGLE_LAYOUT_EDIT, layout.toggle_layout_edit, hits);
    add(ID_ENGINE_GEAR, layout.engine_rect, hits);
}

fn is_modifier_segment(seg: &str) -> bool {
    let s = seg.trim();
    if s.is_empty() {
        return false;
    }
    const KEYS: &[&str] = &[
        "Shift", "Alt", "Ctrl", "Cmd", "DblClick", "RClick", "Click", "Drag", "Enter", "Esc",
        "Scroll", "Arrow", "Space", "Del", "精调", "取消", "拖拽", "拖动", "双击", "单击", "右键",
        "滚轮", "释放",
    ];
    KEYS.iter().any(|k| s.contains(k))
}

fn is_mod_summary_segment(seg: &str) -> bool {
    let s = seg.trim();
    s.starts_with("Mod ")
        || s.starts_with("Mod:")
        || s.starts_with("调制")
        || (s.starts_with('[') && s.ends_with(']'))
}

/// Parses either a formatted hint string or an active-drag hint string into structured segments.
pub fn parse_hint_line(raw: &str) -> HintSegments {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return HintSegments::default();
    }

    let (target_path, rest) = if let Some((left, right)) = trimmed.split_once(" › ") {
        (left.trim().to_owned(), right.trim())
    } else {
        (String::new(), trimmed)
    };

    let parts: Vec<&str> = rest
        .split(" · ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return HintSegments {
            target_path,
            ..HintSegments::default()
        };
    }

    let mut control_name = String::new();
    let mut value_parts: Vec<String> = Vec::new();
    let mut is_modulated = false;
    let mut mod_parts: Vec<&str> = Vec::new();
    let mut in_modifiers = false;

    for (idx, part) in parts.iter().enumerate() {
        if in_modifiers || (idx > 0 && is_modifier_segment(part)) {
            in_modifiers = true;
            mod_parts.push(part);
            continue;
        }
        if idx == 0 {
            if let Some((ctrl, val)) = part.split_once("  ") {
                control_name = ctrl.trim().to_owned();
                let v = val.trim();
                if !v.is_empty() {
                    if is_mod_summary_segment(v) {
                        is_modulated = true;
                    }
                    value_parts.push(v.to_owned());
                }
            } else {
                control_name = (*part).to_owned();
            }
            continue;
        }
        if is_mod_summary_segment(part) {
            is_modulated = true;
        }
        value_parts.push((*part).to_owned());
    }

    HintSegments {
        target_path,
        control_name,
        value_mod: value_parts.join(" · "),
        is_modulated,
        modifiers: mod_parts.join(" · "),
    }
}

fn workspace_hint(vm: &StudioViewModel, ws: &Workspace) -> HintSegments {
    match ws.hover_hint.as_deref() {
        Some(raw) if !raw.trim().is_empty() => parse_hint_line(raw),
        _ if ws.bottom_open
            && ws.bottom_tab == purloom_ui_core::BottomTab::Clip
            && matches!(
                vm.view_mode,
                ViewMode::Arrange | ViewMode::Mix | ViewMode::Comp
            ) =>
        {
            let Some(clip) = vm.clip_edit_target() else {
                return HintSegments {
                    target_path: "片段".into(),
                    control_name: "请在编排区选择一个片段".into(),
                    ..Default::default()
                };
            };
            let (path, title) = vm.clip_path(clip);
            HintSegments {
                target_path: path.into(),
                control_name: title.into(),
                value_mod: format!(
                    "{} · {}",
                    vm.musical_position(clip.start_tick),
                    vm.timecode_between(clip.start_tick, clip.start_tick + clip.length_ticks)
                ),
                is_modulated: false,
                modifiers: if clip.kind == crate::ClipKindVm::Audio {
                    "单击波形定位 · Space 播放"
                } else {
                    "钢琴卷帘 · Space 播放"
                }
                .into(),
            }
        }
        _ => default_hint_for_vm(vm),
    }
}

pub(crate) const DEVICE_KNOB_HINT: &str = if cfg!(target_os = "macos") {
    "Cmd+单击输入 · 双击重置 · Shift 精调 · Alt 调制 · 右键菜单"
} else {
    "Ctrl+单击输入 · 双击重置 · Shift 精调 · Alt 调制 · 右键菜单"
};

/// Builds a fallback contextual hint from the current `StudioViewModel` selection/view state.
pub fn default_hint_for_vm(vm: &StudioViewModel) -> HintSegments {
    match vm.view_mode {
        ViewMode::Arrange => {
            if let Some(d) = vm.selected_device() {
                let tr_name = vm.selected_track().map_or("轨道", |t| t.name.as_str());
                if let Some(container) = &d.container {
                    return HintSegments {
                        target_path: format!("{tr_name} / {}", d.name),
                        control_name: format!("{} 层", container.layers.len()),
                        value_mod: String::new(),
                        is_modulated: false,
                        modifiers: if container.layers.iter().any(|l| l.gain_node_id.is_some()) {
                            "悬停旋钮查看层增益".to_owned()
                        } else {
                            "单击切换旁通".to_owned()
                        },
                    };
                }
                if let Some(p) = d.params.first() {
                    let mod_str = p
                        .mod_range
                        .map(|m| format!(" · 调制 {:+.0}%", m * 100.0))
                        .unwrap_or_default();
                    return HintSegments {
                        target_path: format!("{tr_name} / {}", d.name),
                        control_name: p.label.clone(),
                        value_mod: format!("{}{mod_str}", p.readout),
                        is_modulated: p.mod_range.is_some(),
                        modifiers: DEVICE_KNOB_HINT.to_owned(),
                    };
                }
                return HintSegments {
                    target_path: tr_name.to_owned(),
                    control_name: d.name.clone(),
                    value_mod: d.subtitle.clone(),
                    is_modulated: false,
                    modifiers: "Shift+单击预览 · Space 播放 · 1–4 切换视图".to_owned(),
                };
            }
            if let Some(t) = vm.selected_track() {
                return HintSegments {
                    target_path: "编排".to_owned(),
                    control_name: t.name.clone(),
                    value_mod: format!("{:.1} dB", t.gain_db),
                    is_modulated: false,
                    modifiers: "Space 播放 · Ctrl+滚轮缩放 · Alt+拖拽复制".to_owned(),
                };
            }
            HintSegments {
                target_path: "Purloom".to_owned(),
                control_name: "就绪".to_owned(),
                value_mod: format!("{:.2} BPM", vm.bpm),
                is_modulated: false,
                modifiers: "Space 播放 · 1–4 切换视图 · T 切换主题".to_owned(),
            }
        }
        ViewMode::Mix => {
            if let Some(t) = vm.selected_track() {
                return HintSegments {
                    target_path: format!("混音台 / {}", t.name),
                    control_name: "推子".to_owned(),
                    value_mod: format!("{:.1} dB · 峰值 {:.1}", t.gain_db, t.peak_db),
                    is_modulated: false,
                    modifiers: "Shift 精调 · 双击重置 · 右键菜单".to_owned(),
                };
            }
            HintSegments {
                target_path: "混音台".to_owned(),
                control_name: "控制台".to_owned(),
                value_mod: format!("M {:.1} LUFS", vm.master_lufs),
                is_modulated: false,
                modifiers: "Shift 精调 · 单击电平表清除过载".to_owned(),
            }
        }
        ViewMode::Edit => {
            let clip_name = vm.selected_clip().map_or("钢琴卷帘", |c| c.title.as_str());
            let sel_cnt = if vm.selected_note_ids.is_empty() {
                vm.midi_notes.iter().filter(|n| n.selected).count()
            } else {
                vm.selected_note_ids.len()
            };
            let lane_lbl = crate::piano_roll::lane_label(vm.expr_lane);
            let val = if sel_cnt > 0 {
                format!("已选 {sel_cnt} 音符 · {lane_lbl}")
            } else {
                format!("{} 音符 · {lane_lbl}", vm.midi_notes.len())
            };
            HintSegments {
                target_path: "钢琴卷帘".to_owned(),
                control_name: clip_name.to_owned(),
                value_mod: val,
                is_modulated: false,
                modifiers: crate::piano_roll::tool_hint(vm.edit_tool).to_owned(),
            }
        }
        ViewMode::Comp => {
            let tr_name = vm.selected_track().map_or("合成", |t| t.name.as_str());
            let used = vm
                .comp_takes
                .iter()
                .filter(|t| !t.active_ranges.is_empty())
                .count();
            HintSegments {
                target_path: format!("合成 / {tr_name}"),
                control_name: "录音分轨".to_owned(),
                value_mod: format!(
                    "{used} / {} 遍 · 交叉淡化 {:.0} ms",
                    vm.comp_takes.len(),
                    vm.comp_crossfade_ms
                ),
                is_modulated: false,
                modifiers: "拖拽选择 · 单击独奏 · Space 试听".to_owned(),
            }
        }
    }
}

fn parse_pdc_from_device_name(name: &str) -> Option<f32> {
    let idx = name.find("PDC ")?;
    let after = &name[idx + 4..];
    let end = after.find(" ms")?;
    after[..end].trim().parse::<f32>().ok()
}

fn parse_pdc_samples_from_subtitle(sub: &str) -> Option<u32> {
    let idx = sub.find("PDC ")?;
    let after = &sub[idx + 4..];
    let end = after.find(" smp")?;
    after[..end].trim().parse::<u32>().ok()
}

/// Extracts real-time DSP CPU %, total PDC latency (`ms`/`smp`), and sample rate / buffer size.
pub fn extract_engine_status(vm: &StudioViewModel) -> EngineStatusReadout {
    let output = vm.settings.output;
    let reportable = output.state == OutputStateVm::Running
        || (output.state == OutputStateVm::Muted && vm.audio_summary.active);
    let sample_rate = output.sample_rate.filter(|&rate| reportable && rate > 0);
    let buffer_size = output
        .buffer_frames
        .filter(|&frames| reportable && frames > 0);
    let live = sample_rate.zip(buffer_size);
    let active = live.is_some();
    let cpu_pct = (active && vm.cpu_pct.is_finite()).then(|| vm.cpu_pct.clamp(0.0, 999.0));
    let total_latency_ms =
        (active && vm.latency_ms.is_finite() && vm.latency_ms > 0.0).then_some(vm.latency_ms);

    let (pdc_ms, pdc_samples) = live.map_or((0.0, 0), |(rate, _)| {
        let device_pdc_sum = vm
            .devices
            .iter()
            .filter_map(|d| parse_pdc_samples_from_subtitle(&d.subtitle))
            .fold(0u32, u32::saturating_add);
        if let Some(ms) = parse_pdc_from_device_name(&vm.audio_summary.device_name)
            .filter(|ms| ms.is_finite() && *ms > 0.0)
        {
            let smp = ((ms * rate as f32) / 1000.0).round() as u32;
            (ms, smp.max(device_pdc_sum))
        } else {
            (device_pdc_sum as f32 * 1000.0 / rate as f32, device_pdc_sum)
        }
    });

    EngineStatusReadout {
        cpu_pct,
        total_latency_ms,
        pdc_ms,
        pdc_samples,
        sample_rate,
        buffer_size,
        active,
        driver: vm.audio_summary.driver.clone(),
        state: output.state,
    }
}

fn format_sample_rate_khz(sr: u32) -> String {
    format!("{}k", f64::from(sr) / 1000.0)
}

fn paint_hint_bar(ctx: &mut PaintCtx<'_>, hint_rect: Rect, segs: &HintSegments) {
    if hint_rect.width < 24.0 || hint_rect.height <= 0.0 {
        return;
    }
    let pal = ctx.palette;
    let path_style = &type_scale::SMALL_10_5;
    let ctrl_style = type_scale::LABEL_12.with_size(11.0);
    let val_style = &type_scale::MONO_10_5;
    let mod_style = &type_scale::CAPTION_10;

    let sep_chevron = " › ";
    let sep_dot = " · ";
    let sep_chev_w = if segs.target_path.is_empty() {
        0.0
    } else {
        ctx.text.measure(sep_chevron, path_style).0
    };
    let sep_dot_w = ctx.text.measure(sep_dot, path_style).0;

    let path_w = if segs.target_path.is_empty() {
        0.0
    } else {
        ctx.text.measure(&segs.target_path, path_style).0
    };
    let ctrl_w = if segs.control_name.is_empty() {
        0.0
    } else {
        ctx.text.measure(&segs.control_name, &ctrl_style).0
    };
    let val_w = if segs.value_mod.is_empty() {
        0.0
    } else {
        ctx.text.measure(&segs.value_mod, val_style).0 + 10.0
    };
    let mod_w = if segs.modifiers.is_empty() {
        0.0
    } else {
        ctx.text.measure(&segs.modifiers, mod_style).0
    };

    let avail = hint_rect.width;
    let val_gap = if !segs.control_name.is_empty() && !segs.value_mod.is_empty() {
        6.0
    } else {
        0.0
    };
    let mod_gap = if !segs.modifiers.is_empty()
        && (!segs.control_name.is_empty() || !segs.value_mod.is_empty())
    {
        sep_dot_w
    } else {
        0.0
    };

    let core_ctrl_val_w = ctrl_w + val_gap + val_w;
    let (draw_path_w, draw_ctrl_w, draw_val_w, draw_mod_w) =
        if path_w + sep_chev_w + core_ctrl_val_w + mod_gap + mod_w <= avail {
            (path_w, ctrl_w, val_w, mod_w)
        } else if path_w + sep_chev_w + core_ctrl_val_w <= avail {
            let rem_mod = avail - (path_w + sep_chev_w + core_ctrl_val_w + mod_gap);
            (
                path_w,
                ctrl_w,
                val_w,
                if rem_mod >= 48.0 { rem_mod } else { 0.0 },
            )
        } else if core_ctrl_val_w <= avail {
            let rem_path = avail - core_ctrl_val_w - sep_chev_w;
            if !segs.target_path.is_empty() && rem_path >= 36.0 {
                (rem_path, ctrl_w, val_w, 0.0)
            } else {
                (0.0, ctrl_w, val_w, 0.0)
            }
        } else {
            let val_share = if val_w > 0.0 {
                val_w.min(avail * 0.48)
            } else {
                0.0
            };
            let ctrl_share = (avail - val_share - val_gap).max(0.0);
            (0.0, ctrl_share, val_share, 0.0)
        };

    ctx.cmds.push(Command::PushClip(hint_rect));
    let mut x = hint_rect.x;

    if draw_path_w > 0.0 && !segs.target_path.is_empty() {
        let pr = Rect::new(x, hint_rect.y, draw_path_w, hint_rect.height);
        ctx.text.draw_label(
            &segs.target_path,
            path_style,
            pr,
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        x += draw_path_w;
        let sr = Rect::new(x, hint_rect.y, sep_chev_w, hint_rect.height);
        ctx.text.draw_label(
            sep_chevron,
            path_style,
            sr,
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        x += sep_chev_w;
    }

    if draw_ctrl_w > 0.0 && !segs.control_name.is_empty() {
        let cr = Rect::new(x, hint_rect.y, draw_ctrl_w, hint_rect.height);
        ctx.text.draw_label(
            &segs.control_name,
            &ctrl_style,
            cr,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        x += draw_ctrl_w;
    }

    if draw_val_w > 12.0 && !segs.value_mod.is_empty() {
        x += val_gap;
        let chip_h = 18.0;
        let chip_y = hint_rect.center().y - chip_h * 0.5;
        let chip_r = Rect::new(x, chip_y, draw_val_w, chip_h);
        ctx.cmds.push(Command::RoundedRect {
            rect: chip_r,
            radii: [radius::CHIP; 4],
            fill: if segs.is_modulated {
                pal.playhead.with_alpha(0.14)
            } else {
                pal.sheet_3
            },
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        let text_r = Rect::new(
            chip_r.x + 5.0,
            chip_r.y,
            (chip_r.width - 10.0).max(0.0),
            chip_r.height,
        );
        ctx.text.draw_label(
            &segs.value_mod,
            val_style,
            text_r,
            TextAlign::Center,
            if segs.is_modulated {
                pal.playhead
            } else {
                pal.ink
            },
            ctx.cmds,
        );
        x = chip_r.right();
    }

    let mut modifiers = segs.modifiers.as_str();
    if draw_mod_w > 0.0 && draw_mod_w < mod_w {
        let room = (hint_rect.right() - x - sep_dot_w).min(draw_mod_w);
        while ctx.text.measure(modifiers, mod_style).0 > room {
            let Some((head, _)) = modifiers.rsplit_once(" · ") else {
                modifiers = "";
                break;
            };
            modifiers = head;
        }
    }
    if draw_mod_w > 0.0 && !modifiers.is_empty() {
        let sr = Rect::new(x, hint_rect.y, sep_dot_w, hint_rect.height);
        ctx.text.draw_label(
            sep_dot,
            path_style,
            sr,
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        x += sep_dot_w;
        let mr = Rect::new(
            x,
            hint_rect.y,
            (hint_rect.right() - x).min(draw_mod_w).max(0.0),
            hint_rect.height,
        );
        ctx.text.draw_label(
            modifiers,
            mod_style,
            mr,
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }

    ctx.cmds.push(Command::PopClip);
}

fn paint_engine_badges(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &FooterLayout,
    vm: &StudioViewModel,
    input: &InputState,
    telemetry: Option<&mut Vec<Command>>,
) {
    let pal = ctx.palette;
    let status = extract_engine_status(vm);
    let eng_hovered = input.hovered() == Some(ID_ENGINE_GEAR);
    let eng_pressed = input.is_pressed(ID_ENGINE_GEAR);

    let well_fill = if eng_pressed {
        pal.sheet_3
    } else if eng_hovered {
        pal.raised
    } else {
        pal.well
    };

    if !layout.cpu_badge.is_empty() && !layout.pdc_badge.is_empty() {
        let strip_r = Rect::new(
            layout.engine_rect.x,
            layout.cpu_badge.y,
            layout.engine_rect.width,
            layout.cpu_badge.height,
        );
        draw_well(strip_r, radius::CONTROL, Some(well_fill), pal, ctx.cmds);

        let div1_x = (layout.cpu_badge.right() + layout.pdc_badge.x) * 0.5;
        let div2_x = (layout.pdc_badge.right() + layout.rate_badge.x) * 0.5;
        for dx in [div1_x, div2_x] {
            ctx.cmds.push(Command::Line {
                from: Point::new(dx, strip_r.y + 4.0),
                to: Point::new(dx, strip_r.bottom() - 4.0),
                width: 1.0,
                color: pal.line.with_alpha(0.65),
            });
        }

        // 1. DSP CPU %
        let cpu_color = match status.cpu_pct {
            Some(pct) if pct >= 85.0 => pal.record,
            Some(pct) if pct >= 60.0 => pal.playhead,
            Some(_) if status.state == OutputStateVm::Running => pal.run,
            _ => pal.muted,
        };
        let live = telemetry.unwrap_or(&mut *ctx.cmds);
        live.push(Command::Circle {
            center: Point::new(layout.cpu_badge.x + 8.0, layout.cpu_badge.center().y),
            radius: 2.5,
            color: cpu_color,
        });
        let cpu_txt = status.cpu_text();
        ctx.text.draw_label(
            &cpu_txt,
            &type_scale::MONO_10_5,
            Rect::new(
                layout.cpu_badge.x + 13.0,
                layout.cpu_badge.y,
                (layout.cpu_badge.width - 17.0).max(0.0),
                layout.cpu_badge.height,
            ),
            TextAlign::End,
            if eng_hovered { pal.ink } else { pal.sub },
            live,
        );

        // 2. Total PDC latency (ms / smp)
        let pdc_txt = if status.pdc_samples > 0 {
            if layout.pdc_badge.width >= 88.0 {
                format!("PDC {:.1}ms·{}s", status.pdc_ms, status.pdc_samples)
            } else {
                format!("PDC {:.1}ms", status.pdc_ms)
            }
        } else if let Some(ms) = status.total_latency_ms {
            format!("LAT {ms:.1}ms")
        } else {
            "延迟 —".to_owned()
        };
        let pdc_color = if status.pdc_samples > 0 {
            pal.playhead
        } else if eng_hovered {
            pal.ink
        } else {
            pal.sub
        };
        ctx.text.draw_label(
            &pdc_txt,
            &type_scale::MONO_10_5,
            layout.pdc_badge.inflate_xy(-4.0, 0.0),
            TextAlign::Center,
            pdc_color,
            ctx.cmds,
        );

        // 3. Audio SampleRate / Buffer + Gear icon
        let gear = Rect::new(
            layout.rate_badge.x + 5.0,
            layout.rate_badge.center().y - 5.5,
            11.0,
            11.0,
        );
        draw_icon(
            Icon::Gear,
            gear,
            if eng_hovered { pal.ink } else { pal.muted },
            ctx.cmds,
        );
        let rate_txt = status.rate_text(layout.rate_badge.width < 88.0);
        ctx.text.draw_label(
            &rate_txt,
            &type_scale::MONO_10_5,
            Rect::new(
                gear.right() + 3.0,
                layout.rate_badge.y,
                (layout.rate_badge.right() - gear.right() - 7.0).max(0.0),
                layout.rate_badge.height,
            ),
            TextAlign::End,
            if eng_hovered { pal.ink } else { pal.sub },
            ctx.cmds,
        );
    } else {
        let strip_r = layout.rate_badge;
        draw_well(strip_r, radius::CONTROL, Some(well_fill), pal, ctx.cmds);
        let gear = Rect::new(
            layout.engine_rect.x + 5.0,
            rect.center().y - 6.0,
            12.0,
            12.0,
        );
        draw_icon(
            Icon::Gear,
            gear,
            if eng_hovered { pal.ink } else { pal.muted },
            ctx.cmds,
        );
        let eng_text = if status.active {
            format!("{}  {}", status.cpu_text(), status.latency_text())
        } else if status.sample_rate.is_some() || status.buffer_size.is_some() {
            status.rate_text(true)
        } else {
            status.status_label().to_owned()
        };
        let eng_r = Rect::new(
            gear.right() + 5.0,
            rect.y,
            (layout.engine_rect.right() - gear.right() - 7.0).max(0.0),
            rect.height,
        );
        ctx.text.draw_label(
            &eng_text,
            &type_scale::MONO_10_5,
            eng_r,
            TextAlign::End,
            if eng_hovered { pal.ink } else { pal.muted },
            telemetry.unwrap_or(&mut *ctx.cmds),
        );
    }
}

fn paint_master_meter(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    vm: &StudioViewModel,
    mut telemetry: Option<&mut Vec<Command>>,
) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let channels = [
        (vm.master_peak_hold_l, vm.master_clip_l),
        (vm.master_peak_hold_r, vm.master_clip_r),
    ];
    for (row, (peak, clipped)) in channels.into_iter().enumerate() {
        let y = rect.y + row as f32 * 6.0;
        let track = Rect::new(rect.x, y, rect.width - 5.0, 4.0);
        ctx.cmds.push(Command::Rect {
            rect: track,
            radius: 1.0,
            color: pal.line,
        });
        let width = track.width * peak.clamp(0.0, 1.0);
        let live = telemetry.as_deref_mut().unwrap_or(&mut *ctx.cmds);
        if width >= 0.5 {
            live.push(Command::Rect {
                rect: Rect::new(track.x, y, width, track.height),
                radius: 1.0,
                color: if clipped {
                    pal.record
                } else if peak > 0.92 {
                    pal.playhead
                } else {
                    pal.run
                },
            });
        }
        live.push(Command::Rect {
            rect: Rect::new(rect.right() - 3.0, y, 3.0, track.height),
            radius: 0.75,
            color: if clipped {
                pal.record
            } else {
                pal.line_strong.with_alpha(0.5)
            },
        });
    }
}

pub fn paint_footer(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &FooterLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    paint_footer_layers(ctx, rect, layout, vm, ws, input, None);
}

pub(crate) fn paint_footer_layers(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &FooterLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
    mut telemetry: Option<&mut Vec<Command>>,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::Rect {
        rect,
        radius: 0.0,
        color: pal.footer_bg,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x, rect.y + 0.5),
        to: Point::new(rect.right(), rect.y + 0.5),
        width: 1.0,
        color: pal.line,
    });

    // Segmented view switcher (D21 standard DAW terms): 编排 | 混音台 | 编辑
    let items = [
        SegmentItem::text("编排"),
        SegmentItem::text("混音台"),
        SegmentItem::text("编辑"),
    ];
    let active_idx = match vm.view_mode {
        ViewMode::Arrange => 0,
        ViewMode::Mix => 1,
        ViewMode::Edit | ViewMode::Comp => 2,
    };
    let hovered = [ID_VIEW_ARRANGE, ID_VIEW_MIX, ID_VIEW_EDIT]
        .iter()
        .position(|&id| input.hovered() == Some(id));
    let pressed = [ID_VIEW_ARRANGE, ID_VIEW_MIX, ID_VIEW_EDIT]
        .iter()
        .position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        layout.view_seg,
        &items,
        active_idx,
        hovered,
        pressed,
        false,
    );

    // Subtle divider
    let div_x = layout.view_seg.right() + 7.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(div_x, rect.y + 7.0),
        to: Point::new(div_x, rect.bottom() - 7.0),
        width: 1.0,
        color: pal.line,
    });

    // Panel dock toggles
    draw_pill_button(
        ctx,
        layout.toggle_left,
        None,
        Some(Icon::PanelLeft),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_LEFT, input)
            .active(ws.left_open && !layout.launcher_in_left_slot),
    );
    draw_pill_button(
        ctx,
        layout.toggle_bottom,
        None,
        Some(Icon::PanelBottom),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_BOTTOM, input).active(ws.bottom_open),
    );
    draw_pill_button(
        ctx,
        layout.toggle_right,
        None,
        Some(Icon::PanelRight),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_RIGHT, input).active(ws.right_open),
    );
    draw_pill_button(
        ctx,
        layout.toggle_comp,
        None,
        Some(Icon::Automation),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_COMP, input).active(vm.view_mode == ViewMode::Comp),
    );
    draw_pill_button(
        ctx,
        layout.toggle_layout_edit,
        None,
        Some(Icon::LayoutEdit),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_LAYOUT_EDIT, input).active(ws.layout_edit_mode),
    );

    // Center segmented contextual hint
    let segs = workspace_hint(vm, ws);
    paint_hint_bar(ctx, layout.hint_rect, &segs);

    // Right: real-time Audio Engine status badges (CPU %, PDC ms/smp, SampleRate / Buffer)
    paint_master_meter(ctx, layout.master_meter, vm, telemetry.as_deref_mut());
    paint_engine_badges(ctx, rect, layout, vm, input, telemetry);
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_ui_core::{ThemeCraft, ThemeId};

    #[test]
    fn clip_dock_status_describes_the_selected_clip_and_leaves_device_hints_on_the_device_tab() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.view_mode = ViewMode::Arrange;
        vm.selected_clip_id = vm.clips[0].id;
        vm.selected_clip_ids = vec![vm.selected_clip_id];
        vm.selected_track_id = vm.clips[0].track_id;
        vm.clips[0].title = "Drum take A".into();
        vm.clips[0].start_tick = 3840.;
        vm.clips[0].length_ticks = 960.;
        vm.bpm = 120.;
        let mut ws = Workspace {
            bottom_open: true,
            bottom_tab: purloom_ui_core::BottomTab::Clip,
            ..Default::default()
        };
        let fallback = default_hint_for_vm(&vm);
        let active = workspace_hint(&vm, &ws);
        assert_eq!(active.control_name, "Drum take A");
        assert!(
            active.value_mod.contains("2.1.1") && active.value_mod.contains("00:00.500"),
            "{active:?}"
        );
        ws.hover_hint = Some("片段 › 增益 · +4 dB".into());
        assert_eq!(workspace_hint(&vm, &ws).control_name, "增益");
        ws.hover_hint = None;
        ws.bottom_open = false;
        assert_eq!(workspace_hint(&vm, &ws), fallback);
        ws.bottom_open = true;
        ws.bottom_tab = purloom_ui_core::BottomTab::Devices;
        assert_eq!(workspace_hint(&vm, &ws), fallback);
    }

    #[test]
    fn hint_parser_separates_target_control_value_mod_and_modifiers() {
        let segs = parse_hint_line(
            "Keys / Ladder 24 › Cutoff · 2.40 kHz · Mod +25% · Shift Fine · Alt Mod · DblClick Type/Reset",
        );
        assert_eq!(segs.target_path, "Keys / Ladder 24");
        assert_eq!(segs.control_name, "Cutoff");
        assert_eq!(segs.value_mod, "2.40 kHz · Mod +25%");
        assert!(segs.is_modulated);
        assert_eq!(segs.modifiers, "Shift Fine · Alt Mod · DblClick Type/Reset");

        let drag_segs = parse_hint_line("Ladder 24 › Cutoff  2.40 kHz · Shift 精调 / Esc 取消");
        assert_eq!(drag_segs.target_path, "Ladder 24");
        assert_eq!(drag_segs.control_name, "Cutoff");
        assert_eq!(drag_segs.value_mod, "2.40 kHz");
        assert!(!drag_segs.is_modulated);
        assert_eq!(drag_segs.modifiers, "Shift 精调 / Esc 取消");
    }

    #[test]
    fn footer_layout_keeps_hint_and_engine_badges_disjoint_across_widths_and_themes() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.cpu_pct = 18.4;
        vm.latency_ms = 8.0;
        vm.audio_summary.sample_rate = 48_000;
        vm.audio_summary.buffer_size = 256;
        vm.audio_summary.device_name = "Default Output · PDC 2.7 ms".to_owned();
        vm.audio_summary.active = true;
        vm.settings.output = crate::dialogs_settings::CurrentOutputVm {
            state: OutputStateVm::Running,
            sample_rate: Some(48_000),
            buffer_frames: Some(256),
        };

        let ws = Workspace {
            hover_hint: Some(
                "Keys / Ladder 24 › Cutoff · 2.40 kHz · Mod +20% · Shift Fine · Alt Mod · DblClick Type/Reset"
                    .to_owned(),
            ),
            ..Workspace::default()
        };
        let input = InputState::new();
        let mut text = TextEngine::bundled_only();

        for width in [600.0_f32, 860.0, 1280.0, 1440.0, 1920.0] {
            for is_comp in [false, true] {
                let rect = Rect::new(0.0, 868.0, width, FOOTER_H);
                let layout = layout_footer(rect, is_comp);
                assert!(layout.toggle_layout_edit.right() < layout.hint_rect.x);
                if let Some(pb) = layout.pass_badge {
                    assert!(layout.hint_rect.right() <= pb.x + 0.01);
                    assert!(pb.right() <= layout.engine_rect.x + 0.01);
                } else {
                    assert!(layout.hint_rect.right() <= layout.engine_rect.x + 0.01);
                }
                assert!(layout.engine_rect.right() <= rect.right());
                if !layout.cpu_badge.is_empty() {
                    assert!(layout.cpu_badge.right() < layout.pdc_badge.x);
                    assert!(layout.pdc_badge.right() < layout.rate_badge.x);
                    assert!(layout.rate_badge.right() <= layout.engine_rect.right());
                }
            }
        }

        let rect = Rect::new(0.0, 868.0, 1440.0, FOOTER_H);
        let layout = layout_footer(rect, false);
        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            paint_footer(&mut ctx, rect, &layout, &vm, &ws, &input);
            assert!(!cmds.is_empty(), "footer must emit commands for {theme:?}");
        }
    }

    #[test]
    fn n3y_footer_ignores_offline_stale_engine_numbers_in_both_layouts() {
        use crate::dialogs_settings::{CurrentOutputVm, OutputStateVm};

        let frame = |vm: &StudioViewModel, width| {
            let rect = Rect::new(0., 0., width, FOOTER_H);
            let layout = layout_footer(rect, false);
            let theme = ThemeId::Day;
            let craft = ThemeCraft::for_theme(theme);
            let mut text = TextEngine::bundled_only();
            let mut commands = Vec::new();
            let mut telemetry = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut commands);
            paint_engine_badges(
                &mut ctx,
                rect,
                &layout,
                vm,
                &InputState::new(),
                Some(&mut telemetry),
            );
            (
                purloom_gfx::hash_commands(&commands),
                purloom_gfx::hash_commands(&telemetry),
            )
        };
        for width in [620., 960., 1440.] {
            let mut vm = StudioViewModel::empty(None);
            for state in [
                OutputStateVm::Offline,
                OutputStateVm::Starting,
                OutputStateVm::Rebuilding,
                OutputStateVm::Failed,
                OutputStateVm::Running,
            ] {
                vm.settings.output = CurrentOutputVm {
                    state,
                    sample_rate: None,
                    buffer_frames: None,
                };
                let mut stale = vm.clone();
                stale.audio_summary.sample_rate = 192_000;
                stale.audio_summary.buffer_size = 384;
                stale.audio_summary.device_name = "Native output · PDC 9.5 ms".into();
                stale.audio_summary.active = true;
                stale.buffer_frames = Some(384);
                stale.latency_ms = 11.5;
                stale.cpu_pct = 83.;
                assert_eq!(
                    frame(&vm, width),
                    frame(&stale, width),
                    "{state:?} at {width}"
                );
            }
            let missing = frame(&vm, width);
            vm.settings.output.sample_rate = Some(44_100);
            vm.settings.output.buffer_frames = Some(192);
            vm.audio_summary.active = true;
            vm.latency_ms = 7.25;
            vm.cpu_pct = 21.;
            assert_ne!(frame(&vm, width), missing, "live parameters at {width}");
        }
    }

    #[test]
    fn engine_status_extracts_pdc_samples_and_ms() {
        let mut vm = StudioViewModel::empty(Some("Engine Test"));
        vm.audio_summary.sample_rate = 48_000;
        vm.audio_summary.buffer_size = 128;
        vm.audio_summary.device_name = "Default Output · PDC 4.0 ms".to_owned();
        vm.cpu_pct = 24.5;
        vm.latency_ms = 6.7;

        vm.settings.output = crate::dialogs_settings::CurrentOutputVm {
            state: OutputStateVm::Running,
            sample_rate: Some(48_000),
            buffer_frames: Some(128),
        };
        let st = extract_engine_status(&vm);
        assert_eq!(st.sample_rate, Some(48_000));
        assert_eq!(st.buffer_size, Some(128));
        assert!((st.pdc_ms - 4.0).abs() < 0.01);
        assert_eq!(st.pdc_samples, 192);
    }

    #[test]
    fn toast_queue_deduplicates_decays_ttl_and_paints_on_zlayer_toast() {
        let mut queue = ToastQueue::new();
        let id1 = queue.push_classified("Export failed: disk full", true);
        let id2 = queue.push_classified("Export failed: disk full", true);
        assert_eq!(id1, id2, "identical error notices must deduplicate");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.latest().unwrap().count, 2);
        assert_eq!(queue.latest().unwrap().severity, ToastSeverity::Error);
        assert_eq!(queue.latest().unwrap().category, ToastCategory::SaveExport);

        let _id3 = queue.push_classified("CLAP plugin crashed and bypassed", true);
        let _id4 = queue.push_classified("Captured 12 MIDI notes", false);
        let _id5 = queue.push_classified("Track freeze 65%", false);
        assert_eq!(queue.visible().len(), 3);

        let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let footer_r = Rect::new(0.0, 868.0, 1440.0, FOOTER_H);
        let mut text = TextEngine::bundled_only();
        let stack_l = layout_toast_stack(win, footer_r, &queue, &mut text);
        assert_eq!(stack_l.cards.len(), 3);
        for c in &stack_l.cards {
            assert!(c.rect.bottom() <= footer_r.y);
            assert!(c.rect.right() <= win.right());
        }

        let mut hits = HitStack::new();
        hits.begin_frame();
        register_toast_stack_hits(&stack_l, &mut hits);
        let first_dismiss = ID_TOAST_STACK_DISMISS_BASE.child(stack_l.cards[0].id);
        let reg = hits.get(first_dismiss).expect("toast dismiss hit");
        assert_eq!(reg.layer, ZLayer::Toast);

        let input = InputState::new();
        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            paint_toast_stack(&mut ctx, &stack_l, &queue, &input, false);
            assert!(!cmds.is_empty());
        }

        assert!(queue.dismiss(stack_l.cards[0].id));
        // Advance beyond Info/Success TTL (3.0s) in bounded 0.25s frames so non-errors expire while Error remains
        let mut active = true;
        for _ in 0..16 {
            active = queue.tick(0.25, false);
        }
        assert!(active);
        assert!(queue
            .visible()
            .iter()
            .all(|e| e.severity == ToastSeverity::Error));
        for _ in 0..20 {
            active = queue.tick(0.25, false);
        }
        assert!(!active);
        assert!(queue.is_empty());
    }
}
