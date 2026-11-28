use purloom_gfx::{Color, Command, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_RECORD, BORDER_STRONG, RADIUS_CONTROL, SHELL_BASE, SURFACE_RAISED, TEXT_13, TEXT_PRIMARY,
};
use purloom_ui::views::{shell_layout_for, ShellParts};
use purloom_ui::{Event, Interaction, TextLayout, TextSystem, ToastKind, Toasts, WidgetId};

mod common;
mod shell_rig;
use shell_rig::{fill, finite, numbers, p, r, script, Rig};

const WINDOW: (u32, u32) = (400, 300);
const DIALOG: WidgetId = WidgetId::new("dialog");
const OUTER: WidgetId = WidgetId::new("outer");
const BEFORE: WidgetId = WidgetId::new("before");
const AFTER: WidgetId = WidgetId::new("after");
const FIELD: WidgetId = WidgetId::new("field");
const BASE: WidgetId = WidgetId::new("base");
const BEFORE_RECT: Rect = Rect::new(20.0, 20.0, 60.0, 40.0);
const AFTER_RECT: Rect = Rect::new(320.0, 20.0, 60.0, 40.0);

#[derive(Default)]
struct Seen {
    before: Interaction,
    after: Interaction,
    field: Interaction,
    dismissed: bool,
}

fn at(name: &str) -> Point {
    match name {
        "before" => p(50., 40.),
        "after" => p(350., 40.),
        "title" => p(150., 100.),
        "content" => p(200., 162.),
        "corner" => p(399., 299.),
        _ => p(5., 5.),
    }
}

fn scene(rig: &mut Rig, events: &[Event], open: bool) -> Seen {
    rig.frame(events, |ui| {
        let before = ui.interact(BEFORE, BEFORE_RECT);
        let mut seen = Seen {
            before,
            ..Seen::default()
        };
        if open {
            let content = ui.begin_modal(DIALOG, "Export", (200.0, 120.0));
            seen.field = ui.interact(FIELD, content);
            if seen.field.pressed {
                ui.focus(FIELD);
            }
            seen.dismissed = ui.end_modal();
        }
        seen.after = ui.interact(AFTER, AFTER_RECT);
        seen
    })
}

fn play(rig: &mut Rig, text: &str, open: bool) -> Seen {
    let frames = script(text, &at);
    frames
        .iter()
        .fold(Seen::default(), |_, events| scene(rig, events, open))
}

fn opened() -> Rig {
    let mut rig = Rig::new(WINDOW);
    play(&mut rig, "|", false);
    play(&mut rig, "", true);
    rig
}

#[test]
fn the_dialog_is_centred_clamped_inside_the_window_and_never_negative() {
    let table = [
        "centred: 400 300 | 200 120 => 116 130 168 64 | 100 90 200 120",
        "larger than the window: 400 300 | 1000 1000 => 32 56 336 212 | 16 16 368 268",
        "infinite: 400 300 | inf inf => 32 56 336 212 | 16 16 368 268",
        "NaN and negative: 400 300 | NaN -5 => 200 150 0 0 | 200 150 0 0",
        "0 x 0 window: 0 0 | 200 120 => 0 0 0 0 | 0 0 0 0",
        "tiny window: 50 50 | 200 120 => 25 34 0 0 | 16 16 18 18",
        "narrow window: 60 300 | 200 120 => 30 130 0 64 | 16 90 28 120",
    ];
    for row in table {
        let (name, body) = row.split_once(": ").unwrap();
        let (given, want) = body.split_once(" => ").unwrap();
        let parts: Vec<Vec<f32>> = given.split(" | ").map(numbers).collect();
        let mut rig = Rig::new((parts[0][0] as u32, parts[0][1] as u32));
        let content = rig.frame(&[], |ui| {
            let content = ui.begin_modal(DIALOG, "Export", (parts[1][0], parts[1][1]));
            ui.end_modal();
            content
        });
        let wanted: Vec<Vec<f32>> = want.split(" | ").map(numbers).collect();
        let (c, d) = (&wanted[0], &wanted[1]);
        assert_eq!(content, r(c[0], c[1], c[2], c[3]), "{name}");
        assert_eq!(rig.popups(), [r(d[0], d[1], d[2], d[3])], "{name}");
    }
}

#[test]
fn the_scrim_blocks_press_hover_and_wheel_below_whatever_the_code_order() {
    let quiet = |hit: Interaction| !(hit.hovered || hit.pressed || hit.clicked || hit.wheel != 0.);
    let mut rig = opened();
    for spot in ["before", "after"] {
        let text = format!("move@{spot} wheel@{spot} down@{spot} up@{spot}");
        let seen = play(&mut rig, &text, true);
        assert!(quiet(seen.before) && quiet(seen.after), "{spot}");
    }
    let seen = play(&mut rig, "move@content wheel@content", true);
    assert!(seen.field.hovered && seen.field.wheel == 1.);
    let seen = play(&mut rig, "down@content", true);
    assert!(seen.field.pressed && !seen.dismissed && rig.ui.has_focus(FIELD));
    play(&mut rig, "up@content | |", false);
    assert!(play(&mut rig, "move@before", false).before.hovered);
}

