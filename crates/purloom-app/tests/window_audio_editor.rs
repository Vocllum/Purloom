mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::PathBuf;

use purloom_app::{AppAction, Dialog};
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_core::{Clip, ClipId, Command, EdgeFadeMode, EdgeFades, Tick};
use purloom_engine::EDGE_FADE_MS;
use purloom_gfx::{Point, Rect};
use purloom_ui::views::{audio_clip_layout, AudioLayout};
use purloom_ui::{Event, Key, Modifiers};
use window_rig::{note, path_in, primary, read_wav, shifted, Window};

const RATE: u32 = 48_000;
const AMPLITUDES: [f32; 4] = [0.8, 0.2, 0.6, 0.35];
const SECOND: i64 = 1_920;
const BAR: i64 = 3_840;

fn signal() -> Vec<f32> {
    let mut samples = Vec::new();
    for amplitude in AMPLITUDES {
        for index in 0..RATE {
            let square = if (index / 240) % 2 == 0 { 1.0 } else { -1.0 };
            samples.push(amplitude * square);
        }
    }
    samples
}

fn write_signal(window: &Window, name: &str) -> PathBuf {
    let bytes = encode_wav(&signal(), 1, RATE, OutputFormat::Pcm16, Dither::None).unwrap();
    let path = path_in(window, name);
    fs::write(&path, bytes).unwrap();
    path
}

fn signal_window(tag: &str) -> (Window, ClipId) {
    let mut window = Window::new(tag);
    window.create_project("Audio");
    let path = write_signal(&window, "signal.wav");
    window.frame(&[Event::FilesDropped(vec![path])]);
    window.settle();
    let clip = window.clip_ids()[0];
    (window, clip)
}

fn two_clip_window(tag: &str) -> (Window, ClipId, ClipId) {
    let mut window = Window::new(tag);
    window.create_project("Audio");
    let first = write_signal(&window, "first.wav");
    let second = write_signal(&window, "second.wav");
    window.frame(&[Event::FilesDropped(vec![first, second])]);
    window.settle();
    let ids = window.clip_ids();
    (window, ids[0], ids[1])
}

fn clip_of(window: &mut Window, id: ClipId) -> Clip {
    *window.wb().project().clips().get(&id).expect("a clip")
}

fn end_of(window: &mut Window, id: ClipId) -> i64 {
    window.wb().project().clip_end(id).expect("a clip end").0
}

fn open_editor(window: &mut Window, clip: ClipId) {
    let center = window.clip_center(clip);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(clip));
    assert!(window.wb().audio_open());
    assert!(window.wb().last_frame().unwrap().notes.is_none());
}

fn room(window: &mut Window) -> Rect {
    let layout = window.layout();
    if layout.dock.height > 0.0 {
        layout.dock
    } else {
        layout.page
    }
}

fn parts(window: &mut Window) -> AudioLayout {
    let layout = window.layout();
    let body = if layout.dock.height > 0.0 {
        Rect::new(
            layout.dock.x,
            layout.dock.y + 28.0,
            layout.dock.width,
            (layout.dock.height - 28.0).max(0.0),
        )
    } else {
        Rect::new(
            layout.page.x,
            layout.page.y + 52.0,
            layout.page.width,
            (layout.page.height - 52.0).max(0.0),
        )
    };
    audio_clip_layout(body)
}

fn wave_point(window: &mut Window, tick: i64) -> Point {
    let wave = parts(window).wave;
    let x = wave.x + window.wb().audio_viewport().tick_to_px(tick as f64);
    Point::new(x, wave.center().y)
}

fn inside(window: &mut Window, tick: i64, pixels: f32) -> Point {
    let at = wave_point(window, tick);
    Point::new(at.x + pixels, at.y)
}

fn move_to_tick(window: &mut Window, tick: i64) {
    let at = wave_point(window, tick);
    window.move_to(at);
}

fn click_with(window: &mut Window, at: Point, modifiers: Modifiers) {
    window.frame(&[Event::PointerMoved(at)]);
    window.frame(&[
        Event::PointerPressed { at, modifiers },
        Event::PointerReleased { at },
    ]);
    window.frame(&[Event::ModifiersChanged(Modifiers::default())]);
}

fn drag_ticks(window: &mut Window, edge: i64, inward: f32, target: i64) {
    let from = inside(window, edge, inward);
    let to = wave_point(window, target);
    window.drag(from, to);
}

fn facts(window: &mut Window) -> Vec<(String, String)> {
    window.wb().audio_facts().to_vec()
}

fn fact(window: &mut Window, label: &str) -> String {
    facts(window)
        .into_iter()
        .find(|(name, _)| name == label)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("no fact named {label}"))
}

fn frame_of(window: &mut Window, tick: i64) -> i64 {
    let native = window.wb().project().tempo_map().at_rate(RATE).unwrap();
    native.frame_at(Tick(tick))
}

fn exported(window: &mut Window) -> Vec<f32> {
    window.audio_ready();
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    window.plain(Key::Enter);
    read_wav(&path_in(window, "Audio/mixdown.wav"))
}

