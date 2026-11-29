mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use lifecycle_support::Temp;
use purloom_app::studio::{PlaybackFactory, Services};
use purloom_app::{
    pace, poll_instant, BackendError, BackendEvent, Content, MidiRouting, PlaybackPort,
    PlaybackState, PlaybackStatus, Workbench,
};
use purloom_core::{ClipId, Command, DeviceId, TrackId};
use purloom_gfx::{rasterize, Color, Image};
use purloom_ui::theme::{ACCENT_PLAYHEAD, ACCENT_RECORD, ACCENT_RUN, SHELL_INSET};
use purloom_ui::views::{
    channel_strip_layout, console_layout, ChannelStripView, CueStripView, MasterStripView,
    MixerConsoleView, MixerTrackKey, SectionVisibility, StripDensity, StripKind,
};
use purloom_ui::{Key, TextSystem, Ui};
use studio_e2e_support::device::{factory, Device, Devices, MS};
use window_rig::{note, Window, SIZE};

const BAR: i64 = 3_840;
const PORT: &str = "keys";
const NOTE_ON: &[u8] = &[0x90, 60, 100];
const NOTE_OFF: &[u8] = &[0x80, 60, 0];
const CALLBACK_FRAMES: usize = 512;
const CALLBACK_SECONDS: f64 = CALLBACK_FRAMES as f64 / 48_000.0;
const CALLBACK_NS: u64 = 10_666_667;
const FLOOR: f32 = -90.0;
const FALL_PER_SECOND: f32 = 24.0;
const WATCHDOG: Duration = Duration::from_secs(90);
const SMALL: (u32, u32) = (640, 400);

fn peak(samples: &[f32], channel: usize) -> f32 {
    samples
        .iter()
        .skip(channel)
        .step_by(2)
        .fold(0.0, |max, sample| max.max(sample.abs()))
}

fn db(peak: f32) -> f32 {
    20.0 * peak.log10()
}

fn fresh(reading: [f32; 2]) -> [f32; 2] {
    reading.map(|peak| if peak > 1.0e-6 { db(peak) } else { FLOOR })
}

