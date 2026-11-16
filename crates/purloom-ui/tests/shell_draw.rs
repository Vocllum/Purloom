use purloom_gfx::{Color, Command, Rect, Scene};
use purloom_ui::theme::{
    BORDER_SUBTLE, MODAL_SCRIM, RADIUS_CONTROL, RADIUS_PANEL, SHELL_BASE, SURFACE_ACTIVE,
    SURFACE_RAISED, TEXT_10, TEXT_12, TEXT_13, TEXT_15, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY,
};
use purloom_ui::{MenuState, TextLayout, TextSystem, ToastKind, Toasts, WidgetId};

mod common;
mod shell_rig;
use shell_rig::{fill, menu_items, p, paints, r, script, Rig};

const WINDOW: (u32, u32) = (400, 300);
const ANCHOR: Rect = Rect::new(20.0, 20.0, 60.0, 24.0);
const BAR: WidgetId = WidgetId::new("bar");
const DROP: WidgetId = WidgetId::new("drop");
const MENU: WidgetId = WidgetId::new("menu");
const DIALOG: WidgetId = WidgetId::new("dialog");
const TITLES: [&str; 3] = ["File", "Edit", "View"];
const BREAKS: [&str; 8] = [
    "\n", "\r\n", "\r", "\u{0B}", "\u{0C}", "\u{85}", "\u{2028}", "\u{2029}",
];

fn has_run(rig: &Rig, scene: &Scene) -> bool {
    let want = scene.commands();
    !want.is_empty() && rig.commands.windows(want.len()).any(|w| w == want)
}

fn menu_rig(size: (u32, u32), spec: &[&str], anchor: Rect, input: &str) -> (Rig, MenuState) {
    let (mut rig, items) = (Rig::new(size), menu_items(spec));
    let mut state = MenuState {
        open: true,
        anchor,
        highlighted: None,
    };
    for events in script(input, &|_| p(0., 0.)) {
        rig.frame(&events, |ui| ui.menu(MENU, &items, &mut state));
    }
    (rig, state)
}

#[test]
fn the_bar_draws_its_titles_in_text_13_primary_inside_its_own_rectangle() {
    let bar = r(13., 7., 300., 28.);
    let mut system = TextSystem::bundled();
    let mut scene = Scene::new(400, 300, SHELL_BASE);
    let top = (7. + (28. - TEXT_13.line_height) / 2.).round();
    let (mut x, mut cells) = (13_f32, Vec::new());
    for title in TITLES {
        let layout = system.layout(title, TEXT_13, None);
        system.draw(&mut scene, &layout, p((x + 12.).round(), top), TEXT_PRIMARY);
        cells.push(r(x, 11., layout.width() + 24., 20.));
        x += layout.width() + 24.;
    }
    let mut rig = Rig::new(WINDOW);
    rig.frame(&[], |ui| ui.menu_bar(BAR, bar, &TITLES, &mut None));
    assert!(has_run(&rig, &scene));
    let mut open = Some(1);
    rig.frame(&[], |ui| ui.menu_bar(BAR, bar, &TITLES, &mut open));
    let lit = fill(cells[1], RADIUS_CONTROL, SURFACE_ACTIVE);
    assert!(rig.commands.contains(&lit));
}

#[test]
fn the_dropdown_draws_its_caption_in_text_12_medium_and_its_arrow_in_the_last_20_pixels() {
    let mut system = TextSystem::bundled();
    let caption = system.truncated("Stereo", TEXT_12.medium(), 172.);
    let arrow = system.layout("\u{25BC}", TEXT_10, None);
    assert_eq!(arrow.missing_glyphs(), 0);
    assert!(system.layout("\u{25BE}", TEXT_10, None).missing_glyphs() > 0);
    let middle = |height: f32| (100. + (24. - height) / 2.).round();
    let mut scene = Scene::new(400, 300, SHELL_BASE);
    let at = p(108., middle(caption.height()));
    system.draw(&mut scene, &caption, at, TEXT_PRIMARY);
    let x = (300. - (20. + arrow.width()) / 2.).round();
    system.draw(&mut scene, &arrow, p(x, middle(arrow.height())), TEXT_MUTED);
    let mut rig = Rig::new(WINDOW);
    let mut state = MenuState::default();
    let button = r(100., 100., 200., 24.);
    rig.frame(&[], |ui| {
        ui.dropdown(DROP, button, "Stereo", &[], &mut state)
    });
    assert!(has_run(&rig, &scene));
}