#[test]
fn escape_and_a_press_outside_the_dialog_ask_to_dismiss() {
    let table = [
        "escape: Escape => dismissed",
        "escape repeat: Escape~ => ",
        "escape release: Escape^ => ",
        "other keys: Enter A => ",
        "press on the scrim: down@before => dismissed",
        "press on the empty scrim: down@corner => dismissed",
        "secondary on the scrim: rdown@before => ",
        "press on the title: down@title => ",
        "press on the content: down@content => ",
        "move and wheel: move@before wheel@title => ",
    ];
    for row in table {
        let (name, body) = row.split_once(": ").unwrap();
        let (input, want) = body.split_once("=>").unwrap();
        let seen = play(&mut opened(), input, true);
        assert_eq!(seen.dismissed, want.trim() == "dismissed", "{name}");
        assert!(!seen.before.pressed, "{name}");
    }
}

#[test]
fn the_dialog_takes_the_focus_and_leaves_widgets_inside_their_own() {
    let mut rig = Rig::new(WINDOW);
    play(&mut rig, "", false);
    rig.ui.focus(BEFORE);
    play(&mut rig, "", true);
    assert!(rig.ui.has_focus(DIALOG));
    play(&mut rig, "down@title | up@title", true);
    assert!(rig.ui.has_focus(DIALOG));
    play(&mut rig, "down@content", true);
    for text in ["", "", "up@content"] {
        assert!(rig.ui.has_focus(FIELD));
        play(&mut rig, text, true);
    }
    rig.ui.blur();
    play(&mut rig, "", true);
    assert!(rig.ui.has_focus(DIALOG));
}

#[test]
fn nested_modals_stack_and_a_forgotten_end_does_not_leak() {
    let mut rig = Rig::new(WINDOW);
    let mut run = |text: &str| {
        rig.frame(&script(text, &at)[0], |ui| {
            ui.begin_modal(OUTER, "Outer", (300.0, 200.0));
            ui.begin_modal(DIALOG, "Inner", (100.0, 60.0));
            (ui.end_modal(), ui.end_modal(), ui.end_modal())
        })
    };
    run("");
    assert_eq!(run(""), (false, false, false));
    assert_eq!(run("Escape"), (true, true, false));
    assert_eq!(run("down@corner"), (true, false, false));
    run("up@corner");
    assert_eq!(run("down@title"), (true, false, false));
    rig.frame(&script("Escape", &at)[0], |ui| {
        ui.begin_modal(DIALOG, "Forgot", (10.0, 10.0));
    });
    assert!(!rig.frame(&[], |ui| ui.end_modal()));
}

#[test]
fn an_end_modal_without_a_begin_leaves_the_overlay_of_the_caller_open() {
    let mut rig = Rig::new(WINDOW);
    let (inside, outside) = (
        fill(r(0., 0., 1., 1.), 0., Color::rgb(1, 2, 3)),
        fill(r(1., 1., 1., 1.), 0., Color::rgb(4, 5, 6)),
    );
    rig.frame(&[], |ui| {
        ui.begin_overlay();
        assert!(!ui.end_modal());
        ui.scene().push(inside.clone());
        ui.end_overlay();
        ui.scene().push(outside.clone());
    });
    let place = |wanted: &Command| rig.commands.iter().position(|c| c == wanted);
    assert!(place(&outside) < place(&inside));
}

fn bodies(commands: &[Command]) -> Vec<(Rect, f32)> {
    let body = |command: &Command| match command {
        Command::Rect {
            rect,
            radius: RADIUS_CONTROL,
            color,
        } => Some((*rect, color.a)),
        _ => None,
    };
    commands.iter().filter_map(body).collect()
}

fn width_of(text: &str) -> f32 {
    (TextSystem::bundled().layout(text, TEXT_13, None).width() + 24.).clamp(24., 420.)
}

fn toasts_at(rig: &mut Rig, now: f64, toasts: &mut Toasts) {
    rig.frame_at(now, &[], |ui| ui.toasts(toasts));
}

const TEXTS: [&str; 3] = ["Saved", "Exported to the folder", "Error!"];

struct Stage(Rig, Toasts, f64);

impl Stage {
    fn new() -> Self {
        let mut stage = Self(Rig::new(WINDOW), Toasts::default(), 0.);
        for text in TEXTS {
            stage.1.push(text, ToastKind::Info, 0.);
        }
        stage.run("|", &at);
        stage
    }