fn rgb(color: Color) -> [u8; 3] {
    [color.r, color.g, color.b].map(|channel| (channel * 255.0).round() as u8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    Well,
    Green,
    Amber,
    Red,
    Other([u8; 3]),
}

impl Look {
    fn lit(self) -> bool {
        matches!(self, Self::Green | Self::Amber | Self::Red)
    }
}

fn look(pixel: [u8; 4]) -> Look {
    let seen = [pixel[0], pixel[1], pixel[2]];
    [
        (SHELL_INSET, Look::Well),
        (ACCENT_RUN, Look::Green),
        (ACCENT_PLAYHEAD, Look::Amber),
        (ACCENT_RECORD, Look::Red),
    ]
    .into_iter()
    .find(|(color, _)| rgb(*color) == seen)
    .map_or(Look::Other(seen), |(_, look)| look)
}

fn raw_of(window: &Window) -> BTreeMap<TrackId, [f32; 2]> {
    let device = window.devices.last().expect("a simulated device");
    let peaks = device.live.borrow().track_peaks();
    peaks.into_iter().collect()
}

struct Stage {
    window: Window,
    started: Instant,
    t: f64,
    audio: f64,
    next_frame: Instant,
    frames: Vec<f64>,
    turns: usize,
    out: [f32; 2],
}

impl Stage {
    fn new(window: Window) -> Self {
        let started = Instant::now();
        let t = window.now;
        Self {
            window,
            started,
            t,
            audio: t,
            next_frame: started,
            frames: Vec::new(),
            turns: 0,
            out: [0.0; 2],
        }
    }

    fn device(&self) -> Device {
        self.window.devices.last().expect("a simulated device")
    }

    fn callback(&mut self) {
        let device = self.device();
        device.advance(CALLBACK_NS);
        if let Some(out) = device.sim.render(CALLBACK_FRAMES) {
            self.out = [peak(&out, 0), peak(&out, 1)];
        }
        self.audio += CALLBACK_SECONDS;
    }

    fn resync(&mut self) {
        self.t = self.t.max(self.window.now);
        self.audio = self.t;
    }

    fn audio_until(&mut self, until: f64) {
        while self.audio + CALLBACK_SECONDS <= until + 1.0e-9 {
            self.callback();
        }
    }

    fn draw(&mut self) {
        self.window.now = self.t;
        let (ui, content) = (&mut self.window.ui, &mut self.window.content);
        content.frame(ui, SIZE, 1.0, self.t, &[]);
        self.frames.push(self.t);
    }

    fn turn(&mut self) -> Option<f64> {
        self.turns += 1;
        self.window.now = self.t;
        let at = self.started + Duration::from_secs_f64(self.t);
        let polled = self.window.content.poll(self.t);
        let wanted = self.window.ui.needs_frame() || self.window.content.wants_frame();
        let polling = poll_instant(self.started, polled.wake_at);
        let pacing = pace(at, self.next_frame, wanted, true, polling);
        self.next_frame = pacing.next_frame;
        if pacing.redraw {
            self.draw();
        }
        pacing
            .wake_at
            .map(|wake| wake.saturating_duration_since(self.started).as_secs_f64())
    }

    fn run(&mut self, seconds: f64) {
        let end = self.t + seconds;
        while self.t < end {
            self.audio_until(self.t);
            let wake = self.turn();
            self.t = wake.unwrap_or(end).max(self.t + 1.0e-6).min(end);
        }
        self.audio_until(end);
    }

    fn act<R>(&mut self, action: impl FnOnce(&mut Window) -> R) -> R {
        self.window.now = self.t;
        let result = action(&mut self.window);
        self.t = self.window.now;
        self.audio_until(self.t);
        result
    }

    fn pump(&mut self) {
        self.t += 0.05;
        self.window.now = self.t;
        self.window.content.poll(self.t);
    }

    fn until(&mut self, what: &str, done: impl Fn(&mut Window) -> bool) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.pump();
            if done(&mut self.window) {
                self.audio = self.t;
                return;
            }
            assert!(Instant::now() < deadline, "{what}");
            thread::yield_now();
        }
    }

    fn status(&mut self) -> PlaybackStatus {
        self.window
            .wb()
            .studio()
            .audio()
            .cloned()
            .expect("a polled status")
    }

    fn until_swapped(&mut self) {
        self.device().advance(60 * MS);
        self.until("the edited plan is queued", |window| {
            raw_of(window).is_empty()
        });
    }

    fn until_adopted(&mut self, tracks: usize) {
        let deadline = Instant::now() + WATCHDOG;
        while self.raw().len() != tracks {
            self.callback();
            self.pump();
            assert!(Instant::now() < deadline, "the new plan was never adopted");
        }
        self.audio = self.t;
    }

    fn lose_the_device(&mut self) {
        let device = self.device();
        device.sim.emit(BackendEvent::Lost);
        self.until("the stream is rebuilding", |window| {
            window
                .wb()
                .studio()
                .audio()
                .is_some_and(|status| status.state == PlaybackState::Rebuilding)
        });
    }

    fn reopen_the_device(&mut self) {
        self.device().advance(playback_sim::SECOND);
        self.until("the device has reopened", |window| {
            window
                .wb()
                .studio()
                .audio()
                .is_some_and(|status| status.state == PlaybackState::Running)
        });
    }

    fn play(&mut self) {
        self.act(|window| window.plain(Key::Space));
    }

    fn midi(&mut self, bytes: &[u8]) {
        self.device().midi.send(PORT, bytes);
    }

    fn snapshot(&mut self) -> BTreeMap<TrackId, [f32; 2]> {
        self.window
            .wb()
            .studio()
            .track_peaks()
            .into_iter()
            .collect()
    }

    fn raw(&self) -> BTreeMap<TrackId, [f32; 2]> {
        raw_of(&self.window)
    }

    fn order(&mut self) -> Vec<TrackId> {
        let tracks = self.window.wb().project().tracks().to_vec();
        tracks.iter().map(|track| track.id).collect()
    }

    fn row(&mut self, track: TrackId) -> usize {
        self.window
            .wb()
            .project()
            .tracks()
            .iter()
            .position(|found| found.id == track)
            .expect("the track is in the project")
    }

    fn level(&mut self, track: TrackId) -> Option<[f32; 2]> {
        let row = self.row(track);
        self.window.wb().mixer_strips()[row].level_db
    }

    fn levels(&mut self) -> Vec<Option<[f32; 2]>> {
        let strips = self.window.wb().mixer_strips();
        strips.iter().map(|strip| strip.level_db).collect()
    }

    fn sounds_on(&mut self, track: TrackId, side: usize) {
        let level = self
            .level(track)
            .unwrap_or_else(|| panic!("{track:?} has no reading"));
        assert!(
            level[side] > -40.0 && level[1 - side] == FLOOR,
            "{track:?} on side {side}: {level:?}"
        );
    }

    fn shot(&mut self, size: (u32, u32), scale: f32) -> Image {
        self.t += 1.0 / 60.0;
        self.window.now = self.t;
        let (ui, content) = (&mut self.window.ui, &mut self.window.content);
        let scene = content.frame(ui, size, scale, self.t, &[]);
        rasterize(&scene).expect("a picture")
    }

    fn bars(&mut self, row: usize, shot: &Image, scale: f32) -> [Look; 2] {
        let page = self.window.layout().page;
        let console_rect = purloom_gfx::Rect::new(
            page.x,
            page.y + 28.0,
            page.width,
            (page.height - 28.0).max(0.0),
        );
        let strip_views: Vec<ChannelStripView> = self
            .window
            .wb()
            .mixer_strips()
            .iter()
            .enumerate()
            .map(|(i, s)| {
                ChannelStripView::new(
                    MixerTrackKey(i as u64 + 1),
                    StripKind::Audio,
                    &s.name,
                    s.color,
                )
            })
            .collect();
        let master = MasterStripView::default();
        let cue = CueStripView::default();
        let view = MixerConsoleView::new(&strip_views, &master)
            .with_cue(&cue)
            .with_toolbar(true);
        let layout = console_layout(console_rect, &view, StripDensity::Normal, 0.0);
        let slot_rect = layout.visible_strips[row].rect;
        let slot = channel_strip_layout(
            slot_rect,
            &strip_views[row],
            StripDensity::Normal,
            SectionVisibility::default(),
        )
        .meter;
        assert!(slot.height >= 4.0, "no room for a meter: {slot:?}");
        let y = ((slot.bottom() - 2.0) * scale) as u32;
        [2.0, (slot.width - 2.0).max(3.0)].map(|across| {
            let x = ((slot.x + across) * scale) as u32;
            look(shot.pixel(x, y).expect("inside the picture"))
        })
    }
}

