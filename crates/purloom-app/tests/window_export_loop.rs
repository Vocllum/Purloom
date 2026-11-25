mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::Path;
use std::thread;
use std::time::Instant;

use purloom_app::lifecycle::project_file;
use purloom_app::Dialog;
use purloom_audio_io::{encode_wav, Dither, OutputFormat, SampleFormat, WavReader};
use purloom_core::{Command, LoopRange, Tick};
use purloom_gfx::Point;
use purloom_ui::theme::TEXT_12;
use purloom_ui::{Event, Key};
use window_rig::{path_in, primary, read_wav, shifted, Window, WATCHDOG};

const RATE: u32 = 48_000;
const BAR: i64 = 3_840;
const SECOND: i64 = 1_920;
const FIRST: (i64, i64) = (BAR, 3 * BAR);
const SECOND_LOOP: (i64, i64) = (2 * BAR, 4 * BAR);
const LEVELS: [f32; 12] = [
    0.875, 0.25, 0.625, 0.375, 0.5, 0.75, 0.125, 0.4375, 0.8125, 0.1875, 0.5625, 0.3125,
];
const PROBLEM_COLUMN: f32 = 348.0;
const RANGE_FIELD: (f32, f32) = (296.0, 370.0);
const NO_LOOP_HINT: &str = "Drag the strip under the ruler to set a loop first.";
const CHANGED: &str = "The loop range changed. Open Export again.";

fn signal() -> Vec<f32> {
    let mut samples = Vec::new();
    for level in LEVELS {
        for index in 0..RATE {
            let square = if (index / 240) % 2 == 0 { 1.0 } else { -1.0 };
            samples.push(level * square);
        }
    }
    samples
}

fn song(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Loop");
    let bytes = encode_wav(&signal(), 1, RATE, OutputFormat::Pcm16, Dither::None).unwrap();
    let file = path_in(&window, "signal.wav");
    fs::write(&file, bytes).unwrap();
    window.frame(&[Event::FilesDropped(vec![file])]);
    window.settle();
    window.audio_ready();
    window
}

fn draw_loop(window: &mut Window, (start, end): (i64, i64)) {
    let layout = window.arrangement().layout;
    let viewport = window.wb().view_state().viewport;
    let y = layout.loop_bar.y + layout.loop_bar.height / 2.0;
    let x = |tick: i64| layout.rows.x + viewport.tick_to_px(tick as f64);
    window.drag(Point::new(x(start), y), Point::new(x(end), y));
    let range = LoopRange {
        start: Tick(start),
        end: Tick(end),
    };
    assert_eq!(window.wb().project().loop_range(), Some(range));
}

fn save(window: &mut Window) {
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
}

fn open_export(window: &mut Window) {
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
}

fn range_row(index: usize) -> Point {
    Point::new(300.0, 384.0 + 24.0 * index as f32 + 12.0)
}

fn pick_range(window: &mut Window, index: usize) {
    window.click(Point::new(RANGE_FIELD.0, RANGE_FIELD.1));
    window.click(range_row(index));
}

fn summary(window: &mut Window) -> String {
    window
        .wb()
        .export_summary()
        .expect("an export dialog")
        .to_owned()
}

fn bars(tick: i64) -> String {
    format!(
        "{}.{}.{}",
        tick / BAR + 1,
        tick % BAR / 960 + 1,
        tick % 960 + 1
    )
}

fn clock(seconds: i64) -> String {
    format!("{}:{:02}.00", seconds / 60, seconds % 60)
}

fn loop_text((start, end): (i64, i64)) -> String {
    let (from, to) = (start / SECOND, end / SECOND);
    format!(
        "Loop {} to {} ({} to {}), {} long. No lead-in or tail is added. Current means 48000 Hz.",
        bars(start),
        bars(end),
        clock(from),
        clock(to),
        clock(to - from)
    )
}

fn frame_of(tick: i64) -> usize {
    (tick * i64::from(RATE) / SECOND) as usize
}

