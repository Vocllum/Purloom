use purloom_core::{Command, EdgeFadeMode, EdgeFades};
use purloom_ui::views::{ProjectSettingsAction, ProjectSettingsState, ProjectSettingsView, Tone};
use purloom_ui::{TextField, Ui, WidgetId};

use super::{display_text, Dialog, Overlay, Workbench};
use crate::lifecycle::Generation;

const PROJECT_SETTINGS: WidgetId = WidgetId::new("workbench.project-settings");
const MAX_US: u32 = 50_000;
const RESTORED_US: u32 = 2_000;
const STEP_US: i64 = 500;
const FINE_STEP_US: i64 = 100;

const NOT_A_NUMBER: &str = "Enter a number of milliseconds.";
const OUT_OF_RANGE: &str = "Fade length needs 0 to 50 ms.";
const LEGACY_RULE: &str = "This project uses the original fade: 4.0 ms on every edge.";
const CHANGED_WHILE_OPEN: &str = "Not applied: settings changed elsewhere. Close and reopen.";
const COULD_NOT_CHANGE: &str = "Could not change the fade settings.";
const CHANGED: &str = "Fade settings changed.";
const FADES_OFF: &str = "Clip edge fades are off.";

fn format_length(length_us: u32) -> String {
    let (ms, rest) = (length_us / 1_000, length_us % 1_000);
    if rest == 0 {
        return format!("{ms}.0");
    }
    let digits = format!("{rest:03}");
    format!("{ms}.{}", digits.trim_end_matches('0'))
}

fn parse_length(text: &str) -> Result<u32, &'static str> {
    let ms = text
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|ms| ms.is_finite())
        .ok_or(NOT_A_NUMBER)?;
    if !(0.0..=f64::from(MAX_US) / 1_000.0).contains(&ms) {
        return Err(OUT_OF_RANGE);
    }
    Ok((ms * 1_000.0).round() as u32)
}

fn unfinished(text: &str) -> bool {
    text.trim().ends_with(['.', ','])
}

pub(super) struct ProjectSettingsDraft {
    generation: Generation,
    opened: EdgeFades,
    fades_on: bool,
    on_demand: bool,
    restored_us: u32,
    ui: ProjectSettingsState,
    rejection: Option<String>,
}

impl ProjectSettingsDraft {
    fn new(generation: Generation, opened: EdgeFades) -> Self {
        let mut ui = ProjectSettingsState::default();
        ui.length = TextField::new(&format_length(opened.length_us));
        Self {
            generation,
            opened,
            fades_on: opened.length_us > 0,
            on_demand: opened.mode == EdgeFadeMode::OnDemand,
            restored_us: if opened.length_us > 0 {
                opened.length_us
            } else {
                RESTORED_US
            },
            ui,
            rejection: None,
        }
    }

    fn value(&self) -> Result<EdgeFades, &'static str> {
        let length_us = if self.fades_on {
            parse_length(self.ui.length.edit.text())?
        } else {
            0
        };
        let mode = if self.on_demand {
            EdgeFadeMode::OnDemand
        } else {
            EdgeFadeMode::Always
        };
        Ok(EdgeFades { length_us, mode })
    }

    fn parts(&mut self) -> (ProjectSettingsView<'_>, &mut ProjectSettingsState) {
        let value = self.value();
        let view = ProjectSettingsView {
            fades_on: self.fades_on,
            on_demand: self.on_demand,
            legacy: (value == Ok(EdgeFades::LEGACY)).then_some(LEGACY_RULE),
            problem: value.err().or(self.rejection.as_deref()),
            can_apply: value.is_ok_and(|fades| fades != self.opened),
        };
        (view, &mut self.ui)
    }

    fn set_fades(&mut self, on: bool) {
        if on == self.fades_on {
            return;
        }
        self.fades_on = on;
        let shown = if on { self.restored_us } else { 0 };
        self.ui.length = TextField::new(&format_length(shown));
    }

    fn set_on_demand(&mut self, on: bool) {
        self.on_demand = on;
    }

    fn step(&mut self, steps: i32, fine: bool) {
        let text = self.ui.length.edit.text();
        if !self.fades_on || unfinished(text) {
            return;
        }
        let Ok(current) = parse_length(text) else {
            return;
        };
        let unit = if fine { FINE_STEP_US } else { STEP_US };
        let moved = i64::from(current) + i64::from(steps) * unit;
        let next = moved.clamp(0, i64::from(MAX_US)) as u32;
        if next != current {
            self.ui.length.edit.set_text(&format_length(next));
        }
    }

    fn reject(&mut self, reason: impl Into<String>) {
        self.rejection = Some(reason.into());
    }
}