struct Pair {
    stage: Stage,
    left: TrackId,
    right: TrackId,
    left_clip: ClipId,
    left_device: DeviceId,
}

fn pair(tag: &str) -> Pair {
    pair_with(tag, false)
}

fn pair_with(tag: &str, successor: bool) -> Pair {
    let mut window = Window::new(tag);
    window.create_project("Meters");
    let left = window.add_track("Left");
    let right = window.add_track("Right");
    let mut left_made = None;
    for (track, key, pan) in [(left, 60_u8, -1.0_f32), (right, 67, 1.0)] {
        let device = window.add_synth(track);
        let mut notes = vec![note(0, 6 * BAR, key)];
        if successor {
            notes.push(note(2_400, 4 * BAR, key + 4));
        }
        let clip = window.add_phrase(track, 0, 8 * BAR, notes);
        window.set_pan(track, pan);
        left_made.get_or_insert((clip, device));
    }
    window.frame(&[]);
    window.audio_ready();
    window.click_page(1);
    assert!(window.wb().mixer_open());
    let (left_clip, left_device) = left_made.expect("the left track was built");
    Pair {
        stage: Stage::new(window),
        left,
        right,
        left_clip,
        left_device,
    }
}

fn with_a_keyboard(devices: &Devices) -> PlaybackFactory {
    let mut open = factory(48_000, devices);
    let devices = Rc::clone(devices);
    Box::new(move |folder, project| {
        let port = open(folder, project);
        devices
            .last()
            .expect("the device was recorded")
            .midi
            .add_port(PORT, "Keyboard");
        port
    })
}

