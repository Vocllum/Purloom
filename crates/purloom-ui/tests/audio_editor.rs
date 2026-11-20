mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Color, Command, Point, Rect, Scene};
use purloom_ui::theme::{
    DIMMED_ALPHA, GHOST_BORDER_ALPHA, PLAY_START_MARK, SURFACE_PANEL, TEXT_PRIMARY, TRACK_DRUMS,
    WAVE_MIX,
};
use purloom_ui::timeline::{MeterEntry, Viewport};
use purloom_ui::views::{
    audio_layout, AudioAction, AudioLayout, AudioState, AudioView, ClipEdge, DragPhase, WaveLook,
};
use purloom_ui::{Event, Modifiers};

const AREA: Rect = Rect::new(0.0, 0.0, 900.0, 300.0);
const SCALE: f64 = 0.1;
const COLUMNS: usize = 400;

fn columns(first: i32, count: usize) -> WaveLook {
    WaveLook::Columns {
        first,
        values: vec![Some((-0.5, 0.5)); count],
    }
}

struct Editor {
    rig: Rig,
    state: AudioState,
    area: Rect,
    wave: WaveLook,
    lead: WaveLook,
    tail: WaveLook,
    facts: Vec<(String, String)>,
    meters: Vec<MeterEntry>,
    clip: (i64, i64),
    preview: Option<(i64, i64)>,
    guide: Option<i64>,
    viewport: Viewport,
    content: f64,
    can_split: bool,
    missing: bool,
    play_start: i64,
    playhead: Option<i64>,
}

impl Editor {
    fn new() -> Self {
        let mut editor = Self {
            rig: Rig::sized((900, 300)),
            state: AudioState::default(),
            area: AREA,
            wave: columns(100, COLUMNS),
            lead: columns(40, 60),
            tail: columns(500, 60),
            facts: vec![("Start".to_owned(), "1.2.1".to_owned())],
            meters: vec![MeterEntry {
                start: 0,
                beats_per_bar: 4,
                beat_ticks: 960,
            }],
            clip: (1_000, 5_000),
            preview: None,
            guide: None,
            viewport: Viewport {
                left: 0.0,
                scale: SCALE,
            },
            content: 20_000.0,
            can_split: true,
            missing: false,
            play_start: 2_000,
            playhead: None,
        };
        editor.draw(&[]);
        editor
    }

    fn layout(&self) -> AudioLayout {
        audio_layout(self.area)
    }

    fn render(&mut self, events: &[Event]) -> (Vec<AudioAction>, Scene) {
        let Self {
            rig,
            state,
            area,
            wave,
            lead,
            tail,
            facts,
            meters,
            clip,
            preview,
            guide,
            viewport,
            content,
            can_split,
            missing,
            play_start,
            playhead,
        } = self;
        let view = AudioView {
            facts,
            wave,
            lead,
            tail,
            missing: *missing,
            clip: *clip,
            preview: *preview,
            guide: *guide,
            viewport: *viewport,
            content_ticks: *content,
            meters,
            grid_step: 240,
            play_start: *play_start,
            playhead: *playhead,
            color: TRACK_DRUMS,
            can_split: *can_split,
        };
        let area = *area;
        rig.frame(events, |ui| ui.audio_editor(area, &view, state))
    }

    fn draw(&mut self, events: &[Event]) -> Vec<AudioAction> {
        self.render(events).0
    }

    fn x(&self, tick: f64) -> f32 {
        self.layout().wave.x + (tick * SCALE) as f32
    }

    fn mid(&self) -> f32 {
        self.layout().wave.center().y
    }

    fn press(&mut self, point: Point) -> Vec<AudioAction> {
        self.draw(&[Event::PointerMoved(point)]);
        let modifiers = Modifiers::default();
        self.draw(&[Event::PointerPressed {
            at: point,
            modifiers,
        }])
    }

    fn release(&mut self, point: Point) -> Vec<AudioAction> {
        self.draw(&[Event::PointerReleased { at: point }])
    }

    fn tap(&mut self, point: Point) -> Vec<AudioAction> {
        let mut all = self.press(point);
        all.extend(self.release(point));
        all.extend(self.draw(&[]));
        all
    }