fn assert_export_is_the_arrangement(window: &mut Window) {
    let source = signal();
    let fade = (EDGE_FADE_MS / 1_000.0 * f64::from(RATE)).round() as usize;
    let mut clips: Vec<Clip> = window.wb().project().clips().values().copied().collect();
    clips.sort_by_key(|clip| clip.start);
    let mut expected = Vec::new();
    let mut inside = Vec::new();
    let mut core = Vec::new();
    for clip in &clips {
        let first = frame_of(window, clip.start.0) as usize;
        let frames = clip.source_frames as usize;
        let wanted = first + frames;
        if expected.len() < wanted {
            expected.resize(wanted, 0.0_f32);
            inside.resize(wanted, false);
            core.resize(wanted, false);
        }
        for index in 0..frames {
            expected[first + index] += source[clip.source_offset as usize + index];
            inside[first + index] = true;
            core[first + index] = index >= fade && index + fade < frames;
        }
    }
    let out = exported(window);
    assert!(
        out.len() >= 2 * expected.len(),
        "{} {}",
        out.len(),
        expected.len()
    );
    let loudest = (0..expected.len())
        .filter(|frame| core[*frame])
        .max_by(|a, b| expected[*a].abs().total_cmp(&expected[*b].abs()))
        .unwrap();
    let gain = out[2 * loudest] / expected[loudest];
    assert!((0.4..1.6).contains(&gain), "{gain}");
    for (frame, want) in expected.iter().enumerate() {
        let (left, right) = (out[2 * frame], out[2 * frame + 1]);
        assert!((left - right).abs() < 1.0e-6, "frame {frame}");
        if core[frame] {
            assert!(
                (left - gain * want).abs() < 2.0e-3,
                "frame {frame}: {left} vs {}",
                gain * want
            );
        } else if inside[frame] {
            assert!(
                left.abs() <= (gain * want).abs() + 2.0e-3,
                "frame {frame}: {left}"
            );
        } else {
            assert!(left.abs() < 1.0e-4, "frame {frame}: {left}");
        }
    }
    let tail = out[2 * expected.len()..].iter();
    assert!(tail.fold(0.0_f32, |peak, sample| peak.max(sample.abs())) < 1.0e-4);
}

fn saved(window: &mut Window) {
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
}

fn opened_from(first: &Window, tag: &str) -> Window {
    let folder = path_in(first, "Audio");
    let mut second = Window::new(tag);
    second.wb().set_start_directory(folder);
    second.key(Key::O, primary());
    assert_eq!(second.wb().dialog(), Dialog::Chooser);
    second.plain(Key::Enter);
    second.settle();
    assert!(second.wb().studio().is_open());
    second
}

#[test]
fn a_double_click_opens_the_audio_editor_for_that_clip_with_its_range_and_validity() {
    let (mut window, clip) = signal_window("open");
    let found = clip_of(&mut window, clip);
    assert_eq!(found.source_frames, i64::from(RATE) * 4);
    open_editor(&mut window, clip);
    assert!(window.layout().dock.height > 0.0);
    let wave = parts(&mut window).wave;
    assert!(wave.width > 200.0 && wave.height >= 70.0, "{wave:?}");
    let viewport = window.wb().audio_viewport();
    let end = end_of(&mut window, clip);
    let (left, right) = (
        viewport.tick_to_px(found.start.0 as f64),
        viewport.tick_to_px(end as f64),
    );
    assert!(left >= 0.0 && right < wave.width, "{left} {right}");
    assert_eq!(fact(&mut window, "Start"), "1.1.1");
    assert_eq!(fact(&mut window, "Length"), "4.00 s");
    assert_eq!(fact(&mut window, "Offset"), "0.00 s");
    assert_eq!(fact(&mut window, "Source"), "48 kHz mono");
    assert_eq!(fact(&mut window, "Asset"), "4.00 s");
    assert!(!window.wb().audio_missing());
    assert!(!window.wb().audio_can_split());
}

#[test]
fn dragging_the_right_handle_in_the_waveform_trims_the_clip_in_one_undo_step() {
    let (mut window, clip) = signal_window("trim-right");
    let before = clip_of(&mut window, clip);
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let steps = window.wb().history().undo_len();
    drag_ticks(&mut window, end, -2.0, end - 2 * SECOND);
    let after = clip_of(&mut window, clip);
    assert_eq!(after.start, before.start);
    assert_eq!(after.source_offset, before.source_offset);
    assert_eq!(after.source_frames, 2 * i64::from(RATE));
    assert_eq!(end_of(&mut window, clip), 2 * SECOND);
    assert_eq!(window.wb().history().undo_len(), steps + 1);
    assert!(!window.wb().editor().busy());
    assert!(!window.wb().audio_gesture());
    assert_eq!(fact(&mut window, "Length"), "2.00 s");
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip), before);
    assert!(window.wb().redo().changed);
    assert_eq!(clip_of(&mut window, clip), after);
    window.key(Key::Z, primary());
    assert_eq!(clip_of(&mut window, clip), before);
    assert_eq!(fact(&mut window, "Length"), "4.00 s");
}

#[test]
fn dragging_the_left_handle_moves_the_start_and_keeps_every_sample_where_it_was() {
    let (mut window, clip) = signal_window("trim-left");
    let before = clip_of(&mut window, clip);
    open_editor(&mut window, clip);
    let steps = window.wb().history().undo_len();
    drag_ticks(&mut window, before.start.0, 2.0, SECOND);
    let after = clip_of(&mut window, clip);
    assert_eq!(after.start, Tick(SECOND));
    assert_eq!(after.source_offset, i64::from(RATE));
    assert_eq!(after.source_frames, 3 * i64::from(RATE));
    let before_origin = frame_of(&mut window, before.start.0) - before.source_offset;
    let after_origin = frame_of(&mut window, after.start.0) - after.source_offset;
    assert_eq!(after_origin, before_origin);
    assert_eq!(window.wb().history().undo_len(), steps + 1);
    assert_eq!(fact(&mut window, "Offset"), "1.00 s");
    assert_eq!(fact(&mut window, "Length"), "3.00 s");
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip), before);
}