fn keys(tag: &str) -> (Stage, TrackId) {
    let devices = Devices::default();
    let playback = with_a_keyboard(&devices);
    let mut window = Window::with_playback(tag, devices, playback);
    window.create_project("Keys");
    let track = window.add_track("Keys");
    window.add_synth(track);
    window.frame(&[]);
    window.audio_ready();
    window.click_page(1);
    assert!(window.wb().mixer_open());
    (Stage::new(window), track)
}

fn arm(stage: &mut Stage, track: TrackId) {
    stage.act(|window| {
        let at = window.strip_point(0, "arm");
        window.click(at);
    });
    assert_eq!(stage.window.wb().studio().armed_midi_track(), Some(track));
    for _ in 0..400 {
        stage.run(0.05);
        let routed = stage.window.wb().studio().midi_routing() == MidiRouting::Routed;
        if routed && stage.device().midi.open_ids() == [PORT] {
            return;
        }
    }
    panic!("the MIDI route never settled");
}

#[test]
fn two_sounding_tracks_show_their_own_left_and_right_peaks_at_both_scales() {
    let Pair {
        mut stage,
        left,
        right,
        ..
    } = pair("meters-lr");
    stage.play();
    stage.run(0.5);
    assert!(stage.status().playing);
    let [out_left, out_right] = stage.out;
    assert!(out_left > 0.01 && out_right > 0.01, "{:?}", stage.out);
    assert_eq!(
        stage.snapshot(),
        BTreeMap::from([(left, [out_left, 0.0]), (right, [0.0, out_right])])
    );
    let (a, b) = (stage.level(left).unwrap(), stage.level(right).unwrap());
    assert!(a[0] >= db(out_left) - 1.0e-3 && a[0] > -40.0, "{a:?}");
    assert!(b[1] >= db(out_right) - 1.0e-3 && b[1] > -40.0, "{b:?}");
    assert_eq!((a[1], b[0]), (FLOOR, FLOOR));
    for scale in [1.0, 2.0] {
        let shot = stage.shot(SIZE, scale);
        let (l, r) = (stage.bars(0, &shot, scale), stage.bars(1, &shot, scale));
        assert!(l[0].lit() && l[1] == Look::Well, "scale {scale}: {l:?}");
        assert!(r[0] == Look::Well && r[1].lit(), "scale {scale}: {r:?}");
    }
}

#[test]
fn muting_a_track_empties_its_bars_at_the_masters_fall_rate_and_leaves_the_other_alone() {
    let Pair {
        mut stage,
        left,
        right,
        ..
    } = pair("meters-mute");
    stage.play();
    stage.run(0.5);
    stage.act(|window| {
        let at = window.strip_point(0, "mute");
        window.click(at);
    });
    assert!(stage.window.wb().project().tracks()[0].mix.mute);
    stage.run(0.4);
    assert_eq!(stage.snapshot()[&left], [0.0, 0.0]);
    stage.draw();
    let (first_at, first) = (stage.t, stage.level(left).unwrap());
    stage.run(0.5);
    stage.draw();
    let (second_at, second) = (stage.t, stage.level(left).unwrap());
    assert!(first[0] > FLOOR + 13.0, "{first:?}");
    let fall = FALL_PER_SECOND * (second_at - first_at) as f32;
    assert!(
        (first[0] - second[0] - fall).abs() < 0.01,
        "{first:?} then {second:?}, expected a fall of {fall}"
    );
    assert_eq!((first[1], second[1]), (FLOOR, FLOOR));
    stage.sounds_on(right, 1);
    stage.run(4.0);
    stage.draw();
    assert_eq!(stage.level(left), Some([FLOOR, FLOOR]));
    stage.sounds_on(right, 1);
    for scale in [1.0, 2.0] {
        let shot = stage.shot(SIZE, scale);
        let (l, r) = (stage.bars(0, &shot, scale), stage.bars(1, &shot, scale));
        assert_eq!(l, [Look::Well, Look::Well], "scale {scale}");
        assert!(r[0] == Look::Well && r[1].lit(), "scale {scale}: {r:?}");
    }
}

