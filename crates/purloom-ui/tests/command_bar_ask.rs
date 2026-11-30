mod ask_rig;
mod chrome_rig;

use ask_rig::{solid, tap, text_at, visible_masks};
use chrome_rig::{press, Rig};
use purloom_gfx::{Color, Command, PathVerb, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_SELECTION, MODAL_SCRIM, SHELL_BASE, SHELL_INSET, SURFACE_ACTIVE, SURFACE_RAISED,
    TEXT_10, TEXT_11, TEXT_12, TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use purloom_ui::views::{
    AskQuestion, AskUnavailable, AskView, CommandAvailability, CommandBarResponse,
    CommandBarSelection, CommandBarState, CommandBarView, CommandListMode, CommandListView,
    CommandSuggestion,
};
use purloom_ui::{
    Button, ButtonKind, Event, ImeEvent, Key, Modifiers, TextField, TextSystem, Ui, WidgetId,
};

const MIN_WINDOW: (u32, u32) = (640, 400);
const WINDOW: Rect = Rect::new(0.0, 0.0, 640.0, 400.0);
const TRANSPORT_BOTTOM: f32 = 82.0;
const UNDER: WidgetId = WidgetId::new("test.under_ask");

fn bar_frame<R>(rig: &mut Rig, events: &[Event], draw: impl FnOnce(&mut Ui) -> R) -> (R, Scene) {
    rig.ui.prepare_command_bar_frame();
    rig.frame(events, draw)
}

fn empty_commands() -> CommandBarView<'static> {
    CommandBarView::Commands(CommandListView {
        suggestions: &[],
        selected: None,
        ask_unavailable: None,
        mode: CommandListMode::Run,
    })
}