#[test]
fn trimmed_material_stays_in_the_asset_and_the_handles_pull_it_back() {
    let (mut window, clip) = signal_window("trim-back");
    let before = clip_of(&mut window, clip);
    let assets = window.wb().project().assets().clone();
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    drag_ticks(&mut window, end, -2.0, end - 2 * SECOND);
    drag_ticks(&mut window, before.start.0, 2.0, SECOND);
    let narrowed = clip_of(&mut window, clip);
    assert_eq!(narrowed.start, Tick(SECOND));
    assert_eq!(narrowed.source_frames, i64::from(RATE));
    assert_eq!(window.wb().project().assets(), &assets);
    let (lead, tail) = window.wb().audio_context_columns();
    assert!(lead > 100 && tail > 100, "{lead} {tail}");
    let kept = end_of(&mut window, clip);
    drag_ticks(&mut window, kept, -2.0, 4 * SECOND + 600);
    drag_ticks(&mut window, SECOND, 2.0, 0);
    assert_eq!(clip_of(&mut window, clip), before);
    assert_eq!(window.wb().project().assets(), &assets);
    assert_eq!(window.wb().history().undo_len(), 5);
    assert_eq!(window.wb().audio_context_columns(), (0, 0));
}

#[test]
fn shift_turns_the_snap_off_for_one_drag() {
    let (mut window, clip) = signal_window("trim-shift");
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let from = inside(&mut window, end, -2.0);
    let to = wave_point(&mut window, 5_037);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    window.drag_with(from, to, shift);
    window.frame(&[Event::ModifiersChanged(Modifiers::default())]);
    assert_eq!(end_of(&mut window, clip), 5_037);
    window.wb().undo();
    let from = inside(&mut window, end, -2.0);
    let to = wave_point(&mut window, 5_037);
    window.drag(from, to);
    let snapped = end_of(&mut window, clip);
    assert_ne!(snapped, 5_037);
    assert_eq!(snapped % 30, 0, "{snapped}");
}

#[test]
fn the_preview_follows_the_drag_and_nothing_is_written_until_the_release() {
    let (mut window, clip) = signal_window("preview");
    let before = clip_of(&mut window, clip);
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let steps = window.wb().history().undo_len();
    let from = inside(&mut window, end, -2.0);
    let to = wave_point(&mut window, end - SECOND);
    window.press_at(from);
    move_to_tick(&mut window, end - SECOND / 2);
    window.move_to(to);
    assert!(window.wb().audio_gesture());
    assert!(window.wb().editor().busy());
    window.frame(&[]);
    assert_eq!(window.wb().audio_preview_span(), Some((0, end - SECOND)));
    assert_eq!(clip_of(&mut window, clip), before);
    assert_eq!(window.wb().history().undo_len(), steps);
    window.release_at(to);
    assert_eq!(window.wb().audio_preview_span(), None);
    assert!(!window.wb().audio_gesture());
    assert_eq!(end_of(&mut window, clip), end - SECOND);
    assert_eq!(window.wb().history().undo_len(), steps + 1);
}

#[test]
fn a_clip_drag_in_the_arrangement_does_not_borrow_the_docks_preview() {
    let (mut window, clip) = signal_window("foreign-drag");
    open_editor(&mut window, clip);
    let center = window.clip_center(clip);
    let steps = window.wb().history().undo_len();
    window.press_at(center);
    window.move_to(Point::new(center.x + 20.0, center.y));
    window.move_to(Point::new(center.x + 90.0, center.y));
    window.frame(&[]);
    assert!(window.wb().editor().busy());
    assert!(!window.wb().audio_gesture());
    assert_eq!(window.wb().audio_preview_span(), None);
    window.plain(Key::Escape);
    window.release_at(center);
    assert_eq!(window.wb().history().undo_len(), steps);
    assert!(window.wb().audio_open());
}

#[test]
fn escape_cancels_the_trim_and_the_release_afterwards_commits_nothing() {
    let (mut window, clip) = signal_window("cancel-escape");
    let before = clip_of(&mut window, clip);
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let steps = window.wb().history().undo_len();
    let from = inside(&mut window, end, -2.0);
    let to = wave_point(&mut window, end - 2 * SECOND);
    window.press_at(from);
    move_to_tick(&mut window, end - SECOND);
    window.move_to(to);
    assert!(window.wb().editor().busy());
    window.plain(Key::Escape);
    assert!(!window.wb().editor().busy());
    window.frame(&[]);
    assert_eq!(window.wb().audio_preview_span(), None);
    window.release_at(to);
    assert_eq!(clip_of(&mut window, clip), before);
    assert_eq!(window.wb().history().undo_len(), steps);
    assert!(!window.wb().audio_gesture());
    drag_ticks(&mut window, end, -2.0, end - SECOND);
    assert_eq!(end_of(&mut window, clip), end - SECOND);
}

#[test]
fn switching_to_devices_or_closing_the_dock_cancels_a_trim_in_flight() {
    let (mut window, clip) = signal_window("cancel-switch");
    let before = clip_of(&mut window, clip);
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let steps = window.wb().history().undo_len();
    let from = inside(&mut window, end, -2.0);
    let to = wave_point(&mut window, end - 2 * SECOND);
    window.press_at(from);
    move_to_tick(&mut window, end - SECOND);
    window.move_to(to);
    assert!(window.wb().editor().busy());
    window.click_detail_tab("Devices");
    assert!(window.wb().devices_open());
    window.frame(&[]);
    assert!(!window.wb().editor().busy());
    assert!(!window.wb().audio_gesture());
    assert_eq!(clip_of(&mut window, clip), before);
    assert_eq!(window.wb().history().undo_len(), steps);
    window.release_at(to);
    assert_eq!(clip_of(&mut window, clip), before);
    window.click_detail_tab("Clip");
    window.frame(&[]);
    assert!(window.wb().audio_open());
    let from = inside(&mut window, end, -2.0);
    window.press_at(from);
    move_to_tick(&mut window, end - SECOND);
    move_to_tick(&mut window, end - 2 * SECOND);
    assert!(window.wb().editor().busy());
    let close = window.dock_close_point();
    window.click(close);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), None);
    assert!(!window.wb().editor().busy());
    assert!(!window.wb().audio_gesture());
    assert_eq!(clip_of(&mut window, clip), before);
    assert_eq!(window.wb().history().undo_len(), steps);
}