#[test]
fn panning_a_track_moves_its_peaks_to_the_other_bar() {
    let Pair {
        mut stage,
        left,
        right,
        ..
    } = pair("meters-pan");
    stage.play();
    stage.run(0.5);
    stage.sounds_on(left, 0);
    stage.act(|window| {
        let pan = window.strip_point(0, "pan");
        window.drag(pan, purloom_gfx::Point::new(pan.x + 200.0, pan.y));
    });
    let pan = stage.window.wb().project().tracks()[0].mix.pan;
    assert!(pan > 0.9, "{pan}");
    stage.run(0.5);
    let reading = stage.snapshot()[&left];
    assert!(reading[1] > 5.0 * reading[0], "{reading:?}");
    stage.run(4.0);
    stage.draw();
    let level = stage.level(left).unwrap();
    assert!(level[1] > -40.0 && level[1] > level[0] + 20.0, "{level:?}");
    stage.sounds_on(right, 1);
    let shot = stage.shot(SIZE, 1.0);
    let moved = stage.bars(0, &shot, 1.0);
    assert!(moved[1].lit(), "{moved:?}");
}

#[test]
fn reordering_the_tracks_keeps_each_meter_with_its_own_track_and_a_new_plan_leaves_a_gap() {
    let Pair {
        mut stage,
        left,
        right,
        ..
    } = pair("meters-reorder");
    stage.play();
    stage.run(0.5);
    stage.sounds_on(left, 0);
    stage.sounds_on(right, 1);

    stage.act(|window| {
        window.edit(Command::MoveTrack {
            id: right,
            position: 0,
        });
    });
    assert_eq!(stage.order(), [right, left]);
    stage.draw();
    stage.sounds_on(right, 1);
    stage.sounds_on(left, 0);
    let shot = stage.shot(SIZE, 1.0);
    let (first, second) = (stage.bars(0, &shot, 1.0), stage.bars(1, &shot, 1.0));
    assert!(first[0] == Look::Well && first[1].lit(), "{first:?}");
    assert!(second[0].lit() && second[1] == Look::Well, "{second:?}");

    stage.act(|window| {
        window.edit(Command::Batch(vec![
            Command::MoveTrack {
                id: left,
                position: 0,
            },
            Command::AddTrack {
                name: "Spare".to_owned(),
            },
        ]));
    });
    assert_eq!(stage.order()[..2], [left, right]);
    stage.until_swapped();
    stage.draw();
    assert_eq!(stage.levels(), [None, None, None]);
    stage.until_adopted(3);
    stage.draw();
    let spare = stage.order()[2];
    assert_eq!(stage.level(spare), Some([FLOOR, FLOOR]));
    stage.sounds_on(left, 0);
    stage.sounds_on(right, 1);
}

#[test]
fn a_track_the_engine_does_not_know_yet_has_no_reading_until_its_plan_arrives() {
    let Pair {
        mut stage,
        left,
        right,
        ..
    } = pair("meters-new");
    stage.play();
    stage.run(0.5);
    let spare = stage.act(|window| window.add_track("Spare"));
    stage.draw();
    assert_eq!(stage.window.wb().mixer_strips().len(), 3);
    assert_eq!(stage.level(spare), None);
    stage.sounds_on(left, 0);
    stage.sounds_on(right, 1);
    stage.until_swapped();
    stage.draw();
    assert_eq!(stage.levels(), [None, None, None]);
    stage.until_adopted(3);
    stage.draw();
    assert_eq!(stage.level(spare), Some([FLOOR, FLOOR]));
    stage.sounds_on(left, 0);
    stage.sounds_on(right, 1);
}

