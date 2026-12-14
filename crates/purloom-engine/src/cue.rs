use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

pub(crate) struct MonitorBuffers<'a> {
    pub(crate) cue: &'a mut [f32],
    pub(crate) click: &'a mut [f32],
}

impl MonitorBuffers<'_> {
    pub(crate) fn slice(&mut self, frames: std::ops::Range<usize>) -> MonitorBuffers<'_> {
        let range = frames.start * 2..frames.end * 2;
        MonitorBuffers {
            cue: &mut self.cue[range.clone()],
            click: &mut self.click[range],
        }
    }
}

/// Physical monitoring destinations only, never a signal in a project bus or export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickRoute {
    Master,
    Cue,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClickMix {
    pub gain: f32,
    pub route: ClickRoute,
}

impl Default for ClickMix {
    fn default() -> Self {
        Self {
            gain: 0.2,
            route: ClickRoute::Cue,
        }
    }
}

impl ClickMix {
    fn pack(self) -> u64 {
        (u64::from(self.gain.clamp(0.0, 1.0).to_bits()) << 32)
            | match self.route {
                ClickRoute::Master => 0,
                ClickRoute::Cue => 1,
                ClickRoute::Both => 2,
            }
    }

    fn unpack(word: u64) -> Self {
        Self {
            gain: f32::from_bits((word >> 32) as u32),
            route: match word as u32 {
                0 => ClickRoute::Master,
                1 => ClickRoute::Cue,
                _ => ClickRoute::Both,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CueMix {
    pub gain: f32,
    pub mute: bool,
    pub output_pair: Option<u16>,
}

impl Default for CueMix {
    fn default() -> Self {
        Self {
            gain: 1.0,
            mute: false,
            output_pair: None,
        }
    }
}

impl CueMix {
    const NO_PAIR: u64 = 1 << 16;
    const MUTED: u64 = 1 << 17;
    const OVERRIDDEN: u64 = 1 << 18;

    fn pack(self) -> u64 {
        let gain = self.gain.clamp(0.0, 2.0).to_bits();
        let pair = self.output_pair.map_or(Self::NO_PAIR, u64::from);
        let mute = if self.mute { Self::MUTED } else { 0 };
        (u64::from(gain) << 32) | Self::OVERRIDDEN | mute | pair
    }

    fn unpack(word: u64) -> Option<Self> {
        if word & Self::OVERRIDDEN == 0 {
            return None;
        }
        Some(Self {
            gain: f32::from_bits((word >> 32) as u32),
            mute: word & Self::MUTED != 0,
            output_pair: u16::try_from(word & (Self::MUTED - 1)).ok(),
        })
    }

    pub fn is_valid(&self) -> bool {
        self.gain.is_finite() && self.gain >= 0.0
    }

    pub(crate) fn clamped_gain(self) -> f32 {
        if self.mute || !self.gain.is_finite() || self.gain <= 0.0 {
            0.0
        } else {
            self.gain.min(2.0)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CuePlan {
    pub gain: f32,
    pub mute: bool,
    pub solo_exclusive: bool,
    pub output_pair: Option<u16>,
    pub cued_bus_indices: Box<[u32]>,
    pub cued_flags: Box<[bool]>,
    pub delay_budget_exceeded: bool,
}

impl CuePlan {
    pub(crate) fn cues(&self, index: usize) -> bool {
        !self.delay_budget_exceeded && self.cued_flags.get(index).copied().unwrap_or(false)
    }

    pub(crate) fn has_cued_tracks(&self) -> bool {
        !self.delay_budget_exceeded && !self.cued_bus_indices.is_empty()
    }
}

#[derive(Debug)]
pub(crate) struct CueShared {
    cue_mix: AtomicU64,
    metronome: AtomicBool,
    click_mix: AtomicU64,
}

impl Default for CueShared {
    fn default() -> Self {
        Self {
            cue_mix: AtomicU64::new(0),
            metronome: AtomicBool::new(false),
            click_mix: AtomicU64::new(ClickMix::default().pack()),
        }
    }
}

impl CueShared {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn set_metronome_enabled(&self, enabled: bool) {
        self.metronome.store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn set_click_mix(&self, mix: ClickMix) {
        if mix.gain.is_finite() && mix.gain >= 0.0 {
            self.click_mix.store(mix.pack(), Ordering::Relaxed);
        }
    }

    pub(crate) fn set(&self, mix: CueMix) {
        if !mix.is_valid() {
            return;
        }
        self.cue_mix.store(mix.pack(), Ordering::Release);
    }

    pub(crate) fn resolve(&self, plan: Option<&CuePlan>) -> CueMix {
        if let Some(mix) = CueMix::unpack(self.cue_mix.load(Ordering::Acquire)) {
            mix
        } else if let Some(plan) = plan {
            CueMix {
                gain: plan.gain,
                mute: plan.mute,
                output_pair: plan.output_pair,
            }
        } else {
            CueMix::default()
        }
    }
}

/// Real-time cue bus processor (isolates preview and cued tracks from Master meters & offline export).
pub(crate) struct CueBus {
    shared: Arc<CueShared>,
}

impl CueBus {
    pub(crate) fn new(shared: Arc<CueShared>) -> Self {
        Self { shared }
    }

    pub(crate) fn metronome_enabled(&self) -> bool {
        self.shared.metronome.load(Ordering::Relaxed)
    }

    pub(crate) fn click_mix(&self) -> ClickMix {
        ClickMix::unpack(self.shared.click_mix.load(Ordering::Relaxed))
    }

    pub(crate) fn current_mix(&self, plan: Option<&CuePlan>) -> CueMix {
        self.shared.resolve(plan)
    }

    /// Applies cue gain/mute, clamps to [-1.0, 1.0], and returns stereo cue peaks [L, R].
    pub(crate) fn process(&self, cue_block: &mut [f32], mix: CueMix) -> [f32; 2] {
        let gain = mix.clamped_gain();
        if gain == 0.0 {
            cue_block.fill(0.0);
            return [0.0, 0.0];
        }
        let mut peaks = [0.0_f32; 2];
        for frame in cue_block.chunks_exact_mut(2) {
            for (sample, peak) in frame.iter_mut().zip(&mut peaks) {
                let v = if sample.is_finite() {
                    (*sample * gain).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                *sample = v;
                *peak = peak.max(v.abs());
            }
        }
        peaks
    }
}

#[cfg(test)]
mod cue_snapshot_tests {
    use super::{CueBus, CueMix, CuePlan, CueShared};
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    fn cue_snapshot_keeps_the_plan_until_the_first_valid_override() {
        let shared = CueShared::new();
        let plan = CuePlan {
            gain: 0.375,
            mute: true,
            output_pair: Some(u16::MAX),
            ..CuePlan::default()
        };
        let planned = CueMix {
            gain: plan.gain,
            mute: plan.mute,
            output_pair: plan.output_pair,
        };
        let invalid = || {
            for gain in [-1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                shared.set(CueMix {
                    gain,
                    ..CueMix::default()
                });
            }
        };
        invalid();
        assert_eq!(shared.resolve(None), CueMix::default());
        assert_eq!(shared.resolve(Some(&plan)), planned);
        let silent = CueMix {
            gain: 0.0,
            mute: false,
            output_pair: Some(0),
        };
        shared.set(silent);
        invalid();
        assert_eq!(shared.resolve(Some(&plan)), silent);
        assert_eq!(shared.resolve(None), silent);
    }

    #[test]
    fn cue_snapshot_keeps_every_pair_distinct_even_with_zero_gain() {
        let shared = CueShared::new();
        for output_pair in std::iter::once(None).chain((0..=u16::MAX).map(Some)) {
            for mute in [false, true] {
                for gain in [0.0, f32::MIN_POSITIVE, 0.337_875, 1.0, 2.0, f32::MAX] {
                    let mix = CueMix {
                        gain,
                        mute,
                        output_pair,
                    };
                    shared.set(mix);
                    assert_eq!(
                        shared.resolve(None),
                        CueMix {
                            gain: gain.min(2.0),
                            ..mix
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn cue_snapshot_never_tears_while_switching_from_muted_main_to_live_headphones() {
        let main = CueMix {
            gain: 0.375,
            mute: true,
            output_pair: Some(0),
        };
        let headphones = CueMix {
            gain: 1.25,
            mute: false,
            output_pair: Some(1),
        };
        let shared = CueShared::new();
        shared.set(main);
        let bus = CueBus::new(Arc::clone(&shared));
        let ready = Barrier::new(2);
        const ROUNDS: usize = 500_000;
        let mut torn = None;
        let mut leaks = 0;
        thread::scope(|scope| {
            scope.spawn(|| {
                ready.wait();
                for i in 0..ROUNDS {
                    shared.set(headphones);
                    shared.set(main);
                    if i % 1_024 == 0 {
                        thread::yield_now();
                    }
                }
            });
            ready.wait();
            for i in 0..ROUNDS {
                let mix = bus.current_mix(None);
                if mix != main && mix != headphones {
                    torn.get_or_insert(mix);
                    if mix.output_pair == Some(0) && mix.clamped_gain() > 0.0 {
                        leaks += 1;
                    }
                }
                if i % 1_024 == 0 {
                    thread::yield_now();
                }
            }
        });
        assert_eq!(torn, None, "{leaks} snapshots would unmute the main output");
        assert_eq!(bus.current_mix(None), main);
    }
}
