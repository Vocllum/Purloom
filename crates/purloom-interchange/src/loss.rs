use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum LossSeverity {
    Info,
    Warning,
    Approximated,
    Degraded,
    Dropped,
}

impl LossSeverity {
    pub fn zh_label(self) -> &'static str {
        match self {
            Self::Dropped => "已丢弃",
            Self::Degraded | Self::Approximated => "降级",
            Self::Warning => "警告",
            Self::Info => "信息",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum LossDomain {
    Timebase,
    Note,
    Expression,
    Automation,
    Routing,
    Device,
    PluginState,
    Asset,
    Metadata,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossItem {
    pub severity: LossSeverity,
    pub domain: LossDomain,
    pub source_locator: String,
    pub reason: String,
    pub fallback_applied: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossReport {
    pub items: Vec<LossItem>,
}

impl LossReport {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn push(
        &mut self,
        severity: LossSeverity,
        domain: LossDomain,
        source_locator: impl Into<String>,
        reason: impl Into<String>,
        fallback_applied: impl Into<String>,
    ) {
        self.items.push(LossItem {
            severity,
            domain,
            source_locator: source_locator.into(),
            reason: reason.into(),
            fallback_applied: fallback_applied.into(),
        });
    }

    pub fn merge(&mut self, other: LossReport) {
        self.items.extend(other.items);
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// True if no item indicates data loss, approximation, degradation, or warning
    /// (purely informational `Info` notes do not break losslessness).
    pub fn is_lossless(&self) -> bool {
        !self
            .items
            .iter()
            .any(|item| !matches!(item.severity, LossSeverity::Info))
    }

    pub fn has_warnings(&self) -> bool {
        self.items.iter().any(|item| {
            matches!(
                item.severity,
                LossSeverity::Warning | LossSeverity::Degraded
            )
        })
    }

    pub fn has_drops(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item.severity, LossSeverity::Dropped))
    }

    pub fn has_approximations(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item.severity, LossSeverity::Approximated))
    }

    pub fn count_by_severity(&self, severity: LossSeverity) -> usize {
        self.items
            .iter()
            .filter(|item| item.severity == severity)
            .count()
    }

    pub fn items_in_domain(&self, domain: LossDomain) -> Vec<&LossItem> {
        self.items
            .iter()
            .filter(|item| item.domain == domain)
            .collect()
    }
}