#[test]
fn rows_are_drawn_with_the_tokens_of_the_spec() {
    let spec = ["*Loop", "~Snap@Ctrl+G|", "-Quit", "Done"];
    let commands = menu_rig(WINDOW, &spec, ANCHOR, "| move@60,80").0.commands;
    let dots: Vec<_> = commands
        .iter()
        .filter(|c| matches!(c, Command::Circle { .. }))
        .collect();
    let want = Command::Circle {
        center: p(32., 56.),
        radius: 3.,
        color: TEXT_PRIMARY,
    };
    assert_eq!(dots, [&want]);
    let highlight = fill(r(24., 68., 152., 24.), RADIUS_CONTROL, SURFACE_ACTIVE);
    let rule = fill(r(28., 96., 144., 1.), 0., BORDER_SUBTLE);
    assert!(commands.contains(&highlight) && commands.contains(&rule));
    let used = [TEXT_PRIMARY, TEXT_DISABLED, TEXT_MUTED];
    assert!(used.iter().all(|c| paints(&commands, *c)));
    let plain = menu_rig(WINDOW, &["Open", "Close"], ANCHOR, "").0.commands;
    assert!(!paints(&plain, TEXT_DISABLED) && !paints(&plain, TEXT_MUTED));
    let (idle, state) = menu_rig(WINDOW, &spec, ANCHOR, "| move@60,113");
    assert!(state.highlighted.is_none() && !paints(&idle.commands, SURFACE_ACTIVE));
}

#[test]
fn labels_and_shortcuts_sit_in_their_rows_and_a_long_label_is_cut_before_its_shortcut() {
    let long = "A very long label that needs far more room than the popup may ever take";
    let first = format!("{long}@Ctrl+Shift+S");
    let (rig, _) = menu_rig((600, 300), &[first.as_str(), "Open@F2"], ANCHOR, "");
    let mut system = TextSystem::bundled();
    let keys = system.layout("Ctrl+Shift+S", TEXT_13, None);
    let (f2, open) = (
        system.layout("F2", TEXT_13, None),
        system.layout("Open", TEXT_13, None),
    );
    let cut = system.truncated(long, TEXT_13, 360. - 12. - 12. - 24. - keys.width());
    assert!(cut.width() < system.layout(long, TEXT_13, None).width());
    let mut scene = Scene::new(600, 300, SHELL_BASE);
    system.draw(&mut scene, &cut, p(32., 47.), TEXT_PRIMARY);
    let right = |layout: &TextLayout| (368. - layout.width()).round();
    system.draw(&mut scene, &keys, p(right(&keys), 47.), TEXT_MUTED);
    system.draw(&mut scene, &open, p(32., 71.), TEXT_PRIMARY);
    system.draw(&mut scene, &f2, p(right(&f2), 71.), TEXT_MUTED);
    assert!(has_run(&rig, &scene));
}

#[test]
fn a_disabled_row_draws_its_label_and_its_shortcut_in_the_disabled_colour() {
    let mut system = TextSystem::bundled();
    let (label, keys) = (
        system.layout("Quit", TEXT_13, None),
        system.layout("Ctrl+Q", TEXT_13, None),
    );
    let mut scene = Scene::new(400, 300, SHELL_BASE);
    system.draw(&mut scene, &label, p(32., 47.), TEXT_DISABLED);
    let at = p((168. - keys.width()).round(), 47.);
    system.draw(&mut scene, &keys, at, TEXT_DISABLED);
    let (rig, _) = menu_rig(WINDOW, &["-Quit@Ctrl+Q"], ANCHOR, "");
    assert!(has_run(&rig, &scene));
}