    fn run(&mut self, text: &str, place: &dyn Fn(&str) -> Point) -> Interaction {
        let mut seen = Interaction::default();
        for events in script(text, place) {
            self.2 += 0.1;
            let toasts = &mut self.1;
            seen = self.0.frame_at(self.2, &events, |ui| {
                let base = ui.interact(BASE, r(0., 0., 400., 300.));
                ui.toasts(toasts);
                base
            });
        }
        seen
    }
}

#[test]
fn toasts_stack_bottom_right_above_the_status_line_with_the_newest_at_the_bottom() {
    let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
    assert_eq!(toasts.len(), 0);
    assert!(toasts.is_empty());
    toasts_at(&mut rig, 0., &mut toasts);
    assert!(rig.commands.is_empty());
    let texts = ["Saved", "Exported to the folder", "Error!"];
    let kinds = [ToastKind::Info, ToastKind::Info, ToastKind::Error];
    for (text, kind) in texts.iter().zip(kinds) {
        toasts.push(text, kind, 0.);
    }
    toasts_at(&mut rig, 0., &mut toasts);
    let place = |(y, text): (f32, &str)| (r(384. - width_of(text), y, width_of(text), 34.), 1.);
    let want = [(226., texts[2]), (184., texts[1]), (142., texts[0])].map(place);
    assert_eq!(bodies(&rig.commands), want);
    let edge = |c: &&Command| matches!(c, Command::Rect { rect, color, .. } if *color == ACCENT_RECORD && (rect.width, rect.height) == (2., 34.));
    assert_eq!(rig.commands.iter().filter(edge).count(), 1);
    let strip = fill(r(want[0].0.x, 226., 2., 34.), 0., ACCENT_RECORD);
    assert_eq!(rig.commands[2], strip);
    for (shape, _) in bodies(&rig.commands) {
        let outline = Command::Outline {
            rect: shape,
            radius: RADIUS_CONTROL,
            width: 1.,
            color: BORDER_STRONG,
        };
        let at = rig
            .commands
            .iter()
            .position(|c| *c == fill(shape, RADIUS_CONTROL, SURFACE_RAISED));
        assert_eq!(rig.commands[at.unwrap() + 1], outline);
    }
    assert!(!rig.ui.needs_frame());
}

#[test]
fn a_stack_keeps_to_the_left_of_a_given_edge_and_cuts_the_edge_to_the_window() {
    let mut rig = Rig::new(WINDOW);
    for (edge, right) in [
        (300., 300.),
        (f32::NAN, 400.),
        (f32::INFINITY, 400.),
        (1.0e9, 400.),
        (f32::NEG_INFINITY, 400.),
    ] {
        let mut toasts = Toasts::default();
        toasts.push("Saved", ToastKind::Info, 0.);
        rig.frame_at(0., &[], |ui| ui.toasts_to(&mut toasts, edge));
        let (shape, _) = bodies(&rig.commands)[0];
        assert_eq!(shape.y, 226., "{edge}");
        assert_eq!(shape.x, right - 16. - width_of("Saved"), "{edge}");
    }
}

const LONG: [&str; 3] = [
    "Could not save the project because the disk is full, so nothing was written. Free some space or choose another folder and try Save As again; your changes are still open and nothing in memory was lost, but the window should stay open until the file has been written.",
    "The audio device stopped responding while the file was being exported, so the rendering was cancelled before it finished. Plug the interface in again or pick another output in the settings and start the export once more; the partial file was removed to avoid a broken take.",
    "That shortcut is already used by another command in your shortcuts file, so the new binding was ignored. Choose a different key combination for this command or remove the older assignment first to free the keys up, then reload the file from the menu to apply the change.",
];

fn wrapped(system: &mut TextSystem, text: &str, width: f32) -> TextLayout {
    let whole = system.layout(text, TEXT_13, Some(width));
    if whole.line_count() <= 3 {
        return whole;
    }
    let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    ends.iter()
        .rev()
        .map(|&end| format!("{}\u{2026}", text[..end].trim_end()))
        .map(|cut| system.layout(&cut, TEXT_13, Some(width)))
        .find(|layout| layout.line_count() <= 3)
        .expect("an ellipsis alone is one line")
}

fn of_lines(system: &mut TextSystem, base: &str, width: f32, lines: usize) -> String {
    let ends: Vec<usize> = base.char_indices().map(|(at, _)| at).collect();
    let (mut fits, mut too_long) = (0, ends.len());
    while too_long - fits > 1 {
        let middle = (fits + too_long) / 2;
        let text = base[..ends[middle]].trim_end();
        if system.layout(text, TEXT_13, Some(width)).line_count() <= lines {
            fits = middle;
        } else {
            too_long = middle;
        }
    }
    let text = base[..ends[fits]].trim_end().to_owned();
    assert_eq!(
        system.layout(&text, TEXT_13, Some(width)).line_count(),
        lines
    );
    text
}

