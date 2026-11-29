use purloom_gfx::{Command, Rect};

use crate::layout::{inset, row, split_bottom, split_right, split_top, tidy, Size};
use crate::theme::{
    CONTROL_COMPACT, CONTROL_PRIMARY, CONTROL_STANDARD, MODAL_TITLE_HEIGHT, SPACE_1, SPACE_2,
    SPACE_3, SPACE_4, TEXT_11, TEXT_12, TEXT_13,
};
use crate::{
    Align, ButtonKind, Event, FieldResponse, Icon, Key, Material, TextField, Ui, WidgetId,
};

const WIDTH: f32 = 480.0;
const FOOTER: f32 = 56.0;
const SECTION: f32 = 16.0;
const NOTE: f32 = 16.0;
const INDENT: f32 = SPACE_3;
const TOGGLE_WIDTH: f32 = 216.0;
const LABEL_WIDTH: f32 = 168.0;
const FIELD_WIDTH: f32 = 72.0;
const UNIT_WIDTH: f32 = 24.0;
const BUTTON_WIDTH: f32 = 96.0;
const LENGTH: u64 = 32;
const FADES: u64 = 33;
const ON_DEMAND: u64 = 34;
const CANCEL: u64 = 35;
const APPLY: u64 = 36;
const CLOSE: u64 = 37;
const SKIP_HELP: &str = "Edges below -72 dBFS are left alone, so hits keep their attack.";
const SCOPE_HELP: &str =
    "Applies to clip edges in the arrangement. Launcher loops use at most 4.0 ms.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectSettingsView<'a> {
    pub fades_on: bool,
    pub on_demand: bool,
    pub legacy: Option<&'a str>,
    pub problem: Option<&'a str>,
    pub can_apply: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectSettingsState {
    pub length: TextField,
    wheel: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectSettingsAction {
    Fades(bool),
    OnDemand(bool),
    /// Whole wheel notches over the length field, positive when scrolled up; `fine` is Shift.
    Step {
        steps: i32,
        fine: bool,
    },
    Apply,
    Cancel,
}

struct Rows {
    section: Rect,
    fades: Rect,
    legacy: Option<Rect>,
    label: Rect,
    field: Rect,
    unit: Rect,
    problem: Rect,
    skip: Rect,
    skip_help: Rect,
    scope_help: Rect,
    bottom: f32,
}

fn plan(inner: Rect, legacy: bool, skip_help: f32, scope_help: f32) -> Rows {
    let mut y = inner.y;
    let mut take = |height: f32, gap: f32| {
        let rect = Rect::new(inner.x, y, inner.width, height);
        y += height + gap;
        rect
    };
    let section = take(SECTION, SPACE_2);
    let fades = take(CONTROL_STANDARD, SPACE_2);
    let legacy = legacy.then(|| take(NOTE, SPACE_1));
    let length = take(CONTROL_STANDARD, SPACE_1);
    let problem = take(NOTE, SPACE_2);
    let skip = take(CONTROL_STANDARD, SPACE_1);
    let skip_help = take(skip_help, SPACE_2);
    let scope_help = take(scope_help, 0.0);
    let field_x = length.x + LABEL_WIDTH;
    Rows {
        section,
        fades: Rect::new(
            fades.x,
            fades.y,
            TOGGLE_WIDTH.min(fades.width),
            fades.height,
        ),
        legacy,
        label: Rect::new(length.x, length.y, LABEL_WIDTH, length.height),
        field: Rect::new(field_x, length.y, FIELD_WIDTH, length.height),
        unit: Rect::new(
            field_x + FIELD_WIDTH + SPACE_2,
            length.y,
            UNIT_WIDTH,
            length.height,
        ),
        problem,
        skip: Rect::new(skip.x, skip.y, TOGGLE_WIDTH.min(skip.width), skip.height),
        skip_help: Rect::new(
            skip_help.x + SPACE_4,
            skip_help.y,
            (skip_help.width - SPACE_4).max(0.0),
            skip_help.height,
        ),
        scope_help,
        bottom: y,
    }
}

impl Ui {
    pub fn project_settings_dialog(
        &mut self,
        id: WidgetId,
        view: &ProjectSettingsView,
        state: &mut ProjectSettingsState,
    ) -> Option<ProjectSettingsAction> {
        let length_id = id.child(LENGTH);
        let opening = self.region(id.child(CANCEL)).is_none();
        let room = (self.size().0 as f32 - 2.0 * SPACE_4).clamp(0.0, WIDTH);
        let inner_width = (room - 2.0 * SPACE_4 - 2.0 * INDENT).max(1.0);
        let skip_help = self.paragraph_height(inner_width - SPACE_4, SKIP_HELP, TEXT_11);
        let scope_help = self.paragraph_height(inner_width, SCOPE_HELP, TEXT_11);
        let measure = Rect::new(0.0, 0.0, inner_width, 0.0);
        let body = plan(measure, view.legacy.is_some(), skip_help, scope_help).bottom;
        let height = MODAL_TITLE_HEIGHT + SPACE_2 + 1.0 + 2.0 * SPACE_2 + body + FOOTER + SPACE_4;
        let content = self.begin_modal(id, "Project Settings", (WIDTH, height));
        if opening && view.fades_on {
            self.focus(length_id);
            state.length.edit.select_all();
        }
        let mut action = None;
        let head = Rect::new(
            content.x - SPACE_4,
            content.y - MODAL_TITLE_HEIGHT,
            content.width + 2.0 * SPACE_4,
            MODAL_TITLE_HEIGHT,
        );
        let close = Rect::new(
            head.right() - SPACE_3 - CONTROL_COMPACT,
            head.y + (head.height - CONTROL_COMPACT) / 2.0,
            CONTROL_COMPACT,
            CONTROL_COMPACT,
        );
        if self
            .icon_button(id.child(CLOSE), close, Icon::Close)
            .clicked
        {
            action = Some(ProjectSettingsAction::Cancel);
        }
        let (footer, rest) = split_bottom(content, FOOTER);
        let (gap, body) = split_top(rest, SPACE_2 + 1.0);
        let border = self.theme().palette.border_subtle;
        for y in [gap.bottom() - 1.0, footer.y] {
            self.scene().push(Command::Rect {
                rect: Rect::new(content.x - SPACE_4, y, content.width + 2.0 * SPACE_4, 1.0),
                radius: 0.0,
                color: border,
            });
        }
        let body = inset(body, INDENT, SPACE_2);
        let rows = plan(
            Rect::new(body.x, body.y, body.width, 0.0),
            view.legacy.is_some(),
            skip_help,
            scope_help,
        );
        let (reply, chosen) = self.fade_rows(id, &rows, view, state);
        action = action.or(chosen);
        let footer = inset(footer, 0.0, SPACE_3);
        let (buttons, _) = split_right(footer, 2.0 * BUTTON_WIDTH + SPACE_2);
        let cells = row(
            buttons,
            &[Size::Fixed(BUTTON_WIDTH), Size::Fixed(BUTTON_WIDTH)],
            SPACE_2,
        );
        let cells: Vec<Rect> = cells
            .iter()
            .map(|cell| {
                Rect::new(
                    cell.x,
                    cell.y + (cell.height - CONTROL_PRIMARY) / 2.0,
                    cell.width,
                    CONTROL_PRIMARY,
                )
            })
            .collect();
        if self
            .action_button(
                id.child(CANCEL),
                cells[0],
                "Cancel",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            action = Some(ProjectSettingsAction::Cancel);
        }
        if self
            .action_button(
                id.child(APPLY),
                cells[1],
                "Apply",
                ButtonKind::Primary,
                view.can_apply,
            )
            .clicked
        {
            action = Some(ProjectSettingsAction::Apply);
        }
        let pressed = self.events().iter().any(|event| {
            matches!(
                event,
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    repeat: false,
                    ..
                }
            )
        });
        let entered = pressed && (!reply.focused || reply.submitted);
        if action.is_none() && entered && !opening {
            action = Some(ProjectSettingsAction::Apply);
        }
        let dismissed = self.end_modal();
        if action.is_none() && dismissed {
            action = Some(ProjectSettingsAction::Cancel);
        }
        action
    }

    fn fade_rows(
        &mut self,
        id: WidgetId,
        rows: &Rows,
        view: &ProjectSettingsView,
        state: &mut ProjectSettingsState,
    ) -> (FieldResponse, Option<ProjectSettingsAction>) {
        let p = self.theme().palette;
        let mut action = None;
        self.label(
            rows.section,
            "Fades",
            TEXT_12.medium(),
            p.text_primary,
            Align::Start,
        );
        if self
            .toggle(
                id.child(FADES),
                rows.fades,
                "Create fades at clip edges",
                view.fades_on,
            )
            .clicked
        {
            action = Some(ProjectSettingsAction::Fades(!view.fades_on));
        }
        if let (Some(rect), Some(text)) = (rows.legacy, view.legacy) {
            self.label(rect, text, TEXT_11, p.text_muted, Align::Start);
        }
        let ink = if view.fades_on {
            p.text_secondary
        } else {
            p.text_disabled
        };
        self.label(
            rows.label,
            "Default fade length",
            TEXT_12,
            ink,
            Align::Start,
        );
        self.label(rows.unit, "ms", TEXT_12, ink, Align::Start);
        let mut reply = FieldResponse::default();
        if view.fades_on {
            reply = self.text_field(id.child(LENGTH), rows.field, &mut state.length);
            if let Some(step) = self.length_step(id.child(LENGTH), rows.field, state) {
                action = Some(step);
            }
        } else {
            self.static_length(id, rows.field, state);
        }
        if let Some(text) = view.problem {
            self.label(rows.problem, text, TEXT_12, p.accent_record, Align::Start);
        }
        if view.fades_on {
            if self
                .toggle(
                    id.child(ON_DEMAND),
                    rows.skip,
                    "Skip fades on silent edges",
                    view.on_demand,
                )
                .clicked
            {
                action = Some(ProjectSettingsAction::OnDemand(!view.on_demand));
            }
        } else {
            self.label(
                inset(rows.skip, SPACE_3, 0.0),
                "Skip fades on silent edges",
                TEXT_12.medium(),
                p.text_disabled,
                Align::Start,
            );
        }
        let help = if view.fades_on {
            p.text_muted
        } else {
            p.text_disabled
        };
        self.paragraph(rows.skip_help, SKIP_HELP, TEXT_11, help);
        self.paragraph(rows.scope_help, SCOPE_HELP, TEXT_11, p.text_muted);
        (reply, action)
    }

    fn static_length(&mut self, id: WidgetId, field: Rect, state: &mut ProjectSettingsState) {
        if self.has_focus(id.child(LENGTH)) {
            self.focus(id);
        }
        state.length.edit.focus_lost();
        state.wheel = 0.0;
        let disabled = self.theme().palette.text_disabled;
        self.panel(field, Material::Recessed);
        self.label(
            inset(field, SPACE_2, 0.0),
            "0.0",
            TEXT_13,
            disabled,
            Align::Start,
        );
    }

    fn length_step(
        &mut self,
        length_id: WidgetId,
        field: Rect,
        state: &mut ProjectSettingsState,
    ) -> Option<ProjectSettingsAction> {
        let field = tidy(field);
        let touch = self.interact(length_id, field);
        if !self.pointer().is_some_and(|at| field.contains(at)) {
            state.wheel = 0.0;
            return None;
        }
        let lines = if touch.wheel.is_finite() {
            touch.wheel
        } else {
            0.0
        };
        if lines * state.wheel < 0.0 {
            state.wheel = 0.0;
        }
        state.wheel += lines;
        let steps = state.wheel.trunc();
        state.wheel -= steps;
        let fine = self.events().iter().rev().find_map(|event| match event {
            Event::Wheel { at, modifiers, .. } if field.contains(*at) => Some(modifiers.shift),
            _ => None,
        });
        (steps != 0.0).then(|| ProjectSettingsAction::Step {
            steps: steps as i32,
            fine: fine.unwrap_or(false),
        })
    }
}
