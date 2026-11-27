mod arrangement_rig;
mod chrome_rig;

use arrangement_rig::view;
use chrome_rig::{at, audio_view, press, Rig};
use purloom_gfx::{Command, Rect};
use purloom_ui::theme::{DOCK_HEIGHT, MENU_STRIP_HEIGHT, STATUS_HEIGHT, TRANSPORT_HEIGHT};
use purloom_ui::views::{
    shell_layout, ArrangementState, AudioChip, DockAction, DockBody, DockView, MenuTitle, PageView,
    RecordPhase, RecordView, ShellAction, ShellOutput, ShellState, ShellView, StartAction,
    StartView, StatusAction, StatusView, StripView, Tone, TransportAction, TransportView, WaveLook,
};
use purloom_ui::{frame_chunks, Event, Key, MenuItem, Modifiers, Ui};

const TRANSPORT_Y: f32 = MENU_STRIP_HEIGHT + 26.0;
const SIGNATURE_AT: (f32, f32) = (554.0, TRANSPORT_Y);
const GENERATION: u64 = 7;

fn item(label: &str) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        shortcut: None,
        enabled: true,
        checked: None,
        separator_after: false,
    }
}

fn menus() -> Vec<MenuTitle> {
    let file = ["New project", "Open project", "Save"].map(item).to_vec();
    let edit = ["Undo", "Redo"].map(item).to_vec();
    vec![
        MenuTitle {
            label: "File".to_owned(),
            items: file,
        },
        MenuTitle {
            label: "Edit".to_owned(),
            items: edit,
        },
    ]
}

fn transport<'a>() -> TransportView<'a> {
    TransportView {
        playing: false,
        can_play: true,
        looping: false,
        follow: true,
        snap: true,
        position: "1.1.1",
        tempo: "120",
        signature: "4/4",
        signature_editable: true,
        project_generation: GENERATION,
        grid: "1/16",
        grid_auto: true,
        can_undo: true,
        can_redo: true,
        level_db: Some([-12.0, -9.0]),
        record: RecordView::default(),
    }
}

fn status<'a>() -> StatusView<'a> {
    StatusView {
        project: "Song",
        busy: None,
        progress: None,
        cancelable: false,
        message: None,
        audio: None,
    }
}

type Detail = (String, Vec<(String, String)>, WaveLook);

struct Frame {
    menus: Vec<MenuTitle>,
    arrangement: purloom_ui::views::ArrangementView,
    transport: Option<TransportView<'static>>,
    dock: Option<Detail>,
    status_busy: Option<&'static str>,
    opening: Option<&'static str>,
    start: bool,
    width: f32,
}

impl Frame {
    fn working() -> Self {
        Self {
            width: 1280.0,
            menus: menus(),
            arrangement: view(3, Vec::new()),
            transport: Some(transport()),
            dock: None,
            status_busy: None,
            opening: None,
            start: false,
        }
    }

    fn start() -> Self {
        Self {
            transport: None,
            start: true,
            ..Self::working()
        }
    }

    fn draw(
        &self,
        ui: &mut Ui,
        state: &mut ShellState,
        arranged: &mut ArrangementState,
    ) -> ShellOutput {
        let dock = self.dock.as_ref().map(|(title, facts, wave)| DockView {
            title,
            color: purloom_ui::theme::TRACK_DRUMS,
            body: DockBody::Audio(audio_view(facts, wave, false)),
            height: purloom_ui::theme::DOCK_HEIGHT,
            expanded: false,
        });
        let view = ShellView {
            strip: StripView {
                menus: &self.menus,
                project: "Song",
                dirty: true,
                pins: &[],
            },
            page: if self.start {
                PageView::Start(StartView {
                    opening: self.opening,
                    primary_key: "Ctrl",
                })
            } else {
                PageView::Arrangement(&self.arrangement)
            },
            pages: None,
            inspector: None,
            browser: None,
            transport: self.transport,
            dock,
            status: StatusView {
                busy: self.status_busy,
                progress: self.status_busy.map(|_| Some(0.4)),
                cancelable: self.status_busy.is_some(),
                message: Some(("Saved", Tone::Info)),
                audio: Some(AudioChip {
                    text: "48 kHz",
                    tone: Tone::Info,
                }),
                ..status()
            },
        };
        let area = Rect::new(0.0, 0.0, self.width, 720.0);
        ui.shell(area, &view, state, arranged)
    }
}

struct Window {
    rig: Rig,
    frame: Frame,
    state: ShellState,
    arranged: ArrangementState,
}

impl Window {
    fn new(frame: Frame) -> Self {
        let mut window = Self {
            rig: Rig::new(),
            frame,
            state: ShellState::default(),
            arranged: ArrangementState::default(),
        };
        window.idle();
        window
    }

    fn idle(&mut self) -> Vec<ShellAction> {
        let Self {
            rig,
            frame,
            state,
            arranged,
        } = self;
        let output = rig.idle(|ui| frame.draw(ui, state, arranged));
        output.actions
    }