fn ask(question: AskQuestion<'_>, unavailable: AskUnavailable) -> CommandBarView<'_> {
    CommandBarView::Ask(AskView {
        question,
        scope: "Target: a new track",
        sends: "Question · tempo 120 · built-in device and preset names",
        unavailable,
    })
}

#[test]
fn a_command_bar_fits_the_window_and_draws_five_results_then_ask() {
    let labels = [
        "Open project…",
        "Save",
        "Undo",
        "Redo",
        "Zoom to fit",
        "Extra result",
    ];
    let shortcuts = ["Return", "Ctrl+S", "Ctrl+Z", "Ctrl+Shift+Z", "G", "X"];
    let suggestions: Vec<_> = labels
        .into_iter()
        .zip(shortcuts)
        .enumerate()
        .map(|(index, (label, shortcut))| CommandSuggestion {
            label,
            shortcut: Some(shortcut),
            group: None,
            icon: None,
            availability: match index {
                1 => CommandAvailability::Unavailable(Some("Open a project first.")),
                2 => CommandAvailability::Unavailable(None),
                _ => CommandAvailability::Available,
            },
            pin: None,
        })
        .collect();
    let list = CommandBarView::Commands(CommandListView {
        suggestions: &suggestions,
        selected: Some(CommandBarSelection::Suggestion(1)),
        ask_unavailable: Some(AskUnavailable::NoSelection),
        mode: CommandListMode::Run,
    });
    let mut state = CommandBarState::default();
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut fonts = TextSystem::bundled();
    let (_, empty) = bar_frame(&mut rig, &[], |ui| {
        ui.command_bar(TRANSPORT_BOTTOM, list, &mut state)
    });
    assert!(text_at(
        &empty,
        &mut fonts,
        "Search, or ask Assistant…",
        TEXT_13,
        TEXT_MUTED,
        None
    )
    .is_some());
    assert!(text_at(
        &empty,
        &mut fonts,
        "Tab",
        TEXT_10.medium(),
        TEXT_SECONDARY,
        None
    )
    .is_none());
    let footer = text_at(
        &empty,
        &mut fonts,
        "↑↓ choose     Enter run     Tab ask     Esc close",
        TEXT_11,
        TEXT_MUTED,
        None,
    )
    .expect("the empty command bar still explains Tab");
    assert!((318.0..370.0).contains(&footer.y));

    let (typed, scene) = bar_frame(&mut rig, &[Event::Text("warm reverb".to_owned())], |ui| {
        ui.command_bar(TRANSPORT_BOTTOM, list, &mut state)
    });
    assert!(typed.field.changed);
    assert_eq!(solid(&scene, MODAL_SCRIM), [WINDOW]);
    assert_eq!(
        solid(&scene, SURFACE_RAISED),
        [Rect::new(16.0, 106.0, 608.0, 264.0)]
    );
    assert_eq!(
        solid(&scene, SURFACE_ACTIVE),
        [Rect::new(24.0, 190.0, 592.0, 32.0)]
    );
    assert!(solid(&scene, ACCENT_SELECTION).contains(&Rect::new(24.0, 194.0, 2.0, 24.0)));
    let caps: Vec<_> = shortcuts[..5]
        .iter()
        .copied()
        .chain(["Tab"])
        .map(|keycap| {
            text_at(
                &scene,
                &mut fonts,
                keycap,
                TEXT_10.medium(),
                TEXT_SECONDARY,
                None,
            )
            .unwrap()
        })
        .collect();
    assert!(caps.windows(2).all(|pair| pair[0].y < pair[1].y));
    let cap_faces: Vec<_> = solid(&scene, SHELL_INSET)
        .into_iter()
        .filter(|rect| rect.height == 16.0 && rect.right() == 608.0)
        .collect();
    assert_eq!(cap_faces.len(), caps.len());
    for (face, label) in cap_faces.into_iter().zip(&caps) {
        assert!(
            face.contains(*label),
            "the shortcut label sits on its keycap"
        );
    }
    for (index, label) in labels[..5].iter().enumerate() {
        let ink = if [1, 2].contains(&index) {
            TEXT_DISABLED
        } else {
            TEXT_PRIMARY
        };
        assert!(
            text_at(&scene, &mut fonts, label, TEXT_12, ink, None).is_some(),
            "{label}"
        );
    }
    assert!(text_at(&scene, &mut fonts, labels[5], TEXT_12, TEXT_PRIMARY, None).is_none());
    let ask = text_at(
        &scene,
        &mut fonts,
        "Ask Assistant: \"warm reverb\"",
        TEXT_12,
        TEXT_DISABLED,
        None,
    )
    .unwrap();
    assert!(ask.y > caps[4].y);
    for reason in [
        "Open a project first.",
        "Not available right now.",
        "Select a track, clip, range or device to ask about.",
    ] {
        assert!(
            text_at(&scene, &mut fonts, reason, TEXT_11, TEXT_MUTED, None).is_some(),
            "{reason}"
        );
    }

    rig.size = (1280, 720);
    let (_, wide) = bar_frame(&mut rig, &[], |ui| {
        ui.command_bar(TRANSPORT_BOTTOM, list, &mut state)
    });
    assert_eq!(
        solid(&wide, SURFACE_RAISED),
        [Rect::new(280.0, 106.0, 720.0, 264.0)]
    );
}

#[test]
fn ask_draws_its_send_preview_and_leaves_both_buttons_disabled() {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut state = CommandBarState::default();
    let mut fonts = TextSystem::bundled();
    let view = ask(
        AskQuestion::Browser("Find a warm reverb"),
        AskUnavailable::NotConfigured,
    );
    let (_, scene) = bar_frame(&mut rig, &[], |ui| {
        ui.command_bar(TRANSPORT_BOTTOM, view, &mut state)
    });
    assert_eq!(
        solid(&scene, SURFACE_RAISED),
        [Rect::new(16.0, 106.0, 608.0, 268.0)]
    );
    for label in ["Scope", "Sends", "Never sends", "Service"] {
        assert!(
            text_at(
                &scene,
                &mut fonts,
                label,
                TEXT_12.medium(),
                TEXT_SECONDARY,
                None
            )
            .is_some(),
            "{label}"
        );
    }
    for button in ["Choose service…", "Send"] {
        assert!(
            text_at(
                &scene,
                &mut fonts,
                button,
                TEXT_12.medium(),
                TEXT_DISABLED,
                None
            )
            .is_some(),
            "{button}"
        );
    }
    for (label, style, color) in [
        ("Find a warm reverb", TEXT_11, TEXT_PRIMARY),
        ("Target: a new track", TEXT_12, TEXT_PRIMARY),
        (
            "Question · tempo 120 · built-in device and preset names",
            TEXT_12,
            TEXT_PRIMARY,
        ),
        ("Not configured", TEXT_12, TEXT_PRIMARY),
        ("No assistant is set up yet.", TEXT_12, TEXT_MUTED),
        ("Your own samples are never sent.", TEXT_11, TEXT_MUTED),
        (
            "Nothing leaves this device until you press Send.",
            TEXT_12,
            TEXT_SECONDARY,
        ),
    ] {
        assert!(
            text_at(&scene, &mut fonts, label, style, color, None).is_some(),
            "{label}"
        );
    }
    let never = "Audio · other tracks · project name · collaborator · file paths and file names · audio and MIDI hardware names";
    let width = 476.0;
    let wrapped = fonts.layout(never, TEXT_12, Some(width));
    assert_eq!(wrapped.line_count(), 2);
    assert!(text_at(
        &scene,
        &mut fonts,
        never,
        TEXT_12,
        TEXT_PRIMARY,
        Some(width)
    )
    .is_some());

    for at in [Point::new(500.0, 286.0), Point::new(72.0, 334.0)] {
        assert!(rig.ui.keeps_focus_at(at));
        let (reply, _) = bar_frame(&mut rig, &tap(at), |ui| {
            ui.command_bar(TRANSPORT_BOTTOM, view, &mut state)
        });
        assert_eq!(reply, CommandBarResponse::default());
        assert!(rig.ui.wants_keyboard());
    }
    for (question, copy) in [
        (
            AskQuestion::Editable,
            "Offline: Ask is unavailable. Local commands keep working.",
        ),
        (
            AskQuestion::Browser("warm reverb"),
            "Offline: Ask is unavailable. Search keeps working.",
        ),
    ] {
        let (_, offline) = bar_frame(&mut rig, &[], |ui| {
            ui.command_bar(
                TRANSPORT_BOTTOM,
                ask(question, AskUnavailable::Offline),
                &mut state,
            )
        });
        assert!(text_at(&offline, &mut fonts, copy, TEXT_12, TEXT_MUTED, None).is_some());
    }
}

#[test]
fn the_read_only_question_shows_three_lines_and_clips_the_fourth() {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut state = CommandBarState::default();
    let mut fonts = TextSystem::bundled();
    let lines = [
        "First question line",
        "Second question line",
        "Third question line",
        "Fourth question line",
    ];
    let question = lines.join("\n");
    let view = ask(
        AskQuestion::Browser(&question),
        AskUnavailable::NotConfigured,
    );
    let (_, scene) = bar_frame(&mut rig, &[], |ui| {
        ui.command_bar(TRANSPORT_BOTTOM, view, &mut state)
    });
    assert_eq!(
        fonts.layout(&question, TEXT_11, Some(568.0)).line_count(),
        4
    );
    let visible = lines[..3]
        .iter()
        .map(|line| {
            text_at(&scene, &mut fonts, line, TEXT_11, TEXT_PRIMARY, None)
                .unwrap_or_else(|| panic!("{line} should be visible"))
        })
        .collect::<Vec<_>>();
    assert_eq!(visible[2].y - visible[0].y, 2.0 * TEXT_11.line_height);
    let fourth_origin = Point::new(visible[0].x, visible[0].y + 3.0 * TEXT_11.line_height);
    let mut unclipped = Scene::with_scale(scene.width(), scene.height(), scene.scale(), SHELL_BASE);
    let fourth_layout = fonts.layout(lines[3], TEXT_11, None);
    fonts.draw(&mut unclipped, &fourth_layout, fourth_origin, TEXT_PRIMARY);
    let fourth = visible_masks(&unclipped, TEXT_PRIMARY);
    assert!(!fourth.is_empty());
    let rendered = visible_masks(&scene, TEXT_PRIMARY);
    for (x, y, mask, _) in fourth {
        assert!(rendered
            .iter()
            .all(|&(ax, ay, glyph, _)| (ax, ay, glyph) != (x, y, mask)));
    }
}

#[test]
fn a_partially_clipped_glyph_cannot_match_the_full_text() {
    let mut fonts = TextSystem::bundled();
    let text = "Last glyph W";
    let layout = fonts.layout(text, TEXT_12, None);
    let mut full = Scene::new(180, 60, SHELL_BASE);
    let origin = Point::new(20.0, 16.0);
    fonts.draw(&mut full, &layout, origin, TEXT_PRIMARY);
    assert_eq!(
        text_at(&full, &mut fonts, text, TEXT_12, TEXT_PRIMARY, None),
        Some(origin)
    );

    let viewport = Rect::new(0.0, 0.0, 180.0, 60.0);
    let Command::Mask { x, y, mask, .. } = full.commands().last().unwrap() else {
        panic!("expected the last glyph's mask");
    };
    assert!(mask.width() > 1);
    let mut clipped = Scene::new(180, 60, SHELL_BASE);
    clipped.push(Command::PushClip(viewport));
    clipped.push(Command::PushClip(Rect::new(
        0.0,
        0.0,
        *x as f32 + 1.0,
        60.0,
    )));
    for command in full.commands() {
        clipped.push(command.clone());
    }
    clipped.push(Command::PopClip);
    clipped.push(Command::PopClip);
    assert!(text_at(&clipped, &mut fonts, text, TEXT_12, TEXT_PRIMARY, None).is_none());
    assert!(visible_masks(&clipped, TEXT_PRIMARY)
        .iter()
        .any(|&(ax, ay, glyph, whole)| !whole && (ax, ay, glyph) == (*x, *y, mask.as_ref())));
}

#[test]
fn the_scrim_owns_clicks_and_keyboard_focus_in_both_views() {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut state = CommandBarState::default();
    let mut below = TextField::new("keep this");
    rig.ui.focus(UNDER);
    let lists = CommandBarView::Commands(CommandListView {
        suggestions: &[],
        selected: None,
        ask_unavailable: Some(AskUnavailable::NotConfigured),
        mode: CommandListMode::Run,
    });
    let outside = Point::new(25.0, 60.0);
    for view in [
        lists,
        ask(
            AskQuestion::Browser("reverb"),
            AskUnavailable::NotConfigured,
        ),
    ] {
        let mut draw = |ui: &mut purloom_ui::Ui| {
            let reply = ui.command_bar(TRANSPORT_BOTTOM, view, &mut state);
            let base = ui.text_field(UNDER, WINDOW, &mut below);
            (reply, base)
        };
        bar_frame(&mut rig, &[], &mut draw);
        let mut events = tap(outside).to_vec();
        events.extend([Event::Text("x".to_owned()), press(Key::Escape)]);
        let ((reply, base), _) = bar_frame(&mut rig, &events, &mut draw);
        assert!(reply.outside_pressed && reply.escape_pressed);
        assert!(!base.changed && !base.focused && !base.cancelled);
        assert!(!rig.ui.keyboard_free_at(events.len() - 1));
        let ((reply, _), _) = bar_frame(&mut rig, &[press(Key::Tab)], &mut draw);
        assert_eq!(reply.field.tab, view == lists);
    }
    assert_eq!(below.edit.text(), "keep this");
}

#[test]
fn opening_the_command_bar_cancels_a_held_button_and_accepts_fresh_pointer_input() {
    let button = Rect::new(25.0, 50.0, 86.0, 28.0);
    let query = Point::new(38.0, 132.0);
    let view = empty_commands();
    let draw = |ui: &mut Ui, open: Option<&mut CommandBarState>| {
        let overlay = open.map(|state| ui.command_bar(TRANSPORT_BOTTOM, view, state));
        let base = ui.action_button(UNDER, button, "Preview", ButtonKind::Plain, true);
        (overlay, base)
    };

    for release_on_open in [false, true] {
        let mut rig = Rig::sized(MIN_WINDOW);
        rig.frame(&[], |ui| draw(ui, None));
        let [down, up] = tap(button.center());
        let ((_, held), _) = rig.frame(&[down], |ui| draw(ui, None));
        assert!(held.drag_started && held.active);

        let mut state = CommandBarState {
            query: TextField::new("reverb"),
            ..CommandBarState::default()
        };
        let opening = if release_on_open {
            std::slice::from_ref(&up)
        } else {
            &[]
        };
        let ((overlay, base), _) = bar_frame(&mut rig, opening, |ui| draw(ui, Some(&mut state)));
        assert!(!overlay.unwrap().outside_pressed);
        assert!(base.drag_cancelled && !base.clicked && !base.active && !base.drag_ended);
        if !release_on_open {
            let ((overlay, base), _) = bar_frame(&mut rig, &[up], |ui| draw(ui, Some(&mut state)));
            assert!(!overlay.unwrap().outside_pressed && !base.clicked && !base.drag_ended);
        }

        let [down, up] = tap(query);
        bar_frame(&mut rig, &[down], |ui| draw(ui, Some(&mut state)));
        assert!(rig.ui.is_dragging());
        assert!(state.query.edit.cursor() < "reverb".len());
        bar_frame(&mut rig, &[up], |ui| draw(ui, Some(&mut state)));
        assert!(!rig.ui.is_dragging());

        let ((_, base), _) = rig.frame(&tap(button.center()), |ui| draw(ui, None));
        assert!(base.clicked);
        assert!(rig.ui.keyboard_free_at(0));

        let ((overlay, base), _) = bar_frame(&mut rig, &tap(button.center()), |ui| {
            draw(ui, Some(&mut state))
        });
        assert!(overlay.unwrap().field.focused && !base.clicked);
        assert!(!rig.ui.is_dragging());
    }
}

#[test]
fn a_base_field_cannot_reclaim_modal_focus_or_ime() {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut rename = TextField::default();
    let mut state = CommandBarState::default();
    rig.ui.focus(UNDER);
    rig.frame(&[], |ui| ui.text_field(UNDER, WINDOW, &mut rename));

    bar_frame(&mut rig, &[], |ui| {
        let bar = ui.command_bar(TRANSPORT_BOTTOM, empty_commands(), &mut state);
        assert!(bar.field.focused);
        let ime = ui.ime_request().unwrap();
        assert_ne!(ime.field, UNDER);
        if !ui.has_focus(UNDER) && rename.edit.text().is_empty() {
            rename.edit.set_text("Track");
            rename.edit.select_all();
            ui.focus(UNDER);
        }
        let reply = ui.text_field(UNDER, WINDOW, &mut rename);
        assert!(!reply.focused && !ui.has_focus(UNDER));
        ui.blur();
        assert_eq!(ui.focused(), Some(ime.field));
        assert_eq!(ui.ime_request(), Some(ime));
    });

    rig.ui.focus(UNDER);
    let events = [
        Event::Ime(ImeEvent::Commit("old modal IME".to_owned())),
        Event::Text("resumed".to_owned()),
    ];
    let (reply, _) = rig.frame(&events, |ui| ui.text_field(UNDER, WINDOW, &mut rename));
    assert!(reply.focused && reply.changed);
    assert_eq!(rename.edit.text(), "resumed");
    assert_eq!(rig.ui.ime_request().unwrap().field, UNDER);
}

#[test]
fn a_reserved_frame_that_skips_the_bar_releases_its_capture() {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut state = CommandBarState::default();
    let query = Point::new(38.0, 132.0);
    let draw_base = |ui: &mut Ui| ui.interact_button(UNDER, WINDOW, Button::Secondary);
    bar_frame(&mut rig, &[], |ui| {
        ui.command_bar(TRANSPORT_BOTTOM, empty_commands(), &mut state);
        draw_base(ui);
    });
    let [down, _] = tap(query);
    bar_frame(&mut rig, &[down], |ui| {
        assert!(ui.is_dragging());
        assert!(!draw_base(ui).active);
    });
    assert!(!rig.ui.is_dragging() && !rig.ui.needs_frame());
    assert_eq!(rig.ui.focused(), None);
    assert_eq!(rig.ui.ime_request(), None);

    let events = [
        Event::Wheel {
            at: query,
            dx: 0.0,
            dy: 3.0,
            modifiers: Modifiers::default(),
        },
        Event::ButtonPressed {
            button: Button::Secondary,
            at: query,
            modifiers: Modifiers::default(),
        },
        Event::ButtonReleased {
            button: Button::Secondary,
            at: query,
        },
    ];
    let (base, _) = rig.frame(&events, draw_base);
    assert!(base.clicked);
    assert_eq!(base.wheel, 3.0);

    let (reopened, _) = bar_frame(&mut rig, &[], |ui| {
        ui.command_bar(TRANSPORT_BOTTOM, empty_commands(), &mut state)
    });
    assert!(reopened.field.focused);
    assert!(rig.ui.ime_request().is_some());
}

#[test]
fn a_release_and_new_press_in_the_opening_frame_leave_the_base_selection_alone() {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut below = TextField::new("keep this selection");
    let mut state = CommandBarState::default();
    let field = Rect::new(24.0, 50.0, 200.0, 28.0);
    let button = Rect::new(240.0, 50.0, 90.0, 28.0);
    let button_id = WidgetId::new("test.base_button");
    let draw_base = |ui: &mut Ui, below: &mut TextField| {
        let field = ui.text_field(UNDER, field, below);
        let button = ui.action_button(button_id, button, "Preview", ButtonKind::Plain, true);
        (field, button)
    };

    rig.ui.focus(UNDER);
    rig.frame(&[], |ui| draw_base(ui, &mut below));
    let [down, _] = tap(Point::new(34.0, 64.0));
    rig.frame(&[down], |ui| draw_base(ui, &mut below));
    assert!(rig.ui.is_dragging());
    let before = below.edit.clone();

    let at = Point::new(150.0, 64.0);
    let [next, _] = tap(button.center());
    let events = [
        Event::PointerMoved(at),
        Event::PointerReleased { at },
        next,
        Event::Wheel {
            at,
            dx: 0.0,
            dy: 2.0,
            modifiers: Modifiers::default(),
        },
        Event::Text("new query".to_owned()),
        press(Key::Tab),
    ];
    let (overlay, _) = bar_frame(&mut rig, &events, |ui| {
        let (field, button) = draw_base(ui, &mut below);
        assert!(!field.changed && !field.tab && !button.drag_started && !button.clicked);
        assert!(ui.events().is_empty());
        assert_eq!(ui.wheel_over(WINDOW), 0.0);
        assert!(!ui.keyboard_free_at(events.len() - 1));
        ui.command_bar(TRANSPORT_BOTTOM, empty_commands(), &mut state)
    });
    assert!(!rig.ui.is_dragging());
    assert_eq!(below.edit, before);
    assert!(overlay.field.changed && overlay.field.tab && !overlay.outside_pressed);
    assert_eq!(state.query.edit.text(), "new query");
}

#[test]
fn an_ime_commit_belongs_to_its_old_field_until_the_modal_ime_owner_is_ready() {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut below = TextField::new("Draft: ");
    let mut state = CommandBarState::default();
    rig.ui.focus(UNDER);
    rig.frame(
        &[Event::Ime(ImeEvent::Preedit {
            text: "nihon".to_owned(),
            cursor: None,
        })],
        |ui| ui.text_field(UNDER, WINDOW, &mut below),
    );
    assert!(below.edit.preedit().is_some());

    let batch = [
        Event::Ime(ImeEvent::Commit("日本".to_owned())),
        Event::Key {
            key: Key::K,
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                control: !cfg!(target_os = "macos"),
                meta: cfg!(target_os = "macos"),
                ..Modifiers::default()
            },
        },
        Event::Ime(ImeEvent::Commit("旧".to_owned())),
        Event::Text("reverb".to_owned()),
    ];
    let shortcut = batch
        .iter()
        .position(|event| matches!(event, Event::Key { key: Key::K, modifiers, .. } if modifiers.primary()))
        .unwrap();
    let (prefix, opening) = batch.split_at(shortcut);
    let (old_field, _) = rig.frame(prefix, |ui| ui.text_field(UNDER, WINDOW, &mut below));
    assert!(old_field.changed);
    assert_eq!(below.edit.text(), "Draft: 日本");

    let mut draw = |ui: &mut Ui| {
        let overlay = ui.command_bar(TRANSPORT_BOTTOM, empty_commands(), &mut state);
        let old_field = ui.text_field(UNDER, WINDOW, &mut below);
        assert!(!old_field.changed && !old_field.focused);
        overlay
    };
    let (opened, _) = bar_frame(&mut rig, &opening[1..], &mut draw);
    assert!(opened.field.changed && opened.field.focused);
    let (continued, _) = bar_frame(
        &mut rig,
        &[
            Event::Ime(ImeEvent::Commit(" 新".to_owned())),
            press(Key::Tab),
        ],
        &mut draw,
    );
    assert!(continued.field.changed && continued.field.tab);
    assert_eq!(state.query.edit.text(), "reverb 新");
    assert_eq!(below.edit.text(), "Draft: 日本");
}

