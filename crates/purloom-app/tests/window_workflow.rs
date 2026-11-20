mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use lifecycle_support::{wav, Temp};
use purloom_app::studio::Services;
use purloom_app::{Content, Dialog, Workbench};
use purloom_audio_io::OutputFormat;
use purloom_core::{open_project, ClipId};
use purloom_gfx::Point;
use purloom_ui::views::header_name_rect;
use purloom_ui::{Event, ImeEvent, Key, Modifiers, TextSystem, Ui};
use studio_e2e_support::device::{factory, Devices, MS};

const SIZE: (u32, u32) = (1_280, 720);
const WATCHDOG: Duration = Duration::from_secs(90);

fn primary() -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        meta: cfg!(target_os = "macos"),
        ..Modifiers::default()
    }
}

fn shifted() -> Modifiers {
    Modifiers {
        shift: true,
        ..primary()
    }
}

struct Window {
    content: Content,
    ui: Ui,
    devices: Devices,
    now: f64,
    temp: Temp,
}

impl Window {
    fn new(tag: &str) -> Self {
        let devices = Devices::default();
        let mut services = Services::headless();
        services.playback = Some(factory(48_000, &devices));
        let mut window = Self {
            content: Content::Workbench(Box::new(Workbench::blank(services))),
            ui: Ui::new(TextSystem::bundled()),
            devices,
            now: 0.0,
            temp: Temp::new(tag),
        };
        let start = window.temp.path().to_path_buf();
        window.wb().set_start_directory(start);
        window.frame(&[]);
        window
    }

    fn wb(&mut self) -> &mut Workbench {
        match &mut self.content {
            Content::Workbench(workbench) => workbench,
            Content::DeviceChain(_) => panic!("expected the workbench"),
        }
    }

    fn frame(&mut self, events: &[Event]) {
        self.now += 1.0 / 60.0;
        let _ = self
            .content
            .frame(&mut self.ui, SIZE, 1.0, self.now, events);
    }

    fn poll(&mut self) -> bool {
        self.now += 0.05;
        self.content.poll(self.now).exit
    }

    fn tick(&mut self) {
        for _ in 0..3 {
            self.poll();
        }
    }

