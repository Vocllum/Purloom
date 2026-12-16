use std::f64::consts::FRAC_PI_4;

use purloom_core::{Track, TrackKind};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BusMix {
    pub gain: f32,
    pub pan: f32,
    pub audible: bool,
}

impl BusMix {
    pub fn multipliers(self) -> [f32; 2] {
        bus_target(f64::from(self.gain), f64::from(self.pan), self.audible)
    }

    pub(crate) fn is_valid(self) -> bool {
        self.gain.is_finite() && self.gain >= 0.0 && (-1.0..=1.0).contains(&self.pan)
    }
}

/// Left and right gain of a pan position in -1..=1: the near side stays at unity, the far side follows sqrt(2) * sin((1 - |pan|) * pi / 4).
pub fn pan_gains(pan: f64) -> [f64; 2] {
    let pan = pan.clamp(-1.0, 1.0);
    let far = |distance: f64| std::f64::consts::SQRT_2 * ((1.0 - distance) * FRAC_PI_4).sin();
    let left = if pan <= 0.0 { 1.0 } else { far(pan) };
    let right = if pan >= 0.0 { 1.0 } else { far(-pan) };
    [left, right]
}

/// Whether a track is heard: any solo silences every track that is not soloed, and a solo overrides the track's own mute.
pub fn audible(any_solo: bool, solo: bool, mute: bool) -> bool {
    if any_solo {
        solo
    } else {
        !mute
    }
}

pub(crate) fn solo_safe(kind: TrackKind) -> bool {
    matches!(
        kind,
        TrackKind::Master | TrackKind::Return | TrackKind::Group
    )
}

pub(crate) fn routed_audible(track: &Track, any_solo: bool) -> bool {
    if solo_safe(track.kind) {
        !track.mix.mute
    } else {
        audible(any_solo, track.mix.solo, track.mix.mute)
    }
}

/// Final L/R multipliers of a bus; each is `gain * pan` computed in f64 and rounded once.
pub fn bus_target(gain: f64, pan: f64, audible: bool) -> [f32; 2] {
    if !audible {
        return [0.0, 0.0];
    }
    let [left, right] = pan_gains(pan);
    [(gain * left) as f32, (gain * right) as f32]
}
