#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use crate::lifecycle_support::{wav, Temp};
use crate::studio_e2e_support::device::{factory, Devices, MS};
use purloom_app::studio::{PlaybackFactory, Services};
use purloom_app::{Applied, Content, Dialog, Workbench};
use purloom_audio_io::{OutputFormat, WavReader};
use purloom_core::{
    ClipId, Command, DeviceId, ModuleKind, NewNote, Tick, TrackId, TrackMix, SUITE_KIND,
};
use purloom_engine::factory_def;
use purloom_gfx::{rasterize, Point, Rect};
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui};

pub const SIZE: (u32, u32) = (1_280, 720);
pub const WATCHDOG: Duration = Duration::from_secs(90);

pub fn primary() -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        meta: cfg!(target_os = "macos"),
        ..Modifiers::default()
    }
}

pub fn shifted() -> Modifiers {
    Modifiers {
        shift: true,
        ..primary()
    }
}

pub struct Window {
    pub content: Content,
    pub ui: Ui,
    pub devices: Devices,
    pub now: f64,
    pub temp: Temp,
    pub scale: f32,
}

impl Window {
    pub fn new(tag: &str) -> Self {
        let devices = Devices::default();
        let playback = factory(48_000, &devices);
        Self::with_playback(tag, devices, playback)
    }

    pub fn with_playback(tag: &str, devices: Devices, playback: PlaybackFactory) -> Self {
        let mut services = Services::headless();
        services.playback = Some(playback);
        let mut window = Self {
            content: Content::Workbench(Box::new(Workbench::blank(services))),
            ui: Ui::new(TextSystem::bundled()),
            devices,
            now: 0.0,
            temp: Temp::new(tag),
            scale: 1.0,
        };
        let start = window.temp.path().to_path_buf();
        window.wb().set_start_directory(start);
        window.frame(&[]);
        window
    }

    pub fn hide_inspector(&mut self) {
        assert!(self.wb().run_menu_item("View", "Inspector"));
        self.frame(&[]);
    }

    pub fn picture(&mut self, size: (u32, u32), scale: f32) -> Vec<u8> {
        self.now += 1.0 / 60.0;
        let scene = self.content.frame(&mut self.ui, size, scale, self.now, &[]);
        rasterize(&scene).unwrap().encode_png().unwrap()
    }

    pub fn wb(&mut self) -> &mut Workbench {
        match &mut self.content {
            Content::Workbench(workbench) => workbench,
            Content::DeviceChain(_) => panic!("expected the workbench"),
        }
    }

    pub fn frame(&mut self, events: &[Event]) {
        self.now += 1.0 / 60.0;
        let _ = self
            .content
            .frame(&mut self.ui, SIZE, self.scale, self.now, events);
    }

    pub fn frame_whole(&mut self, events: &[Event]) {
        self.now += 1.0 / 60.0;
        let area = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
        let Content::Workbench(workbench) = &mut self.content else {
            panic!("expected the workbench");
        };
        self.ui.begin_frame(SIZE.0, SIZE.1, self.now, events);
        workbench.frame(&mut self.ui, area, events);
        self.ui.end_frame();
    }

    pub fn frame_in(&mut self, size: (u32, u32), events: &[Event]) {
        self.now += 1.0 / 60.0;
        let _ = self
            .content
            .frame(&mut self.ui, size, self.scale, self.now, events);
    }

    pub fn wait(&mut self, seconds: f64) {
        self.now += seconds;
        self.frame(&[]);
    }

    pub fn poll(&mut self) -> bool {
        self.now += 0.05;
        self.content.poll(self.now).exit
    }

    pub fn tick(&mut self) {
        for _ in 0..3 {
            self.poll();
        }
    }