    fn click(&mut self, x: f32, y: f32) -> Vec<ShellAction> {
        let Self {
            rig,
            frame,
            state,
            arranged,
        } = self;
        let output = rig.click(at(x, y), |ui| frame.draw(ui, state, arranged));
        output.actions
    }

    fn events(&mut self, events: &[Event]) -> Vec<ShellAction> {
        let Self {
            rig,
            frame,
            state,
            arranged,
        } = self;
        let (output, _) = rig.frame(events, |ui| frame.draw(ui, state, arranged));
        output.actions
    }

    fn key(&mut self, key: Key) -> Vec<ShellAction> {
        self.events(&[press(key)])
    }

    fn transport_actions(actions: &[ShellAction]) -> Vec<TransportAction> {
        actions
            .iter()
            .filter_map(|action| match action {
                ShellAction::Transport(inner) => Some(inner.clone()),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn every_region_is_a_clamped_slice_of_the_area_at_any_size() {
    for width in [0.0_f32, 1.0, 100.0, 639.0, 1280.0, 3840.0] {
        for height in [0.0_f32, 1.0, 29.0, 31.0, 82.0, 108.0, 200.0, 400.0, 720.0] {
            for (transport, dock) in [(false, false), (true, false), (true, true), (false, true)] {
                let area = Rect::new(0.0, 0.0, width, height);
                let layout = shell_layout(area, transport, dock);
                let all = [
                    layout.strip,
                    layout.transport,
                    layout.page,
                    layout.dock,
                    layout.status,
                ];
                for rect in all {
                    assert!(rect.x >= 0.0 && rect.y >= 0.0, "{rect:?}");
                    assert!(rect.width >= 0.0 && rect.height >= 0.0, "{rect:?}");
                    assert!(rect.right() <= width + 0.01 && rect.bottom() <= height + 0.01);
                }
                assert!(layout.strip.bottom() <= layout.transport.y + 0.01);
                assert!(layout.transport.bottom() <= layout.page.y + 0.01);
                assert!((layout.page.bottom() - layout.dock.y).abs() < 0.01);
                assert!((layout.dock.bottom() - layout.status.y).abs() < 0.01);
                if !dock {
                    assert_eq!(layout.dock.height, 0.0);
                }
            }
        }
    }
}

#[test]
fn hostile_areas_give_finite_regions_and_never_panic() {
    for edge in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -5.0, 1.0e30] {
        let layout = shell_layout(Rect::new(edge, edge, edge, edge), true, true);
        for rect in [
            layout.strip,
            layout.transport,
            layout.page,
            layout.dock,
            layout.status,
        ] {
            assert!(rect.x.is_finite() && rect.y.is_finite(), "{edge}: {rect:?}");
            assert!(
                rect.width.is_finite() && rect.height.is_finite(),
                "{edge}: {rect:?}"
            );
        }
    }
}

#[test]
fn the_fixed_bands_have_the_themed_heights_and_the_dock_needs_room() {
    let layout = shell_layout(Rect::new(0.0, 0.0, 1280.0, 720.0), true, true);
    assert_eq!(layout.strip.height, MENU_STRIP_HEIGHT);
    assert_eq!(layout.transport.height, TRANSPORT_HEIGHT);
    assert_eq!(layout.status.height, STATUS_HEIGHT);
    assert_eq!(layout.dock.height, DOCK_HEIGHT);
    let crowded = shell_layout(Rect::new(0.0, 0.0, 800.0, 200.0), true, true);
    assert_eq!(crowded.dock.height, 0.0);
    let short = shell_layout(Rect::new(0.0, 0.0, 800.0, 300.0), true, true);
    assert!(short.dock.height > 0.0 && short.dock.height < DOCK_HEIGHT);
    assert!(short.page.height >= 120.0);
}

#[test]
fn a_menu_opens_from_its_title_and_a_click_on_a_row_names_the_title_and_the_row() {
    let mut window = Window::new(Frame::working());
    assert!(window.click(24.0, 15.0).is_empty());
    assert_eq!(window.state.strip.open, Some(0));
    let chosen = window.click(48.0, MENU_STRIP_HEIGHT + 24.0 + 12.0);
    assert_eq!(chosen, vec![ShellAction::Menu { menu: 0, item: 1 }]);
    assert_eq!(window.state.strip.open, None);
    window.click(24.0, 15.0);
    assert_eq!(window.state.strip.open, Some(0));
    let closed = window.key(Key::Escape);
    assert!(closed.is_empty());
    assert_eq!(window.state.strip.open, None);
}

#[test]
fn moving_over_another_title_while_a_menu_is_open_switches_the_menu() {
    let mut window = Window::new(Frame::working());
    window.click(24.0, 15.0);
    assert_eq!(window.state.strip.open, Some(0));
    window.events(&[Event::PointerMoved(at(88.0, 15.0))]);
    assert_eq!(window.state.strip.open, Some(1));
}

#[test]
fn the_transport_buttons_report_their_own_action() {
    let mut window = Window::new(Frame::working());
    let rows = [
        (26.0, TransportAction::Undo),
        (58.0, TransportAction::Redo),
        (108.0, TransportAction::PlayStop),
        (148.0, TransportAction::Stop),
        (188.0, TransportAction::Record),
        (228.0, TransportAction::ToggleLoop),
        (614.0, TransportAction::GridFiner),
        (670.0, TransportAction::ToggleAdaptiveGrid),
        (726.0, TransportAction::GridCoarser),
        (785.0, TransportAction::ToggleSnap),
        (853.0, TransportAction::ToggleFollow),
    ];
    for (x, expected) in rows {
        let actions = window.click(x, TRANSPORT_Y);
        assert_eq!(Window::transport_actions(&actions), vec![expected], "{x}");
    }
}

#[test]
fn a_transport_without_audio_or_history_offers_no_such_actions() {
    let mut frame = Frame::working();
    frame.transport = Some(TransportView {
        can_play: false,
        can_undo: false,
        can_redo: false,
        ..transport()
    });
    let mut window = Window::new(frame);
    for x in [26.0, 58.0, 108.0, 148.0, 188.0] {
        let actions = window.click(x, TRANSPORT_Y);
        assert!(Window::transport_actions(&actions).is_empty(), "{x}");
    }
    let looped = window.click(228.0, TRANSPORT_Y);
    assert_eq!(
        Window::transport_actions(&looped),
        vec![TransportAction::ToggleLoop]
    );
}

#[test]
fn a_narrow_transport_drops_its_optional_groups_from_the_right() {
    let area_of = |width: f32| Rect::new(0.0, 0.0, width, 720.0);
    let mut seen = Vec::new();
    for width in [640.0_f32, 800.0, 1000.0, 1280.0] {
        let mut ui_rig = Rig::sized((width as u32, 720));
        let frame = Frame::working();
        let mut state = ShellState::default();
        let mut arranged = ArrangementState::default();
        let view = ShellView {
            strip: StripView {
                menus: &frame.menus,
                project: "Song",
                dirty: false,
                pins: &[],
            },
            page: PageView::Arrangement(&frame.arrangement),
            pages: None,
            inspector: None,
            browser: None,
            transport: frame.transport,
            dock: None,
            status: status(),
        };
        let (_, scene) = ui_rig.frame(&[], |ui| {
            ui.shell(area_of(width), &view, &mut state, &mut arranged)
        });
        let hmeter = scene
            .commands()
            .iter()
            .filter(|command| matches!(command, Command::Rect { rect, .. } if rect.height > 4.0 && rect.height < 7.0 && rect.y > 40.0 && rect.y < 80.0))
            .count();
        seen.push((width as u32, hmeter));
    }
    assert!(seen[0].1 < seen[3].1, "{seen:?}");
}

fn level_meter_bars(frame: &Frame) -> usize {
    let mut rig = Rig::new();
    let mut state = ShellState::default();
    let mut arranged = ArrangementState::default();
    let (_, scene) = rig.frame(&[], |ui| frame.draw(ui, &mut state, &mut arranged));
    scene
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::Rect { rect, .. } if rect.height > 4.0 && rect.height < 7.0 && rect.y > 40.0 && rect.y < 80.0))
        .count()
}

#[test]
fn the_default_width_keeps_the_level_meter_beside_the_signature_even_while_recording() {
    let idle = level_meter_bars(&Frame::working());
    let recording_bars = level_meter_bars(&recording(RecordPhase::Recording));
    let mut narrower = recording(RecordPhase::Recording);
    narrower.width = 1255.0;
    let narrower_bars = level_meter_bars(&narrower);
    assert!(recording_bars >= idle, "{recording_bars} {idle}");
    assert!(
        narrower_bars < recording_bars,
        "{narrower_bars} {recording_bars}"
    );
}

#[test]
fn the_tempo_field_confirms_with_enter_cancels_with_escape_and_commits_when_left() {
    let mut window = Window::new(Frame::working());
    let tempo = (450.0, TRANSPORT_Y);
    let Window {
        rig,
        frame,
        state,
        arranged,
    } = &mut window;
    let draw = |ui: &mut Ui,
                state: &mut ShellState,
                arranged: &mut ArrangementState,
                frame: &Frame| { frame.draw(ui, state, arranged) };
    rig.hover(at(tempo.0, tempo.1), |ui| draw(ui, state, arranged, frame));
    let tap = [
        Event::PointerPressed {
            at: at(tempo.0, tempo.1),
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased {
            at: at(tempo.0, tempo.1),
        },
    ];
    rig.frame(&tap, |ui| draw(ui, state, arranged, frame));
    rig.frame(&tap, |ui| draw(ui, state, arranged, frame));
    rig.text("130", |ui| draw(ui, state, arranged, frame));
    let sent = rig
        .key(Key::Enter, |ui| draw(ui, state, arranged, frame))
        .actions;
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_tempo("130", GENERATION)]
    );