fn just_under(system: &mut TextSystem, limit: f32) -> String {
    for heavy in 0..=40 {
        for light in 0..=150 {
            let text = format!("{}{}", "m".repeat(heavy), "i".repeat(light));
            let width = system.layout(&text, TEXT_13, None).width();
            if width > limit {
                break;
            }
            if width > limit - 0.8 && width < limit - 0.2 {
                return text;
            }
        }
    }
    panic!("no run of letters is just under {limit} px wide");
}

fn drawn(system: &mut TextSystem, layout: &TextLayout, origin: Point) -> Vec<Command> {
    let mut scene = Scene::new(400, 300, SHELL_BASE);
    system.draw(&mut scene, layout, origin, TEXT_PRIMARY);
    scene.commands().to_vec()
}

fn shows(rig: &Rig, wanted: &[Command]) -> bool {
    !wanted.is_empty() && rig.commands.windows(wanted.len()).any(|w| w == wanted)
}

fn text_origin(card: Rect) -> Point {
    p((card.x + 12.).round(), (card.y + 8.).round())
}

fn tall(card: Rect) -> f32 {
    (card.height - 16.) / 18.
}

fn card_with_edge(rig: &Rig, card: Rect) -> bool {
    rig.commands
        .contains(&fill(r(card.x, card.y, 2., card.height), 0., ACCENT_RECORD))
}

#[test]
fn a_long_toast_wraps_to_three_lines_and_ends_with_an_ellipsis() {
    let mut rig = Rig::new(WINDOW);
    for (text, width) in [("", 24.), ("OK", width_of("OK"))] {
        let mut toasts = Toasts::default();
        toasts.push(text, ToastKind::Info, 0.);
        toasts_at(&mut rig, 1., &mut toasts);
        let widths: Vec<f32> = bodies(&rig.commands).iter().map(|b| b.0.width).collect();
        assert_eq!(widths, [width], "{text:?}");
    }
    let mut system = TextSystem::bundled();
    assert!(system.layout(LONG[0], TEXT_13, Some(360.)).line_count() > 3);
    let cut = wrapped(&mut system, LONG[0], 360.);
    assert_eq!(cut.line_count(), 3);
    let mut toasts = Toasts::default();
    toasts.push(LONG[0], ToastKind::Info, 0.);
    toasts_at(&mut rig, 1., &mut toasts);
    let card = bodies(&rig.commands)[0].0;
    assert_eq!(card.height, 70.);
    assert!((card.right() - 384.).abs() < 1e-3 && card.width <= 420.);
    assert_eq!(card.width, (cut.width() + 24.).clamp(24., 384.));
    let want = drawn(&mut system, &cut, text_origin(card));
    assert!(shows(&rig, &want));
}

#[test]
fn toasts_expire_on_their_clock_and_the_fourth_push_drops_the_oldest() {
    let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
    toasts.push("info", ToastKind::Info, 10.);
    toasts.push("error", ToastKind::Error, 10.);
    for (now, left) in [(10., 2), (13.9, 2), (14., 1), (17.9, 1), (18., 0), (19., 0)] {
        toasts_at(&mut rig, now, &mut toasts);
        let drawn = bodies(&rig.commands).len();
        assert_eq!((toasts.len(), drawn), (left, left), "at {now}");
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 52., 1e9] {
        let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
        toasts.push("late", ToastKind::Info, bad);
        for (now, left) in [(50., 1), (53.9, 1), (54., 0)] {
            toasts_at(&mut rig, now, &mut toasts);
            assert_eq!(toasts.len(), left, "{bad} at {now}");
        }
    }
    toasts.push("stale", ToastKind::Info, 0.);
    toasts_at(&mut rig, 20., &mut toasts);
    assert!(toasts.is_empty() && bodies(&rig.commands).is_empty());
    let mut rig = Rig::new(WINDOW);
    toasts.push("oldest error", ToastKind::Error, 0.);
    for (index, now) in [1., 2., 3.].into_iter().enumerate() {
        toasts.push(&format!("info {index}"), ToastKind::Info, now);
        assert_eq!(toasts.len(), (index + 2).min(3));
    }
    toasts_at(&mut rig, 3., &mut toasts);
    assert_eq!(bodies(&rig.commands).len(), 3);
    toasts_at(&mut rig, 5., &mut toasts);
    assert_eq!(toasts.len(), 2);
    toasts_at(&mut rig, 7., &mut toasts);
    assert!(toasts.is_empty());
}

#[test]
fn a_frame_clock_that_is_not_finite_draws_the_toasts_whole_and_starts_and_ages_none() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for (born, drawn_first) in [(0., false), (10., false), (10., true)] {
            let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
            toasts.push("early", ToastKind::Info, born);
            if drawn_first {
                toasts_at(&mut rig, born, &mut toasts);
            }
            toasts_at(&mut rig, bad, &mut toasts);
            let alphas: Vec<f32> = bodies(&rig.commands).iter().map(|body| body.1).collect();
            let case = format!("{bad} {born} {drawn_first}");
            assert_eq!((toasts.len(), alphas), (1, vec![1.]), "{case}");
            toasts_at(&mut rig, born + 3.9, &mut toasts);
            assert_eq!(toasts.len(), 1, "{case}");
            toasts_at(&mut rig, born + 4., &mut toasts);
            assert!(toasts.is_empty(), "{case}");
        }
    }
}

