use purloom_gfx::Rect;
use purloom_ui::{MenuState, ToastKind, Toasts, WidgetId, MAX_MENU_ITEMS};

mod common;
mod shell_rig;
use common::SplitMix64;
use shell_rig::{finite, menu_items, numbers, p, r, random_events, random_size, script, Rig};

const MENU: WidgetId = WidgetId::new("menu");
const BAR: WidgetId = WidgetId::new("bar");
const DROP: WidgetId = WidgetId::new("drop");
const DIALOG: WidgetId = WidgetId::new("dialog");
const TITLES: [&str; 3] = ["File", "Edit", "View"];
const CORNERS: &str = "0 10.5 -300 1e12 NaN inf -inf 3.4028235e38 399";
const SHAPES: &str = ";Open;-Disabled;*Checked@F2;~Snap@Ctrl+G|;导入音频…;-Quit|;A label long enough to be cut by the popup width limit of three hundred sixty pixels";

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

#[test]
fn a_seeded_sweep_of_every_widget_never_panics_stays_finite_and_inside_the_window() {
    let mut random = SplitMix64(0x5EED_F2A1);
    let (corners, shapes): (Vec<f32>, Vec<&str>) = (numbers(CORNERS), SHAPES.split(';').collect());
    let (mut shown, mut now, mut opened) = (0, 0., (0, 0));
    for round in 0..40 {
        let tame = round % 2 == 1;
        let size = random_size(&mut random, round);
        let count = random.below(if round % 5 == 0 { 101 } else { 12 });
        let spec: Vec<&str> = (0..count)
            .map(|_| shapes[random.below(shapes.len())])
            .collect();
        let items = menu_items(&spec);
        let mut rig = Rig::new(size);
        let mut state = MenuState {
            open: true,
            ..MenuState::default()
        };
        let (mut open, mut other, mut toasts) = (None, MenuState::default(), Toasts::default());
        let window = r(
            0.,
            0.,
            size.0.min(1_000_000) as f32,
            size.1.min(1_000_000) as f32,
        );
        for _ in 0..8 {
            let c: Vec<f32> = (0..10)
                .map(|_| corners[random.below(corners.len())])
                .collect();
            let (rect, anchor) = match tame {
                true => (r(10., 10., 200., 28.), r(10., 60., 150., 24.)),
                false => (r(c[0], c[1], c[2], c[8]), r(c[5], c[6], c[7], c[9])),
            };
            let mut events = random_events(&mut random, size);
            if random.below(2) == 0 {
                let aim = [rect, anchor][random.below(2)];
                let click = format!("click@{},{}", aim.x + 4., aim.y + 4.);
                events.extend(script(&click, &|_| p(0., 0.)).remove(0));
            }
            now += random.below(3000) as f64 / 500.;
            let clock = [now, now, f64::NAN, f64::INFINITY][random.below(4)];
            let (kind, born) = (ToastKind::Error, [now, f64::NAN, 1e9][random.below(3)]);
            toasts.push("Error: the file could not be written", kind, born);
            state.anchor = anchor;
            state.open &= !tame;
            let (modal, asked) = (!tame && random.below(3) == 0, (c[3], c[4]));
            let (response, content) = rig.frame_at(clock, &events, |ui| {
                let content = modal.then(|| {
                    let content = ui.begin_modal(DIALOG, "Sweep ✓ 导入", asked);
                    ui.end_modal();
                    content
                });
                ui.toasts(&mut toasts);
                ui.menu_bar(BAR, rect, &TITLES, &mut open);
                ui.dropdown(DROP, anchor, "Stereo", &items, &mut other);
                (ui.menu(MENU, &items, &mut state), content)
            });
            let popups = rig.popups();
            let fits = popups.iter().all(|r| inside(*r, window));
            let boxed = content.is_none_or(|content| inside(content, popups[0]));
            assert!(
                rig.commands.iter().all(finite) && fits,
                "round {round}: {popups:?}"
            );
            assert!(boxed && toasts.len() <= 3, "round {round}");
            shown += popups.len();
            opened = (
                opened.0 + open.is_some() as u32,
                opened.1 + other.open as u32,
            );
            for row in [response.chosen, state.highlighted].into_iter().flatten() {
                let valid = row < count.min(MAX_MENU_ITEMS) && items[row].enabled;
                assert!(valid, "round {round}");
            }
            if !state.open {
                assert!(state.highlighted.is_none());
                state.open = !tame && random.below(2) == 0;
            }
        }
    }
    assert!(
        shown > 100 && opened.0 > 10 && opened.1 > 10,
        "{shown} {opened:?}"
    );
}