#[test]
fn shrinking_the_window_under_a_trim_cancels_it_and_a_tiny_window_draws_without_a_panic() {
    let (mut window, clip) = signal_window("shrink");
    let before = clip_of(&mut window, clip);
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let from = inside(&mut window, end, -2.0);
    window.press_at(from);
    move_to_tick(&mut window, end - SECOND);
    move_to_tick(&mut window, end - 2 * SECOND);
    assert!(window.wb().editor().busy());
    for size in [(1_280, 200), (320, 240), (64, 48)] {
        window.picture(size, 1.0);
    }
    assert!(!window.wb().editor().busy());
    assert!(!window.wb().audio_gesture());
    assert_eq!(clip_of(&mut window, clip), before);
    window.release_at(from);
    window.frame(&[]);
    assert_eq!(clip_of(&mut window, clip), before);
    assert!(window.wb().audio_open());
    drag_ticks(&mut window, end, -2.0, end - SECOND);
    assert_eq!(end_of(&mut window, clip), end - SECOND);
}

#[test]
fn a_click_in_the_waveform_sets_the_shared_play_start_and_the_split_button_cuts_there() {
    let (mut window, clip) = signal_window("split");
    let before = clip_of(&mut window, clip);
    open_editor(&mut window, clip);
    assert!(!window.wb().audio_can_split());
    let at = wave_point(&mut window, 3_000);
    window.click(at);
    assert_eq!(window.wb().editor().play_start(), Tick(3_000));
    assert!(window.wb().audio_can_split());
    let steps = window.wb().history().undo_len();
    let split = parts(&mut window).split.center();
    window.click(split);
    let clips = window.clip_ids();
    assert_eq!(clips.len(), 2);
    let first = clip_of(&mut window, clip);
    let second = clip_of(&mut window, *clips.iter().find(|id| **id != clip).unwrap());
    assert_eq!(first.start, before.start);
    assert_eq!(first.source_offset, before.source_offset);
    assert_eq!(first.source_frames, 3_000 * 25);
    assert_eq!(second.start, Tick(3_000));
    assert_eq!(
        second.source_offset,
        first.source_offset + first.source_frames
    );
    assert_eq!(
        first.source_frames + second.source_frames,
        before.source_frames
    );
    assert_eq!(second.asset, before.asset);
    assert_eq!(second.track, before.track);
    assert_eq!(window.wb().history().undo_len(), steps + 1);
    assert!(!window.wb().audio_can_split());
    assert!(window.wb().undo().changed);
    assert_eq!(window.clip_ids(), vec![clip]);
    assert_eq!(clip_of(&mut window, clip), before);
    assert!(window.wb().redo().changed);
    assert_eq!(window.clip_ids().len(), 2);
}

#[test]
fn the_split_button_is_available_exactly_where_the_editor_can_split() {
    let (mut window, clip) = signal_window("split-sweep");
    open_editor(&mut window, clip);
    let end = end_of(&mut window, clip);
    let mut ticks: Vec<i64> = (0..end + 400).step_by(331).collect();
    ticks.extend([0, 1, 2, end - 2, end - 1, end, end + 1]);
    for tick in ticks {
        window.wb().set_play_start(tick as f64);
        window.frame(&[]);
        let offered = window.wb().audio_can_split();
        let editor = window.wb().studio().can(AppAction::SplitAtPlayStart);
        assert_eq!(offered, editor, "play start {tick}");
        assert_eq!(offered, tick > 0 && tick < end, "play start {tick}");
    }
}