    fn settle(&mut self) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.poll();
            self.frame(&[]);
            let wb = self.wb();
            let jobs = wb.studio().jobs();
            let idle = !jobs.saving
                && !jobs.opening
                && jobs.importing == 0
                && jobs.export.is_none()
                && wb.pending_waveforms() == 0;
            if idle {
                return;
            }
            assert!(Instant::now() < deadline, "the window never went idle");
            thread::yield_now();
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let press = Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
        };
        self.frame(&[press]);
        if modifiers != Modifiers::default() {
            self.frame(&[Event::ModifiersChanged(Modifiers::default())]);
        }
    }

    fn plain(&mut self, key: Key) {
        self.key(key, Modifiers::default());
    }

    fn text(&mut self, text: &str) {
        self.frame(&[Event::Text(text.to_owned())]);
    }

    fn click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        let modifiers = Modifiers::default();
        self.frame(&[
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    fn double_click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        let modifiers = Modifiers::default();
        self.frame(&[
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    fn arrangement(&mut self) -> purloom_ui::views::ArrangementOutput {
        let frame = self.wb().last_frame().cloned().expect("a drawn frame");
        frame.arrangement.expect("the arrangement page")
    }

    fn clip_center(&mut self, id: ClipId) -> Point {
        let found = self.arrangement().clips;
        let (_, rect) = found
            .iter()
            .find(|(clip, _)| *clip == id.0)
            .expect("a visible clip");
        rect.center()
    }

    fn clip_ids(&mut self) -> Vec<ClipId> {
        let mut ids: Vec<ClipId> = self.wb().project().clips().keys().copied().collect();
        ids.sort();
        ids
    }

    fn menu_item(&mut self, title_x: f32, row_y: f32) {
        self.click(Point::new(title_x, 15.0));
        self.click(Point::new(48.0, row_y));
    }

    fn audio_ready(&mut self) {
        let device = self.devices.last().expect("a simulated device");
        device.advance(60 * MS);
        for _ in 0..400 {
            self.poll();
            self.frame(&[]);
            let status = self.wb().studio().audio().cloned();
            if status.is_some_and(|s| !s.compiling && s.rate.is_some()) {
                break;
            }
            thread::yield_now();
        }
        device.render(512);
        self.poll();
    }

    fn write_wavs(&self) -> Vec<PathBuf> {
        let rates = [44_100_u32, 48_000, 96_000];
        let mut files = Vec::new();
        for (index, rate) in rates.into_iter().enumerate() {
            let path = self.temp.join(format!("tone-{rate}.wav"));
            let frames = (rate as usize) * 2;
            fs::write(
                &path,
                wav(frames, 1, rate, OutputFormat::Pcm16, index as u64 + 1),
            )
            .unwrap();
            files.push(path);
        }
        files
    }

    fn create_project(&mut self, name: &str) {
        self.key(Key::N, primary());
        assert_eq!(self.wb().dialog(), Dialog::Chooser);
        self.text(name);
        self.plain(Key::Enter);
        self.settle();
        assert!(self.wb().studio().is_open());
    }

    fn import_three(&mut self) -> Vec<PathBuf> {
        let files = self.write_wavs();
        self.frame(&[Event::FilesDropped(files.clone())]);
        self.settle();
        files
    }
}

fn path_in(window: &Window, name: &str) -> PathBuf {
    window.temp.join(name)
}

#[test]
fn a_project_is_created_from_the_keyboard_and_the_window_follows_the_folder() {
    let mut window = Window::new("create");
    assert!(!window.wb().studio().is_open());
    assert_eq!(window.content.title(), "Purloom Studio");
    window.key(Key::N, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    window.create_project("Song");
    let file = path_in(&window, "Song/project.purloom");
    assert!(file.is_file());
    assert_eq!(window.content.title(), "Purloom Studio - Song");
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().project().tracks().is_empty());
}

#[test]
fn a_mixed_drop_imports_what_it_can_in_one_undoable_step_and_reports_the_rest() {
    let mut window = Window::new("drop");
    window.create_project("Mix");
    let mut files = window.write_wavs();
    let notes = path_in(&window, "notes.txt");
    let broken = path_in(&window, "broken.wav");
    let folder = path_in(&window, "a-folder");
    fs::write(&notes, b"not audio").unwrap();
    fs::write(&broken, b"RIFF....WAVEgarbage").unwrap();
    fs::create_dir_all(&folder).unwrap();
    files.extend([notes, broken, folder]);
    window.frame(&[Event::FilesHovered(files.clone())]);
    window.frame(&[Event::FilesDropped(files)]);
    window.settle();
    assert_eq!(window.wb().project().tracks().len(), 3);
    assert_eq!(window.wb().project().clips().len(), 3);
    assert_eq!(window.wb().history().undo_len(), 1);
    assert_eq!(window.wb().dialog(), Dialog::Report);
    let report = window
        .wb()
        .report()
        .map(|(title, lines)| (title.to_owned(), lines.to_vec()));
    let (title, lines) = report.expect("a report");
    assert_eq!(title, "Some files were skipped");
    let joined = lines.join("\n");
    assert!(joined.contains("Imported 3 of 6 files"), "{joined}");
    assert!(
        joined.contains("notes.txt") && joined.contains("broken.wav"),
        "{joined}"
    );
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::None);
    window.key(Key::Z, primary());
    assert_eq!(window.wb().project().clips().len(), 0);
    window.key(Key::Z, shifted());
    assert_eq!(window.wb().project().clips().len(), 3);
}

#[test]
fn a_click_and_the_delete_of_one_batch_meet_in_the_order_they_happened() {
    let mut window = Window::new("order");
    window.create_project("Order");
    window.import_three();
    let ids = window.clip_ids();
    let first = window.clip_center(ids[0]);
    window.click(first);
    assert_eq!(window.wb().editor().selection().clips.len(), 1);
    assert!(window.wb().editor().selection().clips.contains(&ids[0]));
    let second = window.clip_center(ids[1]);
    let modifiers = Modifiers::default();
    window.frame(&[
        Event::PointerMoved(second),
        Event::PointerPressed {
            at: second,
            modifiers,
        },
        Event::PointerReleased { at: second },
        Event::Key {
            key: Key::Delete,
            pressed: true,
            repeat: false,
            modifiers,
        },
    ]);
    let left = window.clip_ids();
    assert_eq!(left, vec![ids[0], ids[2]]);
    assert_eq!(window.wb().history().undo_len(), 2);
    window.key(Key::Z, primary());
    assert_eq!(window.clip_ids(), ids);
}

#[test]
fn a_text_field_keeps_the_keys_a_shortcut_would_take_and_the_input_method_types_into_it() {
    let mut window = Window::new("rename");
    window.create_project("Names");
    window.import_three();
    let header = window.arrangement().headers[1];
    let name = header_name_rect(header.1).center();
    window.double_click(name);
    assert!(window.wb().editor().renaming().is_some());
    window.frame(&[Event::Ime(ImeEvent::Enabled)]);
    window.frame(&[Event::Key {
        key: Key::Delete,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }]);
    assert_eq!(window.wb().project().tracks().len(), 3);
    assert!(window.wb().editor().renaming().is_some());
    let preedit = |text: &str| ImeEvent::Preedit {
        text: text.to_owned(),
        cursor: Some((text.len(), text.len())),
    };
    window.frame(&[Event::Ime(preedit("ni"))]);
    window.frame(&[Event::Ime(preedit("\u{4f60}"))]);
    window.frame(&[Event::Ime(ImeEvent::Commit("\u{4f60}\u{597d}".to_owned()))]);
    window.frame(&[Event::Ime(ImeEvent::Disabled)]);
    window.plain(Key::Enter);
    assert!(window.wb().editor().renaming().is_none());
    let renamed = window.wb().project().tracks()[1].name.clone();
    assert_eq!(renamed, "\u{4f60}\u{597d}");
    assert_eq!(window.wb().history().undo_len(), 2);
}

#[test]
fn escape_in_the_rename_field_cancels_the_name_and_keeps_the_selection() {
    let mut window = Window::new("escape");
    window.create_project("Esc");
    window.import_three();
    let header = window.arrangement().headers[0];
    window.click(Point::new(header.1.x + 4.0, header.1.center().y));
    let selected = window.wb().editor().selection().tracks.len();
    assert_eq!(selected, 1);
    let name = header_name_rect(header.1).center();
    window.double_click(name);
    assert!(window.wb().editor().renaming().is_some());
    window.plain(Key::Escape);
    assert!(window.wb().editor().renaming().is_none());
    assert_eq!(window.wb().editor().selection().tracks.len(), 1);
    window.plain(Key::Delete);
    assert_eq!(window.wb().project().tracks().len(), 2);
}

#[test]
fn space_plays_and_stops_through_the_simulated_device_and_the_meter_reads_its_peaks() {
    let mut window = Window::new("play");
    window.create_project("Play");
    window.import_three();
    window.audio_ready();
    let status = window.wb().studio().audio().cloned().expect("a status");
    assert_eq!(status.rate, Some(48_000));
    assert!(!status.playing);
    window.plain(Key::Space);
    let device = window.devices.last().unwrap();
    device.advance(30 * MS);
    let samples = device.render(48_000);
    window.tick();
    window.frame(&[]);
    let playing = window.wb().studio().audio().cloned().expect("a status");
    assert!(playing.playing);
    assert!(samples.iter().any(|sample| *sample != 0.0));
    assert!(playing.position.0 > 0);
    window.plain(Key::Space);
    let device = window.devices.last().unwrap();
    device.advance(30 * MS);
    device.render(512);
    window.tick();
    let stopped = window.wb().studio().audio().cloned().expect("a status");
    assert!(!stopped.playing);
    assert!(window.wb().editor().play_start().0 > 0);
    window.plain(Key::Home);
    window.tick();
    assert_eq!(window.wb().editor().play_start().0, 0);
}

#[test]
fn the_tempo_field_commits_a_typed_number_and_refuses_a_bad_one() {
    let mut window = Window::new("tempo");
    window.create_project("Tempo");
    window.import_three();
    window.wb().set_tempo("90");
    let tempo = window
        .wb()
        .project()
        .tempo_map()
        .tempo_at(purloom_core::Tick(0));
    assert_eq!(tempo.milli_bpm(), 90_000);
    assert_eq!(window.wb().history().undo_len(), 2);
    window.wb().set_tempo("9");
    window.wb().set_tempo("abc");
    window.wb().set_tempo("1000");
    let tempo = window
        .wb()
        .project()
        .tempo_map()
        .tempo_at(purloom_core::Tick(0));
    assert_eq!(tempo.milli_bpm(), 90_000);
    assert_eq!(window.wb().history().undo_len(), 2);
    window.key(Key::Z, primary());
    let tempo = window
        .wb()
        .project()
        .tempo_map()
        .tempo_at(purloom_core::Tick(0));
    assert_eq!(tempo.milli_bpm(), 120_000);
}

#[test]
fn closing_a_clean_project_exits_at_once_and_a_dirty_one_asks_first() {
    let mut window = Window::new("close");
    window.create_project("Close");
    window.import_three();
    assert!(window.wb().studio().is_dirty());
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
    assert!(window.content.close_requested());

    let mut window = Window::new("close-dirty");
    window.create_project("Dirty");
    window.import_three();
    assert!(window.wb().studio().is_dirty());
    assert!(!window.content.close_requested());
    assert_eq!(window.wb().dialog(), Dialog::Question);
    window.key(Key::Delete, Modifiers::default());
    window.key(Key::Z, primary());
    window.plain(Key::Space);
    assert_eq!(window.wb().project().clips().len(), 3);
    assert!(!window.content.close_requested());
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().studio().is_open());
    assert!(!window.poll());
    assert!(!window.content.close_requested());
    window.plain(Key::D);
    assert!(window.poll());
}

#[test]
fn saving_from_the_close_question_writes_the_project_and_then_exits() {
    let mut window = Window::new("close-save");
    window.create_project("Keep");
    window.import_three();
    assert!(!window.content.close_requested());
    window.plain(Key::Enter);
    let deadline = Instant::now() + WATCHDOG;
    while !window.poll() {
        window.frame(&[]);
        assert!(Instant::now() < deadline, "the window never asked to exit");
        thread::yield_now();
    }
    let opened = open_project(&path_in(&window, "Keep/project.purloom")).unwrap();
    assert_eq!(opened.project.clips().len(), 3);
    assert_eq!(opened.project.tracks().len(), 3);
}

#[test]
fn a_failed_save_keeps_the_window_open_and_the_project_dirty() {
    let mut window = Window::new("close-fail");
    window.create_project("Gone");
    window.import_three();
    fs::remove_dir_all(path_in(&window, "Gone")).unwrap();
    assert!(!window.content.close_requested());
    window.plain(Key::Enter);
    window.settle();
    assert!(!window.poll());
    assert!(window.wb().studio().is_dirty());
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().toast_count() > 0);
}

