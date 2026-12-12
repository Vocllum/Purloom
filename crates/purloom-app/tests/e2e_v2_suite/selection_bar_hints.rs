use purloom_features::footer::{self, parse_hint_line, HintSegments};
use purloom_features::{arranger, selection_bar, ClipKindVm};
use purloom_gfx::{Color, Command as GfxCommand, Rect};
use purloom_ui_core::{
    type_scale, InputState, TextAlign, TextEngine, ThemeCraft, TypeStyle, WidgetId,
};
use purloom_widgets::PaintCtx;

use crate::harness::{
    painted_label_masks, pin_consolidate, select_for_selection_bar, selection_bar_layout,
    BarSelection, SilentE2eApp,
};
use crate::multi_clip::{multi_select_first_three_kick_clips, range_select_first_three_kick_clips};

const BAR_PATH: &str = "编排快捷栏";

#[derive(Clone, Copy, Debug)]
enum Scene {
    AudioClip,
    MidiClip,
    ThreeClips,
    ThreeClipRange,
}

impl Scene {
    const ALL: [Self; 4] = [
        Self::AudioClip,
        Self::MidiClip,
        Self::ThreeClips,
        Self::ThreeClipRange,
    ];
}

fn arrange(app: &mut SilentE2eApp, scene: Scene) -> (ClipKindVm, usize) {
    match scene {
        Scene::AudioClip => {
            select_for_selection_bar(app, BarSelection::AudioClip);
            (ClipKindVm::Audio, 1)
        }
        Scene::MidiClip => {
            select_for_selection_bar(app, BarSelection::MidiClip);
            (ClipKindVm::Midi, 1)
        }
        Scene::ThreeClips => {
            pin_consolidate(app);
            multi_select_first_three_kick_clips(app);
            (ClipKindVm::Audio, 3)
        }
        Scene::ThreeClipRange => {
            pin_consolidate(app);
            range_select_first_three_kick_clips(app);
            (ClipKindVm::Audio, 3)
        }
    }
}

fn expected_hint(
    id: WidgetId,
    kind: ClipKindVm,
    selected: usize,
) -> (&'static str, String, &'static str) {
    let count = if selected >= 2 {
        format!("{selected} 个片段")
    } else {
        String::new()
    };
    if id == selection_bar::ID_SELBAR_OPEN_EDITOR {
        let control = if kind == ClipKindVm::Midi {
            "编辑 MIDI 片段"
        } else {
            "编辑采样"
        };
        (
            control,
            String::new(),
            if selected >= 2 {
                "单击 在底部面板展开当前片段的属性编辑器"
            } else {
                "单击 在底部面板展开片段属性编辑器"
            },
        )
    } else if id == selection_bar::ID_SELBAR_LOOP_RANGE {
        (
            "设为循环区间",
            String::new(),
            "单击 把选中的区间设为循环范围并开启循环",
        )
    } else if id == selection_bar::ID_SELBAR_REVERSE {
        (
            "反转音频片段",
            String::new(),
            if selected >= 2 {
                "单击 切换所选音频片段的倒放"
            } else {
                "单击 切换倒放，再单击一次恢复正向"
            },
        )
    } else if id == selection_bar::ID_SELBAR_NORMALIZE {
        (
            "归一化音频片段",
            "峰值 -0.3 dBFS".to_owned(),
            if selected >= 2 {
                "单击 分别调整所选音频片段的增益"
            } else {
                "单击 调整片段增益，不改动原文件"
            },
        )
    } else if id == selection_bar::ID_SELBAR_OCTAVE_UP {
        (
            "升高八度",
            "+12 st".to_owned(),
            if selected >= 2 {
                "单击 将所选 MIDI 片段升高八度"
            } else {
                "单击 转调所选音符，没选音符时转调整个片段"
            },
        )
    } else if id == selection_bar::ID_SELBAR_CUSTOMIZE {
        (
            "定制显示的操作",
            String::new(),
            "单击 打开 Actions 菜单，用图钉选择快捷栏上显示的操作",
        )
    } else if id == arranger::ID_SPLIT {
        ("分割", count, "单击 在播放头处分割全部选中的片段")
    } else if id == arranger::ID_DUP {
        ("复制", count, "单击 复制全部选中的片段")
    } else if id == arranger::ID_CONSOLIDATE {
        ("合并", count, "单击 合并全部选中的片段")
    } else if id == arranger::ID_QUANTIZE {
        let value = if count.is_empty() {
            "1/16".to_owned()
        } else {
            format!("1/16 · {count}")
        };
        ("量化", value, "单击 按吸附网格量化全部选中的片段")
    } else if id == arranger::ID_BOUNCE {
        ("并轨", String::new(), "单击 按源轨将所选内容并轨到新音频轨")
    } else if id == arranger::ID_DEL_CLIP {
        ("删除", count, "单击 / Delete 键 删除全部选中的片段")
    } else {
        panic!("a selection bar key has no expected hint in this test: {id:?}")
    }
}