fn export_to(window: &mut Window, file: &Path, range: usize) -> (String, Vec<String>) {
    open_export(window);
    window.text(&file.to_string_lossy());
    if range != 0 {
        pick_range(window, range);
    }
    let done = window.finish_export();
    window.plain(Key::Enter);
    done
}

fn header(path: &Path) -> (u32, u16, SampleFormat, u64, u64) {
    let length = fs::metadata(path).unwrap().len();
    let spec = WavReader::new(fs::File::open(path).unwrap())
        .unwrap()
        .spec();
    (
        spec.sample_rate,
        spec.channels,
        spec.format,
        spec.frames,
        length,
    )
}

fn worst(found: &[f32], wanted: &[f32]) -> f32 {
    assert_eq!(found.len(), wanted.len());
    found
        .iter()
        .zip(wanted)
        .fold(0.0_f32, |worst, (a, b)| worst.max((a - b).abs()))
}

fn expected_stereo(source: &[f32], (start, end): (i64, i64)) -> Vec<f32> {
    source[frame_of(start)..frame_of(end)]
        .iter()
        .flat_map(|sample| [*sample, *sample])
        .collect()
}

fn assert_loop_file(path: &Path, span: (i64, i64)) -> Vec<f32> {
    let frames = (frame_of(span.1) - frame_of(span.0)) as u64;
    assert_eq!(
        header(path),
        (RATE, 2, SampleFormat::Int24, frames, 44 + 6 * frames)
    );
    let source = signal();
    let samples = read_wav(path);
    assert_eq!(samples.len() as u64, 2 * frames);
    let wanted = expected_stereo(&source, span);
    assert!(worst(&samples, &wanted) < 1.0e-6);
    let (first, last) = (frame_of(span.0), frame_of(span.1) - 1);
    let end = samples.len();
    for (found, wanted) in [
        (samples[0], source[first]),
        (samples[1], source[first]),
        (samples[end - 2], source[last]),
        (samples[end - 1], source[last]),
    ] {
        assert!((found - wanted).abs() < 1.0e-6, "{found} {wanted}");
    }
    assert!((source[first - 1] - source[first]).abs() > 0.5);
    assert!((source[last + 1] - source[last]).abs() > 0.5);
    samples
}

struct Baseline {
    project: Vec<u8>,
    edits: u64,
    undo: usize,
    redo: usize,
    dirty: bool,
    range: Option<LoopRange>,
}

fn baseline(window: &mut Window, folder: &Path) -> Baseline {
    let project = fs::read(project_file(folder)).unwrap();
    let wb = window.wb();
    Baseline {
        project,
        edits: wb.studio().edits(),
        undo: wb.history().undo_len(),
        redo: wb.history().redo_len(),
        dirty: wb.studio().is_dirty(),
        range: wb.project().loop_range(),
    }
}

fn assert_unchanged(window: &mut Window, folder: &Path, before: &Baseline) {
    let now = baseline(window, folder);
    assert_eq!(now.project, before.project);
    assert_eq!(
        (now.edits, now.undo, now.redo, now.dirty, now.range),
        (
            before.edits,
            before.undo,
            before.redo,
            before.dirty,
            before.range
        )
    );
}

fn partials(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".partial"))
        .collect()
}

