use purloom_features::V2Action;

use crate::lifecycle::Choice;
use crate::studio::Request;

use super::V2Controller;

impl V2Controller {
    pub(super) fn apply_settings_action(&mut self, action: &V2Action) {
        match action {
            // I. Audio Settings & Window Controls (5 variants)
            V2Action::SetAudioSampleRate(sr) => {
                let clamped = (*sr).clamp(22_050, 384_000);
                self.preferred_sample_rate = Some(clamped);
                self.workbench.vm.audio_summary.sample_rate = clamped;
                if let Some(buf) = self.workbench.vm.buffer_frames {
                    let lat = (buf as f32 / clamped as f32) * 1000.0;
                    self.workbench.vm.latency_ms = lat;
                    self.workbench.vm.audio_summary.latency_ms = lat;
                }
            }
            V2Action::SetAudioBufferSize(buf) => {
                let clamped = (*buf).clamp(32, 4_096);
                self.preferred_buffer_size = Some(clamped);
                self.workbench.vm.buffer_frames = Some(clamped);
                self.workbench.vm.audio_summary.buffer_size = clamped;
                let sr = self
                    .preferred_sample_rate
                    .unwrap_or(self.workbench.vm.audio_summary.sample_rate.max(44_100));
                let lat = (clamped as f32 / sr as f32) * 1000.0;
                self.workbench.vm.latency_ms = lat;
                self.workbench.vm.audio_summary.latency_ms = lat;
            }
            V2Action::MinimizeWindow => {
                self.minimized = true;
                self.minimize_requested = true;
            }
            V2Action::MaximizeWindow => {
                self.maximized = !self.maximized;
                self.maximize_toggled = Some(self.maximized);
            }
            V2Action::CloseWindow => {
                self.finish_active_gesture();
                let was_dirty = self.studio.is_dirty();
                let applied = self.studio.request(Request::Close);
                let mut answered_cancel = false;
                if self.studio.question().is_some() {
                    if self.unsaved_choice == Choice::Cancel {
                        answered_cancel = true;
                    }
                    let ans = self.studio.answer(self.unsaved_choice);
                    self.record_applied_message(ans.message);
                }
                self.record_applied_message(applied.message);
                if !answered_cancel && (!was_dirty || self.unsaved_choice != Choice::Save) {
                    self.should_close = true;
                }
            }

            _ => {}
        }
    }
}
