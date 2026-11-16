use purloom_gfx::Point;

use crate::{Interaction, Ui};

use super::gesture::finite;
use super::hold::{drive, Held, Step, Taps};
use super::layout::ArrangementLayout;
use super::model::{ArrangementAction, ArrangementState, ArrangementView};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RulerPress {
    held: Held,
    travel: Point,
}

impl RulerPress {
    fn pan(&mut self, to: Option<Point>, drag: Point) -> Point {
        let was = self.held.began;
        self.held.follow(to);
        let sum = Point::new(self.travel.x + drag.x, self.travel.y + drag.y);
        if !self.held.began {
            self.travel = sum;
            Point::default()
        } else if was {
            drag
        } else {
            sum
        }
    }
}

pub(super) fn run(
    ui: &Ui,
    view: &ArrangementView,
    layout: &ArrangementLayout,
    state: &mut ArrangementState,
    touch: &Interaction,
) -> (Point, Option<ArrangementAction>) {
    let taps = Taps::scan(ui.events(), layout.ruler);
    let (mut drag, mut click) = (Point::default(), None);
    drive(
        &mut state.ruler,
        touch,
        ui.pointer().and_then(finite),
        &taps,
        |held, step| match (held, step) {
            (None, Step::Press(at)) => Some(RulerPress {
                held: Held::new(at),
                travel: Point::default(),
            }),
            (Some(mut press), Step::Hold(to)) => {
                drag = press.pan(to, touch.drag);
                Some(press)
            }
            (Some(mut press), Step::Release(to)) => {
                drag = press.pan(to, touch.drag);
                if !press.held.began {
                    let px = f64::from(press.held.seen.x) - f64::from(layout.rows.x);
                    click = Some(ArrangementAction::SetPlayStart {
                        tick: view.viewport.px_to_tick(px),
                    });
                }
                None
            }
            _ => None,
        },
    );
    (drag, click)
}
