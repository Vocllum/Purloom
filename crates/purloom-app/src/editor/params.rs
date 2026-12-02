use purloom_core::{Addr, Command, Error, History, InvariantViolation, Project};
use crate::legacy_domain::views::ControlPhase;

use super::commit::BUSY;
use super::mix::{Control, ControlTarget};
use super::{Applied, Editor};
use crate::device_params;

impl Editor {
    pub(crate) fn edit_device_param(
        &mut self,
        project: &mut Project,
        history: &mut History,
        addr: Addr,
        phase: ControlPhase,
        value: f64,
    ) -> Applied {
        let applied = self.device_control(project, history, addr, phase, value);
        self.message.clone_from(&applied.message);
        applied
    }

    fn device_control(
        &mut self,
        project: &mut Project,
        history: &mut History,
        addr: Addr,
        phase: ControlPhase,
        value: f64,
    ) -> Applied {
        let held = match phase {
            ControlPhase::Begin | ControlPhase::Instant if self.busy() => {
                return Applied::failed(&BUSY);
            }
            ControlPhase::Begin | ControlPhase::Instant => None,
            _ => {
                let Some((source, leaf)) = self.control.as_ref().and_then(Control::device) else {
                    return Applied::default();
                };
                if source != &addr {
                    return Applied::default();
                }
                if phase == ControlPhase::Cancel {
                    return self.cancel_control(project, history);
                }
                Some(leaf)
            }
        };
        let resolved = device_params::resolve(project, &addr);
        let Some((leaf, current)) = resolved.filter(|(leaf, _)| held.is_none_or(|old| old == leaf))
        else {
            let invalid =
                Applied::failed(&Error::InvariantViolation(InvariantViolation::ParamMissing));
            return self.cancel_control(project, history).merged(invalid);
        };
        let edit = if !(0.0..=1.0).contains(&value) {
            Applied::failed(&Error::InvariantViolation(InvariantViolation::ParamValue))
        } else if phase == ControlPhase::Begin {
            self.begin_control(history, ControlTarget::Device { addr, leaf })
        } else if value == current {
            Applied::default()
        } else {
            let command = Command::SetDeviceParam {
                id: leaf.device,
                key: leaf.key,
                value,
            };
            self.run(project, history, vec![command])
        };
        if phase == ControlPhase::End {
            self.end_control(history, edit)
        } else {
            edit
        }
    }
}
