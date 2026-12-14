use crate::{
    launcher::{GridBeat, LaunchGrid},
    MetronomeSynth,
};

pub(crate) struct MonitorClick {
    voice: MetronomeSynth,
    next_frame: Option<i64>,
    next_beat: Option<GridBeat>,
}

impl MonitorClick {
    pub(crate) fn new(rate: u32) -> Self {
        let mut voice = MetronomeSynth::new(rate);
        voice.set_gain(0.2);
        Self {
            voice,
            next_frame: None,
            next_beat: None,
        }
    }

    pub(crate) fn set_gain(&mut self, gain: f32) {
        self.voice.set_gain(gain);
    }

    pub(crate) fn reset(&mut self) {
        self.voice.reset_grid();
        self.next_frame = None;
        self.next_beat = None;
    }

    pub(crate) fn grid_changed(&mut self) {
        self.next_beat = None;
    }

    pub(crate) fn mix(&mut self, grid: &LaunchGrid, mut position: i64, mut stereo: &mut [f32]) {
        if stereo.len() < 2 {
            return;
        }
        if self.next_frame != Some(position) {
            self.reset();
        }
        let mut beat = self
            .next_beat
            .unwrap_or_else(|| grid.beat_at_or_after(position));
        while stereo.len() >= 2 {
            if position == beat.frame {
                self.voice.trigger_click(beat.accent);
                beat = grid.beat_at_or_after(position.saturating_add(1));
            }
            let frames = usize::try_from(beat.frame.saturating_sub(position))
                .unwrap_or(usize::MAX)
                .clamp(1, stereo.len() / 2);
            let (span, rest) = stereo.split_at_mut(2 * frames);
            if self.voice.is_click_active() {
                self.voice.mix_click_tail(span);
            }
            stereo = rest;
            position = position.saturating_add(frames as i64);
        }
        self.next_frame = Some(position);
        self.next_beat = Some(beat);
    }
}