impl Workbench {
    pub(super) fn begin_project_settings(&mut self) {
        self.frame_state.touched += 1;
        if let Some(reason) = self.studio.project_settings_blocked() {
            self.feedback
                .note(reason, Tone::Warning, self.frame_state.now);
            return;
        }
        if self.dialog() != Dialog::None {
            return;
        }
        let draft =
            ProjectSettingsDraft::new(self.studio.generation(), self.studio.project().edge_fades());
        self.modals
            .overlays
            .push(Overlay::ProjectSettings(Box::new(draft)));
    }

    pub(super) fn project_settings_pass(
        &mut self,
        ui: &mut Ui,
        mut draft: Box<ProjectSettingsDraft>,
    ) {
        let action = {
            let (view, state) = draft.parts();
            ui.project_settings_dialog(PROJECT_SETTINGS, &view, state)
        };
        match action {
            None => {}
            Some(ProjectSettingsAction::Cancel) => {
                self.frame_state.touched += 1;
                return;
            }
            Some(ProjectSettingsAction::Fades(on)) => draft.set_fades(on),
            Some(ProjectSettingsAction::OnDemand(on)) => draft.set_on_demand(on),
            Some(ProjectSettingsAction::Step { steps, fine }) => draft.step(steps, fine),
            Some(ProjectSettingsAction::Apply) => {
                if self.apply_project_settings(&mut draft) {
                    return;
                }
            }
        }
        self.frame_state.touched += 1;
        self.modals.overlays.push(Overlay::ProjectSettings(draft));
    }

    fn apply_project_settings(&mut self, draft: &mut ProjectSettingsDraft) -> bool {
        if let Some(reason) = self.studio.project_settings_blocked() {
            self.refuse_project_settings(draft, reason.to_owned());
            return false;
        }
        let stale = draft.generation != self.studio.generation()
            || self.studio.project().edge_fades() != draft.opened;
        if stale {
            self.refuse_project_settings(draft, CHANGED_WHILE_OPEN.to_owned());
            return false;
        }
        let Ok(value) = draft.value() else {
            return false;
        };
        if value == draft.opened {
            return false;
        }
        let applied = self.commit(Command::SetEdgeFades(value));
        if !applied.changed {
            let reason = applied.message.as_deref().map(display_text);
            let text = match reason {
                Some(reason) => format!("{COULD_NOT_CHANGE} {reason}"),
                None => COULD_NOT_CHANGE.to_owned(),
            };
            self.refuse_project_settings(draft, text);
            return false;
        }
        let done = if value.length_us == 0 {
            FADES_OFF
        } else {
            CHANGED
        };
        self.feedback.note(done, Tone::Info, self.frame_state.now);
        true
    }

