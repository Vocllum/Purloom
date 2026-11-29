mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::{
    open_project, save_to_string, Addr, Command, DeviceId, LaneId, LanePoint, ParamKey, Shape,
    Target, Tick, TrackId,
};
use purloom_gfx::Point;
use purloom_ui::views::DeviceAction;
use purloom_ui::Key;
use window_rig::{path_in, primary, Window};

fn open_browser(window: &mut Window) {
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
    assert!(window.layout().browser.width > 0.0, "the browser opened");
}

fn row_center(window: &mut Window, name: &str) -> Point {
    let layout = window.layout();
    let index = window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("no browser row named {name}"));
    let top = layout.browser.y + 28.0 + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    let body_bottom = layout.browser.bottom() - 8.0 - 28.0 - 8.0;
    let list_center = Point::new(layout.browser.x + 70.0, (top + body_bottom) * 0.5);
    for _ in 0..24 {
        let y = top + 22.0 + 44.0 * index as f32 - window.wb().browser_scroll();
        if y <= body_bottom - 18.0 {
            return Point::new(layout.browser.x + 70.0, y);
        }
        window.frame(&[
            purloom_ui::Event::PointerMoved(list_center),
            purloom_ui::Event::Wheel {
                at: list_center,
                dx: 0.0,
                dy: -3.0,
                modifiers: purloom_ui::Modifiers::default(),
            },
        ]);
    }
    let y = top + 22.0 + 44.0 * index as f32 - window.wb().browser_scroll();
    Point::new(layout.browser.x + 70.0, y)
}

fn insert_button(window: &mut Window) -> Point {
    let layout = window.layout();
    Point::new(
        layout.browser.right() - 12.0 - 48.0,
        layout.browser.bottom() - 8.0 - 14.0,
    )
}

fn select_first_track(window: &mut Window) {
    window.select_track_row(0);
}

fn devices_of(window: &mut Window, track: TrackId) -> Vec<String> {
    let tracks = window.wb().project().tracks().to_vec();
    let found = tracks
        .iter()
        .find(|candidate| candidate.id == track)
        .unwrap();
    found
        .devices
        .iter()
        .map(|device| {
            device.inner.as_ref().map_or_else(
                || device.kind.as_str().to_owned(),
                |suite| suite.name.clone(),
            )
        })
        .collect()
}

#[test]
fn the_browser_lists_the_factory_content_and_the_project_audio() {
    let mut window = Window::new("browser-list");
    window.create_project("Browse");
    window.import_three();
    open_browser(&mut window);
    window.frame(&[]);
    let names: Vec<String> = window
        .wb()
        .browser_entries()
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    for factory in ["Basic Synth", "Peak EQ", "Gain"] {
        assert!(names.iter().any(|name| name == factory), "{names:?}");
    }
    assert!(
        names.iter().any(|name| name == "tone-44100.wav"),
        "{names:?}"
    );
}

#[test]
fn an_instrument_goes_onto_the_selected_track_through_the_insert_button() {
    let mut window = Window::new("browser-instrument");
    window.create_project("Insert");
    let track = window.add_track("Keys");
    open_browser(&mut window);
    select_first_track(&mut window);
    let row = row_center(&mut window, "Basic Synth");
    window.click(row);
    let button = insert_button(&mut window);
    window.click(button);
    assert_eq!(devices_of(&mut window, track), ["Basic Synth"]);
    assert_eq!(window.wb().project().tracks().len(), 1);
    assert!(window.wb().undo().changed);
    assert!(devices_of(&mut window, track).is_empty());
}

#[test]
fn a_double_click_inserts_into_a_new_track_when_none_is_selected_and_undo_removes_both() {
    let mut window = Window::new("browser-new-track");
    window.create_project("Fresh");
    open_browser(&mut window);
    let row = row_center(&mut window, "Basic Synth");
    window.double_click(row);
    let tracks = window.wb().project().tracks().to_vec();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].name, "Basic Synth");
    assert_eq!(devices_of(&mut window, tracks[0].id), ["Basic Synth"]);
    assert_eq!(window.wb().studio().history().undo_len(), 1);
    assert!(window.wb().undo().changed);
    assert!(window.wb().project().tracks().is_empty());
    assert!(window.wb().redo().changed);
    assert_eq!(window.wb().project().tracks().len(), 1);
}

