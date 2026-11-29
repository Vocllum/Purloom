mod workbench_common;

use purloom_app::{
    open_workbench, ActionId, ActionRegistry, AppAction as A, Applied, ViewContext, Workbench,
};
use purloom_core::Command;
use purloom_gfx::{Point, Rect};
use purloom_ui::theme::TRACK_ROW_HEIGHT;
use purloom_ui::views::ControlPhase::{Begin, Update};
use purloom_ui::views::{arrangement_layout, ArrangementAction as Act, ContextTarget};
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui, WidgetId};
use workbench_common::Scratch;

const AREA: Rect = Rect::new(0.0, 0.0, 1_440.0, 800.0);

fn press(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn frame_of(ui: &mut Ui, wb: &mut Workbench, events: &[Event]) {
    ui.begin_frame(1_440, 800, 0.0, events);
    wb.draw(ui, AREA, events);
    let _ = ui.end_frame();
}

fn frame(ui: &mut Ui, wb: &mut Workbench, keys: &[Key]) {
    let events: Vec<Event> = keys
        .iter()
        .map(|&key| press(key, Modifiers::default()))
        .collect();
    frame_of(ui, wb, &events);
}

fn ctx(wb: &Workbench) -> ViewContext {
    let (state, mac) = (wb.view_state(), cfg!(target_os = "macos"));
    let width_px = f64::from(arrangement_layout(AREA).rows.width);
    ViewContext {
        viewport: state.viewport,
        width_px,
        grid: state.grid,
        mac,
    }
}

fn act(wb: &mut Workbench, action: Act) -> Applied {
    let at = ctx(wb);
    wb.apply(action, at)
}

fn perform(wb: &mut Workbench, action: A) -> Applied {
    let at = ctx(wb);
    wb.perform(action, at)
}

fn gain(track: usize, gain: f32, phase: purloom_ui::views::ControlPhase) -> Act {
    Act::SetGain { track, gain, phase }
}

fn opened(tag: &str) -> (Workbench, Ui, Scratch) {
    let scratch = Scratch::sample(tag);
    let mut wb = open_workbench(scratch.path()).unwrap();
    let mut ui = Ui::new(TextSystem::bundled());
    frame(&mut ui, &mut wb, &[]);
    (wb, ui, scratch)
}

#[test]
fn keys_of_a_frame_edit_the_project_unless_a_text_field_holds_the_keyboard() {
    let (mut wb, mut ui, _scratch) = opened("keys-edit");
    let clips = wb.project().clips().len();
    perform(&mut wb, A::SelectClipNext { extend: false });
    ui.focus(WidgetId::new("rename-field"));
    let zoom = wb.view_state().viewport;
    frame(&mut ui, &mut wb, &[Key::Delete, Key::Plus, Key::Escape]);
    assert_eq!(wb.project().clips().len(), clips);
    assert_eq!(wb.view_state().viewport, zoom);
    assert_eq!(wb.editor().selection().clips.len(), 1);
    ui.blur();
    frame(&mut ui, &mut wb, &[Key::Delete]);
    assert_eq!(
        (wb.project().clips().len(), wb.history().undo_len()),
        (clips - 1, 1)
    );
    assert!(perform(&mut wb, A::Undo).changed);
    frame(&mut ui, &mut wb, &[Key::Space, Key::Home]);
    assert_eq!(
        (wb.project().clips().len(), wb.history().undo_len()),
        (clips, 0)
    );
}

#[test]
fn saved_shortcuts_drive_the_workbench_and_respect_text_focus() {
    let (mut wb, mut ui, scratch) = opened("custom-keys");
    let profile = scratch.path().join("prefs/shortcuts.json");
    ActionRegistry::with_shortcut_overrides(vec![(
        ActionId::builtin("delete_selection"),
        vec!["J".parse().unwrap()],
    )])
    .unwrap()
    .save_shortcuts(&profile)
    .unwrap();
    wb.apply_registry(ActionRegistry::load_shortcuts(&profile).unwrap());
    let clips = wb.project().clips().len();
    perform(&mut wb, A::SelectClipNext { extend: false });
    frame(&mut ui, &mut wb, &[Key::Backspace, Key::Delete]);
    assert_eq!(wb.project().clips().len(), clips);
    ui.focus(WidgetId::new("rename-field"));
    frame(&mut ui, &mut wb, &[Key::J]);
    assert_eq!(wb.project().clips().len(), clips);
    ui.blur();
    frame(&mut ui, &mut wb, &[Key::J]);
    assert_eq!(wb.project().clips().len(), clips - 1);
    assert!(perform(&mut wb, A::Undo).changed);
    wb.apply_registry(ActionRegistry::builtins());
    perform(&mut wb, A::SelectClipNext { extend: false });
    frame(&mut ui, &mut wb, &[Key::Delete]);
    assert_eq!(wb.project().clips().len(), clips - 1);
}

#[test]
fn a_new_track_scrolls_into_view_and_the_entry_points_hand_out_requests() {
    let (mut wb, mut ui, _scratch) = opened("keys-reveal");
    let scale = wb.view_state().viewport.scale;
    assert!(perform(&mut wb, A::ZoomIn).deferred.is_none());
    assert!(wb.view_state().viewport.scale > scale);
    let transport = perform(&mut wb, A::PlayStop);
    assert!(transport.deferred.is_none() && !transport.changed);
    assert_eq!(
        transport.message.as_deref(),
        Some("audio playback is not attached")
    );
    for _ in 0..12 {
        assert!(perform(&mut wb, A::AddAudioTrack).changed);
    }
    assert_eq!(wb.view_state().state.scroll_rows(), 0.0);
    frame(&mut ui, &mut wb, &[]);
    let rows = wb.project().tracks().len() as f32;
    let want = rows * TRACK_ROW_HEIGHT - arrangement_layout(AREA).rows.height;
    assert!(want > 0.0 && wb.view_state().state.scroll_rows() == want);
    act(&mut wb, gain(0, 0.5, Begin));
    act(&mut wb, gain(0, 0.25, Update));
    let refused = wb.commit(Command::SetLoopRange(None));
    assert!(!refused.changed && refused.message.is_some() && wb.undo().message.is_some());
    assert!(perform(&mut wb, A::Escape).changed);
    act(&mut wb, Act::RenameTrack { track: 1 });
    assert!(wb.commit_rename("  Lead  ".to_owned()).changed);
    assert_eq!(wb.project().tracks()[1].name, "Lead");
    let (target, at) = (ContextTarget::Track(1), Point::new(12.0, 34.0));
    act(&mut wb, Act::ContextMenu { target, at });
    assert_eq!(wb.take_context_menu(), Some((target, at)));
    assert_eq!(wb.take_context_menu(), None);
}

#[test]
fn the_grid_keys_of_a_frame_reach_the_view_state() {
    let (mut wb, mut ui, _scratch) = opened("keys-grid");
    let start = wb.view_state().grid;
    assert!(start.adaptive);
    frame(&mut ui, &mut wb, &[Key::Comma]);
    let finer = wb.view_state().grid;
    assert!(!finer.adaptive && finer != start);
    frame(&mut ui, &mut wb, &[Key::Period]);
    assert!(wb.view_state().grid.step > finer.step);
    assert!(perform(&mut wb, A::GridFiner).deferred.is_none());
    assert!(perform(&mut wb, A::GridCoarser).deferred.is_none());
}

#[test]
fn zoom_out_reaches_the_view_state_as_a_key_and_as_an_action() {
    let (mut wb, mut ui, _scratch) = opened("keys-zoom-out");
    let fitted = wb.view_state().viewport.scale;
    frame(&mut ui, &mut wb, &[Key::Plus, Key::Plus]);
    let zoomed = wb.view_state().viewport.scale;
    assert!(zoomed > fitted);
    assert!(perform(&mut wb, A::ZoomOut).deferred.is_none());
    let once = wb.view_state().viewport.scale;
    assert!(once < zoomed && once > fitted);
    frame(&mut ui, &mut wb, &[Key::Minus]);
    assert!(wb.view_state().viewport.scale < once);
}

fn nudged(zoom_in_frame: bool, zooms: usize) -> i64 {
    let (mut wb, mut ui, _scratch) = opened("keys-context");
    perform(&mut wb, A::SelectClipNext { extend: false });
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let mut events = vec![press(Key::Plus, Modifiers::default()); zooms];
    if !zoom_in_frame {
        events.clear();
        (0..zooms).for_each(|_| drop(perform(&mut wb, A::ZoomIn)));
    }
    events.push(press(Key::Right, alt));
    frame_of(&mut ui, &mut wb, &events);
    let id = *wb.editor().selection().clips.first().unwrap();
    wb.project().clips()[&id].start.0
}

#[test]
fn each_key_of_a_frame_sees_the_zoom_of_the_keys_before_it() {
    let before = nudged(false, 0);
    let after = nudged(false, 8);
    assert_ne!(before, after);
    assert_eq!(nudged(true, 8), after);
}