#[test]
fn the_file_menu_exports_the_arrangement_and_the_result_is_reported() {
    let mut window = Window::new("export");
    window.create_project("Out");
    window.import_three();
    window.audio_ready();
    window.menu_item(24.0, 156.0);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    window.plain(Key::Enter);
    window.settle();
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().dialog() != Dialog::Report {
        window.poll();
        window.frame(&[]);
        assert!(Instant::now() < deadline, "the export never finished");
        thread::yield_now();
    }
    let report = window
        .wb()
        .report()
        .map(|(title, lines)| (title.to_owned(), lines.to_vec()));
    let (title, lines) = report.expect("a report");
    assert_eq!(title, "Export finished");
    let target = path_in(&window, "Out/mixdown.wav");
    assert!(lines[0].ends_with("mixdown.wav"), "{lines:?}");
    assert!(lines[1].contains("48000 Hz"), "{lines:?}");
    let bytes = fs::read(&target).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert!(bytes.len() > 44 + 48_000 * 2 * 3);
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::None);
}

#[test]
fn the_open_chooser_opens_the_project_folder_it_stands_in_without_blocking() {
    let mut first = Window::new("open");
    first.create_project("First");
    first.import_three();
    first.key(Key::S, primary());
    first.settle();
    let folder = path_in(&first, "First");

    let mut second = Window::new("open-second");
    second.wb().set_start_directory(folder.clone());
    second.key(Key::O, primary());
    assert_eq!(second.wb().dialog(), Dialog::Chooser);
    second.plain(Key::Enter);
    assert_eq!(second.wb().dialog(), Dialog::None);
    second.settle();
    assert!(second.wb().studio().is_open());
    assert_eq!(second.wb().project().clips().len(), 3);
    assert_eq!(second.content.title(), "Purloom Studio - First");
}