#[test]
fn a_loop_drawn_on_the_strip_exports_exactly_its_span_from_the_file_menu() {
    let mut window = song("loop-export");
    let folder = path_in(&window, "Loop");

    open_export(&mut window);
    let without = summary(&mut window);
    assert!(without.contains("about 0:12 plus"), "{without}");
    assert!(without.ends_with(NO_LOOP_HINT), "{without}");
    pick_range(&mut window, 1);
    assert_eq!(summary(&mut window), without);
    window.plain(Key::Escape);
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(window.wb().project().loop_range(), None);

    draw_loop(&mut window, FIRST);
    assert!(window.wb().studio().is_dirty());
    save(&mut window);
    let before = baseline(&mut window, &folder);
    assert!(before.undo >= 1 && before.redo == 0);

    open_export(&mut window);
    let whole = summary(&mut window);
    assert!(whole.contains("about 0:12 plus"), "{whole}");
    assert!(!whole.contains(NO_LOOP_HINT) && !whole.starts_with("Loop"));
    pick_range(&mut window, 1);
    assert_eq!(summary(&mut window), loop_text(FIRST));
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_unchanged(&mut window, &folder, &before);

    open_export(&mut window);
    assert_eq!(summary(&mut window), whole);
    window.plain(Key::Escape);

    let whole_file = folder.join("whole.wav");
    let (title, lines) = export_to(&mut window, &whole_file, 0);
    assert_eq!(title, "Export finished");
    assert!(lines[1].contains(" s at 48000 Hz"), "{lines:?}");
    let loop_file = folder.join("loop.wav");
    let (title, lines) = export_to(&mut window, &loop_file, 1);
    assert_eq!(title, "Export finished");
    assert!(lines[0].ends_with("loop.wav"), "{lines:?}");
    assert!(lines[1].starts_with("4.00 s at 48000 Hz"), "{lines:?}");

    let looped = assert_loop_file(&loop_file, FIRST);
    let everything = read_wav(&whole_file);
    let (from, to) = (2 * frame_of(FIRST.0), 2 * frame_of(FIRST.1));
    assert!(everything.len() >= 2 * RATE as usize * 12);
    assert!(worst(&everything[from..to], &looped) < 1.0e-7);
    assert!(everything[2 * RATE as usize * 12..]
        .iter()
        .all(|sample| sample.abs() < 1.0e-4));

    assert_unchanged(&mut window, &folder, &before);
    assert!(partials(&folder).is_empty());
    assert_eq!(window.wb().dialog(), Dialog::None);

    window.key(Key::Z, primary());
    assert_eq!(window.wb().project().loop_range(), None);
    window.key(Key::Z, shifted());
    assert_eq!(window.wb().project().loop_range(), before.range);
}

#[test]
fn the_saved_and_reopened_project_exports_the_same_loop_to_the_same_bytes() {
    let mut first = song("loop-first");
    let folder = path_in(&first, "Loop");
    draw_loop(&mut first, FIRST);
    save(&mut first);
    let one = folder.join("one.wav");
    let (title, _) = export_to(&mut first, &one, 1);
    assert_eq!(title, "Export finished");
    assert_loop_file(&one, FIRST);

    let mut second = Window::new("loop-second");
    second.wb().set_start_directory(folder.clone());
    second.key(Key::O, primary());
    assert_eq!(second.wb().dialog(), Dialog::Chooser);
    second.plain(Key::Enter);
    second.settle();
    assert!(second.wb().studio().is_open());
    second.audio_ready();
    let range = LoopRange {
        start: Tick(FIRST.0),
        end: Tick(FIRST.1),
    };
    assert_eq!(second.wb().project().loop_range(), Some(range));

    open_export(&mut second);
    pick_range(&mut second, 1);
    assert_eq!(summary(&mut second), loop_text(FIRST));
    second.plain(Key::Escape);
    let two = folder.join("two.wav");
    let (title, _) = export_to(&mut second, &two, 1);
    assert_eq!(title, "Export finished");
    assert_eq!(fs::read(&two).unwrap(), fs::read(&one).unwrap());
}