#[test]
fn a_printable_opening_key_consumes_only_its_own_paired_text() {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut below = TextField::default();
    let mut state = CommandBarState::default();
    let native_batch = [
        Event::Text("prefix".to_owned()),
        press(Key::K),
        Event::Text("k".to_owned()),
        Event::Text("k".to_owned()),
    ];
    let (prefix, opening_key_and_suffix) = native_batch.split_at(1);
    let (_, suffix) = opening_key_and_suffix.split_at(2);
    rig.ui.focus(UNDER);
    rig.frame(prefix, |ui| ui.text_field(UNDER, WINDOW, &mut below));
    let (opened, _) = bar_frame(&mut rig, suffix, |ui| {
        let bar = ui.command_bar(TRANSPORT_BOTTOM, empty_commands(), &mut state);
        let field = ui.text_field(UNDER, WINDOW, &mut below);
        assert!(!field.changed && !field.focused);
        bar
    });
    assert!(opened.field.changed);
    assert_eq!(below.edit.text(), "prefix");
    assert_eq!(state.query.edit.text(), "k");
}

const ROWS_TOP: f32 = 158.0;
const ROW_HEIGHT: f32 = 32.0;
const PIN_CELL: f32 = 24.0;
const ROW_LABELS: [&str; 5] = ["Open project…", "Save", "Undo", "Redo", "Zoom to fit"];