#[test]
fn control_e_in_the_dock_cuts_only_the_dock_clip_while_the_arrangement_keeps_its_batch_split() {
    let (mut window, first, second) = two_clip_window("split-dock-only");
    open_editor(&mut window, first);
    let other = window.clip_center(second);
    click_with(&mut window, other, primary());
    let picked = window.wb().editor().selection().clips.clone();
    assert!(
        picked.contains(&first) && picked.contains(&second),
        "{picked:?}"
    );
    let first_before = clip_of(&mut window, first);
    let second_before = clip_of(&mut window, second);
    let at = wave_point(&mut window, 3_000);
    window.click(at);
    assert_eq!(window.wb().editor().play_start(), Tick(3_000));
    assert_eq!(window.wb().detail(), Some(first));
    let steps = window.wb().history().undo_len();
    window.key(Key::E, primary());
    assert_eq!(window.clip_ids().len(), 3);
    assert_eq!(clip_of(&mut window, second), second_before);
    assert_eq!(clip_of(&mut window, first).source_frames, 3_000 * 25);
    assert_eq!(window.wb().history().undo_len(), steps + 1);
    assert_eq!(window.wb().editor().play_start(), Tick(3_000));
    assert!(window.wb().undo().changed);
    assert_eq!(window.clip_ids().len(), 2);
    assert_eq!(clip_of(&mut window, first), first_before);

    let other = window.clip_center(second);
    click_with(&mut window, other, primary());
    let picked = window.wb().editor().selection().clips.clone();
    assert!(
        picked.contains(&first) && picked.contains(&second),
        "{picked:?}"
    );
    let empty = Point::new(other.x + 400.0, other.y);
    click_with(&mut window, empty, primary());
    let picked = window.wb().editor().selection().clips.clone();
    assert!(
        picked.contains(&first) && picked.contains(&second),
        "{picked:?}"
    );
    assert_eq!(window.wb().editor().play_start(), Tick(3_000));
    let steps = window.wb().history().undo_len();
    window.key(Key::E, primary());
    assert_eq!(window.clip_ids().len(), 4);
    assert_eq!(window.wb().history().undo_len(), steps + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(window.clip_ids().len(), 2);
}

#[test]
fn a_split_the_dock_cannot_make_is_refused_without_a_history_step() {
    let (mut window, clip) = signal_window("split-refused");
    open_editor(&mut window, clip);
    let steps = window.wb().history().undo_len();
    let at = wave_point(&mut window, 3_000);
    window.click(at);
    window.wb().set_play_start(0.0);
    window.frame(&[]);
    assert!(!window.wb().audio_can_split());
    let split = parts(&mut window).split.center();
    window.click(split);
    window.key(Key::E, primary());
    assert_eq!(window.clip_ids().len(), 1);
    assert_eq!(window.wb().history().undo_len(), steps);
}

#[test]
fn a_split_key_during_a_trim_is_refused_and_the_trim_still_completes() {
    let (mut window, clip) = signal_window("split-busy");
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let at = wave_point(&mut window, 3_000);
    window.click(at);
    assert!(window.wb().audio_can_split());
    let steps = window.wb().history().undo_len();
    let from = inside(&mut window, end, -2.0);
    window.press_at(from);
    move_to_tick(&mut window, end - SECOND / 2);
    move_to_tick(&mut window, end - SECOND);
    window.key(Key::E, primary());
    assert_eq!(window.clip_ids(), vec![clip]);
    assert!(window.wb().audio_gesture());
    assert!(window.wb().editor().busy());
    let note = window.wb().status_message().unwrap_or_default();
    assert!(note.contains("finish the drag"), "{note:?}");
    let to = wave_point(&mut window, end - SECOND);
    window.release_at(to);
    assert_eq!(window.clip_ids(), vec![clip]);
    assert_eq!(end_of(&mut window, clip), end - SECOND);
    assert_eq!(window.wb().history().undo_len(), steps + 1);
}

#[test]
fn a_dock_trim_that_makes_clips_overlap_shows_the_arrangements_hint_and_undoes_in_one_step() {
    let (mut window, clip) = signal_window("overlap");
    open_editor(&mut window, clip);
    let at = wave_point(&mut window, SECOND);
    window.click(at);
    let split = parts(&mut window).split.center();
    window.click(split);
    assert_eq!(window.clip_ids().len(), 2);
    let end = end_of(&mut window, clip);
    assert_eq!(end, SECOND);
    let steps = window.wb().history().undo_len();
    drag_ticks(&mut window, end, -2.0, end + SECOND);
    assert_eq!(end_of(&mut window, clip), end + SECOND);
    let note = window.wb().status_message().unwrap_or_default();
    assert!(note.contains("overlap"), "{note:?}");
    assert_eq!(window.wb().history().undo_len(), steps + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(end_of(&mut window, clip), end);
    assert_eq!(window.clip_ids().len(), 2);
}

#[test]
fn trimming_and_splitting_work_inside_the_expanded_dock_and_each_takes_one_undo_step() {
    let (mut window, clip) = signal_window("expanded");
    let before = clip_of(&mut window, clip);
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    window.expand_dock();
    assert_eq!(window.layout().dock.height, 0.0);
    assert!(window.layout().page.height > 300.0);
    let steps = window.wb().history().undo_len();
    let from = inside(&mut window, end, -2.0);
    let to = wave_point(&mut window, end - 2 * SECOND);
    window.press_at(from);
    move_to_tick(&mut window, end - SECOND);
    window.move_to(to);
    for _ in 0..3 {
        window.frame(&[]);
        assert!(window.wb().audio_gesture());
        assert!(window.wb().editor().busy());
    }
    assert_eq!(
        window.wb().audio_preview_span(),
        Some((0, end - 2 * SECOND))
    );
    window.release_at(to);
    assert_eq!(end_of(&mut window, clip), end - 2 * SECOND);
    assert_eq!(window.wb().history().undo_len(), steps + 1);
    let at = wave_point(&mut window, SECOND);
    window.click(at);
    window.key(Key::E, primary());
    assert_eq!(window.clip_ids().len(), 2);
    assert_eq!(window.wb().history().undo_len(), steps + 2);
    assert!(window.wb().undo().changed);
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip), before);
    assert_eq!(window.clip_ids(), vec![clip]);
    window.expand_dock();
    assert!(window.layout().dock.height > 0.0);
    assert!(window.wb().audio_open());
}