    pub fn settle(&mut self) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.poll();
            self.frame(&[]);
            let wb = self.wb();
            let jobs = wb.studio().jobs();
            let idle = !jobs.saving
                && !jobs.opening
                && jobs.importing == 0
                && jobs.suite_files == 0
                && jobs.export.is_none()
                && wb.pending_waveforms() == 0;
            if idle {
                return;
            }
            assert!(Instant::now() < deadline, "the window never went idle");
            thread::yield_now();
        }
    }

    pub fn key(&mut self, key: Key, modifiers: Modifiers) {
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

    pub fn plain(&mut self, key: Key) {
        self.key(key, Modifiers::default());
    }

    pub fn text(&mut self, text: &str) {
        self.frame(&[Event::Text(text.to_owned())]);
    }

    pub fn click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        let modifiers = Modifiers::default();
        self.frame(&[
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    pub fn click_with(&mut self, at: Point, modifiers: Modifiers) {
        self.frame(&[Event::PointerMoved(at)]);
        self.frame(&[
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    pub fn double_click(&mut self, at: Point) {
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

    pub fn arrangement(&mut self) -> purloom_ui::views::ArrangementOutput {
        let frame = self.wb().last_frame().cloned().expect("a drawn frame");
        frame.arrangement.expect("the arrangement page")
    }

    pub fn clip_center(&mut self, id: ClipId) -> Point {
        let found = self.arrangement().clips;
        let (_, rect) = found
            .iter()
            .find(|(clip, _)| *clip == id.0)
            .expect("a visible clip");
        rect.center()
    }

    pub fn clip_ids(&mut self) -> Vec<ClipId> {
        let mut ids: Vec<ClipId> = self.wb().project().clips().keys().copied().collect();
        ids.sort();
        ids
    }

    pub fn menu_item(&mut self, title_x: f32, row_y: f32) {
        self.click(Point::new(title_x, 15.0));
        self.click(Point::new(48.0, row_y));
    }

    pub fn audio_ready(&mut self) {
        let device = self.devices.last().expect("a simulated device");
        device.advance(60 * MS);
        let tracks = self.wb().project().tracks().len();
        for pass in 0..16 {
            for _ in 0..400 {
                self.poll();
                self.frame(&[]);
                let status = self.wb().studio().audio().cloned();
                if status.is_some_and(|s| !s.compiling && s.rate.is_some()) {
                    break;
                }
                thread::yield_now();
            }
            if pass > 0 {
                device.advance(11 * MS);
            }
            device.render(512);
            self.poll();
            let ready = self
                .wb()
                .studio()
                .audio()
                .is_some_and(|s| !s.compiling && s.rate.is_some());
            let peaks_ready = self.wb().studio().track_peaks().len() == tracks;
            if ready && ((tracks > 0 && peaks_ready) || (tracks == 0 && pass >= 3)) {
                break;
            }
        }
        self.frame(&[]);
    }

    pub fn write_wavs(&self) -> Vec<PathBuf> {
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

    pub fn create_project(&mut self, name: &str) {
        self.key(Key::N, primary());
        assert_eq!(self.wb().dialog(), Dialog::Chooser);
        self.text(name);
        self.plain(Key::Enter);
        self.settle();
        assert!(self.wb().studio().is_open());
    }

    pub fn import_three(&mut self) -> Vec<PathBuf> {
        let files = self.write_wavs();
        self.frame(&[Event::FilesDropped(files.clone())]);
        self.settle();
        files
    }
}

pub fn path_in(window: &Window, name: &str) -> PathBuf {
    window.temp.join(name)
}

pub fn note(start: i64, length: i64, key: u8) -> NewNote {
    NewNote {
        start: Tick(start),
        length: Tick(length),
        key,
        velocity: 100,
    }
}

pub fn read_wav(path: &std::path::Path) -> Vec<f32> {
    let mut reader = WavReader::new(fs::File::open(path).unwrap()).unwrap();
    let (mut samples, mut block) = (Vec::new(), [0.0_f32; 1024]);
    loop {
        let frames = reader.read_frames(&mut block).unwrap();
        if frames == 0 {
            return samples;
        }
        samples.extend_from_slice(&block[..frames * 2]);
    }
}

impl Window {
    pub fn edit(&mut self, command: Command) -> Applied {
        let applied = self.wb().commit(command);
        assert!(applied.changed && applied.message.is_none(), "{applied:?}");
        self.frame(&[]);
        applied
    }

    pub fn add_track(&mut self, name: &str) -> TrackId {
        let add = Command::AddTrack {
            name: name.to_owned(),
        };
        TrackId(self.edit(add).changes.created[0])
    }

    pub fn set_pan(&mut self, track: TrackId, pan: f32) {
        let mix = self
            .wb()
            .project()
            .tracks()
            .iter()
            .find(|found| found.id == track)
            .expect("the track")
            .mix;
        self.edit(Command::SetTrackMix {
            id: track,
            mix: TrackMix { pan, ..mix },
        });
    }

    pub fn add_synth(&mut self, track: TrackId) -> DeviceId {
        self.add_factory(track, "purloom.basic-synth")
    }

    pub fn add_drum_kit(&mut self, track: TrackId) -> DeviceId {
        self.add_factory(track, "purloom.drum-kit")
    }

    fn add_factory(&mut self, track: TrackId, kind: &str) -> DeviceId {
        let def = factory_def(kind, 1).unwrap().unwrap();
        let insert = Command::AddSuiteDevice {
            track,
            position: 0,
            kind: ModuleKind::new(SUITE_KIND).unwrap(),
            module_version: def.suite_version,
            params: Default::default(),
            inner: def.suite,
        };
        DeviceId(self.edit(insert).changes.created[0])
    }

    pub fn add_phrase(
        &mut self,
        track: TrackId,
        start: i64,
        length: i64,
        notes: Vec<NewNote>,
    ) -> ClipId {
        let add = Command::AddNoteClip {
            track,
            start: Tick(start),
            length: Tick(length),
        };
        let clip = ClipId(self.edit(add).changes.created[0]);
        self.edit(Command::AddNotes { clip, notes });
        clip
    }

    pub fn drag_with(&mut self, from: Point, to: Point, modifiers: Modifiers) {
        self.frame(&[Event::PointerMoved(from)]);
        self.frame(&[Event::PointerPressed {
            at: from,
            modifiers,
        }]);
        let middle = Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        self.frame(&[Event::PointerMoved(middle)]);
        self.frame(&[Event::PointerMoved(to)]);
        self.frame(&[Event::PointerReleased { at: to }]);
        self.frame(&[]);
    }

    pub fn drag(&mut self, from: Point, to: Point) {
        self.drag_with(from, to, Modifiers::default());
    }

    pub fn notes_point(&mut self, tick: i64, key: u8) -> Point {
        let frame = self.wb().last_frame().cloned().expect("a drawn frame");
        let grid = frame.notes.expect("the note editor is open").layout.grid;
        let viewport = self.wb().notes_viewport();
        let scroll = self.wb().notes_scroll();
        let x = grid.x + viewport.tick_to_px(tick as f64);
        let row = purloom_ui::views::KEY_ROW;
        let y = grid.y + f32::from(127 - key) * row - scroll + row / 2.0;
        Point::new(x, y)
    }

    pub fn notes_step(&mut self) -> i64 {
        let scale = self.wb().notes_viewport().scale;
        purloom_ui::timeline::GridMode::DEFAULT.effective(960, 3_840, scale)
    }

    pub fn click_detail_tab(&mut self, label: &str) {
        let at = self.detail_tab_point(label);
        self.click(at);
    }

    pub fn detail_tab_point(&mut self, label: &str) -> Point {
        let page = self.layout().page;
        let switcher = Rect::new(page.x, page.y, page.width, 28.0);
        let inner = purloom_ui::layout::inset(switcher, purloom_ui::theme::SPACE_2, 2.0);
        let right_end = inner.right() - 56.0 - purloom_ui::theme::SPACE_2;
        let auto_r = Rect::new(right_end - 56.0, inner.y, 56.0, inner.height);
        let dev_r = Rect::new(auto_r.x - 76.0, inner.y, 76.0, inner.height);
        let clip_r = Rect::new(dev_r.x - 54.0, inner.y, 54.0, inner.height);
        match label {
            "Clip" => clip_r.center(),
            "Devices" => dev_r.center(),
            "Automation" | "Auto" => auto_r.center(),
            other => panic!("no detail tab {other}"),
        }
    }

    pub fn page_point(&mut self, index: usize) -> Point {
        let page = self.layout().page;
        let switcher = Rect::new(page.x, page.y, page.width, 28.0);
        let inner = purloom_ui::layout::inset(switcher, purloom_ui::theme::SPACE_2, 2.0);
        let gap = purloom_ui::theme::SPACE_1;
        let x = match index {
            0 => inner.x + 36.0,
            1 => inner.x + 72.0 + gap + 31.0,
            2 => inner.x + 72.0 + gap + 62.0 + gap + 40.0,
            other => panic!("no page index {other}"),
        };
        Point::new(x, inner.center().y)
    }

    pub fn click_page(&mut self, index: usize) {
        let at = self.page_point(index);
        self.click(at);
        self.frame(&[]);
    }

    fn launcher_row(&mut self, scene: u32) -> usize {
        self.wb()
            .launcher_rows()
            .iter()
            .position(|found| *found == scene)
            .unwrap_or_else(|| panic!("scene {scene} is not shown"))
    }

    fn launcher_geometry(
        &mut self,
    ) -> (
        Rect,
        Rect,
        Rect,
        purloom_ui::views::TrackBands,
        Vec<purloom_ui::views::SceneColumn>,
        f32,
        f32,
    ) {
        let page = self.layout().page;
        let body = Rect::new(
            page.x,
            page.y + 28.0,
            page.width,
            (page.height - 28.0).max(0.0),
        );
        let header_w = 180.0_f32.min((body.width * 0.25).floor());
        let (_, grid_col) = purloom_ui::layout::split_left(body, header_w);
        let (grid_head, grid_rest) = purloom_ui::layout::split_top(grid_col, 38.0);
        let (_, grid_rows) = purloom_ui::layout::split_bottom(grid_rest, 12.0);
        let stop_w = purloom_ui::views::DOCKED_STOP_WIDTH.min(grid_rows.width);
        let (stop_head, scenes_head) = purloom_ui::layout::split_right(grid_head, stop_w);
        let (stop_rows, scenes_rows) = purloom_ui::layout::split_right(grid_rows, stop_w);
        let bands = purloom_ui::views::TrackBands::from_hierarchy(
            &self
                .wb()
                .project()
                .tracks()
                .iter()
                .map(|t| purloom_ui::views::TrackBand::standard(t.id.0))
                .collect::<Vec<_>>(),
        );
        let scenes: Vec<purloom_ui::views::SceneColumn> = self
            .wb()
            .launcher_rows()
            .into_iter()
            .map(|scene| {
                purloom_ui::views::SceneColumn::new(
                    scene,
                    format!("{}", u64::from(scene) + 1),
                    Vec::new(),
                )
            })
            .collect();
        let scroll_x = self.wb().view_state().state.launcher().horizontal.offset;
        let scroll_y = self.wb().view_state().state.scroll_rows().round();
        let _ = (stop_head, scenes_head);
        (
            scenes_head,
            scenes_rows,
            stop_rows,
            bands,
            scenes,
            scroll_x,
            scroll_y,
        )
    }

    pub fn launcher_cell(&mut self, track: usize, scene: u32) -> Point {
        let (_, scenes_rows, _, bands, scenes, scroll_x, scroll_y) = self.launcher_geometry();
        let col = self.launcher_row(scene);
        let col_x = purloom_ui::views::docked_scene_column_x(&scenes, col, scenes_rows.x, scroll_x);
        let col_w = scenes[col].effective_width();
        purloom_ui::views::docked_launcher_cell_rect(
            &bands,
            track,
            col_x,
            col_w,
            scroll_y,
            scenes_rows.y,
        )
        .center()
    }

    pub fn launcher_play(&mut self, track: usize, scene: u32) -> Point {
        let (_, scenes_rows, _, bands, scenes, scroll_x, scroll_y) = self.launcher_geometry();
        let col = self.launcher_row(scene);
        let col_x = purloom_ui::views::docked_scene_column_x(&scenes, col, scenes_rows.x, scroll_x);
        let col_w = scenes[col].effective_width();
        let rect = purloom_ui::views::docked_launcher_cell_rect(
            &bands,
            track,
            col_x,
            col_w,
            scroll_y,
            scenes_rows.y,
        );
        Point::new(rect.x + 11.0, rect.center().y)
    }

    pub fn launcher_scene_button(&mut self, scene: u32) -> Point {
        let (scenes_head, _, _, _, scenes, scroll_x, _) = self.launcher_geometry();
        let col = self.launcher_row(scene);
        let col_x = purloom_ui::views::docked_scene_column_x(&scenes, col, scenes_head.x, scroll_x);
        Rect::new(
            col_x,
            scenes_head.y,
            scenes[col].effective_width(),
            scenes_head.height,
        )
        .center()
    }

    pub fn wheel_at(&mut self, at: Point, lines: f32) {
        self.frame(&[
            Event::PointerMoved(at),
            Event::Wheel {
                at,
                dx: 0.0,
                dy: -lines,
                modifiers: Modifiers::default(),
            },
        ]);
        self.frame(&[]);
    }

    pub fn launcher_scroll_lines(&mut self, lines: f32) {
        let (_, scenes_rows, _, _, _, _, _) = self.launcher_geometry();
        let at = scenes_rows.center();
        self.frame(&[
            Event::PointerMoved(at),
            Event::Wheel {
                at,
                dx: -lines,
                dy: 0.0,
                modifiers: Modifiers::default(),
            },
        ]);
        self.frame(&[]);
    }

    pub fn launcher_head(&mut self, track: usize, which: &str) -> Point {
        let page = self.layout().page;
        let body = Rect::new(
            page.x,
            page.y + 28.0,
            page.width,
            (page.height - 28.0).max(0.0),
        );
        let header_w = 180.0_f32.min((body.width * 0.25).floor());
        let (_, grid_col) = purloom_ui::layout::split_left(body, header_w);
        let (grid_head, grid_rest) = purloom_ui::layout::split_top(grid_col, 38.0);
        let (_, grid_rows) = purloom_ui::layout::split_bottom(grid_rest, 12.0);
        let stop_w = purloom_ui::views::DOCKED_STOP_WIDTH.min(grid_rows.width);
        let (stop_head, _) = purloom_ui::layout::split_right(grid_head, stop_w);
        let (_, _, stop_rows, bands, _, _, scroll_y) = self.launcher_geometry();
        match which {
            "stop" => bands
                .band_rect(track, stop_rows.x, stop_rows.width, scroll_y, stop_rows.y)
                .center(),
            "arranger" => stop_head.center(),
            other => panic!("no launcher button {other}"),
        }
    }

    pub fn right_click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        self.frame(&[Event::ButtonPressed {
            button: purloom_ui::Button::Secondary,
            at,
            modifiers: Modifiers::default(),
        }]);
        self.frame(&[Event::ButtonReleased {
            button: purloom_ui::Button::Secondary,
            at,
        }]);
        self.frame(&[]);
    }

    pub fn menu_row(&mut self, anchor: Point, index: usize) {
        self.click(Point::new(
            anchor.x + 40.0,
            anchor.y + 9.0 + 24.0 * index as f32 + 12.0,
        ));
    }

    pub fn strip_point(&mut self, row: usize, which: &str) -> Point {
        let page = self.layout().page;
        let console_rect = Rect::new(
            page.x,
            page.y + 28.0,
            page.width,
            (page.height - 28.0).max(0.0),
        );
        let strip_views: Vec<purloom_ui::views::ChannelStripView> = self
            .wb()
            .mixer_strips()
            .iter()
            .enumerate()
            .map(|(i, s)| s.to_channel_strip(purloom_ui::views::MixerTrackKey(i as u64 + 1)))
            .collect();
        let master = purloom_ui::views::MasterStripView::default();
        let cue = purloom_ui::views::CueStripView::default();
        let view = purloom_ui::views::MixerConsoleView::new(&strip_views, &master)
            .with_cue(&cue)
            .with_toolbar(true);
        let layout =
            purloom_ui::views::console_layout(console_rect, &view, self.wb().mixer_density(), 0.0);
        let slot_rect = layout.visible_strips[row].rect;
        let g = purloom_ui::views::channel_strip_layout(
            slot_rect,
            &strip_views[row],
            self.wb().mixer_density(),
            purloom_ui::views::SectionVisibility::default(),
        );
        let target = match which {
            "name" => g.name,
            "mute" => g.mute,
            "solo" => g.solo,
            "arm" => g.arm,
            "pan" => g.pan,
            "fader" => g.fader,
            "devices" => g
                .insert_slots
                .first()
                .map(|slot| slot.label)
                .or(g.add_insert)
                .unwrap_or(g.inserts_section),
            other => panic!("no strip control {other}"),
        };
        target.center()
    }

    pub fn track_header_point(&mut self, row: usize) -> Point {
        if let Some(arranged) = self
            .wb()
            .last_frame()
            .and_then(|frame| frame.arrangement.as_ref())
        {
            if let Some((_, rect)) = arranged
                .headers
                .iter()
                .find(|(candidate, _)| *candidate == row)
            {
                return Point::new(rect.x + 36.0, rect.y + 12.0);
            }
        }
        let page = self.layout().page;
        let body = Rect::new(
            page.x,
            page.y + 28.0,
            page.width,
            (page.height - 28.0).max(0.0),
        );
        let rows = purloom_ui::views::arrangement_layout(body);
        let y = rows.rows.y + row as f32 * purloom_ui::views::DEFAULT_TRACK_HEIGHT + 12.0;
        Point::new(rows.headers.x + 36.0, y)
    }

    pub fn select_track_row(&mut self, row: usize) {
        let at = self.track_header_point(row);
        self.click(at);
    }

    pub fn open_devices(&mut self) {
        self.select_track_row(0);
        self.click_detail_tab("Devices");
        assert!(self.wb().devices_open(), "the Devices tab opened");
        self.frame(&[]);
    }

    pub fn open_automation(&mut self) {
        self.select_track_row(0);
        self.click_detail_tab("Automation");
        assert!(self.wb().automation_open(), "the Automation tab opened");
        self.frame(&[]);
    }

    pub fn automation_rects(&mut self) -> purloom_ui::views::AutomationLayout {
        let layout = self.layout();
        let (room, top_cut) = if layout.dock.height > 0.0 {
            (layout.dock, 28.0)
        } else {
            (layout.page, 52.0)
        };
        let body = Rect::new(
            room.x,
            room.y + top_cut,
            room.width,
            (room.height - top_cut).max(0.0),
        );
        let list_w = 160.0_f32.min((body.width * 0.25).floor());
        let (list, stack_outer) = purloom_ui::layout::split_left(body, list_w);
        let (bar_r, stack_rect) = purloom_ui::layout::split_top(stack_outer, 24.0);
        let bar_inner = purloom_ui::layout::inset(bar_r, purloom_ui::theme::SPACE_2, 2.0);
        let (clear, rest) =
            purloom_ui::layout::split_right(bar_inner, 92.0_f32.min(bar_inner.width));
        let (_, rest) = purloom_ui::layout::split_right(rest, purloom_ui::theme::SPACE_1);
        let (hold, _) = purloom_ui::layout::split_right(rest, 64.0_f32.min(rest.width));
        let lane_header_w = 224.0_f32.min((stack_rect.width / 3.0).floor());
        let ruler = Rect::new(
            stack_rect.x + lane_header_w,
            stack_rect.y,
            (stack_rect.width - lane_header_w - 12.0).max(0.0),
            22.0,
        );
        let lane_height = (stack_rect.height - 22.0 - 12.0)
            .clamp(purloom_ui::views::STACKED_LANE_MIN_HEIGHT, 112.0);
        let canvas = Rect::new(ruler.x, ruler.bottom(), ruler.width, lane_height);
        let hbar = Rect::new(ruler.x, stack_rect.bottom() - 12.0, ruler.width, 12.0);
        purloom_ui::views::AutomationLayout {
            list,
            ruler,
            canvas,
            hbar,
            hold,
            clear,
        }
    }

    pub fn automation_target_point(&mut self, index: usize) -> Point {
        let list = self.automation_rects().list;
        Point::new(
            list.x + 60.0,
            list.y + 4.0 + purloom_ui::views::AUTOMATION_ROW * (index as f32 + 0.5),
        )
    }

    pub fn automation_point_at(&mut self, tick: i64, unit: f32) -> Point {
        let canvas = self.automation_rects().canvas;
        let viewport = self.wb().automation_viewport();
        purloom_ui::views::automation_point(canvas, viewport, tick, unit)
    }

    fn device_body(&mut self) -> Rect {
        let layout = self.layout();
        let room = if layout.dock.height > 0.0 {
            layout.dock
        } else {
            layout.page
        };
        Rect::new(
            room.x,
            room.y + 28.0,
            room.width,
            (room.height - 28.0).max(0.0),
        )
    }

    pub fn dock_close_point(&mut self) -> Point {
        let layout = self.layout();
        let room = if layout.dock.height > 0.0 {
            layout.dock
        } else {
            layout.page
        };
        Point::new(room.right() - 20.0, room.y + 14.0)
    }

    pub fn dock_expand_point(&mut self) -> Point {
        let layout = self.layout();
        if layout.dock.height > 0.0 {
            Point::new(layout.dock.right() - 48.0, layout.dock.y + 14.0)
        } else {
            Point::new(
                layout.page.right() - 8.0 - 32.0,
                layout.page.y + 28.0 + 12.0,
            )
        }
    }

    pub fn expand_dock(&mut self) {
        let at = self.dock_expand_point();
        self.click(at);
        self.frame(&[]);
    }

    pub fn device_mode_point(&mut self, mode: &str) -> Point {
        let body = self.device_body();
        let (bar, _) = purloom_ui::layout::split_top(body, 24.0);
        let inner = purloom_ui::layout::inset(bar, purloom_ui::theme::SPACE_2, 2.0);
        let slot = match mode {
            "panel" => 0.0,
            "graph" => 1.0,
            "layout" => 2.0,
            other => panic!("no device mode {other}"),
        };
        let x = inner.x + slot * (68.0 + purloom_ui::theme::SPACE_1) + 34.0;
        Point::new(x, inner.center().y)
    }

    pub fn set_device_mode(&mut self, mode: &str) {
        let at = self.device_mode_point(mode);
        self.click(at);
        self.frame(&[]);
    }

    pub fn graph_rect(&mut self) -> Rect {
        let body = self.device_body();
        Rect::new(
            body.x,
            body.y + 24.0,
            body.width,
            (body.height - 24.0).max(0.0),
        )
    }

    fn graph_node_views(&mut self) -> Vec<purloom_ui::views::NodeView> {
        self.wb()
            .graph_nodes()
            .into_iter()
            .enumerate()
            .map(|(idx, node)| {
                let kind = match node.kind {
                    purloom_ui::views::NodeKind::Source => purloom_ui::views::GraphNodeKind::Source,
                    purloom_ui::views::NodeKind::Sink => purloom_ui::views::GraphNodeKind::Sink,
                    purloom_ui::views::NodeKind::Suite => purloom_ui::views::GraphNodeKind::Suite,
                    purloom_ui::views::NodeKind::Module => purloom_ui::views::GraphNodeKind::Module,
                };
                let inputs = node
                    .inputs
                    .into_iter()
                    .enumerate()
                    .map(|(p_idx, port)| purloom_ui::views::PortView {
                        port: p_idx as u32,
                        label: port.label,
                        dir: purloom_ui::views::PortDir::Input,
                        signal: port.signal,
                        rate: purloom_ui::views::RateView::AudioRate,
                        poly: false,
                        connected_count: 0,
                        max_inputs: Some(1),
                    })
                    .collect();
                let outputs = node
                    .outputs
                    .into_iter()
                    .enumerate()
                    .map(|(p_idx, port)| purloom_ui::views::PortView {
                        port: p_idx as u32,
                        label: port.label,
                        dir: purloom_ui::views::PortDir::Output,
                        signal: port.signal,
                        rate: purloom_ui::views::RateView::AudioRate,
                        poly: false,
                        connected_count: 0,
                        max_inputs: None,
                    })
                    .collect();
                purloom_ui::views::NodeView {
                    key: purloom_ui::views::NodeKey(idx as u64 + 1),
                    name: node.name,
                    detail: node.detail,
                    kind,
                    column: node.column,
                    inputs,
                    outputs,
                    selected: node.selected,
                    enabled: true,
                    position: node.position,
                    audio_rate: true,
                    sample_and_hold: false,
                    latency: None,
                    cycle_cut: false,
                    cycle_cut_samples: None,
                    diagnostic: None,
                }
            })
            .collect()
    }

    fn graph_camera(&mut self) -> purloom_ui::views::GraphCamera {
        purloom_ui::views::GraphCamera {
            pan: self.wb().graph_pan(),
            zoom: 1.0,
        }
    }

    pub fn graph_canvas(&mut self) -> Rect {
        let rect = self.graph_rect();
        let nodes = self.graph_node_views();
        let camera = self.graph_camera();
        purloom_ui::views::graph_geometry(rect, &nodes, camera).canvas
    }

    pub fn graph_origin(&mut self) -> Point {
        let canvas = self.graph_canvas();
        let pan = self.wb().graph_pan();
        Point::new(canvas.x + 16.0 + pan.x, canvas.y + 16.0 + pan.y)
    }

    pub fn graph_node(&mut self, name: &str) -> (usize, Rect) {
        let rect = self.graph_rect();
        let nodes = self.graph_node_views();
        let camera = self.graph_camera();
        let geometry = purloom_ui::views::graph_geometry(rect, &nodes, camera);
        let index = nodes
            .iter()
            .position(|node| node.name == name)
            .unwrap_or_else(|| panic!("no graph node named {name}"));
        (index, geometry.nodes[index].1)
    }

    pub fn graph_place(&mut self, name: &str) -> Point {
        let (_, rect) = self.graph_node(name);
        let origin = self.graph_origin();
        Point::new(rect.x - origin.x, rect.y - origin.y)
    }

    pub fn graph_port_of(&mut self, index: usize, port: &str, output: bool) -> Point {
        let rect = self.graph_rect();
        let nodes = self.graph_node_views();
        let camera = self.graph_camera();
        let geometry = purloom_ui::views::graph_geometry(rect, &nodes, camera);
        let ports = if output {
            &nodes[index].outputs
        } else {
            &nodes[index].inputs
        };
        let row = ports
            .iter()
            .position(|candidate| candidate.label == port)
            .unwrap_or_else(|| panic!("no port {port} on node {index}"));
        let wanted_dir = if output {
            purloom_ui::views::PortDir::Output
        } else {
            purloom_ui::views::PortDir::Input
        };
        let wanted = purloom_ui::views::PortRef {
            node: nodes[index].key,
            port: row as u32,
        };
        geometry
            .ports
            .iter()
            .find(|(p, dir, _)| *p == wanted && *dir == wanted_dir)
            .map(|(_, _, pt)| *pt)
            .unwrap_or_else(|| panic!("no port {port} geometry on node {index}"))
    }

    pub fn press_at(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        self.frame(&[Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        }]);
    }

    pub fn move_to(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
    }

    pub fn release_at(&mut self, at: Point) {
        self.frame(&[Event::PointerReleased { at }]);
        self.frame(&[]);
    }

    pub fn graph_header(&mut self, name: &str) -> Point {
        let (_, rect) = self.graph_node(name);
        Point::new(rect.center().x, rect.y + 11.0)
    }

    pub fn graph_port_point(&mut self, name: &str, port: &str, output: bool) -> Point {
        let (index, _) = self.graph_node(name);
        self.graph_port_of(index, port, output)
    }

    pub fn sample_button(&mut self, index: usize, which: &str) -> Point {
        use purloom_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_11};
        let rect = self.graph_rect();
        let inspector = Rect::new(rect.right() - 272.0, rect.y, 272.0, rect.height);
        let inner_x = inspector.x + SPACE_3;
        let inner_width = inspector.width - 2.0 * SPACE_3;
        let top = inspector.y + 28.0 + SPACE_2 + 54.0 * index as f32;
        let line = TEXT_11.line_height + SPACE_1;
        let third = ((inner_width - 2.0 * SPACE_1) / 3.0).floor();
        let slot = match which {
            "project" => 0.0,
            "file" => 1.0,
            "clear" => 2.0,
            other => panic!("no sample button {other}"),
        };
        Point::new(
            inner_x + slot * (third + SPACE_1) + third / 2.0,
            top + line + (54.0 - line) / 2.0,
        )
    }

    pub fn inspector_knob(&mut self, control: usize) -> Point {
        let rect = self.graph_rect();
        let inspector = rect.right() - 272.0;
        let body = Rect::new(
            inspector + 12.0,
            rect.y + 28.0 + 8.0,
            272.0 - 24.0,
            rect.height,
        );
        let per_row = ((body.width / 84.0).floor() as usize).max(1);
        Point::new(
            body.x + (control % per_row) as f32 * 84.0 + 42.0,
            body.y + (control / per_row) as f32 * 122.0 + 35.0,
        )
    }

    pub fn inspector_button(&mut self, which: &str) -> Point {
        let rect = self.graph_rect();
        let inner_x = rect.right() - 272.0 + 12.0;
        let width = 272.0 - 24.0;
        match which {
            "add" => Point::new(inner_x + width - 42.0, rect.y + 14.0),
            "remove" => Point::new(inner_x + width / 4.0 - 4.0, rect.bottom() - 22.0),
            "disconnect" => Point::new(inner_x + width * 0.75 + 4.0, rect.bottom() - 22.0),
            "reset" => Point::new(inner_x + width * 0.75 + 4.0, rect.bottom() - 22.0),
            other => panic!("no inspector button {other}"),
        }
    }

    pub fn browser_suite_button(&mut self) -> Point {
        let browser = self.layout().browser;
        Point::new(browser.right() - 12.0 - 52.0, browser.y + 28.0 + 8.0 + 9.0)
    }

    pub fn chooser_goto(&mut self, path: &std::path::Path) {
        self.click(Point::new(660.0, 170.0));
        self.key(Key::A, primary());
        self.text(&path.to_string_lossy());
        self.plain(Key::Enter);
        self.click(Point::new(400.0, 130.0));
    }

    pub fn chooser_confirm(&mut self) {
        let x = (SIZE.0 as f32 + 700.0) / 2.0 - 16.0 - 76.0;
        let y = (SIZE.1 as f32 + 500.0) / 2.0 - 16.0 - 16.0;
        self.click(Point::new(x, y));
    }

    pub fn chooser_row(&mut self, index: usize) {
        let x = (SIZE.0 as f32 - 700.0) / 2.0 + 110.0;
        let y =
            (SIZE.1 as f32 - 500.0) / 2.0 + 40.0 + 28.0 + 8.0 + 28.0 * index as f32 + 14.0 + 12.0;
        self.click(Point::new(x, y));
    }

    pub fn knob_center(&mut self, index: usize) -> Point {
        let body = self.device_body();
        let (_, rack_outer) = purloom_ui::layout::split_top(body, 24.0);
        let cards_area = purloom_ui::layout::inset(rack_outer, purloom_ui::theme::SPACE_1, 2.0);
        let compact = cards_area.height < 180.0;
        let header_h = if compact { 24.0 } else { 32.0 };
        let meta_h = if compact { 18.0 } else { 22.0 };
        let active_idx = self.wb().active_device_index().unwrap_or(0);
        let controls_len = self.wb().device_controls().len();
        let grid = self.wb().device_cells();
        let card_w = if controls_len >= 3 || grid.as_ref().is_some_and(|(cols, _)| *cols >= 3) {
            270.0
        } else {
            230.0
        };
        let card_x = cards_area.x + active_idx as f32 * (card_w + purloom_ui::theme::SPACE_2);
        let controls_area = Rect::new(
            card_x,
            cards_area.y + header_h + meta_h,
            card_w,
            (cards_area.height - header_h - meta_h).max(0.0),
        );
        let controls_body = purloom_ui::layout::inset(
            controls_area,
            purloom_ui::theme::SPACE_2,
            if compact {
                2.0
            } else {
                purloom_ui::theme::SPACE_1
            },
        );
        let per_row =
            ((controls_body.width / purloom_ui::views::KNOB_CELL_WIDTH).floor() as usize).max(1);
        let cell_h = if compact {
            56.0
        } else if controls_body.height < purloom_ui::views::KNOB_CELL_HEIGHT * 2.0 {
            (controls_body.height / 2.0)
                .floor()
                .clamp(56.0, purloom_ui::views::KNOB_CELL_HEIGHT)
        } else {
            purloom_ui::views::KNOB_CELL_HEIGHT
        };
        let (col, row) = match grid.as_ref().filter(|(cols, cells)| {
            let used_cols = cells.iter().map(|(x, _)| *x + 1).max().unwrap_or(*cols);
            cells.len() == controls_len
                && used_cols > 0
                && f32::from(used_cols) * purloom_ui::views::KNOB_CELL_WIDTH
                    <= controls_body.width + 0.5
        }) {
            Some((_, cells)) => {
                let (x, y) = cells[index];
                (usize::from(x), usize::from(y))
            }
            None => (index % per_row, index / per_row),
        };
        let cell = Rect::new(
            controls_body.x + col as f32 * purloom_ui::views::KNOB_CELL_WIDTH,
            controls_body.y + row as f32 * cell_h,
            purloom_ui::views::KNOB_CELL_WIDTH,
            cell_h,
        );
        cell.center()
    }

    pub fn device_chip(&mut self, index: usize) -> Point {
        let body = self.device_body();
        let (_, rack_outer) = purloom_ui::layout::split_top(body, 24.0);
        let cards_area = purloom_ui::layout::inset(rack_outer, purloom_ui::theme::SPACE_1, 2.0);
        let compact = cards_area.height < 164.0;
        let header_h = if compact { 24.0 } else { 32.0 };
        let card_x = cards_area.x + index as f32 * (230.0 + purloom_ui::theme::SPACE_2);
        Point::new(card_x + 115.0, cards_area.y + header_h * 0.5)
    }

    pub fn device_button(&mut self, which: &str) -> Point {
        let body = self.device_body();
        let (bar, _) = purloom_ui::layout::split_top(body, 24.0);
        let inner = purloom_ui::layout::inset(bar, purloom_ui::theme::SPACE_2, 2.0);
        let first =
            inner.x + 3.0 * (68.0 + purloom_ui::theme::SPACE_1) + purloom_ui::theme::SPACE_2;
        let (offset, width) = match which {
            "bypass" => (0.0, 54.0),
            "left" => (58.0, 24.0),
            "right" => (86.0, 24.0),
            "duplicate" => (114.0, 68.0),
            "save" => (186.0, 74.0),
            "remove" => (264.0, 60.0),
            "preset" => (328.0, 54.0),
            other => panic!("no device button {other}"),
        };
        Point::new(first + offset + width / 2.0, inner.center().y)
    }

    pub fn layout(&mut self) -> purloom_ui::views::ShellLayout {
        self.wb().last_frame().expect("a drawn frame").layout
    }

    pub fn export_through_the_file_menu(&mut self) -> Dialog {
        self.menu_item(24.0, 156.0);
        self.wb().dialog()
    }

    pub fn finish_export(&mut self) -> (String, Vec<String>) {
        self.plain(Key::Enter);
        self.settle();
        let deadline = Instant::now() + WATCHDOG;
        while self.wb().dialog() != Dialog::Report {
            self.poll();
            self.frame(&[]);
            assert!(Instant::now() < deadline, "the export never finished");
            thread::yield_now();
        }
        let (title, lines) = self.wb().report().expect("a report");
        (title.to_owned(), lines.to_vec())
    }
}
