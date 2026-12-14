use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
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
}

#[derive(Debug)]
pub(crate) struct CueShared {
    gain_bits: AtomicU32,
    mute: AtomicBool,
    output_pair: AtomicI32,
    overridden: AtomicBool,
    metronome: AtomicBool,
    click_mix: AtomicU64,
}

impl Default for CueShared {
    fn default() -> Self {
        Self {
            gain_bits: AtomicU32::new(1.0_f32.to_bits()),
            mute: AtomicBool::new(false),
            output_pair: AtomicI32::new(-1),
            overridden: AtomicBool::new(false),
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
        self.gain_bits
            .store(mix.gain.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
        self.mute.store(mix.mute, Ordering::Relaxed);
        let pair = mix.output_pair.map_or(-1, i32::from);
        self.output_pair.store(pair, Ordering::Relaxed);
        self.overridden.store(true, Ordering::Release);
    }

    pub(crate) fn resolve(&self, plan: Option<&CuePlan>) -> CueMix {
        if self.overridden.load(Ordering::Acquire) {
            let pair = self.output_pair.load(Ordering::Relaxed);
            CueMix {
                gain: f32::from_bits(self.gain_bits.load(Ordering::Relaxed)),
                mute: self.mute.load(Ordering::Relaxed),
                output_pair: u16::try_from(pair).ok(),
            }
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