#[test]
fn the_zoom_fit_and_wheel_controls_move_the_axis_without_touching_the_project() {
    let (mut window, clip) = signal_window("zoom");
    open_editor(&mut window, clip);
    let steps = window.wb().history().undo_len();
    let fitted = window.wb().audio_viewport();
    let zoom_in = parts(&mut window).zoom_in.center();
    window.click(zoom_in);
    let closer = window.wb().audio_viewport();
    assert!(closer.scale > fitted.scale * 1.19, "{closer:?} {fitted:?}");
    let zoom_out = parts(&mut window).zoom_out.center();
    window.click(zoom_out);
    window.click(zoom_out);
    let wider = window.wb().audio_viewport();
    assert!(wider.scale < closer.scale);
    let fit = parts(&mut window).fit.center();
    window.click(fit);
    window.frame(&[]);
    assert_eq!(window.wb().audio_viewport(), fitted);
    let wave = parts(&mut window).wave;
    let keys = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    window.frame(&[Event::PointerMoved(wave.center())]);
    window.frame(&[Event::Wheel {
        at: wave.center(),
        dx: 0.0,
        dy: 2.0,
        modifiers: keys,
    }]);
    window.frame(&[Event::ModifiersChanged(Modifiers::default())]);
    let wheeled = window.wb().audio_viewport();
    assert!(wheeled.scale > fitted.scale, "{wheeled:?}");
    window.click(fit);
    window.click(zoom_in);
    window.click(zoom_in);
    window.click(zoom_in);
    let before = window.wb().audio_viewport();
    window.frame(&[Event::PointerMoved(wave.center())]);
    window.frame(&[Event::Wheel {
        at: wave.center(),
        dx: 0.0,
        dy: -3.0,
        modifiers: Modifiers::default(),
    }]);
    let after = window.wb().audio_viewport();
    assert!(after.left > before.left, "{after:?} {before:?}");
    assert_eq!(after.scale, before.scale);
    assert_eq!(window.wb().history().undo_len(), steps);
}

#[test]
fn zoomed_in_the_grid_is_finer_and_the_handle_lands_between_the_coarse_steps() {
    let (mut window, clip) = signal_window("zoom-trim");
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let fitted = window.wb().audio_viewport();
    let anchor = wave_point(&mut window, end);
    let keys = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    window.frame(&[Event::PointerMoved(anchor)]);
    window.frame(&[Event::Wheel {
        at: anchor,
        dx: 0.0,
        dy: 8.0,
        modifiers: keys,
    }]);
    window.frame(&[Event::ModifiersChanged(Modifiers::default())]);
    let zoomed = window.wb().audio_viewport();
    assert!(zoomed.scale > 4.0 * fitted.scale, "{zoomed:?} {fitted:?}");
    let wave = parts(&mut window).wave;
    let right = wave_point(&mut window, end).x - wave.x;
    assert!(
        right > 0.0 && right < wave.width,
        "the end stays under the pointer: {right}"
    );
    let target = end - 53;
    drag_ticks(&mut window, end, -2.0, target);
    let trimmed = end_of(&mut window, clip);
    assert!((trimmed - target).abs() <= 30, "{trimmed} vs {target}");
    assert_ne!(trimmed % 480, 0, "{trimmed}");
    assert_ne!(trimmed, end);
}

#[test]
fn what_the_dock_trims_is_what_the_export_plays() {
    let (mut window, clip) = signal_window("export");
    let before = clip_of(&mut window, clip);
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    drag_ticks(&mut window, end, -2.0, end - SECOND);
    drag_ticks(&mut window, before.start.0, 2.0, SECOND);
    let trimmed = clip_of(&mut window, clip);
    assert_eq!(trimmed.start, Tick(SECOND));
    assert_eq!(trimmed.source_offset, i64::from(RATE));
    assert_eq!(trimmed.source_frames, 2 * i64::from(RATE));
    assert_export_is_the_arrangement(&mut window);
    let out = read_wav(&path_in(&window, "Audio/mixdown.wav"));
    let loud = |from: usize, to: usize| {
        out[2 * from..2 * to]
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    };
    let second = RATE as usize;
    assert!(loud(0, second) < 1.0e-4);
    let (b, c) = (
        loud(second + 100, 2 * second - 100),
        loud(2 * second + 100, 3 * second - 100),
    );
    assert!(
        b > 0.0 && (c / b - AMPLITUDES[2] / AMPLITUDES[1]).abs() < 0.02,
        "{b} {c}"
    );
    assert!(out.len() < 2 * 4 * second);
}

#[test]
fn a_split_from_the_dock_is_inaudible_and_the_export_matches_the_unsplit_project_sample_for_sample()
{
    assert_inaudible_dock_split("export-split", EdgeFades::LEGACY);
}

#[test]
fn a_dock_split_with_two_millisecond_on_demand_fades_exports_the_same_samples() {
    assert_inaudible_dock_split(
        "export-split-on-demand",
        EdgeFades {
            length_us: 2_000,
            mode: EdgeFadeMode::OnDemand,
        },
    );
}

fn export_start(window: &mut Window, clip: ClipId) -> (f32, f32, f32) {
    let start = clip_of(window, clip).start.0;
    let first = frame_of(window, start) as usize;
    let out = exported(window);
    let gain = out[2 * (first + 1_000)] / AMPLITUDES[0];
    assert!((0.4..1.6).contains(&gain), "{gain}");
    (out[2 * first], out[2 * (first + 150)], gain)
}

#[test]
fn a_new_project_fades_a_clip_start_over_two_milliseconds_and_the_legacy_rule_over_four() {
    let (mut window, clip) = signal_window("new-default-fade-length");
    let (first, near, gain) = export_start(&mut window, clip);
    assert!(first.abs() < 1.0e-6, "{first}");
    let full = gain * AMPLITUDES[0];
    assert!((near - full).abs() < 2.0e-3, "{near} vs {full}");

    window.edit(Command::SetEdgeFades(EdgeFades::LEGACY));
    let (first, near, gain) = export_start(&mut window, clip);
    assert!(first.abs() < 1.0e-6, "{first}");
    let full = gain * AMPLITUDES[0];
    assert!(
        near > 0.6 * full && near < 0.9 * full,
        "{near} is not inside a 4 ms ramp of {full}"
    );
}

