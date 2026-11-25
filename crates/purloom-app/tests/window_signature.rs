mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use playback_sim::range;
use purloom_app::{meters_for_ui, Dialog};
use purloom_core::{open_project, Command, Meter, MeterMap, Project, Tempo, TempoMap, Tick};
use purloom_gfx::Point;
use purloom_ui::timeline::{position_text, ruler, MeterEntry, RulerLevel, RulerMark, Viewport};
use purloom_ui::{Event, Key, Modifiers};
use studio_e2e_support::device::MS;
use window_rig::{note, path_in, primary, shifted, Window};

const BAR: i64 = 3_840;
const TICK: i64 = 2_880;
const SIGNATURE_X: f32 = 554.0;
const TEMPO_X: f32 = 450.0;
const BAD_TEMPO: &str = "Tempo must be a number from 10 to 999.";
const STALE_TEMPO: &str = "The project changed, so the tempo was not applied.";
const BAD: &str = "Time signature needs 1 to 255 beats over 1, 2, 4, 8, 16 or 32, like 3/4.";
const SEVERAL: &str = "This project has several time signatures and keeps them as they are.";
const STALE: &str = "The project changed, so the time signature was not applied.";

fn meter(beats: u8, unit: u8) -> Meter {
    Meter::new(beats, unit).unwrap()
}

fn fixture(tag: &str) -> (Window, Vec<PathBuf>) {
    let mut window = Window::new(tag);
    window.create_project("Meter");
    let sources = window.import_three();
    let keys = window.add_track("Keys");
    window.add_synth(keys);
    let notes = vec![note(0, 960, 60), note(TICK, 480, 64), note(BAR, 960, 67)];
    window.add_phrase(keys, 0, 2 * BAR, notes);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(100).unwrap(),
        &[(Tick(1_920), Tempo::from_bpm(150).unwrap())],
    )
    .unwrap();
    window.edit(Command::SetTempoMap { tempo_map });
    window.edit(Command::SetLoopRange(Some(range(960, 5_760))));
    window.wb().set_play_start(TICK as f64);
    window.frame(&[]);
    (window, sources)
}

fn signature_point(window: &mut Window) -> Point {
    let transport = window.layout().transport;
    Point::new(
        transport.x + SIGNATURE_X,
        transport.y + (transport.height - 1.0) / 2.0,
    )
}

fn tempo_point(window: &mut Window) -> Point {
    let transport = window.layout().transport;
    Point::new(
        transport.x + TEMPO_X,
        transport.y + (transport.height - 1.0) / 2.0,
    )
}

fn draft_tempo(window: &mut Window, text: &str) {
    let at = tempo_point(window);
    window.double_click(at);
    window.text(text);
}

fn first_tempo_milli(window: &mut Window) -> u32 {
    window
        .wb()
        .project()
        .tempo_map()
        .tempo_at(Tick(0))
        .milli_bpm()
}

fn type_signature(window: &mut Window, text: &str) {
    let at = signature_point(window);
    window.double_click(at);
    window.text(text);
    window.plain(Key::Enter);
}

fn status_bar() -> Point {
    Point::new(300.0, 707.0)
}

fn draft_signature(window: &mut Window, text: &str) {
    let at = signature_point(window);
    window.double_click(at);
    window.text(text);
}