#[test]
fn an_effect_needs_a_track_and_says_so_without_changing_the_project() {
    let mut window = Window::new("browser-effect");
    window.create_project("Effect");
    window.add_track("Bus");
    open_browser(&mut window);
    let row = row_center(&mut window, "Peak EQ");
    window.click(row);
    let before = window.wb().project().snapshot();
    let button = insert_button(&mut window);
    window.click(button);
    assert!(*window.wb().project() == before);
    select_first_track(&mut window);
    let button = insert_button(&mut window);
    window.click(button);
    let tracks = window.wb().project().tracks().to_vec();
    assert_eq!(tracks[0].devices.len(), 1);
}

#[test]
fn project_audio_becomes_a_clip_at_the_start_marker_of_the_selected_track() {
    let mut window = Window::new("browser-audio");
    window.create_project("Audio");
    window.import_three();
    let clips_before = window.wb().project().clips().len();
    let track = window.wb().project().tracks()[0].id;
    open_browser(&mut window);
    select_first_track(&mut window);
    let row = row_center(&mut window, "tone-48000.wav");
    window.click(row);
    let button = insert_button(&mut window);
    window.click(button);
    let project = window.wb().project();
    assert_eq!(project.clips().len(), clips_before + 1);
    let added = project.clips().values().last().unwrap();
    assert_eq!(added.track, track);
}

fn address(device: DeviceId, key: &str) -> Addr {
    Addr {
        device,
        key: ParamKey::new(key).unwrap(),
    }
}

fn automation(window: &mut Window, addr: Addr, points: Vec<LanePoint>) -> LaneId {
    LaneId(
        window
            .edit(Command::AddLane {
                target: Target::Param(addr),
                points,
            })
            .changes
            .created[0],
    )
}

fn curve() -> Vec<LanePoint> {
    vec![
        LanePoint {
            tick: Tick(0),
            value: 0.25,
            shape: Shape::Hold,
        },
        LanePoint {
            tick: Tick(128),
            value: 0.75,
            shape: Shape::Linear,
        },
    ]
}

fn pick_factory(window: &mut Window, name: &str) {
    open_browser(window);
    let row = row_center(window, name);
    window.click(row);
}

fn replacement_menu(window: &mut Window, chip: usize) {
    let at = window.device_chip(chip);
    window.right_click(at);
}

fn choose_replacement(window: &mut Window) {
    window.plain(Key::Down);
    window.plain(Key::Enter);
}

fn edit_state(window: &mut Window) -> (String, usize, usize, u64, bool) {
    let studio = window.wb().studio();
    (
        save_to_string(studio.project()),
        studio.history().undo_len(),
        studio.history().redo_len(),
        studio.edits(),
        studio.is_dirty(),
    )
}