    rig.frame(&tap, |ui| draw(ui, state, arranged, frame));
    rig.frame(&tap, |ui| draw(ui, state, arranged, frame));
    rig.text("77", |ui| draw(ui, state, arranged, frame));
    let sent = rig
        .key(Key::Escape, |ui| draw(ui, state, arranged, frame))
        .actions;
    assert!(Window::transport_actions(&sent).is_empty());
    assert_eq!(state.transport.tempo.edit.text(), "120");

    rig.frame(&tap, |ui| draw(ui, state, arranged, frame));
    rig.frame(&tap, |ui| draw(ui, state, arranged, frame));
    rig.text("95", |ui| draw(ui, state, arranged, frame));
    let away = [
        Event::PointerPressed {
            at: at(640.0, 400.0),
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased {
            at: at(640.0, 400.0),
        },
    ];
    let mut left = rig
        .frame(&away, |ui| draw(ui, state, arranged, frame))
        .0
        .actions;
    left.extend(rig.idle(|ui| draw(ui, state, arranged, frame)).actions);
    assert_eq!(
        Window::transport_actions(&left),
        vec![set_tempo("95", GENERATION)]
    );
}

const TEMPO_AT: (f32, f32) = (450.0, TRANSPORT_Y);

fn replace_tempo(window: &mut Window, text: &str) {
    let (x, y) = TEMPO_AT;
    let tap = [
        Event::PointerPressed {
            at: at(x, y),
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at: at(x, y) },
    ];
    window.events(&[Event::PointerMoved(at(x, y))]);
    window.events(&tap);
    window.events(&tap);
    window.events(&[Event::Text(text.to_owned())]);
}

fn set_tempo(text: &str, project_generation: u64) -> TransportAction {
    TransportAction::SetTempo {
        text: text.to_owned(),
        project_generation,
    }
}

#[test]
fn the_last_digit_and_an_outside_click_in_one_batch_commit_the_whole_tempo() {
    let mut window = Window::new(Frame::working());
    replace_tempo(&mut window, "13");
    let mut batch = vec![Event::Text("0".to_owned())];
    batch.extend(click_events(640.0, 400.0));
    let sent = window.events(&batch);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_tempo("130", GENERATION)]
    );
    assert!(window.rig.ui.focused().is_none());
    assert!(Window::transport_actions(&window.idle()).is_empty());
    assert_eq!(window.state.transport.tempo.edit.text(), "120");
}