fn key_down(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn click_events(at: Point) -> [Event; 3] {
    let modifiers = Modifiers::default();
    [
        Event::PointerMoved(at),
        Event::PointerPressed { at, modifiers },
        Event::PointerReleased { at },
    ]
}

fn mark_at(tick: i64, meters: &[MeterEntry]) -> RulerMark {
    let view = Viewport {
        left: 0.0,
        scale: 0.06,
    };
    ruler(view, 600.0, meters)
        .into_iter()
        .find(|mark| mark.tick == tick)
        .expect("a ruler mark at the tick")
}

fn folder_files(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, at: &Path, found: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                walk(root, &path, found);
            } else if !name.starts_with("project.purloom") {
                let relative = path.strip_prefix(root).unwrap().to_string_lossy();
                found.insert(relative.into_owned(), fs::read(&path).unwrap());
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(folder, folder, &mut found);
    found
}

fn assert_only_the_meter_changed(actual: &Project, before: &Project, expected: &Project) {
    assert_eq!(actual.tempo_map(), before.tempo_map());
    assert_eq!(actual.loop_range(), before.loop_range());
    assert_eq!(actual.assets(), before.assets());
    assert_eq!(actual.tracks(), before.tracks());
    assert_eq!(actual.clips(), before.clips());
    assert_eq!(actual.note_clips(), before.note_clips());
    assert!(actual == expected);
}

fn pump(window: &mut Window) -> bool {
    let device = window.devices.last().expect("a simulated device");
    device.advance(30 * MS);
    device.render(1_024);
    window.tick();
    window.frame(&[]);
    window
        .wb()
        .studio()
        .audio()
        .is_some_and(|status| status.playing)
}

#[test]
fn typing_3_4_into_the_signature_regroups_the_bars_and_leaves_everything_else() {
    let (mut window, sources) = fixture("signature-main");
    window.key(Key::S, primary());
    window.settle();
    let folder = window.wb().studio().folder().unwrap().to_path_buf();
    let files = folder_files(&folder);
    let originals: Vec<Vec<u8>> = sources.iter().map(|path| fs::read(path).unwrap()).collect();
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    assert_eq!(window.wb().editor().play_start(), Tick(TICK));
    assert_eq!(before.meter_map().entries(), [(Tick(0), Meter::COMMON)]);
    let common = meters_for_ui(before.meter_map());
    assert_eq!(position_text(TICK, &common), "1.4.1");
    let beat = RulerMark {
        tick: TICK,
        level: RulerLevel::Beat,
        label: Some("1.4".to_owned()),
    };
    assert_eq!(mark_at(TICK, &common), beat);

    type_signature(&mut window, "3/4");

    assert_eq!(window.wb().history().undo_len(), depth + 1);
    assert_eq!(window.wb().history().redo_len(), 0);
    assert_eq!(
        window.wb().status_message().as_deref(),
        Some("Time signature set to 3/4.")
    );
    let mut expected = before.snapshot();
    let meter_map = MeterMap::constant(meter(3, 4));
    expected.apply(Command::SetMeterMap { meter_map }).unwrap();
    assert_only_the_meter_changed(window.wb().project(), &before, &expected);
    assert_eq!(window.wb().editor().play_start(), Tick(TICK));
    let regrouped = meters_for_ui(window.wb().project().meter_map());
    assert_eq!(position_text(TICK, &regrouped), "2.1.1");
    let bar = RulerMark {
        tick: TICK,
        level: RulerLevel::Bar,
        label: Some("2".to_owned()),
    };
    assert_eq!(mark_at(TICK, &regrouped), bar);

    window.key(Key::Z, primary());
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);
    assert_eq!(window.wb().history().redo_len(), 1);
    let restored = meters_for_ui(window.wb().project().meter_map());
    assert_eq!(position_text(TICK, &restored), "1.4.1");

    window.key(Key::Z, shifted());
    assert!(window.wb().project() == &expected);
    assert_eq!(window.wb().history().undo_len(), depth + 1);
    assert_eq!(window.wb().history().redo_len(), 0);

    window.key(Key::S, primary());
    window.settle();
    let saved = open_project(&folder.join("project.purloom"))
        .unwrap()
        .project;
    assert_only_the_meter_changed(&saved, &before, &expected);
    assert_eq!(folder_files(&folder), files);
    for (path, original) in sources.iter().zip(&originals) {
        assert_eq!(&fs::read(path).unwrap(), original);
    }

    let mut reopened = Window::new("signature-main-reopened");
    reopened.wb().set_start_directory(folder);
    reopened.key(Key::O, primary());
    reopened.plain(Key::Enter);
    reopened.settle();
    assert_only_the_meter_changed(reopened.wb().project(), &before, &expected);
    assert_eq!(reopened.wb().history().undo_len(), 0);
    type_signature(&mut reopened, "3/4");
    assert_eq!(reopened.wb().history().undo_len(), 0);
}