#[test]
fn the_last_quarter_second_fades_the_whole_toast_by_alpha() {
    let tint = |command: &Command| match command {
        Command::Rect { color, .. } | Command::Mask { color, .. } => Some(color.a),
        Command::Outline { color, .. } => Some(color.a),
        _ => None,
    };
    for (kind, life) in [(ToastKind::Info, 4.), (ToastKind::Error, 8.)] {
        let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
        toasts.push("fading", kind, 10.);
        for (left, want) in [(1., 1.), (0.25, 1.), (0.125, 0.5), (0.01, 0.04)] {
            toasts_at(&mut rig, 10. + life - left, &mut toasts);
            let alphas: Vec<f32> = rig.commands.iter().filter_map(tint).collect();
            let fits = alphas.iter().all(|a| (a - want).abs() < 1e-4);
            assert!(!alphas.is_empty() && fits, "{kind:?} {left}");
        }
    }
}

#[test]
fn a_primary_click_dismisses_a_toast_and_the_hit_regions_cover_only_the_toasts() {
    let mut stage = Stage::new();
    let (body, middle) = (
        bodies(&stage.0.commands)[0].0,
        bodies(&stage.0.commands)[1].0,
    );
    let c = body.center();
    let place = |name: &str| match name {
        "in" => c,
        "left" => p(body.x - 1., c.y),
        "right" => p(body.right(), c.y),
        "below" => p(c.x, body.bottom()),
        "gap" => p(c.x, (body.y + middle.bottom()) / 2.),
        _ => p(5., 5.),
    };
    for spot in ["left", "right", "below", "gap", "edge"] {
        let seen = stage.run(&format!("move@{spot} wheel@{spot}"), &place);
        assert!(seen.hovered && seen.wheel == 1., "{spot}");
        let pressed = stage.run(&format!("down@{spot}"), &place).pressed;
        assert!(pressed, "{spot}");
        stage.run(&format!("up@{spot}"), &place);
    }
    let seen = stage.run("move@in wheel@in", &place);
    let pressed = stage.run("down@in", &place).pressed;
    assert!(!seen.hovered && seen.wheel == 0. && !pressed);
    stage.run("up@left", &place);
    assert_eq!(stage.1.len(), 3);
    for index in 0..3 {
        let mut stage = Stage::new();
        let spot = bodies(&stage.0.commands)[index].0.center();
        stage.run(&format!("click@{},{} | ", spot.x, spot.y), &place);
        let mut kept: Vec<f32> = TEXTS.iter().rev().map(|text| width_of(text)).collect();
        kept.remove(index);
        let drawn: Vec<_> = bodies(&stage.0.commands)
            .iter()
            .map(|body| (body.0.width, body.0.y))
            .collect();
        assert_eq!(drawn, [(kept[0], 226.), (kept[1], 184.)], "click {index}");
    }
}

#[test]
fn toasts_drawn_after_a_dialog_take_its_clicks_and_toasts_drawn_before_it_sit_under_its_scrim() {
    let spot = p(384. - width_of("Saved") / 2., 243.);
    for (late, dismissed, kept) in [(true, false, 0), (false, true, 1)] {
        let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
        toasts.push("Saved", ToastKind::Info, 0.);
        let mut run = |events: &[Event]| {
            rig.frame_at(0.1, events, |ui| {
                if !late {
                    ui.toasts(&mut toasts);
                }
                ui.begin_modal(DIALOG, "Export", (200.0, 120.0));
                let asked = ui.end_modal();
                if late {
                    ui.toasts(&mut toasts);
                }
                asked
            })
        };
        run(&[]);
        let asked = run(&script(&format!("click@{},{}", spot.x, spot.y), &at)[0]);
        assert_eq!((asked, toasts.len()), (dismissed, kept), "late {late}");
    }
}

#[test]
fn toasts_are_an_overlay_above_the_widgets_and_the_drawing_that_follow_them() {
    let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
    toasts.push("Saved", ToastKind::Info, 0.);
    let mark = fill(r(0., 0., 1., 1.), 0., Color::rgb(1, 2, 3));
    let mut late = |rig: &mut Rig, now: f64, events: &[Event]| {
        rig.frame_at(now, events, |ui| {
            ui.toasts(&mut toasts);
            ui.scene().push(mark.clone());
            ui.interact(BASE, r(0., 0., 400., 300.))
        })
    };
    late(&mut rig, 0.1, &[]);
    let body = bodies(&rig.commands)[0].0;
    let place = |wanted: &Command| rig.commands.iter().position(|c| c == wanted);
    let toast = fill(body, RADIUS_CONTROL, SURFACE_RAISED);
    assert!(place(&mark) < place(&toast));
    let click = format!("click@{},{}", body.center().x, body.center().y);
    let seen = late(&mut rig, 0.2, &script(&click, &at)[0]);
    assert!(!seen.pressed && !seen.clicked);
}