#[test]
fn the_shell_chunks_of_a_last_key_digit_and_outside_click_commit_the_tempo_once() {
    let mut window = Window::new(Frame::working());
    replace_tempo(&mut window, "13");
    let mut events = vec![press(Key::Digit0), Event::Text("0".to_owned())];
    events.extend(click_events(640.0, 400.0));
    let (chunks, rest) = frame_chunks(&events, 16);
    assert!(rest.is_empty());
    assert_eq!(chunks.len(), 2);
    let mut sent = Vec::new();
    for chunk in chunks {
        sent.extend(window.events(chunk));
    }
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_tempo("130", GENERATION)]
    );
    assert!(window.rig.ui.focused().is_none());
    assert!(Window::transport_actions(&window.idle()).is_empty());
    assert_eq!(window.state.transport.tempo.edit.text(), "120");
}

#[test]
fn a_digit_after_the_outside_click_is_not_taken_by_the_old_tempo() {
    let mut window = Window::new(Frame::working());
    replace_tempo(&mut window, "13");
    let (x, y) = (640.0, 400.0);
    let sent = window.events(&[
        Event::PointerMoved(at(x, y)),
        Event::PointerPressed {
            at: at(x, y),
            modifiers: Modifiers::default(),
        },
        Event::Text("0".to_owned()),
        Event::PointerReleased { at: at(x, y) },
    ]);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_tempo("13", GENERATION)]
    );
    assert!(Window::transport_actions(&window.idle()).is_empty());
    assert_eq!(window.state.transport.tempo.edit.text(), "120");
}

#[test]
fn enter_then_an_outside_click_in_one_batch_commit_the_tempo_exactly_once() {
    let mut window = Window::new(Frame::working());
    replace_tempo(&mut window, "13");
    let mut batch = vec![Event::Text("0".to_owned()), press(Key::Enter)];
    batch.extend(click_events(640.0, 400.0));
    let sent = window.events(&batch);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_tempo("130", GENERATION)]
    );
    assert!(Window::transport_actions(&window.idle()).is_empty());
}