#[test]
fn a_removed_track_leaves_no_meter_behind_and_undoing_it_brings_no_stale_levels_back() {
    let Pair {
        mut stage,
        left,
        right,
        left_clip,
        left_device,
    } = pair_with("meters-remove", true);
    stage.play();
    stage.run(0.5);
    stage.sounds_on(left, 0);
    stage.act(|window| {
        window.edit(Command::Batch(vec![
            Command::RemoveNoteClip { id: left_clip },
            Command::RemoveDevice { id: left_device },
            Command::RemoveTrack { id: left },
        ]));
    });
    stage.draw();
    assert_eq!(stage.window.wb().mixer_strips().len(), 1);
    stage.sounds_on(right, 1);
    stage.until_swapped();
    stage.draw();
    assert_eq!(stage.levels(), [None]);
    stage.until_adopted(1);
    assert_eq!(stage.raw().keys().copied().collect::<Vec<_>>(), [right]);
    stage.draw();
    stage.sounds_on(right, 1);

    assert!(stage.act(|window| window.wb().undo()).changed);
    stage.draw();
    assert_eq!(stage.window.wb().mixer_strips().len(), 2);
    assert_eq!(stage.level(left), None);
    stage.sounds_on(right, 1);
    stage.until_swapped();
    stage.draw();
    assert_eq!(stage.levels(), [None, None]);
    stage.until_adopted(2);
    stage.draw();
    let restored = stage.raw()[&left];
    assert_eq!(stage.level(left), Some(fresh(restored)));
    stage.sounds_on(right, 1);
    stage.run(1.0);
    stage.sounds_on(left, 0);
    stage.sounds_on(right, 1);
}

#[test]
fn a_device_rebuild_clears_every_meter_and_the_new_stream_starts_with_the_right_owners() {
    let Pair {
        mut stage,
        left,
        right,
        ..
    } = pair_with("meters-rebuild", true);
    stage.play();
    stage.run(0.5);
    stage.sounds_on(left, 0);
    stage.lose_the_device();
    stage.draw();
    assert_eq!(stage.levels(), [None, None]);
    stage.reopen_the_device();
    stage.draw();
    assert_eq!(stage.levels(), [None, None]);
    stage.callback();
    stage.draw();
    let reading = stage.raw();
    assert_eq!(reading.len(), 2);
    for track in [left, right] {
        assert_eq!(
            stage.level(track),
            Some(fresh(reading[&track])),
            "{track:?}"
        );
    }
    stage.run(0.2);
    assert!(stage.status().playing, "the stream resumes the play intent");
    stage.run(1.0);
    stage.sounds_on(left, 0);
    stage.sounds_on(right, 1);
}

#[test]
fn a_stream_that_never_comes_back_leaves_every_strip_without_a_reading_and_the_window_asleep() {
    let Pair {
        mut stage, left, ..
    } = pair("meters-silent");
    stage.play();
    stage.run(0.5);
    stage.sounds_on(left, 0);
    stage.play();
    stage.run(5.0);
    assert!(!stage.status().playing);
    let device = stage.device();
    device.sim.fail_probe(Some(BackendError::DeviceMissing));
    device.sim.emit(BackendEvent::Lost);
    let deadline = Instant::now() + WATCHDOG;
    while stage.status().state != PlaybackState::Silent {
        stage.device().advance(playback_sim::SECOND);
        stage.pump();
        assert!(Instant::now() < deadline, "the stream never gave up");
        thread::yield_now();
    }
    stage.audio = stage.t;
    stage.run(10.0);
    assert_eq!(stage.levels(), [None, None]);
    let (drawn, turns) = (stage.frames.len(), stage.turns);
    stage.run(3.0);
    assert_eq!(stage.frames.len(), drawn, "a dead stream asked for frames");
    assert!(stage.turns - turns <= 4, "{} wake-ups", stage.turns - turns);
    assert_eq!(stage.levels(), [None, None]);
}

