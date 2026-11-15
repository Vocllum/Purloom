mod workbench_common;

use std::fs;
use std::sync::mpsc;

use purloom_app::{open_content, open_workbench, parse_window_args, sample_chain, Content};
use purloom_app::{PyramidState, Workbench, WorkbenchError};
use purloom_gfx::Rect;
use purloom_ui::{Event, Modifiers, TextSystem, Ui};
use workbench_common::{draw_workbench, Scratch, PATIENCE};

fn open(tokens: &[&str]) -> Result<Content, WorkbenchError> {
    let tokens: Vec<String> = tokens.iter().map(|token| (*token).to_owned()).collect();
    open_content(&parse_window_args(&tokens).unwrap())
}

fn workbench_of(content: &mut Content) -> &mut Workbench {
    match content {
        Content::Workbench(workbench) => workbench,
        Content::DeviceChain(_) => panic!("expected the workbench"),
    }
}

fn draw_once(content: &mut Content) {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1_440, 800, 0.0, &[]);
    content.draw(&mut ui, Rect::new(0.0, 0.0, 1_440.0, 800.0), &[]);
    let _ = ui.end_frame();
}

#[test]
fn without_a_folder_the_window_shows_the_device_chain_with_or_without_the_flag() {
    for tokens in [&[][..], &["--device-chain"][..]] {
        let mut content = open(tokens).ok().unwrap();
        assert!(matches!(content, Content::DeviceChain(_)));
        assert_eq!(
            (content.title().as_str(), content.loading()),
            ("Purloom Studio", false)
        );
        draw_once(&mut content);
    }
}

#[test]
fn the_device_chain_applies_the_actions_of_its_frame_to_its_view() {
    let area = Rect::new(0.0, 0.0, 1_440.0, 800.0);
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1_440, 800, 0.0, &[]);
    let at = ui.device_chain(area, &sample_chain()).power_buttons[0].center();
    let _ = ui.end_frame();
    let modifiers = Modifiers::default();
    let click = [
        Event::PointerPressed { at, modifiers },
        Event::PointerReleased { at },
    ];
    let mut content = open(&[]).ok().unwrap();
    ui.begin_frame(1_440, 800, 0.5, &click);
    content.draw(&mut ui, area, &click);
    let _ = ui.end_frame();
    let Content::DeviceChain(view) = &content else {
        panic!("expected the device chain");
    };
    assert_ne!(view.devices[0].enabled, sample_chain().devices[0].enabled);
}

#[test]
fn a_folder_opens_the_workbench_titled_by_it_and_loading_follows_the_waveforms() {
    let scratch = Scratch::sample("content");
    let folder = scratch.path().to_string_lossy().into_owned();
    let mut content = open(&[&folder]).ok().unwrap();
    let name = scratch.path().file_name().unwrap().to_string_lossy();
    assert_eq!(content.title(), format!("Purloom Studio - {name}"));
    assert!(!content.loading());
    draw_once(&mut content);
    assert!(workbench_of(&mut content).view_state().fitted);
    workbench_of(&mut content).load_waveforms(|| {});
    assert!(content.loading());
    assert_eq!(workbench_of(&mut content).pending_waveforms(), 6);
    workbench_of(&mut content).wait_waveforms();
    assert!(!content.loading());
}

#[test]
fn the_worker_builds_the_pyramid_of_each_ok_file_and_is_never_asked_for_the_others() {
    let scratch = Scratch::sample("skip");
    let media = scratch.path().join("media");
    fs::remove_file(media.join("kick.wav")).unwrap();
    fs::write(media.join("bass-a.wav"), b"changed").unwrap();
    let mut workbench = open_workbench(scratch.path()).unwrap();
    workbench.load_waveforms(|| {});
    assert_eq!(workbench.pending_waveforms(), 4);
    workbench.wait_waveforms();
    assert_eq!(workbench.pending_waveforms(), 0);
    let skipped = ["media/kick.wav", "media/bass-a.wav"];
    for asset in workbench.project().assets().values() {
        let (path, state) = (asset.rel_path.as_str(), workbench.waveform_state(asset.id));
        if skipped.contains(&path) {
            assert!(state.is_none(), "{path}");
            continue;
        }
        let Some(PyramidState::Ready(pyramid)) = state else {
            panic!("{path}: {state:?}");
        };
        assert_eq!(pyramid.frames(), asset.frames as u64, "{path}");
        assert_eq!(pyramid.channels(), asset.channels, "{path}");
    }
}

#[test]
fn a_frame_after_the_wakes_applies_every_finished_waveform() {
    let scratch = Scratch::sample("poll");
    let mut workbench = open_workbench(scratch.path()).unwrap();
    let (wake, woken) = mpsc::channel();
    workbench.load_waveforms(move || {
        let _ = wake.send(());
    });
    for _ in 0..6 {
        woken.recv_timeout(PATIENCE).unwrap();
    }
    assert_eq!(workbench.pending_waveforms(), 6);
    draw_workbench(&mut workbench);
    assert_eq!(workbench.pending_waveforms(), 0);
}