#[test]
fn escape_then_an_outside_click_in_one_batch_write_no_tempo() {
    let mut window = Window::new(Frame::working());
    replace_tempo(&mut window, "13");
    let mut batch = vec![Event::Text("0".to_owned()), press(Key::Escape)];
    batch.extend(click_events(640.0, 400.0));
    let sent = window.events(&batch);
    assert_eq!(
        Window::transport_actions(&sent),
        Vec::<TransportAction>::new()
    );
    assert!(Window::transport_actions(&window.idle()).is_empty());
    assert_eq!(window.state.transport.tempo.edit.text(), "120");
}

#[test]
fn leaving_the_tempo_field_unchanged_sends_nothing() {
    let mut window = Window::new(Frame::working());
    let (x, y) = TEMPO_AT;
    window.click(x, y);
    assert!(window.rig.ui.focused().is_some());
    let mut left = window.click(640.0, 400.0);
    left.extend(window.idle());
    assert!(Window::transport_actions(&left).is_empty());
    assert_eq!(window.state.transport.tempo.edit.text(), "120");
}

#[test]
fn a_tempo_typed_for_another_project_is_dropped_instead_of_sent() {
    let mut window = Window::new(Frame::working());
    replace_tempo(&mut window, "95");
    window.frame.transport = Some(TransportView {
        project_generation: GENERATION + 1,
        tempo: "140",
        ..transport()
    });
    let sent = window.key(Key::Enter);
    assert!(Window::transport_actions(&sent).is_empty());
    assert_eq!(window.state.transport.tempo.edit.text(), "140");
    assert!(window.rig.ui.focused().is_none());
    assert!(Window::transport_actions(&window.idle()).is_empty());

    replace_tempo(&mut window, "95");
    window.frame.transport = Some(TransportView {
        project_generation: GENERATION + 2,
        tempo: "150",
        ..transport()
    });
    let mut batch = vec![Event::Text("0".to_owned())];
    batch.extend(click_events(640.0, 400.0));
    let mut left = window.events(&batch);
    left.extend(window.idle());
    assert!(Window::transport_actions(&left).is_empty());
    assert_eq!(window.state.transport.tempo.edit.text(), "150");

    replace_tempo(&mut window, "160");
    let sent = window.key(Key::Enter);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_tempo("160", GENERATION + 2)]
    );
}

fn replace_signature(window: &mut Window, text: &str) {
    let (x, y) = SIGNATURE_AT;
    let tap = [
        Event::PointerPressed {
            at: at(x, y),
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at: at(x, y) },
    ];
    window.events(&[Event::PointerMoved(at(x, y))]);
    window.events(&tap);
    window.events(&tap);
    window.events(&[Event::Text(text.to_owned())]);
}

fn set_signature(text: &str, project_generation: u64) -> TransportAction {
    TransportAction::SetSignature {
        text: text.to_owned(),
        project_generation,
    }
}

#[test]
fn tempo_and_signature_keep_their_drafts_when_tab_is_pressed() {
    let mut window = Window::new(Frame::working());
    replace_tempo(&mut window, "137");
    let focused = window.rig.ui.focused();
    assert!(focused.is_some());
    assert!(Window::transport_actions(&window.key(Key::Tab)).is_empty());
    assert_eq!(window.rig.ui.focused(), focused);
    assert_eq!(window.state.transport.tempo.edit.text(), "137");
    assert_eq!(
        Window::transport_actions(&window.key(Key::Enter)),
        [set_tempo("137", GENERATION)]
    );

    replace_signature(&mut window, "7/8");
    let focused = window.rig.ui.focused();
    assert!(focused.is_some());
    assert!(Window::transport_actions(&window.key(Key::Tab)).is_empty());
    assert_eq!(window.rig.ui.focused(), focused);
    assert_eq!(window.state.transport.signature.edit.text(), "7/8");
    assert_eq!(
        Window::transport_actions(&window.key(Key::Enter)),
        [set_signature("7/8", GENERATION)]
    );
}

#[test]
fn the_signature_field_confirms_with_enter_cancels_with_escape_and_commits_when_left() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/4");
    let sent = window.key(Key::Enter);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_signature("3/4", GENERATION)]
    );
    assert!(window.rig.ui.focused().is_none());

    replace_signature(&mut window, "6/8");
    let sent = window.key(Key::Escape);
    assert!(Window::transport_actions(&sent).is_empty());
    assert_eq!(window.state.transport.signature.edit.text(), "4/4");
    assert!(window.rig.ui.focused().is_none());

    replace_signature(&mut window, "7/8");
    let mut left = window.click(640.0, 400.0);
    left.extend(window.idle());
    assert_eq!(
        Window::transport_actions(&left),
        vec![set_signature("7/8", GENERATION)]
    );
}

fn click_events(x: f32, y: f32) -> [Event; 3] {
    [
        Event::PointerMoved(at(x, y)),
        Event::PointerPressed {
            at: at(x, y),
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at: at(x, y) },
    ]
}