#[test]
fn refused_and_repeated_inputs_write_nothing() {
    let (mut window, _) = fixture("signature-refused");
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    let refused = [
        "3/5",
        "0/4",
        "256/4",
        "3/64",
        "3/",
        "/4",
        "abc",
        "3/4/4",
        "-3/4",
        "3.5/4",
        "\u{ff13}/4",
        "3 4",
    ];
    for text in refused {
        type_signature(&mut window, text);
        assert_eq!(window.wb().history().undo_len(), depth, "{text:?}");
        assert!(window.wb().project() == &before, "{text:?}");
        assert_eq!(
            window.wb().status_message().as_deref(),
            Some(BAD),
            "{text:?}"
        );
    }
    for text in ["4/4", " 4 / 4 ", "04/04"] {
        type_signature(&mut window, text);
        assert_eq!(window.wb().history().undo_len(), depth, "{text:?}");
        assert!(window.wb().project() == &before, "{text:?}");
    }
    let at = signature_point(&mut window);
    window.double_click(at);
    window.text("3/4");
    window.plain(Key::Escape);
    assert_eq!(window.wb().history().undo_len(), depth);
    assert!(window.wb().project() == &before);
    window.click(status_bar());
    assert_eq!(window.wb().history().undo_len(), depth);
    assert!(window.wb().project() == &before);
}

#[test]
fn the_last_character_and_an_outside_click_in_one_redraw_commit_the_whole_draft() {
    let (mut window, _) = fixture("signature-batched");
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    draft_signature(&mut window, "3/1");
    let mut events = vec![key_down(Key::Digit6), Event::Text("6".to_owned())];
    events.extend(click_events(status_bar()));
    window.frame(&events);
    assert_eq!(
        window.wb().project().meter_map().entries(),
        [(Tick(0), meter(3, 16))]
    );
    assert_eq!(
        window.wb().status_message().as_deref(),
        Some("Time signature set to 3/16.")
    );
    assert_eq!(window.wb().history().undo_len(), depth + 1);
    window.frame(&[]);
    window.frame(&[]);
    assert_eq!(window.wb().history().undo_len(), depth + 1);

    window.key(Key::Z, primary());
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);
    assert_eq!(window.wb().history().redo_len(), 1);
}

#[test]
fn separate_frames_for_the_last_key_character_and_click_commit_the_draft_once() {
    let (mut window, _) = fixture("signature-separate");
    let depth = window.wb().history().undo_len();
    draft_signature(&mut window, "3/1");
    window.frame(&[key_down(Key::Digit6)]);
    window.text("6");
    window.click(status_bar());
    assert_eq!(
        window.wb().project().meter_map().entries(),
        [(Tick(0), meter(3, 16))]
    );
    assert_eq!(
        window.wb().status_message().as_deref(),
        Some("Time signature set to 3/16.")
    );
    assert_eq!(window.wb().history().undo_len(), depth + 1);
    window.frame(&[]);
    assert_eq!(window.wb().history().undo_len(), depth + 1);
}

#[test]
fn escape_after_the_last_character_in_one_redraw_cancels_the_draft() {
    let (mut window, _) = fixture("signature-batched-escape");
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    draft_signature(&mut window, "3/1");
    window.frame(&[
        key_down(Key::Digit6),
        Event::Text("6".to_owned()),
        key_down(Key::Escape),
    ]);
    assert_eq!(window.wb().history().undo_len(), depth);
    assert!(window.wb().project() == &before);
    window.click(status_bar());
    window.frame(&[]);
    assert_eq!(window.wb().history().undo_len(), depth);
    assert!(window.wb().project() == &before);
    let note = window.wb().status_message().unwrap_or_default();
    assert!(!note.starts_with("Time signature"), "{note}");
}

#[test]
fn leaving_the_field_with_a_new_value_commits_it_once() {
    let (mut window, _) = fixture("signature-leave");
    let depth = window.wb().history().undo_len();
    let at = signature_point(&mut window);
    window.double_click(at);
    window.text("6/8");
    window.click(status_bar());
    let entries = [(Tick(0), meter(6, 8))];
    assert_eq!(window.wb().project().meter_map().entries(), entries);
    assert_eq!(window.wb().history().undo_len(), depth + 1);
    window.frame(&[]);
    window.frame(&[]);
    assert_eq!(window.wb().history().undo_len(), depth + 1);
}

