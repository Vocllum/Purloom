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
        let layout = self.layout();
        let band = Rect::new(
            layout.pages.x + 12.0,
            layout.pages.y + 3.0,
            layout.pages.width - 24.0,
            layout.pages.height - 7.0,
        );
        let tabs = ["Clip", "Devices", "Automation"];
        let from_right = tabs.len() - 1 - tabs.iter().position(|tab| *tab == label).unwrap();
        let rest_right = band.right() - 84.0;
        let x = rest_right - 8.0 - from_right as f32 * (88.0 + 4.0) - 44.0;
        Point::new(x, band.center().y)
    }

    pub fn page_point(&mut self, index: usize) -> Point {
        let pages = self.layout().pages;
        let x = pages.x + purloom_ui::theme::SPACE_3 + 92.0 * index as f32 + 46.0;
        Point::new(x, pages.center().y)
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

    pub fn launcher_cell(&mut self, track: usize, scene: u32) -> Point {
        let body = purloom_ui::views::launcher_body(self.layout().page);
        let row = self.launcher_row(scene);
        let scroll = self.wb().launcher_scroll();
        purloom_ui::views::launcher_cell_rect(body, track, row, scroll).center()
    }

    pub fn launcher_scene_button(&mut self, scene: u32) -> Point {
        let body = purloom_ui::views::launcher_body(self.layout().page);
        let row = self.launcher_row(scene);
        let scroll = self.wb().launcher_scroll();
        purloom_ui::views::launcher_scene_rect(body, row, scroll).center()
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
        let body = purloom_ui::views::launcher_body(self.layout().page);
        self.wheel_at(body.center(), lines);
    }

    pub fn launcher_head(&mut self, track: usize, which: &str) -> Point {
        let body = purloom_ui::views::launcher_body(self.layout().page);
        let scroll = self.wb().launcher_scroll();
        let (stop, arranger) = purloom_ui::views::launcher_head_buttons(body, track, scroll);
        match which {
            "stop" => stop.center(),
            "arranger" => arranger.center(),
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
        let devices = self.wb().mixer_strips()[row].devices.len();
        let rect = purloom_ui::views::page_strip_rect(page, row, 0.0);
        let g = purloom_ui::views::strip_geometry(rect, devices);
        let target = match which {
            "name" => g.name,
            "mute" => g.mute,
            "solo" => g.solo,
            "arm" => g.arm,
            "pan" => g.pan,
            "fader" => g.fader,
            "devices" => g.devices,
            other => panic!("no strip control {other}"),
        };
        target.center()
    }

    pub fn track_header_point(&mut self, row: usize) -> Point {
        let layout = self.layout();
        let rows = purloom_ui::views::arrangement_layout(layout.page);
        let y = rows.rows.y + row as f32 * 72.0 + 8.0;
        Point::new(rows.headers.x + 40.0, y)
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
        let body = self.device_body();
        purloom_ui::views::automation_layout(body)
    }

    pub fn automation_target_point(&mut self, index: usize) -> Point {
        let list = self.automation_rects().list;
        Point::new(
            list.x + 60.0,
            list.y + purloom_ui::views::AUTOMATION_ROW * (index as f32 + 0.5),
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
        purloom_ui::views::dock_body(room)
    }

    pub fn dock_close_point(&mut self) -> Point {
        let layout = self.layout();
        let room = if layout.dock.height > 0.0 {
            layout.dock
        } else {
            layout.page
        };
        Point::new(room.right() - 12.0 - 12.0, room.y + 8.0 + 12.0)
    }

    pub fn dock_expand_point(&mut self) -> Point {
        let close = self.dock_close_point();
        Point::new(close.x - 28.0, close.y)
    }

    pub fn expand_dock(&mut self) {
        let at = self.dock_expand_point();
        self.click(at);
        self.frame(&[]);
    }

    pub fn device_mode_point(&mut self, mode: &str) -> Point {
        let body = self.device_body();
        let tools = Rect::new(body.x, body.y + 32.0, body.width, 28.0);
        let slot = match mode {
            "panel" => 0.0,
            "graph" => 1.0,
            "layout" => 2.0,
            other => panic!("no device mode {other}"),
        };
        let x = tools.right() - 216.0 + 72.0 * slot + 36.0;
        Point::new(x, tools.center().y)
    }

    pub fn set_device_mode(&mut self, mode: &str) {
        let at = self.device_mode_point(mode);
        self.click(at);
        self.frame(&[]);
    }

    pub fn graph_rect(&mut self) -> Rect {
        let body = self.device_body();
        Rect::new(body.x, body.y + 68.0, body.width, body.height - 80.0)
    }

    pub fn graph_canvas(&mut self) -> Rect {
        let rect = self.graph_rect();
        let nodes = self.wb().graph_nodes();
        let pan = self.wb().graph_pan();
        purloom_ui::views::graph_geometry(rect, &nodes, pan).canvas
    }

    pub fn graph_origin(&mut self) -> Point {
        let canvas = self.graph_canvas();
        let pan = self.wb().graph_pan();
        Point::new(canvas.x + 16.0 + pan.x, canvas.y + 16.0 + pan.y)
    }

    pub fn graph_node(&mut self, name: &str) -> (usize, Rect) {
        let rect = self.graph_rect();
        let nodes = self.wb().graph_nodes();
        let pan = self.wb().graph_pan();
        let geometry = purloom_ui::views::graph_geometry(rect, &nodes, pan);
        let index = nodes
            .iter()
            .position(|node| node.name == name)
            .unwrap_or_else(|| panic!("no graph node named {name}"));
        (index, geometry.nodes[index])
    }

    pub fn graph_place(&mut self, name: &str) -> Point {
        let (_, rect) = self.graph_node(name);
        let origin = self.graph_origin();
        Point::new(rect.x - origin.x, rect.y - origin.y)
    }

    pub fn graph_port_of(&mut self, index: usize, port: &str, output: bool) -> Point {
        let rect = self.graph_rect();
        let nodes = self.wb().graph_nodes();
        let pan = self.wb().graph_pan();
        let geometry = purloom_ui::views::graph_geometry(rect, &nodes, pan);
        let ports = if output {
            &nodes[index].outputs
        } else {
            &nodes[index].inputs
        };
        let row = ports
            .iter()
            .position(|candidate| candidate.label == port)
            .unwrap_or_else(|| panic!("no port {port} on node {index}"));
        purloom_ui::views::graph_port(geometry.nodes[index], row, output)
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
        let (index, rect) = self.graph_node(name);
        let nodes = self.wb().graph_nodes();
        let ports = if output {
            &nodes[index].outputs
        } else {
            &nodes[index].inputs
        };
        let row = ports
            .iter()
            .position(|candidate| candidate.label == port)
            .unwrap_or_else(|| panic!("no port {port} on {name}"));
        purloom_ui::views::graph_port(rect, row, output)
    }

    pub fn sample_button(&mut self, index: usize, which: &str) -> Point {
        use purloom_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_11};
        let rect = self.graph_rect();
        let nodes = self.wb().graph_nodes();
        let inspector =
            purloom_ui::views::graph_geometry(rect, &nodes, Point::new(0.0, 0.0)).inspector;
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
        Point::new(browser.right() - 12.0 - 52.0, browser.y + 8.0 + 9.0)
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
        let area = Rect::new(body.x, body.y + 68.0, body.width, body.height - 68.0);
        let cells = self.wb().device_cells();
        let grid = cells
            .as_ref()
            .map(|(columns, cells)| purloom_ui::views::PanelGrid {
                columns: *columns,
                cells,
            });
        let count = self.wb().device_controls().len();
        let rect = purloom_ui::views::panel_control_rect(area, grid.as_ref(), count, index);
        Point::new(rect.x + 42.0, rect.y + 35.0)
    }

    pub fn device_chip(&mut self, index: usize) -> Point {
        let body = self.device_body();
        Point::new(body.x + index as f32 * (150.0 + 4.0) + 75.0, body.y + 14.0)
    }

    pub fn device_button(&mut self, which: &str) -> Point {
        let body = self.device_body();
        let tools = Rect::new(body.x, body.y + 32.0, body.width, 28.0);
        let first = tools.x + ((tools.width - 216.0) * 0.28).clamp(120.0, 320.0) + 8.0;
        let (offset, width) = match which {
            "bypass" => (0.0, 64.0),
            "left" => (68.0, 26.0),
            "right" => (98.0, 26.0),
            "duplicate" => (128.0, 84.0),
            "save" => (216.0, 92.0),
            "remove" => (312.0, 72.0),
            "preset" => (388.0 + 12.0 + 52.0, 48.0),
            other => panic!("no device button {other}"),
        };
        Point::new(first + offset + width / 2.0, tools.center().y)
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
