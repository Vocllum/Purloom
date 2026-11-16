use super::*;

fn script(spec: &str) -> Vec<Event> {
    let event = |token: char| match token {
        'A' => press(150.0, ""),
        'B' => press(250.0, ""),
        'E' => press(190.0, ""),
        'K' => keys("P-z").remove(0),
        'P' => Event::ModifiersChanged(mods("P")),
        'N' => Event::ModifiersChanged(mods("")),
        'i' => preedit("ni", None),
        other => text(&other.to_string()),
    };
    spec.chars().map(event).collect()
}

fn two(ui: &mut Ui, fields: &mut [TextField; 2], events: &[Event]) {
    ui.begin_frame(400, 80, 0.0, events);
    ui.text_field(ID, RECT, &mut fields[0]);
    ui.text_field(OTHER, Rect::new(200.0, 10.0, 160.0, 28.0), &mut fields[1]);
    ui.end_frame();
}

fn clip_and_caret(commands: &[Command]) -> (Rect, Rect) {
    let clip = |command: &Command| match command {
        Command::PushClip(clip) => Some(*clip),
        _ => None,
    };
    let caret = rects_in(commands, TEXT_PRIMARY);
    (commands.iter().find_map(clip).expect("a clip"), caret[0])
}

#[test]
fn events_before_a_press_that_takes_the_focus_belong_to_the_field_that_held_it() {
    let rows = [
        (Some(ID), "xB", ("ax", "b", Some(OTHER))),
        (Some(ID), "Bx", ("a", "bx", Some(OTHER))),
        (Some(ID), "xE", ("ax", "b", None)),
        (None, "xB", ("a", "b", Some(OTHER))),
        (Some(ID), "xByA", ("axy", "b", Some(ID))),
        (Some(ID), "PBx", ("a", "b", Some(OTHER))),
        (Some(ID), "KBx", ("a", "b", Some(OTHER))),
        (Some(ID), "iB", ("a", "b", Some(OTHER))),
    ];
    for (start, spec, want) in rows {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut fields = [TextField::new("a"), TextField::new("b")];
        two(&mut ui, &mut fields, &[]);
        if let Some(id) = start {
            ui.focus(id);
        }
        two(&mut ui, &mut fields, &script(spec));
        let got = (fields[0].edit.text(), fields[1].edit.text(), ui.focused());
        assert_eq!(got, want, "{start:?} {spec}");
        assert!(fields.iter().all(|field| field.edit.preedit().is_none()));
        two(&mut ui, &mut fields, &script("Nz"));
        let typed = fields
            .iter()
            .filter(|field| field.edit.text().ends_with('z'));
        assert_eq!(typed.count(), usize::from(ui.focused().is_some()), "{spec}");
    }
}

#[test]
fn a_later_event_that_changes_nothing_does_not_take_back_what_an_earlier_one_changed() {
    let commit = Event::Ime(ImeEvent::Commit("\u{4f60}".to_owned()));
    let typed = vec![text("ab")];
    let scripts = [
        vec![commit, preedit("n", None)],
        vec![text("a"), text("\n")],
        [typed.clone(), keys("Home Backspace End Delete")].concat(),
        [typed.clone(), keys("P-a P-x P-x")].concat(),
        [typed, keys("P-v")].concat(),
    ];
    for (count, events) in scripts.iter().enumerate() {
        let mut rig = Rig::focused("");
        rig.ui.set_clipboard("\n".to_owned());
        assert!(rig.frame(events).changed, "script {count}");
    }
}

#[test]
fn a_press_in_a_composing_field_picks_the_character_the_user_saw_under_the_pointer() {
    let seen = |index| LEFT + offset("a\u{4f60}\u{597d}bc", index);
    for (shown, want) in [(0, 0), (1, 1), (4, 1), (7, 1), (8, 2), (9, 3)] {
        let mut rig = Rig::focused("abc");
        rig.field.edit.move_to(1, false);
        rig.frame(&[preedit("\u{4f60}\u{597d}", None)]);
        rig.frame(&[press(seen(shown), "")]);
        assert_eq!((rig.state(), rig.preedit()), (("abc", want, want), None));
    }
}

#[test]
fn rectangles_far_outside_the_window_draw_without_overflowing_glyph_positions() {
    let (inf, max) = (f32::INFINITY, f32::MAX);
    let far = [1.0e12, 4.0e9, 2.2e9, -4.0e9, -1.0e12, inf, -inf, max, -max];
    for (word, focused) in [("hello", true), ("hello", false), ("", true)] {
        let mut rig = Rig::new(word);
        if focused {
            rig.ui.focus(ID);
        }
        for v in far {
            let (x, y, w, h) = (10.0, 10.0, 160.0, 28.0);
            for (x, y, w, h) in [(v, y, w, h), (x, v, w, h), (x, y, v, h), (x, y, w, v)] {
                rig.frame_in(Rect::new(x, y, w, h), &[]);
                let area = rig.ui.ime_request().map(|request| request.area);
                let near = |area: Rect| area.y.abs() <= 1.0e6;
                assert!(area.is_none_or(near), "{v} {area:?}");
            }
        }
    }
}

#[test]
fn the_caret_stays_inside_the_clip_on_whole_pixels_at_fractional_far_and_rounding_tie_positions() {
    let (digits, spaces) = ("0123456789".repeat(6), " ".repeat(14));
    for word in [&digits, &spaces] {
        for shift in [0.0, 0.25, 0.5, 0.75, 1.0e7] {
            let rect = Rect::new(10.0 + shift, 10.0, 60.0, 28.0);
            let mut rig = Rig::focused(word);
            rig.field.edit.home(false);
            for step in 0..=word.len() {
                rig.frame_in(rect, &keys("Right"));
                let (clip, caret) = clip_and_caret(&rig.commands);
                let inside = clip.x <= caret.x && caret.right() <= clip.right();
                assert!(
                    inside && caret.x == caret.x.round(),
                    "{shift} {step}: {caret:?}"
                );
            }
        }
    }
}

#[test]
fn a_selection_in_right_to_left_text_is_the_box_between_the_caret_positions_of_its_ends() {
    let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let mut rig = Rig::focused(hebrew);
    rig.field.edit.move_to(2, false);
    rig.field.edit.move_to(6, true);
    rig.frame(&[]);
    let (near, far) = (offset(hebrew, 6), offset(hebrew, 2));
    assert!(far > near);
    let selection = Rect::new(LEFT + near, TOP, far - near, LINE);
    assert_eq!(rects_in(&rig.commands, FIELD_SELECTION), [selection]);
}

#[test]
fn text_is_judged_by_the_modifiers_held_when_it_arrived_not_when_the_frame_ended() {
    let held = |letters| Event::ModifiersChanged(mods(letters));
    let mut rig = Rig::focused("");
    assert!(rig.frame(&[text("a"), held("P")]).changed);
    assert!(!rig.frame(&[text("b")]).changed && !rig.frame(&[held("P"), text("c")]).changed);
    assert!(rig.frame(&[held(""), text("d")]).changed);
    let (letter, ctrl_backspace) = (text("e"), keys("P-Backspace").remove(0));
    assert!(rig.frame(&[letter, ctrl_backspace]).changed);
    assert_eq!(rig.state().0, "ade");
}