#[test]
fn the_last_character_and_an_outside_click_in_one_batch_commit_the_whole_draft() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/1");
    let mut batch = vec![Event::Text("6".to_owned())];
    batch.extend(click_events(640.0, 400.0));
    let sent = window.events(&batch);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_signature("3/16", GENERATION)]
    );
    assert!(window.rig.ui.focused().is_none());
    assert!(Window::transport_actions(&window.idle()).is_empty());
    assert_eq!(window.state.transport.signature.edit.text(), "4/4");
}

#[test]
fn the_shell_chunks_of_a_last_key_character_and_outside_click_commit_once() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/1");
    let mut events = vec![press(Key::Digit6), Event::Text("6".to_owned())];
    events.extend(click_events(640.0, 400.0));
    let (chunks, rest) = frame_chunks(&events, 16);
    assert!(rest.is_empty());
    assert_eq!(chunks.len(), 2);
    let mut sent = Vec::new();
    for chunk in chunks {
        sent.extend(window.events(chunk));
    }
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_signature("3/16", GENERATION)]
    );
    assert!(Window::transport_actions(&window.idle()).is_empty());
}

#[test]
fn a_character_after_the_outside_click_is_not_taken_by_the_old_signature() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/1");
    let (x, y) = (640.0, 400.0);
    let sent = window.events(&[
        Event::PointerMoved(at(x, y)),
        Event::PointerPressed {
            at: at(x, y),
            modifiers: Modifiers::default(),
        },
        Event::Text("6".to_owned()),
        Event::PointerReleased { at: at(x, y) },
    ]);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_signature("3/1", GENERATION)]
    );
    assert_eq!(window.state.transport.signature.edit.text(), "3/1");
}

#[test]
fn enter_then_an_outside_click_in_one_batch_commit_exactly_once() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/1");
    let mut batch = vec![Event::Text("6".to_owned()), press(Key::Enter)];
    batch.extend(click_events(640.0, 400.0));
    let sent = window.events(&batch);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_signature("3/16", GENERATION)]
    );
    assert!(Window::transport_actions(&window.idle()).is_empty());
}

#[test]
fn escape_then_an_outside_click_in_one_batch_write_nothing() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/1");
    let mut batch = vec![Event::Text("6".to_owned()), press(Key::Escape)];
    batch.extend(click_events(640.0, 400.0));
    let sent = window.events(&batch);
    assert!(Window::transport_actions(&sent).is_empty());
    assert!(Window::transport_actions(&window.idle()).is_empty());
    assert_eq!(window.state.transport.signature.edit.text(), "4/4");
}

#[test]
fn a_batched_draft_for_another_project_is_dropped_instead_of_sent() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/1");
    window.frame.transport = Some(TransportView {
        project_generation: GENERATION + 1,
        ..transport()
    });
    let mut batch = vec![Event::Text("6".to_owned())];
    batch.extend(click_events(640.0, 400.0));
    let sent = window.events(&batch);
    assert!(Window::transport_actions(&sent).is_empty());
    assert!(Window::transport_actions(&window.idle()).is_empty());
    assert_eq!(window.state.transport.signature.edit.text(), "4/4");
}

#[test]
fn leaving_the_signature_field_unchanged_sends_nothing() {
    let mut window = Window::new(Frame::working());
    let (x, y) = SIGNATURE_AT;
    window.click(x, y);
    assert!(window.rig.ui.focused().is_some());
    let mut left = window.click(640.0, 400.0);
    left.extend(window.idle());
    assert!(Window::transport_actions(&left).is_empty());
    assert_eq!(window.state.transport.signature.edit.text(), "4/4");
}

#[test]
fn a_signature_typed_for_another_project_is_dropped_instead_of_sent() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/4");
    window.frame.transport = Some(TransportView {
        project_generation: GENERATION + 1,
        ..transport()
    });
    let sent = window.key(Key::Enter);
    assert!(Window::transport_actions(&sent).is_empty());
    assert_eq!(window.state.transport.signature.edit.text(), "4/4");
    assert!(window.rig.ui.focused().is_none());
    assert!(Window::transport_actions(&window.idle()).is_empty());

    replace_signature(&mut window, "5/4");
    window.frame.transport = Some(TransportView {
        project_generation: GENERATION + 2,
        ..transport()
    });
    let mut left = window.click(640.0, 400.0);
    left.extend(window.idle());
    assert!(Window::transport_actions(&left).is_empty());
    assert_eq!(window.state.transport.signature.edit.text(), "4/4");
}

#[test]
fn a_new_signature_session_after_a_project_change_carries_the_new_generation() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/4");
    let sent = window.key(Key::Enter);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_signature("3/4", GENERATION)]
    );
    window.frame.transport = Some(TransportView {
        project_generation: GENERATION + 1,
        ..transport()
    });
    window.idle();
    replace_signature(&mut window, "2/4");
    let sent = window.key(Key::Enter);
    assert_eq!(
        Window::transport_actions(&sent),
        vec![set_signature("2/4", GENERATION + 1)]
    );
}

