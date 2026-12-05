use purloom_engine::PanicLocation;

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn place(location: Option<&PanicLocation>) -> String {
    location.map_or_else(String::new, |at| {
        format!("（{}:{}）", file_name(&at.file), at.line)
    })
}

/// The notice for a panic that faulted the pump and is being rebuilt: the file name and the line, never the message.
pub(crate) fn rebuild_notice(
    location: Option<&PanicLocation>,
    used: u32,
    budget: u32,
    window_seconds: u64,
) -> String {
    format!(
        "音频回调出错{}，正在重建音频输出，第 {used} 次，{window_seconds} 秒内最多 {budget} 次",
        place(location)
    )
}

/// The notice for a panic that the scheduler caught on the audio thread: the pump lives on.
pub(crate) fn swallowed_notice(location: Option<&PanicLocation>) -> String {
    format!(
        "音频处理里有一个节点出错，调度器接住了，输出没有中断{}",
        place(location)
    )
}

/// The one line for the standard error: the whole recorded path, the line and the message.
pub(crate) fn stderr_line(location: Option<&PanicLocation>, message: &str) -> String {
    let at = location.map_or_else(
        || "an unknown place".to_owned(),
        |at| format!("{}:{}", at.file, at.line),
    );
    let message: String = message
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let message = message.trim();
    if message.is_empty() {
        format!("purloom: audio callback panicked at {at}")
    } else {
        format!("purloom: audio callback panicked at {at}: {message}")
    }
}

#[cfg(test)]
mod tests {
    use purloom_engine::PanicLocation;

    use super::{rebuild_notice, stderr_line, swallowed_notice};

    fn at(file: &str, line: u32) -> PanicLocation {
        PanicLocation {
            file: file.to_owned(),
            line,
            column: 7,
        }
    }

    #[test]
    fn the_rebuild_notice_names_the_file_and_the_line_and_counts_the_rebuilds() {
        let place = at("crates/purloom-engine/src/host.rs", 296);
        assert_eq!(
            rebuild_notice(Some(&place), 1, 3, 60),
            "音频回调出错（host.rs:296），正在重建音频输出，第 1 次，60 秒内最多 3 次"
        );
        assert_eq!(
            rebuild_notice(None, 2, 3, 60),
            "音频回调出错，正在重建音频输出，第 2 次，60 秒内最多 3 次"
        );
    }

    #[test]
    fn the_swallowed_notice_names_the_file_and_the_line() {
        let place = at("crates/purloom-engine/src/graph/run.rs", 1_203);
        assert_eq!(
            swallowed_notice(Some(&place)),
            "音频处理里有一个节点出错，调度器接住了，输出没有中断（run.rs:1203）"
        );
        assert_eq!(
            swallowed_notice(None),
            "音频处理里有一个节点出错，调度器接住了，输出没有中断"
        );
    }

    #[test]
    fn a_notice_keeps_the_file_name_of_a_windows_path_and_never_the_directories() {
        let place = at("C:\\work\\purloom\\crates\\x\\src\\plugin.rs", 9);
        assert!(rebuild_notice(Some(&place), 1, 3, 60).contains("（plugin.rs:9）"));
        assert!(swallowed_notice(Some(&place)).ends_with("（plugin.rs:9）"));
        for notice in [
            rebuild_notice(Some(&place), 1, 3, 60),
            swallowed_notice(Some(&place)),
        ] {
            assert!(!notice.contains("work"), "{notice}");
            assert!(!notice.contains('\\'), "{notice}");
        }
    }

    #[test]
    fn the_standard_error_line_has_the_whole_path_the_line_and_the_message() {
        let place = at("crates/purloom-engine/src/midi.rs", 454);
        assert_eq!(
            stderr_line(
                Some(&place),
                "index out of bounds: the len is 3 but the index is 5"
            ),
            "purloom: audio callback panicked at crates/purloom-engine/src/midi.rs:454: \
             index out of bounds: the len is 3 but the index is 5"
        );
    }

    #[test]
    fn the_standard_error_line_copes_with_a_missing_place_and_a_missing_message() {
        let place = at("a.rs", 1);
        assert_eq!(
            stderr_line(None, "boom"),
            "purloom: audio callback panicked at an unknown place: boom"
        );
        assert_eq!(
            stderr_line(Some(&place), ""),
            "purloom: audio callback panicked at a.rs:1"
        );
        assert_eq!(
            stderr_line(None, ""),
            "purloom: audio callback panicked at an unknown place"
        );
    }

    #[test]
    fn the_standard_error_line_is_one_line_whatever_the_message_holds() {
        let place = at("a.rs", 1);
        let line = stderr_line(Some(&place), "first\nsecond\r\nthird\n");
        assert_eq!(
            line,
            "purloom: audio callback panicked at a.rs:1: first second  third"
        );
        assert_eq!(line.lines().count(), 1);
    }

    #[test]
    fn the_standard_error_line_and_the_notice_say_different_things() {
        let place = at("crates/x/src/a.rs", 12);
        let notice = rebuild_notice(Some(&place), 1, 3, 60);
        let line = stderr_line(Some(&place), "boom");
        assert!(!notice.contains("boom") && !notice.contains("crates/"));
        assert!(line.contains("crates/x/src/a.rs:12") && line.ends_with(": boom"));
    }
}