#[test]
fn switching_to_another_project_with_the_same_track_ids_shows_none_of_the_old_levels() {
    let Pair {
        mut stage,
        left,
        right,
        ..
    } = pair("meters-switch");
    stage.play();
    stage.run(0.5);
    stage.sounds_on(left, 0);
    stage.window.now = stage.t;
    let window = &mut stage.window;
    window.plain(Key::Space);
    window.key(Key::S, window_rig::primary());
    window.settle();
    window.create_project("Second");
    let (a, b) = (window.add_track("A"), window.add_track("B"));
    assert_eq!((a, b), (left, right), "the premise: the ids collide");
    window.frame(&[]);
    window.audio_ready();
    window.click_page(1);
    assert!(window.wb().mixer_open());
    stage.resync();
    stage.draw();
    assert_eq!(stage.levels(), [Some([FLOOR, FLOOR]); 2]);
    stage.run(0.5);
    assert_eq!(stage.levels(), [Some([FLOOR, FLOOR]); 2]);
}

#[test]
fn the_meters_stay_attributed_and_visible_in_the_compact_layouts_at_both_scales() {
    let Pair { mut stage, .. } = pair("meters-compact");
    stage.play();
    stage.run(0.5);
    for scale in [1.0, 2.0] {
        let shot = stage.shot(SMALL, scale);
        let (l, r) = (stage.bars(0, &shot, scale), stage.bars(1, &shot, scale));
        assert!(
            l[0].lit() && l[1] == Look::Well,
            "small, scale {scale}: {l:?}"
        );
        assert!(
            r[0] == Look::Well && r[1].lit(),
            "small, scale {scale}: {r:?}"
        );
    }
    stage.draw();
    stage.act(|window| {
        let at = window.strip_point(0, "name");
        window.click(at);
        window.click_detail_tab("Devices");
    });
    assert!(stage.window.wb().devices_open() && stage.window.wb().mixer_open());
    stage.run(0.3);
    for scale in [1.0, 2.0] {
        let shot = stage.shot(SIZE, scale);
        let page = stage.window.layout().page;
        assert!(page.height < 450.0, "{page:?}");
        let (l, r) = (stage.bars(0, &shot, scale), stage.bars(1, &shot, scale));
        assert!(
            l[0].lit() && l[1] == Look::Well,
            "docked, scale {scale}: {l:?}"
        );
        assert!(
            r[0] == Look::Well && r[1].lit(),
            "docked, scale {scale}: {r:?}"
        );
    }
}

#[test]
fn without_an_audio_device_every_strip_has_no_reading_and_nothing_is_scheduled() {
    let mut window = Window {
        content: Content::Workbench(Box::new(Workbench::blank(Services::headless()))),
        ui: Ui::new(TextSystem::bundled()),
        devices: Devices::default(),
        now: 0.0,
        temp: Temp::new("meters-headless"),
        scale: 1.0,
    };
    let start = window.temp.path().to_path_buf();
    window.wb().set_start_directory(start);
    window.frame(&[]);
    window.create_project("Quiet");
    let track = window.add_track("Only");
    window.add_synth(track);
    window.click_page(1);
    assert!(window.wb().mixer_open());
    assert!(window.wb().studio().audio().is_none());
    window.frame(&[]);
    assert_eq!(window.wb().mixer_strips()[0].level_db, None);
    for _ in 0..5 {
        window.now += 0.05;
        let polled = window.content.poll(window.now);
        assert_eq!(polled.wake_at, None);
    }
    window.settle();
    assert!(!window.content.wants_frame());
}

