use purloom_ui::views::{
    preview_volume_db, preview_volume_position, preview_volume_text, PREVIEW_VOLUME_FLOOR_DB,
};
use purloom_ui::{FINE_WHEEL_STEP, WHEEL_STEP};

const NAN: f32 = f32::NAN;
const FIRST_FINITE_POSITION: f32 = 0.01;

#[test]
fn the_slider_is_minus_infinity_at_the_left_end_and_runs_linearly_from_minus_48_to_0_db() {
    assert_eq!(PREVIEW_VOLUME_FLOOR_DB, -48.0);
    assert_eq!(preview_volume_db(0.0), f32::NEG_INFINITY);
    assert_eq!(preview_volume_db(FIRST_FINITE_POSITION), -48.0);
    assert_eq!(preview_volume_db(1.0), 0.0);
    for (fraction, db) in [(0.01, -47.52), (0.5, -24.0), (0.75, -12.0)] {
        let position = FIRST_FINITE_POSITION + fraction * (1.0 - FIRST_FINITE_POSITION);
        assert!((preview_volume_db(position) - db).abs() < 1.0e-3);
    }
    let off_boundary = FIRST_FINITE_POSITION - FINE_WHEEL_STEP / 4.0;
    for position in [
        f32::MIN_POSITIVE,
        0.005,
        0.0095,
        off_boundary - f32::EPSILON,
    ] {
        assert_eq!(preview_volume_db(position), f32::NEG_INFINITY);
    }
    assert_eq!(preview_volume_db(off_boundary), -48.0);
    assert!(preview_volume_db(1.0).is_sign_positive());
}

fn scroll_position(position: f32, half_lines: usize, signed_step: f32) -> f32 {
    (position + (half_lines as f32 / 2.0) * signed_step).clamp(0.0, 1.0)
}

#[test]
fn all_half_tick_positions_keep_the_same_wheel_result_in_every_frame_partition() {
    for half_tick in 0..=2000 {
        let start = half_tick as f32 / 2000.0;
        for signed_step in [WHEEL_STEP, -WHEEL_STEP, FINE_WHEEL_STEP, -FINE_WHEEL_STEP] {
            let mut reached = vec![vec![start]];
            for half_lines in 1..=20 {
                let mut split_positions = Vec::new();
                for (prefix, positions) in reached.iter().enumerate() {
                    for &position in positions {
                        let next = scroll_position(position, half_lines - prefix, signed_step);
                        if !split_positions.contains(&next) {
                            split_positions.push(next);
                        }
                    }
                }
                let merged = scroll_position(start, half_lines, signed_step);
                let merged_db = preview_volume_db(merged);
                for &split in &split_positions {
                    assert!(
                        (split - merged).abs() <= 1.0e-6,
                        "{start}, {half_lines} half lines at {signed_step}: {split} vs {merged}"
                    );
                    let split_db = preview_volume_db(split);
                    assert!(
                        (merged_db.is_finite() && split_db.is_finite())
                            || (merged_db == f32::NEG_INFINITY && split_db == f32::NEG_INFINITY),
                        "{start}, {half_lines} half lines at {signed_step}: {split_db} vs {merged_db}"
                    );
                }
                reached.push(split_positions);
            }
        }
    }
}

#[test]
fn a_position_outside_the_slider_never_goes_below_the_end_or_above_0_db() {
    assert_eq!(preview_volume_db(1.5), 0.0);
    assert_eq!(preview_volume_db(f32::INFINITY), 0.0);
    assert_eq!(preview_volume_db(-0.5), f32::NEG_INFINITY);
    assert_eq!(preview_volume_db(f32::NEG_INFINITY), f32::NEG_INFINITY);
    assert_eq!(preview_volume_db(NAN), f32::NEG_INFINITY);
}

#[test]
fn a_level_has_one_position_and_there_is_no_gain_above_0_db() {
    assert_eq!(preview_volume_position(0.0), 1.0);
    assert_eq!(preview_volume_position(-48.0), FIRST_FINITE_POSITION);
    assert_eq!(preview_volume_position(f32::NEG_INFINITY), 0.0);
    assert_eq!(preview_volume_position(-1.0e9), FIRST_FINITE_POSITION);
    assert_eq!(preview_volume_position(NAN), 0.0);
    assert_eq!(preview_volume_position(6.0), 1.0);
    assert_eq!(preview_volume_position(f32::INFINITY), 1.0);
}

#[test]
fn the_position_and_the_level_map_back_to_each_other() {
    for position in [0.0, FIRST_FINITE_POSITION, 0.125, 0.25, 0.5, 0.75, 0.9, 1.0] {
        let back = preview_volume_position(preview_volume_db(position));
        assert!((back - position).abs() < 1.0e-6, "{position} {back}");
    }
    for db in [f32::NEG_INFINITY, -48.0, -47.5, -36.0, -12.0, -0.5, 0.0] {
        let back = preview_volume_db(preview_volume_position(db));
        assert!(back == db || (back - db).abs() < 1.0e-4, "{db} {back}");
    }
}

#[test]
fn the_value_reads_like_the_track_volume_and_a_mute_wins_over_any_level() {
    assert_eq!(preview_volume_text(0.0, false), "+0.0 dB");
    assert_eq!(preview_volume_text(-0.0, false), "+0.0 dB");
    assert_eq!(preview_volume_text(-12.0, false), "-12.0 dB");
    assert_eq!(preview_volume_text(-47.52, false), "-47.5 dB");
    assert_eq!(preview_volume_text(-0.48, false), "-0.5 dB");
    assert_eq!(preview_volume_text(-48.0, false), "-48.0 dB");
    assert_eq!(preview_volume_text(f32::NEG_INFINITY, false), "-inf dB");
    assert_eq!(preview_volume_text(NAN, false), "-inf dB");
    for db in [0.0, -12.0, f32::NEG_INFINITY, NAN] {
        assert_eq!(preview_volume_text(db, true), "Muted");
    }
}

#[test]
fn a_level_outside_the_range_is_shown_at_the_nearest_end() {
    assert_eq!(preview_volume_text(6.0, false), "+0.0 dB");
    assert_eq!(preview_volume_text(f32::INFINITY, false), "+0.0 dB");
    assert_eq!(preview_volume_text(-60.0, false), "-48.0 dB");
}