    fn refuse_project_settings(&mut self, draft: &mut ProjectSettingsDraft, text: String) {
        self.feedback
            .note(text.clone(), Tone::Warning, self.frame_state.now);
        draft.reject(text);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use purloom_core::Project;

    use super::*;
    use crate::studio::{Services, Studio};

    fn open(length_us: u32, mode: EdgeFadeMode) -> ProjectSettingsDraft {
        ProjectSettingsDraft::new(Generation(1), EdgeFades { length_us, mode })
    }

    fn type_length(draft: &mut ProjectSettingsDraft, text: &str) {
        draft.ui.length.edit.set_text(text);
    }

    fn can_apply(draft: &mut ProjectSettingsDraft) -> bool {
        draft.parts().0.can_apply
    }

    #[test]
    fn every_stored_length_survives_display_and_parse_exactly() {
        for length_us in 0..=MAX_US {
            let shown = format_length(length_us);
            assert_eq!(parse_length(&shown), Ok(length_us), "{shown}");
            assert_eq!(parse_length(&shown.replace('.', ",")), Ok(length_us));
        }
    }

    #[test]
    fn lengths_show_one_decimal_at_least_and_keep_every_further_digit() {
        let shown = format_length;
        assert_eq!(shown(0), "0.0");
        assert_eq!(shown(2_000), "2.0");
        assert_eq!(shown(4_000), "4.0");
        assert_eq!(shown(50_000), "50.0");
        assert_eq!(shown(2_500), "2.5");
        assert_eq!(shown(2_345), "2.345");
        assert_eq!(shown(2_050), "2.05");
        assert_eq!(shown(1), "0.001");
        assert_eq!(shown(49_999), "49.999");
    }

    #[test]
    fn text_is_a_number_inside_zero_to_fifty_milliseconds_or_one_of_two_problems() {
        for text in [
            "", "   ", "abc", "2 ms", "--1", "1.2.3", "nan", "inf", "-inf", "1e999",
        ] {
            assert_eq!(parse_length(text), Err(NOT_A_NUMBER), "{text:?}");
        }
        for text in ["-0.001", "-1", "50.001", "50.0004", "51", "1000", "-0.5e-1"] {
            assert_eq!(parse_length(text), Err(OUT_OF_RANGE), "{text:?}");
        }
        for (text, us) in [
            ("0", 0),
            ("-0", 0),
            ("0.0", 0),
            (" 2 ", 2_000),
            ("2.", 2_000),
            (".5", 500),
            ("+4", 4_000),
            ("2,5", 2_500),
            ("2.345", 2_345),
            ("0.0004", 0),
            ("0.0005", 1),
            ("49.9996", 50_000),
            ("50", 50_000),
            ("5e-1", 500),
        ] {
            assert_eq!(parse_length(text), Ok(us), "{text:?}");
        }
    }

    #[test]
    fn the_draft_starts_from_the_open_value_and_applies_only_a_valid_change() {
        let mut draft = open(2_345, EdgeFadeMode::OnDemand);
        assert_eq!(draft.ui.length.edit.text(), "2.345");
        assert!(!can_apply(&mut draft));
        type_length(&mut draft, "2.3450");
        assert!(!can_apply(&mut draft));
        type_length(&mut draft, "2.346");
        assert!(can_apply(&mut draft));
        type_length(&mut draft, "abc");
        let (view, _) = draft.parts();
        assert_eq!((view.can_apply, view.problem), (false, Some(NOT_A_NUMBER)));
        type_length(&mut draft, "51");
        let (view, _) = draft.parts();
        assert_eq!((view.can_apply, view.problem), (false, Some(OUT_OF_RANGE)));
        type_length(&mut draft, "");
        assert_eq!(draft.parts().0.problem, Some(NOT_A_NUMBER));
        draft.set_on_demand(false);
        type_length(&mut draft, "2.345");
        assert!(can_apply(&mut draft));
        assert_eq!(
            draft.value(),
            Ok(EdgeFades {
                length_us: 2_345,
                mode: EdgeFadeMode::Always
            })
        );
    }

    #[test]
    fn unchecking_stages_zero_keeps_the_mode_and_checking_restores_the_open_length() {
        let mut draft = open(3_000, EdgeFadeMode::OnDemand);
        type_length(&mut draft, "7");
        draft.set_fades(false);
        let (view, state) = draft.parts();
        assert!(!view.fades_on && view.on_demand && view.can_apply);
        assert_eq!(state.length.edit.text(), "0.0");
        assert_eq!(
            draft.value(),
            Ok(EdgeFades {
                length_us: 0,
                mode: EdgeFadeMode::OnDemand
            })
        );
        draft.set_fades(true);
        assert_eq!(draft.ui.length.edit.text(), "3.0");
        assert!(!can_apply(&mut draft));
        assert_eq!(draft.value().map(|fades| fades.length_us), Ok(3_000));
    }

    #[test]
    fn a_project_opened_with_fades_off_restores_two_milliseconds() {
        let mut draft = open(0, EdgeFadeMode::Always);
        let (view, state) = draft.parts();
        assert!(!view.fades_on && !view.on_demand && !view.can_apply);
        assert_eq!(state.length.edit.text(), "0.0");
        draft.set_fades(true);
        assert_eq!(draft.ui.length.edit.text(), "2.0");
        assert_eq!(draft.value().map(|fades| fades.length_us), Ok(2_000));
        assert!(can_apply(&mut draft));
        draft.set_fades(false);
        assert!(!can_apply(&mut draft));
    }

    #[test]
    fn the_original_rule_note_follows_the_valid_draft_value() {
        let mut draft = open(4_000, EdgeFadeMode::Always);
        assert_eq!(draft.parts().0.legacy, Some(LEGACY_RULE));
        type_length(&mut draft, "3.999");
        assert_eq!(draft.parts().0.legacy, None);
        type_length(&mut draft, "4,0");
        assert_eq!(draft.parts().0.legacy, Some(LEGACY_RULE));
        draft.set_on_demand(true);
        assert_eq!(draft.parts().0.legacy, None);
        draft.set_on_demand(false);
        type_length(&mut draft, "x");
        assert_eq!(draft.parts().0.legacy, None);
        let mut other = open(2_000, EdgeFadeMode::OnDemand);
        assert_eq!(other.parts().0.legacy, None);
        other.set_on_demand(false);
        type_length(&mut other, "4");
        assert_eq!(other.parts().0.legacy, Some(LEGACY_RULE));
    }

    #[test]
    fn the_wheel_steps_a_valid_length_by_half_a_millisecond_or_a_tenth_and_clamps() {
        let mut draft = open(2_000, EdgeFadeMode::OnDemand);
        draft.step(1, false);
        assert_eq!(draft.ui.length.edit.text(), "2.5");
        draft.step(-3, false);
        assert_eq!(draft.ui.length.edit.text(), "1.0");
        draft.step(2, true);
        assert_eq!(draft.ui.length.edit.text(), "1.2");
        draft.step(-1_000, false);
        assert_eq!(draft.ui.length.edit.text(), "0.0");
        draft.step(-1, true);
        assert_eq!(draft.ui.length.edit.text(), "0.0");
        draft.step(i32::MAX, false);
        assert_eq!(draft.ui.length.edit.text(), "50.0");
        draft.step(1, false);
        assert_eq!(draft.ui.length.edit.text(), "50.0");
        draft.step(i32::MIN, true);
        assert_eq!(draft.ui.length.edit.text(), "0.0");
        type_length(&mut draft, "2,345");
        draft.step(1, false);
        assert_eq!(draft.ui.length.edit.text(), "2.845");
    }

    #[test]
    fn the_wheel_leaves_blank_illegal_out_of_range_and_unfinished_text_alone() {
        for text in ["", "  ", "abc", "2.", "2,", " 2. ", "51", "-1", "1e999"] {
            let mut draft = open(2_000, EdgeFadeMode::OnDemand);
            type_length(&mut draft, text);
            draft.step(1, false);
            draft.step(-1, true);
            assert_eq!(draft.ui.length.edit.text(), text, "{text:?}");
        }
    }

    #[test]
    fn the_wheel_does_nothing_while_fades_are_off() {
        let mut draft = open(2_000, EdgeFadeMode::OnDemand);
        draft.set_fades(false);
        draft.step(4, false);
        assert_eq!(draft.ui.length.edit.text(), "0.0");
        assert_eq!(draft.value().map(|fades| fades.length_us), Ok(0));
    }

    #[test]
    fn a_rejection_stays_until_the_next_one_and_a_validation_problem_shows_first() {
        let mut draft = open(2_000, EdgeFadeMode::OnDemand);
        draft.reject(CHANGED_WHILE_OPEN);
        assert_eq!(draft.parts().0.problem, Some(CHANGED_WHILE_OPEN));
        draft.step(1, false);
        draft.set_on_demand(false);
        assert_eq!(draft.parts().0.problem, Some(CHANGED_WHILE_OPEN));
        type_length(&mut draft, "x");
        assert_eq!(draft.parts().0.problem, Some(NOT_A_NUMBER));
        type_length(&mut draft, "3");
        assert_eq!(draft.parts().0.problem, Some(CHANGED_WHILE_OPEN));
        draft.reject("again");
        assert_eq!(draft.parts().0.problem, Some("again"));
    }

    fn workbench() -> Workbench {
        let studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("folder"),
            Services::headless(),
        );
        Workbench::from_studio(studio)
    }

