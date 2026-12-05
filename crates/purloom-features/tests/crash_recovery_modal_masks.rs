use purloom_features::dialogs_settings::{
    layout_crash_recovery_modal, paint_crash_recovery_modal, CrashRecoveryModalLayout,
    CrashRecoveryPromptVm,
};
use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{type_scale, InputState, TextEngine, ThemeCraft, ThemeId};
use purloom_widgets::PaintCtx;

type Masks = Vec<(u32, u32)>;
type Expected = (Masks, usize);

fn masks_in(cmds: &[Command], zone: Rect) -> Masks {
    let zone = zone.inflate(2.0);
    let mut found: Vec<(i32, u32, u32)> = cmds
        .iter()
        .filter_map(|cmd| match cmd {
            Command::Mask { x, y, mask, .. } if zone.contains(Point::new(*x as f32, *y as f32)) => {
                Some((*x, mask.width(), mask.height()))
            }
            _ => None,
        })
        .collect();
    found.sort_by_key(|mask| mask.0);
    found.into_iter().map(|(_, w, h)| (w, h)).collect()
}

fn all_masks(cmds: &[Command]) -> Masks {
    let mut found: Vec<(i32, u32, u32)> = cmds
        .iter()
        .filter_map(|cmd| match cmd {
            Command::Mask { x, mask, .. } => Some((*x, mask.width(), mask.height())),
            _ => None,
        })
        .collect();
    found.sort_by_key(|mask| mask.0);
    found.into_iter().map(|(_, w, h)| (w, h)).collect()
}

fn heights(masks: &[(u32, u32)]) -> Vec<u32> {
    masks.iter().map(|mask| mask.1).collect()
}

macro_rules! shaped {
    ($te:expr, $text:expr, $style:expr) => {{
        let shaped = $te.shape_line($text, &$style, None);
        let mut cmds: Vec<Command> = Vec::new();
        $te.draw(
            &shaped,
            Point::new(0.0, 0.0),
            Color::rgb(255, 255, 255),
            &mut cmds,
        );
        (all_masks(&cmds), shaped.missing_glyphs)
    }};
}

fn prompt(title: &str, path: &str, revision: u64) -> CrashRecoveryPromptVm {
    CrashRecoveryPromptVm {
        open: true,
        project_title: title.to_owned(),
        project_path: path.to_owned(),
        revision,
        timestamp_label: "3 分钟前".to_owned(),
        checkpoint_file: "checkpoint-rev-42.purloom".to_owned(),
        corrupted_reason: None,
    }
}

fn win() -> Rect {
    Rect::new(0.0, 0.0, 1440.0, 900.0)
}

fn paint(
    te: &mut TextEngine,
    vm: &CrashRecoveryPromptVm,
) -> (CrashRecoveryModalLayout, Vec<Command>) {
    let layout = layout_crash_recovery_modal(win(), vm);
    let craft = ThemeCraft::for_theme(ThemeId::Day);
    let mut cmds = Vec::new();
    {
        let mut ctx = PaintCtx::new(ThemeId::Day, &craft, te, &mut cmds);
        paint_crash_recovery_modal(&mut ctx, &layout, vm, &InputState::new());
    }
    (layout, cmds)
}

struct Zones {
    title: Rect,
    project: Rect,
    detail: Rect,
    path: Rect,
}

fn zones(layout: &CrashRecoveryModalLayout) -> Zones {
    let inner = layout.body.inflate_xy(-12.0, -10.0);
    Zones {
        title: Rect::new(
            layout.header.x + 16.0,
            layout.header.y,
            (layout.header.width - 16.0).max(40.0),
            layout.header.height,
        ),
        project: Rect::new(inner.x, inner.y, inner.width, 18.0),
        detail: Rect::new(inner.x, inner.y + 24.0, inner.width, 20.0),
        path: Rect::new(inner.x, inner.y + 50.0, inner.width, 16.0),
    }
}

fn check(cmds: &[Command], zones: Vec<(&str, Rect, Expected)>) -> Option<Vec<String>> {
    let missing: usize = zones.iter().map(|zone| zone.2 .1).sum();
    if missing != 0 {
        eprintln!("SKIPPED: this machine has no font for {missing} glyph(s) of the expected texts");
        return None;
    }
    let mut bad = Vec::new();
    for (name, zone, (want, _)) in zones {
        let got = masks_in(cmds, zone);
        if got != want {
            bad.push(format!("{name}: painted {got:?}, expected {want:?}"));
        }
    }
    Some(bad)
}