#[test]
fn a_toast_is_as_high_as_its_lines() {
    let mut system = TextSystem::bundled();
    for (kind, lines, height) in [
        (ToastKind::Info, 0, 34.),
        (ToastKind::Info, 1, 34.),
        (ToastKind::Info, 2, 52.),
        (ToastKind::Info, 3, 70.),
        (ToastKind::Error, 1, 34.),
        (ToastKind::Error, 2, 52.),
        (ToastKind::Error, 3, 70.),
    ] {
        let text = match lines {
            0 => String::new(),
            _ => of_lines(&mut system, LONG[1], 360., lines),
        };
        let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
        toasts.push(&text, kind, 0.);
        toasts_at(&mut rig, 1., &mut toasts);
        let card = bodies(&rig.commands)[0].0;
        let case = format!("{kind:?} with {lines} lines");
        assert_eq!((card.height, card.bottom()), (height, 260.), "{case}");
        assert_eq!(
            card_with_edge(&rig, card),
            kind == ToastKind::Error,
            "{case}"
        );
        if lines > 0 {
            let layout = system.layout(&text, TEXT_13, Some(360.));
            assert_eq!(layout.line_count(), lines, "{case}");
            let want = drawn(&mut system, &layout, text_origin(card));
            assert!(shows(&rig, &want), "{case}");
        }
    }
}

#[test]
fn toasts_of_different_heights_stack_from_the_bottom_with_an_8_px_gap() {
    let mut system = TextSystem::bundled();
    let (mut rig, mut toasts) = (Rig::new((640, 400)), Toasts::default());
    for (index, lines) in [2, 1, 2].into_iter().enumerate() {
        let text = of_lines(&mut system, LONG[index], 396., lines);
        toasts.push(&text, ToastKind::Info, 0.);
    }
    toasts_at(&mut rig, 1., &mut toasts);
    let stack: Vec<(f32, f32)> = bodies(&rig.commands)
        .iter()
        .map(|body| (body.0.y, body.0.height))
        .collect();
    assert_eq!(stack, [(308., 52.), (266., 34.), (206., 52.)]);
    assert_eq!(toasts.len(), 3);
}

#[test]
fn the_whole_card_stays_inside_a_narrow_page() {
    let mut system = TextSystem::bundled();
    for (edge, wrap, right, widest) in [
        (368f32, 328f32, 352f32, 352f32),
        (640f32, 396f32, 624f32, 420f32),
    ] {
        let (mut rig, mut toasts) = (Rig::new((640, 400)), Toasts::default());
        toasts.push(LONG[0], ToastKind::Info, 0.);
        rig.frame_at(1., &[], |ui| ui.toasts_to(&mut toasts, edge));
        let card = bodies(&rig.commands)[0].0;
        let cut = wrapped(&mut system, LONG[0], wrap);
        assert!(card.x >= 0. && card.width <= widest, "{edge}: {card:?}");
        assert!((card.right() - right).abs() < 1e-3, "{edge}: {card:?}");
        assert_eq!(card.height, 16. + 18. * cut.line_count() as f32, "{edge}");
        let want = drawn(&mut system, &cut, text_origin(card));
        assert!(shows(&rig, &want), "{edge}");
    }
    for edge in [30f32, 16., 0., -5.] {
        let (mut rig, mut toasts) = (Rig::new((640, 400)), Toasts::default());
        toasts.push(LONG[0], ToastKind::Error, 0.);
        rig.frame_at(1., &[], |ui| ui.toasts_to(&mut toasts, edge));
        let card = bodies(&rig.commands)[0].0;
        assert_eq!(card.width, 24., "{edge}");
        assert!((card.right() - (edge.max(0.) - 16.)).abs() < 1e-3, "{edge}");
        assert!(rig.commands.iter().all(finite), "{edge}");
    }
}

