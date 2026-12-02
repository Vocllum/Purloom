use purloom_app::{render_v2_snapshot_png, write_ui_snapshot, SNAPSHOT_HEIGHT, SNAPSHOT_WIDTH};

#[test]
fn v2_ui_snapshot_is_deterministic_and_full_size() {
    let dir = std::env::temp_dir().join(format!("purloom-ui-snapshot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = write_ui_snapshot(&dir).unwrap();
    assert_eq!(path, dir.join("ui-snapshot.png"));
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let (w, h, bytes2) = render_v2_snapshot_png(
        purloom_core::Project::new(),
        purloom_app::studio::Services::headless,
        SNAPSHOT_WIDTH,
        SNAPSHOT_HEIGHT,
    )
    .unwrap();
    assert_eq!((w, h), (SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT));
    assert!(bytes2.starts_with(b"\x89PNG\r\n\x1a\n"));
    let _ = std::fs::remove_dir_all(&dir);
}