    fn draft_of(wb: &Workbench) -> ProjectSettingsDraft {
        ProjectSettingsDraft::new(wb.studio.generation(), wb.project().edge_fades())
    }

    const THREE_MS: EdgeFades = EdgeFades {
        length_us: 3_000,
        mode: EdgeFadeMode::Always,
    };

    #[test]
    fn applying_a_changed_valid_draft_edits_once_closes_and_says_so() {
        let mut wb = workbench();
        let mut draft = draft_of(&wb);
        assert_eq!(wb.project().edge_fades(), EdgeFades::LEGACY);
        type_length(&mut draft, "3");
        assert!(wb.apply_project_settings(&mut draft));
        assert_eq!(wb.project().edge_fades(), THREE_MS);
        assert_eq!(wb.history().undo_len(), 1);
        assert!(wb.studio().is_dirty());
        assert_eq!(wb.status_message().as_deref(), Some(CHANGED));
    }

    #[test]
    fn applying_zero_says_the_fades_are_off() {
        let mut wb = workbench();
        let mut draft = draft_of(&wb);
        draft.set_fades(false);
        assert!(wb.apply_project_settings(&mut draft));
        assert_eq!(wb.project().edge_fades().length_us, 0);
        assert_eq!(wb.project().edge_fades().mode, EdgeFadeMode::Always);
        assert_eq!(wb.status_message().as_deref(), Some(FADES_OFF));
    }