fn row_at(index: usize) -> Rect {
    Rect::new(
        24.0,
        ROWS_TOP + ROW_HEIGHT * index as f32,
        592.0,
        ROW_HEIGHT,
    )
}

fn pin_cell_at(index: usize) -> Rect {
    let row = row_at(index);
    Rect::new(
        row.right() - 8.0 - PIN_CELL,
        row.y + 4.0,
        PIN_CELL,
        PIN_CELL,
    )
}

fn plain(label: &str) -> CommandSuggestion<'_> {
    CommandSuggestion {
        label,
        shortcut: None,
        group: None,
        icon: None,
        availability: CommandAvailability::Available,
        pin: None,
    }
}

fn pinnable(label: &str, pinned: bool) -> CommandSuggestion<'_> {
    CommandSuggestion {
        pin: Some(pinned),
        ..plain(label)
    }
}

fn run_list<'a>(
    suggestions: &'a [CommandSuggestion<'a>],
    selected: Option<CommandBarSelection>,
) -> CommandBarView<'a> {
    CommandBarView::Commands(CommandListView {
        suggestions,
        selected,
        ask_unavailable: None,
        mode: CommandListMode::Run,
    })
}

fn draw_list(
    rig: &mut Rig,
    state: &mut CommandBarState,
    view: CommandBarView<'_>,
    events: &[Event],
) -> (CommandBarResponse, Scene) {
    bar_frame(rig, events, |ui| {
        ui.command_bar(TRANSPORT_BOTTOM, view, state)
    })
}

fn rows_report(
    reply: CommandBarResponse,
) -> (
    Option<CommandBarSelection>,
    Option<CommandBarSelection>,
    Option<usize>,
) {
    (reply.hovered, reply.clicked, reply.pin_clicked)
}

#[test]
fn rows_report_hover_and_click_and_the_pin_cell_reports_its_own_click() {
    let mut suggestions: Vec<_> = ROW_LABELS
        .iter()
        .map(|label| pinnable(label, false))
        .collect();
    suggestions[1].availability = CommandAvailability::Unavailable(Some("Open a project first."));
    let view = run_list(&suggestions, None);
    let mut state = CommandBarState {
        query: TextField::new("warm"),
        ..CommandBarState::default()
    };
    let mut rig = Rig::sized(MIN_WINDOW);
    draw_list(&mut rig, &mut state, view, &[]);
    let (idle, _) = draw_list(&mut rig, &mut state, view, &[]);
    assert_eq!(rows_report(idle), (None, None, None));

    for (at, hovered) in [
        (row_at(2).center(), Some(CommandBarSelection::Suggestion(2))),
        (row_at(0).center(), Some(CommandBarSelection::Suggestion(0))),
        (
            pin_cell_at(1).center(),
            Some(CommandBarSelection::Suggestion(1)),
        ),
        (row_at(5).center(), Some(CommandBarSelection::Ask)),
        (Point::new(320.0, 360.0), None),
        (Point::new(25.0, 60.0), None),
    ] {
        let (moved, _) = draw_list(&mut rig, &mut state, view, &[Event::PointerMoved(at)]);
        assert_eq!(rows_report(moved), (hovered, None, None), "{at:?}");
    }

    let (row, _) = draw_list(&mut rig, &mut state, view, &tap(row_at(3).center()));
    assert_eq!(
        rows_report(row),
        (
            Some(CommandBarSelection::Suggestion(3)),
            Some(CommandBarSelection::Suggestion(3)),
            None
        )
    );
    assert!(!row.outside_pressed);

    let (grey, _) = draw_list(&mut rig, &mut state, view, &tap(row_at(1).center()));
    assert_eq!(grey.clicked, Some(CommandBarSelection::Suggestion(1)));

    let (pin, _) = draw_list(&mut rig, &mut state, view, &tap(pin_cell_at(1).center()));
    assert_eq!(
        rows_report(pin),
        (Some(CommandBarSelection::Suggestion(1)), None, Some(1))
    );
    assert!(!pin.outside_pressed);

    let (ask, _) = draw_list(&mut rig, &mut state, view, &tap(row_at(5).center()));
    assert_eq!(ask.clicked, Some(CommandBarSelection::Ask));
    assert_eq!(ask.pin_clicked, None);

    let (blank, _) = draw_list(&mut rig, &mut state, view, &tap(Point::new(320.0, 360.0)));
    assert_eq!(rows_report(blank).1, None);
    assert_eq!(blank.pin_clicked, None);
    assert!(!blank.outside_pressed);

    let (scrim, _) = draw_list(&mut rig, &mut state, view, &tap(Point::new(25.0, 60.0)));
    assert!(scrim.outside_pressed);
    assert_eq!((scrim.clicked, scrim.pin_clicked), (None, None));

    let [down, _] = tap(row_at(2).center());
    let [_, up] = tap(row_at(3).center());
    draw_list(&mut rig, &mut state, view, &[down]);
    let (dragged, _) = draw_list(&mut rig, &mut state, view, &[up]);
    assert_eq!((dragged.clicked, dragged.pin_clicked), (None, None));
}