#[test]
fn the_painted_prompt_carries_the_texts_in_the_right_places() {
    let vm = prompt("Midnight", "/music/Midnight", 42);
    let mut te = TextEngine::new();
    let (layout, cmds) = paint(&mut te, &vm);
    let z = zones(&layout);
    let texts = vec![
        (
            "title",
            z.title,
            shaped!(
                te,
                "要恢复未保存的更改吗？",
                type_scale::LABEL_13.with_weight(600)
            ),
        ),
        (
            "project",
            z.project,
            shaped!(te, "工程：Midnight  ·  修订 42", type_scale::LABEL_12),
        ),
        (
            "detail",
            z.detail,
            shaped!(
                te,
                "检查点：checkpoint-rev-42.purloom（3 分钟前），已通过 BLAKE3 校验",
                type_scale::BODY_12
            ),
        ),
        (
            "path",
            z.path,
            shaped!(te, "/music/Midnight", type_scale::MONO_10_5),
        ),
        (
            "discard",
            layout.discard_btn,
            shaped!(te, "丢弃更改", type_scale::LABEL_12),
        ),
        (
            "recover",
            layout.recover_btn.unwrap(),
            shaped!(te, "恢复更改", type_scale::LABEL_12),
        ),
    ];

    if let Some(bad) = check(&cmds, texts) {
        assert!(bad.is_empty(), "{bad:#?}");
    }
}

#[test]
fn the_damaged_prompt_carries_its_texts_and_has_one_button() {
    let vm = CrashRecoveryPromptVm {
        corrupted_reason: Some("BLAKE3 mismatch".to_owned()),
        ..prompt("Midnight", "/music/Midnight", 42)
    };
    let mut te = TextEngine::new();
    let (layout, cmds) = paint(&mut te, &vm);
    let z = zones(&layout);
    let texts = vec![
        (
            "title",
            z.title,
            shaped!(
                te,
                "崩溃恢复检查点已损坏",
                type_scale::LABEL_13.with_weight(600)
            ),
        ),
        (
            "project",
            z.project,
            shaped!(te, "工程：Midnight  ·  修订 42", type_scale::LABEL_12),
        ),
        (
            "detail",
            z.detail,
            shaped!(te, "完整性校验失败：BLAKE3 mismatch", type_scale::BODY_12),
        ),
        (
            "discard",
            layout.discard_btn,
            shaped!(te, "丢弃更改", type_scale::LABEL_12),
        ),
    ];

    assert!(layout.recover_btn.is_none());
    if let Some(bad) = check(&cmds, texts) {
        assert!(bad.is_empty(), "{bad:#?}");
    }
}

#[test]
fn a_long_title_gives_way_to_the_revision() {
    let title = "Midnight Sessions ".repeat(6);
    let vm = prompt(&title, "/music/Midnight", 123456);
    let mut te = TextEngine::new();
    let (layout, cmds) = paint(&mut te, &vm);
    let z = zones(&layout);
    let (full, missing_full) = shaped!(
        te,
        &format!("工程：{title}  ·  修订 123456"),
        type_scale::LABEL_12
    );
    let (prefix, missing_prefix) = shaped!(te, "工程：", type_scale::LABEL_12);
    let (suffix, missing_suffix) = shaped!(te, "  ·  修订 123456", type_scale::LABEL_12);
    if missing_full + missing_prefix + missing_suffix != 0 {
        eprintln!("SKIPPED: this machine has no font for the Chinese words of the line");
        return;
    }

    let got = masks_in(&cmds, z.project);

    assert!(got.len() < full.len(), "the long title was not shortened");
    assert!(
        heights(&got).starts_with(&heights(&prefix)),
        "the line does not start with its label"
    );
    assert!(
        heights(&got).ends_with(&heights(&suffix)),
        "the revision did not survive: {got:?}"
    );
}

#[test]
fn a_long_path_keeps_both_of_its_ends() {
    let path = "/studio/clients/northern-lights/2026-autumn-album/sessions/take-five/mixdown/final/Midnight Sessions";
    let vm = prompt("Midnight", path, 42);
    let mut te = TextEngine::new();
    let (layout, cmds) = paint(&mut te, &vm);
    let z = zones(&layout);
    let (full, _) = shaped!(te, path, type_scale::MONO_10_5);
    let (head, _) = shaped!(te, &path[..8], type_scale::MONO_10_5);
    let (tail, _) = shaped!(te, &path[path.len() - 12..], type_scale::MONO_10_5);

    let got = masks_in(&cmds, z.path);

    assert!(got.len() < full.len(), "the long path was not shortened");
    assert!(
        heights(&got).starts_with(&heights(&head)),
        "the path lost its start: {got:?}"
    );
    assert!(
        heights(&got).ends_with(&heights(&tail)),
        "the path lost its end, the folder that names the project: {got:?}"
    );
}