#[test]
fn device_replacement_uses_the_clicked_chip_and_preserves_nested_automation_through_reopen() {
    let mut window = Window::new("device-replacement-curves");
    window.create_project("Replacement");
    let rack = window.add_track("Drums");
    let other = window.add_track("Other");
    let target = window.add_drum_kit(rack);
    let same_name = window.add_drum_kit(rack);
    let other_device = window.add_drum_kit(other);
    let kick = address(target, "kick_gain");
    let snare = address(target, "snare_gain");
    let snare_leaf = window.wb().project().resolve(&snare).unwrap();
    let factory_kick = window.wb().studio().device_param_value(&kick).unwrap();
    let hand_set = 0.375;
    assert_ne!(factory_kick, hand_set);
    window.edit(Command::SetDeviceParam {
        id: kick.device,
        key: kick.key.clone(),
        value: hand_set,
    });
    let shown = automation(&mut window, kick.clone(), curve());
    let hidden = automation(&mut window, snare_leaf.clone(), curve());
    automation(&mut window, address(other_device, "kick_gain"), curve());
    let original = window.wb().project().snapshot();
    window.open_devices();
    pick_factory(&mut window, "Drum Kit");
    let undo = window.wb().history().undo_len();
    replacement_menu(&mut window, 1);
    choose_replacement(&mut window);
    assert_eq!(
        window.wb().status_message().as_deref(),
        Some("Replaced Drum Kit with Drum Kit. Hand-set values reset to factory defaults. Kept 2 automation lanes.")
    );
    assert_eq!(
        window.wb().studio().device_param_value(&kick),
        Some(factory_kick)
    );

    let project = window.wb().project();
    assert_eq!(project.tracks()[0].devices[1].id, target);
    assert_eq!(project.device(same_name), original.device(same_name));
    assert_eq!(project.tracks()[1], original.tracks()[1]);
    assert_eq!(
        project.device(target).unwrap().enabled,
        original.device(target).unwrap().enabled
    );
    let new_snare_leaf = project.resolve(&snare).unwrap();
    assert_ne!(new_snare_leaf, snare_leaf);
    assert_eq!(
        project.lane(shown).unwrap().target,
        Target::Param(kick.clone())
    );
    assert_eq!(
        project.lane(hidden).unwrap().target,
        Target::Param(new_snare_leaf)
    );
    for (&id, lane) in project.lanes() {
        let old = original.lane(id).unwrap();
        assert_eq!(lane.id, old.id);
        assert_eq!(lane.points(), old.points());
        if id != hidden {
            assert_eq!(lane, old);
        }
    }
    let replaced = save_to_string(project);
    assert_eq!(window.wb().history().undo_len(), undo + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(
        window.wb().studio().device_param_value(&kick),
        Some(hand_set)
    );
    assert_eq!(window.wb().project().tracks(), original.tracks());
    assert_eq!(window.wb().project().lanes(), original.lanes());
    assert!(window.wb().redo().changed);
    assert_eq!(
        window.wb().studio().device_param_value(&kick),
        Some(factory_kick)
    );
    assert_eq!(save_to_string(window.wb().project()), replaced);

    window.key(Key::S, primary());
    window.settle();
    let file = path_in(&window, "Replacement/project.purloom");
    let reopened = open_project(&file).unwrap().project;
    assert_eq!(save_to_string(&reopened), replaced);
}

#[test]
fn device_replacement_with_no_automation_accepts_a_same_role_factory_and_preserves_bypass() {
    let mut window = Window::new("device-replacement-empty");
    window.create_project("Replacement");
    let rack = window.add_track("Instruments");
    let target = window.add_synth(rack);
    let first = window.add_synth(rack);
    window.edit(Command::SetDeviceEnabled {
        id: target,
        enabled: false,
    });
    window.open_devices();
    pick_factory(&mut window, "Drum Kit");
    replacement_menu(&mut window, 1);
    choose_replacement(&mut window);
    assert_eq!(
        window.wb().status_message().as_deref(),
        Some("Replaced Basic Synth with Drum Kit. Hand-set values reset to factory defaults.")
    );
    let devices = &window.wb().project().tracks()[0].devices;
    assert_eq!(
        devices.iter().map(|device| device.id).collect::<Vec<_>>(),
        [first, target]
    );
    assert_eq!(devices[1].inner.as_ref().unwrap().name, "Drum Kit");
    assert!(!devices[1].enabled);
    assert_eq!(devices[0].inner.as_ref().unwrap().name, "Basic Synth");
}

#[test]
fn device_replacement_reports_colliding_unmapped_and_dangling_lanes_without_partial_changes() {
    let mut window = Window::new("device-replacement-refuse");
    window.create_project("Replacement");
    let rack = window.add_track("Instruments");
    let target = window.add_synth(rack);
    let cutoff = address(target, "cutoff");
    let cutoff_leaf = window.wb().project().resolve(&cutoff).unwrap();
    let populated = automation(&mut window, cutoff, curve());
    let empty_collision = automation(&mut window, cutoff_leaf, Vec::new());
    let transferable = automation(&mut window, address(target, "attack"), curve());
    let dangling = automation(&mut window, address(target, "release"), Vec::new());
    let voices = window
        .wb()
        .project()
        .device(target)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.kind.as_str() == "purloom.note")
        .unwrap()
        .id;
    let non_live = automation(&mut window, address(voices, "voices"), curve());
    let mut exposed = window
        .wb()
        .project()
        .device(target)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .exposed
        .clone();
    exposed
        .iter_mut()
        .find(|exposed| exposed.key.as_str() == "release")
        .unwrap()
        .node = DeviceId(u64::MAX);
    window.edit(Command::SetExposed {
        owner: target,
        exposed,
    });
    assert!(window.wb().project().lane_leaf(dangling).is_none());
    let hidden = DeviceId(
        window
            .edit(Command::AddNode {
                owner: target,
                kind: purloom_core::ModuleKind::new("purloom.gain").unwrap(),
                module_version: 1,
                params: Default::default(),
                inner: None,
            })
            .changes
            .created[0],
    );
    let unmapped = automation(&mut window, address(hidden, "gain_db"), curve());
    window.edit(Command::SetDeviceEnabled {
        id: target,
        enabled: false,
    });
    assert!(window.wb().undo().changed);
    window.open_devices();
    pick_factory(&mut window, "Basic Synth");
    let before = edit_state(&mut window);
    replacement_menu(&mut window, 0);
    choose_replacement(&mut window);

    let (title, issues) = window.wb().report().unwrap();
    assert_eq!(title, "Device replacement refused");
    let issue = |id: LaneId, reason: &str| {
        issues
            .iter()
            .any(|issue| issue.contains(&format!("lane {})", id.0)) && issue.contains(reason))
    };
    assert!(issue(populated, "also targets"), "{issues:?}");
    assert!(issue(empty_collision, "also targets"), "{issues:?}");
    assert!(issue(dangling, "Release"), "{issues:?}");
    assert!(issue(unmapped, "definition path"), "{issues:?}");
    assert!(issue(non_live, "real-time behavior"), "{issues:?}");
    assert!(!issue(transferable, ""), "{issues:?}");
    assert_eq!(edit_state(&mut window), before);
}