#[test]
fn a_loop_that_changed_behind_the_open_dialog_is_refused_and_the_next_dialog_offers_the_new_one() {
    let mut window = song("loop-stale");
    draw_loop(&mut window, FIRST);
    let folder = path_in(&window, "Loop");
    open_export(&mut window);
    pick_range(&mut window, 1);
    let moved = LoopRange {
        start: Tick(SECOND_LOOP.0),
        end: Tick(SECOND_LOOP.1),
    };
    window.edit(Command::SetLoopRange(Some(moved)));
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    let problem = window.wb().export_problem().expect("a problem").to_owned();
    assert_eq!(problem, CHANGED);
    let width = window.ui.text().layout(&problem, TEXT_12, None).width();
    assert!(width <= PROBLEM_COLUMN, "{width}");
    assert!(window.wb().studio().jobs().export.is_none());
    assert!(!folder.join("mixdown.wav").exists() && partials(&folder).is_empty());
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);

    open_export(&mut window);
    pick_range(&mut window, 1);
    assert_eq!(summary(&mut window), loop_text(SECOND_LOOP));
    window.plain(Key::Escape);
    let file = folder.join("moved.wav");
    let (title, _) = export_to(&mut window, &file, 1);
    assert_eq!(title, "Export finished");
    assert_loop_file(&file, SECOND_LOOP);
}

fn assert_not_started(window: &mut Window, folder: &Path, old: &Path) {
    assert_eq!(window.wb().dialog(), Dialog::Export);
    assert!(window.wb().studio().jobs().export.is_none());
    assert_eq!(fs::read(old).unwrap(), b"older export");
    assert!(partials(folder).is_empty());
}

#[test]
fn enter_in_the_range_popup_never_starts_an_export_and_the_next_enter_does() {
    let mut window = song("loop-keys");
    draw_loop(&mut window, FIRST);
    let folder = path_in(&window, "Loop");
    let old = folder.join("mixdown.wav");
    fs::write(&old, b"older export").unwrap();
    let field = Point::new(RANGE_FIELD.0, RANGE_FIELD.1);

    open_export(&mut window);
    let whole = summary(&mut window);
    window.click(field);
    window.plain(Key::Enter);
    assert_not_started(&mut window, &folder, &old);
    window.plain(Key::Down);
    window.plain(Key::Enter);
    assert_not_started(&mut window, &folder, &old);
    assert_eq!(summary(&mut window), whole);

    window.click(field);
    window.plain(Key::Down);
    window.plain(Key::Down);
    window.plain(Key::Enter);
    assert_not_started(&mut window, &folder, &old);
    assert_eq!(summary(&mut window), loop_text(FIRST));

    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    assert_loop_file(&old, FIRST);
}

#[test]
fn a_saved_loop_over_a_cleared_arrangement_still_exports_its_length_of_silence() {
    let mut window = song("loop-silent");
    draw_loop(&mut window, FIRST);
    let clip = window.clip_ids()[0];
    let center = window.clip_center(clip);
    window.click(center);
    window.plain(Key::Delete);
    assert!(window.wb().project().clips().is_empty());
    save(&mut window);
    let folder = path_in(&window, "Loop");
    let old = folder.join("mixdown.wav");
    fs::write(&old, b"older export").unwrap();
    let before = baseline(&mut window, &folder);
    assert_eq!(
        before.range,
        Some(LoopRange {
            start: Tick(FIRST.0),
            end: Tick(FIRST.1)
        })
    );

    open_export(&mut window);
    window.plain(Key::Enter);
    assert_not_started(&mut window, &folder, &old);
    pick_range(&mut window, 1);
    let chosen = summary(&mut window);
    let silent = "The project has no sound yet, so the file will be silent.";
    assert_eq!(chosen, format!("{} {silent}", loop_text(FIRST)));
    let (title, lines) = window.finish_export();
    assert_eq!(title, "Export finished");
    assert!(lines[1].starts_with("4.00 s at 48000 Hz"), "{lines:?}");
    window.plain(Key::Enter);

    let frames = (frame_of(FIRST.1) - frame_of(FIRST.0)) as u64;
    assert_eq!(
        header(&old),
        (RATE, 2, SampleFormat::Int24, frames, 44 + 6 * frames)
    );
    assert!(fs::read(&old).unwrap()[44..].iter().all(|byte| *byte == 0));
    assert_unchanged(&mut window, &folder, &before);

    open_export(&mut window);
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    assert!(window.wb().studio().jobs().export.is_none());
    window.plain(Key::Escape);
    assert_unchanged(&mut window, &folder, &before);
    window.key(Key::Z, primary());
    assert_eq!(window.wb().project().clips().len(), 1);
}

