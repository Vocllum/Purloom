mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Point, Rect};
use purloom_ui::views::{LayoutAction, LayoutView, SlotView, SpareView};

const AREA: Rect = Rect::new(0.0, 0.0, 900.0, 260.0);

fn slot(label: &str, available: bool) -> SlotView {
    SlotView {
        label: label.to_owned(),
        target: format!("Node / {label}"),
        available,
    }
}

fn spare(label: &str) -> SpareView {
    SpareView {
        label: label.to_owned(),
        target: String::new(),
    }
}

fn draw(rig: &mut Rig, view: &LayoutView, events: &[purloom_ui::Event]) -> Vec<LayoutAction> {
    rig.frame(events, |ui| ui.panel_layout(AREA, view)).0
}

fn click(rig: &mut Rig, view: &LayoutView, point: Point) -> Vec<LayoutAction> {
    draw(rig, view, &[purloom_ui::Event::PointerMoved(point)]);
    let modifiers = purloom_ui::Modifiers::default();
    let mut all = draw(
        rig,
        view,
        &[purloom_ui::Event::PointerPressed {
            at: point,
            modifiers,
        }],
    );
    all.extend(draw(
        rig,
        view,
        &[purloom_ui::Event::PointerReleased { at: point }],
    ));
    all.extend(draw(rig, view, &[]));
    all
}

fn buttons(index: usize) -> (Point, Point, Point) {
    let card_x = AREA.x + index as f32 * (150.0 + 8.0);
    let y = AREA.y + 78.0 - 8.0 - 12.0;
    (
        at(card_x + 8.0 + 12.0, y),
        at(card_x + 8.0 + 24.0 + 4.0 + 12.0, y),
        at(card_x + 8.0 + 2.0 * (24.0 + 4.0) + 12.0, y),
    )
}

#[test]
fn the_cards_report_move_and_remove_and_the_ends_cannot_move_outward() {
    let mut rig = Rig::sized((900, 260));
    let slots = [
        slot("Cutoff", true),
        slot("Attack", true),
        slot("Release", true),
    ];
    let view = LayoutView {
        slots: &slots,
        spare: &[],
        has_panel: true,
    };
    draw(&mut rig, &view, &[]);
    let (left, remove, right) = buttons(1);
    assert_eq!(
        click(&mut rig, &view, left),
        vec![LayoutAction::Move {
            slot: 1,
            forward: false
        }]
    );
    assert_eq!(
        click(&mut rig, &view, remove),
        vec![LayoutAction::Remove(1)]
    );
    assert_eq!(
        click(&mut rig, &view, right),
        vec![LayoutAction::Move {
            slot: 1,
            forward: true
        }]
    );
    let (first_left, _, _) = buttons(0);
    assert!(click(&mut rig, &view, first_left).is_empty());
    let (_, _, last_right) = buttons(2);
    assert!(click(&mut rig, &view, last_right).is_empty());
}

#[test]
fn spare_parameters_add_back_and_a_missing_panel_offers_creation() {
    let mut rig = Rig::sized((900, 260));
    let slots = [slot("Cutoff", true)];
    let spares = [spare("Attack"), spare("Release")];
    let view = LayoutView {
        slots: &slots,
        spare: &spares,
        has_panel: true,
    };
    draw(&mut rig, &view, &[]);
    let y = AREA.y + 78.0 + 8.0 + 4.0 + 15.0 + 4.0 + 13.0;
    let add = click(&mut rig, &view, at(AREA.x + 40.0, y));
    assert_eq!(add, vec![LayoutAction::Add(0)]);

    let none = LayoutView {
        slots: &[],
        spare: &spares,
        has_panel: false,
    };
    draw(&mut rig, &none, &[]);
    let create = click(
        &mut rig,
        &none,
        at(AREA.x + 80.0, AREA.y + 20.0 + 8.0 + 14.0),
    );
    assert_eq!(create, vec![LayoutAction::Create]);
}

#[test]
fn a_missing_target_is_marked_and_hostile_sizes_do_not_panic() {
    let mut rig = Rig::sized((900, 260));
    let slots: Vec<SlotView> = (0..300)
        .map(|i| slot(&"w".repeat(i % 90), i % 3 != 0))
        .collect();
    let spares: Vec<SpareView> = (0..200).map(|i| spare(&"s".repeat(i % 70))).collect();
    let view = LayoutView {
        slots: &slots,
        spare: &spares,
        has_panel: true,
    };
    draw(&mut rig, &view, &[]);
    for (width, height) in [(1_u32, 1_u32), (50, 30), (300, 90)] {
        let mut small = Rig::sized((width, height));
        let area = Rect::new(0.0, 0.0, width as f32, height as f32);
        small.frame(&[], |ui| ui.panel_layout(area, &view));
    }
}