#[test]
fn a_read_only_signature_takes_no_focus_and_sends_nothing() {
    let mut frame = Frame::working();
    frame.transport = Some(TransportView {
        signature: "4/4 +2",
        signature_editable: false,
        ..transport()
    });
    let mut window = Window::new(frame);
    replace_signature(&mut window, "3/4");
    assert!(window.rig.ui.focused().is_none());
    let sent = window.key(Key::Enter);
    assert!(Window::transport_actions(&sent).is_empty());
    let mut left = window.click(640.0, 400.0);
    left.extend(window.idle());
    assert!(Window::transport_actions(&left).is_empty());
}

#[test]
fn a_signature_that_becomes_read_only_gives_back_its_focus() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/4");
    assert!(window.rig.ui.focused().is_some());
    window.frame.transport = Some(TransportView {
        signature: "4/4 +1",
        signature_editable: false,
        ..transport()
    });
    let sent = window.idle();
    assert!(Window::transport_actions(&sent).is_empty());
    assert!(window.rig.ui.focused().is_none());
}

#[test]
fn a_transport_too_narrow_for_the_signature_drops_it_and_its_focus() {
    let mut window = Window::new(Frame::working());
    replace_signature(&mut window, "3/4");
    assert!(window.rig.ui.focused().is_some());
    window.frame.width = 480.0;
    let sent = window.idle();
    assert!(Window::transport_actions(&sent).is_empty());
    assert!(window.rig.ui.focused().is_none());
}

#[test]
fn the_status_bar_shows_a_cancel_button_only_for_a_job_that_can_stop() {
    let mut frame = Frame::working();
    frame.status_busy = Some("Exporting 40%");
    let mut window = Window::new(frame);
    let actions = window.click(1280.0 - 12.0 - 28.0 - 80.0, 720.0 - 13.0);
    assert_eq!(actions, vec![ShellAction::Status(StatusAction::CancelJob)]);
    let mut quiet = Window::new(Frame::working());
    assert!(quiet.click(1280.0 - 100.0, 720.0 - 13.0).is_empty());
}

#[test]
fn the_start_page_offers_new_and_open_and_shows_progress_while_opening() {
    let mut window = Window::new(Frame::start());
    let actions = window.click(536.0, 405.0);
    assert!(
        actions.contains(&ShellAction::Start(StartAction::New)),
        "{actions:?}"
    );
    let actions = window.click(724.0, 405.0);
    assert!(
        actions.contains(&ShellAction::Start(StartAction::Open)),
        "{actions:?}"
    );
    let mut opening = Frame::start();
    opening.opening = Some("Song");
    let mut busy = Window::new(opening);
    assert!(busy.click(536.0, 405.0).is_empty());
    assert!(busy.click(724.0, 405.0).is_empty());
}

