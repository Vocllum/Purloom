use std::cmp::Ordering;

use purloom_audio_io::{AssetFailure, StretchFailure};
use purloom_core::{AssetId, ClipId, DeviceId, TrackId};

use crate::graph::GraphDiag;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Subject {
    Track(TrackId),
    Clip(ClipId),
    Asset(AssetId),
    Device(DeviceId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    AssetUnavailable(AssetFailure),
    SampleUnavailable {
        slot: &'static str,
        asset: AssetId,
        failure: AssetFailure,
    },
    SampleChannelsDropped {
        slot: &'static str,
        asset: AssetId,
    },
    UnknownAssetSlot(String),
    ChannelsDropped,
    ClipTooShort,
    ClipOutOfRange,
    Stretch(StretchFailure),
    OverlapDepthExceeded,
    UnknownModule,
    UnknownParam(String),
    Graph(GraphDiag),
    TooDeep,
    DanglingTarget,
    LaneConflict,
    LaneNotLive,
}

impl DiagnosticKind {
    pub fn severity(&self) -> Severity {
        match self {
            Self::AssetUnavailable(_)
            | Self::SampleUnavailable { .. }
            | Self::ClipOutOfRange
            | Self::Stretch(_)
            | Self::OverlapDepthExceeded
            | Self::UnknownModule
            | Self::TooDeep => Severity::Error,
            Self::ChannelsDropped
            | Self::SampleChannelsDropped { .. }
            | Self::UnknownAssetSlot(_)
            | Self::ClipTooShort
            | Self::UnknownParam(_)
            | Self::DanglingTarget
            | Self::LaneConflict
            | Self::LaneNotLive => Severity::Warning,
            Self::Graph(diag) => match diag {
                GraphDiag::UnknownKey { .. }
                | GraphDiag::UnitMismatch { .. }
                | GraphDiag::FanIn { .. } => Severity::Warning,
                _ => Severity::Error,
            },
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Self::AssetUnavailable(_) => 0,
            Self::ChannelsDropped => 1,
            Self::ClipTooShort => 2,
            Self::ClipOutOfRange => 3,
            Self::OverlapDepthExceeded => 4,
            Self::UnknownModule => 5,
            Self::UnknownParam(_) => 6,
            Self::Graph(_) => 7,
            Self::TooDeep => 8,
            Self::DanglingTarget => 9,
            Self::LaneConflict => 10,
            Self::LaneNotLive => 11,
            Self::SampleUnavailable { .. } => 12,
            Self::SampleChannelsDropped { .. } => 13,
            Self::UnknownAssetSlot(_) => 14,
            Self::Stretch(_) => 15,
        }
    }
}

impl PartialOrd for DiagnosticKind {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DiagnosticKind {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank()
            .cmp(&other.rank())
            .then_with(|| match (self, other) {
                (Self::AssetUnavailable(a), Self::AssetUnavailable(b)) => failure_order(a, b),
                (
                    Self::SampleUnavailable {
                        slot: a,
                        asset: id_a,
                        failure: failure_a,
                    },
                    Self::SampleUnavailable {
                        slot: b,
                        asset: id_b,
                        failure: failure_b,
                    },
                ) => (a, id_a)
                    .cmp(&(b, id_b))
                    .then_with(|| failure_order(failure_a, failure_b)),
                (
                    Self::SampleChannelsDropped {
                        slot: a,
                        asset: id_a,
                    },
                    Self::SampleChannelsDropped {
                        slot: b,
                        asset: id_b,
                    },
                ) => (a, id_a).cmp(&(b, id_b)),
                (Self::UnknownParam(a), Self::UnknownParam(b))
                | (Self::UnknownAssetSlot(a), Self::UnknownAssetSlot(b)) => a.cmp(b),
                (Self::Graph(a), Self::Graph(b)) => format!("{a:?}").cmp(&format!("{b:?}")),
                (Self::Stretch(a), Self::Stretch(b)) => a.cmp(b),
                _ => Ordering::Equal,
            })
    }
}

fn failure_rank(failure: &AssetFailure) -> u8 {
    match failure {
        AssetFailure::Missing => 0,
        AssetFailure::Unreadable(_) => 1,
        AssetFailure::Changed => 2,
        AssetFailure::TooLarge { .. } => 3,
        AssetFailure::NotLoaded => 4,
    }
}

fn failure_order(a: &AssetFailure, b: &AssetFailure) -> Ordering {
    failure_rank(a)
        .cmp(&failure_rank(b))
        .then_with(|| match (a, b) {
            (AssetFailure::Unreadable(a), AssetFailure::Unreadable(b)) => a.cmp(b),
            (
                AssetFailure::TooLarge { needed, budget },
                AssetFailure::TooLarge {
                    needed: other_needed,
                    budget: other_budget,
                },
            ) => (needed, budget).cmp(&(other_needed, other_budget)),
            _ => Ordering::Equal,
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub subject: Subject,
    pub kind: DiagnosticKind,
}

impl Diagnostic {
    pub fn new(subject: Subject, kind: DiagnosticKind) -> Self {
        Self {
            severity: kind.severity(),
            subject,
            kind,
        }
    }
}

pub(crate) fn sort(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by(|a, b| a.subject.cmp(&b.subject).then_with(|| a.kind.cmp(&b.kind)));
}
