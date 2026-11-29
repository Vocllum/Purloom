mod workbench_common;

use std::fs;
use std::sync::mpsc;
use std::time::Instant;

use purloom_app::{open_content, open_workbench, parse_window_args, Content};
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
fn without_a_folder_the_window_opens_the_start_page_and_the_flag_keeps_the_device_chain() {
    let mut content = open(&[]).ok().unwrap();
    assert!(matches!(content, Content::Workbench(_)));
    assert_eq!(
        (content.title().as_str(), content.loading()),
        ("Purloom Studio", false)
    );
    assert!(!workbench_of(&mut content).studio().is_open());
    draw_once(&mut content);
    let mut chain = open(&["--device-chain"]).ok().unwrap();
    assert!(matches!(chain, Content::DeviceChain(_)));
    assert_eq!(
        (chain.title().as_str(), chain.loading()),
        ("Purloom Studio", false)
    );
    draw_once(&mut chain);
}

#[test]
fn the_device_chain_applies_the_actions_of_its_frame_to_its_view() {
    let area = Rect::new(0.0, 0.0, 1_440.0, 800.0);
    let mut ui = Ui::new(TextSystem::bundled());
    let mut content = open(&["--device-chain"]).ok().unwrap();
    let (at, before) = {
        let Content::DeviceChain(model) = &mut content else {
            panic!("expected the device chain");
        };
        ui.begin_frame(1_440, 800, 0.0, &[]);
        let rack_view = purloom_ui::views::DeviceRackView {
            owner: &model.owner,
            epoch: model.epoch,
            color: model.color,
            rack: model.rack,
            cards: &model.cards,
            modulators: &model.modulators,
            insert_caret: None,
            empty: None,
        };
        let at = ui.device_rack(area, &rack_view, &mut model.state).cards[0]
            .power
            .center();
        let _ = ui.end_frame();
        (at, model.cards[0].enabled)
    };
    let modifiers = Modifiers::default();
    let click = [
        Event::PointerMoved(at),
        Event::PointerPressed { at, modifiers },
        Event::PointerReleased { at },
    ];
    ui.begin_frame(1_440, 800, 0.5, &click);
    content.draw(&mut ui, area, &click);
    let _ = ui.end_frame();
    let Content::DeviceChain(view) = &content else {
        panic!("expected the device chain");
    };
    assert_ne!(view.cards[0].enabled, before);
}

fn settle(content: &mut Content) {
    let deadline = Instant::now() + PATIENCE;
    let mut now = 0.0;
    while !workbench_of(content).studio().is_open() {
        assert!(Instant::now() < deadline, "the project never opened");
        now += 0.1;
        content.poll(now);
        std::thread::yield_now();
    }
}

#[test]
fn a_folder_opens_in_the_background_and_the_title_and_loading_follow_it() {
    let scratch = Scratch::sample("content");
    let folder = scratch.path().to_string_lossy().into_owned();
    let mut content = open(&[&folder]).ok().unwrap();
    let name = scratch.path().file_name().unwrap().to_string_lossy();
    assert_eq!(content.title(), "Purloom Studio");
    settle(&mut content);
    assert_eq!(content.title(), format!("Purloom Studio - {name}"));
    draw_once(&mut content);
    assert!(workbench_of(&mut content).view_state().fitted);
    workbench_of(&mut content).wait_waveforms();
    content.poll(10.0);
    assert!(!content.loading());
    workbench_of(&mut content).load_waveforms(|| {});
    assert!(content.loading());
    assert_eq!(workbench_of(&mut content).pending_waveforms(), 6);
    workbench_of(&mut content).wait_waveforms();
    assert!(!content.loading());
}

#[test]
fn a_folder_that_is_missing_or_holds_no_project_is_refused_before_the_window_exists() {
    let scratch = Scratch::new("refused");
    let missing = scratch.path().to_string_lossy().into_owned();
    let error = open(&[&missing]).err().unwrap();
    assert!(error.to_string().ends_with("no such folder"), "{error}");
    fs::create_dir_all(scratch.path()).unwrap();
    let error = open(&[&missing]).err().unwrap();
    assert!(
        error
            .to_string()
            .ends_with("no project.purloom in the folder"),
        "{error}"
    );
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
