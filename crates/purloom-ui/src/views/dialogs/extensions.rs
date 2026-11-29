use purloom_gfx::{Command, Rect};

use crate::layout::{inset, row, split_left, split_right, split_top, tidy, Size};
use crate::theme::{
    CONTROL_COMPACT, CONTROL_STANDARD, SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_11, TEXT_12,
    TEXT_13,
};
use crate::{ActionRef, Align, Badge, BadgeKind, ButtonKind, Material, Scroll, Ui, WidgetId};

const EXT_SUBTAB: u64 = 100;
const EXT_LOAD_LOCAL: u64 = 101;
const EXT_RELOAD_ALL: u64 = 102;
const EXT_LIST: u64 = 103;
const EXT_ROW_BASE: u64 = 1000;
const EXT_CARD_HEIGHT: f32 = 104.0;

/// 3-tier UI extension permission model (R2-F06, distinct from VST3/CLAP audio plugins).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExtensionTier {
    /// Declarative themes, footer mini-widgets, read-only meters/scopes (zero mutation, zero I/O).
    Tier1ReadTelemetryAndTheme,
    /// Custom panels, context menus, ActionRegistry commands (project edits commit as 1 undo step).
    Tier2CommandAndPanel,
    /// Local files / network / IPC bridges gated by explicit per-capability user consent.
    Tier3WorkspaceAndExternalBridge,
}

impl ExtensionTier {
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Tier1ReadTelemetryAndTheme => "Tier 1 · Read & Theme",
            Self::Tier2CommandAndPanel => "Tier 2 · Cmd & Panel",
            Self::Tier3WorkspaceAndExternalBridge => "Tier 3 · External",
        }
    }

    pub const fn badge_kind(self) -> BadgeKind {
        match self {
            Self::Tier1ReadTelemetryAndTheme => BadgeKind::Info,
            Self::Tier2CommandAndPanel => BadgeKind::Selection,
            Self::Tier3WorkspaceAndExternalBridge => BadgeKind::Warning,
        }
    }
}

/// 7-phase sandbox lifecycle projection for an installed UI extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExtensionStatus {
    Active,
    Disabled,
    Retiring,
    Error,
}

impl ExtensionStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Disabled => "Disabled",
            Self::Retiring => "Retiring",
            Self::Error => "Error",
        }
    }

    pub const fn badge_kind(self) -> BadgeKind {
        match self {
            Self::Active => BadgeKind::Run,
            Self::Disabled => BadgeKind::Neutral,
            Self::Retiring => BadgeKind::Queued,
            Self::Error => BadgeKind::Danger,
        }
    }
}

/// Explicit UI contributions declared in an extension manifest (Addendum §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExtensionContribution {
    Theme,
    FooterWidget,
    Panel,
    ContextMenu,
    Command,
    ExternalBridge,
}

