mod editor_common;
mod workbench_common;

use editor_common::{empty, marquee, mods, project, scene, Rig, ALT, CTRL, META, NONE, SHIFT};
use purloom_core::{ClipId, Command, Tick, MAX_TIME};

fn ids(clips: &[ClipId]) -> Vec<u64> {
    clips.iter().map(|id| id.0).collect()
}

#[test]
fn every_modifier_combination_of_a_click_follows_the_rule_on_both_platforms() {
    for mac in [false, true] {
        for bits in 0..16_u8 {
            let held = mods(bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
            let (mut rig, [c1, c2, ..]) = scene();
            rig.ctx.mac = mac;
            rig.click(c1, NONE);
            rig.click(c2, SHIFT);
            rig.click(c1, held);
            let expected = match (if mac { held.meta } else { held.control }, held.shift) {
                (true, _) => vec![c2],
                (false, true) => vec![c1, c2],
                (false, false) => vec![c1],
            };
            assert_eq!(rig.selected(), ids(&expected), "{held:?} mac {mac}");
        }
    }
}

#[test]
fn the_play_start_moves_for_a_selection_of_exactly_one_clip_and_not_when_toggling_off() {
    let (mut rig, [c1, c2, c3, c4]) = scene();
    assert_eq!(rig.editor.play_start(), Tick(0));
    rig.click(c2, NONE);
    assert_eq!(rig.editor.play_start(), Tick(3_840));
    rig.click(c4, SHIFT);
    assert_eq!(rig.editor.play_start(), Tick(3_840));
    rig.editor.set_play_start(1_234.0);
    rig.click(c4, CTRL);
    assert_eq!(
        (rig.selected(), rig.editor.play_start()),
        (ids(&[c2]), Tick(1_234))
    );
    rig.click(c2, CTRL);
    assert!(rig.selected().is_empty());
    rig.click(c4, CTRL);
    assert_eq!(rig.editor.play_start(), Tick(4_001));
    rig.click(c3, SHIFT);
    assert_eq!(
        (rig.selected(), rig.editor.play_start()),
        (ids(&[c3, c4]), Tick(4_001))
    );
    rig.click(c1, NONE);
    assert_eq!(rig.editor.play_start(), Tick(960));
}

#[test]
fn a_click_on_empty_space_clears_unless_shift_or_the_primary_key_is_held() {
    for (held, mac, cleared) in [
        (NONE, false, true),
        (ALT, false, true),
        (META, false, true),
        (SHIFT, false, false),
        (CTRL, false, false),
        (CTRL, true, true),
        (META, true, false),
    ] {
        let (mut rig, [c1, _, c3, _]) = scene();
        rig.ctx.mac = mac;
        rig.click(c1, NONE);
        rig.click(c3, SHIFT);
        rig.editor.set_play_start(77.0);
        rig.act(empty(held));
        let kept = if cleared { vec![] } else { ids(&[c1, c3]) };
        assert_eq!(rig.selected(), kept, "{held:?} mac {mac}");
        assert_eq!(rig.editor.play_start(), Tick(77));
    }
}

#[test]
fn selecting_clips_and_selecting_a_track_exclude_each_other() {
    let (mut rig, [c1, c2, ..]) = scene();
    let track = rig.project.tracks()[1].id;
    rig.click(c1, NONE);
    rig.editor.select_track(track);
    assert!(rig.selected().is_empty() && rig.editor.selection().tracks.len() == 1);
    rig.click(c2, SHIFT);
    assert_eq!(rig.selected(), ids(&[c2]));
    assert!(rig.editor.selection().tracks.is_empty());
    rig.editor.select_track(track);
    rig.act(marquee((9_000.0, 9_100.0), (0, 2), SHIFT));
    assert_eq!(rig.editor.selection().tracks.len(), 1);
    rig.act(marquee((0.0, 1_000.0), (0, 0), SHIFT));
    assert_eq!(rig.selected(), ids(&[c1]));
    assert!(rig.editor.selection().tracks.is_empty());
    rig.editor.select_track(track);
    rig.act(empty(NONE));
    assert_eq!(*rig.editor.selection(), Default::default());
    for held in [NONE, CTRL] {
        rig.editor.select_track(track);
        rig.click(c1, held);
        assert!(rig.editor.selection().tracks.is_empty() && rig.selected() == ids(&[c1]));
    }
}

#[test]
fn marquee_selects_the_clips_that_overlap_the_half_open_interval_in_the_row_range() {
    let (mut rig, [c1, c2, c3, c4]) = scene();
    for (ticks, rows, expected) in [
        ((1_000.0, 1_500.0), (0, 0), vec![c1]),
        ((1_000.0, 1_500.0), (0, 1), vec![c1]),
        ((1_500.0, 2_000.0), (0, 1), vec![c1, c3]),
        ((1_920.0, 2_000.0), (0, 0), vec![]),
        ((1_920.0, 2_000.0), (1, 1), vec![c3]),
        ((0.0, 960.0), (0, 2), vec![]),
        ((959.5, 960.5), (0, 0), vec![c1]),
        ((900.0, 960.25), (0, 0), vec![c1]),
        ((1_919.75, 2_000.0), (0, 0), vec![c1]),
        ((1_500.5, 1_500.5), (0, 2), vec![]),
        ((2_000.0, 1_500.0), (1, 0), vec![c1, c3]),
        (
            (f64::NEG_INFINITY, f64::INFINITY),
            (2, 0),
            vec![c1, c2, c3, c4],
        ),
        ((0.0, 9_000.0), (0, 99), vec![c1, c2, c3, c4]),
        ((0.0, 9_000.0), (5, 9), vec![]),
        ((1_500.0, 1_500.0), (0, 2), vec![]),
        ((-50.0, -1.0), (0, 2), vec![]),
    ] {
        rig.act(marquee(ticks, rows, NONE));
        assert_eq!(rig.selected(), ids(&expected), "{ticks:?} {rows:?}");
    }
}

#[test]
fn a_project_without_tracks_has_nothing_to_select() {
    let (bare, ..) = project(48_000, 480_000, 0);
    let mut rig = Rig::new(bare);
    for rows in [(0, 0), (0, 3), (2, 0)] {
        rig.act(marquee((0.0, 1_000.0), rows, NONE));
        rig.act(marquee((f64::NEG_INFINITY, f64::INFINITY), rows, SHIFT));
        assert!(rig.selected().is_empty());
    }
}

#[test]
fn marquee_adds_with_shift_or_the_primary_key_replaces_otherwise_and_ignores_nan() {
    let (mut rig, [c1, _, c3, c4]) = scene();
    rig.click(c4, NONE);
    rig.editor.set_play_start(5.0);
    rig.act(marquee((1_000.0, 1_500.0), (0, 0), SHIFT));
    assert_eq!(rig.selected(), ids(&[c1, c4]));
    rig.act(marquee((2_000.0, 2_100.0), (1, 1), CTRL));
    assert_eq!(rig.selected(), ids(&[c1, c3, c4]));
    rig.act(marquee((6_000.0, 7_000.0), (0, 2), SHIFT));
    assert_eq!(rig.selected(), ids(&[c1, c3, c4]));
    for ticks in [(f64::NAN, 5.0), (5.0, f64::NAN), (f64::NAN, f64::NAN)] {
        rig.act(marquee(ticks, (0, 2), NONE));
        assert_eq!(rig.selected(), ids(&[c1, c3, c4]));
    }
    rig.act(marquee((1_000.0, 1_500.0), (0, 0), ALT));
    assert_eq!(rig.selected(), ids(&[c1]));
    rig.act(marquee((6_000.0, 7_000.0), (0, 2), NONE));
    assert!(rig.selected().is_empty());
    rig.ctx.mac = true;
    rig.act(marquee((2_000.0, 2_100.0), (1, 1), CTRL));
    assert_eq!(rig.selected(), ids(&[c3]));
    rig.act(marquee((1_000.0, 1_500.0), (0, 0), META));
    assert_eq!(rig.selected(), ids(&[c1, c3]));
    assert_eq!(rig.editor.play_start(), Tick(5));
}

#[test]
fn ids_that_vanish_from_the_project_leave_the_selection_and_unknown_clicks_do_nothing() {
    let (mut rig, [c1, c2, ..]) = scene();
    rig.whole_drag(c1, (500.0, 0), CTRL);
    let copy = ClipId(rig.project.next_id() - 1);
    rig.click(c2, SHIFT);
    for modifiers in [NONE, SHIFT, CTRL] {
        rig.click(ClipId(9_999), modifiers);
    }
    assert_eq!(
        (rig.selected(), rig.editor.play_start()),
        (ids(&[c2, copy]), Tick(0))
    );
    assert!(rig.undo().changed);
    assert_eq!(rig.selected(), ids(&[c2]));
    assert!(rig.redo().changed);
    assert_eq!(rig.selected(), ids(&[c2]));
    rig.project.remove_clip(c2).unwrap();
    rig.click(c1, SHIFT);
    assert_eq!(rig.selected(), ids(&[c1]));
    let extra = rig.project.add_track("extra").unwrap();
    rig.editor.select_track(extra);
    rig.project
        .apply(Command::RemoveTrack { id: extra })
        .unwrap();
    rig.act(empty(SHIFT));
    assert!(rig.editor.selection().tracks.is_empty());
}

#[test]
fn the_play_start_setter_rounds_clamps_and_maps_nan_to_zero() {
    let (mut rig, _) = scene();
    for (given, expected) in [
        (2.4, 2),
        (2.5, 3),
        (-7.0, 0),
        (f64::NAN, 0),
        (f64::INFINITY, MAX_TIME),
        (f64::NEG_INFINITY, 0),
        (1.0e30, MAX_TIME),
    ] {
        rig.editor.set_play_start(given);
        assert_eq!(rig.editor.play_start(), Tick(expected), "{given}");
    }
}
