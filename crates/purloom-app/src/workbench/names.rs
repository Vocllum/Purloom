use std::path::Path;

use purloom_core::TrackId;
use purloom_gfx::Color;
use purloom_ui::theme::{
    TRACK_DRUMS, TRACK_GREEN, TRACK_GUITAR, TRACK_INSTRUMENTS, TRACK_RED, TRACK_TEAL,
    TRACK_TEXTURE, TRACK_VOCAL,
};

const PALETTE: [(Color, &str); 8] = [
    (TRACK_DRUMS, "Blue"),
    (TRACK_INSTRUMENTS, "Olive"),
    (TRACK_GUITAR, "Ochre"),
    (TRACK_VOCAL, "Orange"),
    (TRACK_TEXTURE, "Violet"),
    (TRACK_TEAL, "Teal"),
    (TRACK_GREEN, "Green"),
    (TRACK_RED, "Red"),
];
const TITLE: &str = "Purloom Studio";
const NAME_LIMIT: usize = purloom_core::MAX_COMPONENT_BYTES;

fn clean(c: char) -> char {
    let hostile = c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        );
    if hostile {
        '\u{FFFD}'
    } else {
        c
    }
}

pub fn display_text(text: &str) -> String {
    text.chars().map(clean).collect()
}

pub(super) fn track_name(name: &str) -> String {
    let mut chars = name.chars().map(clean);
    let mut shown: String = chars.by_ref().take(NAME_LIMIT).collect();
    if chars.next().is_some() {
        shown.pop();
        shown.push('…');
    }
    shown
}

pub fn asset_name(rel_path: &str) -> String {
    display_text(rel_path.rsplit('/').next().unwrap_or(rel_path))
}

fn palette_entry(id: TrackId) -> (Color, &'static str) {
    PALETTE[(id.0 % PALETTE.len() as u64) as usize]
}

pub fn track_color(id: TrackId) -> Color {
    palette_entry(id).0
}

pub(super) fn track_color_name(id: TrackId) -> &'static str {
    palette_entry(id).1
}

pub fn window_title(folder: Option<&Path>) -> String {
    let name = folder.and_then(Path::file_name);
    name.map_or_else(
        || TITLE.to_owned(),
        |name| format!("{TITLE} - {}", display_text(&name.to_string_lossy())),
    )
}

#[cfg(test)]
mod tests {
    use super::{track_name, NAME_LIMIT};

    #[test]
    fn a_track_name_is_cleaned_and_cut_to_255_characters() {
        assert_eq!(NAME_LIMIT, 255);
        assert_eq!(track_name("a\u{202e}b\u{0}c"), "a\u{FFFD}b\u{FFFD}c");
        assert_eq!(track_name(&"n".repeat(255)), "n".repeat(255));
        for letter in ["n", "é", "t"] {
            let cut = format!("{}…", letter.repeat(254));
            assert_eq!(track_name(&letter.repeat(256)), cut);
        }
        assert_eq!(
            track_name(&"t".repeat(2_000_000)),
            format!("{}…", "t".repeat(254))
        );
    }
}