#[test]
fn hovering_a_selection_bar_key_shows_what_it_does() {
    let mut problems = Vec::new();
    for scene in Scene::ALL {
        let mut app = SilentE2eApp::new();
        let (kind, selected) = arrange(&mut app, scene);
        let bar = selection_bar_layout(&app).expect("the selection bar is up");
        assert!(
            bar.buttons.len() >= 7,
            "{scene:?}: the bar has only {} keys",
            bar.buttons.len()
        );
        for button in &bar.buttons {
            app.hover_widget(button.id);
            let Some(raw) = app.workbench().workspace.hover_hint.clone() else {
                problems.push(format!("{scene:?} '{}': no hint of its own", button.label));
                continue;
            };
            let seg = parse_hint_line(&raw);
            let (control, value, mut modifiers) = if button.id == selection_bar::ID_SELBAR_MORE {
                assert!(!bar.folded.is_empty());
                (
                    "更多操作",
                    format!("{} 项", bar.folded.len()),
                    "单击 展开被收起的操作",
                )
            } else {
                expected_hint(button.id, kind, selected)
            };
            if matches!(scene, Scene::ThreeClipRange) {
                if button.id == arranger::ID_SPLIT {
                    modifiers = "单击 沿区间两端分割片段";
                }
                if button.id == arranger::ID_DUP {
                    modifiers = "单击 复制区间内的内容和空白";
                }
                if button.id == arranger::ID_DEL_CLIP {
                    modifiers = "单击 / Delete 键 只删除区间内的内容";
                }
            }
            let got = [
                seg.target_path.as_str(),
                seg.control_name.as_str(),
                seg.value_mod.as_str(),
                seg.modifiers.as_str(),
            ];
            let want = [BAR_PATH, control, value.as_str(), modifiers];
            if got != want {
                problems.push(format!(
                    "{scene:?} '{}': footer shows {got:?}, wanted {want:?}",
                    button.label
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

fn masks_of(te: &mut TextEngine, text: &str, style: &TypeStyle, scale: f32) -> Vec<(u32, u32)> {
    let rect = Rect::new(0.0, 0.0, 1600.0, 24.0);
    let mut cmds = Vec::new();
    te.draw_label(
        text,
        style,
        rect,
        TextAlign::Start,
        Color::rgb(255, 255, 255),
        &mut cmds,
    );
    painted_label_masks(&cmds, rect, scale)
}

fn glyphs_without_a_font(te: &mut TextEngine, text: &str) -> usize {
    te.draw_label(
        text,
        &type_scale::SMALL_10_5,
        Rect::new(0.0, 0.0, 1600.0, 24.0),
        TextAlign::Start,
        Color::rgb(255, 255, 255),
        &mut Vec::new(),
    )
    .missing_glyphs
}

fn whole_hint_masks(te: &mut TextEngine, segs: &HintSegments, scale: f32) -> Vec<(u32, u32)> {
    let ctrl_style = type_scale::LABEL_12.with_size(11.0);
    let mut masks = masks_of(te, &segs.target_path, &type_scale::SMALL_10_5, scale);
    masks.extend(masks_of(te, " › ", &type_scale::SMALL_10_5, scale));
    masks.extend(masks_of(te, &segs.control_name, &ctrl_style, scale));
    masks.extend(masks_of(te, &segs.value_mod, &type_scale::MONO_10_5, scale));
    masks.extend(masks_of(te, " · ", &type_scale::SMALL_10_5, scale));
    masks.extend(masks_of(
        te,
        &segs.modifiers,
        &type_scale::CAPTION_10,
        scale,
    ));
    masks
}

fn same_masks(drawn: &[(u32, u32)], expected: &[(u32, u32)]) -> bool {
    drawn.len() == expected.len()
        && drawn
            .iter()
            .zip(expected)
            .all(|(a, b)| a.0.abs_diff(b.0) <= 1 && a.1.abs_diff(b.1) <= 1)
}

#[test]
fn the_hovered_hint_is_in_the_frame_the_app_draws() {
    for (width, height) in [(1280_u32, 720_u32), (1920, 1080)] {
        for (scene, key) in [
            (Scene::AudioClip, selection_bar::ID_SELBAR_NORMALIZE),
            (Scene::ThreeClips, arranger::ID_DEL_CLIP),
        ] {
            let at = format!("{width}x{height}, {scene:?}");
            let mut app = SilentE2eApp::new();
            app.set_viewport(width, height, 1.0);
            arrange(&mut app, scene);
            app.hover_widget(key);
            let step = app.tick();

            let raw = app
                .workbench()
                .workspace
                .hover_hint
                .clone()
                .unwrap_or_else(|| panic!("{at}: the hovered key has no hint"));
            let segs = parse_hint_line(&raw);
            assert_eq!(segs.target_path, BAR_PATH, "{at}");

            let hint_rect = footer::layout_footer(app.shell_regions().footer, false).hint_rect;
            let cmds = step.frame.frame.base.commands();
            let mut te = TextEngine::bundled_only();
            te.set_scale(app.scale);
            let expected = whole_hint_masks(&mut te, &segs, app.scale);
            let drawn = painted_label_masks(cmds, hint_rect, app.scale);
            assert!(
                same_masks(&drawn, &expected),
                "{at}: the frame has {} glyphs in the hint area, the whole hint '{raw}' has {}\ndrawn:    {drawn:?}\nexpected: {expected:?}",
                drawn.len(),
                expected.len()
            );

            if !segs.value_mod.is_empty() {
                let capsule = cmds.iter().any(|c| match c {
                    GfxCommand::RoundedRect { rect, .. } => {
                        (rect.height - 18.0).abs() < 0.01 && hint_rect.contains(rect.center())
                    }
                    _ => false,
                });
                assert!(capsule, "{at}: the value capsule is not in the frame");
            }
        }
    }
}

#[test]
fn every_hint_is_drawn_whole_from_1040_to_1920_with_the_shipped_fonts() {
    let mut te = TextEngine::new();
    let mut problems = Vec::new();
    let mut skipped = Vec::new();
    for scene in Scene::ALL {
        let mut app = SilentE2eApp::new();
        app.set_viewport(1280, 720, 1.0);
        arrange(&mut app, scene);
        for (width, height) in [(1040_u32, 650_u32), (1100, 700), (1280, 720), (1920, 1080)] {
            app.set_viewport(width, height, 1.0);
            let bar = selection_bar_layout(&app).expect("the selection bar is up");
            let rect = app.shell_regions().footer;
            let layout = footer::layout_footer(rect, false);
            let theme = app.workbench().workspace.theme;
            let craft = ThemeCraft::for_theme(theme);
            te.set_scale(app.scale);
            for button in &bar.buttons {
                let at = format!("{scene:?} at {width}x{height} '{}'", button.label);
                app.hover_widget(button.id);
                let Some(raw) = app.workbench().workspace.hover_hint.clone() else {
                    problems.push(format!("{at}: no hint"));
                    continue;
                };
                let missing = glyphs_without_a_font(&mut te, &raw);
                if missing > 0 {
                    skipped.push(format!("{at}: {missing} glyphs have no font"));
                    continue;
                }
                let mut painted = Vec::new();
                {
                    let mut ctx = PaintCtx::new(theme, &craft, &mut te, &mut painted);
                    footer::paint_footer(
                        &mut ctx,
                        rect,
                        &layout,
                        app.vm(),
                        &app.workbench().workspace,
                        &InputState::default(),
                    );
                }
                let drawn = painted_label_masks(&painted, layout.hint_rect, app.scale);
                let expected = whole_hint_masks(&mut te, &parse_hint_line(&raw), app.scale);
                if !same_masks(&drawn, &expected) {
                    problems.push(format!(
                        "{at}: the footer draws {} glyphs of the {} in '{raw}'",
                        drawn.len(),
                        expected.len()
                    ));
                }
            }
        }
    }
    if !skipped.is_empty() {
        eprintln!(
            "SKIPPED the shipped-fonts check for {} hints, no system font covers their Chinese text:\n{skipped:#?}",
            skipped.len()
        );
    }
    assert!(problems.is_empty(), "{problems:#?}");
}