#[test]
fn device_replacement_rechecks_that_the_menu_chip_still_belongs_to_the_visible_track() {
    let mut window = Window::new("device-replacement-moved");
    window.create_project("Replacement");
    let rack = window.add_track("Drums");
    let other = window.add_track("Other");
    let target = window.add_drum_kit(rack);
    let _same_name = window.add_drum_kit(rack);
    window.open_devices();
    pick_factory(&mut window, "Drum Kit");
    replacement_menu(&mut window, 1);
    window.edit(Command::MoveDevice {
        id: target,
        track: other,
        position: 0,
    });
    let before = edit_state(&mut window);
    choose_replacement(&mut window);
    assert!(window.wb().report().unwrap().1[0].contains("visible on this track"));
    assert_eq!(edit_state(&mut window), before);
}

#[test]
fn device_replacement_leaves_browser_insert_and_presets_on_their_existing_paths() {
    let mut window = Window::new("device-replacement-insert-preset");
    window.create_project("Replacement");
    let track = window.add_track("Instruments");
    let first = window.add_synth(track);
    window.open_devices();
    pick_factory(&mut window, "Basic Synth");
    let insert = insert_button(&mut window);
    window.click(insert);
    assert_eq!(
        devices_of(&mut window, track),
        ["Basic Synth", "Basic Synth"]
    );
    assert_eq!(window.wb().project().tracks()[0].devices[0].id, first);

    let cutoff = address(first, "cutoff");
    let init = window.wb().studio().device_param_value(&cutoff).unwrap();
    let leaf = window.wb().project().resolve(&cutoff).unwrap();
    window.edit(Command::SetDeviceParam {
        id: leaf.device,
        key: leaf.key.clone(),
        value: 0.25,
    });
    let mut exposed = window
        .wb()
        .project()
        .device(first)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .exposed
        .clone();
    exposed.retain(|alias| alias.key.as_str() != "release");
    window.edit(Command::SetExposed {
        owner: first,
        exposed,
    });
    let next_id = window.wb().project().next_id();
    window.wb().device_action(DeviceAction::Select(0));
    window.wb().device_action(DeviceAction::Preset(0));
    assert_eq!(window.wb().studio().device_param_value(&cutoff), Some(init));
    assert_eq!(window.wb().project().resolve(&cutoff), Some(leaf));
    assert_eq!(window.wb().project().next_id(), next_id);
}

