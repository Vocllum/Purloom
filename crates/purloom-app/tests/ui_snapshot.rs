use purloom_app::{
    render_device_chain, sample_chain, write_ui_snapshot, SNAPSHOT_HEIGHT, SNAPSHOT_WIDTH,
};
use purloom_gfx::rasterize;

#[test]
fn the_device_chain_snapshot_is_deterministic_and_full_size() {
    let view = sample_chain();
    let first = rasterize(&render_device_chain(&view)).unwrap();
    let second = rasterize(&render_device_chain(&view)).unwrap();
    assert_eq!(
        (first.width(), first.height()),
        (SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT)
    );
    assert_eq!(first.encode_png().unwrap(), second.encode_png().unwrap());

    let dir = std::env::temp_dir().join(format!("purloom-ui-snapshot-{}", std::process::id()));
    let path = write_ui_snapshot(&dir).unwrap();
    assert_eq!(path, dir.join("device-chain.png"));
    assert_eq!(std::fs::read(&path).unwrap(), first.encode_png().unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_sample_chain_targets_only_controls_it_contains() {
    let view = sample_chain();
    for modulator in &view.modulators {
        for target in &modulator.targets {
            let exists = match *target {
                purloom_ui::views::Target::Param { device, param } => view
                    .devices
                    .get(device)
                    .is_some_and(|device| param < device.params.len()),
                purloom_ui::views::Target::Macro(index) => view
                    .component
                    .as_ref()
                    .is_some_and(|component| index < component.macros.len()),
                purloom_ui::views::Target::Morph => view.component.is_some(),
            };
            assert!(exists, "{} targets missing {target:?}", modulator.name);
        }
    }
}