#[test]
fn the_scrim_tints_the_window_above_the_base_layer() {
    let mut rig = Rig::new(WINDOW);
    let mark = fill(r(0., 0., 1., 1.), 0., Color::rgb(1, 2, 3));
    rig.frame(&[], |ui| {
        ui.begin_modal(DIALOG, "Export", (200.0, 120.0));
        ui.end_modal();
        ui.scene().push(mark.clone());
    });
    let tint = Color::rgb(0x0D, 0x0E, 0x10).with_alpha(0.55);
    let scrim = fill(r(0., 0., 400., 300.), 0., tint);
    let place = |wanted: &Command| rig.commands.iter().position(|c| c == wanted);
    assert!(place(&scrim).is_some() && place(&mark) < place(&scrim) && MODAL_SCRIM == tint);
    let panel = fill(r(100., 90., 200., 120.), RADIUS_PANEL, SURFACE_RAISED);
    let title = rig
        .commands
        .iter()
        .position(|c| matches!(c, Command::Mask { .. }));
    assert!(place(&scrim) < place(&panel) && place(&panel) < title);
}

#[test]
fn the_title_is_drawn_in_text_15_medium_inside_the_title_row() {
    let mut system = TextSystem::bundled();
    let title = system.truncated("Export", TEXT_15.medium(), 168.);
    let mut scene = Scene::new(400, 300, SHELL_BASE);
    let top = (90. + (40. - title.height()) / 2.).round();
    system.draw(&mut scene, &title, p(116., top), TEXT_PRIMARY);
    let mut rig = Rig::new(WINDOW);
    rig.frame(&[], |ui| {
        ui.begin_modal(DIALOG, "Export", (200.0, 120.0));
        ui.end_modal();
    });
    assert!(has_run(&rig, &scene));
}

#[test]
fn the_bar_and_the_dropdown_leave_no_clip_open_for_what_follows() {
    let mark = fill(r(0., 0., 1., 1.), 0., Color::rgb(1, 2, 3));
    let mut state = MenuState::default();
    for bar in [true, false] {
        let mut rig = Rig::new(WINDOW);
        rig.frame(&[], |ui| {
            if bar {
                ui.menu_bar(BAR, r(0., 0., 300., 28.), &TITLES, &mut None);
            } else {
                ui.dropdown(DROP, r(100., 100., 200., 24.), "A", &[], &mut state);
            }
            ui.scene().push(mark.clone());
        });
        let at = rig.commands.iter().position(|c| *c == mark).unwrap();
        let depth = rig.commands[..at]
            .iter()
            .fold(0, |depth, command| match command {
                Command::PushClip(_) => depth + 1,
                Command::PopClip => depth - 1,
                _ => depth,
            });
        assert_eq!(depth, 0, "bar {bar}");
    }
}

#[test]
fn line_breaks_in_menu_and_toast_text_draw_like_one_space_on_one_line() {
    let menu = |label: &str, keys: &str| {
        let spec = format!("{label}@{keys}");
        menu_rig(WINDOW, &[spec.as_str(), "Next"], ANCHOR, "")
            .0
            .commands
    };
    let toast = |text: &str| {
        let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
        toasts.push(text, ToastKind::Error, 0.);
        rig.frame_at(0.1, &[], |ui| ui.toasts(&mut toasts));
        rig.commands
    };
    let mut system = TextSystem::bundled();
    assert_eq!(system.layout("a\nb", TEXT_13, None).line_count(), 2);
    for raw in BREAKS {
        let (label, keys) = (format!("Save{raw}as"), format!("Ctrl{raw}S"));
        assert_eq!(menu(&label, &keys), menu("Save as", "Ctrl S"), "{raw:?}");
        let text = format!("Export failed{raw}Disk full");
        assert_eq!(toast(&text), toast("Export failed Disk full"), "{raw:?}");
    }
    assert_eq!(toast("Export failed\r\n"), toast("Export failed"));
    let long = "A very long label that needs far more room than the popup may ever take";
    for raw in BREAKS {
        let cut = menu(&format!("Open{raw}{long}"), "Ctrl S");
        assert_eq!(cut, menu(&format!("Open {long}"), "Ctrl S"), "{raw:?}");
    }
}
