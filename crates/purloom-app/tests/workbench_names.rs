mod workbench_common;

use std::path::Path;

use purloom_app::{asset_name, display_text, track_color, window_title};
use purloom_core::{Project, TrackId};
use purloom_gfx::Rect;
use purloom_ui::views::ArrangementState;
use purloom_ui::{TextSystem, Ui};
use workbench_common::{new_asset, new_clip, palette, view_at, Doubles};

#[test]
fn hostile_characters_are_replaced_one_for_one_and_the_rest_is_kept() {
    let hostile = [
        '\u{0}', '\u{7}', '\n', '\u{1b}', '\u{7f}', '\u{85}', '\u{9f}', '\u{61c}', '\u{2029}',
    ];
    let ranges = [
        0x200b..=0x200f,
        0x202a..=0x202e,
        0x2066..=0x2069,
        0xfeff..=0xfeff,
    ];
    let formats = ranges.into_iter().flatten().filter_map(char::from_u32);
    for bad in hostile.into_iter().chain(formats) {
        assert_eq!(display_text(&format!("a{bad}b")), "a\u{FFFD}b");
    }
    let outside = [
        0x61b, 0x61d, 0x200a, 0x2010, 0x2028, 0x202f, 0x2065, 0x206a, 0xfefe, 0xff00,
    ];
    let plain = [' ', '\u{a0}', 'é', '日'];
    for kept in plain
        .into_iter()
        .chain(outside.into_iter().filter_map(char::from_u32))
    {
        let text = format!("a{kept}b");
        assert_eq!(display_text(&text), text);
    }
}

#[test]
fn an_asset_name_is_the_last_component_and_cannot_reorder_the_line() {
    assert_eq!(asset_name("media/kick.wav"), "kick.wav");
    assert_eq!(asset_name("a/b/c.wav"), "c.wav");
    for (path, name) in [("plain.wav", "plain.wav"), ("dir/", ""), ("", "")] {
        assert_eq!(asset_name(path), name);
    }
    assert_eq!(asset_name("media/a\u{202e}b.wav"), "a\u{FFFD}b.wav");
}

#[test]
fn a_paragraph_separator_between_both_text_directions_cannot_panic_the_text_layout() {
    let hostile = "\u{5e9}\u{2029}abc";
    let mut project = Project::new();
    let track = project.add_track(hostile).unwrap();
    let path = format!("media/{hostile}.wav");
    let asset = new_asset(&mut project, &path, 48_000, 48_000);
    new_clip(&mut project, track, asset, [0, 0, 6_000]);
    let view = view_at(&project, &mut Doubles::new(), [0.0, 1.0, 1_208.0]);
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1_440, 800, 0.0, &[]);
    let area = Rect::new(0.0, 0.0, 1_440.0, 800.0);
    ui.arrangement(area, &view, &mut ArrangementState::default());
    let _ = ui.end_frame();
}

#[test]
fn a_track_colour_is_its_id_modulo_eight_in_the_theme_order() {
    for id in (0..40).chain([u64::MAX - 1, u64::MAX]) {
        let expected = palette()[(id % 8) as usize];
        assert_eq!(track_color(TrackId(id)), expected, "{id}");
    }
    assert_eq!(track_color(TrackId(u64::MAX)), palette()[7]);
}

#[test]
fn the_window_title_names_the_folder() {
    let title = |path: &str| window_title(Some(Path::new(path)));
    assert_eq!(title("/music/My Song/"), "Purloom Studio - My Song");
    assert_eq!(title("/music/a\u{202e}b"), "Purloom Studio - a\u{FFFD}b");
    for none in ["/", "..", "a/.."] {
        assert_eq!(title(none), "Purloom Studio", "{none}");
    }
    assert_eq!(window_title(None), "Purloom Studio");
}