impl ExtensionContribution {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Theme => "Theme",
            Self::FooterWidget => "Footer Widget",
            Self::Panel => "Panel",
            Self::ContextMenu => "Context Menu",
            Self::Command => "Command",
            Self::ExternalBridge => "External Bridge",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExtensionsSubTab {
    #[default]
    Installed,
    Discover,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCardView<'a> {
    pub id: ActionRef,
    pub name: &'a str,
    pub version: &'a str,
    pub author: &'a str,
    pub summary: &'a str,
    pub tier: ExtensionTier,
    pub status: ExtensionStatus,
    pub contributions: &'a [ExtensionContribution],
    pub local_source: bool,
    pub auto_reload: bool,
    pub signed: bool,
    pub consent_granted: bool,
    pub error_note: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtensionsSettingsView<'a> {
    pub installed: &'a [ExtensionCardView<'a>],
    pub sandbox_ready: bool,
    pub discover_available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtensionsPanelState {
    pub sub_tab: ExtensionsSubTab,
    pub scroll: Scroll,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionsAction {
    SelectSubTab(ExtensionsSubTab),
    LoadLocalFolder,
    ReloadAll,
    ToggleEnabled { id: ActionRef, enabled: bool },
    ToggleAutoReload { id: ActionRef, enabled: bool },
    Reload { id: ActionRef },
    SetTier3Consent { id: ActionRef, granted: bool },
    Remove { id: ActionRef },
}

impl Ui {
    /// Renders the 3-tier sandboxed UI Extension Manager view inside Preferences or a standalone modal.
    pub fn extensions_manager(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &ExtensionsSettingsView,
        state: &mut ExtensionsPanelState,
    ) -> Option<ExtensionsAction> {
        let area = tidy(area);
        if area.width <= 0.0 || area.height <= 0.0 {
            return None;
        }
        let p = self.theme().palette;
        let mut action = None;

        let (toolbar, rest) = split_top(area, CONTROL_STANDARD + SPACE_2);
        let bar = Rect::new(toolbar.x, toolbar.y, toolbar.width, CONTROL_STANDARD);
        let sub_w = 188.0_f32.min(bar.width);
        let (sub_rect, right) = split_left(bar, sub_w);
        let selected_sub = match state.sub_tab {
            ExtensionsSubTab::Installed => 0,
            ExtensionsSubTab::Discover => 1,
        };
        if let Some(choice) = self.segmented(
            id.child(EXT_SUBTAB),
            sub_rect,
            &["Installed", "Discover"],
            selected_sub,
        ) {
            let next = if choice == 0 {
                ExtensionsSubTab::Installed
            } else {
                ExtensionsSubTab::Discover
            };
            state.sub_tab = next;
            action = Some(ExtensionsAction::SelectSubTab(next));
        }

        if right.width >= 210.0 {
            let (btns, _) = split_right(right, 232.0_f32.min(right.width));
            let cells = row(btns, &[Size::Fixed(132.0), Size::Fixed(92.0)], SPACE_2);
            if self
                .action_button(
                    id.child(EXT_LOAD_LOCAL),
                    cells[0],
                    "Load Local\u{2026}",
                    ButtonKind::Plain,
                    true,
                )
                .clicked
            {
                action = Some(ExtensionsAction::LoadLocalFolder);
            }
            if self
                .action_button(
                    id.child(EXT_RELOAD_ALL),
                    cells[1],
                    "Reload All",
                    ButtonKind::Plain,
                    !view.installed.is_empty(),
                )
                .clicked
            {
                action = Some(ExtensionsAction::ReloadAll);
            }
        }

        // Sandbox invariant notice banner (honest status, never faked)
        let banner_h = 44.0;
        let (banner, body) = split_top(rest, banner_h + SPACE_2);
        let banner_box = Rect::new(banner.x, banner.y, banner.width, banner_h);
        self.panel(banner_box, Material::Recessed);
        let banner_text = if view.sandbox_ready {
            "UI extensions run in a 3-tier sandbox separate from VST3/CLAP audio plugins. Edits commit as 1 undo step; disabling immediately removes contributed UI."
        } else {
            "UI extension sandbox runtime is not loaded yet. Manifests and permission tiers shown below reflect host state only; no extension code is executed."
        };
        self.paragraph(
            inset(banner_box, SPACE_2, SPACE_1),
            banner_text,
            TEXT_11,
            p.text_secondary,
        );

        if state.sub_tab == ExtensionsSubTab::Discover {
            let notice = if view.discover_available {
                "Extension directory ready."
            } else {
                "Discover catalog is not available offline. Use Load Local to test a local extension folder."
            };
            self.panel(body, Material::Base);
            self.label(
                inset(body, SPACE_3, SPACE_3),
                notice,
                TEXT_12,
                p.text_muted,
                Align::Center,
            );
            return action;
        }

        if view.installed.is_empty() {
            self.panel(body, Material::Base);
            self.label(
                inset(body, SPACE_3, SPACE_3),
                "No UI extensions installed. Load a local folder or install a declarative theme manifest.",
                TEXT_12,
                p.text_muted,
                Align::Center,
            );
            return action;
        }

        let installed = view.installed;
        self.virtual_list(
            id.child(EXT_LIST),
            body,
            EXT_CARD_HEIGHT,
            installed.len(),
            &mut state.scroll,
            |ui, index, row_rect| {
                let ext = &installed[index];
                if let Some(ev) =
                    ui.extension_card(id.child(EXT_ROW_BASE + index as u64 * 16), row_rect, ext)
                {
                    action = Some(ev);
                }
            },
        );

        action
    }

    fn extension_card(
        &mut self,
        id: WidgetId,
        rect: Rect,
        ext: &ExtensionCardView,
    ) -> Option<ExtensionsAction> {
        let card = inset(rect, 0.0, SPACE_1);
        self.panel(card, Material::Base);
        let inner = inset(card, SPACE_3, SPACE_2);
        let p = self.theme().palette;
        let mut action = None;

        let (top, rest) = split_top(inner, CONTROL_COMPACT);
        let (controls, left) = split_right(top, 232.0_f32.min(top.width * 0.55));
        let title = format!("{}  v{}  \u{00B7}  {}", ext.name, ext.version, ext.author);
        self.label(left, &title, TEXT_13.medium(), p.text_primary, Align::Start);

        let ctrl_cells = row(
            controls,
            &[Size::Fixed(72.0), Size::Fixed(64.0), Size::Fill(1.0)],
            SPACE_1,
        );
        self.badge(
            None,
            ctrl_cells[0],
            &Badge {
                label: ext.status.label(),
                kind: ext.status.badge_kind(),
            },
        );
        let enabled = ext.status == ExtensionStatus::Active;
        if self
            .toggle(
                id.child(1),
                ctrl_cells[1],
                if enabled { "On" } else { "Off" },
                enabled,
            )
            .clicked
        {
            action = Some(ExtensionsAction::ToggleEnabled {
                id: ext.id.clone(),
                enabled: !enabled,
            });
        }
        if self
            .action_button(
                id.child(2),
                ctrl_cells[2],
                "Remove",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            action = Some(ExtensionsAction::Remove { id: ext.id.clone() });
        }

        let (mid, bottom) = split_top(rest, 22.0);
        if let Some(err) = ext.error_note {
            self.label(mid, err, TEXT_11, p.state_rec, Align::Start);
        } else {
            self.label(mid, ext.summary, TEXT_11, p.text_secondary, Align::Start);
        }

        let (right_actions, chips_area) = split_right(bottom, 260.0_f32.min(bottom.width * 0.55));
        let mut x = chips_area.x;
        let chip_h = 20.0_f32.min(chips_area.height);
        let chip_y = chips_area.y + (chips_area.height - chip_h) * 0.5;
        let tier_w = 136.0_f32.min(chips_area.width);
        self.badge(
            None,
            Rect::new(x, chip_y, tier_w, chip_h),
            &Badge {
                label: ext.tier.short_label(),
                kind: ext.tier.badge_kind(),
            },
        );
        x += tier_w + SPACE_1;
        if ext.signed {
            let w = 52.0;
            if x + w <= chips_area.right() {
                self.badge(
                    None,
                    Rect::new(x, chip_y, w, chip_h),
                    &Badge {
                        label: "Signed",
                        kind: BadgeKind::Run,
                    },
                );
                x += w + SPACE_1;
            }
        }
        for contrib in ext.contributions {
            let label = contrib.label();
            let w = (self.text().layout(label, TEXT_10.medium(), None).width() + 12.0).max(46.0);
            if x + w > chips_area.right() {
                break;
            }
            self.badge(
                None,
                Rect::new(x, chip_y, w, chip_h),
                &Badge {
                    label,
                    kind: BadgeKind::Neutral,
                },
            );
            x += w + SPACE_1;
        }

        let mut rx = right_actions.right();
        if ext.local_source {
            let reload_w = 60.0;
            rx -= reload_w;
            if rx >= right_actions.x
                && self
                    .action_button(
                        id.child(3),
                        Rect::new(rx, right_actions.y, reload_w, chip_h + 4.0),
                        "Reload",
                        ButtonKind::Plain,
                        true,
                    )
                    .clicked
            {
                action = Some(ExtensionsAction::Reload { id: ext.id.clone() });
            }
            let auto_w = 96.0;
            rx -= auto_w + SPACE_1;
            if rx >= right_actions.x
                && self
                    .checkbox(
                        id.child(4),
                        Rect::new(rx, right_actions.y, auto_w, chip_h + 4.0),
                        "Auto-reload",
                        ext.auto_reload,
                    )
                    .clicked
            {
                action = Some(ExtensionsAction::ToggleAutoReload {
                    id: ext.id.clone(),
                    enabled: !ext.auto_reload,
                });
            }
        }
        if ext.tier == ExtensionTier::Tier3WorkspaceAndExternalBridge {
            let consent_w = 96.0;
            rx -= consent_w + SPACE_1;
            if rx >= right_actions.x
                && self
                    .toggle(
                        id.child(5),
                        Rect::new(rx, right_actions.y, consent_w, chip_h + 4.0),
                        if ext.consent_granted {
                            "Consent: On"
                        } else {
                            "Grant Access"
                        },
                        ext.consent_granted,
                    )
                    .clicked
            {
                action = Some(ExtensionsAction::SetTier3Consent {
                    id: ext.id.clone(),
                    granted: !ext.consent_granted,
                });
            }
        }

        self.scene().push(Command::Rect {
            rect: Rect::new(
                card.x + SPACE_2,
                card.bottom(),
                (card.width - 2.0 * SPACE_2).max(0.0),
                0.0,
            ),
            radius: 0.0,
            color: p.border_subtle,
        });

        action
    }
}