#[test]
fn the_pixel_loader_of_a_waiting_start_page_moves_with_the_clock() {
    let mut opening = Frame::start();
    opening.opening = Some("Song");
    let mut window = Window::new(opening);
    let colors = |window: &mut Window| {
        let Window {
            rig,
            frame,
            state,
            arranged,
        } = window;
        let (_, scene) = rig.frame(&[], |ui| frame.draw(ui, state, arranged));
        scene
            .commands()
            .iter()
            .filter_map(|command| match command {
                Command::Rect {
                    rect,
                    radius,
                    color,
                } if rect.width == 4.0 && rect.height == 4.0 && *radius == 1.0 => Some(*color),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let first = colors(&mut window);
    let mut later = first.clone();
    for _ in 0..40 {
        later = colors(&mut window);
        if later != first {
            break;
        }
    }
    assert_eq!(first.len(), 9);
    assert_ne!(first, later);
}

#[test]
fn the_detail_dock_closes_from_its_button_and_draws_every_wave_state() {
    let facts = vec![
        ("Start".to_owned(), "1.1.1".to_owned()),
        ("Length".to_owned(), "2.00 s".to_owned()),
    ];
    for wave in [
        WaveLook::Absent,
        WaveLook::Loading,
        WaveLook::Columns {
            first: -4,
            values: [Some((-0.5, 0.5)), None, Some((f32::NAN, 2.0))].repeat(700),
        },
    ] {
        let mut frame = Frame::working();
        frame.dock = Some(("kick.wav".to_owned(), facts.clone(), wave));
        let mut window = Window::new(frame);
        let layout = shell_layout(Rect::new(0.0, 0.0, 1280.0, 720.0), true, true);
        let close = (
            layout.dock.right() - 12.0 - 12.0,
            layout.dock.y + 8.0 + 12.0,
        );
        let actions = window.click(close.0, close.1);
        assert_eq!(actions, vec![ShellAction::Dock(DockAction::Close)]);
    }
}

#[test]
fn a_double_clicked_clip_is_reported_as_an_open_request() {
    let mut frame = Frame::working();
    frame.arrangement = view(2, arrangement_rig::spread_clips(2));
    frame.arrangement.viewport.scale = 0.4;
    let mut window = Window::new(frame);
    let layout = shell_layout(Rect::new(0.0, 0.0, 1280.0, 720.0), true, false);
    let rows = purloom_ui::views::arrangement_layout(layout.page).rows;
    let target = (rows.x + 40.0 * 0.4 + 30.0, rows.y + 36.0);
    let Window {
        rig,
        frame,
        state,
        arranged,
    } = &mut window;
    let taps = rig.double_click(at(target.0, target.1), |ui| frame.draw(ui, state, arranged));
    let opened: Vec<u64> = taps
        .iter()
        .flat_map(|output| output.actions.iter())
        .filter_map(|action| match action {
            ShellAction::OpenClip(id) => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(opened, vec![0]);
}

#[test]
fn a_long_audio_message_gets_the_room_of_an_empty_status_line() {
    let long = "audio backend not built into this binary (enable the linux-audio feature)";
    let leftmost = |message: Option<(&str, Tone)>| {
        let frame = Frame::working();
        let mut rig = Rig::new();
        let mut state = ShellState::default();
        let mut arranged = ArrangementState::default();
        let view = ShellView {
            strip: StripView {
                menus: &frame.menus,
                project: "Song",
                dirty: false,
                pins: &[],
            },
            page: PageView::Arrangement(&frame.arrangement),
            pages: None,
            inspector: None,
            browser: None,
            transport: frame.transport,
            dock: None,
            status: StatusView {
                message,
                audio: Some(AudioChip {
                    text: long,
                    tone: Tone::Error,
                }),
                ..status()
            },
        };
        let area = Rect::new(0.0, 0.0, 1280.0, 720.0);
        let (_, scene) = rig.frame(&[], |ui| ui.shell(area, &view, &mut state, &mut arranged));
        scene
            .commands()
            .iter()
            .filter_map(|command| match command {
                Command::Mask { x, y, color, .. }
                    if *color == purloom_ui::theme::ACCENT_RECORD && *y > 700 =>
                {
                    Some(*x)
                }
                _ => None,
            })
            .min()
            .expect("the chip text is drawn")
    };
    let alone = leftmost(None);
    let beside_a_message = leftmost(Some(("Saved", Tone::Info)));
    assert!(alone + 100 < beside_a_message, "{alone} {beside_a_message}");
}

fn recording(phase: RecordPhase) -> Frame {
    Frame {
        transport: Some(TransportView {
            record: RecordView {
                phase,
                elapsed: "0:03.2",
            },
            ..transport()
        }),
        ..Frame::working()
    }
}

const RECORD_X: f32 = 188.0;
const DISCARD_X: f32 = 396.0;

#[test]
fn the_record_button_and_the_discard_button_report_their_own_action_for_each_phase() {
    let mut idle = Window::new(Frame::working());
    let record = idle.click(RECORD_X, TRANSPORT_Y);
    assert_eq!(
        Window::transport_actions(&record),
        vec![TransportAction::Record]
    );
    let nothing = idle.click(DISCARD_X, TRANSPORT_Y);
    assert!(Window::transport_actions(&nothing).is_empty());
    for phase in [RecordPhase::Starting, RecordPhase::Recording] {
        let mut window = Window::new(recording(phase));
        let record = window.click(RECORD_X, TRANSPORT_Y);
        let expected = vec![TransportAction::Record];
        assert_eq!(Window::transport_actions(&record), expected, "{phase:?}");
        let discard = window.click(DISCARD_X, TRANSPORT_Y);
        let expected = vec![TransportAction::DiscardRecording];
        assert_eq!(Window::transport_actions(&discard), expected, "{phase:?}");
    }
    for phase in [RecordPhase::Stopping, RecordPhase::Finalizing] {
        let mut window = Window::new(recording(phase));
        let record = window.click(RECORD_X, TRANSPORT_Y);
        assert!(Window::transport_actions(&record).is_empty(), "{phase:?}");
        let discard = window.click(DISCARD_X, TRANSPORT_Y);
        let expected = vec![TransportAction::DiscardRecording];
        assert_eq!(Window::transport_actions(&discard), expected, "{phase:?}");
    }
    let mut discarding = Window::new(recording(RecordPhase::Discarding));
    for x in [RECORD_X, DISCARD_X] {
        let actions = discarding.click(x, TRANSPORT_Y);
        assert!(Window::transport_actions(&actions).is_empty(), "{x}");
    }
}

#[test]
fn a_transport_without_audio_offers_no_record() {
    let mut frame = recording(RecordPhase::Idle);
    frame.transport = Some(TransportView {
        can_play: false,
        ..transport()
    });
    let mut window = Window::new(frame);
    let actions = window.click(RECORD_X, TRANSPORT_Y);
    assert!(Window::transport_actions(&actions).is_empty());
}