    #[test]
    fn applying_an_unchanged_or_illegal_draft_does_nothing_at_all() {
        let mut wb = workbench();
        let mut draft = draft_of(&wb);
        assert!(!wb.apply_project_settings(&mut draft));
        for text in ["", "abc", "51", "-1"] {
            type_length(&mut draft, text);
            assert!(!wb.apply_project_settings(&mut draft), "{text:?}");
        }
        assert_eq!(wb.project().edge_fades(), EdgeFades::LEGACY);
        assert_eq!(wb.history().undo_len(), 0);
        assert!(!wb.studio().is_dirty());
        assert_eq!(wb.status_message(), None);
        assert_eq!(draft.rejection, None);
    }

    #[test]
    fn a_draft_from_another_generation_is_refused_and_edits_nothing() {
        let mut wb = workbench();
        let later = Generation(wb.studio.generation().0 + 1);
        let mut draft = ProjectSettingsDraft::new(later, wb.project().edge_fades());
        type_length(&mut draft, "3");
        assert!(!wb.apply_project_settings(&mut draft));
        assert_eq!(wb.project().edge_fades(), EdgeFades::LEGACY);
        assert_eq!(wb.history().undo_len(), 0);
        assert_eq!(draft.parts().0.problem, Some(CHANGED_WHILE_OPEN));
        assert_eq!(wb.status_message().as_deref(), Some(CHANGED_WHILE_OPEN));
    }

    #[test]
    fn a_value_changed_elsewhere_while_open_is_refused_and_kept() {
        let mut wb = workbench();
        let mut draft = draft_of(&wb);
        let elsewhere = EdgeFades {
            length_us: 1_500,
            mode: EdgeFadeMode::OnDemand,
        };
        let applied = wb.commit(Command::SetEdgeFades(elsewhere));
        assert!(applied.changed);
        type_length(&mut draft, "3");
        assert!(!wb.apply_project_settings(&mut draft));
        assert!(!wb.apply_project_settings(&mut draft));
        assert_eq!(wb.project().edge_fades(), elsewhere);
        assert_eq!(wb.history().undo_len(), 1);
        assert_eq!(draft.parts().0.problem, Some(CHANGED_WHILE_OPEN));
        let mut reopened = draft_of(&wb);
        assert_eq!(reopened.ui.length.edit.text(), "1.5");
        assert_eq!(reopened.parts().0.problem, None);
    }

    #[test]
    fn a_closed_window_refuses_to_open_or_apply_with_the_reason() {
        let mut wb = Workbench::blank(Services::headless());
        wb.begin_project_settings();
        assert!(wb.modals.overlays.is_empty());
        assert_eq!(wb.dialog(), Dialog::None);
        let reason = "Open a project before changing project settings.";
        assert_eq!(wb.status_message().as_deref(), Some(reason));
        let mut draft = ProjectSettingsDraft::new(Generation(0), EdgeFades::LEGACY);
        type_length(&mut draft, "3");
        assert!(!wb.apply_project_settings(&mut draft));
        assert_eq!(draft.parts().0.problem, Some(reason));
    }

    #[test]
    fn opening_reads_the_current_value_and_never_stacks_a_second_panel() {
        let mut wb = workbench();
        wb.begin_project_settings();
        wb.begin_project_settings();
        assert_eq!(wb.modals.overlays.len(), 1);
        assert_eq!(wb.dialog(), Dialog::ProjectSettings);
        wb.modals.overlays.clear();
        wb.commit(Command::SetEdgeFades(THREE_MS));
        wb.begin_project_settings();
        let Some(Overlay::ProjectSettings(draft)) = wb.modals.overlays.last() else {
            panic!("the panel is open");
        };
        assert_eq!(draft.ui.length.edit.text(), "3.0");
        assert_eq!(draft.opened, THREE_MS);
    }
}