fn assert_inaudible_dock_split(tag: &str, fades: EdgeFades) {
    let (mut window, clip) = signal_window(tag);
    if window.wb().project().edge_fades() != fades {
        window.edit(Command::SetEdgeFades(fades));
    }
    let before = clip_of(&mut window, clip);
    let whole = exported(&mut window);
    let seam = 2 * frame_of(&mut window, 2 * SECOND + 480) as usize;
    assert!(whole[seam - 16..seam + 16]
        .iter()
        .all(|sample| sample.abs() > 0.3));
    open_editor(&mut window, clip);
    let at = wave_point(&mut window, 2 * SECOND + 480);
    window.click(at);
    let split = parts(&mut window).split.center();
    window.click(split);
    let ids = window.clip_ids();
    assert_eq!(ids.len(), 2);
    let second_id = *ids.iter().find(|id| **id != clip).unwrap();
    let (first, second) = (clip_of(&mut window, clip), clip_of(&mut window, second_id));
    assert_eq!(second.asset, first.asset);
    assert_eq!(second.track, first.track);
    assert_eq!(
        second.source_offset,
        first.source_offset + first.source_frames
    );
    assert_eq!(
        first.source_frames + second.source_frames,
        before.source_frames
    );
    assert_eq!(Tick(end_of(&mut window, clip)), second.start);
    assert_eq!(second.start, Tick(2 * SECOND + 480));
    let heard = exported(&mut window);
    assert_eq!(heard.len(), whole.len());
    let first_difference = whole
        .iter()
        .zip(&heard)
        .position(|(left, right)| left.to_bits() != right.to_bits());
    assert_eq!(
        first_difference.map(|index| (index / 2, whole[index], heard[index])),
        None
    );
}

#[test]
fn a_trim_and_a_split_survive_save_and_reopen_and_the_reopened_clip_edits_again() {
    let (mut window, clip) = signal_window("reopen");
    let before = clip_of(&mut window, clip);
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    drag_ticks(&mut window, end, -2.0, end - SECOND);
    let at = wave_point(&mut window, 2 * SECOND);
    window.click(at);
    let split = parts(&mut window).split.center();
    window.click(split);
    let mut expected: Vec<Clip> = window.wb().project().clips().values().copied().collect();
    expected.sort_by_key(|clip| clip.start);
    assert_eq!(expected.len(), 2);
    saved(&mut window);
    let mut second = opened_from(&window, "reopen-second");
    let mut found: Vec<Clip> = second.wb().project().clips().values().copied().collect();
    found.sort_by_key(|clip| clip.start);
    assert_eq!(found, expected);
    assert_eq!(second.wb().history().undo_len(), 0);
    let ids = second.clip_ids();
    open_editor(&mut second, ids[0]);
    assert_eq!(fact(&mut second, "Length"), "2.00 s");
    let kept = clip_of(&mut second, ids[0]);
    assert_eq!(kept.start, before.start);
    let stop = end_of(&mut second, ids[0]);
    drag_ticks(&mut second, stop, -2.0, stop - SECOND);
    assert_eq!(end_of(&mut second, ids[0]), stop - SECOND);
    assert_eq!(second.wb().history().undo_len(), 1);
    assert!(second.wb().undo().changed);
    assert_eq!(clip_of(&mut second, ids[0]), kept);
}

#[test]
fn the_audio_and_note_docks_do_not_disturb_each_other_or_each_others_clips() {
    let (mut window, audio) = signal_window("both");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let notes = vec![note(0, 480, 60), note(960, 480, 64)];
    let phrase = window.add_phrase(track, 0, 2 * BAR, notes);
    window.frame(&[]);
    let audio_before = clip_of(&mut window, audio);
    let end = end_of(&mut window, audio);
    open_editor(&mut window, audio);
    drag_ticks(&mut window, end, -2.0, end - SECOND);
    let trimmed = clip_of(&mut window, audio);
    let viewport = window.wb().audio_viewport();
    let center = window.clip_center(phrase);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(phrase));
    assert!(!window.wb().audio_open());
    assert!(window.wb().last_frame().unwrap().notes.is_some());
    assert!(window.wb().audio_facts().is_empty());
    let made = window.notes_point(3_000, 62);
    window.double_click(made);
    let notes_of = |window: &mut Window| {
        window
            .wb()
            .project()
            .note_clip(phrase)
            .unwrap()
            .notes()
            .len()
    };
    assert_eq!(notes_of(&mut window), 3);
    assert_eq!(clip_of(&mut window, audio), trimmed);
    window.plain(Key::Delete);
    assert_eq!(notes_of(&mut window), 2);
    assert_eq!(window.clip_ids(), vec![audio]);
    assert_eq!(clip_of(&mut window, audio), trimmed);
    let center = window.clip_center(audio);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(audio));
    assert!(window.wb().audio_open());
    assert!(window.wb().last_frame().unwrap().notes.is_none());
    assert_eq!(window.wb().audio_viewport(), viewport);
    let end = end_of(&mut window, audio);
    drag_ticks(&mut window, end, -2.0, end - SECOND);
    assert_ne!(clip_of(&mut window, audio), trimmed);
    assert_eq!(notes_of(&mut window), 2);
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, audio), trimmed);
    assert_eq!(notes_of(&mut window), 2);
    assert!(window.wb().undo().changed);
    assert_eq!(notes_of(&mut window), 3);
    assert_eq!(clip_of(&mut window, audio), trimmed);
    assert!(window.wb().undo().changed);
    assert_eq!(notes_of(&mut window), 2);
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, audio), audio_before);
}