#[test]
fn a_row_without_a_pin_has_no_pin_cell() {
    let suggestions: Vec<_> = ROW_LABELS.iter().map(|label| plain(label)).collect();
    let view = run_list(&suggestions, None);
    let mut state = CommandBarState::default();
    let mut rig = Rig::sized(MIN_WINDOW);
    draw_list(&mut rig, &mut state, view, &[]);
    let (reply, _) = draw_list(&mut rig, &mut state, view, &tap(pin_cell_at(2).center()));
    assert_eq!(reply.clicked, Some(CommandBarSelection::Suggestion(2)));
    assert_eq!(reply.pin_clicked, None);
}

#[test]
fn a_row_that_appears_in_a_frame_does_not_take_that_frames_press() {
    let suggestions = [plain("Open project…"), plain("Save"), plain("Undo")];
    let view = run_list(&suggestions, None);
    let mut state = CommandBarState::default();
    let mut rig = Rig::sized(MIN_WINDOW);
    draw_list(&mut rig, &mut state, view, &[]);
    draw_list(&mut rig, &mut state, view, &[]);
    state.query = TextField::new("warm");
    let at = row_at(3).center();
    let (first, _) = draw_list(&mut rig, &mut state, view, &tap(at));
    assert_eq!(rows_report(first), (None, None, None));
    assert!(!first.outside_pressed);
    let (second, _) = draw_list(&mut rig, &mut state, view, &tap(at));
    assert_eq!(second.clicked, Some(CommandBarSelection::Ask));
}

#[test]
fn hovering_and_clicking_rows_and_pins_leave_the_query_focus_and_preedit_alone() {
    let suggestions: Vec<_> = ROW_LABELS
        .iter()
        .map(|label| pinnable(label, false))
        .collect();
    let view = run_list(&suggestions, Some(CommandBarSelection::Suggestion(0)));
    let mut state = CommandBarState::default();
    let mut rig = Rig::sized(MIN_WINDOW);
    draw_list(&mut rig, &mut state, view, &[]);
    let typing = [
        Event::Text("warm reverb".to_owned()),
        press(Key::Left),
        press(Key::Left),
        press(Key::Left),
        Event::Ime(ImeEvent::Preedit {
            text: "nihon".to_owned(),
            cursor: None,
        }),
    ];
    draw_list(&mut rig, &mut state, view, &typing);
    let before = state.query.edit.clone();
    assert!(before.preedit().is_some());
    assert!(before.cursor() < "warm reverb".len());
    let query = rig.ui.ime_request().expect("the query is typing").field;
    assert_eq!(rig.ui.focused(), Some(query));

    for at in [
        row_at(2).center(),
        pin_cell_at(3).center(),
        row_at(5).center(),
    ] {
        assert!(rig.ui.keeps_focus_at(at), "{at:?}");
        for events in [vec![Event::PointerMoved(at)], tap(at).to_vec()] {
            draw_list(&mut rig, &mut state, view, &events);
            assert_eq!(rig.ui.focused(), Some(query), "{at:?}");
            assert_eq!(state.query.edit, before, "{at:?}");
            assert_eq!(rig.ui.ime_request().map(|ime| ime.field), Some(query));
        }
    }
}

#[test]
fn clicks_on_rows_and_pins_do_not_reach_the_controls_underneath() {
    let suggestions: Vec<_> = ROW_LABELS
        .iter()
        .map(|label| pinnable(label, false))
        .collect();
    let view = run_list(&suggestions, None);
    let mut state = CommandBarState {
        query: TextField::new("warm"),
        ..CommandBarState::default()
    };
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut draw = |ui: &mut Ui| {
        let reply = ui.command_bar(TRANSPORT_BOTTOM, view, &mut state);
        (reply, ui.interact(UNDER, WINDOW))
    };
    bar_frame(&mut rig, &[], &mut draw);
    for at in [
        row_at(0).center(),
        pin_cell_at(4).center(),
        row_at(5).center(),
    ] {
        let ((reply, base), _) = bar_frame(&mut rig, &tap(at), &mut draw);
        assert!(
            reply.clicked.is_some() || reply.pin_clicked.is_some(),
            "{at:?}"
        );
        assert!(
            !base.pressed && !base.released && !base.clicked && !base.active,
            "{at:?}"
        );
        assert!(!rig.ui.is_dragging());
    }
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

fn marks_in(scene: &Scene, cell: Rect) -> Vec<(bool, Color)> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Path {
                fill: Some(color),
                stroke: None,
                ..
            } if command.bounds(1.0).is_some_and(|b| inside(b, cell)) => Some((true, *color)),
            Command::Path {
                fill: None,
                stroke: Some(style),
                ..
            } if command.bounds(1.0).is_some_and(|b| inside(b, cell)) => Some((false, style.color)),
            _ => None,
        })
        .collect()
}

const RUN_FOOTER: &str = "↑↓ choose     Enter run     Tab ask     Esc close";
const PIN_FOOTER: &str = "↑↓ choose     Enter pin or unpin     Esc close";
const PIN_HINT: &str = "Pin to Top Bar";
const UNPIN_HINT: &str = "Unpin from Top Bar";
const KEYCAP_RIGHT_BESIDE_A_CELL: f32 = 580.0;

fn pin_rows() -> [CommandSuggestion<'static>; 5] {
    [
        pinnable("Open project…", false),
        pinnable("Save", true),
        pinnable("Undo", false),
        pinnable("Redo", true),
        plain("Zoom to fit"),
    ]
}

