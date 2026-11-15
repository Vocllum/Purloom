use std::path::Path;

use purloom_core::TrackId;
use purloom_gfx::Color;
use purloom_ui::theme::{TRACK_DRUMS, TRACK_GUITAR, TRACK_INSTRUMENTS, TRACK_TEXTURE, TRACK_VOCAL};

const PALETTE: [Color; 5] = [
    TRACK_DRUMS,
    TRACK_INSTRUMENTS,
    TRACK_GUITAR,
    TRACK_VOCAL,
    TRACK_TEXTURE,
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

pub fn track_color(id: TrackId) -> Color {
    PALETTE[(id.0 % PALETTE.len() as u64) as usize]
}

pub fn window_title(folder: Option<&Path>) -> String {
    let name = folder.and_then(Path::file_name);
    name.map_or_else(
        || TITLE.to_owned(),
        |name| format!("{TITLE} - {}", display_text(&name.to_string_lossy())),
    )
}
