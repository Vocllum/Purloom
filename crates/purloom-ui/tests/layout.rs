use purloom_gfx::Rect;
use purloom_ui::layout::{
    column, inset, row, split_bottom, split_left, split_right, split_top, Size,
};

#[test]
fn rows_give_fixed_cells_their_size_and_share_the_rest_by_weight() {
    let cells = row(
        Rect::new(0.0, 5.0, 100.0, 10.0),
        &[Size::Fixed(20.0), Size::Fill(1.0), Size::Fill(3.0)],
        4.0,
    );
    assert_eq!(
        cells,
        vec![
            Rect::new(0.0, 5.0, 20.0, 10.0),
            Rect::new(24.0, 5.0, 18.0, 10.0),
            Rect::new(46.0, 5.0, 54.0, 10.0),
        ]
    );
}

#[test]
fn fractional_shares_round_to_contiguous_whole_pixels() {
    let cells = row(Rect::new(10.0, 0.0, 100.0, 4.0), &[Size::Fill(1.0); 3], 0.0);
    let widths: Vec<f32> = cells.iter().map(|cell| cell.width).collect();
    assert_eq!(widths, vec![33.0, 34.0, 33.0]);
    assert_eq!(cells[0].right(), cells[1].x);
    assert_eq!(cells[1].right(), cells[2].x);
    assert_eq!(cells[2].right(), 110.0);
}

#[test]
fn fill_cells_collapse_when_fixed_cells_overflow() {
    let cells = column(
        Rect::new(0.0, 0.0, 8.0, 30.0),
        &[Size::Fixed(20.0), Size::Fill(1.0), Size::Fixed(20.0)],
        2.0,
    );
    assert_eq!(cells[0], Rect::new(0.0, 0.0, 8.0, 20.0));
    assert_eq!(cells[1], Rect::new(0.0, 22.0, 8.0, 0.0));
    assert_eq!(cells[2], Rect::new(0.0, 24.0, 8.0, 20.0));
    assert!(row(Rect::new(0.0, 0.0, 10.0, 10.0), &[], 4.0).is_empty());
}

#[test]
fn insets_shrink_symmetrically_and_never_go_negative() {
    assert_eq!(
        inset(Rect::new(0.0, 0.0, 20.0, 10.0), 4.0, 2.0),
        Rect::new(4.0, 2.0, 12.0, 6.0)
    );
    assert_eq!(
        inset(Rect::new(0.0, 0.0, 20.0, 10.0), 15.0, 2.0),
        Rect::new(10.0, 2.0, 0.0, 6.0)
    );
}

#[test]
fn splits_take_from_the_named_edge_and_clamp() {
    let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
    assert_eq!(
        split_left(rect, 30.0),
        (
            Rect::new(0.0, 0.0, 30.0, 50.0),
            Rect::new(30.0, 0.0, 70.0, 50.0)
        )
    );
    assert_eq!(
        split_right(rect, 30.0),
        (
            Rect::new(70.0, 0.0, 30.0, 50.0),
            Rect::new(0.0, 0.0, 70.0, 50.0)
        )
    );
    assert_eq!(
        split_top(rect, 10.0),
        (
            Rect::new(0.0, 0.0, 100.0, 10.0),
            Rect::new(0.0, 10.0, 100.0, 40.0)
        )
    );
    assert_eq!(
        split_bottom(rect, 10.0),
        (
            Rect::new(0.0, 40.0, 100.0, 10.0),
            Rect::new(0.0, 0.0, 100.0, 40.0)
        )
    );
    assert_eq!(split_left(rect, 500.0).1.width, 0.0);
    assert_eq!(split_bottom(rect, -5.0).0.height, 0.0);
}