fn window_with_replacement_collision(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Replacement");
    let track = window.add_track("Instruments");
    let target = window.add_synth(track);
    let cutoff = address(target, "cutoff");
    let cutoff_leaf = window.wb().project().resolve(&cutoff).unwrap();
    automation(&mut window, cutoff, curve());
    automation(&mut window, cutoff_leaf, Vec::new());
    window.open_devices();
    pick_factory(&mut window, "Basic Synth");
    window
}

#[test]
fn device_replacement_report_ignores_enter_with_title_press_then_accepts_fresh_enter() {
    use purloom_gfx::Command as Draw;
    use purloom_ui::theme::{MODAL_SCRIM, MODAL_TITLE_HEIGHT, RADIUS_PANEL, SURFACE_RAISED};
    use purloom_ui::{Event, Modifiers};

    let mut window = window_with_replacement_collision("replacement-title-press-enter");
    replacement_menu(&mut window, 0);
    choose_replacement(&mut window);
    assert_eq!(
        window.wb().report().map(|(title, _)| title),
        Some("Device replacement refused")
    );

    let enter_up = Event::Key {
        key: Key::Enter,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::default(),
    };
    window.now += 1.0 / 60.0;
    let scene = window.content.frame(
        &mut window.ui,
        window_rig::SIZE,
        window.scale,
        window.now,
        &[enter_up.clone()],
    );
    let panel = scene
        .commands()
        .iter()
        .skip_while(|command| !matches!(command, Draw::Rect { color, .. } if *color == MODAL_SCRIM))
        .find_map(|command| match command {
            Draw::Rect {
                rect,
                radius,
                color,
            } if *radius == RADIUS_PANEL && *color == SURFACE_RAISED => Some(*rect),
            _ => None,
        })
        .expect("the replacement report was drawn");
    let at = Point::new(panel.center().x, panel.y + MODAL_TITLE_HEIGHT / 2.0);

    window.frame(&[
        Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        },
        Event::Key {
            key: Key::Enter,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        },
    ]);
    assert_eq!(
        window.wb().report().map(|(title, _)| title),
        Some("Device replacement refused"),
        "Enter in the title press event block must not dismiss the report"
    );

    window.frame(&[enter_up, Event::PointerReleased { at }]);
    assert!(
        window.wb().report().is_some(),
        "release keeps the report open"
    );
    window.plain(Key::Enter);
    assert!(
        window.wb().report().is_none(),
        "a fresh Enter closes the report"
    );
}

#[test]
fn replacement_menu_enter_only_opens_the_refusal_report_without_replacing_the_device() {
    let mut window = window_with_replacement_collision("replacement-menu-enter-opens-report");
    let before = edit_state(&mut window);
    replacement_menu(&mut window, 0);
    choose_replacement(&mut window);
    assert_eq!(
        window.wb().report().map(|(title, _)| title),
        Some("Device replacement refused")
    );

    window.frame(&[]);
    assert_eq!(
        window.wb().report().map(|(title, _)| title),
        Some("Device replacement refused"),
        "the menu Enter must not dismiss the report on the next draw"
    );
    assert_eq!(edit_state(&mut window), before);
}