#[cfg(unix)]
struct Unlock(std::path::PathBuf);

#[cfg(unix)]
impl Unlock {
    fn set(&self, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&self.0, fs::Permissions::from_mode(mode)).unwrap();
    }
}

#[cfg(unix)]
impl Drop for Unlock {
    fn drop(&mut self) {
        self.set(0o755);
    }
}

#[cfg(unix)]
fn tree(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                found.push((name.into_owned(), fs::read(&path).unwrap()));
            }
        }
    }
    found.sort();
    found
}

#[cfg(unix)]
#[test]
fn a_loop_export_that_cannot_create_its_file_keeps_the_loop_chosen_and_works_after_the_fix() {
    let mut window = song("loop-refused");
    draw_loop(&mut window, FIRST);
    save(&mut window);
    let folder = path_in(&window, "Loop");
    let old = folder.join("mixdown.wav");
    fs::write(&old, b"older export").unwrap();
    let lock = Unlock(folder.clone());
    lock.set(0o555);
    if fs::File::create(folder.join("probe")).is_ok() {
        return;
    }
    let files = tree(&folder);
    let before = baseline(&mut window, &folder);

    open_export(&mut window);
    pick_range(&mut window, 1);
    let chosen = summary(&mut window);
    assert_eq!(chosen, loop_text(FIRST));
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    let text = window.wb().export_problem().expect("a problem").to_owned();
    assert!(
        text.starts_with("cannot create file: Permission denied"),
        "{text}"
    );
    assert_eq!(summary(&mut window), chosen);
    assert_eq!(tree(&folder), files);
    assert!(window.wb().studio().jobs().export.is_none());

    lock.set(0o755);
    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    window.plain(Key::Enter);
    assert_loop_file(&old, FIRST);
    assert_unchanged(&mut window, &folder, &before);
}

#[test]
fn a_cancelled_loop_export_keeps_the_old_file_and_the_next_dialog_exports_it_again() {
    let mut window = Window::new("loop-cancel");
    window.create_project("Cancel");
    let tone = window.temp.join("long.wav");
    let bytes = lifecycle_support::wav(44_100 * 120, 1, 44_100, OutputFormat::Pcm16, 3);
    fs::write(&tone, bytes).unwrap();
    window.frame(&[Event::FilesDropped(vec![tone])]);
    window.settle();
    window.audio_ready();
    let span = LoopRange {
        start: Tick(30 * SECOND),
        end: Tick(40 * SECOND),
    };
    window.edit(Command::SetLoopRange(Some(span)));
    let folder = path_in(&window, "Cancel");
    let old = folder.join("mixdown.wav");
    fs::write(&old, b"older export").unwrap();

    open_export(&mut window);
    pick_range(&mut window, 1);
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().studio().jobs().export.is_some());
    window.wb().cancel_export();
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().jobs().export.is_some() {
        window.poll();
        window.frame(&[]);
        assert!(Instant::now() < deadline, "the export never ended");
        thread::yield_now();
    }
    window.poll();
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().toast_count() > 0);
    assert_eq!(fs::read(&old).unwrap(), b"older export");
    assert!(partials(&folder).is_empty());

    open_export(&mut window);
    pick_range(&mut window, 1);
    let (title, lines) = window.finish_export();
    assert_eq!(title, "Export finished");
    assert!(lines[1].starts_with("10.00 s at 48000 Hz"), "{lines:?}");
    let frames = 10 * u64::from(RATE);
    assert_eq!(
        header(&old),
        (RATE, 2, SampleFormat::Int24, frames, 44 + 6 * frames)
    );
}