    fn drag(&mut self, from: Point, to: Point) -> Vec<AudioAction> {
        let mut all = self.press(from);
        let mid = at((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        all.extend(self.draw(&[Event::PointerMoved(mid)]));
        all.extend(self.draw(&[Event::PointerMoved(to)]));
        all.extend(self.release(to));
        all.extend(self.draw(&[]));
        all
    }
}

fn trims(actions: &[AudioAction]) -> Vec<(ClipEdge, DragPhase, f64)> {
    actions
        .iter()
        .filter_map(|action| match action {
            AudioAction::Trim {
                edge, phase, tick, ..
            } => Some((*edge, *phase, *tick)),
            _ => None,
        })
        .collect()
}

fn rects(scene: &Scene, color: Color) -> Vec<Rect> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Rect { rect, color: c, .. } if *c == color => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn the_layout_regions_are_clamped_at_any_size() {
    for width in [0.0_f32, 1.0, 50.0, 200.0, 900.0, 4000.0] {
        for height in [0.0_f32, 1.0, 40.0, 100.0, 360.0, 2000.0] {
            let area = Rect::new(0.0, 0.0, width, height);
            let layout = audio_layout(area);
            for rect in [
                layout.facts,
                layout.split,
                layout.fit,
                layout.zoom_out,
                layout.zoom_in,
                layout.ruler,
                layout.wave,
                layout.hbar,
            ] {
                assert!(rect.width >= 0.0 && rect.height >= 0.0, "{rect:?}");
                assert!(rect.right() <= width + 0.01 && rect.bottom() <= height + 0.01);
            }
            assert!(layout.ruler.bottom() <= layout.wave.y + 0.01);
            assert!(layout.wave.bottom() <= layout.hbar.y + 0.01);
        }
    }
    for edge in [f32::NAN, f32::INFINITY, -4.0, 1.0e30] {
        let layout = audio_layout(Rect::new(edge, edge, edge, edge));
        assert!(layout.wave.width.is_finite() && layout.wave.height.is_finite());
    }
}

#[test]
fn the_buttons_stay_right_aligned_apart_from_each_other_and_after_the_facts() {
    for width in [900.0_f32, 420.0, 300.0, 200.0, 90.0, 20.0] {
        let layout = audio_layout(Rect::new(10.0, 20.0, width, 300.0));
        let buttons = [layout.fit, layout.zoom_out, layout.zoom_in, layout.split];
        for pair in buttons.windows(2) {
            assert!(pair[0].right() <= pair[1].x + 0.01, "{pair:?} at {width}");
        }
        assert!(layout.facts.right() <= layout.fit.x + 0.01 || layout.fit.width == 0.0);
        assert!(layout.split.right() <= 10.0 + width + 0.01);
        assert_eq!(layout.wave.width, layout.ruler.width);
        assert_eq!(layout.wave.width, layout.hbar.width);
    }
}

#[test]
fn a_tap_in_the_waveform_asks_for_the_play_start_at_that_tick() {
    let mut editor = Editor::new();
    let point = at(editor.x(3_000.0), editor.mid());
    let actions = editor.tap(point);
    match actions.as_slice() {
        [AudioAction::SetPlayStart { tick }] => assert!((tick - 3_000.0).abs() < 0.01, "{tick}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn dragging_the_right_handle_reports_the_trim_in_phases_that_follow_the_pointer() {
    let mut editor = Editor::new();
    let from = at(editor.x(5_000.0) - 2.0, editor.mid());
    let to = at(editor.x(3_500.0), editor.mid());
    let actions = editor.drag(from, to);
    let trims = trims(&actions);
    assert!(trims.iter().all(|(edge, _, _)| *edge == ClipEdge::End));
    let phases: Vec<DragPhase> = trims.iter().map(|(_, phase, _)| *phase).collect();
    assert_eq!(phases.first(), Some(&DragPhase::Begin));
    assert_eq!(phases.last(), Some(&DragPhase::End));
    assert!(phases.contains(&DragPhase::Update));
    let (_, _, last) = *trims.last().unwrap();
    assert!((last - 3_500.0).abs() < 0.01, "{last}");
    assert!(!actions
        .iter()
        .any(|action| matches!(action, AudioAction::SetPlayStart { .. })));
    assert_eq!(editor.state.grab(), None);
}

#[test]
fn dragging_the_left_handle_reports_the_start_edge() {
    let mut editor = Editor::new();
    let from = at(editor.x(1_000.0) + 3.0, editor.mid());
    let to = at(editor.x(1_800.0), editor.mid());
    let actions = editor.drag(from, to);
    let trims = trims(&actions);
    assert!(!trims.is_empty());
    assert!(trims.iter().all(|(edge, _, _)| *edge == ClipEdge::Start));
    let (_, phase, last) = *trims.last().unwrap();
    assert_eq!(phase, DragPhase::End);
    assert!((last - 1_800.0).abs() < 0.01, "{last}");
}

#[test]
fn a_handle_takes_a_press_within_six_pixels_on_either_side_and_not_beyond() {
    for (offset, grabbed) in [
        (-6.0_f32, true),
        (-3.0, true),
        (0.0, true),
        (3.0, true),
        (6.0, true),
        (7.5, false),
        (-7.5, false),
    ] {
        let mut editor = Editor::new();
        let from = at(editor.x(5_000.0) + offset, editor.mid());
        let to = at(from.x - 80.0, from.y);
        let actions = editor.drag(from, to);
        assert_eq!(!trims(&actions).is_empty(), grabbed, "offset {offset}");
    }
}

#[test]
fn a_drag_that_starts_away_from_both_handles_reports_nothing() {
    let mut editor = Editor::new();
    let from = at(editor.x(3_000.0), editor.mid());
    let to = at(editor.x(4_000.0), editor.mid() + 20.0);
    let actions = editor.drag(from, to);
    assert!(actions.is_empty(), "{actions:?}");
    assert_eq!(editor.state.grab(), None);
}

#[test]
fn when_the_two_handle_zones_overlap_the_nearer_edge_wins() {
    let mut editor = Editor::new();
    editor.clip = (3_000, 3_100);
    editor.draw(&[]);
    let near_start = at(editor.x(3_000.0) + 1.0, editor.mid());
    let actions = editor.drag(near_start, at(near_start.x - 30.0, near_start.y));
    assert!(trims(&actions)
        .iter()
        .all(|(edge, _, _)| *edge == ClipEdge::Start));
    let near_end = at(editor.x(3_100.0) - 1.0, editor.mid());
    let actions = editor.drag(near_end, at(near_end.x + 30.0, near_end.y));
    assert!(!trims(&actions).is_empty());
    assert!(trims(&actions)
        .iter()
        .all(|(edge, _, _)| *edge == ClipEdge::End));
}

#[test]
fn the_held_modifiers_travel_with_the_trim() {
    let mut editor = Editor::new();
    let from = at(editor.x(5_000.0) - 2.0, editor.mid());
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    editor.draw(&[Event::PointerMoved(from)]);
    editor.draw(&[Event::PointerPressed {
        at: from,
        modifiers: shift,
    }]);
    let moved = editor.draw(&[Event::PointerMoved(at(from.x - 40.0, from.y))]);
    assert!(
        moved.iter().any(|action| matches!(
            action,
            AudioAction::Trim { modifiers, .. } if modifiers.shift
        )),
        "{moved:?}"
    );
}

#[test]
fn losing_the_pointer_capture_cancels_the_trim_exactly_once() {
    let mut editor = Editor::new();
    let from = at(editor.x(5_000.0) - 2.0, editor.mid());
    editor.press(from);
    editor.draw(&[Event::PointerMoved(at(from.x - 30.0, from.y))]);
    editor.draw(&[Event::PointerMoved(at(from.x - 60.0, from.y))]);
    assert_eq!(editor.state.grab(), Some(ClipEdge::End));
    editor.rig.ui.capture_lost();
    let after = editor.draw(&[]);
    let phases: Vec<DragPhase> = trims(&after).iter().map(|(_, phase, _)| *phase).collect();
    assert_eq!(phases, vec![DragPhase::Cancel], "{after:?}");
    assert_eq!(editor.state.grab(), None);
    let later = editor.draw(&[Event::PointerReleased {
        at: at(from.x - 60.0, from.y),
    }]);
    assert!(trims(&later).is_empty(), "{later:?}");
}

#[test]
fn a_press_elsewhere_during_a_trim_ends_it_with_one_cancel() {
    let mut editor = Editor::new();
    let from = at(editor.x(5_000.0) - 2.0, editor.mid());
    editor.press(from);
    editor.draw(&[Event::PointerMoved(at(from.x - 30.0, from.y))]);
    editor.draw(&[Event::PointerMoved(at(from.x - 60.0, from.y))]);
    assert_eq!(editor.state.grab(), Some(ClipEdge::End));
    let fit = editor.layout().fit.center();
    editor.draw(&[Event::PointerMoved(fit)]);
    let pressed = editor.draw(&[Event::PointerPressed {
        at: fit,
        modifiers: Modifiers::default(),
    }]);
    let mut all = pressed;
    all.extend(editor.draw(&[]));
    let phases: Vec<DragPhase> = trims(&all).iter().map(|(_, phase, _)| *phase).collect();
    assert!(phases.contains(&DragPhase::Cancel), "{all:?}");
    assert!(!phases.contains(&DragPhase::End), "{all:?}");
    assert_eq!(editor.state.grab(), None);
}

#[test]
fn the_wheel_zooms_under_control_and_alt_and_pans_the_axis_otherwise() {
    let mut editor = Editor::new();
    let inside = at(editor.x(3_000.0), editor.mid());
    let wheel = |dy: f32, modifiers: Modifiers| Event::Wheel {
        at: inside,
        dx: 0.0,
        dy,
        modifiers,
    };
    editor.draw(&[Event::PointerMoved(inside)]);
    let panned = editor.draw(&[wheel(-1.0, Modifiers::default())]);
    assert!(
        panned.iter().any(|action| matches!(
            action,
            AudioAction::ScrollTimeline { left_ticks } if *left_ticks > 0.0
        )),
        "{panned:?}"
    );
    let back = editor.draw(&[wheel(1.0, Modifiers::default())]);
    assert!(back
        .iter()
        .any(|action| matches!(action, AudioAction::ScrollTimeline { .. })));
    let keys = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    let zoomed = editor.draw(&[wheel(1.0, keys)]);
    let anchor = inside.x - editor.layout().wave.x;
    assert!(
        zoomed.iter().any(|action| matches!(
            action,
            AudioAction::Zoom { factor, anchor_px }
                if *factor > 1.0 && (anchor_px - anchor).abs() < 0.01
        )),
        "{zoomed:?}"
    );
    let out = editor.draw(&[wheel(-1.0, keys)]);
    assert!(out
        .iter()
        .any(|action| matches!(action, AudioAction::Zoom { factor, .. } if *factor < 1.0)));
}

#[test]
fn the_buttons_report_fit_zoom_and_split_and_a_disabled_split_stays_quiet() {
    let mut editor = Editor::new();
    let layout = editor.layout();
    let fit = editor.tap(layout.fit.center());
    assert_eq!(fit, vec![AudioAction::Fit]);
    let zoom_in = editor.tap(layout.zoom_in.center());
    assert!(matches!(
        zoom_in.as_slice(),
        [AudioAction::Zoom { factor, .. }] if *factor > 1.0
    ));
    let zoom_out = editor.tap(layout.zoom_out.center());
    assert!(matches!(
        zoom_out.as_slice(),
        [AudioAction::Zoom { factor, .. }] if *factor < 1.0
    ));
    let split = editor.tap(layout.split.center());
    assert_eq!(split, vec![AudioAction::Split]);
    editor.can_split = false;
    editor.draw(&[]);
    let quiet = editor.tap(layout.split.center());
    assert!(quiet.is_empty(), "{quiet:?}");
}

#[test]
fn the_scrollbar_reports_a_new_left_edge_when_its_track_is_pressed_ahead_of_the_thumb() {
    let mut editor = Editor::new();
    let bar = editor.layout().hbar;
    let ahead = at(bar.right() - 6.0, bar.center().y);
    let actions = editor.tap(ahead);
    assert!(
        actions.iter().any(|action| matches!(
            action,
            AudioAction::ScrollTimeline { left_ticks } if *left_ticks > 0.0
        )),
        "{actions:?}"
    );
}

#[test]
fn clip_columns_are_inked_inside_the_range_and_faded_outside_it() {
    let mut editor = Editor::new();
    let (_, scene) = editor.render(&[]);
    let ink = TRACK_DRUMS.mix(TEXT_PRIMARY, WAVE_MIX);
    let full = rects(&scene, ink);
    let faded = rects(&scene, ink.with_alpha(DIMMED_ALPHA));
    let wave = editor.layout().wave;
    let columns: Vec<&Rect> = full.iter().filter(|rect| rect.width == 1.0).collect();
    assert_eq!(columns.len(), COLUMNS);
    assert!(columns
        .iter()
        .all(|rect| rect.x >= wave.x + 100.0 && rect.x < wave.x + 500.0));
    assert_eq!(faded.len(), 120);
    assert!(faded
        .iter()
        .all(|rect| rect.x < wave.x + 100.0 || rect.x >= wave.x + 500.0));
}

#[test]
fn the_preview_and_the_guide_are_drawn_only_while_the_view_carries_them() {
    let mut editor = Editor::new();
    let edge = purloom_ui::theme::ACCENT_SELECTION.with_alpha(GHOST_BORDER_ALPHA.max(0.8));
    let guide = purloom_ui::theme::GUIDE_LINE;
    let (_, plain) = editor.render(&[]);
    assert!(rects(&plain, edge).is_empty());
    assert!(rects(&plain, guide).is_empty());
    editor.preview = Some((1_000, 3_500));
    editor.guide = Some(3_500);
    let (_, shown) = editor.render(&[]);
    let bars = rects(&shown, edge);
    assert_eq!(bars.len(), 2, "{bars:?}");
    let lines = rects(&shown, guide);
    assert_eq!(lines.len(), 1);
    assert!((lines[0].x - editor.x(3_500.0)).abs() <= 1.0);
}

#[test]
fn the_notice_plate_appears_for_a_missing_file_and_for_no_waveform_but_not_for_columns() {
    let plate = SURFACE_PANEL.with_alpha(0.94);
    let mut editor = Editor::new();
    let (_, columns) = editor.render(&[]);
    assert!(rects(&columns, plate).is_empty());
    editor.missing = true;
    editor.wave = WaveLook::Absent;
    let (_, missing) = editor.render(&[]);
    assert_eq!(rects(&missing, plate).len(), 1);
    editor.missing = false;
    let (_, absent) = editor.render(&[]);
    assert_eq!(rects(&absent, plate).len(), 1);
    editor.wave = WaveLook::Loading;
    let (_, loading) = editor.render(&[]);
    assert!(rects(&loading, plate).is_empty());
    assert!(loading.commands().len() > columns.commands().len() / 4);
}

#[test]
fn the_play_start_and_the_playhead_sit_at_their_ticks() {
    let mut editor = Editor::new();
    editor.playhead = Some(4_000);
    let (_, scene) = editor.render(&[]);
    let marks = rects(&scene, PLAY_START_MARK);
    assert!(
        marks
            .iter()
            .any(|rect| rect.width == 1.0 && (rect.x - editor.x(2_000.0).round()).abs() < 0.01),
        "{marks:?}"
    );
    let head = purloom_ui::theme::ACCENT_PLAYHEAD;
    let heads = rects(&scene, head);
    assert!(
        heads
            .iter()
            .any(|rect| rect.width == 1.0 && (rect.x - editor.x(4_000.0).round()).abs() < 0.01),
        "{heads:?}"
    );
    editor.playhead = None;
    let (_, still) = editor.render(&[]);
    assert!(rects(&still, head).is_empty());
}

#[test]
fn hostile_views_and_tiny_areas_draw_and_report_only_finite_numbers() {
    let edges = [f64::NAN, f64::INFINITY, -1.0e30, 1.0e30, 0.0, -3.0, 9.0e15];
    for (index, value) in edges.into_iter().enumerate() {
        for area in [
            AREA,
            Rect::new(0.0, 0.0, 40.0, 30.0),
            Rect::new(0.0, 0.0, 0.0, 0.0),
            Rect::new(5.0, 5.0, 300.0, 70.0),
        ] {
            let mut editor = Editor::new();
            editor.area = area;
            editor.viewport = Viewport {
                left: value,
                scale: if index % 2 == 0 { value } else { SCALE },
            };
            editor.content = value;
            let tick = if value.is_finite() { value as i64 } else { 0 };
            editor.clip = (tick, tick.saturating_add(i64::MAX / 4));
            editor.play_start = tick;
            editor.playhead = Some(tick);
            editor.preview = Some((tick, i64::MIN));
            editor.guide = Some(i64::MAX);
            editor.wave = WaveLook::Columns {
                first: i32::MIN,
                values: vec![Some((f32::NAN, f32::INFINITY)), None, Some((-9.0, 9.0))],
            };
            editor.lead = columns(i32::MAX, 3);
            let (_, scene) = editor.render(&[]);
            for command in scene.commands() {
                if let Command::Rect { rect, .. } = command {
                    assert!(
                        rect.x.is_finite() && rect.y.is_finite() && rect.width.is_finite(),
                        "{rect:?} for {value} in {area:?}"
                    );
                }
            }
            let pointer = at(area.x + area.width / 2.0, area.y + area.height / 2.0);
            let actions = editor.drag(pointer, at(pointer.x + 30.0, pointer.y + 4.0));
            for action in actions {
                match action {
                    AudioAction::Trim { tick, .. } | AudioAction::SetPlayStart { tick } => {
                        assert!(tick.is_finite(), "{tick}");
                    }
                    AudioAction::ScrollTimeline { left_ticks } => assert!(left_ticks.is_finite()),
                    AudioAction::Zoom { anchor_px, factor } => {
                        assert!(anchor_px.is_finite() && factor.is_finite());
                    }
                    _ => {}
                }
            }
        }
    }
}