#[test]
fn dropping_a_project_folder_on_the_start_page_opens_it_and_other_drops_are_refused() {
    let mut first = Window::new("drop-open");
    first.create_project("Dropped");
    first.import_three();
    first.key(Key::S, primary());
    first.settle();
    let folder = path_in(&first, "Dropped");

    let mut second = Window::new("drop-open-second");
    let stray = path_in(&second, "stray.wav");
    fs::write(&stray, wav(480, 1, 48_000, OutputFormat::Pcm16, 9)).unwrap();
    second.frame(&[Event::FilesDropped(vec![stray])]);
    assert!(!second.wb().studio().is_open());
    assert!(second.wb().toast_count() > 0);
    second.frame(&[Event::FilesDropped(vec![folder])]);
    second.settle();
    assert!(second.wb().studio().is_open());
    assert_eq!(second.wb().project().tracks().len(), 3);
}

#[test]
fn events_past_the_budget_of_a_frame_keep_their_order_for_the_next_frame() {
    let mut window = Window::new("budget");
    window.create_project("Budget");
    window.import_three();
    let ids = window.clip_ids();
    let first = window.clip_center(ids[0]);
    window.click(first);
    assert!(window.wb().editor().selection().clips.contains(&ids[0]));
    let second = window.clip_center(ids[1]);
    let modifiers = Modifiers::default();
    let press = |key| Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let mut batch: Vec<Event> = (0..15).map(|_| press(Key::Q)).collect();
    batch.push(press(Key::Delete));
    batch.extend([
        Event::PointerMoved(second),
        Event::PointerPressed {
            at: second,
            modifiers,
        },
        Event::PointerReleased { at: second },
    ]);
    window.frame(&batch);
    assert_eq!(window.clip_ids(), vec![ids[1], ids[2]]);
    assert!(!window.wb().editor().selection().clips.contains(&ids[1]));
    window.frame(&[]);
    assert_eq!(window.clip_ids(), vec![ids[1], ids[2]]);
    assert!(window.wb().editor().selection().clips.contains(&ids[1]));
}