fn shown_after(
    suggestions: &[CommandSuggestion<'_>],
    selected: Option<usize>,
    events: &[Event],
) -> Scene {
    let view = run_list(suggestions, selected.map(CommandBarSelection::Suggestion));
    let mut state = CommandBarState::default();
    let mut rig = Rig::sized(MIN_WINDOW);
    draw_list(&mut rig, &mut state, view, &[]);
    draw_list(&mut rig, &mut state, view, events).1
}

fn shown(
    suggestions: &[CommandSuggestion<'_>],
    selected: Option<usize>,
    hover: Option<Point>,
) -> Scene {
    let events: Vec<_> = hover.into_iter().map(Event::PointerMoved).collect();
    shown_after(suggestions, selected, &events)
}

fn press_at(at: Point) -> Event {
    tap(at)[0].clone()
}

fn footer_shows(scene: &Scene, fonts: &mut TextSystem, text: &str) -> bool {
    text_at(scene, fonts, text, TEXT_11, TEXT_MUTED, None)
        .is_some_and(|at| at.y >= row_at(pin_rows().len()).y)
}

fn hint_anywhere(scene: &Scene, fonts: &mut TextSystem) -> bool {
    [PIN_HINT, UNPIN_HINT]
        .into_iter()
        .any(|hint| text_at(scene, fonts, hint, TEXT_11, TEXT_MUTED, None).is_some())
}

fn hollow_pin(marks: &[(bool, Color)], ink: Color) -> bool {
    !marks.is_empty() && marks.iter().all(|&mark| mark == (false, ink))
}

fn solid_pin(marks: &[(bool, Color)], ink: Color) -> bool {
    marks.iter().any(|&(filled, _)| filled)
        && marks.iter().any(|&(filled, _)| !filled)
        && marks.iter().all(|&(_, color)| color == ink)
}

fn cell_marks(scene: &Scene, index: usize) -> Vec<(bool, Color)> {
    marks_in(scene, pin_cell_at(index))
}

#[test]
fn a_pin_shows_for_a_selected_or_hovered_row_and_every_pin_darkens_under_the_pointer() {
    let rows = pin_rows();
    let mut fonts = TextSystem::bundled();

    let selected_open = shown(&rows, Some(0), None);
    assert!(hollow_pin(&cell_marks(&selected_open, 0), TEXT_MUTED));
    assert!(solid_pin(&cell_marks(&selected_open, 1), ACCENT_SELECTION));
    assert!(cell_marks(&selected_open, 2).is_empty());
    assert!(solid_pin(&cell_marks(&selected_open, 3), ACCENT_SELECTION));
    assert!(cell_marks(&selected_open, 4).is_empty());
    assert!(!hint_anywhere(&selected_open, &mut fonts));

    let hovered_undo = shown(&rows, None, Some(row_at(2).center()));
    assert!(hollow_pin(&cell_marks(&hovered_undo, 2), TEXT_MUTED));
    assert!(cell_marks(&hovered_undo, 0).is_empty());
    assert!(!hint_anywhere(&hovered_undo, &mut fonts));

    let on_the_cell = shown(&rows, None, Some(pin_cell_at(2).center()));
    assert!(hollow_pin(&cell_marks(&on_the_cell, 2), TEXT_PRIMARY));

    let on_pinned_cell = shown(&rows, None, Some(pin_cell_at(3).center()));
    assert!(solid_pin(&cell_marks(&on_pinned_cell, 3), TEXT_PRIMARY));
    assert!(solid_pin(&cell_marks(&on_pinned_cell, 1), ACCENT_SELECTION));

    let on_pinned_row = shown(&rows, None, Some(row_at(3).center()));
    assert!(solid_pin(&cell_marks(&on_pinned_row, 3), ACCENT_SELECTION));

    let pressed_pinned = shown_after(&rows, None, &[press_at(pin_cell_at(3).center())]);
    assert!(solid_pin(&cell_marks(&pressed_pinned, 3), TEXT_PRIMARY));
    let pressed_open = shown_after(&rows, None, &[press_at(pin_cell_at(2).center())]);
    assert!(hollow_pin(&cell_marks(&pressed_open, 2), TEXT_PRIMARY));

    let plain_row = shown(&rows, Some(4), Some(row_at(4).center()));
    assert!(
        (0..5).all(|index| index == 1 || index == 3 || cell_marks(&plain_row, index).is_empty())
    );
}

fn near(a: Point, b: (f32, f32)) -> bool {
    (a.x - b.0).abs() < 0.01 && (a.y - b.1).abs() < 0.01
}

#[test]
fn the_pins_follow_the_product_path_in_a_twelve_unit_box() {
    let head = [
        (4.2, 1.8),
        (7.8, 1.8),
        (7.2, 4.8),
        (8.7, 6.45),
        (3.3, 6.45),
        (4.8, 4.8),
    ];
    let needle = [(6.0, 6.45), (6.0, 10.35)];
    let rows = pin_rows();
    let scene = shown(&rows, Some(0), None);
    let box_at = |index: usize| {
        let cell = pin_cell_at(index);
        Rect::new(cell.x + 6.0, cell.y + 6.0, 12.0, 12.0)
    };
    let paths_in = |index: usize| -> Vec<&Command> {
        let cell = pin_cell_at(index);
        scene
            .commands()
            .iter()
            .filter(|command| {
                matches!(command, Command::Path { .. })
                    && command.bounds(1.0).is_some_and(|b| inside(b, cell))
            })
            .collect()
    };
    let polyline_points = |verbs: &[PathVerb]| -> Vec<Point> {
        assert_eq!(verbs.last(), Some(&PathVerb::Close));
        verbs[..verbs.len() - 1]
            .iter()
            .enumerate()
            .map(|(i, verb)| match (i, *verb) {
                (0, PathVerb::MoveTo(p)) => p,
                (1.., PathVerb::LineTo(p)) => p,
                other => panic!("unexpected head verb: {other:?}"),
            })
            .collect()
    };

    for (index, filled, ink) in [(0, false, TEXT_MUTED), (1, true, ACCENT_SELECTION)] {
        let square = box_at(index);
        let drawn = paths_in(index);
        assert_eq!(drawn.len(), 2, "pin {index}: {drawn:?}");
        for command in &drawn {
            let bounds = command.bounds(1.0).expect("pin path bounds");
            assert!(
                inside(bounds, square),
                "pin {index} leaves 12px box: {bounds:?} vs {square:?}"
            );
        }
        let Command::Path {
            path: head_path,
            fill: head_fill,
            stroke: head_stroke,
        } = drawn[0]
        else {
            unreachable!()
        };
        if filled {
            assert_eq!(*head_fill, Some(ink), "pin {index} head fill");
            assert!(head_stroke.is_none(), "pin {index} head stroke");
        } else {
            assert!(head_fill.is_none(), "pin {index} head fill");
            let style = head_stroke.as_ref().expect("hollow pin head stroke");
            assert_eq!(style.color, ink, "pin {index} head ink");
            assert!(
                (style.width - 1.1).abs() < 0.05,
                "pin {index}: {}",
                style.width
            );
        }
        let head_pts = polyline_points(head_path.verbs());
        assert_eq!(head_pts.len(), head.len(), "pin {index}");
        for (point, &(px, py)) in head_pts.iter().zip(&head) {
            assert!(
                near(*point, (square.x + px, square.y + py)),
                "pin {index}: {point:?} vs ({}, {})",
                square.x + px,
                square.y + py
            );
        }

        let Command::Path {
            path: needle_path,
            fill: None,
            stroke: Some(needle_stroke),
        } = drawn[1]
        else {
            panic!("pin {index} expected stroked needle: {:?}", drawn[1]);
        };
        assert_eq!(needle_stroke.color, ink, "pin {index} needle ink");
        assert!(
            (needle_stroke.width - 1.125).abs() < 0.05,
            "pin {index}: {}",
            needle_stroke.width
        );
        let [PathVerb::MoveTo(from), PathVerb::LineTo(to)] = needle_path.verbs() else {
            panic!("pin {index} needle verbs: {:?}", needle_path.verbs());
        };
        assert!(near(
            *from,
            (square.x + needle[0].0, square.y + needle[0].1)
        ));
        assert!(near(*to, (square.x + needle[1].0, square.y + needle[1].1)));
    }
}

#[test]
fn a_row_without_a_pin_ignores_hover_and_keeps_its_right_edge() {
    let labels = ["Open project…", "Save", "Undo"];
    let rows = labels.map(|label| CommandSuggestion {
        shortcut: Some("Ctrl+S"),
        group: Some("File"),
        ..plain(label)
    });
    let idle = shown(&rows, None, None);
    let hovered = shown(&rows, None, Some(row_at(1).center()));
    assert_eq!(idle, hovered);
    let faces: Vec<_> = solid(&idle, SHELL_INSET)
        .into_iter()
        .filter(|face| face.height == 16.0)
        .collect();
    assert_eq!(faces.len(), 3);
    assert!(faces.iter().all(|face| face.right() == 608.0));
}

#[test]
fn every_keycap_keeps_its_place_whether_or_not_its_row_is_lit() {
    let rows = pin_rows().map(|row| CommandSuggestion {
        shortcut: Some("Ctrl+S"),
        group: Some("File"),
        ..row
    });
    let rows = &rows[..4];
    let scene = shown(rows, Some(1), Some(row_at(3).center()));
    let faces: Vec<_> = solid(&scene, SHELL_INSET)
        .into_iter()
        .filter(|face| face.height == 16.0)
        .collect();
    assert_eq!(faces.len(), 4);
    for (index, face) in faces.iter().enumerate() {
        assert_eq!(face.right(), KEYCAP_RIGHT_BESIDE_A_CELL, "row {index}");
        assert!(inside(*face, row_at(index)));
    }
    let idle = shown(rows, None, None);
    assert_eq!(
        solid(&idle, SHELL_INSET)
            .into_iter()
            .filter(|face| face.height == 16.0)
            .collect::<Vec<_>>(),
        faces
    );
}

#[test]
fn a_pin_cell_pushes_the_row_content_left_and_only_the_title_is_cut() {
    let mut fonts = TextSystem::bundled();
    let panel = Rect::new(16.0, 106.0, 608.0, 264.0);
    let words = "Reset the arrangement view to show every clip in the project at once";
    let mut stages = [false; 2];
    for count in 1..=words.split(' ').count() {
        let label = words.split(' ').take(count).collect::<Vec<_>>().join(" ");
        let row = CommandSuggestion {
            shortcut: Some("Ctrl+Shift+Alt+K"),
            group: Some("Arrangement"),
            icon: Some("Z"),
            ..pinnable(&label, false)
        };
        let scene = shown(&[row], Some(0), None);
        let whole = text_at(&scene, &mut fonts, &label, TEXT_12, TEXT_PRIMARY, None).is_some();
        stages[usize::from(!whole)] = true;
        let first_word = words.split(' ').next().unwrap();
        assert!(
            text_at(&scene, &mut fonts, first_word, TEXT_12, TEXT_PRIMARY, None).is_some(),
            "{label}"
        );
        assert!(!hint_anywhere(&scene, &mut fonts), "{label}");
        assert!(hollow_pin(&cell_marks(&scene, 0), TEXT_MUTED), "{label}");
        let row_band = Rect::new(panel.x, row_at(0).y, panel.width, ROW_HEIGHT);
        for command in scene.commands() {
            if let Command::Mask { x, y, mask, .. } = command {
                let band = Rect::new(
                    *x as f32,
                    *y as f32,
                    mask.width() as f32,
                    mask.height() as f32,
                );
                if band.y >= row_band.y && band.bottom() <= row_band.bottom() {
                    assert!(inside(band, panel), "{band:?} leaves the panel for {label}");
                }
            }
        }
        let faces: Vec<_> = solid(&scene, SHELL_INSET)
            .into_iter()
            .filter(|face| face.height == 16.0)
            .collect();
        assert_eq!(faces.len(), 1);
        assert!(inside(faces[0], row_at(0)), "{label}");
        assert_eq!(faces[0].right(), KEYCAP_RIGHT_BESIDE_A_CELL, "{label}");
    }
    assert_eq!(
        stages, [true; 2],
        "a whole title and a cut title both occur"
    );
}

fn footer_rig() -> (Rig, CommandBarState) {
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut state = CommandBarState::default();
    draw_list(&mut rig, &mut state, run_list(&pin_rows(), None), &[]);
    (rig, state)
}

fn footer_frame(
    rig: &mut Rig,
    state: &mut CommandBarState,
    selected: Option<usize>,
    events: &[Event],
) -> Scene {
    let rows = pin_rows();
    let view = run_list(&rows, selected.map(CommandBarSelection::Suggestion));
    draw_list(rig, state, view, events).1
}

#[test]
fn the_footer_offers_to_pin_while_the_pointer_is_on_an_unpinned_rows_pin() {
    let mut fonts = TextSystem::bundled();
    let (mut rig, mut state) = footer_rig();
    let scene = footer_frame(
        &mut rig,
        &mut state,
        None,
        &[Event::PointerMoved(pin_cell_at(2).center())],
    );
    assert!(footer_shows(&scene, &mut fonts, PIN_HINT));
    assert!(!footer_shows(&scene, &mut fonts, RUN_FOOTER));
    assert!(!footer_shows(&scene, &mut fonts, UNPIN_HINT));
    let pressed = footer_frame(
        &mut rig,
        &mut state,
        None,
        &[press_at(pin_cell_at(2).center())],
    );
    assert!(footer_shows(&pressed, &mut fonts, PIN_HINT));
}

#[test]
fn the_footer_offers_to_unpin_while_the_pointer_is_on_a_pinned_rows_pin() {
    let mut fonts = TextSystem::bundled();
    let (mut rig, mut state) = footer_rig();
    let scene = footer_frame(
        &mut rig,
        &mut state,
        Some(0),
        &[Event::PointerMoved(pin_cell_at(1).center())],
    );
    assert!(footer_shows(&scene, &mut fonts, UNPIN_HINT));
    assert!(!footer_shows(&scene, &mut fonts, RUN_FOOTER));
    assert!(!footer_shows(&scene, &mut fonts, PIN_HINT));
}

#[test]
fn the_footer_returns_when_the_pointer_leaves_the_pin() {
    let mut fonts = TextSystem::bundled();
    let (mut rig, mut state) = footer_rig();
    let on = footer_frame(
        &mut rig,
        &mut state,
        None,
        &[Event::PointerMoved(pin_cell_at(0).center())],
    );
    assert!(footer_shows(&on, &mut fonts, PIN_HINT));
    for away in [
        row_at(0).center(),
        row_at(4).center(),
        Point::new(320.0, 360.0),
        Point::new(25.0, 60.0),
    ] {
        let off = footer_frame(&mut rig, &mut state, None, &[Event::PointerMoved(away)]);
        assert!(footer_shows(&off, &mut fonts, RUN_FOOTER), "{away:?}");
        assert!(!footer_shows(&off, &mut fonts, PIN_HINT), "{away:?}");
        footer_frame(
            &mut rig,
            &mut state,
            None,
            &[Event::PointerMoved(pin_cell_at(0).center())],
        );
    }
}

#[test]
fn a_keyboard_selection_leaves_the_footer_alone() {
    let mut fonts = TextSystem::bundled();
    let (mut rig, mut state) = footer_rig();
    for selected in [Some(0), Some(1), Some(4)] {
        let scene = footer_frame(&mut rig, &mut state, selected, &[]);
        assert!(footer_shows(&scene, &mut fonts, RUN_FOOTER), "{selected:?}");
        assert!(!hint_anywhere(&scene, &mut fonts), "{selected:?}");
    }
}

#[test]
fn pin_mode_keeps_its_own_footer_under_the_pointer() {
    let mut fonts = TextSystem::bundled();
    let rows = pin_rows();
    let view = mode_list(
        &rows,
        CommandListMode::Pin,
        Some(CommandBarSelection::Suggestion(2)),
    );
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut state = CommandBarState::default();
    draw_list(&mut rig, &mut state, view, &[]);
    for cell in [0, 1, 4] {
        let (_, scene) = draw_list(
            &mut rig,
            &mut state,
            view,
            &[Event::PointerMoved(pin_cell_at(cell).center())],
        );
        let footer = text_at(&scene, &mut fonts, PIN_FOOTER, TEXT_11, TEXT_MUTED, None);
        assert!(footer.is_some_and(|at| at.y >= row_at(5).y), "cell {cell}");
        assert!(!hint_anywhere(&scene, &mut fonts), "cell {cell}");
    }
}

fn mode_list<'a>(
    suggestions: &'a [CommandSuggestion<'a>],
    mode: CommandListMode,
    selected: Option<CommandBarSelection>,
) -> CommandBarView<'a> {
    CommandBarView::Commands(CommandListView {
        suggestions,
        selected,
        ask_unavailable: None,
        mode,
    })
}

