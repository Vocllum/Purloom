mod arrangement_rig;
mod chrome_rig;
mod common;
mod modal_cancel_rig;

use arrangement_rig::view as arrangement_view;
use chrome_rig::{at, Rig};
use modal_cancel_rig::{down, frame, moved, up};
use purloom_gfx::{Color, Point, Rect};
use purloom_ui::views::{
    browser_volume_rect, page_strip_rect, shell_layout_for, strip_geometry, ArrangementState,
    ArrangementView, BrowserAction, BrowserRow, BrowserView, ChainAction, Control, ControlPhase,
    DeviceChainView, Edit, MixStrip, MixerAction, MixerState, MixerView, PageView, PagesView,
    PreviewButton, PreviewMark, PreviewVolume, RecordView, RowKind, ShellAction, ShellParts,
    ShellState, ShellView, StatusView, StripView, TransportView,
};
use purloom_ui::Event;

const SHELL_SIZE: (u32, u32) = (640, 400);
const SLIDER_REACH: f32 = 138.0 - 138.0 * 0.01;

fn shell_parts() -> ShellParts {
    ShellParts {
        transport: true,
        pages: true,
        inspector: false,
        browser: true,
        dock: None,
        full: false,
    }
}

fn shell_area() -> Rect {
    Rect::new(0.0, 0.0, SHELL_SIZE.0 as f32, SHELL_SIZE.1 as f32)
}

fn volume_slider() -> Point {
    let row = browser_volume_rect(shell_layout_for(shell_area(), shell_parts()).browser);
    Rect::new(row.x + 36.0, row.y, 148.0, 28.0).center()
}

struct Browser {
    rig: Rig,
    state: ShellState,
    arranged: ArrangementState,
    arrangement: ArrangementView,
    rows: Vec<BrowserRow>,
    volume: PreviewVolume,
}

impl Browser {
    fn new(db: f32) -> Self {
        let rows = (0..3)
            .map(|index| BrowserRow {
                name: format!("take {index}.wav"),
                detail: "Audio".to_owned(),
                kind: RowKind::Audio,
                warning: None,
                selected: false,
                preview: Some(PreviewButton {
                    mark: PreviewMark::Idle,
                    bind: index as u64,
                }),
            })
            .collect();
        let mut browser = Self {
            rig: Rig::sized(SHELL_SIZE),
            state: ShellState::default(),
            arranged: ArrangementState::default(),
            arrangement: arrangement_view(2, Vec::new()),
            rows,
            volume: PreviewVolume { db, muted: false },
        };
        browser.frame(&[], false);
        browser
    }

    fn frame(&mut self, events: &[Event], open: bool) -> Vec<BrowserAction> {
        let Self {
            rig,
            state,
            arranged,
            arrangement,
            rows,
            volume,
        } = self;
        let pages = ["Arrange", "Mixer", "Launcher"];
        let shown = ShellView {
            strip: StripView {
                menus: &[],
                project: "Song",
                dirty: false,
                pins: &[],
            },
            page: PageView::Arrangement(arrangement),
            pages: Some(PagesView {
                pages: &pages,
                current: 0,
                details: &[],
                browser: true,
            }),
            inspector: None,
            browser: Some(BrowserView {
                rows: rows.as_slice(),
                target: "Insert into Track 2",
                can_insert: true,
                can_sample: true,
                earlier: true,
                later: true,
                message: None,
                volume: Some(*volume),
            }),
            transport: Some(TransportView {
                playing: false,
                can_play: true,
                looping: false,
                follow: true,
                snap: true,
                position: "1.1.1",
                tempo: "120",
                signature: "4/4",
                signature_editable: true,
                project_generation: 7,
                grid: "1/16",
                grid_auto: true,
                can_undo: true,
                can_redo: true,
                level_db: Some([-12.0, -9.0]),
                record: RecordView::default(),
            }),
            dock: None,
            status: StatusView {
                project: "Song",
                busy: None,
                progress: None,
                cancelable: false,
                message: None,
                audio: None,
            },
        };
        let (output, _) = frame(rig, events, open, |ui| {
            ui.shell(shell_area(), &shown, state, arranged)
        });
        let actions: Vec<BrowserAction> = output
            .actions
            .into_iter()
            .filter_map(|action| match action {
                ShellAction::Browser(inner) => Some(inner),
                _ => None,
            })
            .collect();
        for action in &actions {
            if let BrowserAction::SetPreviewVolume(db) = action {
                volume.db = *db;
            }
        }
        actions
    }
}

#[test]
fn a_dialog_cancels_a_browser_volume_drag_and_keeps_the_level_that_was_applied() {
    let slider = volume_slider();
    let mut browser = Browser::new(-24.0);
    browser.frame(&[moved(slider)], false);
    browser.frame(&[down(slider)], false);
    let target = at(slider.x + SLIDER_REACH / 4.0, slider.y);
    let moving = browser.frame(&[moved(target)], false);
    assert!(
        matches!(moving.as_slice(), [BrowserAction::SetPreviewVolume(_)]),
        "{moving:?}"
    );
    let applied = browser.volume.db;
    assert!((applied + 12.0).abs() < 1.0e-3, "{applied}");
    browser.frame(&[], true);
    assert!(browser.rig.ui.is_dragging() && browser.rig.ui.needs_frame());
    let far = at(target.x + 40.0, target.y);
    let cancelled = browser.frame(&[moved(far), up(far)], true);
    assert!(cancelled.is_empty(), "{cancelled:?}");
    assert_eq!(browser.volume.db, applied);
    assert!(!browser.rig.ui.is_dragging() && !browser.rig.ui.needs_frame());
    let mut later = browser.frame(&[moved(slider), up(slider)], true);
    later.extend(browser.frame(&[], true));
    assert!(later.is_empty(), "{later:?}");
    assert_eq!(browser.volume.db, applied);
}