#[test]
fn several_signatures_are_shown_but_never_edited_or_merged() {
    let (mut window, _) = fixture("signature-several");
    let meter_map = MeterMap::new(&[(Tick(0), meter(4, 4)), (Tick(BAR), meter(7, 8))]).unwrap();
    window.edit(Command::SetMeterMap {
        meter_map: meter_map.clone(),
    });
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    type_signature(&mut window, "3/4");
    assert_eq!(window.wb().history().undo_len(), depth);
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().project().meter_map(), &meter_map);

    let generation = window.wb().studio().generation();
    window.wb().set_signature("3/4", generation);
    assert_eq!(window.wb().status_message().as_deref(), Some(SEVERAL));
    assert_eq!(window.wb().history().undo_len(), depth);
    assert!(window.wb().project() == &before);
}

#[test]
fn an_edit_typed_for_a_replaced_project_is_refused() {
    let mut other = Window::new("signature-other");
    other.create_project("Other");
    other.key(Key::S, primary());
    other.settle();
    let target = path_in(&other, "Other");

    let (mut window, _) = fixture("signature-stale");
    window.key(Key::S, primary());
    window.settle();
    let old = window.wb().studio().generation();
    window.key(Key::O, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(&target);
    window.chooser_confirm();
    window.settle();
    assert_eq!(window.wb().studio().folder(), Some(target.as_path()));
    assert_ne!(window.wb().studio().generation(), old);
    let before = window.wb().project().snapshot();

    window.wb().set_signature("3/4", old);
    assert_eq!(window.wb().status_message().as_deref(), Some(STALE));
    assert_eq!(window.wb().history().undo_len(), 0);
    assert!(window.wb().project() == &before);

    let now = window.wb().studio().generation();
    window.wb().set_signature("3/4", now);
    assert_eq!(window.wb().history().undo_len(), 1);
    assert_eq!(
        window.wb().project().meter_map().entries(),
        [(Tick(0), meter(3, 4))]
    );
}

#[test]
fn keys_typed_into_the_signature_reach_neither_playback_nor_the_arrangement() {
    let mut window = Window::new("signature-focus");
    window.create_project("Focus");
    window.import_three();
    window.audio_ready();
    let ids = window.clip_ids();
    let clip = window.clip_center(ids[0]);
    window.click(clip);
    assert_eq!(window.wb().editor().selection().clips.len(), 1);

    let at = signature_point(&mut window);
    window.click(at);
    window.plain(Key::Space);
    window.plain(Key::Backspace);
    window.plain(Key::Delete);
    assert!(!pump(&mut window));
    assert_eq!(window.wb().project().clips().len(), 3);
    assert_eq!(window.wb().history().undo_len(), 1);

    window.plain(Key::Escape);
    assert_eq!(window.wb().editor().selection().clips.len(), 1);
    assert_eq!(window.wb().history().undo_len(), 1);
    window.plain(Key::Space);
    assert!(pump(&mut window));
    window.plain(Key::Space);
    assert!(!pump(&mut window));
}

#[test]
fn a_read_only_signature_does_not_take_the_keyboard_from_playback() {
    let (mut window, _) = fixture("signature-read-only");
    let meter_map = MeterMap::new(&[(Tick(0), meter(4, 4)), (Tick(BAR), meter(7, 8))]).unwrap();
    window.edit(Command::SetMeterMap { meter_map });
    window.audio_ready();
    let at = signature_point(&mut window);
    window.click(at);
    window.plain(Key::Space);
    assert!(pump(&mut window));
    window.plain(Key::Space);
    assert!(!pump(&mut window));
}

#[test]
fn a_signature_edit_during_playback_keeps_the_audio_playing() {
    let mut window = Window::new("signature-playing");
    window.create_project("Playing");
    window.import_three();
    window.audio_ready();
    window.plain(Key::Space);
    assert!(pump(&mut window));
    let before = window.wb().studio().audio().cloned().expect("a status");
    let depth = window.wb().history().undo_len();

    type_signature(&mut window, "3/4");
    assert_eq!(window.wb().history().undo_len(), depth + 1);
    assert_eq!(
        window.wb().project().meter_map().entries(),
        [(Tick(0), meter(3, 4))]
    );
    assert!(pump(&mut window));
    let after = window.wb().studio().audio().cloned().expect("a status");
    assert!(after.banner.is_none(), "{:?}", after.banner);
    assert!(after.position.0 >= before.position.0);
    window.plain(Key::Space);
    assert!(!pump(&mut window));
}

#[test]
fn the_last_digit_and_an_outside_click_in_one_redraw_commit_the_whole_tempo() {
    let (mut window, _) = fixture("tempo-batched");
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    assert_eq!(first_tempo_milli(&mut window), 100_000);
    draft_tempo(&mut window, "13");
    let mut events = vec![key_down(Key::Digit0), Event::Text("0".to_owned())];
    events.extend(click_events(status_bar()));
    window.frame(&events);
    assert_eq!(first_tempo_milli(&mut window), 130_000);
    assert_ne!(window.wb().status_message().as_deref(), Some(BAD_TEMPO));
    assert_eq!(window.wb().history().undo_len(), depth + 1);
    window.frame(&[]);
    window.frame(&[]);
    assert_eq!(window.wb().history().undo_len(), depth + 1);

    window.key(Key::Z, primary());
    assert_eq!(first_tempo_milli(&mut window), 100_000);
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);
    assert_eq!(window.wb().history().redo_len(), 1);
}