fn lives(kind: ToastKind, seconds: [f64; 3]) {
    let mut system = TextSystem::bundled();
    for (index, life) in seconds.into_iter().enumerate() {
        let text = of_lines(&mut system, LONG[2], 360., index + 1);
        let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
        toasts.push(&text, kind, 10.);
        toasts_at(&mut rig, 10. + life - 0.1, &mut toasts);
        let case = format!("{kind:?} of {} lines", index + 1);
        assert_eq!(
            (toasts.len(), bodies(&rig.commands).len()),
            (1, 1),
            "{case}"
        );
        toasts_at(&mut rig, 10. + life, &mut toasts);
        assert_eq!(
            (toasts.len(), bodies(&rig.commands).len()),
            (0, 0),
            "{case}"
        );
    }
    let text = of_lines(&mut system, LONG[2], 360., 2);
    let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
    toasts.push(&text, kind, 10.);
    toasts_at(&mut rig, 10. + seconds[1] - 1., &mut toasts);
    assert_eq!(toasts.len(), 1, "{kind:?} first drawn late");
    toasts_at(&mut rig, 10. + seconds[1], &mut toasts);
    assert!(toasts.is_empty(), "{kind:?} first drawn late");
}

#[test]
fn an_info_toast_lives_4_6_or_8_seconds_by_its_lines() {
    lives(ToastKind::Info, [4., 6., 8.]);
}

#[test]
fn an_error_toast_lives_8_10_or_12_seconds_by_its_lines() {
    lives(ToastKind::Error, [8., 10., 12.]);
}

#[test]
fn the_fade_runs_over_the_last_quarter_second_of_the_toast_own_life() {
    let tint = |command: &Command| match command {
        Command::Rect { color, .. } | Command::Mask { color, .. } => Some(color.a),
        Command::Outline { color, .. } => Some(color.a),
        _ => None,
    };
    let text = of_lines(&mut TextSystem::bundled(), LONG[2], 360., 2);
    for (kind, life) in [(ToastKind::Info, 6.), (ToastKind::Error, 10.)] {
        let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
        toasts.push(&text, kind, 10.);
        for (left, want) in [(1., 1.), (0.25, 1.), (0.125, 0.5), (0.01, 0.04)] {
            toasts_at(&mut rig, 10. + life - left, &mut toasts);
            let alphas: Vec<f32> = rig.commands.iter().filter_map(tint).collect();
            let fits = alphas.iter().all(|a| (a - want).abs() < 1e-4);
            assert!(!alphas.is_empty() && fits, "{kind:?} {left}");
        }
    }
}

#[test]
fn over_five_lines_the_earliest_info_goes_first_then_the_earliest_error() {
    let table = [
        "two infos, then an error: I3 I3 E3 => 2",
        "three errors: E3 E3 E3 => 2",
        "exactly five lines: I2 I2 I1 => 0 1 2",
        "the older info goes: I3 E2 I3 => 1 2",
        "the older info of two: I2 E3 I2 => 1 2",
        "a middle info, not the oldest error: E2 I2 I2 => 0 2",
        "the new info goes at once: E3 I3 => 0",
    ];
    let mut system = TextSystem::bundled();
    for row in table {
        let (name, body) = row.split_once(": ").unwrap();
        let (pushed, kept) = body.split_once(" => ").unwrap();
        let pushes: Vec<(ToastKind, usize)> = pushed
            .split(' ')
            .map(|word| match word.split_at(1) {
                ("E", lines) => (ToastKind::Error, lines.parse().unwrap()),
                (_, lines) => (ToastKind::Info, lines.parse().unwrap()),
            })
            .collect();
        let kept: Vec<usize> = kept.split(' ').map(|word| word.parse().unwrap()).collect();
        let (mut rig, mut toasts) = (Rig::new((640, 400)), Toasts::default());
        let mut texts = Vec::new();
        for (index, &(kind, lines)) in pushes.iter().enumerate() {
            let text = of_lines(&mut system, LONG[index], 396., lines);
            toasts.push(&text, kind, 0.);
            texts.push(text);
        }
        toasts_at(&mut rig, 1., &mut toasts);
        let cards: Vec<Rect> = bodies(&rig.commands).iter().map(|body| body.0).collect();
        let shown: Vec<(f32, bool)> = cards
            .iter()
            .map(|&card| (tall(card), card_with_edge(&rig, card)))
            .collect();
        let wanted: Vec<(f32, bool)> = kept
            .iter()
            .rev()
            .map(|&at| (pushes[at].1 as f32, pushes[at].0 == ToastKind::Error))
            .collect();
        assert_eq!(shown, wanted, "{name}");
        let total: f32 = shown.iter().map(|row| row.0).sum();
        assert!(total <= 5., "{name}: {total} lines");
        assert_eq!(toasts.len(), kept.len(), "{name}");
        for (&at, &card) in kept.iter().rev().zip(&cards) {
            let layout = system.layout(&texts[at], TEXT_13, Some(396.));
            let want = drawn(&mut system, &layout, text_origin(card));
            assert!(shows(&rig, &want), "{name}: text {at}");
        }
    }
}