#[test]
fn a_stopped_but_armed_track_refreshes_its_meter_and_lets_it_fall_when_the_input_goes_quiet() {
    let (mut stage, keys) = keys("meters-armed");
    arm(&mut stage, keys);
    stage.run(1.0);
    assert!(!stage.window.content.wants_frame());
    let (drawn, turns) = (stage.frames.len(), stage.turns);
    stage.run(1.0);
    assert_eq!(stage.frames.len(), drawn, "an idle meter must not redraw");
    assert!(
        (25..=35).contains(&(stage.turns - turns)),
        "{} wake-ups in a second",
        stage.turns - turns
    );
    assert_eq!(stage.level(keys), Some([FLOOR, FLOOR]));

    let on = stage.t;
    stage.midi(NOTE_ON);
    stage.run(0.3);
    let first = stage
        .frames
        .iter()
        .copied()
        .find(|frame| *frame > on)
        .expect("a frame after the note");
    assert!(
        first - on <= 0.1,
        "the first frame came {} s later",
        first - on
    );
    assert!(!stage.status().playing);
    assert!(stage.out[0] > 0.0 && stage.out[1] > 0.0, "{:?}", stage.out);
    let sounding = stage.level(keys).unwrap();
    assert!(sounding[0] > -40.0 && sounding[1] > -40.0, "{sounding:?}");
    let shot = stage.shot(SIZE, 1.0);
    let bars = stage.bars(0, &shot, 1.0);
    assert!(bars[0].lit() && bars[1].lit(), "{bars:?}");

    stage.midi(NOTE_OFF);
    let mut waited = 0.0;
    while stage.snapshot()[&keys].iter().any(|peak| *peak > 1.0e-6) {
        stage.run(0.05);
        waited += 0.05;
        assert!(waited < 20.0, "the note never died away");
    }
    stage.draw();
    let (quiet_at, quiet) = (stage.t, stage.level(keys).unwrap());
    assert!(quiet[0] > FLOOR + 13.0, "{quiet:?}");
    stage.run(0.5);
    stage.draw();
    let (later_at, later) = (stage.t, stage.level(keys).unwrap());
    let fall = FALL_PER_SECOND * (later_at - quiet_at) as f32;
    assert!(
        (quiet[0] - later[0] - fall).abs() < 0.01,
        "{quiet:?} then {later:?}, expected a fall of {fall}"
    );

    let mut falling = 0.0;
    while stage.window.content.wants_frame() {
        stage.run(0.05);
        falling += 0.05;
        assert!(falling < 10.0, "the meter never came to rest");
    }
    let rest = stage.level(keys).unwrap();
    assert!(rest.iter().all(|level| *level <= FLOOR + 0.5), "{rest:?}");
    let (drawn, turns) = (stage.frames.len(), stage.turns);
    stage.run(1.0);
    assert_eq!(stage.frames.len(), drawn);
    assert!((25..=35).contains(&(stage.turns - turns)));
}

#[test]
fn off_the_mixer_page_a_stopped_armed_track_costs_the_window_no_extra_wake_ups_or_frames() {
    let (mut stage, keys) = keys("meters-arrange");
    arm(&mut stage, keys);
    assert!(stage.level(keys).is_some());
    stage.act(|window| window.click_page(0));
    assert!(!stage.window.wb().mixer_open());
    assert_eq!(stage.window.wb().mixer_strips()[0].level_db, None);
    stage.run(1.0);
    let (drawn, turns) = (stage.frames.len(), stage.turns);
    stage.midi(NOTE_ON);
    stage.run(3.0);
    assert!(stage.out[0] > 0.0, "{:?}", stage.out);
    assert_eq!(stage.frames.len(), drawn, "nothing asked for a frame");
    let woke = stage.turns - turns;
    assert!((2..=4).contains(&woke), "{woke} wake-ups");
    assert_eq!(stage.window.wb().mixer_strips()[0].level_db, None);
}

#[test]
fn an_expanded_dock_page_covers_the_mixer_so_no_meter_work_is_scheduled() {
    let (mut stage, keys) = keys("meters-covered");
    arm(&mut stage, keys);
    stage.act(|window| {
        let at = window.strip_point(0, "name");
        window.click(at);
        window.click_detail_tab("Devices");
        window.expand_dock();
    });
    assert!(stage.window.wb().mixer_open());
    stage.run(1.0);
    let (drawn, turns) = (stage.frames.len(), stage.turns);
    stage.midi(NOTE_ON);
    stage.run(3.0);
    assert_eq!(
        stage.frames.len(),
        drawn,
        "the covered Mixer asked for frames"
    );
    let woke = stage.turns - turns;
    assert!((2..=4).contains(&woke), "{woke} wake-ups");
}