fn panel_height(scene: &Scene) -> f32 {
    let panels = solid(scene, SURFACE_RAISED);
    assert_eq!(panels.len(), 1);
    assert_eq!(
        (panels[0].x, panels[0].y, panels[0].width),
        (16.0, 106.0, 608.0)
    );
    panels[0].height
}

#[test]
fn pin_mode_swaps_the_prompt_and_footer_and_drops_the_ask_row() {
    let mut fonts = TextSystem::bundled();
    let run_footer = "↑↓ choose     Enter run     Tab ask     Esc close";
    let pin_footer = "↑↓ choose     Enter pin or unpin     Esc close";
    let run_prompt = "Search, or ask Assistant…";
    let pin_prompt = "Pin commands to the top bar…";
    let rows = [
        pinnable("Undo", false),
        pinnable("Redo", true),
        plain("Zoom to fit"),
    ];
    let has = |scene: &Scene, fonts: &mut TextSystem, text, style, ink| {
        text_at(scene, fonts, text, style, ink, None).is_some()
    };
    let mut rig = Rig::sized(MIN_WINDOW);
    let mut state = CommandBarState::default();

    let (_, run) = draw_list(
        &mut rig,
        &mut state,
        mode_list(&rows, CommandListMode::Run, None),
        &[],
    );
    assert!(has(&run, &mut fonts, run_prompt, TEXT_13, TEXT_MUTED));
    assert!(has(&run, &mut fonts, run_footer, TEXT_11, TEXT_MUTED));
    assert_eq!(panel_height(&run), 52.0 + 4.0 * 32.0 + 20.0);

    let pin_view = mode_list(
        &rows,
        CommandListMode::Pin,
        Some(CommandBarSelection::Suggestion(0)),
    );
    let (_, pin) = draw_list(&mut rig, &mut state, pin_view, &[]);
    assert!(has(&pin, &mut fonts, pin_prompt, TEXT_13, TEXT_MUTED));
    assert!(!has(&pin, &mut fonts, run_prompt, TEXT_13, TEXT_MUTED));
    assert!(has(&pin, &mut fonts, pin_footer, TEXT_11, TEXT_MUTED));
    assert!(!has(&pin, &mut fonts, run_footer, TEXT_11, TEXT_MUTED));
    assert_eq!(panel_height(&pin), 52.0 + 3.0 * 32.0 + 20.0);

    state.query = TextField::new("warm");
    let (_, typed) = draw_list(&mut rig, &mut state, pin_view, &[]);
    assert!(!has(&typed, &mut fonts, pin_prompt, TEXT_13, TEXT_MUTED));
    for ink in [TEXT_PRIMARY, TEXT_DISABLED] {
        assert!(!has(
            &typed,
            &mut fonts,
            "Ask Assistant: \"warm\"",
            TEXT_12,
            ink
        ));
    }
    assert!(!has(
        &typed,
        &mut fonts,
        "Tab",
        TEXT_10.medium(),
        TEXT_SECONDARY
    ));
    assert_eq!(panel_height(&typed), 52.0 + 3.0 * 32.0 + 20.0);

    let many: Vec<_> = ROW_LABELS
        .iter()
        .map(|label| pinnable(label, false))
        .collect();
    let (_, full) = draw_list(
        &mut rig,
        &mut state,
        mode_list(&many, CommandListMode::Pin, None),
        &[],
    );
    assert_eq!(panel_height(&full), 52.0 + 5.0 * 32.0 + 20.0);
    let (_, six) = draw_list(
        &mut rig,
        &mut state,
        mode_list(&many, CommandListMode::Run, None),
        &[],
    );
    assert_eq!(panel_height(&six), 52.0 + 6.0 * 32.0 + 20.0);
    let (_, none) = draw_list(
        &mut rig,
        &mut state,
        mode_list(&[], CommandListMode::Pin, None),
        &[],
    );
    assert_eq!(panel_height(&none), 52.0 + 20.0);

    state.query = TextField::default();
    let (_, back) = draw_list(
        &mut rig,
        &mut state,
        mode_list(&rows, CommandListMode::Run, None),
        &[],
    );
    assert!(has(&back, &mut fonts, run_prompt, TEXT_13, TEXT_MUTED));
    assert!(has(&back, &mut fonts, run_footer, TEXT_11, TEXT_MUTED));
    assert!(!has(&back, &mut fonts, pin_footer, TEXT_11, TEXT_MUTED));
    assert_eq!(panel_height(&back), 52.0 + 4.0 * 32.0 + 20.0);
}