#[test]
fn an_illegal_tempo_completed_by_the_last_digit_in_one_redraw_is_refused() {
    let (mut window, _) = fixture("tempo-batched-illegal");
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    draft_tempo(&mut window, "100");
    let mut events = vec![key_down(Key::Digit0), Event::Text("0".to_owned())];
    events.extend(click_events(status_bar()));
    window.frame(&events);
    assert_eq!(window.wb().status_message().as_deref(), Some(BAD_TEMPO));
    assert_eq!(first_tempo_milli(&mut window), 100_000);
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);
    window.frame(&[]);
    window.frame(&[]);
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);
}

fn replace_the_project_while_a_tempo_draft_is_held(window: &mut Window, other_tag: &str) {
    let mut other = Window::new(other_tag);
    other.create_project("Other");
    other.key(Key::S, primary());
    other.settle();
    let target = path_in(&other, "Other");
    window.key(Key::S, primary());
    window.settle();
    window.key(Key::O, primary());
    window.chooser_goto(&target);
    window.chooser_confirm();
    draft_tempo(window, "95");
    window.settle();
}

#[test]
fn a_tempo_typed_for_a_replaced_project_is_dropped_when_leaving_the_field() {
    let (mut window, _) = fixture("tempo-replaced-leave");
    let old = window.wb().studio().generation();
    replace_the_project_while_a_tempo_draft_is_held(&mut window, "tempo-replaced-leave-other");
    assert_ne!(window.wb().studio().generation(), old);
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    assert_eq!(first_tempo_milli(&mut window), 120_000);
    window.click(status_bar());
    window.frame(&[]);
    assert_eq!(first_tempo_milli(&mut window), 120_000);
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);
}

#[test]
fn a_tempo_typed_for_a_replaced_project_is_not_applied_on_enter_and_a_stale_one_is_refused() {
    let (mut window, _) = fixture("tempo-replaced-enter");
    let old = window.wb().studio().generation();
    replace_the_project_while_a_tempo_draft_is_held(&mut window, "tempo-replaced-enter-other");
    let before = window.wb().project().snapshot();
    let depth = window.wb().history().undo_len();
    window.plain(Key::Enter);
    assert_eq!(first_tempo_milli(&mut window), 120_000);
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);

    window.wb().set_tempo("95", old);
    assert_eq!(window.wb().status_message().as_deref(), Some(STALE_TEMPO));
    assert_eq!(first_tempo_milli(&mut window), 120_000);
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);

    let now = window.wb().studio().generation();
    window.wb().set_tempo("95", now);
    assert_eq!(first_tempo_milli(&mut window), 95_000);
    assert_eq!(window.wb().history().undo_len(), depth + 1);
    window.key(Key::Z, primary());
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), depth);
}