#[test]
fn three_toasts_of_three_lines_at_640x400_with_the_library_open_stay_inside_and_cover_no_strip() {
    use purloom_ui::ToastKind::{Error as E, Info as I};
    let parts = ShellParts {
        transport: true,
        pages: true,
        inspector: true,
        browser: true,
        dock: Some(188.),
        full: false,
    };
    let layout = shell_layout_for(r(0., 0., 640., 400.), parts);
    assert_eq!(layout.page.right(), 368.);
    let covered = [layout.strip, layout.transport, layout.pages, layout.status];
    let apart = |a: Rect, b: Rect| {
        a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y
    };
    let mut system = TextSystem::bundled();
    for (name, pushes, kept, errors, total) in [
        ("three of three lines", [(I, 3), (I, 3), (E, 3)], 1, 1, 3.),
        ("two, one and two lines", [(I, 2), (I, 1), (I, 2)], 3, 0, 5.),
    ] {
        let (mut rig, mut toasts) = (Rig::new((640, 400)), Toasts::default());
        for (index, (kind, lines)) in pushes.into_iter().enumerate() {
            let text = of_lines(&mut system, LONG[index], 328., lines);
            toasts.push(&text, kind, 0.);
        }
        rig.frame_at(1., &[], |ui| ui.toasts_to(&mut toasts, layout.page.right()));
        let cards: Vec<Rect> = bodies(&rig.commands).iter().map(|body| body.0).collect();
        let lines: f32 = cards.iter().map(|&card| tall(card)).sum();
        assert_eq!((cards.len(), toasts.len()), (kept, kept), "{name}");
        assert!(lines <= 5., "{name}: {lines} lines");
        assert_eq!(lines, total, "{name}");
        let edged = cards
            .iter()
            .filter(|&&card| card_with_edge(&rig, card))
            .count();
        assert_eq!(edged, errors, "{name}");
        for card in cards {
            let inside = card.x >= 0. && card.right() <= 640. && card.y >= 206.;
            assert!(inside && card.bottom() <= 360., "{name}: {card:?}");
            for strip in covered {
                assert!(apart(card, strip), "{name}: {card:?} covers {strip:?}");
            }
        }
    }
}

#[test]
fn the_card_width_follows_the_room_at_the_library_edge_cases() {
    let mut system = TextSystem::bundled();
    let edge = just_under(&mut system, 396.);
    for (width, library, right, wrap, text) in [
        (640, false, 640., 396., LONG[0]),
        (707, true, 435., 395., edge.as_str()),
        (708, true, 436., 396., edge.as_str()),
    ] {
        let parts = ShellParts {
            transport: true,
            pages: true,
            inspector: true,
            browser: library,
            dock: Some(188.),
            full: false,
        };
        let layout = shell_layout_for(r(0., 0., width as f32, 400.), parts);
        assert_eq!(layout.page.right(), right, "{width}");
        let (mut rig, mut toasts) = (Rig::new((width, 400)), Toasts::default());
        toasts.push(text, ToastKind::Info, 0.);
        rig.frame_at(1., &[], |ui| ui.toasts_to(&mut toasts, layout.page.right()));
        let card = bodies(&rig.commands)[0].0;
        let cut = wrapped(&mut system, text, wrap);
        let room = (right - 16.).min(420.);
        assert!(card.x >= 0. && card.width <= room, "{width}: {card:?}");
        assert_eq!(card.height, 16. + 18. * cut.line_count() as f32, "{width}");
        let want = drawn(&mut system, &cut, text_origin(card));
        assert!(shows(&rig, &want), "{width}");
    }
}

fn aimed(name: &str, card: Rect) -> Point {
    match name {
        "top left corner" => p(card.x, card.y),
        "centre" => card.center(),
        "bottom right corner" => p(card.right() - 0.5, card.bottom() - 0.5),
        "one pixel above" => p(card.center().x, card.y - 1.),
        "left of the card" => p(card.x - 1., card.center().y),
        "right of the card" => p(card.right(), card.center().y),
        _ => p(card.center().x, card.bottom()),
    }
}

#[test]
fn a_click_anywhere_on_a_tall_card_dismisses_it() {
    let mut system = TextSystem::bundled();
    let text = of_lines(&mut system, LONG[2], 360., 3);
    let table = [
        ("top left corner", 0),
        ("centre", 0),
        ("bottom right corner", 0),
        ("one pixel above", 1),
        ("left of the card", 1),
        ("right of the card", 1),
        ("below the card", 1),
    ];
    for (name, left) in table {
        let (mut rig, mut toasts) = (Rig::new(WINDOW), Toasts::default());
        toasts.push(&text, ToastKind::Info, 0.);
        toasts_at(&mut rig, 0.1, &mut toasts);
        toasts_at(&mut rig, 0.2, &mut toasts);
        let card = bodies(&rig.commands)[0].0;
        assert_eq!(card.height, 70., "{name}");
        let spot = aimed(name, card);
        let click = script(&format!("click@{},{}", spot.x, spot.y), &at).remove(0);
        rig.frame_at(0.3, &click, |ui| ui.toasts(&mut toasts));
        assert_eq!(toasts.len(), left, "{name} at {spot:?}");
    }
}