#[test]
fn pin_mode_gives_every_row_a_pin_cell_and_no_ask_hit_region() {
    let rows: Vec<_> = ROW_LABELS.iter().map(|label| plain(label)).collect();
    let mut fonts = TextSystem::bundled();
    let view = mode_list(
        &rows,
        CommandListMode::Pin,
        Some(CommandBarSelection::Suggestion(2)),
    );
    let mut state = CommandBarState {
        query: TextField::new("warm"),
        ..CommandBarState::default()
    };
    let mut rig = Rig::sized(MIN_WINDOW);
    draw_list(&mut rig, &mut state, view, &[]);
    let (_, scene) = draw_list(&mut rig, &mut state, view, &[]);
    assert!(!hint_anywhere(&scene, &mut fonts));
    assert!(hollow_pin(&cell_marks(&scene, 2), TEXT_MUTED));
    for index in [0, 1, 3, 4] {
        assert!(marks_in(&scene, pin_cell_at(index)).is_empty());
    }

    let (pin, _) = draw_list(&mut rig, &mut state, view, &tap(pin_cell_at(4).center()));
    assert_eq!((pin.clicked, pin.pin_clicked), (None, Some(4)));
    let (row, _) = draw_list(&mut rig, &mut state, view, &tap(row_at(1).center()));
    assert_eq!(
        (row.clicked, row.pin_clicked),
        (Some(CommandBarSelection::Suggestion(1)), None)
    );
    let (below, _) = draw_list(&mut rig, &mut state, view, &tap(row_at(5).center()));
    assert_eq!(rows_report(below), (None, None, None));
    assert!(!below.outside_pressed);
    let (hover, _) = draw_list(
        &mut rig,
        &mut state,
        view,
        &[Event::PointerMoved(row_at(5).center())],
    );
    assert_eq!(hover.hovered, None);
}
