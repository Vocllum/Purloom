use purloom_core::{Target, Tick};
use purloom_ui::views::ControlPhase;

use super::Workbench;
use crate::studio::AutoWriteMode;

pub(super) fn mode_label(mode: AutoWriteMode) -> &'static str {
    match mode {
        AutoWriteMode::Off => "Off",
        AutoWriteMode::Read => "Read",
        AutoWriteMode::Touch => "Touch",
        AutoWriteMode::Latch => "Latch",
        AutoWriteMode::Write => "Write",
    }
}

pub(super) fn next_mode(mode: AutoWriteMode) -> AutoWriteMode {
    match mode {
        AutoWriteMode::Off => AutoWriteMode::Read,
        AutoWriteMode::Read => AutoWriteMode::Touch,
        AutoWriteMode::Touch => AutoWriteMode::Latch,
        AutoWriteMode::Latch => AutoWriteMode::Write,
        AutoWriteMode::Write => AutoWriteMode::Off,
    }
}

impl Workbench {
    pub fn auto_write_mode(&self) -> AutoWriteMode {
        self.auto_write_mode
    }

    pub fn set_auto_write_mode(&mut self, mode: AutoWriteMode) {
        if self.auto_write_mode == mode {
            return;
        }
        let was_capturing = matches!(
            self.auto_write_mode,
            AutoWriteMode::Touch | AutoWriteMode::Latch | AutoWriteMode::Write
        );
        let next_capturing = matches!(
            mode,
            AutoWriteMode::Touch | AutoWriteMode::Latch | AutoWriteMode::Write
        );
        if was_capturing && !next_capturing {
            let tick = self.current_transport_tick();
            self.auto_record.stop_transport(tick);
            let applied = self.auto_record.flush_to_studio(&mut self.studio);
            self.after(applied);
        }
        self.auto_write_mode = mode;
        self.auto_record.set_mode(mode);
        self.frame_state.touched += 1;
    }

    pub fn cycle_auto_write_mode(&mut self) {
        self.set_auto_write_mode(next_mode(self.auto_write_mode));
    }

    pub fn flush_auto_record(&mut self) {
        let tick = self.current_transport_tick();
        self.auto_record.stop_transport(tick);
        let applied = self.auto_record.flush_to_studio(&mut self.studio);
        self.after(applied);
        self.was_playing = false;
        self.frame_state.touched += 1;
    }

    pub(super) fn current_transport_tick(&self) -> Tick {
        self.studio
            .audio()
            .filter(|status| status.playing)
            .map(|status| status.position)
            .unwrap_or_else(|| self.studio.editor().play_start())
    }

    pub(super) fn sync_auto_record_transport(&mut self) {
        let playing = self.studio.audio().is_some_and(|status| status.playing);
        let tick = self.current_transport_tick();
        if playing && !self.was_playing {
            self.auto_record.set_mode(self.auto_write_mode);
            self.auto_record.start_transport(tick);
        } else if playing && self.was_playing {
            self.auto_record.advance_transport(tick);
        } else if !playing && self.was_playing {
            self.auto_record.stop_transport(tick);
            let applied = self.auto_record.flush_to_studio(&mut self.studio);
            self.after(applied);
        }
        self.was_playing = playing;
    }

    pub(super) fn record_automation_gesture(
        &mut self,
        target: Target,
        phase: ControlPhase,
        value: f32,
    ) {
        if !self.studio.is_open()
            || !matches!(
                self.auto_write_mode,
                AutoWriteMode::Touch | AutoWriteMode::Latch | AutoWriteMode::Write
            )
        {
            return;
        }
        let playing = self.studio.audio().is_some_and(|status| status.playing);
        if !playing {
            return;
        }
        let tick = self.current_transport_tick();
        if !self.was_playing {
            self.auto_record.set_mode(self.auto_write_mode);
            self.auto_record.start_transport(tick);
            self.was_playing = true;
        } else {
            self.auto_record.advance_transport(tick);
        }
        match phase {
            ControlPhase::Begin => {
                self.auto_record.arm_target(target.clone(), value);
                self.auto_record.begin_touch(target, tick, value);
            }
            ControlPhase::Update => {
                self.auto_record.arm_target(target.clone(), value);
                self.auto_record.record_sample(target, tick, value);
            }
            ControlPhase::End => {
                self.auto_record.record_sample(target.clone(), tick, value);
                let applied = self.auto_record.end_touch(&mut self.studio, &target, tick);
                self.after(applied);
            }
            ControlPhase::Instant => {
                self.auto_record.arm_target(target.clone(), value);
                self.auto_record.begin_touch(target.clone(), tick, value);
                let applied = self.auto_record.end_touch(&mut self.studio, &target, tick);
                self.after(applied);
            }
            ControlPhase::Cancel => {}
        }
        self.frame_state.touched += 1;
    }
}
