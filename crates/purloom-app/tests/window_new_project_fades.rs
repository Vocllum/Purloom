mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;

use purloom_app::Dialog;
use purloom_core::{open_project, EdgeFadeMode, EdgeFades};
use purloom_ui::Key;
use window_rig::{path_in, primary, Window};

const NEW_PROJECT_FADES: EdgeFades = EdgeFades {
    length_us: 2_000,
    mode: EdgeFadeMode::OnDemand,
};

fn steps(window: &mut Window) -> usize {
    window.wb().studio().history().undo_len()
}

#[test]
fn ctrl_n_makes_a_two_millisecond_on_demand_project_that_saves_and_reopens_as_one() {
    let mut window = Window::new("new-project-fades");
    window.create_project("Fresh");
    assert_eq!(window.wb().project().edge_fades(), NEW_PROJECT_FADES);
    assert_eq!(steps(&mut window), 0);
    assert!(!window.wb().studio().is_dirty());

    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
    let folder = path_in(&window, "Fresh");
    let file = folder.join("project.purloom");
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("\"version\": 7,\n  \"min_reader\": 7,"),
        "{text}"
    );
    assert!(
        text.contains(
            "\"edge_fades\": {\n    \"length_us\": 2000,\n    \"mode\": \"on_demand\"\n  }"
        ),
        "{text}"
    );
    assert_eq!(
        open_project(&file).unwrap().project.edge_fades(),
        NEW_PROJECT_FADES
    );

    let mut reopened = Window::new("new-project-fades-reopened");
    reopened.wb().set_start_directory(folder);
    reopened.key(Key::O, primary());
    assert_eq!(reopened.wb().dialog(), Dialog::Chooser);
    reopened.plain(Key::Enter);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    assert_eq!(reopened.wb().project().edge_fades(), NEW_PROJECT_FADES);
    assert_eq!(steps(&mut reopened), 0);
    assert!(!reopened.wb().studio().is_dirty());
}