#[test]
fn a_clip_that_goes_away_closes_its_editor_and_undo_does_not_reopen_it() {
    let (mut window, clip) = signal_window("vanish");
    open_editor(&mut window, clip);
    let center = window.clip_center(clip);
    window.click(center);
    window.plain(Key::Delete);
    window.frame(&[]);
    assert!(window.clip_ids().is_empty());
    assert_eq!(window.wb().detail(), None);
    assert!(!window.wb().audio_open());
    assert!(window.wb().undo().changed);
    window.frame(&[]);
    assert_eq!(window.clip_ids(), vec![clip]);
    assert_eq!(window.wb().detail(), None);

    open_editor(&mut window, clip);
    window.key(Key::Z, primary());
    window.frame(&[]);
    assert!(window.clip_ids().is_empty());
    assert_eq!(window.wb().detail(), None);
    assert!(window.wb().audio_facts().is_empty());
    window.key(Key::Z, shifted());
    window.frame(&[]);
    assert_eq!(window.clip_ids().len(), 1);
}

#[test]
fn another_project_replaces_the_editor_state_and_the_old_clip_is_not_edited() {
    let (mut window, clip) = signal_window("switch");
    let end = end_of(&mut window, clip);
    open_editor(&mut window, clip);
    let zoom_in = parts(&mut window).zoom_in.center();
    window.click(zoom_in);
    window.key(Key::S, primary());
    window.settle();
    let from = inside(&mut window, end, -2.0);
    window.press_at(from);
    move_to_tick(&mut window, end - SECOND);
    move_to_tick(&mut window, end - 2 * SECOND);
    assert!(window.wb().audio_gesture());
    window.plain(Key::Escape);
    window.release_at(from);
    window.create_project("Second");
    assert_eq!(window.wb().detail(), None);
    assert!(!window.wb().audio_open());
    assert!(!window.wb().audio_gesture());
    assert!(window.wb().project().clips().is_empty());
    assert_eq!(window.wb().audio_viewport().scale, 0.1);
    assert!(window.wb().audio_facts().is_empty());
}

#[test]
fn a_missing_file_is_shown_as_invalid_and_the_clip_can_still_be_trimmed() {
    let (mut window, clip) = signal_window("missing");
    saved(&mut window);
    let rel = window
        .wb()
        .project()
        .assets()
        .values()
        .next()
        .unwrap()
        .rel_path
        .clone();
    let file = path_in(&window, "Audio").join(&rel);
    assert!(file.is_file(), "{file:?}");
    fs::remove_file(&file).unwrap();
    let mut second = opened_from(&window, "missing-second");
    let before = clip_of(&mut second, clip);
    let end = end_of(&mut second, clip);
    open_editor(&mut second, clip);
    assert!(second.wb().audio_missing());
    assert_eq!(fact(&mut second, "Asset"), "missing");
    drag_ticks(&mut second, end, -2.0, end - SECOND);
    assert_eq!(end_of(&mut second, clip), end - SECOND);
    assert!(second.wb().undo().changed);
    assert_eq!(clip_of(&mut second, clip), before);
}

struct Rng(u64);

impl Rng {
    fn word(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.word() % bound as u64) as usize
    }

    fn unit(&mut self) -> f32 {
        (self.word() % 10_000) as f32 / 10_000.0
    }
}

#[test]
fn random_input_in_the_dock_never_panics_and_every_step_unwinds_to_the_first_clip() {
    let mut edits = 0;
    for seed in [0x5EED_u64, 0xA11CE, 0xB0B] {
        let (mut window, clip) = signal_window("sweep");
        let before = clip_of(&mut window, clip);
        let base = window.wb().history().undo_len();
        open_editor(&mut window, clip);
        let mut rng = Rng(seed);
        let sizes = [(1_280, 720), (1_280, 200), (320, 240), (64, 48), (900, 500)];
        for _ in 0..220 {
            let room = room(&mut window);
            let at = Point::new(
                room.x + rng.unit() * room.width,
                room.y + rng.unit() * room.height,
            );
            match rng.below(16) {
                0 | 1 => window.press_at(at),
                2 | 3 => window.move_to(at),
                4 => window.release_at(at),
                5 => window.plain(Key::Escape),
                6 => window.key(Key::E, primary()),
                7 => {
                    if window.wb().history().undo_len() > base {
                        window.key(Key::Z, primary());
                    }
                }
                8 => window.key(Key::Z, shifted()),
                9 => {
                    let modifiers = match rng.below(3) {
                        0 => Modifiers::default(),
                        1 => Modifiers {
                            shift: true,
                            ..Modifiers::default()
                        },
                        _ => Modifiers {
                            control: true,
                            alt: true,
                            ..Modifiers::default()
                        },
                    };
                    window.frame(&[
                        Event::PointerMoved(at),
                        Event::Wheel {
                            at,
                            dx: rng.unit() * 4.0 - 2.0,
                            dy: rng.unit() * 6.0 - 3.0,
                            modifiers,
                        },
                    ]);
                    window.frame(&[Event::ModifiersChanged(Modifiers::default())]);
                }
                10 => window.click(at),
                11 => window.expand_dock(),
                12 => {
                    window.picture(sizes[rng.below(sizes.len())], 1.0);
                }
                13 | 14 => {
                    let end = end_of(&mut window, clip);
                    let grab = inside(&mut window, end, rng.unit() * 8.0 - 4.0);
                    window.press_at(grab);
                }
                _ => window.frame(&[]),
            }
        }
        window.release_at(Point::new(10.0, 10.0));
        window.plain(Key::Escape);
        window.frame(&[]);
        assert!(!window.wb().editor().busy(), "seed {seed:#x}");
        edits += window.wb().history().undo_len() - base;
        while window.wb().history().undo_len() > base {
            assert!(window.wb().undo().changed, "seed {seed:#x}");
        }
        assert_eq!(window.clip_ids(), vec![clip], "seed {seed:#x}");
        assert_eq!(clip_of(&mut window, clip), before, "seed {seed:#x}");
    }
    assert!(edits >= 3, "the sweep only made {edits} edits");
}