const MIXER_AREA: Rect = Rect::new(0.0, 0.0, 1280.0, 600.0);

struct Mixer {
    rig: Rig,
    state: MixerState,
    strips: Vec<MixStrip>,
}

impl Mixer {
    fn new() -> Self {
        let strip = MixStrip {
            name: "Bass".to_owned(),
            color: Color::rgb(0x8E, 0x9B, 0x88),
            selected: false,
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            armed: false,
            can_arm: false,
            arm_note: None,
            devices: Vec::new(),
            level_db: None,
        };
        let mut mixer = Self {
            rig: Rig::new(),
            state: MixerState::default(),
            strips: vec![strip],
        };
        mixer.frame(&[], false);
        mixer
    }

    fn frame(&mut self, events: &[Event], open: bool) -> Vec<MixerAction> {
        let Self { rig, state, strips } = self;
        let view = MixerView {
            strips,
            master: None,
        };
        frame(rig, events, open, |ui| {
            ui.mixer_page(MIXER_AREA, &view, state)
        })
        .0
    }
}

#[test]
fn a_dialog_cancels_a_mixer_fader_drag_without_ending_it() {
    let mut mixer = Mixer::new();
    let fader = strip_geometry(page_strip_rect(MIXER_AREA, 0, 0.0), 0).fader;
    let grab = fader.center();
    let to = at(grab.x, grab.y - 40.0);
    mixer.frame(&[moved(grab)], false);
    let began = mixer.frame(&[down(grab)], false);
    assert!(
        matches!(
            began.as_slice(),
            [MixerAction::Gain {
                track: 0,
                phase: ControlPhase::Begin,
                ..
            }]
        ),
        "{began:?}"
    );
    let moving = mixer.frame(&[moved(to)], false);
    let [MixerAction::Gain {
        gain,
        phase: ControlPhase::Update,
        ..
    }] = moving.as_slice()
    else {
        panic!("{moving:?}");
    };
    mixer.frame(&[], true);
    assert!(mixer.rig.ui.is_dragging() && mixer.rig.ui.needs_frame());
    let far = at(to.x, to.y - 40.0);
    let cancelled = mixer.frame(&[moved(far), up(far)], true);
    assert_eq!(
        cancelled,
        [MixerAction::Gain {
            track: 0,
            gain: *gain,
            phase: ControlPhase::Cancel,
        }]
    );
    assert!(!mixer.rig.ui.is_dragging() && !mixer.rig.ui.needs_frame());
    let mut later = mixer.frame(&[moved(to), up(to)], true);
    later.extend(mixer.frame(&[], true));
    assert!(later.is_empty(), "{later:?}");
}

#[test]
fn a_dialog_cancels_the_channel_fader_of_the_device_chain_with_no_value() {
    let chain: DeviceChainView = common::view(None);
    let area = Rect::new(0.0, 0.0, 1200.0, 520.0);
    let mut rig = Rig::sized((1200, 520));
    let draw = |rig: &mut Rig, events: &[Event], open: bool| {
        frame(rig, events, open, |ui| ui.device_chain(area, &chain)).0
    };
    let first = draw(&mut rig, &[], false);
    let grab = first
        .controls
        .iter()
        .find(|(control, _)| *control == Control::Volume)
        .map(|(_, rect)| rect.center())
        .expect("the channel fader is drawn");
    let edit = |value, began, ended, cancelled| {
        ChainAction::Edit(Edit {
            control: Control::Volume,
            value,
            began,
            ended,
            cancelled,
        })
    };
    draw(&mut rig, &[moved(grab)], false);
    let began = draw(&mut rig, &[down(grab)], false);
    assert_eq!(began.actions, [edit(None, true, false, false)]);
    let to = at(grab.x, grab.y - 40.0);
    let moving = draw(&mut rig, &[moved(to)], false);
    assert!(matches!(
        moving.actions.as_slice(),
        [ChainAction::Edit(Edit { value: Some(_), .. })]
    ));
    draw(&mut rig, &[], true);
    assert!(rig.ui.is_dragging() && rig.ui.needs_frame());
    let far = at(to.x, to.y - 40.0);
    let cancelled = draw(&mut rig, &[moved(far), up(far)], true);
    assert_eq!(cancelled.actions, [edit(None, false, false, true)]);
    assert!(!rig.ui.is_dragging() && !rig.ui.needs_frame());
    let mut later = draw(&mut rig, &[moved(to), up(to)], true).actions;
    later.extend(draw(&mut rig, &[], true).actions);
    assert!(later.is_empty(), "{later:?}");
}
